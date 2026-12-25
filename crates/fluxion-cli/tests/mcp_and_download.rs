use std::sync::Arc;

use fluxion_cli::{
    client::{BackendClient, compute_file_sha256},
    mcp,
};
use fluxion_core::FluxionCore;
use fluxion_http::HttpEngine;
use fluxion_runtime::ipc::{BackendKind, listen, serve_listener};
use fluxion_storage::SqliteTaskStore;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tokio_util::sync::CancellationToken;

fn deterministic_payload(len: usize, seed: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut state = seed;
    for _ in 0..len {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        out.push((state >> 24) as u8);
    }
    out
}

async fn spawn_range_http_server(
    payload: Arc<Vec<u8>>,
    required_auth: Option<&'static str>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind http");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let payload = payload.clone();
            tokio::spawn(async move {
                loop {
                    let mut buf = Vec::new();
                    let mut byte = [0_u8; 1];
                    loop {
                        let Ok(n) = stream.read(&mut byte).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.push(byte[0]);
                        if buf.ends_with(b"\r\n\r\n") || buf.len() > 64 * 1024 {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let mut lines = req.lines();
                    let request_line = lines.next().unwrap_or_default();
                    let method = request_line.split_whitespace().next().unwrap_or_default();

                    let mut range_hdr = None;
                    let mut auth_hdr = None;
                    for line in lines {
                        if let Some((name, val)) = line.split_once(':') {
                            if name.eq_ignore_ascii_case("range") {
                                range_hdr = Some(val.trim().to_string());
                            } else if name.eq_ignore_ascii_case("authorization") {
                                auth_hdr = Some(val.trim().to_string());
                            }
                        }
                    }

                    if let Some(expected_auth) = required_auth
                        && auth_hdr.as_deref() != Some(expected_auth)
                    {
                        let _ = stream
                            .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
                            .await;
                        continue;
                    }

                    let total = payload.len();
                    if method == "HEAD" {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nETag: \"mcp-etag\"\r\nConnection: keep-alive\r\n\r\n"
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        continue;
                    }

                    if let Some(range) = range_hdr {
                        let spec = range.trim_start_matches("bytes=");
                        let (s, e) = spec.split_once('-').unwrap_or(("0", ""));
                        let start: usize = s.parse().unwrap_or(0);
                        let end: usize = if e.is_empty() {
                            total - 1
                        } else {
                            e.parse().unwrap_or(total - 1).min(total - 1)
                        };
                        let slice = &payload[start..=end];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{total}\r\nETag: \"mcp-etag\"\r\nConnection: keep-alive\r\n\r\n",
                            slice.len()
                        );
                        if stream.write_all(head.as_bytes()).await.is_err() {
                            return;
                        }
                        if stream.write_all(slice).await.is_err() {
                            return;
                        }
                    } else {
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nETag: \"mcp-etag\"\r\nConnection: keep-alive\r\n\r\n"
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(&payload).await;
                    }
                }
            });
        }
    });
    format!("http://{addr}/artifact.bin")
}

async fn spawn_test_ipc_backend(
    dir: &std::path::Path,
) -> (
    BackendClient,
    CancellationToken,
    tokio::task::JoinHandle<()>,
) {
    let store = Arc::new(
        SqliteTaskStore::connect(dir.join("mcp.sqlite"))
            .await
            .expect("sqlite store"),
    );
    let core = Arc::new(FluxionCore::new(
        store,
        vec![Arc::new(HttpEngine::new().expect("http engine"))],
    ));
    core.initialize().await.expect("core init");

    let socket_path = dir.join("fluxion-test.sock");
    let listener = listen(socket_path.clone()).await.expect("bind ipc");
    let shutdown = CancellationToken::new();
    let token = shutdown.clone();
    let server = tokio::spawn(async move {
        let _ = serve_listener(listener, core, BackendKind::Daemon, Some(token), None).await;
    });

    let client = BackendClient::new(
        Some(socket_path),
        Some(dir.to_path_buf()),
        Some(dir.join("test.pid")),
        false,
    );
    (client, shutdown, server)
}

async fn rpc_call(
    writer: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>,
    reader: &mut BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    });
    writer
        .write_all(format!("{}\n", serde_json::to_string(&req).unwrap()).as_bytes())
        .await
        .unwrap();
    writer.flush().await.unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    serde_json::from_str(&line).expect("valid json-rpc response")
}

#[tokio::test]
async fn mcp_server_executes_multithreaded_download_verifies_sha256_and_redacts_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let save_dir = dir.path().join("downloads");
    std::fs::create_dir_all(&save_dir).unwrap();

    let body = Arc::new(deterministic_payload(1024 * 1024, 0xCAFE_BABE));
    let expected_ref = dir.path().join("reference.bin");
    std::fs::write(&expected_ref, body.as_ref()).unwrap();
    let expected_sha256 = compute_file_sha256(&expected_ref).await.unwrap();

    let url = spawn_range_http_server(body.clone(), Some("Bearer ultra-secret-token-123")).await;
    let (backend_client, shutdown, server_handle) = spawn_test_ipc_backend(dir.path()).await;

    let (client_io, server_io) = tokio::io::duplex(256 * 1024);
    let (server_read, server_write) = tokio::io::split(server_io);
    let (client_read, mut client_write) = tokio::io::split(client_io);
    let mut client_reader = BufReader::new(client_read);

    let mcp_task = tokio::spawn(async move {
        mcp::serve_stream(backend_client, BufReader::new(server_read), server_write)
            .await
            .unwrap();
    });

    // 1. Initialize & send notification (notification must produce no reply).
    let init_resp = rpc_call(
        &mut client_write,
        &mut client_reader,
        1,
        "initialize",
        json!({ "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "test-agent", "version": "1.0" } }),
    )
    .await;
    assert_eq!(init_resp["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "fluxion");

    client_write
        .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")
        .await
        .unwrap();

    // 2. List tools and check all 7 tools exist.
    let list_resp = rpc_call(
        &mut client_write,
        &mut client_reader,
        2,
        "tools/list",
        json!({}),
    )
    .await;
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 7);

    // 3. Execute high-speed multi-threaded download with sensitive Authorization header + SHA-256 verification.
    let dl_resp = rpc_call(
        &mut client_write,
        &mut client_reader,
        3,
        "tools/call",
        json!({
            "name": "fluxion_download",
            "arguments": {
                "url": format!("{url}?api_key=query-secret-999"),
                "save_dir": save_dir,
                "file_name": "fast-model.bin",
                "max_connections": 16,
                "min_split_size_bytes": 65536,
                "headers": {
                    "Authorization": "Bearer ultra-secret-token-123",
                    "Cookie": "session=cookie-secret-456"
                },
                "expected_sha256": expected_sha256
            }
        }),
    )
    .await;
    assert_eq!(dl_resp["result"]["isError"], false, "response: {dl_resp}");
    let text = dl_resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(!text.contains("ultra-secret-token-123"));
    assert!(!text.contains("cookie-secret-456"));
    assert!(!text.contains("query-secret-999"));

    let outcome: Value = serde_json::from_str(text).unwrap();
    assert_eq!(outcome["state"], "Completed");
    assert_eq!(outcome["sha256_verified"], true);
    assert_eq!(outcome["sha256"], expected_sha256);
    assert_eq!(outcome["downloaded_bytes"], 1024 * 1024);

    let written = std::fs::read(save_dir.join("fast-model.bin")).unwrap();
    assert_eq!(&written, body.as_ref());

    // 4. Inspect task via fluxion_get_task and ensure secrets remain redacted.
    let task_id = outcome["task_id"].as_str().unwrap();
    let get_resp = rpc_call(
        &mut client_write,
        &mut client_reader,
        4,
        "tools/call",
        json!({
            "name": "fluxion_get_task",
            "arguments": { "task_id": task_id }
        }),
    )
    .await;
    let get_text = get_resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(!get_text.contains("ultra-secret-token-123"));
    assert!(!get_text.contains("cookie-secret-456"));
    assert!(!get_text.contains("query-secret-999"));

    // 5. Read MCP status resource.
    let res_resp = rpc_call(
        &mut client_write,
        &mut client_reader,
        5,
        "resources/read",
        json!({ "uri": "fluxion://status" }),
    )
    .await;
    let status_text = res_resp["result"]["contents"][0]["text"].as_str().unwrap();
    let status_json: Value = serde_json::from_str(status_text).unwrap();
    assert_eq!(status_json["completed_tasks"], 1);

    client_write.shutdown().await.unwrap();
    drop(client_write);
    drop(client_reader);
    mcp_task.await.unwrap();
    shutdown.cancel();
    server_handle.await.unwrap();
}

#[tokio::test]
async fn mcp_batch_download_and_checksum_mismatch_detection() {
    let dir = tempfile::tempdir().unwrap();
    let save_dir = dir.path().join("batch");
    std::fs::create_dir_all(&save_dir).unwrap();

    let payload_a = Arc::new(deterministic_payload(384 * 1024, 111));
    let payload_b = Arc::new(deterministic_payload(512 * 1024, 222));
    let url_a = spawn_range_http_server(payload_a.clone(), None).await;
    let url_b = spawn_range_http_server(payload_b.clone(), None).await;

    let (backend_client, shutdown, server_handle) = spawn_test_ipc_backend(dir.path()).await;
    let (client_io, server_io) = tokio::io::duplex(256 * 1024);
    let (server_read, server_write) = tokio::io::split(server_io);
    let (client_read, mut client_write) = tokio::io::split(client_io);
    let mut client_reader = BufReader::new(client_read);

    let mcp_task = tokio::spawn(async move {
        mcp::serve_stream(backend_client, BufReader::new(server_read), server_write)
            .await
            .unwrap();
    });

    // Batch download 2 files in parallel.
    let batch_resp = rpc_call(
        &mut client_write,
        &mut client_reader,
        1,
        "tools/call",
        json!({
            "name": "fluxion_batch_download",
            "arguments": {
                "default_save_dir": save_dir,
                "default_max_connections": 8,
                "downloads": [
                    { "url": url_a, "file_name": "shard-a.bin", "min_split_size_bytes": 65536, "compute_sha256": true },
                    { "url": url_b, "file_name": "shard-b.bin", "min_split_size_bytes": 65536, "compute_sha256": true }
                ]
            }
        }),
    )
    .await;
    assert_eq!(batch_resp["result"]["isError"], false);
    let summary: Value =
        serde_json::from_str(batch_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(summary["completed"], 2);
    assert_eq!(summary["failed"], 0);
    assert_eq!(
        std::fs::read(save_dir.join("shard-a.bin")).unwrap(),
        *payload_a
    );
    assert_eq!(
        std::fs::read(save_dir.join("shard-b.bin")).unwrap(),
        *payload_b
    );

    // Wrong SHA-256 must flag isError = true.
    let bad_resp = rpc_call(
        &mut client_write,
        &mut client_reader,
        2,
        "tools/call",
        json!({
            "name": "fluxion_download",
            "arguments": {
                "url": url_a,
                "save_dir": save_dir,
                "file_name": "bad-hash.bin",
                "expected_sha256": "0000000000000000000000000000000000000000000000000000000000000000"
            }
        }),
    )
    .await;
    assert_eq!(bad_resp["result"]["isError"], true);
    let bad_text = bad_resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(bad_text.contains("SHA-256 mismatch"));

    client_write.shutdown().await.unwrap();
    drop(client_write);
    drop(client_reader);
    mcp_task.await.unwrap();
    shutdown.cancel();
    server_handle.await.unwrap();
}
