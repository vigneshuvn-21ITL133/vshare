//! V_share app shell: wires the transfer hub to the window, tray, dialogs and notifications.

mod commands;
mod notify;
mod strings;
#[cfg(desktop)]
mod tray;

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager};
use vshare_core::{DesktopPlatform, Hub, Settings, Store};
use vshare_protocol::DevicePlatform;

/// Shared by every command.
pub struct AppState {
    pub hub: Hub,
    /// Set when the user really quits. Closing the window only hides it, so receiving continues in the tray.
    pub quitting: AtomicBool,
}

fn device_platform() -> DevicePlatform {
    if cfg!(target_os = "android") {
        DevicePlatform::Android
    } else if cfg!(target_os = "windows") {
        DevicePlatform::Windows
    } else {
        DevicePlatform::Other
    }
}

fn build_hub(app: &AppHandle) -> Result<Hub, Box<dyn std::error::Error>> {
    let data_dir = app.path().app_data_dir()?;
    let downloads = app
        .path()
        .download_dir()
        .unwrap_or_else(|_| data_dir.join("downloads"))
        .join("V_share");
    let device_name = hostname::get()
        .ok()
        .and_then(|name| name.into_string().ok())
        .unwrap_or_default();
    let defaults = Settings::defaults(
        if device_name.is_empty() {
            "My device"
        } else {
            &device_name
        },
        &downloads.to_string_lossy(),
    );
    let store = Store::open(data_dir.join("vshare-store.json"), defaults);

    let handle = app.clone();
    let on_change = Arc::new(move |snapshot: vshare_core::Snapshot| {
        strings::set_language(snapshot.settings.language);
        let _ = handle.emit("snapshot", &snapshot);
        #[cfg(desktop)]
        tray::refresh(&handle, snapshot.listen.listening);
    });
    let platform = Arc::new(notify::AppPlatform::new(
        app.clone(),
        DesktopPlatform {
            platform: device_platform(),
        },
    ));
    #[cfg(windows)]
    let bluetooth: Option<Arc<dyn vshare_core::BluetoothProvider>> =
        Some(Arc::new(vshare_bluetooth::WindowsBluetooth::new()));
    #[cfg(not(windows))]
    let bluetooth: Option<Arc<dyn vshare_core::BluetoothProvider>> = None;
    Ok(Hub::new(store, platform, bluetooth, on_change))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default();

    #[cfg(desktop)]
    {
        // Only one instance may own the listening port and the store file.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main_window(app);
        }));
    }

    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let hub = build_hub(app.handle())?;
            app.manage(AppState {
                hub: hub.clone(),
                quitting: AtomicBool::new(false),
            });
            #[cfg(desktop)]
            {
                tray::create(app.handle())?;
                tauri::async_runtime::spawn(async move { hub.start_listening().await });
            }
            #[cfg(mobile)]
            let _ = hub;
            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(desktop)]
            tray::on_window_event(window, event);
            #[cfg(mobile)]
            let _ = (window, event);
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::pick_files,
            commands::pick_folder,
            commands::stat_files,
            commands::start_listening,
            commands::stop_listening,
            commands::refresh_pair_code,
            commands::respond_offer,
            commands::send_files,
            commands::transfer_action,
            commands::resume_send,
            commands::update_settings,
            commands::choose_download_dir,
            commands::open_path,
            commands::show_in_folder,
            commands::clear_history,
            commands::bluetooth_paired,
            commands::start_bluetooth,
            commands::stop_bluetooth,
            commands::send_bluetooth,
        ])
        .build(tauri::generate_context!())
        .expect("error while building V_share")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { .. } = event {
                if let Some(state) = app.try_state::<AppState>() {
                    let hub = state.hub.clone();
                    tauri::async_runtime::block_on(async move { hub.shutdown().await });
                }
            }
        });
}
