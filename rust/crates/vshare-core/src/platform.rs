//! What differs between desktop and phone: how files are opened and how the user is told things.

use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite};
use vshare_protocol::{DevicePlatform, FileSink, FileSource};

use crate::fsio::{open_partial_in, open_sink_in, FsSource};
use crate::model::{BluetoothDeviceInfo, PickedFile};

/// Things the user should hear about even when the window is hidden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubEvent {
    Offer {
        peer: String,
        file_count: usize,
    },
    Done {
        send: bool,
        peer: String,
        file_count: usize,
    },
}

pub struct OpenedSink {
    pub sink: Box<dyn FileSink>,
    pub location: String,
}

#[async_trait]
pub trait Platform: Send + Sync {
    fn device_platform(&self) -> DevicePlatform;
    async fn open_source(&self, file: &PickedFile) -> io::Result<Arc<dyn FileSource>>;
    async fn open_sink(&self, dir: &str, name: &str) -> io::Result<OpenedSink>;
    /// Reopens an incomplete file to continue after `keep` bytes. Platforms that cannot (for
    /// example, files behind a content URI) return `Unsupported`, and the transfer restarts.
    async fn open_partial(&self, _path: &str, _keep: u64) -> io::Result<Box<dyn FileSink>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this platform cannot continue a partial file",
        ))
    }
    fn notify(&self, _event: HubEvent) {}
}

/// Plain files on Windows, macOS and Linux.
pub struct DesktopPlatform {
    pub platform: DevicePlatform,
}

#[async_trait]
impl Platform for DesktopPlatform {
    fn device_platform(&self) -> DevicePlatform {
        self.platform
    }
    async fn open_source(&self, file: &PickedFile) -> io::Result<Arc<dyn FileSource>> {
        let source = FsSource::open(Path::new(&file.path), Some(&file.name)).await?;
        Ok(source)
    }
    async fn open_sink(&self, dir: &str, name: &str) -> io::Result<OpenedSink> {
        let (sink, location) = open_sink_in(dir, name).await?;
        Ok(OpenedSink { sink, location })
    }
    async fn open_partial(&self, path: &str, keep: u64) -> io::Result<Box<dyn FileSink>> {
        open_partial_in(path, keep).await
    }
}

pub trait ByteStream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> ByteStream for T {}
pub type BtStream = Pin<Box<dyn ByteStream>>;

pub type BtConnectionHandler = Arc<dyn Fn(BtStream, BluetoothDeviceInfo) + Send + Sync>;
pub type BtFailureHandler = Arc<dyn Fn(String) + Send + Sync>;

/// A Bluetooth Classic (RFCOMM) transport. Implemented per operating system.
#[async_trait]
pub trait BluetoothProvider: Send + Sync {
    async fn paired(&self) -> Result<Vec<BluetoothDeviceInfo>, String>;
    /// Starts accepting connections. `on_failure` reports a later breakdown of the listener.
    async fn listen(
        &self,
        on_connection: BtConnectionHandler,
        on_failure: BtFailureHandler,
    ) -> Result<(), String>;
    async fn stop_listen(&self) -> Result<(), String>;
    async fn connect(&self, address: &str) -> Result<BtStream, String>;
}
