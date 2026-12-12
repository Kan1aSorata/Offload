//! 前端可调用的命令。状态以 Rust 侧为准，前端只负责展示。

use std::path::{Path, PathBuf};

use offload_core::gdrive::{self, CloudSnapshot, DriveAbout};
use offload_core::manifest::{self, CloudUploadRow, JobRow};
use offload_core::platform::{self, VolumeInfo};
use offload_core::{Command, Config, FailReason, GoogleDriveConfig, Locale, Snapshot};
use serde::Serialize;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::{settings, tray, AppState, ONBOARDING, POPOVER, SETTINGS};

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[tauri::command]
pub fn get_state(state: State<AppState>) -> Snapshot {
    state.service.snapshot()
}

#[tauri::command]
pub fn get_settings(state: State<AppState>) -> Config {
    state.service.config()
}

#[tauri::command]
pub fn get_system_locale() -> Locale {
    Locale::detect()
}

fn window_title(label: &str, locale: Locale) -> &'static str {
    match (label, locale) {
        (SETTINGS, Locale::Zh) => "设置",
        (SETTINGS, Locale::Ja) => "設定",
        (SETTINGS, Locale::En) => "Settings",
        (ONBOARDING, Locale::Zh) => "欢迎使用 Offload",
        (ONBOARDING, Locale::Ja) => "Offload へようこそ",
        (ONBOARDING, Locale::En) => "Welcome to Offload",
        _ => "Offload",
    }
}

/// 保存配置并应用副作用（开机启动、语言刷新），广播给所有窗口
fn apply_config(app: &AppHandle, state: &AppState, cfg: Config) -> CmdResult<Config> {
    let locale = cfg.locale();
    cfg.validate().map_err(|e| e.message(locale))?;
    let old = state.service.config();
    if old.launch_at_login != cfg.launch_at_login {
        let al = app.autolaunch();
        let r = if cfg.launch_at_login { al.enable() } else { al.disable() };
        if let Err(e) = r {
            tracing::warn!(error = %e, "autostart failed");
        }
    }
    settings::save(app, &cfg).map_err(err)?;
    state.service.set_config(cfg.clone());
    if old.locale() != locale {
        tray::update_locale(app, locale, &state.service.snapshot());
        for label in [SETTINGS, ONBOARDING] {
            if let Some(w) = app.get_webview_window(label) {
                let _ = w.set_title(window_title(label, locale));
            }
        }
    }
    let _ = app.emit("settings-changed", &cfg);
    Ok(cfg)
}

#[tauri::command]
pub fn set_settings(app: AppHandle, state: State<AppState>, cfg: Config) -> CmdResult<Config> {
    apply_config(&app, &state, cfg)
}

#[derive(Serialize)]
pub struct TargetStatus {
    pub configured: bool,
    pub connected: bool,
    pub path: Option<PathBuf>,
    pub name: Option<String>,
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}

#[tauri::command]
pub async fn target_status(state: State<'_, AppState>) -> CmdResult<TargetStatus> {
    let cfg = state.service.config();
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = cfg.resolved_target_path();
        let info = cfg.target_volume();
        TargetStatus {
            configured: cfg.target_path.is_some(),
            connected: info.is_some(),
            name: cfg.target_name(),
            path: resolved,
            free_bytes: info.as_ref().map(|i| i.free_bytes),
            total_bytes: info.as_ref().map(|i| i.total_bytes),
        }
    })
    .await
    .map_err(err)
}

/// 可作为备份目标的外置卷（排除相机卡）
#[tauri::command]
pub async fn list_volumes() -> CmdResult<Vec<VolumeInfo>> {
    tauri::async_runtime::spawn_blocking(|| {
        platform::list_external_volumes().into_iter().filter(|v| !v.is_card).collect()
    })
    .await
    .map_err(err)
}

/// 把目标设为某个目录，并记下所在卷的 UUID 与卷内相对路径（Windows 盘符漂移时可按 UUID 恢复）
async fn with_target(mut cfg: Config, path: PathBuf) -> CmdResult<Config> {
    let p = path.clone();
    let (uuid, rel) = tauri::async_runtime::spawn_blocking(move || {
        let info = platform::volume_info_nearest(&p);
        let uuid = info.as_ref().and_then(|v| v.uuid.clone());
        let rel = info
            .as_ref()
            .and_then(|v| p.strip_prefix(&v.mount_point).ok().map(Path::to_path_buf));
        (uuid, rel)
    })
    .await
    .map_err(err)?;
    cfg.target_volume_uuid = uuid;
    cfg.target_rel_path = rel;
    cfg.target_path = Some(path);
    Ok(cfg)
}

#[tauri::command]
pub async fn pick_target_folder(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Option<Config>> {
    let cfg = state.service.config();
    let title = match cfg.locale() {
        Locale::Zh => "选择备份目标文件夹",
        Locale::Ja => "バックアップ先フォルダを選択",
        Locale::En => "Choose Backup Destination",
    };
    let mut dialog = app.dialog().file().set_title(title);
    if let Some(p) = cfg.resolved_target_path().filter(|p| p.exists()) {
        dialog = dialog.set_directory(p);
    } else {
        #[cfg(target_os = "macos")]
        {
            dialog = dialog.set_directory("/Volumes");
        }
    }
    let Some(picked) = dialog.blocking_pick_folder() else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(err)?;
    let cfg = with_target(cfg, path).await?;
    apply_config(&app, &state, cfg).map(Some)
}

/// 选择一块外置盘作为目标：备份到 `<卷>/Cards`
#[tauri::command]
pub async fn use_volume(app: AppHandle, state: State<'_, AppState>, mount: String) -> CmdResult<Config> {
    let path = Path::new(&mount).join("Cards");
    let cfg = with_target(state.service.config(), path).await?;
    apply_config(&app, &state, cfg)
}

#[tauri::command]
pub fn pause(state: State<AppState>) {
    state.service.pause();
}

#[tauri::command]
pub fn resume(state: State<AppState>) {
    state.service.resume();
}

#[tauri::command]
pub fn retry(state: State<AppState>) {
    state.service.send(Command::Retry);
}

#[tauri::command]
pub fn dismiss(state: State<AppState>) {
    state.service.send(Command::Dismiss);
}

/// 在文件管理器（访达 / 资源管理器）中显示本次备份的目录
#[tauri::command]
pub fn reveal_dest(app: AppHandle, state: State<AppState>) -> CmdResult<()> {
    let snap = state.service.snapshot();
    let cfg = state.service.config();
    let dir = snap
        .dest_dir
        .or_else(|| cfg.resolved_target_path())
        .ok_or_else(|| FailReason::NoTarget.message(cfg.locale()))?;
    tray::hide_popover(&app);
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(err)
}

pub fn open_target_dir(app: &AppHandle) {
    let state = app.state::<AppState>();
    match state.service.config().resolved_target_path() {
        Some(p) if p.exists() => {
            let _ = app.opener().open_path(p.to_string_lossy(), None::<&str>);
        }
        _ => show_window(app, SETTINGS),
    }
}

#[tauri::command]
pub fn open_backup_dir(app: AppHandle) {
    tray::hide_popover(&app);
    open_target_dir(&app);
}

/// 按需创建或唤起窗口：设置与引导窗口关闭即销毁，常驻时不占用 WebView 进程
fn open_or_create_window(app: &AppHandle, label: &str, page: Option<&str>) {
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        let _ = app.emit_to(label, "window-shown", ());
        if let Some(p) = page {
            let _ = app.emit_to(label, "settings-page", p);
        }
        return;
    }
    let locale = app.state::<AppState>().service.config().locale();
    let built = match label {
        SETTINGS => {
            let url = match page {
                Some(p) => format!("index.html#/settings?page={p}"),
                None => "index.html#/settings".into(),
            };
            WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App(url.into()))
                .title(window_title(SETTINGS, locale))
                .inner_size(680.0, 520.0)
                .min_inner_size(600.0, 440.0)
                .resizable(true)
                .center()
                .visible(true)
                .build()
        }
        ONBOARDING => WebviewWindowBuilder::new(app, ONBOARDING, WebviewUrl::App("index.html#/onboarding".into()))
            .title(window_title(ONBOARDING, locale))
            .inner_size(480.0, 470.0)
            .resizable(false)
            .minimizable(false)
            .maximizable(false)
            .center()
            .visible(true)
            .build(),
        _ => return,
    };
    match built {
        Ok(w) => {
            let _ = w.set_focus();
        }
        Err(e) => tracing::warn!(label, error = %e, "create window failed"),
    }
}

pub fn show_window(app: &AppHandle, label: &str) {
    open_or_create_window(app, label, None);
}

#[tauri::command]
pub fn open_settings(app: AppHandle, page: Option<String>) {
    tray::hide_popover(&app);
    open_or_create_window(&app, SETTINGS, page.as_deref());
}

#[tauri::command]
pub fn show_onboarding(app: AppHandle) {
    show_window(&app, ONBOARDING);
}

/// 引导最后一步：保存并尝试访问目标（macOS 上同时触发「可移除宗卷」权限弹窗），随后关闭引导窗口释放资源
#[tauri::command]
pub async fn complete_onboarding(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Config> {
    let mut cfg = state.service.config();
    cfg.onboarded = true;
    let target = cfg.resolved_target_path();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        if let Some(p) = &target {
            let _ = std::fs::create_dir_all(p);
            let _ = std::fs::read_dir(p);
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::fs::read_dir("/Volumes").map(|rd| rd.flatten().for_each(|e| drop(std::fs::read_dir(e.path()))));
        }
    })
    .await;
    let cfg = apply_config(&app, &state, cfg)?;
    if let Some(w) = app.get_webview_window(ONBOARDING) {
        let _ = w.close();
    }
    tray::show_popover(&app);
    Ok(cfg)
}

#[tauri::command]
pub async fn recent_jobs(state: State<'_, AppState>, limit: Option<u32>) -> CmdResult<Vec<JobRow>> {
    let path = state.service.manifest_path();
    let lim = limit.unwrap_or(20);
    tauri::async_runtime::spawn_blocking(move || {
        manifest::Manifest::open_readonly(&path).and_then(|m| m.recent_jobs(lim)).unwrap_or_default()
    })
    .await
    .map_err(err)
}

/// 弹窗高度跟随内容；Windows 底部任务栏模式下保持底边不动、向上生长
#[tauri::command]
pub fn fit_popover(app: AppHandle, window: WebviewWindow, height: f64) -> CmdResult<()> {
    if window.label() != POPOVER {
        return Ok(());
    }
    let h = height.clamp(160.0, 720.0);
    let anchor = tray::current_anchor(&app);
    let prev = if anchor == tray::PopoverAnchor::Bottom && window.is_visible().unwrap_or(false) {
        window.outer_position().ok().zip(window.outer_size().ok())
    } else {
        None
    };
    window.set_size(LogicalSize::new(360.0, h)).map_err(err)?;
    if let Some((old_pos, old_size)) = prev {
        if let Ok(new_size) = window.outer_size() {
            let delta = new_size.height as i32 - old_size.height as i32;
            if delta != 0 {
                let min_y = window
                    .current_monitor()
                    .ok()
                    .flatten()
                    .map(|m| m.position().y)
                    .unwrap_or(0);
                let new_y = (old_pos.y - delta).max(min_y);
                let _ = window.set_position(PhysicalPosition::new(old_pos.x, new_y));
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub fn hide_popover(app: AppHandle) {
    tray::hide_popover(&app);
}

#[derive(Serialize)]
pub struct AppInfo {
    pub version: String,
    pub platform: &'static str,
    pub manifest_path: PathBuf,
    pub files_recorded: u64,
}

#[tauri::command]
pub async fn app_info(app: AppHandle, state: State<'_, AppState>) -> CmdResult<AppInfo> {
    let version = app.package_info().version.to_string();
    let manifest_path = state.service.manifest_path();
    let path_for_query = manifest_path.clone();
    let files_recorded = tauri::async_runtime::spawn_blocking(move || {
        manifest::Manifest::open_readonly(&path_for_query).and_then(|m| m.file_count()).unwrap_or(0)
    })
    .await
    .map_err(err)?;
    Ok(AppInfo { version, platform: std::env::consts::OS, manifest_path, files_recorded })
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    app.exit(0);
}

// —— Google Drive 云端同步 ——

#[derive(Serialize)]
pub struct CloudAccountStatus {
    pub connected: bool,
    pub has_builtin_credentials: bool,
    pub has_credentials: bool,
    pub scope: &'static str,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub quota_limit: Option<u64>,
    pub quota_usage: Option<u64>,
}

#[derive(Serialize)]
pub struct CloudConnectResult {
    pub config: Config,
    pub status: CloudAccountStatus,
}

#[tauri::command]
pub fn get_cloud_state(state: State<AppState>) -> CloudSnapshot {
    state.service.cloud_snapshot()
}

#[tauri::command]
pub async fn gdrive_status(state: State<'_, AppState>) -> CmdResult<CloudAccountStatus> {
    let cfg = state.service.config();
    let store = state.service.token_store();
    let has_token = store.load().ok().flatten().is_some();
    let about: DriveAbout = if has_token {
        gdrive::fetch_account_about(&cfg.gdrive, store).await.unwrap_or_default()
    } else {
        DriveAbout::default()
    };
    Ok(CloudAccountStatus {
        connected: has_token,
        has_builtin_credentials: GoogleDriveConfig::has_builtin_credentials(),
        has_credentials: cfg.gdrive.has_credentials(),
        scope: gdrive::DRIVE_FILE_SCOPE,
        email: about.email.or(cfg.gdrive.account_email),
        display_name: about.display_name.or(cfg.gdrive.account_name),
        quota_limit: about.quota_limit,
        quota_usage: about.quota_usage,
    })
}

#[tauri::command]
pub async fn gdrive_connect(app: AppHandle, state: State<'_, AppState>) -> CmdResult<CloudConnectResult> {
    let cfg = state.service.config();
    let locale = cfg.locale();
    let store = state.service.token_store();
    let opener_app = app.clone();

    let about = gdrive::connect_account(&cfg.gdrive, store, locale, move |url| {
        opener_app.opener().open_url(url, None::<&str>).map_err(|e| anyhow::anyhow!("{e}"))
    })
    .await
    .map_err(err)?;

    let mut next = state.service.config();
    next.gdrive.enabled = true;
    next.gdrive.account_email = about.email.clone().or(next.gdrive.account_email);
    next.gdrive.account_name = about.display_name.clone().or(next.gdrive.account_name);
    next.gdrive.root_folder_id = None;
    let saved = apply_config(&app, &state, next)?;
    state.service.cloud_notify_changed();

    let status = CloudAccountStatus {
        connected: true,
        has_builtin_credentials: GoogleDriveConfig::has_builtin_credentials(),
        has_credentials: saved.gdrive.has_credentials(),
        scope: gdrive::DRIVE_FILE_SCOPE,
        email: saved.gdrive.account_email.clone(),
        display_name: saved.gdrive.account_name.clone(),
        quota_limit: about.quota_limit,
        quota_usage: about.quota_usage,
    };
    Ok(CloudConnectResult { config: saved, status })
}

#[tauri::command]
pub async fn gdrive_disconnect(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Config> {
    let store = state.service.token_store();
    state.service.cloud_disconnect();
    gdrive::revoke_stored_token(store).await;

    let mut next = state.service.config();
    next.gdrive.enabled = false;
    next.gdrive.account_email = None;
    next.gdrive.account_name = None;
    next.gdrive.root_folder_id = None;
    apply_config(&app, &state, next)
}

#[tauri::command]
pub async fn gdrive_import_credentials(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Option<Config>> {
    let cfg = state.service.config();
    let title = match cfg.locale() {
        Locale::Zh => "选择 Google OAuth 凭据文件（credentials.json）",
        Locale::Ja => "Google OAuth 認証情報ファイル（credentials.json）を選択",
        Locale::En => "Choose Google OAuth Credentials (credentials.json)",
    };
    let Some(picked) = app
        .dialog()
        .file()
        .set_title(title)
        .add_filter("JSON", &["json"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(err)?;
    let raw = std::fs::read_to_string(&path).map_err(err)?;
    let creds = gdrive::parse_credentials_json(&raw).map_err(err)?;

    let mut next = state.service.config();
    next.gdrive.client_id = Some(creds.client_id);
    next.gdrive.client_secret = creds.client_secret;
    apply_config(&app, &state, next).map(Some)
}

#[tauri::command]
pub fn cloud_pause(state: State<AppState>) {
    state.service.cloud_pause();
}

#[tauri::command]
pub fn cloud_resume(state: State<AppState>) {
    state.service.cloud_resume();
}

#[tauri::command]
pub fn cloud_retry(state: State<AppState>) {
    state.service.cloud_retry();
}

#[tauri::command]
pub fn cloud_scan_local(state: State<AppState>) {
    state.service.cloud_scan_local();
}

#[tauri::command]
pub async fn recent_cloud_uploads(state: State<'_, AppState>, limit: Option<u32>) -> CmdResult<Vec<CloudUploadRow>> {
    let path = state.service.manifest_path();
    let lim = limit.unwrap_or(20);
    tauri::async_runtime::spawn_blocking(move || {
        manifest::Manifest::open_readonly(&path)
            .and_then(|m| m.recent_cloud_uploads(gdrive::PROVIDER, lim))
            .unwrap_or_default()
    })
    .await
    .map_err(err)
}
