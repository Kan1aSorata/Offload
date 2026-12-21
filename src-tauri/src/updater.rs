//! 应用内自动更新：基于 tauri-plugin-updater 检查、校验签名、下载并安全重启。
//! 状态以 Rust 侧为唯一可信源，前端通过命令和 `update-state` 事件同步展示。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use offload_core::Locale;
use serde::Serialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Error as UpdaterError, Update, UpdaterExt};

use crate::{emit_visible, tray, AppState};

/// 启动后延迟多久执行首次后台静默检查（避免拖慢冷启动）
const INITIAL_CHECK_DELAY: Duration = Duration::from_secs(12);
/// 后台自动检查周期（24 小时）
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// 检查元数据的网络超时
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
/// 下载进度事件节流间隔
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Installing,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateSnapshot {
    pub phase: UpdatePhase,
    pub current_version: String,
    pub available_version: Option<String>,
    pub notes: Option<String>,
    pub pub_date: Option<i64>,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub error: Option<String>,
    pub last_checked_at: Option<i64>,
}

impl UpdateSnapshot {
    fn new(current_version: String) -> Self {
        Self {
            phase: UpdatePhase::Idle,
            current_version,
            available_version: None,
            notes: None,
            pub_date: None,
            downloaded_bytes: 0,
            total_bytes: None,
            error: None,
            last_checked_at: None,
        }
    }
}

pub struct UpdateManager {
    state: Mutex<UpdateSnapshot>,
    pending: tokio::sync::Mutex<Option<Update>>,
    op_lock: tokio::sync::Mutex<()>,
}

impl UpdateManager {
    pub fn new(current_version: String) -> Self {
        Self {
            state: Mutex::new(UpdateSnapshot::new(current_version)),
            pending: tokio::sync::Mutex::new(None),
            op_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn snapshot(&self) -> UpdateSnapshot {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn available_version(&self) -> Option<String> {
        let g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match g.phase {
            UpdatePhase::Available | UpdatePhase::Downloading | UpdatePhase::Installing => {
                g.available_version.clone()
            }
            _ => None,
        }
    }

    fn update_state(&self, app: &AppHandle, f: impl FnOnce(&mut UpdateSnapshot)) -> UpdateSnapshot {
        let snap = {
            let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut g);
            g.clone()
        };
        emit_visible(app, "update-state", &snap);
        snap
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn backup_active_message(locale: Locale) -> String {
    match locale {
        Locale::Zh => "正在备份相机卡，请等待备份完成后再更新".into(),
        Locale::Ja => "バックアップ実行中です。完了してから更新してください".into(),
        Locale::En => "A card backup is in progress — please wait until it finishes before updating".into(),
    }
}

fn friendly_error(err: &UpdaterError, locale: Locale) -> String {
    match err {
        UpdaterError::ReleaseNotFound | UpdaterError::EmptyEndpoints => match locale {
            Locale::Zh => "暂时无法获取更新信息，请稍后再试".into(),
            Locale::Ja => "アップデート情報を取得できませんでした。しばらくしてからもう一度お試しください".into(),
            Locale::En => "Could not fetch update information. Please try again later.".into(),
        },
        UpdaterError::SignatureUtf8(_)
        | UpdaterError::Base64(_)
        | UpdaterError::Minisign(_)
        | UpdaterError::SignedVersionMismatch { .. }
        | UpdaterError::MissingSignedVersion => match locale {
            Locale::Zh => "更新包签名校验失败，已中止安装".into(),
            Locale::Ja => "アップデートパッケージの署名検証に失敗したため、インストールを中止しました".into(),
            Locale::En => "Update signature verification failed — installation aborted.".into(),
        },
        UpdaterError::TempDirNotOnSameMountPoint => match locale {
            Locale::Zh => "请先将 Offload 移至「应用程序」文件夹后再执行自动更新".into(),
            Locale::Ja => "自動アップデートを行う前に、Offload を「アプリケーション」フォルダへ移動してください".into(),
            Locale::En => "Move Offload to the Applications folder before running in-app updates.".into(),
        },
        UpdaterError::Reqwest(_) | UpdaterError::Network(_) => match locale {
            Locale::Zh => format!("无法连接更新服务器：{err}"),
            Locale::Ja => format!("アップデートサーバーに接続できません：{err}"),
            Locale::En => format!("Could not reach update server: {err}"),
        },
        _ => err.to_string(),
    }
}

fn build_updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, UpdaterError> {
    #[allow(unused_mut)]
    let mut builder = app.updater_builder().timeout(CHECK_TIMEOUT);
    #[cfg(windows)]
    {
        let handle = app.clone();
        builder = builder.on_before_exit(move || {
            if let Some(state) = handle.try_state::<AppState>() {
                state.service.shutdown();
            }
        });
    }
    builder.build()
}

/// 启动后台自动检查任务：冷启动后短暂延迟执行一次，之后每 24 小时检查一次。
pub fn spawn_background_checker(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(INITIAL_CHECK_DELAY).await;
        loop {
            let enabled = app
                .try_state::<AppState>()
                .map(|s| s.service.config().auto_check_updates)
                .unwrap_or(false);
            if enabled {
                let _ = check_for_updates(&app, true).await;
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    });
}

/// 检查是否有可用更新。`silent = true` 用于后台自动检查，失败时不污染界面状态。
pub async fn check_for_updates(app: &AppHandle, silent: bool) -> UpdateSnapshot {
    let mgr = app.state::<UpdateManager>();
    let _guard = mgr.op_lock.lock().await;

    let current = mgr.snapshot();
    if matches!(current.phase, UpdatePhase::Downloading | UpdatePhase::Installing) {
        return current;
    }

    if !silent {
        mgr.update_state(app, |s| {
            s.phase = UpdatePhase::Checking;
            s.error = None;
        });
    }

    let updater = match build_updater(app) {
        Ok(u) => u,
        Err(e) => {
            tracing::warn!(error = %e, silent, "failed to initialize updater");
            if silent {
                return mgr.snapshot();
            }
            let locale = app.state::<AppState>().service.config().locale();
            return mgr.update_state(app, |s| {
                s.phase = UpdatePhase::Error;
                s.error = Some(friendly_error(&e, locale));
                s.last_checked_at = Some(now_unix());
            });
        }
    };

    let checked_at = now_unix();
    match updater.check().await {
        Ok(Some(update)) => {
            let version = update.version.clone();
            let notes = update
                .body
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let pub_date = update.date.map(|d| d.unix_timestamp());
            *mgr.pending.lock().await = Some(update);
            tracing::info!(version = %version, silent, "update available");
            let snap = mgr.update_state(app, |s| {
                s.phase = UpdatePhase::Available;
                s.available_version = Some(version.clone());
                s.notes = notes;
                s.pub_date = pub_date;
                s.downloaded_bytes = 0;
                s.total_bytes = None;
                s.error = None;
                s.last_checked_at = Some(checked_at);
            });
            tray::update_update_item(app, Some(&version));
            snap
        }
        Ok(None) => {
            *mgr.pending.lock().await = None;
            tracing::debug!(silent, "already up to date");
            tray::update_update_item(app, None);
            mgr.update_state(app, |s| {
                s.phase = if silent { UpdatePhase::Idle } else { UpdatePhase::UpToDate };
                s.available_version = None;
                s.notes = None;
                s.pub_date = None;
                s.downloaded_bytes = 0;
                s.total_bytes = None;
                s.error = None;
                s.last_checked_at = Some(checked_at);
            })
        }
        Err(e) => {
            if silent {
                tracing::debug!(error = %e, "background update check failed");
                return mgr.snapshot();
            }
            tracing::warn!(error = %e, "update check failed");
            let locale = app.state::<AppState>().service.config().locale();
            mgr.update_state(app, |s| {
                s.phase = UpdatePhase::Error;
                s.error = Some(friendly_error(&e, locale));
                s.last_checked_at = Some(checked_at);
            })
        }
    }
}

/// 下载、校验签名、安装更新并重启应用。
/// 相机卡正在备份/校验/弹出时拒绝安装，避免中断数据传输。
pub async fn install_update(app: &AppHandle) -> Result<(), String> {
    let mgr = app.state::<UpdateManager>();
    let _guard = mgr.op_lock.lock().await;

    let locale = app.state::<AppState>().service.config().locale();
    if app.state::<AppState>().service.snapshot().state.is_active() {
        return Err(backup_active_message(locale));
    }

    let update = match mgr.pending.lock().await.take() {
        Some(u) => u,
        None => {
            let updater = build_updater(app).map_err(|e| friendly_error(&e, locale))?;
            match updater.check().await.map_err(|e| friendly_error(&e, locale))? {
                Some(u) => u,
                None => {
                    tray::update_update_item(app, None);
                    mgr.update_state(app, |s| {
                        s.phase = UpdatePhase::UpToDate;
                        s.available_version = None;
                        s.notes = None;
                        s.pub_date = None;
                        s.error = None;
                        s.last_checked_at = Some(now_unix());
                    });
                    return Ok(());
                }
            }
        }
    };

    let version = update.version.clone();
    let notes = update
        .body
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let pub_date = update.date.map(|d| d.unix_timestamp());

    mgr.update_state(app, |s| {
        s.phase = UpdatePhase::Downloading;
        s.available_version = Some(version.clone());
        s.notes = notes.clone();
        s.pub_date = pub_date;
        s.downloaded_bytes = 0;
        s.total_bytes = None;
        s.error = None;
    });

    let downloaded = Arc::new(Mutex::new((0u64, None::<Instant>)));
    let app_for_chunk = app.clone();
    let dl_for_chunk = downloaded.clone();
    let app_for_done = app.clone();
    let dl_for_done = downloaded.clone();

    let bytes = match update
        .download(
            move |chunk_len, content_len| {
                let mut g = dl_for_chunk.lock().unwrap_or_else(|e| e.into_inner());
                g.0 = g.0.saturating_add(chunk_len as u64);
                let should_emit = g
                    .1
                    .map(|prev| prev.elapsed() >= PROGRESS_EMIT_INTERVAL)
                    .unwrap_or(true);
                if should_emit {
                    g.1 = Some(Instant::now());
                    let bytes_done = g.0;
                    drop(g);
                    app_for_chunk.state::<UpdateManager>().update_state(&app_for_chunk, |s| {
                        s.downloaded_bytes = bytes_done;
                        s.total_bytes = content_len;
                    });
                }
            },
            move || {
                let bytes_done = dl_for_done.lock().unwrap_or_else(|e| e.into_inner()).0;
                app_for_done.state::<UpdateManager>().update_state(&app_for_done, |s| {
                    s.downloaded_bytes = bytes_done;
                    if let Some(total) = s.total_bytes {
                        s.downloaded_bytes = s.downloaded_bytes.max(total);
                    }
                });
            },
        )
        .await
    {
        Ok(b) => b,
        Err(e) => {
            let msg = friendly_error(&e, locale);
            tracing::warn!(error = %e, "update download or verification failed");
            *mgr.pending.lock().await = Some(update);
            mgr.update_state(app, |s| {
                s.phase = UpdatePhase::Error;
                s.error = Some(msg.clone());
            });
            return Err(msg);
        }
    };

    // 下载期间若插入了相机卡并开始备份，中止安装重启，等待备份完成后由用户再次触发
    if app.state::<AppState>().service.snapshot().state.is_active() {
        let msg = backup_active_message(locale);
        *mgr.pending.lock().await = Some(update);
        mgr.update_state(app, |s| {
            s.phase = UpdatePhase::Available;
            s.downloaded_bytes = 0;
            s.total_bytes = None;
            s.error = Some(msg.clone());
        });
        return Err(msg);
    }

    mgr.update_state(app, |s| {
        s.phase = UpdatePhase::Installing;
        s.error = None;
    });

    let update_for_install = update.clone();
    let install_res = tauri::async_runtime::spawn_blocking(move || update_for_install.install(bytes))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| friendly_error(&e, locale)));

    if let Err(msg) = install_res {
        tracing::warn!(error = %msg, "update install failed");
        *mgr.pending.lock().await = Some(update);
        mgr.update_state(app, |s| {
            s.phase = UpdatePhase::Error;
            s.error = Some(msg.clone());
        });
        return Err(msg);
    }

    // Windows 的 install() 已通过 on_before_exit 停服、启动 NSIS 并退出；macOS 需主动停服并重启
    tracing::info!(version = %version, "update installed, restarting application");
    if let Some(state) = app.try_state::<AppState>() {
        state.service.shutdown();
    }
    app.restart();
}
