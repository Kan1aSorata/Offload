//! 菜单栏图标：左键开关弹窗，右键菜单（当前状态、设置…、打开备份目录、退出）。

use std::time::{Duration, Instant};

use offload_core::{JobState, Locale, Snapshot};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, Wry};
use tauri_plugin_positioner::{Position, WindowExt};

use crate::{commands, updater, AppState, POPOVER, SETTINGS};

const TRAY_ID: &str = "main";

/// 托盘相对屏幕的方位：决定弹窗从托盘向下展开还是向上展开
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverAnchor {
    Top,
    Bottom,
}

impl PopoverAnchor {
    pub fn default_for_os() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self::Bottom
        }
        #[cfg(not(target_os = "windows"))]
        {
            Self::Top
        }
    }
}

/// 托盘菜单项的句柄，用于动态更新状态和语言
pub struct TrayItems {
    pub status: MenuItem<Wry>,
    pub settings: MenuItem<Wry>,
    pub open_dir: MenuItem<Wry>,
    pub check_updates: MenuItem<Wry>,
    pub quit: MenuItem<Wry>,
}

fn labels(locale: Locale) -> (&'static str, &'static str, &'static str) {
    match locale {
        Locale::Zh => ("设置…", "打开备份目录", "退出 Offload"),
        Locale::Ja => ("設定…", "バックアップ先を開く", "Offload を終了"),
        Locale::En => ("Settings…", "Open Backup Folder", "Quit Offload"),
    }
}

fn update_item_label(locale: Locale, version: Option<&str>) -> String {
    match (locale, version) {
        (Locale::Zh, Some(v)) => format!("更新至 v{v}…"),
        (Locale::Ja, Some(v)) => format!("v{v} にアップデート…"),
        (Locale::En, Some(v)) => format!("Update to v{v}…"),
        (Locale::Zh, None) => "检查更新…".into(),
        (Locale::Ja, None) => "アップデートを確認…".into(),
        (Locale::En, None) => "Check for Updates…".into(),
    }
}

pub fn create(app: &AppHandle, locale: Locale) -> tauri::Result<()> {
    let (settings_lbl, open_dir_lbl, quit_lbl) = labels(locale);
    let update_lbl = update_item_label(locale, None);
    let initial_status = status_text(&Snapshot::default(), locale);
    let status = MenuItem::with_id(app, "status", &initial_status, false, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", settings_lbl, true, Some("CmdOrCtrl+,"))?;
    let open_dir = MenuItem::with_id(app, "open_dir", open_dir_lbl, true, None::<&str>)?;
    let check_updates = MenuItem::with_id(app, "check_updates", &update_lbl, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", quit_lbl, true, Some("CmdOrCtrl+Q"))?;
    let menu = Menu::with_items(
        app,
        &[
            &status,
            &PredefinedMenuItem::separator(app)?,
            &settings,
            &open_dir,
            &check_updates,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    app.manage(TrayItems { status, settings, open_dir, check_updates, quit });

    #[cfg(target_os = "macos")]
    let icon = Image::from_bytes(include_bytes!("../icons/tray@2x.png"))?;
    #[cfg(not(target_os = "macos"))]
    let icon = Image::from_bytes(include_bytes!("../icons/32x32.png"))?;

    #[allow(unused_mut)]
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip(tooltip_for(&initial_status))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "settings" => commands::show_window(app, SETTINGS),
            "open_dir" => commands::open_target_dir(app),
            "check_updates" => {
                commands::open_settings_page(app, Some("about"));
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let snap = handle.state::<updater::UpdateManager>().snapshot();
                    if !matches!(
                        snap.phase,
                        updater::UpdatePhase::Available
                            | updater::UpdatePhase::Downloading
                            | updater::UpdatePhase::Installing
                    ) {
                        let _ = updater::check_for_updates(&handle, false).await;
                    }
                });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            tauri_plugin_positioner::on_tray_event(tray.app_handle(), &event);
            update_anchor_from_event(tray.app_handle(), &event);
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                toggle_popover(tray.app_handle());
            }
        });

    #[cfg(target_os = "macos")]
    {
        builder = builder.icon_as_template(true);
    }

    builder.build(app)?;
    Ok(())
}

fn tooltip_for(status: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        format!("Offload · {status}")
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = status;
        "Offload".to_string()
    }
}

fn update_anchor_from_event(app: &AppHandle, event: &TrayIconEvent) {
    #[cfg(target_os = "windows")]
    {
        let position = match event {
            TrayIconEvent::Click { position, .. }
            | TrayIconEvent::Enter { position, .. }
            | TrayIconEvent::Move { position, .. }
            | TrayIconEvent::Leave { position, .. }
            | TrayIconEvent::DoubleClick { position, .. } => position,
            _ => return,
        };
        let Some(w) = app.get_webview_window(POPOVER) else { return };
        let Some(mon) = w.current_monitor().ok().flatten().or_else(|| w.primary_monitor().ok().flatten()) else {
            return;
        };
        let mon_top = mon.position().y as f64;
        let mon_mid = mon_top + (mon.size().height as f64) / 2.0;
        let anchor = if position.y >= mon_mid { PopoverAnchor::Bottom } else { PopoverAnchor::Top };
        if let Ok(mut g) = app.state::<AppState>().popover_anchor.lock() {
            *g = anchor;
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (app, event);
}

fn toggle_popover(app: &AppHandle) {
    let Some(w) = app.get_webview_window(POPOVER) else { return };
    if w.is_visible().unwrap_or(false) {
        hide_popover(app);
        return;
    }
    // 刚因为失焦（点击托盘本身）而隐藏：这次点击的意图是关闭
    let recently = app
        .state::<AppState>()
        .popover_hidden_at
        .lock()
        .ok()
        .and_then(|g| *g)
        .is_some_and(|t| t.elapsed() < Duration::from_millis(300));
    if !recently {
        show_popover(app);
    }
}

pub fn current_anchor(app: &AppHandle) -> PopoverAnchor {
    app.state::<AppState>()
        .popover_anchor
        .lock()
        .map(|g| *g)
        .unwrap_or_else(|_| PopoverAnchor::default_for_os())
}

pub fn show_popover(app: &AppHandle) {
    let Some(w) = app.get_webview_window(POPOVER) else { return };
    let anchor = current_anchor(app);
    let pos = match anchor {
        PopoverAnchor::Top => Position::TrayBottomCenter,
        PopoverAnchor::Bottom => Position::TrayCenter,
    };
    let _ = w.as_ref().window().move_window(pos);
    // Windows 底部任务栏上方留一点间距，不紧贴边缘
    #[cfg(target_os = "windows")]
    if anchor == PopoverAnchor::Bottom {
        if let (Ok(p), Ok(scale)) = (w.outer_position(), w.scale_factor()) {
            let gap = (8.0 * scale).round() as i32;
            let _ = w.set_position(PhysicalPosition::new(p.x, (p.y - gap).max(0)));
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = PhysicalPosition::new(0i32, 0i32);
    let _ = w.show();
    let _ = w.set_focus();
    let _ = app.emit_to(POPOVER, "popover-shown", ());
}

pub fn hide_popover(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(POPOVER) {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
            let _ = app.emit_to(POPOVER, "popover-hidden", ());
            if let Ok(mut g) = app.state::<AppState>().popover_hidden_at.lock() {
                *g = Some(Instant::now());
            }
        }
    }
}

/// 备份进行中托盘标题显示进度，如 ↑ 42%；空闲时只显示图标
pub fn title_for(s: &Snapshot) -> Option<String> {
    let pct = || s.percent();
    match s.state {
        JobState::Copying | JobState::Verifying if s.paused => Some(format!("‖ {}%", pct())),
        JobState::Copying | JobState::Verifying => Some(format!("↑ {}%", pct())),
        JobState::Scanning | JobState::Detected => Some("↑".into()),
        JobState::Ejecting => Some("⏏".into()),
        JobState::Failed | JobState::WaitingForTarget => Some("!".into()),
        _ => None,
    }
}

pub fn status_text(s: &Snapshot, locale: Locale) -> String {
    let card = s.card_name.clone().unwrap_or_default();
    let pct = s.percent();
    match s.state {
        JobState::Idle => match locale {
            Locale::Zh => "空闲 · 等待插卡".into(),
            Locale::Ja => "待機中 · カード待ち".into(),
            Locale::En => "Idle · Waiting for a card".into(),
        },
        JobState::Detected | JobState::Scanning => match locale {
            Locale::Zh => format!("正在扫描「{card}」"),
            Locale::Ja => format!("「{card}」をスキャン中"),
            Locale::En => format!("Scanning \"{card}\""),
        },
        JobState::Copying if s.paused => match locale {
            Locale::Zh => format!("已暂停「{card}」 · {pct}%"),
            Locale::Ja => format!("一時停止中「{card}」 · {pct}%"),
            Locale::En => format!("Paused \"{card}\" · {pct}%"),
        },
        JobState::Copying => match locale {
            Locale::Zh => format!("正在备份「{card}」 · {pct}%"),
            Locale::Ja => format!("「{card}」をバックアップ中 · {pct}%"),
            Locale::En => format!("Backing up \"{card}\" · {pct}%"),
        },
        JobState::Verifying => match locale {
            Locale::Zh => format!("正在校验「{card}」"),
            Locale::Ja => format!("「{card}」を検証中"),
            Locale::En => format!("Verifying \"{card}\""),
        },
        JobState::Ejecting => match locale {
            Locale::Zh => format!("正在弹出「{card}」"),
            Locale::Ja => format!("「{card}」を取り出し中"),
            Locale::En => format!("Ejecting \"{card}\""),
        },
        JobState::Done => match locale {
            Locale::Zh => format!("已完成「{card}」"),
            Locale::Ja => format!("「{card}」完了"),
            Locale::En => format!("Completed \"{card}\""),
        },
        JobState::Failed => {
            let reason = s
                .fail
                .as_ref()
                .map(|f| f.message(locale))
                .or_else(|| s.last_error.clone())
                .unwrap_or_default();
            match locale {
                Locale::Zh => format!("已停止：{reason}"),
                Locale::Ja => format!("停止：{reason}"),
                Locale::En => format!("Stopped: {reason}"),
            }
        }
        JobState::WaitingForTarget => match locale {
            Locale::Zh => "等待目标盘接入".into(),
            Locale::Ja => "保存先ドライブを待機中".into(),
            Locale::En => "Waiting for destination drive".into(),
        },
    }
}

pub fn set_title(app: &AppHandle, title: Option<&str>) {
    #[cfg(target_os = "macos")]
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_title(title);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, title);
}

pub fn set_status(app: &AppHandle, text: &str) {
    if let Some(items) = app.try_state::<TrayItems>() {
        let _ = items.status.set_text(text);
    }
    #[cfg(target_os = "windows")]
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(tooltip_for(text)));
    }
}

pub fn update_update_item(app: &AppHandle, version: Option<&str>) {
    let locale = app
        .try_state::<AppState>()
        .map(|s| s.service.config().locale())
        .unwrap_or_else(Locale::detect);
    if let Some(items) = app.try_state::<TrayItems>() {
        let _ = items.check_updates.set_text(update_item_label(locale, version));
    }
}

pub fn update_locale(app: &AppHandle, locale: Locale, snap: &Snapshot) {
    let status = status_text(snap, locale);
    let available = app
        .try_state::<updater::UpdateManager>()
        .and_then(|u| u.available_version());
    if let Some(items) = app.try_state::<TrayItems>() {
        let (settings_lbl, open_dir_lbl, quit_lbl) = labels(locale);
        let _ = items.status.set_text(&status);
        let _ = items.settings.set_text(settings_lbl);
        let _ = items.open_dir.set_text(open_dir_lbl);
        let _ = items.check_updates.set_text(update_item_label(locale, available.as_deref()));
        let _ = items.quit.set_text(quit_lbl);
    }
    #[cfg(target_os = "windows")]
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(tooltip_for(&status)));
    }
}
