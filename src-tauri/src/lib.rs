//! Tauri 层：托盘、窗口、通知、命令和事件桥接。核心逻辑都在 offload-core。

mod commands;
mod settings;
mod tray;
mod updater;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use offload_core::{manifest, CloudProviderId, CloudSnapshot, MultiCloudSnapshot, Notice, Service, Snapshot};
use tauri::{Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_notification::NotificationExt;

pub struct AppState {
    pub service: Service,
    /// 弹窗因失焦隐藏的时刻：点击托盘图标时先失焦，避免立刻又弹出来
    pub popover_hidden_at: Mutex<Option<Instant>>,
    /// 托盘所在的屏幕方位（macOS 固定顶部，Windows 默认底部并随点击坐标自适应）
    pub popover_anchor: Mutex<tray::PopoverAnchor>,
}

pub const POPOVER: &str = "popover";
pub const SETTINGS: &str = "settings";
pub const ONBOARDING: &str = "onboarding";

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,nom_exif=error,tao=warn".into()),
        )
        .init();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_popover(app);
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .plugin(tauri_plugin_positioner::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            // 不在 Dock 显示图标
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            settings::migrate_legacy(app.handle());
            let cfg = settings::load(app.handle());
            let (notice_tx, notice_rx) = crossbeam_channel::unbounded::<Notice>();
            let manifest_path = manifest::default_path();
            manifest::migrate_legacy(&manifest_path);
            let service = Service::start(cfg.clone(), manifest_path, notice_tx)?;
            app.manage(AppState {
                service,
                popover_hidden_at: Mutex::new(None),
                popover_anchor: Mutex::new(tray::PopoverAnchor::default_for_os()),
            });
            app.manage(updater::UpdateManager::new(app.package_info().version.to_string()));

            tray::create(app.handle(), cfg.locale())?;
            spawn_notice_forwarder(app.handle().clone(), notice_rx);
            spawn_progress_pump(app.handle().clone());
            spawn_cloud_progress_pump(app.handle().clone());
            updater::spawn_background_checker(app.handle().clone());
            wire_windows(app.handle());

            if !cfg.onboarded {
                commands::show_window(app.handle(), ONBOARDING);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::get_settings,
            commands::get_system_locale,
            commands::set_settings,
            commands::target_status,
            commands::list_volumes,
            commands::pick_target_folder,
            commands::use_volume,
            commands::pause,
            commands::resume,
            commands::retry,
            commands::dismiss,
            commands::reveal_dest,
            commands::open_backup_dir,
            commands::open_settings,
            commands::show_onboarding,
            commands::complete_onboarding,
            commands::recent_jobs,
            commands::fit_popover,
            commands::hide_popover,
            commands::app_info,
            commands::quit,
            commands::get_cloud_state,
            commands::get_multi_cloud_state,
            commands::cloud_statuses,
            commands::cloud_provider_status,
            commands::cloud_connect,
            commands::cloud_disconnect,
            commands::gdrive_status,
            commands::gdrive_connect,
            commands::gdrive_disconnect,
            commands::gdrive_import_credentials,
            commands::cloud_pause,
            commands::cloud_resume,
            commands::cloud_retry,
            commands::cloud_scan_local,
            commands::cloud_upload_now,
            commands::recent_cloud_uploads,
            commands::get_update_state,
            commands::check_for_updates,
            commands::install_update,
            commands::skip_update_version,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Offload");

    app.run(|app, event| match event {
        // 窗口全部关闭时不退出：这是常驻菜单栏的应用
        RunEvent::ExitRequested { api, code: None, .. } => api.prevent_exit(),
        RunEvent::Exit => {
            if let Some(state) = app.try_state::<AppState>() {
                state.service.shutdown();
            }
        }
        _ => {}
    });
}

/// 核心层的通知 → 系统通知
fn spawn_notice_forwarder(app: tauri::AppHandle, rx: crossbeam_channel::Receiver<Notice>) {
    std::thread::Builder::new()
        .name("notices".into())
        .spawn(move || {
            for n in rx {
                let cfg = app.state::<AppState>().service.config();
                let locale = cfg.locale();
                let enabled = match n {
                    Notice::Started { .. } => cfg.notify_start,
                    _ => cfg.notify_finish,
                };
                let title = n.title(locale);
                let body = n.body(locale);
                tracing::info!(%title, %body, enabled, "notice");
                if enabled {
                    if let Err(e) = app.notification().builder().title(&title).body(&body).show() {
                        tracing::warn!(error = %e, "notification failed");
                    }
                }
            }
        })
        .expect("spawn notices thread");
}

/// 只向当前存在且可见的窗口发事件，避免在后台唤醒隐藏的 WebView
pub(crate) fn emit_visible<S: serde::Serialize + Clone>(app: &tauri::AppHandle, event: &str, payload: &S) {
    for label in [POPOVER, SETTINGS, ONBOARDING] {
        if let Some(w) = app.get_webview_window(label) {
            if w.is_visible().unwrap_or(false) {
                let _ = app.emit_to(label, event, payload);
            }
        }
    }
}

/// 事件驱动的进度与托盘更新：活跃备份时 10 Hz 采样，空闲/暂停/等待时零唤醒阻塞
fn spawn_progress_pump(app: tauri::AppHandle) {
    std::thread::Builder::new()
        .name("progress-pump".into())
        .spawn(move || {
            let progress = app.state::<AppState>().service.progress.clone();
            let mut last_snap: Option<Snapshot> = None;
            let mut last_vol_epoch: Option<u64> = None;
            let mut last_title: Option<String> = None;
            let mut last_status = String::new();
            let (mut ver, mut vol_epoch, mut snap) = progress.snapshot_versioned();

            loop {
                if last_snap.as_ref() != Some(&snap) {
                    emit_visible(&app, "backup-progress", &snap);
                    let title = tray::title_for(&snap);
                    if title != last_title {
                        tray::set_title(&app, title.as_deref());
                        last_title = title;
                    }
                    let locale = app.state::<AppState>().service.config().locale();
                    let status = tray::status_text(&snap, locale);
                    if status != last_status {
                        tray::set_status(&app, &status);
                        last_status = status;
                    }
                    last_snap = Some(snap.clone());
                }

                if last_vol_epoch.is_some_and(|prev| prev != vol_epoch) {
                    emit_visible(&app, "volumes-changed", &());
                }
                last_vol_epoch = Some(vol_epoch);

                if snap.state.is_active() && !snap.paused {
                    std::thread::sleep(Duration::from_millis(100));
                    if progress.is_stopped() {
                        break;
                    }
                    (ver, vol_epoch, snap) = progress.snapshot_versioned();
                } else {
                    let Some(next) = progress.wait_change(ver) else {
                        break;
                    };
                    (ver, vol_epoch, snap) = next;
                }
            }
        })
        .expect("spawn progress thread");
}

/// 后台云端上传进度推送：上传中按 4 Hz 采样，空闲时零唤醒阻塞
fn spawn_cloud_progress_pump(app: tauri::AppHandle) {
    std::thread::Builder::new()
        .name("cloud-progress-pump".into())
        .spawn(move || {
            let mgr = app.state::<AppState>().service.cloud_manager.clone();
            let notifier = mgr.notifier();
            let mut last_multi: Option<MultiCloudSnapshot> = None;
            let mut last_gdrive: Option<CloudSnapshot> = None;
            let (mut ver, mut multi) = mgr.snapshot_all_versioned();

            loop {
                if last_multi.as_ref() != Some(&multi) {
                    emit_visible(&app, "multi-cloud-progress", &multi);
                    if let Some(gd) = multi.get(CloudProviderId::GoogleDrive) {
                        if last_gdrive.as_ref() != Some(gd) {
                            emit_visible(&app, "cloud-progress", gd);
                            last_gdrive = Some(gd.clone());
                        }
                    }
                    last_multi = Some(multi.clone());
                }

                if multi.is_any_active() {
                    std::thread::sleep(Duration::from_millis(250));
                    if notifier.is_stopped() {
                        break;
                    }
                    (ver, multi) = mgr.snapshot_all_versioned();
                } else {
                    let Some(next_ver) = notifier.wait_change(ver) else {
                        break;
                    };
                    ver = next_ver;
                    multi = mgr.snapshot_all();
                }
            }
        })
        .expect("spawn cloud progress thread");
}

fn wire_windows(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window(POPOVER) {
        // Windows 透明无边框窗口开原生阴影会出现与 CSS 圆角不贴合的矩形边框
        #[cfg(target_os = "windows")]
        let _ = w.set_shadow(false);

        let handle = app.clone();
        w.on_window_event(move |e| {
            if let WindowEvent::Focused(false) = e {
                tray::hide_popover(&handle);
            }
        });
    }
}
