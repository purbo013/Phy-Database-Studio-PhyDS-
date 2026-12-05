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
    build_order_clause, build_where_clause, is_select_like, json_value_to_sql_literal,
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

        Ok(Box::new(PostgresSession {
            pool,
            server_info: info,
            is_cockroach: self.is_cockroach,
            tx_conn: Arc::new(Mutex::new(None)),
            active_pid: Arc::new(AtomicI32::new(0)),
        }))
    }
}

pub struct PostgresSession {
    pool: PgPool,
    server_info: ServerInfo,
    is_cockroach: bool,
    tx_conn: Arc<Mutex<Option<PoolConnection<Postgres>>>>,
    active_pid: Arc<AtomicI32>,
}

impl PostgresSession {
    async fn run_single_statement(
        &self,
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
            let mut conn = self
                .pool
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

        let rows = sqlx::query(
            r#"
            SELECT schema_name
            FROM information_schema.schemata
            WHERE schema_name NOT IN ('information_schema', 'pg_toast', 'crdb_internal', 'pg_extension')
              AND schema_name NOT LIKE 'pg_temp_%'
              AND schema_name NOT LIKE 'pg_toast_temp_%'
            ORDER BY CASE WHEN schema_name = 'public' THEN 0 ELSE 1 END, schema_name ASC
            "#,
        )
        .fetch_all(&self.pool)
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
        .fetch_all(&self.pool)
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
        .fetch_all(&self.pool)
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
        .fetch_all(&self.pool)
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
        .fetch_all(&self.pool)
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
        .fetch_all(&self.pool)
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
        .fetch_all(&self.pool)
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
        .fetch_all(&self.pool)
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
        .fetch_all(&self.pool)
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
            let total: i64 = sqlx::query_scalar(&count_sql)
                .fetch_one(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
            let rows = sqlx::query(&data_sql)
                .fetch_all(&self.pool)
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
                timed = tokio::time::timeout(timeout_dur, self.run_single_statement(idx, &effective_sql, select_mode, opts.limit, stmt_start)) => {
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
        let ns = Self::resolve_schema(scope.schema.as_deref());
        let target_tables = if !scope.tables.is_empty() {
            scope.tables.clone()
        } else {
            let objs = self.list_objects(scope.database.as_deref(), Some(&ns)).await?;
            objs.tables.into_iter().map(|t| t.name).collect()
        };

        let mut script = format!("-- PhyDS PostgreSQL Export (Schema: {})\nBEGIN;\n\n", ns);

        for tbl in &target_tables {
            let tref = TableRef {
                database: scope.database.clone(),
                schema: Some(ns.clone()),
                table: tbl.clone(),
            };
            let fq = qualified_table_name(&tref, DatabaseEngine::Postgres);
            if opts.include_drop_table {
                script.push_str(&format!("DROP TABLE IF EXISTS {} CASCADE;\n", fq));
            }
            if opts.include_structure {
                let st = self.get_table_structure(&tref).await?;
                let mut col_defs = Vec::with_capacity(st.columns.len());
                for c in &st.columns {
                    let mut def = format!(
                        "  {} {}",
                        quote_ident(&c.name, DatabaseEngine::Postgres),
                        c.data_type
                    );
                    if let Some(len) = c.character_max_length {
                        if c.data_type.contains("character") {
                            def.push_str(&format!("({})", len));
                        }
                    }
                    if !c.is_nullable {
                        def.push_str(" NOT NULL");
                    }
                    if let Some(ref dflt) = c.default_value {
                        def.push_str(&format!(" DEFAULT {}", dflt));
                    }
                    col_defs.push(def);
                }
                if !st.primary_key_columns.is_empty() {
                    let pk_cols: Vec<String> = st
                        .primary_key_columns
                        .iter()
                        .map(|p| quote_ident(p, DatabaseEngine::Postgres))
                        .collect();
                    col_defs.push(format!("  PRIMARY KEY ({})", pk_cols.join(", ")));
                }
                script.push_str(&format!(
                    "CREATE TABLE {} (\n{}\n);\n\n",
                    fq,
                    col_defs.join(",\n")
                ));
            }
            if opts.include_data {
                let max_rows = opts.max_rows_per_table.unwrap_or(10_000);
                let sel = format!("SELECT * FROM {} LIMIT {}", fq, max_rows);
                let rows = sqlx::query(&sel)
                    .fetch_all(&self.pool)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, "PostgreSQL"))?;
                if let Some(first) = rows.first() {
                    let cols: Vec<String> = first
                        .columns()
                        .iter()
                        .map(|c| quote_ident(c.name(), DatabaseEngine::Postgres))
                        .collect();
                    for r in &rows {
                        let vals: Vec<String> = Self::decode_row(r)
                            .iter()
                            .map(json_value_to_sql_literal)
                            .collect();
                        script.push_str(&format!(
                            "INSERT INTO {} ({}) VALUES ({});\n",
                            fq,
                            cols.join(", "),
                            vals.join(", ")
                        ));
                    }
                    script.push('\n');
                }
            }
        }

        script.push_str("COMMIT;\n");
        Ok(script)
    }

    async fn disconnect(&self) -> AppResult<()> {
        let _ = self.rollback_transaction().await;
        self.pool.close().await;
        Ok(())
    }
}

impl PostgresSession {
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
}
