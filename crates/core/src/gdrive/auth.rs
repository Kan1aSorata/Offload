//! Google OAuth 2.0 桌面端授权（PKCE + 本地回环回调）与 Token 安全存储。
//!
//! 严格仅申请 `https://www.googleapis.com/auth/drive.file` 单一权限。

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

use crate::i18n::Locale;
use crate::progress::unix_now;

use super::DRIVE_FILE_SCOPE;

#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "app.offload.desktop.gdrive";
#[cfg(target_os = "macos")]
const KEYCHAIN_ACCOUNT: &str = "oauth_token";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthCredentials {
    pub client_id: String,
    pub client_secret: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OAuthEndpoints {
    pub auth_url: String,
    pub token_url: String,
    pub revoke_url: String,
}

impl Default for OAuthEndpoints {
    fn default() -> Self {
        Self {
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token_url: "https://oauth2.googleapis.com/token".into(),
            revoke_url: "https://oauth2.googleapis.com/revoke".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenData {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Unix 秒；提前 60 秒视为过期
    pub expires_at: i64,
    pub scope: Option<String>,
}

impl TokenData {
    pub fn is_expired(&self) -> bool {
        unix_now() + 60 >= self.expires_at
    }
}

/// Token 持久化抽象，便于测试替换为内存实现
pub trait TokenStore: Send + Sync {
    fn load(&self) -> Result<Option<TokenData>>;
    fn save(&self, token: &TokenData) -> Result<()>;
    fn clear(&self) -> Result<()>;
}

/// 默认 Token 存储路径（用作非 macOS 主存储及 macOS Keychain 不可用时的 0600 回退）
pub fn default_token_path() -> PathBuf {
    crate::manifest::default_path()
        .parent()
        .map(|d| d.join("gdrive-token.json"))
        .unwrap_or_else(|| PathBuf::from("gdrive-token.json"))
}

/// macOS 优先存入系统钥匙串（Keychain），失败或其他平台回退到 0600 本地文件
#[derive(Debug, Clone)]
pub struct DefaultTokenStore {
    fallback_path: PathBuf,
    use_keychain: bool,
}

impl DefaultTokenStore {
    pub fn new(fallback_path: PathBuf) -> Self {
        Self { fallback_path, use_keychain: cfg!(target_os = "macos") }
    }

    /// 仅使用本地文件（测试用）
    pub fn file_only(path: PathBuf) -> Self {
        Self { fallback_path: path, use_keychain: false }
    }

    fn load_file(&self) -> Result<Option<TokenData>> {
        if !self.fallback_path.exists() {
            return Ok(None);
        }
        let raw = std::fs::read_to_string(&self.fallback_path)?;
        Ok(Some(serde_json::from_str(&raw)?))
    }

    fn save_file(&self, token: &TokenData) -> Result<()> {
        if let Some(dir) = self.fallback_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(token)?;
        std::fs::write(&self.fallback_path, &json)?;
        set_private_permissions(&self.fallback_path);
        Ok(())
    }

    fn clear_file(&self) -> Result<()> {
        if self.fallback_path.exists() {
            let _ = std::fs::remove_file(&self.fallback_path);
        }
        Ok(())
    }
}

#[cfg(unix)]
fn set_private_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_private_permissions(_path: &Path) {}

#[cfg(target_os = "macos")]
mod keychain {
    use std::process::Command;

    use anyhow::{bail, Result};
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;

    use super::{TokenData, KEYCHAIN_ACCOUNT, KEYCHAIN_SERVICE};

    pub fn load() -> Result<Option<TokenData>> {
        let out = Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-a", KEYCHAIN_ACCOUNT, "-w"])
            .output()?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            // errSecItemNotFound (44)
            if stderr.contains("could not be found") || out.status.code() == Some(44) {
                return Ok(None);
            }
            bail!("keychain read failed: {}", stderr.trim());
        }
        let encoded = String::from_utf8(out.stdout)?.trim().to_string();
        if encoded.is_empty() {
            return Ok(None);
        }
        let bytes = STANDARD.decode(&encoded)?;
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    pub fn save(token: &TokenData) -> Result<()> {
        let json = serde_json::to_vec(token)?;
        let encoded = STANDARD.encode(json);
        let out = Command::new("/usr/bin/security")
            .args(["add-generic-password", "-U", "-s", KEYCHAIN_SERVICE, "-a", KEYCHAIN_ACCOUNT, "-w", &encoded])
            .output()?;
        if !out.status.success() {
            bail!("keychain write failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }

    pub fn clear() -> Result<()> {
        let _ = Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", KEYCHAIN_SERVICE, "-a", KEYCHAIN_ACCOUNT])
            .output();
        Ok(())
    }
}

impl TokenStore for DefaultTokenStore {
    fn load(&self) -> Result<Option<TokenData>> {
        #[cfg(target_os = "macos")]
        if self.use_keychain {
            match keychain::load() {
                Ok(Some(t)) => return Ok(Some(t)),
                Ok(None) => {}
                Err(e) => tracing::debug!(error = %e, "keychain load unavailable, falling back to file"),
            }
        }
        self.load_file()
    }

    fn save(&self, token: &TokenData) -> Result<()> {
        #[cfg(target_os = "macos")]
        if self.use_keychain {
            match keychain::save(token) {
                Ok(()) => {
                    // 钥匙串写入成功后移除可能存在的旧回退文件
                    let _ = self.clear_file();
                    return Ok(());
                }
                Err(e) => tracing::warn!(error = %e, "keychain save failed, falling back to 0600 file"),
            }
        }
        self.save_file(token)
    }

    fn clear(&self) -> Result<()> {
        #[cfg(target_os = "macos")]
        if self.use_keychain {
            let _ = keychain::clear();
        }
        self.clear_file()
    }
}

/// 解析 Google Cloud Console 导出的 OAuth Desktop `credentials.json`
pub fn parse_credentials_json(raw: &str) -> Result<OAuthCredentials> {
    #[derive(Deserialize)]
    struct Inner {
        client_id: String,
        #[serde(default)]
        client_secret: Option<String>,
    }
    #[derive(Deserialize)]
    struct Wrapper {
        installed: Option<Inner>,
        web: Option<Inner>,
        client_id: Option<String>,
        client_secret: Option<String>,
    }
    let w: Wrapper = serde_json::from_str(raw).context("无法解析 OAuth 凭据 JSON")?;
    let (id, secret) = if let Some(i) = w.installed.or(w.web) {
        (i.client_id, i.client_secret)
    } else if let Some(id) = w.client_id {
        (id, w.client_secret)
    } else {
        bail!("JSON 中缺少 installed.client_id 字段");
    };
    let client_id = id.trim().to_string();
    if client_id.is_empty() {
        bail!("client_id 不能为空");
    }
    let client_secret = secret.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Ok(OAuthCredentials { client_id, client_secret })
}

/// 生成 PKCE (verifier, S256 challenge)
pub fn generate_pkce() -> (String, String) {
    let mut raw = [0u8; 48];
    rand::rng().fill_bytes(&mut raw);
    let verifier = URL_SAFE_NO_PAD.encode(raw);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

fn generate_state() -> String {
    let mut raw = [0u8; 24];
    rand::rng().fill_bytes(&mut raw);
    URL_SAFE_NO_PAD.encode(raw)
}

/// 构造 Google OAuth 2.0 授权 URL（严格仅包含 `drive.file` 权限）
pub fn build_auth_url(
    endpoints: &OAuthEndpoints,
    client_id: &str,
    redirect_uri: &str,
    code_challenge: &str,
    state: &str,
) -> Result<String> {
    let mut url = Url::parse(&endpoints.auth_url)?;
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", DRIVE_FILE_SCOPE)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent")
        .append_pair("code_challenge", code_challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state);
    Ok(url.into())
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default = "default_expires")]
    expires_in: i64,
    #[serde(default)]
    scope: Option<String>,
}

fn default_expires() -> i64 {
    3600
}

#[derive(Deserialize)]
struct OAuthErrorBody {
    error: Option<String>,
    error_description: Option<String>,
}

fn parse_oauth_error(status: reqwest::StatusCode, body: &str) -> anyhow::Error {
    if let Ok(e) = serde_json::from_str::<OAuthErrorBody>(body) {
        let code = e.error.unwrap_or_else(|| status.to_string());
        if let Some(desc) = e.error_description {
            return anyhow!("{code}: {desc}");
        }
        return anyhow!("{code}");
    }
    anyhow!("HTTP {status}: {}", body.trim())
}

/// 启动本地回环回调服务器，调起浏览器完成 Google Drive OAuth 授权，并换取 Token。
pub async fn authorize_interactive<F>(
    http: &reqwest::Client,
    creds: &OAuthCredentials,
    endpoints: &OAuthEndpoints,
    locale: Locale,
    open_browser: F,
    timeout: Duration,
) -> Result<TokenData>
where
    F: FnOnce(&str) -> Result<()>,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.context("无法监听本地 OAuth 回调端口")?;
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}/oauth2/callback");

    let (verifier, challenge) = generate_pkce();
    let state = generate_state();
    let auth_url = build_auth_url(endpoints, &creds.client_id, &redirect_uri, &challenge, &state)?;

    open_browser(&auth_url)?;

    let code = tokio::time::timeout(timeout, wait_for_oauth_callback(&listener, &state, locale))
        .await
        .map_err(|_| anyhow!("授权超时，请重新点击连接"))??;

    exchange_code(http, creds, endpoints, &code, &redirect_uri, &verifier).await
}

async fn wait_for_oauth_callback(listener: &TcpListener, expected_state: &str, locale: Locale) -> Result<String> {
    loop {
        let (mut socket, _) = listener.accept().await?;
        let mut buf = vec![0u8; 8192];
        let n = socket.read(&mut buf).await?;
        if n == 0 {
            continue;
        }
        let req = String::from_utf8_lossy(&buf[..n]);
        let Some(first_line) = req.lines().next() else {
            continue;
        };
        let mut parts = first_line.split_whitespace();
        let _method = parts.next();
        let Some(path_and_query) = parts.next() else {
            continue;
        };
        if !path_and_query.starts_with("/oauth2/callback") {
            let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
            continue;
        }
        let full = format!("http://127.0.0.1{path_and_query}");
        let parsed = Url::parse(&full)?;
        let mut code: Option<String> = None;
        let mut state: Option<String> = None;
        let mut err: Option<String> = None;
        for (k, v) in parsed.query_pairs() {
            match k.as_ref() {
                "code" => code = Some(v.into_owned()),
                "state" => state = Some(v.into_owned()),
                "error" => err = Some(v.into_owned()),
                _ => {}
            }
        }

        if let Some(e) = err {
            let html = callback_html(false, locale, Some(&e));
            send_http_html(&mut socket, 400, &html).await;
            bail!("Google 授权被取消或拒绝：{e}");
        }
        if state.as_deref() != Some(expected_state) {
            let html = callback_html(false, locale, Some("state mismatch"));
            send_http_html(&mut socket, 400, &html).await;
            bail!("OAuth state 校验失败");
        }
        let Some(code) = code else {
            let html = callback_html(false, locale, Some("missing code"));
            send_http_html(&mut socket, 400, &html).await;
            bail!("回调中缺少授权码");
        };

        let html = callback_html(true, locale, None);
        send_http_html(&mut socket, 200, &html).await;
        return Ok(code);
    }
}

async fn send_http_html(socket: &mut tokio::net::TcpStream, status: u16, body: &str) {
    let reason = if status == 200 { "OK" } else { "Bad Request" };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(resp.as_bytes()).await;
    let _ = socket.shutdown().await;
}

fn callback_html(ok: bool, locale: Locale, err: Option<&str>) -> String {
    let (title, desc) = if ok {
        match locale {
            Locale::Zh => ("已连接到 Google Drive", "授权已完成，你可以关闭此页面并返回 Offload。"),
            Locale::Ja => ("Google ドライブに接続しました", "認証が完了しました。このタブを閉じて Offload に戻れます。"),
            Locale::En => ("Connected to Google Drive", "Authorization complete. You can close this tab and return to Offload."),
        }
    } else {
        match locale {
            Locale::Zh => ("未能完成授权", "请返回 Offload 重新尝试连接 Google Drive。"),
            Locale::Ja => ("認証を完了できませんでした", "Offload に戻って再度お試しください。"),
            Locale::En => ("Authorization Failed", "Please return to Offload and try connecting again."),
        }
    };
    let detail = err
        .map(|e| format!("<p class=\"err\">{}</p>", escape_html(e)))
        .unwrap_or_default();
    let accent = if ok { "#16a34a" } else { "#dc2626" };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
        <style>body{{font-family:-apple-system,BlinkMacSystemFont,sans-serif;background:#f5f5f7;color:#1d1d1f;\
        display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0}}\
        .card{{background:#fff;border-radius:16px;padding:32px 36px;max-width:420px;text-align:center;\
        box-shadow:0 8px 30px rgba(0,0,0,.08)}}h1{{font-size:20px;margin:0 0 10px;color:{accent}}}\
        p{{font-size:14px;line-height:1.6;color:#555;margin:0}}.err{{margin-top:12px;font-family:monospace;color:#b91c1c}}</style>\
        </head><body><div class=\"card\"><h1>{title}</h1><p>{desc}</p>{detail}</div></body></html>"
    )
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

async fn exchange_code(
    http: &reqwest::Client,
    creds: &OAuthCredentials,
    endpoints: &OAuthEndpoints,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> Result<TokenData> {
    let mut form: Vec<(&str, &str)> = vec![
        ("code", code),
        ("client_id", &creds.client_id),
        ("redirect_uri", redirect_uri),
        ("code_verifier", code_verifier),
        ("grant_type", "authorization_code"),
    ];
    if let Some(secret) = creds.client_secret.as_deref() {
        form.push(("client_secret", secret));
    }
    let resp = http.post(&endpoints.token_url).form(&form).send().await.context("请求 Google Token 接口失败")?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(parse_oauth_error(status, &text));
    }
    let tr: TokenResponse = serde_json::from_str(&text).context("解析 Google Token 响应失败")?;
    Ok(TokenData {
        access_token: tr.access_token,
        refresh_token: tr.refresh_token,
        expires_at: unix_now() + tr.expires_in,
        scope: tr.scope,
    })
}

/// 使用 `refresh_token` 刷新过期的 `access_token`
pub async fn refresh_access_token(
    http: &reqwest::Client,
    creds: &OAuthCredentials,
    endpoints: &OAuthEndpoints,
    refresh_token: &str,
) -> Result<TokenData> {
    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", &creds.client_id),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];
    if let Some(secret) = creds.client_secret.as_deref() {
        form.push(("client_secret", secret));
    }
    let resp = http.post(&endpoints.token_url).form(&form).send().await.context("刷新 Google Token 失败")?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(parse_oauth_error(status, &text));
    }
    let tr: TokenResponse = serde_json::from_str(&text).context("解析刷新 Token 响应失败")?;
    Ok(TokenData {
        access_token: tr.access_token,
        refresh_token: tr.refresh_token.or_else(|| Some(refresh_token.to_string())),
        expires_at: unix_now() + tr.expires_in,
        scope: tr.scope,
    })
}

/// 断开连接时尽力吊销远端令牌（忽略网络错误）
pub async fn revoke_token(http: &reqwest::Client, endpoints: &OAuthEndpoints, token: &str) {
    let _ = http.post(&endpoints.revoke_url).form(&[("token", token)]).send().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_and_auth_url_use_only_drive_file_scope() {
        let (verifier, challenge) = generate_pkce();
        assert!(verifier.len() >= 43);
        assert!(!challenge.contains('='));
        let url_str = build_auth_url(&OAuthEndpoints::default(), "cid-123", "http://127.0.0.1:9999/oauth2/callback", &challenge, "st1")
            .unwrap();
        let u = Url::parse(&url_str).unwrap();
        let params: std::collections::HashMap<String, String> = u.query_pairs().into_owned().collect();
        assert_eq!(params.get("scope").map(String::as_str), Some(DRIVE_FILE_SCOPE));
        assert_eq!(params.get("code_challenge_method").map(String::as_str), Some("S256"));
        assert_eq!(params.get("access_type").map(String::as_str), Some("offline"));
        assert_eq!(params.get("client_id").map(String::as_str), Some("cid-123"));
    }

    #[test]
    fn parses_desktop_credentials_json() {
        let raw = r#"{"installed":{"client_id":"123.apps.googleusercontent.com","client_secret":"sec-abc"}}"#;
        let c = parse_credentials_json(raw).unwrap();
        assert_eq!(c.client_id, "123.apps.googleusercontent.com");
        assert_eq!(c.client_secret.as_deref(), Some("sec-abc"));
    }

    #[test]
    fn file_token_store_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = DefaultTokenStore::file_only(dir.path().join("token.json"));
        assert!(store.load().unwrap().is_none());
        let tok = TokenData {
            access_token: "acc".into(),
            refresh_token: Some("ref".into()),
            expires_at: unix_now() + 3600,
            scope: Some(DRIVE_FILE_SCOPE.into()),
        };
        store.save(&tok).unwrap();
        assert_eq!(store.load().unwrap(), Some(tok));
        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
    }

    #[tokio::test]
    async fn interactive_oauth_loopback_and_refresh() {
        // 启动一个轻量 mock token 端点
        let token_srv = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let token_port = token_srv.local_addr().unwrap().port();
        let srv_handle = tokio::spawn(async move {
            for i in 0..2 {
                let (mut s, _) = token_srv.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap();
                let body_str = String::from_utf8_lossy(&buf[..n]);
                let json = if i == 0 {
                    assert!(body_str.contains("grant_type=authorization_code"));
                    assert!(body_str.contains("code=test-code-42"));
                    r#"{"access_token":"at-1","refresh_token":"rt-1","expires_in":3600,"scope":"https://www.googleapis.com/auth/drive.file"}"#
                } else {
                    assert!(body_str.contains("grant_type=refresh_token"));
                    assert!(body_str.contains("refresh_token=rt-1"));
                    r#"{"access_token":"at-2","expires_in":3600}"#
                };
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}", json.len());
                s.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let creds = OAuthCredentials { client_id: "cid".into(), client_secret: Some("csec".into()) };
        let endpoints = OAuthEndpoints {
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token_url: format!("http://127.0.0.1:{token_port}/token"),
            revoke_url: format!("http://127.0.0.1:{token_port}/revoke"),
        };

        let http_cb = http.clone();
        let token = authorize_interactive(
            &http,
            &creds,
            &endpoints,
            Locale::Zh,
            move |auth_url| {
                let parsed = Url::parse(auth_url)?;
                let mut redirect = String::new();
                let mut state = String::new();
                for (k, v) in parsed.query_pairs() {
                    if k == "redirect_uri" {
                        redirect = v.into_owned();
                    } else if k == "state" {
                        state = v.into_owned();
                    }
                }
                tokio::spawn(async move {
                    let cb = format!("{redirect}?code=test-code-42&state={state}");
                    let _ = http_cb.get(cb).send().await;
                });
                Ok(())
            },
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        assert_eq!(token.access_token, "at-1");
        assert_eq!(token.refresh_token.as_deref(), Some("rt-1"));

        let refreshed = refresh_access_token(&http, &creds, &endpoints, "rt-1").await.unwrap();
        assert_eq!(refreshed.access_token, "at-2");
        assert_eq!(refreshed.refresh_token.as_deref(), Some("rt-1"));

        srv_handle.await.unwrap();
    }
}
