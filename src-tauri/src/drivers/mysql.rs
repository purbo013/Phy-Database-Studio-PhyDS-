use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions, MySqlRow, MySqlSslMode};
use sqlx::pool::PoolConnection;
use sqlx::types::Decimal;
use sqlx::{Column, MySql, MySqlPool, Row, TypeInfo, ValueRef};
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

fn mysql_text_opt(row: &MySqlRow, col: &str) -> Option<String> {
    if let Ok(opt) = row.try_get::<Option<String>, _>(col) {
        return opt;
    }
    if let Ok(opt) = row.try_get::<Option<Vec<u8>>, _>(col) {
        return opt.map(|b| String::from_utf8_lossy(&b).into_owned());
    }
    None
}

fn mysql_text(row: &MySqlRow, col: &str) -> String {
    mysql_text_opt(row, col).unwrap_or_default()
}

fn mysql_text_at(row: &MySqlRow, idx: usize) -> Option<String> {
    if let Ok(opt) = row.try_get::<Option<String>, _>(idx) {
        return opt;
    }
    if let Ok(opt) = row.try_get::<Option<Vec<u8>>, _>(idx) {
        return opt.map(|b| String::from_utf8_lossy(&b).into_owned());
    }
    None
}

pub struct MysqlDriver {
    is_mariadb: bool,
}

impl MysqlDriver {
    pub fn new(is_mariadb: bool) -> Self {
        Self { is_mariadb }
    }

    fn engine(&self) -> DatabaseEngine {
        if self.is_mariadb {
            DatabaseEngine::Mariadb
        } else {
            DatabaseEngine::Mysql
        }
    }

    fn caps(is_mariadb: bool) -> DriverCapabilities {
        DriverCapabilities {
            engine: if is_mariadb {
                DatabaseEngine::Mariadb
            } else {
                DatabaseEngine::Mysql
            },
            supports_databases: true,
            supports_schemas: false,
            supports_views: true,
            supports_materialized_views: false,
            supports_routines: true,
            supports_triggers: true,
            supports_sequences: is_mariadb,
            supports_transactions: true,
            supports_explain: true,
            supports_explain_analyze: true,
            supports_ssh_tunnel: true,
            supports_ssl: true,
            supports_users_roles: true,
            identifier_quote: "`".to_string(),
        }
    }

    fn build_connect_options(config: &ResolvedConnectionConfig) -> AppResult<MySqlConnectOptions> {
        let ssl_mode = match config.profile.ssl_mode {
            SslMode::Disable => MySqlSslMode::Disabled,
            SslMode::Prefer => MySqlSslMode::Preferred,
            SslMode::Require => MySqlSslMode::Required,
            SslMode::VerifyCa => MySqlSslMode::VerifyCa,
        };

        let mut opts = MySqlConnectOptions::new()
            .host(&config.effective_host)
            .port(if config.effective_port == 0 {
                3306
            } else {
                config.effective_port
            })
            .username(&config.profile.username)
            .ssl_mode(ssl_mode);

        if let Some(ref pwd) = config.db_password {
            opts = opts.password(pwd);
        }
        if let Some(ref db) = config
            .profile
            .default_database
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            opts = opts.database(db.trim());
        }
        if let Some(ref charset) = config
            .profile
            .charset
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            opts = opts.charset(charset.trim());
        }
        if let Some(ref ca) = config
            .profile
            .ssl_ca_cert_path
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            let p = validate_safe_file_path(ca)?;
            opts = opts.ssl_ca(p);
        }
        Ok(opts)
    }

    async fn build_pool(
        config: &ResolvedConnectionConfig,
        engine_label: &str,
    ) -> AppResult<MySqlPool> {
        let opts = Self::build_connect_options(config)?;
        let timeout_secs = config.profile.connect_timeout_secs.max(5) as u64;
        MySqlPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(timeout_secs))
            .connect_with(opts)
            .await
            .map_err(|e| AppError::from_sqlx(e, engine_label))
    }
}

#[async_trait]
impl DatabaseDriver for MysqlDriver {
    fn capabilities(&self) -> DriverCapabilities {
        Self::caps(self.is_mariadb)
    }

    async fn test_connection(&self, config: &ResolvedConnectionConfig) -> AppResult<ServerInfo> {
        let start = Instant::now();
        let label = self.engine().display_name();
        let pool = Self::build_pool(config, label).await?;

        let row = sqlx::query("SELECT VERSION() AS ver, CURRENT_USER() AS usr, DATABASE() AS db")
            .fetch_one(&pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, label))?;

        let ver = mysql_text_opt(&row, "ver").unwrap_or_else(|| label.to_string());
        let usr = mysql_text_opt(&row, "usr");
        let db = mysql_text_opt(&row, "db");
        pool.close().await;

        Ok(ServerInfo {
            engine: self.engine(),
            version: ver,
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
        let label = self.engine().display_name();
        let pool = Self::build_pool(config, label).await?;

        let row = sqlx::query("SELECT VERSION() AS ver, CURRENT_USER() AS usr, DATABASE() AS db")
            .fetch_one(&pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, label))?;

        let ver = mysql_text_opt(&row, "ver").unwrap_or_else(|| label.to_string());
        let usr = mysql_text_opt(&row, "usr");
        let db = mysql_text_opt(&row, "db");

        let info = ServerInfo {
            engine: self.engine(),
            version: ver,
            current_user: usr,
            active_database: db,
            host_summary: format!("{}:{}", config.profile.host, config.profile.port),
            via_ssh_tunnel: config.profile.ssh.enabled,
            latency_ms: start.elapsed().as_millis() as u64,
            read_only: config.profile.read_only,
        };

        Ok(Box::new(MysqlSession {
            is_mariadb: self.is_mariadb,
            pool,
            server_info: info,
            tx_conn: Arc::new(Mutex::new(None)),
            active_conn_id: Arc::new(AtomicU64::new(0)),
        }))
    }
}

pub struct MysqlSession {
    is_mariadb: bool,
    pool: MySqlPool,
    server_info: ServerInfo,
    tx_conn: Arc<Mutex<Option<PoolConnection<MySql>>>>,
    active_conn_id: Arc<AtomicU64>,
}

impl MysqlSession {
    async fn run_on_conn(
        &self,
        conn: &mut sqlx::MySqlConnection,
        idx: usize,
        effective_sql: &str,
        select_mode: bool,
        limit_opt: Option<u32>,
        stmt_start: Instant,
    ) -> AppResult<StatementResult> {
        if select_mode {
            let rows = sqlx::query(effective_sql)
                .fetch_all(&mut *conn)
                .await
                .map_err(|e| AppError::from_sqlx(e, self.label()))?;
            Ok(Self::rows_to_result(
                idx,
                effective_sql,
                rows,
                limit_opt,
                stmt_start,
            ))
        } else {
            let done = sqlx::Executor::execute(&mut *conn, effective_sql)
                .await
                .map_err(|e| AppError::from_sqlx(e, self.label()))?;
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
    }

    fn engine(&self) -> DatabaseEngine {
        if self.is_mariadb {
            DatabaseEngine::Mariadb
        } else {
            DatabaseEngine::Mysql
        }
    }

    fn label(&self) -> &'static str {
        self.engine().display_name()
    }

    fn decode_row(row: &MySqlRow) -> Vec<serde_json::Value> {
        let mut vals = Vec::with_capacity(row.columns().len());
        for (idx, col) in row.columns().iter().enumerate() {
            if let Ok(raw) = row.try_get_raw(idx) {
                if raw.is_null() {
                    vals.push(serde_json::Value::Null);
                    continue;
                }
            }
            let tname = col.type_info().name().to_uppercase();
            if tname == "BOOLEAN" || tname == "BOOL" {
                if let Ok(v) = row.try_get::<bool, _>(idx) {
                    vals.push(serde_json::Value::Bool(v));
                    continue;
                }
            }
            if tname.contains("UNSIGNED") {
                if let Ok(v) = row.try_get::<u64, _>(idx) {
                    vals.push(serde_json::Value::Number(v.into()));
                    continue;
                }
            }
            if tname.contains("INT") || tname == "YEAR" {
                if let Ok(v) = row.try_get::<i64, _>(idx) {
                    vals.push(serde_json::Value::Number(v.into()));
                    continue;
                }
            }
            if tname.contains("DECIMAL") || tname.contains("NUMERIC") {
                if let Ok(d) = row.try_get::<Decimal, _>(idx) {
                    vals.push(serde_json::Value::String(d.to_string()));
                    continue;
                }
            }
            if tname.contains("FLOAT") || tname.contains("DOUBLE") {
                if let Ok(v) = row.try_get::<f64, _>(idx) {
                    if let Some(n) = serde_json::Number::from_f64(v) {
                        vals.push(serde_json::Value::Number(n));
                        continue;
                    }
                }
            }
            if tname == "JSON" {
                if let Ok(j) = row.try_get::<serde_json::Value, _>(idx) {
                    vals.push(j);
                    continue;
                }
            }
            if tname == "DATETIME" || tname == "TIMESTAMP" {
                if let Ok(dt) = row.try_get::<NaiveDateTime, _>(idx) {
                    vals.push(serde_json::Value::String(
                        dt.format("%Y-%m-%d %H:%M:%S").to_string(),
                    ));
                    continue;
                }
            }
            if tname == "DATE" {
                if let Ok(d) = row.try_get::<NaiveDate, _>(idx) {
                    vals.push(serde_json::Value::String(d.format("%Y-%m-%d").to_string()));
                    continue;
                }
            }
            if tname == "TIME" {
                if let Ok(t) = row.try_get::<NaiveTime, _>(idx) {
                    vals.push(serde_json::Value::String(t.format("%H:%M:%S").to_string()));
                    continue;
                }
            }
            if let Ok(s) = row.try_get::<String, _>(idx) {
                vals.push(serde_json::Value::String(s));
                continue;
            }
            if let Ok(bytes) = row.try_get::<Vec<u8>, _>(idx) {
                if let Ok(utf8) = String::from_utf8(bytes.clone()) {
                    vals.push(serde_json::Value::String(utf8));
                } else {
                    vals.push(serde_json::Value::String(format_hex_preview(&bytes)));
                }
                continue;
            }
            vals.push(serde_json::Value::Null);
        }
        vals
    }

    async fn resolve_db(&self, explicit: Option<&str>) -> AppResult<String> {
        if let Some(db) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
            return Ok(db.to_string());
        }
        if let Some(ref db) = self.server_info.active_database {
            if !db.is_empty() {
                return Ok(db.clone());
            }
        }
        let current: Option<String> = sqlx::query_scalar("SELECT DATABASE()")
            .fetch_one(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, self.label()))?;
        current.ok_or_else(|| {
            AppError::validation("No active database selected. Choose a database first.")
        })
    }
}

#[async_trait]
impl DriverSession for MysqlSession {
    fn capabilities(&self) -> DriverCapabilities {
        MysqlDriver::caps(self.is_mariadb)
    }

    async fn get_server_info(&self) -> AppResult<ServerInfo> {
        Ok(self.server_info.clone())
    }

    async fn list_databases(&self) -> AppResult<Vec<DatabaseItem>> {
        let rows = sqlx::query(
            r#"
            SELECT
                s.SCHEMA_NAME AS db_name,
                s.DEFAULT_CHARACTER_SET_NAME AS charset_name,
                CAST(SUM(COALESCE(t.DATA_LENGTH, 0) + COALESCE(t.INDEX_LENGTH, 0)) AS SIGNED) AS size_bytes
            FROM information_schema.SCHEMATA s
            LEFT JOIN information_schema.TABLES t ON t.TABLE_SCHEMA = s.SCHEMA_NAME
            GROUP BY s.SCHEMA_NAME, s.DEFAULT_CHARACTER_SET_NAME
            ORDER BY s.SCHEMA_NAME ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, self.label()))?;

        Ok(rows
            .into_iter()
            .map(|r| DatabaseItem {
                name: mysql_text(&r, "db_name"),
                charset: mysql_text_opt(&r, "charset_name"),
                size_bytes: r.try_get("size_bytes").ok(),
            })
            .collect())
    }

    async fn list_schemas(&self, database: Option<&str>) -> AppResult<Vec<SchemaItem>> {
        let db = self.resolve_db(database).await?;
        Ok(vec![SchemaItem {
            name: db.clone(),
            database: Some(db),
        }])
    }

    async fn list_objects(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
    ) -> AppResult<SchemaObjects> {
        let db = self.resolve_db(database.or(schema)).await?;
        let mut objs = SchemaObjects::default();

        let tbl_rows = sqlx::query(
            r#"
            SELECT
                TABLE_NAME AS tname,
                TABLE_TYPE AS ttype,
                CAST(TABLE_ROWS AS SIGNED) AS row_est,
                CAST(COALESCE(DATA_LENGTH, 0) + COALESCE(INDEX_LENGTH, 0) AS SIGNED) AS total_bytes,
                TABLE_COMMENT AS tcomment
            FROM information_schema.TABLES
            WHERE TABLE_SCHEMA = ?
            ORDER BY TABLE_NAME ASC
            "#,
        )
        .bind(&db)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, self.label()))?;

        for r in tbl_rows {
            let name = mysql_text(&r, "tname");
            let ttype = mysql_text(&r, "ttype");
            let row_estimate: Option<i64> = r.try_get("row_est").ok();
            let size_bytes: Option<i64> = r.try_get("total_bytes").ok();
            let comment = mysql_text_opt(&r, "tcomment");

            if ttype.contains("VIEW") {
                objs.views.push(ObjectItem {
                    name,
                    kind: "view".into(),
                    schema: Some(db.clone()),
                    database: Some(db.clone()),
                    row_estimate: None,
                    size_bytes: None,
                    comment,
                });
            } else {
                objs.tables.push(ObjectItem {
                    name,
                    kind: "table".into(),
                    schema: Some(db.clone()),
                    database: Some(db.clone()),
                    row_estimate,
                    size_bytes,
                    comment,
                });
            }
        }

        if let Ok(routine_rows) = sqlx::query(
            "SELECT ROUTINE_NAME AS rname, ROUTINE_TYPE AS rtype FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ? ORDER BY ROUTINE_NAME ASC",
        )
        .bind(&db)
        .fetch_all(&self.pool)
        .await
        {
            for r in routine_rows {
                let name = mysql_text(&r, "rname");
                let rtype = mysql_text(&r, "rtype");
                if rtype.eq_ignore_ascii_case("FUNCTION") {
                    objs.functions.push(ObjectItem {
                        name,
                        kind: "function".into(),
                        schema: Some(db.clone()),
                        database: Some(db.clone()),
                        row_estimate: None,
                        size_bytes: None,
                        comment: None,
                    });
                } else {
                    objs.procedures.push(ObjectItem {
                        name,
                        kind: "procedure".into(),
                        schema: Some(db.clone()),
                        database: Some(db.clone()),
                        row_estimate: None,
                        size_bytes: None,
                        comment: None,
                    });
                }
            }
        }

        if let Ok(trig_rows) = sqlx::query(
            "SELECT TRIGGER_NAME AS tgname FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = ? ORDER BY TRIGGER_NAME ASC",
        )
        .bind(&db)
        .fetch_all(&self.pool)
        .await
        {
            for r in trig_rows {
                objs.triggers.push(ObjectItem {
                    name: mysql_text(&r, "tgname"),
                    kind: "trigger".into(),
                    schema: Some(db.clone()),
                    database: Some(db.clone()),
                    row_estimate: None,
                    size_bytes: None,
                    comment: None,
                });
            }
        }

        Ok(objs)
    }

    async fn get_table_structure(&self, table: &TableRef) -> AppResult<TableStructure> {
        let db = self
            .resolve_db(table.database.as_deref().or(table.schema.as_deref()))
            .await?;

        let rows = sqlx::query(
            r#"
            SELECT
                COLUMN_NAME AS cname,
                DATA_TYPE AS dtype,
                COLUMN_TYPE AS ctype,
                CAST(ORDINAL_POSITION AS SIGNED) AS pos,
                IS_NULLABLE AS is_null,
                COLUMN_DEFAULT AS cdefault,
                COLUMN_KEY AS ckey,
                EXTRA AS cextra,
                CAST(CHARACTER_MAXIMUM_LENGTH AS SIGNED) AS char_len,
                CAST(NUMERIC_PRECISION AS SIGNED) AS num_prec,
                CAST(NUMERIC_SCALE AS SIGNED) AS num_scale,
                COLLATION_NAME AS coll_name,
                COLUMN_COMMENT AS ccomment
            FROM information_schema.COLUMNS
            WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
            ORDER BY ORDINAL_POSITION ASC
            "#,
        )
        .bind(&db)
        .bind(&table.table)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, self.label()))?;

        let mut columns = Vec::with_capacity(rows.len());
        let mut pks = Vec::new();
        let mut has_uni = false;

        for r in rows {
            let name = mysql_text(&r, "cname");
            let ckey = mysql_text(&r, "ckey");
            let extra = mysql_text(&r, "cextra");
            let is_null_str = mysql_text_opt(&r, "is_null").unwrap_or_else(|| "YES".into());
            let is_pk = ckey == "PRI";
            if is_pk {
                pks.push(name.clone());
            }
            if ckey == "UNI" {
                has_uni = true;
            }

            columns.push(ColumnInfo {
                name,
                data_type: mysql_text(&r, "dtype"),
                column_type: mysql_text(&r, "ctype"),
                ordinal_position: r.try_get::<i64, _>("pos").unwrap_or(1) as i32,
                is_nullable: is_null_str.eq_ignore_ascii_case("YES"),
                default_value: mysql_text_opt(&r, "cdefault"),
                is_primary_key: is_pk,
                is_auto_increment: extra.to_lowercase().contains("auto_increment"),
                is_generated: extra.to_lowercase().contains("generated"),
                character_max_length: r.try_get("char_len").ok().flatten(),
                numeric_precision: r.try_get("num_prec").ok().flatten(),
                numeric_scale: r.try_get("num_scale").ok().flatten(),
                collation: mysql_text_opt(&r, "coll_name"),
                comment: mysql_text_opt(&r, "ccomment").filter(|s| !s.is_empty()),
            });
        }

        let has_unique_identifier = !pks.is_empty() || has_uni;
        Ok(TableStructure {
            table: TableRef {
                database: Some(db),
                schema: table.schema.clone(),
                table: table.table.clone(),
            },
            columns,
            primary_key_columns: pks,
            has_unique_identifier,
            comment: None,
        })
    }

    async fn get_table_indexes(&self, table: &TableRef) -> AppResult<Vec<IndexInfo>> {
        let db = self
            .resolve_db(table.database.as_deref().or(table.schema.as_deref()))
            .await?;
        let rows = sqlx::query(
            r#"
            SELECT
                INDEX_NAME AS idx_name,
                COLUMN_NAME AS col_name,
                CAST(NON_UNIQUE AS SIGNED) AS non_unique,
                INDEX_TYPE AS idx_type
            FROM information_schema.STATISTICS
            WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
            ORDER BY INDEX_NAME ASC, SEQ_IN_INDEX ASC
            "#,
        )
        .bind(&db)
        .bind(&table.table)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, self.label()))?;

        let mut map: std::collections::BTreeMap<String, IndexInfo> =
            std::collections::BTreeMap::new();
        for r in rows {
            let name = mysql_text(&r, "idx_name");
            let col = mysql_text(&r, "col_name");
            let non_unique: i64 = r.try_get("non_unique").unwrap_or(1);
            let idx_type = mysql_text_opt(&r, "idx_type");
            let entry = map.entry(name.clone()).or_insert_with(|| IndexInfo {
                is_primary: name == "PRIMARY",
                is_unique: non_unique == 0,
                name,
                columns: Vec::new(),
                index_type: idx_type,
            });
            entry.columns.push(col);
        }
        Ok(map.into_values().collect())
    }

    async fn get_table_constraints(&self, table: &TableRef) -> AppResult<Vec<ConstraintInfo>> {
        let db = self
            .resolve_db(table.database.as_deref().or(table.schema.as_deref()))
            .await?;
        let rows = sqlx::query(
            r#"
            SELECT
                tc.CONSTRAINT_NAME AS cname,
                tc.CONSTRAINT_TYPE AS ctype,
                kcu.COLUMN_NAME AS col_name
            FROM information_schema.TABLE_CONSTRAINTS tc
            LEFT JOIN information_schema.KEY_COLUMN_USAGE kcu
                ON tc.CONSTRAINT_SCHEMA = kcu.CONSTRAINT_SCHEMA
                AND tc.TABLE_NAME = kcu.TABLE_NAME
                AND tc.CONSTRAINT_NAME = kcu.CONSTRAINT_NAME
            WHERE tc.TABLE_SCHEMA = ? AND tc.TABLE_NAME = ?
            ORDER BY tc.CONSTRAINT_NAME ASC, kcu.ORDINAL_POSITION ASC
            "#,
        )
        .bind(&db)
        .bind(&table.table)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, self.label()))?;

        let mut map: std::collections::BTreeMap<String, ConstraintInfo> =
            std::collections::BTreeMap::new();
        for r in rows {
            let cname = mysql_text(&r, "cname");
            let ctype = mysql_text(&r, "ctype");
            let col = mysql_text_opt(&r, "col_name");
            let entry = map.entry(cname.clone()).or_insert_with(|| ConstraintInfo {
                name: cname,
                constraint_type: ctype,
                columns: Vec::new(),
                definition: None,
            });
            if let Some(c) = col {
                entry.columns.push(c);
            }
        }
        Ok(map.into_values().collect())
    }

    async fn get_table_relations(&self, table: &TableRef) -> AppResult<Vec<ForeignKeyRelation>> {
        let db = self
            .resolve_db(table.database.as_deref().or(table.schema.as_deref()))
            .await?;
        let rows = sqlx::query(
            r#"
            SELECT
                kcu.CONSTRAINT_NAME AS cname,
                kcu.COLUMN_NAME AS src_col,
                kcu.REFERENCED_TABLE_SCHEMA AS tgt_schema,
                kcu.REFERENCED_TABLE_NAME AS tgt_table,
                kcu.REFERENCED_COLUMN_NAME AS tgt_col,
                rc.UPDATE_RULE AS upd_rule,
                rc.DELETE_RULE AS del_rule
            FROM information_schema.KEY_COLUMN_USAGE kcu
            JOIN information_schema.REFERENTIAL_CONSTRAINTS rc
                ON kcu.CONSTRAINT_SCHEMA = rc.CONSTRAINT_SCHEMA
                AND kcu.CONSTRAINT_NAME = rc.CONSTRAINT_NAME
            WHERE kcu.TABLE_SCHEMA = ? AND kcu.TABLE_NAME = ?
                AND kcu.REFERENCED_TABLE_NAME IS NOT NULL
            ORDER BY kcu.CONSTRAINT_NAME ASC, kcu.ORDINAL_POSITION ASC
            "#,
        )
        .bind(&db)
        .bind(&table.table)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, self.label()))?;

        let mut map: std::collections::BTreeMap<String, ForeignKeyRelation> =
            std::collections::BTreeMap::new();
        for r in rows {
            let cname = mysql_text(&r, "cname");
            let src_col = mysql_text(&r, "src_col");
            let tgt_schema = mysql_text_opt(&r, "tgt_schema");
            let tgt_table = mysql_text(&r, "tgt_table");
            let tgt_col = mysql_text(&r, "tgt_col");
            let upd = mysql_text_opt(&r, "upd_rule");
            let del = mysql_text_opt(&r, "del_rule");

            let entry = map
                .entry(cname.clone())
                .or_insert_with(|| ForeignKeyRelation {
                    constraint_name: cname,
                    source_schema: Some(db.clone()),
                    source_table: table.table.clone(),
                    source_columns: Vec::new(),
                    target_schema: tgt_schema,
                    target_table: tgt_table,
                    target_columns: Vec::new(),
                    on_update: upd,
                    on_delete: del,
                });
            entry.source_columns.push(src_col);
            entry.target_columns.push(tgt_col);
        }
        Ok(map.into_values().collect())
    }

    async fn preview_table_data(&self, req: &DataPreviewRequest) -> AppResult<DataPage> {
        let start = Instant::now();
        let structure = self.get_table_structure(&req.table).await?;
        let col_names: Vec<String> = structure.columns.iter().map(|c| c.name.clone()).collect();
        let eng = self.engine();

        let fq_table = qualified_table_name(&structure.table, eng);
        let where_clause = build_where_clause(
            req.filter.as_ref(),
            req.quick_search.as_deref(),
            &col_names,
            eng,
        )?;
        let order_clause = build_order_clause(req.sort.as_ref(), eng);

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
                .map_err(|e| AppError::from_sqlx(e, self.label()))?;
            let rows = sqlx::query(&data_sql)
                .fetch_all(&mut **conn)
                .await
                .map_err(|e| AppError::from_sqlx(e, self.label()))?;
            (total as u64, rows)
        } else {
            drop(tx_guard);
            let total: i64 = sqlx::query_scalar(&count_sql)
                .fetch_one(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, self.label()))?;
            let rows = sqlx::query(&data_sql)
                .fetch_all(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, self.label()))?;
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
        if statements.is_empty() {
            return Ok(Vec::new());
        }
        let timeout_dur = Duration::from_secs(opts.timeout_secs.unwrap_or(30).max(1) as u64);
        let mut results = Vec::with_capacity(statements.len());

        // Hold a single connection across the whole batch so TEMPORARY TABLEs and session variables persist.
        let tx_guard = self.tx_conn.lock().await;
        let mut pooled_conn = if tx_guard.is_none() {
            drop(tx_guard);
            Some(
                self.pool
                    .acquire()
                    .await
                    .map_err(|e| AppError::from_sqlx(e, self.label()))?,
            )
        } else {
            None
        };

        let mut tx_guard = if pooled_conn.is_none() {
            Some(self.tx_conn.lock().await)
        } else {
            None
        };
        let conn: &mut sqlx::MySqlConnection = if let Some(ref mut c) = pooled_conn {
            &mut *c
        } else if let Some(ref mut g) = tx_guard {
            g.as_mut()
                .ok_or_else(|| AppError::new(ErrorCategory::InternalError, "Transaction connection missing"))?
        } else {
            unreachable!()
        };

        if let Some(db) = opts.database.as_deref().filter(|s| !s.trim().is_empty()) {
            let use_sql = format!("USE {}", quote_ident(db, self.engine()));
            let _ = sqlx::Executor::execute(&mut *conn, use_sql.as_str()).await;
        }
        if let Ok(cid) = sqlx::query_scalar::<_, u64>("SELECT CONNECTION_ID()")
            .fetch_one(&mut *conn)
            .await
        {
            self.active_conn_id.store(cid, Ordering::SeqCst);
        }

        for (idx, stmt) in statements.into_iter().enumerate() {
            let effective_sql = if opts.explain_analyze {
                if self.is_mariadb {
                    format!("ANALYZE {}", stmt.sql)
                } else {
                    format!("EXPLAIN ANALYZE {}", stmt.sql)
                }
            } else if opts.explain {
                format!("EXPLAIN {}", stmt.sql)
            } else {
                stmt.sql.clone()
            };

            let stmt_start = Instant::now();
            let select_mode = opts.explain || opts.explain_analyze || is_select_like(&effective_sql);

            let res = tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = self.cancel_running_query().await;
                    return Err(AppError::new(ErrorCategory::QueryCancelled, "Query cancelled by user.").with_engine(self.label()));
                }
                timed = tokio::time::timeout(timeout_dur, self.run_on_conn(conn, idx, &effective_sql, select_mode, opts.limit, stmt_start)) => {
                    match timed {
                        Ok(Ok(inner)) => inner,
                        Ok(Err(e)) => {
                            self.active_conn_id.store(0, Ordering::SeqCst);
                            return Err(e);
                        }
                        Err(_) => {
                            let _ = self.cancel_running_query().await;
                            return Err(AppError::new(ErrorCategory::QueryTimeout, "Query execution timed out.").with_engine(self.label()));
                        }
                    }
                }
            };
            results.push(res);
        }

        self.active_conn_id.store(0, Ordering::SeqCst);
        Ok(results)
    }

    async fn execute_raw_batch(
        &self,
        statements: &[String],
        opts: &QueryOptions,
        cancel: CancellationToken,
    ) -> AppResult<()> {
        if statements.is_empty() {
            return Ok(());
        }
        let timeout_dur = Duration::from_secs(opts.timeout_secs.unwrap_or(300).max(1) as u64);

        let tx_guard = self.tx_conn.lock().await;
        let mut pooled_conn = if tx_guard.is_none() {
            drop(tx_guard);
            Some(
                self.pool
                    .acquire()
                    .await
                    .map_err(|e| AppError::from_sqlx(e, self.label()))?,
            )
        } else {
            None
        };

        let mut tx_guard = if pooled_conn.is_none() {
            Some(self.tx_conn.lock().await)
        } else {
            None
        };
        let conn: &mut sqlx::MySqlConnection = if let Some(ref mut c) = pooled_conn {
            &mut *c
        } else if let Some(ref mut g) = tx_guard {
            g.as_mut()
                .ok_or_else(|| AppError::new(ErrorCategory::InternalError, "Transaction connection missing"))?
        } else {
            unreachable!()
        };

        if let Some(db) = opts.database.as_deref().filter(|s| !s.trim().is_empty()) {
            let use_sql = format!("USE {}", quote_ident(db, self.engine()));
            let _ = sqlx::Executor::execute(&mut *conn, use_sql.as_str()).await;
        }

        for stmt in statements {
            if cancel.is_cancelled() {
                return Err(AppError::new(ErrorCategory::QueryCancelled, "Query cancelled by user.").with_engine(self.label()));
            }
            tokio::select! {
                _ = cancel.cancelled() => {
                    return Err(AppError::new(ErrorCategory::QueryCancelled, "Query cancelled by user.").with_engine(self.label()));
                }
                timed = tokio::time::timeout(timeout_dur, sqlx::Executor::execute(&mut *conn, stmt.as_str())) => {
                    match timed {
                        Ok(Ok(_)) => {}
                        Ok(Err(e)) => return Err(AppError::from_sqlx(e, self.label())),
                        Err(_) => {
                            return Err(AppError::new(ErrorCategory::QueryTimeout, "Query execution timed out.").with_engine(self.label()));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    async fn cancel_running_query(&self) -> AppResult<()> {
        let cid = self.active_conn_id.swap(0, Ordering::SeqCst);
        if cid > 0 {
            let kill_sql = format!("KILL QUERY {}", cid);
            let _ = sqlx::Executor::execute(&self.pool, kill_sql.as_str()).await;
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
            .map_err(|e| AppError::from_sqlx(e, self.label()))?;
        sqlx::Executor::execute(&mut *conn, "START TRANSACTION")
            .await
            .map_err(|e| AppError::from_sqlx(e, self.label()))?;
        *guard = Some(conn);
        Ok(())
    }

    async fn commit_transaction(&self) -> AppResult<()> {
        let mut guard = self.tx_conn.lock().await;
        if let Some(mut conn) = guard.take() {
            sqlx::Executor::execute(&mut *conn, "COMMIT")
                .await
                .map_err(|e| AppError::from_sqlx(e, self.label()))?;
        }
        Ok(())
    }

    async fn rollback_transaction(&self) -> AppResult<()> {
        let mut guard = self.tx_conn.lock().await;
        if let Some(mut conn) = guard.take() {
            let _ = sqlx::Executor::execute(&mut *conn, "ROLLBACK").await;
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
        let db = self
            .resolve_db(scope.database.as_deref().or(scope.schema.as_deref()))
            .await?;
        let eng = self.engine();

        let target_tables = if !scope.tables.is_empty() {
            scope.tables.clone()
        } else {
            let objs = self.list_objects(Some(&db), None).await?;
            objs.tables.into_iter().map(|t| t.name).collect()
        };

        let mut script = format!(
            "-- PhyDS {} Export (Database: {})\nSET FOREIGN_KEY_CHECKS = 0;\n\n",
            self.label(),
            db
        );

        for tbl in &target_tables {
            let fq = format!("{}.{}", quote_ident(&db, eng), quote_ident(tbl, eng));
            if opts.include_drop_table {
                script.push_str(&format!("DROP TABLE IF EXISTS {};\n", fq));
            }
            if opts.include_structure {
                let show_sql = format!("SHOW CREATE TABLE {}", fq);
                let row = sqlx::query(&show_sql)
                    .fetch_one(&self.pool)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, self.label()))?;
                if let Some(ddl) = mysql_text_at(&row, 1) {
                    script.push_str(&ddl);
                    script.push_str(";\n\n");
                }
            }
            if opts.include_data {
                let max_rows = opts.max_rows_per_table.unwrap_or(10_000);
                let sel = format!("SELECT * FROM {} LIMIT {}", fq, max_rows);
                let rows = sqlx::query(&sel)
                    .fetch_all(&self.pool)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, self.label()))?;
                if let Some(first) = rows.first() {
                    let cols: Vec<String> = first
                        .columns()
                        .iter()
                        .map(|c| quote_ident(c.name(), eng))
                        .collect();
                    for r in &rows {
                        let vals: Vec<String> = Self::decode_row(r)
                            .iter()
                            .map(json_value_to_sql_literal)
                            .collect();
                        script.push_str(&format!(
                            "INSERT INTO {} ({}) VALUES ({});\n",
                            quote_ident(tbl, eng),
                            cols.join(", "),
                            vals.join(", ")
                        ));
                    }
                    script.push('\n');
                }
            }
        }

        script.push_str("SET FOREIGN_KEY_CHECKS = 1;\n");
        Ok(script)
    }

    async fn disconnect(&self) -> AppResult<()> {
        let _ = self.rollback_transaction().await;
        self.pool.close().await;
        Ok(())
    }
}

impl MysqlSession {
    fn rows_to_result(
        idx: usize,
        sql: &str,
        rows: Vec<MySqlRow>,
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
