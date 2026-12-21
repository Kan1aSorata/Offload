//! OneDrive (Microsoft Graph API v1.0) 云端 Provider。
//!
//! 特性：
//! - 标准 OAuth 2.0 + PKCE（纯桌面端 Public Client，无需 Client Secret）
//! - 支持 `Files.ReadWrite.AppFolder` 沙箱目录（默认）或根目录子文件夹
//! - 自动 Token 刷新与 401 重试
//! - 远端文件元信息 + 大小/SHA-1 去重
//! - 小文件（<= 4 MiB）直接 `PUT .../content`；大文件（> 4 MiB）使用 `createUploadSession` 按 5 MiB（320 KiB × 16）分片上传

use std::sync::Arc;
use std::time::Duration;

use reqwest::StatusCode;
use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::sync::Mutex;

use crate::cloud::auth::{
    refresh_access_token, OAuthCredentials, OAuthEndpoints, OAuthFlowConfig, TokenData, TokenStore,
};
use crate::cloud::crypto::file_sha1_hex_upper;
use crate::cloud::error::{CloudError, ControlSignal};
use crate::cloud::types::{CloudAbout, CloudProviderId, UploadedFile};
use crate::cloud::{
    mime_type_for, percent_encode_path_segments, BoxFuture, CloudProvider, ControlCb, ProgressCb, UploadRequest,
};
use crate::config::OneDriveConfig;

pub const ONEDRIVE_SIMPLE_MAX: u64 = 4 * 1024 * 1024;
/// Microsoft Graph Upload Session 要求分片大小必须是 320 KiB 的整数倍（此处 16 × 320 KiB = 5 MiB）
pub const ONEDRIVE_CHUNK_SIZE: usize = 16 * 320 * 1024;

pub const ONEDRIVE_APP_FOLDER_SCOPE: &str = "Files.ReadWrite.AppFolder offline_access User.Read";
pub const ONEDRIVE_FULL_SCOPE: &str = "Files.ReadWrite offline_access User.Read";

#[derive(Debug, Clone)]
pub struct OneDriveEndpoints {
    pub graph_base: String,
    pub oauth: OAuthEndpoints,
}

impl OneDriveEndpoints {
    pub fn for_tenant(tenant: &str) -> Self {
        let t = tenant.trim();
        let tenant = if t.is_empty() { "common" } else { t };
        Self {
            graph_base: "https://graph.microsoft.com/v1.0".into(),
            oauth: OAuthEndpoints {
                auth_url: format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize"),
                token_url: format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"),
                revoke_url: None,
            },
        }
    }
}

pub fn oauth_flow(cfg: &OneDriveConfig) -> OAuthFlowConfig {
    let ep = OneDriveEndpoints::for_tenant(cfg.effective_tenant());
    OAuthFlowConfig {
        provider_name: "OneDrive".into(),
        endpoints: ep.oauth,
        scope: if cfg.use_app_folder {
            ONEDRIVE_APP_FOLDER_SCOPE.into()
        } else {
            ONEDRIVE_FULL_SCOPE.into()
        },
        use_pkce: true,
        token_json_body: false,
        extra_auth_params: vec![("prompt".into(), "select_account".into())],
        callback_path: "/oauth2/callback".into(),
        preferred_port: 0,
    }
}

pub struct OneDriveProvider {
    http: reqwest::Client,
    endpoints: OneDriveEndpoints,
    creds: Option<OAuthCredentials>,
    token_store: Arc<dyn TokenStore>,
    token_cache: Mutex<Option<TokenData>>,
    use_app_folder: bool,
    root_folder: String,
}

impl OneDriveProvider {
    pub fn from_config(
        http: reqwest::Client,
        cfg: &OneDriveConfig,
        token_store: Arc<dyn TokenStore>,
    ) -> Self {
        Self::with_endpoints(
            http,
            cfg,
            token_store,
            OneDriveEndpoints::for_tenant(cfg.effective_tenant()),
        )
    }

    pub fn with_endpoints(
        http: reqwest::Client,
        cfg: &OneDriveConfig,
        token_store: Arc<dyn TokenStore>,
        endpoints: OneDriveEndpoints,
    ) -> Self {
        let creds = cfg.effective_client_id().map(|id| OAuthCredentials {
            client_id: id.to_string(),
            client_secret: None,
        });
        Self {
            http,
            endpoints,
            creds,
            token_store,
            token_cache: Mutex::new(None),
            use_app_folder: cfg.use_app_folder,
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
            return Err(CloudError::AuthRequired("尚未连接 OneDrive 账号".into()));
        };
        if !force_refresh && !current.is_expired() {
            return Ok(current.access_token);
        }
        let Some(refresh_tok) = current.refresh_token.as_deref() else {
            return Err(CloudError::AuthRequired("缺少 refresh_token，请重新连接 OneDrive".into()));
        };
        let Some(creds) = self.creds.as_ref() else {
            return Err(CloudError::AuthRequired("未配置 OneDrive Client ID".into()));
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
                if msg.contains("invalid_grant") || msg.contains("AADSTS") {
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
                .map_err(|e| CloudError::Transient(format!("OneDrive 网络请求失败：{e}")))?;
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
        Err(CloudError::Transient("OneDrive 请求重试耗尽".into()))
    }

    fn item_colon_url(&self, remote_path: &str) -> String {
        let rel = remote_path.trim_matches('/');
        let full = if self.root_folder.is_empty() {
            rel.to_string()
        } else {
            format!("{}/{rel}", self.root_folder)
        };
        let encoded = percent_encode_path_segments(&full);
        let root_seg = if self.use_app_folder { "special/approot" } else { "root" };
        format!("{}/me/drive/{root_seg}:/{encoded}:", self.endpoints.graph_base)
    }

    async fn find_existing(&self, item_url: &str, local_path: &std::path::Path, size: u64) -> Result<Option<UploadedFile>, CloudError> {
        #[derive(Deserialize)]
        struct Hashes {
            #[serde(rename = "sha1Hash")]
            sha1_hash: Option<String>,
            #[serde(rename = "sha256Hash")]
            sha256_hash: Option<String>,
        }
        #[derive(Deserialize)]
        struct FileFacet {
            hashes: Option<Hashes>,
        }
        #[derive(Deserialize)]
        struct Item {
            id: String,
            size: Option<u64>,
            file: Option<FileFacet>,
        }

        let resp = self
            .send_with_auth(|tok| {
                self.http
                    .get(item_url)
                    .bearer_auth(tok)
                    .query(&[("$select", "id,size,file")])
            })
            .await?;

        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Ok(None);
        }
        let Ok(item) = resp.json::<Item>().await else {
            return Ok(None);
        };
        if item.size != Some(size) {
            return Ok(None);
        }
        if let Some(remote_sha1) = item.file.as_ref().and_then(|f| f.hashes.as_ref()).and_then(|h| h.sha1_hash.as_deref()) {
            if let Ok(local_sha1) = file_sha1_hex_upper(local_path).await {
                if local_sha1.eq_ignore_ascii_case(remote_sha1) {
                    return Ok(Some(UploadedFile {
                        id: item.id,
                        checksum: Some(local_sha1),
                        size,
                        deduplicated: true,
                        root_folder_id: None,
                    }));
                }
                return Ok(None);
            }
        }
        let remote_hash = item
            .file
            .and_then(|f| f.hashes)
            .and_then(|h| h.sha256_hash.or(h.sha1_hash));
        Ok(Some(UploadedFile {
            id: item.id,
            checksum: remote_hash,
            size,
            deduplicated: true,
            root_folder_id: None,
        }))
    }
}

impl CloudProvider for OneDriveProvider {
    fn id(&self) -> CloudProviderId {
        CloudProviderId::OneDrive
    }

    fn about(&self) -> BoxFuture<'_, Result<CloudAbout, CloudError>> {
        Box::pin(async move {
            #[derive(Deserialize)]
            struct User {
                #[serde(rename = "displayName")]
                display_name: Option<String>,
                email: Option<String>,
            }
            #[derive(Deserialize)]
            struct Owner {
                user: Option<User>,
            }
            #[derive(Deserialize)]
            struct Quota {
                total: Option<u64>,
                used: Option<u64>,
            }
            #[derive(Deserialize)]
            struct DriveResp {
                owner: Option<Owner>,
                quota: Option<Quota>,
            }
            #[derive(Deserialize)]
            struct MeResp {
                #[serde(rename = "displayName")]
                display_name: Option<String>,
                mail: Option<String>,
                #[serde(rename = "userPrincipalName")]
                upn: Option<String>,
            }

            let drive_url = format!("{}/me/drive", self.endpoints.graph_base);
            let resp = self
                .send_with_auth(|tok| self.http.get(&drive_url).bearer_auth(tok))
                .await?;
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(map_graph_error(status, &body));
            }
            let drive: DriveResp = serde_json::from_str(&body)
                .map_err(|e| CloudError::Other(format!("解析 OneDrive 配额响应失败：{e}")))?;

            let mut email = drive.owner.as_ref().and_then(|o| o.user.as_ref()).and_then(|u| u.email.clone());
            let mut display_name = drive
                .owner
                .as_ref()
                .and_then(|o| o.user.as_ref())
                .and_then(|u| u.display_name.clone());

            // 补充拉取 /me 获取邮箱
            if email.is_none() {
                let me_url = format!("{}/me", self.endpoints.graph_base);
                if let Ok(me_resp) = self
                    .send_with_auth(|tok| {
                        self.http
                            .get(&me_url)
                            .bearer_auth(tok)
                            .query(&[("$select", "displayName,mail,userPrincipalName")])
                    })
                    .await
                {
                    if me_resp.status().is_success() {
                        if let Ok(me) = me_resp.json::<MeResp>().await {
                            email = me.mail.or(me.upn);
                            if display_name.is_none() {
                                display_name = me.display_name;
                            }
                        }
                    }
                }
            }

            Ok(CloudAbout {
                email,
                display_name,
                quota_limit: drive.quota.as_ref().and_then(|q| q.total),
                quota_usage: drive.quota.as_ref().and_then(|q| q.used),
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
            let item_url = self.item_colon_url(req.remote_path);

            if let Some(existing) = self.find_existing(&item_url, req.local_path, total_size).await? {
                on_progress(total_size);
                return Ok(existing);
            }

            #[derive(Deserialize)]
            struct ItemDone {
                id: String,
                size: Option<u64>,
            }

            if total_size <= ONEDRIVE_SIMPLE_MAX {
                let bytes = tokio::fs::read(req.local_path)
                    .await
                    .map_err(|_| CloudError::LocalMissing)?;
                let mime = mime_type_for(req.local_path);
                let content_url = format!("{item_url}/content");
                on_progress(0);
                let resp = self
                    .send_with_auth(|tok| {
                        self.http
                            .put(&content_url)
                            .bearer_auth(tok)
                            .header(reqwest::header::CONTENT_TYPE, mime)
                            .body(bytes.clone())
                    })
                    .await?;
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                if !status.is_success() {
                    return Err(map_graph_error(status, &body));
                }
                let done: ItemDone = serde_json::from_str(&body)
                    .map_err(|e| CloudError::Other(format!("解析 OneDrive 上传结果失败：{e}")))?;
                on_progress(total_size);
                return Ok(UploadedFile {
                    id: done.id,
                    checksum: None,
                    size: done.size.unwrap_or(total_size),
                    deduplicated: false,
                    root_folder_id: None,
                });
            }

            // 大文件：Upload Session 分片上传
            #[derive(Deserialize)]
            struct SessionResp {
                #[serde(rename = "uploadUrl")]
                upload_url: String,
            }

            let session_url = format!("{item_url}/createUploadSession");
            let session_body = serde_json::json!({
                "item": {
                    "@microsoft.graph.conflictBehavior": "replace"
                }
            });
            let sess_resp = self
                .send_with_auth(|tok| self.http.post(&session_url).bearer_auth(tok).json(&session_body))
                .await?;
            let sess_status = sess_resp.status();
            let sess_text = sess_resp.text().await.unwrap_or_default();
            if !sess_status.is_success() {
                return Err(map_graph_error(sess_status, &sess_text));
            }
            let session: SessionResp = serde_json::from_str(&sess_text)
                .map_err(|e| CloudError::Other(format!("解析 OneDrive UploadSession 失败：{e}")))?;

            let mut file = tokio::fs::File::open(req.local_path)
                .await
                .map_err(|_| CloudError::LocalMissing)?;
            let mut offset = 0u64;
            let mut buf = vec![0u8; ONEDRIVE_CHUNK_SIZE];

            loop {
                match control() {
                    ControlSignal::Pause => return Err(CloudError::Paused),
                    ControlSignal::Cancel => {
                        let _ = self.http.delete(&session.upload_url).send().await;
                        return Err(CloudError::Cancelled);
                    }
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

                let end = offset + read_len as u64 - 1;
                let range = format!("bytes {offset}-{end}/{total_size}");
                // 注意：Graph 预签名 uploadUrl 不能携带 Authorization 头
                let resp = self
                    .http
                    .put(&session.upload_url)
                    .header(reqwest::header::CONTENT_LENGTH, read_len)
                    .header(reqwest::header::CONTENT_RANGE, &range)
                    .body(buf[..read_len].to_vec())
                    .send()
                    .await
                    .map_err(|e| CloudError::Transient(format!("OneDrive 分片上传失败：{e}")))?;

                let st = resp.status();
                let body = resp.text().await.unwrap_or_default();
                offset += read_len as u64;
                on_progress(offset);

                if st == StatusCode::ACCEPTED {
                    continue;
                }
                if st == StatusCode::OK || st == StatusCode::CREATED {
                    let done: ItemDone = serde_json::from_str(&body)
                        .map_err(|e| CloudError::Other(format!("解析 OneDrive 分片完成结果失败：{e}")))?;
                    return Ok(UploadedFile {
                        id: done.id,
                        checksum: None,
                        size: done.size.unwrap_or(total_size),
                        deduplicated: false,
                        root_folder_id: None,
                    });
                }
                return Err(map_graph_error(st, &body));
            }

            Err(CloudError::Other("OneDrive 分片上传提前结束".into()))
        })
    }

    fn clear_caches(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            *self.token_cache.lock().await = None;
        })
    }
}

fn map_graph_error(status: StatusCode, body: &str) -> CloudError {
    if status == StatusCode::UNAUTHORIZED {
        return CloudError::AuthRequired("OneDrive 授权已失效，请重新连接".into());
    }
    if status == StatusCode::INSUFFICIENT_STORAGE || body.contains("quotaLimitReached") {
        return CloudError::QuotaExceeded;
    }
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        return CloudError::Transient(format!("OneDrive 服务繁忙（HTTP {status}）"));
    }
    CloudError::Other(format!("OneDrive 请求失败（HTTP {status}）：{}", body.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::auth::DefaultTokenStore;
    use crate::progress::unix_now;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn onedrive_about_and_simple_upload_against_mock() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = req.lines().next().unwrap_or("");
                let method = first.split_whitespace().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("");

                let (status, json) = if path.starts_with("/v1.0/me/drive/special/approot:") && method == "GET" {
                    ("404 Not Found", r#"{"error":{"code":"itemNotFound"}}"#)
                } else if path.ends_with("/content") && method == "PUT" {
                    ("201 Created", r#"{"id":"od-item-1","size":12}"#)
                } else if path == "/v1.0/me/drive" {
                    ("200 OK", r#"{"owner":{"user":{"displayName":"Alice"}},"quota":{"total":1099511627776,"used":1024}}"#)
                } else {
                    ("200 OK", r#"{"displayName":"Alice","mail":"alice@outlook.com"}"#)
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
        let store = Arc::new(DefaultTokenStore::file_only(dir.path().join("od-tok.json")));
        store
            .save(&TokenData {
                access_token: "od-access".into(),
                refresh_token: Some("od-refresh".into()),
                expires_at: unix_now() + 3600,
                scope: None,
            })
            .unwrap();

        let cfg = OneDriveConfig {
            enabled: true,
            use_app_folder: true,
            root_folder: "Offload".into(),
            client_id: Some("test-client".into()),
            ..Default::default()
        };
        let ep = OneDriveEndpoints {
            graph_base: format!("http://{addr}/v1.0"),
            oauth: OneDriveEndpoints::for_tenant("common").oauth,
        };
        let provider = OneDriveProvider::with_endpoints(crate::cloud::build_http_client().unwrap(), &cfg, store, ep);

        let about = provider.about().await.unwrap();
        assert_eq!(about.email.as_deref(), Some("alice@outlook.com"));
        assert_eq!(about.quota_limit, Some(1099511627776));

        let file = dir.path().join("IMG.JPG");
        std::fs::write(&file, b"hello onedrv").unwrap();
        let uploaded = provider
            .upload(
                UploadRequest { local_path: &file, remote_path: "2026/IMG.JPG", file_size: 12 },
                &|_| {},
                &|| ControlSignal::Continue,
            )
            .await
            .unwrap();
        assert_eq!(uploaded.id, "od-item-1");
        server.await.unwrap();
    }
}
