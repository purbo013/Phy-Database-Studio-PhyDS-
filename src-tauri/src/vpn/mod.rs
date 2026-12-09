use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::error::{AppError, AppResult, ErrorCategory};
use crate::models::{VpnConfig, VpnProvider};
use crate::security::{redact_sensitive, validate_safe_file_path};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Default)]
pub struct VpnSecrets {
    pub secret: Option<String>,
    pub config_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnTestResult {
    pub connected: bool,
    pub provider: VpnProvider,
    pub endpoint: String,
    pub local_port: Option<u16>,
    pub latency_ms: u64,
    pub summary: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnToolStatus {
    pub name: String,
    pub available: bool,
    pub path: Option<String>,
    pub hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnToolsDetection {
    pub wireproxy: VpnToolStatus,
    pub tailscaled: VpnToolStatus,
    pub tailscale: VpnToolStatus,
    pub openvpn: VpnToolStatus,
    pub docker: VpnToolStatus,
}

#[derive(Debug)]
struct VpnCleanup {
    child: Option<Child>,
    docker_container: Option<String>,
    docker_bin: Option<String>,
    temp_dir: Option<PathBuf>,
}

impl VpnCleanup {
    fn execute(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(container) = self.docker_container.take() {
            let bin = self
                .docker_bin
                .clone()
                .unwrap_or_else(|| "docker".to_string());
            let mut cmd = Command::new(bin);
            cmd.args(["rm", "-f", &container])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(windows)]
            cmd.creation_flags(CREATE_NO_WINDOW);
            let _ = cmd.status();
        }
        if let Some(dir) = self.temp_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

pub struct ActiveVpnTunnel {
    pub provider: VpnProvider,
    pub local_port: u16,
    pub endpoint_summary: String,
    cancel: CancellationToken,
    cleanup: Arc<Mutex<Option<VpnCleanup>>>,
}

impl ActiveVpnTunnel {
    pub fn close(&self) {
        self.cancel.cancel();
        if let Ok(mut guard) = self.cleanup.lock() {
            if let Some(mut c) = guard.take() {
                c.execute();
            }
        }
    }
}

impl Drop for ActiveVpnTunnel {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Debug, Clone)]
pub struct ParsedWireGuardConf {
    pub address: String,
    pub endpoint: String,
    pub allowed_ips: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedOpenVpnConf {
    pub remotes: Vec<String>,
    pub requires_user_pass: bool,
    pub warnings: Vec<String>,
}

pub fn parse_wireguard_conf(raw: &str) -> AppResult<ParsedWireGuardConf> {
    let mut section = String::new();
    let mut has_private_key = false;
    let mut address = String::new();
    let mut has_public_key = false;
    let mut endpoint = String::new();
    let mut allowed_ips = String::new();
    let mut warnings = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed[1..trimmed.len() - 1].trim().to_lowercase();
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim().to_lowercase();
        let val = v.trim();
        match (section.as_str(), key.as_str()) {
            ("interface", "privatekey") => {
                if !val.is_empty() {
                    has_private_key = true;
                }
            }
            ("interface", "address") => {
                address = val.to_string();
            }
            ("interface", "postup") | ("interface", "postdown") => {
                warnings.push(
                    "PostUp/PostDown hooks are ignored in userspace mode so OS routing stays untouched."
                        .to_string(),
                );
            }
            ("peer", "publickey") => {
                if !val.is_empty() {
                    has_public_key = true;
                }
            }
            ("peer", "endpoint") => {
                endpoint = val.to_string();
            }
            ("peer", "allowedips") => {
                allowed_ips = val.to_string();
            }
            _ => {}
        }
    }

    if !has_private_key {
        return Err(AppError::validation(
            "Invalid WireGuard config: missing PrivateKey in [Interface].",
        ));
    }
    if address.is_empty() {
        return Err(AppError::validation(
            "Invalid WireGuard config: missing Address in [Interface].",
        ));
    }
    if !has_public_key {
        return Err(AppError::validation(
            "Invalid WireGuard config: missing PublicKey in [Peer].",
        ));
    }
    if endpoint.is_empty() {
        return Err(AppError::validation(
            "Invalid WireGuard config: missing Endpoint in [Peer].",
        ));
    }
    if allowed_ips.is_empty() {
        warnings.push("AllowedIPs not specified in [Peer]; defaulting to 0.0.0.0/0.".to_string());
    }

    Ok(ParsedWireGuardConf {
        address,
        endpoint,
        allowed_ips,
        warnings,
    })
}

pub fn parse_openvpn_conf(raw: &str) -> AppResult<ParsedOpenVpnConf> {
    let mut remotes = Vec::new();
    let mut requires_user_pass = false;
    let mut warnings = Vec::new();
    let mut in_inline_block = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with("</") {
            in_inline_block = false;
            continue;
        }
        if trimmed.starts_with('<') && trimmed.ends_with('>') {
            in_inline_block = true;
            continue;
        }
        if in_inline_block {
            continue;
        }

        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        match parts[0].to_lowercase().as_str() {
            "remote" if parts.len() >= 2 => {
                let port = parts.get(2).copied().unwrap_or("1194");
                remotes.push(format!("{}:{}", parts[1], port));
            }
            "auth-user-pass" => {
                requires_user_pass = true;
            }
            "redirect-gateway" => {
                warnings.push(
                    "Config contains redirect-gateway; isolated container/proxy mode prevents it from altering host OS routes."
                        .to_string(),
                );
            }
            _ => {}
        }
    }

    if remotes.is_empty() {
        return Err(AppError::validation(
            "Invalid OpenVPN config: no 'remote <host> [port]' directive found.",
        ));
    }

    Ok(ParsedOpenVpnConf {
        remotes,
        requires_user_pass,
        warnings,
    })
}

fn find_binary(custom: Option<&str>, names: &[&str]) -> Option<String> {
    if let Some(c) = custom.map(str::trim).filter(|s| !s.is_empty()) {
        if Path::new(c).is_file() {
            return Some(c.to_string());
        }
    }

    // Check alongside current executable (for bundled sidecars)
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate.to_string_lossy().to_string());
                }
                #[cfg(windows)]
                {
                    let exe_candidate = dir.join(format!("{}.exe", name));
                    if exe_candidate.is_file() {
                        return Some(exe_candidate.to_string_lossy().to_string());
                    }
                }
            }
        }
    }

    // Check PATH
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate.to_string_lossy().to_string());
                }
                #[cfg(windows)]
                {
                    let exe_candidate = dir.join(format!("{}.exe", name));
                    if exe_candidate.is_file() {
                        return Some(exe_candidate.to_string_lossy().to_string());
                    }
                }
            }
        }
    }
    None
}

pub fn detect_vpn_tools() -> VpnToolsDetection {
    let wp = find_binary(None, &["wireproxy"]);
    let td = find_binary(None, &["tailscaled"]);
    let ts = find_binary(None, &["tailscale"]);
    let ov = find_binary(None, &["openvpn"]);
    let dk = find_binary(None, &["docker"]);

    VpnToolsDetection {
        wireproxy: VpnToolStatus {
            name: "wireproxy".into(),
            available: wp.is_some(),
            path: wp,
            hint: "Required for userspace WireGuard (.conf) without OS TUN/Admin. Install from github.com/whyvl/wireproxy.".into(),
        },
        tailscaled: VpnToolStatus {
            name: "tailscaled".into(),
            available: td.is_some(),
            path: td,
            hint: "Used for isolated userspace Tailscale / Headscale (--tun=userspace-networking).".into(),
        },
        tailscale: VpnToolStatus {
            name: "tailscale".into(),
            available: ts.is_some(),
            path: ts,
            hint: "CLI companion for tailscaled userspace login.".into(),
        },
        openvpn: VpnToolStatus {
            name: "openvpn".into(),
            available: ov.is_some(),
            path: ov,
            hint: "Optional local OpenVPN binary (for isolated per-app OpenVPN, Docker or a local SOCKS5 bridge is recommended).".into(),
        },
        docker: VpnToolStatus {
            name: "docker".into(),
            available: dk.is_some(),
            path: dk,
            hint: "Used to isolate OpenVPN (.ovpn) inside a container exposing a local SOCKS5 port only to DbEditor.".into(),
        },
    }
}

fn reserve_ephemeral_port() -> AppResult<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| {
        AppError::new(
            ErrorCategory::ConnectionFailed,
            "Failed to allocate local loopback port for VPN tunnel",
        )
        .with_detail(e.to_string())
    })?;
    let port = listener
        .local_addr()
        .map_err(|e| {
            AppError::new(
                ErrorCategory::ConnectionFailed,
                "Failed to read allocated local port",
            )
            .with_detail(e.to_string())
        })?
        .port();
    Ok(port)
}

fn resolve_config_content(config: &VpnConfig, secrets: &VpnSecrets, label: &str) -> AppResult<String> {
    if let Some(raw) = secrets
        .config_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(raw.to_string());
    }
    if let Some(path_str) = config
        .config_file_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let safe_path = validate_safe_file_path(path_str)?;
        return std::fs::read_to_string(&safe_path).map_err(|e| {
            AppError::new(
                ErrorCategory::FileAccessError,
                format!("Failed to read {} config file '{}'", label, path_str),
            )
            .with_detail(e.to_string())
        });
    }
    Err(AppError::validation(format!(
        "{} requires either a local config file path or pasted config content.",
        label
    )))
}

fn create_private_temp_dir(prefix: &str) -> AppResult<PathBuf> {
    let dir = std::env::temp_dir().join(format!("phyds-{}-{}", prefix, Uuid::new_v4()));
    std::fs::create_dir_all(&dir).map_err(|e| {
        AppError::new(
            ErrorCategory::FileAccessError,
            "Failed to create isolated temporary VPN directory",
        )
        .with_detail(e.to_string())
    })?;
    Ok(dir)
}

async fn wait_for_tcp_ready(
    addr: &str,
    timeout_secs: u32,
    child: Option<&mut Child>,
    label: &str,
) -> AppResult<()> {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(3) as u64);
    let mut child_opt = child;
    loop {
        if let Some(ref mut ch) = child_opt {
            if let Ok(Some(status)) = ch.try_wait() {
                return Err(AppError::new(
                    ErrorCategory::ConnectionFailed,
                    format!(
                        "{} process exited prematurely with status {}. Check your VPN configuration.",
                        label, status
                    ),
                ));
            }
        }
        if tokio::time::timeout(Duration::from_millis(350), TcpStream::connect(addr))
            .await
            .ok()
            .and_then(|r| r.ok())
            .is_some()
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(AppError::new(
                ErrorCategory::ConnectionFailed,
                format!(
                    "Timed out after {}s waiting for {} local endpoint ({}) to become ready.",
                    timeout_secs, label, addr
                ),
            ));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// Performs RFC 1928 SOCKS5 handshake + optional RFC 1929 user/pass auth + CONNECT to target_host:target_port.
async fn socks5_connect(
    proxy_host: &str,
    proxy_port: u16,
    username: Option<&str>,
    password: Option<&str>,
    target_host: &str,
    target_port: u16,
    timeout_secs: u32,
) -> AppResult<TcpStream> {
    let proxy_addr = format!("{}:{}", proxy_host.trim(), proxy_port);
    let timeout = Duration::from_secs(timeout_secs.max(3) as u64);

    let mut stream = tokio::time::timeout(timeout, TcpStream::connect(&proxy_addr))
        .await
        .map_err(|_| {
            AppError::new(
                ErrorCategory::ConnectionFailed,
                format!("Timed out connecting to SOCKS5 proxy {}", proxy_addr),
            )
        })?
        .map_err(|e| {
            AppError::new(
                ErrorCategory::ConnectionFailed,
                format!("Failed to reach SOCKS5 proxy {}", proxy_addr),
            )
            .with_detail(e.to_string())
        })?;

    let use_auth = username.map(|u| !u.is_empty()).unwrap_or(false);
    let greeting: Vec<u8> = if use_auth {
        vec![0x05, 0x02, 0x00, 0x02]
    } else {
        vec![0x05, 0x01, 0x00]
    };

    tokio::time::timeout(timeout, stream.write_all(&greeting))
        .await
        .map_err(|_| AppError::new(ErrorCategory::ConnectionFailed, "SOCKS5 greeting timed out"))?
        .map_err(|e| {
            AppError::new(ErrorCategory::ConnectionFailed, "SOCKS5 greeting failed")
                .with_detail(e.to_string())
        })?;

    let mut resp = [0u8; 2];
    tokio::time::timeout(timeout, stream.read_exact(&mut resp))
        .await
        .map_err(|_| {
            AppError::new(
                ErrorCategory::ConnectionFailed,
                "SOCKS5 method selection timed out",
            )
        })?
        .map_err(|e| {
            AppError::new(
                ErrorCategory::ConnectionFailed,
                "SOCKS5 method selection failed",
            )
            .with_detail(e.to_string())
        })?;

    if resp[0] != 0x05 {
        return Err(AppError::new(
            ErrorCategory::ConnectionFailed,
            format!("Invalid SOCKS5 protocol version from proxy: 0x{:02x}", resp[0]),
        ));
    }

    match resp[1] {
        0x00 => {} // No auth required
        0x02 => {
            let u = username.unwrap_or("").as_bytes();
            let p = password.unwrap_or("").as_bytes();
            if u.len() > 255 || p.len() > 255 {
                return Err(AppError::validation(
                    "SOCKS5 username/password must be <= 255 bytes.",
                ));
            }
            let mut auth_req = Vec::with_capacity(3 + u.len() + p.len());
            auth_req.push(0x01);
            auth_req.push(u.len() as u8);
            auth_req.extend_from_slice(u);
            auth_req.push(p.len() as u8);
            auth_req.extend_from_slice(p);

            stream.write_all(&auth_req).await.map_err(|e| {
                AppError::new(ErrorCategory::AuthenticationFailed, "SOCKS5 auth write failed")
                    .with_detail(e.to_string())
            })?;
            let mut auth_resp = [0u8; 2];
            stream.read_exact(&mut auth_resp).await.map_err(|e| {
                AppError::new(ErrorCategory::AuthenticationFailed, "SOCKS5 auth read failed")
                    .with_detail(e.to_string())
            })?;
            if auth_resp[1] != 0x00 {
                return Err(AppError::new(
                    ErrorCategory::AuthenticationFailed,
                    "SOCKS5 proxy rejected username/password credentials.",
                ));
            }
        }
        0xFF => {
            return Err(AppError::new(
                ErrorCategory::AuthenticationFailed,
                "SOCKS5 proxy rejected all authentication methods (try providing username & password).",
            ));
        }
        other => {
            return Err(AppError::new(
                ErrorCategory::ConnectionFailed,
                format!("Unsupported SOCKS5 auth method returned: 0x{:02x}", other),
            ));
        }
    }

    // Build CONNECT request
    let mut req = Vec::with_capacity(64);
    req.extend_from_slice(&[0x05, 0x01, 0x00]); // VER=5, CMD=CONNECT, RSV=0
    if let Ok(ip) = target_host.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(v4) => {
                req.push(0x01);
                req.extend_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                req.push(0x04);
                req.extend_from_slice(&v6.octets());
            }
        }
    } else {
        let host_bytes = target_host.as_bytes();
        if host_bytes.is_empty() || host_bytes.len() > 255 {
            return Err(AppError::validation(
                "Target hostname for SOCKS5 CONNECT must be 1..=255 bytes.",
            ));
        }
        req.push(0x03);
        req.push(host_bytes.len() as u8);
        req.extend_from_slice(host_bytes);
    }
    req.extend_from_slice(&target_port.to_be_bytes());

    tokio::time::timeout(timeout, stream.write_all(&req))
        .await
        .map_err(|_| AppError::new(ErrorCategory::ConnectionFailed, "SOCKS5 CONNECT write timed out"))?
        .map_err(|e| {
            AppError::new(ErrorCategory::ConnectionFailed, "SOCKS5 CONNECT write failed")
                .with_detail(e.to_string())
        })?;

    let mut hdr = [0u8; 4];
    tokio::time::timeout(timeout, stream.read_exact(&mut hdr))
        .await
        .map_err(|_| AppError::new(ErrorCategory::ConnectionFailed, "SOCKS5 CONNECT reply timed out"))?
        .map_err(|e| {
            AppError::new(ErrorCategory::ConnectionFailed, "SOCKS5 CONNECT reply failed")
                .with_detail(e.to_string())
        })?;

    if hdr[0] != 0x05 {
        return Err(AppError::new(
            ErrorCategory::ConnectionFailed,
            "Invalid SOCKS5 reply version.",
        ));
    }
    if hdr[1] != 0x00 {
        let reason = match hdr[1] {
            0x01 => "general SOCKS server failure",
            0x02 => "connection not allowed by ruleset",
            0x03 => "network unreachable",
            0x04 => "host unreachable",
            0x05 => "connection refused by target",
            0x06 => "TTL expired",
            0x07 => "command not supported",
            0x08 => "address type not supported",
            _ => "unknown SOCKS5 error",
        };
        return Err(AppError::new(
            ErrorCategory::ConnectionFailed,
            format!(
                "SOCKS5 proxy could not connect to {}:{} ({}).",
                target_host, target_port, reason
            ),
        ));
    }

    // Drain BND.ADDR + BND.PORT
    match hdr[3] {
        0x01 => {
            let mut buf = [0u8; 6];
            stream.read_exact(&mut buf).await.ok();
        }
        0x04 => {
            let mut buf = [0u8; 18];
            stream.read_exact(&mut buf).await.ok();
        }
        0x03 => {
            let mut len = [0u8; 1];
            if stream.read_exact(&mut len).await.is_ok() {
                let mut buf = vec![0u8; len[0] as usize + 2];
                stream.read_exact(&mut buf).await.ok();
            }
        }
        _ => {}
    }

    Ok(stream)
}

/// Performs HTTP CONNECT proxy tunnel handshake.
async fn http_proxy_connect(
    proxy_host: &str,
    proxy_port: u16,
    username: Option<&str>,
    password: Option<&str>,
    target_host: &str,
    target_port: u16,
    timeout_secs: u32,
) -> AppResult<TcpStream> {
    let proxy_addr = format!("{}:{}", proxy_host.trim(), proxy_port);
    let timeout = Duration::from_secs(timeout_secs.max(3) as u64);

    let mut stream = tokio::time::timeout(timeout, TcpStream::connect(&proxy_addr))
        .await
        .map_err(|_| {
            AppError::new(
                ErrorCategory::ConnectionFailed,
                format!("Timed out connecting to HTTP proxy {}", proxy_addr),
            )
        })?
        .map_err(|e| {
            AppError::new(
                ErrorCategory::ConnectionFailed,
                format!("Failed to reach HTTP proxy {}", proxy_addr),
            )
            .with_detail(e.to_string())
        })?;

    let authority = if target_host.contains(':') && !target_host.starts_with('[') {
        format!("[{}]:{}", target_host, target_port)
    } else {
        format!("{}:{}", target_host, target_port)
    };

    let mut req = format!(
        "CONNECT {0} HTTP/1.1\r\nHost: {0}\r\nProxy-Connection: Keep-Alive\r\n",
        authority
    );
    if let Some(u) = username.filter(|s| !s.is_empty()) {
        let raw = format!("{}:{}", u, password.unwrap_or(""));
        let b64 = base64::engine::general_purpose::STANDARD.encode(raw.as_bytes());
        req.push_str(&format!("Proxy-Authorization: Basic {}\r\n", b64));
    }
    req.push_str("\r\n");

    tokio::time::timeout(timeout, stream.write_all(req.as_bytes()))
        .await
        .map_err(|_| AppError::new(ErrorCategory::ConnectionFailed, "HTTP CONNECT write timed out"))?
        .map_err(|e| {
            AppError::new(ErrorCategory::ConnectionFailed, "HTTP CONNECT write failed")
                .with_detail(e.to_string())
        })?;

    // Read response header byte-by-byte up to \r\n\r\n (cap 8 KiB) so we never over-read payload bytes.
    let mut header_buf = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    loop {
        tokio::time::timeout(timeout, stream.read_exact(&mut byte))
            .await
            .map_err(|_| {
                AppError::new(ErrorCategory::ConnectionFailed, "HTTP CONNECT response timed out")
            })?
            .map_err(|e| {
                AppError::new(
                    ErrorCategory::ConnectionFailed,
                    "HTTP CONNECT response failed",
                )
                .with_detail(e.to_string())
            })?;
        header_buf.push(byte[0]);
        if header_buf.len() >= 4 && &header_buf[header_buf.len() - 4..] == b"\r\n\r\n" {
            break;
        }
        if header_buf.len() > 8192 {
            return Err(AppError::new(
                ErrorCategory::ConnectionFailed,
                "HTTP proxy response headers exceeded 8 KiB.",
            ));
        }
    }

    let header_str = String::from_utf8_lossy(&header_buf);
    let status_line = header_str.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);

    if status_code == 407 {
        return Err(AppError::new(
            ErrorCategory::AuthenticationFailed,
            "HTTP proxy requires authentication (407 Proxy Authentication Required).",
        ));
    }
    if !(200..300).contains(&status_code) {
        return Err(AppError::new(
            ErrorCategory::ConnectionFailed,
            format!("HTTP proxy rejected CONNECT to {}: {}", authority, status_line),
        ));
    }

    Ok(stream)
}

async fn spawn_proxy_forwarder(
    provider: VpnProvider,
    proxy_host: String,
    proxy_port: u16,
    username: Option<String>,
    password: Option<String>,
    target_host: String,
    target_port: u16,
    timeout_secs: u32,
    cleanup: Option<VpnCleanup>,
    endpoint_summary: String,
) -> AppResult<ActiveVpnTunnel> {
    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| {
        AppError::new(
            ErrorCategory::ConnectionFailed,
            "Failed to bind local loopback listener for VPN/Proxy tunnel",
        )
        .with_detail(e.to_string())
    })?;
    let local_port = listener
        .local_addr()
        .map_err(|e| {
            AppError::new(
                ErrorCategory::ConnectionFailed,
                "Failed to read local tunnel address",
            )
            .with_detail(e.to_string())
        })?
        .port();

    let cancel = CancellationToken::new();
    let cancel_loop = cancel.clone();
    let is_http_proxy = provider == VpnProvider::HttpProxy;

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel_loop.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((mut client, _)) = accepted else { break; };
                    let p_host = proxy_host.clone();
                    let p_user = username.clone();
                    let p_pass = password.clone();
                    let t_host = target_host.clone();
                    let conn_cancel = cancel_loop.clone();
                    tokio::spawn(async move {
                        let upstream_res = if is_http_proxy {
                            http_proxy_connect(
                                &p_host,
                                proxy_port,
                                p_user.as_deref(),
                                p_pass.as_deref(),
                                &t_host,
                                target_port,
                                timeout_secs,
                            ).await
                        } else {
                            socks5_connect(
                                &p_host,
                                proxy_port,
                                p_user.as_deref(),
                                p_pass.as_deref(),
                                &t_host,
                                target_port,
                                timeout_secs,
                            ).await
                        };

                        match upstream_res {
                            Ok(mut upstream) => {
                                tokio::select! {
                                    _ = conn_cancel.cancelled() => {}
                                    _ = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {}
                                }
                            }
                            Err(err) => {
                                tracing::warn!("Local VPN/Proxy forwarder error: {}", err.message);
                            }
                        }
                    });
                }
            }
        }
    });

    Ok(ActiveVpnTunnel {
        provider,
        local_port,
        endpoint_summary,
        cancel,
        cleanup: Arc::new(Mutex::new(cleanup)),
    })
}

async fn start_wireguard_tunnel(
    config: &VpnConfig,
    secrets: &VpnSecrets,
    target_host: &str,
    target_port: u16,
) -> AppResult<ActiveVpnTunnel> {
    let raw_conf = resolve_config_content(config, secrets, "WireGuard")?;
    let parsed = parse_wireguard_conf(&raw_conf)?;

    let wireproxy_bin = find_binary(config.binary_path.as_deref(), &["wireproxy"]).ok_or_else(
        || {
            AppError::new(
                ErrorCategory::ValidationError,
                "wireproxy binary not found for userspace WireGuard.",
            )
            .with_detail(
                "Install 'wireproxy' (github.com/whyvl/wireproxy) into PATH, place wireproxy.exe next to DbEditor, or specify its path in the VPN tab.",
            )
        },
    )?;

    let temp_dir = create_private_temp_dir("wg")?;
    let wg_conf_path = temp_dir.join("wg.conf");
    let wp_conf_path = temp_dir.join("wireproxy.conf");

    // Strip PostUp/PostDown so wireproxy never complains or runs shell hooks
    let sanitized_wg: String = raw_conf
        .lines()
        .filter(|line| {
            let l = line.trim().to_lowercase();
            !l.starts_with("postup") && !l.starts_with("postdown") && !l.starts_with("saveconfig")
        })
        .collect::<Vec<_>>()
        .join("\n");

    std::fs::write(&wg_conf_path, &sanitized_wg).map_err(|e| {
        let _ = std::fs::remove_dir_all(&temp_dir);
        AppError::new(
            ErrorCategory::FileAccessError,
            "Failed to write temporary WireGuard config",
        )
        .with_detail(e.to_string())
    })?;

    let local_port = reserve_ephemeral_port().map_err(|e| {
        let _ = std::fs::remove_dir_all(&temp_dir);
        e
    })?;

    let target_spec = if target_host.contains(':') && !target_host.starts_with('[') {
        format!("[{}]:{}", target_host, target_port)
    } else {
        format!("{}:{}", target_host, target_port)
    };

    let wp_conf = format!(
        "WGConfig = {}\n\n[TCPClientTunnel]\nBindAddress = 127.0.0.1:{}\nTarget = {}\n",
        wg_conf_path.to_string_lossy().replace('\\', "/"),
        local_port,
        target_spec
    );
    std::fs::write(&wp_conf_path, &wp_conf).map_err(|e| {
        let _ = std::fs::remove_dir_all(&temp_dir);
        AppError::new(
            ErrorCategory::FileAccessError,
            "Failed to write temporary wireproxy config",
        )
        .with_detail(e.to_string())
    })?;

    let mut cmd = Command::new(&wireproxy_bin);
    cmd.args(["-c", &wp_conf_path.to_string_lossy()])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd.spawn().map_err(|e| {
        let _ = std::fs::remove_dir_all(&temp_dir);
        AppError::new(
            ErrorCategory::ConnectionFailed,
            format!("Failed to start wireproxy ({})", wireproxy_bin),
        )
        .with_detail(e.to_string())
    })?;

    let bind_addr = format!("127.0.0.1:{}", local_port);
    if let Err(e) = wait_for_tcp_ready(
        &bind_addr,
        config.timeout_secs.max(5),
        Some(&mut child),
        "wireproxy (WireGuard)",
    )
    .await
    {
        let mut cleanup = VpnCleanup {
            child: Some(child),
            docker_container: None,
            docker_bin: None,
            temp_dir: Some(temp_dir),
        };
        cleanup.execute();
        return Err(e);
    }

    Ok(ActiveVpnTunnel {
        provider: VpnProvider::Wireguard,
        local_port,
        endpoint_summary: format!("WireGuard ({})", parsed.endpoint),
        cancel: CancellationToken::new(),
        cleanup: Arc::new(Mutex::new(Some(VpnCleanup {
            child: Some(child),
            docker_container: None,
            docker_bin: None,
            temp_dir: Some(temp_dir),
        }))),
    })
}

async fn start_tailscale_tunnel(
    config: &VpnConfig,
    secrets: &VpnSecrets,
    app_data_dir: &Path,
    profile_id: &str,
    target_host: &str,
    target_port: u16,
) -> AppResult<ActiveVpnTunnel> {
    let auth_key = secrets
        .secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let control_url = config
        .control_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Mode 1: Connect through an existing local Tailscale userspace SOCKS5 server (e.g. 127.0.0.1:1055)
    if auth_key.is_none() && !config.proxy_host.trim().is_empty() && config.proxy_port > 0 {
        let proxy_addr = format!("{}:{}", config.proxy_host.trim(), config.proxy_port);
        wait_for_tcp_ready(&proxy_addr, config.timeout_secs.min(10), None, "Tailscale SOCKS5")
            .await?;
        return spawn_proxy_forwarder(
            VpnProvider::Tailscale,
            config.proxy_host.trim().to_string(),
            config.proxy_port,
            None,
            None,
            target_host.to_string(),
            target_port,
            config.timeout_secs,
            None,
            format!("Tailscale SOCKS5 ({})", proxy_addr),
        )
        .await;
    }

    // Mode 2: Managed isolated userspace tailscaled (--tun=userspace-networking)
    let tailscaled_bin = find_binary(config.binary_path.as_deref(), &["tailscaled"]).ok_or_else(
        || {
            AppError::new(
                ErrorCategory::ValidationError,
                "tailscaled binary not found for managed userspace Tailscale / Headscale.",
            )
            .with_detail(
                "Install Tailscale CLI (tailscaled + tailscale) or point Proxy Host/Port to an existing local Tailscale SOCKS5 server (e.g. 127.0.0.1:1055).",
            )
        },
    )?;
    let tailscale_bin = find_binary(None, &["tailscale"]).ok_or_else(|| {
        AppError::new(
            ErrorCategory::ValidationError,
            "tailscale CLI binary not found alongside tailscaled.",
        )
    })?;

    let socks_port = reserve_ephemeral_port()?;
    let socks_addr = format!("127.0.0.1:{}", socks_port);
    let state_dir = app_data_dir
        .join("vpn")
        .join("tailscale")
        .join(profile_id.replace(|c: char| !c.is_ascii_alphanumeric(), "_"));
    std::fs::create_dir_all(&state_dir).map_err(|e| {
        AppError::new(
            ErrorCategory::FileAccessError,
            "Failed to create isolated Tailscale state directory",
        )
        .with_detail(e.to_string())
    })?;

    let socket_path = state_dir.join("tailscaled.sock");
    let mut daemon_cmd = Command::new(&tailscaled_bin);
    daemon_cmd
        .args([
            "--tun=userspace-networking",
            &format!("--socks5-server={}", socks_addr),
            &format!("--statedir={}", state_dir.to_string_lossy()),
            &format!("--socket={}", socket_path.to_string_lossy()),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    daemon_cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = daemon_cmd.spawn().map_err(|e| {
        AppError::new(
            ErrorCategory::ConnectionFailed,
            format!("Failed to start userspace tailscaled ({})", tailscaled_bin),
        )
        .with_detail(e.to_string())
    })?;

    // Wait briefly for tailscaled SOCKS5 listener
    if let Err(e) = wait_for_tcp_ready(
        &socks_addr,
        config.timeout_secs.max(8),
        Some(&mut child),
        "tailscaled (userspace)",
    )
    .await
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }

    // Run `tailscale up` with auth key and optional Headscale control URL
    let mut up_args = vec![
        format!("--socket={}", socket_path.to_string_lossy()),
        "up".to_string(),
        "--accept-routes".to_string(),
    ];
    if let Some(key) = auth_key {
        up_args.push(format!("--authkey={}", key));
    }
    if let Some(url) = control_url {
        up_args.push(format!("--login-server={}", url));
    }

    let mut up_cmd = Command::new(&tailscale_bin);
    up_cmd
        .args(&up_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    up_cmd.creation_flags(CREATE_NO_WINDOW);

    let output = up_cmd.output().map_err(|e| {
        let _ = child.kill();
        let _ = child.wait();
        AppError::new(
            ErrorCategory::ConnectionFailed,
            "Failed to run 'tailscale up' for isolated userspace daemon",
        )
        .with_detail(e.to_string())
    })?;

    if !output.status.success() {
        let _ = child.kill();
        let _ = child.wait();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let safe_err = redact_sensitive(&stderr, auth_key.map(|k| vec![k]).unwrap_or_default().as_slice());
        return Err(AppError::new(
            ErrorCategory::AuthenticationFailed,
            "Isolated Tailscale / Headscale login failed.",
        )
        .with_detail(safe_err.trim().to_string()));
    }

    let label = match control_url {
        Some(url) => format!("Headscale ({})", url),
        None => "Tailscale (Userspace)".to_string(),
    };

    spawn_proxy_forwarder(
        VpnProvider::Tailscale,
        "127.0.0.1".to_string(),
        socks_port,
        None,
        None,
        target_host.to_string(),
        target_port,
        config.timeout_secs,
        Some(VpnCleanup {
            child: Some(child),
            docker_container: None,
            docker_bin: None,
            temp_dir: None,
        }),
        label,
    )
    .await
}

async fn start_openvpn_tunnel(
    config: &VpnConfig,
    secrets: &VpnSecrets,
    target_host: &str,
    target_port: u16,
) -> AppResult<ActiveVpnTunnel> {
    let mode = config
        .openvpn_mode
        .as_deref()
        .unwrap_or("docker")
        .trim()
        .to_lowercase();

    // Mode 1: Existing local OpenVPN SOCKS5 bridge
    if mode == "socks_bridge" {
        if config.proxy_host.trim().is_empty() || config.proxy_port == 0 {
            return Err(AppError::validation(
                "OpenVPN SOCKS5 Bridge mode requires Proxy Host and Proxy Port.",
            ));
        }
        let proxy_addr = format!("{}:{}", config.proxy_host.trim(), config.proxy_port);
        wait_for_tcp_ready(&proxy_addr, config.timeout_secs.min(10), None, "OpenVPN SOCKS5 Bridge")
            .await?;
        return spawn_proxy_forwarder(
            VpnProvider::Openvpn,
            config.proxy_host.trim().to_string(),
            config.proxy_port,
            config.username.clone(),
            secrets.secret.clone(),
            target_host.to_string(),
            target_port,
            config.timeout_secs,
            None,
            format!("OpenVPN Bridge ({})", proxy_addr),
        )
        .await;
    }

    let raw_conf = resolve_config_content(config, secrets, "OpenVPN")?;
    let parsed = parse_openvpn_conf(&raw_conf)?;

    let temp_dir = create_private_temp_dir("ovpn")?;
    let ovpn_path = temp_dir.join("client.ovpn");
    let auth_path = temp_dir.join("auth.txt");

    let has_creds = config
        .username
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        && secrets
            .secret
            .as_deref()
            .map(|s| !s.is_empty())
            .unwrap_or(false);

    let mut adjusted_conf = raw_conf.clone();
    if has_creds {
        let auth_content = format!(
            "{}\n{}\n",
            config.username.as_deref().unwrap_or("").trim(),
            secrets.secret.as_deref().unwrap_or("")
        );
        std::fs::write(&auth_path, auth_content).map_err(|e| {
            let _ = std::fs::remove_dir_all(&temp_dir);
            AppError::new(
                ErrorCategory::FileAccessError,
                "Failed to write temporary OpenVPN auth file",
            )
            .with_detail(e.to_string())
        })?;
        // Point auth-user-pass inside container to /vpn/auth.txt
        if mode == "docker" {
            adjusted_conf = adjusted_conf
                .lines()
                .map(|line| {
                    if line.trim().to_lowercase().starts_with("auth-user-pass") {
                        "auth-user-pass /vpn/auth.txt".to_string()
                    } else {
                        line.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
    }

    std::fs::write(&ovpn_path, &adjusted_conf).map_err(|e| {
        let _ = std::fs::remove_dir_all(&temp_dir);
        AppError::new(
            ErrorCategory::FileAccessError,
            "Failed to write temporary .ovpn file",
        )
        .with_detail(e.to_string())
    })?;

    let socks_port = reserve_ephemeral_port().map_err(|e| {
        let _ = std::fs::remove_dir_all(&temp_dir);
        e
    })?;

    // Mode 2: Custom userspace OpenVPN proxy wrapper binary
    if mode == "binary" {
        let bin = find_binary(config.binary_path.as_deref(), &["openvpn-socks", "tun2proxy"])
            .ok_or_else(|| {
                let _ = std::fs::remove_dir_all(&temp_dir);
                AppError::new(
                    ErrorCategory::ValidationError,
                    "Custom OpenVPN userspace proxy binary not found.",
                )
                .with_detail(
                    "Set the path to your userspace OpenVPN SOCKS5 wrapper binary, or switch OpenVPN mode to Docker Isolated or SOCKS5 Bridge.",
                )
            })?;

        let mut cmd = Command::new(&bin);
        cmd.env("PHYDS_OVPN_CONFIG", &ovpn_path)
            .env("PHYDS_SOCKS_ADDR", format!("127.0.0.1:{}", socks_port))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(u) = config.username.as_deref().filter(|s| !s.trim().is_empty()) {
            cmd.env("PHYDS_OVPN_USER", u.trim());
        }
        if let Some(p) = secrets.secret.as_deref().filter(|s| !s.is_empty()) {
            cmd.env("PHYDS_OVPN_PASS", p);
        }
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = cmd.spawn().map_err(|e| {
            let _ = std::fs::remove_dir_all(&temp_dir);
            AppError::new(
                ErrorCategory::ConnectionFailed,
                format!("Failed to start OpenVPN proxy binary ({})", bin),
            )
            .with_detail(e.to_string())
        })?;

        let socks_addr = format!("127.0.0.1:{}", socks_port);
        if let Err(e) = wait_for_tcp_ready(
            &socks_addr,
            config.timeout_secs.max(10),
            Some(&mut child),
            "OpenVPN Proxy Binary",
        )
        .await
        {
            let mut c = VpnCleanup {
                child: Some(child),
                docker_container: None,
                docker_bin: None,
                temp_dir: Some(temp_dir),
            };
            c.execute();
            return Err(e);
        }

        return spawn_proxy_forwarder(
            VpnProvider::Openvpn,
            "127.0.0.1".to_string(),
            socks_port,
            None,
            None,
            target_host.to_string(),
            target_port,
            config.timeout_secs,
            Some(VpnCleanup {
                child: Some(child),
                docker_container: None,
                docker_bin: None,
                temp_dir: Some(temp_dir),
            }),
            format!("OpenVPN ({})", parsed.remotes[0]),
        )
        .await;
    }

    // Mode 3 (Default): Isolated Docker container running OpenVPN + SOCKS5 (zero host OS routing changes)
    let docker_bin = find_binary(config.binary_path.as_deref(), &["docker"]).ok_or_else(|| {
        let _ = std::fs::remove_dir_all(&temp_dir);
        AppError::new(
            ErrorCategory::ValidationError,
            "Docker binary not found for isolated OpenVPN container mode.",
        )
        .with_detail(
            "Install Docker Desktop to run OpenVPN in an isolated network namespace (without affecting host OS routes), or switch OpenVPN mode to SOCKS5 Bridge.",
        )
    })?;

    let container_name = format!("phyds-ovpn-{}", &Uuid::new_v4().to_string()[..8]);
    let mount_src = temp_dir.to_string_lossy().to_string();
    let image = config
        .control_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("ghcr.io/wfg/openvpn-client");

    let mut cmd = Command::new(&docker_bin);
    cmd.args([
        "run",
        "-d",
        "--rm",
        "--name",
        &container_name,
        "--cap-add=NET_ADMIN",
        "--device=/dev/net/tun",
        "-p",
        &format!("127.0.0.1:{}:1080", socks_port),
        "-v",
        &format!("{}:/vpn:ro", mount_src),
        "-e",
        "VPN_CONFIG=/vpn/client.ovpn",
        "-e",
        "SOCKS_PROXY=on",
        image,
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd.output().map_err(|e| {
        let _ = std::fs::remove_dir_all(&temp_dir);
        AppError::new(
            ErrorCategory::ConnectionFailed,
            "Failed to launch isolated Docker OpenVPN container",
        )
        .with_detail(e.to_string())
    })?;

    if !output.status.success() {
        let _ = std::fs::remove_dir_all(&temp_dir);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::new(
            ErrorCategory::ConnectionFailed,
            "Docker failed to start isolated OpenVPN container.",
        )
        .with_detail(stderr.trim().to_string()));
    }

    let socks_addr = format!("127.0.0.1:{}", socks_port);
    if let Err(e) = wait_for_tcp_ready(
        &socks_addr,
        config.timeout_secs.max(15),
        None,
        "Docker OpenVPN SOCKS5",
    )
    .await
    {
        let mut cleanup = VpnCleanup {
            child: None,
            docker_container: Some(container_name),
            docker_bin: Some(docker_bin),
            temp_dir: Some(temp_dir),
        };
        cleanup.execute();
        return Err(e);
    }

    spawn_proxy_forwarder(
        VpnProvider::Openvpn,
        "127.0.0.1".to_string(),
        socks_port,
        None,
        None,
        target_host.to_string(),
        target_port,
        config.timeout_secs,
        Some(VpnCleanup {
            child: None,
            docker_container: Some(container_name),
            docker_bin: Some(docker_bin),
            temp_dir: Some(temp_dir),
        }),
        format!("OpenVPN Docker ({})", parsed.remotes[0]),
    )
    .await
}

pub async fn start_vpn_tunnel(
    config: &VpnConfig,
    secrets: &VpnSecrets,
    app_data_dir: &Path,
    profile_id: &str,
    target_host: &str,
    target_port: u16,
) -> AppResult<ActiveVpnTunnel> {
    if !config.enabled || config.provider == VpnProvider::None {
        return Err(AppError::validation("Local VPN/Proxy is not enabled."));
    }
    if target_host.trim().is_empty() || target_port == 0 {
        return Err(AppError::validation(
            "Target database host and port are required to establish a local VPN/Proxy tunnel.",
        ));
    }

    match config.provider {
        VpnProvider::None => Err(AppError::validation("No VPN provider selected.")),
        VpnProvider::Socks5 => {
            if config.proxy_host.trim().is_empty() || config.proxy_port == 0 {
                return Err(AppError::validation(
                    "SOCKS5 proxy host and port are required.",
                ));
            }
            let summary = format!("SOCKS5 ({}:{})", config.proxy_host.trim(), config.proxy_port);
            spawn_proxy_forwarder(
                VpnProvider::Socks5,
                config.proxy_host.trim().to_string(),
                config.proxy_port,
                config.username.clone(),
                secrets.secret.clone(),
                target_host.to_string(),
                target_port,
                config.timeout_secs,
                None,
                summary,
            )
            .await
        }
        VpnProvider::HttpProxy => {
            if config.proxy_host.trim().is_empty() || config.proxy_port == 0 {
                return Err(AppError::validation(
                    "HTTP proxy host and port are required.",
                ));
            }
            let summary = format!(
                "HTTP Proxy ({}:{})",
                config.proxy_host.trim(),
                config.proxy_port
            );
            spawn_proxy_forwarder(
                VpnProvider::HttpProxy,
                config.proxy_host.trim().to_string(),
                config.proxy_port,
                config.username.clone(),
                secrets.secret.clone(),
                target_host.to_string(),
                target_port,
                config.timeout_secs,
                None,
                summary,
            )
            .await
        }
        VpnProvider::Wireguard => {
            start_wireguard_tunnel(config, secrets, target_host, target_port).await
        }
        VpnProvider::Tailscale => {
            start_tailscale_tunnel(
                config,
                secrets,
                app_data_dir,
                profile_id,
                target_host,
                target_port,
            )
            .await
        }
        VpnProvider::Openvpn => {
            start_openvpn_tunnel(config, secrets, target_host, target_port).await
        }
    }
}

pub async fn test_vpn_config(
    config: &VpnConfig,
    secrets: &VpnSecrets,
    app_data_dir: &Path,
    profile_id: &str,
    target_host: &str,
    target_port: u16,
) -> AppResult<VpnTestResult> {
    let start = Instant::now();
    if !config.enabled || config.provider == VpnProvider::None {
        return Err(AppError::validation("Enable Local VPN/Proxy and select a provider first."));
    }

    let mut warnings = Vec::new();
    match config.provider {
        VpnProvider::Socks5 => {
            if config.proxy_host.trim().is_empty() || config.proxy_port == 0 {
                return Err(AppError::validation(
                    "SOCKS5 proxy host and port are required.",
                ));
            }
            let stream = socks5_connect(
                &config.proxy_host,
                config.proxy_port,
                config.username.as_deref(),
                secrets.secret.as_deref(),
                target_host,
                target_port,
                config.timeout_secs,
            )
            .await?;
            drop(stream);
            Ok(VpnTestResult {
                connected: true,
                provider: VpnProvider::Socks5,
                endpoint: format!("{}:{}", config.proxy_host.trim(), config.proxy_port),
                local_port: None,
                latency_ms: start.elapsed().as_millis() as u64,
                summary: format!(
                    "SOCKS5 handshake & CONNECT to {}:{} succeeded (isolated to DbEditor).",
                    target_host, target_port
                ),
                warnings,
            })
        }
        VpnProvider::HttpProxy => {
            if config.proxy_host.trim().is_empty() || config.proxy_port == 0 {
                return Err(AppError::validation(
                    "HTTP proxy host and port are required.",
                ));
            }
            let stream = http_proxy_connect(
                &config.proxy_host,
                config.proxy_port,
                config.username.as_deref(),
                secrets.secret.as_deref(),
                target_host,
                target_port,
                config.timeout_secs,
            )
            .await?;
            drop(stream);
            Ok(VpnTestResult {
                connected: true,
                provider: VpnProvider::HttpProxy,
                endpoint: format!("{}:{}", config.proxy_host.trim(), config.proxy_port),
                local_port: None,
                latency_ms: start.elapsed().as_millis() as u64,
                summary: format!(
                    "HTTP CONNECT tunnel to {}:{} succeeded (isolated to DbEditor).",
                    target_host, target_port
                ),
                warnings,
            })
        }
        VpnProvider::Wireguard => {
            let raw = resolve_config_content(config, secrets, "WireGuard")?;
            let parsed = parse_wireguard_conf(&raw)?;
            warnings.extend(parsed.warnings);
            let tunnel = start_wireguard_tunnel(config, secrets, target_host, target_port).await?;
            let lp = tunnel.local_port;
            let ep = tunnel.endpoint_summary.clone();
            tunnel.close();
            Ok(VpnTestResult {
                connected: true,
                provider: VpnProvider::Wireguard,
                endpoint: ep,
                local_port: Some(lp),
                latency_ms: start.elapsed().as_millis() as u64,
                summary: format!(
                    "Userspace WireGuard tunnel ready on 127.0.0.1:{} -> {}:{} (OS routes untouched).",
                    lp, target_host, target_port
                ),
                warnings,
            })
        }
        VpnProvider::Tailscale => {
            let tunnel = start_tailscale_tunnel(
                config,
                secrets,
                app_data_dir,
                profile_id,
                target_host,
                target_port,
            )
            .await?;
            let lp = tunnel.local_port;
            let ep = tunnel.endpoint_summary.clone();
            tunnel.close();
            Ok(VpnTestResult {
                connected: true,
                provider: VpnProvider::Tailscale,
                endpoint: ep,
                local_port: Some(lp),
                latency_ms: start.elapsed().as_millis() as u64,
                summary: format!(
                    "Userspace Tailscale/Headscale tunnel ready on 127.0.0.1:{} -> {}:{}.",
                    lp, target_host, target_port
                ),
                warnings,
            })
        }
        VpnProvider::Openvpn => {
            if config
                .openvpn_mode
                .as_deref()
                .unwrap_or("docker")
                .to_lowercase()
                != "socks_bridge"
            {
                let raw = resolve_config_content(config, secrets, "OpenVPN")?;
                let parsed = parse_openvpn_conf(&raw)?;
                warnings.extend(parsed.warnings);
            }
            let tunnel = start_openvpn_tunnel(config, secrets, target_host, target_port).await?;
            let lp = tunnel.local_port;
            let ep = tunnel.endpoint_summary.clone();
            tunnel.close();
            Ok(VpnTestResult {
                connected: true,
                provider: VpnProvider::Openvpn,
                endpoint: ep,
                local_port: Some(lp),
                latency_ms: start.elapsed().as_millis() as u64,
                summary: format!(
                    "Isolated OpenVPN tunnel ready on 127.0.0.1:{} -> {}:{}.",
                    lp, target_host, target_port
                ),
                warnings,
            })
        }
        VpnProvider::None => Err(AppError::validation("No VPN provider selected.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_wireguard_conf_valid_and_invalid() {
        let valid = r#"
[Interface]
PrivateKey = cGFzc3dvcmQ=
Address = 10.66.66.2/32
PostUp = iptables -A FORWARD -i %i -j ACCEPT

[Peer]
PublicKey = cHVibGlja2V5=
Endpoint = vpn.example.com:51820
AllowedIPs = 10.66.66.0/24
"#;
        let parsed = parse_wireguard_conf(valid).unwrap();
        assert_eq!(parsed.address, "10.66.66.2/32");
        assert_eq!(parsed.endpoint, "vpn.example.com:51820");
        assert_eq!(parsed.allowed_ips, "10.66.66.0/24");
        assert!(!parsed.warnings.is_empty());

        let missing_key = "[Interface]\nAddress = 10.0.0.2/32\n[Peer]\nPublicKey = abc\nEndpoint = 1.2.3.4:51820\n";
        assert!(parse_wireguard_conf(missing_key).is_err());
    }

    #[test]
    fn test_parse_openvpn_conf_valid_and_warnings() {
        let valid = r#"
client
dev tun
proto udp
remote vpn.corp.local 1194
auth-user-pass
redirect-gateway def1
<ca>
-----BEGIN CERTIFICATE-----
FAKE
-----END CERTIFICATE-----
</ca>
"#;
        let parsed = parse_openvpn_conf(valid).unwrap();
        assert_eq!(parsed.remotes, vec!["vpn.corp.local:1194"]);
        assert!(parsed.requires_user_pass);
        assert_eq!(parsed.warnings.len(), 1);

        assert!(parse_openvpn_conf("client\ndev tun\n").is_err());
    }

    #[tokio::test]
    async fn test_socks5_forwarder_end_to_end_with_auth() {
        // 1. Echo target server
        let echo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_port = echo_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut s, _)) = echo_listener.accept().await {
                let mut buf = [0u8; 64];
                if let Ok(n) = s.read(&mut buf).await {
                    let _ = s.write_all(&buf[..n]).await;
                }
            }
        });

        // 2. Minimal mock SOCKS5 server requiring user/pass ("alice"/"s3cr3t")
        let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_port = socks_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut c, _)) = socks_listener.accept().await {
                let mut g = [0u8; 4];
                c.read_exact(&mut g).await.unwrap();
                assert_eq!(g[0], 0x05);
                // Select username/password auth (0x02)
                c.write_all(&[0x05, 0x02]).await.unwrap();

                let mut ver_ulen = [0u8; 2];
                c.read_exact(&mut ver_ulen).await.unwrap();
                let mut u = vec![0u8; ver_ulen[1] as usize];
                c.read_exact(&mut u).await.unwrap();
                let mut plen = [0u8; 1];
                c.read_exact(&mut plen).await.unwrap();
                let mut p = vec![0u8; plen[0] as usize];
                c.read_exact(&mut p).await.unwrap();
                assert_eq!(u, b"alice");
                assert_eq!(p, b"s3cr3t");
                c.write_all(&[0x01, 0x00]).await.unwrap();

                // Read CONNECT request (IPv4)
                let mut req = [0u8; 10];
                c.read_exact(&mut req).await.unwrap();
                assert_eq!(req[1], 0x01);
                assert_eq!(req[3], 0x01);
                let port = u16::from_be_bytes([req[8], req[9]]);
                let mut target = TcpStream::connect(format!("127.0.0.1:{}", port))
                    .await
                    .unwrap();
                c.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut c, &mut target).await;
            }
        });

        // 3. Start our SOCKS5 forwarder
        let cfg = VpnConfig {
            enabled: true,
            provider: VpnProvider::Socks5,
            proxy_host: "127.0.0.1".into(),
            proxy_port: socks_port,
            username: Some("alice".into()),
            ..VpnConfig::default()
        };
        let secrets = VpnSecrets {
            secret: Some("s3cr3t".into()),
            config_text: None,
        };
        let tunnel = start_vpn_tunnel(
            &cfg,
            &secrets,
            &std::env::temp_dir(),
            "test-profile",
            "127.0.0.1",
            echo_port,
        )
        .await
        .unwrap();

        let mut client = TcpStream::connect(format!("127.0.0.1:{}", tunnel.local_port))
            .await
            .unwrap();
        client.write_all(b"hello-socks5").await.unwrap();
        let mut reply = [0u8; 12];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"hello-socks5");
        tunnel.close();
    }

    #[tokio::test]
    async fn test_http_connect_proxy_forwarder_end_to_end() {
        let echo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_port = echo_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut s, _)) = echo_listener.accept().await {
                let mut buf = [0u8; 64];
                if let Ok(n) = s.read(&mut buf).await {
                    let _ = s.write_all(&buf[..n]).await;
                }
            }
        });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_port = proxy_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut c, _)) = proxy_listener.accept().await {
                let mut buf = Vec::new();
                let mut b = [0u8; 1];
                loop {
                    c.read_exact(&mut b).await.unwrap();
                    buf.push(b[0]);
                    if buf.len() >= 4 && &buf[buf.len() - 4..] == b"\r\n\r\n" {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&buf);
                assert!(text.starts_with(&format!("CONNECT 127.0.0.1:{} HTTP/1.1", echo_port)));
                assert!(text.contains("Proxy-Authorization: Basic "));
                let mut target = TcpStream::connect(format!("127.0.0.1:{}", echo_port))
                    .await
                    .unwrap();
                c.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut c, &mut target).await;
            }
        });

        let cfg = VpnConfig {
            enabled: true,
            provider: VpnProvider::HttpProxy,
            proxy_host: "127.0.0.1".into(),
            proxy_port,
            username: Some("bob".into()),
            ..VpnConfig::default()
        };
        let secrets = VpnSecrets {
            secret: Some("pass123".into()),
            config_text: None,
        };
        let tunnel = start_vpn_tunnel(
            &cfg,
            &secrets,
            &std::env::temp_dir(),
            "test-http",
            "127.0.0.1",
            echo_port,
        )
        .await
        .unwrap();

        let mut client = TcpStream::connect(format!("127.0.0.1:{}", tunnel.local_port))
            .await
            .unwrap();
        client.write_all(b"hello-http-connect").await.unwrap();
        let mut reply = [0u8; 18];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"hello-http-connect");
        tunnel.close();
    }

    #[test]
    fn test_detect_vpn_tools_runs() {
        let detected = detect_vpn_tools();
        assert_eq!(detected.wireproxy.name, "wireproxy");
        assert_eq!(detected.tailscaled.name, "tailscaled");
        assert_eq!(detected.docker.name, "docker");
    }
}
