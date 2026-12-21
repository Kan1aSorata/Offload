//! 统一多云盘自动备份框架。
//!
//! 支持 7 个云端存储目标（可同时开启多个目标并行同步，互不阻塞）：
//! - 第一梯队（通用协议）：WebDAV（NAS / 坚果云 / Nextcloud / OpenList 夸克·115）、S3 兼容（R2 / B2 / 阿里云 OSS / 腾讯云 COS / 七牛 / AWS S3 / MinIO）
//! - 第二梯队（官方开放平台）：Google Drive、OneDrive、百度网盘、阿里云盘、Dropbox

pub mod auth;
pub mod crypto;
pub mod error;
pub mod manager;
pub mod providers;
pub mod types;
pub mod worker;

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::config::{CloudUploadFilter, Config};
use crate::gdrive::{self, DriveEndpoints};
use crate::i18n::Locale;

pub use auth::{
    authorize_interactive, default_token_path_for, parse_google_credentials_json, DefaultTokenStore,
    OAuthCredentials, OAuthEndpoints, OAuthFlowConfig, TokenData, TokenStore,
};
pub use error::{CloudError, ControlSignal};
pub use manager::{CloudManager, MultiCloudNotifier};
pub use types::{
    AuthKind, CloudAbout, CloudAccountStatus, CloudCommand, CloudProgress, CloudProviderId,
    CloudSnapshot, CloudState, MultiCloudSnapshot, UploadedFile,
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type ProgressCb<'a> = &'a (dyn Fn(u64) + Send + Sync);
pub type ControlCb<'a> = &'a (dyn Fn() -> ControlSignal + Send + Sync);

#[derive(Debug, Clone, Copy)]
pub struct UploadRequest<'a> {
    pub local_path: &'a Path,
    pub remote_path: &'a str,
    pub file_size: u64,
}

/// 统一云端存储 Provider 抽象：负责账号/连通性查询与单文件上传（含秒传/去重/分片）。
pub trait CloudProvider: Send + Sync {
    fn id(&self) -> CloudProviderId;

    fn about(&self) -> BoxFuture<'_, Result<CloudAbout, CloudError>>;

    fn upload<'a>(
        &'a self,
        req: UploadRequest<'a>,
        on_progress: ProgressCb<'a>,
        control: ControlCb<'a>,
    ) -> BoxFuture<'a, Result<UploadedFile, CloudError>>;

    fn clear_caches(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// 常规图片扩展名（小写）
const PHOTO_EXTS: &[&str] = &["jpg", "jpeg", "png", "heic", "heif", "hif", "tif", "tiff", "webp"];

/// 相机 RAW 扩展名（小写）
const RAW_EXTS: &[&str] = &[
    "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef",
    "srw", "gpr", "x3f", "3fr", "iiq",
];

/// 判断一个本地文件是否符合云端同步范围
pub fn should_upload(path: &Path, filter: CloudUploadFilter) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if name.starts_with('.') {
        return false;
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    match filter {
        CloudUploadFilter::PhotosOnly => ext.as_deref().is_some_and(|e| PHOTO_EXTS.contains(&e)),
        CloudUploadFilter::PhotosAndRaw => {
            ext.as_deref().is_some_and(|e| PHOTO_EXTS.contains(&e) || RAW_EXTS.contains(&e))
        }
        CloudUploadFilter::AllMedia => true,
    }
}

/// 把本地备份文件路径转为相对于 `target_root` 的 POSIX 路径（如 `2026/10/20/IMG_0001.JPG`）
pub fn relative_remote_path(target_root: &Path, dest_path: &Path) -> String {
    let rel = dest_path.strip_prefix(target_root).unwrap_or(dest_path);
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        dest_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into())
    } else {
        parts.join("/")
    }
}

/// 拆分为 `(子目录列表, 文件名)`
pub fn split_remote_path(remote_path: &str, fallback_name: &str) -> (Vec<String>, String) {
    let mut parts: Vec<String> = remote_path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let name = parts.pop().unwrap_or_else(|| fallback_name.to_string());
    (parts, name)
}

/// 对路径的每一段做 RFC 3986 百分号编码（保留 `/` 分隔符）
pub fn percent_encode_path_segments(path: &str) -> String {
    path.trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| {
            let mut out = String::with_capacity(seg.len());
            for b in seg.as_bytes() {
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                    out.push(*b as char);
                } else {
                    out.push_str(&format!("%{:02X}", b));
                }
            }
            out
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// 根据文件扩展名推断上传用的 MIME 类型
pub fn mime_type_for(path: &Path) -> &'static str {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return "application/octet-stream";
    };
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "heic" | "hif" => "image/heic",
        "heif" => "image/heif",
        "tif" | "tiff" => "image/tiff",
        "webp" => "image/webp",
        "dng" => "image/x-adobe-dng",
        "cr2" => "image/x-canon-cr2",
        "cr3" => "image/x-canon-cr3",
        "arw" => "image/x-sony-arw",
        "nef" => "image/x-nikon-nef",
        "raf" => "image/x-fuji-raf",
        "orf" => "image/x-olympus-orf",
        "rw2" => "image/x-panasonic-rw2",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "xml" => "application/xml",
        "xmp" => "application/rdf+xml",
        _ => "application/octet-stream",
    }
}

pub fn build_http_client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(120))
        .build()?)
}

/// 按配置构造对应的 `CloudProvider` 实例
pub fn build_provider_client(
    id: CloudProviderId,
    http: reqwest::Client,
    cfg: &Config,
    token_store: Arc<dyn TokenStore>,
) -> Result<Box<dyn CloudProvider>, CloudError> {
    match id {
        CloudProviderId::GoogleDrive => Ok(Box::new(providers::gdrive::GoogleDriveProvider::from_config(
            http,
            &cfg.gdrive,
            token_store,
            DriveEndpoints::default(),
        ))),
        CloudProviderId::Webdav => Ok(Box::new(providers::webdav::WebDavProvider::from_config(
            http,
            &cfg.cloud.webdav,
            Some(token_store),
        )?)),
        CloudProviderId::S3 => Ok(Box::new(providers::s3::S3Provider::from_config(
            http,
            &cfg.cloud.s3,
            Some(token_store),
        )?)),
        CloudProviderId::OneDrive => Ok(Box::new(providers::onedrive::OneDriveProvider::from_config(
            http,
            &cfg.cloud.onedrive,
            token_store,
        ))),
        CloudProviderId::BaiduPan => Ok(Box::new(providers::baidu_pan::BaiduPanProvider::from_config(
            http,
            &cfg.cloud.baidu_pan,
            token_store,
        ))),
        CloudProviderId::AliyunDrive => Ok(Box::new(providers::aliyun_drive::AliyunDriveProvider::from_config(
            http,
            &cfg.cloud.aliyun_drive,
            token_store,
        ))),
        CloudProviderId::Dropbox => Ok(Box::new(providers::dropbox::DropboxProvider::from_config(
            http,
            &cfg.cloud.dropbox,
            token_store,
        ))),
    }
}

/// 发起交互式连接（OAuth 类 Provider 启动本地回环浏览器授权；WebDAV / S3 则执行连通性校验并落盘密文）
pub async fn connect_provider<F>(
    id: CloudProviderId,
    cfg: &Config,
    token_store: Arc<dyn TokenStore>,
    locale: Locale,
    open_browser: F,
) -> anyhow::Result<CloudAbout>
where
    F: FnOnce(&str) -> anyhow::Result<()>,
{
    let http = build_http_client()?;
    match id {
        CloudProviderId::GoogleDrive => {
            let about = gdrive::connect_account(&cfg.gdrive, token_store, locale, open_browser).await?;
            Ok(CloudAbout {
                email: about.email,
                display_name: about.display_name,
                quota_limit: about.quota_limit,
                quota_usage: about.quota_usage,
                extra: None,
            })
        }
        CloudProviderId::OneDrive => {
            let client_id = cfg
                .cloud
                .onedrive
                .effective_client_id()
                .ok_or_else(|| anyhow::anyhow!("请先填写 OneDrive (Microsoft Entra) Client ID"))?
                .to_string();
            let creds = OAuthCredentials { client_id, client_secret: None };
            let flow = providers::onedrive::oauth_flow(&cfg.cloud.onedrive);
            let token = authorize_interactive(&http, &creds, &flow, locale, open_browser, Duration::from_secs(300)).await?;
            token_store.save(&token)?;
            let cli = providers::onedrive::OneDriveProvider::from_config(http, &cfg.cloud.onedrive, token_store);
            Ok(cli.about().await.unwrap_or_default())
        }
        CloudProviderId::BaiduPan => {
            let client_id = cfg
                .cloud
                .baidu_pan
                .effective_client_id()
                .ok_or_else(|| anyhow::anyhow!("请先填写百度网盘开放平台 AppKey"))?
                .to_string();
            let client_secret = cfg
                .cloud
                .baidu_pan
                .effective_client_secret()
                .ok_or_else(|| anyhow::anyhow!("请先填写百度网盘开放平台 SecretKey"))?
                .to_string();
            let creds = OAuthCredentials {
                client_id,
                client_secret: Some(client_secret),
            };
            let flow = providers::baidu_pan::oauth_flow();
            let token = authorize_interactive(&http, &creds, &flow, locale, open_browser, Duration::from_secs(300)).await?;
            token_store.save(&token)?;
            let cli = providers::baidu_pan::BaiduPanProvider::from_config(http, &cfg.cloud.baidu_pan, token_store);
            Ok(cli.about().await.unwrap_or_default())
        }
        CloudProviderId::AliyunDrive => {
            let client_id = cfg
                .cloud
                .aliyun_drive
                .effective_client_id()
                .ok_or_else(|| anyhow::anyhow!("请先填写阿里云盘开放平台 App ID"))?
                .to_string();
            let client_secret = cfg.cloud.aliyun_drive.effective_client_secret().map(str::to_string);
            let creds = OAuthCredentials { client_id, client_secret };
            let flow = providers::aliyun_drive::oauth_flow();
            let token = authorize_interactive(&http, &creds, &flow, locale, open_browser, Duration::from_secs(300)).await?;
            token_store.save(&token)?;
            let cli = providers::aliyun_drive::AliyunDriveProvider::from_config(http, &cfg.cloud.aliyun_drive, token_store);
            Ok(cli.about().await.unwrap_or_default())
        }
        CloudProviderId::Dropbox => {
            let client_id = cfg
                .cloud
                .dropbox
                .effective_client_id()
                .ok_or_else(|| anyhow::anyhow!("请先填写 Dropbox App Key"))?
                .to_string();
            let client_secret = cfg.cloud.dropbox.effective_client_secret().map(str::to_string);
            let creds = OAuthCredentials { client_id, client_secret };
            let flow = providers::dropbox::oauth_flow();
            let token = authorize_interactive(&http, &creds, &flow, locale, open_browser, Duration::from_secs(300)).await?;
            token_store.save(&token)?;
            let cli = providers::dropbox::DropboxProvider::from_config(http, &cfg.cloud.dropbox, token_store);
            Ok(cli.about().await.unwrap_or_default())
        }
        CloudProviderId::Webdav => {
            let cli = providers::webdav::WebDavProvider::from_config(http, &cfg.cloud.webdav, Some(token_store.clone()))?;
            let about = cli.about().await?;
            if let Some(pwd) = cfg.cloud.webdav.password.as_deref().filter(|s| !s.is_empty()) {
                let _ = token_store.save(&TokenData {
                    access_token: pwd.to_string(),
                    refresh_token: None,
                    expires_at: i64::MAX / 2,
                    scope: Some("webdav".into()),
                });
            }
            Ok(about)
        }
        CloudProviderId::S3 => {
            let cli = providers::s3::S3Provider::from_config(http, &cfg.cloud.s3, Some(token_store.clone()))?;
            let about = cli.about().await?;
            if let Some(sk) = cfg.cloud.s3.secret_access_key.as_deref().filter(|s| !s.is_empty()) {
                let _ = token_store.save(&TokenData {
                    access_token: sk.to_string(),
                    refresh_token: None,
                    expires_at: i64::MAX / 2,
                    scope: Some("s3".into()),
                });
            }
            Ok(about)
        }
    }
}

/// 查询指定 Provider 的当前连接状态与配额
pub async fn fetch_provider_status(
    id: CloudProviderId,
    cfg: &Config,
    token_store: Arc<dyn TokenStore>,
    fetch_remote: bool,
) -> CloudAccountStatus {
    let has_token = token_store.load().ok().flatten().is_some();
    let (connected, has_builtin, has_creds, scope, cfg_email, cfg_name) = match id {
        CloudProviderId::GoogleDrive => (
            has_token,
            crate::config::GoogleDriveConfig::has_builtin_credentials(),
            cfg.gdrive.has_credentials(),
            gdrive::DRIVE_FILE_SCOPE.to_string(),
            cfg.gdrive.account_email.clone(),
            cfg.gdrive.account_name.clone(),
        ),
        CloudProviderId::Webdav => (
            cfg.cloud.webdav.has_credentials() && (has_token || cfg.cloud.webdav.enabled),
            false,
            cfg.cloud.webdav.has_credentials(),
            "WebDAV (PROPFIND / MKCOL / PUT)".to_string(),
            (!cfg.cloud.webdav.username.trim().is_empty()).then(|| cfg.cloud.webdav.username.clone()),
            (!cfg.cloud.webdav.endpoint_url.trim().is_empty()).then(|| cfg.cloud.webdav.endpoint_url.clone()),
        ),
        CloudProviderId::S3 => (
            cfg.cloud.s3.has_credentials()
                && (has_token || cfg.cloud.s3.secret_access_key.as_deref().is_some_and(|s| !s.trim().is_empty())),
            false,
            cfg.cloud.s3.has_credentials(),
            "AWS SigV4 (PutObject / Multipart)".to_string(),
            (!cfg.cloud.s3.bucket.trim().is_empty()).then(|| cfg.cloud.s3.bucket.clone()),
            (!cfg.cloud.s3.endpoint.trim().is_empty()).then(|| cfg.cloud.s3.endpoint.clone()),
        ),
        CloudProviderId::OneDrive => (
            has_token,
            crate::config::OneDriveConfig::has_builtin_credentials(),
            cfg.cloud.onedrive.has_credentials(),
            if cfg.cloud.onedrive.use_app_folder {
                providers::onedrive::ONEDRIVE_APP_FOLDER_SCOPE.to_string()
            } else {
                providers::onedrive::ONEDRIVE_FULL_SCOPE.to_string()
            },
            cfg.cloud.onedrive.account_email.clone(),
            cfg.cloud.onedrive.account_name.clone(),
        ),
        CloudProviderId::BaiduPan => (
            has_token,
            crate::config::BaiduPanConfig::has_builtin_credentials(),
            cfg.cloud.baidu_pan.has_credentials(),
            format!("{} (/apps/{})", providers::baidu_pan::BAIDU_SCOPE, cfg.cloud.baidu_pan.effective_app_name()),
            None,
            cfg.cloud.baidu_pan.account_name.clone(),
        ),
        CloudProviderId::AliyunDrive => (
            has_token,
            crate::config::AliyunDriveConfig::has_builtin_credentials(),
            cfg.cloud.aliyun_drive.has_credentials(),
            providers::aliyun_drive::ALIYUN_SCOPE.to_string(),
            None,
            cfg.cloud.aliyun_drive.account_name.clone(),
        ),
        CloudProviderId::Dropbox => (
            has_token,
            crate::config::DropboxConfig::has_builtin_credentials(),
            cfg.cloud.dropbox.has_credentials(),
            providers::dropbox::DROPBOX_SCOPE.to_string(),
            cfg.cloud.dropbox.account_email.clone(),
            cfg.cloud.dropbox.account_name.clone(),
        ),
    };

    let about = if connected && fetch_remote {
        if let Ok(http) = build_http_client() {
            if let Ok(cli) = build_provider_client(id, http, cfg, token_store) {
                cli.about().await.unwrap_or_default()
            } else {
                CloudAbout::default()
            }
        } else {
            CloudAbout::default()
        }
    } else {
        CloudAbout::default()
    };

    CloudAccountStatus {
        provider: id,
        auth_kind: id.auth_kind(),
        connected,
        has_builtin_credentials: has_builtin,
        has_credentials: has_creds,
        scope,
        email: about.email.or(cfg_email),
        display_name: about.display_name.or(cfg_name),
        quota_limit: about.quota_limit,
        quota_usage: about.quota_usage,
    }
}

/// 尽力吊销远端 Token 并清除本地存储
pub async fn revoke_provider_token(id: CloudProviderId, token_store: Arc<dyn TokenStore>) {
    if let Ok(Some(tok)) = token_store.load() {
        if let Ok(http) = build_http_client() {
            match id {
                CloudProviderId::GoogleDrive => {
                    gdrive::revoke_stored_token(token_store.clone()).await;
                    return;
                }
                CloudProviderId::Dropbox => {
                    let ep = providers::dropbox::DropboxEndpoints::default().oauth;
                    auth::revoke_token(&http, &ep, &tok.access_token, true).await;
                }
                _ => {}
            }
        }
    }
    let _ = token_store.clear();
}
