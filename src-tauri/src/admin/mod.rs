use tokio_util::sync::CancellationToken;

use crate::connection::ManagedSession;
use crate::error::{AppError, AppResult, ErrorCategory};
use crate::models::{
    DatabaseEngine, DbUserInfo, ErdDiagramData, ErdTableNode, QueryOptions, ServerMonitorSnapshot,
    ServerProcessItem, TableRef, TableStorageMetric,
};
use crate::query::{escape_sql_literal, quote_ident};

fn val_as_string(val: Option<&serde_json::Value>) -> Option<String> {
    match val {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(other) => Some(other.to_string()),
    }
}

fn val_as_i64(val: Option<&serde_json::Value>) -> Option<i64> {
    match val {
        Some(serde_json::Value::Number(n)) => n.as_i64(),
        Some(serde_json::Value::String(s)) => s.parse::<i64>().ok(),
        _ => None,
    }
}

fn val_as_bool(val: Option<&serde_json::Value>) -> bool {
    match val {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(serde_json::Value::String(s)) => {
            matches!(s.to_uppercase().as_str(), "Y" | "YES" | "TRUE" | "1" | "T")
        }
        _ => false,
    }
}

fn default_opts(database: Option<String>) -> QueryOptions {
    QueryOptions {
        database,
        limit: Some(1000),
        timeout_secs: Some(15),
        confirmed_destructive: false,
        explain: false,
        explain_analyze: false,
    }
}

/// Builds complete Entity-Relationship Diagram metadata from real catalog columns and foreign keys.
pub async fn build_erd_diagram(
    session: &ManagedSession,
    database: Option<String>,
    schema: Option<String>,
) -> AppResult<ErdDiagramData> {
    let objs = session
        .driver_session
        .list_objects(database.as_deref(), schema.as_deref())
        .await?;

    let mut tables = Vec::with_capacity(objs.tables.len());
    let mut relations = Vec::new();

    for t in &objs.tables {
        let tref = TableRef {
            database: t.database.clone().or_else(|| database.clone()),
            schema: t.schema.clone().or_else(|| schema.clone()),
            table: t.name.clone(),
        };
        let structure = session.driver_session.get_table_structure(&tref).await?;
        let mut fks = session.driver_session.get_table_relations(&tref).await?;
        relations.append(&mut fks);

        tables.push(ErdTableNode {
            table: structure.table,
            columns: structure.columns,
            primary_keys: structure.primary_key_columns,
        });
    }

    Ok(ErdDiagramData {
        database,
        schema,
        tables,
        relations,
    })
}

/// Retrieves the SQL DDL source of a View, Function, Procedure, Trigger, or Table.
pub async fn inspect_object_ddl(
    session: &ManagedSession,
    kind: &str,
    database: Option<String>,
    schema: Option<String>,
    object_name: &str,
) -> AppResult<String> {
    let eng = session.profile.engine;
    let opts = default_opts(database.clone());
    let cancel = CancellationToken::new();

    match eng {
        DatabaseEngine::Mssql => return Err(AppError::unsupported("Object DDL inspection / server monitoring / user administration", "SQL Server (planned)")),
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let db_prefix = database
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|d| format!("{}.", quote_ident(d, eng)))
                .unwrap_or_default();
            let fq = format!("{}{}", db_prefix, quote_ident(object_name, eng));
            let show_cmd = match kind.to_lowercase().as_str() {
                "view" => format!("SHOW CREATE VIEW {}", fq),
                "trigger" => format!("SHOW CREATE TRIGGER {}", fq),
                "function" => format!("SHOW CREATE FUNCTION {}", fq),
                "procedure" => format!("SHOW CREATE PROCEDURE {}", fq),
                _ => format!("SHOW CREATE TABLE {}", fq),
            };
            let res = session
                .driver_session
                .execute_query(&show_cmd, &opts, cancel)
                .await?;
            if let Some(first_stmt) = res.first() {
                if let Some(row) = first_stmt.rows.first() {
                    let col_idx = if matches!(kind, "function" | "procedure" | "trigger") {
                        2
                    } else {
                        1
                    };
                    if let Some(ddl) = val_as_string(row.get(col_idx)).or_else(|| val_as_string(row.get(1))) {
                        return Ok(format!("{};\n", ddl));
                    }
                }
            }
            Err(AppError::validation(format!(
                "Could not retrieve DDL definition for {} '{}'.",
                kind, object_name
            )))
        }
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
            let ns = schema.as_deref().filter(|s| !s.is_empty()).unwrap_or("public");
            let sql = match kind.to_lowercase().as_str() {
                "view" | "materialized_view" => format!(
                    "SELECT 'CREATE OR REPLACE VIEW ' || quote_ident({}) || '.' || quote_ident({}) || E' AS\\n' || pg_get_viewdef((quote_ident({}) || '.' || quote_ident({}))::regclass, true) AS ddl",
                    escape_sql_literal(ns),
                    escape_sql_literal(object_name),
                    escape_sql_literal(ns),
                    escape_sql_literal(object_name)
                ),
                "function" | "procedure" => format!(
                    "SELECT pg_get_functiondef(p.oid) AS ddl FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = {} AND p.proname = {} LIMIT 1",
                    escape_sql_literal(ns),
                    escape_sql_literal(object_name)
                ),
                "trigger" => format!(
                    "SELECT pg_get_triggerdef(t.oid, true) AS ddl FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = {} AND t.tgname = {} LIMIT 1",
                    escape_sql_literal(ns),
                    escape_sql_literal(object_name)
                ),
                _ => {
                    return session
                        .driver_session
                        .export_schema(
                            &crate::models::ExportScope {
                                database,
                                schema: Some(ns.to_string()),
                                tables: vec![object_name.to_string()],
                            },
                            &crate::models::SchemaExportOptions {
                                include_structure: true,
                                include_data: false,
                                include_drop_table: false,
                                max_rows_per_table: None,
                            },
                        )
                        .await;
                }
            };
            let res = session
                .driver_session
                .execute_query(&sql, &opts, cancel)
                .await?;
            if let Some(ddl) = res
                .first()
                .and_then(|s| s.rows.first())
                .and_then(|r| val_as_string(r.first()))
            {
                return Ok(if ddl.trim_end().ends_with(';') {
                    ddl
                } else {
                    format!("{};\n", ddl)
                });
            }
            Err(AppError::validation(format!(
                "Could not retrieve PostgreSQL definition for {} '{}'.",
                kind, object_name
            )))
        }
        DatabaseEngine::Sqlite => {
            let sql = format!(
                "SELECT sql FROM sqlite_master WHERE name = {} LIMIT 1",
                escape_sql_literal(object_name)
            );
            let res = session
                .driver_session
                .execute_query(&sql, &opts, cancel)
                .await?;
            if let Some(ddl) = res
                .first()
                .and_then(|s| s.rows.first())
                .and_then(|r| val_as_string(r.first()))
            {
                return Ok(format!("{};\n", ddl));
            }
            Err(AppError::validation(format!(
                "Object '{}' has no SQL definition in sqlite_master.",
                object_name
            )))
        }
    }
}

/// Collects server uptime, active queries/processes, and per-table storage metrics on demand.
pub async fn collect_server_monitor(
    session: &ManagedSession,
    database: Option<String>,
) -> AppResult<ServerMonitorSnapshot> {
    let eng = session.profile.engine;
    let info = session.driver_session.get_server_info().await?;
    let opts = default_opts(database.clone());
    let mut notes = Vec::new();

    match eng {
        DatabaseEngine::Mssql => return Err(AppError::unsupported("Object DDL inspection / server monitoring / user administration", "SQL Server (planned)")),
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let mut uptime_secs = None;
            if let Ok(up_res) = session
                .driver_session
                .execute_query(
                    "SHOW GLOBAL STATUS LIKE 'Uptime'",
                    &opts,
                    CancellationToken::new(),
                )
                .await
            {
                uptime_secs = up_res
                    .first()
                    .and_then(|s| s.rows.first())
                    .and_then(|r| val_as_i64(r.get(1)));
            }

            let mut processes = Vec::new();
            match session
                .driver_session
                .execute_query(
                    "SHOW FULL PROCESSLIST",
                    &opts,
                    CancellationToken::new(),
                )
                .await
            {
                Ok(proc_res) => {
                    if let Some(stmt) = proc_res.first() {
                        for row in &stmt.rows {
                            if let Some(pid) = val_as_i64(row.first()) {
                                processes.push(ServerProcessItem {
                                    pid,
                                    user: val_as_string(row.get(1)),
                                    host: val_as_string(row.get(2)),
                                    database: val_as_string(row.get(3)),
                                    state: val_as_string(row.get(4)),
                                    duration_secs: val_as_i64(row.get(5)),
                                    sql_text: val_as_string(row.get(7)),
                                });
                            }
                        }
                    }
                }
                Err(e) => {
                    notes.push(format!(
                        "Process list restricted (PROCESS privilege may be required): {}",
                        e.message
                    ));
                }
            }

            let mut table_metrics = Vec::new();
            let mut total_db_bytes: i64 = 0;
            if let Some(ref db) = database.as_deref().filter(|s| !s.is_empty()) {
                let size_sql = format!(
                    r#"
                    SELECT
                        TABLE_NAME,
                        CAST(TABLE_ROWS AS SIGNED),
                        CAST(COALESCE(DATA_LENGTH, 0) AS SIGNED),
                        CAST(COALESCE(INDEX_LENGTH, 0) AS SIGNED),
                        CAST(COALESCE(DATA_LENGTH, 0) + COALESCE(INDEX_LENGTH, 0) AS SIGNED) AS total_b
                    FROM information_schema.TABLES
                    WHERE TABLE_SCHEMA = {} AND TABLE_TYPE = 'BASE TABLE'
                    ORDER BY total_b DESC
                    LIMIT 100
                    "#,
                    escape_sql_literal(db)
                );
                if let Ok(m_res) = session
                    .driver_session
                    .execute_query(&size_sql, &opts, CancellationToken::new())
                    .await
                {
                    if let Some(stmt) = m_res.first() {
                        for r in &stmt.rows {
                            let total = val_as_i64(r.get(4));
                            total_db_bytes += total.unwrap_or(0);
                            table_metrics.push(TableStorageMetric {
                                table_name: val_as_string(r.first()).unwrap_or_default(),
                                row_estimate: val_as_i64(r.get(1)),
                                data_bytes: val_as_i64(r.get(2)),
                                index_bytes: val_as_i64(r.get(3)),
                                total_bytes: total,
                            });
                        }
                    }
                }
            }

            Ok(ServerMonitorSnapshot {
                engine: eng,
                server_version: info.version,
                uptime_secs,
                active_connections: processes.len(),
                total_database_bytes: Some(total_db_bytes),
                processes,
                table_metrics,
                notes,
            })
        }
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
            let mut uptime_secs = None;
            if let Ok(up_res) = session
                .driver_session
                .execute_query(
                    "SELECT EXTRACT(EPOCH FROM (now() - pg_postmaster_start_time()))::bigint",
                    &opts,
                    CancellationToken::new(),
                )
                .await
            {
                uptime_secs = up_res
                    .first()
                    .and_then(|s| s.rows.first())
                    .and_then(|r| val_as_i64(r.first()));
            }

            let mut processes = Vec::new();
            if let Ok(proc_res) = session
                .driver_session
                .execute_query(
                    r#"
                    SELECT
                        pid::bigint,
                        usename,
                        COALESCE(client_addr::text, 'local'),
                        datname,
                        state,
                        COALESCE(EXTRACT(EPOCH FROM (now() - query_start))::bigint, 0),
                        query
                    FROM pg_stat_activity
                    WHERE pid <> pg_backend_pid()
                    ORDER BY state ASC, pid ASC
                    "#,
                    &opts,
                    CancellationToken::new(),
                )
                .await
            {
                if let Some(stmt) = proc_res.first() {
                    for r in &stmt.rows {
                        if let Some(pid) = val_as_i64(r.first()) {
                            processes.push(ServerProcessItem {
                                pid,
                                user: val_as_string(r.get(1)),
                                host: val_as_string(r.get(2)),
                                database: val_as_string(r.get(3)),
                                state: val_as_string(r.get(4)),
                                duration_secs: val_as_i64(r.get(5)),
                                sql_text: val_as_string(r.get(6)),
                            });
                        }
                    }
                }
            }

            let mut table_metrics = Vec::new();
            let mut total_db_bytes: i64 = 0;
            if let Ok(m_res) = session
                .driver_session
                .execute_query(
                    r#"
                    SELECT
                        c.relname,
                        c.reltuples::bigint,
                        pg_relation_size(c.oid)::bigint,
                        pg_indexes_size(c.oid)::bigint,
                        pg_total_relation_size(c.oid)::bigint AS total_b
                    FROM pg_class c
                    JOIN pg_namespace n ON n.oid = c.relnamespace
                    WHERE c.relkind = 'r' AND n.nspname NOT IN ('pg_catalog', 'information_schema')
                    ORDER BY total_b DESC
                    LIMIT 100
                    "#,
                    &opts,
                    CancellationToken::new(),
                )
                .await
            {
                if let Some(stmt) = m_res.first() {
                    for r in &stmt.rows {
                        let total = val_as_i64(r.get(4));
                        total_db_bytes += total.unwrap_or(0);
                        table_metrics.push(TableStorageMetric {
                            table_name: val_as_string(r.first()).unwrap_or_default(),
                            row_estimate: val_as_i64(r.get(1)).map(|v| v.max(0)),
                            data_bytes: val_as_i64(r.get(2)),
                            index_bytes: val_as_i64(r.get(3)),
                            total_bytes: total,
                        });
                    }
                }
            }

            Ok(ServerMonitorSnapshot {
                engine: eng,
                server_version: info.version,
                uptime_secs,
                active_connections: processes.len() + 1,
                total_database_bytes: Some(total_db_bytes),
                processes,
                table_metrics,
                notes,
            })
        }
        DatabaseEngine::Sqlite => {
            let dbs = session.driver_session.list_databases().await?;
            let total_bytes = dbs.first().and_then(|d| d.size_bytes);
            let objs = session.driver_session.list_objects(None, None).await?;
            let mut table_metrics = Vec::new();

            for tbl in objs.tables.iter().take(50) {
                let cnt_sql = format!(
                    "SELECT COUNT(*) FROM {}",
                    quote_ident(&tbl.name, DatabaseEngine::Sqlite)
                );
                let row_est = session
                    .driver_session
                    .execute_query(&cnt_sql, &opts, CancellationToken::new())
                    .await
                    .ok()
                    .and_then(|r| {
                        r.first()
                            .and_then(|s| s.rows.first())
                            .and_then(|row| val_as_i64(row.first()))
                    });
                table_metrics.push(TableStorageMetric {
                    table_name: tbl.name.clone(),
                    row_estimate: row_est,
                    data_bytes: None,
                    index_bytes: None,
                    total_bytes: None,
                });
            }

            notes.push(
                "SQLite is an embedded file engine and does not run background network processes."
                    .into(),
            );

            Ok(ServerMonitorSnapshot {
                engine: eng,
                server_version: info.version,
                uptime_secs: None,
                active_connections: 1,
                total_database_bytes: total_bytes,
                processes: Vec::new(),
                table_metrics,
                notes,
            })
        }
    }
}

pub async fn kill_server_process(
    session: &ManagedSession,
    pid: i64,
    query_only: bool,
) -> AppResult<()> {
    if session.profile.read_only {
        return Err(AppError::new(
            ErrorCategory::ReadOnlyViolation,
            "Cannot terminate server processes while connection is in Read-Only mode.",
        ));
    }
    let opts = default_opts(None);
    let cancel = CancellationToken::new();

    match session.profile.engine {
        DatabaseEngine::Mssql => return Err(AppError::unsupported("Object DDL inspection / server monitoring / user administration", "SQL Server (planned)")),
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let sql = if query_only {
                format!("KILL QUERY {}", pid)
            } else {
                format!("KILL {}", pid)
            };
            session
                .driver_session
                .execute_query(&sql, &opts, cancel)
                .await?;
            Ok(())
        }
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
            let sql = if query_only {
                format!("SELECT pg_cancel_backend({})", pid)
            } else {
                format!("SELECT pg_terminate_backend({})", pid)
            };
            session
                .driver_session
                .execute_query(&sql, &opts, cancel)
                .await?;
            Ok(())
        }
        DatabaseEngine::Sqlite => Err(AppError::unsupported("KILL process", "SQLite")),
    }
}

/// Lists database users/roles WITHOUT ever querying or exposing stored password hashes (Spec Section 14).
pub async fn list_database_users(session: &ManagedSession) -> AppResult<Vec<DbUserInfo>> {
    let opts = default_opts(None);
    let cancel = CancellationToken::new();

    match session.profile.engine {
        DatabaseEngine::Mssql => {
            let res = session
                .driver_session
                .execute_query(
                    "SELECT name, type_desc, CASE WHEN name IN ('dbo', 'sa') THEN 1 ELSE 0 END AS is_su \
                     FROM sys.database_principals \
                     WHERE type IN ('S', 'U', 'G', 'R') AND name NOT LIKE '##%' \
                     ORDER BY name ASC",
                    &opts,
                    cancel,
                )
                .await?;
            let mut out = Vec::new();
            if let Some(first) = res.first() {
                for r in &first.rows {
                    let type_desc = val_as_string(r.get(1)).unwrap_or_default();
                    out.push(DbUserInfo {
                        name: val_as_string(r.first()).unwrap_or_default(),
                        host: Some(type_desc.clone()),
                        is_superuser: val_as_bool(r.get(2)),
                        can_login: !type_desc.eq_ignore_ascii_case("DATABASE_ROLE"),
                        account_locked: false,
                    });
                }
            }
            Ok(out)
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let res = session
                .driver_session
                .execute_query(
                    "SELECT User, Host, Super_priv, account_locked FROM mysql.user ORDER BY User ASC, Host ASC",
                    &opts,
                    cancel,
                )
                .await;

            match res {
                Ok(stmts) => {
                    let mut out = Vec::new();
                    if let Some(first) = stmts.first() {
                        for r in &first.rows {
                            out.push(DbUserInfo {
                                name: val_as_string(r.first()).unwrap_or_default(),
                                host: val_as_string(r.get(1)),
                                is_superuser: val_as_bool(r.get(2)),
                                can_login: !val_as_bool(r.get(3)),
                                account_locked: val_as_bool(r.get(3)),
                            });
                        }
                    }
                    Ok(out)
                }
                Err(_) => {
                    // Fallback for non-admin accounts lacking SELECT on mysql.user
                    let fallback = session
                        .driver_session
                        .execute_query(
                            "SELECT SUBSTRING_INDEX(CURRENT_USER(), '@', 1), SUBSTRING_INDEX(CURRENT_USER(), '@', -1)",
                            &opts,
                            CancellationToken::new(),
                        )
                        .await?;
                    let mut out = Vec::new();
                    if let Some(row) = fallback.first().and_then(|s| s.rows.first()) {
                        out.push(DbUserInfo {
                            name: val_as_string(row.first()).unwrap_or_else(|| "current_user".into()),
                            host: val_as_string(row.get(1)),
                            is_superuser: false,
                            can_login: true,
                            account_locked: false,
                        });
                    }
                    Ok(out)
                }
            }
        }
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
            let res = session
                .driver_session
                .execute_query(
                    "SELECT rolname, rolsuper, rolcanlogin FROM pg_catalog.pg_roles WHERE rolname NOT LIKE 'pg_%' ORDER BY rolname ASC",
                    &opts,
                    cancel,
                )
                .await?;
            let mut out = Vec::new();
            if let Some(first) = res.first() {
                for r in &first.rows {
                    out.push(DbUserInfo {
                        name: val_as_string(r.first()).unwrap_or_default(),
                        host: None,
                        is_superuser: val_as_bool(r.get(1)),
                        can_login: val_as_bool(r.get(2)),
                        account_locked: false,
                    });
                }
            }
            Ok(out)
        }
        DatabaseEngine::Sqlite => Err(AppError::unsupported(
            "User & Role management",
            "SQLite (file-based database has no server users/roles)",
        )),
    }
}

pub async fn list_user_grants(
    session: &ManagedSession,
    username: &str,
    host: Option<&str>,
) -> AppResult<Vec<String>> {
    let opts = default_opts(None);
    let cancel = CancellationToken::new();

    match session.profile.engine {
        DatabaseEngine::Mssql => {
            let sql = format!(
                "SELECT perm.state_desc + ' ' + perm.permission_name + \
                 COALESCE(' ON ' + OBJECT_NAME(perm.major_id), '') \
                 FROM sys.database_permissions perm \
                 JOIN sys.database_principals prin ON perm.grantee_principal_id = prin.principal_id \
                 WHERE prin.name = {} \
                 ORDER BY perm.permission_name",
                escape_sql_literal(username.trim())
            );
            let res = session
                .driver_session
                .execute_query(&sql, &opts, cancel)
                .await?;
            let mut grants = Vec::new();
            if let Some(stmt) = res.first() {
                for r in &stmt.rows {
                    if let Some(g) = val_as_string(r.first()) {
                        grants.push(g);
                    }
                }
            }
            Ok(grants)
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let h = host.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("%");
            let sql = format!(
                "SHOW GRANTS FOR {}@{}",
                escape_sql_literal(username.trim()),
                escape_sql_literal(h)
            );
            let res = session
                .driver_session
                .execute_query(&sql, &opts, cancel)
                .await?;
            let mut grants = Vec::new();
            if let Some(stmt) = res.first() {
                for r in &stmt.rows {
                    if let Some(g) = val_as_string(r.first()) {
                        grants.push(g);
                    }
                }
            }
            Ok(grants)
        }
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
            let sql = format!(
                r#"
                SELECT privilege_type || ' ON ' || table_schema || '.' || table_name
                FROM information_schema.role_table_grants
                WHERE grantee = {}
                ORDER BY table_schema, table_name, privilege_type
                LIMIT 250
                "#,
                escape_sql_literal(username.trim())
            );
            let res = session
                .driver_session
                .execute_query(&sql, &opts, cancel)
                .await?;
            let mut grants = Vec::new();
            if let Some(stmt) = res.first() {
                for r in &stmt.rows {
                    if let Some(g) = val_as_string(r.first()) {
                        grants.push(format!("GRANT {}", g));
                    }
                }
            }
            Ok(grants)
        }
        DatabaseEngine::Sqlite => Err(AppError::unsupported("SHOW GRANTS", "SQLite")),
    }
}
