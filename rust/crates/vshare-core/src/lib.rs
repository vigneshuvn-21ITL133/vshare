//! V_share transfer core: settings, history, pairing, and the Wi-Fi/Bluetooth transfer hub.

pub mod fsio;
pub mod hub;
pub mod model;
pub mod network;
pub mod partial;
pub mod platform;
pub mod store;
pub mod target;

pub use hub::Hub;
pub use model::*;
pub use platform::{BluetoothProvider, BtStream, DesktopPlatform, HubEvent, OpenedSink, Platform};
pub use store::{new_id, now_ms, Store};
