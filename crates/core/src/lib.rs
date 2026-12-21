//! Offload 核心库：不依赖 Tauri，可单独用命令行和单元测试验证。
//!
//! 主链：VolumeWatcher → CardDetector → JobQueue → Planner → CopyEngine → Manifest → Ejector

pub mod cloud;
pub mod config;
pub mod copier;
pub mod detector;
pub mod gdrive;
pub mod i18n;
pub mod job;
pub mod layout;
pub mod manifest;
pub mod planner;
pub mod platform;
pub mod progress;
pub mod service;

pub use cloud::{
    AuthKind, CloudAbout, CloudAccountStatus, CloudCommand, CloudError, CloudManager, CloudProgress,
    CloudProvider, CloudProviderId, CloudSnapshot, CloudState, MultiCloudNotifier,
    MultiCloudSnapshot, UploadedFile,
};
pub use config::{
    AliyunDriveConfig, AliyunDriveSpace, BaiduPanConfig, CloudProvidersConfig, CloudScheduleConfig,
    CloudUploadFilter, Config, DropboxConfig, FolderLayout, GoogleDriveConfig, OneDriveConfig,
    PopoverDensity, S3Config, S3Preset, WebDavConfig, WebDavPreset,
};
pub use gdrive::DriveAbout;
pub use i18n::{Language, Locale};
pub use job::{Command, Job, Notice};
pub use layout::{FolderTemplate, TemplateError};
pub use progress::{fmt_bytes, FailReason, JobState, Progress, Snapshot};
pub use service::Service;
