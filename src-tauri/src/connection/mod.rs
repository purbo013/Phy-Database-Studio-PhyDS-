use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::RwLock;
use uuid::Uuid;

use crate::drivers::{get_driver, DatabaseDriver, DriverSession};
use crate::error::{AppError, AppResult};
use crate::models::{
    ActiveSessionInfo, ConnectionInput, ConnectionProfile, DatabaseEngine, ResolvedConnectionConfig,
    ServerInfo, SslMode,
};
use crate::security::{CredentialVault, SecretKind};
use crate::ssh::{start_ssh_tunnel, test_ssh_connection, ActiveSshTunnel, SshSecrets, SshTestResult};

pub struct ManagedSession {
    pub session_id: String,
    pub profile: ConnectionProfile,
    pub driver_session: Arc<Box<dyn DriverSession>>,
    pub ssh_tunnel: Option<ActiveSshTunnel>,
}

pub struct SessionManager {
    sessions: RwLock<HashMap<String, Arc<ManagedSession>>>,
    known_hosts_path: PathBuf,
}

impl SessionManager {
    pub fn new(known_hosts_path: PathBuf) -> Self {
        Self {
            sessions: RwLock::new(HashMap::new()),
            known_hosts_path,
        }
    }

    pub fn resolve_ssh_secrets(
        profile_id: Option<&str>,
        inline_ssh_pwd: Option<String>,
        inline_passphrase: Option<String>,
        inline_jump: Option<String>,
        vault: &CredentialVault,
    ) -> AppResult<SshSecrets> {
        let ssh_password = match inline_ssh_pwd.filter(|s| !s.is_empty()) {
            Some(v) => Some(v),
            None => match profile_id {
                Some(pid) => vault.get_secret(pid, SecretKind::SshPassword)?,
                None => None,
            },
        };
        let ssh_passphrase = match inline_passphrase.filter(|s| !s.is_empty()) {
            Some(v) => Some(v),
            None => match profile_id {
                Some(pid) => vault.get_secret(pid, SecretKind::SshPassphrase)?,
                None => None,
            },
        };
        let jump_secret = match inline_jump.filter(|s| !s.is_empty()) {
            Some(v) => Some(v),
            None => match profile_id {
                Some(pid) => vault.get_secret(pid, SecretKind::JumpSecret)?,
                None => None,
            },
        };
        Ok(SshSecrets {
            ssh_password,
            ssh_passphrase,
            jump_secret,
        })
    }

    pub async fn test_draft_ssh(
        &self,
        input: &ConnectionInput,
        vault: &CredentialVault,
    ) -> AppResult<SshTestResult> {
        let secrets = Self::resolve_ssh_secrets(
            input.id.as_deref(),
            input.ssh_password.clone(),
            input.ssh_passphrase.clone(),
            input.jump_secret.clone(),
            vault,
        )?;
        test_ssh_connection(
            &input.ssh,
            &secrets,
            self.known_hosts_path.clone(),
            input.connect_timeout_secs.unwrap_or(15),
        )
        .await
    }

    pub async fn test_draft_connection(
        &self,
        input: &ConnectionInput,
        vault: &CredentialVault,
    ) -> AppResult<ServerInfo> {
        let db_password = match input.db_password.clone().filter(|s| !s.is_empty()) {
            Some(p) => Some(p),
            None => match input.id.as_deref() {
                Some(pid) => vault.get_secret(pid, SecretKind::DbPassword)?,
                None => None,
            },
        };

        let http_tunnel_secret = match input.http_tunnel_secret.clone().filter(|s| !s.trim().is_empty()) {
            Some(s) => Some(s),
            None => match input.id.as_deref() {
                Some(pid) => vault.get_secret(pid, SecretKind::HttpTunnelSecret)?,
                None => None,
            },
        };
        let http_tunnel = input.http_tunnel.clone().unwrap_or_default();
        let use_http_tunnel = http_tunnel.enabled
            && matches!(
                input.engine,
                DatabaseEngine::Mysql
                    | DatabaseEngine::Mariadb
                    | DatabaseEngine::Postgres
                    | DatabaseEngine::Cockroachdb
            );

        let temp_profile = ConnectionProfile {
            id: input.id.clone().unwrap_or_else(|| "draft".to_string()),
            name: input.name.clone(),
            group_id: input.group_id.clone(),
            color: input.color.clone(),
            is_favorite: input.is_favorite,
            engine: input.engine,
            host: input.host.clone(),
            port: input.port,
            username: input.username.clone(),
            default_database: input.default_database.clone(),
            file_path: input.file_path.clone(),
            create_if_missing: input.create_if_missing.unwrap_or(true),
            ssl_mode: input.ssl_mode,
            ssl_ca_cert_path: input.ssl_ca_cert_path.clone(),
            charset: input.charset.clone(),
            connect_timeout_secs: input.connect_timeout_secs.unwrap_or(15),
            query_timeout_secs: input.query_timeout_secs.unwrap_or(30),
            read_only: input.read_only,
            confirm_destructive: input.confirm_destructive,
            requires_vpn: input.requires_vpn.unwrap_or(false),
            notes: input.notes.clone(),
            ssh: input.ssh.clone(),
            http_tunnel,
            options: input.options.clone().unwrap_or_default(),
            has_db_password: db_password.is_some(),
            has_ssh_password: false,
            has_ssh_passphrase: false,
            has_jump_secret: false,
            has_http_tunnel_secret: http_tunnel_secret.is_some(),
            last_connected_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        };

        let mut temp_tunnel: Option<ActiveSshTunnel> = None;
        let (effective_host, effective_port) =
            if !use_http_tunnel && temp_profile.ssh.enabled && temp_profile.engine != DatabaseEngine::Sqlite {
                let ssh_secrets = Self::resolve_ssh_secrets(
                    input.id.as_deref(),
                    input.ssh_password.clone(),
                    input.ssh_passphrase.clone(),
                    input.jump_secret.clone(),
                    vault,
                )?;
                let tunnel = start_ssh_tunnel(
                    &temp_profile.ssh,
                    &ssh_secrets,
                    temp_profile.host.clone(),
                    if temp_profile.port == 0 {
                        temp_profile.engine.default_port()
                    } else {
                        temp_profile.port
                    },
                    self.known_hosts_path.clone(),
                    temp_profile.connect_timeout_secs,
                )
                .await?;
                let lp = tunnel.local_port;
                temp_tunnel = Some(tunnel);
                ("127.0.0.1".to_string(), lp)
            } else {
                (temp_profile.host.clone(), temp_profile.port)
            };

        let resolved = ResolvedConnectionConfig {
            profile: if temp_tunnel.is_some() && temp_profile.ssl_mode == SslMode::Prefer {
                ConnectionProfile {
                    ssl_mode: SslMode::Disable,
                    ..temp_profile
                }
            } else {
                temp_profile
            },
            effective_host,
            effective_port,
            db_password,
            http_tunnel_secret,
        };

        let res = if use_http_tunnel {
            crate::http_tunnel::HttpTunnelDriver
                .test_connection(&resolved)
                .await
        } else {
            let driver = get_driver(input.engine);
            driver.test_connection(&resolved).await
        };
        if let Some(t) = temp_tunnel {
            t.close();
        }
        res
    }

    pub async fn connect_profile(
        &self,
        profile: ConnectionProfile,
        vault: &CredentialVault,
    ) -> AppResult<ActiveSessionInfo> {
        let db_password = vault.get_secret(&profile.id, SecretKind::DbPassword)?;
        let http_tunnel_secret = vault.get_secret(&profile.id, SecretKind::HttpTunnelSecret)?;
        let use_http_tunnel = profile.http_tunnel.enabled
            && matches!(
                profile.engine,
                DatabaseEngine::Mysql
                    | DatabaseEngine::Mariadb
                    | DatabaseEngine::Postgres
                    | DatabaseEngine::Cockroachdb
            );

        let mut ssh_tunnel: Option<ActiveSshTunnel> = None;
        let (effective_host, effective_port) =
            if !use_http_tunnel && profile.ssh.enabled && profile.engine != DatabaseEngine::Sqlite {
                let ssh_secrets =
                    Self::resolve_ssh_secrets(Some(&profile.id), None, None, None, vault)?;
                let tunnel = start_ssh_tunnel(
                    &profile.ssh,
                    &ssh_secrets,
                    profile.host.clone(),
                    if profile.port == 0 {
                        profile.engine.default_port()
                    } else {
                        profile.port
                    },
                    self.known_hosts_path.clone(),
                    profile.connect_timeout_secs,
                )
                .await?;
                let lp = tunnel.local_port;
                ssh_tunnel = Some(tunnel);
                ("127.0.0.1".to_string(), lp)
            } else {
                (profile.host.clone(), profile.port)
            };

        let resolved_profile = if ssh_tunnel.is_some() && profile.ssl_mode == SslMode::Prefer {
            ConnectionProfile {
                ssl_mode: SslMode::Disable,
                ..profile.clone()
            }
        } else {
            profile.clone()
        };

        let resolved = ResolvedConnectionConfig {
            profile: resolved_profile,
            effective_host,
            effective_port,
            db_password,
            http_tunnel_secret,
        };

        let driver_session = if use_http_tunnel {
            crate::http_tunnel::HttpTunnelDriver.connect(&resolved).await?
        } else {
            let driver = get_driver(profile.engine);
            match driver.connect(&resolved).await {
                Ok(s) => s,
                Err(e) => {
                    if let Some(t) = ssh_tunnel {
                        t.close();
                    }
                    return Err(e);
                }
            }
        };

        let server = driver_session.get_server_info().await?;
        let capabilities = driver_session.capabilities();
        let ssh_local_port = ssh_tunnel.as_ref().map(|t| t.local_port);
        let session_id = Uuid::new_v4().to_string();

        let managed = Arc::new(ManagedSession {
            session_id: session_id.clone(),
            profile: profile.clone(),
            driver_session: Arc::new(driver_session),
            ssh_tunnel,
        });

        self.sessions
            .write()
            .await
            .insert(session_id.clone(), managed);

        Ok(ActiveSessionInfo {
            session_id,
            profile_id: profile.id,
            profile_name: profile.name,
            color: profile.color,
            server,
            capabilities,
            in_transaction: false,
            ssh_local_port,
        })
    }

    pub async fn get_session(&self, session_id: &str) -> AppResult<Arc<ManagedSession>> {
        self.sessions
            .read()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| {
                AppError::validation("Database session is disconnected or no longer active.")
            })
    }

    pub async fn list_active_sessions(&self) -> Vec<ActiveSessionInfo> {
        let guard = self.sessions.read().await;
        let mut out = Vec::with_capacity(guard.len());
        for s in guard.values() {
            if let Ok(server) = s.driver_session.get_server_info().await {
                out.push(ActiveSessionInfo {
                    session_id: s.session_id.clone(),
                    profile_id: s.profile.id.clone(),
                    profile_name: s.profile.name.clone(),
                    color: s.profile.color.clone(),
                    server,
                    capabilities: s.driver_session.capabilities(),
                    in_transaction: s.driver_session.in_transaction().await,
                    ssh_local_port: s.ssh_tunnel.as_ref().map(|t| t.local_port),
                });
            }
        }
        out
    }

    pub async fn disconnect_session(&self, session_id: &str) -> AppResult<()> {
        if let Some(managed) = self.sessions.write().await.remove(session_id) {
            let _ = managed.driver_session.disconnect().await;
            if let Some(ref tunnel) = managed.ssh_tunnel {
                tunnel.close();
            }
        }
        Ok(())
    }

    pub async fn disconnect_all(&self) {
        let drained: Vec<Arc<ManagedSession>> =
            self.sessions.write().await.drain().map(|(_, v)| v).collect();
        for m in drained {
            let _ = m.driver_session.disconnect().await;
            if let Some(ref t) = m.ssh_tunnel {
                t.close();
            }
        }
    }
}
