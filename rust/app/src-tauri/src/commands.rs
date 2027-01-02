//! One command per method of `window.vshare` in the UI (see rust/ui/src/shared.ts).

use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use vshare_core::fsio::expand_paths;
use vshare_core::{
    BluetoothPairedResult, Outcome, PickedFile, Settings, SettingsPatch, Snapshot, TransferAction,
};

use crate::AppState;

type CmdResult<T> = Result<T, String>;

#[tauri::command]
pub async fn get_snapshot(state: State<'_, AppState>) -> CmdResult<Snapshot> {
    Ok(state.hub.snapshot())
}

/// Runs a blocking dialog off the async runtime and expands what was chosen into sendable files.
async fn pick(app: AppHandle, folder: bool) -> CmdResult<Vec<PickedFile>> {
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        let dialog = app.dialog().file();
        if folder {
            dialog
                .set_title(crate::strings::t("native.pickFolder", &[]))
                .blocking_pick_folder()
                .map(|p| vec![p])
        } else {
            dialog
                .set_title(crate::strings::t("native.pickFiles", &[]))
                .blocking_pick_files()
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(chosen) = chosen else {
        return Ok(Vec::new());
    };
    let mut paths = Vec::with_capacity(chosen.len());
    for item in chosen {
        let path = item.into_path().map_err(|e| e.to_string())?;
        paths.push(path.to_string_lossy().into_owned());
    }
    expand_paths(&paths).await
}

#[tauri::command]
pub async fn pick_files(app: AppHandle) -> CmdResult<Vec<PickedFile>> {
    pick(app, false).await
}

#[tauri::command]
pub async fn pick_folder(app: AppHandle) -> CmdResult<Vec<PickedFile>> {
    pick(app, true).await
}

#[tauri::command]
pub async fn stat_files(paths: Vec<String>) -> CmdResult<Vec<PickedFile>> {
    expand_paths(&paths).await
}

#[tauri::command]
pub async fn start_listening(state: State<'_, AppState>) -> CmdResult<()> {
    state.hub.start_listening().await;
    Ok(())
}

#[tauri::command]
pub async fn stop_listening(state: State<'_, AppState>) -> CmdResult<()> {
    state.hub.stop_listening().await;
    Ok(())
}

#[tauri::command]
pub async fn refresh_pair_code(state: State<'_, AppState>) -> CmdResult<()> {
    state.hub.refresh_pair_code();
    Ok(())
}

#[tauri::command]
pub async fn respond_offer(
    state: State<'_, AppState>,
    offer_id: String,
    accept: bool,
) -> CmdResult<()> {
    state.hub.respond_offer(&offer_id, accept);
    Ok(())
}

#[tauri::command]
pub async fn send_files(
    state: State<'_, AppState>,
    target: String,
    files: Vec<PickedFile>,
) -> CmdResult<Outcome> {
    Ok(state.hub.send_files(&target, files).await)
}

#[tauri::command]
pub async fn resume_send(
    state: State<'_, AppState>,
    id: String,
    target: Option<String>,
) -> CmdResult<Outcome> {
    Ok(state.hub.resume_send(&id, target).await)
}

#[tauri::command]
pub async fn transfer_action(
    state: State<'_, AppState>,
    id: String,
    action: TransferAction,
) -> CmdResult<()> {
    state.hub.transfer_action(&id, action);
    Ok(())
}

#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    patch: SettingsPatch,
) -> CmdResult<Settings> {
    let settings = state.hub.store().update_settings(patch);
    state.hub.emit_now();
    Ok(settings)
}

#[tauri::command]
pub async fn choose_download_dir(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title(crate::strings::t("native.pickDownload", &[]))
            .blocking_pick_folder()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(chosen) = chosen else {
        return Ok(None);
    };
    let path = chosen
        .into_path()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .into_owned();
    state.hub.store().update_settings(SettingsPatch {
        download_dir: Some(path.clone()),
        ..Default::default()
    });
    state.hub.emit_now();
    Ok(Some(path))
}

#[tauri::command]
pub async fn open_path(app: AppHandle, path: String) -> CmdResult<()> {
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn show_in_folder(app: AppHandle, path: String) -> CmdResult<()> {
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn clear_history(state: State<'_, AppState>) -> CmdResult<()> {
    state.hub.store().clear_history();
    state.hub.emit_now();
    Ok(())
}

#[tauri::command]
pub async fn bluetooth_paired(state: State<'_, AppState>) -> CmdResult<BluetoothPairedResult> {
    Ok(state.hub.bluetooth_paired().await)
}

#[tauri::command]
pub async fn start_bluetooth(state: State<'_, AppState>) -> CmdResult<()> {
    state.hub.start_bluetooth().await;
    Ok(())
}

#[tauri::command]
pub async fn stop_bluetooth(state: State<'_, AppState>) -> CmdResult<()> {
    state.hub.stop_bluetooth().await;
    Ok(())
}

#[tauri::command]
pub async fn send_bluetooth(
    state: State<'_, AppState>,
    address: String,
    files: Vec<PickedFile>,
) -> CmdResult<Outcome> {
    Ok(state.hub.send_bluetooth(&address, files).await)
}
