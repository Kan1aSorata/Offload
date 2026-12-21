use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::cloud::CloudProviderId;
use crate::i18n::{Language, Locale};
use crate::layout::{FolderTemplate, TemplateError, DEFAULT_TEMPLATE};

/// 目标目录下的归档方式。默认 `<根>/YYYY/MM/DD/<原文件名>`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FolderLayout {
    /// YYYY/MM/DD
    #[default]
    Date,
    /// <相机型号>/YYYY/MM/DD
    Camera,
    /// <卡名>/YYYY/MM/DD
    Card,
    /// YYYY/MM/DD/<相机型号>
    DateCamera,
    /// YYYY/MM/DD/<卡名>
    DateCard,
    /// 用户自定义的 [`Config::folder_template`]
    Custom,
}

impl FolderLayout {
    /// 预设对应的模板；自定义返回 None
    pub fn preset(self) -> Option<&'static str> {
        Some(match self {
            Self::Date => DEFAULT_TEMPLATE,
            Self::Camera => "{camera}/{year}/{month}/{day}",
            Self::Card => "{card}/{year}/{month}/{day}",
            Self::DateCamera => "{year}/{month}/{day}/{camera}",
            Self::DateCard => "{year}/{month}/{day}/{card}",
            Self::Custom => return None,
        })
    }
}

/// 菜单栏弹窗的信息量
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PopoverDensity {
    Compact,
    #[default]
    Standard,
    Detailed,
}

/// 自动同步到 Google Drive 的文件类型范围
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CloudUploadFilter {
    /// 仅常规图片（JPG/PNG/HEIC/HEIF/TIFF/WebP），省空间、速度快
    #[default]
    PhotosOnly,
    /// 所有图片，包含相机 RAW（ARW/CR3/CR2/NEF/DNG/RAF 等）
    PhotosAndRaw,
    /// 全部已备份文件（含视频与附属文件）
    AllMedia,
}

/// Google Drive 联动配置（严格仅申请 `drive.file` 权限）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GoogleDriveConfig {
    /// 本地备份校验完成后是否自动入队上传至 Google Drive
    pub enabled: bool,
    /// 云端根目录名称（在「我的云端硬盘」中由 Offload 自动创建/复用）
    pub root_folder_name: String,
    /// 已缓存的云端根目录 ID（改名或切换账号时清空）
    pub root_folder_id: Option<String>,
    /// 自动上传的文件类型范围
    pub filter: CloudUploadFilter,
    /// 并发上传文件数（1–4，默认 3；过大易触发 Google Drive API 频控）
    pub upload_concurrency: u8,
    /// 可选自定义 Google OAuth Desktop Client ID（留空时回退编译期内置值）
    pub client_id: Option<String>,
    /// 可选自定义 Google OAuth Desktop Client Secret（留空时回退编译期内置值）
    pub client_secret: Option<String>,
    /// 已连接 Google 账号的邮箱（仅用于展示）
    pub account_email: Option<String>,
    /// 已连接 Google 账号的显示名（仅用于展示）
    pub account_name: Option<String>,
}

impl Default for GoogleDriveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            root_folder_name: "Offload".to_string(),
            root_folder_id: None,
            filter: CloudUploadFilter::PhotosOnly,
            upload_concurrency: Self::DEFAULT_UPLOAD_CONCURRENCY,
            client_id: None,
            client_secret: None,
            account_email: None,
            account_name: None,
        }
    }
}

impl GoogleDriveConfig {
    pub const DEFAULT_ROOT_FOLDER: &'static str = "Offload";
    pub const DEFAULT_UPLOAD_CONCURRENCY: u8 = 3;
    pub const MAX_UPLOAD_CONCURRENCY: u8 = 4;

    fn non_empty(v: Option<&str>) -> Option<&str> {
        v.map(str::trim).filter(|s| !s.is_empty())
    }

    pub fn builtin_client_id() -> Option<&'static str> {
        Self::non_empty(option_env!("OFFLOAD_GDRIVE_CLIENT_ID"))
    }

    pub fn builtin_client_secret() -> Option<&'static str> {
        Self::non_empty(option_env!("OFFLOAD_GDRIVE_CLIENT_SECRET"))
    }

    pub fn has_builtin_credentials() -> bool {
        Self::builtin_client_id().is_some()
    }

    pub fn effective_client_id(&self) -> Option<&str> {
        Self::non_empty(self.client_id.as_deref()).or_else(|| Self::builtin_client_id())
    }

    pub fn effective_client_secret(&self) -> Option<&str> {
        // 仅当未自定义 client_id 时才回退内置 secret，避免混用两套凭据
        if Self::non_empty(self.client_id.as_deref()).is_some() {
            Self::non_empty(self.client_secret.as_deref())
        } else {
            Self::non_empty(self.client_secret.as_deref()).or_else(|| Self::builtin_client_secret())
        }
    }

    pub fn has_credentials(&self) -> bool {
        self.effective_client_id().is_some()
    }

    pub fn effective_root_folder_name(&self) -> &str {
        Self::non_empty(Some(&self.root_folder_name)).unwrap_or(Self::DEFAULT_ROOT_FOLDER)
    }

    /// 将云端根目录配置拆分为多层目录段（支持 `Photos/Camera/Offload`），空白时回退 `["Offload"]`
    pub fn root_folder_segments(&self) -> Vec<String> {
        let segs: Vec<String> = self
            .root_folder_name
            .split(['/', '\\'])
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .map(str::to_string)
            .collect();
        if segs.is_empty() {
            vec![Self::DEFAULT_ROOT_FOLDER.to_string()]
        } else {
            segs
        }
    }

    /// 实际生效的并发上传数（限制在 1..=4）
    pub fn effective_upload_concurrency(&self) -> usize {
        self.upload_concurrency.clamp(1, Self::MAX_UPLOAD_CONCURRENCY) as usize
    }
}

fn non_empty_opt(v: Option<&str>) -> Option<&str> {
    v.map(str::trim).filter(|s| !s.is_empty())
}

/// WebDAV 常用服务预设（用于前端一键填充默认地址或提示）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WebDavPreset {
    #[default]
    Custom,
    OpenList,
    Synology,
    FnOs,
    ZSpace,
    Ugreen,
    Jianguoyun,
    Nextcloud,
}

/// WebDAV 自动备份配置（覆盖 NAS、坚果云、Nextcloud 及 OpenList 挂载的夸克/115 等）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebDavConfig {
    pub enabled: bool,
    pub preset: WebDavPreset,
    /// WebDAV 服务基础地址，如 `https://dav.jianguoyun.com/dav/` 或 `http://192.168.1.10:5244/dav`
    pub endpoint_url: String,
    pub username: String,
    /// 密码或应用专用密码（也可通过连接时存入钥匙串）
    pub password: Option<String>,
    /// 可选 Bearer Token（优先于 Basic 鉴权）
    pub bearer_token: Option<String>,
    /// 远端根子目录（如 `Offload` 或 `Quark/Photos`）
    pub root_path: String,
    pub filter: CloudUploadFilter,
}

impl Default for WebDavConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: WebDavPreset::Custom,
            endpoint_url: String::new(),
            username: String::new(),
            password: None,
            bearer_token: None,
            root_path: "Offload".to_string(),
            filter: CloudUploadFilter::PhotosOnly,
        }
    }
}

impl WebDavConfig {
    pub fn has_credentials(&self) -> bool {
        !self.endpoint_url.trim().is_empty()
    }

    pub fn effective_root_path(&self) -> &str {
        self.root_path.trim().trim_matches('/')
    }
}

/// S3 兼容对象存储常用服务预设
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum S3Preset {
    #[default]
    CloudflareR2,
    BackblazeB2,
    AliyunOss,
    TencentCos,
    Qiniu,
    AwsS3,
    Minio,
    Custom,
}

/// S3 兼容对象存储配置（覆盖 R2 / B2 / 阿里云 OSS / 腾讯云 COS / 七牛 / AWS S3 / MinIO）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct S3Config {
    pub enabled: bool,
    pub preset: S3Preset,
    /// 服务端点 URL，如 `https://<accountid>.r2.cloudflarestorage.com`
    pub endpoint: String,
    /// 区域，如 `auto`、`us-east-1`、`cn-hangzhou`、`ap-shanghai`
    pub region: String,
    /// 存储桶名称
    pub bucket: String,
    /// 对象键前缀（如 `Offload`）
    pub prefix: String,
    pub access_key_id: String,
    pub secret_access_key: Option<String>,
    /// `true` 使用 Path-Style (`endpoint/bucket/key`)，`false` 使用 Virtual-Host (`bucket.endpoint/key`)
    pub path_style: bool,
    pub filter: CloudUploadFilter,
}

impl Default for S3Config {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: S3Preset::CloudflareR2,
            endpoint: String::new(),
            region: "auto".to_string(),
            bucket: String::new(),
            prefix: "Offload".to_string(),
            access_key_id: String::new(),
            secret_access_key: None,
            path_style: true,
            filter: CloudUploadFilter::PhotosOnly,
        }
    }
}

impl S3Config {
    pub fn has_credentials(&self) -> bool {
        !self.endpoint.trim().is_empty()
            && !self.bucket.trim().is_empty()
            && !self.access_key_id.trim().is_empty()
    }

    pub fn effective_region(&self) -> &str {
        non_empty_opt(Some(&self.region)).unwrap_or("us-east-1")
    }

    pub fn effective_prefix(&self) -> &str {
        self.prefix.trim().trim_matches('/')
    }
}

/// OneDrive (Microsoft Graph API) 配置（OAuth 2.0 + PKCE，无需 Client Secret）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OneDriveConfig {
    pub enabled: bool,
    /// `true` 使用 `Files.ReadWrite.AppFolder` 应用沙箱目录；`false` 写入根目录下的 `root_folder`
    pub use_app_folder: bool,
    pub root_folder: String,
    pub filter: CloudUploadFilter,
    pub client_id: Option<String>,
    /// Microsoft Entra 租户（默认 `common`，兼容个人账号与工作/学校账号）
    pub tenant: String,
    pub account_email: Option<String>,
    pub account_name: Option<String>,
}

impl Default for OneDriveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            use_app_folder: true,
            root_folder: "Offload".to_string(),
            filter: CloudUploadFilter::PhotosOnly,
            client_id: None,
            tenant: "common".to_string(),
            account_email: None,
            account_name: None,
        }
    }
}

impl OneDriveConfig {
    pub fn builtin_client_id() -> Option<&'static str> {
        non_empty_opt(option_env!("OFFLOAD_ONEDRIVE_CLIENT_ID"))
    }

    pub fn has_builtin_credentials() -> bool {
        Self::builtin_client_id().is_some()
    }

    pub fn effective_client_id(&self) -> Option<&str> {
        non_empty_opt(self.client_id.as_deref()).or_else(|| Self::builtin_client_id())
    }

    pub fn has_credentials(&self) -> bool {
        self.effective_client_id().is_some()
    }

    pub fn effective_tenant(&self) -> &str {
        non_empty_opt(Some(&self.tenant)).unwrap_or("common")
    }

    pub fn effective_root_folder(&self) -> &str {
        self.root_folder.trim().trim_matches('/')
    }
}

/// 百度网盘开放平台配置（OAuth 2.0，严格写入 `/apps/<app_name>/` 沙箱目录）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BaiduPanConfig {
    pub enabled: bool,
    /// 百度开放平台应用目录名，对应 `/apps/<app_name>/`
    pub app_name: String,
    /// `/apps/<app_name>/` 下的可选子目录
    pub root_folder: String,
    pub filter: CloudUploadFilter,
    /// 百度开放平台 AppKey
    pub client_id: Option<String>,
    /// 百度开放平台 SecretKey
    pub client_secret: Option<String>,
    pub account_name: Option<String>,
    /// 0 = 普通用户 (4GB), 1 = 普通会员 (10GB), 2 = 超级会员 (20GB)
    pub vip_type: Option<u8>,
}

impl Default for BaiduPanConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            app_name: "Offload".to_string(),
            root_folder: String::new(),
            filter: CloudUploadFilter::PhotosOnly,
            client_id: None,
            client_secret: None,
            account_name: None,
            vip_type: None,
        }
    }
}

impl BaiduPanConfig {
    pub fn builtin_client_id() -> Option<&'static str> {
        non_empty_opt(option_env!("OFFLOAD_BAIDU_CLIENT_ID"))
    }

    pub fn builtin_client_secret() -> Option<&'static str> {
        non_empty_opt(option_env!("OFFLOAD_BAIDU_CLIENT_SECRET"))
    }

    pub fn has_builtin_credentials() -> bool {
        Self::builtin_client_id().is_some() && Self::builtin_client_secret().is_some()
    }

    pub fn effective_client_id(&self) -> Option<&str> {
        non_empty_opt(self.client_id.as_deref()).or_else(|| Self::builtin_client_id())
    }

    pub fn effective_client_secret(&self) -> Option<&str> {
        if non_empty_opt(self.client_id.as_deref()).is_some() {
            non_empty_opt(self.client_secret.as_deref())
        } else {
            non_empty_opt(self.client_secret.as_deref()).or_else(|| Self::builtin_client_secret())
        }
    }

    pub fn has_credentials(&self) -> bool {
        self.effective_client_id().is_some() && self.effective_client_secret().is_some()
    }

    pub fn effective_app_name(&self) -> &str {
        non_empty_opt(Some(&self.app_name)).unwrap_or("Offload").trim_matches('/')
    }

    pub fn effective_root_folder(&self) -> &str {
        self.root_folder.trim().trim_matches('/')
    }

    /// 按会员等级推算单文件大小上限（字节）
    pub fn max_file_size(&self) -> u64 {
        const GB: u64 = 1024 * 1024 * 1024;
        match self.vip_type {
            Some(2) => 20 * GB,
            Some(1) => 10 * GB,
            _ => 4 * GB,
        }
    }
}

/// 阿里云盘目标空间类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AliyunDriveSpace {
    #[default]
    Backup,
    Resource,
}

/// 阿里云盘 OpenAPI 配置（OAuth 2.0 + SHA1 秒传 + 多片直传）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AliyunDriveConfig {
    pub enabled: bool,
    pub drive_space: AliyunDriveSpace,
    pub root_folder: String,
    pub drive_id: Option<String>,
    pub root_folder_id: Option<String>,
    pub filter: CloudUploadFilter,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub account_name: Option<String>,
}

impl Default for AliyunDriveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            drive_space: AliyunDriveSpace::Backup,
            root_folder: "Offload".to_string(),
            drive_id: None,
            root_folder_id: None,
            filter: CloudUploadFilter::PhotosOnly,
            client_id: None,
            client_secret: None,
            account_name: None,
        }
    }
}

impl AliyunDriveConfig {
    pub fn builtin_client_id() -> Option<&'static str> {
        non_empty_opt(option_env!("OFFLOAD_ALIYUN_CLIENT_ID"))
    }

    pub fn builtin_client_secret() -> Option<&'static str> {
        non_empty_opt(option_env!("OFFLOAD_ALIYUN_CLIENT_SECRET"))
    }

    pub fn has_builtin_credentials() -> bool {
        Self::builtin_client_id().is_some()
    }

    pub fn effective_client_id(&self) -> Option<&str> {
        non_empty_opt(self.client_id.as_deref()).or_else(|| Self::builtin_client_id())
    }

    pub fn effective_client_secret(&self) -> Option<&str> {
        if non_empty_opt(self.client_id.as_deref()).is_some() {
            non_empty_opt(self.client_secret.as_deref())
        } else {
            non_empty_opt(self.client_secret.as_deref()).or_else(|| Self::builtin_client_secret())
        }
    }

    pub fn has_credentials(&self) -> bool {
        self.effective_client_id().is_some()
    }

    pub fn effective_root_folder(&self) -> &str {
        non_empty_opt(Some(&self.root_folder)).unwrap_or("Offload").trim_matches('/')
    }
}

/// Dropbox API v2 配置（OAuth 2.0 + PKCE，无需 Client Secret）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DropboxConfig {
    pub enabled: bool,
    pub root_folder: String,
    pub filter: CloudUploadFilter,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub account_email: Option<String>,
    pub account_name: Option<String>,
}

impl Default for DropboxConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            root_folder: "Offload".to_string(),
            filter: CloudUploadFilter::PhotosOnly,
            client_id: None,
            client_secret: None,
            account_email: None,
            account_name: None,
        }
    }
}

impl DropboxConfig {
    pub fn builtin_client_id() -> Option<&'static str> {
        non_empty_opt(option_env!("OFFLOAD_DROPBOX_CLIENT_ID"))
    }

    pub fn builtin_client_secret() -> Option<&'static str> {
        non_empty_opt(option_env!("OFFLOAD_DROPBOX_CLIENT_SECRET"))
    }

    pub fn has_builtin_credentials() -> bool {
        Self::builtin_client_id().is_some()
    }

    pub fn effective_client_id(&self) -> Option<&str> {
        non_empty_opt(self.client_id.as_deref()).or_else(|| Self::builtin_client_id())
    }

    pub fn effective_client_secret(&self) -> Option<&str> {
        if non_empty_opt(self.client_id.as_deref()).is_some() {
            non_empty_opt(self.client_secret.as_deref())
        } else {
            non_empty_opt(self.client_secret.as_deref()).or_else(|| Self::builtin_client_secret())
        }
    }

    pub fn has_credentials(&self) -> bool {
        self.effective_client_id().is_some()
    }

    pub fn effective_root_folder(&self) -> &str {
        self.root_folder.trim().trim_matches('/')
    }
}

/// 云备份闲时上传策略（对所有已启用的云端目标统一生效）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudScheduleConfig {
    /// 是否开启闲时上传
    pub enabled: bool,
    /// 仅在指定时间段内上传（例如夜间 23:00 – 07:00）
    pub time_window_enabled: bool,
    /// 开始时间（距当日 00:00 的分钟数，0..=1439；默认 23:00 = 1380）
    pub start_minute: u16,
    /// 结束时间（距当日 00:00 的分钟数，0..=1439；默认 07:00 = 420；小于 start_minute 表示跨午夜）
    pub end_minute: u16,
    /// 仅在电脑无人操作（系统空闲）时上传
    pub only_when_system_idle: bool,
    /// 判定电脑空闲所需的无操作分钟数（1..=240，默认 10 分钟）
    pub idle_minutes: u16,
    /// 本地正在备份存储卡时暂停云端上传，避免抢占目标盘读写带宽
    pub pause_during_card_backup: bool,
}

impl Default for CloudScheduleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            time_window_enabled: true,
            start_minute: 23 * 60,
            end_minute: 7 * 60,
            only_when_system_idle: false,
            idle_minutes: 10,
            pause_during_card_backup: true,
        }
    }
}

impl CloudScheduleConfig {
    pub fn effective_idle_minutes(&self) -> u16 {
        self.idle_minutes.clamp(1, 240)
    }

    /// 判断给定分钟（0..=1439）是否处于设定的时间窗口内；起止相同时视为全天允许
    pub fn is_within_time_window(&self, minute_of_day: u16) -> bool {
        let now = minute_of_day % 1440;
        let start = self.start_minute % 1440;
        let end = self.end_minute % 1440;
        if start == end {
            return true;
        }
        if start < end {
            now >= start && now < end
        } else {
            now >= start || now < end
        }
    }

    /// 结合当前本地时间、系统空闲秒数和本地拷卡状态，判断当前是否允许云端上传
    pub fn is_upload_allowed(
        &self,
        minute_of_day: u16,
        system_idle_secs: Option<u64>,
        card_backup_active: bool,
    ) -> bool {
        if !self.enabled {
            return true;
        }
        if self.pause_during_card_backup && card_backup_active {
            return false;
        }
        if self.time_window_enabled && !self.is_within_time_window(minute_of_day) {
            return false;
        }
        if self.only_when_system_idle {
            let threshold_secs = u64::from(self.effective_idle_minutes()) * 60;
            if let Some(idle) = system_idle_secs {
                if idle < threshold_secs {
                    return false;
                }
            }
        }
        true
    }

    /// 使用当前系统本地时间与平台空闲时间判定是否允许上传
    pub fn is_upload_allowed_now(&self, card_backup_active: bool) -> bool {
        if !self.enabled {
            return true;
        }
        use chrono::Timelike;
        let now = chrono::Local::now();
        let minute_of_day = (now.hour() * 60 + now.minute()) as u16;
        let idle_secs = if self.only_when_system_idle {
            crate::platform::system_idle_seconds()
        } else {
            None
        };
        self.is_upload_allowed(minute_of_day, idle_secs, card_backup_active)
    }

    /// 等待闲时期间的轮询间隔（纯时间窗口用 20 秒，含空闲/拷卡检测用 5 秒）
    pub fn poll_interval(&self) -> std::time::Duration {
        if self.only_when_system_idle || self.pause_during_card_backup {
            std::time::Duration::from_secs(5)
        } else {
            std::time::Duration::from_secs(20)
        }
    }
}

/// 除 Google Drive 外的其余云端存储配置（Google Drive 保留在顶层 `Config.gdrive` 以完全兼容旧配置）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CloudProvidersConfig {
    pub schedule: CloudScheduleConfig,
    pub webdav: WebDavConfig,
    pub s3: S3Config,
    pub onedrive: OneDriveConfig,
    pub baidu_pan: BaiduPanConfig,
    pub aliyun_drive: AliyunDriveConfig,
    pub dropbox: DropboxConfig,
}

/// 持久化到 settings.json 的用户配置
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 备份根目录
    pub target_path: Option<PathBuf>,
    /// 选择目录时解析出的所在卷 UUID，用于判断目标盘是否已连接
    pub target_volume_uuid: Option<String>,
    /// 目标目录相对于所在卷根的路径（如 `Cards`），用于盘符漂移后按卷 UUID 自动定位
    pub target_rel_path: Option<PathBuf>,
    /// 全部校验通过后弹出卡
    pub auto_eject: bool,
    /// 写入后从目标盘回读校验
    pub verify: bool,
    /// 偏执模式：额外回读源卡再比对一次
    pub paranoid_verify: bool,
    pub launch_at_login: bool,
    pub folder_layout: FolderLayout,
    /// 自定义归档模板，仅在 `folder_layout` 为 Custom 时生效，如 `{year}/{month}/{day}/{camera}`
    pub folder_template: String,
    /// 备份代理与低码率预览文件（DJI LRF、GoPro / Insta360 LRV、Sony SUB）
    pub backup_proxies: bool,
    pub popover_density: PopoverDensity,
    /// 开始备份时发通知
    pub notify_start: bool,
    /// 完成、失败、等待目标盘时发通知
    pub notify_finish: bool,
    /// 是否已完成首次引导
    pub onboarded: bool,
    /// 界面与通知语言（默认跟随系统）
    pub language: Language,
    /// 启动后及后台定时静默检查应用更新
    pub auto_check_updates: bool,
    /// 用户在托盘弹窗中选择忽略的新版本号（手动检查时仍可安装）
    pub skipped_update_version: Option<String>,
    /// Google Drive 自动备份配置
    pub gdrive: GoogleDriveConfig,
    /// 其他云端存储配置（WebDAV / S3 / OneDrive / 百度网盘 / 阿里云盘 / Dropbox）
    pub cloud: CloudProvidersConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            target_path: None,
            target_volume_uuid: None,
            target_rel_path: None,
            auto_eject: true,
            verify: true,
            paranoid_verify: false,
            launch_at_login: false,
            folder_layout: FolderLayout::Date,
            folder_template: DEFAULT_TEMPLATE.to_string(),
            backup_proxies: false,
            popover_density: PopoverDensity::Standard,
            notify_start: true,
            notify_finish: true,
            onboarded: false,
            language: Language::Auto,
            auto_check_updates: true,
            skipped_update_version: None,
            gdrive: GoogleDriveConfig::default(),
            cloud: CloudProvidersConfig::default(),
        }
    }
}

impl Config {
    /// 当前生效语言
    pub fn locale(&self) -> Locale {
        self.language.resolve()
    }
    /// 当前生效的归档模板文本
    pub fn folder_template_text(&self) -> &str {
        self.folder_layout.preset().unwrap_or(&self.folder_template)
    }

    /// 保存设置前检查：自定义模板必须能解析
    pub fn validate(&self) -> Result<(), TemplateError> {
        FolderTemplate::parse(self.folder_template_text()).map(|_| ())
    }

    /// 解析后的归档模板。手改 settings.json 导致模板无效时退回按日期归档。
    pub fn folder_template(&self) -> FolderTemplate {
        FolderTemplate::parse(self.folder_template_text()).unwrap_or_else(|e| {
            tracing::warn!(template = self.folder_template_text(), error = %e, "invalid folder template, using default");
            FolderTemplate::default()
        })
    }

    /// 解析当前生效的备份目标目录：
    /// 若已记录目标卷 UUID 且原路径所在卷不匹配（例如 Windows 盘符从 E:\ 漂移到 F:\），
    /// 则按 UUID 反查当前挂载点并拼回卷内相对路径。
    pub fn resolved_target_path(&self) -> Option<PathBuf> {
        let p = self.target_path.as_ref()?;
        let Some(uuid) = self.target_volume_uuid.as_deref() else {
            return Some(p.clone());
        };
        if let Some(v) = crate::platform::volume_info_nearest(p) {
            if v.uuid.as_deref() == Some(uuid) {
                return Some(p.clone());
            }
        }
        if let Some(mount) = crate::platform::mount_point_for_uuid(uuid) {
            let rel = self.target_rel_path.clone().or_else(|| infer_rel_path(p));
            return Some(match rel {
                Some(r) if !r.as_os_str().is_empty() => mount.join(r),
                _ => mount,
            });
        }
        Some(p.clone())
    }

    /// 若目标盘已连接，返回其所在卷信息（只做一次卷查询）。
    pub fn target_volume(&self) -> Option<crate::platform::VolumeInfo> {
        let p = self.resolved_target_path()?;
        let v = crate::platform::volume_info_nearest(&p)?;
        let matched = match &self.target_volume_uuid {
            Some(uuid) => v.uuid.as_deref() == Some(uuid.as_str()),
            // 没记录 UUID：路径存在即可；不存在时要求最近已存在祖先不是系统盘根（/ 或 C:\）也不是 /Volumes
            None => {
                p.exists()
                    || p.ancestors()
                        .find(|a| a.exists())
                        .is_some_and(|anc| !crate::platform::is_system_root(anc) && anc != std::path::Path::new("/Volumes"))
            }
        };
        matched.then_some(v)
    }

    /// 目标盘当前是否已连接：路径存在，且（若记录了 UUID）所在卷的 UUID 一致。
    pub fn target_connected(&self) -> bool {
        self.target_volume().is_some()
    }

    /// 目标所在卷的显示名，如 "Photos SSD"
    pub fn target_name(&self) -> Option<String> {
        if let Some(v) = self.target_volume() {
            if crate::platform::is_external_mount(&v.mount_point) && !v.name.is_empty() {
                return Some(v.name);
            }
        }
        let p = self.target_path.as_ref()?;
        let mut parts = p.components();
        // macOS: /Volumes/<名称>/...
        if p.starts_with("/Volumes") {
            parts.next();
            parts.next();
            if let Some(c) = parts.next() {
                return Some(c.as_os_str().to_string_lossy().into_owned());
            }
        }
        p.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .or_else(|| {
                let s = p.to_string_lossy();
                let trimmed = s.trim_end_matches(['\\', '/']);
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            })
    }

    pub fn provider_enabled(&self, id: CloudProviderId) -> bool {
        match id {
            CloudProviderId::GoogleDrive => self.gdrive.enabled,
            CloudProviderId::Webdav => self.cloud.webdav.enabled,
            CloudProviderId::S3 => self.cloud.s3.enabled,
            CloudProviderId::OneDrive => self.cloud.onedrive.enabled,
            CloudProviderId::BaiduPan => self.cloud.baidu_pan.enabled,
            CloudProviderId::AliyunDrive => self.cloud.aliyun_drive.enabled,
            CloudProviderId::Dropbox => self.cloud.dropbox.enabled,
        }
    }

    pub fn provider_filter(&self, id: CloudProviderId) -> CloudUploadFilter {
        match id {
            CloudProviderId::GoogleDrive => self.gdrive.filter,
            CloudProviderId::Webdav => self.cloud.webdav.filter,
            CloudProviderId::S3 => self.cloud.s3.filter,
            CloudProviderId::OneDrive => self.cloud.onedrive.filter,
            CloudProviderId::BaiduPan => self.cloud.baidu_pan.filter,
            CloudProviderId::AliyunDrive => self.cloud.aliyun_drive.filter,
            CloudProviderId::Dropbox => self.cloud.dropbox.filter,
        }
    }

    pub fn provider_account_meta(&self, id: CloudProviderId) -> (Option<String>, Option<String>) {
        match id {
            CloudProviderId::GoogleDrive => (self.gdrive.account_email.clone(), self.gdrive.account_name.clone()),
            CloudProviderId::Webdav => (
                non_empty_opt(Some(&self.cloud.webdav.username)).map(str::to_string),
                non_empty_opt(Some(&self.cloud.webdav.endpoint_url)).map(str::to_string),
            ),
            CloudProviderId::S3 => (
                non_empty_opt(Some(&self.cloud.s3.bucket)).map(str::to_string),
                non_empty_opt(Some(&self.cloud.s3.endpoint)).map(str::to_string),
            ),
            CloudProviderId::OneDrive => (
                self.cloud.onedrive.account_email.clone(),
                self.cloud.onedrive.account_name.clone(),
            ),
            CloudProviderId::BaiduPan => (None, self.cloud.baidu_pan.account_name.clone()),
            CloudProviderId::AliyunDrive => (None, self.cloud.aliyun_drive.account_name.clone()),
            CloudProviderId::Dropbox => (
                self.cloud.dropbox.account_email.clone(),
                self.cloud.dropbox.account_name.clone(),
            ),
        }
    }

    /// 返回所有已开启自动上传的云盘及其文件过滤规则
    pub fn enabled_cloud_providers(&self) -> Vec<(CloudProviderId, CloudUploadFilter)> {
        CloudProviderId::ALL
            .iter()
            .copied()
            .filter(|id| self.provider_enabled(*id))
            .map(|id| (id, self.provider_filter(id)))
            .collect()
    }
}

/// 当旧配置没有 `target_rel_path` 时，从原路径推断卷内相对路径（支持 `/Volumes/<vol>/...` 与 `X:\...`）
fn infer_rel_path(path: &std::path::Path) -> Option<PathBuf> {
    if path.starts_with("/Volumes") {
        let mut comps = path.components();
        comps.next();
        comps.next();
        comps.next();
        let rel: PathBuf = comps.collect();
        return Some(rel);
    }
    let s = path.to_string_lossy();
    let b = s.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        let rest = s[2..].trim_start_matches(['\\', '/']);
        return Some(PathBuf::from(rest));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_follow_spec() {
        let c = Config::default();
        assert!(c.auto_eject);
        assert!(c.verify);
        assert!(!c.paranoid_verify);
        assert!(c.auto_check_updates);
        assert_eq!(c.skipped_update_version, None);
    }

    #[test]
    fn partial_json_fills_defaults() {
        let c: Config = serde_json::from_str(r#"{"target_path":"/Volumes/Photos SSD/Cards"}"#).unwrap();
        assert!(c.auto_eject);
        assert!(c.auto_check_updates);
        assert_eq!(c.skipped_update_version, None);
        assert_eq!(c.target_name().as_deref(), Some("Photos SSD"));
        assert_eq!(c.folder_template(), FolderTemplate::default());
    }

    #[test]
    fn custom_template_only_when_selected() {
        let mut c = Config { folder_template: "{camera}/{date}".into(), ..Default::default() };
        assert_eq!(c.folder_template_text(), DEFAULT_TEMPLATE);
        c.folder_layout = FolderLayout::Custom;
        assert_eq!(c.folder_template_text(), "{camera}/{date}");
        c.folder_template = "{lens}".into();
        assert!(c.validate().is_err());
        assert_eq!(c.folder_template(), FolderTemplate::default());
        let old: Config = serde_json::from_str(r#"{"folder_layout":"date_camera"}"#).unwrap();
        assert_eq!(old.folder_template_text(), "{year}/{month}/{day}/{camera}");
        assert_eq!(old.language, Language::Auto);
        let ja: Config = serde_json::from_str(r#"{"language":"ja"}"#).unwrap();
        assert_eq!(ja.locale(), Locale::Ja);
    }

    #[test]
    fn infers_relative_paths_for_macos_and_windows() {
        assert_eq!(infer_rel_path(std::path::Path::new("/Volumes/Photos SSD/Cards")), Some(PathBuf::from("Cards")));
        assert_eq!(infer_rel_path(std::path::Path::new("E:\\Cards\\2026")), Some(PathBuf::from("Cards\\2026")));
        assert_eq!(infer_rel_path(std::path::Path::new("E:\\")), Some(PathBuf::from("")));
    }

    #[test]
    fn gdrive_config_defaults_and_fallback() {
        let old: Config = serde_json::from_str(r#"{"auto_eject":false}"#).unwrap();
        assert!(!old.gdrive.enabled);
        assert_eq!(old.gdrive.effective_root_folder_name(), "Offload");
        assert_eq!(old.gdrive.root_folder_segments(), vec!["Offload"]);
        assert_eq!(old.gdrive.effective_upload_concurrency(), 3);
        assert_eq!(old.gdrive.filter, CloudUploadFilter::PhotosOnly);

        let mut g = GoogleDriveConfig {
            root_folder_name: "   ".into(),
            upload_concurrency: 99,
            client_id: Some(" my-id.apps.googleusercontent.com ".into()),
            client_secret: Some(" my-secret ".into()),
            ..Default::default()
        };
        assert_eq!(g.effective_root_folder_name(), "Offload");
        assert_eq!(g.root_folder_segments(), vec!["Offload"]);
        assert_eq!(g.effective_upload_concurrency(), 4);
        g.upload_concurrency = 0;
        assert_eq!(g.effective_upload_concurrency(), 1);
        assert_eq!(g.effective_client_id(), Some("my-id.apps.googleusercontent.com"));
        assert_eq!(g.effective_client_secret(), Some("my-secret"));
        g.root_folder_name = "/Photos / Camera\\Offload/".into();
        assert_eq!(g.root_folder_segments(), vec!["Photos", "Camera", "Offload"]);
    }

    #[test]
    fn cloud_schedule_window_and_idle_rules() {
        let mut s = CloudScheduleConfig::default();
        assert!(!s.enabled);
        assert!(s.is_upload_allowed(12 * 60, Some(0), true));

        // 开启默认夜间时段 23:00–07:00
        s.enabled = true;
        assert!(s.is_within_time_window(23 * 60));
        assert!(s.is_within_time_window(2 * 60 + 30));
        assert!(s.is_within_time_window(6 * 60 + 59));
        assert!(!s.is_within_time_window(7 * 60));
        assert!(!s.is_within_time_window(14 * 60));
        assert!(!s.is_within_time_window(22 * 60 + 59));

        // 拷卡让路
        assert!(!s.is_upload_allowed(23 * 60 + 10, None, true));
        assert!(s.is_upload_allowed(23 * 60 + 10, None, false));

        // 同日时段 01:00–06:00
        s.start_minute = 60;
        s.end_minute = 6 * 60;
        assert!(!s.is_within_time_window(30));
        assert!(s.is_within_time_window(60));
        assert!(s.is_within_time_window(5 * 60 + 59));
        assert!(!s.is_within_time_window(6 * 60));

        // 系统空闲叠加判定（10 分钟）
        s.only_when_system_idle = true;
        s.idle_minutes = 10;
        assert!(!s.is_upload_allowed(2 * 60, Some(599), false));
        assert!(s.is_upload_allowed(2 * 60, Some(600), false));
        // 窗口外即使空闲也不允许
        assert!(!s.is_upload_allowed(12 * 60, Some(3600), false));

        // 起止相同时视为全天允许
        s.start_minute = 0;
        s.end_minute = 0;
        assert!(s.is_within_time_window(15 * 60));
    }
}
