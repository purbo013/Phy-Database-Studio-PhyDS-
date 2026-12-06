//! Microsoft SQL Server adapter built on `tiberius` (TDS 7.3+).
//!
//! A single TDS connection is kept per session (so `BEGIN TRANSACTION` pins naturally).
//! Cancelling or timing out a running statement discards the in-flight connection; the next
//! operation reconnects transparently. An active manual transaction is rolled back by the
//! server in that case and the UI is informed through `in_transaction() == false`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use serde_json::Value;
use tiberius::{AuthMethod, Client, ColumnData, Config, EncryptionLevel, FromSql, Row};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, MutexGuard};
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};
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

const ENGINE_LABEL: &str = "SQL Server";

type MsClient = Client<Compat<TcpStream>>;
type ResultSet = (Vec<ColumnMeta>, Vec<Vec<Value>>);

pub struct MssqlDriver;

fn caps() -> DriverCapabilities {
    DriverCapabilities {
        engine: DatabaseEngine::Mssql,
        supports_databases: true,
        supports_schemas: true,
        supports_views: true,
        supports_materialized_views: false,
        supports_routines: true,
        supports_triggers: true,
        supports_sequences: false,
        supports_transactions: true,
        supports_explain: true,
        supports_explain_analyze: false,
        supports_ssh_tunnel: true,
        supports_ssl: true,
        supports_users_roles: true,
        identifier_quote: "[".to_string(),
    }
}

fn ms_err(e: tiberius::error::Error) -> AppError {
    let raw = e.to_string();
    let lower = raw.to_lowercase();
    let category = if lower.contains("login failed") {
        ErrorCategory::AuthenticationFailed
    } else if lower.contains("certificate") || lower.contains("tls") || lower.contains("ssl") {
        ErrorCategory::TlsError
    } else if lower.contains("permission") || lower.contains("denied") {
        ErrorCategory::PermissionDenied
    } else if lower.contains("incorrect syntax")
        || lower.contains("invalid column")
        || lower.contains("invalid object")
    {
        ErrorCategory::SqlSyntaxError
    } else if lower.contains("connection") || lower.contains("refused") || lower.contains("io error")
    {
        ErrorCategory::ConnectionFailed
    } else {
        ErrorCategory::InternalError
    };
    AppError::new(category, raw).with_engine(ENGINE_LABEL)
}

fn build_config(config: &ResolvedConnectionConfig) -> AppResult<Config> {
    let mut cfg = Config::new();
    cfg.host(&config.effective_host);
    cfg.port(if config.effective_port == 0 {
        1433
    } else {
        config.effective_port
    });
    cfg.authentication(AuthMethod::sql_server(
        &config.profile.username,
        config.db_password.clone().unwrap_or_default(),
    ));
    if let Some(db) = config
        .profile
        .default_database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cfg.database(db);
    }
    cfg.application_name("PhyDS");

    match config.profile.ssl_mode {
        SslMode::Disable => cfg.encryption(EncryptionLevel::Off),
        SslMode::Prefer => {
            cfg.encryption(EncryptionLevel::On);
            cfg.trust_cert();
        }
        SslMode::Require => {
            cfg.encryption(EncryptionLevel::Required);
            cfg.trust_cert();
        }
        SslMode::VerifyCa => {
            cfg.encryption(EncryptionLevel::Required);
            if let Some(ca) = config
                .profile
                .ssl_ca_cert_path
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                let p = validate_safe_file_path(ca)?;
                cfg.trust_cert_ca(p.to_string_lossy().to_string());
            }
        }
    }
    Ok(cfg)
}

async fn open_client(cfg: &Config) -> AppResult<MsClient> {
    let tcp = TcpStream::connect(cfg.get_addr()).await.map_err(|e| {
        AppError::new(
            ErrorCategory::ConnectionFailed,
            "Could not reach the SQL Server host.",
        )
        .with_detail(e.to_string())
        .with_engine(ENGINE_LABEL)
    })?;
    let _ = tcp.set_nodelay(true);
    Client::connect(cfg.clone(), tcp.compat_write())
        .await
        .map_err(ms_err)
}

fn cell_to_json(cd: ColumnData<'static>) -> Value {
    match &cd {
        ColumnData::U8(v) => v.map(|x| Value::Number(x.into())).unwrap_or(Value::Null),
        ColumnData::I16(v) => v.map(|x| Value::Number(x.into())).unwrap_or(Value::Null),
        ColumnData::I32(v) => v.map(|x| Value::Number(x.into())).unwrap_or(Value::Null),
        ColumnData::I64(v) => v.map(|x| Value::Number(x.into())).unwrap_or(Value::Null),
        ColumnData::F32(v) => v
            .and_then(|x| serde_json::Number::from_f64(x as f64))
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ColumnData::F64(v) => v
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ColumnData::Bit(v) => v.map(Value::Bool).unwrap_or(Value::Null),
        ColumnData::String(v) => v
            .as_ref()
            .map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null),
        ColumnData::Guid(v) => v
            .map(|g| Value::String(g.to_string()))
            .unwrap_or(Value::Null),
        ColumnData::Binary(v) => v
            .as_ref()
            .map(|b| Value::String(format_hex_preview(b)))
            .unwrap_or(Value::Null),
        ColumnData::Numeric(_) => rust_decimal::Decimal::from_sql(&cd)
            .ok()
            .flatten()
            .map(|d| Value::String(d.to_string()))
            .unwrap_or(Value::Null),
        ColumnData::DateTime(_) | ColumnData::SmallDateTime(_) | ColumnData::DateTime2(_) => {
            NaiveDateTime::from_sql(&cd)
                .ok()
                .flatten()
                .map(|d| Value::String(d.format("%Y-%m-%d %H:%M:%S%.f").to_string()))
                .unwrap_or(Value::Null)
        }
        ColumnData::Date(_) => NaiveDate::from_sql(&cd)
            .ok()
            .flatten()
            .map(|d| Value::String(d.format("%Y-%m-%d").to_string()))
            .unwrap_or(Value::Null),
        ColumnData::Time(_) => NaiveTime::from_sql(&cd)
            .ok()
            .flatten()
            .map(|d| Value::String(d.format("%H:%M:%S%.f").to_string()))
            .unwrap_or(Value::Null),
        ColumnData::DateTimeOffset(_) => DateTime::<Utc>::from_sql(&cd)
            .ok()
            .flatten()
            .map(|d| Value::String(d.to_rfc3339()))
            .unwrap_or(Value::Null),
        ColumnData::Xml(_) => Value::String("[XML]".to_string()),
    }
}

fn type_label(ct: tiberius::ColumnType) -> String {
    use tiberius::ColumnType as T;
    match ct {
        T::Int1 | T::Int2 | T::Int4 | T::Intn => "INT".into(),
        T::Int8 => "BIGINT".into(),
        T::Bit | T::Bitn => "BIT".into(),
        T::Float4 | T::Float8 | T::Floatn => "FLOAT".into(),
        T::Decimaln | T::Numericn => "DECIMAL".into(),
        T::BigVarChar | T::BigChar => "VARCHAR".into(),
        T::NVarchar | T::NChar => "NVARCHAR".into(),
        T::Text | T::NText => "TEXT".into(),
        T::Datetime | T::Datetime4 | T::Datetimen | T::Datetime2 => "DATETIME".into(),
        T::Daten => "DATE".into(),
        T::Timen => "TIME".into(),
        T::DatetimeOffsetn => "DATETIMEOFFSET".into(),
        T::Guid => "UNIQUEIDENTIFIER".into(),
        T::BigVarBin | T::BigBinary | T::Image => "VARBINARY".into(),
        other => format!("{:?}", other).to_uppercase(),
    }
}

fn row_columns(row: &Row) -> Vec<ColumnMeta> {
    row.columns()
        .iter()
        .map(|c| ColumnMeta {
            name: c.name().to_string(),
            data_type: type_label(c.column_type()),
        })
        .collect()
}

async fn query_sets(client: &mut MsClient, sql: &str) -> AppResult<Vec<ResultSet>> {
    let sets = client
        .simple_query(sql)
        .await
        .map_err(ms_err)?
        .into_results()
        .await
        .map_err(ms_err)?;
    let mut out = Vec::with_capacity(sets.len());
    for set in sets {
        let cols = set.first().map(row_columns).unwrap_or_default();
        let rows = set
            .into_iter()
            .map(|r| r.into_iter().map(cell_to_json).collect::<Vec<Value>>())
            .collect();
        out.push((cols, rows));
    }
    Ok(out)
}

fn js(row: &[Value], i: usize) -> Option<String> {
    match row.get(i) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => Some(other.to_string()),
    }
}

fn ji(row: &[Value], i: usize) -> Option<i64> {
    match row.get(i) {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(Value::String(s)) => s.parse::<f64>().ok().map(|f| f as i64),
        _ => None,
    }
}

fn jb(row: &[Value], i: usize) -> bool {
    match row.get(i) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => matches!(s.as_str(), "1" | "true" | "TRUE"),
        _ => false,
    }
}

fn nlit(s: &str) -> String {
    format!("N'{}'", s.replace('\'', "''"))
}

fn db_prefix(db: Option<&str>) -> String {
    match db.map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => format!("{}.", quote_ident(d, DatabaseEngine::Mssql)),
        None => String::new(),
    }
}

fn schema_or_dbo(schema: Option<&str>) -> String {
    schema
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("dbo")
        .to_string()
}

/// Three-part `[db].[schema].[table]` literal suitable for `OBJECT_ID(N'...')`.
fn object_id_expr(table: &TableRef) -> String {
    let mut parts = Vec::new();
    if let Some(d) = table.database.as_deref().filter(|s| !s.is_empty()) {
        parts.push(quote_ident(d, DatabaseEngine::Mssql));
    }
    parts.push(quote_ident(
        &schema_or_dbo(table.schema.as_deref()),
        DatabaseEngine::Mssql,
    ));
    parts.push(quote_ident(&table.table, DatabaseEngine::Mssql));
    format!("OBJECT_ID({})", nlit(&parts.join(".")))
}

fn column_type_text(data_type: &str, max_len: i64, precision: i64, scale: i64) -> String {
    let lower = data_type.to_lowercase();
    match lower.as_str() {
        "varchar" | "char" | "varbinary" | "binary" => {
            if max_len < 0 {
                format!("{}(max)", lower)
            } else {
                format!("{}({})", lower, max_len)
            }
        }
        "nvarchar" | "nchar" => {
            if max_len < 0 {
                format!("{}(max)", lower)
            } else {
                format!("{}({})", lower, max_len / 2)
            }
        }
        "decimal" | "numeric" => format!("{}({},{})", lower, precision, scale),
        _ => lower,
    }
}

#[async_trait]
impl DatabaseDriver for MssqlDriver {
    fn capabilities(&self) -> DriverCapabilities {
        caps()
    }

    async fn test_connection(&self, config: &ResolvedConnectionConfig) -> AppResult<ServerInfo> {
        let start = Instant::now();
        let cfg = build_config(config)?;
        let mut client = open_client(&cfg).await?;
        let sets = query_sets(
            &mut client,
            "SELECT @@VERSION, SUSER_SNAME(), DB_NAME()",
        )
        .await?;
        let row = sets
            .into_iter()
            .next()
            .and_then(|(_, rows)| rows.into_iter().next())
            .unwrap_or_default();
        let _ = client.close().await;
        Ok(server_info_from(&row, config, start))
    }

    async fn connect(
        &self,
        config: &ResolvedConnectionConfig,
    ) -> AppResult<Box<dyn DriverSession>> {
        let start = Instant::now();
        let cfg = build_config(config)?;
        let mut client = open_client(&cfg).await?;
        let sets = query_sets(
            &mut client,
            "SELECT @@VERSION, SUSER_SNAME(), DB_NAME()",
        )
        .await?;
        let row = sets
            .into_iter()
            .next()
            .and_then(|(_, rows)| rows.into_iter().next())
            .unwrap_or_default();
        let info = server_info_from(&row, config, start);
        Ok(Box::new(MssqlSession {
            client: Mutex::new(Some(client)),
            cfg,
            server_info: info,
            in_tx: AtomicBool::new(false),
        }))
    }
}

fn server_info_from(row: &[Value], config: &ResolvedConnectionConfig, start: Instant) -> ServerInfo {
    let full = js(row, 0).unwrap_or_else(|| ENGINE_LABEL.to_string());
    let first_line = full.lines().next().unwrap_or(&full).trim().to_string();
    ServerInfo {
        engine: DatabaseEngine::Mssql,
        version: first_line,
        current_user: js(row, 1),
        active_database: js(row, 2),
        host_summary: format!("{}:{}", config.profile.host, config.profile.port),
        via_ssh_tunnel: config.profile.ssh.enabled,
        latency_ms: start.elapsed().as_millis() as u64,
        read_only: config.profile.read_only,
    }
}

pub struct MssqlSession {
    client: Mutex<Option<MsClient>>,
    cfg: Config,
    server_info: ServerInfo,
    in_tx: AtomicBool,
}

impl MssqlSession {
    async fn lock_client(&self) -> AppResult<MutexGuard<'_, Option<MsClient>>> {
        let mut g = self.client.lock().await;
        if g.is_none() {
            *g = Some(open_client(&self.cfg).await?);
            self.in_tx.store(false, Ordering::SeqCst);
        }
        Ok(g)
    }

    async fn sets(&self, sql: &str) -> AppResult<Vec<ResultSet>> {
        let mut g = self.lock_client().await?;
        let client = g.as_mut().expect("client ensured");
        query_sets(client, sql).await
    }

    async fn rows(&self, sql: &str) -> AppResult<Vec<Vec<Value>>> {
        Ok(self
            .sets(sql)
            .await?
            .into_iter()
            .next()
            .map(|(_, r)| r)
            .unwrap_or_default())
    }

    async fn exec_batch(&self, sql: &str) -> AppResult<u64> {
        let mut g = self.lock_client().await?;
        let client = g.as_mut().expect("client ensured");
        let res = client.execute(sql, &[]).await.map_err(ms_err)?;
        Ok(res.total())
    }

    async fn discard_connection(&self) {
        let mut g = self.client.lock().await;
        *g = None;
        self.in_tx.store(false, Ordering::SeqCst);
    }

    async fn run_single_statement(
        &self,
        idx: usize,
        sql: &str,
        select_mode: bool,
        limit: Option<u32>,
        started: Instant,
    ) -> AppResult<StatementResult> {
        if select_mode {
            let (columns, mut rows) = self
                .sets(sql)
                .await?
                .into_iter()
                .next()
                .unwrap_or_default();
            if let Some(l) = limit {
                rows.truncate(l as usize);
            }
            let n = rows.len();
            Ok(StatementResult {
                statement_index: idx,
                sql: sql.to_string(),
                columns,
                rows,
                affected_rows: None,
                duration_ms: started.elapsed().as_millis() as u64,
                message: format!("{} row(s) returned", n),
                is_query: true,
            })
        } else {
            let affected = self.exec_batch(sql).await?;
            Ok(StatementResult {
                statement_index: idx,
                sql: sql.to_string(),
                columns: Vec::new(),
                rows: Vec::new(),
                affected_rows: Some(affected),
                duration_ms: started.elapsed().as_millis() as u64,
                message: format!("Affected {} row(s)", affected),
                is_query: false,
            })
        }
    }

    fn resolve_table(&self, table: &TableRef) -> TableRef {
        TableRef {
            database: table
                .database
                .clone()
                .or_else(|| self.server_info.active_database.clone()),
            schema: Some(schema_or_dbo(table.schema.as_deref())),
            table: table.table.clone(),
        }
    }
}

#[async_trait]
impl DriverSession for MssqlSession {
    fn capabilities(&self) -> DriverCapabilities {
        caps()
    }

    async fn get_server_info(&self) -> AppResult<ServerInfo> {
        Ok(self.server_info.clone())
    }

    async fn list_databases(&self) -> AppResult<Vec<DatabaseItem>> {
        let rows = self
            .rows(
                "SELECT d.name, d.collation_name, \
                 CAST((SELECT SUM(CAST(mf.size AS bigint)) * 8192 FROM sys.master_files mf WHERE mf.database_id = d.database_id) AS bigint) \
                 FROM sys.databases d WHERE d.state_desc = 'ONLINE' ORDER BY d.name",
            )
            .await?;
        Ok(rows
            .iter()
            .map(|r| DatabaseItem {
                name: js(r, 0).unwrap_or_default(),
                charset: js(r, 1),
                size_bytes: ji(r, 2),
            })
            .collect())
    }

    async fn list_schemas(&self, database: Option<&str>) -> AppResult<Vec<SchemaItem>> {
        let active_db = database
            .map(|s| s.to_string())
            .or_else(|| self.server_info.active_database.clone());
        let sql = format!(
            "SELECT name FROM {}sys.schemas \
             WHERE name NOT IN ('sys','INFORMATION_SCHEMA','guest') AND name NOT LIKE 'db[_]%' \
             ORDER BY CASE WHEN name = 'dbo' THEN 0 ELSE 1 END, name",
            db_prefix(active_db.as_deref())
        );
        let rows = self.rows(&sql).await?;
        Ok(rows
            .iter()
            .map(|r| SchemaItem {
                name: js(r, 0).unwrap_or_default(),
                database: active_db.clone(),
            })
            .collect())
    }

    async fn list_objects(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
    ) -> AppResult<SchemaObjects> {
        let ns = schema_or_dbo(schema);
        let db_name = database
            .map(|s| s.to_string())
            .or_else(|| self.server_info.active_database.clone());
        let p = db_prefix(db_name.as_deref());
        let sql = format!(
            "SELECT o.name, o.type, \
             (SELECT SUM(CAST(ps.row_count AS bigint)) FROM {p}sys.dm_db_partition_stats ps WHERE ps.object_id = o.object_id AND ps.index_id IN (0,1)) AS row_est \
             FROM {p}sys.objects o JOIN {p}sys.schemas s ON s.schema_id = o.schema_id \
             WHERE s.name = {ns} AND o.is_ms_shipped = 0 AND o.type IN ('U','V','P','FN','IF','TF','TR') \
             ORDER BY o.name",
            p = p,
            ns = nlit(&ns)
        );
        let rows = self.rows(&sql).await?;
        let mut objs = SchemaObjects::default();
        for r in rows {
            let name = js(&r, 0).unwrap_or_default();
            let kind = js(&r, 1).unwrap_or_default();
            let kind = kind.trim();
            let (target, label) = match kind {
                "U" => (0, "table"),
                "V" => (1, "view"),
                "P" => (2, "procedure"),
                "FN" | "IF" | "TF" => (3, "function"),
                _ => (4, "trigger"),
            };
            let item = ObjectItem {
                name,
                kind: label.into(),
                schema: Some(ns.clone()),
                database: db_name.clone(),
                row_estimate: if kind == "U" { ji(&r, 2) } else { None },
                size_bytes: None,
                comment: None,
            };
            match target {
                0 => objs.tables.push(item),
                1 => objs.views.push(item),
                2 => objs.procedures.push(item),
                3 => objs.functions.push(item),
                _ => objs.triggers.push(item),
            }
        }
        Ok(objs)
    }

    async fn get_table_structure(&self, table: &TableRef) -> AppResult<TableStructure> {
        let tref = self.resolve_table(table);
        let p = db_prefix(tref.database.as_deref());
        let sql = format!(
            "SELECT c.name, t.name, c.column_id, c.is_nullable, c.is_identity, c.is_computed, \
             c.max_length, c.precision, c.scale, c.collation_name, dc.definition, \
             CASE WHEN EXISTS (SELECT 1 FROM {p}sys.index_columns ic JOIN {p}sys.indexes i \
                ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
                WHERE i.is_primary_key = 1 AND ic.object_id = c.object_id AND ic.column_id = c.column_id) THEN 1 ELSE 0 END \
             FROM {p}sys.columns c \
             JOIN {p}sys.types t ON t.user_type_id = c.user_type_id \
             LEFT JOIN {p}sys.default_constraints dc ON dc.object_id = c.default_object_id \
             WHERE c.object_id = {oid} ORDER BY c.column_id",
            p = p,
            oid = object_id_expr(&tref)
        );
        let rows = self.rows(&sql).await?;
        if rows.is_empty() {
            return Err(AppError::validation(format!(
                "Table '{}' was not found or has no visible columns.",
                tref.table
            ))
            .with_engine(ENGINE_LABEL));
        }

        let mut columns = Vec::with_capacity(rows.len());
        let mut pks = Vec::new();
        for r in &rows {
            let name = js(r, 0).unwrap_or_default();
            let dtype = js(r, 1).unwrap_or_default();
            let max_len = ji(r, 6).unwrap_or(0);
            let precision = ji(r, 7).unwrap_or(0);
            let scale = ji(r, 8).unwrap_or(0);
            let is_pk = jb(r, 11);
            if is_pk {
                pks.push(name.clone());
            }
            columns.push(ColumnInfo {
                column_type: column_type_text(&dtype, max_len, precision, scale),
                data_type: dtype.clone(),
                name,
                ordinal_position: ji(r, 2).unwrap_or(0) as i32,
                is_nullable: jb(r, 3),
                default_value: js(r, 10),
                is_primary_key: is_pk,
                is_auto_increment: jb(r, 4),
                is_generated: jb(r, 5),
                character_max_length: if max_len > 0 {
                    Some(if matches!(dtype.to_lowercase().as_str(), "nvarchar" | "nchar") {
                        max_len / 2
                    } else {
                        max_len
                    })
                } else {
                    None
                },
                numeric_precision: if precision > 0 { Some(precision) } else { None },
                numeric_scale: if precision > 0 { Some(scale) } else { None },
                collation: js(r, 9),
                comment: None,
            });
        }

        let has_unique = !pks.is_empty()
            || self
                .get_table_indexes(&tref)
                .await
                .map(|idx| idx.iter().any(|i| i.is_unique))
                .unwrap_or(false);

        Ok(TableStructure {
            table: tref,
            columns,
            primary_key_columns: pks,
            has_unique_identifier: has_unique,
            comment: None,
        })
    }

    async fn get_table_indexes(&self, table: &TableRef) -> AppResult<Vec<IndexInfo>> {
        let tref = self.resolve_table(table);
        let p = db_prefix(tref.database.as_deref());
        let sql = format!(
            "SELECT i.name, i.is_unique, i.is_primary_key, i.type_desc, c.name \
             FROM {p}sys.indexes i \
             JOIN {p}sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
             JOIN {p}sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
             WHERE i.object_id = {oid} AND i.name IS NOT NULL AND ic.is_included_column = 0 \
             ORDER BY i.name, ic.key_ordinal",
            p = p,
            oid = object_id_expr(&tref)
        );
        let rows = self.rows(&sql).await?;
        let mut out: Vec<IndexInfo> = Vec::new();
        for r in rows {
            let name = js(&r, 0).unwrap_or_default();
            let col = js(&r, 4).unwrap_or_default();
            if let Some(existing) = out.iter_mut().find(|i| i.name == name) {
                existing.columns.push(col);
            } else {
                out.push(IndexInfo {
                    name,
                    columns: vec![col],
                    is_unique: jb(&r, 1),
                    is_primary: jb(&r, 2),
                    index_type: js(&r, 3),
                });
            }
        }
        Ok(out)
    }

    async fn get_table_constraints(&self, table: &TableRef) -> AppResult<Vec<ConstraintInfo>> {
        let tref = self.resolve_table(table);
        let p = db_prefix(tref.database.as_deref());
        let mut out = Vec::new();

        for idx in self.get_table_indexes(&tref).await? {
            if idx.is_primary {
                out.push(ConstraintInfo {
                    name: idx.name,
                    constraint_type: "PRIMARY KEY".into(),
                    columns: idx.columns,
                    definition: None,
                });
            }
        }

        let uq_sql = format!(
            "SELECT i.name, c.name FROM {p}sys.indexes i \
             JOIN {p}sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
             JOIN {p}sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
             WHERE i.object_id = {oid} AND i.is_unique_constraint = 1 ORDER BY i.name, ic.key_ordinal",
            p = p,
            oid = object_id_expr(&tref)
        );
        for r in self.rows(&uq_sql).await? {
            let name = js(&r, 0).unwrap_or_default();
            let col = js(&r, 1).unwrap_or_default();
            if let Some(ex) = out
                .iter_mut()
                .find(|c: &&mut ConstraintInfo| c.name == name && c.constraint_type == "UNIQUE")
            {
                ex.columns.push(col);
            } else {
                out.push(ConstraintInfo {
                    name,
                    constraint_type: "UNIQUE".into(),
                    columns: vec![col],
                    definition: None,
                });
            }
        }

        let ck_sql = format!(
            "SELECT name, definition FROM {p}sys.check_constraints WHERE parent_object_id = {oid}",
            p = p,
            oid = object_id_expr(&tref)
        );
        for r in self.rows(&ck_sql).await? {
            out.push(ConstraintInfo {
                name: js(&r, 0).unwrap_or_default(),
                constraint_type: "CHECK".into(),
                columns: Vec::new(),
                definition: js(&r, 1),
            });
        }

        for rel in self.get_table_relations(&tref).await? {
            out.push(ConstraintInfo {
                name: rel.constraint_name,
                constraint_type: "FOREIGN KEY".into(),
                columns: rel.source_columns,
                definition: Some(format!(
                    "REFERENCES {}({})",
                    rel.target_table,
                    rel.target_columns.join(", ")
                )),
            });
        }
        Ok(out)
    }

    async fn get_table_relations(&self, table: &TableRef) -> AppResult<Vec<ForeignKeyRelation>> {
        let tref = self.resolve_table(table);
        let p = db_prefix(tref.database.as_deref());
        let sql = format!(
            "SELECT fk.name, ps.name, pt.name, pc.name, rs.name, rt.name, rc.name, \
             fk.update_referential_action_desc, fk.delete_referential_action_desc \
             FROM {p}sys.foreign_keys fk \
             JOIN {p}sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
             JOIN {p}sys.tables pt ON pt.object_id = fk.parent_object_id \
             JOIN {p}sys.schemas ps ON ps.schema_id = pt.schema_id \
             JOIN {p}sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id \
             JOIN {p}sys.tables rt ON rt.object_id = fk.referenced_object_id \
             JOIN {p}sys.schemas rs ON rs.schema_id = rt.schema_id \
             JOIN {p}sys.columns rc ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id \
             WHERE fk.parent_object_id = {oid} ORDER BY fk.name, fkc.constraint_column_id",
            p = p,
            oid = object_id_expr(&tref)
        );
        let rows = self.rows(&sql).await?;
        let mut out: Vec<ForeignKeyRelation> = Vec::new();
        for r in rows {
            let name = js(&r, 0).unwrap_or_default();
            let scol = js(&r, 3).unwrap_or_default();
            let tcol = js(&r, 6).unwrap_or_default();
            if let Some(ex) = out.iter_mut().find(|f| f.constraint_name == name) {
                ex.source_columns.push(scol);
                ex.target_columns.push(tcol);
            } else {
                out.push(ForeignKeyRelation {
                    constraint_name: name,
                    source_schema: js(&r, 1),
                    source_table: js(&r, 2).unwrap_or_default(),
                    source_columns: vec![scol],
                    target_schema: js(&r, 4),
                    target_table: js(&r, 5).unwrap_or_default(),
                    target_columns: vec![tcol],
                    on_update: js(&r, 7),
                    on_delete: js(&r, 8),
                });
            }
        }
        Ok(out)
    }

    async fn preview_table_data(&self, req: &DataPreviewRequest) -> AppResult<DataPage> {
        let start = Instant::now();
        let structure = self.get_table_structure(&req.table).await?;
        let col_names: Vec<String> = structure.columns.iter().map(|c| c.name.clone()).collect();
        let engine = DatabaseEngine::Mssql;

        let fq_table = qualified_table_name(&structure.table, engine);
        let where_clause = build_where_clause(
            req.filter.as_ref(),
            req.quick_search.as_deref(),
            &col_names,
            engine,
        )?;
        let order_clause = build_order_clause(req.sort.as_ref(), engine).or_else(|| {
            if structure.primary_key_columns.is_empty() {
                None
            } else {
                Some(
                    structure
                        .primary_key_columns
                        .iter()
                        .map(|c| quote_ident(c, engine))
                        .collect::<Vec<_>>()
                        .join(", "),
                )
            }
        });

        let page = req.page.max(1);
        let page_size = req.page_size.clamp(1, 5000);
        let offset = (page - 1) * page_size;

        let mut data_sql = format!("SELECT * FROM {}", fq_table);
        let mut count_sql = format!("SELECT COUNT_BIG(*) FROM {}", fq_table);
        if let Some(ref w) = where_clause {
            data_sql.push_str(" WHERE ");
            data_sql.push_str(w);
            count_sql.push_str(" WHERE ");
            count_sql.push_str(w);
        }
        data_sql.push_str(" ORDER BY ");
        data_sql.push_str(order_clause.as_deref().unwrap_or("(SELECT NULL)"));
        data_sql.push_str(&format!(
            " OFFSET {} ROWS FETCH NEXT {} ROWS ONLY",
            offset, page_size
        ));

        let total = self
            .rows(&count_sql)
            .await?
            .first()
            .and_then(|r| ji(r, 0))
            .unwrap_or(0)
            .max(0) as u64;
        let rows = self.rows(&data_sql).await?;

        let columns: Vec<ColumnMeta> = structure
            .columns
            .iter()
            .map(|c| ColumnMeta {
                name: c.name.clone(),
                data_type: c.column_type.clone(),
            })
            .collect();

        Ok(DataPage {
            columns,
            rows,
            total_rows: Some(total),
            page,
            page_size,
            primary_keys: structure.primary_key_columns.clone(),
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
        if let Some(db) = opts.database.as_deref().filter(|s| !s.trim().is_empty()) {
            self.exec_batch(&format!("USE {}", quote_ident(db, DatabaseEngine::Mssql)))
                .await?;
        }

        if opts.explain || opts.explain_analyze {
            let started = Instant::now();
            self.exec_batch("SET SHOWPLAN_TEXT ON").await?;
            let plan_res = self.run_single_statement(0, sql, true, opts.limit, started).await;
            let _ = self.exec_batch("SET SHOWPLAN_TEXT OFF").await;
            return Ok(vec![plan_res?]);
        }

        let statements = split_sql_statements(sql);
        let timeout_dur = Duration::from_secs(opts.timeout_secs.unwrap_or(30).max(1) as u64);
        let mut results = Vec::with_capacity(statements.len());

        for (idx, stmt) in statements.into_iter().enumerate() {
            let started = Instant::now();
            let select_mode = is_select_like(&stmt.sql);
            let outcome = tokio::select! {
                _ = cancel.cancelled() => {
                    self.discard_connection().await;
                    return Err(AppError::new(ErrorCategory::QueryCancelled, "Query cancelled by user.")
                        .with_engine(ENGINE_LABEL)
                        .with_suggestion("The SQL Server connection was reset; any open transaction was rolled back."));
                }
                timed = tokio::time::timeout(
                    timeout_dur,
                    self.run_single_statement(idx, &stmt.sql, select_mode, opts.limit, started),
                ) => {
                    match timed {
                        Ok(inner) => inner?,
                        Err(_) => {
                            self.discard_connection().await;
                            return Err(AppError::new(ErrorCategory::QueryTimeout, "Query execution timed out.")
                                .with_engine(ENGINE_LABEL));
                        }
                    }
                }
            };
            results.push(outcome);
        }
        Ok(results)
    }

    async fn cancel_running_query(&self) -> AppResult<()> {
        // In-flight futures are dropped by `execute_query`; the connection is discarded there.
        Ok(())
    }

    async fn begin_transaction(&self) -> AppResult<()> {
        if self.in_tx.load(Ordering::SeqCst) {
            return Err(AppError::validation(
                "A transaction is already active on this session.",
            ));
        }
        self.exec_batch("BEGIN TRANSACTION").await?;
        self.in_tx.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn commit_transaction(&self) -> AppResult<()> {
        if self.in_tx.swap(false, Ordering::SeqCst) {
            self.exec_batch("COMMIT TRANSACTION").await?;
        }
        Ok(())
    }

    async fn rollback_transaction(&self) -> AppResult<()> {
        if self.in_tx.swap(false, Ordering::SeqCst) {
            let _ = self.exec_batch("ROLLBACK TRANSACTION").await;
        }
        Ok(())
    }

    async fn in_transaction(&self) -> bool {
        self.in_tx.load(Ordering::SeqCst)
    }

    async fn export_schema(
        &self,
        scope: &ExportScope,
        opts: &SchemaExportOptions,
    ) -> AppResult<String> {
        let ns = schema_or_dbo(scope.schema.as_deref());
        let engine = DatabaseEngine::Mssql;
        let target_tables = if !scope.tables.is_empty() {
            scope.tables.clone()
        } else {
            self.list_objects(scope.database.as_deref(), Some(&ns))
                .await?
                .tables
                .into_iter()
                .map(|t| t.name)
                .collect()
        };

        let mut script = format!("-- PhyDS SQL Server Export (Schema: {})\n\n", ns);
        for tbl in &target_tables {
            let tref = TableRef {
                database: scope.database.clone(),
                schema: Some(ns.clone()),
                table: tbl.clone(),
            };
            let fq = qualified_table_name(&tref, engine);
            if opts.include_drop_table {
                script.push_str(&format!(
                    "IF OBJECT_ID({}, N'U') IS NOT NULL DROP TABLE {};\nGO\n",
                    nlit(&fq),
                    fq
                ));
            }
            if opts.include_structure {
                let st = self.get_table_structure(&tref).await?;
                let mut defs = Vec::with_capacity(st.columns.len() + 1);
                for c in &st.columns {
                    let mut def = format!("  {} {}", quote_ident(&c.name, engine), c.column_type);
                    if c.is_auto_increment {
                        def.push_str(" IDENTITY(1,1)");
                    }
                    if !c.is_nullable {
                        def.push_str(" NOT NULL");
                    }
                    defs.push(def);
                }
                if !st.primary_key_columns.is_empty() {
                    let pk: Vec<String> = st
                        .primary_key_columns
                        .iter()
                        .map(|p| quote_ident(p, engine))
                        .collect();
                    defs.push(format!("  PRIMARY KEY ({})", pk.join(", ")));
                }
                script.push_str(&format!("CREATE TABLE {} (\n{}\n);\nGO\n\n", fq, defs.join(",\n")));
            }
            if opts.include_data {
                let max_rows = opts.max_rows_per_table.unwrap_or(10_000);
                let sel = format!("SELECT TOP {} * FROM {}", max_rows, fq);
                let (cols, rows) = self
                    .sets(&sel)
                    .await?
                    .into_iter()
                    .next()
                    .unwrap_or_default();
                if !rows.is_empty() {
                    let col_list: Vec<String> =
                        cols.iter().map(|c| quote_ident(&c.name, engine)).collect();
                    for r in &rows {
                        let vals: Vec<String> = r.iter().map(json_value_to_sql_literal).collect();
                        script.push_str(&format!(
                            "INSERT INTO {} ({}) VALUES ({});\n",
                            fq,
                            col_list.join(", "),
                            vals.join(", ")
                        ));
                    }
                    script.push_str("GO\n\n");
                }
            }
        }
        Ok(script)
    }

    async fn disconnect(&self) -> AppResult<()> {
        let _ = self.rollback_transaction().await;
        let mut g = self.client.lock().await;
        if let Some(c) = g.take() {
            let _ = c.close().await;
        }
        Ok(())
    }
}
