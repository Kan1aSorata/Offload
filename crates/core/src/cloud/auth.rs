//! 通用桌面端 OAuth 2.0（支持 PKCE + 本地回环回调）与多 Provider 隔离的安全凭据存储。
//!
//! - macOS 优先存入系统钥匙串（Keychain，按 Provider 的 service 名隔离）
//! - 其他平台或钥匙串不可用时自动回退至 `0600` 本地文件
//! - Google Drive 保留旧 Keychain service（`app.offload.desktop.gdrive`）与文件名（`gdrive-token.json`）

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

use super::types::CloudProviderId;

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
    pub revoke_url: Option<String>,
}

/// OAuth 授权流程差异配置（不同网盘在 PKCE、Token 请求格式、附加参数上有细微差别）
#[derive(Debug, Clone)]
pub struct OAuthFlowConfig {
    pub provider_name: String,
    pub endpoints: OAuthEndpoints,
    pub scope: String,
    pub use_pkce: bool,
    /// `true` 时向 token_url 发送 `application/json`（如阿里云盘），否则发送标准 `application/x-www-form-urlencoded`
    pub token_json_body: bool,
    /// 附加到授权 URL 的额外查询参数（例如 Google 的 `access_type=offline&prompt=consent`、Dropbox 的 `token_access_type=offline`）
    pub extra_auth_params: Vec<(String, String)>,
    /// 回调路径（默认 `/oauth2/callback`）
    pub callback_path: String,
    /// 可选固定端口（0 表示随机可用端口；部分国内开放平台需要配置固定回环端口时可传指定值）
    pub preferred_port: u16,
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

/// Token / 密文凭据持久化抽象（按 Provider 隔离，便于测试替换为内存或纯文件实现）
pub trait TokenStore: Send + Sync {
    fn load(&self) -> Result<Option<TokenData>>;
    fn save(&self, token: &TokenData) -> Result<()>;
    fn clear(&self) -> Result<()>;
}

/// 为指定 Provider 计算默认本地凭据回退路径
pub fn default_token_path_for(provider: CloudProviderId) -> PathBuf {
    crate::manifest::default_path()
        .parent()
        .map(|d| d.join(provider.token_filename()))
        .unwrap_or_else(|| PathBuf::from(provider.token_filename()))
}

/// macOS 优先存入系统钥匙串（Keychain），失败或其他平台回退到 0600 本地文件
#[derive(Debug, Clone)]
pub struct DefaultTokenStore {
    keychain_service: String,
    fallback_path: PathBuf,
    use_keychain: bool,
}

impl DefaultTokenStore {
    pub fn for_provider(provider: CloudProviderId) -> Self {
        Self {
            keychain_service: provider.keychain_service().to_string(),
            fallback_path: default_token_path_for(provider),
            use_keychain: cfg!(target_os = "macos"),
        }
    }

    pub fn new(fallback_path: PathBuf) -> Self {
        Self {
            keychain_service: CloudProviderId::GoogleDrive.keychain_service().to_string(),
            fallback_path,
            use_keychain: cfg!(target_os = "macos"),
        }
    }

    /// 仅使用本地文件（测试用）
    pub fn file_only(path: PathBuf) -> Self {
        Self {
            keychain_service: String::new(),
            fallback_path: path,
            use_keychain: false,
        }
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

    use super::{TokenData, KEYCHAIN_ACCOUNT};

    pub fn load(service: &str) -> Result<Option<TokenData>> {
        let out = Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", service, "-a", KEYCHAIN_ACCOUNT, "-w"])
            .output()?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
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

    pub fn save(service: &str, token: &TokenData) -> Result<()> {
        let json = serde_json::to_vec(token)?;
        let encoded = STANDARD.encode(json);
        let out = Command::new("/usr/bin/security")
            .args(["add-generic-password", "-U", "-s", service, "-a", KEYCHAIN_ACCOUNT, "-w", &encoded])
            .output()?;
        if !out.status.success() {
            bail!("keychain write failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }

    pub fn clear(service: &str) -> Result<()> {
        let _ = Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", service, "-a", KEYCHAIN_ACCOUNT])
            .output();
        Ok(())
    }
}

impl TokenStore for DefaultTokenStore {
    fn load(&self) -> Result<Option<TokenData>> {
        #[cfg(target_os = "macos")]
        if self.use_keychain && !self.keychain_service.is_empty() {
            match keychain::load(&self.keychain_service) {
                Ok(Some(t)) => return Ok(Some(t)),
                Ok(None) => {}
                Err(e) => tracing::debug!(service = %self.keychain_service, error = %e, "keychain load unavailable, falling back to file"),
            }
        }
        self.load_file()
    }

    fn save(&self, token: &TokenData) -> Result<()> {
        #[cfg(target_os = "macos")]
        if self.use_keychain && !self.keychain_service.is_empty() {
            match keychain::save(&self.keychain_service, token) {
                Ok(()) => {
                    let _ = self.clear_file();
                    return Ok(());
                }
                Err(e) => tracing::warn!(service = %self.keychain_service, error = %e, "keychain save failed, falling back to 0600 file"),
            }
        }
        self.save_file(token)
    }

    fn clear(&self) -> Result<()> {
        #[cfg(target_os = "macos")]
        if self.use_keychain && !self.keychain_service.is_empty() {
            let _ = keychain::clear(&self.keychain_service);
        }
        self.clear_file()
    }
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

pub fn generate_state() -> String {
    let mut raw = [0u8; 24];
    rand::rng().fill_bytes(&mut raw);
    URL_SAFE_NO_PAD.encode(raw)
}

/// 构造通用 OAuth 2.0 授权 URL
pub fn build_oauth_url(
    flow: &OAuthFlowConfig,
    client_id: &str,
    redirect_uri: &str,
    code_challenge: Option<&str>,
    state: &str,
) -> Result<String> {
    let mut url = Url::parse(&flow.endpoints.auth_url)?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("client_id", client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("state", state);
        if !flow.scope.is_empty() {
            q.append_pair("scope", &flow.scope);
        }
        if let Some(challenge) = code_challenge {
            q.append_pair("code_challenge", challenge)
                .append_pair("code_challenge_method", "S256");
        }
        for (k, v) in &flow.extra_auth_params {
            q.append_pair(k, v);
        }
    }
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
    code: Option<String>,
    message: Option<String>,
}

pub fn parse_oauth_error(status: reqwest::StatusCode, body: &str) -> anyhow::Error {
    if let Ok(e) = serde_json::from_str::<OAuthErrorBody>(body) {
        let code = e.error.or(e.code).unwrap_or_else(|| status.to_string());
        if let Some(desc) = e.error_description.or(e.message) {
            return anyhow!("{code}: {desc}");
        }
        return anyhow!("{code}");
    }
    anyhow!("HTTP {status}: {}", body.trim())
}

/// 启动本地回环回调服务器，调起浏览器完成 OAuth 2.0 授权并换取 Token。
pub async fn authorize_interactive<F>(
    http: &reqwest::Client,
    creds: &OAuthCredentials,
    flow: &OAuthFlowConfig,
    locale: Locale,
    open_browser: F,
    timeout: Duration,
) -> Result<TokenData>
where
    F: FnOnce(&str) -> Result<()>,
{
    let listener = match TcpListener::bind(("127.0.0.1", flow.preferred_port)).await {
        Ok(l) => l,
        Err(_) if flow.preferred_port != 0 => {
            TcpListener::bind(("127.0.0.1", 0)).await.context("无法监听本地 OAuth 回调端口")?
        }
        Err(e) => return Err(e).context("无法监听本地 OAuth 回调端口"),
    };
    let port = listener.local_addr()?.port();
    let cb_path = if flow.callback_path.starts_with('/') {
        flow.callback_path.as_str()
    } else {
        "/oauth2/callback"
    };
    let redirect_uri = format!("http://127.0.0.1:{port}{cb_path}");

    let (verifier, challenge) = if flow.use_pkce {
        let (v, c) = generate_pkce();
        (Some(v), Some(c))
    } else {
        (None, None)
    };
    let state = generate_state();
    let auth_url = build_oauth_url(flow, &creds.client_id, &redirect_uri, challenge.as_deref(), &state)?;

    open_browser(&auth_url)?;

    let code = tokio::time::timeout(
        timeout,
        wait_for_oauth_callback(&listener, cb_path, &state, &flow.provider_name, locale),
    )
    .await
    .map_err(|_| anyhow!("授权超时，请重新点击连接"))??;

    exchange_code(http, creds, flow, &code, &redirect_uri, verifier.as_deref()).await
}

async fn wait_for_oauth_callback(
    listener: &TcpListener,
    callback_path: &str,
    expected_state: &str,
    provider_name: &str,
    locale: Locale,
) -> Result<String> {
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
        if !path_and_query.starts_with(callback_path) {
            let _ = socket
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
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
            let html = callback_html(false, provider_name, locale, Some(&e));
            send_http_html(&mut socket, 400, &html).await;
            bail!("{provider_name} 授权被取消或拒绝：{e}");
        }
        if state.as_deref() != Some(expected_state) {
            let html = callback_html(false, provider_name, locale, Some("state mismatch"));
            send_http_html(&mut socket, 400, &html).await;
            bail!("OAuth state 校验失败");
        }
        let Some(code) = code else {
            let html = callback_html(false, provider_name, locale, Some("missing code"));
            send_http_html(&mut socket, 400, &html).await;
            bail!("回调中缺少授权码");
        };

        let html = callback_html(true, provider_name, locale, None);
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

fn callback_html(ok: bool, provider_name: &str, locale: Locale, err: Option<&str>) -> String {
    let (title, desc) = if ok {
        match locale {
            Locale::Zh => (
                format!("已连接到 {provider_name}"),
                "授权已完成，你可以关闭此页面并返回 Offload。".to_string(),
            ),
            Locale::Ja => (
                format!("{provider_name} に接続しました"),
                "認証が完了しました。このタブを閉じて Offload に戻れます。".to_string(),
            ),
            Locale::En => (
                format!("Connected to {provider_name}"),
                "Authorization succeeded. You can close this tab and return to Offload.".to_string(),
            ),
        }
    } else {
        match locale {
            Locale::Zh => (
                "授权未完成".to_string(),
                "请返回 Offload 重试，或检查应用凭据配置。".to_string(),
            ),
            Locale::Ja => (
                "認証を完了できませんでした".to_string(),
                "Offload に戻って再試行してください。".to_string(),
            ),
            Locale::En => (
                "Authorization incomplete".to_string(),
                "Please return to Offload and try again.".to_string(),
            ),
        }
    };
    let detail = err
        .map(|e| format!("<p style=\"color:#c43;font-family:monospace;font-size:12px\">{}</p>", html_escape(e)))
        .unwrap_or_default();
    let badge = if ok { "✓" } else { "!" };
    let color = if ok { "#1f8f4e" } else { "#c43" };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
        <style>body{{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;background:#f5f5f7;color:#1d1d1f;\
        display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0}}\
        .card{{background:#fff;border-radius:16px;padding:32px 36px;box-shadow:0 8px 30px rgba(0,0,0,.08);text-align:center;max-width:420px}}\
        .badge{{width:48px;height:48px;border-radius:50%;background:{color};color:#fff;font-size:24px;line-height:48px;margin:0 auto 16px}}\
        h1{{font-size:20px;margin:0 0 8px}}p{{font-size:14px;color:#555;line-height:1.5;margin:0}}</style></head>\
        <body><div class=\"card\"><div class=\"badge\">{badge}</div><h1>{title}</h1><p>{desc}</p>{detail}</div></body></html>"
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// 用授权码换取 access_token 与 refresh_token
pub async fn exchange_code(
    http: &reqwest::Client,
    creds: &OAuthCredentials,
    flow: &OAuthFlowConfig,
    code: &str,
    redirect_uri: &str,
    code_verifier: Option<&str>,
) -> Result<TokenData> {
    let resp = if flow.token_json_body {
        let mut obj = serde_json::Map::new();
        obj.insert("client_id".into(), creds.client_id.clone().into());
        obj.insert("code".into(), code.into());
        obj.insert("grant_type".into(), "authorization_code".into());
        obj.insert("redirect_uri".into(), redirect_uri.into());
        if let Some(secret) = creds.client_secret.as_deref() {
            obj.insert("client_secret".into(), secret.into());
        }
        if let Some(v) = code_verifier {
            obj.insert("code_verifier".into(), v.into());
        }
        http.post(&flow.endpoints.token_url)
            .json(&serde_json::Value::Object(obj))
            .send()
            .await
            .context("请求 OAuth Token 失败")?
    } else {
        let mut form: Vec<(&str, &str)> = vec![
            ("client_id", &creds.client_id),
            ("code", code),
            ("grant_type", "authorization_code"),
            ("redirect_uri", redirect_uri),
        ];
        if let Some(secret) = creds.client_secret.as_deref() {
            form.push(("client_secret", secret));
        }
        if let Some(v) = code_verifier {
            form.push(("code_verifier", v));
        }
        http.post(&flow.endpoints.token_url)
            .form(&form)
            .send()
            .await
            .context("请求 OAuth Token 失败")?
    };

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(parse_oauth_error(status, &body));
    }
    let parsed: TokenResponse = serde_json::from_str(&body).context("无法解析 OAuth Token 响应")?;
    Ok(TokenData {
        access_token: parsed.access_token,
        refresh_token: parsed.refresh_token,
        expires_at: unix_now() + parsed.expires_in.max(60),
        scope: parsed.scope,
    })
}

/// 使用 refresh_token 刷新 access_token
pub async fn refresh_access_token(
    http: &reqwest::Client,
    creds: &OAuthCredentials,
    endpoints: &OAuthEndpoints,
    refresh_token: &str,
    json_body: bool,
) -> Result<TokenData> {
    let resp = if json_body {
        let mut obj = serde_json::Map::new();
        obj.insert("client_id".into(), creds.client_id.clone().into());
        obj.insert("refresh_token".into(), refresh_token.into());
        obj.insert("grant_type".into(), "refresh_token".into());
        if let Some(secret) = creds.client_secret.as_deref() {
            obj.insert("client_secret".into(), secret.into());
        }
        http.post(&endpoints.token_url)
            .json(&serde_json::Value::Object(obj))
            .send()
            .await
            .context("刷新 OAuth Token 失败")?
    } else {
        let mut form: Vec<(&str, &str)> = vec![
            ("client_id", &creds.client_id),
            ("refresh_token", refresh_token),
            ("grant_type", "refresh_token"),
        ];
        if let Some(secret) = creds.client_secret.as_deref() {
            form.push(("client_secret", secret));
        }
        http.post(&endpoints.token_url)
            .form(&form)
            .send()
            .await
            .context("刷新 OAuth Token 失败")?
    };

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(parse_oauth_error(status, &body));
    }
    let parsed: TokenResponse = serde_json::from_str(&body).context("无法解析刷新 Token 响应")?;
    Ok(TokenData {
        access_token: parsed.access_token,
        refresh_token: parsed.refresh_token.or_else(|| Some(refresh_token.to_string())),
        expires_at: unix_now() + parsed.expires_in.max(60),
        scope: parsed.scope,
    })
}

/// 尽力吊销远端 Token（如 Provider 支持 revoke_url）
pub async fn revoke_token(http: &reqwest::Client, endpoints: &OAuthEndpoints, token: &str, bearer_style: bool) {
    let Some(url) = endpoints.revoke_url.as_deref() else {
        return;
    };
    if bearer_style {
        let _ = http.post(url).bearer_auth(token).send().await;
    } else {
        let _ = http.post(url).form(&[("token", token)]).send().await;
    }
}

/// 解析 Google Cloud Console 导出的 OAuth Desktop `credentials.json`
pub fn parse_google_credentials_json(raw: &str) -> Result<OAuthCredentials> {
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
