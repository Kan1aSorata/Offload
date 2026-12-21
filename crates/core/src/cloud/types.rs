//! 多云盘统一类型定义：Provider 标识、账号/配额信息、单 Provider 进度与聚合快照。

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::manifest::CloudUploadStats;

/// 所有受支持的云端存储目标标识（值直接写入 `cloud_uploads.provider`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudProviderId {
    GoogleDrive,
    Webdav,
    S3,
    #[serde(rename = "onedrive")]
    OneDrive,
    BaiduPan,
    AliyunDrive,
    Dropbox,
}

impl CloudProviderId {
    pub const ALL: &'static [Self] = &[
        Self::GoogleDrive,
        Self::Webdav,
        Self::S3,
        Self::OneDrive,
        Self::BaiduPan,
        Self::AliyunDrive,
        Self::Dropbox,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GoogleDrive => "google_drive",
            Self::Webdav => "webdav",
            Self::S3 => "s3",
            Self::OneDrive => "onedrive",
            Self::BaiduPan => "baidu_pan",
            Self::AliyunDrive => "aliyun_drive",
            Self::Dropbox => "dropbox",
        }
    }

    pub fn from_str_id(s: &str) -> Option<Self> {
        match s {
            "google_drive" => Some(Self::GoogleDrive),
            "webdav" => Some(Self::Webdav),
            "s3" => Some(Self::S3),
            "onedrive" => Some(Self::OneDrive),
            "baidu_pan" => Some(Self::BaiduPan),
            "aliyun_drive" => Some(Self::AliyunDrive),
            "dropbox" => Some(Self::Dropbox),
            _ => None,
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::GoogleDrive => "Google Drive",
            Self::Webdav => "WebDAV",
            Self::S3 => "S3",
            Self::OneDrive => "OneDrive",
            Self::BaiduPan => "百度网盘",
            Self::AliyunDrive => "阿里云盘",
            Self::Dropbox => "Dropbox",
        }
    }

    pub const fn auth_kind(self) -> AuthKind {
        match self {
            Self::Webdav | Self::S3 => AuthKind::Credentials,
            Self::GoogleDrive | Self::OneDrive | Self::BaiduPan | Self::AliyunDrive | Self::Dropbox => AuthKind::OAuth2,
        }
    }

    /// Keychain service 名（Google Drive 保留旧命名以兼容已有用户凭据）
    pub const fn keychain_service(self) -> &'static str {
        match self {
            Self::GoogleDrive => "app.offload.desktop.gdrive",
            Self::Webdav => "app.offload.desktop.webdav",
            Self::S3 => "app.offload.desktop.s3",
            Self::OneDrive => "app.offload.desktop.onedrive",
            Self::BaiduPan => "app.offload.desktop.baidu_pan",
            Self::AliyunDrive => "app.offload.desktop.aliyun_drive",
            Self::Dropbox => "app.offload.desktop.dropbox",
        }
    }

    /// 本地 0600 回退凭据文件名（Google Drive 保留旧文件名）
    pub const fn token_filename(self) -> &'static str {
        match self {
            Self::GoogleDrive => "gdrive-token.json",
            Self::Webdav => "webdav-secret.json",
            Self::S3 => "s3-secret.json",
            Self::OneDrive => "onedrive-token.json",
            Self::BaiduPan => "baidu-pan-token.json",
            Self::AliyunDrive => "aliyun-drive-token.json",
            Self::Dropbox => "dropbox-token.json",
        }
    }
}

impl std::fmt::Display for CloudProviderId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    OAuth2,
    Credentials,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudAbout {
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub quota_limit: Option<u64>,
    pub quota_usage: Option<u64>,
    /// 可选附加元数据（如百度网盘 vip_type、阿里云盘 drive_id）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadedFile {
    pub id: String,
    pub checksum: Option<String>,
    pub size: u64,
    pub deduplicated: bool,
    /// 可选回写的根目录 ID（如 Google Drive / 阿里云盘）
    pub root_folder_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CloudState {
    #[default]
    Disabled,
    Idle,
    Uploading,
    Paused,
    WaitingSchedule,
    WaitingLocal,
    AuthRequired,
    Error,
}

impl CloudState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Uploading)
    }
}

/// 单个云盘的实时状态快照（保持字段与旧 `gdrive::CloudSnapshot` 兼容，仅新增 `provider` 字段）
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CloudSnapshot {
    pub provider: CloudProviderId,
    pub state: CloudState,
    pub enabled: bool,
    pub connected: bool,
    pub paused: bool,
    pub account_email: Option<String>,
    pub account_name: Option<String>,
    pub current_file: Option<String>,
    /// 当前正在并发上传的文件数
    pub active_uploads: u32,
    pub file_bytes_done: u64,
    pub file_bytes_total: u64,
    pub pending_count: u32,
    pub done_count: u32,
    pub failed_count: u32,
    pub pending_bytes: u64,
    pub speed_bps: u64,
    pub last_error: Option<String>,
}

impl Default for CloudSnapshot {
    fn default() -> Self {
        Self::for_provider(CloudProviderId::GoogleDrive)
    }
}

impl CloudSnapshot {
    pub fn for_provider(provider: CloudProviderId) -> Self {
        Self {
            provider,
            state: CloudState::Disabled,
            enabled: false,
            connected: false,
            paused: false,
            account_email: None,
            account_name: None,
            current_file: None,
            active_uploads: 0,
            file_bytes_done: 0,
            file_bytes_total: 0,
            pending_count: 0,
            done_count: 0,
            failed_count: 0,
            pending_bytes: 0,
            speed_bps: 0,
            last_error: None,
        }
    }
}

/// 全部云盘的聚合状态快照
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct MultiCloudSnapshot {
    pub providers: Vec<CloudSnapshot>,
    pub any_enabled: bool,
    pub active_count: u32,
    pub total_pending: u32,
    pub total_done: u32,
    pub total_failed: u32,
    pub total_speed_bps: u64,
}

impl MultiCloudSnapshot {
    pub fn from_providers(providers: Vec<CloudSnapshot>) -> Self {
        let mut any_enabled = false;
        let mut active_count = 0u32;
        let mut total_pending = 0u32;
        let mut total_done = 0u32;
        let mut total_failed = 0u32;
        let mut total_speed_bps = 0u64;
        for s in &providers {
            if s.enabled {
                any_enabled = true;
            }
            if s.state.is_active() && !s.paused {
                active_count += 1;
                total_speed_bps = total_speed_bps.saturating_add(s.speed_bps);
            }
            if s.enabled {
                total_pending = total_pending.saturating_add(s.pending_count);
                total_done = total_done.saturating_add(s.done_count);
                total_failed = total_failed.saturating_add(s.failed_count);
            }
        }
        Self {
            providers,
            any_enabled,
            active_count,
            total_pending,
            total_done,
            total_failed,
            total_speed_bps,
        }
    }

    pub fn is_any_active(&self) -> bool {
        self.active_count > 0
    }

    pub fn get(&self, provider: CloudProviderId) -> Option<&CloudSnapshot> {
        self.providers.iter().find(|p| p.provider == provider)
    }
}

/// 前端设置页使用的单 Provider 账号/连接详情
#[derive(Debug, Clone, Serialize)]
pub struct CloudAccountStatus {
    pub provider: CloudProviderId,
    pub auth_kind: AuthKind,
    pub connected: bool,
    pub has_builtin_credentials: bool,
    pub has_credentials: bool,
    pub scope: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub quota_limit: Option<u64>,
    pub quota_usage: Option<u64>,
}

/// 发送给云盘后台线程的命令
#[derive(Debug, Clone)]
pub enum CloudCommand {
    Wake,
    ConfigChanged,
    RetryFailed,
    ScanLocalTarget,
    /// 忽略一次闲时上传限制，立即上传当前待传队列直到清空
    UploadNow,
    Disconnect,
    Shutdown,
}

#[derive(Debug, Clone)]
struct ActiveFile {
    name: String,
    done: u64,
    total: u64,
}

struct ProgressInner {
    snap: CloudSnapshot,
    active_files: BTreeMap<i64, ActiveFile>,
    samples: VecDeque<(Instant, u64)>,
    session_bytes: u64,
    version: u64,
    stopped: bool,
}

const SPEED_WINDOW: Duration = Duration::from_secs(4);

pub struct CloudProgress {
    inner: Mutex<ProgressInner>,
    changed: Condvar,
    paused: AtomicBool,
    schedule_paused: AtomicBool,
    cancel: AtomicBool,
    on_change: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Default for CloudProgress {
    fn default() -> Self {
        Self::new(CloudProviderId::GoogleDrive)
    }
}

impl CloudProgress {
    pub fn new(provider: CloudProviderId) -> Self {
        Self {
            inner: Mutex::new(ProgressInner {
                snap: CloudSnapshot::for_provider(provider),
                active_files: BTreeMap::new(),
                samples: VecDeque::new(),
                session_bytes: 0,
                version: 0,
                stopped: false,
            }),
            changed: Condvar::new(),
            paused: AtomicBool::new(false),
            schedule_paused: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            on_change: None,
        }
    }

    pub fn with_notifier(mut self, f: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_change = Some(Box::new(f));
        self
    }

    fn mutate(&self, f: impl FnOnce(&mut ProgressInner)) {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut g);
            g.version = g.version.wrapping_add(1);
        }
        self.changed.notify_all();
        if let Some(cb) = &self.on_change {
            cb();
        }
    }

    fn recompute_active(i: &mut ProgressInner) {
        i.snap.active_uploads = i.active_files.len() as u32;
        i.snap.current_file = i.active_files.values().next().map(|f| f.name.clone());
        i.snap.file_bytes_done = i.active_files.values().map(|f| f.done).sum();
        i.snap.file_bytes_total = i.active_files.values().map(|f| f.total).sum();
    }

    pub fn sync_meta(
        &self,
        enabled: bool,
        connected: bool,
        email: Option<String>,
        name: Option<String>,
        stats: CloudUploadStats,
    ) {
        self.mutate(|i| {
            i.snap.enabled = enabled;
            i.snap.connected = connected;
            i.snap.account_email = email;
            i.snap.account_name = name;
            i.snap.pending_count = stats.pending + stats.uploading;
            i.snap.done_count = stats.done;
            i.snap.failed_count = stats.failed;
            i.snap.pending_bytes = stats.pending_bytes;
        });
    }

    pub fn set_state(&self, state: CloudState, last_error: Option<String>) {
        self.mutate(|i| {
            i.snap.state = state;
            if state != CloudState::Uploading {
                i.active_files.clear();
                Self::recompute_active(i);
                i.snap.speed_bps = 0;
                i.samples.clear();
            }
            i.snap.last_error = last_error;
        });
    }

    pub fn begin_file(&self, name: &str, total: u64) {
        self.begin_file_id(0, name, total);
    }

    pub fn update_file_bytes(&self, done: u64) {
        self.update_file_id_bytes(0, done);
    }

    pub fn begin_file_id(&self, id: i64, name: &str, total: u64) {
        self.mutate(|i| {
            i.snap.state = CloudState::Uploading;
            i.snap.last_error = None;
            i.active_files.insert(id, ActiveFile { name: name.to_string(), done: 0, total });
            Self::recompute_active(i);
        });
    }

    pub fn update_file_id_bytes(&self, id: i64, done: u64) {
        let now = Instant::now();
        self.mutate(|i| {
            let delta = if let Some(entry) = i.active_files.get_mut(&id) {
                let d = done.saturating_sub(entry.done);
                entry.done = done.min(entry.total.max(done));
                d
            } else {
                0
            };
            Self::recompute_active(i);
            if delta > 0 {
                i.session_bytes = i.session_bytes.saturating_add(delta);
                i.samples.push_back((now, i.session_bytes));
                while let Some(&(t, _)) = i.samples.front() {
                    if now.duration_since(t) > SPEED_WINDOW {
                        i.samples.pop_front();
                    } else {
                        break;
                    }
                }
                if let (Some(&(t0, b0)), Some(&(t1, b1))) = (i.samples.front(), i.samples.back()) {
                    let dt = t1.duration_since(t0).as_secs_f64();
                    if dt >= 0.25 {
                        i.snap.speed_bps = ((b1 - b0) as f64 / dt) as u64;
                    }
                }
            }
        });
    }

    pub fn finish_file_id(&self, id: i64) {
        self.mutate(|i| {
            i.active_files.remove(&id);
            Self::recompute_active(i);
        });
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::Relaxed);
        self.mutate(|i| {
            i.snap.paused = true;
            i.snap.speed_bps = 0;
            i.samples.clear();
        });
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::Relaxed);
        self.mutate(|i| {
            i.snap.paused = false;
        });
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn set_schedule_paused(&self, paused: bool) {
        self.schedule_paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_schedule_paused(&self) -> bool {
        self.schedule_paused.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }

    pub fn clear_cancel(&self) {
        self.cancel.store(false, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn control_signal(&self) -> super::error::ControlSignal {
        if self.is_cancelled() || self.is_stopped() {
            super::error::ControlSignal::Cancel
        } else if self.is_paused() || self.is_schedule_paused() {
            super::error::ControlSignal::Pause
        } else {
            super::error::ControlSignal::Continue
        }
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.mutate(|i| i.stopped = true);
    }

    pub fn is_stopped(&self) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).stopped
    }

    pub fn snapshot(&self) -> CloudSnapshot {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).snap.clone()
    }

    pub fn snapshot_versioned(&self) -> (u64, CloudSnapshot) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (g.version, g.snap.clone())
    }

    pub fn wait_change(&self, last_version: u64) -> Option<(u64, CloudSnapshot)> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        while g.version == last_version && !g.stopped {
            g = self.changed.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        if g.stopped {
            None
        } else {
            Some((g.version, g.snap.clone()))
        }
    }
}
