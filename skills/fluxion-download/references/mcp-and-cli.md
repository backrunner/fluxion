# Fluxion MCP & CLI Reference

## Installing Fluxion MCP into Agent Tools

Run `fluxion mcp config` to print the ready-to-paste `"mcpServers"` JSON block for your machine, or use the built-in installer:

```bash
# Auto-install into local agent configurations
fluxion mcp install --client antigravity
fluxion mcp install --client claude-desktop
fluxion mcp install --client cursor
fluxion mcp install --client windsurf
fluxion mcp install --client gemini

# Preview without writing
fluxion mcp install --client cursor --dry-run

# Claude Code CLI
claude mcp add fluxion -- "$(which fluxion)" mcp

# OpenAI Codex CLI (~/.codex/config.toml)
# [mcp_servers.fluxion]
# command = "/Applications/Fluxion.app/Contents/MacOS/fluxion"
# args = ["mcp"]
```

## MCP Tools Summary

| Tool | Purpose | Key Parameters |
| --- | --- | --- |
| `fluxion_download` | High-speed multi-threaded single-file download (HTTP/HTTPS, BT, FTP, SFTP) | `url` (req), `save_dir`, `file_name`, `max_connections` (HTTP 1..128 default 16; BT 1..512 default 128), `min_split_size_bytes` (>=65536, default 1048576), `headers`, `proxy`, `expected_sha256`, `compute_sha256`, `wait` (default true), `wait_timeout_secs` (default 120) |
| `fluxion_batch_download` | Concurrent multi-file high-speed download | `downloads` (req array), `default_save_dir`, `default_max_connections`, `wait`, `wait_timeout_secs` |
| `fluxion_wait_task` | Resume waiting on an active download task | `task_id` (req), `timeout_secs`, `expected_sha256`, `compute_sha256` |
| `fluxion_list_tasks` | List tasks with optional filters | `states`, `kinds` |
| `fluxion_get_task` | Inspect redacted task details, output path, and BT piece/file state | `task_id` (req) |
| `fluxion_control_task` | Lifecycle & live bandwidth control | `task_id` (req), `action` (`start`, `resume`, `pause`, `stop`, `delete`, `set_limits`), `delete_files`, `download_limit_bps`, `upload_limit_bps` |
| `fluxion_configure_settings` | View or patch global transfer limits and system proxy policy | `download_limit_bps` (`0` = unlimited), `upload_limit_bps`, `use_system_proxy` |

## MCP Resources

- `fluxion://status` — Connected backend (`desktop_app` vs `daemon`), active/completed counts, and global speed caps.
- `fluxion://tasks` — Live redacted task list.
- `fluxion://settings` — Current transfer settings.

## CLI Quick Reference

```bash
# One-shot multi-threaded download
fluxion download <URL_OR_MAGNET_OR_TORRENT> \
  --save-dir /abs/path \
  --file-name archive.tar.zst \
  --max-connections 32 \
  --min-split-size 1048576 \
  --header "Authorization: Bearer <TOKEN>" \
  --sha256 <64_HEX_DIGEST> \
  --json

# Background download + later wait
fluxion download <URL> --save-dir /abs/path --max-connections 32 --detach --json
fluxion task wait <TASK_ID> --compute-sha256 --json

# Task & global limit management
fluxion task list --state downloading
fluxion task get <TASK_ID>
fluxion task pause <TASK_ID>
fluxion task resume <TASK_ID>
fluxion settings set --clear-download-limit
```
