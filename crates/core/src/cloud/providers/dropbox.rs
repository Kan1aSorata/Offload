//! Dropbox API v2 Provider（OAuth 2.0 + PKCE，无需 Client Secret）。
//!
//! 特性：
//! - 账号与空间配额查询（`users/get_current_account` + `users/get_space_usage`）
//! - `files/get_metadata` + Dropbox 4 MiB 块 `content_hash` 去重
//! - 小文件（<= 16 MiB）单次 `files/upload`；大文件（> 16 MiB）使用 `upload_session/start` → `append_v2` → `finish`（8 MiB 分片，支持最高 350 GB）
//! - `Dropbox-API-Arg` 头按官方要求进行纯 ASCII Unicode 转义

use std::sync::Arc;
use std::time::Duration;

use reqwest::StatusCode;
use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::sync::Mutex;

use crate::cloud::auth::{
    refresh_access_token, OAuthCredentials, OAuthEndpoints, OAuthFlowConfig, TokenData, TokenStore,
};
use crate::cloud::crypto::{file_dropbox_content_hash, json_escape_ascii};
use crate::cloud::error::{CloudError, ControlSignal};
use crate::cloud::types::{CloudAbout, CloudProviderId, UploadedFile};
use crate::cloud::{BoxFuture, CloudProvider, ControlCb, ProgressCb, UploadRequest};
use crate::config::DropboxConfig;

pub const DROPBOX_SIMPLE_MAX: u64 = 16 * 1024 * 1024;
/// 8 MiB 分片（Dropbox 建议 4 MiB 的整数倍）
pub const DROPBOX_CHUNK_SIZE: usize = 8 * 1024 * 1024;
pub const DROPBOX_SCOPE: &str = "account_info.read files.metadata.read files.content.write";

#[derive(Debug, Clone)]
pub struct DropboxEndpoints {
    pub api_base: String,
    pub content_base: String,
    pub oauth: OAuthEndpoints,
}

impl Default for DropboxEndpoints {
    fn default() -> Self {
        Self {
            api_base: "https://api.dropboxapi.com/2".into(),
            content_base: "https://content.dropboxapi.com/2".into(),
            oauth: OAuthEndpoints {
                auth_url: "https://www.dropbox.com/oauth2/authorize".into(),
                token_url: "https://api.dropboxapi.com/oauth2/token".into(),
                revoke_url: Some("https://api.dropboxapi.com/2/auth/token/revoke".into()),
            },
        }
    }
}

pub fn oauth_flow() -> OAuthFlowConfig {
    let ep = DropboxEndpoints::default();
    OAuthFlowConfig {
        provider_name: "Dropbox".into(),
        endpoints: ep.oauth,
        scope: DROPBOX_SCOPE.into(),
        use_pkce: true,
        token_json_body: false,
        extra_auth_params: vec![("token_access_type".into(), "offline".into())],
        callback_path: "/oauth2/callback".into(),
        preferred_port: 0,
    }
}

pub struct DropboxProvider {
    http: reqwest::Client,
    endpoints: DropboxEndpoints,
    creds: Option<OAuthCredentials>,
    token_store: Arc<dyn TokenStore>,
    token_cache: Mutex<Option<TokenData>>,
    root_folder: String,
}

impl DropboxProvider {
    pub fn from_config(
        http: reqwest::Client,
        cfg: &DropboxConfig,
        token_store: Arc<dyn TokenStore>,
    ) -> Self {
        Self::with_endpoints(http, cfg, token_store, DropboxEndpoints::default())
    }

    pub fn with_endpoints(
        http: reqwest::Client,
        cfg: &DropboxConfig,
        token_store: Arc<dyn TokenStore>,
        endpoints: DropboxEndpoints,
    ) -> Self {
        let creds = cfg.effective_client_id().map(|id| OAuthCredentials {
            client_id: id.to_string(),
            client_secret: cfg.effective_client_secret().map(str::to_string),
        });
        Self {
            http,
            endpoints,
            creds,
            token_store,
            token_cache: Mutex::new(None),
            root_folder: cfg.effective_root_folder().to_string(),
        }
    }

    async fn valid_access_token(&self, force_refresh: bool) -> Result<String, CloudError> {
        let mut guard = self.token_cache.lock().await;
        if guard.is_none() {
            *guard = self
                .token_store
                .load()
                .map_err(|e| CloudError::AuthRequired(e.to_string()))?;
        }
        let Some(current) = guard.clone() else {
            return Err(CloudError::AuthRequired("尚未连接 Dropbox 账号".into()));
        };
        if !force_refresh && !current.is_expired() {
            return Ok(current.access_token);
        }
        let Some(refresh_tok) = current.refresh_token.as_deref() else {
            return Err(CloudError::AuthRequired("缺少 refresh_token，请重新连接 Dropbox".into()));
        };
        let Some(creds) = self.creds.as_ref() else {
            return Err(CloudError::AuthRequired("未配置 Dropbox App Key".into()));
        };
        match refresh_access_token(&self.http, creds, &self.endpoints.oauth, refresh_tok, false).await {
            Ok(new_tok) => {
                let _ = self.token_store.save(&new_tok);
                let access = new_tok.access_token.clone();
                *guard = Some(new_tok);
                Ok(access)
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("invalid_grant") || msg.contains("expired_access_token") {
                    Err(CloudError::AuthRequired(msg))
                } else {
                    Err(CloudError::Transient(msg))
                }
            }
        }
    }

    async fn send_with_auth<F>(&self, mut build: F) -> Result<reqwest::Response, CloudError>
    where
        F: FnMut(&str) -> reqwest::RequestBuilder,
    {
        let mut tok = self.valid_access_token(false).await?;
        for attempt in 0..=2u32 {
            let resp = build(&tok)
                .send()
                .await
                .map_err(|e| CloudError::Transient(format!("Dropbox 请求失败：{e}")))?;
            if resp.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
                tok = self.valid_access_token(true).await?;
                continue;
            }
            if (resp.status() == StatusCode::TOO_MANY_REQUESTS || resp.status().is_server_error()) && attempt < 2 {
                let delay = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(1 << attempt)
                    .min(10);
                tokio::time::sleep(Duration::from_secs(delay)).await;
                continue;
            }
            return Ok(resp);
        }
        Err(CloudError::Transient("Dropbox 请求重试耗尽".into()))
    }

    fn remote_full_path(&self, remote_path: &str) -> String {
        let rel = remote_path.trim_matches('/');
        if self.root_folder.is_empty() {
            format!("/{rel}")
        } else {
            format!("/{}/{rel}", self.root_folder)
        }
    }

    async fn find_existing(&self, full_path: &str, local_path: &std::path::Path, size: u64) -> Result<Option<UploadedFile>, CloudError> {
        #[derive(Deserialize)]
        struct MetaResp {
            #[serde(rename = ".tag")]
            tag: Option<String>,
            id: Option<String>,
            size: Option<u64>,
            content_hash: Option<String>,
        }

        let url = format!("{}/files/get_metadata", self.endpoints.api_base);
        let body = serde_json::json!({ "path": full_path });
        let resp = self
            .send_with_auth(|tok| self.http.post(&url).bearer_auth(tok).json(&body))
            .await?;
        if !resp.status().is_success() {
            return Ok(None);
        }
        let Ok(meta) = resp.json::<MetaResp>().await else {
            return Ok(None);
        };
        if meta.tag.as_deref() != Some("file") || meta.size != Some(size) {
            return Ok(None);
        }
        if let Some(remote_hash) = meta.content_hash.as_deref() {
            if let Ok(local_hash) = file_dropbox_content_hash(local_path).await {
                if local_hash.eq_ignore_ascii_case(remote_hash) {
                    return Ok(Some(UploadedFile {
                        id: meta.id.unwrap_or_else(|| full_path.to_string()),
                        checksum: Some(local_hash),
                        size,
                        deduplicated: true,
                        root_folder_id: None,
                    }));
                }
            }
        }
        Ok(None)
    }
}

impl CloudProvider for DropboxProvider {
    fn id(&self) -> CloudProviderId {
        CloudProviderId::Dropbox
    }

    fn about(&self) -> BoxFuture<'_, Result<CloudAbout, CloudError>> {
        Box::pin(async move {
            #[derive(Deserialize)]
            struct Name {
                display_name: Option<String>,
            }
            #[derive(Deserialize)]
            struct AccountResp {
                email: Option<String>,
                name: Option<Name>,
            }
            #[derive(Deserialize)]
            struct Allocation {
                allocated: Option<u64>,
            }
            #[derive(Deserialize)]
            struct SpaceResp {
                used: Option<u64>,
                allocation: Option<Allocation>,
            }

            let acc_url = format!("{}/users/get_current_account", self.endpoints.api_base);
            let resp = self
                .send_with_auth(|tok| self.http.post(&acc_url).bearer_auth(tok))
                .await?;
            let st = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if !st.is_success() {
                return Err(map_dropbox_error(st, &text));
            }
            let acc: AccountResp = serde_json::from_str(&text)
                .map_err(|e| CloudError::Other(format!("解析 Dropbox 账号响应失败：{e}")))?;

            let space_url = format!("{}/users/get_space_usage", self.endpoints.api_base);
            let mut quota_limit = None;
            let mut quota_usage = None;
            if let Ok(sr) = self
                .send_with_auth(|tok| self.http.post(&space_url).bearer_auth(tok))
                .await
            {
                if sr.status().is_success() {
                    if let Ok(sp) = sr.json::<SpaceResp>().await {
                        quota_usage = sp.used;
                        quota_limit = sp.allocation.and_then(|a| a.allocated);
                    }
                }
            }

            Ok(CloudAbout {
                email: acc.email,
                display_name: acc.name.and_then(|n| n.display_name),
                quota_limit,
                quota_usage,
                extra: None,
            })
        })
    }

    fn upload<'a>(
        &'a self,
        req: UploadRequest<'a>,
        on_progress: ProgressCb<'a>,
        control: ControlCb<'a>,
    ) -> BoxFuture<'a, Result<UploadedFile, CloudError>> {
        Box::pin(async move {
            match control() {
                ControlSignal::Pause => return Err(CloudError::Paused),
                ControlSignal::Cancel => return Err(CloudError::Cancelled),
                ControlSignal::Continue => {}
            }

            let meta = tokio::fs::metadata(req.local_path)
                .await
                .map_err(|_| CloudError::LocalMissing)?;
            let total_size = meta.len();
            let full_path = self.remote_full_path(req.remote_path);

            if let Some(existing) = self.find_existing(&full_path, req.local_path, total_size).await? {
                on_progress(total_size);
                return Ok(existing);
            }

            #[derive(Deserialize)]
            struct FileMeta {
                id: String,
                size: Option<u64>,
                content_hash: Option<String>,
            }

            if total_size <= DROPBOX_SIMPLE_MAX {
                let bytes = tokio::fs::read(req.local_path)
                    .await
                    .map_err(|_| CloudError::LocalMissing)?;
                let arg = json_escape_ascii(
                    &serde_json::json!({
                        "path": full_path,
                        "mode": "overwrite",
                        "autorename": false,
                        "mute": true
                    })
                    .to_string(),
                );
                let url = format!("{}/files/upload", self.endpoints.content_base);
                on_progress(0);
                let resp = self
                    .send_with_auth(|tok| {
                        self.http
                            .post(&url)
                            .bearer_auth(tok)
                            .header("Dropbox-API-Arg", &arg)
                            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                            .body(bytes.clone())
                    })
                    .await?;
                let st = resp.status();
                let text = resp.text().await.unwrap_or_default();
                if !st.is_success() {
                    return Err(map_dropbox_error(st, &text));
                }
                let done: FileMeta = serde_json::from_str(&text)
                    .map_err(|e| CloudError::Other(format!("解析 Dropbox 上传响应失败：{e}")))?;
                on_progress(total_size);
                return Ok(UploadedFile {
                    id: done.id,
                    checksum: done.content_hash,
                    size: done.size.unwrap_or(total_size),
                    deduplicated: false,
                    root_folder_id: None,
                });
            }

            // 大文件：upload_session start -> append_v2 -> finish
            #[derive(Deserialize)]
            struct StartResp {
                session_id: String,
            }

            let mut file = tokio::fs::File::open(req.local_path)
                .await
                .map_err(|_| CloudError::LocalMissing)?;
            let mut buf = vec![0u8; DROPBOX_CHUNK_SIZE];
            let mut offset = 0u64;
            let mut session_id: Option<String> = None;

            loop {
                match control() {
                    ControlSignal::Pause => return Err(CloudError::Paused),
                    ControlSignal::Cancel => return Err(CloudError::Cancelled),
                    ControlSignal::Continue => {}
                }

                let mut read_len = 0usize;
                while read_len < buf.len() {
                    let n = file
                        .read(&mut buf[read_len..])
                        .await
                        .map_err(|e| CloudError::Other(format!("读取本地文件失败：{e}")))?;
                    if n == 0 {
                        break;
                    }
                    read_len += n;
                }
                if read_len == 0 {
                    break;
                }
                let chunk = buf[..read_len].to_vec();
                let is_last = offset + read_len as u64 >= total_size;

                if session_id.is_none() {
                    let url = format!("{}/files/upload_session/start", self.endpoints.content_base);
                    let arg = json_escape_ascii(&serde_json::json!({ "close": is_last }).to_string());
                    let resp = self
                        .send_with_auth(|tok| {
                            self.http
                                .post(&url)
                                .bearer_auth(tok)
                                .header("Dropbox-API-Arg", &arg)
                                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                                .body(chunk.clone())
                        })
                        .await?;
                    let st = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    if !st.is_success() {
                        return Err(map_dropbox_error(st, &text));
                    }
                    let start: StartResp = serde_json::from_str(&text)
                        .map_err(|e| CloudError::Other(format!("解析 Dropbox session start 失败：{e}")))?;
                    session_id = Some(start.session_id);
                    offset += read_len as u64;
                    on_progress(offset);
                } else {
                    let sid = session_id.as_deref().unwrap();
                    let url = format!("{}/files/upload_session/append_v2", self.endpoints.content_base);
                    let arg = json_escape_ascii(
                        &serde_json::json!({
                            "cursor": { "session_id": sid, "offset": offset },
                            "close": is_last
                        })
                        .to_string(),
                    );
                    let resp = self
                        .send_with_auth(|tok| {
                            self.http
                                .post(&url)
                                .bearer_auth(tok)
                                .header("Dropbox-API-Arg", &arg)
                                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                                .body(chunk.clone())
                        })
                        .await?;
                    let st = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    if !st.is_success() {
                        return Err(map_dropbox_error(st, &text));
                    }
                    offset += read_len as u64;
                    on_progress(offset);
                }
            }

            let sid = session_id.ok_or_else(|| CloudError::Other("Dropbox upload_session 未初始化".into()))?;
            let finish_url = format!("{}/files/upload_session/finish", self.endpoints.content_base);
            let arg = json_escape_ascii(
                &serde_json::json!({
                    "cursor": { "session_id": sid, "offset": offset },
                    "commit": {
                        "path": full_path,
                        "mode": "overwrite",
                        "autorename": false,
                        "mute": true
                    }
                })
                .to_string(),
            );
            let resp = self
                .send_with_auth(|tok| {
                    self.http
                        .post(&finish_url)
                        .bearer_auth(tok)
                        .header("Dropbox-API-Arg", &arg)
                        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                })
                .await?;
            let st = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if !st.is_success() {
                return Err(map_dropbox_error(st, &text));
            }
            let done: FileMeta = serde_json::from_str(&text)
                .map_err(|e| CloudError::Other(format!("解析 Dropbox session finish 失败：{e}")))?;
            on_progress(total_size);
            Ok(UploadedFile {
                id: done.id,
                checksum: done.content_hash,
                size: done.size.unwrap_or(total_size),
                deduplicated: false,
                root_folder_id: None,
            })
        })
    }

    fn clear_caches(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            *self.token_cache.lock().await = None;
        })
    }
}

fn map_dropbox_error(status: StatusCode, body: &str) -> CloudError {
    if status == StatusCode::UNAUTHORIZED || body.contains("invalid_access_token") || body.contains("expired_access_token") {
        return CloudError::AuthRequired("Dropbox 授权已失效，请重新连接".into());
    }
    if body.contains("insufficient_space") {
        return CloudError::QuotaExceeded;
    }
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        return CloudError::Transient(format!("Dropbox 服务繁忙（HTTP {status}）"));
    }
    CloudError::Other(format!("Dropbox 请求失败（HTTP {status}）：{}", body.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::auth::DefaultTokenStore;
    use crate::progress::unix_now;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn dropbox_about_and_upload_against_mock() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = req.lines().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("");

                let (status, json) = match path {
                    "/2/users/get_current_account" => {
                        ("200 OK", r#"{"email":"photo@example.com","name":{"display_name":"Bob"}}"#)
                    }
                    "/2/users/get_space_usage" => {
                        ("200 OK", r#"{"used":500,"allocation":{"allocated":2147483648}}"#)
                    }
                    "/2/files/get_metadata" => {
                        ("409 Conflict", r#"{"error_summary":"path/not_found/"}"#)
                    }
                    "/2/files/upload" => {
                        ("200 OK", r#"{"id":"id:dbx-1","size":11,"content_hash":"abcd"}"#)
                    }
                    _ => ("404 Not Found", "{}"),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                    json.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
                let _ = sock.shutdown().await;
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DefaultTokenStore::file_only(dir.path().join("dbx-tok.json")));
        store
            .save(&TokenData {
                access_token: "dbx-access".into(),
                refresh_token: Some("dbx-refresh".into()),
                expires_at: unix_now() + 3600,
                scope: None,
            })
            .unwrap();

        let cfg = DropboxConfig {
            enabled: true,
            root_folder: "Offload".into(),
            client_id: Some("dbx-key".into()),
            ..Default::default()
        };
        let ep = DropboxEndpoints {
            api_base: format!("http://{addr}/2"),
            content_base: format!("http://{addr}/2"),
            oauth: DropboxEndpoints::default().oauth,
        };
        let provider = DropboxProvider::with_endpoints(crate::cloud::build_http_client().unwrap(), &cfg, store, ep);

        let about = provider.about().await.unwrap();
        assert_eq!(about.email.as_deref(), Some("photo@example.com"));
        assert_eq!(about.quota_limit, Some(2147483648));

        let file = dir.path().join("IMG.JPG");
        std::fs::write(&file, b"hello dbx!!").unwrap();
        let uploaded = provider
            .upload(
                UploadRequest { local_path: &file, remote_path: "2026/IMG.JPG", file_size: 11 },
                &|_| {},
                &|| ControlSignal::Continue,
            )
            .await
            .unwrap();
        assert_eq!(uploaded.id, "id:dbx-1");
        assert_eq!(uploaded.checksum.as_deref(), Some("abcd"));
        server.await.unwrap();
    }
}
