<div align="center">
  <img src="desktop/assets/app/icon.png" width="136" alt="Fluxion app icon" />

  <h1>Fluxion</h1>

  <p><strong>A native, multi-protocol download manager for macOS.</strong></p>

  <p>
    <img alt="Status: pre-release" src="https://img.shields.io/badge/status-pre--release-D65F3D?style=flat-square" />
    <img alt="Platform: macOS" src="https://img.shields.io/badge/platform-macOS-111212?style=flat-square&logo=apple" />
    <img alt="Rust 1.96" src="https://img.shields.io/badge/Rust-1.96-D65F3D?style=flat-square&logo=rust&logoColor=white" />
    <img alt="GPUI" src="https://img.shields.io/badge/UI-GPUI-D65F3D?style=flat-square" />
    <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-2F9B6A?style=flat-square" /></a>
  </p>
</div>

Fluxion combines a GPU-rendered Rust/GPUI desktop app, a reusable Rust core, and a daemon-backed CLI. It is designed for long-running transfers that need clear state, predictable resume behavior, per-task controls, and local handling of credentials.

> [!IMPORTANT]
> Fluxion is under active development. Storage formats, command-line flags, and protocol behavior may change before the first stable release.

The native interface preserves the sidebar, task list and inspector layout, with
light/dark themes and compact task controls. See [native desktop notes](docs/native-desktop.md).

## Highlights

- HTTP and HTTPS downloads with redirect probing, Range detection, up to 128 concurrent segmented connections (default 16, 1 MiB split floor), dynamic work-stealing + 256 KiB endgame tail-splitting, lock-free 256 KiB buffered `pwrite` I/O, macOS contiguous extent preallocation, resume validators, retries, and single-connection fallback.
- BitTorrent downloads from torrent files and magnet links, with dual-stack TCP + uTP (BEP-29), automatic UPnP port forwarding, 128 default peers (up to 512), file selection, live piece/file state, seeding, share-ratio limits, and trackers.
- FTP and SFTP downloads with 256 KiB buffered partial-file resume; SFTP uses a 16 MiB SSH channel window, 32-way sliding-window read pipelining, and trust-on-first-use host-key verification.
- Global and per-task upload/download limits (with zero-lock fast path when unlimited) plus direct, custom, or system-proxy routing.
- Task lifecycle controls, batch actions, search, filters, a trash workflow, and signed application updates.
- English, Simplified Chinese, Japanese, and Korean interface languages.
- A daemon-backed CLI (`fluxion download`, `fluxion task`), native **Model Context Protocol (MCP)** server (`fluxion mcp` / `fluxion-mcp`), and portable **Agent Skills & Plugin** ([agent integration guide](docs/agent-integration.md)) that sync live with a running `Fluxion.app` or auto-start `fluxiond`.
- A Chromium browser extension with size-based HTTP capture and local credential inheritance.

## Protocol Status

| Protocol | Status | Current behavior |
| --- | --- | --- |
| HTTP / HTTPS | Available | Segmented downloads, resume, retry, redirect and Range probing, custom headers |
| BitTorrent | Available | Torrent and magnet input, file selection, DHT/trackers, seeding and rate limits |
| FTP | Available | Passive or active mode, partial-file resume, anonymous or credentialed access |
| SFTP | Available | Password or private-key authentication, resume, TOFU host-key checks |
| FTPS | Not yet supported | The task model is reserved, but the engine intentionally rejects FTPS today |
| Browser capture | Unpacked extension | Chrome/Edge HTTP handoff, configurable size threshold, request credential inheritance; [setup](docs/browser-extension.md) |

## Architecture

```mermaid
flowchart LR
    App["Native GPUI desktop UI"] --> Bridge["Rust commands + bounded event channel"]
    CLI["fluxion CLI + daemon"] --> Core["Fluxion Core"]
    Bridge --> Core
    Core --> HTTP["HTTP engine"]
    Core --> BT["BitTorrent engine"]
    Core --> FTP["FTP engine"]
    Core --> SFTP["SFTP engine"]
    Core --> Storage["SQLite task store"]
    Storage --> Keychain["macOS Keychain"]
    Core --> Events["Event bus + rate limiters"]
```

The workspace keeps protocol engines and platform concerns separate:

| Crate | Responsibility |
| --- | --- |
| `fluxion-core` | Task model, lifecycle, scheduler, events, limits, redaction, shared abstractions |
| `fluxion-http` | HTTP probing, segmentation, retries, resume, and positioned writes |
| `fluxion-bt` | BitTorrent integration through `librqbit` |
| `fluxion-ftp` / `fluxion-sftp` | FTP and SFTP transfer engines |
| `fluxion-storage` | SQLite persistence and secret-reference handling |
| `fluxion-platform` | Keychain and operating-system services |
| `fluxion-runtime` | Production assembly of Core, storage, and engines |
| `fluxion-browser` | Native Messaging host, strict browser DTOs, private App bridge |
| `desktop/native/backend.rs` | Native App/Core commands, redacted snapshots, event delivery, live App IPC |
| `fluxion-cli` | High-speed `download` CLI, daemon, Unix-socket IPC, native stdio MCP server, and diagnostics |

## Development

### Requirements

- macOS with Xcode Command Line Tools
- Rust `1.96.0`
- Python 3 for macOS app bundling; Node.js for release tooling and browser extension tests

### Desktop app

```bash
cargo run -p fluxion-app
```

Build a standalone native app (all icons and translations are embedded):

```bash
python3 scripts/bundle-macos.py --release
open target/native/release/bundle/Fluxion.app
```

For isolated manual testing, `python3 scripts/bundle-macos.py --preview` creates
`target/native/debug/bundle/Fluxion Preview.app` with a separate application identity
and `/tmp/fluxion-gpui-ui-check` data directory. No browser, dev server or JavaScript
runtime is used by the desktop app.

### CLI, daemon, and AI Agent MCP / Skills

```bash
cargo build -p fluxion-cli --bins

# One-shot multi-threaded high-speed download (auto-connects to Fluxion.app or auto-starts fluxiond)
./target/debug/fluxion download \
  https://example.com/archive.zip \
  --save-dir "$HOME/Downloads" \
  --max-connections 32 \
  --compute-sha256 \
  --json

# Print or install the native MCP server for Claude, Cursor, Codex, Antigravity, Windsurf, or Gemini CLI
./target/debug/fluxion mcp config
./target/debug/fluxion mcp install --client antigravity
```

Portable agent skills live under [`skills/fluxion-download/`](skills/fluxion-download/SKILL.md) and the multi-agent plugin bundle lives under [`plugins/fluxion/`](plugins/fluxion/plugin.json). See [docs/agent-integration.md](docs/agent-integration.md) and explore the full command surface with `fluxion --help`.

### Verification

```bash
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo test --workspace

cargo test -p fluxion-app

node --test scripts/release/*.test.mjs
node --test browser-extension/*.test.mjs
python3 -m unittest discover -s scripts/release -p 'test_*.py'
```

## Security And Privacy

Fluxion is local-first. The desktop creation flow separates sensitive request headers and transfer credentials from ordinary task metadata; production storage keeps secret payloads in macOS Keychain and persists only references in SQLite. Task details and diagnostic exports are redacted, inferred filenames are sanitized, and App file operations verify that resolved paths remain inside the selected download directory.

Please review [SECURITY.md](SECURITY.md) before reporting a vulnerability. Do not include live credentials, private tracker URLs, signed download URLs, or private keys in a public issue.

## Releases

The release workflow builds a signed universal macOS app and DMG, generates signed native updater archives, and publishes immutable versioned files before advancing a channel manifest. Maintainer setup and tag conventions are documented in [docs/releasing.md](docs/releasing.md).

The separate Mac App Store build enables App Sandbox, persists user-selected file
access, and excludes direct updates and browser-host registration. Build locally
with `python3 scripts/bundle-macos.py --distribution app-store`, then verify with
`python3 scripts/check-app-store.py target/native/debug/app-store/Fluxion.app`.
This ad-hoc validation build is not a submission artifact. See
[store readiness and remaining gates](docs/app-store/readiness.md).

BitTorrent IP/client/Peer ID rules now apply to actual inbound/outbound peer
connections and magnet metadata through a narrowly documented librqbit source
patch. Client identity remains self-reported. Rapid-disconnect blocking and FTPS
are intentionally unsupported; restrictive rules are never silently discarded.

The [official website](https://fluxion.alkinum.com) is a customized bilingual
svedocs site. See [website setup and deployment](website/README.md). The OnFire
support adapter is reserved and disabled until the user requests its setup.

## Contributing

Focused issues and pull requests are welcome. Keep changes scoped to the relevant crate or App boundary, add tests proportional to the behavior changed, and run the verification commands above before submitting.

## License

Fluxion is licensed under the [Apache License 2.0](LICENSE).
