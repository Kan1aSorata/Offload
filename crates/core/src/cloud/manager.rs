//! 多云盘管理器：统一管理 7 个云端存储目标的独立上传线程、Token 存储与聚合进度通知。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, RwLock};

use anyhow::Result;
use crossbeam_channel::{unbounded, Sender};

use crate::config::Config;
use crate::progress::Progress;

use super::auth::{DefaultTokenStore, TokenStore};
use super::types::{
    CloudCommand, CloudProgress, CloudProviderId, CloudSnapshot, MultiCloudSnapshot,
};
use super::worker::GenericCloudWorker;

/// 聚合多云盘变更版本号的同步原语（供 Tauri 进度推送线程零唤醒阻塞等待）
pub struct MultiCloudNotifier {
    state: Mutex<(u64, bool)>,
    changed: Condvar,
}

impl Default for MultiCloudNotifier {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiCloudNotifier {
    pub fn new() -> Self {
        Self {
            state: Mutex::new((0, false)),
            changed: Condvar::new(),
        }
    }

    pub fn bump(&self) {
        {
            let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
            g.0 = g.0.wrapping_add(1);
        }
        self.changed.notify_all();
    }

    pub fn stop(&self) {
        {
            let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
            g.1 = true;
            g.0 = g.0.wrapping_add(1);
        }
        self.changed.notify_all();
    }

    pub fn version(&self) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).0
    }

    pub fn is_stopped(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).1
    }

    pub fn wait_change(&self, last_version: u64) -> Option<u64> {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while g.0 == last_version && !g.1 {
            g = self.changed.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        if g.1 {
            None
        } else {
            Some(g.0)
        }
    }
}

struct ProviderHandle {
    progress: Arc<CloudProgress>,
    cmd: Sender<CloudCommand>,
    token_store: Arc<dyn TokenStore>,
}

pub struct CloudManager {
    handles: HashMap<CloudProviderId, ProviderHandle>,
    notifier: Arc<MultiCloudNotifier>,
}

impl CloudManager {
    /// 为全部支持的云端目标启动独立后台上传线程（未启用时线程完全零唤醒阻塞）。
    pub fn start(
        config: Arc<RwLock<Config>>,
        local_progress: Arc<Progress>,
        manifest_path: PathBuf,
    ) -> Result<Self> {
        let notifier = Arc::new(MultiCloudNotifier::new());
        let mut handles = HashMap::new();

        for &id in CloudProviderId::ALL {
            let n = notifier.clone();
            let progress = Arc::new(CloudProgress::new(id).with_notifier(move || n.bump()));
            let token_store: Arc<dyn TokenStore> = Arc::new(DefaultTokenStore::for_provider(id));
            let (tx, rx) = unbounded::<CloudCommand>();
            let worker = GenericCloudWorker::new(
                id,
                config.clone(),
                progress.clone(),
                local_progress.clone(),
                manifest_path.clone(),
                token_store.clone(),
            );
            std::thread::Builder::new()
                .name(format!("cloud-{}", id.as_str()))
                .spawn(move || worker.run(rx))?;
            handles.insert(
                id,
                ProviderHandle {
                    progress,
                    cmd: tx,
                    token_store,
                },
            );
        }

        Ok(Self { handles, notifier })
    }

    pub fn notifier(&self) -> Arc<MultiCloudNotifier> {
        self.notifier.clone()
    }

    pub fn progress_of(&self, id: CloudProviderId) -> Arc<CloudProgress> {
        self.handles[&id].progress.clone()
    }

    pub fn token_store_of(&self, id: CloudProviderId) -> Arc<dyn TokenStore> {
        self.handles[&id].token_store.clone()
    }

    pub fn sender_of(&self, id: CloudProviderId) -> Sender<CloudCommand> {
        self.handles[&id].cmd.clone()
    }

    pub fn snapshot_of(&self, id: CloudProviderId) -> CloudSnapshot {
        self.handles[&id].progress.snapshot()
    }

    pub fn snapshot_all(&self) -> MultiCloudSnapshot {
        let providers = CloudProviderId::ALL
            .iter()
            .map(|id| self.handles[id].progress.snapshot())
            .collect();
        MultiCloudSnapshot::from_providers(providers)
    }

    pub fn snapshot_all_versioned(&self) -> (u64, MultiCloudSnapshot) {
        let ver = self.notifier.version();
        (ver, self.snapshot_all())
    }

    pub fn wake(&self, id: CloudProviderId) {
        let _ = self.handles[&id].cmd.send(CloudCommand::Wake);
    }

    pub fn wake_all(&self) {
        for h in self.handles.values() {
            let _ = h.cmd.send(CloudCommand::Wake);
        }
    }

    pub fn notify_config_changed(&self, id: CloudProviderId) {
        let _ = self.handles[&id].cmd.send(CloudCommand::ConfigChanged);
    }

    pub fn notify_all_config_changed(&self) {
        for h in self.handles.values() {
            let _ = h.cmd.send(CloudCommand::ConfigChanged);
        }
    }

    pub fn pause(&self, id: CloudProviderId) {
        self.handles[&id].progress.pause();
    }

    pub fn pause_all(&self) {
        for h in self.handles.values() {
            h.progress.pause();
        }
    }

    pub fn resume(&self, id: CloudProviderId) {
        self.handles[&id].progress.resume();
        let _ = self.handles[&id].cmd.send(CloudCommand::Wake);
    }

    pub fn resume_all(&self) {
        for h in self.handles.values() {
            h.progress.resume();
            let _ = h.cmd.send(CloudCommand::Wake);
        }
    }

    pub fn retry(&self, id: CloudProviderId) {
        self.handles[&id].progress.resume();
        let _ = self.handles[&id].cmd.send(CloudCommand::RetryFailed);
    }

    pub fn retry_all(&self) {
        for h in self.handles.values() {
            h.progress.resume();
            let _ = h.cmd.send(CloudCommand::RetryFailed);
        }
    }

    pub fn scan_local(&self, id: CloudProviderId) {
        self.handles[&id].progress.resume();
        let _ = self.handles[&id].cmd.send(CloudCommand::ScanLocalTarget);
    }

    pub fn upload_now(&self, id: CloudProviderId) {
        let h = &self.handles[&id];
        h.progress.resume();
        let _ = h.cmd.send(CloudCommand::UploadNow);
    }

    pub fn upload_now_all(&self) {
        for h in self.handles.values() {
            h.progress.resume();
            let _ = h.cmd.send(CloudCommand::UploadNow);
        }
    }

    pub fn disconnect(&self, id: CloudProviderId) {
        let h = &self.handles[&id];
        h.progress.cancel();
        let _ = h.token_store.clear();
        let _ = h.cmd.send(CloudCommand::Disconnect);
    }

    pub fn shutdown(&self) {
        self.notifier.stop();
        for h in self.handles.values() {
            h.progress.stop();
            let _ = h.cmd.send(CloudCommand::Shutdown);
        }
    }
}
