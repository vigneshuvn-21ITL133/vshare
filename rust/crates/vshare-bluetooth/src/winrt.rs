//! Windows RFCOMM through WinRT. A direct port of the C# bridge in
//! `apps/desktop/bluetooth-bridge`, without the extra process and JSON relay.
//!
//! This file can only run on Windows. It is type-checked on other systems with `--features winrt`.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tokio::runtime::Handle;
use vshare_core::platform::{BtConnectionHandler, BtFailureHandler};
use vshare_core::{BluetoothDeviceInfo, BluetoothProvider, BtStream};
use windows::core::{Interface, GUID};
use windows::Devices::Bluetooth::Rfcomm::{RfcommServiceId, RfcommServiceProvider};
use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothDevice, BluetoothMajorClass};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Foundation::{IClosable, TypedEventHandler};
use windows::Networking::Sockets::{
    SocketProtectionLevel, StreamSocket, StreamSocketListener,
    StreamSocketListenerConnectionReceivedEventArgs,
};
use windows::Storage::Streams::{DataReader, DataWriter, InputStreamOptions};

use crate::pump::{bridge, format_address, parse_address};

/// The standard Serial Port Profile. The Android app uses the same UUID.
const SPP_UUID: GUID = GUID::from_u128(0x00001101_0000_1000_8000_00805F9B34FB);

fn text(error: windows::core::Error) -> String {
    let message = error.message();
    if message.is_empty() {
        format!("Windows error {:#x}", error.code().0)
    } else {
        message
    }
}

fn io_error(error: windows::core::Error) -> io::Error {
    io::Error::other(text(error))
}

/// Closes a WinRT object the way C# `Dispose` does.
fn close<T: Interface>(object: &T) {
    let _ = object
        .cast::<IClosable>()
        .and_then(|closable| closable.Close());
}

fn service_id() -> windows::core::Result<RfcommServiceId> {
    RfcommServiceId::FromUuid(SPP_UUID)
}

struct Listening {
    provider: RfcommServiceProvider,
    listener: StreamSocketListener,
    token: i64,
}

#[derive(Default)]
pub struct WindowsBluetooth {
    listening: Mutex<Option<Listening>>,
    /// One connection at a time. A second phone is turned away.
    busy: Arc<AtomicBool>,
}

impl WindowsBluetooth {
    pub fn new() -> Self {
        Self::default()
    }
}

/// Wraps an open socket as an async stream. `busy` is cleared when the connection ends.
fn stream_for(
    socket: StreamSocket,
    handle: Handle,
    busy: Arc<AtomicBool>,
) -> Result<BtStream, String> {
    let input = socket.InputStream().map_err(text)?;
    let output = socket.OutputStream().map_err(text)?;
    let reader = DataReader::CreateDataReader(&input).map_err(text)?;
    reader
        .SetInputStreamOptions(InputStreamOptions::Partial)
        .map_err(text)?;
    let writer = DataWriter::CreateDataWriter(&output).map_err(text)?;

    let read = move |buffer: &mut [u8]| -> io::Result<usize> {
        let loaded = reader
            .LoadAsync(buffer.len() as u32)
            .map_err(io_error)?
            .join()
            .map_err(io_error)? as usize;
        if loaded == 0 {
            return Ok(0);
        }
        reader.ReadBytes(&mut buffer[..loaded]).map_err(io_error)?;
        Ok(loaded)
    };
    let write = move |data: &[u8]| -> io::Result<()> {
        writer.WriteBytes(data).map_err(io_error)?;
        writer
            .StoreAsync()
            .map_err(io_error)?
            .join()
            .map_err(io_error)?;
        writer
            .FlushAsync()
            .map_err(io_error)?
            .join()
            .map_err(io_error)?;
        Ok(())
    };
    let close_socket = move || close(&socket);
    busy.store(true, Ordering::SeqCst);
    Ok(bridge(handle, read, write, close_socket, move || {
        busy.store(false, Ordering::SeqCst)
    }))
}

fn paired_blocking() -> windows::core::Result<Vec<BluetoothDeviceInfo>> {
    let selector = BluetoothDevice::GetDeviceSelectorFromPairingState(true)?;
    let infos = DeviceInformation::FindAllAsyncAqsFilter(&selector)?.join()?;
    let mut found = Vec::new();
    for info in infos {
        let Ok(id) = info.Id() else { continue };
        let Ok(device) = BluetoothDevice::FromIdAsync(&id).and_then(|operation| operation.join())
        else {
            continue; // a device that cannot be opened is left out
        };
        // Only phones are useful targets. Earbuds, keyboards and car kits are left out.
        let is_phone = device
            .ClassOfDevice()
            .and_then(|class| class.MajorClass())
            .map(|major| major == BluetoothMajorClass::Phone)
            .unwrap_or(false);
        if is_phone {
            if let Ok(address) = device.BluetoothAddress() {
                found.push(BluetoothDeviceInfo {
                    name: device
                        .Name()
                        .map(|name| name.to_string())
                        .unwrap_or_default(),
                    address: format_address(address),
                });
            }
        }
    }
    Ok(found)
}

fn connect_blocking(address: &str) -> Result<StreamSocket, String> {
    let device = BluetoothDevice::FromBluetoothAddressAsync(parse_address(address)?)
        .and_then(|operation| operation.join())
        .map_err(text)?;
    let services = device
        .GetRfcommServicesForIdWithCacheModeAsync(
            &service_id().map_err(text)?,
            BluetoothCacheMode::Uncached,
        )
        .and_then(|operation| operation.join())
        .map_err(text)?;
    let list = services.Services().map_err(text)?;
    if list.Size().map_err(text)? == 0 {
        return Err("The phone is not offering V_share. Open V_share on the phone and turn on Receive over Bluetooth.".into());
    }
    let service = list.GetAt(0).map_err(text)?;
    let socket = StreamSocket::new().map_err(text)?;
    socket
        .ConnectWithProtectionLevelAsync(
            &service.ConnectionHostName().map_err(text)?,
            &service.ConnectionServiceName().map_err(text)?,
            SocketProtectionLevel::BluetoothEncryptionAllowNullAuthentication,
        )
        .and_then(|operation| operation.join())
        .map_err(text)?;
    Ok(socket)
}

fn peer_of(socket: &StreamSocket) -> BluetoothDeviceInfo {
    let lookup = || -> windows::core::Result<BluetoothDeviceInfo> {
        let host = socket.Information()?.RemoteHostName()?;
        let device = BluetoothDevice::FromHostNameAsync(&host)?.join()?;
        Ok(BluetoothDeviceInfo {
            name: device.Name()?.to_string(),
            address: format_address(device.BluetoothAddress()?),
        })
    };
    // The name is optional. The transfer still works without it.
    lookup().unwrap_or(BluetoothDeviceInfo {
        name: String::new(),
        address: String::new(),
    })
}

#[async_trait]
impl BluetoothProvider for WindowsBluetooth {
    async fn paired(&self) -> Result<Vec<BluetoothDeviceInfo>, String> {
        tokio::task::spawn_blocking(|| paired_blocking().map_err(text))
            .await
            .map_err(|e| e.to_string())?
    }

    async fn listen(
        &self,
        on_connection: BtConnectionHandler,
        on_failure: BtFailureHandler,
    ) -> Result<(), String> {
        if self.listening.lock().expect("listening lock").is_some() {
            return Ok(());
        }
        let handle = Handle::current();
        let busy = self.busy.clone();
        let started = tokio::task::spawn_blocking(move || -> Result<Listening, String> {
            let provider = RfcommServiceProvider::CreateAsync(&service_id().map_err(text)?)
                .and_then(|operation| operation.join())
                .map_err(text)?;
            let listener = StreamSocketListener::new().map_err(text)?;
            let failure = on_failure.clone();
            let token = listener
                .ConnectionReceived(&TypedEventHandler::<
                    StreamSocketListener,
                    StreamSocketListenerConnectionReceivedEventArgs,
                >::new(move |_, args| {
                    let Some(args) = args.as_ref() else {
                        return Ok(());
                    };
                    let socket = args.Socket()?;
                    if busy.swap(true, Ordering::SeqCst) {
                        close(&socket); // a connection is already open
                        return Ok(());
                    }
                    let peer = peer_of(&socket);
                    match stream_for(socket, handle.clone(), busy.clone()) {
                        Ok(stream) => on_connection(stream, peer),
                        Err(message) => {
                            busy.store(false, Ordering::SeqCst);
                            failure(message);
                        }
                    }
                    Ok(())
                }))
                .map_err(text)?;
            listener
                .BindServiceNameWithProtectionLevelAsync(
                    &provider
                        .ServiceId()
                        .map_err(text)?
                        .AsString()
                        .map_err(text)?,
                    SocketProtectionLevel::BluetoothEncryptionAllowNullAuthentication,
                )
                .and_then(|operation| operation.join())
                .map_err(text)?;
            provider
                .StartAdvertisingWithRadioDiscoverability(&listener, true)
                .map_err(text)?;
            Ok(Listening {
                provider,
                listener,
                token,
            })
        })
        .await
        .map_err(|e| e.to_string())??;
        *self.listening.lock().expect("listening lock") = Some(started);
        Ok(())
    }

    async fn stop_listen(&self) -> Result<(), String> {
        let Some(active) = self.listening.lock().expect("listening lock").take() else {
            return Ok(());
        };
        let _ = active.provider.StopAdvertising();
        let _ = active.listener.RemoveConnectionReceived(active.token);
        close(&active.listener);
        Ok(())
    }

    async fn connect(&self, address: &str) -> Result<BtStream, String> {
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err("Already connected to a phone.".into());
        }
        let address = address.to_owned();
        let handle = Handle::current();
        let busy = self.busy.clone();
        let result = tokio::task::spawn_blocking(move || {
            let socket = connect_blocking(&address)?;
            stream_for(socket, handle, busy)
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|inner| inner);
        if result.is_err() {
            self.busy.store(false, Ordering::SeqCst);
        }
        result
    }
}
