# Rust-first rewrite: audit, architecture and status

Tracks [issue #28](https://github.com/vigneshuvn-21ITL133/vshare/issues/28). Last updated 2027-01-01.

## 1. Audit

### Branches (compared with `vshare`)

| Branch | Commits not in `vshare` | Decision |
|---|---|---|
| `feature/rust-rewrite` | 0 (older than `vshare`; its work was merged in PRs #21, #22, #25) | Superseded. Keep until the user approves deletion. |
| `docs/rust-native-rewrite-plan` | 0 | Merged (PR #29). |
| `copilot/vigneshuvn-21itl133fix-connection-refused-issue` | 7 | Review before any cleanup. |
| `fix/desktop-review-issues` | 9 | Review before any cleanup. |
| `fix/pairing-address-virtual-adapters` | 1 | Review before any cleanup. |
| `fix/web-notice` | 1 | Review before any cleanup. |

No branch is deleted or force-pushed by this work.

### What already exists in Rust (`rust/`, on `vshare`)

| Area | Crate / path | State |
|---|---|---|
| Wire protocol, framing, X25519 + HKDF, AES-256-GCM chunks, SHA-256 per file, safe paths, QR payload, sender and receiver state machines | `vshare-protocol` | Implemented. Byte-compatible with `packages/protocol` (Rust<->TS interop tests, both directions). |
| Hub (listen, pair code, offers, history, settings), target parsing, network ranking, file I/O | `vshare-core` | Implemented. Loopback and fake-Bluetooth integration tests. |
| Bluetooth Classic RFCOMM (Windows WinRT) and portable stream pump | `vshare-bluetooth` | Pump tested. WinRT code is **not compiled or run** here (no Windows target). |
| Windows desktop shell (tray, single instance, notifications, dialogs, drag-drop) | `rust/app/src-tauri` | Builds and starts on Linux under Xvfb. Not run on Windows. |
| Shared responsive UI | `rust/ui` | Copy of the desktop UI with a Tauri adapter. |

Verification at last run: `cargo test --workspace --locked` (54 tests), `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all -- --check` all pass; CI runs them.

### Gaps against issue #28

1. No Android build. Tauri 2 Android target is unvalidated (spike below).
2. No real-device evidence on Windows or Android.
3. Resumable transfers (#23) exist in the TypeScript protocol only; the Rust side is unfinished.
4. Crate names in the issue (`vshare-transport`, `vshare-platform`) are not separate crates; transport and platform traits live in `vshare-core`. See section 2.
5. Pairing approval, verification code and pause/resume/cancel exist in the core but have not been exercised through the UI on a phone form factor.
6. Sender progress accounting is unoptimised for very large files (#26).
7. Only `rust/README.md` documents the Rust workspace; no build/release or platform limitations page existed before this document.

## 2. Architecture

### Crate boundaries

```
vshare-protocol   pure: messages, framing, crypto, paths, sender/receiver state machines.
                  No filesystem or sockets of its own beyond traits (FileSource/FileSink, AsyncRead/Write).
vshare-core       orchestration: Hub, Store, fsio, network ranking, target parsing.
                  Defines the Platform and BluetoothProvider traits. Owns the UI snapshot schema.
vshare-bluetooth  BluetoothProvider implementations (Windows WinRT behind feature `winrt`).
rust/app          Tauri shell: commands, events, tray, notifications, dialogs.
rust/ui           React UI, talks only to the IPC contract below.
```

Decision: `vshare-transport` and `vshare-platform` from the plan are **not** split out yet. TCP is a few dozen lines inside `vshare-core`, and the platform surface is two traits. Splitting earlier adds crates without removing duplication. Revisit when the Android shell needs its own `Platform` implementation.

### Wire compatibility

`docs/protocol.md` is the spec. Frame: `length u32 BE | kind u8 | body`; kind 0x01 JSON control, 0x02 chunk. Rust and TypeScript must stay interoperable until the legacy app is removed; the interop tests are the gate.

### IPC contract (UI <-> Rust)

Commands (Tauri `invoke`): `get_snapshot`, `pick_files`, `pick_folder`, `stat_files`, `start_listening`, `stop_listening`, `refresh_pair_code`, `respond_offer`, `send_files`, `transfer_action` (pause/resume/cancel), `update_settings`, `choose_download_dir`, `open_path`, `show_in_folder`, `clear_history`, `bluetooth_paired`, `start_bluetooth`, `stop_bluetooth`, `send_bluetooth`.
Event: `snapshot` (full state, emitted on every change). The snapshot JSON is identical to `apps/desktop/electron/shared.ts`, so the UI is shared with the legacy app.
Rule: the UI never gets a file path from the network; paths come only from native pickers or drag-drop events.

### Error model

`vshare_protocol::Error` (framing, bad message, invalid field, crypto, truncated frame, I/O) is mapped to a user-facing string at the hub boundary. Transfers end in one of: completed, declined, cancelled, error (and `interrupted` once #23 lands). Authentication or integrity failures always abort and delete partial data. There is no plaintext fallback.

### Platform capability matrix

| Capability | Windows (Tauri) | Android (Tauri 2) |
|---|---|---|
| TCP send/receive over Wi-Fi | Implemented, untested on device | Spike needed |
| File select | Native dialog, drag-drop | Spike: Storage Access Framework URIs, not paths |
| Save to chosen folder | Implemented | Spike: SAF or app-scoped storage; `FileSink` must write to a URI |
| QR scan | Not needed (shows QR) | Spike: camera plugin |
| Background receive | Tray, hide on close | Spike: foreground service required; likely needs a Kotlin plugin |
| Notifications | Implemented | Spike: permission on Android 13+ |
| Bluetooth Classic | WinRT code written, unrun | Spike: Kotlin plugin over `BluetoothSocket` |
| Packaging | `tauri build` (MSI/NSIS) | APK/AAB via Android SDK + NDK, signing |

### Android feasibility spike (must pass before building the Android app)

Pass/fail on a real phone, each recorded in `docs/testing/`:

1. Tauri 2 Android app launches with the shared UI.
2. Rust core listens on a TCP port and a Windows build can send a 1 GiB file to it.
3. File picker returns a readable handle and a received file can be saved to a user-chosen location.
4. QR scan returns the pairing payload.
5. Receiving survives screen-off for the duration of a transfer (foreground service).
6. Signed release APK installs and updates.

If 3 or 5 fail, keep `vshare-core` and write the platform layer as a Kotlin plugin, or keep the Expo app as the Android shell with the Rust core behind it. Do not weaken security to pass a check.

## 3. Migration status

| Step (from the plan) | Status |
|---|---|
| Audit | Done (this document) |
| Architecture | Done (this document) |
| Android feasibility spike | **Not started**: needs Android SDK/NDK and a phone |
| Rust core | Done except resume (#23) |
| Windows desktop | Code complete; **not tested on Windows** |
| Android app | Not started |
| CI | Rust fmt, clippy and tests on Linux; no Windows or Android build job yet |
| Real-device evidence | None |
| Cutover | Blocked. The Electron and Expo apps remain the supported release. |

## 4. Acceptance checklist (from #28)

- [ ] Windows and Android send and receive on the same Wi-Fi
- [ ] QR and manual pairing, verification code, approval
- [ ] Pause, resume, cancel, progress, history
- [x] Integrity failure and unsafe paths rejected (tests)
- [x] Rust tests pass in CI
- [ ] Reproducible Windows and Android CI builds
- [ ] Real-device test evidence in `docs/testing/`
- [x] No force-push or deletion of production branches
- [ ] Reviewed cutover PR listing removed legacy code

## 5. Progress on issue #32 (branch `feature/vshare-unified-modernization`)

Verified here (Linux, no Windows or Android device):

| Item | State | Evidence |
|---|---|---|
| Resume interrupted transfers, Rust side | Done in the protocol crate | `tests/resume.rs`: resume skips stored chunks, restart from zero, old peer, tampered prefix fails the hash, other device cannot continue, all-done ends at once |
| Resume: partial files kept on disk, Resume button in the desktop UI | Done. The receiver keeps the incomplete file plus a record, checks it against the new offer, re-hashes it, and expires it after 7 days. The sender offers Resume on the Transfers page (held in memory, lost on restart) | `crates/vshare-core/tests/hub_resume.rs` (3 tests over real TCP with a cut connection), `partial.rs` tests |
| Sender progress accounting | Already O(1) per chunk (total computed once, offsets kept incrementally) | `sender.rs` |
| Bounded chunks in flight | `SenderOptions::window`, clamped to 1..=32 | `any_window_size_delivers_the_same_bytes` |
| Multi-file transfers | Done in the protocol | `delivers_multiple_files_including_empty_and_multi_chunk` |
| Durable queue, retry with backoff | Not started | |
| Folder preview, thumbnails | Not started | |
| TypeScript <-> Rust interop for resume | Not done (existing interop tests still pass) | |
| Shared UI restyle (warm light theme, orange accent, dark theme, responsive bottom nav) | Done for Home, Transfers, History, Settings, offer dialog. Send and Receive pages take the new colors but keep their old layout | screenshots in `docs/design/rust-ui/` |
| Live speed graph | Done from measured progress; empty when nothing is transferring | `throughput.ts` |
| English and Tamil | Done for the pages above (113 keys, checked for parity). Send and Receive pages are still English only. The Tamil text needs review by a native speaker | `i18n.tsx` |
| Language setting saved in Rust | Done, old settings files read as English | `store.rs` tests |

Screenshots were produced with a mocked backend, so the transfers and history shown are sample data, not real activity.

Not done and not possible here: real Windows and Android device tests, Android app, Rust Bluetooth switch-over from the C# bridge, installer and updater, CI builds for Windows and Android, trusted devices, PIN, browser receive links, share-sheet and Explorer integration.
