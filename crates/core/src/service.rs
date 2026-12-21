//! 把 watcher → detector → runner 与多云盘后台上传管理器串起来。UI 层只持有 [`Service`]。

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use anyhow::Result;
use crossbeam_channel::{unbounded, Sender};

use crate::cloud::{
    CloudManager, CloudProgress, CloudProviderId, CloudSnapshot, MultiCloudNotifier,
    MultiCloudSnapshot, TokenStore,
};
use crate::config::Config;
use crate::job::{Command, Notice, Runner};
use crate::manifest::{JobRow, Manifest};
use crate::platform::{PlatformEjector, PlatformWatcher, VolumeWatcher};
use crate::progress::{Progress, Snapshot};

pub struct Service {
    pub progress: Arc<Progress>,
    pub cloud_progress: Arc<CloudProgress>,
    pub cloud_manager: Arc<CloudManager>,
    config: Arc<RwLock<Config>>,
    cmd: Sender<Command>,
    manifest_path: PathBuf,
}

impl Service {
    /// 启动监听线程、识别线程、任务线程和多云盘后台上传管理器。通知通过 `notify` 发出。
    pub fn start(config: Config, manifest_path: PathBuf, notify: Sender<Notice>) -> Result<Self> {
        let config = Arc::new(RwLock::new(config));
        let progress = Arc::new(Progress::new());
        let cloud_manager = Arc::new(CloudManager::start(
            config.clone(),
            progress.clone(),
            manifest_path.clone(),
        )?);
        let cloud_progress = cloud_manager.progress_of(CloudProviderId::GoogleDrive);

        let manifest = Manifest::open(&manifest_path)?;
        let (cmd_tx, cmd_rx) = unbounded();

        let runner = Runner::new(
            config.clone(),
            progress.clone(),
            manifest,
            Box::new(PlatformEjector),
            notify,
        )
        .with_cloud_manager(cloud_manager.clone());
        std::thread::Builder::new()
            .name("job-runner".into())
            .spawn(move || runner.run(cmd_rx))?;

        let (vol_tx, vol_rx) = unbounded();
        {
            let config = config.clone();
            let cmd_tx = cmd_tx.clone();
            let progress = progress.clone();
            std::thread::Builder::new()
                .name("card-detector".into())
                .spawn(move || crate::detector::run(vol_rx, config, cmd_tx, progress))?;
        }
        PlatformWatcher.spawn(vol_tx)?;

        Ok(Self {
            progress,
            cloud_progress,
            cloud_manager,
            config,
            cmd: cmd_tx,
            manifest_path,
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        self.progress.snapshot()
    }

    pub fn cloud_snapshot(&self) -> CloudSnapshot {
        self.cloud_manager.snapshot_of(CloudProviderId::GoogleDrive)
    }

    pub fn cloud_snapshot_of(&self, id: CloudProviderId) -> CloudSnapshot {
        self.cloud_manager.snapshot_of(id)
    }

    pub fn multi_cloud_snapshot(&self) -> MultiCloudSnapshot {
        self.cloud_manager.snapshot_all()
    }

    pub fn multi_cloud_notifier(&self) -> Arc<MultiCloudNotifier> {
        self.cloud_manager.notifier()
    }

    pub fn config(&self) -> Config {
        self.config.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// 更新配置；目标变化时尝试恢复挂起的任务，云盘配置变化时通知对应后台上传线程
    pub fn set_config(&self, mut cfg: Config) {
        let (target_changed, schedule_changed, changed_providers) = {
            let mut g = self.config.write().unwrap_or_else(|e| e.into_inner());
            if g.gdrive.root_folder_segments() != cfg.gdrive.root_folder_segments()
                || g.gdrive.account_email != cfg.gdrive.account_email
            {
                cfg.gdrive.root_folder_id = None;
            }
            if g.cloud.aliyun_drive.effective_root_folder() != cfg.cloud.aliyun_drive.effective_root_folder()
                || g.cloud.aliyun_drive.drive_space != cfg.cloud.aliyun_drive.drive_space
                || g.cloud.aliyun_drive.account_name != cfg.cloud.aliyun_drive.account_name
            {
                cfg.cloud.aliyun_drive.root_folder_id = None;
            }
            if g.cloud.aliyun_drive.drive_space != cfg.cloud.aliyun_drive.drive_space {
                cfg.cloud.aliyun_drive.drive_id = None;
            }

            let target_changed =
                g.target_path != cfg.target_path || g.target_volume_uuid != cfg.target_volume_uuid;
            let schedule_changed = g.cloud.schedule != cfg.cloud.schedule;

            let mut changed = Vec::new();
            if g.gdrive != cfg.gdrive {
                changed.push(CloudProviderId::GoogleDrive);
            }
            if g.cloud.webdav != cfg.cloud.webdav {
                changed.push(CloudProviderId::Webdav);
            }
            if g.cloud.s3 != cfg.cloud.s3 {
                changed.push(CloudProviderId::S3);
            }
            if g.cloud.onedrive != cfg.cloud.onedrive {
                changed.push(CloudProviderId::OneDrive);
            }
            if g.cloud.baidu_pan != cfg.cloud.baidu_pan {
                changed.push(CloudProviderId::BaiduPan);
            }
            if g.cloud.aliyun_drive != cfg.cloud.aliyun_drive {
                changed.push(CloudProviderId::AliyunDrive);
            }
            if g.cloud.dropbox != cfg.cloud.dropbox {
                changed.push(CloudProviderId::Dropbox);
            }

            *g = cfg;
            (target_changed, schedule_changed, changed)
        };
        if target_changed {
            let _ = self.cmd.send(Command::TargetMounted);
        }
        if schedule_changed {
            self.cloud_manager.notify_all_config_changed();
        } else {
            for id in changed_providers {
                self.cloud_manager.notify_config_changed(id);
            }
        }
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.cmd.send(cmd);
    }

    pub fn pause(&self) {
        self.progress.pause();
    }

    pub fn resume(&self) {
        self.progress.resume();
    }

    // —— 兼容旧单云盘方法（默认操作 Google Drive）与新多云盘方法 ——

    pub fn cloud_pause(&self) {
        self.cloud_manager.pause(CloudProviderId::GoogleDrive);
    }

    pub fn cloud_pause_provider(&self, id: CloudProviderId) {
        self.cloud_manager.pause(id);
    }

    pub fn cloud_resume(&self) {
        self.cloud_manager.resume(CloudProviderId::GoogleDrive);
    }

    pub fn cloud_resume_provider(&self, id: CloudProviderId) {
        self.cloud_manager.resume(id);
    }

    pub fn cloud_retry(&self) {
        self.cloud_manager.retry(CloudProviderId::GoogleDrive);
    }

    pub fn cloud_retry_provider(&self, id: CloudProviderId) {
        self.cloud_manager.retry(id);
    }

    pub fn cloud_scan_local(&self) {
        self.cloud_manager.scan_local(CloudProviderId::GoogleDrive);
    }

    pub fn cloud_scan_local_provider(&self, id: CloudProviderId) {
        self.cloud_manager.scan_local(id);
    }

    pub fn cloud_upload_now_provider(&self, id: CloudProviderId) {
        self.cloud_manager.upload_now(id);
    }

    pub fn cloud_upload_now_all(&self) {
        self.cloud_manager.upload_now_all();
    }

    pub fn cloud_notify_changed(&self) {
        self.cloud_manager.notify_config_changed(CloudProviderId::GoogleDrive);
    }

    pub fn cloud_notify_provider_changed(&self, id: CloudProviderId) {
        self.cloud_manager.notify_config_changed(id);
    }

    pub fn cloud_disconnect(&self) {
        self.cloud_manager.disconnect(CloudProviderId::GoogleDrive);
    }

    pub fn cloud_disconnect_provider(&self, id: CloudProviderId) {
        self.cloud_manager.disconnect(id);
    }

    pub fn token_store(&self) -> Arc<dyn TokenStore> {
        self.cloud_manager.token_store_of(CloudProviderId::GoogleDrive)
    }

    pub fn token_store_of(&self, id: CloudProviderId) -> Arc<dyn TokenStore> {
        self.cloud_manager.token_store_of(id)
    }

    /// 退出前调用：中止当前拷贝与全部云上传，只留下会被下次清理的 .offload-part
    pub fn shutdown(&self) {
        self.progress.cancel();
        self.progress.stop();
        self.cloud_manager.shutdown();
        let _ = self.cmd.send(Command::Shutdown);
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.manifest_path.clone()
    }

    pub fn recent_jobs(&self, limit: u32) -> Vec<JobRow> {
        Manifest::open_readonly(&self.manifest_path)
            .and_then(|m| m.recent_jobs(limit))
            .unwrap_or_default()
    }
}
