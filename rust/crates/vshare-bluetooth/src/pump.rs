//! Turns a blocking socket (the kind an operating system hands out for Bluetooth) into an async
//! byte stream. Two threads move bytes: one from the socket into the stream, one the other way.
//! The socket itself is described by three closures, so this works for any blocking transport and
//! can be tested on any platform.

use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};
use tokio::runtime::Handle;
use vshare_core::BtStream;

/// Bytes buffered between the socket threads and the async side, in each direction.
const BUFFER: usize = 256 * 1024;
/// Largest read from the socket in one go.
const READ_SIZE: usize = 64 * 1024;

struct Teardown {
    close: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    running: AtomicUsize,
    on_end: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Teardown {
    /// Closes the socket once, whichever thread gets here first. Closing unblocks the other thread.
    fn close_now(&self) {
        if let Some(close) = self.close.lock().expect("teardown lock").take() {
            close();
        }
    }

    fn thread_finished(&self) {
        self.close_now();
        if self.running.fetch_sub(1, Ordering::SeqCst) == 1 {
            if let Some(on_end) = self.on_end.lock().expect("teardown lock").take() {
                on_end();
            }
        }
    }
}

/// `read` returns 0 at end of stream. `close` must make a blocked `read` or `write` return.
/// `on_end` runs once, after both directions have stopped.
pub fn bridge<R, W, C, E>(
    handle: Handle,
    mut read: R,
    mut write: W,
    close: C,
    on_end: E,
) -> BtStream
where
    R: FnMut(&mut [u8]) -> io::Result<usize> + Send + 'static,
    W: FnMut(&[u8]) -> io::Result<()> + Send + 'static,
    C: FnOnce() + Send + 'static,
    E: FnOnce() + Send + 'static,
{
    let (app_rx, mut pump_rx) = duplex(BUFFER); // socket -> app
    let (app_tx, mut pump_tx) = duplex(BUFFER); // app -> socket
    let teardown = Arc::new(Teardown {
        close: Mutex::new(Some(Box::new(close))),
        running: AtomicUsize::new(2),
        on_end: Mutex::new(Some(Box::new(on_end))),
    });

    let reader_handle = handle.clone();
    let reader_teardown = teardown.clone();
    thread::Builder::new()
        .name("vshare-bt-read".into())
        .spawn(move || {
            let mut buffer = vec![0u8; READ_SIZE];
            loop {
                match read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if reader_handle
                            .block_on(pump_rx.write_all(&buffer[..n]))
                            .is_err()
                        {
                            break; // the app dropped its end
                        }
                    }
                }
            }
            drop(pump_rx); // the app sees end of stream
            reader_teardown.thread_finished();
        })
        .expect("spawn bluetooth reader");

    let writer_teardown = teardown;
    thread::Builder::new()
        .name("vshare-bt-write".into())
        .spawn(move || {
            let mut buffer = vec![0u8; READ_SIZE];
            loop {
                match handle.block_on(pump_tx.read(&mut buffer)) {
                    Ok(0) | Err(_) => break, // the app is done writing
                    Ok(n) => {
                        if write(&buffer[..n]).is_err() {
                            break;
                        }
                    }
                }
            }
            writer_teardown.thread_finished();
        })
        .expect("spawn bluetooth writer");

    Box::pin(tokio::io::join(app_rx, app_tx))
}

pub fn format_address(address: u64) -> String {
    (0..6)
        .map(|i| format!("{:02X}", (address >> (8 * (5 - i))) & 0xFF))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn parse_address(text: &str) -> Result<u64, String> {
    let hex: String = text.chars().filter(|c| *c != ':' && *c != '-').collect();
    if hex.len() != 12 {
        return Err(format!("Not a Bluetooth address: {text}"));
    }
    u64::from_str_radix(&hex, 16).map_err(|_| format!("Not a Bluetooth address: {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_round_trip() {
        let value = parse_address("aa:bb:cc:01:02:03").unwrap();
        assert_eq!(value, 0xAABB_CC01_0203);
        assert_eq!(format_address(value), "AA:BB:CC:01:02:03");
        assert_eq!(parse_address("AA-BB-CC-01-02-03").unwrap(), value);
        for bad in ["", "AA:BB", "GG:BB:CC:01:02:03", "AABBCC0102030"] {
            assert!(parse_address(bad).is_err(), "{bad}");
        }
    }
}
