//! Google Drive 后台上传线程与进度快照（与本地读卡解耦，零唤醒空闲）。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use serde::Serialize;
use walkdir::WalkDir;

use crate::config::Config;
use crate::manifest::{CloudUploadStats, Manifest};

use super::auth::{OAuthCredentials, TokenStore};
use super::client::{ControlSignal, DriveClient, DriveEndpoints, DriveError};
use super::{relative_remote_path, should_upload, PROVIDER};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CloudState {
    #[default]
    Disabled,
    Idle,
    Uploading,
    Paused,
    WaitingLocal,
    AuthRequired,
    Error,
}

impl CloudState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Uploading)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct CloudSnapshot {
    pub state: CloudState,
    pub enabled: bool,
    pub connected: bool,
    pub paused: bool,
    pub account_email: Option<String>,
    pub account_name: Option<String>,
    pub current_file: Option<String>,
    pub file_bytes_done: u64,
    pub file_bytes_total: u64,
    pub pending_count: u32,
    pub done_count: u32,
    pub failed_count: u32,
    pub pending_bytes: u64,
    pub speed_bps: u64,
    pub last_error: Option<String>,
}

struct ProgressInner {
    snap: CloudSnapshot,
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
    cancel: AtomicBool,
}

impl Default for CloudProgress {
    fn default() -> Self {
        Self::new()
    }
}

impl CloudProgress {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(ProgressInner {
                snap: CloudSnapshot::default(),
                samples: VecDeque::new(),
                session_bytes: 0,
                version: 0,
                stopped: false,
            }),
            changed: Condvar::new(),
            paused: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        }
    }

    fn mutate(&self, f: impl FnOnce(&mut ProgressInner)) {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut g);
            g.version = g.version.wrapping_add(1);
        }
        self.changed.notify_all();
    }

    pub fn sync_meta(&self, enabled: bool, connected: bool, email: Option<String>, name: Option<String>, stats: CloudUploadStats) {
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
                i.snap.current_file = None;
                i.snap.file_bytes_done = 0;
                i.snap.file_bytes_total = 0;
                i.snap.speed_bps = 0;
                i.samples.clear();
            }
            if last_error.is_some() || matches!(state, CloudState::Idle | CloudState::Disabled | CloudState::Uploading) {
                i.snap.last_error = last_error;
            }
        });
    }

    pub fn begin_file(&self, name: &str, total: u64) {
        self.mutate(|i| {
            i.snap.state = CloudState::Uploading;
            i.snap.current_file = Some(name.to_string());
            i.snap.file_bytes_done = 0;
            i.snap.file_bytes_total = total;
            i.snap.last_error = None;
        });
    }

    pub fn update_file_bytes(&self, done: u64) {
        self.mutate(|i| {
            let delta = done.saturating_sub(i.snap.file_bytes_done);
            i.snap.file_bytes_done = done;
            i.session_bytes = i.session_bytes.saturating_add(delta);
            let now = Instant::now();
            i.samples.push_back((now, i.session_bytes));
            while i.samples.len() > 2 && now.duration_since(i.samples[0].0) > SPEED_WINDOW {
                i.samples.pop_front();
            }
        });
    }

    pub fn pause(&self) {
        if !self.paused.swap(true, Ordering::SeqCst) {
            self.mutate(|i| {
                i.snap.paused = true;
                i.snap.speed_bps = 0;
                i.samples.clear();
            });
        }
    }

    pub fn resume(&self) {
        if self.paused.swap(false, Ordering::SeqCst) {
            self.mutate(|i| {
                i.snap.paused = false;
                i.samples.clear();
            });
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.mutate(|_| {});
    }

    pub fn clear_cancel(&self) {
        self.cancel.store(false, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn control_signal(&self) -> ControlSignal {
        if self.is_cancelled() {
            ControlSignal::Cancel
        } else if self.is_paused() {
            ControlSignal::Pause
        } else {
            ControlSignal::Continue
        }
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.mutate(|i| i.stopped = true);
    }

    pub fn is_stopped(&self) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).stopped
    }

    fn build_snapshot(i: &ProgressInner, paused: bool) -> CloudSnapshot {
        let mut s = i.snap.clone();
        s.paused = paused;
        if s.state == CloudState::Uploading && !paused {
            let now = Instant::now();
            let fresh = i.samples.back().map(|(t, _)| now.duration_since(*t) < SPEED_WINDOW).unwrap_or(false);
            if fresh && i.samples.len() >= 2 {
                let (t0, b0) = i.samples[0];
                let dt = now.duration_since(t0).as_secs_f64().max(0.25);
                s.speed_bps = (i.session_bytes.saturating_sub(b0) as f64 / dt) as u64;
            }
        } else {
            s.speed_bps = 0;
        }
        s
    }

    pub fn snapshot(&self) -> CloudSnapshot {
        let paused = self.is_paused();
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::build_snapshot(&g, paused)
    }

    pub fn snapshot_versioned(&self) -> (u64, CloudSnapshot) {
        let paused = self.is_paused();
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (g.version, Self::build_snapshot(&g, paused))
    }

    pub fn wait_change(&self, since_version: u64) -> Option<(u64, CloudSnapshot)> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        while g.version == since_version && !g.stopped {
            g = self.changed.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        if g.stopped {
            return None;
        }
        let paused = self.is_paused();
        Some((g.version, Self::build_snapshot(&g, paused)))
    }
}

#[derive(Debug)]
pub enum CloudCommand {
    /// 新文件入队或目标盘重新挂载
    Wake,
    /// 配置或登录状态变更
    ConfigChanged,
    /// 重试所有失败的上传
    RetryFailed,
    /// 扫描当前本地备份目录，将符合规则的已有文件补传入队
    ScanLocalTarget,
    /// 断开 Google 账号连接
    Disconnect,
    /// 退出后台线程
    Shutdown,
}

pub struct CloudWorker {
    cfg: Arc<RwLock<Config>>,
    progress: Arc<CloudProgress>,
    manifest_path: PathBuf,
    token_store: Arc<dyn TokenStore>,
    endpoints: DriveEndpoints,
}

impl CloudWorker {
    pub fn new(
        cfg: Arc<RwLock<Config>>,
        progress: Arc<CloudProgress>,
        manifest_path: PathBuf,
        token_store: Arc<dyn TokenStore>,
        endpoints: DriveEndpoints,
    ) -> Self {
        Self { cfg, progress, manifest_path, token_store, endpoints }
    }

    pub fn run(self, rx: Receiver<CloudCommand>) {
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(error = %e, "failed to create cloud tokio runtime");
                return;
            }
        };
        let http = match reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(300))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(error = %e, "failed to create cloud HTTP client");
                return;
            }
        };
        let manifest = match Manifest::open(&self.manifest_path) {
            Ok(m) => m,
            Err(e) => {
                tracing::error!(error = %e, "failed to open manifest for cloud worker");
                return;
            }
        };
        let _ = manifest.reset_interrupted_cloud_uploads(PROVIDER);

        let mut cached_creds: Option<OAuthCredentials> = None;
        let mut client: Option<DriveClient> = None;
        let mut missing_ids: Vec<i64> = Vec::new();
        let mut auth_blocked = false;
        let mut quota_blocked = false;

        let handle_cmd = |cmd: CloudCommand,
                          missing_ids: &mut Vec<i64>,
                          auth_blocked: &mut bool,
                          quota_blocked: &mut bool,
                          client: &mut Option<DriveClient>,
                          cached_creds: &mut Option<OAuthCredentials>|
         -> bool {
            match cmd {
                CloudCommand::Wake => {
                    missing_ids.clear();
                    *quota_blocked = false;
                }
                CloudCommand::ConfigChanged => {
                    missing_ids.clear();
                    *auth_blocked = false;
                    *quota_blocked = false;
                    self.progress.clear_cancel();
                    *client = None;
                }
                CloudCommand::RetryFailed => {
                    let _ = manifest.retry_failed_cloud_uploads(PROVIDER);
                    missing_ids.clear();
                    *auth_blocked = false;
                    *quota_blocked = false;
                    self.progress.clear_cancel();
                }
                CloudCommand::ScanLocalTarget => {
                    let cfg = self.read_cfg();
                    if let Some(root) = cfg.resolved_target_path().filter(|p| p.exists()) {
                        let added = scan_existing_into_queue(&manifest, &root, cfg.gdrive.filter);
                        tracing::info!(added, root = %root.display(), "scanned local backup dir for Google Drive");
                    }
                    missing_ids.clear();
                    *quota_blocked = false;
                }
                CloudCommand::Disconnect => {
                    *client = None;
                    *cached_creds = None;
                    missing_ids.clear();
                    *auth_blocked = false;
                    *quota_blocked = false;
                    self.progress.clear_cancel();
                }
                CloudCommand::Shutdown => return false,
            }
            true
        };

        loop {
            while let Ok(cmd) = rx.try_recv() {
                if !handle_cmd(cmd, &mut missing_ids, &mut auth_blocked, &mut quota_blocked, &mut client, &mut cached_creds) {
                    return;
                }
            }

            let cfg = self.read_cfg();
            let stats = manifest.cloud_upload_stats(PROVIDER).unwrap_or_default();
            let connected = self.token_store.load().ok().flatten().is_some();
            self.progress.sync_meta(
                cfg.gdrive.enabled,
                connected,
                cfg.gdrive.account_email.clone(),
                cfg.gdrive.account_name.clone(),
                stats.clone(),
            );

            if !cfg.gdrive.enabled {
                self.progress.set_state(CloudState::Disabled, None);
            } else if !connected || auth_blocked {
                let err = if auth_blocked {
                    Some("Google Drive 授权已失效，请在设置中重新连接".into())
                } else {
                    None
                };
                self.progress.set_state(CloudState::AuthRequired, err);
            } else if self.progress.is_paused() {
                self.progress.set_state(CloudState::Paused, None);
            } else if !quota_blocked {
                let creds = cfg.gdrive.effective_client_id().map(|id| OAuthCredentials {
                    client_id: id.to_string(),
                    client_secret: cfg.gdrive.effective_client_secret().map(str::to_string),
                });
                if client.is_none() || cached_creds != creds {
                    cached_creds = creds.clone();
                    client = Some(DriveClient::new(
                        http.clone(),
                        self.endpoints.clone(),
                        creds,
                        self.token_store.clone(),
                    ));
                }

                match manifest.next_pending_cloud_upload(PROVIDER, &missing_ids) {
                    Ok(Some(row)) => {
                        if !row.local_path.exists() {
                            missing_ids.push(row.id);
                            continue;
                        }
                        let _ = manifest.mark_cloud_uploading(row.id);
                        let file_name = row
                            .local_path
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| row.remote_path.clone());
                        self.progress.begin_file(&file_name, row.size);

                        let (sub_dirs, remote_name) = split_remote_path(&row.remote_path, &file_name);
                        let root_name = cfg.gdrive.effective_root_folder_name().to_string();
                        let root_hint = cfg.gdrive.root_folder_id.clone();
                        let cli = client.as_ref().expect("client initialized");
                        let prog = self.progress.clone();

                        let upload_res = rt.block_on(async {
                            let (root_id, parent_id) =
                                cli.ensure_folder_path(&root_name, root_hint.as_deref(), &sub_dirs).await?;
                            let uploaded = cli
                                .upload_file_resumable(
                                    &parent_id,
                                    &remote_name,
                                    &row.local_path,
                                    |done| prog.update_file_bytes(done),
                                    || prog.control_signal(),
                                )
                                .await?;
                            Ok::<_, DriveError>((root_id, uploaded))
                        });

                        match upload_res {
                            Ok((root_id, uploaded)) => {
                                let _ = manifest.mark_cloud_done(row.id, &uploaded.id, uploaded.md5_checksum.as_deref());
                                // 缓存云端根目录 ID 到内存配置，减少后续目录查询
                                if cfg.gdrive.root_folder_id.as_deref() != Some(root_id.as_str()) {
                                    if let Ok(mut g) = self.cfg.write() {
                                        if g.gdrive.effective_root_folder_name() == root_name {
                                            g.gdrive.root_folder_id = Some(root_id);
                                        }
                                    }
                                }
                                tracing::info!(
                                    file = %row.remote_path,
                                    id = %uploaded.id,
                                    dedup = uploaded.deduplicated,
                                    "Google Drive upload complete"
                                );
                                continue;
                            }
                            Err(DriveError::Paused) => {
                                let _ = manifest.mark_cloud_pending(row.id);
                                self.progress.set_state(CloudState::Paused, None);
                            }
                            Err(DriveError::Cancelled) => {
                                let _ = manifest.mark_cloud_pending(row.id);
                                self.progress.clear_cancel();
                            }
                            Err(DriveError::LocalMissing) => {
                                let _ = manifest.mark_cloud_pending(row.id);
                                missing_ids.push(row.id);
                                continue;
                            }
                            Err(DriveError::AuthRequired(msg)) => {
                                let _ = manifest.mark_cloud_pending(row.id);
                                auth_blocked = true;
                                self.progress.set_state(CloudState::AuthRequired, Some(msg));
                            }
                            Err(DriveError::QuotaExceeded) => {
                                let msg = DriveError::QuotaExceeded.to_string();
                                let _ = manifest.mark_cloud_failed(row.id, &msg);
                                quota_blocked = true;
                                self.progress.set_state(CloudState::Error, Some(msg));
                            }
                            Err(e) => {
                                let msg = e.to_string();
                                tracing::warn!(file = %row.remote_path, error = %msg, "Google Drive upload failed");
                                let _ = manifest.mark_cloud_failed(row.id, &msg);
                                self.progress.set_state(CloudState::Error, Some(msg));
                                continue;
                            }
                        }
                    }
                    Ok(None) => {
                        let stats = manifest.cloud_upload_stats(PROVIDER).unwrap_or_default();
                        self.progress.sync_meta(
                            cfg.gdrive.enabled,
                            connected,
                            cfg.gdrive.account_email.clone(),
                            cfg.gdrive.account_name.clone(),
                            stats.clone(),
                        );
                        if !missing_ids.is_empty() && stats.pending > 0 {
                            self.progress.set_state(CloudState::WaitingLocal, None);
                        } else if stats.failed > 0 {
                            let err = manifest
                                .recent_cloud_uploads(PROVIDER, 5)
                                .ok()
                                .and_then(|rows| rows.into_iter().find(|r| r.status == "failed").and_then(|r| r.error));
                            self.progress.set_state(CloudState::Error, err);
                        } else {
                            self.progress.set_state(CloudState::Idle, None);
                        }
                    }
                    Err(e) => {
                        self.progress.set_state(CloudState::Error, Some(e.to_string()));
                    }
                }
            }

            // 空闲时零唤醒阻塞等待下一条命令
            match rx.recv() {
                Ok(cmd) => {
                    if !handle_cmd(cmd, &mut missing_ids, &mut auth_blocked, &mut quota_blocked, &mut client, &mut cached_creds) {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    }

    fn read_cfg(&self) -> Config {
        self.cfg.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn split_remote_path(remote_path: &str, fallback_name: &str) -> (Vec<String>, String) {
    let mut parts: Vec<String> = remote_path
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let name = parts.pop().unwrap_or_else(|| fallback_name.to_string());
    (parts, name)
}

/// 扫描本地目标目录中已有文件，将符合过滤规则的文件批量入队（已完成项自动去重）
pub fn scan_existing_into_queue(manifest: &Manifest, target_root: &Path, filter: crate::config::CloudUploadFilter) -> usize {
    let mut added = 0usize;
    for entry in WalkDir::new(target_root).follow_links(false).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if !should_upload(path, filter) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let remote = relative_remote_path(target_root, path);
        if matches!(manifest.enqueue_cloud_upload(PROVIDER, path, &remote, meta.len()), Ok(true)) {
            added += 1;
        }
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CloudUploadFilter;

    #[test]
    fn splits_remote_path_into_dirs_and_filename() {
        let (dirs, name) = split_remote_path("2026/10/20/IMG_0001.JPG", "fallback.jpg");
        assert_eq!(dirs, vec!["2026", "10", "20"]);
        assert_eq!(name, "IMG_0001.JPG");

        let (dirs2, name2) = split_remote_path("IMG_0001.JPG", "fallback.jpg");
        assert!(dirs2.is_empty());
        assert_eq!(name2, "IMG_0001.JPG");
    }

    #[test]
    fn scan_existing_respects_filter_and_deduplicates() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("2026/10/20");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("IMG_1.JPG"), b"jpgdata").unwrap();
        std::fs::write(sub.join("IMG_1.CR3"), b"rawdata").unwrap();
        std::fs::write(sub.join("C001.MP4"), b"videodata").unwrap();
        std::fs::write(sub.join(".hidden.jpg"), b"skip").unwrap();

        let manifest = Manifest::open_in_memory().unwrap();
        let added = scan_existing_into_queue(&manifest, dir.path(), CloudUploadFilter::PhotosOnly);
        assert_eq!(added, 1);
        // 再次扫描不重复入队
        assert_eq!(scan_existing_into_queue(&manifest, dir.path(), CloudUploadFilter::PhotosOnly), 0);

        let added_raw = scan_existing_into_queue(&manifest, dir.path(), CloudUploadFilter::PhotosAndRaw);
        assert_eq!(added_raw, 1);
    }
}
