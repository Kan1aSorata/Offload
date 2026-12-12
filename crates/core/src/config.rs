use std::path::PathBuf;

use serde::{Deserialize, Serialize};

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
            client_id: None,
            client_secret: None,
            account_email: None,
            account_name: None,
        }
    }
}

impl GoogleDriveConfig {
    pub const DEFAULT_ROOT_FOLDER: &'static str = "Offload";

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
    /// Google Drive 自动备份配置
    pub gdrive: GoogleDriveConfig,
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
            gdrive: GoogleDriveConfig::default(),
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
    }

    #[test]
    fn partial_json_fills_defaults() {
        let c: Config = serde_json::from_str(r#"{"target_path":"/Volumes/Photos SSD/Cards"}"#).unwrap();
        assert!(c.auto_eject);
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
        assert_eq!(old.gdrive.filter, CloudUploadFilter::PhotosOnly);

        let mut g = GoogleDriveConfig {
            root_folder_name: "   ".into(),
            client_id: Some(" my-id.apps.googleusercontent.com ".into()),
            client_secret: Some(" my-secret ".into()),
            ..Default::default()
        };
        assert_eq!(g.effective_root_folder_name(), "Offload");
        assert_eq!(g.effective_client_id(), Some("my-id.apps.googleusercontent.com"));
        assert_eq!(g.effective_client_secret(), Some("my-secret"));
        g.root_folder_name = "Camera Backups".into();
        assert_eq!(g.effective_root_folder_name(), "Camera Backups");
    }
}
