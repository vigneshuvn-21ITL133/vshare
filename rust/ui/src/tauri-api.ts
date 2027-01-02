// Connects the UI to the Rust backend. Every method maps to a Tauri command in
// rust/app/src-tauri/src/commands.rs. The snapshot arrives as the "snapshot" event.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { VShareApi } from "./shared";

export function createTauriApi(): VShareApi {
  return {
    getSnapshot: () => invoke("get_snapshot"),
    onSnapshot(callback) {
      let off: (() => void) | null = null;
      let cancelled = false;
      void listen<unknown>("snapshot", (event) => callback(event.payload as never)).then((unlisten) => {
        if (cancelled) unlisten();
        else off = unlisten;
      });
      return () => {
        cancelled = true;
        off?.();
      };
    },
    pickFiles: () => invoke("pick_files"),
    pickFolder: () => invoke("pick_folder"),
    statFiles: (paths) => invoke("stat_files", { paths }),
    onFilesDropped(callback, onHover) {
      let off: (() => void) | null = null;
      let cancelled = false;
      void getCurrentWebview()
        .onDragDropEvent((event) => {
          const payload = event.payload;
          if (payload.type === "enter" || payload.type === "over") onHover?.(true);
          else if (payload.type === "leave") onHover?.(false);
          else if (payload.type === "drop") {
            onHover?.(false);
            callback(payload.paths);
          }
        })
        .then((unlisten) => {
          if (cancelled) unlisten();
          else off = unlisten;
        });
      return () => {
        cancelled = true;
        off?.();
      };
    },
    startListening: () => invoke("start_listening"),
    stopListening: () => invoke("stop_listening"),
    refreshPairCode: () => invoke("refresh_pair_code"),
    respondOffer: (offerId, accept) => invoke("respond_offer", { offerId, accept }),
    sendFiles: (target, files) => invoke("send_files", { target, files }),
    transferAction: (id, action) => invoke("transfer_action", { id, action }),
    resumeSend: (id, target) => invoke("resume_send", { id, target: target ?? null }),
    updateSettings: (patch) => invoke("update_settings", { patch }),
    chooseDownloadDir: () => invoke("choose_download_dir"),
    openPath: (path) => invoke("open_path", { path }),
    showInFolder: (path) => invoke("show_in_folder", { path }),
    clearHistory: () => invoke("clear_history"),
    bluetoothPaired: () => invoke("bluetooth_paired"),
    startBluetooth: () => invoke("start_bluetooth"),
    stopBluetooth: () => invoke("stop_bluetooth"),
    sendBluetooth: (address, files) => invoke("send_bluetooth", { address, files }),
  };
}
