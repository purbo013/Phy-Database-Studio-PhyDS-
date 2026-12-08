use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use russh::client;
use russh_keys::key::{KeyPair, PublicKey, SignatureHash};
use russh_keys::{decode_secret_key, PublicKeyBase64};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult, ErrorCategory};
use crate::models::{SshAuthMethod, SshConfig};
use crate::security::validate_safe_file_path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTestResult {
    pub connected: bool,
    pub endpoint: String,
    pub via_jump_host: bool,
    pub fingerprint: String,
    pub latency_ms: u64,
}

pub struct SshSecrets {
    pub ssh_password: Option<String>,
    pub ssh_passphrase: Option<String>,
    pub jump_secret: Option<String>,
}

struct SshClientHandler {
    host: String,
    port: u16,
    strict_host_key: bool,
    known_hosts_path: PathBuf,
    observed_fingerprint: Arc<std::sync::Mutex<Option<String>>>,
    host_key_error: Arc<std::sync::Mutex<Option<String>>>,
}

#[async_trait::async_trait]
impl client::Handler for SshClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKey,
    ) -> Result<bool, Self::Error> {
        let key_b64 = server_public_key.public_key_base64();
        let key_algo = server_public_key.name();
        let fp = format!("{}:{}", key_algo, &key_b64[..key_b64.len().min(32)]);
        if let Ok(mut g) = self.observed_fingerprint.lock() {
            *g = Some(fp);
        }

        if !self.strict_host_key {
            return Ok(true);
        }

        match verify_or_record_known_host(
            &self.known_hosts_path,
            &self.host,
            self.port,
            key_algo,
            &key_b64,
        ) {
            Ok(true) => Ok(true),
            Ok(false) => {
                if let Ok(mut err_g) = self.host_key_error.lock() {
                    *err_g = Some(format!(
                        "SSH host key mismatch for {}:{}! Remote key changed from entry in known_hosts. Refusing connection to prevent MITM attack.",
                        self.host, self.port
                    ));
                }
                Ok(false)
            }
            Err(msg) => {
                if let Ok(mut err_g) = self.host_key_error.lock() {
                    *err_g = Some(msg);
                }
                Ok(false)
            }
        }
    }
}

/// Checks both the user's `~/.ssh/known_hosts` and PhyDS's managed `known_hosts` store.
/// - If host exists with matching key -> returns Ok(true).
/// - If host exists with DIFFERENT key -> returns Ok(false) (strict MITM protection).
/// - If host is seen for the first time -> records TOFU entry in app `known_hosts` so subsequent connections enforce pinning.
fn verify_or_record_known_host(
    app_known_hosts: &PathBuf,
    host: &str,
    port: u16,
    key_algo: &str,
    key_b64: &str,
) -> Result<bool, String> {
    let host_patterns = if port == 22 {
        vec![host.to_lowercase(), format!("[{}]:22", host.to_lowercase())]
    } else {
        vec![format!("[{}]:{}", host.to_lowercase(), port)]
    };

    let mut candidate_files = Vec::new();
    if let Some(home) = dirs::home_dir() {
        candidate_files.push(home.join(".ssh").join("known_hosts"));
    }
    candidate_files.push(app_known_hosts.clone());

    let mut matched_host_with_other_same_algo_key = false;
    for file in &candidate_files {
        if let Ok(contents) = std::fs::read_to_string(file) {
            for line in contents.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let mut parts = trimmed.split_whitespace();
                let Some(hosts_col) = parts.next() else { continue };
                let Some(algo_col) = parts.next() else { continue };
                let Some(b64_col) = parts.next() else { continue };

                let host_matches = hosts_col
                    .split(',')
                    .any(|h| host_patterns.iter().any(|p| p == &h.to_lowercase()));

                if host_matches && algo_col == key_algo {
                    if b64_col == key_b64 {
                        return Ok(true);
                    }
                    matched_host_with_other_same_algo_key = true;
                }
            }
        }
    }

    if matched_host_with_other_same_algo_key {
        return Ok(false);
    }

    // Trust-on-first-use (TOFU) pinned in PhyDS's known_hosts file
    if let Some(parent) = app_known_hosts.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let host_label = if port == 22 {
        host.to_lowercase()
    } else {
        format!("[{}]:{}", host.to_lowercase(), port)
    };
    let entry_line = format!("{} {} {}\n", host_label, key_algo, key_b64);
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(app_known_hosts)
        .map_err(|e| format!("Unable to update known_hosts store: {}", e))?;
    f.write_all(entry_line.as_bytes())
        .map_err(|e| format!("Unable to persist host key: {}", e))?;

    Ok(true)
}

pub struct ActiveSshTunnel {
    pub local_port: u16,
    pub fingerprint: String,
    cancel_token: CancellationToken,
    _jump_handle: Option<Arc<Mutex<client::Handle<SshClientHandler>>>>,
}

impl ActiveSshTunnel {
    pub fn close(&self) {
        self.cancel_token.cancel();
    }
}

impl Drop for ActiveSshTunnel {
    fn drop(&mut self) {
        self.cancel_token.cancel();
    }
}

async fn authenticate_handle(
    handle: &mut client::Handle<SshClientHandler>,
    username: &str,
    auth_method: SshAuthMethod,
    key_path_or_pem: Option<&str>,
    password: Option<&str>,
    passphrase: Option<&str>,
) -> AppResult<()> {
    let authed = match auth_method {
        SshAuthMethod::Password => {
            let pwd = password.unwrap_or("");
            handle
                .authenticate_password(username, pwd)
                .await
                .map_err(|e| {
                    AppError::new(
                        ErrorCategory::SshFailed,
                        "SSH password authentication failed.",
                    )
                    .with_detail(e.to_string())
                })?
        }
        SshAuthMethod::PrivateKey => {
            let raw_key_ref = key_path_or_pem
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::validation("SSH private key path or PEM content is required for key authentication.")
                })?;

            let effective_passphrase = passphrase.filter(|s| !s.is_empty());

            let key_text = if raw_key_ref.contains("BEGIN ") {
                raw_key_ref.replace("\r\n", "\n")
            } else {
                let safe_path = validate_safe_file_path(raw_key_ref)?;
                std::fs::read_to_string(&safe_path)
                    .map_err(|e| {
                        AppError::new(
                            ErrorCategory::SshFailed,
                            format!("Failed to read SSH private key file '{}'.", safe_path.display()),
                        )
                        .with_detail(e.to_string())
                    })?
                    .replace("\r\n", "\n")
            };

            let key_pair = decode_secret_key(&key_text, effective_passphrase)
                .or_else(|first_err| {
                    if effective_passphrase.is_some() {
                        decode_secret_key(&key_text, None).map_err(|_| first_err)
                    } else {
                        Err(first_err)
                    }
                })
                .map_err(|e| {
                    AppError::new(
                        ErrorCategory::SshFailed,
                        "Failed to decode SSH private key (supports OpenSSH, RSA PEM, PKCS#8, Ed25519, ECDSA; verify format and passphrase).",
                    )
                    .with_detail(e.to_string())
                })?;

            // For RSA keys, automatically negotiate rsa-sha2-512 -> rsa-sha2-256 -> legacy ssh-rsa (SHA1)
            // so both modern OpenSSH 8.8+ and legacy servers accept RSA keys seamlessly.
            if matches!(key_pair, KeyPair::RSA { .. }) {
                let mut rsa_authed = false;
                let mut last_err: Option<russh::Error> = None;
                for hash in [
                    SignatureHash::SHA2_512,
                    SignatureHash::SHA2_256,
                    SignatureHash::SHA1,
                ] {
                    let Some(candidate) = key_pair.with_signature_hash(hash) else {
                        continue;
                    };
                    match handle
                        .authenticate_publickey(username, Arc::new(candidate))
                        .await
                    {
                        Ok(true) => {
                            rsa_authed = true;
                            break;
                        }
                        Ok(false) => continue,
                        Err(e) => {
                            last_err = Some(e);
                        }
                    }
                }
                if !rsa_authed {
                    if let Some(e) = last_err {
                        return Err(AppError::new(
                            ErrorCategory::SshFailed,
                            "SSH RSA public-key authentication rejected by server.",
                        )
                        .with_detail(e.to_string()));
                    }
                }
                rsa_authed
            } else {
                handle
                    .authenticate_publickey(username, Arc::new(key_pair))
                    .await
                    .map_err(|e| {
                        AppError::new(
                            ErrorCategory::SshFailed,
                            "SSH public-key authentication rejected by server.",
                        )
                        .with_detail(e.to_string())
                    })?
            }
        }
    };

    if !authed {
        return Err(AppError::new(
            ErrorCategory::AuthenticationFailed,
            format!("SSH server rejected credentials for user '{}'.", username),
        )
        .with_suggestion("Verify SSH username, password/private key, and authorized_keys."));
    }
    Ok(())
}

async fn open_ssh_session(
    cfg: &SshConfig,
    secrets: &SshSecrets,
    known_hosts_path: PathBuf,
    timeout_secs: u32,
) -> AppResult<(
    client::Handle<SshClientHandler>,
    Option<Arc<Mutex<client::Handle<SshClientHandler>>>>,
    String,
)> {
    if cfg.host.trim().is_empty() || cfg.username.trim().is_empty() {
        return Err(AppError::validation(
            "SSH host and SSH username are required when SSH Tunnel is enabled.",
        ));
    }

    let mut client_cfg = client::Config::default();
    // Support both modern (Ed25519, ECDSA, rsa-sha2-512/256) and legacy ssh-rsa server host keys
    client_cfg.preferred.key = Cow::Borrowed(&[
        russh_keys::key::ED25519,
        russh_keys::key::ECDSA_SHA2_NISTP256,
        russh_keys::key::ECDSA_SHA2_NISTP384,
        russh_keys::key::ECDSA_SHA2_NISTP521,
        russh_keys::key::RSA_SHA2_512,
        russh_keys::key::RSA_SHA2_256,
        russh_keys::key::SSH_RSA,
    ]);
    if let Some(keepalive) = cfg.keepalive_secs.filter(|v| *v > 0) {
        client_cfg.keepalive_interval = Some(Duration::from_secs(keepalive as u64));
    }
    let client_cfg = Arc::new(client_cfg);
    let timeout_dur = Duration::from_secs(timeout_secs.max(5) as u64);

    // Optional Jump / Bastion host
    let jump_arc = if let Some(jump_host) = cfg
        .jump_host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let jump_port = cfg.jump_port.unwrap_or(22);
        let jump_user = cfg
            .jump_username
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(cfg.username.trim());
        let jump_auth = cfg.jump_auth_method.unwrap_or(SshAuthMethod::Password);

        let j_fp = Arc::new(std::sync::Mutex::new(None));
        let j_err = Arc::new(std::sync::Mutex::new(None));
        let j_handler = SshClientHandler {
            host: jump_host.to_string(),
            port: jump_port,
            strict_host_key: cfg.strict_host_key_checking,
            known_hosts_path: known_hosts_path.clone(),
            observed_fingerprint: j_fp,
            host_key_error: j_err.clone(),
        };

        let mut j_handle = tokio::time::timeout(
            timeout_dur,
            client::connect(client_cfg.clone(), (jump_host, jump_port), j_handler),
        )
        .await
        .map_err(|_| {
            AppError::new(
                ErrorCategory::SshFailed,
                format!("Timed out connecting to SSH Jump Host {}:{}.", jump_host, jump_port),
            )
        })?
        .map_err(|e| {
            let custom = j_err.lock().ok().and_then(|g| g.clone());
            AppError::new(
                ErrorCategory::SshFailed,
                custom.unwrap_or_else(|| {
                    format!("Failed to connect to SSH Jump Host {}:{}.", jump_host, jump_port)
                }),
            )
            .with_detail(e.to_string())
        })?;

        authenticate_handle(
            &mut j_handle,
            jump_user,
            jump_auth,
            cfg.jump_private_key_path.as_deref(),
            secrets.jump_secret.as_deref(),
            secrets.jump_secret.as_deref(),
        )
        .await?;

        Some(Arc::new(Mutex::new(j_handle)))
    } else {
        None
    };

    let target_host = cfg.host.trim().to_string();
    let target_port = if cfg.port == 0 { 22 } else { cfg.port };
    let obs_fp = Arc::new(std::sync::Mutex::new(None));
    let hk_err = Arc::new(std::sync::Mutex::new(None));
    let handler = SshClientHandler {
        host: target_host.clone(),
        port: target_port,
        strict_host_key: cfg.strict_host_key_checking,
        known_hosts_path,
        observed_fingerprint: obs_fp.clone(),
        host_key_error: hk_err.clone(),
    };

    let mut target_handle = if let Some(ref jump) = jump_arc {
        let channel = {
            let guard = jump.lock().await;
            guard
                .channel_open_direct_tcpip(&target_host, target_port as u32, "127.0.0.1", 0)
                .await
                .map_err(|e| {
                    AppError::new(
                        ErrorCategory::SshFailed,
                        format!(
                            "Jump host failed to forward TCP channel to {}:{}.",
                            target_host, target_port
                        ),
                    )
                    .with_detail(e.to_string())
                })?
        };
        tokio::time::timeout(
            timeout_dur,
            client::connect_stream(client_cfg, channel.into_stream(), handler),
        )
        .await
        .map_err(|_| {
            AppError::new(
                ErrorCategory::SshFailed,
                "Timed out establishing nested SSH session over Jump Host.",
            )
        })?
        .map_err(|e| {
            let custom = hk_err.lock().ok().and_then(|g| g.clone());
            AppError::new(
                ErrorCategory::SshFailed,
                custom.unwrap_or_else(|| "SSH handshake failed via Jump Host.".to_string()),
            )
            .with_detail(e.to_string())
        })?
    } else {
        tokio::time::timeout(
            timeout_dur,
            client::connect(client_cfg, (target_host.as_str(), target_port), handler),
        )
        .await
        .map_err(|_| {
            AppError::new(
                ErrorCategory::SshFailed,
                format!("Timed out connecting to SSH server {}:{}.", target_host, target_port),
            )
        })?
        .map_err(|e| {
            let custom = hk_err.lock().ok().and_then(|g| g.clone());
            AppError::new(
                ErrorCategory::SshFailed,
                custom.unwrap_or_else(|| {
                    format!("Failed to connect to SSH server {}:{}.", target_host, target_port)
                }),
            )
            .with_detail(e.to_string())
        })?
    };

    authenticate_handle(
        &mut target_handle,
        cfg.username.trim(),
        cfg.auth_method,
        cfg.private_key_path.as_deref(),
        secrets.ssh_password.as_deref(),
        secrets.ssh_passphrase.as_deref(),
    )
    .await?;

    let fingerprint = obs_fp
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| "verified".to_string());

    Ok((target_handle, jump_arc, fingerprint))
}

pub async fn test_ssh_connection(
    cfg: &SshConfig,
    secrets: &SshSecrets,
    known_hosts_path: PathBuf,
    timeout_secs: u32,
) -> AppResult<SshTestResult> {
    let start = Instant::now();
    let via_jump = cfg
        .jump_host
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    let (handle, _jump, fingerprint) =
        open_ssh_session(cfg, secrets, known_hosts_path, timeout_secs).await?;
    let _ = handle
        .disconnect(russh::Disconnect::ByApplication, "test complete", "en")
        .await;

    Ok(SshTestResult {
        connected: true,
        endpoint: format!(
            "{}@{}:{}",
            cfg.username.trim(),
            cfg.host.trim(),
            if cfg.port == 0 { 22 } else { cfg.port }
        ),
        via_jump_host: via_jump,
        fingerprint,
        latency_ms: start.elapsed().as_millis() as u64,
    })
}

/// Starts a local TCP listener on `127.0.0.1:0` that tunnels every incoming database socket
/// over an SSH `direct-tcpip` channel to `remote_db_host:remote_db_port`.
pub async fn start_ssh_tunnel(
    cfg: &SshConfig,
    secrets: &SshSecrets,
    remote_db_host: String,
    remote_db_port: u16,
    known_hosts_path: PathBuf,
    timeout_secs: u32,
) -> AppResult<ActiveSshTunnel> {
    let (handle, jump_handle, fingerprint) =
        open_ssh_session(cfg, secrets, known_hosts_path, timeout_secs).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| {
        AppError::new(
            ErrorCategory::SshFailed,
            "Failed to bind local loopback port for SSH tunnel.",
        )
        .with_detail(e.to_string())
    })?;

    let local_port = listener
        .local_addr()
        .map_err(|e| AppError::new(ErrorCategory::SshFailed, e.to_string()))?
        .port();

    let shared_handle = Arc::new(Mutex::new(handle));
    let cancel_token = CancellationToken::new();
    let loop_token = cancel_token.clone();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = loop_token.cancelled() => {
                    let guard = shared_handle.lock().await;
                    let _ = guard.disconnect(russh::Disconnect::ByApplication, "tunnel closed", "en").await;
                    break;
                }
                accept_res = listener.accept() => {
                    let Ok((mut tcp_stream, peer_addr)) = accept_res else {
                        break;
                    };
                    let ssh = shared_handle.clone();
                    let db_host = remote_db_host.clone();
                    let child_token = loop_token.clone();

                    tokio::spawn(async move {
                        let channel_res = {
                            let guard = ssh.lock().await;
                            guard
                                .channel_open_direct_tcpip(
                                    &db_host,
                                    remote_db_port as u32,
                                    peer_addr.ip().to_string(),
                                    peer_addr.port() as u32,
                                )
                                .await
                        };

                        if let Ok(channel) = channel_res {
                            let mut ssh_stream = channel.into_stream();
                            tokio::select! {
                                _ = child_token.cancelled() => {}
                                _ = tokio::io::copy_bidirectional(&mut tcp_stream, &mut ssh_stream) => {}
                            }
                        }
                    });
                }
            }
        }
    });

    Ok(ActiveSshTunnel {
        local_port,
        fingerprint,
        cancel_token,
        _jump_handle: jump_handle,
    })
}
