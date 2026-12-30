# V_share in Rust

A Rust rewrite of V_share's desktop app and transfer engine. It speaks the same wire protocol as the
TypeScript apps, so a Rust PC and the existing Android app work together.

| Part | What it is | Verified here |
|---|---|---|
| `crates/vshare-protocol` | Framing, encryption, sender and receiver | 29 tests, including both-way interop with the TypeScript protocol |
| `crates/vshare-core` | Transfer hub, pairing, settings, history, Wi-Fi | 22 tests, including two hubs over real TCP and a Bluetooth path with an in-memory link |
| `crates/vshare-bluetooth` | Bluetooth byte pump and Windows RFCOMM (WinRT) | Pump tested with the real protocol. The WinRT calls are checked against the `windows` crate bindings but only run on Windows |
| `app/src-tauri` | Tauri 2 desktop app (tray, notifications, dialogs) | Builds and starts on Linux, UI renders |
| `ui` | The existing React screens, with a responsive layout for narrow windows | Type-checks and builds |

Not done: the Android app in Rust. Keep using `apps/mobile` (Expo) on the phone.

## Run on Windows

Install once: [Rust](https://rustup.rs), [Node 22+](https://nodejs.org), Visual Studio Build Tools
("Desktop development with C++"), and WebView2 (already on Windows 11).

```powershell
cd rust\ui
npm install
cd ..\app\src-tauri
npx @tauri-apps/cli@2 dev          # run with live reload
npx @tauri-apps/cli@2 build        # installer in rust\target\release\bundle\nsis
```

## Tests

```bash
pnpm build:protocol                # once, so the TypeScript interop tests can run
cd rust && cargo test --workspace
```
