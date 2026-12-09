use std::io::{Read, Write};
use std::process::Stdio;
use std::time::Instant;

use base64::Engine;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::connection::ManagedSession;
use crate::error::{AppError, AppResult, ErrorCategory};
use crate::models::{
    BackupRequest, BackupResult, DatabaseEngine, ExportScope, NativeToolStatus, QueryOptions,
    RestoreRequest, RestoreResult, SchemaExportOptions,
};
use crate::query::split_sql_statements;
use crate::security::{CredentialVault, SecretKind, validate_safe_file_path};

/// Resolves a native CLI binary by checking PATH first, then standard Windows install directories.
async fn resolve_native_tool(bin: &str) -> Option<(String, String)> {
    let mut candidates: Vec<String> = vec![bin.to_string()];

    #[cfg(target_os = "windows")]
    {
        let exe = format!("{}.exe", bin);
        let program_dirs = [
            std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into()),
            std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into()),
        ];
        for pf in &program_dirs {
            let base = std::path::Path::new(pf);
            if matches!(bin, "pg_dump" | "pg_restore" | "psql") {
                if let Ok(entries) = std::fs::read_dir(base.join("PostgreSQL")) {
                    let mut vers: Vec<_> = entries.filter_map(|e| e.ok()).collect();
                    // Prefer newest PostgreSQL version first
                    vers.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
                    for entry in vers {
                        let p = entry.path().join("bin").join(&exe);
                        if p.is_file() {
                            candidates.push(p.to_string_lossy().to_string());
                        }
                    }
                }
            } else if matches!(bin, "mysqldump" | "mysql") {
                for vendor in ["MySQL", "MariaDB"] {
                    if let Ok(entries) = std::fs::read_dir(base.join(vendor)) {
                        for entry in entries.filter_map(|e| e.ok()) {
                            let p = entry.path().join("bin").join(&exe);
                            if p.is_file() {
                                candidates.push(p.to_string_lossy().to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    for candidate in candidates {
        let check = Command::new(&candidate)
            .arg("--version")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await;

        if let Ok(out) = check {
            if out.status.success() {
                let ver = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                return Some((candidate, ver));
            }
        }
    }

    None
}

/// Detects installed official CLI backup/restore utilities on the host OS (Spec Section 10).
pub async fn detect_native_tools() -> Vec<NativeToolStatus> {
    let candidates = ["mysqldump", "mysql", "pg_dump", "pg_restore", "psql"];
    let mut results = Vec::with_capacity(candidates.len());

    for bin in candidates {
        match resolve_native_tool(bin).await {
            Some((path, ver)) => {
                results.push(NativeToolStatus {
                    name: bin.to_string(),
                    available: true,
                    version: Some(ver),
                    binary_path: Some(path),
                });
            }
            None => {
                results.push(NativeToolStatus {
                    name: bin.to_string(),
                    available: false,
                    version: None,
                    binary_path: None,
                });
            }
        }
    }

    results
}

/// Runs a database backup using either official native CLI utilities (`mysqldump` / `pg_dump`)
/// when requested and available, or the built-in driver SQL dump engine, reporting honest
/// snapshot consistency guarantees per Spec Section 10.
pub async fn run_backup(
    session: &ManagedSession,
    req: &BackupRequest,
    vault: &CredentialVault,
) -> AppResult<BackupResult> {
    let start = Instant::now();
    let engine = session.profile.engine;
    let db_name = req
        .database
        .clone()
        .or_else(|| session.profile.default_database.clone())
        .unwrap_or_default();

    let effective_host = if session.ssh_tunnel.is_some() {
        "127.0.0.1".to_string()
    } else {
        session.profile.host.clone()
    };
    let effective_port = session
        .ssh_tunnel
        .as_ref()
        .map(|t| t.local_port)
        .unwrap_or(session.profile.port);

    let db_password = vault.get_secret(&session.profile.id, SecretKind::DbPassword)?;

    let mysqldump_bin = if matches!(engine, DatabaseEngine::Mysql | DatabaseEngine::Mariadb)
        && req.prefer_native_cli
        && !db_name.is_empty()
    {
        resolve_native_tool("mysqldump").await.map(|(p, _)| p)
    } else {
        None
    };
    let pg_dump_bin = if engine == DatabaseEngine::Postgres
        && req.prefer_native_cli
        && !db_name.is_empty()
    {
        resolve_native_tool("pg_dump").await.map(|(p, _)| p)
    } else {
        None
    };

    let (raw_dump, method_used, consistency_note) = match (engine, mysqldump_bin, pg_dump_bin) {
        (DatabaseEngine::Mysql | DatabaseEngine::Mariadb, Some(bin), _) => {
            let mut cmd = Command::new(&bin);
            cmd.arg("-h")
                .arg(&effective_host)
                .arg("-P")
                .arg(effective_port.to_string())
                .arg("-u")
                .arg(&session.profile.username)
                .arg("--single-transaction")
                .arg("--routines")
                .arg("--triggers");

            if !req.include_data {
                cmd.arg("--no-data");
            }
            if !req.include_structure {
                cmd.arg("--no-create-info");
            }
            cmd.arg(&db_name);
            for t in &req.tables {
                cmd.arg(t);
            }
            if let Some(ref pwd) = db_password {
                cmd.env("MYSQL_PWD", pwd);
            }

            let out = cmd.output().await.map_err(|e| {
                AppError::new(
                    ErrorCategory::ImportExportError,
                    "Failed to launch mysqldump utility.",
                )
                .with_detail(e.to_string())
            })?;

            if !out.status.success() {
                let err_txt = String::from_utf8_lossy(&out.stderr).to_string();
                return Err(AppError::new(
                    ErrorCategory::ImportExportError,
                    "mysqldump exited with an error.",
                )
                .with_detail(err_txt));
            }

            (
                out.stdout,
                "Native CLI (mysqldump --single-transaction)".to_string(),
                "Consistent InnoDB point-in-time snapshot via --single-transaction.".to_string(),
            )
        }
        (DatabaseEngine::Postgres, _, Some(bin)) => {
            let mut cmd = Command::new(&bin);
            cmd.arg("-h")
                .arg(&effective_host)
                .arg("-p")
                .arg(effective_port.to_string())
                .arg("-U")
                .arg(&session.profile.username)
                .arg("--no-password");

            if !req.include_data {
                cmd.arg("--schema-only");
            }
            if !req.include_structure {
                cmd.arg("--data-only");
            }
            if let Some(ref sch) = req.schema.as_deref().filter(|s| !s.is_empty()) {
                cmd.arg("-n").arg(sch);
            }
            for t in &req.tables {
                cmd.arg("-t").arg(t);
            }
            cmd.arg(&db_name);

            if let Some(ref pwd) = db_password {
                cmd.env("PGPASSWORD", pwd);
            }

            let out = cmd.output().await.map_err(|e| {
                AppError::new(
                    ErrorCategory::ImportExportError,
                    "Failed to launch pg_dump utility.",
                )
                .with_detail(e.to_string())
            })?;

            if !out.status.success() {
                let err_txt = String::from_utf8_lossy(&out.stderr).to_string();
                return Err(AppError::new(
                    ErrorCategory::ImportExportError,
                    "pg_dump exited with an error.",
                )
                .with_detail(err_txt));
            }

            (
                out.stdout,
                "Native CLI (pg_dump)".to_string(),
                "Transactionally consistent PostgreSQL MVCC snapshot via pg_dump.".to_string(),
            )
        }
        _ => {
            // Built-in Rust driver SQL dump fallback (works without external CLI tools)
            let sql = session
                .driver_session
                .export_schema(
                    &ExportScope {
                        database: req.database.clone(),
                        schema: req.schema.clone(),
                        tables: req.tables.clone(),
                    },
                    &SchemaExportOptions {
                        include_structure: req.include_structure,
                        include_data: req.include_data,
                        include_drop_table: false,
                        max_rows_per_table: None,
                    },
                )
                .await?;

            let note = if engine == DatabaseEngine::Sqlite {
                "Generated from local SQLite file via built-in SQL dump.".to_string()
            } else {
                "Generated table-by-table via built-in driver (install mysqldump/pg_dump for cross-table MVCC snapshot consistency).".to_string()
            };

            (
                sql.into_bytes(),
                "Built-in Rust SQL Dump Engine".to_string(),
                note,
            )
        }
    };

    let base_name = if db_name.is_empty() {
        format!("{}_backup", engine.as_str())
    } else {
        format!("{}_backup", db_name)
    };

    let (final_bytes, suggested_file_name) = if req.compress_gzip {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw_dump)
            .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
        let gz = enc
            .finish()
            .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
        (gz, format!("{}.sql.gz", base_name))
    } else {
        (raw_dump, format!("{}.sql", base_name))
    };

    let size_bytes = final_bytes.len();
    if let Some(ref out_path) = req
        .output_file_path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let safe = validate_safe_file_path(out_path)?;
        tokio::fs::write(&safe, &final_bytes)
            .await
            .map_err(|e| AppError::new(ErrorCategory::FileAccessError, e.to_string()))?;

        return Ok(BackupResult {
            method_used,
            consistency_note,
            suggested_file_name,
            saved_file_path: Some(safe.to_string_lossy().to_string()),
            download_base64: None,
            size_bytes,
            duration_ms: start.elapsed().as_millis() as u64,
        });
    }

    let b64 = base64::engine::general_purpose::STANDARD.encode(&final_bytes);
    Ok(BackupResult {
        method_used,
        consistency_note,
        suggested_file_name,
        saved_file_path: None,
        download_base64: Some(b64),
        size_bytes,
        duration_ms: start.elapsed().as_millis() as u64,
    })
}

/// Restores a `.sql` or `.sql.gz` dump into the target database after validating Read-Only and overwrite confirmation.
pub async fn run_restore(
    session: &ManagedSession,
    req: &RestoreRequest,
    vault: &CredentialVault,
) -> AppResult<RestoreResult> {
    if session.profile.read_only {
        return Err(AppError::new(
            ErrorCategory::ReadOnlyViolation,
            "Cannot restore a backup while connection is in Read-Only mode.",
        ));
    }
    if !req.confirmed_overwrite {
        return Err(AppError::validation(
            "Explicit overwrite confirmation is required before running database restore.",
        ));
    }

    let start = Instant::now();
    let raw_bytes = if let Some(ref sql) = req.raw_sql {
        sql.as_bytes().to_vec()
    } else if let Some(ref b64) = req.content_base64.as_deref().filter(|s| !s.is_empty()) {
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?
    } else if let Some(ref path) = req.file_path.as_deref().filter(|s| !s.trim().is_empty()) {
        let safe = validate_safe_file_path(path)?;
        tokio::fs::read(&safe)
            .await
            .map_err(|e| AppError::new(ErrorCategory::FileAccessError, e.to_string()))?
    } else {
        return Err(AppError::validation("Select a SQL backup file to restore."));
    };

    let sql_bytes = if req.is_gzipped
        || req
            .file_path
            .as_deref()
            .map(|p| p.to_lowercase().ends_with(".gz"))
            .unwrap_or(false)
    {
        let mut decoder = GzDecoder::new(&raw_bytes[..]);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
        out
    } else {
        raw_bytes
    };

    let engine = session.profile.engine;
    let target_db = req
        .target_database
        .clone()
        .or_else(|| session.profile.default_database.clone())
        .unwrap_or_default();

    let effective_host = if session.ssh_tunnel.is_some() {
        "127.0.0.1".to_string()
    } else {
        session.profile.host.clone()
    };
    let effective_port = session
        .ssh_tunnel
        .as_ref()
        .map(|t| t.local_port)
        .unwrap_or(session.profile.port);

    let db_password = vault.get_secret(&session.profile.id, SecretKind::DbPassword)?;

    // Option 1: Native CLI restore when requested and available
    if req.prefer_native_cli && !target_db.is_empty() {
        if matches!(engine, DatabaseEngine::Mysql | DatabaseEngine::Mariadb) {
            if let Some((mysql_bin, _)) = resolve_native_tool("mysql").await {
                let mut cmd = Command::new(&mysql_bin);
            cmd.arg("-h")
                .arg(&effective_host)
                .arg("-P")
                .arg(effective_port.to_string())
                .arg("-u")
                .arg(&session.profile.username)
                .arg(&target_db)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            if let Some(ref pwd) = db_password {
                cmd.env("MYSQL_PWD", pwd);
            }

            let mut child = cmd
                .spawn()
                .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(&sql_bytes)
                    .await
                    .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
            }
            let out = child
                .wait_with_output()
                .await
                .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
            if !out.status.success() {
                return Err(AppError::new(
                    ErrorCategory::ImportExportError,
                    "mysql restore failed.",
                )
                .with_detail(String::from_utf8_lossy(&out.stderr).to_string()));
            }
                let stmt_est = String::from_utf8_lossy(&sql_bytes).matches(';').count();
                return Ok(RestoreResult {
                    method_used: "Native CLI (mysql)".to_string(),
                    statements_executed: stmt_est.max(1),
                    duration_ms: start.elapsed().as_millis() as u64,
                    warnings: Vec::new(),
                });
            }
        }

        if engine == DatabaseEngine::Postgres {
            if let Some((psql_bin, _)) = resolve_native_tool("psql").await {
                let mut cmd = Command::new(&psql_bin);
            cmd.arg("-h")
                .arg(&effective_host)
                .arg("-p")
                .arg(effective_port.to_string())
                .arg("-U")
                .arg(&session.profile.username)
                .arg("-d")
                .arg(&target_db)
                .arg("-v")
                .arg("ON_ERROR_STOP=1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            if let Some(ref pwd) = db_password {
                cmd.env("PGPASSWORD", pwd);
            }

            let mut child = cmd
                .spawn()
                .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(&sql_bytes)
                    .await
                    .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
            }
            let out = child
                .wait_with_output()
                .await
                .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
            if !out.status.success() {
                return Err(AppError::new(
                    ErrorCategory::ImportExportError,
                    "psql restore failed.",
                )
                .with_detail(String::from_utf8_lossy(&out.stderr).to_string()));
            }
                let stmt_est = String::from_utf8_lossy(&sql_bytes).matches(';').count();
                return Ok(RestoreResult {
                    method_used: "Native CLI (psql)".to_string(),
                    statements_executed: stmt_est.max(1),
                    duration_ms: start.elapsed().as_millis() as u64,
                    warnings: Vec::new(),
                });
            }
        }
    }

    // Option 2: Built-in dynamic statement-by-statement SQL Restore Engine
    let script = String::from_utf8_lossy(&sql_bytes);
    let stmts = split_sql_statements(&script);
    let target_db_opt = if target_db.is_empty() {
        None
    } else {
        Some(target_db)
    };
    let opts = QueryOptions {
        database: target_db_opt.clone(),
        limit: None,
        timeout_secs: Some(300),
        confirmed_destructive: true,
        explain: false,
        explain_analyze: false,
    };

    let (executed, _skipped, errors, notices) =
        crate::import_export::execute_resilient_sql_statements(
            session,
            &stmts,
            &opts,
            target_db_opt.as_deref(),
            None,
            true,
            true,
            false,
            false,
            None,
            None,
            tokio_util::sync::CancellationToken::new(),
        )
        .await;

    let mut warnings = Vec::new();
    for n in notices {
        let mut line = format!("[Info Data] {}", n.message);
        if let Some(detail) = n.detail {
            line.push_str(&format!(" ({})", detail));
        }
        warnings.push(line);
    }
    for err in errors.into_iter().take(25) {
        warnings.push(format!("Statement #{}: {}", err.row_number, err.reason));
    }

    Ok(RestoreResult {
        method_used: "Built-in Rust SQL Restore Engine (Dynamic)".to_string(),
        statements_executed: executed,
        duration_ms: start.elapsed().as_millis() as u64,
        warnings,
    })
}
