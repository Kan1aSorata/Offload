//! WebDAV 云端 Provider（支持群晖 / 飞牛 / 极空间 / 绿联 NAS、坚果云、Nextcloud 及 OpenList/AList）。
//!
//! 协议能力：
//! - Basic Auth（用户名 + 密码）或 Bearer Token 鉴权
//! - `PROPFIND`（Depth: 0）连通性测试与可选空间配额解析（`quota-used-bytes` / `quota-available-bytes`）
//! - `MKCOL` 逐级建目录并内存缓存，避免重复请求
//! - `HEAD` 远端大小比对去重
//! - `PUT` 上传（基于本地读取与可中止检查，支持 401/403 鉴权报错与 507 空间不足报错）

use std::collections::HashSet;
use std::sync::Arc;

use reqwest::{Method, StatusCode};
use tokio::sync::Mutex;

use crate::cloud::auth::TokenStore;
use crate::cloud::error::{CloudError, ControlSignal};
use crate::cloud::types::{CloudAbout, CloudProviderId, UploadedFile};
use crate::cloud::{
    mime_type_for, percent_encode_path_segments, BoxFuture, CloudProvider, ControlCb, ProgressCb, UploadRequest,
};
use crate::config::WebDavConfig;

pub struct WebDavProvider {
    http: reqwest::Client,
    base_url: String,
    root_path: String,
    username: String,
    password: Option<String>,
    bearer_token: Option<String>,
    created_dirs: Mutex<HashSet<String>>,
}

impl WebDavProvider {
    pub fn from_config(
        http: reqwest::Client,
        cfg: &WebDavConfig,
        secret_store: Option<Arc<dyn TokenStore>>,
    ) -> Result<Self, CloudError> {
        let base_url = cfg.endpoint_url.trim().trim_end_matches('/').to_string();
        if base_url.is_empty() {
            return Err(CloudError::AuthRequired("请先填写 WebDAV 服务器地址".into()));
        }
        let stored_secret = secret_store
            .as_ref()
            .and_then(|s| s.load().ok().flatten())
            .map(|t| t.access_token)
            .filter(|s| !s.is_empty());

        let bearer_token = cfg
            .bearer_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let password = cfg
            .password
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(stored_secret);

        Ok(Self {
            http,
            base_url,
            root_path: cfg.effective_root_path().to_string(),
            username: cfg.username.trim().to_string(),
            password,
            bearer_token,
            created_dirs: Mutex::new(HashSet::new()),
        })
    }

    fn apply_auth(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(tok) = self.bearer_token.as_deref() {
            rb.bearer_auth(tok)
        } else if !self.username.is_empty() || self.password.is_some() {
            rb.basic_auth(&self.username, self.password.as_deref())
        } else {
            rb
        }
    }

    fn full_remote_rel(&self, remote_path: &str) -> String {
        let rel = remote_path.trim_matches('/');
        if self.root_path.is_empty() {
            rel.to_string()
        } else if rel.is_empty() {
            self.root_path.clone()
        } else {
            format!("{}/{}", self.root_path, rel)
        }
    }

    fn build_url(&self, rel: &str, trailing_slash: bool) -> String {
        let encoded = percent_encode_path_segments(rel);
        if encoded.is_empty() {
            if trailing_slash {
                format!("{}/", self.base_url)
            } else {
                self.base_url.clone()
            }
        } else if trailing_slash {
            format!("{}/{encoded}/", self.base_url)
        } else {
            format!("{}/{encoded}", self.base_url)
        }
    }

    async fn ensure_dir_chain(&self, dir_path: &str) -> Result<(), CloudError> {
        let trimmed = dir_path.trim_matches('/');
        if trimmed.is_empty() {
            return Ok(());
        }
        {
            let guard = self.created_dirs.lock().await;
            if guard.contains(trimmed) {
                return Ok(());
            }
        }

        let mut acc = String::new();
        for seg in trimmed.split('/').filter(|s| !s.is_empty()) {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(seg);
            {
                let guard = self.created_dirs.lock().await;
                if guard.contains(&acc) {
                    continue;
                }
            }
            let url = self.build_url(&acc, true);
            let method = Method::from_bytes(b"MKCOL").expect("valid MKCOL method");
            let resp = self
                .apply_auth(self.http.request(method, &url))
                .send()
                .await
                .map_err(|e| CloudError::Transient(format!("WebDAV MKCOL 请求失败：{e}")))?;

            let status = resp.status();
            match status {
                // 201 Created / 200 OK / 405 Already Exists / 301 Moved（部分服务对已存在目录返回 301/405）
                StatusCode::CREATED
                | StatusCode::OK
                | StatusCode::NO_CONTENT
                | StatusCode::METHOD_NOT_ALLOWED
                | StatusCode::MOVED_PERMANENTLY => {
                    self.created_dirs.lock().await.insert(acc.clone());
                }
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    return Err(CloudError::AuthRequired(format!("WebDAV 鉴权失败（HTTP {status}）")));
                }
                StatusCode::INSUFFICIENT_STORAGE => return Err(CloudError::QuotaExceeded),
                s if s.is_server_error() => {
                    return Err(CloudError::Transient(format!("WebDAV 服务器错误（HTTP {s}）")));
                }
                other => {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(CloudError::Other(format!("WebDAV 创建目录 {acc} 失败（HTTP {other}）：{body}")));
                }
            }
        }
        Ok(())
    }

    async fn head_matches_size(&self, url: &str, expected_size: u64) -> Result<Option<String>, CloudError> {
        let resp = self
            .apply_auth(self.http.head(url))
            .send()
            .await
            .map_err(|e| CloudError::Transient(format!("WebDAV HEAD 请求失败：{e}")))?;
        match resp.status() {
            StatusCode::OK => {
                let remote_len = resp
                    .headers()
                    .get(reqwest::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok());
                if remote_len == Some(expected_size) {
                    let etag = resp
                        .headers()
                        .get(reqwest::header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim_matches('"').to_string());
                    return Ok(Some(etag.unwrap_or_default()));
                }
                Ok(None)
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                Err(CloudError::AuthRequired(format!("WebDAV 鉴权失败（HTTP {}）", resp.status())))
            }
            // 部分 WebDAV 实现（如某些 OpenList 驱动）不支持 HEAD，回退继续上传
            _ => Ok(None),
        }
    }
}

impl CloudProvider for WebDavProvider {
    fn id(&self) -> CloudProviderId {
        CloudProviderId::Webdav
    }

    fn about(&self) -> BoxFuture<'_, Result<CloudAbout, CloudError>> {
        Box::pin(async move {
            let method = Method::from_bytes(b"PROPFIND").expect("valid PROPFIND");
            let url = self.build_url("", true);
            const BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?><D:propfind xmlns:D="DAV:"><D:prop><D:quota-available-bytes/><D:quota-used-bytes/></D:prop></D:propfind>"#;
            let resp = self
                .apply_auth(
                    self.http
                        .request(method, &url)
                        .header("Depth", "0")
                        .header(reqwest::header::CONTENT_TYPE, "application/xml; charset=utf-8")
                        .body(BODY),
                )
                .send()
                .await
                .map_err(|e| CloudError::Transient(format!("无法连接 WebDAV 服务器：{e}")))?;

            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                return Err(CloudError::AuthRequired(format!("WebDAV 账号或密码错误（HTTP {status}）")));
            }
            if !status.is_success() && status.as_u16() != 207 {
                // 某些极简 WebDAV 只允许 OPTIONS
                let opt_resp = self
                    .apply_auth(self.http.request(Method::OPTIONS, &url))
                    .send()
                    .await
                    .map_err(|e| CloudError::Transient(format!("无法连接 WebDAV 服务器：{e}")))?;
                if opt_resp.status() == StatusCode::UNAUTHORIZED || opt_resp.status() == StatusCode::FORBIDDEN {
                    return Err(CloudError::AuthRequired(format!("WebDAV 鉴权失败（HTTP {}）", opt_resp.status())));
                }
                if !opt_resp.status().is_success() {
                    return Err(CloudError::Other(format!("WebDAV 服务响应异常（HTTP {status}）")));
                }
            }

            let used = extract_xml_u64(&text, "quota-used-bytes");
            let avail = extract_xml_u64(&text, "quota-available-bytes");
            let limit = match (used, avail) {
                (Some(u), Some(a)) => Some(u.saturating_add(a)),
                _ => None,
            };

            Ok(CloudAbout {
                email: (!self.username.is_empty()).then(|| self.username.clone()),
                display_name: Some(self.base_url.clone()),
                quota_limit: limit,
                quota_usage: used,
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

            let full_rel = self.full_remote_rel(req.remote_path);
            if let Some((parent, _)) = full_rel.rsplit_once('/') {
                self.ensure_dir_chain(parent).await?;
            }

            let url = self.build_url(&full_rel, false);
            if let Some(etag) = self.head_matches_size(&url, total_size).await? {
                on_progress(total_size);
                return Ok(UploadedFile {
                    id: full_rel,
                    checksum: (!etag.is_empty()).then_some(etag),
                    size: total_size,
                    deduplicated: true,
                    root_folder_id: None,
                });
            }

            match control() {
                ControlSignal::Pause => return Err(CloudError::Paused),
                ControlSignal::Cancel => return Err(CloudError::Cancelled),
                ControlSignal::Continue => {}
            }

            let mime = mime_type_for(req.local_path);
            let bytes = tokio::fs::read(req.local_path)
                .await
                .map_err(|_| CloudError::LocalMissing)?;
            on_progress(0);
            let resp = self
                .apply_auth(
                    self.http
                        .put(&url)
                        .header(reqwest::header::CONTENT_TYPE, mime)
                        .header(reqwest::header::CONTENT_LENGTH, total_size)
                        .body(bytes),
                )
                .send()
                .await
                .map_err(|e| CloudError::Transient(format!("WebDAV 上传失败：{e}")))?;

            let status = resp.status();
            let etag = resp
                .headers()
                .get(reqwest::header::ETAG)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim_matches('"').to_string());

            match status {
                s if s.is_success() => {
                    on_progress(total_size);
                    Ok(UploadedFile {
                        id: full_rel,
                        checksum: etag,
                        size: total_size,
                        deduplicated: false,
                        root_folder_id: None,
                    })
                }
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    Err(CloudError::AuthRequired(format!("WebDAV 鉴权失败（HTTP {status}）")))
                }
                StatusCode::INSUFFICIENT_STORAGE => Err(CloudError::QuotaExceeded),
                StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT => {
                    Err(CloudError::Transient(format!("WebDAV 服务限流或繁忙（HTTP {status}）")))
                }
                s if s.is_server_error() => {
                    Err(CloudError::Transient(format!("WebDAV 服务器错误（HTTP {s}）")))
                }
                other => {
                    let body = resp.text().await.unwrap_or_default();
                    Err(CloudError::Other(format!("WebDAV 上传失败（HTTP {other}）：{body}")))
                }
            }
        })
    }

    fn clear_caches(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.created_dirs.lock().await.clear();
        })
    }
}

/// 从 WebDAV PROPFIND XML 中宽容提取指定标签（忽略命名空间前缀，如 `<D:quota-used-bytes>` / `<quota-used-bytes>`）
pub(crate) fn extract_xml_u64(xml: &str, local_tag: &str) -> Option<u64> {
    let lower = xml.to_ascii_lowercase();
    let needle = local_tag.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(idx) = lower[pos..].find(&needle) {
        let abs = pos + idx;
        // 确认前面是 '<' 或 ':'
        if abs > 0 {
            let prev = lower.as_bytes()[abs - 1];
            if prev == b'<' || prev == b':' {
                if let Some(gt) = lower[abs + needle.len()..].find('>') {
                    let val_start = abs + needle.len() + gt + 1;
                    if let Some(lt) = lower[val_start..].find('<') {
                        let raw = xml[val_start..val_start + lt].trim();
                        if let Ok(v) = raw.parse::<u64>() {
                            return Some(v);
                        }
                    }
                }
            }
        }
        pos = abs + needle.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn parses_webdav_quota_xml() {
        let xml = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:propstat><d:prop><d:quota-used-bytes>1048576</d:quota-used-bytes><d:quota-available-bytes>9437184</d:quota-available-bytes></d:prop></d:propstat></d:response></d:multistatus>"#;
        assert_eq!(extract_xml_u64(xml, "quota-used-bytes"), Some(1048576));
        assert_eq!(extract_xml_u64(xml, "quota-available-bytes"), Some(9437184));
    }

    #[tokio::test]
    async fn webdav_propfind_mkcol_and_put_work_against_mock_server() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let mut methods = Vec::new();
            for _ in 0..5 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = req.lines().next().unwrap_or("");
                let method = first.split_whitespace().next().unwrap_or("").to_string();
                let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
                methods.push((method.clone(), path.clone()));

                let resp = match method.as_str() {
                    "PROPFIND" => {
                        let xml = "<D:multistatus xmlns:D=\"DAV:\"><D:quota-used-bytes>100</D:quota-used-bytes><D:quota-available-bytes>900</D:quota-available-bytes></D:multistatus>";
                        format!("HTTP/1.1 207 Multi-Status\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}", xml.len())
                    }
                    "MKCOL" => "HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                    "HEAD" => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                    "PUT" => "HTTP/1.1 201 Created\r\nETag: \"abc123\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                    _ => "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                };
                sock.write_all(resp.as_bytes()).await.unwrap();
                let _ = sock.shutdown().await;
            }
            methods
        });

        let cfg = WebDavConfig {
            enabled: true,
            endpoint_url: format!("http://{addr}/dav"),
            username: "alice".into(),
            password: Some("secret".into()),
            root_path: "Offload".into(),
            ..Default::default()
        };
        let http = crate::cloud::build_http_client().unwrap();
        let provider = WebDavProvider::from_config(http, &cfg, None).unwrap();

        let about = provider.about().await.unwrap();
        assert_eq!(about.quota_usage, Some(100));
        assert_eq!(about.quota_limit, Some(1000));

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("IMG_0001.JPG");
        std::fs::write(&file, b"hello webdav photo").unwrap();

        let uploaded = provider
            .upload(
                UploadRequest { local_path: &file, remote_path: "2026/IMG_0001.JPG", file_size: 18 },
                &|_| {},
                &|| ControlSignal::Continue,
            )
            .await
            .unwrap();
        assert_eq!(uploaded.id, "Offload/2026/IMG_0001.JPG");
        assert_eq!(uploaded.checksum.as_deref(), Some("abc123"));
        assert!(!uploaded.deduplicated);

        let seen = server.await.unwrap();
        assert_eq!(seen[0].0, "PROPFIND");
        assert_eq!(seen[1], ("MKCOL".into(), "/dav/Offload/".into()));
        assert_eq!(seen[2], ("MKCOL".into(), "/dav/Offload/2026/".into()));
        assert_eq!(seen[3], ("HEAD".into(), "/dav/Offload/2026/IMG_0001.JPG".into()));
        assert_eq!(seen[4], ("PUT".into(), "/dav/Offload/2026/IMG_0001.JPG".into()));
    }
}
