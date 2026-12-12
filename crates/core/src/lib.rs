//! Offload 核心库：不依赖 Tauri，可单独用命令行和单元测试验证。
//!
//! 主链：VolumeWatcher → CardDetector → JobQueue → Planner → CopyEngine → Manifest → Ejector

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

pub use config::{CloudUploadFilter, Config, FolderLayout, GoogleDriveConfig, PopoverDensity};
pub use gdrive::{CloudCommand, CloudProgress, CloudSnapshot, CloudState, DriveAbout};
pub use i18n::{Language, Locale};
pub use job::{Command, Job, Notice};
pub use layout::{FolderTemplate, TemplateError};
pub use progress::{fmt_bytes, FailReason, JobState, Progress, Snapshot};
pub use service::Service;
