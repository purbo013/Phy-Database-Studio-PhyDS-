use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tauri::State;
use uuid::Uuid;

use crate::admin::{
    build_erd_diagram, collect_server_monitor, inspect_object_ddl as inspect_ddl_impl,
    kill_server_process as kill_proc_impl, list_database_users, list_user_grants,
};
use crate::backup::{detect_native_tools, run_backup, run_restore};
use crate::compare::{
    execute_synchronization_script, run_data_compare as run_data_cmp_impl,
    run_schema_compare as run_schema_cmp_impl,
};
use crate::connection::SessionManager;
use crate::ddl::{
    generate_alter_table_ddl as gen_alter_ddl, generate_create_table_ddl as gen_create_ddl,
    generate_create_user_sql as gen_create_user, generate_drop_user_sql as gen_drop_user,
    generate_privilege_sql as gen_priv_sql,
};
use crate::error::{AppError, AppResult, ErrorCategory};
use crate::import_export::{
    execute_data_import as exec_import_impl, execute_rich_export as exec_export_impl,
    preview_import_source,
};
use crate::models::{
    ActiveSessionInfo, AlterTableSpec, AppSettings, BackupRequest, BackupResult, ColumnMeta,
    CompareProfile, ConnectionGroup, ConnectionInput, ConnectionProfile, ConstraintInfo,
    CreateTableSpec, CrudBatchRequest, DataCompareRequest, DataCompareResult, DataPage,
    DataPreviewRequest, DatabaseEngine, DatabaseItem, DbUserInfo, ErdDiagramData, ExportScope,
    FilterGroup, ForeignKeyRelation, ImportColumnMapping, ImportExecuteRequest,
    ImportExecutionReport, ImportMappingTemplate, ImportPreviewRequest, ImportPreviewResponse,
    ImportProgressSnapshot, IndexInfo, LogEntry, NativeToolStatus, PrivilegeChangeSpec,
    QueryExecutionResponse,
    QueryHistoryEntry, QueryOptions, RestoreRequest, RestoreResult, RichExportRequest,
    RichExportResult, RiskAnalysis, RiskLevel, SavedQuery, SchemaCompareRequest,
    SchemaCompareResult, SchemaExportOptions, SchemaItem, SchemaObjects, ServerInfo,
    ServerMonitorSnapshot, SqlSnippet, SyncExecutionRequest, SyncExecutionResult, TableRef,
    TableStructure, UserAccountSpec, DataTransferRequest, DataTransferResult, TransferPreviewRequest,
    TransferPreviewResult, TransferProgressSnapshot, WorkspaceSession,
};
use crate::query::{
    analyze_sql_risk, build_where_clause, generate_crud_statements, json_value_to_sql_literal,
    quote_ident, statement_at_offset, QueryCancelRegistry,
};
use crate::security::{validate_safe_file_path, CredentialVault};
use crate::transfer::{execute_transfer, preview_transfer};
use crate::ssh::SshTestResult;
use crate::storage::LocalStore;

pub struct AppState {
    pub store: Arc<LocalStore>,
    pub vault: CredentialVault,
    pub sessions: Arc<SessionManager>,
    pub cancel_registry: QueryCancelRegistry,
    pub import_progress: std::sync::Mutex<std::collections::HashMap<String, ImportProgressSnapshot>>,
    pub transfer_progress: std::sync::Mutex<std::collections::HashMap<String, TransferProgressSnapshot>>,
}

#[derive(Debug, Clone)]
struct IncomingFkEdge {
    child_schema: Option<String>,
    child_table: String,
    child_col: String,
    parent_schema: Option<String>,
    parent_table: String,
    parent_col: String,
}

async fn load_database_fk_edges(
    session: &crate::connection::ManagedSession,
    database: Option<&str>,
) -> Vec<IncomingFkEdge> {
    let engine = session.profile.engine;
    let opts = QueryOptions {
        database: database.map(|s| s.to_string()),
        limit: None,
        timeout_secs: Some(30),
        confirmed_destructive: false,
        explain: false,
        explain_analyze: false,
    };

    let sql = match engine {
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
            r#"
            SELECT
                cn.nspname AS child_schema,
                c.relname AS child_table,
                ca.attname AS child_col,
                pn.nspname AS parent_schema,
                p.relname AS parent_table,
                pa.attname AS parent_col
            FROM pg_constraint con
            JOIN pg_class c ON c.oid = con.conrelid
            JOIN pg_namespace cn ON cn.oid = c.relnamespace
            JOIN pg_class p ON p.oid = con.confrelid
            JOIN pg_namespace pn ON pn.oid = p.relnamespace
            JOIN unnest(con.conkey) WITH ORDINALITY AS ck(attnum, ord) ON true
            JOIN unnest(con.confkey) WITH ORDINALITY AS pk(attnum, ord) ON pk.ord = ck.ord
            JOIN pg_attribute ca ON ca.attrelid = c.oid AND ca.attnum = ck.attnum
            JOIN pg_attribute pa ON pa.attrelid = p.oid AND pa.attnum = pk.attnum
            WHERE con.contype = 'f'
            "#
            .to_string()
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let db_filter = database
                .map(|d| format!("'{}'", d.replace('\'', "''")))
                .unwrap_or_else(|| "DATABASE()".to_string());
            format!(
                r#"
                SELECT
                    TABLE_SCHEMA AS child_schema,
                    TABLE_NAME AS child_table,
                    COLUMN_NAME AS child_col,
                    REFERENCED_TABLE_SCHEMA AS parent_schema,
                    REFERENCED_TABLE_NAME AS parent_table,
                    REFERENCED_COLUMN_NAME AS parent_col
                FROM information_schema.KEY_COLUMN_USAGE
                WHERE REFERENCED_TABLE_NAME IS NOT NULL
                  AND TABLE_SCHEMA = {}
                "#,
                db_filter
            )
        }
        DatabaseEngine::Mssql => {
            r#"
            SELECT
                cs.name AS child_schema,
                ct.name AS child_table,
                cc.name AS child_col,
                ps.name AS parent_schema,
                pt.name AS parent_table,
                pc.name AS parent_col
            FROM sys.foreign_key_columns fkc
            JOIN sys.tables ct ON ct.object_id = fkc.parent_object_id
            JOIN sys.schemas cs ON cs.schema_id = ct.schema_id
            JOIN sys.columns cc ON cc.object_id = ct.object_id AND cc.column_id = fkc.parent_column_id
            JOIN sys.tables pt ON pt.object_id = fkc.referenced_object_id
            JOIN sys.schemas ps ON ps.schema_id = pt.schema_id
            JOIN sys.columns pc ON pc.object_id = pt.object_id AND pc.column_id = fkc.referenced_column_id
            "#
            .to_string()
        }
        DatabaseEngine::Sqlite => return Vec::new(),
    };

    let Ok(res) = session
        .driver_session
        .execute_query(&sql, &opts, tokio_util::sync::CancellationToken::new())
        .await
    else {
        return Vec::new();
    };
    let Some(first) = res.first() else {
        return Vec::new();
    };

    let mut edges = Vec::new();
    for row in &first.rows {
        let s = |idx: usize| -> Option<String> {
            row.get(idx).and_then(|v| v.as_str()).map(|x| x.to_string())
        };
        if let (Some(ct), Some(cc), Some(pt), Some(pc)) = (s(1), s(2), s(4), s(5)) {
            edges.push(IncomingFkEdge {
                child_schema: s(0),
                child_table: ct,
                child_col: cc,
                parent_schema: s(3),
                parent_table: pt,
                parent_col: pc,
            });
        }
    }
    edges
}

fn qualify_cascade_table(
    engine: DatabaseEngine,
    schema: Option<&str>,
    table: &str,
) -> String {
    match schema.filter(|s| !s.trim().is_empty()) {
        Some(sch) => format!("{}.{}", quote_ident(sch, engine), quote_ident(table, engine)),
        None => quote_ident(table, engine),
    }
}

fn collect_cascade_deletes(
    engine: DatabaseEngine,
    parent_schema: Option<&str>,
    parent_table: &str,
    parent_where: &str,
    edges: &[IncomingFkEdge],
    active_stack: &mut std::collections::HashSet<String>,
    depth: usize,
    out: &mut Vec<String>,
) {
    if depth >= 6 || out.len() >= 200 {
        return;
    }
    let parent_fq = qualify_cascade_table(engine, parent_schema, parent_table);
    let parent_node_key = format!(
        "{}::{}",
        parent_schema.unwrap_or("").to_lowercase(),
        parent_table.to_lowercase()
    );
    if !active_stack.insert(parent_node_key.clone()) {
        return;
    }

    for edge in edges {
        if out.len() >= 200 {
            break;
        }
        let same_table = edge.parent_table.eq_ignore_ascii_case(parent_table);
        let same_schema = match (edge.parent_schema.as_deref(), parent_schema) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => true,
        };
        if !same_table || !same_schema {
            continue;
        }

        let child_fq = qualify_cascade_table(engine, edge.child_schema.as_deref(), &edge.child_table);
        let is_self_ref = edge.child_table.eq_ignore_ascii_case(parent_table)
            && edge
                .child_schema
                .as_deref()
                .map(|cs| parent_schema.map(|ps| cs.eq_ignore_ascii_case(ps)).unwrap_or(true))
                .unwrap_or(true);
        if is_self_ref {
            // Break self-referencing FK by nulling the reference on rows pointing to deleted rows
            let stmt = format!(
                "UPDATE {} SET {} = NULL WHERE {} IN (SELECT {} FROM {} WHERE {});",
                child_fq,
                quote_ident(&edge.child_col, engine),
                quote_ident(&edge.child_col, engine),
                quote_ident(&edge.parent_col, engine),
                parent_fq,
                parent_where
            );
            if !out.contains(&stmt) {
                out.push(stmt);
            }
            continue;
        }

        let child_node_key = format!(
            "{}::{}",
            edge.child_schema.as_deref().unwrap_or("").to_lowercase(),
            edge.child_table.to_lowercase()
        );
        if active_stack.contains(&child_node_key) {
            continue;
        }

        let child_where = format!(
            "{} IN (SELECT {} FROM {} WHERE {})",
            quote_ident(&edge.child_col, engine),
            quote_ident(&edge.parent_col, engine),
            parent_fq,
            parent_where
        );

        // Recurse into grandchildren FIRST (bottom-up delete order)
        collect_cascade_deletes(
            engine,
            edge.child_schema.as_deref(),
            &edge.child_table,
            &child_where,
            edges,
            active_stack,
            depth + 1,
            out,
        );

        let stmt = format!("DELETE FROM {} WHERE {};", child_fq, child_where);
        if !out.contains(&stmt) {
            out.push(stmt);
        }
    }

    active_stack.remove(&parent_node_key);
}

async fn build_cascade_delete_statements(
    session: &crate::connection::ManagedSession,
    request: &CrudBatchRequest,
) -> Vec<String> {
    if !request.cascade_delete {
        return Vec::new();
    }
    let engine = session.profile.engine;
    let mut row_predicates = Vec::new();
    for m in &request.mutations {
        if let crate::models::RowMutation::Delete { keys } = m {
            if keys.is_empty() {
                continue;
            }
            let parts: Vec<String> = keys
                .iter()
                .map(|(k, v)| {
                    if v.is_null() {
                        format!("{} IS NULL", quote_ident(k, engine))
                    } else {
                        format!(
                            "{} = {}",
                            quote_ident(k, engine),
                            json_value_to_sql_literal(v)
                        )
                    }
                })
                .collect();
            row_predicates.push(format!("({})", parts.join(" AND ")));
        }
    }
    if row_predicates.is_empty() {
        return Vec::new();
    }
    let combined_where = row_predicates.join(" OR ");
    let edges = load_database_fk_edges(session, request.table.database.as_deref()).await;
    if edges.is_empty() {
        return Vec::new();
    }

    let parent_schema = request.table.schema.as_deref().or_else(|| {
        if matches!(engine, DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb) {
            Some("public")
        } else {
            None
        }
    });
    let mut visited = std::collections::HashSet::new();
    let mut out = Vec::new();
    collect_cascade_deletes(
        engine,
        parent_schema,
        &request.table.table,
        &combined_where,
        &edges,
        &mut visited,
        0,
        &mut out,
    );
    out
}

impl AppState {
    /// Registers a cancellable job and runs a cross-engine data transfer.
    pub async fn run_data_transfer(
        &self,
        request: DataTransferRequest,
    ) -> AppResult<DataTransferResult> {
        let src = self.sessions.get_session(&request.source_session_id).await?;
        let tgt = self.sessions.get_session(&request.target_session_id).await?;
        let job_id = request
            .job_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let token = self.cancel_registry.register(&job_id, &request.target_session_id);
        let result = execute_transfer(
            &src,
            &tgt,
            &request,
            &job_id,
            token,
            Some(&self.store),
            Some(&self.transfer_progress),
        )
        .await;
        self.cancel_registry.remove(&job_id);
        match &result {
            Ok(r) => self.store.append_log(
                if r.tables_failed == 0 { "INFO" } else { "WARN" },
                "transfer",
                Some(&tgt.profile.name),
                &format!(
                    "Transfer finished: {} table(s) ok, {} failed, {} row(s), cancelled={}",
                    r.tables_succeeded, r.tables_failed, r.total_rows_transferred, r.cancelled
                ),
            ),
            Err(e) => self.store.append_log("ERROR", "transfer", Some(&tgt.profile.name), &e.message),
        }
        result
    }

    pub async fn exec_sql_internal(
        &self,
        session_id: String,
        query_id: Option<String>,
        sql: String,
        options: QueryOptions,
    ) -> AppResult<QueryExecutionResponse> {
        let session = self.sessions.get_session(&session_id).await?;
        let risk = analyze_sql_risk(&sql, session.profile.read_only);

        if risk.level == RiskLevel::BlockedReadOnly {
            return Err(AppError::new(
                ErrorCategory::ReadOnlyViolation,
                risk.reasons
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "Connection is Read-Only.".into()),
            )
            .with_engine(session.profile.engine.display_name()));
        }

        if risk.requires_confirmation
            && session.profile.confirm_destructive
            && !options.confirmed_destructive
        {
            return Err(AppError::new(
                ErrorCategory::ValidationError,
                format!(
                    "Destructive SQL requires confirmation: {}",
                    risk.reasons.join(" ")
                ),
            ));
        }

        let qid = query_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        let cancel_token = self.cancel_registry.register(&qid, &session_id);
        let mut effective_opts = options.clone();
        if effective_opts.timeout_secs.is_none() {
            effective_opts.timeout_secs = Some(session.profile.query_timeout_secs);
        }

        let total_start = Instant::now();
        let exec_res = session
            .driver_session
            .execute_query(&sql, &effective_opts, cancel_token)
            .await;
        self.cancel_registry.remove(&qid);
        let total_duration_ms = total_start.elapsed().as_millis() as u64;

        match exec_res {
            Ok(results) => {
                let total_rows: u64 = results
                    .iter()
                    .map(|r| r.affected_rows.unwrap_or(r.rows.len() as u64))
                    .sum();

                let _ = self
                    .store
                    .record_query_history(&QueryHistoryEntry {
                        id: Uuid::new_v4().to_string(),
                        profile_id: Some(session.profile.id.clone()),
                        profile_name: Some(session.profile.name.clone()),
                        engine: session.profile.engine.as_str().to_string(),
                        database_name: effective_opts
                            .database
                            .clone()
                            .or_else(|| session.profile.default_database.clone()),
                        sql_text: sql,
                        duration_ms: total_duration_ms,
                        row_count: Some(total_rows),
                        status: "success".to_string(),
                        error_message: None,
                        is_favorite: false,
                        executed_at: Utc::now().to_rfc3339(),
                    })
                    .await;

                let in_transaction = session.driver_session.in_transaction().await;
                Ok(QueryExecutionResponse {
                    query_id: qid,
                    results,
                    total_duration_ms,
                    in_transaction,
                })
            }
            Err(err) => {
                let _ = self
                    .store
                    .record_query_history(&QueryHistoryEntry {
                        id: Uuid::new_v4().to_string(),
                        profile_id: Some(session.profile.id.clone()),
                        profile_name: Some(session.profile.name.clone()),
                        engine: session.profile.engine.as_str().to_string(),
                        database_name: effective_opts.database,
                        sql_text: sql,
                        duration_ms: total_duration_ms,
                        row_count: None,
                        status: "error".to_string(),
                        error_message: Some(err.message.clone()),
                        is_favorite: false,
                        executed_at: Utc::now().to_rfc3339(),
                    })
                    .await;

                self.store.append_log(
                    "ERROR",
                    "query",
                    Some(&session.profile.name),
                    &format!("SQL error: {}", err.message),
                );
                Err(err)
            }
        }
    }

    pub async fn apply_crud_internal(
        &self,
        session_id: String,
        request: CrudBatchRequest,
    ) -> AppResult<QueryExecutionResponse> {
        let session = self.sessions.get_session(&session_id).await?;
        if session.profile.read_only {
            return Err(AppError::new(
                ErrorCategory::ReadOnlyViolation,
                "Cannot modify table rows while connection is in Read-Only mode.",
            ));
        }
        let structure = session
            .driver_session
            .get_table_structure(&request.table)
            .await?;
        let mut stmts = build_cascade_delete_statements(&session, &request).await;
        if !stmts.is_empty() {
            self.store.append_log(
                "WARN",
                "crud",
                Some(&session.profile.name),
                &format!(
                    "Cascade delete on '{}': deleting referencing child rows across {} statement(s)",
                    request.table.table,
                    stmts.len()
                ),
            );
        }
        stmts.extend(generate_crud_statements(&request, &structure, session.profile.engine)?);
        if stmts.is_empty() {
            return Ok(QueryExecutionResponse {
                query_id: Uuid::new_v4().to_string(),
                results: Vec::new(),
                total_duration_ms: 0,
                in_transaction: session.driver_session.in_transaction().await,
            });
        }

        let script = stmts.join("\n");
        self.exec_sql_internal(
            session_id,
            None,
            script,
            QueryOptions {
                database: request.table.database,
                limit: None,
                timeout_secs: Some(session.profile.query_timeout_secs),
                confirmed_destructive: true,
                explain: false,
                explain_analyze: false,
            },
        )
        .await
    }

    pub async fn export_rows_internal(
        &self,
        session_id: Option<String>,
        file_path: String,
        format: String,
        table_name: Option<String>,
        columns: Vec<ColumnMeta>,
        rows: Vec<Vec<serde_json::Value>>,
    ) -> AppResult<usize> {
        let safe_path = validate_safe_file_path(&file_path)?;
        let engine = if let Some(sid) = session_id {
            self.sessions
                .get_session(&sid)
                .await
                .map(|s| s.profile.engine)
                .unwrap_or(crate::models::DatabaseEngine::Mysql)
        } else {
            crate::models::DatabaseEngine::Mysql
        };

        let fmt = format.trim().to_lowercase();
        let content = match fmt.as_str() {
            "csv" | "tsv" => {
                let sep = if fmt == "tsv" { '\t' } else { ',' };
                let mut out = String::new();
                let header: Vec<String> = columns
                    .iter()
                    .map(|c| escape_delimited(&c.name, sep))
                    .collect();
                out.push_str(&header.join(&sep.to_string()));
                out.push('\n');

                for r in &rows {
                    let cells: Vec<String> = r
                        .iter()
                        .map(|v| match v {
                            serde_json::Value::Null => String::new(),
                            serde_json::Value::String(s) => escape_delimited(s, sep),
                            other => escape_delimited(&other.to_string(), sep),
                        })
                        .collect();
                    out.push_str(&cells.join(&sep.to_string()));
                    out.push('\n');
                }
                out
            }
            "json" => {
                let mut list = Vec::with_capacity(rows.len());
                for r in &rows {
                    let mut obj = serde_json::Map::new();
                    for (i, col) in columns.iter().enumerate() {
                        obj.insert(
                            col.name.clone(),
                            r.get(i).cloned().unwrap_or(serde_json::Value::Null),
                        );
                    }
                    list.push(serde_json::Value::Object(obj));
                }
                serde_json::to_string_pretty(&list)
                    .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?
            }
            "sql" => {
                let tbl = table_name
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("exported_rows");
                let col_idents: Vec<String> = columns
                    .iter()
                    .map(|c| quote_ident(&c.name, engine))
                    .collect();
                let mut out = String::new();
                for r in &rows {
                    let vals: Vec<String> = r.iter().map(json_value_to_sql_literal).collect();
                    out.push_str(&format!(
                        "INSERT INTO {} ({}) VALUES ({});\n",
                        quote_ident(tbl, engine),
                        col_idents.join(", "),
                        vals.join(", ")
                    ));
                }
                out
            }
            _ => {
                return Err(AppError::validation(format!(
                    "Unsupported export format '{}'",
                    format
                )))
            }
        };

        tokio::fs::write(&safe_path, content.as_bytes())
            .await
            .map_err(|e| {
                AppError::new(
                    ErrorCategory::FileAccessError,
                    format!("Failed to write export file: {}", safe_path.display()),
                )
                .with_detail(e.to_string())
            })?;

        self.store.append_log(
            "INFO",
            "export",
            None,
            &format!(
                "Exported {} row(s) as {} to {}",
                rows.len(),
                fmt.to_uppercase(),
                safe_path.display()
            ),
        );

        Ok(rows.len())
    }
}

fn escape_delimited(val: &str, sep: char) -> String {
    if val.contains(sep) || val.contains('"') || val.contains('\n') || val.contains('\r') {
        format!("\"{}\"", val.replace('"', "\"\""))
    } else {
        val.to_string()
    }
}

fn arg_req<T: DeserializeOwned>(args: &Value, key: &str) -> AppResult<T> {
    let val = args
        .get(key)
        .cloned()
        .ok_or_else(|| AppError::validation(format!("Missing required argument '{}'", key)))?;
    serde_json::from_value(val)
        .map_err(|e| AppError::validation(format!("Invalid argument '{}': {}", key, e)))
}

fn arg_opt<T: DeserializeOwned>(args: &Value, key: &str) -> AppResult<Option<T>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| AppError::validation(format!("Invalid argument '{}': {}", key, e))),
    }
}

fn to_json<T: serde::Serialize>(val: T) -> AppResult<Value> {
    serde_json::to_value(val).map_err(|e| AppError::new(ErrorCategory::InternalError, e.to_string()))
}

/// Unified command dispatcher shared by the loopback dev bridge (`http_bridge.rs`).
pub async fn dispatch_rpc_command(
    state: &Arc<AppState>,
    cmd: &str,
    args: Value,
) -> AppResult<Value> {
    match cmd {
        "list_connection_groups" => to_json(state.store.list_groups().await?),
        "save_connection_group" => {
            let id: Option<String> = arg_opt(&args, "id")?;
            let name: String = arg_req(&args, "name")?;
            let color: Option<String> = arg_opt(&args, "color")?;
            to_json(state.store.save_group(id, name, color).await?)
        }
        "delete_connection_group" => {
            let group_id: String = arg_req(&args, "groupId")?;
            state.store.delete_group(&group_id).await?;
            Ok(Value::Null)
        }
        "list_connection_profiles" => to_json(state.store.list_profiles().await?),
        "save_connection_profile" => {
            let input: ConnectionInput = arg_req(&args, "input")?;
            to_json(state.store.save_profile(input, &state.vault).await?)
        }
        "export_connections_encrypted" => {
            let master_password: String = arg_req(&args, "masterPassword")?;
            to_json(export_connections_encrypted_internal(&state, &master_password).await?)
        }
        "import_connections_encrypted" => {
            let payload_json: String = arg_req(&args, "payloadJson")?;
            let master_password: String = arg_req(&args, "masterPassword")?;
            to_json(
                import_connections_encrypted_internal(&state, &payload_json, &master_password)
                    .await?,
            )
        }
        "generate_http_tunnel_script" => {
            let existing: Option<String> = arg_opt(&args, "existingSecretHex")?;
            to_json(crate::http_tunnel::generate_php_tunnel_script(
                existing.as_deref(),
            )?)
        }
        "duplicate_connection_profile" => {
            let profile_id: String = arg_req(&args, "profileId")?;
            to_json(state.store.duplicate_profile(&profile_id, &state.vault).await?)
        }
        "delete_connection_profile" => {
            let profile_id: String = arg_req(&args, "profileId")?;
            let delete_credentials: bool = arg_opt(&args, "deleteCredentials")?.unwrap_or(true);
            state
                .store
                .delete_profile(&profile_id, delete_credentials, &state.vault)
                .await?;
            Ok(Value::Null)
        }
        "test_ssh_config" => {
            let input: ConnectionInput = arg_req(&args, "input")?;
            let res = state.sessions.test_draft_ssh(&input, &state.vault).await;
            match &res {
                Ok(ok) => state.store.append_log(
                    "INFO",
                    "ssh",
                    Some(&input.name),
                    &format!("SSH test succeeded ({} in {} ms)", ok.endpoint, ok.latency_ms),
                ),
                Err(err) => state.store.append_log(
                    "ERROR",
                    "ssh",
                    Some(&input.name),
                    &format!("SSH test failed: {}", err.message),
                ),
            }
            to_json(res?)
        }
        "detect_vpn_tools" => to_json(crate::vpn::detect_vpn_tools()),
        "test_vpn_config" => {
            let input: ConnectionInput = arg_req(&args, "input")?;
            let res = state.sessions.test_draft_vpn(&input, &state.vault).await;
            match &res {
                Ok(ok) => state.store.append_log(
                    "INFO",
                    "vpn",
                    Some(&input.name),
                    &format!("Local VPN/Proxy test succeeded ({} in {} ms)", ok.endpoint, ok.latency_ms),
                ),
                Err(err) => state.store.append_log(
                    "ERROR",
                    "vpn",
                    Some(&input.name),
                    &format!("Local VPN/Proxy test failed: {}", err.message),
                ),
            }
            to_json(res?)
        }
        "test_connection_config" => {
            let input: ConnectionInput = arg_req(&args, "input")?;
            let res = state
                .sessions
                .test_draft_connection(&input, &state.vault)
                .await;
            match &res {
                Ok(info) => state.store.append_log(
                    "INFO",
                    "connection",
                    Some(&input.name),
                    &format!("Connection test OK: {} ({} ms)", info.version, info.latency_ms),
                ),
                Err(err) => state.store.append_log(
                    "ERROR",
                    "connection",
                    Some(&input.name),
                    &format!("Connection test failed: {}", err.message),
                ),
            }
            to_json(res?)
        }
        "connect_profile" => {
            let profile_id: String = arg_req(&args, "profileId")?;
            let profile = state.store.get_profile(&profile_id).await?;
            let session = state
                .sessions
                .connect_profile(profile.clone(), &state.vault)
                .await?;
            let _ = state.store.touch_last_connected(&profile_id).await;
            state.store.append_log(
                "INFO",
                "connection",
                Some(&profile.name),
                &format!(
                    "Connected to {} ({})",
                    session.server.version, session.server.host_summary
                ),
            );
            to_json(session)
        }
        "disconnect_session" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            state.sessions.disconnect_session(&session_id).await?;
            Ok(Value::Null)
        }
        "list_active_sessions" => to_json(state.sessions.list_active_sessions().await),
        "list_databases" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let session = state.sessions.get_session(&session_id).await?;
            let dbs = session.driver_session.list_databases().await?;
            to_json(filter_databases_by_default(
                dbs,
                session.profile.default_database.as_deref(),
            ))
        }
        "list_schemas" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let database: Option<String> = arg_opt(&args, "database")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(
                session
                    .driver_session
                    .list_schemas(database.as_deref())
                    .await?,
            )
        }
        "list_schema_objects" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let database: Option<String> = arg_opt(&args, "database")?;
            let schema: Option<String> = arg_opt(&args, "schema")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(
                session
                    .driver_session
                    .list_objects(database.as_deref(), schema.as_deref())
                    .await?,
            )
        }
        "get_table_structure" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let table: TableRef = arg_req(&args, "table")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(session.driver_session.get_table_structure(&table).await?)
        }
        "get_table_indexes" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let table: TableRef = arg_req(&args, "table")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(session.driver_session.get_table_indexes(&table).await?)
        }
        "get_table_constraints" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let table: TableRef = arg_req(&args, "table")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(session.driver_session.get_table_constraints(&table).await?)
        }
        "get_table_relations" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let table: TableRef = arg_req(&args, "table")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(session.driver_session.get_table_relations(&table).await?)
        }
        "check_sql_risk" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let sql: String = arg_req(&args, "sql")?;
            let session = state.sessions.get_session(&session_id).await?;
            let mut analysis = analyze_sql_risk(&sql, session.profile.read_only);
            if !session.profile.confirm_destructive && analysis.level == RiskLevel::High {
                analysis.requires_confirmation = false;
            }
            to_json(analysis)
        }
        "extract_statement_at_cursor" => {
            let sql: String = arg_req(&args, "sql")?;
            let cursor_offset: usize = arg_req(&args, "cursorOffset")?;
            to_json(statement_at_offset(&sql, cursor_offset))
        }
        "execute_sql" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let query_id: Option<String> = arg_opt(&args, "queryId")?;
            let sql: String = arg_req(&args, "sql")?;
            let options: QueryOptions = arg_req(&args, "options")?;
            to_json(
                state
                    .exec_sql_internal(session_id, query_id, sql, options)
                    .await?,
            )
        }
        "cancel_running_query" => {
            let query_id: String = arg_req(&args, "queryId")?;
            if let Some(session_id) = state.cancel_registry.cancel(&query_id) {
                if let Ok(session) = state.sessions.get_session(&session_id).await {
                    let _ = session.driver_session.cancel_running_query().await;
                }
                return to_json(true);
            }
            to_json(false)
        }
        "begin_transaction" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let session = state.sessions.get_session(&session_id).await?;
            session.driver_session.begin_transaction().await?;
            Ok(Value::Null)
        }
        "commit_transaction" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let session = state.sessions.get_session(&session_id).await?;
            session.driver_session.commit_transaction().await?;
            Ok(Value::Null)
        }
        "rollback_transaction" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let session = state.sessions.get_session(&session_id).await?;
            session.driver_session.rollback_transaction().await?;
            Ok(Value::Null)
        }
        "preview_table_data" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let request: DataPreviewRequest = arg_req(&args, "request")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(session.driver_session.preview_table_data(&request).await?)
        }
        "preview_filter_sql" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let filter: FilterGroup = arg_req(&args, "filter")?;
            let session = state.sessions.get_session(&session_id).await?;
            let clause = build_where_clause(Some(&filter), None, &[], session.profile.engine)?;
            to_json(clause.unwrap_or_else(|| "/* No active filter rules */".to_string()))
        }
        "generate_table_crud_sql" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let request: CrudBatchRequest = arg_req(&args, "request")?;
            let session = state.sessions.get_session(&session_id).await?;
            if session.profile.read_only {
                return Err(AppError::new(
                    ErrorCategory::ReadOnlyViolation,
                    "Cannot modify table rows while connection is in Read-Only mode.",
                ));
            }
            let structure = session
                .driver_session
                .get_table_structure(&request.table)
                .await?;
            to_json(generate_crud_statements(
                &request,
                &structure,
                session.profile.engine,
            )?)
        }
        "apply_table_crud" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let request: CrudBatchRequest = arg_req(&args, "request")?;
            to_json(state.apply_crud_internal(session_id, request).await?)
        }
        "export_schema_sql" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let scope: ExportScope = arg_req(&args, "scope")?;
            let options: SchemaExportOptions = arg_req(&args, "options")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(session.driver_session.export_schema(&scope, &options).await?)
        }
        "export_rows_to_file" => {
            let session_id: Option<String> = arg_opt(&args, "sessionId")?;
            let file_path: String = arg_req(&args, "filePath")?;
            let format: String = arg_req(&args, "format")?;
            let table_name: Option<String> = arg_opt(&args, "tableName")?;
            let columns: Vec<ColumnMeta> = arg_req(&args, "columns")?;
            let rows: Vec<Vec<Value>> = arg_req(&args, "rows")?;
            to_json(
                state
                    .export_rows_internal(session_id, file_path, format, table_name, columns, rows)
                    .await?,
            )
        }
        "list_query_history" => {
            let search: Option<String> = arg_opt(&args, "search")?;
            let profile_id: Option<String> = arg_opt(&args, "profileId")?;
            let favorites_only: bool = arg_opt(&args, "favoritesOnly")?.unwrap_or(false);
            let limit: u32 = arg_opt(&args, "limit")?.unwrap_or(200);
            to_json(
                state
                    .store
                    .list_query_history(
                        search.as_deref(),
                        profile_id.as_deref(),
                        favorites_only,
                        limit,
                    )
                    .await?,
            )
        }
        "toggle_history_favorite" => {
            let id: String = arg_req(&args, "id")?;
            let is_favorite: bool = arg_req(&args, "isFavorite")?;
            state.store.toggle_history_favorite(&id, is_favorite).await?;
            Ok(Value::Null)
        }
        "clear_query_history" => {
            let keep_favorites: bool = arg_opt(&args, "keepFavorites")?.unwrap_or(true);
            state.store.clear_query_history(keep_favorites).await?;
            Ok(Value::Null)
        }
        "list_sql_snippets" => to_json(state.store.list_snippets().await?),
        "save_sql_snippet" => {
            let snippet: SqlSnippet = arg_req(&args, "snippet")?;
            to_json(state.store.save_snippet(snippet).await?)
        }
        "delete_sql_snippet" => {
            let id: String = arg_req(&args, "id")?;
            state.store.delete_snippet(&id).await?;
            Ok(Value::Null)
        }
        "list_saved_queries" => to_json(state.store.list_saved_queries().await?),
        "save_named_query" => {
            let query: SavedQuery = arg_req(&args, "query")?;
            to_json(state.store.save_named_query(query).await?)
        }
        "get_app_settings" => to_json(state.store.get_settings().await?),
        "save_app_settings" => {
            let settings: AppSettings = arg_req(&args, "settings")?;
            to_json(state.store.save_settings(&settings).await?)
        }
        "list_app_logs" => to_json(state.store.list_logs()),
        "append_app_log" => {
            let level: String = arg_req(&args, "level")?;
            let module: String = arg_req(&args, "module")?;
            let connection_name: Option<String> = arg_opt(&args, "connectionName")?;
            let message: String = arg_req(&args, "message")?;
            state
                .store
                .append_log(&level, &module, connection_name.as_deref(), &message);
            Ok(Value::Null)
        }
        "clear_app_logs" => {
            state.store.clear_logs();
            Ok(Value::Null)
        }
        "generate_create_table_ddl" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let spec: CreateTableSpec = arg_req(&args, "spec")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(gen_create_ddl(&spec, session.profile.engine)?)
        }
        "generate_alter_table_ddl" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let spec: AlterTableSpec = arg_req(&args, "spec")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(gen_alter_ddl(&spec, session.profile.engine)?)
        }
        "create_database" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let name: String = arg_req(&args, "name")?;
            let charset: Option<String> = arg_opt(&args, "charset")?;
            create_database_internal(state, &session_id, &name, charset.as_deref()).await?;
            Ok(Value::Null)
        }
        "drop_database_object" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let kind: String = arg_req(&args, "kind")?;
            let database: Option<String> = arg_opt(&args, "database")?;
            let schema: Option<String> = arg_opt(&args, "schema")?;
            let name: String = arg_req(&args, "name")?;
            drop_object_internal(
                state,
                &session_id,
                &kind,
                database.as_deref(),
                schema.as_deref(),
                &name,
            )
            .await?;
            Ok(Value::Null)
        }
        "inspect_object_ddl" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let kind: String = arg_req(&args, "kind")?;
            let database: Option<String> = arg_opt(&args, "database")?;
            let schema: Option<String> = arg_opt(&args, "schema")?;
            let name: String = arg_req(&args, "name")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(inspect_ddl_impl(&session, &kind, database, schema, &name).await?)
        }
        "get_erd_diagram" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let database: Option<String> = arg_opt(&args, "database")?;
            let schema: Option<String> = arg_opt(&args, "schema")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(build_erd_diagram(&session, database, schema).await?)
        }
        "get_server_monitor" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let database: Option<String> = arg_opt(&args, "database")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(collect_server_monitor(&session, database).await?)
        }
        "kill_server_process" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let pid: i64 = arg_req(&args, "pid")?;
            let query_only: bool = arg_opt(&args, "queryOnly")?.unwrap_or(true);
            let session = state.sessions.get_session(&session_id).await?;
            kill_proc_impl(&session, pid, query_only).await?;
            Ok(Value::Null)
        }
        "list_db_users" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(list_database_users(&session).await?)
        }
        "get_user_grants" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let username: String = arg_req(&args, "username")?;
            let host: Option<String> = arg_opt(&args, "host")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(list_user_grants(&session, &username, host.as_deref()).await?)
        }
        "generate_create_user_sql" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let spec: UserAccountSpec = arg_req(&args, "spec")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(gen_create_user(&spec, session.profile.engine)?)
        }
        "generate_drop_user_sql" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let username: String = arg_req(&args, "username")?;
            let host: Option<String> = arg_opt(&args, "host")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(gen_drop_user(&username, host.as_deref(), session.profile.engine)?)
        }
        "generate_privilege_sql" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let spec: PrivilegeChangeSpec = arg_req(&args, "spec")?;
            let session = state.sessions.get_session(&session_id).await?;
            to_json(gen_priv_sql(&spec, session.profile.engine)?)
        }
        "preview_data_import" => {
            let source: ImportPreviewRequest = arg_req(&args, "source")?;
            to_json(preview_import_source(&source).await?)
        }
        "execute_data_import" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let request: ImportExecuteRequest = arg_req(&args, "request")?;
            let session = state.sessions.get_session(&session_id).await?;
            let job_id_opt = request
                .job_id
                .as_deref()
                .filter(|s| !s.is_empty() && !request.preview_only)
                .map(|s| s.to_string());
            let cancel_token = match &job_id_opt {
                Some(jid) => state.cancel_registry.register(jid, &session_id),
                None => tokio_util::sync::CancellationToken::new(),
            };
            let progress_ref = job_id_opt
                .as_deref()
                .map(|jid| (&state.import_progress, jid));
            let res = exec_import_impl(
                &session,
                &request,
                Some(&state.store),
                progress_ref,
                cancel_token,
            )
            .await;
            if let Some(jid) = &job_id_opt {
                state.cancel_registry.remove(jid);
            }
            let res = res?;
            if !request.preview_only {
                state.store.append_log(
                    "INFO",
                    "import",
                    Some(&session.profile.name),
                    &format!(
                        "Imported {} row(s) into {} ({} failed)",
                        res.inserted_rows, request.target_table, res.failed_rows
                    ),
                );
            }
            to_json(res)
        }
        "cancel_data_import" => {
            let job_id: String = arg_req(&args, "jobId")?;
            to_json(state.cancel_registry.cancel(&job_id).is_some())
        }
        "get_import_progress" => {
            let job_id: String = arg_req(&args, "jobId")?;
            let snap = state
                .import_progress
                .lock()
                .ok()
                .and_then(|g| g.get(&job_id).cloned());
            to_json(snap)
        }
        "list_import_templates" => to_json(state.store.list_import_templates().await?),
        "save_import_template" => {
            let name: String = arg_req(&args, "name")?;
            let mappings: Vec<ImportColumnMapping> = arg_req(&args, "mappings")?;
            to_json(state.store.save_import_template(name, mappings).await?)
        }
        "delete_import_template" => {
            let id: String = arg_req(&args, "id")?;
            state.store.delete_import_template(&id).await?;
            Ok(Value::Null)
        }
        "execute_rich_export" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let request: RichExportRequest = arg_req(&args, "request")?;
            let session = state.sessions.get_session(&session_id).await?;
            let res = exec_export_impl(&session, &request).await?;
            state.store.append_log(
                "INFO",
                "export",
                Some(&session.profile.name),
                &format!(
                    "Exported {} ({} bytes)",
                    res.suggested_file_name, res.bytes_written
                ),
            );
            to_json(res)
        }
        "detect_native_backup_tools" => to_json(detect_native_tools().await),
        "run_database_backup" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let request: BackupRequest = arg_req(&args, "request")?;
            let session = state.sessions.get_session(&session_id).await?;
            let res = run_backup(&session, &request, &state.vault).await?;
            state.store.append_log(
                "INFO",
                "backup",
                Some(&session.profile.name),
                &format!(
                    "Backup completed via {} ({} bytes)",
                    res.method_used, res.size_bytes
                ),
            );
            to_json(res)
        }
        "run_database_restore" => {
            let session_id: String = arg_req(&args, "sessionId")?;
            let request: RestoreRequest = arg_req(&args, "request")?;
            let session = state.sessions.get_session(&session_id).await?;
            let res = run_restore(&session, &request, &state.vault).await?;
            state.store.append_log(
                "WARN",
                "restore",
                Some(&session.profile.name),
                &format!(
                    "Restore executed {} statement(s) via {}",
                    res.statements_executed, res.method_used
                ),
            );
            to_json(res)
        }
        "run_schema_compare" => {
            let request: SchemaCompareRequest = arg_req(&args, "request")?;
            let src = state.sessions.get_session(&request.source_session_id).await?;
            let tgt = state.sessions.get_session(&request.target_session_id).await?;
            to_json(run_schema_cmp_impl(&src, &tgt, &request).await?)
        }
        "run_data_compare" => {
            let request: DataCompareRequest = arg_req(&args, "request")?;
            let src = state.sessions.get_session(&request.source_session_id).await?;
            let tgt = state.sessions.get_session(&request.target_session_id).await?;
            to_json(run_data_cmp_impl(&src, &tgt, &request).await?)
        }
        "execute_sync_sql" => {
            let request: SyncExecutionRequest = arg_req(&args, "request")?;
            let tgt = state.sessions.get_session(&request.target_session_id).await?;
            let res = execute_synchronization_script(&tgt, &request).await?;
            state.store.append_log(
                if res.succeeded { "INFO" } else { "ERROR" },
                "sync",
                Some(&tgt.profile.name),
                &format!(
                    "Synchronization ran {} statement(s) (succeeded={})",
                    res.statements_executed, res.succeeded
                ),
            );
            to_json(res)
        }
        "list_compare_profiles" => to_json(state.store.list_compare_profiles().await?),
        "save_compare_profile" => {
            let name: String = arg_req(&args, "name")?;
            let config_json: String = arg_req(&args, "configJson")?;
            to_json(state.store.save_compare_profile(name, config_json).await?)
        }
        "delete_compare_profile" => {
            let id: String = arg_req(&args, "id")?;
            state.store.delete_compare_profile(&id).await?;
            Ok(Value::Null)
        }
        "preview_data_transfer" => {
            let request: TransferPreviewRequest = arg_req(&args, "request")?;
            let src = state.sessions.get_session(&request.source_session_id).await?;
            let tgt = state.sessions.get_session(&request.target_session_id).await?;
            to_json(preview_transfer(&src, &tgt, &request).await?)
        }
        "execute_data_transfer" => {
            let request: DataTransferRequest = arg_req(&args, "request")?;
            to_json(state.run_data_transfer(request).await?)
        }
        "cancel_data_transfer" => {
            let job_id: String = arg_req(&args, "jobId")?;
            to_json(state.cancel_registry.cancel(&job_id).is_some())
        }
        "get_transfer_progress" => {
            let job_id: String = arg_req(&args, "jobId")?;
            let snap = state
                .transfer_progress
                .lock()
                .ok()
                .and_then(|g| g.get(&job_id).cloned());
            to_json(snap)
        }
        "list_workspace_sessions" => to_json(state.store.list_workspace_sessions().await?),
        "save_workspace_session" => {
            let name: String = arg_req(&args, "name")?;
            let state_json: String = arg_req(&args, "stateJson")?;
            to_json(state.store.save_workspace_session(name, state_json).await?)
        }
        "delete_workspace_session" => {
            let id: String = arg_req(&args, "id")?;
            state.store.delete_workspace_session(&id).await?;
            Ok(Value::Null)
        }
        other => Err(AppError::validation(format!("Unknown RPC command '{}'", other))),
    }
}

// ---------------------------------------------------------------------------
// Native Tauri Commands (thin wrappers over Arc<AppState>)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_connection_groups(
    state: State<'_, Arc<AppState>>,
) -> AppResult<Vec<ConnectionGroup>> {
    state.store.list_groups().await
}

#[tauri::command]
pub async fn save_connection_group(
    state: State<'_, Arc<AppState>>,
    id: Option<String>,
    name: String,
    color: Option<String>,
) -> AppResult<ConnectionGroup> {
    state.store.save_group(id, name, color).await
}

#[tauri::command]
pub async fn delete_connection_group(
    state: State<'_, Arc<AppState>>,
    group_id: String,
) -> AppResult<()> {
    state.store.delete_group(&group_id).await
}

#[tauri::command]
pub async fn list_connection_profiles(
    state: State<'_, Arc<AppState>>,
) -> AppResult<Vec<ConnectionProfile>> {
    state.store.list_profiles().await
}

#[tauri::command]
pub async fn save_connection_profile(
    state: State<'_, Arc<AppState>>,
    input: ConnectionInput,
) -> AppResult<ConnectionProfile> {
    state.store.save_profile(input, &state.vault).await
}

#[tauri::command]
pub async fn duplicate_connection_profile(
    state: State<'_, Arc<AppState>>,
    profile_id: String,
) -> AppResult<ConnectionProfile> {
    state.store.duplicate_profile(&profile_id, &state.vault).await
}

#[tauri::command]
pub async fn delete_connection_profile(
    state: State<'_, Arc<AppState>>,
    profile_id: String,
    delete_credentials: bool,
) -> AppResult<()> {
    state
        .store
        .delete_profile(&profile_id, delete_credentials, &state.vault)
        .await
}

#[tauri::command]
pub async fn test_ssh_config(
    state: State<'_, Arc<AppState>>,
    input: ConnectionInput,
) -> AppResult<SshTestResult> {
    state.sessions.test_draft_ssh(&input, &state.vault).await
}

#[tauri::command]
pub async fn detect_vpn_tools() -> AppResult<crate::vpn::VpnToolsDetection> {
    Ok(crate::vpn::detect_vpn_tools())
}

#[tauri::command]
pub async fn test_vpn_config(
    state: State<'_, Arc<AppState>>,
    input: ConnectionInput,
) -> AppResult<crate::vpn::VpnTestResult> {
    state.sessions.test_draft_vpn(&input, &state.vault).await
}

#[tauri::command]
pub async fn test_connection_config(
    state: State<'_, Arc<AppState>>,
    input: ConnectionInput,
) -> AppResult<ServerInfo> {
    state
        .sessions
        .test_draft_connection(&input, &state.vault)
        .await
}

#[tauri::command]
pub async fn connect_profile(
    state: State<'_, Arc<AppState>>,
    profile_id: String,
) -> AppResult<ActiveSessionInfo> {
    let profile = state.store.get_profile(&profile_id).await?;
    let session = state
        .sessions
        .connect_profile(profile, &state.vault)
        .await?;
    let _ = state.store.touch_last_connected(&profile_id).await;
    Ok(session)
}

#[tauri::command]
pub async fn disconnect_session(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<()> {
    state.sessions.disconnect_session(&session_id).await
}

#[tauri::command]
pub async fn list_active_sessions(
    state: State<'_, Arc<AppState>>,
) -> AppResult<Vec<ActiveSessionInfo>> {
    Ok(state.sessions.list_active_sessions().await)
}

fn filter_databases_by_default(
    dbs: Vec<DatabaseItem>,
    default_database: Option<&str>,
) -> Vec<DatabaseItem> {
    let Some(target) = default_database.map(str::trim).filter(|s| !s.is_empty()) else {
        return dbs;
    };
    let exact: Vec<DatabaseItem> = dbs.iter().filter(|d| d.name == target).cloned().collect();
    if !exact.is_empty() {
        return exact;
    }
    dbs.into_iter()
        .filter(|d| d.name.eq_ignore_ascii_case(target))
        .collect()
}

#[tauri::command]
pub async fn list_databases(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<Vec<DatabaseItem>> {
    let session = state.sessions.get_session(&session_id).await?;
    let dbs = session.driver_session.list_databases().await?;
    Ok(filter_databases_by_default(
        dbs,
        session.profile.default_database.as_deref(),
    ))
}

#[tauri::command]
pub async fn list_schemas(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    database: Option<String>,
) -> AppResult<Vec<SchemaItem>> {
    let session = state.sessions.get_session(&session_id).await?;
    session
        .driver_session
        .list_schemas(database.as_deref())
        .await
}

#[tauri::command]
pub async fn list_schema_objects(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    database: Option<String>,
    schema: Option<String>,
) -> AppResult<SchemaObjects> {
    let session = state.sessions.get_session(&session_id).await?;
    session
        .driver_session
        .list_objects(database.as_deref(), schema.as_deref())
        .await
}

#[tauri::command]
pub async fn get_table_structure(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    table: TableRef,
) -> AppResult<TableStructure> {
    let session = state.sessions.get_session(&session_id).await?;
    session.driver_session.get_table_structure(&table).await
}

#[tauri::command]
pub async fn get_table_indexes(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    table: TableRef,
) -> AppResult<Vec<IndexInfo>> {
    let session = state.sessions.get_session(&session_id).await?;
    session.driver_session.get_table_indexes(&table).await
}

#[tauri::command]
pub async fn get_table_constraints(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    table: TableRef,
) -> AppResult<Vec<ConstraintInfo>> {
    let session = state.sessions.get_session(&session_id).await?;
    session.driver_session.get_table_constraints(&table).await
}

#[tauri::command]
pub async fn get_table_relations(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    table: TableRef,
) -> AppResult<Vec<ForeignKeyRelation>> {
    let session = state.sessions.get_session(&session_id).await?;
    session.driver_session.get_table_relations(&table).await
}

#[tauri::command]
pub async fn check_sql_risk(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    sql: String,
) -> AppResult<RiskAnalysis> {
    let session = state.sessions.get_session(&session_id).await?;
    let mut analysis = analyze_sql_risk(&sql, session.profile.read_only);
    if !session.profile.confirm_destructive && analysis.level == RiskLevel::High {
        analysis.requires_confirmation = false;
    }
    Ok(analysis)
}

#[tauri::command]
pub async fn extract_statement_at_cursor(sql: String, cursor_offset: usize) -> Option<String> {
    statement_at_offset(&sql, cursor_offset)
}

#[tauri::command]
pub async fn execute_sql(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    query_id: Option<String>,
    sql: String,
    options: QueryOptions,
) -> AppResult<QueryExecutionResponse> {
    state
        .exec_sql_internal(session_id, query_id, sql, options)
        .await
}

#[tauri::command]
pub async fn cancel_running_query(
    state: State<'_, Arc<AppState>>,
    query_id: String,
) -> AppResult<bool> {
    if let Some(session_id) = state.cancel_registry.cancel(&query_id) {
        if let Ok(session) = state.sessions.get_session(&session_id).await {
            let _ = session.driver_session.cancel_running_query().await;
        }
        return Ok(true);
    }
    Ok(false)
}

#[tauri::command]
pub async fn begin_transaction(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<()> {
    let session = state.sessions.get_session(&session_id).await?;
    session.driver_session.begin_transaction().await
}

#[tauri::command]
pub async fn commit_transaction(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<()> {
    let session = state.sessions.get_session(&session_id).await?;
    session.driver_session.commit_transaction().await
}

#[tauri::command]
pub async fn rollback_transaction(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<()> {
    let session = state.sessions.get_session(&session_id).await?;
    session.driver_session.rollback_transaction().await
}

#[tauri::command]
pub async fn preview_table_data(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    request: DataPreviewRequest,
) -> AppResult<DataPage> {
    let session = state.sessions.get_session(&session_id).await?;
    session.driver_session.preview_table_data(&request).await
}

#[tauri::command]
pub async fn preview_filter_sql(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    filter: FilterGroup,
) -> AppResult<String> {
    let session = state.sessions.get_session(&session_id).await?;
    let clause = build_where_clause(Some(&filter), None, &[], session.profile.engine)?;
    Ok(clause.unwrap_or_else(|| "/* No active filter rules */".to_string()))
}

#[tauri::command]
pub async fn generate_table_crud_sql(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    request: CrudBatchRequest,
) -> AppResult<Vec<String>> {
    let session = state.sessions.get_session(&session_id).await?;
    if session.profile.read_only {
        return Err(AppError::new(
            ErrorCategory::ReadOnlyViolation,
            "Cannot modify table rows while connection is in Read-Only mode.",
        ));
    }
    let structure = session
        .driver_session
        .get_table_structure(&request.table)
        .await?;
    generate_crud_statements(&request, &structure, session.profile.engine)
}

#[tauri::command]
pub async fn apply_table_crud(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    request: CrudBatchRequest,
) -> AppResult<QueryExecutionResponse> {
    state.apply_crud_internal(session_id, request).await
}

#[tauri::command]
pub async fn export_schema_sql(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    scope: ExportScope,
    options: SchemaExportOptions,
) -> AppResult<String> {
    let session = state.sessions.get_session(&session_id).await?;
    session.driver_session.export_schema(&scope, &options).await
}

#[tauri::command]
pub async fn export_rows_to_file(
    state: State<'_, Arc<AppState>>,
    session_id: Option<String>,
    file_path: String,
    format: String,
    table_name: Option<String>,
    columns: Vec<ColumnMeta>,
    rows: Vec<Vec<serde_json::Value>>,
) -> AppResult<usize> {
    state
        .export_rows_internal(session_id, file_path, format, table_name, columns, rows)
        .await
}

#[tauri::command]
pub async fn list_query_history(
    state: State<'_, Arc<AppState>>,
    search: Option<String>,
    profile_id: Option<String>,
    favorites_only: bool,
    limit: Option<u32>,
) -> AppResult<Vec<QueryHistoryEntry>> {
    state
        .store
        .list_query_history(
            search.as_deref(),
            profile_id.as_deref(),
            favorites_only,
            limit.unwrap_or(200),
        )
        .await
}

#[tauri::command]
pub async fn toggle_history_favorite(
    state: State<'_, Arc<AppState>>,
    id: String,
    is_favorite: bool,
) -> AppResult<()> {
    state.store.toggle_history_favorite(&id, is_favorite).await
}

#[tauri::command]
pub async fn clear_query_history(
    state: State<'_, Arc<AppState>>,
    keep_favorites: bool,
) -> AppResult<()> {
    state.store.clear_query_history(keep_favorites).await
}

#[tauri::command]
pub async fn list_sql_snippets(state: State<'_, Arc<AppState>>) -> AppResult<Vec<SqlSnippet>> {
    state.store.list_snippets().await
}

#[tauri::command]
pub async fn save_sql_snippet(
    state: State<'_, Arc<AppState>>,
    snippet: SqlSnippet,
) -> AppResult<SqlSnippet> {
    state.store.save_snippet(snippet).await
}

#[tauri::command]
pub async fn delete_sql_snippet(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    state.store.delete_snippet(&id).await
}

#[tauri::command]
pub async fn list_saved_queries(state: State<'_, Arc<AppState>>) -> AppResult<Vec<SavedQuery>> {
    state.store.list_saved_queries().await
}

#[tauri::command]
pub async fn save_named_query(
    state: State<'_, Arc<AppState>>,
    query: SavedQuery,
) -> AppResult<SavedQuery> {
    state.store.save_named_query(query).await
}

#[tauri::command]
pub async fn get_app_settings(state: State<'_, Arc<AppState>>) -> AppResult<AppSettings> {
    state.store.get_settings().await
}

#[tauri::command]
pub async fn save_app_settings(
    state: State<'_, Arc<AppState>>,
    settings: AppSettings,
) -> AppResult<AppSettings> {
    state.store.save_settings(&settings).await
}

#[tauri::command]
pub async fn list_app_logs(state: State<'_, Arc<AppState>>) -> AppResult<Vec<LogEntry>> {
    Ok(state.store.list_logs())
}

#[tauri::command]
pub async fn append_app_log(
    state: State<'_, Arc<AppState>>,
    level: String,
    module: String,
    connection_name: Option<String>,
    message: String,
) -> AppResult<()> {
    state
        .store
        .append_log(&level, &module, connection_name.as_deref(), &message);
    Ok(())
}

#[tauri::command]
pub async fn clear_app_logs(state: State<'_, Arc<AppState>>) -> AppResult<()> {
    state.store.clear_logs();
    Ok(())
}

// ---------------------------------------------------------------------------
// Phase 3: Structure Designer, ERD, Server Monitor & User/Privilege Commands
// ---------------------------------------------------------------------------

async fn create_database_internal(
    state: &Arc<AppState>,
    session_id: &str,
    name: &str,
    charset: Option<&str>,
) -> AppResult<()> {
    let session = state.sessions.get_session(session_id).await?;
    if session.profile.read_only {
        return Err(AppError::new(
            ErrorCategory::ReadOnlyViolation,
            "Cannot create databases while connection is in Read-Only mode.",
        ));
    }
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation("Database name cannot be empty."));
    }
    let eng = session.profile.engine;
    let sql = match eng {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let cs = charset.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("utf8mb4");
            format!("CREATE DATABASE {} CHARACTER SET {};", quote_ident(trimmed, eng), cs)
        }
        DatabaseEngine::Mssql => format!("CREATE DATABASE {};", quote_ident(trimmed, eng)),
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
            if let Some(enc) = charset.map(str::trim).filter(|s| !s.is_empty()) {
                format!("CREATE DATABASE {} ENCODING '{}';", quote_ident(trimmed, eng), enc.replace('\'', ""))
            } else {
                format!("CREATE DATABASE {};", quote_ident(trimmed, eng))
            }
        }
        DatabaseEngine::Sqlite => {
            return Err(AppError::unsupported("CREATE DATABASE", "SQLite (create a new SQLite file connection instead)"));
        }
    };

    state
        .exec_sql_internal(
            session_id.to_string(),
            None,
            sql,
            QueryOptions {
                database: None,
                limit: None,
                timeout_secs: Some(20),
                confirmed_destructive: true,
                explain: false,
                explain_analyze: false,
            },
        )
        .await?;
    Ok(())
}

async fn drop_object_internal(
    state: &Arc<AppState>,
    session_id: &str,
    kind: &str,
    database: Option<&str>,
    schema: Option<&str>,
    name: &str,
) -> AppResult<()> {
    let session = state.sessions.get_session(session_id).await?;
    if session.profile.read_only {
        return Err(AppError::new(
            ErrorCategory::ReadOnlyViolation,
            "Cannot drop objects while connection is in Read-Only mode.",
        ));
    }
    let eng = session.profile.engine;
    if kind.eq_ignore_ascii_case("empty_database") {
        let db_name = database.unwrap_or(name).trim();
        let objects = session
            .driver_session
            .list_objects(Some(db_name), schema)
            .await?;
        let mut stmts: Vec<String> = Vec::new();
        if matches!(eng, DatabaseEngine::Mysql | DatabaseEngine::Mariadb) {
            stmts.push("SET FOREIGN_KEY_CHECKS = 0;".to_string());
        } else if eng == DatabaseEngine::Sqlite {
            stmts.push("PRAGMA foreign_keys = OFF;".to_string());
        }
        let cascade = if matches!(eng, DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb) {
            " CASCADE"
        } else {
            ""
        };
        for v in &objects.views {
            let fq = crate::query::qualified_table_name(
                &TableRef {
                    database: Some(db_name.to_string()),
                    schema: v.schema.clone().or_else(|| schema.map(|s| s.to_string())),
                    table: v.name.clone(),
                },
                eng,
            );
            stmts.push(format!("DROP VIEW IF EXISTS {}{};", fq, cascade));
        }
        for t in &objects.tables {
            let fq = crate::query::qualified_table_name(
                &TableRef {
                    database: Some(db_name.to_string()),
                    schema: t.schema.clone().or_else(|| schema.map(|s| s.to_string())),
                    table: t.name.clone(),
                },
                eng,
            );
            stmts.push(format!("DROP TABLE IF EXISTS {}{};", fq, cascade));
        }
        if matches!(eng, DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb) {
            for seq in &objects.sequences {
                let fq = crate::query::qualified_table_name(
                    &TableRef {
                        database: Some(db_name.to_string()),
                        schema: seq.schema.clone().or_else(|| schema.map(|s| s.to_string())),
                        table: seq.name.clone(),
                    },
                    eng,
                );
                stmts.push(format!("DROP SEQUENCE IF EXISTS {} CASCADE;", fq));
            }
        }
        if matches!(eng, DatabaseEngine::Mysql | DatabaseEngine::Mariadb) {
            stmts.push("SET FOREIGN_KEY_CHECKS = 1;".to_string());
        } else if eng == DatabaseEngine::Sqlite {
            stmts.push("PRAGMA foreign_keys = ON;".to_string());
        }
        for stmt in stmts {
            state
                .exec_sql_internal(
                    session_id.to_string(),
                    None,
                    stmt,
                    QueryOptions {
                        database: Some(db_name.to_string()),
                        limit: None,
                        timeout_secs: Some(30),
                        confirmed_destructive: true,
                        explain: false,
                        explain_analyze: false,
                    },
                )
                .await?;
        }
        return Ok(());
    }

    let tref = TableRef {
        database: database.map(|s| s.to_string()),
        schema: schema.map(|s| s.to_string()),
        table: name.trim().to_string(),
    };
    let fq = crate::query::qualified_table_name(&tref, eng);
    let sql = match kind.to_lowercase().as_str() {
        "database" => format!("DROP DATABASE {};", quote_ident(name.trim(), eng)),
        "truncate_table" => {
            if eng == DatabaseEngine::Sqlite {
                format!("DELETE FROM {};", fq)
            } else {
                format!("TRUNCATE TABLE {};", fq)
            }
        }
        "view" => format!("DROP VIEW IF EXISTS {};", fq),
        "trigger" => format!("DROP TRIGGER IF EXISTS {};", fq),
        _ => format!("DROP TABLE IF EXISTS {};", fq),
    };

    state
        .exec_sql_internal(
            session_id.to_string(),
            None,
            sql,
            QueryOptions {
                database: database.map(|s| s.to_string()),
                limit: None,
                timeout_secs: Some(20),
                confirmed_destructive: true,
                explain: false,
                explain_analyze: false,
            },
        )
        .await?;
    Ok(())
}

#[tauri::command]
pub async fn generate_create_table_ddl(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    spec: CreateTableSpec,
) -> AppResult<Vec<String>> {
    let session = state.sessions.get_session(&session_id).await?;
    gen_create_ddl(&spec, session.profile.engine)
}

#[tauri::command]
pub async fn generate_alter_table_ddl(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    spec: AlterTableSpec,
) -> AppResult<Vec<String>> {
    let session = state.sessions.get_session(&session_id).await?;
    gen_alter_ddl(&spec, session.profile.engine)
}

#[tauri::command]
pub async fn create_database(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    name: String,
    charset: Option<String>,
) -> AppResult<()> {
    create_database_internal(&state, &session_id, &name, charset.as_deref()).await
}

#[tauri::command]
pub async fn drop_database_object(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    kind: String,
    database: Option<String>,
    schema: Option<String>,
    name: String,
) -> AppResult<()> {
    drop_object_internal(
        &state,
        &session_id,
        &kind,
        database.as_deref(),
        schema.as_deref(),
        &name,
    )
    .await
}

#[tauri::command]
pub async fn inspect_object_ddl(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    kind: String,
    database: Option<String>,
    schema: Option<String>,
    name: String,
) -> AppResult<String> {
    let session = state.sessions.get_session(&session_id).await?;
    inspect_ddl_impl(&session, &kind, database, schema, &name).await
}

#[tauri::command]
pub async fn get_erd_diagram(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    database: Option<String>,
    schema: Option<String>,
) -> AppResult<ErdDiagramData> {
    let session = state.sessions.get_session(&session_id).await?;
    build_erd_diagram(&session, database, schema).await
}

#[tauri::command]
pub async fn get_server_monitor(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    database: Option<String>,
) -> AppResult<ServerMonitorSnapshot> {
    let session = state.sessions.get_session(&session_id).await?;
    collect_server_monitor(&session, database).await
}

#[tauri::command]
pub async fn kill_server_process(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    pid: i64,
    query_only: bool,
) -> AppResult<()> {
    let session = state.sessions.get_session(&session_id).await?;
    kill_proc_impl(&session, pid, query_only).await
}

#[tauri::command]
pub async fn list_db_users(state: State<'_, Arc<AppState>>, session_id: String) -> AppResult<Vec<DbUserInfo>> {
    let session = state.sessions.get_session(&session_id).await?;
    list_database_users(&session).await
}

#[tauri::command]
pub async fn get_user_grants(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    username: String,
    host: Option<String>,
) -> AppResult<Vec<String>> {
    let session = state.sessions.get_session(&session_id).await?;
    list_user_grants(&session, &username, host.as_deref()).await
}

#[tauri::command]
pub async fn generate_create_user_sql(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    spec: UserAccountSpec,
) -> AppResult<String> {
    let session = state.sessions.get_session(&session_id).await?;
    gen_create_user(&spec, session.profile.engine)
}

#[tauri::command]
pub async fn generate_drop_user_sql(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    username: String,
    host: Option<String>,
) -> AppResult<String> {
    let session = state.sessions.get_session(&session_id).await?;
    gen_drop_user(&username, host.as_deref(), session.profile.engine)
}

#[tauri::command]
pub async fn generate_privilege_sql(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    spec: PrivilegeChangeSpec,
) -> AppResult<String> {
    let session = state.sessions.get_session(&session_id).await?;
    gen_priv_sql(&spec, session.profile.engine)
}

// ---------------------------------------------------------------------------
// Phase 4: Import, Export, Backup & Restore Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn preview_data_import(source: ImportPreviewRequest) -> AppResult<ImportPreviewResponse> {
    preview_import_source(&source).await
}

#[tauri::command]
pub async fn execute_data_import(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    request: ImportExecuteRequest,
) -> AppResult<ImportExecutionReport> {
    let session = state.sessions.get_session(&session_id).await?;
    let job_id_opt = request
        .job_id
        .as_deref()
        .filter(|s| !s.is_empty() && !request.preview_only)
        .map(|s| s.to_string());
    let cancel_token = match &job_id_opt {
        Some(jid) => state.cancel_registry.register(jid, &session_id),
        None => tokio_util::sync::CancellationToken::new(),
    };
    let progress_ref = job_id_opt
        .as_deref()
        .map(|jid| (&state.import_progress, jid));
    let res = exec_import_impl(
        &session,
        &request,
        Some(&state.store),
        progress_ref,
        cancel_token,
    )
    .await;
    if let Some(jid) = &job_id_opt {
        state.cancel_registry.remove(jid);
    }
    match &res {
        Ok(report) if !request.preview_only => {
            let level = if report.failed_rows > 0 { "WARN" } else { "INFO" };
            state.store.append_log(
                level,
                "import",
                Some(&session.profile.name),
                &format!(
                    "Imported {} item(s) into '{}' ({} skipped, {} failed, {}ms)",
                    report.inserted_rows,
                    request.target_table,
                    report.skipped_rows,
                    report.failed_rows,
                    report.duration_ms
                ),
            );
        }
        Err(e) => {
            state.store.append_log(
                "ERROR",
                "import",
                Some(&session.profile.name),
                &format!("Data import failed: {}", e.message),
            );
        }
        _ => {}
    }
    res
}

#[tauri::command]
pub async fn cancel_data_import(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> AppResult<bool> {
    Ok(state.cancel_registry.cancel(&job_id).is_some())
}

#[tauri::command]
pub async fn get_import_progress(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> AppResult<Option<ImportProgressSnapshot>> {
    let snap = state
        .import_progress
        .lock()
        .ok()
        .and_then(|g| g.get(&job_id).cloned());
    Ok(snap)
}

#[tauri::command]
pub async fn list_import_templates(
    state: State<'_, Arc<AppState>>,
) -> AppResult<Vec<ImportMappingTemplate>> {
    state.store.list_import_templates().await
}

#[tauri::command]
pub async fn save_import_template(
    state: State<'_, Arc<AppState>>,
    name: String,
    mappings: Vec<ImportColumnMapping>,
) -> AppResult<ImportMappingTemplate> {
    state.store.save_import_template(name, mappings).await
}

#[tauri::command]
pub async fn delete_import_template(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<()> {
    state.store.delete_import_template(&id).await
}

#[tauri::command]
pub async fn execute_rich_export(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    request: RichExportRequest,
) -> AppResult<RichExportResult> {
    let session = state.sessions.get_session(&session_id).await?;
    exec_export_impl(&session, &request).await
}

#[tauri::command]
pub async fn detect_native_backup_tools() -> AppResult<Vec<NativeToolStatus>> {
    Ok(detect_native_tools().await)
}

#[tauri::command]
pub async fn run_database_backup(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    request: BackupRequest,
) -> AppResult<BackupResult> {
    let session = state.sessions.get_session(&session_id).await?;
    run_backup(&session, &request, &state.vault).await
}

#[tauri::command]
pub async fn run_database_restore(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    request: RestoreRequest,
) -> AppResult<RestoreResult> {
    let session = state.sessions.get_session(&session_id).await?;
    run_restore(&session, &request, &state.vault).await
}

// ---------------------------------------------------------------------------
// Phase 5: Database Schema Compare, Data Compare & Synchronization
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn run_schema_compare(
    state: State<'_, Arc<AppState>>,
    request: SchemaCompareRequest,
) -> AppResult<SchemaCompareResult> {
    let src = state.sessions.get_session(&request.source_session_id).await?;
    let tgt = state.sessions.get_session(&request.target_session_id).await?;
    run_schema_cmp_impl(&src, &tgt, &request).await
}

#[tauri::command]
pub async fn run_data_compare(
    state: State<'_, Arc<AppState>>,
    request: DataCompareRequest,
) -> AppResult<DataCompareResult> {
    let src = state.sessions.get_session(&request.source_session_id).await?;
    let tgt = state.sessions.get_session(&request.target_session_id).await?;
    run_data_cmp_impl(&src, &tgt, &request).await
}

#[tauri::command]
pub async fn execute_sync_sql(
    state: State<'_, Arc<AppState>>,
    request: SyncExecutionRequest,
) -> AppResult<SyncExecutionResult> {
    let tgt = state.sessions.get_session(&request.target_session_id).await?;
    execute_synchronization_script(&tgt, &request).await
}

#[tauri::command]
pub async fn list_compare_profiles(
    state: State<'_, Arc<AppState>>,
) -> AppResult<Vec<CompareProfile>> {
    state.store.list_compare_profiles().await
}

#[tauri::command]
pub async fn save_compare_profile(
    state: State<'_, Arc<AppState>>,
    name: String,
    config_json: String,
) -> AppResult<CompareProfile> {
    state.store.save_compare_profile(name, config_json).await
}

#[tauri::command]
pub async fn delete_compare_profile(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<()> {
    state.store.delete_compare_profile(&id).await
}

// ---------------------------------------------------------------------------
// Phase 6: Cross-engine Data Transfer & Workspace Sessions
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn preview_data_transfer(
    state: State<'_, Arc<AppState>>,
    request: TransferPreviewRequest,
) -> AppResult<TransferPreviewResult> {
    let src = state.sessions.get_session(&request.source_session_id).await?;
    let tgt = state.sessions.get_session(&request.target_session_id).await?;
    preview_transfer(&src, &tgt, &request).await
}

#[tauri::command]
pub async fn execute_data_transfer(
    state: State<'_, Arc<AppState>>,
    request: DataTransferRequest,
) -> AppResult<DataTransferResult> {
    state.run_data_transfer(request).await
}

#[tauri::command]
pub async fn cancel_data_transfer(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> AppResult<bool> {
    Ok(state.cancel_registry.cancel(&job_id).is_some())
}

#[tauri::command]
pub async fn get_transfer_progress(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> AppResult<Option<TransferProgressSnapshot>> {
    let snap = state
        .transfer_progress
        .lock()
        .ok()
        .and_then(|g| g.get(&job_id).cloned());
    Ok(snap)
}

#[tauri::command]
pub async fn list_workspace_sessions(
    state: State<'_, Arc<AppState>>,
) -> AppResult<Vec<WorkspaceSession>> {
    state.store.list_workspace_sessions().await
}

#[tauri::command]
pub async fn save_workspace_session(
    state: State<'_, Arc<AppState>>,
    name: String,
    state_json: String,
) -> AppResult<WorkspaceSession> {
    state.store.save_workspace_session(name, state_json).await
}

#[tauri::command]
pub async fn delete_workspace_session(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<()> {
    state.store.delete_workspace_session(&id).await
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct EncryptedGroupEntry {
    name: String,
    color: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct EncryptedProfileEntry {
    group_name: Option<String>,
    input: ConnectionInput,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct EncryptedConnectionsPayload {
    groups: Vec<EncryptedGroupEntry>,
    profiles: Vec<EncryptedProfileEntry>,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportConnectionsSummary {
    pub imported: usize,
    pub skipped: usize,
}

async fn export_connections_encrypted_internal(
    state: &Arc<AppState>,
    master_password: &str,
) -> AppResult<String> {
    let groups = state.store.list_groups().await?;
    let profiles = state.store.list_profiles().await?;
    let group_name_by_id: std::collections::HashMap<String, String> = groups
        .iter()
        .map(|g| (g.id.clone(), g.name.clone()))
        .collect();

    let mut enc_profiles = Vec::with_capacity(profiles.len());
    for p in profiles {
        let db_password = state
            .vault
            .get_secret(&p.id, crate::security::SecretKind::DbPassword)?;
        let ssh_password = state
            .vault
            .get_secret(&p.id, crate::security::SecretKind::SshPassword)?;
        let ssh_passphrase = state
            .vault
            .get_secret(&p.id, crate::security::SecretKind::SshPassphrase)?;
        let jump_secret = state
            .vault
            .get_secret(&p.id, crate::security::SecretKind::JumpSecret)?;
        let http_tunnel_secret = state
            .vault
            .get_secret(&p.id, crate::security::SecretKind::HttpTunnelSecret)?;
        let vpn_secret = state
            .vault
            .get_secret(&p.id, crate::security::SecretKind::VpnSecret)?;
        let vpn_config_text = state
            .vault
            .get_secret(&p.id, crate::security::SecretKind::VpnConfigText)?;

        let group_name = p
            .group_id
            .as_ref()
            .and_then(|gid| group_name_by_id.get(gid).cloned());

        enc_profiles.push(EncryptedProfileEntry {
            group_name,
            input: ConnectionInput {
                id: None,
                name: p.name,
                group_id: None,
                color: p.color,
                is_favorite: p.is_favorite,
                engine: p.engine,
                host: p.host,
                port: p.port,
                username: p.username,
                db_password,
                clear_db_password: None,
                default_database: p.default_database,
                file_path: p.file_path,
                create_if_missing: Some(p.create_if_missing),
                ssl_mode: p.ssl_mode,
                ssl_ca_cert_path: p.ssl_ca_cert_path,
                charset: p.charset,
                connect_timeout_secs: Some(p.connect_timeout_secs),
                query_timeout_secs: Some(p.query_timeout_secs),
                read_only: p.read_only,
                confirm_destructive: p.confirm_destructive,
                requires_vpn: Some(p.requires_vpn),
                notes: p.notes,
                ssh: p.ssh,
                ssh_password,
                ssh_passphrase,
                jump_secret,
                http_tunnel: Some(p.http_tunnel),
                http_tunnel_secret,
                vpn: Some(p.vpn),
                vpn_secret,
                vpn_config_text,
                options: Some(p.options),
            },
        });
    }

    let payload = EncryptedConnectionsPayload {
        groups: groups
            .into_iter()
            .map(|g| EncryptedGroupEntry {
                name: g.name,
                color: g.color.unwrap_or_else(|| "#64748b".to_string()),
            })
            .collect(),
        profiles: enc_profiles,
    };

    let plaintext = serde_json::to_vec(&payload).map_err(|e| {
        AppError::new(
            ErrorCategory::InternalError,
            "Failed to serialize connection backup",
        )
        .with_detail(e.to_string())
    })?;
    let envelope = crate::security::encrypt_backup_payload(&plaintext, master_password)?;
    serde_json::to_string_pretty(&envelope).map_err(|e| {
        AppError::new(
            ErrorCategory::InternalError,
            "Failed to serialize encrypted envelope",
        )
        .with_detail(e.to_string())
    })
}

async fn import_connections_encrypted_internal(
    state: &Arc<AppState>,
    payload_json: &str,
    master_password: &str,
) -> AppResult<ImportConnectionsSummary> {
    let envelope: crate::security::EncryptedBackupEnvelope = serde_json::from_str(payload_json)
        .map_err(|_| AppError::validation("Invalid encrypted backup JSON file."))?;
    let plaintext = crate::security::decrypt_backup_payload(&envelope, master_password)?;
    let decoded: EncryptedConnectionsPayload = serde_json::from_slice(&plaintext).map_err(|_| {
        AppError::validation("Decrypted backup payload is malformed.")
    })?;

    let existing_groups = state.store.list_groups().await?;
    let mut group_id_by_name: std::collections::HashMap<String, String> = existing_groups
        .into_iter()
        .map(|g| (g.name.to_lowercase(), g.id))
        .collect();

    for g in decoded.groups {
        let key = g.name.trim().to_lowercase();
        if !key.is_empty() && !group_id_by_name.contains_key(&key) {
            let saved = state
                .store
                .save_group(None, g.name.trim().to_string(), Some(g.color))
                .await?;
            group_id_by_name.insert(key, saved.id);
        }
    }

    let existing_profiles = state.store.list_profiles().await?;
    let mut existing_keys: std::collections::HashSet<String> = existing_profiles
        .into_iter()
        .map(|p| {
            format!(
                "{}|{:?}|{}|{}|{}",
                p.name.to_lowercase(),
                p.engine,
                p.host,
                p.port,
                p.file_path.unwrap_or_default()
            )
        })
        .collect();

    let mut imported = 0usize;
    let mut skipped = 0usize;
    for mut entry in decoded.profiles {
        let dedup = format!(
            "{}|{:?}|{}|{}|{}",
            entry.input.name.to_lowercase(),
            entry.input.engine,
            entry.input.host,
            entry.input.port,
            entry.input.file_path.as_deref().unwrap_or("")
        );
        if existing_keys.contains(&dedup) {
            skipped += 1;
            continue;
        }
        entry.input.id = None;
        entry.input.group_id = entry
            .group_name
            .as_deref()
            .and_then(|n| group_id_by_name.get(&n.trim().to_lowercase()).cloned());
        state.store.save_profile(entry.input, &state.vault).await?;
        existing_keys.insert(dedup);
        imported += 1;
    }

    Ok(ImportConnectionsSummary { imported, skipped })
}

#[tauri::command]
pub async fn export_connections_encrypted(
    state: State<'_, Arc<AppState>>,
    master_password: String,
) -> AppResult<String> {
    export_connections_encrypted_internal(&state, &master_password).await
}

#[tauri::command]
pub async fn import_connections_encrypted(
    state: State<'_, Arc<AppState>>,
    payload_json: String,
    master_password: String,
) -> AppResult<ImportConnectionsSummary> {
    import_connections_encrypted_internal(&state, &payload_json, &master_password).await
}

#[tauri::command]
pub fn generate_http_tunnel_script(
    existing_secret_hex: Option<String>,
) -> AppResult<crate::http_tunnel::GeneratedHttpTunnelScript> {
    crate::http_tunnel::generate_php_tunnel_script(existing_secret_hex.as_deref())
}

#[cfg(test)]
mod tests {
    use super::filter_databases_by_default;
    use crate::models::DatabaseItem;

    fn db(name: &str) -> DatabaseItem {
        DatabaseItem {
            name: name.to_string(),
            size_bytes: None,
            charset: None,
        }
    }

    #[test]
    fn test_filter_databases_by_default() {
        let all = vec![db("postgres"), db("rtlhdb"), db("otherdb")];

        assert_eq!(filter_databases_by_default(all.clone(), None).len(), 3);
        assert_eq!(filter_databases_by_default(all.clone(), Some("   ")).len(), 3);

        let exact = filter_databases_by_default(all.clone(), Some("rtlhdb"));
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].name, "rtlhdb");

        let ci = filter_databases_by_default(all, Some("RTLHDB"));
        assert_eq!(ci.len(), 1);
        assert_eq!(ci[0].name, "rtlhdb");
    }
}
