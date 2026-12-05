use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::commands::{dispatch_rpc_command, AppState};

#[derive(Debug, Deserialize)]
struct RpcEnvelope {
    cmd: String,
    #[serde(default)]
    args: Value,
}

/// Starts a loopback-only (`127.0.0.1:14215`) JSON-RPC bridge so Vite dev preview
/// (`http://localhost:1420`) can communicate with the exact same Rust backend when opened
/// outside the Tauri WebView2 shell.
pub fn spawn_loopback_bridge(state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        let Ok(listener) = TcpListener::bind("127.0.0.1:14215").await else {
            tracing::warn!("Loopback RPC bridge port 127.0.0.1:14215 already in use");
            return;
        };
        tracing::info!("PhyDS loopback RPC bridge listening on http://127.0.0.1:14215/rpc");

        loop {
            let Ok((stream, _peer)) = listener.accept().await else {
                break;
            };
            let st = state.clone();
            tokio::spawn(async move {
                let _ = handle_http_connection(stream, st).await;
            });
        }
    });
}

async fn handle_http_connection(mut stream: TcpStream, state: Arc<AppState>) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];

    let header_end = loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_subsequence(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 10 * 1024 * 1024 {
            return write_json_response(&mut stream, 413, &json!({ "message": "Payload too large" })).await;
        }
    };

    let header_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = header_str.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    if method.eq_ignore_ascii_case("OPTIONS") {
        return write_json_response(&mut stream, 200, &json!({ "ok": true })).await;
    }

    if !method.eq_ignore_ascii_case("POST") || (!path.starts_with("/rpc") && !path.starts_with("/__phyds_rpc")) {
        return write_json_response(&mut stream, 404, &json!({ "message": "Not found" })).await;
    }

    let mut content_length = 0usize;
    let mut origin_header: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "content-length" {
                content_length = val.parse::<usize>().unwrap_or(0);
            } else if key == "origin" {
                origin_header = Some(val.to_ascii_lowercase());
            }
        }
    }

    // Reject cross-origin requests from arbitrary websites
    if let Some(ref origin) = origin_header {
        let allowed = origin.starts_with("http://localhost:")
            || origin.starts_with("http://127.0.0.1:")
            || origin.starts_with("tauri://")
            || origin.starts_with("http://tauri.localhost")
            || origin.starts_with("https://tauri.localhost");
        if !allowed {
            return write_json_response(
                &mut stream,
                403,
                &json!({ "category": "permission_denied", "message": "Origin not permitted" }),
            )
            .await;
        }
    }

    while buf.len() < header_end + content_length {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }

    let body_slice = &buf[header_end..buf.len().min(header_end + content_length)];
    let envelope: RpcEnvelope = match serde_json::from_slice(body_slice) {
        Ok(env) => env,
        Err(e) => {
            return write_json_response(
                &mut stream,
                400,
                &json!({ "category": "validation_error", "message": format!("Invalid RPC JSON: {}", e) }),
            )
            .await;
        }
    };

    match dispatch_rpc_command(&state, &envelope.cmd, envelope.args).await {
        Ok(val) => write_json_response(&mut stream, 200, &val).await,
        Err(app_err) => {
            let payload = serde_json::to_value(&app_err)
                .unwrap_or_else(|_| json!({ "message": app_err.message }));
            write_json_response(&mut stream, 400, &payload).await
        }
    }
}

async fn write_json_response(
    stream: &mut TcpStream,
    status: u16,
    body: &Value,
) -> std::io::Result<()> {
    let status_text = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let header = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: http://localhost:1420\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\nConnection: close\r\n\r\n",
        status,
        status_text,
        bytes.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(&bytes).await?;
    stream.flush().await
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
