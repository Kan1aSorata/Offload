//! Google Drive 后台并发上传线程与进度快照（与本地读卡解耦，空闲零唤醒）。

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use serde::Serialize;
use tokio::task::JoinSet;
use walkdir::WalkDir;

use crate::config::Config;
use crate::manifest::{CloudUploadRow, CloudUploadStats, Manifest};

use super::auth::{OAuthCredentials, TokenStore};
use super::client::{ControlSignal, DriveClient, DriveEndpoints, DriveError, UploadedFile};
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
                active_files: BTreeMap::new(),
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

    fn recompute_active(i: &mut ProgressInner) {
        i.snap.active_uploads = i.active_files.len() as u32;
        i.snap.current_file = i.active_files.values().next().map(|f| f.name.clone());
        i.snap.file_bytes_done = i.active_files.values().map(|f| f.done).sum();
        i.snap.file_bytes_total = i.active_files.values().map(|f| f.total).sum();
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
                i.active_files.clear();
                Self::recompute_active(i);
                i.snap.speed_bps = 0;
                i.samples.clear();
            }
            if last_error.is_some() || matches!(state, CloudState::Idle | CloudState::Disabled | CloudState::Uploading) {
                i.snap.last_error = last_error;
            }
        });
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
                let now = Instant::now();
                i.samples.push_back((now, i.session_bytes));
                while i.samples.len() > 2 && now.duration_since(i.samples[0].0) > SPEED_WINDOW {
                    i.samples.pop_front();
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

struct UploadOutcome {
    row: CloudUploadRow,
    root_segments: Vec<String>,
    result: Result<(String, UploadedFile), DriveError>,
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
        let rt = match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("cloud-tokio")
            .enable_all()
            .build()
        {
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

        rt.block_on(self.run_async(rx, http, manifest));
    }

    async fn run_async(self, rx: Receiver<CloudCommand>, http: reqwest::Client, manifest: Manifest) {
        let mut cached_creds: Option<OAuthCredentials> = None;
        let mut cached_root_segments: Vec<String> = Vec::new();
        let mut client: Option<Arc<DriveClient>> = None;
        let mut missing_ids: Vec<i64> = Vec::new();
        let mut auth_blocked = false;
        let mut quota_blocked = false;
        let mut in_flight: JoinSet<UploadOutcome> = JoinSet::new();

        loop {
            // 1. 先处理所有待处理命令
            while let Ok(cmd) = rx.try_recv() {
                let keep_running = self
                    .apply_command(
                        cmd,
                        &manifest,
                        &mut in_flight,
                        &mut missing_ids,
                        &mut auth_blocked,
                        &mut quota_blocked,
                        &mut client,
                        &mut cached_creds,
                        &mut cached_root_segments,
                    )
                    .await;
                if !keep_running {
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

            // 2. 只要允许上传，就按当前并发上限填满并发槽位
            let can_dispatch = cfg.gdrive.enabled
                && connected
                && !auth_blocked
                && !quota_blocked
                && !self.progress.is_paused()
                && !self.progress.is_cancelled();

            if can_dispatch {
                let creds = cfg.gdrive.effective_client_id().map(|id| OAuthCredentials {
                    client_id: id.to_string(),
                    client_secret: cfg.gdrive.effective_client_secret().map(str::to_string),
                });
                let root_segments = cfg.gdrive.root_folder_segments();
                if client.is_none() || cached_creds != creds {
                    cached_creds = creds.clone();
                    client = Some(Arc::new(DriveClient::new(
                        http.clone(),
                        self.endpoints.clone(),
                        creds,
                        self.token_store.clone(),
                    )));
                }
                cached_root_segments = root_segments.clone();

                let max_conc = cfg.gdrive.effective_upload_concurrency();
                let cli = client.as_ref().expect("client initialized");

                while in_flight.len() < max_conc {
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
                            self.progress.begin_file_id(row.id, &file_name, row.size);

                            let (sub_dirs, remote_name) = split_remote_path(&row.remote_path, &file_name);
                            let root_segs = root_segments.clone();
                            let root_path_str = root_segs.join("/");
                            let root_hint = self.read_cfg().gdrive.root_folder_id;
                            let cli_clone = cli.clone();
                            let prog = self.progress.clone();
                            let row_id = row.id;

                            in_flight.spawn(async move {
                                let result = async {
                                    let (root_id, parent_id) = cli_clone
                                        .ensure_folder_path(&root_path_str, root_hint.as_deref(), &sub_dirs)
                                        .await?;
                                    let uploaded = cli_clone
                                        .upload_file_resumable(
                                            &parent_id,
                                            &remote_name,
                                            &row.local_path,
                                            |done| prog.update_file_id_bytes(row_id, done),
                                            || prog.control_signal(),
                                        )
                                        .await?;
                                    Ok::<_, DriveError>((root_id, uploaded))
                                }
                                .await;
                                UploadOutcome { row, root_segments: root_segs, result }
                            });
                        }
                        Ok(None) => break,
                        Err(e) => {
                            self.progress.set_state(CloudState::Error, Some(e.to_string()));
                            break;
                        }
                    }
                }
            }

            // 3. 有并发任务正在跑：等待任一任务完成，同时定期检查新命令/暂停
            if !in_flight.is_empty() {
                tokio::select! {
                    joined = in_flight.join_next() => {
                        if let Some(Ok(outcome)) = joined {
                            self.handle_outcome(
                                outcome,
                                &manifest,
                                &mut in_flight,
                                &mut missing_ids,
                                &mut auth_blocked,
                                &mut quota_blocked,
                            )
                            .await;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(120)) => {}
                }
                continue;
            }

            // 4. 此时已无在途任务：同步最终空闲/暂停/等待/异常状态，并零唤醒阻塞等下一条命令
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
            } else if quota_blocked {
                self.progress.set_state(CloudState::Error, Some(DriveError::QuotaExceeded.to_string()));
            } else if !missing_ids.is_empty() && stats.pending > 0 {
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

            let next_cmd = tokio::task::block_in_place(|| rx.recv());
            match next_cmd {
                Ok(cmd) => {
                    let keep_running = self
                        .apply_command(
                            cmd,
                            &manifest,
                            &mut in_flight,
                            &mut missing_ids,
                            &mut auth_blocked,
                            &mut quota_blocked,
                            &mut client,
                            &mut cached_creds,
                            &mut cached_root_segments,
                        )
                        .await;
                    if !keep_running {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn apply_command(
        &self,
        cmd: CloudCommand,
        manifest: &Manifest,
        in_flight: &mut JoinSet<UploadOutcome>,
        missing_ids: &mut Vec<i64>,
        auth_blocked: &mut bool,
        quota_blocked: &mut bool,
        client: &mut Option<Arc<DriveClient>>,
        cached_creds: &mut Option<OAuthCredentials>,
        cached_root_segments: &mut Vec<String>,
    ) -> bool {
        match cmd {
            CloudCommand::Wake => {
                missing_ids.clear();
                *quota_blocked = false;
            }
            CloudCommand::ConfigChanged => {
                let cfg = self.read_cfg();
                let new_creds = cfg.gdrive.effective_client_id().map(|id| OAuthCredentials {
                    client_id: id.to_string(),
                    client_secret: cfg.gdrive.effective_client_secret().map(str::to_string),
                });
                let new_root = cfg.gdrive.root_folder_segments();
                let needs_reset = !cfg.gdrive.enabled || *cached_creds != new_creds || *cached_root_segments != new_root;

                missing_ids.clear();
                *auth_blocked = false;
                *quota_blocked = false;

                if needs_reset {
                    if !in_flight.is_empty() {
                        self.progress.cancel();
                        self.drain_in_flight(in_flight, manifest).await;
                    }
                    self.progress.clear_cancel();
                    *client = None;
                }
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
                    let added = scan_existing_into_queue(manifest, &root, cfg.gdrive.filter);
                    tracing::info!(added, root = %root.display(), "scanned local backup dir for Google Drive");
                }
                missing_ids.clear();
                *quota_blocked = false;
            }
            CloudCommand::Disconnect => {
                if !in_flight.is_empty() {
                    self.progress.cancel();
                    self.drain_in_flight(in_flight, manifest).await;
                }
                *client = None;
                *cached_creds = None;
                cached_root_segments.clear();
                missing_ids.clear();
                *auth_blocked = false;
                *quota_blocked = false;
                self.progress.clear_cancel();
            }
            CloudCommand::Shutdown => {
                if !in_flight.is_empty() {
                    self.progress.cancel();
                    self.drain_in_flight(in_flight, manifest).await;
                }
                return false;
            }
        }
        true
    }

    async fn handle_outcome(
        &self,
        outcome: UploadOutcome,
        manifest: &Manifest,
        in_flight: &mut JoinSet<UploadOutcome>,
        missing_ids: &mut Vec<i64>,
        auth_blocked: &mut bool,
        quota_blocked: &mut bool,
    ) {
        self.progress.finish_file_id(outcome.row.id);
        match outcome.result {
            Ok((root_id, uploaded)) => {
                let _ = manifest.mark_cloud_done(outcome.row.id, &uploaded.id, uploaded.md5_checksum.as_deref());
                // 缓存云端根目录 ID 到内存配置，减少后续目录查询
                if let Ok(mut g) = self.cfg.write() {
                    if g.gdrive.root_folder_segments() == outcome.root_segments
                        && g.gdrive.root_folder_id.as_deref() != Some(root_id.as_str())
                    {
                        g.gdrive.root_folder_id = Some(root_id);
                    }
                }
                tracing::info!(
                    file = %outcome.row.remote_path,
                    id = %uploaded.id,
                    dedup = uploaded.deduplicated,
                    "Google Drive upload complete"
                );
            }
            Err(DriveError::Paused) => {
                let _ = manifest.mark_cloud_pending(outcome.row.id);
            }
            Err(DriveError::Cancelled) => {
                let _ = manifest.mark_cloud_pending(outcome.row.id);
            }
            Err(DriveError::LocalMissing) => {
                let _ = manifest.mark_cloud_pending(outcome.row.id);
                if !missing_ids.contains(&outcome.row.id) {
                    missing_ids.push(outcome.row.id);
                }
            }
            Err(DriveError::AuthRequired(msg)) => {
                let _ = manifest.mark_cloud_pending(outcome.row.id);
                *auth_blocked = true;
                if !in_flight.is_empty() {
                    self.progress.cancel();
                    self.drain_in_flight(in_flight, manifest).await;
                    self.progress.clear_cancel();
                }
                self.progress.set_state(CloudState::AuthRequired, Some(msg));
            }
            Err(DriveError::QuotaExceeded) => {
                let msg = DriveError::QuotaExceeded.to_string();
                let _ = manifest.mark_cloud_failed(outcome.row.id, &msg);
                *quota_blocked = true;
                if !in_flight.is_empty() {
                    self.progress.cancel();
                    self.drain_in_flight(in_flight, manifest).await;
                    self.progress.clear_cancel();
                }
                self.progress.set_state(CloudState::Error, Some(msg));
            }
            Err(e) => {
                let msg = e.to_string();
                tracing::warn!(file = %outcome.row.remote_path, error = %msg, "Google Drive upload failed");
                let _ = manifest.mark_cloud_failed(outcome.row.id, &msg);
            }
        }
    }

    async fn drain_in_flight(&self, in_flight: &mut JoinSet<UploadOutcome>, manifest: &Manifest) {
        while let Some(joined) = in_flight.join_next().await {
            if let Ok(outcome) = joined {
                self.progress.finish_file_id(outcome.row.id);
                match outcome.result {
                    Ok((_, uploaded)) => {
                        let _ = manifest.mark_cloud_done(outcome.row.id, &uploaded.id, uploaded.md5_checksum.as_deref());
                    }
                    Err(DriveError::Paused | DriveError::Cancelled | DriveError::LocalMissing | DriveError::AuthRequired(_)) => {
                        let _ = manifest.mark_cloud_pending(outcome.row.id);
                    }
                    Err(e) => {
                        let _ = manifest.mark_cloud_failed(outcome.row.id, &e.to_string());
                    }
                }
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
    use crate::config::{CloudUploadFilter, GoogleDriveConfig};
    use crate::gdrive::auth::{DefaultTokenStore, OAuthEndpoints, TokenData};
    use crate::progress::unix_now;
    use md5::{Digest as _, Md5};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomOrd};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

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

    #[test]
    fn concurrent_worker_uploads_multiple_files_without_duplicate_folders() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let folder_creates = Arc::new(AtomicUsize::new(0));
        let active_puts = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));
        let next_session = Arc::new(AtomicUsize::new(1));
        let next_folder = Arc::new(AtomicUsize::new(1));
        let created_folders: Arc<Mutex<HashMap<(String, String), String>>> = Arc::new(Mutex::new(HashMap::new()));

        let (port, srv_handle) = rt.block_on(async {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let base = format!("http://127.0.0.1:{port}");
            let fc = folder_creates.clone();
            let ap = active_puts.clone();
            let mc = max_concurrent.clone();
            let ns = next_session.clone();
            let nf = next_folder.clone();
            let cf = created_folders.clone();

            let handle = tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    let base = base.clone();
                    let fc = fc.clone();
                    let ap = ap.clone();
                    let mc = mc.clone();
                    let ns = ns.clone();
                    let nf = nf.clone();
                    let cf = cf.clone();
                    tokio::spawn(async move {
                        let mut reader = BufReader::new(socket);
                        let mut req_line = String::new();
                        if reader.read_line(&mut req_line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let mut parts = req_line.split_whitespace();
                        let method = parts.next().unwrap_or("").to_string();
                        let target = parts.next().unwrap_or("").to_string();
                        let mut content_length = 0usize;
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
                                break;
                            }
                            if let Some((k, v)) = line.split_once(':') {
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    content_length = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        let mut body = vec![0u8; content_length];
                        if content_length > 0 {
                            let _ = reader.read_exact(&mut body).await;
                        }

                        let (status, extra_headers, resp_body) = if method == "GET" && target.starts_with("/drive/v3/files") {
                            ("200 OK", String::new(), r#"{"files":[]}"#.to_string())
                        } else if method == "POST" && target.starts_with("/drive/v3/files") {
                            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
                            let name = v["name"].as_str().unwrap().to_string();
                            let parent = v["parents"][0].as_str().unwrap().to_string();
                            fc.fetch_add(1, AtomOrd::SeqCst);
                            let id = format!("folder-{}", nf.fetch_add(1, AtomOrd::SeqCst));
                            cf.lock().unwrap().insert((parent, name), id.clone());
                            ("200 OK", String::new(), format!(r#"{{"id":"{id}"}}"#))
                        } else if method == "POST" && target.starts_with("/upload/drive/v3/files") {
                            let sid = ns.fetch_add(1, AtomOrd::SeqCst);
                            let loc = format!("{base}/upload-session/{sid}");
                            ("200 OK", format!("Location: {loc}\r\n"), String::new())
                        } else if method == "PUT" && target.starts_with("/upload-session/") {
                            let now_active = ap.fetch_add(1, AtomOrd::SeqCst) + 1;
                            mc.fetch_max(now_active, AtomOrd::SeqCst);
                            tokio::time::sleep(Duration::from_millis(80)).await;
                            ap.fetch_sub(1, AtomOrd::SeqCst);
                            let md5: String = Md5::digest(&body).iter().map(|b| format!("{b:02x}")).collect();
                            (
                                "200 OK",
                                String::new(),
                                format!(r#"{{"id":"file-{target}","md5Checksum":"{md5}","size":"{}"}}"#, body.len()),
                            )
                        } else {
                            ("404 Not Found", String::new(), r#"{"error":{"message":"not found"}}"#.to_string())
                        };

                        let mut socket = reader.into_inner();
                        let resp = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                            resp_body.len()
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                    });
                }
            });
            (port, handle)
        });

        let dir = tempfile::tempdir().unwrap();
        let manifest_path = dir.path().join("manifest.db");
        let target_dir = dir.path().join("target/2026/10/20");
        std::fs::create_dir_all(&target_dir).unwrap();

        let manifest = Manifest::open(&manifest_path).unwrap();
        for i in 0..6 {
            let p = target_dir.join(format!("IMG_{i:04}.JPG"));
            std::fs::write(&p, vec![i as u8; 4096]).unwrap();
            manifest
                .enqueue_cloud_upload(PROVIDER, &p, &format!("2026/10/20/IMG_{i:04}.JPG"), 4096)
                .unwrap();
        }
        drop(manifest);

        let token_store = Arc::new(DefaultTokenStore::file_only(dir.path().join("tok.json")));
        token_store
            .save(&TokenData {
                access_token: "tok".into(),
                refresh_token: Some("rt".into()),
                expires_at: unix_now() + 3600,
                scope: Some(super::super::DRIVE_FILE_SCOPE.into()),
            })
            .unwrap();

        let cfg = Arc::new(RwLock::new(Config {
            gdrive: GoogleDriveConfig {
                enabled: true,
                root_folder_name: "Photos/Offload".into(),
                upload_concurrency: 3,
                ..Default::default()
            },
            ..Default::default()
        }));
        let progress = Arc::new(CloudProgress::new());
        let (tx, rx) = crossbeam_channel::unbounded();
        let endpoints = DriveEndpoints {
            api_base: format!("http://127.0.0.1:{port}/drive/v3"),
            upload_base: format!("http://127.0.0.1:{port}/upload/drive/v3"),
            oauth: OAuthEndpoints::default(),
        };
        let worker = CloudWorker::new(cfg, progress.clone(), manifest_path.clone(), token_store, endpoints);
        let t = std::thread::spawn(move || worker.run(rx));

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = progress.snapshot();
            if snap.done_count == 6 && snap.state == CloudState::Idle {
                break;
            }
            assert!(Instant::now() < deadline, "timed out waiting for concurrent uploads: {snap:?}");
            std::thread::sleep(Duration::from_millis(30));
        }

        let _ = tx.send(CloudCommand::Shutdown);
        t.join().unwrap();
        srv_handle.abort();
        drop(rt);

        // 应真正并发上传（并发度 >= 2 且 <= 3）
        let peak = max_concurrent.load(AtomOrd::SeqCst);
        assert!((2..=3).contains(&peak), "expected peak concurrency in 2..=3, got {peak}");
        // Photos / Offload / 2026 / 10 / 20 共 5 层目录，每层只能创建 1 次，不能有重复文件夹
        assert_eq!(folder_creates.load(AtomOrd::SeqCst), 5);
    }
}
