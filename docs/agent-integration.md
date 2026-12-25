# AI Agent Integration (MCP Server, Skills & Plugin)

Fluxion exposes its multi-threaded download engine—HTTP/HTTPS segmented `Range` transfers with dynamic tail work-stealing, lock-free 256 KiB buffered `pwrite` I/O, BitTorrent, FTP, and SFTP—to AI coding and research agents through a native **Model Context Protocol (MCP)** server, portable **Agent Skills**, a **Plugin bundle**, and a zero-setup **`fluxion download` CLI**.

When **Fluxion.app** is open on macOS, tasks started by any agent appear live in the desktop UI (`~/.fluxion/app.sock`). When the desktop app is closed, Fluxion automatically starts and reuses `fluxiond` in the background.

---

## 1. Quick Setup

### Build or Locate the Binaries

Direct macOS bundles (`Fluxion.app`) include `fluxion` and `fluxion-mcp` inside `/Applications/Fluxion.app/Contents/MacOS/`. From source:

```bash
cargo build --release -p fluxion-cli --bins
```

### Install the MCP Server

Print the exact `mcpServers` JSON block for your installation:

```bash
fluxion mcp config
```

Or automatically register Fluxion in your local agent client:

```bash
# Antigravity (~/.gemini/config/mcp_config.json)
fluxion mcp install --client antigravity

# Claude Desktop (~/Library/Application Support/Claude/claude_desktop_config.json)
fluxion mcp install --client claude-desktop

# Cursor (~/.cursor/mcp.json)
fluxion mcp install --client cursor

# Windsurf (~/.codeium/windsurf/mcp_config.json)
fluxion mcp install --client windsurf

# Gemini CLI (~/.gemini/settings.json)
fluxion mcp install --client gemini

# Claude Code CLI
claude mcp add fluxion -- /Applications/Fluxion.app/Contents/MacOS/fluxion mcp
```

For **OpenAI Codex CLI** (`~/.codex/config.toml`):

```toml
[mcp_servers.fluxion]
command = "/Applications/Fluxion.app/Contents/MacOS/fluxion"
args = ["mcp"]
```

### Install the Portable Agent Skill (`fluxion-download`)

The repository ships a universal skill at [`skills/fluxion-download/`](../skills/fluxion-download/SKILL.md) compatible with the open `npx skills` ecosystem, Claude Code, Codex, Cursor, Windsurf, Antigravity, and Gemini CLI:

```bash
# Install via Skills CLI from GitHub or a local checkout
npx skills add ./ --skill fluxion-download -g -y

# Or copy/symlink directly for local agents
ln -s "$(pwd)/skills/fluxion-download" ~/.agents/skills/fluxion-download
```

Inside this repository, [`.agents/skills.json`](../.agents/skills.json) automatically mounts `skills/fluxion-download`. A full multi-agent plugin bundle is also provided under [`plugins/fluxion/`](../plugins/fluxion/plugin.json).

---

## 2. MCP Tools & Resources

### Tools

- **`fluxion_download`**: High-speed multi-threaded single-file download (HTTP/HTTPS `max_connections` 1–128, default 16; BitTorrent `max_connections` 1–512 peers, default 128; 32-way pipelined SFTP; `min_split_size_bytes` default 1 MiB with 256 KiB endgame tail-splitting; custom `headers`; `proxy`; `expected_sha256` verification; configurable `wait` and `wait_timeout_secs`).
- **`fluxion_batch_download`**: Concurrent multi-file high-speed download for dataset shards, release archives, or model weights, returning per-item results and aggregate throughput.
- **`fluxion_wait_task`**: Continue waiting on long-running multi-gigabyte tasks without MCP RPC timeouts.
- **`fluxion_list_tasks`**: Query active, queued, paused, or completed tasks by state and protocol.
- **`fluxion_get_task`**: Inspect redacted task metadata, resolved output file path, and live BitTorrent piece/file progress.
- **`fluxion_control_task`**: `start`, `resume`, `pause`, `stop`, `delete` (with explicit `delete_files`), or dynamically adjust per-task bandwidth (`set_limits`).
- **`fluxion_configure_settings`**: Inspect or update global download/upload limits (`0` clears limits for maximum throughput) and macOS system proxy routing.

### Resources

- `fluxion://status` — Active backend (`desktop_app` vs `daemon`), task counts, and global limits.
- `fluxion://tasks` — Live redacted task summaries.
- `fluxion://settings` — Global transfer settings.

---

## 3. High-Speed Architecture Highlights

1. **Two-Stage Dynamic Work Stealing + Endgame Tail Splitting (HTTP/HTTPS)**: Idle workers split the remaining byte range of the largest in-flight HTTP segment (`>= 2 * min_split_size`), then drop to a **256 KiB endgame split floor** in the final stretch so slow straggler sockets never stall at 99.9%. Workers also target resolved same-origin/uncredentialed `final_url`s directly to avoid `N` redundant redirect round-trips.
2. **Lock-Free Concurrent `pwrite`, 256 KiB Write Coalescing & Non-Blocking Progress**: Each HTTP worker coalesces network chunks into a reusable 256 KiB buffer and flushes via stateless Unix `write_all_at` (`pwrite`); intermediate 300ms SQLite progress updates are coalesced off the network receive loop via a 1-permit backpressure semaphore.
3. **BitTorrent Dual-Stack TCP + uTP, UPnP & Scaled Hashing Pool**: `fluxion-bt` enables both TCP and BEP-29 uTP (`ListenerMode::TcpAndUtp`), UPnP router port forwarding, a 128-peer default (up to 512), a CPU-scaled `pwritev`/SHA-1 thread pool, and event-driven sub-second completion detection without SQLite polling overhead.
4. **SFTP 32-Way Sliding-Window Read Pipelining**: `fluxion-sftp` negotiates a 16 MiB SSH channel window, 256 KiB packet size, `TCP_NODELAY`, `limits@openssh.com`, and keeps 32 concurrent `SSH_FXP_READ` requests in flight via `FuturesOrdered` while appending strictly sequentially to `.fluxionpart` for hole-free crash/pause resume.
5. **macOS Contiguous Preallocation & End-to-End Credential Isolation**: Partial files reserve contiguous APFS extents (`F_PREALLOCATE`), SQLite runs in `WAL` + `synchronous = NORMAL` mode, and sensitive credentials/headers are isolated in macOS Keychain and redacted across all MCP/CLI outputs.
