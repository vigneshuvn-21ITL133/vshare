//! Bluetooth Classic (RFCOMM) for V_share.
//!
//! The Serial Port Profile UUID `00001101-0000-1000-8000-00805F9B34FB` is used on both ends, so a
//! phone and a PC find each other's V_share service.

pub mod pump;

#[cfg(feature = "winrt")]
mod winrt;
#[cfg(feature = "winrt")]
pub use winrt::WindowsBluetooth;
