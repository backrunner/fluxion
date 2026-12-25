---
name: fluxion-download
description: >-
  High-speed multi-threaded file download using Fluxion (MCP server or CLI).
  Use whenever downloading large files, AI model weights, datasets, release
  archives, SDK/installer packages, authenticated HTTP/HTTPS resources,
  BitTorrent magnets/.torrent files, or FTP/SFTP transfers where single-threaded
  curl/wget would underutilize bandwidth, stall on slow CDN connections, or lack
  safe resume and checksum verification.
---

# Fluxion High-Speed Multi-Threaded Download

Fluxion saturates high-bandwidth links across all supported protocols:
- **HTTP/HTTPS**: Probes `Range` support, opens up to **128 concurrent segmented connections** (default 16) with lock-free 256 KiB buffered `pwrite` I/O, skips redundant redirect round-trips, and uses two-stage **dynamic work stealing + 256 KiB endgame micro-tail splitting** so slow CDN edges never bottleneck the final megabyte.
- **BitTorrent (`magnet:?` / `.torrent`)**: Dual-stack **TCP + uTP (BEP-29)** transport, automatic **UPnP** router port forwarding, scaled `pwritev` + SHA-1 verification thread pool, and **128 peers** by default (configurable up to 512).
- **SFTP**: 16 MiB SSH channel window + 256 KiB packets + `TCP_NODELAY` + **32-way sliding-window pipelined `SSH_FXP_READ`** (up to 8 MiB simultaneously in flight) while keeping `.fluxionpart` 100% contiguous for safe resume.

When `Fluxion.app` is open on macOS, agent downloads appear live in the desktop UI; otherwise Fluxion automatically starts `fluxiond` in the background.

## 1. Choose the Best Execution Path

### Path A: Fluxion MCP Tools (Preferred when connected)

If `fluxion_download` appears in your available MCP tools, call it directly instead of shelling out to `curl` or `wget`:

- **Single high-speed download**: Call `fluxion_download` with `url`, `save_dir` (absolute path), `max_connections` (`16` default, `24`–`32` for multi-hundred-MB or multi-GB files), and `expected_sha256` whenever an upstream hash is known.
- **Parallel multi-file download**: Call `fluxion_batch_download` with `downloads: [...]` to fetch multiple dataset shards, model weights, or release tarballs simultaneously.
- **Long multi-GB transfers**: If `fluxion_download` returns `"timed_out": true`, the transfer is still running at full speed in Fluxion—call `fluxion_wait_task` with the returned `task_id` until `"state": "Completed"`.
- **Inspect or control tasks**: Use `fluxion_list_tasks`, `fluxion_get_task`, `fluxion_control_task` (`start`, `resume`, `pause`, `stop`, `delete`, `set_limits`), and `fluxion_configure_settings` (`download_limit_bps: 0` clears global throttling).

### Path B: Fluxion CLI / Portable Helper Script

When MCP tools are not mounted in the current session, execute the bundled helper script [fluxion-dl.sh](./scripts/fluxion-dl.sh) (which auto-discovers `fluxion` across `$PATH`, `/Applications/Fluxion.app/Contents/MacOS/fluxion`, `~/.cargo/bin`, and workspace builds) or invoke `fluxion download` directly:

```bash
# Multi-threaded high-speed download (32 connections) with JSON output & SHA-256 verification
./scripts/fluxion-dl.sh "https://example.com/model-weights.safetensors" \
  --save-dir "/absolute/output/dir" \
  --max-connections 32 \
  --compute-sha256 \
  --json
```

For multi-GB downloads that might exceed a shell tool timeout, dispatch asynchronously with `--detach` and wait via `fluxion task wait`:

```bash
# 1. Start asynchronously in background daemon / desktop app
./scripts/fluxion-dl.sh "https://example.com/huge-dataset.tar.zst" \
  --save-dir "/absolute/output/dir" \
  --max-connections 32 \
  --detach \
  --json

# 2. Wait on the returned task_id
fluxion task wait <TASK_ID> --timeout-secs 300 --compute-sha256 --json
```

## 2. Bandwidth Tuning Guidelines

| Scenario | Recommended Settings |
| --- | --- |
| Medium HTTP artifacts (2 MiB – 200 MiB) | `max_connections: 16` (default), `min_split_size: 1048576` (1 MiB) |
| Large HTTP files / High-BDP CDN links (200 MiB – 5 GiB) | `max_connections: 32`–`64`, `min_split_size: 1048576` |
| Extreme transoceanic / 10GbE HTTP transfers (> 5 GiB) | `max_connections: 64`–`128`, `min_split_size: 1048576` |
| BitTorrent swarms (`magnet:?` / `.torrent`) | `max_connections: 128` (default) up to `256`–`512` for large public swarms |
| SFTP high-latency WAN servers | Automatic 32-way read pipelining + 16 MiB SSH window (`sftp://...`) |
| Many medium shards (e.g. 4–32 files) | `fluxion_batch_download` with `default_max_connections: 8`–`16` |
| Rate-limited origin returning HTTP 429 | Reduce `max_connections` to `4`–`8` (Fluxion automatically retries 429/5xx with exponential backoff) |
| Global speed cap check | Ensure global download limit is unlimited (`fluxion settings set --clear-download-limit` or `fluxion_configure_settings` with `download_limit_bps: 0`) |

## 3. Security & Verification Rules

1. **Always use absolute `save_dir` paths** so destinations never depend on ambient working directories.
2. **Pass credentials via Fluxion headers/options**: Pass `Authorization`, `Cookie`, or API-key headers via `headers` (MCP) or `--header "Authorization: Bearer ..."` (CLI). Fluxion automatically isolates sensitive headers and signed URL tokens into macOS Keychain and redacts them from task metadata and JSON outputs. Never echo raw tokens into logs.
3. **Verify file integrity**: Pass `expected_sha256` / `--sha256 <hex>` whenever a release checksum is published, and confirm `"state": "Completed"` (and `"sha256_verified": true`) before consuming the downloaded artifact.

## Detailed Reference

For full MCP tool schemas, CLI subcommands, and one-command MCP installation across Claude Code, Cursor, Codex, Antigravity, Windsurf, and Gemini CLI, read [references/mcp-and-cli.md](./references/mcp-and-cli.md).
