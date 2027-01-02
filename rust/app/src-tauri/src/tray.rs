//! System tray: show the window, switch receiving, quit. Closing the window hides it to the tray.

use std::sync::atomic::Ordering;
use std::sync::Mutex;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Window, WindowEvent};

use crate::{strings, AppState};

/// Keeps the "Start/Stop receiving" item so its label can follow the listener state.
struct TrayItems {
    show: MenuItem<tauri::Wry>,
    toggle: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
}

struct ToggleItem(Mutex<TrayItems>);

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(
        app,
        "show",
        strings::t("native.trayShow", &[]),
        true,
        None::<&str>,
    )?;
    let toggle = MenuItem::with_id(
        app,
        "toggle",
        strings::t("native.trayStop", &[]),
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(
        app,
        "quit",
        strings::t("native.trayQuit", &[]),
        true,
        None::<&str>,
    )?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&show, &toggle, &separator, &quit])?;
    app.manage(ToggleItem(Mutex::new(TrayItems { show, toggle, quit })));

    let mut builder = TrayIconBuilder::new()
        .tooltip("V_share")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main_window(app),
            "toggle" => {
                let hub = app.state::<AppState>().hub.clone();
                tauri::async_runtime::spawn(async move {
                    if hub.is_listening() {
                        hub.stop_listening().await;
                    } else {
                        hub.start_listening().await;
                    }
                });
            }
            "quit" => {
                app.state::<AppState>()
                    .quitting
                    .store(true, Ordering::SeqCst);
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// Keeps the menu label in step with the listener.
pub fn refresh(app: &AppHandle, listening: bool) {
    if let Some(item) = app.try_state::<ToggleItem>() {
        if let Ok(items) = item.0.lock() {
            let _ = items.show.set_text(strings::t("native.trayShow", &[]));
            let _ = items.quit.set_text(strings::t("native.trayQuit", &[]));
            let _ = items.toggle.set_text(strings::t(
                if listening {
                    "native.trayStop"
                } else {
                    "native.trayStart"
                },
                &[],
            ));
        }
    }
}

pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        let quitting = window
            .app_handle()
            .state::<AppState>()
            .quitting
            .load(Ordering::SeqCst);
        if !quitting && window.label() == "main" {
            api.prevent_close();
            let _ = window.hide();
        }
    }
}
