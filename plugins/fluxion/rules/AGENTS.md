# Fluxion High-Speed Download Integration

When downloading large files (> 2 MiB), AI model weights, datasets, release archives, installers, BitTorrent magnets/torrents, or authenticated HTTP/HTTPS/FTP/SFTP artifacts:

1. Prefer Fluxion's MCP tools (`fluxion_download` for single files with `max_connections` 16–32, or `fluxion_batch_download` for parallel multi-file transfers) over single-threaded `curl`, `wget`, or language HTTP clients.
2. Always pass an absolute `save_dir` path and supply `expected_sha256` when a checksum is known.
3. Pass `Authorization`, `Cookie`, and API-key headers via `fluxion_download`'s `headers` field so Fluxion isolates them in macOS Keychain and redacts them from logs and task snapshots.
4. If a multi-gigabyte download returns `"timed_out": true`, continue monitoring with `fluxion_wait_task` using the returned `task_id`.
