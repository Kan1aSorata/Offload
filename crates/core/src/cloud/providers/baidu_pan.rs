//! 百度网盘开放平台 Provider（OAuth 2.0 + `/apps/<app_name>/` 沙箱目录 + 4 MiB 分片/秒传）。
//!
//! 官方标准上传三步走：
//! 1. 按固定 4 MiB 切块计算 `block_list`（各片 MD5 列表），调用 `precreate` 预上传（命中秒传直接完成，否则返回 `uploadid` 与待传分片列表支持断点续传）
//! 2. 调用 `superfile2` 按 `partseq` 上传分片（multipart/form-data 字段 `file`）
//! 3. 调用 `create` 合并落盘生成 `fs_id`

use std::sync::Arc;

use md5::{Digest as _, Md5};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::Mutex;

use crate::cloud::auth::{
    refresh_access_token, OAuthCredentials, OAuthEndpoints, OAuthFlowConfig, TokenData, TokenStore,
};
use crate::cloud::crypto::hex_encode;
use crate::cloud::error::{CloudError, ControlSignal};
use crate::cloud::types::{CloudAbout, CloudProviderId, UploadedFile};
use crate::cloud::{BoxFuture, CloudProvider, ControlCb, ProgressCb, UploadRequest};
use crate::config::BaiduPanConfig;

/// 百度网盘开放平台标准分片大小：4 MiB
pub const BAIDU_SLICE_SIZE: usize = 4 * 1024 * 1024;
pub const BAIDU_SCOPE: &str = "basic,netdisk";

#[derive(Debug, Clone)]
pub struct BaiduPanEndpoints {
    pub pan_base: String,
    pub pcs_upload_base: String,
    pub oauth: OAuthEndpoints,
}

impl Default for BaiduPanEndpoints {
    fn default() -> Self {
        Self {
            pan_base: "https://pan.baidu.com".into(),
            pcs_upload_base: "https://d.pcs.baidu.com".into(),
            oauth: OAuthEndpoints {
                auth_url: "https://openapi.baidu.com/oauth/2.0/authorize".into(),
                token_url: "https://openapi.baidu.com/oauth/2.0/token".into(),
                revoke_url: None,
            },
        }
    }
}

pub fn oauth_flow() -> OAuthFlowConfig {
    let ep = BaiduPanEndpoints::default();
    OAuthFlowConfig {
        provider_name: "百度网盘".into(),
        endpoints: ep.oauth,
        scope: BAIDU_SCOPE.into(),
        use_pkce: false,
        token_json_body: false,
        extra_auth_params: vec![("display".into(), "page".into())],
        callback_path: "/oauth2/callback".into(),
        preferred_port: 0,
    }
}

pub struct BaiduPanProvider {
    http: reqwest::Client,
    endpoints: BaiduPanEndpoints,
    creds: Option<OAuthCredentials>,
    token_store: Arc<dyn TokenStore>,
    token_cache: Mutex<Option<TokenData>>,
    app_name: String,
    root_folder: String,
    max_file_size: u64,
}

impl BaiduPanProvider {
    pub fn from_config(
        http: reqwest::Client,
        cfg: &BaiduPanConfig,
        token_store: Arc<dyn TokenStore>,
    ) -> Self {
        Self::with_endpoints(http, cfg, token_store, BaiduPanEndpoints::default())
    }

    pub fn with_endpoints(
        http: reqwest::Client,
        cfg: &BaiduPanConfig,
        token_store: Arc<dyn TokenStore>,
        endpoints: BaiduPanEndpoints,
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
            app_name: cfg.effective_app_name().to_string(),
            root_folder: cfg.effective_root_folder().to_string(),
            max_file_size: cfg.max_file_size(),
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
            return Err(CloudError::AuthRequired("尚未连接百度网盘账号".into()));
        };
        if !force_refresh && !current.is_expired() {
            return Ok(current.access_token);
        }
        let Some(refresh_tok) = current.refresh_token.as_deref() else {
            return Err(CloudError::AuthRequired("缺少 refresh_token，请重新连接百度网盘".into()));
        };
        let Some(creds) = self.creds.as_ref() else {
            return Err(CloudError::AuthRequired("未配置百度网盘 AppKey / SecretKey".into()));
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
                if msg.contains("invalid_grant") || msg.contains("expired_token") {
                    Err(CloudError::AuthRequired(msg))
                } else {
                    Err(CloudError::Transient(msg))
                }
            }
        }
    }

    fn remote_full_path(&self, remote_path: &str) -> String {
        let rel = remote_path.trim_matches('/');
        if self.root_folder.is_empty() {
            format!("/apps/{}/{rel}", self.app_name)
        } else {
            format!("/apps/{}/{}/{rel}", self.app_name, self.root_folder)
        }
    }

    async fn compute_block_md5s(path: &std::path::Path) -> Result<(Vec<String>, String), CloudError> {
        let mut f = tokio::fs::File::open(path)
            .await
            .map_err(|_| CloudError::LocalMissing)?;
        let mut whole_md5 = Md5::new();
        let mut block_md5s = Vec::new();
        let mut buf = vec![0u8; BAIDU_SLICE_SIZE];

        loop {
            let mut read_len = 0usize;
            while read_len < buf.len() {
                let n = f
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
            whole_md5.update(&buf[..read_len]);
            block_md5s.push(hex_encode(&Md5::digest(&buf[..read_len])));
        }
        if block_md5s.is_empty() {
            // 0 字节文件仍需提供一个空块 MD5
            block_md5s.push(hex_encode(&Md5::digest(b"")));
        }
        Ok((block_md5s, hex_encode(&whole_md5.finalize())))
    }
}

impl CloudProvider for BaiduPanProvider {
    fn id(&self) -> CloudProviderId {
        CloudProviderId::BaiduPan
    }

    fn about(&self) -> BoxFuture<'_, Result<CloudAbout, CloudError>> {
        Box::pin(async move {
            #[derive(Deserialize)]
            struct UinfoResp {
                #[serde(default)]
                errno: i64,
                baidu_name: Option<String>,
                netdisk_name: Option<String>,
                vip_type: Option<u8>,
            }
            #[derive(Deserialize)]
            struct QuotaResp {
                #[serde(default)]
                errno: i64,
                total: Option<u64>,
                used: Option<u64>,
            }

            let tok = self.valid_access_token(false).await?;
            let uinfo_url = format!("{}/rest/2.0/xpan/nas", self.endpoints.pan_base);
            let resp = self
                .http
                .get(&uinfo_url)
                .query(&[("method", "uinfo"), ("access_token", tok.as_str())])
                .send()
                .await
                .map_err(|e| CloudError::Transient(format!("查询百度网盘用户信息失败：{e}")))?;
            let text = resp.text().await.unwrap_or_default();
            let uinfo: UinfoResp = serde_json::from_str(&text)
                .map_err(|e| CloudError::Other(format!("解析百度网盘用户信息失败：{e}")))?;
            if uinfo.errno != 0 {
                return Err(map_baidu_errno(uinfo.errno, &text));
            }

            let quota_url = format!("{}/api/quota", self.endpoints.pan_base);
            let mut quota_limit = None;
            let mut quota_usage = None;
            if let Ok(qr) = self
                .http
                .get(&quota_url)
                .query(&[("access_token", tok.as_str()), ("checkfree", "1"), ("checkexpire", "1")])
                .send()
                .await
            {
                if let Ok(q) = qr.json::<QuotaResp>().await {
                    if q.errno == 0 {
                        quota_limit = q.total;
                        quota_usage = q.used;
                    }
                }
            }

            let name = uinfo
                .netdisk_name
                .filter(|s| !s.is_empty())
                .or(uinfo.baidu_name);
            let extra = uinfo.vip_type.map(|v| serde_json::json!({ "vip_type": v }));

            Ok(CloudAbout {
                email: None,
                display_name: name,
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
            if total_size > self.max_file_size {
                return Err(CloudError::FileTooLarge(format!(
                    "当前百度网盘账号单文件上限 {} GB，文件大小 {} bytes",
                    self.max_file_size / (1024 * 1024 * 1024),
                    total_size
                )));
            }

            let tok = self.valid_access_token(false).await?;
            let remote_full = self.remote_full_path(req.remote_path);
            let (block_md5s, whole_md5) = Self::compute_block_md5s(req.local_path).await?;
            let block_list_json = serde_json::to_string(&block_md5s)
                .map_err(|e| CloudError::Other(e.to_string()))?;

            // Step 1: precreate（探测秒传 / 断点续传）
            #[derive(Deserialize)]
            struct PrecreateInfo {
                fs_id: Option<u64>,
                md5: Option<String>,
            }
            #[derive(Deserialize)]
            struct PrecreateResp {
                #[serde(default)]
                errno: i64,
                #[serde(default)]
                return_type: i32,
                #[serde(default)]
                uploadid: Option<String>,
                #[serde(default)]
                block_list: Vec<usize>,
                #[serde(default)]
                info: Option<PrecreateInfo>,
            }

            let pre_url = format!("{}/rest/2.0/xpan/file", self.endpoints.pan_base);
            let size_str = total_size.to_string();
            let pre_resp = self
                .http
                .post(&pre_url)
                .query(&[("method", "precreate"), ("access_token", tok.as_str())])
                .form(&[
                    ("path", remote_full.as_str()),
                    ("size", size_str.as_str()),
                    ("isdir", "0"),
                    ("autoinit", "1"),
                    ("rtype", "3"),
                    ("block_list", block_list_json.as_str()),
                ])
                .send()
                .await
                .map_err(|e| CloudError::Transient(format!("百度网盘 precreate 失败：{e}")))?;
            let pre_text = pre_resp.text().await.unwrap_or_default();
            let pre: PrecreateResp = serde_json::from_str(&pre_text)
                .map_err(|e| CloudError::Other(format!("解析百度网盘 precreate 响应失败：{e}")))?;
            if pre.errno != 0 {
                return Err(map_baidu_errno(pre.errno, &pre_text));
            }

            // return_type == 2 表示云端已存在，直接秒传完成
            if pre.return_type == 2 {
                on_progress(total_size);
                let fs_id = pre
                    .info
                    .as_ref()
                    .and_then(|i| i.fs_id)
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| remote_full.clone());
                let md5 = pre.info.and_then(|i| i.md5).or(Some(whole_md5));
                return Ok(UploadedFile {
                    id: fs_id,
                    checksum: md5,
                    size: total_size,
                    deduplicated: true,
                    root_folder_id: None,
                });
            }

            let uploadid = pre
                .uploadid
                .filter(|s| !s.is_empty())
                .ok_or_else(|| CloudError::Other(format!("百度网盘 precreate 缺少 uploadid：{pre_text}")))?;

            // Step 2: superfile2 逐片上传（若服务端返回了待传分片列表则仅传缺失片）
            let pending_parts: Vec<usize> = if pre.block_list.is_empty() {
                (0..block_md5s.len()).collect()
            } else {
                pre.block_list
            };

            let mut file = tokio::fs::File::open(req.local_path)
                .await
                .map_err(|_| CloudError::LocalMissing)?;
            let mut uploaded_md5s = block_md5s.clone();
            let mut completed_bytes: u64 = total_size
                .saturating_sub((pending_parts.len() as u64) * (BAIDU_SLICE_SIZE as u64));
            on_progress(completed_bytes.min(total_size));

            #[derive(Deserialize)]
            struct SliceResp {
                #[serde(default)]
                md5: Option<String>,
                #[serde(default)]
                error_code: Option<i64>,
                #[serde(default)]
                error_msg: Option<String>,
            }

            let slice_url = format!("{}/rest/2.0/pcs/superfile2", self.endpoints.pcs_upload_base);
            for part_idx in pending_parts {
                match control() {
                    ControlSignal::Pause => return Err(CloudError::Paused),
                    ControlSignal::Cancel => return Err(CloudError::Cancelled),
                    ControlSignal::Continue => {}
                }

                let offset = (part_idx as u64) * (BAIDU_SLICE_SIZE as u64);
                let want = (total_size.saturating_sub(offset)).min(BAIDU_SLICE_SIZE as u64) as usize;
                let mut chunk = vec![0u8; want];
                if want > 0 {
                    file.seek(std::io::SeekFrom::Start(offset))
                        .await
                        .map_err(|e| CloudError::Other(format!("定位分片偏移失败：{e}")))?;
                    file.read_exact(&mut chunk)
                        .await
                        .map_err(|e| CloudError::Other(format!("读取分片数据失败：{e}")))?;
                }

                // 手动构造标准 multipart/form-data，避免额外开启 reqwest multipart 特性
                let boundary = format!("----OffloadBaiduBoundary{:016x}", rand::random::<u64>());
                let mut body_bytes = Vec::with_capacity(chunk.len() + 256);
                body_bytes.extend_from_slice(
                    format!(
                        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"part_{part_idx}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
                    )
                    .as_bytes(),
                );
                body_bytes.extend_from_slice(&chunk);
                body_bytes.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

                let seq_str = part_idx.to_string();
                let resp = self
                    .http
                    .post(&slice_url)
                    .query(&[
                        ("method", "upload"),
                        ("access_token", tok.as_str()),
                        ("type", "tmpfile"),
                        ("path", remote_full.as_str()),
                        ("uploadid", uploadid.as_str()),
                        ("partseq", seq_str.as_str()),
                    ])
                    .header(
                        reqwest::header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(body_bytes)
                    .send()
                    .await
                    .map_err(|e| CloudError::Transient(format!("百度网盘分片 {part_idx} 上传失败：{e}")))?;

                let st = resp.status();
                let txt = resp.text().await.unwrap_or_default();
                if !st.is_success() {
                    return Err(CloudError::Transient(format!(
                        "百度网盘分片 {part_idx} 响应异常（HTTP {st}）：{txt}"
                    )));
                }
                let parsed: SliceResp = serde_json::from_str(&txt)
                    .map_err(|e| CloudError::Other(format!("解析分片响应失败：{e}")))?;
                if let Some(ec) = parsed.error_code.filter(|&c| c != 0) {
                    return Err(map_baidu_errno(ec, parsed.error_msg.as_deref().unwrap_or(&txt)));
                }
                if let Some(m) = parsed.md5 {
                    if let Some(slot) = uploaded_md5s.get_mut(part_idx) {
                        *slot = m;
                    }
                }
                completed_bytes = (completed_bytes + want as u64).min(total_size);
                on_progress(completed_bytes);
            }

            // Step 3: create 合并文件
            #[derive(Deserialize)]
            struct CreateResp {
                #[serde(default)]
                errno: i64,
                #[serde(default)]
                fs_id: Option<u64>,
                #[serde(default)]
                md5: Option<String>,
            }
            let final_block_list = serde_json::to_string(&uploaded_md5s)
                .map_err(|e| CloudError::Other(e.to_string()))?;
            let create_resp = self
                .http
                .post(&pre_url)
                .query(&[("method", "create"), ("access_token", tok.as_str())])
                .form(&[
                    ("path", remote_full.as_str()),
                    ("size", size_str.as_str()),
                    ("isdir", "0"),
                    ("rtype", "3"),
                    ("uploadid", uploadid.as_str()),
                    ("block_list", final_block_list.as_str()),
                ])
                .send()
                .await
                .map_err(|e| CloudError::Transient(format!("百度网盘合并文件失败：{e}")))?;
            let create_text = create_resp.text().await.unwrap_or_default();
            let created: CreateResp = serde_json::from_str(&create_text)
                .map_err(|e| CloudError::Other(format!("解析百度网盘 create 响应失败：{e}")))?;
            if created.errno != 0 {
                return Err(map_baidu_errno(created.errno, &create_text));
            }

            on_progress(total_size);
            Ok(UploadedFile {
                id: created
                    .fs_id
                    .map(|id| id.to_string())
                    .unwrap_or(remote_full),
                checksum: created.md5.or(Some(whole_md5)),
                size: total_size,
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

fn map_baidu_errno(errno: i64, raw: &str) -> CloudError {
    match errno {
        -6 | 110 | 111 | 42001 => CloudError::AuthRequired(format!("百度网盘授权失效（errno={errno}）")),
        31075 | 31112 => CloudError::QuotaExceeded,
        31064 => CloudError::FileTooLarge("文件超过当前百度网盘会员单文件大小上限".into()),
        10 | 31024 | 31363 | 31364 => CloudError::Transient(format!("百度网盘临时错误（errno={errno}）：{raw}")),
        _ => CloudError::Other(format!("百度网盘接口错误（errno={errno}）：{raw}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::auth::DefaultTokenStore;
    use crate::progress::unix_now;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn baidu_pan_three_step_upload_works_against_mock() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for _ in 0..5 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 32768];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = req.lines().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("");

                let json = if path.contains("method=uinfo") {
                    r#"{"errno":0,"netdisk_name":"摄影师小张","vip_type":2}"#
                } else if path.contains("/api/quota") {
                    r#"{"errno":0,"total":5497558138880,"used":1048576}"#
                } else if path.contains("method=precreate") {
                    r#"{"errno":0,"return_type":1,"uploadid":"up-123","block_list":[0]}"#
                } else if path.contains("/pcs/superfile2") {
                    r#"{"md5":"5d41402abc4b2a76b9719d911017c592"}"#
                } else if path.contains("method=create") {
                    r#"{"errno":0,"fs_id":99887766,"md5":"5d41402abc4b2a76b9719d911017c592"}"#
                } else {
                    r#"{"errno":-1}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                    json.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
                let _ = sock.shutdown().await;
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DefaultTokenStore::file_only(dir.path().join("bd-tok.json")));
        store
            .save(&TokenData {
                access_token: "bd-access".into(),
                refresh_token: Some("bd-refresh".into()),
                expires_at: unix_now() + 3600,
                scope: None,
            })
            .unwrap();

        let cfg = BaiduPanConfig {
            enabled: true,
            app_name: "Offload".into(),
            root_folder: "Camera".into(),
            client_id: Some("ak".into()),
            client_secret: Some("sk".into()),
            ..Default::default()
        };
        let base = format!("http://{addr}");
        let ep = BaiduPanEndpoints {
            pan_base: base.clone(),
            pcs_upload_base: base,
            oauth: BaiduPanEndpoints::default().oauth,
        };
        let provider = BaiduPanProvider::with_endpoints(crate::cloud::build_http_client().unwrap(), &cfg, store, ep);

        let about = provider.about().await.unwrap();
        assert_eq!(about.display_name.as_deref(), Some("摄影师小张"));
        assert_eq!(about.quota_limit, Some(5497558138880));

        let file = dir.path().join("P1000.JPG");
        std::fs::write(&file, b"hello").unwrap();
        let uploaded = provider
            .upload(
                UploadRequest { local_path: &file, remote_path: "2026/P1000.JPG", file_size: 5 },
                &|_| {},
                &|| ControlSignal::Continue,
            )
            .await
            .unwrap();
        assert_eq!(uploaded.id, "99887766");
        assert!(!uploaded.deduplicated);
        server.await.unwrap();
    }
}
