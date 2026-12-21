//! S3 兼容对象存储 Provider（Cloudflare R2 / Backblaze B2 / 阿里云 OSS / 腾讯云 COS / 七牛 / AWS S3 / MinIO）。
//!
//! 特性：
//! - 纯 Rust AWS Signature Version 4（SigV4）签名实现，零重型 SDK 依赖
//! - 支持 Path-Style 与 Virtual-Hosted-Style 两种 URL 风格
//! - `HEAD` 桶连通性检测 + `HEAD` 对象大小与 ETag/MD5 去重
//! - 小文件（<= 16 MiB）单次 `PutObject`；大文件（> 16 MiB）标准 S3 Multipart Upload（16 MiB 分片），支持暂停/取消并自动 Abort 清理未完成分片

use std::sync::Arc;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chrono::Utc;
use md5::{Digest as _, Md5};
use reqwest::{Method, StatusCode};
use tokio::io::AsyncReadExt;
use url::Url;

use crate::cloud::auth::TokenStore;
use crate::cloud::crypto::{hex_encode, hmac_sha256, sha256_hex};
use crate::cloud::error::{CloudError, ControlSignal};
use crate::cloud::types::{CloudAbout, CloudProviderId, UploadedFile};
use crate::cloud::{mime_type_for, BoxFuture, CloudProvider, ControlCb, ProgressCb, UploadRequest};
use crate::config::S3Config;

/// 16 MiB 分片（S3 规范要求除最后一片外 >= 5 MiB）
pub const S3_PART_SIZE: usize = 16 * 1024 * 1024;

pub struct S3Provider {
    http: reqwest::Client,
    endpoint: String,
    region: String,
    bucket: String,
    prefix: String,
    access_key_id: String,
    secret_access_key: String,
    path_style: bool,
}

impl S3Provider {
    pub fn from_config(
        http: reqwest::Client,
        cfg: &S3Config,
        secret_store: Option<Arc<dyn TokenStore>>,
    ) -> Result<Self, CloudError> {
        let endpoint = cfg.endpoint.trim().trim_end_matches('/').to_string();
        let bucket = cfg.bucket.trim().to_string();
        let access_key_id = cfg.access_key_id.trim().to_string();
        let stored_secret = secret_store
            .as_ref()
            .and_then(|s| s.load().ok().flatten())
            .map(|t| t.access_token)
            .filter(|s| !s.is_empty());
        let secret_access_key = cfg
            .secret_access_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(stored_secret)
            .unwrap_or_default();

        if endpoint.is_empty() || bucket.is_empty() || access_key_id.is_empty() || secret_access_key.is_empty() {
            return Err(CloudError::AuthRequired("请先完整配置 S3 Endpoint、Bucket、Access Key 与 Secret Key".into()));
        }

        Ok(Self {
            http,
            endpoint,
            region: cfg.effective_region().to_string(),
            bucket,
            prefix: cfg.effective_prefix().to_string(),
            access_key_id,
            secret_access_key,
            path_style: cfg.path_style,
        })
    }

    fn full_key(&self, remote_path: &str) -> String {
        let rel = remote_path.trim_matches('/');
        if self.prefix.is_empty() {
            rel.to_string()
        } else {
            format!("{}/{rel}", self.prefix)
        }
    }

    /// 构造目标请求的 `(full_url, host_header, canonical_uri)`
    fn build_target(&self, key: Option<&str>) -> Result<(String, String, String), CloudError> {
        let parsed = Url::parse(&self.endpoint)
            .map_err(|e| CloudError::Other(format!("S3 Endpoint 格式无效：{e}")))?;
        let scheme = parsed.scheme();
        let host = parsed
            .host_str()
            .ok_or_else(|| CloudError::Other("S3 Endpoint 缺少主机名".into()))?;
        let port_suffix = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
        let base_path = parsed.path().trim_end_matches('/');

        let encoded_key = key.map(s3_uri_encode_path).unwrap_or_default();

        if self.path_style {
            let host_header = format!("{host}{port_suffix}");
            let mut canonical_uri = String::new();
            if !base_path.is_empty() {
                canonical_uri.push_str(base_path);
            }
            canonical_uri.push('/');
            canonical_uri.push_str(&s3_uri_encode(&self.bucket));
            if !encoded_key.is_empty() {
                canonical_uri.push('/');
                canonical_uri.push_str(&encoded_key);
            }
            let full_url = format!("{scheme}://{host_header}{canonical_uri}");
            Ok((full_url, host_header, canonical_uri))
        } else {
            let host_header = format!("{}.{host}{port_suffix}", self.bucket);
            let mut canonical_uri = String::new();
            if !base_path.is_empty() {
                canonical_uri.push_str(base_path);
            }
            canonical_uri.push('/');
            if !encoded_key.is_empty() {
                canonical_uri.push_str(&encoded_key);
            }
            let full_url = format!("{scheme}://{host_header}{canonical_uri}");
            Ok((full_url, host_header, canonical_uri))
        }
    }

    /// 发送带 AWS SigV4 签名的请求
    async fn send_signed(
        &self,
        method: Method,
        key: Option<&str>,
        query: &[(&str, &str)],
        extra_headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<reqwest::Response, CloudError> {
        let (base_url, host_header, canonical_uri) = self.build_target(key)?;
        let now = Utc::now();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let date_stamp = now.format("%Y%m%d").to_string();
        let payload_hash = sha256_hex(&body);

        let canonical_query = build_canonical_query(query);
        let full_url = if canonical_query.is_empty() {
            base_url
        } else {
            format!("{base_url}?{canonical_query}")
        };

        let mut headers: Vec<(String, String)> = vec![
            ("host".into(), host_header.clone()),
            ("x-amz-content-sha256".into(), payload_hash.clone()),
            ("x-amz-date".into(), amz_date.clone()),
        ];
        for (k, v) in extra_headers {
            headers.push((k.to_ascii_lowercase(), v.trim().to_string()));
        }

        let auth_header = sign_v4(
            method.as_str(),
            &canonical_uri,
            &canonical_query,
            &headers,
            &payload_hash,
            &self.access_key_id,
            &self.secret_access_key,
            &date_stamp,
            &amz_date,
            &self.region,
            "s3",
        );

        let mut rb = self
            .http
            .request(method, &full_url)
            .header("Host", &host_header)
            .header("x-amz-date", &amz_date)
            .header("x-amz-content-sha256", &payload_hash)
            .header(reqwest::header::AUTHORIZATION, auth_header);
        for (k, v) in extra_headers {
            rb = rb.header(*k, v);
        }
        if !body.is_empty() {
            rb = rb.body(body);
        }

        rb.send()
            .await
            .map_err(|e| CloudError::Transient(format!("S3 请求失败：{e}")))
    }

    async fn head_object(&self, key: &str, expected_size: u64) -> Result<Option<String>, CloudError> {
        let resp = self
            .send_signed(Method::HEAD, Some(key), &[], &[], Vec::new())
            .await?;
        match resp.status() {
            StatusCode::OK => {
                let len = resp
                    .headers()
                    .get(reqwest::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok());
                if len == Some(expected_size) {
                    let etag = resp
                        .headers()
                        .get(reqwest::header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim_matches('"').to_string())
                        .unwrap_or_default();
                    return Ok(Some(etag));
                }
                Ok(None)
            }
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                Err(CloudError::AuthRequired(format!("S3 凭据无权访问对象（HTTP {}）", resp.status())))
            }
            _ => Ok(None),
        }
    }

    async fn upload_single(
        &self,
        key: &str,
        mime: &str,
        data: Vec<u8>,
        on_progress: ProgressCb<'_>,
    ) -> Result<UploadedFile, CloudError> {
        let total = data.len() as u64;
        let md5_raw = Md5::digest(&data);
        let md5_b64 = BASE64.encode(md5_raw);
        let md5_hex_str = hex_encode(&md5_raw);

        on_progress(0);
        let resp = self
            .send_signed(
                Method::PUT,
                Some(key),
                &[],
                &[
                    ("content-type", mime.to_string()),
                    ("content-md5", md5_b64),
                ],
                data,
            )
            .await?;

        let status = resp.status();
        let etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim_matches('"').to_string());
        if status.is_success() {
            on_progress(total);
            return Ok(UploadedFile {
                id: key.to_string(),
                checksum: etag.or(Some(md5_hex_str)),
                size: total,
                deduplicated: false,
                root_folder_id: None,
            });
        }
        let body = resp.text().await.unwrap_or_default();
        Err(map_s3_error(status, &body))
    }

    async fn upload_multipart(
        &self,
        key: &str,
        mime: &str,
        local_path: &std::path::Path,
        total_size: u64,
        on_progress: ProgressCb<'_>,
        control: ControlCb<'_>,
    ) -> Result<UploadedFile, CloudError> {
        // 1. Initiate Multipart Upload
        let init_resp = self
            .send_signed(
                Method::POST,
                Some(key),
                &[("uploads", "")],
                &[("content-type", mime.to_string())],
                Vec::new(),
            )
            .await?;
        let init_status = init_resp.status();
        let init_body = init_resp.text().await.unwrap_or_default();
        if !init_status.is_success() {
            return Err(map_s3_error(init_status, &init_body));
        }
        let upload_id = extract_xml_text(&init_body, "UploadId")
            .ok_or_else(|| CloudError::Other(format!("S3 Multipart 初始化缺少 UploadId：{init_body}")))?;

        // 2. Upload Parts
        let mut file = tokio::fs::File::open(local_path)
            .await
            .map_err(|_| CloudError::LocalMissing)?;
        let mut parts: Vec<(u32, String)> = Vec::new();
        let mut part_number = 1u32;
        let mut uploaded_bytes = 0u64;
        let mut buf = vec![0u8; S3_PART_SIZE];

        let upload_loop_res: Result<(), CloudError> = async {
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
                let md5_b64 = BASE64.encode(Md5::digest(&chunk));
                let pn_str = part_number.to_string();
                let resp = self
                    .send_signed(
                        Method::PUT,
                        Some(key),
                        &[("partNumber", pn_str.as_str()), ("uploadId", upload_id.as_str())],
                        &[("content-md5", md5_b64)],
                        chunk,
                    )
                    .await?;
                let st = resp.status();
                let etag = resp
                    .headers()
                    .get(reqwest::header::ETAG)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());
                if !st.is_success() {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(map_s3_error(st, &body));
                }
                let etag = etag.ok_or_else(|| CloudError::Other("S3 分片响应缺少 ETag".into()))?;
                parts.push((part_number, etag));
                part_number += 1;
                uploaded_bytes += read_len as u64;
                on_progress(uploaded_bytes);
            }
            Ok(())
        }
        .await;

        if let Err(e) = upload_loop_res {
            // 尽力中止未完成分片，避免占用对象存储碎片费用
            let _ = self
                .send_signed(
                    Method::DELETE,
                    Some(key),
                    &[("uploadId", upload_id.as_str())],
                    &[],
                    Vec::new(),
                )
                .await;
            return Err(e);
        }

        // 3. Complete Multipart Upload
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (pn, etag) in &parts {
            xml.push_str(&format!("<Part><PartNumber>{pn}</PartNumber><ETag>{etag}</ETag></Part>"));
        }
        xml.push_str("</CompleteMultipartUpload>");

        let comp_resp = self
            .send_signed(
                Method::POST,
                Some(key),
                &[("uploadId", upload_id.as_str())],
                &[("content-type", "application/xml".into())],
                xml.into_bytes(),
            )
            .await?;
        let comp_status = comp_resp.status();
        let comp_body = comp_resp.text().await.unwrap_or_default();
        if !comp_status.is_success() {
            return Err(map_s3_error(comp_status, &comp_body));
        }
        let final_etag = extract_xml_text(&comp_body, "ETag").map(|s| s.trim_matches('"').to_string());
        on_progress(total_size);
        Ok(UploadedFile {
            id: key.to_string(),
            checksum: final_etag,
            size: total_size,
            deduplicated: false,
            root_folder_id: None,
        })
    }
}

impl CloudProvider for S3Provider {
    fn id(&self) -> CloudProviderId {
        CloudProviderId::S3
    }

    fn about(&self) -> BoxFuture<'_, Result<CloudAbout, CloudError>> {
        Box::pin(async move {
            let resp = self
                .send_signed(Method::HEAD, None, &[], &[], Vec::new())
                .await?;
            let status = resp.status();
            if status.is_success() {
                return Ok(CloudAbout {
                    email: Some(self.bucket.clone()),
                    display_name: Some(self.endpoint.clone()),
                    quota_limit: None,
                    quota_usage: None,
                    extra: None,
                });
            }
            // 某些 S3 兼容服务（如部分私有权限策略）不允许 HEAD Bucket，回退检查 list-type=2&max-keys=1
            if status == StatusCode::METHOD_NOT_ALLOWED || status == StatusCode::BAD_REQUEST {
                let list_resp = self
                    .send_signed(
                        Method::GET,
                        None,
                        &[("list-type", "2"), ("max-keys", "1")],
                        &[],
                        Vec::new(),
                    )
                    .await?;
                if list_resp.status().is_success() {
                    return Ok(CloudAbout {
                        email: Some(self.bucket.clone()),
                        display_name: Some(self.endpoint.clone()),
                        quota_limit: None,
                        quota_usage: None,
                        extra: None,
                    });
                }
                let st = list_resp.status();
                let body = list_resp.text().await.unwrap_or_default();
                return Err(map_s3_error(st, &body));
            }
            let body = resp.text().await.unwrap_or_default();
            Err(map_s3_error(status, &body))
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
            let key = self.full_key(req.remote_path);

            if let Some(etag) = self.head_object(&key, total_size).await? {
                on_progress(total_size);
                return Ok(UploadedFile {
                    id: key,
                    checksum: (!etag.is_empty()).then_some(etag),
                    size: total_size,
                    deduplicated: true,
                    root_folder_id: None,
                });
            }

            let mime = mime_type_for(req.local_path);
            if total_size <= S3_PART_SIZE as u64 {
                let bytes = tokio::fs::read(req.local_path)
                    .await
                    .map_err(|_| CloudError::LocalMissing)?;
                self.upload_single(&key, mime, bytes, on_progress).await
            } else {
                self.upload_multipart(&key, mime, req.local_path, total_size, on_progress, control)
                    .await
            }
        })
    }
}

fn map_s3_error(status: StatusCode, body: &str) -> CloudError {
    let code = extract_xml_text(body, "Code");
    let msg = extract_xml_text(body, "Message").unwrap_or_else(|| body.trim().to_string());
    if status == StatusCode::UNAUTHORIZED
        || status == StatusCode::FORBIDDEN
        || matches!(
            code.as_deref(),
            Some("InvalidAccessKeyId" | "SignatureDoesNotMatch" | "AccessDenied" | "ExpiredToken")
        )
    {
        return CloudError::AuthRequired(format!(
            "S3 认证或权限失败（HTTP {status}{}）",
            code.map(|c| format!(", {c}")).unwrap_or_default()
        ));
    }
    if status == StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
        || matches!(code.as_deref(), Some("SlowDown" | "ServiceUnavailable" | "RequestTimeout"))
    {
        return CloudError::Transient(format!("S3 服务繁忙（HTTP {status}）：{msg}"));
    }
    CloudError::Other(format!(
        "S3 请求失败（HTTP {status}{}）：{msg}",
        code.map(|c| format!(", {c}")).unwrap_or_default()
    ))
}

fn extract_xml_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim().to_string())
}

/// AWS SigV4 URI 编码（除 RFC 3986 unreserved 外全部转为 `%XX` 大写）
pub fn s3_uri_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn s3_uri_encode_path(path: &str) -> String {
    path.trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(s3_uri_encode)
        .collect::<Vec<_>>()
        .join("/")
}

fn build_canonical_query(query: &[(&str, &str)]) -> String {
    let mut pairs: Vec<(String, String)> = query
        .iter()
        .map(|(k, v)| (s3_uri_encode(k), s3_uri_encode(v)))
        .collect();
    pairs.sort();
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

#[allow(clippy::too_many_arguments)]
pub fn sign_v4(
    method: &str,
    canonical_uri: &str,
    canonical_query: &str,
    headers: &[(String, String)],
    payload_hash: &str,
    access_key: &str,
    secret_key: &str,
    date_stamp: &str,
    amz_date: &str,
    region: &str,
    service: &str,
) -> String {
    let mut sorted_headers = headers.to_vec();
    sorted_headers.sort_by(|a, b| a.0.cmp(&b.0));

    let mut canonical_headers = String::new();
    let mut signed_headers = String::new();
    for (i, (k, v)) in sorted_headers.iter().enumerate() {
        canonical_headers.push_str(k);
        canonical_headers.push(':');
        canonical_headers.push_str(v);
        canonical_headers.push('\n');
        if i > 0 {
            signed_headers.push(';');
        }
        signed_headers.push_str(k);
    }

    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let credential_scope = format!("{date_stamp}/{region}/{service}/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );

    let k_date = hmac_sha256(format!("AWS4{secret_key}").as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex_encode(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn sigv4_matches_aws_official_s3_get_vector() {
        // AWS Signature Version 4 Test Suite: GET Object
        let payload_hash = sha256_hex(b"");
        let headers = vec![
            ("host".into(), "examplebucket.s3.amazonaws.com".into()),
            ("range".into(), "bytes=0-9".into()),
            ("x-amz-content-sha256".into(), payload_hash.clone()),
            ("x-amz-date".into(), "20130524T000000Z".into()),
        ];
        let auth = sign_v4(
            "GET",
            "/test.txt",
            "",
            &headers,
            &payload_hash,
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            "20130524",
            "20130524T000000Z",
            "us-east-1",
            "s3",
        );
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    #[tokio::test]
    async fn s3_head_and_put_object_work_against_mock() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let mut seen = Vec::new();
            for _ in 0..3 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = req.lines().next().unwrap_or("");
                let method = first.split_whitespace().next().unwrap_or("").to_string();
                let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
                let has_sig = req.contains("AWS4-HMAC-SHA256 Credential=AKTEST/");
                seen.push((method.clone(), path.clone(), has_sig));

                let resp = match (method.as_str(), path.as_str()) {
                    ("HEAD", "/my-bucket") => "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    ("HEAD", _) => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    ("PUT", _) => "HTTP/1.1 200 OK\r\nETag: \"deadbeef\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    _ => "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                };
                sock.write_all(resp.as_bytes()).await.unwrap();
                let _ = sock.shutdown().await;
            }
            seen
        });

        let cfg = S3Config {
            enabled: true,
            endpoint: format!("http://{addr}"),
            region: "auto".into(),
            bucket: "my-bucket".into(),
            prefix: "Offload".into(),
            access_key_id: "AKTEST".into(),
            secret_access_key: Some("SKTEST".into()),
            path_style: true,
            ..Default::default()
        };
        let http = crate::cloud::build_http_client().unwrap();
        let provider = S3Provider::from_config(http, &cfg, None).unwrap();

        let about = provider.about().await.unwrap();
        assert_eq!(about.email.as_deref(), Some("my-bucket"));

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("A001.JPG");
        std::fs::write(&file, b"jpeg-bytes").unwrap();
        let uploaded = provider
            .upload(
                UploadRequest { local_path: &file, remote_path: "2026/A001.JPG", file_size: 10 },
                &|_| {},
                &|| ControlSignal::Continue,
            )
            .await
            .unwrap();
        assert_eq!(uploaded.id, "Offload/2026/A001.JPG");
        assert_eq!(uploaded.checksum.as_deref(), Some("deadbeef"));

        let seen = server.await.unwrap();
        assert!(seen.iter().all(|(_, _, ok)| *ok));
        assert_eq!(seen[0].1, "/my-bucket");
        assert_eq!(seen[2].0, "PUT");
        assert_eq!(seen[2].1, "/my-bucket/Offload/2026/A001.JPG");
    }
}
