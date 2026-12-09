use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Mutex;

use chrono::Utc;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::error::{AppError, AppResult, ErrorCategory};
use crate::models::{
    AppSettings, CompareProfile, ConnectionGroup, ConnectionInput, ConnectionProfile,
    DatabaseEngine, HttpTunnelConfig, ImportColumnMapping, ImportMappingTemplate, LogEntry, QueryHistoryEntry,
    SavedQuery, SqlSnippet, SshAuthMethod, SshConfig, SslMode, VpnConfig, WorkspaceSession,
};
use crate::security::{contains_sensitive_sql, redact_sensitive, CredentialVault, SecretKind};

const MAX_LOG_ENTRIES: usize = 2000;

pub struct LocalStore {
    pool: SqlitePool,
    logs: Mutex<VecDeque<LogEntry>>,
}

impl LocalStore {
    pub async fn init(db_path: &Path) -> AppResult<Self> {
        if let Some(parent) = db_path.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|e| {
                AppError::new(
                    ErrorCategory::FileAccessError,
                    "Failed to create application metadata directory",
                )
                .with_detail(e.to_string())
            })?;
        }

        let opts = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(opts)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        let store = Self {
            pool,
            logs: Mutex::new(VecDeque::with_capacity(MAX_LOG_ENTRIES)),
        };
        store.run_migrations().await?;
        store.seed_defaults().await?;
        store.append_log("INFO", "storage", None, "Local metadata store initialized.");
        Ok(store)
    }

    async fn run_migrations(&self) -> AppResult<()> {
        let statements = [
            r#"
            CREATE TABLE IF NOT EXISTS connection_groups (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL UNIQUE,
                color TEXT,
                sort_order INTEGER NOT NULL DEFAULT 0
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS connection_profiles (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                group_id TEXT REFERENCES connection_groups(id) ON DELETE SET NULL,
                color TEXT NOT NULL DEFAULT '#3b82f6',
                is_favorite INTEGER NOT NULL DEFAULT 0,
                engine TEXT NOT NULL,
                host TEXT NOT NULL DEFAULT '127.0.0.1',
                port INTEGER NOT NULL DEFAULT 3306,
                username TEXT NOT NULL DEFAULT '',
                default_database TEXT,
                file_path TEXT,
                create_if_missing INTEGER NOT NULL DEFAULT 1,
                ssl_mode TEXT NOT NULL DEFAULT 'prefer',
                ssl_ca_cert_path TEXT,
                charset TEXT,
                connect_timeout_secs INTEGER NOT NULL DEFAULT 15,
                query_timeout_secs INTEGER NOT NULL DEFAULT 30,
                read_only INTEGER NOT NULL DEFAULT 0,
                confirm_destructive INTEGER NOT NULL DEFAULT 1,
                requires_vpn INTEGER NOT NULL DEFAULT 0,
                notes TEXT,
                ssh_json TEXT NOT NULL DEFAULT '{}',
                http_tunnel_json TEXT NOT NULL DEFAULT '{}',
                vpn_json TEXT NOT NULL DEFAULT '{}',
                has_db_password INTEGER NOT NULL DEFAULT 0,
                has_ssh_password INTEGER NOT NULL DEFAULT 0,
                has_ssh_passphrase INTEGER NOT NULL DEFAULT 0,
                has_jump_secret INTEGER NOT NULL DEFAULT 0,
                has_http_tunnel_secret INTEGER NOT NULL DEFAULT 0,
                has_vpn_secret INTEGER NOT NULL DEFAULT 0,
                has_vpn_config_text INTEGER NOT NULL DEFAULT 0,
                last_connected_at TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS connection_options (
                profile_id TEXT NOT NULL REFERENCES connection_profiles(id) ON DELETE CASCADE,
                opt_key TEXT NOT NULL,
                opt_value TEXT NOT NULL,
                PRIMARY KEY (profile_id, opt_key)
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS workspace_sessions (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                state_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS saved_queries (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                profile_id TEXT,
                database_name TEXT,
                sql_text TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS query_history (
                id TEXT PRIMARY KEY,
                profile_id TEXT,
                profile_name TEXT,
                engine TEXT NOT NULL,
                database_name TEXT,
                sql_text TEXT NOT NULL,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                row_count INTEGER,
                status TEXT NOT NULL,
                error_message TEXT,
                is_favorite INTEGER NOT NULL DEFAULT 0,
                executed_at TEXT NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS sql_snippets (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                category TEXT NOT NULL,
                dialect TEXT NOT NULL,
                sql_template TEXT NOT NULL,
                description TEXT,
                is_builtin INTEGER NOT NULL DEFAULT 0
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS import_templates (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                config_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS compare_profiles (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                config_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL
            );
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS recent_files (
                path TEXT PRIMARY KEY,
                opened_at TEXT NOT NULL
            );
            "#,
        ];

        for stmt in statements {
            sqlx::query(stmt)
                .execute(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        }
        Ok(())
    }

    async fn seed_defaults(&self) -> AppResult<()> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sql_snippets WHERE is_builtin = 1")
            .fetch_one(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        if count == 0 {
            let defaults = vec![
                (
                    "Select Top Rows",
                    "Query",
                    "all",
                    "SELECT *\nFROM table_name\nORDER BY id DESC\nLIMIT 100;",
                    "Preview recent rows with safe row limit",
                ),
                (
                    "Find Duplicate Values",
                    "Diagnostics",
                    "all",
                    "SELECT column_name, COUNT(*) AS duplicate_count\nFROM table_name\nGROUP BY column_name\nHAVING COUNT(*) > 1\nORDER BY duplicate_count DESC;",
                    "Identify duplicate column values in a table",
                ),
                (
                    "Table Sizes (MySQL / MariaDB)",
                    "Administration",
                    "mysql",
                    "SELECT\n  table_name AS `table`,\n  table_rows AS estimated_rows,\n  ROUND((data_length + index_length) / 1024 / 1024, 2) AS size_mb\nFROM information_schema.tables\nWHERE table_schema = DATABASE()\nORDER BY (data_length + index_length) DESC;",
                    "Inspect table storage footprint in active MySQL/MariaDB database",
                ),
                (
                    "Table Sizes (PostgreSQL)",
                    "Administration",
                    "postgres",
                    "SELECT\n  relname AS table_name,\n  pg_size_pretty(pg_total_relation_size(relid)) AS total_size,\n  pg_size_pretty(pg_relation_size(relid)) AS data_size\nFROM pg_catalog.pg_statio_user_tables\nORDER BY pg_total_relation_size(relid) DESC;",
                    "Inspect table and index sizes in PostgreSQL",
                ),
                (
                    "Running Queries (PostgreSQL)",
                    "Monitoring",
                    "postgres",
                    "SELECT pid, usename, state, now() - query_start AS duration, query\nFROM pg_stat_activity\nWHERE state <> 'idle'\nORDER BY duration DESC;",
                    "List currently active queries on PostgreSQL",
                ),
                (
                    "SQLite Schema Overview",
                    "Diagnostics",
                    "sqlite",
                    "SELECT type, name, tbl_name, sql\nFROM sqlite_master\nWHERE type IN ('table', 'view', 'index', 'trigger')\nORDER BY type, name;",
                    "Inspect all objects stored in the SQLite file",
                ),
            ];

            for (title, category, dialect, tpl, desc) in defaults {
                sqlx::query(
                    "INSERT INTO sql_snippets (id, title, category, dialect, sql_template, description, is_builtin) VALUES (?, ?, ?, ?, ?, ?, 1)",
                )
                .bind(Uuid::new_v4().to_string())
                .bind(title)
                .bind(category)
                .bind(dialect)
                .bind(tpl)
                .bind(desc)
                .execute(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
            }
        }

        let group_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM connection_groups")
            .fetch_one(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        if group_count == 0 {
            for (idx, (name, color)) in [
                ("Localhost", "#3b82f6"),
                ("Development", "#10b981"),
                ("Staging", "#f59e0b"),
                ("Production", "#ef4444"),
            ]
            .into_iter()
            .enumerate()
            {
                sqlx::query(
                    "INSERT INTO connection_groups (id, name, color, sort_order) VALUES (?, ?, ?, ?)",
                )
                .bind(Uuid::new_v4().to_string())
                .bind(name)
                .bind(color)
                .bind(idx as i32)
                .execute(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
            }
        } else {
            let has_localhost: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM connection_groups WHERE LOWER(name) = 'localhost'",
            )
            .fetch_one(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
            if has_localhost == 0 {
                sqlx::query(
                    "INSERT INTO connection_groups (id, name, color, sort_order) VALUES (?, 'Localhost', '#3b82f6', -1)",
                )
                .bind(Uuid::new_v4().to_string())
                .execute(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
            }
        }

        // Auto-migrate existing DBs missing http_tunnel columns
        let _ = sqlx::query(
            "ALTER TABLE connection_profiles ADD COLUMN http_tunnel_json TEXT NOT NULL DEFAULT '{}'",
        )
        .execute(&self.pool)
        .await;
        let _ = sqlx::query(
            "ALTER TABLE connection_profiles ADD COLUMN has_http_tunnel_secret INTEGER NOT NULL DEFAULT 0",
        )
        .execute(&self.pool)
        .await;
        let _ = sqlx::query(
            "ALTER TABLE connection_profiles ADD COLUMN requires_vpn INTEGER NOT NULL DEFAULT 0",
        )
        .execute(&self.pool)
        .await;
        let _ = sqlx::query(
            "ALTER TABLE connection_profiles ADD COLUMN notes TEXT",
        )
        .execute(&self.pool)
        .await;
        let _ = sqlx::query(
            "ALTER TABLE connection_profiles ADD COLUMN vpn_json TEXT NOT NULL DEFAULT '{}'",
        )
        .execute(&self.pool)
        .await;
        let _ = sqlx::query(
            "ALTER TABLE connection_profiles ADD COLUMN has_vpn_secret INTEGER NOT NULL DEFAULT 0",
        )
        .execute(&self.pool)
        .await;
        let _ = sqlx::query(
            "ALTER TABLE connection_profiles ADD COLUMN has_vpn_config_text INTEGER NOT NULL DEFAULT 0",
        )
        .execute(&self.pool)
        .await;

        Ok(())
    }

    pub fn append_log(
        &self,
        level: &str,
        module: &str,
        connection_name: Option<&str>,
        message: &str,
    ) {
        let entry = LogEntry {
            id: Uuid::new_v4().to_string(),
            timestamp: Utc::now().to_rfc3339(),
            level: level.to_uppercase(),
            module: module.to_string(),
            connection_name: connection_name.map(|s| s.to_string()),
            message: redact_sensitive(message, &[]),
        };
        if let Ok(mut guard) = self.logs.lock() {
            if guard.len() >= MAX_LOG_ENTRIES {
                guard.pop_front();
            }
            guard.push_back(entry);
        }
    }

    pub fn list_logs(&self) -> Vec<LogEntry> {
        self.logs
            .lock()
            .map(|g| g.iter().rev().cloned().collect())
            .unwrap_or_default()
    }

    pub fn clear_logs(&self) {
        if let Ok(mut g) = self.logs.lock() {
            g.clear();
        }
    }

    pub async fn list_groups(&self) -> AppResult<Vec<ConnectionGroup>> {
        let rows = sqlx::query(
            "SELECT id, name, color, sort_order FROM connection_groups ORDER BY sort_order ASC, name ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(rows
            .into_iter()
            .map(|r| ConnectionGroup {
                id: r.get("id"),
                name: r.get("name"),
                color: r.get("color"),
                sort_order: r.get("sort_order"),
            })
            .collect())
    }

    pub async fn save_group(
        &self,
        id: Option<String>,
        name: String,
        color: Option<String>,
    ) -> AppResult<ConnectionGroup> {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return Err(AppError::validation("Group name cannot be empty."));
        }
        let gid = id.unwrap_or_else(|| Uuid::new_v4().to_string());
        sqlx::query(
            "INSERT INTO connection_groups (id, name, color, sort_order) VALUES (?, ?, ?, 0)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, color = excluded.color",
        )
        .bind(&gid)
        .bind(&trimmed)
        .bind(&color)
        .execute(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(ConnectionGroup {
            id: gid,
            name: trimmed,
            color,
            sort_order: 0,
        })
    }

    pub async fn delete_group(&self, group_id: &str) -> AppResult<()> {
        sqlx::query("DELETE FROM connection_groups WHERE id = ?")
            .bind(group_id)
            .execute(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        Ok(())
    }

    pub async fn list_profiles(&self) -> AppResult<Vec<ConnectionProfile>> {
        let rows = sqlx::query(
            "SELECT * FROM connection_profiles ORDER BY is_favorite DESC, name ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        let mut profiles = Vec::with_capacity(rows.len());
        for row in rows {
            profiles.push(self.row_to_profile(row).await?);
        }
        Ok(profiles)
    }

    pub async fn get_profile(&self, id: &str) -> AppResult<ConnectionProfile> {
        let row = sqlx::query("SELECT * FROM connection_profiles WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?
            .ok_or_else(|| AppError::validation(format!("Connection profile '{}' not found.", id)))?;

        self.row_to_profile(row).await
    }

    async fn row_to_profile(&self, row: sqlx::sqlite::SqliteRow) -> AppResult<ConnectionProfile> {
        let id: String = row.get("id");
        let engine_str: String = row.get("engine");
        let engine = match engine_str.as_str() {
            "mysql" => DatabaseEngine::Mysql,
            "mariadb" => DatabaseEngine::Mariadb,
            "postgres" => DatabaseEngine::Postgres,
            "sqlite" => DatabaseEngine::Sqlite,
            "mssql" => DatabaseEngine::Mssql,
            "cockroachdb" => DatabaseEngine::Cockroachdb,
            _ => DatabaseEngine::Mysql,
        };
        let ssl_str: String = row.get("ssl_mode");
        let ssl_mode = match ssl_str.as_str() {
            "disable" => SslMode::Disable,
            "require" => SslMode::Require,
            "verify_ca" => SslMode::VerifyCa,
            _ => SslMode::Prefer,
        };
        let ssh_json: String = row.get("ssh_json");
        let ssh: SshConfig = serde_json::from_str(&ssh_json).unwrap_or_else(|_| SshConfig {
            enabled: false,
            host: String::new(),
            port: 22,
            username: String::new(),
            auth_method: SshAuthMethod::Password,
            private_key_path: None,
            strict_host_key_checking: true,
            jump_host: None,
            jump_port: None,
            jump_username: None,
            jump_auth_method: None,
            jump_private_key_path: None,
            keepalive_secs: Some(30),
        });

        let opt_rows = sqlx::query(
            "SELECT opt_key, opt_value FROM connection_options WHERE profile_id = ?",
        )
        .bind(&id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        let mut options = HashMap::new();
        for o in opt_rows {
            options.insert(o.get::<String, _>("opt_key"), o.get::<String, _>("opt_value"));
        }

        let http_tunnel_json: String = row
            .try_get("http_tunnel_json")
            .unwrap_or_else(|_| "{}".to_string());
        let http_tunnel: HttpTunnelConfig =
            serde_json::from_str(&http_tunnel_json).unwrap_or_default();
        let has_http_tunnel_secret = row
            .try_get::<i64, _>("has_http_tunnel_secret")
            .unwrap_or(0)
            != 0;
        let vpn_json: String = row
            .try_get("vpn_json")
            .unwrap_or_else(|_| "{}".to_string());
        let vpn: VpnConfig = serde_json::from_str(&vpn_json).unwrap_or_default();
        let has_vpn_secret = row.try_get::<i64, _>("has_vpn_secret").unwrap_or(0) != 0;
        let has_vpn_config_text = row
            .try_get::<i64, _>("has_vpn_config_text")
            .unwrap_or(0)
            != 0;

        Ok(ConnectionProfile {
            id,
            name: row.get("name"),
            group_id: row.get("group_id"),
            color: row.get("color"),
            is_favorite: row.get::<i64, _>("is_favorite") != 0,
            engine,
            host: row.get("host"),
            port: row.get::<i64, _>("port") as u16,
            username: row.get("username"),
            default_database: row.get("default_database"),
            file_path: row.get("file_path"),
            create_if_missing: row.get::<i64, _>("create_if_missing") != 0,
            ssl_mode,
            ssl_ca_cert_path: row.get("ssl_ca_cert_path"),
            charset: row.get("charset"),
            connect_timeout_secs: row.get::<i64, _>("connect_timeout_secs") as u32,
            query_timeout_secs: row.get::<i64, _>("query_timeout_secs") as u32,
            read_only: row.get::<i64, _>("read_only") != 0,
            confirm_destructive: row.get::<i64, _>("confirm_destructive") != 0,
            requires_vpn: row.try_get::<i64, _>("requires_vpn").unwrap_or(0) != 0,
            notes: row.try_get::<Option<String>, _>("notes").ok().flatten(),
            ssh,
            http_tunnel,
            vpn,
            options,
            has_db_password: row.get::<i64, _>("has_db_password") != 0,
            has_ssh_password: row.get::<i64, _>("has_ssh_password") != 0,
            has_ssh_passphrase: row.get::<i64, _>("has_ssh_passphrase") != 0,
            has_jump_secret: row.get::<i64, _>("has_jump_secret") != 0,
            has_http_tunnel_secret,
            has_vpn_secret,
            has_vpn_config_text,
            last_connected_at: row.get("last_connected_at"),
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        })
    }

    pub async fn save_profile(
        &self,
        input: ConnectionInput,
        vault: &CredentialVault,
    ) -> AppResult<ConnectionProfile> {
        let trimmed_name = input.name.trim().to_string();
        if trimmed_name.is_empty() {
            return Err(AppError::validation("Connection name is required."));
        }
        if input.engine == DatabaseEngine::Sqlite {
            if input.file_path.as_deref().unwrap_or("").trim().is_empty() {
                return Err(AppError::validation("SQLite database file path is required."));
            }
        } else if input.host.trim().is_empty() {
            return Err(AppError::validation("Database host is required."));
        }

        let now = Utc::now().to_rfc3339();
        let existing = if let Some(ref id) = input.id {
            self.get_profile(id).await.ok()
        } else {
            None
        };
        let profile_id = input.id.unwrap_or_else(|| Uuid::new_v4().to_string());

        // Manage secrets exclusively in OS Credential Vault
        let mut has_db_password = existing.as_ref().map(|p| p.has_db_password).unwrap_or(false);
        if input.clear_db_password.unwrap_or(false) {
            vault.delete_secret(&profile_id, SecretKind::DbPassword)?;
            has_db_password = false;
        } else if let Some(ref pwd) = input.db_password {
            if !pwd.is_empty() {
                vault.set_secret(&profile_id, SecretKind::DbPassword, pwd)?;
                has_db_password = true;
            }
        }

        let mut has_ssh_password = existing.as_ref().map(|p| p.has_ssh_password).unwrap_or(false);
        if let Some(ref spwd) = input.ssh_password {
            if !spwd.is_empty() {
                vault.set_secret(&profile_id, SecretKind::SshPassword, spwd)?;
                has_ssh_password = true;
            }
        }

        let mut has_ssh_passphrase = existing
            .as_ref()
            .map(|p| p.has_ssh_passphrase)
            .unwrap_or(false);
        if let Some(ref pass) = input.ssh_passphrase {
            if !pass.is_empty() {
                vault.set_secret(&profile_id, SecretKind::SshPassphrase, pass)?;
                has_ssh_passphrase = true;
            }
        }

        let mut has_jump_secret = existing.as_ref().map(|p| p.has_jump_secret).unwrap_or(false);
        if let Some(ref jsec) = input.jump_secret {
            if !jsec.is_empty() {
                vault.set_secret(&profile_id, SecretKind::JumpSecret, jsec)?;
                has_jump_secret = true;
            }
        }
        let mut has_http_tunnel_secret = existing
            .as_ref()
            .map(|p| p.has_http_tunnel_secret)
            .unwrap_or(false);
        if let Some(ref hsec) = input.http_tunnel_secret {
            if !hsec.trim().is_empty() {
                vault.set_secret(&profile_id, SecretKind::HttpTunnelSecret, hsec.trim())?;
                has_http_tunnel_secret = true;
            }
        }
        let http_tunnel = input
            .http_tunnel
            .clone()
            .or_else(|| existing.as_ref().map(|p| p.http_tunnel.clone()))
            .unwrap_or_default();
        let http_tunnel_json =
            serde_json::to_string(&http_tunnel).unwrap_or_else(|_| "{}".to_string());

        let mut has_vpn_secret = existing.as_ref().map(|p| p.has_vpn_secret).unwrap_or(false);
        if let Some(ref vsec) = input.vpn_secret {
            if !vsec.is_empty() {
                vault.set_secret(&profile_id, SecretKind::VpnSecret, vsec)?;
                has_vpn_secret = true;
            }
        }
        let mut has_vpn_config_text = existing
            .as_ref()
            .map(|p| p.has_vpn_config_text)
            .unwrap_or(false);
        if let Some(ref vcfg) = input.vpn_config_text {
            if !vcfg.trim().is_empty() {
                vault.set_secret(&profile_id, SecretKind::VpnConfigText, vcfg)?;
                has_vpn_config_text = true;
            }
        }
        let vpn = input
            .vpn
            .clone()
            .or_else(|| existing.as_ref().map(|p| p.vpn.clone()))
            .unwrap_or_default();
        let vpn_json = serde_json::to_string(&vpn).unwrap_or_else(|_| "{}".to_string());

        let ssl_str = match input.ssl_mode {
            SslMode::Disable => "disable",
            SslMode::Prefer => "prefer",
            SslMode::Require => "require",
            SslMode::VerifyCa => "verify_ca",
        };
        let ssh_json = serde_json::to_string(&input.ssh).unwrap_or_else(|_| "{}".to_string());
        let created_at = existing
            .as_ref()
            .map(|p| p.created_at.clone())
            .unwrap_or_else(|| now.clone());

        let normalized_notes = input
            .notes
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let requires_vpn = input.requires_vpn.unwrap_or(false);

        sqlx::query(
            r#"
            INSERT INTO connection_profiles (
                id, name, group_id, color, is_favorite, engine, host, port, username,
                default_database, file_path, create_if_missing, ssl_mode, ssl_ca_cert_path,
                charset, connect_timeout_secs, query_timeout_secs, read_only, confirm_destructive,
                requires_vpn, notes,
                ssh_json, http_tunnel_json, vpn_json, has_db_password, has_ssh_password, has_ssh_passphrase, has_jump_secret, has_http_tunnel_secret, has_vpn_secret, has_vpn_config_text,
                created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                group_id = excluded.group_id,
                color = excluded.color,
                is_favorite = excluded.is_favorite,
                engine = excluded.engine,
                host = excluded.host,
                port = excluded.port,
                username = excluded.username,
                default_database = excluded.default_database,
                file_path = excluded.file_path,
                create_if_missing = excluded.create_if_missing,
                ssl_mode = excluded.ssl_mode,
                ssl_ca_cert_path = excluded.ssl_ca_cert_path,
                charset = excluded.charset,
                connect_timeout_secs = excluded.connect_timeout_secs,
                query_timeout_secs = excluded.query_timeout_secs,
                read_only = excluded.read_only,
                confirm_destructive = excluded.confirm_destructive,
                requires_vpn = excluded.requires_vpn,
                notes = excluded.notes,
                ssh_json = excluded.ssh_json,
                http_tunnel_json = excluded.http_tunnel_json,
                vpn_json = excluded.vpn_json,
                has_db_password = excluded.has_db_password,
                has_ssh_password = excluded.has_ssh_password,
                has_ssh_passphrase = excluded.has_ssh_passphrase,
                has_jump_secret = excluded.has_jump_secret,
                has_http_tunnel_secret = excluded.has_http_tunnel_secret,
                has_vpn_secret = excluded.has_vpn_secret,
                has_vpn_config_text = excluded.has_vpn_config_text,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&profile_id)
        .bind(&trimmed_name)
        .bind(&input.group_id)
        .bind(if input.color.is_empty() { "#3b82f6" } else { &input.color })
        .bind(if input.is_favorite { 1_i64 } else { 0_i64 })
        .bind(input.engine.as_str())
        .bind(input.host.trim())
        .bind(input.port as i64)
        .bind(input.username.trim())
        .bind(input.default_database.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .bind(input.file_path.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .bind(if input.create_if_missing.unwrap_or(true) { 1_i64 } else { 0_i64 })
        .bind(ssl_str)
        .bind(input.ssl_ca_cert_path.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .bind(input.charset.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .bind(input.connect_timeout_secs.unwrap_or(15) as i64)
        .bind(input.query_timeout_secs.unwrap_or(30) as i64)
        .bind(if input.read_only { 1_i64 } else { 0_i64 })
        .bind(if input.confirm_destructive { 1_i64 } else { 0_i64 })
        .bind(if requires_vpn { 1_i64 } else { 0_i64 })
        .bind(&normalized_notes)
        .bind(&ssh_json)
        .bind(&http_tunnel_json)
        .bind(&vpn_json)
        .bind(if has_db_password { 1_i64 } else { 0_i64 })
        .bind(if has_ssh_password { 1_i64 } else { 0_i64 })
        .bind(if has_ssh_passphrase { 1_i64 } else { 0_i64 })
        .bind(if has_jump_secret { 1_i64 } else { 0_i64 })
        .bind(if has_http_tunnel_secret { 1_i64 } else { 0_i64 })
        .bind(if has_vpn_secret { 1_i64 } else { 0_i64 })
        .bind(if has_vpn_config_text { 1_i64 } else { 0_i64 })
        .bind(&created_at)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        if let Some(opts) = input.options {
            sqlx::query("DELETE FROM connection_options WHERE profile_id = ?")
                .bind(&profile_id)
                .execute(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
            for (k, v) in opts {
                sqlx::query(
                    "INSERT INTO connection_options (profile_id, opt_key, opt_value) VALUES (?, ?, ?)",
                )
                .bind(&profile_id)
                .bind(k)
                .bind(v)
                .execute(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
            }
        }

        self.append_log(
            "INFO",
            "connection",
            Some(&trimmed_name),
            &format!("Saved connection profile '{}' ({})", trimmed_name, input.engine.display_name()),
        );
        self.get_profile(&profile_id).await
    }

    /// Duplicates a connection configuration including its options and vault secrets
    /// (copied securely within the OS Credential Vault without persisting raw secrets to SQLite).
    pub async fn duplicate_profile(
        &self,
        profile_id: &str,
        vault: &CredentialVault,
    ) -> AppResult<ConnectionProfile> {
        let orig = self.get_profile(profile_id).await?;
        let new_id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let ssl_str = match orig.ssl_mode {
            SslMode::Disable => "disable",
            SslMode::Prefer => "prefer",
            SslMode::Require => "require",
            SslMode::VerifyCa => "verify_ca",
        };
        let ssh_json = serde_json::to_string(&orig.ssh).unwrap_or_else(|_| "{}".to_string());
        let http_tunnel_json =
            serde_json::to_string(&orig.http_tunnel).unwrap_or_else(|_| "{}".to_string());
        let vpn_json = serde_json::to_string(&orig.vpn).unwrap_or_else(|_| "{}".to_string());
        let dup_name = format!("{} (Copy)", orig.name);

        let copy_res: AppResult<(bool, bool, bool, bool, bool, bool, bool)> = (|| {
            let has_db_password = vault.copy_secret(profile_id, &new_id, SecretKind::DbPassword)?;
            let has_ssh_password =
                vault.copy_secret(profile_id, &new_id, SecretKind::SshPassword)?;
            let has_ssh_passphrase =
                vault.copy_secret(profile_id, &new_id, SecretKind::SshPassphrase)?;
            let has_jump_secret = vault.copy_secret(profile_id, &new_id, SecretKind::JumpSecret)?;
            let has_http_tunnel_secret =
                vault.copy_secret(profile_id, &new_id, SecretKind::HttpTunnelSecret)?;
            let has_vpn_secret = vault.copy_secret(profile_id, &new_id, SecretKind::VpnSecret)?;
            let has_vpn_config_text =
                vault.copy_secret(profile_id, &new_id, SecretKind::VpnConfigText)?;
            Ok((
                has_db_password,
                has_ssh_password,
                has_ssh_passphrase,
                has_jump_secret,
                has_http_tunnel_secret,
                has_vpn_secret,
                has_vpn_config_text,
            ))
        })();

        let (
            has_db_password,
            has_ssh_password,
            has_ssh_passphrase,
            has_jump_secret,
            has_http_tunnel_secret,
            has_vpn_secret,
            has_vpn_config_text,
        ) = match copy_res {
            Ok(flags) => flags,
            Err(e) => {
                let _ = vault.delete_all_for_profile(&new_id);
                return Err(e);
            }
        };

        let insert_res = sqlx::query(
            r#"
            INSERT INTO connection_profiles (
                id, name, group_id, color, is_favorite, engine, host, port, username,
                default_database, file_path, create_if_missing, ssl_mode, ssl_ca_cert_path,
                charset, connect_timeout_secs, query_timeout_secs, read_only, confirm_destructive,
                requires_vpn, notes,
                ssh_json, http_tunnel_json, vpn_json,
                has_db_password, has_ssh_password, has_ssh_passphrase, has_jump_secret, has_http_tunnel_secret, has_vpn_secret, has_vpn_config_text,
                created_at, updated_at
            ) VALUES (?, ?, ?, ?, 0, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&new_id)
        .bind(&dup_name)
        .bind(&orig.group_id)
        .bind(&orig.color)
        .bind(orig.engine.as_str())
        .bind(&orig.host)
        .bind(orig.port as i64)
        .bind(&orig.username)
        .bind(&orig.default_database)
        .bind(&orig.file_path)
        .bind(if orig.create_if_missing { 1_i64 } else { 0_i64 })
        .bind(ssl_str)
        .bind(&orig.ssl_ca_cert_path)
        .bind(&orig.charset)
        .bind(orig.connect_timeout_secs as i64)
        .bind(orig.query_timeout_secs as i64)
        .bind(if orig.read_only { 1_i64 } else { 0_i64 })
        .bind(if orig.confirm_destructive { 1_i64 } else { 0_i64 })
        .bind(if orig.requires_vpn { 1_i64 } else { 0_i64 })
        .bind(&orig.notes)
        .bind(&ssh_json)
        .bind(&http_tunnel_json)
        .bind(&vpn_json)
        .bind(if has_db_password { 1_i64 } else { 0_i64 })
        .bind(if has_ssh_password { 1_i64 } else { 0_i64 })
        .bind(if has_ssh_passphrase { 1_i64 } else { 0_i64 })
        .bind(if has_jump_secret { 1_i64 } else { 0_i64 })
        .bind(if has_http_tunnel_secret { 1_i64 } else { 0_i64 })
        .bind(if has_vpn_secret { 1_i64 } else { 0_i64 })
        .bind(if has_vpn_config_text { 1_i64 } else { 0_i64 })
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"));

        if let Err(e) = insert_res {
            let _ = vault.delete_all_for_profile(&new_id);
            return Err(e);
        }

        for (k, v) in orig.options {
            if let Err(e) = sqlx::query(
                "INSERT INTO connection_options (profile_id, opt_key, opt_value) VALUES (?, ?, ?)",
            )
            .bind(&new_id)
            .bind(k)
            .bind(v)
            .execute(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))
            {
                let _ = sqlx::query("DELETE FROM connection_profiles WHERE id = ?")
                    .bind(&new_id)
                    .execute(&self.pool)
                    .await;
                let _ = vault.delete_all_for_profile(&new_id);
                return Err(e);
            }
        }

        self.get_profile(&new_id).await
    }

    pub async fn delete_profile(
        &self,
        profile_id: &str,
        delete_credentials: bool,
        vault: &CredentialVault,
    ) -> AppResult<()> {
        if delete_credentials {
            vault.delete_all_for_profile(profile_id)?;
        }
        sqlx::query("DELETE FROM connection_profiles WHERE id = ?")
            .bind(profile_id)
            .execute(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        Ok(())
    }

    pub async fn touch_last_connected(&self, profile_id: &str) -> AppResult<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query("UPDATE connection_profiles SET last_connected_at = ? WHERE id = ?")
            .bind(now)
            .bind(profile_id)
            .execute(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        Ok(())
    }

    pub async fn record_query_history(&self, entry: &QueryHistoryEntry) -> AppResult<()> {
        let settings = self.get_settings().await?;
        if settings.exclude_sensitive_history && contains_sensitive_sql(&entry.sql_text) {
            return Ok(());
        }

        let clean_sql = redact_sensitive(&entry.sql_text, &[]);
        let clean_err = entry
            .error_message
            .as_deref()
            .map(|e| redact_sensitive(e, &[]));

        sqlx::query(
            r#"
            INSERT INTO query_history (
                id, profile_id, profile_name, engine, database_name, sql_text,
                duration_ms, row_count, status, error_message, is_favorite, executed_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&entry.id)
        .bind(&entry.profile_id)
        .bind(&entry.profile_name)
        .bind(&entry.engine)
        .bind(&entry.database_name)
        .bind(&clean_sql)
        .bind(entry.duration_ms as i64)
        .bind(entry.row_count.map(|c| c as i64))
        .bind(&entry.status)
        .bind(&clean_err)
        .bind(if entry.is_favorite { 1_i64 } else { 0_i64 })
        .bind(&entry.executed_at)
        .execute(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(())
    }

    pub async fn list_query_history(
        &self,
        search: Option<&str>,
        profile_id: Option<&str>,
        favorites_only: bool,
        limit: u32,
    ) -> AppResult<Vec<QueryHistoryEntry>> {
        let mut sql = String::from("SELECT * FROM query_history WHERE 1=1");
        if search.is_some() {
            sql.push_str(" AND sql_text LIKE ?");
        }
        if profile_id.is_some() {
            sql.push_str(" AND profile_id = ?");
        }
        if favorites_only {
            sql.push_str(" AND is_favorite = 1");
        }
        sql.push_str(" ORDER BY executed_at DESC LIMIT ?");

        let mut q = sqlx::query(&sql);
        if let Some(s) = search {
            q = q.bind(format!("%{}%", s));
        }
        if let Some(pid) = profile_id {
            q = q.bind(pid);
        }
        q = q.bind(limit.clamp(1, 1000) as i64);

        let rows = q
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(rows
            .into_iter()
            .map(|r| QueryHistoryEntry {
                id: r.get("id"),
                profile_id: r.get("profile_id"),
                profile_name: r.get("profile_name"),
                engine: r.get("engine"),
                database_name: r.get("database_name"),
                sql_text: r.get("sql_text"),
                duration_ms: r.get::<i64, _>("duration_ms") as u64,
                row_count: r.get::<Option<i64>, _>("row_count").map(|v| v as u64),
                status: r.get("status"),
                error_message: r.get("error_message"),
                is_favorite: r.get::<i64, _>("is_favorite") != 0,
                executed_at: r.get("executed_at"),
            })
            .collect())
    }

    pub async fn toggle_history_favorite(&self, id: &str, is_favorite: bool) -> AppResult<()> {
        sqlx::query("UPDATE query_history SET is_favorite = ? WHERE id = ?")
            .bind(if is_favorite { 1_i64 } else { 0_i64 })
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        Ok(())
    }

    pub async fn clear_query_history(&self, keep_favorites: bool) -> AppResult<()> {
        if keep_favorites {
            sqlx::query("DELETE FROM query_history WHERE is_favorite = 0")
                .execute(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        } else {
            sqlx::query("DELETE FROM query_history")
                .execute(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        }
        Ok(())
    }

    pub async fn list_snippets(&self) -> AppResult<Vec<SqlSnippet>> {
        let rows = sqlx::query(
            "SELECT * FROM sql_snippets ORDER BY is_builtin DESC, category ASC, title ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(rows
            .into_iter()
            .map(|r| SqlSnippet {
                id: r.get("id"),
                title: r.get("title"),
                category: r.get("category"),
                dialect: r.get("dialect"),
                sql_template: r.get("sql_template"),
                description: r.get("description"),
                is_builtin: r.get::<i64, _>("is_builtin") != 0,
            })
            .collect())
    }

    pub async fn save_snippet(&self, snippet: SqlSnippet) -> AppResult<SqlSnippet> {
        let id = if snippet.id.trim().is_empty() {
            Uuid::new_v4().to_string()
        } else {
            snippet.id.clone()
        };
        sqlx::query(
            r#"
            INSERT INTO sql_snippets (id, title, category, dialect, sql_template, description, is_builtin)
            VALUES (?, ?, ?, ?, ?, ?, 0)
            ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                category = excluded.category,
                dialect = excluded.dialect,
                sql_template = excluded.sql_template,
                description = excluded.description
            "#,
        )
        .bind(&id)
        .bind(snippet.title.trim())
        .bind(snippet.category.trim())
        .bind(snippet.dialect.trim())
        .bind(&snippet.sql_template)
        .bind(&snippet.description)
        .execute(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(SqlSnippet { id, ..snippet })
    }

    pub async fn delete_snippet(&self, id: &str) -> AppResult<()> {
        sqlx::query("DELETE FROM sql_snippets WHERE id = ? AND is_builtin = 0")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        Ok(())
    }

    pub async fn list_saved_queries(&self) -> AppResult<Vec<SavedQuery>> {
        let rows = sqlx::query("SELECT * FROM saved_queries ORDER BY updated_at DESC")
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(rows
            .into_iter()
            .map(|r| SavedQuery {
                id: r.get("id"),
                name: r.get("name"),
                profile_id: r.get("profile_id"),
                database_name: r.get("database_name"),
                sql_text: r.get("sql_text"),
                updated_at: r.get("updated_at"),
            })
            .collect())
    }

    pub async fn save_named_query(&self, query: SavedQuery) -> AppResult<SavedQuery> {
        let id = if query.id.trim().is_empty() {
            Uuid::new_v4().to_string()
        } else {
            query.id.clone()
        };
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            r#"
            INSERT INTO saved_queries (id, name, profile_id, database_name, sql_text, updated_at)
            VALUES (?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                profile_id = excluded.profile_id,
                database_name = excluded.database_name,
                sql_text = excluded.sql_text,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&id)
        .bind(query.name.trim())
        .bind(&query.profile_id)
        .bind(&query.database_name)
        .bind(&query.sql_text)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(SavedQuery {
            id,
            updated_at: now,
            ..query
        })
    }

    pub async fn get_settings(&self) -> AppResult<AppSettings> {
        let row = sqlx::query("SELECT value_json FROM app_settings WHERE key = 'global'")
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        if let Some(r) = row {
            let json: String = r.get("value_json");
            if let Ok(settings) = serde_json::from_str::<AppSettings>(&json) {
                return Ok(settings);
            }
        }
        Ok(AppSettings::default())
    }

    pub async fn save_settings(&self, settings: &AppSettings) -> AppResult<AppSettings> {
        let json = serde_json::to_string(settings)
            .map_err(|e| AppError::new(ErrorCategory::InternalError, e.to_string()))?;

        sqlx::query(
            "INSERT INTO app_settings (key, value_json) VALUES ('global', ?)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
        )
        .bind(json)
        .execute(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(settings.clone())
    }

    pub async fn list_import_templates(&self) -> AppResult<Vec<ImportMappingTemplate>> {
        let rows = sqlx::query("SELECT * FROM import_templates ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let json: String = r.get("config_json");
            let mappings: Vec<ImportColumnMapping> =
                serde_json::from_str(&json).unwrap_or_default();
            out.push(ImportMappingTemplate {
                id: r.get("id"),
                name: r.get("name"),
                mappings,
                created_at: r.get("created_at"),
            });
        }
        Ok(out)
    }

    pub async fn save_import_template(
        &self,
        name: String,
        mappings: Vec<ImportColumnMapping>,
    ) -> AppResult<ImportMappingTemplate> {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return Err(AppError::validation("Template name is required."));
        }
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let json = serde_json::to_string(&mappings)
            .map_err(|e| AppError::new(ErrorCategory::InternalError, e.to_string()))?;

        sqlx::query(
            "INSERT INTO import_templates (id, name, config_json, created_at) VALUES (?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&trimmed)
        .bind(json)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(ImportMappingTemplate {
            id,
            name: trimmed,
            mappings,
            created_at: now,
        })
    }

    pub async fn delete_import_template(&self, id: &str) -> AppResult<()> {
        sqlx::query("DELETE FROM import_templates WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        Ok(())
    }

    pub async fn list_compare_profiles(&self) -> AppResult<Vec<CompareProfile>> {
        let rows = sqlx::query("SELECT * FROM compare_profiles ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(rows
            .into_iter()
            .map(|r| {
                let raw_json: String = r.get("config_json");
                let mode = serde_json::from_str::<serde_json::Value>(&raw_json)
                    .ok()
                    .and_then(|v| v.get("mode").and_then(|m| m.as_str()).map(|s| s.to_string()))
                    .unwrap_or_else(|| "schema".to_string());
                CompareProfile {
                    id: r.get("id"),
                    name: r.get("name"),
                    mode,
                    config_json: raw_json,
                    created_at: r.get("created_at"),
                }
            })
            .collect())
    }

    pub async fn save_compare_profile(
        &self,
        name: String,
        config_json: String,
    ) -> AppResult<CompareProfile> {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return Err(AppError::validation("Compare profile name is required."));
        }
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let mode = serde_json::from_str::<serde_json::Value>(&config_json)
            .ok()
            .and_then(|v| v.get("mode").and_then(|m| m.as_str()).map(|s| s.to_string()))
            .unwrap_or_else(|| "schema".to_string());

        sqlx::query(
            "INSERT INTO compare_profiles (id, name, config_json, created_at) VALUES (?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&trimmed)
        .bind(&config_json)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(CompareProfile {
            id,
            name: trimmed,
            mode,
            config_json,
            created_at: now,
        })
    }

    pub async fn delete_compare_profile(&self, id: &str) -> AppResult<()> {
        sqlx::query("DELETE FROM compare_profiles WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        Ok(())
    }

    pub async fn list_workspace_sessions(&self) -> AppResult<Vec<WorkspaceSession>> {
        let rows = sqlx::query(
            "SELECT id, name, state_json, updated_at FROM workspace_sessions ORDER BY updated_at DESC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        Ok(rows
            .into_iter()
            .map(|r| WorkspaceSession {
                id: r.get("id"),
                name: r.get("name"),
                state_json: r.get("state_json"),
                updated_at: r.get("updated_at"),
            })
            .collect())
    }

    /// Saves (or overwrites by name) a workspace layout. Callers must never include secrets.
    pub async fn save_workspace_session(
        &self,
        name: String,
        state_json: String,
    ) -> AppResult<WorkspaceSession> {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return Err(AppError::validation("Workspace name is required."));
        }
        if state_json.len() > 2_000_000 {
            return Err(AppError::validation("Workspace state is too large to save."));
        }
        serde_json::from_str::<serde_json::Value>(&state_json)
            .map_err(|e| AppError::validation(format!("Workspace state is not valid JSON: {}", e)))?;

        let now = Utc::now().to_rfc3339();
        let existing: Option<String> =
            sqlx::query_scalar("SELECT id FROM workspace_sessions WHERE name = ?")
                .bind(&trimmed)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        let id = existing.unwrap_or_else(|| Uuid::new_v4().to_string());

        sqlx::query(
            "INSERT INTO workspace_sessions (id, name, state_json, updated_at) VALUES (?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET state_json = excluded.state_json, updated_at = excluded.updated_at",
        )
        .bind(&id)
        .bind(&trimmed)
        .bind(&state_json)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;

        Ok(WorkspaceSession {
            id,
            name: trimmed,
            state_json,
            updated_at: now,
        })
    }

    pub async fn delete_workspace_session(&self, id: &str) -> AppResult<()> {
        sqlx::query("DELETE FROM workspace_sessions WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "local-sqlite"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn test_profile_save_and_duplicate_copies_secrets_and_options() {
        let dir = tempdir().unwrap();
        let store = LocalStore::init(&dir.path().join("meta.sqlite"))
            .await
            .unwrap();
        let vault = CredentialVault::new_in_memory();

        let mut opts = HashMap::new();
        opts.insert("schema".to_string(), "rtlh".to_string());

        let input = ConnectionInput {
            id: None,
            name: "Local MySQL".into(),
            group_id: None,
            color: "#3b82f6".into(),
            is_favorite: true,
            engine: DatabaseEngine::Mysql,
            host: "127.0.0.1".into(),
            port: 3306,
            username: "root".into(),
            db_password: Some("super_secret".into()),
            clear_db_password: None,
            default_database: Some("app_db".into()),
            file_path: None,
            create_if_missing: None,
            ssl_mode: SslMode::Prefer,
            ssl_ca_cert_path: None,
            charset: None,
            connect_timeout_secs: Some(10),
            query_timeout_secs: Some(30),
            read_only: false,
            confirm_destructive: true,
            requires_vpn: Some(true),
            notes: Some("Dev database".into()),
            ssh: SshConfig::default(),
            ssh_password: Some("ssh_secret".into()),
            ssh_passphrase: Some("ssh_pass".into()),
            jump_secret: None,
            http_tunnel: None,
            http_tunnel_secret: None,
            vpn: None,
            vpn_secret: None,
            vpn_config_text: None,
            options: Some(opts),
        };

        let saved = store.save_profile(input, &vault).await.unwrap();
        assert!(saved.has_db_password);
        assert!(saved.has_ssh_password);
        assert!(saved.has_ssh_passphrase);
        assert_eq!(
            vault.get_secret(&saved.id, SecretKind::DbPassword).unwrap(),
            Some("super_secret".to_string())
        );

        let dup = store.duplicate_profile(&saved.id, &vault).await.unwrap();
        assert!(dup.has_db_password);
        assert!(dup.has_ssh_password);
        assert!(dup.has_ssh_passphrase);
        assert!(!dup.has_jump_secret);
        assert_eq!(
            vault.get_secret(&dup.id, SecretKind::DbPassword).unwrap(),
            Some("super_secret".to_string())
        );
        assert_eq!(
            vault.get_secret(&dup.id, SecretKind::SshPassword).unwrap(),
            Some("ssh_secret".to_string())
        );
        assert_eq!(
            vault.get_secret(&dup.id, SecretKind::SshPassphrase).unwrap(),
            Some("ssh_pass".to_string())
        );
        assert_eq!(dup.options.get("schema").map(String::as_str), Some("rtlh"));
    }
}
