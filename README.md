# V_share

**V_share** is a local-network file-transfer application for Windows and Android. The project is moving toward a **Rust-first architecture** with a shared Rust transfer/security core and native-capable desktop and mobile app shells.

> **Rewrite status:** planning and architecture validation. The existing TypeScript/Electron/React Native application remains the current implementation. The Rust rewrite is not yet feature-complete and must not be treated as a production replacement.

## Project direction

The goal is to maintain one reliable transfer engine across Windows and Android while reducing duplicated networking, protocol, security, and file-transfer logic.

### Target technology

| Layer | Direction |
|---|---|
| Shared application core | Rust |
| Protocol and transport | Rust crates in a Cargo workspace |
| Desktop | Tauri 2 + Rust (Windows) |
| Android | Tauri 2 Android target, subject to a capability-validation spike |
| UI | Shared responsive UI where practical, with small platform-specific adapters |
| Tests | Rust unit, integration, protocol compatibility, and platform build tests |

Tauri 2 is the current candidate for both app shells. Before adopting it for the complete Android application, validate TCP networking, file selection and saving, QR scanning, app lifecycle/background behavior, notifications, and Android packaging. If a platform capability is not reliable, retain the shared Rust core and document a suitable platform adapter rather than forcing an unsuitable implementation.

## Core requirements

The rewrite must preserve the existing product's essential behaviour:

- Send and receive files between Windows and Android over the same local Wi-Fi network.
- Pair by QR code or manual IP address and port.
- Use authenticated key exchange and a matching verification code.
- Require explicit receiver approval before accepting a transfer.
- Encrypt transferred data and verify each completed file's integrity.
- Show transfer progress, speed, and status.
- Support pause, resume, and cancel where the platform and transport permit it.
- Provide transfer history and configurable receive locations.
- Reject unsafe file names and destination paths.
- Work without cloud accounts or a hosted transfer service.

Security behaviour must be reviewed and tested during migration. Do not silently weaken encryption, pairing, receiver approval, or path validation to make a platform build pass.

## Planned Rust workspace

The exact crate boundaries will be finalized in the architecture issue. The intended separation is:

```text
V_share/
├── rust/
│   ├── crates/
│   │   ├── vshare-protocol/   # Wire messages, framing, versioning
│   │   ├── vshare-core/       # Pairing and transfer orchestration
│   │   ├── vshare-transport/  # TCP and transport abstractions
│   │   ├── vshare-platform/   # Platform file/network integrations
│   │   └── vshare-bluetooth/  # Optional Bluetooth transport
│   └── app/
│       └── src-tauri/         # Tauri application shell
├── apps/                      # Existing app(s) during migration
├── docs/
│   ├── architecture/          # Target architecture and decisions
│   ├── protocol.md            # Protocol specification
│   └── testing/               # Device and interoperability evidence
└── README.md
```

This is a target layout, not a claim that every listed crate or feature is already implemented. Reuse and assess the existing Rust work on `feature/rust-rewrite` before creating duplicate crates.

## Migration plan

1. **Audit:** compare the current `vshare` implementation with `feature/rust-rewrite`; identify working code, unique commits, missing features, and security gaps.
2. **Architecture:** document crate ownership, protocol compatibility, UI-to-Rust command contracts, errors, persistence, and platform capabilities.
3. **Feasibility spike:** validate Tauri 2 on Windows and Android for TCP, storage, QR scanning, lifecycle, and packaging.
4. **Rust core:** implement and test protocol framing, pairing, encryption, integrity checks, transfer state machines, and safe file operations.
5. **Desktop app:** deliver Windows send/receive, approval, progress, history, settings, and packaging.
6. **Android app:** deliver Android send/receive, permissions, storage, QR pairing, lifecycle handling, and packaging.
7. **Verification:** add CI, protocol interoperability tests, and real-device test evidence.
8. **Cutover:** replace the legacy implementation only after acceptance criteria pass and a reviewed migration PR is ready.

## Current implementation and branches

The `vshare` branch contains the existing TypeScript-based application and CI. The repository also has a `feature/rust-rewrite` branch containing an early Rust workspace. That branch is a starting point for an audit, not proof that the rewrite is complete.

Do not delete existing branches merely because their names look old. First compare their commits with the production branch, identify unique work, and merge or archive anything valuable. Keep the current app available until the replacement is verified.

## Development and verification

The commands below describe the current TypeScript-era workspace and may change as the Rust migration progresses:

```bash
pnpm install
pnpm test
pnpm typecheck
pnpm build:desktop
pnpm --filter @vshare/mobile typecheck
pnpm --filter @vshare/mobile export:android
```

For the Rust workspace, run commands from the `rust/` directory:

```bash
cargo test --workspace --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

A passing local build is not the same as a real-device test. Record Windows and Android hardware test results separately, including transfer direction, file sizes, network conditions, integrity result, and any lifecycle/background limitations. Update these commands as the migration changes the build system.

## Security and release principles

- No cloud dependency for local transfers.
- No unauthenticated or silent auto-accept.
- No plaintext transfer fallback.
- Validate all incoming protocol messages and file paths.
- Keep secrets and private keys out of logs.
- Keep release builds reproducible and test Windows and Android independently.
- Do not remove the legacy application until the Rust replacement meets the documented acceptance criteria.

## Tracking

Follow the Rust rewrite plan and acceptance criteria in [Issue #28](https://github.com/vigneshuvn-21ITL133/vshare/issues/28).

## License

To be decided before the first public release. Until then, all rights are reserved by the project owner.
