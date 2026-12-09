use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use sqlx::pool::PoolConnection;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgRow, PgSslMode};
use sqlx::types::Decimal;
use sqlx::{Column, PgPool, Postgres, Row, TypeInfo, ValueRef};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::drivers::{format_hex_preview, DatabaseDriver, DriverSession};
use crate::error::{AppError, AppResult, ErrorCategory};
use crate::models::{
    ColumnInfo, ColumnMeta, ConstraintInfo, DataPage, DataPreviewRequest, DatabaseEngine,
    DatabaseItem, DriverCapabilities, ExportScope, ForeignKeyRelation, IndexInfo, ObjectItem,
    QueryOptions, ResolvedConnectionConfig, SchemaExportOptions, SchemaItem, SchemaObjects,
    ServerInfo, SslMode, StatementResult, TableRef, TableStructure,
};
use crate::query::{
    build_order_clause, build_where_clause, escape_sql_literal, is_select_like,
    qualified_table_name, quote_ident, split_sql_statements,
};
use crate::security::validate_safe_file_path;

pub struct PostgresDriver {
    is_cockroach: bool,
}

impl PostgresDriver {
    pub fn new(is_cockroach: bool) -> Self {
        Self { is_cockroach }
    }

    fn caps(is_cockroach: bool) -> DriverCapabilities {
        DriverCapabilities {
            engine: if is_cockroach {
                DatabaseEngine::Cockroachdb
            } else {
                DatabaseEngine::Postgres
            },
            supports_databases: true,
            supports_schemas: true,
            supports_views: true,
            supports_materialized_views: true,
            supports_routines: !is_cockroach,
            supports_triggers: !is_cockroach,
            supports_sequences: true,
            supports_transactions: true,
            supports_explain: true,
            supports_explain_analyze: true,
            supports_ssh_tunnel: true,
            supports_ssl: true,
            supports_users_roles: true,
            identifier_quote: "\"".to_string(),
        }
    }

    fn build_connect_options(
        config: &ResolvedConnectionConfig,
        is_cockroach: bool,
    ) -> AppResult<PgConnectOptions> {
        let ssl_mode = match config.profile.ssl_mode {
            SslMode::Disable => PgSslMode::Disable,
            SslMode::Prefer => PgSslMode::Prefer,
            SslMode::Require => PgSslMode::Require,
            SslMode::VerifyCa => PgSslMode::VerifyCa,
        };

        let fallback_db = if is_cockroach { "defaultdb" } else { "postgres" };
        let default_port = if is_cockroach { 26257 } else { 5432 };

        let db_name = config
            .profile
            .default_database
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_db);

        let mut opts = PgConnectOptions::new()
            .host(&config.effective_host)
            .port(if config.effective_port == 0 {
                default_port
            } else {
                config.effective_port
            })
            .username(&config.profile.username)
            .database(db_name)
            .ssl_mode(ssl_mode);

        if let Some(ref pwd) = config.db_password {
            opts = opts.password(pwd);
        }
        if let Some(ref ca) = config
            .profile
            .ssl_ca_cert_path
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            let p = validate_safe_file_path(ca)?;
            opts = opts.ssl_root_cert(p);
        }

        Ok(opts)
    }

    async fn build_pool(
        config: &ResolvedConnectionConfig,
        is_cockroach: bool,
    ) -> AppResult<PgPool> {
        let opts = Self::build_connect_options(config, is_cockroach)?;
        let label = if is_cockroach { "CockroachDB" } else { "PostgreSQL" };
        let timeout_secs = config.profile.connect_timeout_secs.max(5) as u64;
        PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(timeout_secs))
            .connect_with(opts)
            .await
            .map_err(|e| AppError::from_sqlx(e, label))
    }
}

#[async_trait]
impl DatabaseDriver for PostgresDriver {
    fn capabilities(&self) -> DriverCapabilities {
        Self::caps(self.is_cockroach)
    }

    async fn test_connection(&self, config: &ResolvedConnectionConfig) -> AppResult<ServerInfo> {
        let start = Instant::now();
        let label = if self.is_cockroach {
            "CockroachDB"
        } else {
            "PostgreSQL"
        };
        let pool = Self::build_pool(config, self.is_cockroach).await?;
        let row = sqlx::query(
            "SELECT version() AS full_ver, current_user AS usr, current_database() AS db",
        )
        .fetch_one(&pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, label))?;

        let ver: String = row.try_get("full_ver").unwrap_or_else(|_| label.into());
        let short_ver = ver.split(',').next().unwrap_or(&ver).trim().to_string();
        let usr: Option<String> = row.try_get("usr").ok();
        let db: Option<String> = row.try_get("db").ok();
        pool.close().await;

        Ok(ServerInfo {
            engine: if self.is_cockroach {
                DatabaseEngine::Cockroachdb
            } else {
                DatabaseEngine::Postgres
            },
            version: short_ver,
            current_user: usr,
            active_database: db,
            host_summary: format!("{}:{}", config.profile.host, config.profile.port),
            via_ssh_tunnel: config.profile.ssh.enabled,
            latency_ms: start.elapsed().as_millis() as u64,
            read_only: config.profile.read_only,
        })
    }

    async fn connect(
        &self,
        config: &ResolvedConnectionConfig,
    ) -> AppResult<Box<dyn DriverSession>> {
        let start = Instant::now();
        let label = if self.is_cockroach {
            "CockroachDB"
        } else {
            "PostgreSQL"
        };
        let pool = Self::build_pool(config, self.is_cockroach).await?;
        let row = sqlx::query(
            "SELECT version() AS full_ver, current_user AS usr, current_database() AS db",
        )
        .fetch_one(&pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, label))?;

        let ver: String = row.try_get("full_ver").unwrap_or_else(|_| label.into());
        let short_ver = ver.split(',').next().unwrap_or(&ver).trim().to_string();
        let usr: Option<String> = row.try_get("usr").ok();
        let db: Option<String> = row.try_get("db").ok();

        let info = ServerInfo {
            engine: if self.is_cockroach {
                DatabaseEngine::Cockroachdb
            } else {
                DatabaseEngine::Postgres
            },
            version: short_ver,
            current_user: usr,
            active_database: db,
            host_summary: format!("{}:{}", config.profile.host, config.profile.port),
            via_ssh_tunnel: config.profile.ssh.enabled,
            latency_ms: start.elapsed().as_millis() as u64,
            read_only: config.profile.read_only,
        };

        let base_opts = Self::build_connect_options(config, self.is_cockroach)?;
        let default_db = info
            .active_database
            .clone()
            .unwrap_or_else(|| if self.is_cockroach { "defaultdb".into() } else { "postgres".into() });
        let connect_timeout_secs = config.profile.connect_timeout_secs.max(5) as u64;

        Ok(Box::new(PostgresSession {
            pool,
            base_opts,
            default_db,
            connect_timeout_secs,
            db_pools: Arc::new(Mutex::new(HashMap::new())),
            server_info: info,
            is_cockroach: self.is_cockroach,
            tx_conn: Arc::new(Mutex::new(None)),
            active_pid: Arc::new(AtomicI32::new(0)),
        }))
    }
}

pub struct PostgresSession {
    pool: PgPool,
    base_opts: PgConnectOptions,
    default_db: String,
    connect_timeout_secs: u64,
    db_pools: Arc<Mutex<HashMap<String, PgPool>>>,
    server_info: ServerInfo,
    is_cockroach: bool,
    tx_conn: Arc<Mutex<Option<PoolConnection<Postgres>>>>,
    active_pid: Arc<AtomicI32>,
}

impl PostgresSession {
    async fn pool_for_db(&self, database: Option<&str>) -> AppResult<PgPool> {
        let Some(target) = database.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(self.pool.clone());
        };
        if target == self.default_db {
            return Ok(self.pool.clone());
        }
        {
            let guard = self.db_pools.lock().await;
            if let Some(existing) = guard.get(target) {
                return Ok(existing.clone());
            }
        }
        let label = if self.is_cockroach {
            "CockroachDB"
        } else {
            "PostgreSQL"
        };
        let opts = self.base_opts.clone().database(target);
        let new_pool = PgPoolOptions::new()
            .max_connections(5)
            .acquire_timeout(Duration::from_secs(self.connect_timeout_secs))
            .connect_with(opts)
            .await
            .map_err(|e| AppError::from_sqlx(e, label))?;
        let mut guard = self.db_pools.lock().await;
        let entry = guard
            .entry(target.to_string())
            .or_insert_with(|| new_pool.clone());
        Ok(entry.clone())
    }

    async fn run_single_statement(
        &self,
        pool: &PgPool,
        idx: usize,
        effective_sql: &str,
        select_mode: bool,
        limit_opt: Option<u32>,
        stmt_start: Instant,
    ) -> AppResult<StatementResult> {
        let mut tx_guard = self.tx_conn.lock().await;
        if let Some(conn) = tx_guard.as_mut() {
            if let Ok(pid) = sqlx::query_scalar::<_, i32>("SELECT pg_backend_pid()")
                .fetch_one(&mut **conn)
                .await
            {
                self.active_pid.store(pid, Ordering::SeqCst);
            }
            if select_mode {
                let rows = sqlx::query(effective_sql)
                    .fetch_all(&mut **conn)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
                Ok(Self::rows_to_result(
                    idx,
                    effective_sql,
                    rows,
                    limit_opt,
                    stmt_start,
                ))
            } else {
                let done = sqlx::query(effective_sql)
                    .execute(&mut **conn)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
                let affected = done.rows_affected();
                Ok(StatementResult {
                    statement_index: idx,
                    sql: effective_sql.to_string(),
                    columns: Vec::new(),
                    rows: Vec::new(),
                    affected_rows: Some(affected),
                    duration_ms: stmt_start.elapsed().as_millis() as u64,
                    message: format!("Affected {} row(s)", affected),
                    is_query: false,
                })
            }
        } else {
            drop(tx_guard);
            let mut conn = pool
                .acquire()
                .await
                .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
            if let Ok(pid) = sqlx::query_scalar::<_, i32>("SELECT pg_backend_pid()")
                .fetch_one(&mut *conn)
                .await
            {
                self.active_pid.store(pid, Ordering::SeqCst);
            }
            let out = if select_mode {
                let rows = sqlx::query(effective_sql)
                    .fetch_all(&mut *conn)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
                Self::rows_to_result(idx, effective_sql, rows, limit_opt, stmt_start)
            } else {
                let done = sqlx::query(effective_sql)
                    .execute(&mut *conn)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
                let affected = done.rows_affected();
                StatementResult {
                    statement_index: idx,
                    sql: effective_sql.to_string(),
                    columns: Vec::new(),
                    rows: Vec::new(),
                    affected_rows: Some(affected),
                    duration_ms: stmt_start.elapsed().as_millis() as u64,
                    message: format!("Affected {} row(s)", affected),
                    is_query: false,
                }
            };
            self.active_pid.store(0, Ordering::SeqCst);
            Ok(out)
        }
    }

    fn decode_row(row: &PgRow) -> Vec<serde_json::Value> {
        let mut vals = Vec::with_capacity(row.columns().len());
        for (idx, col) in row.columns().iter().enumerate() {
            if let Ok(raw) = row.try_get_raw(idx) {
                if raw.is_null() {
                    vals.push(serde_json::Value::Null);
                    continue;
                }
            }
            let tname = col.type_info().name().to_uppercase();
            match tname.as_str() {
                "BOOL" => {
                    if let Ok(v) = row.try_get::<bool, _>(idx) {
                        vals.push(serde_json::Value::Bool(v));
                        continue;
                    }
                }
                "INT2" => {
                    if let Ok(v) = row.try_get::<i16, _>(idx) {
                        vals.push(serde_json::Value::Number(v.into()));
                        continue;
                    }
                }
                "INT4" | "OID" => {
                    if let Ok(v) = row.try_get::<i32, _>(idx) {
                        vals.push(serde_json::Value::Number(v.into()));
                        continue;
                    }
                }
                "INT8" => {
                    if let Ok(v) = row.try_get::<i64, _>(idx) {
                        vals.push(serde_json::Value::Number(v.into()));
                        continue;
                    }
                }
                "FLOAT4" => {
                    if let Ok(v) = row.try_get::<f32, _>(idx) {
                        if let Some(n) = serde_json::Number::from_f64(v as f64) {
                            vals.push(serde_json::Value::Number(n));
                            continue;
                        }
                    }
                }
                "FLOAT8" => {
                    if let Ok(v) = row.try_get::<f64, _>(idx) {
                        if let Some(n) = serde_json::Number::from_f64(v) {
                            vals.push(serde_json::Value::Number(n));
                            continue;
                        }
                    }
                }
                "NUMERIC" => {
                    if let Ok(d) = row.try_get::<Decimal, _>(idx) {
                        vals.push(serde_json::Value::String(d.to_string()));
                        continue;
                    }
                }
                "UUID" => {
                    if let Ok(u) = row.try_get::<uuid::Uuid, _>(idx) {
                        vals.push(serde_json::Value::String(u.to_string()));
                        continue;
                    }
                }
                "JSON" | "JSONB" => {
                    if let Ok(j) = row.try_get::<serde_json::Value, _>(idx) {
                        vals.push(j);
                        continue;
                    }
                }
                "TIMESTAMPTZ" => {
                    if let Ok(dt) = row.try_get::<DateTime<Utc>, _>(idx) {
                        vals.push(serde_json::Value::String(dt.to_rfc3339()));
                        continue;
                    }
                }
                "TIMESTAMP" => {
                    if let Ok(dt) = row.try_get::<NaiveDateTime, _>(idx) {
                        vals.push(serde_json::Value::String(
                            dt.format("%Y-%m-%d %H:%M:%S").to_string(),
                        ));
                        continue;
                    }
                }
                "DATE" => {
                    if let Ok(d) = row.try_get::<NaiveDate, _>(idx) {
                        vals.push(serde_json::Value::String(d.format("%Y-%m-%d").to_string()));
                        continue;
                    }
                }
                "TIME" => {
                    if let Ok(t) = row.try_get::<NaiveTime, _>(idx) {
                        vals.push(serde_json::Value::String(t.format("%H:%M:%S").to_string()));
                        continue;
                    }
                }
                "BYTEA" => {
                    if let Ok(bytes) = row.try_get::<Vec<u8>, _>(idx) {
                        vals.push(serde_json::Value::String(format_hex_preview(&bytes)));
                        continue;
                    }
                }
                _ => {}
            }

            if let Ok(s) = row.try_get::<String, _>(idx) {
                vals.push(serde_json::Value::String(s));
                continue;
            }
            if let Ok(bytes) = row.try_get::<Vec<u8>, _>(idx) {
                vals.push(serde_json::Value::String(format_hex_preview(&bytes)));
                continue;
            }
            vals.push(serde_json::Value::Null);
        }
        vals
    }

    fn resolve_schema(schema: Option<&str>) -> String {
        schema
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("public")
            .to_string()
    }
}

#[async_trait]
impl DriverSession for PostgresSession {
    fn capabilities(&self) -> DriverCapabilities {
        PostgresDriver::caps(self.is_cockroach)
    }

    async fn get_server_info(&self) -> AppResult<ServerInfo> {
        Ok(self.server_info.clone())
    }

    async fn list_databases(&self) -> AppResult<Vec<DatabaseItem>> {
        let sql = if self.is_cockroach {
            r#"
            SELECT
                datname AS name,
                'UTF8'::text AS enc,
                NULL::bigint AS size_bytes
            FROM pg_database
            WHERE datistemplate = false
            ORDER BY datname ASC
            "#
        } else {
            r#"
            SELECT
                datname AS name,
                pg_encoding_to_char(encoding) AS enc,
                pg_database_size(datname) AS size_bytes
            FROM pg_database
            WHERE datistemplate = false
            ORDER BY datname ASC
            "#
        };
        let rows = sqlx::query(sql)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;

        Ok(rows
            .into_iter()
            .map(|r| DatabaseItem {
                name: r.get("name"),
                charset: r.try_get("enc").ok(),
                size_bytes: r.try_get("size_bytes").ok(),
            })
            .collect())
    }

    async fn list_schemas(&self, database: Option<&str>) -> AppResult<Vec<SchemaItem>> {
        let active_db = database
            .map(|s| s.to_string())
            .or_else(|| self.server_info.active_database.clone());
        let pool = self.pool_for_db(active_db.as_deref()).await?;

        let rows = sqlx::query(
            r#"
            SELECT nspname AS schema_name
            FROM pg_catalog.pg_namespace
            WHERE nspname NOT IN ('information_schema', 'pg_toast', 'crdb_internal', 'pg_extension')
              AND nspname NOT LIKE 'pg_temp_%'
              AND nspname NOT LIKE 'pg_toast_temp_%'
            ORDER BY CASE WHEN nspname = 'public' THEN 0 WHEN nspname = 'pg_catalog' THEN 2 ELSE 1 END, nspname ASC
            "#,
        )
        .fetch_all(&pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;

        Ok(rows
            .into_iter()
            .map(|r| SchemaItem {
                name: r.get("schema_name"),
                database: active_db.clone(),
            })
            .collect())
    }

    async fn list_objects(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
    ) -> AppResult<SchemaObjects> {
        let ns = Self::resolve_schema(schema);
        let db_name = database
            .map(|s| s.to_string())
            .or_else(|| self.server_info.active_database.clone());
        let pool = self.pool_for_db(db_name.as_deref()).await?;
        let mut objs = SchemaObjects::default();

        let rel_sql = if self.is_cockroach {
            r#"
            SELECT
                c.relname AS name,
                c.relkind::text AS kind,
                c.reltuples::bigint AS row_est,
                NULL::bigint AS total_bytes,
                obj_description(c.oid) AS comment
            FROM pg_catalog.pg_class c
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = $1
              AND c.relkind IN ('r', 'p', 'v', 'm', 'S')
            ORDER BY c.relname ASC
            "#
        } else {
            r#"
            SELECT
                c.relname AS name,
                c.relkind::text AS kind,
                c.reltuples::bigint AS row_est,
                pg_total_relation_size(c.oid) AS total_bytes,
                obj_description(c.oid) AS comment
            FROM pg_catalog.pg_class c
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = $1
              AND c.relkind IN ('r', 'p', 'v', 'm', 'S')
            ORDER BY c.relname ASC
            "#
        };
        let rel_rows = sqlx::query(rel_sql)
        .bind(&ns)
        .fetch_all(&pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;

        for r in rel_rows {
            let name: String = r.get("name");
            let kind: String = r.get("kind");
            let row_estimate: Option<i64> = r.try_get("row_est").ok().filter(|v: &i64| *v >= 0);
            let size_bytes: Option<i64> = r.try_get("total_bytes").ok();
            let comment: Option<String> = r.try_get("comment").ok().flatten();

            match kind.as_str() {
                "r" | "p" => objs.tables.push(ObjectItem {
                    name,
                    kind: "table".into(),
                    schema: Some(ns.clone()),
                    database: db_name.clone(),
                    row_estimate,
                    size_bytes,
                    comment,
                }),
                "v" | "m" => objs.views.push(ObjectItem {
                    name,
                    kind: if kind == "m" {
                        "materialized_view".into()
                    } else {
                        "view".into()
                    },
                    schema: Some(ns.clone()),
                    database: db_name.clone(),
                    row_estimate,
                    size_bytes,
                    comment,
                }),
                "S" => objs.sequences.push(ObjectItem {
                    name,
                    kind: "sequence".into(),
                    schema: Some(ns.clone()),
                    database: db_name.clone(),
                    row_estimate: None,
                    size_bytes,
                    comment,
                }),
                _ => {}
            }
        }

        if let Ok(proc_rows) = sqlx::query(
            r#"
            SELECT p.proname AS name, p.prokind::text AS kind
            FROM pg_catalog.pg_proc p
            JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
            WHERE n.nspname = $1
            ORDER BY p.proname ASC
            "#,
        )
        .bind(&ns)
        .fetch_all(&pool)
        .await
        {
            for r in proc_rows {
                let name: String = r.get("name");
                let kind: String = r.try_get("kind").unwrap_or_else(|_| "f".into());
                if kind == "p" {
                    objs.procedures.push(ObjectItem {
                        name,
                        kind: "procedure".into(),
                        schema: Some(ns.clone()),
                        database: db_name.clone(),
                        row_estimate: None,
                        size_bytes: None,
                        comment: None,
                    });
                } else {
                    objs.functions.push(ObjectItem {
                        name,
                        kind: "function".into(),
                        schema: Some(ns.clone()),
                        database: db_name.clone(),
                        row_estimate: None,
                        size_bytes: None,
                        comment: None,
                    });
                }
            }
        }

        if let Ok(trig_rows) = sqlx::query(
            r#"
            SELECT DISTINCT trigger_name
            FROM information_schema.triggers
            WHERE trigger_schema = $1
            ORDER BY trigger_name ASC
            "#,
        )
        .bind(&ns)
        .fetch_all(&pool)
        .await
        {
            for r in trig_rows {
                objs.triggers.push(ObjectItem {
                    name: r.get("trigger_name"),
                    kind: "trigger".into(),
                    schema: Some(ns.clone()),
                    database: db_name.clone(),
                    row_estimate: None,
                    size_bytes: None,
                    comment: None,
                });
            }
        }

        Ok(objs)
    }

    async fn get_table_structure(&self, table: &TableRef) -> AppResult<TableStructure> {
        let ns = Self::resolve_schema(table.schema.as_deref());
        let pool = self.pool_for_db(table.database.as_deref()).await?;

        let pk_rows = sqlx::query(
            r#"
            SELECT a.attname AS col_name
            FROM pg_index i
            JOIN pg_class c ON c.oid = i.indrelid
            JOIN pg_namespace n ON n.oid = c.relnamespace
            JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = ANY(i.indkey)
            WHERE n.nspname = $1 AND c.relname = $2 AND i.indisprimary = true
            ORDER BY array_position(i.indkey, a.attnum)
            "#,
        )
        .bind(&ns)
        .bind(&table.table)
        .fetch_all(&pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;

        let pks: Vec<String> = pk_rows.into_iter().map(|r| r.get("col_name")).collect();

        let rows = sqlx::query(
            r#"
            SELECT
                c.column_name,
                c.data_type,
                c.udt_name,
                c.ordinal_position::int AS pos,
                c.is_nullable,
                c.column_default,
                c.is_identity,
                c.is_generated,
                c.character_maximum_length::bigint AS char_len,
                c.numeric_precision::bigint AS num_prec,
                c.numeric_scale::bigint AS num_scale,
                c.collation_name
            FROM information_schema.columns c
            WHERE c.table_schema = $1 AND c.table_name = $2
            ORDER BY c.ordinal_position ASC
            "#,
        )
        .bind(&ns)
        .bind(&table.table)
        .fetch_all(&pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;

        let mut columns = Vec::with_capacity(rows.len());
        for r in rows {
            let name: String = r.get("column_name");
            let dtype: String = r.get("data_type");
            let udt: String = r.try_get("udt_name").unwrap_or_else(|_| dtype.clone());
            let dflt: Option<String> = r.try_get("column_default").ok().flatten();
            let is_identity: String = r.try_get("is_identity").unwrap_or_default();
            let is_generated: String = r.try_get("is_generated").unwrap_or_default();
            let is_null: String = r.try_get("is_nullable").unwrap_or_else(|_| "YES".into());
            let is_pk = pks.contains(&name);
            let is_auto = is_identity.eq_ignore_ascii_case("YES")
                || dflt
                    .as_deref()
                    .map(|d| d.starts_with("nextval("))
                    .unwrap_or(false);

            columns.push(ColumnInfo {
                name,
                data_type: dtype,
                column_type: udt,
                ordinal_position: r.get("pos"),
                is_nullable: is_null.eq_ignore_ascii_case("YES"),
                default_value: dflt,
                is_primary_key: is_pk,
                is_auto_increment: is_auto,
                is_generated: !is_generated.is_empty() && !is_generated.eq_ignore_ascii_case("NEVER"),
                character_max_length: r.try_get("char_len").ok().flatten(),
                numeric_precision: r.try_get("num_prec").ok().flatten(),
                numeric_scale: r.try_get("num_scale").ok().flatten(),
                collation: r.try_get("collation_name").ok().flatten(),
                comment: None,
            });
        }

        let mut has_unique = !pks.is_empty();
        if !has_unique {
            if let Ok(ixs) = self.get_table_indexes(table).await {
                has_unique = ixs.iter().any(|i| i.is_unique && !i.columns.is_empty());
            }
        }

        Ok(TableStructure {
            table: TableRef {
                database: table
                    .database
                    .clone()
                    .or_else(|| self.server_info.active_database.clone()),
                schema: Some(ns),
                table: table.table.clone(),
            },
            columns,
            primary_key_columns: pks,
            has_unique_identifier: has_unique,
            comment: None,
        })
    }

    async fn get_table_indexes(&self, table: &TableRef) -> AppResult<Vec<IndexInfo>> {
        let ns = Self::resolve_schema(table.schema.as_deref());
        let pool = self.pool_for_db(table.database.as_deref()).await?;
        let rows = sqlx::query(
            r#"
            SELECT
                ic.relname AS idx_name,
                i.indisunique AS is_unique,
                i.indisprimary AS is_primary,
                am.amname AS idx_type,
                ARRAY_REMOVE(ARRAY_AGG(a.attname ORDER BY array_position(i.indkey, a.attnum)), NULL) AS cols
            FROM pg_index i
            JOIN pg_class tc ON tc.oid = i.indrelid
            JOIN pg_namespace n ON n.oid = tc.relnamespace
            JOIN pg_class ic ON ic.oid = i.indexrelid
            JOIN pg_am am ON am.oid = ic.relam
            LEFT JOIN pg_attribute a ON a.attrelid = tc.oid AND a.attnum = ANY(i.indkey)
            WHERE n.nspname = $1 AND tc.relname = $2
            GROUP BY ic.relname, i.indisunique, i.indisprimary, am.amname
            ORDER BY ic.relname ASC
            "#,
        )
        .bind(&ns)
        .bind(&table.table)
        .fetch_all(&pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;

        Ok(rows
            .into_iter()
            .map(|r| IndexInfo {
                name: r.get("idx_name"),
                columns: r.try_get::<Vec<String>, _>("cols").unwrap_or_default(),
                is_unique: r.try_get("is_unique").unwrap_or(false),
                is_primary: r.try_get("is_primary").unwrap_or(false),
                index_type: r.try_get("idx_type").ok(),
            })
            .collect())
    }

    async fn get_table_constraints(&self, table: &TableRef) -> AppResult<Vec<ConstraintInfo>> {
        let ns = Self::resolve_schema(table.schema.as_deref());
        let pool = self.pool_for_db(table.database.as_deref()).await?;
        let rows = sqlx::query(
            r#"
            SELECT
                con.conname AS cname,
                CASE con.contype
                    WHEN 'p' THEN 'PRIMARY KEY'
                    WHEN 'u' THEN 'UNIQUE'
                    WHEN 'f' THEN 'FOREIGN KEY'
                    WHEN 'c' THEN 'CHECK'
                    ELSE con.contype::text
                END AS ctype,
                pg_get_constraintdef(con.oid) AS cdef,
                ARRAY_REMOVE(ARRAY_AGG(a.attname), NULL) AS cols
            FROM pg_constraint con
            JOIN pg_class rel ON rel.oid = con.conrelid
            JOIN pg_namespace n ON n.oid = rel.relnamespace
            LEFT JOIN pg_attribute a ON a.attrelid = rel.oid AND a.attnum = ANY(con.conkey)
            WHERE n.nspname = $1 AND rel.relname = $2
            GROUP BY con.conname, con.contype, con.oid
            ORDER BY con.conname ASC
            "#,
        )
        .bind(&ns)
        .bind(&table.table)
        .fetch_all(&pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;

        Ok(rows
            .into_iter()
            .map(|r| ConstraintInfo {
                name: r.get("cname"),
                constraint_type: r.get("ctype"),
                columns: r.try_get::<Vec<String>, _>("cols").unwrap_or_default(),
                definition: r.try_get("cdef").ok(),
            })
            .collect())
    }

    async fn get_table_relations(&self, table: &TableRef) -> AppResult<Vec<ForeignKeyRelation>> {
        let ns = Self::resolve_schema(table.schema.as_deref());
        let pool = self.pool_for_db(table.database.as_deref()).await?;
        let rows = sqlx::query(
            r#"
            SELECT
                tc.constraint_name AS cname,
                kcu.column_name AS src_col,
                ccu.table_schema AS tgt_schema,
                ccu.table_name AS tgt_table,
                ccu.column_name AS tgt_col,
                rc.update_rule AS upd_rule,
                rc.delete_rule AS del_rule
            FROM information_schema.table_constraints tc
            JOIN information_schema.key_column_usage kcu
                ON tc.constraint_name = kcu.constraint_name
                AND tc.table_schema = kcu.table_schema
            JOIN information_schema.constraint_column_usage ccu
                ON ccu.constraint_name = tc.constraint_name
                AND ccu.constraint_schema = tc.table_schema
            JOIN information_schema.referential_constraints rc
                ON rc.constraint_name = tc.constraint_name
                AND rc.constraint_schema = tc.table_schema
            WHERE tc.constraint_type = 'FOREIGN KEY'
                AND tc.table_schema = $1
                AND tc.table_name = $2
            ORDER BY tc.constraint_name ASC, kcu.ordinal_position ASC
            "#,
        )
        .bind(&ns)
        .bind(&table.table)
        .fetch_all(&pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;

        let mut map: std::collections::BTreeMap<String, ForeignKeyRelation> =
            std::collections::BTreeMap::new();
        for r in rows {
            let cname: String = r.get("cname");
            let src_col: String = r.get("src_col");
            let tgt_schema: Option<String> = r.try_get("tgt_schema").ok();
            let tgt_table: String = r.get("tgt_table");
            let tgt_col: String = r.get("tgt_col");
            let upd: Option<String> = r.try_get("upd_rule").ok();
            let del: Option<String> = r.try_get("del_rule").ok();

            let entry = map
                .entry(cname.clone())
                .or_insert_with(|| ForeignKeyRelation {
                    constraint_name: cname,
                    source_schema: Some(ns.clone()),
                    source_table: table.table.clone(),
                    source_columns: Vec::new(),
                    target_schema: tgt_schema,
                    target_table: tgt_table,
                    target_columns: Vec::new(),
                    on_update: upd,
                    on_delete: del,
                });
            if !entry.source_columns.contains(&src_col) {
                entry.source_columns.push(src_col);
            }
            if !entry.target_columns.contains(&tgt_col) {
                entry.target_columns.push(tgt_col);
            }
        }

        Ok(map.into_values().collect())
    }

    async fn preview_table_data(&self, req: &DataPreviewRequest) -> AppResult<DataPage> {
        let start = Instant::now();
        let structure = self.get_table_structure(&req.table).await?;
        let col_names: Vec<String> = structure.columns.iter().map(|c| c.name.clone()).collect();

        let fq_table = qualified_table_name(&structure.table, DatabaseEngine::Postgres);
        let where_clause = build_where_clause(
            req.filter.as_ref(),
            req.quick_search.as_deref(),
            &col_names,
            DatabaseEngine::Postgres,
        )?;
        let order_clause = build_order_clause(req.sort.as_ref(), DatabaseEngine::Postgres);

        let page = req.page.max(1);
        let page_size = req.page_size.clamp(1, 5000);
        let offset = (page - 1) * page_size;

        let mut data_sql = format!("SELECT * FROM {}", fq_table);
        let mut count_sql = format!("SELECT COUNT(*) FROM {}", fq_table);
        if let Some(ref w) = where_clause {
            data_sql.push_str(" WHERE ");
            data_sql.push_str(w);
            count_sql.push_str(" WHERE ");
            count_sql.push_str(w);
        }
        if let Some(ref o) = order_clause {
            data_sql.push_str(" ORDER BY ");
            data_sql.push_str(o);
        }
        data_sql.push_str(&format!(" LIMIT {} OFFSET {}", page_size, offset));

        let mut tx_guard = self.tx_conn.lock().await;
        let (total_rows, rows_raw) = if let Some(conn) = tx_guard.as_mut() {
            let total: i64 = sqlx::query_scalar(&count_sql)
                .fetch_one(&mut **conn)
                .await
                .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
            let rows = sqlx::query(&data_sql)
                .fetch_all(&mut **conn)
                .await
                .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
            (total as u64, rows)
        } else {
            drop(tx_guard);
            let pool = self.pool_for_db(req.table.database.as_deref()).await?;
            let total: i64 = sqlx::query_scalar(&count_sql)
                .fetch_one(&pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
            let rows = sqlx::query(&data_sql)
                .fetch_all(&pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
            (total as u64, rows)
        };

        let columns: Vec<ColumnMeta> = structure
            .columns
            .iter()
            .map(|c| ColumnMeta {
                name: c.name.clone(),
                data_type: c.column_type.clone(),
            })
            .collect();

        let decoded_rows = rows_raw.iter().map(Self::decode_row).collect();
        let mut pks = structure.primary_key_columns.clone();
        if pks.is_empty() && structure.has_unique_identifier {
            if let Ok(indexes) = self.get_table_indexes(&structure.table).await {
                if let Some(uq) = indexes.into_iter().find(|i| i.is_unique && !i.columns.is_empty()) {
                    pks = uq.columns;
                }
            }
        }

        Ok(DataPage {
            columns,
            rows: decoded_rows,
            total_rows: Some(total_rows),
            page,
            page_size,
            primary_keys: pks,
            has_unique_key: structure.has_unique_identifier,
            executed_sql: data_sql,
            duration_ms: start.elapsed().as_millis() as u64,
        })
    }

    async fn execute_query(
        &self,
        sql: &str,
        opts: &QueryOptions,
        cancel: CancellationToken,
    ) -> AppResult<Vec<StatementResult>> {
        let pool = self.pool_for_db(opts.database.as_deref()).await?;
        let statements = split_sql_statements(sql);
        let timeout_dur = Duration::from_secs(opts.timeout_secs.unwrap_or(30).max(1) as u64);
        let mut results = Vec::with_capacity(statements.len());

        for (idx, stmt) in statements.into_iter().enumerate() {
            let effective_sql = if opts.explain_analyze {
                format!("EXPLAIN (ANALYZE, BUFFERS) {}", stmt.sql)
            } else if opts.explain {
                format!("EXPLAIN {}", stmt.sql)
            } else {
                stmt.sql.clone()
            };

            let stmt_start = Instant::now();
            let select_mode = opts.explain
                || opts.explain_analyze
                || is_select_like(&effective_sql)
                || effective_sql.to_uppercase().contains(" RETURNING ");

            let res = tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = self.cancel_running_query().await;
                    return Err(AppError::new(ErrorCategory::QueryCancelled, "Query cancelled by user.").with_engine("PostgreSQL"));
                }
                timed = tokio::time::timeout(timeout_dur, self.run_single_statement(&pool, idx, &effective_sql, select_mode, opts.limit, stmt_start)) => {
                    match timed {
                        Ok(inner) => inner?,
                        Err(_) => {
                            let _ = self.cancel_running_query().await;
                            return Err(AppError::new(ErrorCategory::QueryTimeout, "Query execution timed out.").with_engine("PostgreSQL"));
                        }
                    }
                }
            };

            results.push(res);
        }

        Ok(results)
    }

    async fn cancel_running_query(&self) -> AppResult<()> {
        let pid = self.active_pid.swap(0, Ordering::SeqCst);
        if pid > 0 {
            let _ = sqlx::query("SELECT pg_cancel_backend($1)")
                .bind(pid)
                .execute(&self.pool)
                .await;
        }
        Ok(())
    }

    async fn begin_transaction(&self) -> AppResult<()> {
        let mut guard = self.tx_conn.lock().await;
        if guard.is_some() {
            return Err(AppError::validation(
                "A transaction is already active on this session.",
            ));
        }
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
        sqlx::query("BEGIN")
            .execute(&mut *conn)
            .await
            .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
        *guard = Some(conn);
        Ok(())
    }

    async fn commit_transaction(&self) -> AppResult<()> {
        let mut guard = self.tx_conn.lock().await;
        if let Some(mut conn) = guard.take() {
            sqlx::query("COMMIT")
                .execute(&mut *conn)
                .await
                .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
        }
        Ok(())
    }

    async fn rollback_transaction(&self) -> AppResult<()> {
        let mut guard = self.tx_conn.lock().await;
        if let Some(mut conn) = guard.take() {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
        }
        Ok(())
    }

    async fn in_transaction(&self) -> bool {
        self.tx_conn.lock().await.is_some()
    }

    async fn export_schema(
        &self,
        scope: &ExportScope,
        opts: &SchemaExportOptions,
    ) -> AppResult<String> {
        let explicit_schema = scope
            .schema
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let schemas_to_export: Vec<String> = if let Some(ns) = explicit_schema {
            vec![ns]
        } else if scope.tables.is_empty() {
            // Full database export: include every non-system schema (e.g. public, rtlh, ...)
            let all = self.list_schemas(scope.database.as_deref()).await?;
            let user_schemas: Vec<String> = all
                .into_iter()
                .map(|s| s.name)
                .filter(|n| n != "pg_catalog" && n != "information_schema")
                .collect();
            if user_schemas.is_empty() {
                vec!["public".to_string()]
            } else {
                user_schemas
            }
        } else {
            vec!["public".to_string()]
        };

        let header_label = if schemas_to_export.len() == 1 {
            format!("Schema: {}", schemas_to_export[0])
        } else {
            format!("Schemas: {}", schemas_to_export.join(", "))
        };

        let mut script = format!(
            "-- PhyDS PostgreSQL Export ({})\n\
             SET statement_timeout = 0;\n\
             SET lock_timeout = 0;\n\
             SET client_encoding = 'UTF8';\n\
             SET standard_conforming_strings = on;\n\
             SET check_function_bodies = false;\n\
             SET client_min_messages = warning;\n\n\
             BEGIN;\n\n",
            header_label
        );

        let multi_schema = schemas_to_export.len() > 1;
        for ns in &schemas_to_export {
            if multi_schema {
                script.push_str(&format!(
                    "-- ============================================================\n\
                     -- Schema: {}\n\
                     -- ============================================================\n\n",
                    ns
                ));
            }
            self.export_single_schema(ns, scope, opts, &mut script).await?;
        }

        script.push_str("COMMIT;\n");
        Ok(script)
    }

    async fn disconnect(&self) -> AppResult<()> {
        let _ = self.rollback_transaction().await;
        let extra_pools: Vec<PgPool> = {
            let mut guard = self.db_pools.lock().await;
            guard.drain().map(|(_, p)| p).collect()
        };
        for p in extra_pools {
            p.close().await;
        }
        self.pool.close().await;
        Ok(())
    }
}

impl PostgresSession {
    async fn export_single_schema(
        &self,
        ns: &str,
        scope: &ExportScope,
        opts: &SchemaExportOptions,
        script: &mut String,
    ) -> AppResult<()> {
        let q_ns = quote_ident(ns, DatabaseEngine::Postgres);
        let full_schema_export = scope.tables.is_empty();
        let target_tables = if !full_schema_export {
            scope.tables.clone()
        } else {
            let objs = self.list_objects(scope.database.as_deref(), Some(ns)).await?;
            objs.tables.into_iter().map(|t| t.name).collect()
        };
        let target_set: HashSet<String> = target_tables.iter().cloned().collect();

        if opts.include_structure && ns != "public" {
            script.push_str(&format!("CREATE SCHEMA IF NOT EXISTS {};\n\n", q_ns));
        }

        // Collect column metadata for all target tables via pg_catalog (exact types, defaults, identity, generated)
        let mut table_columns: HashMap<String, Vec<PgExportColumn>> = HashMap::new();
        let mut used_type_names: HashSet<String> = HashSet::new();
        let mut referenced_seq_defaults: Vec<String> = Vec::new();

        for tbl in &target_tables {
            let cols = self.fetch_export_columns(ns, tbl).await?;
            for c in &cols {
                if c.typ_schema == ns && matches!(c.typ_type.as_str(), "e" | "d" | "c") {
                    used_type_names.insert(c.typ_name.clone());
                }
                if c.elem_typ_schema.as_deref() == Some(ns)
                    && matches!(c.elem_typ_type.as_deref(), Some("e" | "d" | "c"))
                {
                    if let Some(ref en) = c.elem_typ_name {
                        used_type_names.insert(en.clone());
                    }
                }
                if let Some(ref dflt) = c.default_expr {
                    if dflt.contains("nextval(") {
                        referenced_seq_defaults.push(dflt.clone());
                    }
                }
            }
            table_columns.insert(tbl.clone(), cols);
        }

        // 1. Custom Types (ENUM, DOMAIN, COMPOSITE) before tables
        if opts.include_structure {
            let type_ddls = self
                .fetch_custom_type_ddls(ns, full_schema_export, &used_type_names)
                .await;
            if !type_ddls.is_empty() {
                script.push_str("-- Custom Types (ENUM / DOMAIN / COMPOSITE)\n");
                for ddl in type_ddls {
                    script.push_str(&ddl);
                    script.push('\n');
                }
                script.push('\n');
            }
        }

        // 2. Sequences (created before tables so DEFAULT nextval(...) resolves cleanly)
        let sequences = if opts.include_structure || opts.include_data {
            self.fetch_export_sequences(
                ns,
                full_schema_export,
                &target_set,
                &referenced_seq_defaults,
            )
            .await
        } else {
            Vec::new()
        };

        if opts.include_structure {
            let standalone_or_owned: Vec<&PgExportSequence> = sequences
                .iter()
                .filter(|s| s.dep_type.as_deref() != Some("i"))
                .collect();
            if !standalone_or_owned.is_empty() {
                script.push_str("-- Sequences\n");
                for seq in standalone_or_owned {
                    let fq_seq = format!(
                        "{}.{}",
                        q_ns,
                        quote_ident(&seq.name, DatabaseEngine::Postgres)
                    );
                    let cycle = if seq.is_cycle { "CYCLE" } else { "NO CYCLE" };
                    script.push_str(&format!(
                        "CREATE SEQUENCE IF NOT EXISTS {}\n    AS {}\n    START WITH {}\n    INCREMENT BY {}\n    MINVALUE {}\n    MAXVALUE {}\n    CACHE {}\n    {};\n\n",
                        fq_seq,
                        seq.data_type,
                        seq.start_value,
                        seq.increment_by,
                        seq.min_value,
                        seq.max_value,
                        seq.cache_size,
                        cycle
                    ));
                }
            }
        }

        // Fetch foreign keys upfront (used for safe DROP ordering and Section 6 ADD CONSTRAINT)
        let fk_constraints = if opts.include_structure && !target_tables.is_empty() {
            self.fetch_export_foreign_keys(ns, &target_tables).await
        } else {
            Vec::new()
        };

        // 3. Optional DROP TABLE (never uses CASCADE; drops children before parents)
        if opts.include_drop_table && !target_tables.is_empty() {
            let drop_order = sort_tables_for_drop(&target_tables, &fk_constraints);
            script.push_str("-- Drop Tables (safe order, without CASCADE)\n");
            for tbl in drop_order {
                let tref = TableRef {
                    database: scope.database.clone(),
                    schema: Some(ns.to_string()),
                    table: tbl,
                };
                let fq = qualified_table_name(&tref, DatabaseEngine::Postgres);
                script.push_str(&format!("DROP TABLE IF EXISTS {};\n", fq));
            }
            script.push('\n');
        }

        // 4. CREATE TABLE (with exact types, identity, generated cols, PK / UNIQUE / CHECK / EXCLUDE)
        if opts.include_structure && !target_tables.is_empty() {
            script.push_str("-- Tables\n");
            for tbl in &target_tables {
                let tref = TableRef {
                    database: scope.database.clone(),
                    schema: Some(ns.to_string()),
                    table: tbl.clone(),
                };
                let fq = qualified_table_name(&tref, DatabaseEngine::Postgres);
                let cols = table_columns.get(tbl).map(|v| v.as_slice()).unwrap_or(&[]);

                let mut items = Vec::with_capacity(cols.len() + 4);
                for c in cols {
                    let col_ty = format_pg_column_type(
                        &c.formatted_type,
                        &c.typ_type,
                        &c.typ_schema,
                        &c.typ_name,
                        c.elem_typ_type.as_deref(),
                        c.elem_typ_schema.as_deref(),
                        c.elem_typ_name.as_deref(),
                    );
                    let mut def = format!(
                        "  {} {}",
                        quote_ident(&c.name, DatabaseEngine::Postgres),
                        col_ty
                    );
                    if c.not_null {
                        def.push_str(" NOT NULL");
                    }
                    match c.identity_kind.as_str() {
                        "a" => def.push_str(" GENERATED ALWAYS AS IDENTITY"),
                        "d" => def.push_str(" GENERATED BY DEFAULT AS IDENTITY"),
                        _ => {
                            if c.generated_kind == "s" {
                                if let Some(ref expr) = c.default_expr {
                                    def.push_str(&format!(" GENERATED ALWAYS AS ({}) STORED", expr));
                                }
                            } else if let Some(ref dflt) = c.default_expr {
                                def.push_str(&format!(" DEFAULT {}", dflt));
                            }
                        }
                    }
                    items.push(def);
                }

                // Inline non-FK table constraints (PRIMARY KEY, UNIQUE, CHECK, EXCLUDE)
                let table_constraints = self.fetch_table_inline_constraints(ns, tbl).await;
                for (cname, cdef) in table_constraints {
                    items.push(format!(
                        "  CONSTRAINT {} {}",
                        quote_ident(&cname, DatabaseEngine::Postgres),
                        cdef
                    ));
                }

                script.push_str(&format!(
                    "CREATE TABLE {} (\n{}\n);\n\n",
                    fq,
                    items.join(",\n")
                ));

                // Bind OWNED BY for serial/owned sequences belonging to this table
                for seq in sequences.iter().filter(|s| {
                    s.dep_type.as_deref() == Some("a")
                        && s.owner_table.as_deref() == Some(tbl.as_str())
                }) {
                    if let Some(ref owner_col) = seq.owner_column {
                        script.push_str(&format!(
                            "ALTER SEQUENCE {}.{} OWNED BY {}.{};\n",
                            q_ns,
                            quote_ident(&seq.name, DatabaseEngine::Postgres),
                            fq,
                            quote_ident(owner_col, DatabaseEngine::Postgres)
                        ));
                    }
                }
            }
            script.push('\n');
        }

        // 5. Table Data (INSERT INTO, lossless via ::text / bytea hex, skipping generated columns)
        if opts.include_data && !target_tables.is_empty() {
            script.push_str("-- Table Data\n");
            let max_rows = opts.max_rows_per_table.filter(|&n| n > 0);
            for tbl in &target_tables {
                let tref = TableRef {
                    database: scope.database.clone(),
                    schema: Some(ns.to_string()),
                    table: tbl.clone(),
                };
                let fq = qualified_table_name(&tref, DatabaseEngine::Postgres);
                let cols = table_columns.get(tbl).map(|v| v.as_slice()).unwrap_or(&[]);
                let insertable: Vec<&PgExportColumn> = cols
                    .iter()
                    .filter(|c| c.generated_kind.is_empty())
                    .collect();
                if insertable.is_empty() {
                    continue;
                }

                let has_generated_always_identity =
                    insertable.iter().any(|c| c.identity_kind == "a");
                let select_exprs: Vec<String> = insertable
                    .iter()
                    .map(|c| {
                        let qc = quote_ident(&c.name, DatabaseEngine::Postgres);
                        if c.formatted_type == "bytea" {
                            format!("encode({}, 'hex')::text AS {}", qc, qc)
                        } else {
                            format!("{}::text AS {}", qc, qc)
                        }
                    })
                    .collect();

                let mut sel = format!("SELECT {} FROM {}", select_exprs.join(", "), fq);
                if let Some(limit) = max_rows {
                    sel.push_str(&format!(" LIMIT {}", limit));
                }

                let rows = sqlx::query(&sel)
                    .fetch_all(&self.pool)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;

                if !rows.is_empty() {
                    let q_cols: Vec<String> = insertable
                        .iter()
                        .map(|c| quote_ident(&c.name, DatabaseEngine::Postgres))
                        .collect();
                    let overriding = if has_generated_always_identity {
                        " OVERRIDING SYSTEM VALUE"
                    } else {
                        ""
                    };
                    for r in &rows {
                        let vals: Vec<String> = insertable
                            .iter()
                            .enumerate()
                            .map(|(i, c)| {
                                let raw: Option<String> = r.try_get(i).ok().flatten();
                                format_pg_insert_literal(raw.as_deref(), &c.formatted_type)
                            })
                            .collect();
                        script.push_str(&format!(
                            "INSERT INTO {} ({}){} VALUES ({});\n",
                            fq,
                            q_cols.join(", "),
                            overriding,
                            vals.join(", ")
                        ));
                    }
                    script.push('\n');
                }
            }
        }

        // 6. Foreign Key Constraints (after CREATE TABLE and INSERT INTO to avoid ordering issues)
        if opts.include_structure && !fk_constraints.is_empty() {
            script.push_str("-- Foreign Key Constraints\n");
            for fk in &fk_constraints {
                let fq = format!(
                    "{}.{}",
                    q_ns,
                    quote_ident(&fk.table_name, DatabaseEngine::Postgres)
                );
                script.push_str(&format!(
                    "ALTER TABLE ONLY {} ADD CONSTRAINT {} {};\n",
                    fq,
                    quote_ident(&fk.constraint_name, DatabaseEngine::Postgres),
                    fk.definition
                ));
            }
            script.push('\n');
        }

        // 7. Non-Constraint Indexes (after data load)
        if opts.include_structure && !target_tables.is_empty() {
            let idx_defs = self.fetch_export_indexes(ns, &target_tables).await;
            if !idx_defs.is_empty() {
                script.push_str("-- Indexes\n");
                for def in idx_defs {
                    script.push_str(&ensure_semicolon(&def));
                    script.push('\n');
                }
                script.push('\n');
            }
        }

        // 8. Functions & Procedures (before views and triggers)
        if opts.include_structure && !self.is_cockroach {
            let func_defs = self
                .fetch_export_functions(ns, full_schema_export, &target_tables)
                .await;
            if !func_defs.is_empty() {
                script.push_str("-- Functions & Procedures\n");
                for def in func_defs {
                    script.push_str(&ensure_semicolon(&def));
                    script.push_str("\n\n");
                }
            }
        }

        // 9. Views & Materialized Views (on full schema export)
        if opts.include_structure && full_schema_export {
            let view_defs = self.fetch_export_views(ns).await;
            if !view_defs.is_empty() {
                script.push_str("-- Views\n");
                for def in view_defs {
                    script.push_str(&ensure_semicolon(&def));
                    script.push_str("\n\n");
                }
            }
        }

        // 10. Triggers (after functions & data load so triggers don't fire on dumped rows)
        if opts.include_structure && !self.is_cockroach && !target_tables.is_empty() {
            let trig_defs = self.fetch_export_triggers(ns, &target_tables).await;
            if !trig_defs.is_empty() {
                script.push_str("-- Triggers\n");
                for def in trig_defs {
                    script.push_str(&ensure_semicolon(&def));
                    script.push('\n');
                }
                script.push('\n');
            }
        }

        // 11. Sequence Current Values (setval after data load)
        if (opts.include_structure || opts.include_data) && !sequences.is_empty() {
            let mut setval_lines = Vec::new();
            for seq in &sequences {
                let fq_seq = format!(
                    "{}.{}",
                    q_ns,
                    quote_ident(&seq.name, DatabaseEngine::Postgres)
                );
                let q = format!("SELECT last_value::bigint, is_called FROM {}", fq_seq);
                if let Ok(row) = sqlx::query(&q).fetch_one(&self.pool).await {
                    let last_val: i64 = row.try_get(0).unwrap_or(seq.start_value);
                    let is_called: bool = row.try_get(1).unwrap_or(false);
                    setval_lines.push(format!(
                        "SELECT pg_catalog.setval({}, {}, {});",
                        escape_sql_literal(&fq_seq),
                        last_val,
                        if is_called { "true" } else { "false" }
                    ));
                }
            }
            if !setval_lines.is_empty() {
                script.push_str("-- Sequence Values\n");
                for line in setval_lines {
                    script.push_str(&line);
                    script.push('\n');
                }
                script.push('\n');
            }
        }

        Ok(())
    }

    fn rows_to_result(
        idx: usize,
        sql: &str,
        rows: Vec<PgRow>,
        limit: Option<u32>,
        start: Instant,
    ) -> StatementResult {
        let cap = limit.unwrap_or(5000) as usize;
        let columns: Vec<ColumnMeta> = rows
            .first()
            .map(|r| {
                r.columns()
                    .iter()
                    .map(|c| ColumnMeta {
                        name: c.name().to_string(),
                        data_type: c.type_info().name().to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let total_fetched = rows.len();
        let decoded: Vec<Vec<serde_json::Value>> =
            rows.iter().take(cap).map(Self::decode_row).collect();

        StatementResult {
            statement_index: idx,
            sql: sql.to_string(),
            columns,
            rows: decoded,
            affected_rows: None,
            duration_ms: start.elapsed().as_millis() as u64,
            message: format!("Returned {} row(s)", total_fetched),
            is_query: true,
        }
    }

    async fn fetch_export_columns(
        &self,
        ns: &str,
        table: &str,
    ) -> AppResult<Vec<PgExportColumn>> {
        let rows = sqlx::query(
            r#"
            SELECT
                a.attname AS col_name,
                pg_catalog.format_type(a.atttypid, a.atttypmod) AS formatted_type,
                t.typtype::text AS typ_type,
                tn.nspname AS typ_schema,
                t.typname AS typ_name,
                et.typtype::text AS elem_typ_type,
                etn.nspname AS elem_typ_schema,
                et.typname AS elem_typ_name,
                a.attnotnull AS not_null,
                a.attidentity::text AS identity_kind,
                a.attgenerated::text AS generated_kind,
                pg_catalog.pg_get_expr(ad.adbin, ad.adrelid) AS default_expr
            FROM pg_catalog.pg_attribute a
            JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
            JOIN pg_catalog.pg_type t ON t.oid = a.atttypid
            JOIN pg_catalog.pg_namespace tn ON tn.oid = t.typnamespace
            LEFT JOIN pg_catalog.pg_type et
                ON et.oid = t.typelem AND t.typelem <> 0 AND t.typlen = -1
            LEFT JOIN pg_catalog.pg_namespace etn ON etn.oid = et.typnamespace
            LEFT JOIN pg_catalog.pg_attrdef ad
                ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum
            WHERE n.nspname = $1
              AND c.relname = $2
              AND a.attnum > 0
              AND NOT a.attisdropped
            ORDER BY a.attnum ASC
            "#,
        )
        .bind(ns)
        .bind(table)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;

        Ok(rows
            .into_iter()
            .map(|r| PgExportColumn {
                name: r.get("col_name"),
                formatted_type: r.get("formatted_type"),
                typ_type: r.try_get("typ_type").unwrap_or_default(),
                typ_schema: r.try_get("typ_schema").unwrap_or_default(),
                typ_name: r.try_get("typ_name").unwrap_or_default(),
                elem_typ_type: r.try_get("elem_typ_type").ok().flatten(),
                elem_typ_schema: r.try_get("elem_typ_schema").ok().flatten(),
                elem_typ_name: r.try_get("elem_typ_name").ok().flatten(),
                not_null: r.try_get("not_null").unwrap_or(false),
                identity_kind: r
                    .try_get::<String, _>("identity_kind")
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                generated_kind: r
                    .try_get::<String, _>("generated_kind")
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                default_expr: r.try_get("default_expr").ok().flatten(),
            })
            .collect())
    }

    async fn fetch_custom_type_ddls(
        &self,
        ns: &str,
        full_schema: bool,
        used_names: &HashSet<String>,
    ) -> Vec<String> {
        let q_ns = quote_ident(ns, DatabaseEngine::Postgres);
        let mut ddls = Vec::new();

        // ENUM types
        if let Ok(rows) = sqlx::query(
            r#"
            SELECT t.typname, ARRAY_AGG(e.enumlabel ORDER BY e.enumsortorder) AS labels
            FROM pg_catalog.pg_type t
            JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace
            JOIN pg_catalog.pg_enum e ON e.enumtypid = t.oid
            WHERE n.nspname = $1
              AND t.typtype = 'e'
              AND NOT EXISTS (
                  SELECT 1 FROM pg_catalog.pg_depend d
                  WHERE d.objid = t.oid AND d.deptype = 'e'
              )
            GROUP BY t.typname
            ORDER BY t.typname ASC
            "#,
        )
        .bind(ns)
        .fetch_all(&self.pool)
        .await
        {
            for r in rows {
                let name: String = r.get("typname");
                if !full_schema && !used_names.contains(&name) {
                    continue;
                }
                let labels: Vec<String> = r.try_get("labels").unwrap_or_default();
                let lit_list: Vec<String> = labels.iter().map(|l| escape_sql_literal(l)).collect();
                ddls.push(format!(
                    "CREATE TYPE {}.{} AS ENUM ({});",
                    q_ns,
                    quote_ident(&name, DatabaseEngine::Postgres),
                    lit_list.join(", ")
                ));
            }
        }

        // DOMAIN types
        if let Ok(rows) = sqlx::query(
            r#"
            SELECT
                t.typname,
                pg_catalog.format_type(t.typbasetype, t.typtypmod) AS base_type,
                t.typnotnull AS not_null,
                t.typdefault AS default_expr,
                (SELECT STRING_AGG(
                    'CONSTRAINT ' || quote_ident(conname) || ' ' || pg_catalog.pg_get_constraintdef(oid),
                    ' '
                ) FROM pg_catalog.pg_constraint WHERE contypid = t.oid) AS constraints
            FROM pg_catalog.pg_type t
            JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace
            WHERE n.nspname = $1
              AND t.typtype = 'd'
              AND NOT EXISTS (
                  SELECT 1 FROM pg_catalog.pg_depend d
                  WHERE d.objid = t.oid AND d.deptype = 'e'
              )
            ORDER BY t.typname ASC
            "#,
        )
        .bind(ns)
        .fetch_all(&self.pool)
        .await
        {
            for r in rows {
                let name: String = r.get("typname");
                if !full_schema && !used_names.contains(&name) {
                    continue;
                }
                let base_type: String = r.get("base_type");
                let not_null: bool = r.try_get("not_null").unwrap_or(false);
                let default_expr: Option<String> = r.try_get("default_expr").ok().flatten();
                let constraints: Option<String> = r.try_get("constraints").ok().flatten();
                let mut stmt = format!(
                    "CREATE DOMAIN {}.{} AS {}",
                    q_ns,
                    quote_ident(&name, DatabaseEngine::Postgres),
                    base_type
                );
                if let Some(d) = default_expr {
                    stmt.push_str(&format!(" DEFAULT {}", d));
                }
                if not_null {
                    stmt.push_str(" NOT NULL");
                }
                if let Some(c) = constraints {
                    stmt.push_str(&format!(" {}", c));
                }
                stmt.push(';');
                ddls.push(stmt);
            }
        }

        // COMPOSITE types
        if let Ok(rows) = sqlx::query(
            r#"
            SELECT
                t.typname,
                ARRAY_AGG(
                    quote_ident(a.attname) || ' ' || pg_catalog.format_type(a.atttypid, a.atttypmod)
                    ORDER BY a.attnum
                ) AS attrs
            FROM pg_catalog.pg_type t
            JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace
            JOIN pg_catalog.pg_class c ON c.oid = t.typrelid AND c.relkind = 'c'
            JOIN pg_catalog.pg_attribute a
                ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
            WHERE n.nspname = $1
              AND t.typtype = 'c'
              AND NOT EXISTS (
                  SELECT 1 FROM pg_catalog.pg_depend d
                  WHERE d.objid = t.oid AND d.deptype = 'e'
              )
            GROUP BY t.typname
            ORDER BY t.typname ASC
            "#,
        )
        .bind(ns)
        .fetch_all(&self.pool)
        .await
        {
            for r in rows {
                let name: String = r.get("typname");
                if !full_schema && !used_names.contains(&name) {
                    continue;
                }
                let attrs: Vec<String> = r.try_get("attrs").unwrap_or_default();
                if !attrs.is_empty() {
                    ddls.push(format!(
                        "CREATE TYPE {}.{} AS (\n  {}\n);",
                        q_ns,
                        quote_ident(&name, DatabaseEngine::Postgres),
                        attrs.join(",\n  ")
                    ));
                }
            }
        }

        ddls
    }

    async fn fetch_export_sequences(
        &self,
        ns: &str,
        full_schema: bool,
        target_set: &HashSet<String>,
        referenced_defaults: &[String],
    ) -> Vec<PgExportSequence> {
        let Ok(rows) = sqlx::query(
            r#"
            SELECT
                sc.relname AS seq_name,
                pg_catalog.format_type(s.seqtypid, NULL) AS data_type,
                s.seqstart::bigint AS start_value,
                s.seqmin::bigint AS min_value,
                s.seqmax::bigint AS max_value,
                s.seqincrement::bigint AS increment_by,
                s.seqcycle AS is_cycle,
                s.seqcache::bigint AS cache_size,
                owner_tbl.relname AS owner_table,
                owner_att.attname AS owner_column,
                dep.deptype::text AS dep_type
            FROM pg_catalog.pg_sequence s
            JOIN pg_catalog.pg_class sc ON sc.oid = s.seqrelid
            JOIN pg_catalog.pg_namespace n ON n.oid = sc.relnamespace
            LEFT JOIN pg_catalog.pg_depend dep
                ON dep.objid = sc.oid
                AND dep.classid = 'pg_catalog.pg_class'::regclass
                AND dep.refclassid = 'pg_catalog.pg_class'::regclass
                AND dep.deptype IN ('a', 'i')
            LEFT JOIN pg_catalog.pg_class owner_tbl ON owner_tbl.oid = dep.refobjid
            LEFT JOIN pg_catalog.pg_attribute owner_att
                ON owner_att.attrelid = dep.refobjid AND owner_att.attnum = dep.refobjsubid
            WHERE n.nspname = $1
              AND NOT EXISTS (
                  SELECT 1 FROM pg_catalog.pg_depend d
                  WHERE d.objid = sc.oid AND d.deptype = 'e'
              )
            ORDER BY sc.relname ASC
            "#,
        )
        .bind(ns)
        .fetch_all(&self.pool)
        .await
        else {
            return Vec::new();
        };

        let mut out = Vec::new();
        for r in rows {
            let name: String = r.get("seq_name");
            let owner_table: Option<String> = r.try_get("owner_table").ok().flatten();
            if !full_schema {
                let owned_by_target = owner_table
                    .as_deref()
                    .map(|t| target_set.contains(t))
                    .unwrap_or(false);
                let referenced_in_default = referenced_defaults
                    .iter()
                    .any(|d| d.contains(&name));
                if !owned_by_target && !referenced_in_default {
                    continue;
                }
            }
            out.push(PgExportSequence {
                name,
                data_type: r.try_get("data_type").unwrap_or_else(|_| "bigint".into()),
                start_value: r.try_get("start_value").unwrap_or(1),
                min_value: r.try_get("min_value").unwrap_or(1),
                max_value: r.try_get("max_value").unwrap_or(i64::MAX),
                increment_by: r.try_get("increment_by").unwrap_or(1),
                is_cycle: r.try_get("is_cycle").unwrap_or(false),
                cache_size: r.try_get("cache_size").unwrap_or(1),
                owner_table,
                owner_column: r.try_get("owner_column").ok().flatten(),
                dep_type: r.try_get("dep_type").ok().flatten(),
            });
        }
        out
    }

    async fn fetch_table_inline_constraints(
        &self,
        ns: &str,
        table: &str,
    ) -> Vec<(String, String)> {
        let Ok(rows) = sqlx::query(
            r#"
            SELECT
                con.conname AS cname,
                pg_catalog.pg_get_constraintdef(con.oid, true) AS cdef
            FROM pg_catalog.pg_constraint con
            JOIN pg_catalog.pg_class rel ON rel.oid = con.conrelid
            JOIN pg_catalog.pg_namespace n ON n.oid = rel.relnamespace
            WHERE n.nspname = $1
              AND rel.relname = $2
              AND con.contype IN ('p', 'u', 'c', 'x')
            ORDER BY
              CASE con.contype WHEN 'p' THEN 0 WHEN 'u' THEN 1 WHEN 'c' THEN 2 ELSE 3 END,
              con.conname ASC
            "#,
        )
        .bind(ns)
        .bind(table)
        .fetch_all(&self.pool)
        .await
        else {
            return Vec::new();
        };

        rows.into_iter()
            .filter_map(|r| {
                let cname: String = r.try_get("cname").ok()?;
                let cdef: String = r.try_get("cdef").ok()?;
                Some((cname, cdef))
            })
            .collect()
    }

    async fn fetch_export_foreign_keys(
        &self,
        ns: &str,
        tables: &[String],
    ) -> Vec<PgExportForeignKey> {
        let Ok(rows) = sqlx::query(
            r#"
            SELECT
                rel.relname AS tbl_name,
                ref_rel.relname AS ref_tbl_name,
                con.conname AS cname,
                pg_catalog.pg_get_constraintdef(con.oid, true) AS cdef
            FROM pg_catalog.pg_constraint con
            JOIN pg_catalog.pg_class rel ON rel.oid = con.conrelid
            JOIN pg_catalog.pg_namespace n ON n.oid = rel.relnamespace
            LEFT JOIN pg_catalog.pg_class ref_rel ON ref_rel.oid = con.confrelid
            WHERE n.nspname = $1
              AND rel.relname = ANY($2)
              AND con.contype = 'f'
            ORDER BY rel.relname ASC, con.conname ASC
            "#,
        )
        .bind(ns)
        .bind(tables)
        .fetch_all(&self.pool)
        .await
        else {
            return Vec::new();
        };

        rows.into_iter()
            .filter_map(|r| {
                Some(PgExportForeignKey {
                    table_name: r.try_get("tbl_name").ok()?,
                    ref_table_name: r.try_get("ref_tbl_name").ok().flatten(),
                    constraint_name: r.try_get("cname").ok()?,
                    definition: r.try_get("cdef").ok()?,
                })
            })
            .collect()
    }

    async fn fetch_export_indexes(&self, ns: &str, tables: &[String]) -> Vec<String> {
        let Ok(rows) = sqlx::query(
            r#"
            SELECT pg_catalog.pg_get_indexdef(i.indexrelid) AS idx_def
            FROM pg_catalog.pg_index i
            JOIN pg_catalog.pg_class tc ON tc.oid = i.indrelid
            JOIN pg_catalog.pg_namespace n ON n.oid = tc.relnamespace
            JOIN pg_catalog.pg_class ic ON ic.oid = i.indexrelid
            WHERE n.nspname = $1
              AND tc.relname = ANY($2)
              AND NOT i.indisprimary
              AND NOT EXISTS (
                  SELECT 1 FROM pg_catalog.pg_constraint con
                  WHERE con.conindid = i.indexrelid
              )
            ORDER BY tc.relname ASC, ic.relname ASC
            "#,
        )
        .bind(ns)
        .bind(tables)
        .fetch_all(&self.pool)
        .await
        else {
            return Vec::new();
        };

        rows.into_iter()
            .filter_map(|r| r.try_get::<String, _>("idx_def").ok())
            .collect()
    }

    async fn fetch_export_functions(
        &self,
        ns: &str,
        full_schema: bool,
        tables: &[String],
    ) -> Vec<String> {
        let rows = if full_schema {
            sqlx::query(
                r#"
                SELECT pg_catalog.pg_get_functiondef(p.oid) AS func_def
                FROM pg_catalog.pg_proc p
                JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
                JOIN pg_catalog.pg_language l ON l.oid = p.prolang
                WHERE n.nspname = $1
                  AND p.prokind IN ('f', 'p')
                  AND l.lanname NOT IN ('internal', 'c')
                  AND NOT EXISTS (
                      SELECT 1 FROM pg_catalog.pg_depend d
                      WHERE d.objid = p.oid AND d.deptype = 'e'
                  )
                ORDER BY p.proname ASC, p.oid ASC
                "#,
            )
            .bind(ns)
            .fetch_all(&self.pool)
            .await
        } else {
            sqlx::query(
                r#"
                SELECT DISTINCT pg_catalog.pg_get_functiondef(p.oid) AS func_def
                FROM pg_catalog.pg_trigger t
                JOIN pg_catalog.pg_class c ON c.oid = t.tgrelid
                JOIN pg_catalog.pg_namespace cn ON cn.oid = c.relnamespace
                JOIN pg_catalog.pg_proc p ON p.oid = t.tgfoid
                JOIN pg_catalog.pg_namespace pn ON pn.oid = p.pronamespace
                JOIN pg_catalog.pg_language l ON l.oid = p.prolang
                WHERE cn.nspname = $1
                  AND c.relname = ANY($2)
                  AND NOT t.tgisinternal
                  AND pn.nspname = $1
                  AND p.prokind IN ('f', 'p')
                  AND l.lanname NOT IN ('internal', 'c')
                  AND NOT EXISTS (
                      SELECT 1 FROM pg_catalog.pg_depend d
                      WHERE d.objid = p.oid AND d.deptype = 'e'
                  )
                "#,
            )
            .bind(ns)
            .bind(tables)
            .fetch_all(&self.pool)
            .await
        };

        let Ok(rows) = rows else {
            return Vec::new();
        };

        rows.into_iter()
            .filter_map(|r| r.try_get::<String, _>("func_def").ok())
            .collect()
    }

    async fn fetch_export_views(&self, ns: &str) -> Vec<String> {
        let q_ns = quote_ident(ns, DatabaseEngine::Postgres);
        let Ok(rows) = sqlx::query(
            r#"
            SELECT
                c.relname AS view_name,
                c.relkind::text AS kind,
                pg_catalog.pg_get_viewdef(c.oid, true) AS view_def
            FROM pg_catalog.pg_class c
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = $1
              AND c.relkind IN ('v', 'm')
              AND NOT EXISTS (
                  SELECT 1 FROM pg_catalog.pg_depend d
                  WHERE d.objid = c.oid AND d.deptype = 'e'
              )
            ORDER BY c.oid ASC
            "#,
        )
        .bind(ns)
        .fetch_all(&self.pool)
        .await
        else {
            return Vec::new();
        };

        rows.into_iter()
            .filter_map(|r| {
                let name: String = r.try_get("view_name").ok()?;
                let kind: String = r.try_get("kind").ok()?;
                let def: String = r.try_get("view_def").ok()?;
                let fq = format!("{}.{}", q_ns, quote_ident(&name, DatabaseEngine::Postgres));
                if kind == "m" {
                    Some(format!("CREATE MATERIALIZED VIEW {} AS\n{}", fq, def.trim()))
                } else {
                    Some(format!("CREATE OR REPLACE VIEW {} AS\n{}", fq, def.trim()))
                }
            })
            .collect()
    }

    async fn fetch_export_triggers(&self, ns: &str, tables: &[String]) -> Vec<String> {
        let Ok(rows) = sqlx::query(
            r#"
            SELECT pg_catalog.pg_get_triggerdef(t.oid, true) AS trig_def
            FROM pg_catalog.pg_trigger t
            JOIN pg_catalog.pg_class c ON c.oid = t.tgrelid
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = $1
              AND c.relname = ANY($2)
              AND NOT t.tgisinternal
            ORDER BY c.relname ASC, t.tgname ASC
            "#,
        )
        .bind(ns)
        .bind(tables)
        .fetch_all(&self.pool)
        .await
        else {
            return Vec::new();
        };

        rows.into_iter()
            .filter_map(|r| r.try_get::<String, _>("trig_def").ok())
            .collect()
    }
}

struct PgExportColumn {
    name: String,
    formatted_type: String,
    typ_type: String,
    typ_schema: String,
    typ_name: String,
    elem_typ_type: Option<String>,
    elem_typ_schema: Option<String>,
    elem_typ_name: Option<String>,
    not_null: bool,
    identity_kind: String,
    generated_kind: String,
    default_expr: Option<String>,
}

struct PgExportSequence {
    name: String,
    data_type: String,
    start_value: i64,
    min_value: i64,
    max_value: i64,
    increment_by: i64,
    is_cycle: bool,
    cache_size: i64,
    owner_table: Option<String>,
    owner_column: Option<String>,
    dep_type: Option<String>,
}

struct PgExportForeignKey {
    table_name: String,
    ref_table_name: Option<String>,
    constraint_name: String,
    definition: String,
}

fn format_pg_column_type(
    formatted_type: &str,
    typ_type: &str,
    typ_schema: &str,
    typ_name: &str,
    elem_typ_type: Option<&str>,
    elem_typ_schema: Option<&str>,
    elem_typ_name: Option<&str>,
) -> String {
    if typ_schema != "pg_catalog" && matches!(typ_type, "e" | "d" | "c") {
        return format!(
            "{}.{}",
            quote_ident(typ_schema, DatabaseEngine::Postgres),
            quote_ident(typ_name, DatabaseEngine::Postgres)
        );
    }
    if let (Some(et), Some(es), Some(en)) = (elem_typ_type, elem_typ_schema, elem_typ_name) {
        if es != "pg_catalog" && matches!(et, "e" | "d" | "c") {
            return format!(
                "{}.{}[]",
                quote_ident(es, DatabaseEngine::Postgres),
                quote_ident(en, DatabaseEngine::Postgres)
            );
        }
    }
    formatted_type.to_string()
}

fn format_pg_insert_literal(val: Option<&str>, formatted_type: &str) -> String {
    let Some(s) = val else {
        return "NULL".to_string();
    };
    if formatted_type == "bytea" {
        return format!("'\\x{}'::bytea", s);
    }
    if formatted_type == "boolean" {
        return if s == "t" || s.eq_ignore_ascii_case("true") {
            "TRUE".to_string()
        } else {
            "FALSE".to_string()
        };
    }
    let is_numeric = matches!(
        formatted_type,
        "smallint" | "integer" | "bigint" | "real" | "double precision" | "numeric"
    ) || formatted_type.starts_with("numeric(");
    if is_numeric {
        let low = s.to_ascii_lowercase();
        if low == "nan" || low == "infinity" || low == "-infinity" {
            return escape_sql_literal(s);
        }
        return s.to_string();
    }
    escape_sql_literal(s)
}

fn ensure_semicolon(sql: &str) -> String {
    let trimmed = sql.trim_end();
    if trimmed.ends_with(';') {
        trimmed.to_string()
    } else {
        format!("{};", trimmed)
    }
}

/// Orders tables so child tables referencing parent tables via FK are dropped first (without CASCADE).
fn sort_tables_for_drop(tables: &[String], fks: &[PgExportForeignKey]) -> Vec<String> {
    let table_set: HashSet<&str> = tables.iter().map(|s| s.as_str()).collect();
    // Edge: parent -> child means child must be dropped before parent.
    let mut in_degree: HashMap<&str, usize> = tables.iter().map(|t| (t.as_str(), 0)).collect();
    let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();

    for fk in fks {
        let child = fk.table_name.as_str();
        if let Some(parent) = fk.ref_table_name.as_deref() {
            if parent != child && table_set.contains(child) && table_set.contains(parent) {
                dependents.entry(child).or_default().push(parent);
                *in_degree.entry(parent).or_insert(0) += 1;
            }
        }
    }

    let mut queue: std::collections::VecDeque<&str> = tables
        .iter()
        .map(|s| s.as_str())
        .filter(|t| in_degree.get(t).copied().unwrap_or(0) == 0)
        .collect();
    let mut ordered = Vec::with_capacity(tables.len());
    let mut visited = HashSet::new();

    while let Some(t) = queue.pop_front() {
        if !visited.insert(t) {
            continue;
        }
        ordered.push(t.to_string());
        if let Some(parents) = dependents.get(t) {
            for &p in parents {
                if let Some(deg) = in_degree.get_mut(p) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        queue.push_back(p);
                    }
                }
            }
        }
    }

    // Append any cyclic tables in original order
    for t in tables {
        if !visited.contains(t.as_str()) {
            ordered.push(t.clone());
        }
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_enum_and_array_types_with_schema() {
        assert_eq!(
            format_pg_column_type("status_rumah", "e", "rtlh", "status_rumah", None, None, None),
            "\"rtlh\".\"status_rumah\""
        );
        assert_eq!(
            format_pg_column_type(
                "status_rumah[]",
                "b",
                "rtlh",
                "_status_rumah",
                Some("e"),
                Some("rtlh"),
                Some("status_rumah")
            ),
            "\"rtlh\".\"status_rumah\"[]"
        );
        assert_eq!(
            format_pg_column_type("character varying(255)", "b", "pg_catalog", "varchar", None, None, None),
            "character varying(255)"
        );
    }

    #[test]
    fn formats_pg_insert_literals_correctly() {
        assert_eq!(format_pg_insert_literal(None, "text"), "NULL");
        assert_eq!(format_pg_insert_literal(Some("t"), "boolean"), "TRUE");
        assert_eq!(format_pg_insert_literal(Some("f"), "boolean"), "FALSE");
        assert_eq!(format_pg_insert_literal(Some("42"), "integer"), "42");
        assert_eq!(format_pg_insert_literal(Some("12.34"), "numeric(10,2)"), "12.34");
        assert_eq!(format_pg_insert_literal(Some("NaN"), "numeric"), "'NaN'");
        assert_eq!(format_pg_insert_literal(Some("deadbeef"), "bytea"), "'\\xdeadbeef'::bytea");
        assert_eq!(format_pg_insert_literal(Some("layak"), "\"rtlh\".\"status_rumah\""), "'layak'");
        assert_eq!(format_pg_insert_literal(Some("O'Brien"), "text"), "'O''Brien'");
    }

    #[test]
    fn sorts_child_tables_before_parent_for_safe_drop() {
        let tables = vec!["parents".into(), "children".into(), "grandchildren".into()];
        let fks = vec![
            PgExportForeignKey {
                table_name: "children".into(),
                ref_table_name: Some("parents".into()),
                constraint_name: "fk_child_parent".into(),
                definition: String::new(),
            },
            PgExportForeignKey {
                table_name: "grandchildren".into(),
                ref_table_name: Some("children".into()),
                constraint_name: "fk_grand_child".into(),
                definition: String::new(),
            },
        ];
        assert_eq!(
            sort_tables_for_drop(&tables, &fks),
            vec!["grandchildren", "children", "parents"]
        );
    }
}
