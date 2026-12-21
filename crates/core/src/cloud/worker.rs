//! 通用单 Provider 后台并发上传线程（按 Provider 独立队列调度、零唤醒空闲）。

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crossbeam_channel::Receiver;
use tokio::task::JoinSet;
use walkdir::WalkDir;

use crate::config::{CloudUploadFilter, Config};
use crate::manifest::{CloudUploadRow, Manifest};
use crate::progress::Progress;

use super::auth::TokenStore;
use super::error::CloudError;
use super::types::{AuthKind, CloudCommand, CloudProgress, CloudProviderId, CloudState, UploadedFile};
use super::{build_provider_client, relative_remote_path, should_upload, CloudProvider, UploadRequest};

struct UploadOutcome {
    row: CloudUploadRow,
    result: Result<UploadedFile, CloudError>,
}

pub struct GenericCloudWorker {
    provider_id: CloudProviderId,
    cfg: Arc<RwLock<Config>>,
    progress: Arc<CloudProgress>,
    local_progress: Arc<Progress>,
    manifest_path: PathBuf,
    token_store: Arc<dyn TokenStore>,
}

impl GenericCloudWorker {
    pub fn new(
        provider_id: CloudProviderId,
        cfg: Arc<RwLock<Config>>,
        progress: Arc<CloudProgress>,
        local_progress: Arc<Progress>,
        manifest_path: PathBuf,
        token_store: Arc<dyn TokenStore>,
    ) -> Self {
        Self {
            provider_id,
            cfg,
            progress,
            local_progress,
            manifest_path,
            token_store,
        }
    }

    fn read_cfg(&self) -> Config {
        self.cfg.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn max_concurrency(&self, cfg: &Config) -> usize {
        match self.provider_id {
            CloudProviderId::GoogleDrive => cfg.gdrive.effective_upload_concurrency(),
            _ => 1,
        }
    }

    fn is_connected(&self, cfg: &Config) -> bool {
        match self.provider_id.auth_kind() {
            AuthKind::OAuth2 => self.token_store.load().ok().flatten().is_some(),
            AuthKind::Credentials => match self.provider_id {
                CloudProviderId::Webdav => cfg.cloud.webdav.has_credentials(),
                CloudProviderId::S3 => {
                    cfg.cloud.s3.has_credentials()
                        && (cfg.cloud.s3.secret_access_key.as_deref().is_some_and(|s| !s.trim().is_empty())
                            || self.token_store.load().ok().flatten().is_some())
                }
                _ => false,
            },
        }
    }

    pub fn run(self, rx: Receiver<CloudCommand>) {
        let rt = match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name(format!("cloud-rt-{}", self.provider_id.as_str()))
            .enable_all()
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(provider = %self.provider_id, error = %e, "failed to create cloud tokio runtime");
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
                tracing::error!(provider = %self.provider_id, error = %e, "failed to create cloud HTTP client");
                return;
            }
        };
        let manifest = match Manifest::open(&self.manifest_path) {
            Ok(m) => m,
            Err(e) => {
                tracing::error!(provider = %self.provider_id, error = %e, "failed to open manifest for cloud worker");
                return;
            }
        };

        let provider_key = self.provider_id.as_str();
        let _ = manifest.reset_interrupted_cloud_uploads(provider_key);

        rt.block_on(self.run_async(rx, http, manifest));
    }

    async fn run_async(self, rx: Receiver<CloudCommand>, http: reqwest::Client, manifest: Manifest) {
        let provider_key = self.provider_id.as_str();
        let mut client: Option<Arc<dyn CloudProvider>> = None;
        let mut missing_ids: Vec<i64> = Vec::new();
        let mut auth_blocked = false;
        let mut quota_blocked = false;
        let mut bypass_schedule = false;
        let mut in_flight: JoinSet<UploadOutcome> = JoinSet::new();

        loop {
            while let Ok(cmd) = rx.try_recv() {
                let keep = self
                    .apply_cmd(
                        cmd,
                        &manifest,
                        &mut in_flight,
                        &mut missing_ids,
                        &mut auth_blocked,
                        &mut quota_blocked,
                        &mut bypass_schedule,
                        &mut client,
                    )
                    .await;
                if !keep {
                    return;
                }
            }

            let cfg = self.read_cfg();
            let enabled = cfg.provider_enabled(self.provider_id);
            let connected = self.is_connected(&cfg);
            let (account_email, account_name) = cfg.provider_account_meta(self.provider_id);
            let stats = manifest.cloud_upload_stats(provider_key).unwrap_or_default();
            self.progress.sync_meta(
                enabled,
                connected,
                account_email.clone(),
                account_name.clone(),
                stats.clone(),
            );

            let card_busy = self.local_progress.state().is_active();
            let schedule_blocked =
                !bypass_schedule && !cfg.cloud.schedule.is_upload_allowed_now(card_busy);
            self.progress.set_schedule_paused(schedule_blocked);

            let can_dispatch = enabled
                && connected
                && !auth_blocked
                && !quota_blocked
                && !schedule_blocked
                && !self.progress.is_paused()
                && !self.progress.is_cancelled();

            if can_dispatch {
                if client.is_none() {
                    match build_provider_client(self.provider_id, http.clone(), &cfg, self.token_store.clone()) {
                        Ok(c) => client = Some(Arc::from(c)),
                        Err(CloudError::AuthRequired(msg)) => {
                            auth_blocked = true;
                            self.progress.set_state(CloudState::AuthRequired, Some(msg));
                        }
                        Err(e) => {
                            self.progress.set_state(CloudState::Error, Some(e.to_string()));
                        }
                    }
                }

                if let Some(cli) = client.as_ref() {
                    let max_conc = self.max_concurrency(&cfg);
                    while in_flight.len() < max_conc {
                        match manifest.next_pending_cloud_upload(provider_key, &missing_ids) {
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

                                let cli_clone = cli.clone();
                                let prog = self.progress.clone();
                                let row_id = row.id;

                                in_flight.spawn(async move {
                                    let result = cli_clone
                                        .upload(
                                            UploadRequest {
                                                local_path: &row.local_path,
                                                remote_path: &row.remote_path,
                                                file_size: row.size,
                                            },
                                            &|done| prog.update_file_id_bytes(row_id, done),
                                            &|| prog.control_signal(),
                                        )
                                        .await;
                                    UploadOutcome { row, result }
                                });
                            }
                            Ok(None) => break,
                            Err(e) => {
                                tracing::warn!(provider = %self.provider_id, error = %e, "manifest cloud queue read failed");
                                self.progress.set_state(CloudState::Error, Some(e.to_string()));
                                break;
                            }
                        }
                    }
                }
            }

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

            // 此时无在途任务，更新稳态快照
            self.progress.set_schedule_paused(false);
            let cfg = self.read_cfg();
            let enabled = cfg.provider_enabled(self.provider_id);
            let connected = self.is_connected(&cfg);
            let (account_email, account_name) = cfg.provider_account_meta(self.provider_id);
            let stats = manifest.cloud_upload_stats(provider_key).unwrap_or_default();
            if stats.pending == 0 && stats.uploading == 0 {
                bypass_schedule = false;
            }
            let card_busy = self.local_progress.state().is_active();
            let schedule_blocked =
                !bypass_schedule && !cfg.cloud.schedule.is_upload_allowed_now(card_busy);
            self.progress.sync_meta(
                enabled,
                connected,
                account_email.clone(),
                account_name.clone(),
                stats.clone(),
            );

            if !enabled {
                self.progress.set_state(CloudState::Disabled, None);
            } else if !connected || auth_blocked {
                let err = if auth_blocked {
                    Some(format!("{} 授权或凭据已失效，请在设置中重新连接", self.provider_id.display_name()))
                } else {
                    None
                };
                self.progress.set_state(CloudState::AuthRequired, err);
            } else if self.progress.is_paused() {
                self.progress.set_state(CloudState::Paused, None);
            } else if quota_blocked {
                self.progress.set_state(CloudState::Error, Some(CloudError::QuotaExceeded.to_string()));
            } else if schedule_blocked && stats.pending > 0 {
                self.progress.set_state(CloudState::WaitingSchedule, None);
            } else if !missing_ids.is_empty() && stats.pending > 0 {
                self.progress.set_state(CloudState::WaitingLocal, None);
            } else if stats.failed > 0 {
                let err = manifest
                    .recent_cloud_uploads(provider_key, 5)
                    .ok()
                    .and_then(|rows| rows.into_iter().find(|r| r.status == "failed").and_then(|r| r.error));
                self.progress.set_state(CloudState::Error, err);
            } else {
                self.progress.set_state(CloudState::Idle, None);
            }

            // 空闲/暂停/阻塞时零唤醒阻塞等待下一次指令；等待闲时或等待本地盘时低频定时复查
            let wait_schedule = enabled
                && connected
                && !auth_blocked
                && !quota_blocked
                && !self.progress.is_paused()
                && schedule_blocked
                && stats.pending > 0;
            let wait_missing = !missing_ids.is_empty() && enabled && !self.progress.is_paused();
            let cmd = tokio::task::block_in_place(|| {
                if wait_schedule {
                    match rx.recv_timeout(cfg.cloud.schedule.poll_interval()) {
                        Ok(c) => Some(Ok(c)),
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => None,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => Some(Err(())),
                    }
                } else if wait_missing {
                    match rx.recv_timeout(Duration::from_secs(15)) {
                        Ok(c) => Some(Ok(c)),
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => None,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => Some(Err(())),
                    }
                } else {
                    Some(rx.recv().map_err(|_| ()))
                }
            });

            match cmd {
                None => {
                    if wait_missing {
                        missing_ids.clear();
                    }
                    continue;
                }
                Some(Err(())) => return,
                Some(Ok(c)) => {
                    let keep = self
                        .apply_cmd(
                            c,
                            &manifest,
                            &mut in_flight,
                            &mut missing_ids,
                            &mut auth_blocked,
                            &mut quota_blocked,
                            &mut bypass_schedule,
                            &mut client,
                        )
                        .await;
                    if !keep {
                        return;
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn apply_cmd(
        &self,
        cmd: CloudCommand,
        manifest: &Manifest,
        in_flight: &mut JoinSet<UploadOutcome>,
        missing_ids: &mut Vec<i64>,
        auth_blocked: &mut bool,
        quota_blocked: &mut bool,
        bypass_schedule: &mut bool,
        client: &mut Option<Arc<dyn CloudProvider>>,
    ) -> bool {
        let provider_key = self.provider_id.as_str();
        match cmd {
            CloudCommand::Wake => {
                missing_ids.clear();
                *quota_blocked = false;
            }
            CloudCommand::ConfigChanged => {
                if !in_flight.is_empty() {
                    self.progress.cancel();
                    self.drain_in_flight(in_flight, manifest).await;
                }
                missing_ids.clear();
                *auth_blocked = false;
                *quota_blocked = false;
                *bypass_schedule = false;
                self.progress.set_schedule_paused(false);
                self.progress.clear_cancel();
                *client = None;
            }
            CloudCommand::RetryFailed => {
                let _ = manifest.retry_failed_cloud_uploads(provider_key);
                missing_ids.clear();
                *auth_blocked = false;
                *quota_blocked = false;
                self.progress.clear_cancel();
            }
            CloudCommand::UploadNow => {
                *bypass_schedule = true;
                self.progress.set_schedule_paused(false);
                self.progress.resume();
                missing_ids.clear();
                *quota_blocked = false;
                self.progress.clear_cancel();
            }
            CloudCommand::ScanLocalTarget => {
                let cfg = self.read_cfg();
                if let Some(root) = cfg.resolved_target_path().filter(|p| p.exists()) {
                    let filter = cfg.provider_filter(self.provider_id);
                    let added = scan_existing_into_queue(manifest, provider_key, &root, filter);
                    tracing::info!(
                        provider = %self.provider_id,
                        added,
                        root = %root.display(),
                        "scanned local backup dir for cloud upload"
                    );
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
                missing_ids.clear();
                *auth_blocked = false;
                *quota_blocked = false;
                *bypass_schedule = false;
                self.progress.set_schedule_paused(false);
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
            Ok(uploaded) => {
                let _ = manifest.mark_cloud_done(outcome.row.id, &uploaded.id, uploaded.checksum.as_deref());
                // 若返回了云端根目录 ID（如 Google Drive / 阿里云盘），回写到内存配置以加速后续上传
                if let Some(root_id) = uploaded.root_folder_id {
                    if let Ok(mut g) = self.cfg.write() {
                        match self.provider_id {
                            CloudProviderId::GoogleDrive => {
                                if g.gdrive.root_folder_id.as_deref() != Some(root_id.as_str()) {
                                    g.gdrive.root_folder_id = Some(root_id);
                                }
                            }
                            CloudProviderId::AliyunDrive => {
                                if g.cloud.aliyun_drive.root_folder_id.as_deref() != Some(root_id.as_str()) {
                                    g.cloud.aliyun_drive.root_folder_id = Some(root_id);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                tracing::info!(
                    provider = %self.provider_id,
                    file = %outcome.row.remote_path,
                    id = %uploaded.id,
                    dedup = uploaded.deduplicated,
                    "cloud upload complete"
                );
            }
            Err(CloudError::Paused | CloudError::Cancelled) => {
                let _ = manifest.mark_cloud_pending(outcome.row.id);
            }
            Err(CloudError::LocalMissing) => {
                let _ = manifest.mark_cloud_pending(outcome.row.id);
                if !missing_ids.contains(&outcome.row.id) {
                    missing_ids.push(outcome.row.id);
                }
            }
            Err(CloudError::AuthRequired(msg)) => {
                let _ = manifest.mark_cloud_pending(outcome.row.id);
                *auth_blocked = true;
                if !in_flight.is_empty() {
                    self.progress.cancel();
                    self.drain_in_flight(in_flight, manifest).await;
                    self.progress.clear_cancel();
                }
                self.progress.set_state(CloudState::AuthRequired, Some(msg));
            }
            Err(CloudError::QuotaExceeded) => {
                let msg = CloudError::QuotaExceeded.to_string();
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
                tracing::warn!(
                    provider = %self.provider_id,
                    file = %outcome.row.remote_path,
                    error = %msg,
                    "cloud upload failed"
                );
                let _ = manifest.mark_cloud_failed(outcome.row.id, &msg);
            }
        }
    }

    async fn drain_in_flight(&self, in_flight: &mut JoinSet<UploadOutcome>, manifest: &Manifest) {
        while let Some(joined) = in_flight.join_next().await {
            if let Ok(outcome) = joined {
                self.progress.finish_file_id(outcome.row.id);
                match outcome.result {
                    Ok(uploaded) => {
                        let _ = manifest.mark_cloud_done(outcome.row.id, &uploaded.id, uploaded.checksum.as_deref());
                    }
                    Err(CloudError::Paused | CloudError::Cancelled | CloudError::LocalMissing | CloudError::AuthRequired(_)) => {
                        let _ = manifest.mark_cloud_pending(outcome.row.id);
                    }
                    Err(e) => {
                        let _ = manifest.mark_cloud_failed(outcome.row.id, &e.to_string());
                    }
                }
            }
        }
    }
}

pub fn scan_existing_into_queue(
    manifest: &Manifest,
    provider: &str,
    target_root: &Path,
    filter: CloudUploadFilter,
) -> usize {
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
        if matches!(manifest.enqueue_cloud_upload(provider, path, &remote, meta.len()), Ok(true)) {
            added += 1;
        }
    }
    added
}
