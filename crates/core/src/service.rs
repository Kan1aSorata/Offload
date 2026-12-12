//! 把 watcher → detector → runner 与后台 Google Drive 上传器串起来。UI 层只持有 [`Service`]。

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use anyhow::Result;
use crossbeam_channel::{unbounded, Sender};

use crate::config::Config;
use crate::gdrive::{
    default_token_path, CloudCommand, CloudProgress, CloudSnapshot, CloudWorker, DefaultTokenStore, DriveEndpoints,
    TokenStore,
};
use crate::job::{Command, Notice, Runner};
use crate::manifest::{JobRow, Manifest};
use crate::platform::{PlatformEjector, PlatformWatcher, VolumeWatcher};
use crate::progress::{Progress, Snapshot};

pub struct Service {
    pub progress: Arc<Progress>,
    pub cloud_progress: Arc<CloudProgress>,
    config: Arc<RwLock<Config>>,
    cmd: Sender<Command>,
    cloud_cmd: Sender<CloudCommand>,
    token_store: Arc<dyn TokenStore>,
    manifest_path: PathBuf,
}

impl Service {
    /// 启动监听线程、识别线程、任务线程和后台云备份线程。通知通过 `notify` 发出。
    pub fn start(config: Config, manifest_path: PathBuf, notify: Sender<Notice>) -> Result<Self> {
        let config = Arc::new(RwLock::new(config));
        let progress = Arc::new(Progress::new());
        let cloud_progress = Arc::new(CloudProgress::new());
        let token_store: Arc<dyn TokenStore> = Arc::new(DefaultTokenStore::new(default_token_path()));
        let manifest = Manifest::open(&manifest_path)?;
        let (cmd_tx, cmd_rx) = unbounded();
        let (cloud_tx, cloud_rx) = unbounded();

        let cloud_worker = CloudWorker::new(
            config.clone(),
            cloud_progress.clone(),
            manifest_path.clone(),
            token_store.clone(),
            DriveEndpoints::default(),
        );
        std::thread::Builder::new()
            .name("cloud-uploader".into())
            .spawn(move || cloud_worker.run(cloud_rx))?;

        let runner = Runner::new(config.clone(), progress.clone(), manifest, Box::new(PlatformEjector), notify)
            .with_cloud_wake(cloud_tx.clone());
        std::thread::Builder::new().name("job-runner".into()).spawn(move || runner.run(cmd_rx))?;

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
            config,
            cmd: cmd_tx,
            cloud_cmd: cloud_tx,
            token_store,
            manifest_path,
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        self.progress.snapshot()
    }

    pub fn cloud_snapshot(&self) -> CloudSnapshot {
        self.cloud_progress.snapshot()
    }

    pub fn config(&self) -> Config {
        self.config.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// 更新配置；目标变化时尝试恢复挂起的任务，Google Drive 配置变化时通知后台上传线程
    pub fn set_config(&self, mut cfg: Config) {
        let (target_changed, cloud_changed) = {
            let mut g = self.config.write().unwrap_or_else(|e| e.into_inner());
            if g.gdrive.effective_root_folder_name() != cfg.gdrive.effective_root_folder_name()
                || g.gdrive.account_email != cfg.gdrive.account_email
            {
                cfg.gdrive.root_folder_id = None;
            }
            let target_changed = g.target_path != cfg.target_path || g.target_volume_uuid != cfg.target_volume_uuid;
            let cloud_changed = g.gdrive != cfg.gdrive;
            *g = cfg;
            (target_changed, cloud_changed)
        };
        if target_changed {
            let _ = self.cmd.send(Command::TargetMounted);
        }
        if cloud_changed {
            let _ = self.cloud_cmd.send(CloudCommand::ConfigChanged);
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

    pub fn cloud_pause(&self) {
        self.cloud_progress.pause();
    }

    pub fn cloud_resume(&self) {
        self.cloud_progress.resume();
        let _ = self.cloud_cmd.send(CloudCommand::Wake);
    }

    pub fn cloud_retry(&self) {
        self.cloud_progress.resume();
        let _ = self.cloud_cmd.send(CloudCommand::RetryFailed);
    }

    pub fn cloud_scan_local(&self) {
        self.cloud_progress.resume();
        let _ = self.cloud_cmd.send(CloudCommand::ScanLocalTarget);
    }

    pub fn cloud_notify_changed(&self) {
        let _ = self.cloud_cmd.send(CloudCommand::ConfigChanged);
    }

    pub fn cloud_disconnect(&self) {
        self.cloud_progress.cancel();
        let _ = self.token_store.clear();
        let _ = self.cloud_cmd.send(CloudCommand::Disconnect);
    }

    pub fn token_store(&self) -> Arc<dyn TokenStore> {
        self.token_store.clone()
    }

    /// 退出前调用：中止当前拷贝与云上传，只留下会被下次清理的 .offload-part
    pub fn shutdown(&self) {
        self.progress.cancel();
        self.progress.stop();
        self.cloud_progress.stop();
        let _ = self.cmd.send(Command::Shutdown);
        let _ = self.cloud_cmd.send(CloudCommand::Shutdown);
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.manifest_path.clone()
    }

    pub fn recent_jobs(&self, limit: u32) -> Vec<JobRow> {
        Manifest::open_readonly(&self.manifest_path).and_then(|m| m.recent_jobs(limit)).unwrap_or_default()
    }
}
