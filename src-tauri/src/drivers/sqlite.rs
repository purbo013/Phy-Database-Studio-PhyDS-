use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use sqlx::pool::PoolConnection;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteRow};
use sqlx::{Column, Row, Sqlite, SqlitePool, TypeInfo, ValueRef};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::drivers::{format_hex_preview, DatabaseDriver, DriverSession};
use crate::error::{AppError, AppResult, ErrorCategory};
use crate::models::{
    ColumnInfo, ColumnMeta, ConstraintInfo, DataPage, DataPreviewRequest, DatabaseEngine,
    DatabaseItem, DriverCapabilities, ExportScope, ForeignKeyRelation, IndexInfo, ObjectItem,
    QueryOptions, ResolvedConnectionConfig, SchemaExportOptions, SchemaItem, SchemaObjects,
    ServerInfo, StatementResult, TableRef, TableStructure,
};
use crate::query::{
    build_order_clause, build_where_clause, is_select_like, json_value_to_sql_literal,
    qualified_table_name, quote_ident, split_sql_statements,
};
use crate::security::validate_safe_file_path;

pub struct SqliteDriver;

impl SqliteDriver {
    fn caps() -> DriverCapabilities {
        DriverCapabilities {
            engine: DatabaseEngine::Sqlite,
            supports_databases: false,
            supports_schemas: false,
            supports_views: true,
            supports_materialized_views: false,
            supports_routines: false,
            supports_triggers: true,
            supports_sequences: false,
            supports_transactions: true,
            supports_explain: true,
            supports_explain_analyze: false,
            supports_ssh_tunnel: false,
            supports_ssl: false,
            supports_users_roles: false,
            identifier_quote: "\"".to_string(),
        }
    }

    async fn build_pool(config: &ResolvedConnectionConfig) -> AppResult<(SqlitePool, String)> {
        let raw_path = config
            .profile
            .file_path
            .as_deref()
            .ok_or_else(|| AppError::validation("SQLite file path is required."))?;
        let safe_path = validate_safe_file_path(raw_path)?;

        if !config.profile.create_if_missing && !safe_path.exists() {
            return Err(AppError::new(
                ErrorCategory::FileAccessError,
                format!("SQLite database file not found: {}", safe_path.display()),
            ));
        }

        if let Some(parent) = safe_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = tokio::fs::create_dir_all(parent).await;
        }

        let opts = SqliteConnectOptions::new()
            .filename(&safe_path)
            .create_if_missing(config.profile.create_if_missing)
            .read_only(config.profile.read_only)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(
                config.profile.connect_timeout_secs.max(5) as u64,
            ));

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .acquire_timeout(Duration::from_secs(
                config.profile.connect_timeout_secs.max(5) as u64,
            ))
            .connect_with(opts)
            .await
            .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;

        Ok((pool, safe_path.to_string_lossy().to_string()))
    }
}

#[async_trait]
impl DatabaseDriver for SqliteDriver {
    fn capabilities(&self) -> DriverCapabilities {
        Self::caps()
    }

    async fn test_connection(&self, config: &ResolvedConnectionConfig) -> AppResult<ServerInfo> {
        let start = Instant::now();
        let (pool, display_path) = Self::build_pool(config).await?;
        let version: String = sqlx::query_scalar("SELECT sqlite_version()")
            .fetch_one(&pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;
        pool.close().await;

        Ok(ServerInfo {
            engine: DatabaseEngine::Sqlite,
            version: format!("SQLite {}", version),
            current_user: None,
            active_database: Some("main".to_string()),
            host_summary: display_path,
            via_ssh_tunnel: false,
            latency_ms: start.elapsed().as_millis() as u64,
            read_only: config.profile.read_only,
        })
    }

    async fn connect(
        &self,
        config: &ResolvedConnectionConfig,
    ) -> AppResult<Box<dyn DriverSession>> {
        let start = Instant::now();
        let (pool, display_path) = Self::build_pool(config).await?;
        let version: String = sqlx::query_scalar("SELECT sqlite_version()")
            .fetch_one(&pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;

        let info = ServerInfo {
            engine: DatabaseEngine::Sqlite,
            version: format!("SQLite {}", version),
            current_user: None,
            active_database: Some("main".to_string()),
            host_summary: display_path.clone(),
            via_ssh_tunnel: false,
            latency_ms: start.elapsed().as_millis() as u64,
            read_only: config.profile.read_only,
        };

        Ok(Box::new(SqliteSession {
            pool,
            file_path: display_path,
            server_info: info,
            tx_conn: Arc::new(Mutex::new(None)),
        }))
    }
}

pub struct SqliteSession {
    pool: SqlitePool,
    file_path: String,
    server_info: ServerInfo,
    tx_conn: Arc<Mutex<Option<PoolConnection<Sqlite>>>>,
}

impl SqliteSession {
    async fn run_single_statement(
        &self,
        idx: usize,
        effective_sql: &str,
        select_mode: bool,
        limit_opt: Option<u32>,
        stmt_start: Instant,
    ) -> AppResult<StatementResult> {
        let mut tx_guard = self.tx_conn.lock().await;
        if select_mode {
            let rows = if let Some(conn) = tx_guard.as_mut() {
                sqlx::query(effective_sql)
                    .fetch_all(&mut **conn)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, "SQLite"))?
            } else {
                drop(tx_guard);
                sqlx::query(effective_sql)
                    .fetch_all(&self.pool)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, "SQLite"))?
            };

            let limit = limit_opt.unwrap_or(5000) as usize;
            let cols: Vec<ColumnMeta> = rows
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
                rows.iter().take(limit).map(Self::decode_row).collect();

            Ok(StatementResult {
                statement_index: idx,
                sql: effective_sql.to_string(),
                columns: cols,
                rows: decoded,
                affected_rows: None,
                duration_ms: stmt_start.elapsed().as_millis() as u64,
                message: format!("Returned {} row(s)", total_fetched),
                is_query: true,
            })
        } else {
            let done = if let Some(conn) = tx_guard.as_mut() {
                sqlx::query(effective_sql)
                    .execute(&mut **conn)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, "SQLite"))?
            } else {
                drop(tx_guard);
                sqlx::query(effective_sql)
                    .execute(&self.pool)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, "SQLite"))?
            };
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

    fn decode_row(row: &SqliteRow) -> Vec<serde_json::Value> {
        let mut vals = Vec::with_capacity(row.columns().len());
        for (idx, col) in row.columns().iter().enumerate() {
            let raw_ok = row.try_get_raw(idx);
            if let Ok(raw) = raw_ok {
                if raw.is_null() {
                    vals.push(serde_json::Value::Null);
                    continue;
                }
            }
            let tname = col.type_info().name().to_uppercase();
            if tname.contains("INT") {
                if let Ok(v) = row.try_get::<i64, _>(idx) {
                    vals.push(serde_json::Value::Number(v.into()));
                    continue;
                }
            }
            if tname.contains("REAL") || tname.contains("FLOA") || tname.contains("DOUB") {
                if let Ok(v) = row.try_get::<f64, _>(idx) {
                    if let Some(num) = serde_json::Number::from_f64(v) {
                        vals.push(serde_json::Value::Number(num));
                        continue;
                    }
                }
            }
            if let Ok(s) = row.try_get::<String, _>(idx) {
                vals.push(serde_json::Value::String(s));
                continue;
            }
            if let Ok(v) = row.try_get::<i64, _>(idx) {
                vals.push(serde_json::Value::Number(v.into()));
                continue;
            }
            if let Ok(v) = row.try_get::<f64, _>(idx) {
                if let Some(num) = serde_json::Number::from_f64(v) {
                    vals.push(serde_json::Value::Number(num));
                    continue;
                }
            }
            if let Ok(bytes) = row.try_get::<Vec<u8>, _>(idx) {
                vals.push(serde_json::Value::String(format_hex_preview(&bytes)));
                continue;
            }
            vals.push(serde_json::Value::Null);
        }
        vals
    }
}

#[async_trait]
impl DriverSession for SqliteSession {
    fn capabilities(&self) -> DriverCapabilities {
        SqliteDriver::caps()
    }

    async fn get_server_info(&self) -> AppResult<ServerInfo> {
        Ok(self.server_info.clone())
    }

    async fn list_databases(&self) -> AppResult<Vec<DatabaseItem>> {
        let size_bytes = Path::new(&self.file_path)
            .metadata()
            .ok()
            .map(|m| m.len() as i64);
        Ok(vec![DatabaseItem {
            name: "main".to_string(),
            size_bytes,
            charset: Some("UTF-8".to_string()),
        }])
    }

    async fn list_schemas(&self, _database: Option<&str>) -> AppResult<Vec<SchemaItem>> {
        Ok(vec![SchemaItem {
            name: "main".to_string(),
            database: Some("main".to_string()),
        }])
    }

    async fn list_objects(
        &self,
        _database: Option<&str>,
        _schema: Option<&str>,
    ) -> AppResult<SchemaObjects> {
        let rows = sqlx::query(
            "SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;

        let mut objs = SchemaObjects::default();
        for r in rows {
            let kind: String = r.get("type");
            let name: String = r.get("name");
            match kind.as_str() {
                "table" => objs.tables.push(ObjectItem {
                    name,
                    kind: "table".into(),
                    schema: Some("main".into()),
                    database: Some("main".into()),
                    row_estimate: None,
                    size_bytes: None,
                    comment: None,
                }),
                "view" => objs.views.push(ObjectItem {
                    name,
                    kind: "view".into(),
                    schema: Some("main".into()),
                    database: Some("main".into()),
                    row_estimate: None,
                    size_bytes: None,
                    comment: None,
                }),
                "trigger" => objs.triggers.push(ObjectItem {
                    name,
                    kind: "trigger".into(),
                    schema: Some("main".into()),
                    database: Some("main".into()),
                    row_estimate: None,
                    size_bytes: None,
                    comment: None,
                }),
                _ => {}
            }
        }
        Ok(objs)
    }

    async fn get_table_structure(&self, table: &TableRef) -> AppResult<TableStructure> {
        let pragma_sql = format!(
            "PRAGMA table_xinfo({})",
            quote_ident(&table.table, DatabaseEngine::Sqlite)
        );
        let rows = sqlx::query(&pragma_sql)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;

        let create_sql: Option<String> = sqlx::query_scalar(
            "SELECT sql FROM sqlite_master WHERE type IN ('table', 'view') AND name = ?",
        )
        .bind(&table.table)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| AppError::from_sqlx(e, "SQLite"))?
        .flatten();

        let has_autoinc_kw = create_sql
            .as_deref()
            .map(|s| s.to_uppercase().contains("AUTOINCREMENT"))
            .unwrap_or(false);

        let mut columns = Vec::with_capacity(rows.len());
        let mut pk_pairs: Vec<(i64, String)> = Vec::new();

        for r in rows {
            let cid: i64 = r.get("cid");
            let name: String = r.get("name");
            let dtype: String = r.try_get("type").unwrap_or_default();
            let notnull: i64 = r.try_get("notnull").unwrap_or(0);
            let dflt: Option<String> = r.try_get("dflt_value").ok().flatten();
            let pk_idx: i64 = r.try_get("pk").unwrap_or(0);
            let hidden: i64 = r.try_get("hidden").unwrap_or(0);

            if hidden == 1 {
                continue; // internal hidden column
            }

            let is_pk = pk_idx > 0;
            if is_pk {
                pk_pairs.push((pk_idx, name.clone()));
            }
            let is_auto = is_pk
                && (has_autoinc_kw || dtype.eq_ignore_ascii_case("INTEGER"));

            columns.push(ColumnInfo {
                name,
                data_type: if dtype.is_empty() {
                    "ANY".to_string()
                } else {
                    dtype.clone()
                },
                column_type: if dtype.is_empty() {
                    "ANY".to_string()
                } else {
                    dtype
                },
                ordinal_position: (cid + 1) as i32,
                is_nullable: notnull == 0 && !is_pk,
                default_value: dflt,
                is_primary_key: is_pk,
                is_auto_increment: is_auto,
                is_generated: hidden == 2 || hidden == 3,
                character_max_length: None,
                numeric_precision: None,
                numeric_scale: None,
                collation: None,
                comment: None,
            });
        }

        pk_pairs.sort_by_key(|(idx, _)| *idx);
        let primary_key_columns: Vec<String> = pk_pairs.into_iter().map(|(_, n)| n).collect();

        let mut has_unique = !primary_key_columns.is_empty();
        if !has_unique {
            if let Ok(indexes) = self.get_table_indexes(table).await {
                has_unique = indexes.iter().any(|ix| ix.is_unique && !ix.columns.is_empty());
            }
        }

        Ok(TableStructure {
            table: table.clone(),
            columns,
            primary_key_columns,
            has_unique_identifier: has_unique,
            comment: None,
        })
    }

    async fn get_table_indexes(&self, table: &TableRef) -> AppResult<Vec<IndexInfo>> {
        let list_sql = format!(
            "PRAGMA index_list({})",
            quote_ident(&table.table, DatabaseEngine::Sqlite)
        );
        let idx_rows = sqlx::query(&list_sql)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;

        let mut out = Vec::with_capacity(idx_rows.len());
        for r in idx_rows {
            let name: String = r.get("name");
            let unique: i64 = r.try_get("unique").unwrap_or(0);
            let origin: String = r.try_get("origin").unwrap_or_default();

            let info_sql = format!(
                "PRAGMA index_info({})",
                quote_ident(&name, DatabaseEngine::Sqlite)
            );
            let col_rows = sqlx::query(&info_sql)
                .fetch_all(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;

            let cols: Vec<String> = col_rows
                .into_iter()
                .filter_map(|cr| cr.try_get::<Option<String>, _>("name").ok().flatten())
                .collect();

            out.push(IndexInfo {
                name,
                columns: cols,
                is_unique: unique != 0,
                is_primary: origin == "pk",
                index_type: Some("BTREE".to_string()),
            });
        }
        Ok(out)
    }

    async fn get_table_constraints(&self, table: &TableRef) -> AppResult<Vec<ConstraintInfo>> {
        let structure = self.get_table_structure(table).await?;
        let indexes = self.get_table_indexes(table).await?;
        let fks = self.get_table_relations(table).await?;

        let mut out = Vec::new();
        if !structure.primary_key_columns.is_empty() {
            out.push(ConstraintInfo {
                name: "PRIMARY".to_string(),
                constraint_type: "PRIMARY KEY".to_string(),
                columns: structure.primary_key_columns,
                definition: None,
            });
        }
        for ix in indexes.into_iter().filter(|i| i.is_unique && !i.is_primary) {
            out.push(ConstraintInfo {
                name: ix.name,
                constraint_type: "UNIQUE".to_string(),
                columns: ix.columns,
                definition: None,
            });
        }
        for fk in fks {
            out.push(ConstraintInfo {
                name: fk.constraint_name,
                constraint_type: "FOREIGN KEY".to_string(),
                columns: fk.source_columns,
                definition: Some(format!(
                    "REFERENCES {} ({})",
                    fk.target_table,
                    fk.target_columns.join(", ")
                )),
            });
        }
        Ok(out)
    }

    async fn get_table_relations(&self, table: &TableRef) -> AppResult<Vec<ForeignKeyRelation>> {
        let fk_sql = format!(
            "PRAGMA foreign_key_list({})",
            quote_ident(&table.table, DatabaseEngine::Sqlite)
        );
        let rows = sqlx::query(&fk_sql)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;

        let mut grouped: std::collections::BTreeMap<i64, ForeignKeyRelation> =
            std::collections::BTreeMap::new();
        for r in rows {
            let id: i64 = r.get("id");
            let target_table: String = r.get("table");
            let from_col: String = r.get("from");
            let to_col: String = r.try_get("to").unwrap_or_default();
            let on_update: Option<String> = r.try_get("on_update").ok();
            let on_delete: Option<String> = r.try_get("on_delete").ok();

            let entry = grouped.entry(id).or_insert_with(|| ForeignKeyRelation {
                constraint_name: format!("fk_{}_{}", table.table, id),
                source_schema: Some("main".to_string()),
                source_table: table.table.clone(),
                source_columns: Vec::new(),
                target_schema: Some("main".to_string()),
                target_table,
                target_columns: Vec::new(),
                on_update,
                on_delete,
            });
            entry.source_columns.push(from_col);
            entry.target_columns.push(to_col);
        }

        Ok(grouped.into_values().collect())
    }

    async fn preview_table_data(&self, req: &DataPreviewRequest) -> AppResult<DataPage> {
        let start = Instant::now();
        let structure = self.get_table_structure(&req.table).await?;
        let col_names: Vec<String> = structure.columns.iter().map(|c| c.name.clone()).collect();

        let fq_table = qualified_table_name(&req.table, DatabaseEngine::Sqlite);
        let where_clause = build_where_clause(
            req.filter.as_ref(),
            req.quick_search.as_deref(),
            &col_names,
            DatabaseEngine::Sqlite,
        )?;
        let order_clause = build_order_clause(req.sort.as_ref(), DatabaseEngine::Sqlite);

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
                .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;
            let rows = sqlx::query(&data_sql)
                .fetch_all(&mut **conn)
                .await
                .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;
            (total as u64, rows)
        } else {
            drop(tx_guard);
            let total: i64 = sqlx::query_scalar(&count_sql)
                .fetch_one(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;
            let rows = sqlx::query(&data_sql)
                .fetch_all(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;
            (total as u64, rows)
        };

        let columns: Vec<ColumnMeta> = if let Some(first) = rows_raw.first() {
            first
                .columns()
                .iter()
                .map(|c| ColumnMeta {
                    name: c.name().to_string(),
                    data_type: c.type_info().name().to_string(),
                })
                .collect()
        } else {
            structure
                .columns
                .iter()
                .map(|c| ColumnMeta {
                    name: c.name.clone(),
                    data_type: c.data_type.clone(),
                })
                .collect()
        };

        let decoded_rows = rows_raw.iter().map(Self::decode_row).collect();
        let mut pks = structure.primary_key_columns.clone();
        if pks.is_empty() && structure.has_unique_identifier {
            if let Ok(indexes) = self.get_table_indexes(&req.table).await {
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
            let effective_sql = if opts.explain {
                format!("EXPLAIN QUERY PLAN {}", stmt.sql)
            } else {
                stmt.sql.clone()
            };

            let stmt_start = Instant::now();
            let select_mode = opts.explain || is_select_like(&effective_sql);

            let res = tokio::select! {
                _ = cancel.cancelled() => {
                    return Err(AppError::new(ErrorCategory::QueryCancelled, "Query cancelled by user.").with_engine("SQLite"));
                }
                timed = tokio::time::timeout(timeout_dur, self.run_single_statement(idx, &effective_sql, select_mode, opts.limit, stmt_start)) => {
                    match timed {
                        Ok(inner) => inner?,
                        Err(_) => return Err(AppError::new(ErrorCategory::QueryTimeout, "Query execution timed out.").with_engine("SQLite")),
                    }
                }
            };

            results.push(res);
        }

        Ok(results)
    }

    async fn cancel_running_query(&self) -> AppResult<()> {
        Ok(())
    }

    async fn begin_transaction(&self) -> AppResult<()> {
        let mut guard = self.tx_conn.lock().await;
        if guard.is_some() {
            return Err(AppError::validation("A transaction is already active on this session."));
        }
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;
        sqlx::query("BEGIN")
            .execute(&mut *conn)
            .await
            .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;
        *guard = Some(conn);
        Ok(())
    }

    async fn commit_transaction(&self) -> AppResult<()> {
        let mut guard = self.tx_conn.lock().await;
        if let Some(mut conn) = guard.take() {
            sqlx::query("COMMIT")
                .execute(&mut *conn)
                .await
                .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;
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
        let mut script = String::from("-- PhyDS SQLite Export\nPRAGMA foreign_keys = OFF;\nBEGIN TRANSACTION;\n\n");

        let target_tables: Vec<String> = if !scope.tables.is_empty() {
            scope.tables.clone()
        } else {
            let objs = self.list_objects(None, None).await?;
            objs.tables.into_iter().map(|t| t.name).collect()
        };

        for tbl in &target_tables {
            if opts.include_drop_table {
                script.push_str(&format!(
                    "DROP TABLE IF EXISTS {};\n",
                    quote_ident(tbl, DatabaseEngine::Sqlite)
                ));
            }
            if opts.include_structure {
                let ddl: Option<String> = sqlx::query_scalar(
                    "SELECT sql FROM sqlite_master WHERE type IN ('table', 'view') AND name = ?",
                )
                .bind(tbl)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| AppError::from_sqlx(e, "SQLite"))?
                .flatten();
                if let Some(d) = ddl {
                    script.push_str(&d);
                    if !d.trim_end().ends_with(';') {
                        script.push(';');
                    }
                    script.push_str("\n\n");
                }
            }
            if opts.include_data {
                let max_rows = opts.max_rows_per_table.unwrap_or(10_000);
                let sel = format!(
                    "SELECT * FROM {} LIMIT {}",
                    quote_ident(tbl, DatabaseEngine::Sqlite),
                    max_rows
                );
                let rows = sqlx::query(&sel)
                    .fetch_all(&self.pool)
                    .await
                    .map_err(|e| AppError::from_sqlx(e, "SQLite"))?;
                if let Some(first) = rows.first() {
                    let cols: Vec<String> = first
                        .columns()
                        .iter()
                        .map(|c| quote_ident(c.name(), DatabaseEngine::Sqlite))
                        .collect();
                    for r in &rows {
                        let vals: Vec<String> = Self::decode_row(r)
                            .iter()
                            .map(json_value_to_sql_literal)
                            .collect();
                        script.push_str(&format!(
                            "INSERT INTO {} ({}) VALUES ({});\n",
                            quote_ident(tbl, DatabaseEngine::Sqlite),
                            cols.join(", "),
                            vals.join(", ")
                        ));
                    }
                    script.push('\n');
                }
            }
        }

        script.push_str("COMMIT;\nPRAGMA foreign_keys = ON;\n");
        Ok(script)
    }

    async fn disconnect(&self) -> AppResult<()> {
        let _ = self.rollback_transaction().await;
        self.pool.close().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ConnectionProfile, FilterGroup, FilterRule, SshConfig, SslMode};
    use std::collections::HashMap;
    use tempfile::tempdir;

    #[tokio::test]
    async fn test_sqlite_driver_end_to_end_workflow() {
        let dir = tempdir().unwrap();
        let db_file = dir.path().join("sample.sqlite");
        let profile = ConnectionProfile {
            id: "test-sqlite".into(),
            name: "Sample SQLite".into(),
            group_id: None,
            color: "#10b981".into(),
            is_favorite: false,
            engine: DatabaseEngine::Sqlite,
            host: String::new(),
            port: 0,
            username: String::new(),
            default_database: None,
            file_path: Some(db_file.to_string_lossy().to_string()),
            create_if_missing: true,
            ssl_mode: SslMode::Disable,
            ssl_ca_cert_path: None,
            charset: None,
            connect_timeout_secs: 5,
            query_timeout_secs: 15,
            read_only: false,
            confirm_destructive: true,
            requires_vpn: false,
            notes: None,
            ssh: SshConfig::default(),
            http_tunnel: crate::models::HttpTunnelConfig::default(),
            vpn: crate::models::VpnConfig::default(),
            options: HashMap::new(),
            has_db_password: false,
            has_ssh_password: false,
            has_ssh_passphrase: false,
            has_jump_secret: false,
            has_http_tunnel_secret: false,
            has_vpn_secret: false,
            has_vpn_config_text: false,
            last_connected_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        };

        let cfg = ResolvedConnectionConfig {
            profile,
            effective_host: String::new(),
            effective_port: 0,
            db_password: None,
            http_tunnel_secret: None,
        };

        let driver = SqliteDriver;
        let info = driver.test_connection(&cfg).await.unwrap();
        assert!(info.version.contains("SQLite"));

        let session = driver.connect(&cfg).await.unwrap();
        let opts = QueryOptions {
            database: None,
            limit: Some(100),
            timeout_secs: Some(10),
            confirmed_destructive: true,
            explain: false,
            explain_analyze: false,
        };

        session
            .execute_query(
                "CREATE TABLE customers (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, email TEXT UNIQUE);
                 INSERT INTO customers (name, email) VALUES ('Alice', 'alice@example.com'), ('Bob', 'bob@example.com');",
                &opts,
                CancellationToken::new(),
            )
            .await
            .unwrap();

        let objs = session.list_objects(None, None).await.unwrap();
        assert_eq!(objs.tables.len(), 1);
        assert_eq!(objs.tables[0].name, "customers");

        let tref = TableRef {
            database: Some("main".into()),
            schema: Some("main".into()),
            table: "customers".into(),
        };
        let structure = session.get_table_structure(&tref).await.unwrap();
        assert_eq!(structure.primary_key_columns, vec!["id".to_string()]);
        assert!(structure.has_unique_identifier);

        let page = session
            .preview_table_data(&DataPreviewRequest {
                table: tref.clone(),
                page: 1,
                page_size: 10,
                sort: None,
                filter: Some(FilterGroup {
                    logic: "AND".into(),
                    rules: vec![FilterRule {
                        id: "r1".into(),
                        enabled: true,
                        column: "name".into(),
                        operator: "=".into(),
                        value: Some("Alice".into()),
                        second_value: None,
                    }],
                }),
                quick_search: None,
            })
            .await
            .unwrap();
        assert_eq!(page.total_rows, Some(1));
        assert_eq!(page.rows.len(), 1);

        // Transaction rollback verification
        session.begin_transaction().await.unwrap();
        session
            .execute_query(
                "INSERT INTO customers (name, email) VALUES ('Temp', 'temp@example.com');",
                &opts,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        session.rollback_transaction().await.unwrap();

        let res = session
            .execute_query(
                "SELECT COUNT(*) AS cnt FROM customers;",
                &opts,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(res[0].rows[0][0], serde_json::json!(2));

        let ddl = session
            .export_schema(
                &ExportScope {
                    database: None,
                    schema: None,
                    tables: vec!["customers".into()],
                },
                &SchemaExportOptions {
                    include_structure: true,
                    include_data: true,
                    include_drop_table: false,
                    max_rows_per_table: Some(50),
                },
            )
            .await
            .unwrap();
        assert!(ddl.contains("CREATE TABLE customers"));
        assert!(ddl.contains("INSERT INTO \"customers\""));

        session.disconnect().await.unwrap();
    }
}
