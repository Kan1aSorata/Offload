//! Google Drive API v3 客户端：用户信息与配额、目录管理、MD5 去重、Resumable 分片上传。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use md5::{Digest as _, Md5};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::Mutex;

use super::auth::{refresh_access_token, OAuthCredentials, OAuthEndpoints, TokenData, TokenStore};
use super::mime_type_for;

/// 8 MiB：Google Drive Resumable Upload 要求每片大小必须是 256 KiB 的整数倍
pub const UPLOAD_CHUNK_SIZE: usize = 8 * 1024 * 1024;
const FOLDER_MIME: &str = "application/vnd.google-apps.folder";

#[derive(Debug, Clone)]
pub struct DriveEndpoints {
    pub api_base: String,
    pub upload_base: String,
    pub oauth: OAuthEndpoints,
}

impl Default for DriveEndpoints {
    fn default() -> Self {
        Self {
            api_base: "https://www.googleapis.com/drive/v3".into(),
            upload_base: "https://www.googleapis.com/upload/drive/v3".into(),
            oauth: OAuthEndpoints::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveAbout {
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub quota_limit: Option<u64>,
    pub quota_usage: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadedFile {
    pub id: String,
    pub md5_checksum: Option<String>,
    pub size: u64,
    pub deduplicated: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum DriveError {
    #[error("Google Drive 未登录或授权已失效：{0}")]
    AuthRequired(String),
    #[error("Google Drive 云端存储空间不足")]
    QuotaExceeded,
    #[error("本地文件不存在或目标盘未连接")]
    LocalMissing,
    #[error("已暂停")]
    Paused,
    #[error("已取消")]
    Cancelled,
    #[error("网络或服务暂时不可用：{0}")]
    Transient(String),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlSignal {
    Continue,
    Pause,
    Cancel,
}

pub struct DriveClient {
    http: reqwest::Client,
    endpoints: DriveEndpoints,
    creds: Option<OAuthCredentials>,
    token_store: Arc<dyn TokenStore>,
    token_cache: Mutex<Option<TokenData>>,
    /// (parent_id, folder_name) -> folder_id
    folder_cache: Mutex<HashMap<(String, String), String>>,
    /// 串行化未命中缓存时的云端目录查询与创建，防止并发上传建出同名重复文件夹
    folder_lock: Mutex<()>,
}

impl DriveClient {
    pub fn new(
        http: reqwest::Client,
        endpoints: DriveEndpoints,
        creds: Option<OAuthCredentials>,
        token_store: Arc<dyn TokenStore>,
    ) -> Self {
        Self {
            http,
            endpoints,
            creds,
            token_store,
            token_cache: Mutex::new(None),
            folder_cache: Mutex::new(HashMap::new()),
            folder_lock: Mutex::new(()),
        }
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn endpoints(&self) -> &DriveEndpoints {
        &self.endpoints
    }

    pub async fn clear_caches(&self) {
        *self.token_cache.lock().await = None;
        self.folder_cache.lock().await.clear();
    }

    pub async fn has_token(&self) -> bool {
        let mut guard = self.token_cache.lock().await;
        if guard.is_some() {
            return true;
        }
        match self.token_store.load() {
            Ok(Some(t)) => {
                *guard = Some(t);
                true
            }
            _ => false,
        }
    }

    pub async fn valid_access_token(&self, force_refresh: bool) -> Result<String, DriveError> {
        let mut guard = self.token_cache.lock().await;
        if guard.is_none() {
            *guard = self
                .token_store
                .load()
                .map_err(|e| DriveError::AuthRequired(e.to_string()))?;
        }
        let Some(current) = guard.clone() else {
            return Err(DriveError::AuthRequired("尚未连接 Google 账号".into()));
        };
        if !force_refresh && !current.is_expired() {
            return Ok(current.access_token);
        }
        let Some(refresh_tok) = current.refresh_token.as_deref() else {
            return Err(DriveError::AuthRequired("缺少 refresh_token，请重新连接".into()));
        };
        let Some(creds) = self.creds.as_ref() else {
            return Err(DriveError::AuthRequired("未配置 Google OAuth Client ID".into()));
        };
        match refresh_access_token(&self.http, creds, &self.endpoints.oauth, refresh_tok).await {
            Ok(new_tok) => {
                let _ = self.token_store.save(&new_tok);
                let access = new_tok.access_token.clone();
                *guard = Some(new_tok);
                Ok(access)
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("invalid_grant") || msg.contains("unauthorized_client") {
                    Err(DriveError::AuthRequired(msg))
                } else {
                    Err(DriveError::Transient(msg))
                }
            }
        }
    }

    /// 查询当前授权用户与云端配额（支持仅 `drive.file` scope）
    pub async fn about(&self) -> Result<DriveAbout, DriveError> {
        #[derive(Deserialize)]
        struct User {
            #[serde(rename = "displayName")]
            display_name: Option<String>,
            #[serde(rename = "emailAddress")]
            email_address: Option<String>,
        }
        #[derive(Deserialize)]
        struct Quota {
            limit: Option<String>,
            usage: Option<String>,
        }
        #[derive(Deserialize)]
        struct Resp {
            user: Option<User>,
            #[serde(rename = "storageQuota")]
            storage_quota: Option<Quota>,
        }

        let url = format!("{}/about", self.endpoints.api_base);
        let resp = self
            .send_with_auth(|tok| {
                self.http
                    .get(&url)
                    .bearer_auth(tok)
                    .query(&[("fields", "user(displayName,emailAddress),storageQuota(limit,usage)")])
            })
            .await?;
        let parsed: Resp = resp.json().await.map_err(|e| DriveError::Other(e.to_string()))?;
        Ok(DriveAbout {
            email: parsed.user.as_ref().and_then(|u| u.email_address.clone()),
            display_name: parsed.user.as_ref().and_then(|u| u.display_name.clone()),
            quota_limit: parsed.storage_quota.as_ref().and_then(|q| q.limit.as_deref()?.parse().ok()),
            quota_usage: parsed.storage_quota.as_ref().and_then(|q| q.usage.as_deref()?.parse().ok()),
        })
    }

    /// 确保根目录（支持单层名称或 `Photos/Offload` 多层路径）与所有子目录存在，返回 `(root_folder_id, leaf_folder_id)`。
    pub async fn ensure_folder_path(
        &self,
        root_name: &str,
        root_id_hint: Option<&str>,
        sub_dirs: &[String],
    ) -> Result<(String, String), DriveError> {
        let segs = parse_root_segments(root_name);
        let root_id = self.ensure_root_folder(&segs, root_id_hint).await?;
        let mut parent = root_id.clone();
        for dir in sub_dirs {
            if dir.is_empty() {
                continue;
            }
            parent = self.ensure_child_folder(&parent, dir).await?;
        }
        Ok((root_id, parent))
    }

    async fn ensure_root_folder(&self, root_segments: &[String], hint: Option<&str>) -> Result<String, DriveError> {
        let fallback = [crate::config::GoogleDriveConfig::DEFAULT_ROOT_FOLDER.to_string()];
        let segs: &[String] = if root_segments.is_empty() { &fallback } else { root_segments };
        let path_key = ("__root_path__".to_string(), segs.join("/"));

        // 快路径：已缓存直接返回
        if let Some(id) = self.folder_cache.lock().await.get(&path_key).cloned() {
            return Ok(id);
        }

        // 慢路径：加锁串行化校验/逐层创建，避免并发上传建出重复根目录
        let _guard = self.folder_lock.lock().await;
        if let Some(id) = self.folder_cache.lock().await.get(&path_key).cloned() {
            return Ok(id);
        }

        let leaf_name = segs.last().map(String::as_str).unwrap_or(crate::config::GoogleDriveConfig::DEFAULT_ROOT_FOLDER);
        if let Some(id) = hint.filter(|s| !s.is_empty()) {
            if self.verify_folder_exists(id, leaf_name).await? {
                self.folder_cache.lock().await.insert(path_key, id.to_string());
                return Ok(id.to_string());
            }
        }

        let mut parent = "root".to_string();
        for seg in segs {
            if seg.is_empty() {
                continue;
            }
            parent = self.ensure_child_folder_locked(&parent, seg).await?;
        }
        self.folder_cache.lock().await.insert(path_key, parent.clone());
        Ok(parent)
    }

    async fn verify_folder_exists(&self, id: &str, expected_name: &str) -> Result<bool, DriveError> {
        #[derive(Deserialize)]
        struct Meta {
            name: Option<String>,
            #[serde(rename = "mimeType")]
            mime_type: Option<String>,
            trashed: Option<bool>,
        }
        let url = format!("{}/files/{id}", self.endpoints.api_base);
        let token = self.valid_access_token(false).await?;
        let resp = self
            .http
            .get(&url)
            .bearer_auth(&token)
            .query(&[("fields", "id,name,mimeType,trashed")])
            .send()
            .await
            .map_err(|e| DriveError::Transient(e.to_string()))?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        if resp.status() == StatusCode::UNAUTHORIZED {
            let token = self.valid_access_token(true).await?;
            let resp2 = self
                .http
                .get(&url)
                .bearer_auth(&token)
                .query(&[("fields", "id,name,mimeType,trashed")])
                .send()
                .await
                .map_err(|e| DriveError::Transient(e.to_string()))?;
            if resp2.status() == StatusCode::NOT_FOUND {
                return Ok(false);
            }
            let resp2 = check_response(resp2).await?;
            let m: Meta = resp2.json().await.map_err(|e| DriveError::Other(e.to_string()))?;
            return Ok(!m.trashed.unwrap_or(false)
                && m.mime_type.as_deref() == Some(FOLDER_MIME)
                && m.name.as_deref() == Some(expected_name));
        }
        let resp = check_response(resp).await?;
        let m: Meta = resp.json().await.map_err(|e| DriveError::Other(e.to_string()))?;
        Ok(!m.trashed.unwrap_or(false)
            && m.mime_type.as_deref() == Some(FOLDER_MIME)
            && m.name.as_deref() == Some(expected_name))
    }

    async fn ensure_child_folder(&self, parent_id: &str, name: &str) -> Result<String, DriveError> {
        let key = (parent_id.to_string(), name.to_string());
        if let Some(id) = self.folder_cache.lock().await.get(&key).cloned() {
            return Ok(id);
        }
        let _guard = self.folder_lock.lock().await;
        self.ensure_child_folder_locked(parent_id, name).await
    }

    /// 调用方必须已持有 `self.folder_lock`
    async fn ensure_child_folder_locked(&self, parent_id: &str, name: &str) -> Result<String, DriveError> {
        let key = (parent_id.to_string(), name.to_string());
        if let Some(id) = self.folder_cache.lock().await.get(&key).cloned() {
            return Ok(id);
        }

        // 先按 drive.file 可见范围内查已有文件夹
        #[derive(Deserialize)]
        struct Item {
            id: String,
        }
        #[derive(Deserialize)]
        struct ListResp {
            #[serde(default)]
            files: Vec<Item>,
        }

        let q = format!(
            "mimeType = '{}' and name = '{}' and '{}' in parents and trashed = false",
            FOLDER_MIME,
            escape_query(name),
            escape_query(parent_id),
        );
        let list_url = format!("{}/files", self.endpoints.api_base);
        let resp = self
            .send_with_auth(|tok| {
                self.http.get(&list_url).bearer_auth(tok).query(&[
                    ("q", q.as_str()),
                    ("fields", "files(id,name)"),
                    ("spaces", "drive"),
                    ("pageSize", "1"),
                ])
            })
            .await?;
        let list: ListResp = resp.json().await.map_err(|e| DriveError::Other(e.to_string()))?;
        if let Some(found) = list.files.into_iter().next() {
            self.folder_cache.lock().await.insert(key, found.id.clone());
            return Ok(found.id);
        }

        // 不存在则创建
        #[derive(Serialize)]
        struct CreateBody<'a> {
            name: &'a str,
            #[serde(rename = "mimeType")]
            mime_type: &'a str,
            parents: Vec<&'a str>,
        }
        let body = CreateBody { name, mime_type: FOLDER_MIME, parents: vec![parent_id] };
        let resp = self
            .send_with_auth(|tok| {
                self.http
                    .post(&list_url)
                    .bearer_auth(tok)
                    .query(&[("fields", "id")])
                    .json(&body)
            })
            .await?;
        let created: Item = resp.json().await.map_err(|e| DriveError::Other(e.to_string()))?;
        self.folder_cache.lock().await.insert(key, created.id.clone());
        Ok(created.id)
    }

    async fn find_existing_file(
        &self,
        parent_id: &str,
        name: &str,
    ) -> Result<Option<(String, Option<String>, Option<u64>)>, DriveError> {
        #[derive(Deserialize)]
        struct Item {
            id: String,
            #[serde(rename = "md5Checksum")]
            md5_checksum: Option<String>,
            size: Option<String>,
        }
        #[derive(Deserialize)]
        struct ListResp {
            #[serde(default)]
            files: Vec<Item>,
        }
        let q = format!(
            "mimeType != '{}' and name = '{}' and '{}' in parents and trashed = false",
            FOLDER_MIME,
            escape_query(name),
            escape_query(parent_id),
        );
        let url = format!("{}/files", self.endpoints.api_base);
        let resp = self
            .send_with_auth(|tok| {
                self.http.get(&url).bearer_auth(tok).query(&[
                    ("q", q.as_str()),
                    ("fields", "files(id,md5Checksum,size)"),
                    ("spaces", "drive"),
                    ("pageSize", "1"),
                ])
            })
            .await?;
        let list: ListResp = resp.json().await.map_err(|e| DriveError::Other(e.to_string()))?;
        Ok(list.files.into_iter().next().map(|f| {
            let sz = f.size.as_deref().and_then(|s| s.parse::<u64>().ok());
            (f.id, f.md5_checksum, sz)
        }))
    }

    /// 使用 Google Drive Resumable Upload 上传单个本地文件，自动去重与 MD5 校验。
    pub async fn upload_file_resumable<P, C>(
        &self,
        parent_id: &str,
        file_name: &str,
        local_path: &Path,
        mut on_progress: P,
        control: C,
    ) -> Result<UploadedFile, DriveError>
    where
        P: FnMut(u64),
        C: Fn() -> ControlSignal,
    {
        let meta = tokio::fs::metadata(local_path).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                DriveError::LocalMissing
            } else {
                DriveError::Other(format!("读取本地文件信息失败：{e}"))
            }
        })?;
        let total_size = meta.len();

        // 计算本地 MD5（同时检查取消/暂停），用于云端秒传去重与上传后完整性校验
        let local_md5 = compute_file_md5(local_path, &control).await?;

        // 如果云端同目录已存在同名、同大小、同 MD5 的文件，直接跳过上传
        if let Some((id, Some(remote_md5), remote_size)) = self.find_existing_file(parent_id, file_name).await? {
            if remote_md5.eq_ignore_ascii_case(&local_md5) && remote_size.unwrap_or(total_size) == total_size {
                on_progress(total_size);
                return Ok(UploadedFile { id, md5_checksum: Some(remote_md5), size: total_size, deduplicated: true });
            }
        }

        check_control(&control)?;
        let mime = mime_type_for(local_path);
        let upload_uri = self.start_resumable_session(parent_id, file_name, mime, total_size).await?;

        let mut file = tokio::fs::File::open(local_path).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                DriveError::LocalMissing
            } else {
                DriveError::Other(format!("打开本地文件失败：{e}"))
            }
        })?;

        #[derive(Deserialize)]
        struct UploadResp {
            id: String,
            #[serde(rename = "md5Checksum")]
            md5_checksum: Option<String>,
            size: Option<String>,
        }

        // 空文件直接发 0 字节 PUT
        if total_size == 0 {
            let resp = self
                .http
                .put(&upload_uri)
                .header("Content-Length", "0")
                .header("Content-Type", mime)
                .body(Vec::new())
                .send()
                .await
                .map_err(|e| DriveError::Transient(e.to_string()))?;
            let resp = check_response(resp).await?;
            let done: UploadResp = resp.json().await.map_err(|e| DriveError::Other(e.to_string()))?;
            on_progress(0);
            return Ok(UploadedFile {
                id: done.id,
                md5_checksum: done.md5_checksum.or(Some(local_md5)),
                size: 0,
                deduplicated: false,
            });
        }

        let mut offset: u64 = 0;
        let mut buf = vec![0u8; UPLOAD_CHUNK_SIZE];
        let mut retries = 0u32;

        loop {
            check_control(&control)?;
            file.seek(std::io::SeekFrom::Start(offset))
                .await
                .map_err(|e| DriveError::Other(format!("定位本地文件失败：{e}")))?;

            let mut filled = 0usize;
            while filled < buf.len() {
                let n = file
                    .read(&mut buf[filled..])
                    .await
                    .map_err(|e| DriveError::Other(format!("读取本地文件失败：{e}")))?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            if filled == 0 {
                return Err(DriveError::Other("本地文件在上传过程中被截断".into()));
            }

            let end = offset + filled as u64 - 1;
            let content_range = format!("bytes {offset}-{end}/{total_size}");
            let chunk = buf[..filled].to_vec();

            let send_res = self
                .http
                .put(&upload_uri)
                .header("Content-Type", mime)
                .header("Content-Length", filled.to_string())
                .header("Content-Range", &content_range)
                .body(chunk)
                .send()
                .await;

            match send_res {
                Ok(resp) => {
                    let status = resp.status();
                    if status.as_u16() == 308 {
                        retries = 0;
                        // 解析 Range: bytes=0-<last> 以确认服务端已落盘偏移
                        if let Some(next_off) = parse_range_next_offset(resp.headers().get("range")) {
                            offset = next_off;
                        } else {
                            offset += filled as u64;
                        }
                        on_progress(offset.min(total_size));
                        continue;
                    }
                    if status == StatusCode::OK || status == StatusCode::CREATED {
                        let done: UploadResp = resp.json().await.map_err(|e| DriveError::Other(e.to_string()))?;
                        if let Some(remote_md5) = done.md5_checksum.as_deref() {
                            if !remote_md5.eq_ignore_ascii_case(&local_md5) {
                                return Err(DriveError::Other(format!(
                                    "云端 MD5 校验不一致（本地 {local_md5}，云端 {remote_md5}）"
                                )));
                            }
                        }
                        on_progress(total_size);
                        let size = done.size.as_deref().and_then(|s| s.parse().ok()).unwrap_or(total_size);
                        return Ok(UploadedFile {
                            id: done.id,
                            md5_checksum: done.md5_checksum,
                            size,
                            deduplicated: false,
                        });
                    }
                    // 429 / 5xx / 403 限流：指数退避并查询已上传偏移
                    if (status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()) && retries < 4 {
                        retries += 1;
                        tokio::time::sleep(Duration::from_secs(1u64 << retries)).await;
                        if let Ok(Some(acked)) = self.query_resumable_offset(&upload_uri, total_size).await {
                            offset = acked;
                            on_progress(offset.min(total_size));
                        }
                        continue;
                    }
                    let err = map_error_response(resp).await;
                    if matches!(err, DriveError::Transient(_)) && retries < 4 {
                        retries += 1;
                        tokio::time::sleep(Duration::from_secs(1u64 << retries)).await;
                        if let Ok(Some(acked)) = self.query_resumable_offset(&upload_uri, total_size).await {
                            offset = acked;
                            on_progress(offset.min(total_size));
                        }
                        continue;
                    }
                    return Err(err);
                }
                Err(e) if retries < 4 => {
                    retries += 1;
                    tracing::warn!(attempt = retries, error = %e, "resumable chunk failed, retrying");
                    tokio::time::sleep(Duration::from_secs(1u64 << retries)).await;
                    if let Ok(Some(acked)) = self.query_resumable_offset(&upload_uri, total_size).await {
                        offset = acked;
                        on_progress(offset.min(total_size));
                    }
                }
                Err(e) => return Err(DriveError::Transient(e.to_string())),
            }
        }
    }

    async fn start_resumable_session(
        &self,
        parent_id: &str,
        file_name: &str,
        mime: &str,
        total_size: u64,
    ) -> Result<String, DriveError> {
        #[derive(Serialize)]
        struct Meta<'a> {
            name: &'a str,
            parents: Vec<&'a str>,
        }
        let meta = Meta { name: file_name, parents: vec![parent_id] };
        let url = format!("{}/files", self.endpoints.upload_base);
        let resp = self
            .send_with_auth(|tok| {
                self.http
                    .post(&url)
                    .bearer_auth(tok)
                    .query(&[("uploadType", "resumable"), ("fields", "id,name,md5Checksum,size")])
                    .header("X-Upload-Content-Type", mime)
                    .header("X-Upload-Content-Length", total_size.to_string())
                    .json(&meta)
            })
            .await?;
        let loc = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| DriveError::Other("Google Drive 未返回上传会话 Location".into()))?;
        Ok(loc.to_string())
    }

    async fn query_resumable_offset(&self, upload_uri: &str, total_size: u64) -> Result<Option<u64>, DriveError> {
        let resp = self
            .http
            .put(upload_uri)
            .header("Content-Length", "0")
            .header("Content-Range", format!("bytes */{total_size}"))
            .send()
            .await
            .map_err(|e| DriveError::Transient(e.to_string()))?;
        if resp.status().as_u16() == 308 {
            return Ok(parse_range_next_offset(resp.headers().get("range")).or(Some(0)));
        }
        Ok(None)
    }

    /// 携带 Bearer Token 发请求；遇到 401 自动刷新 Token，遇到 429/5xx/限流自动指数退避重试
    async fn send_with_auth<F>(&self, build: F) -> Result<reqwest::Response, DriveError>
    where
        F: Fn(&str) -> reqwest::RequestBuilder,
    {
        let mut refreshed = false;
        let mut attempt = 0u32;
        loop {
            let token = self.valid_access_token(false).await?;
            let resp = match build(&token).send().await {
                Ok(r) => r,
                Err(_e) if attempt < 3 => {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_millis(500u64 << attempt)).await;
                    continue;
                }
                Err(e) => return Err(DriveError::Transient(e.to_string())),
            };
            if resp.status() == StatusCode::UNAUTHORIZED && !refreshed {
                refreshed = true;
                let _ = self.valid_access_token(true).await?;
                continue;
            }
            if resp.status().is_success() {
                return Ok(resp);
            }
            let err = map_error_response(resp).await;
            if matches!(err, DriveError::Transient(_)) && attempt < 4 {
                attempt += 1;
                tracing::debug!(attempt, error = %err, "Google Drive API transient error, retrying");
                tokio::time::sleep(Duration::from_millis(500u64 << attempt)).await;
                continue;
            }
            return Err(err);
        }
    }
}

fn parse_root_segments(root_name: &str) -> Vec<String> {
    let segs: Vec<String> = root_name
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .map(str::to_string)
        .collect();
    if segs.is_empty() {
        vec![crate::config::GoogleDriveConfig::DEFAULT_ROOT_FOLDER.to_string()]
    } else {
        segs
    }
}

fn check_control(control: &impl Fn() -> ControlSignal) -> Result<(), DriveError> {
    match control() {
        ControlSignal::Continue => Ok(()),
        ControlSignal::Pause => Err(DriveError::Paused),
        ControlSignal::Cancel => Err(DriveError::Cancelled),
    }
}

async fn compute_file_md5(path: &Path, control: &impl Fn() -> ControlSignal) -> Result<String, DriveError> {
    let mut file = tokio::fs::File::open(path).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            DriveError::LocalMissing
        } else {
            DriveError::Other(format!("读取本地文件失败：{e}"))
        }
    })?;
    let mut hasher = Md5::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        check_control(control)?;
        let n = file.read(&mut buf).await.map_err(|e| DriveError::Other(e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn parse_range_next_offset(hdr: Option<&reqwest::header::HeaderValue>) -> Option<u64> {
    let s = hdr?.to_str().ok()?;
    let after_dash = s.rsplit('-').next()?;
    let last_byte: u64 = after_dash.trim().parse().ok()?;
    Some(last_byte + 1)
}

fn escape_query(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

async fn check_response(resp: reqwest::Response) -> Result<reqwest::Response, DriveError> {
    if resp.status().is_success() {
        return Ok(resp);
    }
    Err(map_error_response(resp).await)
}

async fn map_error_response(resp: reqwest::Response) -> DriveError {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if status == StatusCode::UNAUTHORIZED {
        return DriveError::AuthRequired(extract_api_error(&body).unwrap_or_else(|| "401 Unauthorized".into()));
    }
    if body.contains("storageQuotaExceeded") {
        return DriveError::QuotaExceeded;
    }
    let msg = extract_api_error(&body).unwrap_or_else(|| format!("HTTP {status}: {}", body.trim()));
    let rate_limited = status == StatusCode::TOO_MANY_REQUESTS
        || (status == StatusCode::FORBIDDEN
            && (body.contains("userRateLimitExceeded") || body.contains("rateLimitExceeded")));
    if rate_limited || status.is_server_error() {
        DriveError::Transient(msg)
    } else {
        DriveError::Other(msg)
    }
}

fn extract_api_error(body: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Inner {
        message: Option<String>,
    }
    #[derive(Deserialize)]
    struct Outer {
        error: Option<Inner>,
    }
    serde_json::from_str::<Outer>(body).ok()?.error?.message
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gdrive::auth::DefaultTokenStore;
    use crate::progress::unix_now;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::TcpListener;

    /// 极简 mock Google Drive HTTP 服务，验证 about / 目录创建 / 分片上传 / MD5 校验 / 去重
    async fn start_mock_drive() -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let uploads = Arc::new(AtomicUsize::new(0));
        let uploads_bg = uploads.clone();
        let base_bg = base.clone();

        let handle = tokio::spawn(async move {
            let mut uploaded_buf: Vec<u8> = Vec::new();
            let mut uploaded_md5: Option<String> = None;
            let mut created_folders: HashMap<(String, String), String> = HashMap::new();
            let mut next_id = 1u32;

            while let Ok((socket, _)) = listener.accept().await {
                let mut reader = BufReader::new(socket);
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).await.unwrap_or(0) == 0 {
                    continue;
                }
                let mut parts = req_line.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let target = parts.next().unwrap_or("").to_string();

                let mut content_length = 0usize;
                let mut content_range: Option<String> = None;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        let kl = k.trim().to_ascii_lowercase();
                        let val = v.trim().to_string();
                        if kl == "content-length" {
                            content_length = val.parse().unwrap_or(0);
                        } else if kl == "content-range" {
                            content_range = Some(val);
                        }
                    }
                }
                let mut body = vec![0u8; content_length];
                if content_length > 0 {
                    reader.read_exact(&mut body).await.unwrap();
                }

                let (status, extra_headers, resp_body) = if method == "GET" && target.starts_with("/drive/v3/about") {
                    (
                        "200 OK",
                        String::new(),
                        r#"{"user":{"displayName":"Alice","emailAddress":"alice@example.com"},"storageQuota":{"limit":"16106127360","usage":"1048576"}}"#.to_string(),
                    )
                } else if method == "GET" && target.starts_with("/drive/v3/files") {
                    let parsed = url::Url::parse(&format!("http://localhost{target}")).ok();
                    let q_val = parsed
                        .as_ref()
                        .and_then(|u| u.query_pairs().find(|(k, _)| k == "q").map(|(_, v)| v.into_owned()))
                        .unwrap_or_default();
                    if q_val.contains("mimeType !=") {
                        // 查找已有文件（去重检查）
                        if let Some(md5) = &uploaded_md5 {
                            (
                                "200 OK",
                                String::new(),
                                format!(
                                    r#"{{"files":[{{"id":"file-1","md5Checksum":"{md5}","size":"{}"}}]}}"#,
                                    uploaded_buf.len()
                                ),
                            )
                        } else {
                            ("200 OK", String::new(), r#"{"files":[]}"#.to_string())
                        }
                    } else {
                        ("200 OK", String::new(), r#"{"files":[]}"#.to_string())
                    }
                } else if method == "POST" && target.starts_with("/drive/v3/files") {
                    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    let name = v["name"].as_str().unwrap().to_string();
                    let parent = v["parents"][0].as_str().unwrap().to_string();
                    let id = format!("folder-{next_id}");
                    next_id += 1;
                    created_folders.insert((parent, name), id.clone());
                    ("200 OK", String::new(), format!(r#"{{"id":"{id}"}}"#))
                } else if method == "POST" && target.starts_with("/upload/drive/v3/files") {
                    uploaded_buf.clear();
                    let loc = format!("{base_bg}/upload-session/1");
                    ("200 OK", format!("Location: {loc}\r\n"), String::new())
                } else if method == "PUT" && target.starts_with("/upload-session/1") {
                    uploaded_buf.extend_from_slice(&body);
                    let total: usize = content_range
                        .as_deref()
                        .and_then(|r| r.split('/').nth(1))
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(uploaded_buf.len());
                    if uploaded_buf.len() < total {
                        let last = uploaded_buf.len() - 1;
                        ("308 Resume Incomplete", format!("Range: bytes=0-{last}\r\n"), String::new())
                    } else {
                        uploads_bg.fetch_add(1, Ordering::SeqCst);
                        let md5: String = Md5::digest(&uploaded_buf).iter().map(|b| format!("{b:02x}")).collect();
                        uploaded_md5 = Some(md5.clone());
                        (
                            "200 OK",
                            String::new(),
                            format!(r#"{{"id":"file-1","md5Checksum":"{md5}","size":"{}"}}"#, uploaded_buf.len()),
                        )
                    }
                } else {
                    ("404 Not Found", String::new(), r#"{"error":{"message":"not found"}}"#.to_string())
                };

                let mut socket = reader.into_inner();
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = tokio::io::AsyncWriteExt::write_all(&mut socket, resp.as_bytes()).await;
            }
        });
        (base, uploads, handle)
    }

    #[tokio::test]
    async fn end_to_end_about_folders_resumable_upload_and_dedup() {
        let (base, uploads, srv) = start_mock_drive().await;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DefaultTokenStore::file_only(dir.path().join("tok.json")));
        store
            .save(&TokenData {
                access_token: "valid-token".into(),
                refresh_token: Some("rt".into()),
                expires_at: unix_now() + 3600,
                scope: Some(super::super::DRIVE_FILE_SCOPE.into()),
            })
            .unwrap();

        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let endpoints = DriveEndpoints {
            api_base: format!("{base}/drive/v3"),
            upload_base: format!("{base}/upload/drive/v3"),
            oauth: OAuthEndpoints::default(),
        };
        let client = DriveClient::new(http, endpoints, None, store);

        let about = client.about().await.unwrap();
        assert_eq!(about.email.as_deref(), Some("alice@example.com"));
        assert_eq!(about.quota_limit, Some(16106127360));

        let (root_id, leaf_id) = client
            .ensure_folder_path("Photos/Offload", None, &["2026".into(), "10".into(), "20".into()])
            .await
            .unwrap();
        assert_eq!(root_id, "folder-2");
        assert_eq!(leaf_id, "folder-5");

        // 并发解析同一路径应全部命中缓存且不重复创建目录
        let client = Arc::new(client);
        let mut set = tokio::task::JoinSet::new();
        for _ in 0..4 {
            let c = client.clone();
            set.spawn(async move {
                c.ensure_folder_path("Photos/Offload", None, &["2026".into(), "10".into(), "20".into()])
                    .await
                    .unwrap()
            });
        }
        while let Some(res) = set.join_next().await {
            let (r, l) = res.unwrap();
            assert_eq!(r, root_id);
            assert_eq!(l, leaf_id);
        }

        // 写入一个大于 4 MiB 的文件以验证多分片 308 -> 200 Resumable Upload
        let file_path = dir.path().join("IMG_0001.JPG");
        let payload = vec![0x5Au8; UPLOAD_CHUNK_SIZE + 12345];
        std::fs::write(&file_path, &payload).unwrap();

        let mut progress_steps = Vec::new();
        let first = client
            .upload_file_resumable(
                &leaf_id,
                "IMG_0001.JPG",
                &file_path,
                |b| progress_steps.push(b),
                || ControlSignal::Continue,
            )
            .await
            .unwrap();
        assert!(!first.deduplicated);
        assert_eq!(first.id, "file-1");
        assert_eq!(uploads.load(Ordering::SeqCst), 1);
        assert!(progress_steps.len() >= 2);
        assert_eq!(*progress_steps.last().unwrap(), payload.len() as u64);

        // 再次上传同一文件：命中云端 MD5 秒传跳过，不会重复上传
        let second = client
            .upload_file_resumable(&leaf_id, "IMG_0001.JPG", &file_path, |_| {}, || ControlSignal::Continue)
            .await
            .unwrap();
        assert!(second.deduplicated);
        assert_eq!(uploads.load(Ordering::SeqCst), 1);

        srv.abort();
    }
}
