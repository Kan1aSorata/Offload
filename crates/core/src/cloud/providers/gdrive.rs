//! Google Drive 云端 Provider 适配器（复用既有 `crate::gdrive::DriveClient`，严格仅申请 `drive.file`）。

use std::sync::Arc;

use crate::cloud::auth::{OAuthCredentials, TokenStore};
use crate::cloud::error::{CloudError, ControlSignal};
use crate::cloud::types::{CloudAbout, CloudProviderId, UploadedFile};
use crate::cloud::{split_remote_path, BoxFuture, CloudProvider, ControlCb, ProgressCb, UploadRequest};
use crate::config::GoogleDriveConfig;
use crate::gdrive::client::{
    ControlSignal as GControlSignal, DriveClient, DriveEndpoints, DriveError,
};

pub struct GoogleDriveProvider {
    client: DriveClient,
    root_folder_name: String,
    root_folder_id_hint: Option<String>,
}

impl GoogleDriveProvider {
    pub fn from_config(
        http: reqwest::Client,
        cfg: &GoogleDriveConfig,
        token_store: Arc<dyn TokenStore>,
        endpoints: DriveEndpoints,
    ) -> Self {
        let creds = cfg.effective_client_id().map(|id| OAuthCredentials {
            client_id: id.to_string(),
            client_secret: cfg.effective_client_secret().map(str::to_string),
        });
        Self {
            client: DriveClient::new(http, endpoints, creds, token_store),
            root_folder_name: cfg.effective_root_folder_name().to_string(),
            root_folder_id_hint: cfg.root_folder_id.clone(),
        }
    }
}

fn map_err(e: DriveError) -> CloudError {
    match e {
        DriveError::AuthRequired(m) => CloudError::AuthRequired(m),
        DriveError::QuotaExceeded => CloudError::QuotaExceeded,
        DriveError::LocalMissing => CloudError::LocalMissing,
        DriveError::Paused => CloudError::Paused,
        DriveError::Cancelled => CloudError::Cancelled,
        DriveError::Transient(m) => CloudError::Transient(m),
        DriveError::Other(m) => CloudError::Other(m),
    }
}

fn map_ctrl(c: ControlSignal) -> GControlSignal {
    match c {
        ControlSignal::Continue => GControlSignal::Continue,
        ControlSignal::Pause => GControlSignal::Pause,
        ControlSignal::Cancel => GControlSignal::Cancel,
    }
}

impl CloudProvider for GoogleDriveProvider {
    fn id(&self) -> CloudProviderId {
        CloudProviderId::GoogleDrive
    }

    fn about(&self) -> BoxFuture<'_, Result<CloudAbout, CloudError>> {
        Box::pin(async move {
            let a = self.client.about().await.map_err(map_err)?;
            Ok(CloudAbout {
                email: a.email,
                display_name: a.display_name,
                quota_limit: a.quota_limit,
                quota_usage: a.quota_usage,
                extra: None,
            })
        })
    }

    fn upload<'a>(
        &'a self,
        req: UploadRequest<'a>,
        on_progress: ProgressCb<'a>,
        control: ControlCb<'a>,
    ) -> BoxFuture<'a, Result<UploadedFile, CloudError>> {
        Box::pin(async move {
            let fallback_name = req
                .local_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| req.remote_path.to_string());
            let (sub_dirs, remote_name) = split_remote_path(req.remote_path, &fallback_name);
            let (root_id, parent_id) = self
                .client
                .ensure_folder_path(&self.root_folder_name, self.root_folder_id_hint.as_deref(), &sub_dirs)
                .await
                .map_err(map_err)?;
            let uploaded = self
                .client
                .upload_file_resumable(
                    &parent_id,
                    &remote_name,
                    req.local_path,
                    |done| on_progress(done),
                    || map_ctrl(control()),
                )
                .await
                .map_err(map_err)?;
            Ok(UploadedFile {
                id: uploaded.id,
                checksum: uploaded.md5_checksum,
                size: uploaded.size,
                deduplicated: uploaded.deduplicated,
                root_folder_id: Some(root_id),
            })
        })
    }

    fn clear_caches(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.client.clear_caches().await;
        })
    }
}
