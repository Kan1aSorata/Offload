//! 阿里云盘 OpenAPI Provider（OAuth 2.0 + SHA-1 秒传 + 预签名多片直传）。
//!
//! 官方流程：
//! 1. 查询 `getDriveInfo` 获取 `backup_drive_id` / `resource_drive_id` 与空间配额
//! 2. 逐级创建/复用目录（带内存缓存）
//! 3. `adrive/v1.0/openFile/create` 携带 `content_hash`（SHA-1 大写）与 `part_info_list`；
//!    若 `rapid_upload == true` 则秒传完成；否则逐片 `PUT` 到返回的分片 `upload_url`
//! 4. `adrive/v1.0/openFile/complete` 合并完成

use std::collections::HashMap;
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
use crate::cloud::{split_remote_path, BoxFuture, CloudProvider, ControlCb, ProgressCb, UploadRequest};
use crate::config::{AliyunDriveConfig, AliyunDriveSpace};

/// 阿里云盘分片大小：10 MiB（单文件最多 10000 片，支持百 GB 级大视频）
pub const ALIYUN_PART_SIZE: usize = 10 * 1024 * 1024;
pub const ALIYUN_SCOPE: &str = "user:base,file:all:read,file:all:write";

#[derive(Debug, Clone)]
pub struct AliyunDriveEndpoints {
    pub api_base: String,
    pub oauth: OAuthEndpoints,
}

impl Default for AliyunDriveEndpoints {
    fn default() -> Self {
        Self {
            api_base: "https://openapi.alipan.com".into(),
            oauth: OAuthEndpoints {
                auth_url: "https://openapi.alipan.com/oauth/authorize".into(),
                token_url: "https://openapi.alipan.com/oauth/access_token".into(),
                revoke_url: None,
            },
        }
    }
}

pub fn oauth_flow() -> OAuthFlowConfig {
    let ep = AliyunDriveEndpoints::default();
    OAuthFlowConfig {
        provider_name: "阿里云盘".into(),
        endpoints: ep.oauth,
        scope: ALIYUN_SCOPE.into(),
        use_pkce: true,
        token_json_body: true,
        extra_auth_params: vec![("relogin".into(), "true".into())],
        callback_path: "/oauth2/callback".into(),
        preferred_port: 0,
    }
}

pub struct AliyunDriveProvider {
    http: reqwest::Client,
    endpoints: AliyunDriveEndpoints,
    creds: Option<OAuthCredentials>,
    token_store: Arc<dyn TokenStore>,
    token_cache: Mutex<Option<TokenData>>,
    drive_space: AliyunDriveSpace,
    drive_id_cache: Mutex<Option<String>>,
    root_folder: String,
    folder_cache: Mutex<HashMap<(String, String), String>>,
}

impl AliyunDriveProvider {
    pub fn from_config(
        http: reqwest::Client,
        cfg: &AliyunDriveConfig,
        token_store: Arc<dyn TokenStore>,
    ) -> Self {
        Self::with_endpoints(http, cfg, token_store, AliyunDriveEndpoints::default())
    }

    pub fn with_endpoints(
        http: reqwest::Client,
        cfg: &AliyunDriveConfig,
        token_store: Arc<dyn TokenStore>,
        endpoints: AliyunDriveEndpoints,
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
            drive_space: cfg.drive_space,
            drive_id_cache: Mutex::new(cfg.drive_id.clone()),
            root_folder: cfg.effective_root_folder().to_string(),
            folder_cache: Mutex::new(HashMap::new()),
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
            return Err(CloudError::AuthRequired("尚未连接阿里云盘账号".into()));
        };
        if !force_refresh && !current.is_expired() {
            return Ok(current.access_token);
        }
        let Some(refresh_tok) = current.refresh_token.as_deref() else {
            return Err(CloudError::AuthRequired("缺少 refresh_token，请重新连接阿里云盘".into()));
        };
        let Some(creds) = self.creds.as_ref() else {
            return Err(CloudError::AuthRequired("未配置阿里云盘 App ID".into()));
        };
        match refresh_access_token(&self.http, creds, &self.endpoints.oauth, refresh_tok, true).await {
            Ok(new_tok) => {
                let _ = self.token_store.save(&new_tok);
                let access = new_tok.access_token.clone();
                *guard = Some(new_tok);
                Ok(access)
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("invalid_grant") || msg.contains("InvalidRefreshToken") {
                    Err(CloudError::AuthRequired(msg))
                } else {
                    Err(CloudError::Transient(msg))
                }
            }
        }
    }

    async fn post_json(&self, path: &str, body: &serde_json::Value) -> Result<reqwest::Response, CloudError> {
        let url = format!("{}{path}", self.endpoints.api_base);
        let mut tok = self.valid_access_token(false).await?;
        for attempt in 0..=2u32 {
            let resp = self
                .http
                .post(&url)
                .bearer_auth(&tok)
                .json(body)
                .send()
                .await
                .map_err(|e| CloudError::Transient(format!("阿里云盘请求失败：{e}")))?;
            if resp.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
                tok = self.valid_access_token(true).await?;
                continue;
            }
            if (resp.status() == StatusCode::TOO_MANY_REQUESTS || resp.status().is_server_error()) && attempt < 2 {
                tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                continue;
            }
            return Ok(resp);
        }
        Err(CloudError::Transient("阿里云盘请求重试耗尽".into()))
    }

    async fn resolve_drive_id(&self) -> Result<String, CloudError> {
        {
            let g = self.drive_id_cache.lock().await;
            if let Some(id) = g.as_ref().filter(|s| !s.is_empty()) {
                return Ok(id.clone());
            }
        }
        #[derive(Deserialize)]
        struct DriveInfo {
            default_drive_id: Option<String>,
            backup_drive_id: Option<String>,
            resource_drive_id: Option<String>,
        }
        let resp = self
            .post_json("/adrive/v1.0/user/getDriveInfo", &serde_json::json!({}))
            .await?;
        let st = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !st.is_success() {
            return Err(map_aliyun_error(st, &text));
        }
        let info: DriveInfo = serde_json::from_str(&text)
            .map_err(|e| CloudError::Other(format!("解析阿里云盘 DriveInfo 失败：{e}")))?;
        let chosen = match self.drive_space {
            AliyunDriveSpace::Backup => info.backup_drive_id.or(info.default_drive_id),
            AliyunDriveSpace::Resource => info.resource_drive_id.or(info.default_drive_id),
        }
        .ok_or_else(|| CloudError::Other("阿里云盘响应中缺少 drive_id".into()))?;
        *self.drive_id_cache.lock().await = Some(chosen.clone());
        Ok(chosen)
    }

    async fn ensure_folder(&self, drive_id: &str, parent_id: &str, name: &str) -> Result<String, CloudError> {
        let key = (parent_id.to_string(), name.to_string());
        if let Some(id) = self.folder_cache.lock().await.get(&key).cloned() {
            return Ok(id);
        }

        #[derive(Deserialize)]
        struct CreateFolderResp {
            file_id: String,
        }

        // check_name_mode = "refuse" 时，若目录已存在 OpenAPI 会直接返回已有目录的 file_id
        let resp = self
            .post_json(
                "/adrive/v1.0/openFile/create",
                &serde_json::json!({
                    "drive_id": drive_id,
                    "parent_file_id": parent_id,
                    "name": name,
                    "type": "folder",
                    "check_name_mode": "refuse"
                }),
            )
            .await?;
        let st = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !st.is_success() {
            return Err(map_aliyun_error(st, &text));
        }
        let parsed: CreateFolderResp = serde_json::from_str(&text)
            .map_err(|e| CloudError::Other(format!("解析阿里云盘目录响应失败：{e}")))?;
        self.folder_cache.lock().await.insert(key, parsed.file_id.clone());
        Ok(parsed.file_id)
    }

    async fn ensure_folder_path(&self, drive_id: &str, sub_dirs: &[String]) -> Result<(String, String), CloudError> {
        let mut cur = "root".to_string();
        let mut root_id = String::new();
        for (idx, seg) in self.root_folder.split('/').filter(|s| !s.is_empty()).enumerate() {
            cur = self.ensure_folder(drive_id, &cur, seg).await?;
            if idx == 0 {
                root_id = cur.clone();
            }
        }
        if root_id.is_empty() {
            root_id = cur.clone();
        }
        for dir in sub_dirs {
            cur = self.ensure_folder(drive_id, &cur, dir).await?;
        }
        Ok((root_id, cur))
    }
}

impl CloudProvider for AliyunDriveProvider {
    fn id(&self) -> CloudProviderId {
        CloudProviderId::AliyunDrive
    }

    fn about(&self) -> BoxFuture<'_, Result<CloudAbout, CloudError>> {
        Box::pin(async move {
            #[derive(Deserialize)]
            struct DriveInfo {
                name: Option<String>,
                nick_name: Option<String>,
                default_drive_id: Option<String>,
                backup_drive_id: Option<String>,
                resource_drive_id: Option<String>,
            }
            #[derive(Deserialize)]
            struct SpaceInner {
                used_size: Option<u64>,
                total_size: Option<u64>,
            }
            #[derive(Deserialize)]
            struct SpaceResp {
                personal_space_info: Option<SpaceInner>,
            }

            let resp = self
                .post_json("/adrive/v1.0/user/getDriveInfo", &serde_json::json!({}))
                .await?;
            let st = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if !st.is_success() {
                return Err(map_aliyun_error(st, &text));
            }
            let info: DriveInfo = serde_json::from_str(&text)
                .map_err(|e| CloudError::Other(format!("解析阿里云盘用户信息失败：{e}")))?;

            let drive_id = match self.drive_space {
                AliyunDriveSpace::Backup => info.backup_drive_id.or(info.default_drive_id),
                AliyunDriveSpace::Resource => info.resource_drive_id.or(info.default_drive_id),
            };
            if let Some(id) = drive_id.clone() {
                *self.drive_id_cache.lock().await = Some(id);
            }

            let mut quota_limit = None;
            let mut quota_usage = None;
            if let Ok(sr) = self
                .post_json("/adrive/v1.0/user/getSpaceInfo", &serde_json::json!({}))
                .await
            {
                if sr.status().is_success() {
                    if let Ok(space) = sr.json::<SpaceResp>().await {
                        if let Some(p) = space.personal_space_info {
                            quota_limit = p.total_size;
                            quota_usage = p.used_size;
                        }
                    }
                }
            }

            let display_name = info
                .nick_name
                .filter(|s| !s.is_empty())
                .or(info.name);
            let extra = drive_id.map(|id| serde_json::json!({ "drive_id": id }));

            Ok(CloudAbout {
                email: None,
                display_name,
                quota_limit,
                quota_usage,
                extra,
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

            let drive_id = self.resolve_drive_id().await?;
            let fallback_name = req
                .local_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| req.remote_path.to_string());
            let (sub_dirs, remote_name) = split_remote_path(req.remote_path, &fallback_name);
            let (root_id, parent_id) = self.ensure_folder_path(&drive_id, &sub_dirs).await?;

            // 计算整文件 SHA-1（用于秒传探测与完整性校验）
            let sha1 = file_sha1_hex_upper(req.local_path)
                .await
                .map_err(|_| CloudError::LocalMissing)?;

            let part_count = ((total_size + ALIYUN_PART_SIZE as u64 - 1) / ALIYUN_PART_SIZE as u64).max(1) as usize;
            let part_info_list: Vec<serde_json::Value> = (1..=part_count)
                .map(|i| serde_json::json!({ "part_number": i }))
                .collect();

            #[derive(Deserialize)]
            struct PartInfo {
                part_number: usize,
                upload_url: String,
            }
            #[derive(Deserialize)]
            struct CreateFileResp {
                file_id: String,
                #[serde(default)]
                upload_id: Option<String>,
                #[serde(default)]
                rapid_upload: bool,
                #[serde(default)]
                exist: bool,
                #[serde(default)]
                part_info_list: Vec<PartInfo>,
            }

            let create_resp = self
                .post_json(
                    "/adrive/v1.0/openFile/create",
                    &serde_json::json!({
                        "drive_id": drive_id,
                        "parent_file_id": parent_id,
                        "name": remote_name,
                        "type": "file",
                        "check_name_mode": "overwrite",
                        "size": total_size,
                        "content_hash": sha1,
                        "content_hash_name": "sha1",
                        "part_info_list": part_info_list
                    }),
                )
                .await?;
            let st = create_resp.status();
            let text = create_resp.text().await.unwrap_or_default();
            if !st.is_success() {
                return Err(map_aliyun_error(st, &text));
            }
            let created: CreateFileResp = serde_json::from_str(&text)
                .map_err(|e| CloudError::Other(format!("解析阿里云盘 create 响应失败：{e}")))?;

            if created.rapid_upload || created.exist {
                on_progress(total_size);
                return Ok(UploadedFile {
                    id: created.file_id,
                    checksum: Some(sha1),
                    size: total_size,
                    deduplicated: true,
                    root_folder_id: Some(root_id),
                });
            }

            let upload_id = created
                .upload_id
                .filter(|s| !s.is_empty())
                .ok_or_else(|| CloudError::Other(format!("阿里云盘 create 缺少 upload_id：{text}")))?;

            // 逐片 PUT 到预签名 upload_url
            let mut file = tokio::fs::File::open(req.local_path)
                .await
                .map_err(|_| CloudError::LocalMissing)?;
            let mut uploaded_bytes = 0u64;
            let mut buf = vec![0u8; ALIYUN_PART_SIZE];

            let mut parts = created.part_info_list;
            parts.sort_by_key(|p| p.part_number);
            for part in parts {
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

                // 预签名 OSS URL 不带 Authorization 头
                let put_resp = self
                    .http
                    .put(&part.upload_url)
                    .header(reqwest::header::CONTENT_LENGTH, read_len)
                    .body(buf[..read_len].to_vec())
                    .send()
                    .await
                    .map_err(|e| CloudError::Transient(format!("阿里云盘分片 {} 上传失败：{e}", part.part_number)))?;
                if !put_resp.status().is_success() {
                    let pst = put_resp.status();
                    let pbody = put_resp.text().await.unwrap_or_default();
                    return Err(CloudError::Transient(format!(
                        "阿里云盘分片 {} 上传失败（HTTP {pst}）：{pbody}",
                        part.part_number
                    )));
                }
                uploaded_bytes = (uploaded_bytes + read_len as u64).min(total_size);
                on_progress(uploaded_bytes);
            }

            // 合并完成
            let comp_resp = self
                .post_json(
                    "/adrive/v1.0/openFile/complete",
                    &serde_json::json!({
                        "drive_id": drive_id,
                        "file_id": created.file_id,
                        "upload_id": upload_id
                    }),
                )
                .await?;
            let cst = comp_resp.status();
            let ctext = comp_resp.text().await.unwrap_or_default();
            if !cst.is_success() {
                return Err(map_aliyun_error(cst, &ctext));
            }
            on_progress(total_size);
            Ok(UploadedFile {
                id: created.file_id,
                checksum: Some(sha1),
                size: total_size,
                deduplicated: false,
                root_folder_id: Some(root_id),
            })
        })
    }

    fn clear_caches(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            *self.token_cache.lock().await = None;
            self.folder_cache.lock().await.clear();
        })
    }
}

fn map_aliyun_error(status: StatusCode, body: &str) -> CloudError {
    if status == StatusCode::UNAUTHORIZED || body.contains("AccessTokenInvalid") || body.contains("AccessTokenExpired") {
        return CloudError::AuthRequired("阿里云盘授权已失效，请重新连接".into());
    }
    if body.contains("QuotaExhausted") {
        return CloudError::QuotaExceeded;
    }
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() || body.contains("TooManyRequests") {
        return CloudError::Transient(format!("阿里云盘服务限流或繁忙（HTTP {status}）"));
    }
    CloudError::Other(format!("阿里云盘接口错误（HTTP {status}）：{}", body.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::auth::DefaultTokenStore;
    use crate::progress::unix_now;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn aliyun_drive_create_put_complete_against_mock() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for _ in 0..6 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 32768];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = req.lines().next().unwrap_or("");
                let method = first.split_whitespace().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("");

                let (status, body) = if path == "/adrive/v1.0/user/getDriveInfo" {
                    ("200 OK", r#"{"nick_name":"阿强","backup_drive_id":"drv-1"}"#.to_string())
                } else if path == "/adrive/v1.0/user/getSpaceInfo" {
                    ("200 OK", r#"{"personal_space_info":{"used_size":2048,"total_size":107374182400}}"#.to_string())
                } else if path == "/adrive/v1.0/openFile/create" && req.contains(r#""type":"folder""#) {
                    ("200 OK", r#"{"file_id":"fld-1"}"#.to_string())
                } else if path == "/adrive/v1.0/openFile/create" {
                    (
                        "200 OK",
                        format!(
                            r#"{{"file_id":"file-99","upload_id":"up-99","rapid_upload":false,"part_info_list":[{{"part_number":1,"upload_url":"http://{addr}/oss-part-1"}}]}}"#
                        ),
                    )
                } else if path == "/oss-part-1" && method == "PUT" {
                    ("200 OK", String::new())
                } else if path == "/adrive/v1.0/openFile/complete" {
                    ("200 OK", r#"{"file_id":"file-99"}"#.to_string())
                } else {
                    ("404 Not Found", "{}".to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
                let _ = sock.shutdown().await;
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DefaultTokenStore::file_only(dir.path().join("ali-tok.json")));
        store
            .save(&TokenData {
                access_token: "ali-access".into(),
                refresh_token: Some("ali-refresh".into()),
                expires_at: unix_now() + 3600,
                scope: None,
            })
            .unwrap();

        let cfg = AliyunDriveConfig {
            enabled: true,
            root_folder: "Offload".into(),
            client_id: Some("ali-app".into()),
            ..Default::default()
        };
        let ep = AliyunDriveEndpoints {
            api_base: format!("http://{addr}"),
            oauth: AliyunDriveEndpoints::default().oauth,
        };
        let provider = AliyunDriveProvider::with_endpoints(crate::cloud::build_http_client().unwrap(), &cfg, store, ep);

        let about = provider.about().await.unwrap();
        assert_eq!(about.display_name.as_deref(), Some("阿强"));
        assert_eq!(about.quota_limit, Some(107374182400));

        let file = dir.path().join("IMG.JPG");
        std::fs::write(&file, b"aliyun photo").unwrap();
        let uploaded = provider
            .upload(
                UploadRequest { local_path: &file, remote_path: "IMG.JPG", file_size: 12 },
                &|_| {},
                &|| ControlSignal::Continue,
            )
            .await
            .unwrap();
        assert_eq!(uploaded.id, "file-99");
        assert!(!uploaded.deduplicated);
        server.await.unwrap();
    }
}
