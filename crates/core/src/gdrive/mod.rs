//! Google Drive 自动云备份模块（严格仅申请 `drive.file` 权限）。
//!
//! 职责划分：
//! - [`auth`]：桌面端 OAuth 2.0 + PKCE 本地回环授权、Token 刷新与安全存储
//! - [`client`]：Google Drive API v3（账号/配额查询、目录创建与缓存、MD5 去重、Resumable 分片上传）
//! - [`worker`]：独立后台同步线程、`CloudProgress` 状态快照与断点续传队列调度

pub mod auth;
pub mod client;
pub mod worker;

use std::path::Path;

use crate::config::CloudUploadFilter;

/// 写入 `cloud_uploads.provider` 的标识
pub const PROVIDER: &str = "google_drive";

/// 唯一申请的 Google OAuth Scope：仅允许访问本应用创建或打开的文件与文件夹，无需 CASA 审计
pub const DRIVE_FILE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";

/// 常规图片扩展名（小写）
const PHOTO_EXTS: &[&str] = &["jpg", "jpeg", "png", "heic", "heif", "hif", "tif", "tiff", "webp"];

/// 相机 RAW 扩展名（小写）
const RAW_EXTS: &[&str] = &[
    "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw", "gpr", "x3f",
    "3fr", "iiq",
];

/// 判断一个本地文件是否符合当前 Google Drive 同步范围
pub fn should_upload(path: &Path, filter: CloudUploadFilter) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    // 忽略隐藏文件与临时文件（如 .DS_Store、._*、.xxx.offload-part）
    if name.starts_with('.') {
        return false;
    }
    let ext = path.extension().and_then(|s| s.to_str()).map(|s| s.to_ascii_lowercase());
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
        dest_path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into())
    } else {
        parts.join("/")
    }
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

pub use auth::{
    authorize_interactive, default_token_path, parse_credentials_json, revoke_token, DefaultTokenStore,
    OAuthCredentials, OAuthEndpoints, TokenData, TokenStore,
};
pub use client::{DriveAbout, DriveClient, DriveEndpoints, DriveError, UploadedFile};
pub use worker::{CloudCommand, CloudProgress, CloudSnapshot, CloudState, CloudWorker};

use std::sync::Arc;
use std::time::Duration;

use crate::config::GoogleDriveConfig;
use crate::i18n::Locale;

pub fn build_http_client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(120))
        .build()?)
}

fn credentials_from_config(cfg: &GoogleDriveConfig) -> anyhow::Result<OAuthCredentials> {
    let client_id = cfg
        .effective_client_id()
        .ok_or_else(|| anyhow::anyhow!("请先填写 Google OAuth Client ID 或导入 credentials.json"))?
        .to_string();
    let client_secret = cfg.effective_client_secret().map(str::to_string);
    Ok(OAuthCredentials { client_id, client_secret })
}

/// 发起交互式 OAuth（仅申请 `drive.file`），保存 Token 并拉取账号信息与云端空间配额
pub async fn connect_account<F>(
    cfg: &GoogleDriveConfig,
    token_store: Arc<dyn TokenStore>,
    locale: Locale,
    open_browser: F,
) -> anyhow::Result<DriveAbout>
where
    F: FnOnce(&str) -> anyhow::Result<()>,
{
    let creds = credentials_from_config(cfg)?;
    let http = build_http_client()?;
    let endpoints = DriveEndpoints::default();
    let token = authorize_interactive(&http, &creds, &endpoints.oauth, locale, open_browser, Duration::from_secs(300)).await?;
    token_store.save(&token)?;
    let client = DriveClient::new(http, endpoints, Some(creds), token_store);
    let about = client.about().await.unwrap_or_default();
    Ok(about)
}

/// 查询当前已连接账号的邮箱与云端配额（无需重新授权）
pub async fn fetch_account_about(
    cfg: &GoogleDriveConfig,
    token_store: Arc<dyn TokenStore>,
) -> anyhow::Result<DriveAbout> {
    let creds = cfg.effective_client_id().map(|id| OAuthCredentials {
        client_id: id.to_string(),
        client_secret: cfg.effective_client_secret().map(str::to_string),
    });
    let http = build_http_client()?;
    let client = DriveClient::new(http, DriveEndpoints::default(), creds, token_store);
    Ok(client.about().await?)
}

/// 吊销远端 Token（尽力）并清除本地存储
pub async fn revoke_stored_token(token_store: Arc<dyn TokenStore>) {
    if let Ok(Some(tok)) = token_store.load() {
        if let Ok(http) = build_http_client() {
            let target = tok.refresh_token.as_deref().unwrap_or(&tok.access_token);
            revoke_token(&http, &OAuthEndpoints::default(), target).await;
        }
    }
    let _ = token_store.clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn filter_rules_match_expectations() {
        assert!(should_upload(Path::new("/t/2026/IMG_1.JPG"), CloudUploadFilter::PhotosOnly));
        assert!(should_upload(Path::new("/t/2026/IMG_1.heic"), CloudUploadFilter::PhotosOnly));
        assert!(!should_upload(Path::new("/t/2026/IMG_1.CR3"), CloudUploadFilter::PhotosOnly));
        assert!(!should_upload(Path::new("/t/2026/C0001.MP4"), CloudUploadFilter::PhotosOnly));
        assert!(!should_upload(Path::new("/t/2026/.IMG_1.JPG.offload-part"), CloudUploadFilter::AllMedia));

        assert!(should_upload(Path::new("/t/2026/IMG_1.CR3"), CloudUploadFilter::PhotosAndRaw));
        assert!(should_upload(Path::new("/t/2026/DSC0001.ARW"), CloudUploadFilter::PhotosAndRaw));
        assert!(!should_upload(Path::new("/t/2026/C0001.MP4"), CloudUploadFilter::PhotosAndRaw));

        assert!(should_upload(Path::new("/t/2026/C0001.MP4"), CloudUploadFilter::AllMedia));
        assert!(should_upload(Path::new("/t/2026/IMG_1.XMP"), CloudUploadFilter::AllMedia));
    }

    #[test]
    fn builds_posix_relative_remote_path() {
        let root = PathBuf::from("/Volumes/SSD/Cards");
        let dst = PathBuf::from("/Volumes/SSD/Cards/2026/10/20/IMG_0001.JPG");
        assert_eq!(relative_remote_path(&root, &dst), "2026/10/20/IMG_0001.JPG");
    }
}
