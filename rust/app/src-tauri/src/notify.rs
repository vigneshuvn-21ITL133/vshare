//! A platform wrapper that adds desktop/phone notifications to the hub's file handling.

use std::io;
use std::sync::Arc;

use async_trait::async_trait;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;
use vshare_core::{HubEvent, OpenedSink, PickedFile, Platform};
use vshare_protocol::{DevicePlatform, FileSource};

pub struct AppPlatform<P: Platform> {
    app: AppHandle,
    inner: P,
}

impl<P: Platform> AppPlatform<P> {
    pub fn new(app: AppHandle, inner: P) -> Self {
        Self { app, inner }
    }
}

#[async_trait]
impl<P: Platform> Platform for AppPlatform<P> {
    fn device_platform(&self) -> DevicePlatform {
        self.inner.device_platform()
    }

    async fn open_source(&self, file: &PickedFile) -> io::Result<Arc<dyn FileSource>> {
        self.inner.open_source(file).await
    }

    async fn open_sink(&self, dir: &str, name: &str) -> io::Result<OpenedSink> {
        self.inner.open_sink(dir, name).await
    }

    fn notify(&self, event: HubEvent) {
        let count = |n: usize| {
            if n == 1 {
                "1 file".to_owned()
            } else {
                format!("{n} files")
            }
        };
        let (title, body) = match event {
            HubEvent::Offer { peer, file_count } => (
                "Incoming files".to_owned(),
                format!(
                    "{peer} wants to send {}. Open V_share to approve.",
                    count(file_count)
                ),
            ),
            HubEvent::Done {
                send,
                peer,
                file_count,
            } => (
                if send { "Files sent" } else { "Files received" }.to_owned(),
                format!(
                    "{} {} {peer}",
                    count(file_count),
                    if send { "to" } else { "from" }
                ),
            ),
        };
        let _ = self
            .app
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show();
    }
}
