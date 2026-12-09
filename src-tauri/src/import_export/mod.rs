pub mod xlsx;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Write};
use std::sync::Mutex;
use std::time::Instant;

use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use tokio_util::sync::CancellationToken;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::connection::ManagedSession;
use crate::ddl::generate_create_table_ddl;
use crate::error::{AppError, AppResult, ErrorCategory};
use crate::models::{
    ColumnDraft, ColumnInfo, CreateTableSpec, DataPreviewRequest, DatabaseEngine, ExportScope,
    ImportColumnMapping, ImportDataNotice, ImportExecuteRequest, ImportExecutionReport,
    ImportPreviewRequest, ImportPreviewResponse, ImportProgressSnapshot, ImportRowError,
    ImportTableProgress, QueryOptions, RichExportRequest, RichExportResult, SchemaExportOptions,
    TableRef,
};
use crate::query::{
    json_value_to_sql_literal, qualified_table_name, quote_ident, split_sql_statements,
};
use crate::security::validate_safe_file_path;

use self::xlsx::{read_xlsx_bytes, write_xlsx_bytes};

const MAX_IMPORT_BYTES: usize = 50 * 1024 * 1024; // 50 MB memory safety guard per Spec Section 16

async fn resolve_source_bytes(req: &ImportPreviewRequest) -> AppResult<Vec<u8>> {
    if let Some(ref raw) = req.raw_text {
        return Ok(raw.as_bytes().to_vec());
    }
    if let Some(ref b64) = req.content_base64.as_deref().filter(|s| !s.is_empty()) {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| {
                AppError::new(
                    ErrorCategory::ImportExportError,
                    "Failed to decode uploaded file content.",
                )
                .with_detail(e.to_string())
            })?;
        if decoded.len() > MAX_IMPORT_BYTES {
            return Err(AppError::validation("Import file exceeds 50 MB safety limit."));
        }
        return Ok(decoded);
    }
    if let Some(ref path) = req.file_path.as_deref().filter(|s| !s.trim().is_empty()) {
        let safe = validate_safe_file_path(path)?;
        let meta = tokio::fs::metadata(&safe).await.map_err(|e| {
            AppError::new(
                ErrorCategory::FileAccessError,
                format!("Cannot access file '{}'.", safe.display()),
            )
            .with_detail(e.to_string())
        })?;
        if meta.len() as usize > MAX_IMPORT_BYTES {
            return Err(AppError::validation("Import file exceeds 50 MB safety limit."));
        }
        return tokio::fs::read(&safe).await.map_err(|e| {
            AppError::new(ErrorCategory::FileAccessError, e.to_string())
        });
    }
    Err(AppError::validation(
        "Provide a file or pasted content to import.",
    ))
}

fn auto_detect_delimiter(sample_text: &str) -> u8 {
    let first_line = sample_text.lines().next().unwrap_or("");
    let candidates = [b',', b'\t', b';', b'|'];
    candidates
        .into_iter()
        .max_by_key(|&c| first_line.bytes().filter(|&b| b == c).count())
        .unwrap_or(b',')
}

/// Parses CSV, TSV, XLSX, JSON, or SQL input into column headers + typed rows.
pub async fn parse_dataset(
    req: &ImportPreviewRequest,
) -> AppResult<(String, String, bool, Vec<String>, Vec<Vec<serde_json::Value>>)> {
    let bytes = resolve_source_bytes(req).await?;
    let fmt = req.format.trim().to_lowercase();
    let has_header = req.has_header.unwrap_or(true);

    match fmt.as_str() {
        "xlsx" => {
            let mut all_rows = read_xlsx_bytes(&bytes)?;
            if all_rows.is_empty() {
                return Ok(("xlsx".into(), ",".into(), has_header, Vec::new(), Vec::new()));
            }
            let headers = if has_header {
                let first = all_rows.remove(0);
                first
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| match v {
                        serde_json::Value::String(s) if !s.trim().is_empty() => s,
                        other if !other.is_null() => other.to_string(),
                        _ => format!("col_{}", i + 1),
                    })
                    .collect()
            } else {
                let width = all_rows.first().map(|r| r.len()).unwrap_or(0);
                (1..=width).map(|i| format!("col_{}", i)).collect()
            };
            Ok(("xlsx".into(), ",".into(), has_header, headers, all_rows))
        }
        "json" => {
            let text = String::from_utf8_lossy(&bytes);
            let parsed: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
                AppError::new(
                    ErrorCategory::ImportExportError,
                    "Invalid JSON document (expected an array of objects).",
                )
                .with_detail(e.to_string())
            })?;

            let arr = parsed.as_array().ok_or_else(|| {
                AppError::validation("JSON import expects a top-level array of row objects `[ {...}, ... ]`.")
            })?;

            let mut col_names: Vec<String> = Vec::new();
            for item in arr.iter().take(50) {
                if let Some(obj) = item.as_object() {
                    for k in obj.keys() {
                        if !col_names.contains(k) {
                            col_names.push(k.clone());
                        }
                    }
                }
            }

            let mut rows = Vec::with_capacity(arr.len());
            for item in arr {
                if let Some(obj) = item.as_object() {
                    let row = col_names
                        .iter()
                        .map(|c| obj.get(c).cloned().unwrap_or(serde_json::Value::Null))
                        .collect();
                    rows.push(row);
                }
            }
            Ok(("json".into(), ",".into(), true, col_names, rows))
        }
        "sql" => {
            let text = String::from_utf8_lossy(&bytes);
            let stmts = split_sql_statements(&text);
            let preview_rows: Vec<Vec<serde_json::Value>> = stmts
                .iter()
                .enumerate()
                .map(|(idx, s)| {
                    vec![
                        serde_json::json!(idx + 1),
                        serde_json::Value::String(s.sql.chars().take(200).collect()),
                    ]
                })
                .collect();
            Ok((
                "sql".into(),
                ";".into(),
                true,
                vec!["statement_no".into(), "sql_statement".into()],
                preview_rows,
            ))
        }
        _ => {
            // CSV / TSV / Delimited text
            let text = String::from_utf8_lossy(&bytes);
            let delim_byte = if fmt == "tsv" {
                b'\t'
            } else if let Some(d) = req.delimiter.as_deref().filter(|s| !s.is_empty()) {
                if d == "\\t" || d == "\t" {
                    b'\t'
                } else {
                    d.as_bytes()[0]
                }
            } else {
                auto_detect_delimiter(&text)
            };

            let mut rdr = csv::ReaderBuilder::new()
                .delimiter(delim_byte)
                .has_headers(has_header)
                .flexible(true)
                .from_reader(text.as_bytes());

            let mut headers: Vec<String> = if has_header {
                rdr.headers()
                    .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?
                    .iter()
                    .enumerate()
                    .map(|(i, h)| {
                        let t = h.trim();
                        if t.is_empty() {
                            format!("col_{}", i + 1)
                        } else {
                            t.to_string()
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };

            let mut rows = Vec::new();
            for rec in rdr.records() {
                let record = rec.map_err(|e| {
                    AppError::new(ErrorCategory::ImportExportError, e.to_string())
                })?;
                if headers.is_empty() {
                    headers = (1..=record.len()).map(|i| format!("col_{}", i)).collect();
                }
                let row: Vec<serde_json::Value> = record
                    .iter()
                    .map(|cell| serde_json::Value::String(cell.to_string()))
                    .collect();
                rows.push(row);
            }

            let delim_label = if delim_byte == b'\t' {
                "\\t".to_string()
            } else {
                (delim_byte as char).to_string()
            };
            Ok((fmt, delim_label, has_header, headers, rows))
        }
    }
}

pub async fn preview_import_source(req: &ImportPreviewRequest) -> AppResult<ImportPreviewResponse> {
    let (detected_format, detected_delimiter, has_header, source_columns, rows) =
        parse_dataset(req).await?;
    let total_rows = rows.len();
    let sample_rows = rows.into_iter().take(25).collect();
    Ok(ImportPreviewResponse {
        detected_format,
        detected_delimiter,
        has_header,
        source_columns,
        sample_rows,
        total_rows,
    })
}

#[derive(Default)]
struct ColumnCoercionStats {
    missing_filled: usize,
    missing_fallback_sample: Option<String>,
    coercion_fallbacks: usize,
    coercion_samples: Vec<String>,
}

fn default_fallback_for_type(target_type: &str) -> (serde_json::Value, &'static str) {
    let t = target_type.to_uppercase();
    if t.contains("INT") || t.contains("SERIAL") {
        (serde_json::Value::Number(0.into()), "0")
    } else if t.contains("FLOAT")
        || t.contains("DOUBLE")
        || t.contains("REAL")
        || t.contains("NUMERIC")
        || t.contains("DECIMAL")
    {
        (
            serde_json::Number::from_f64(0.0)
                .map(serde_json::Value::Number)
                .unwrap_or_else(|| serde_json::Value::Number(0.into())),
            "0",
        )
    } else if t == "BOOL" || t == "BOOLEAN" {
        (serde_json::Value::Bool(false), "false")
    } else if t.contains("DATETIME") || t.contains("TIMESTAMP") {
        (
            serde_json::Value::String("1970-01-01 00:00:00".into()),
            "1970-01-01 00:00:00",
        )
    } else if t == "DATE" {
        (serde_json::Value::String("1970-01-01".into()), "1970-01-01")
    } else if t == "TIME" {
        (serde_json::Value::String("00:00:00".into()), "00:00:00")
    } else if t.contains("JSON") {
        (serde_json::Value::String("{}".into()), "{}")
    } else {
        (serde_json::Value::String(String::new()), "\"\" (empty)")
    }
}

fn coerce_mapped_cell(
    raw: Option<&serde_json::Value>,
    mapping: &ImportColumnMapping,
    col_info: Option<&ColumnInfo>,
    tolerant_mode: bool,
    stats: &mut ColumnCoercionStats,
) -> AppResult<serde_json::Value> {
    let effective_type = col_info
        .map(|c| c.column_type.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(mapping.target_type.as_str());
    let needs_non_null = col_info
        .map(|c| !c.is_nullable && c.default_value.is_none() && !c.is_auto_increment)
        .unwrap_or(false);

    let is_missing_or_null = match raw {
        None => true,
        Some(serde_json::Value::Null) => true,
        Some(serde_json::Value::String(s))
            if (s.trim().is_empty() || s.eq_ignore_ascii_case("NULL")) && mapping.empty_as_null =>
        {
            true
        }
        _ => false,
    };

    if is_missing_or_null {
        if let Some(ref d) = mapping.default_value {
            return Ok(serde_json::Value::String(d.clone()));
        }
        if tolerant_mode && needs_non_null {
            let (fallback_val, label) = default_fallback_for_type(effective_type);
            stats.missing_filled += 1;
            if stats.missing_fallback_sample.is_none() {
                stats.missing_fallback_sample = Some(label.to_string());
            }
            return Ok(fallback_val);
        }
        return Ok(serde_json::Value::Null);
    }

    let val = raw.unwrap();
    match val {
        serde_json::Value::String(s) => {
            let t = effective_type.to_uppercase();
            let trimmed = s.trim();
            if t.contains("INT") && !trimmed.is_empty() {
                if let Ok(n) = trimmed.parse::<i64>() {
                    return Ok(serde_json::Value::Number(n.into()));
                }
                if tolerant_mode {
                    let cleaned: String = trimmed
                        .chars()
                        .filter(|c| c.is_ascii_digit() || *c == '-' || *c == '+')
                        .collect();
                    if let Ok(n) = cleaned.parse::<i64>() {
                        stats.coercion_fallbacks += 1;
                        if stats.coercion_samples.len() < 3 {
                            stats.coercion_samples.push(format!("'{}' -> {}", trimmed, n));
                        }
                        return Ok(serde_json::Value::Number(n.into()));
                    }
                    stats.coercion_fallbacks += 1;
                    if stats.coercion_samples.len() < 3 {
                        stats.coercion_samples.push(format!(
                            "'{}' -> {}",
                            trimmed,
                            if needs_non_null { "0" } else { "NULL" }
                        ));
                    }
                    return Ok(if needs_non_null {
                        serde_json::Value::Number(0.into())
                    } else {
                        serde_json::Value::Null
                    });
                }
                Err(AppError::validation(format!(
                    "Column '{}' expects integer, got '{}'",
                    mapping.target_name, trimmed
                )))
            } else if (t.contains("FLOAT")
                || t.contains("DOUBLE")
                || t.contains("REAL")
                || t.contains("NUMERIC")
                || t.contains("DECIMAL"))
                && !trimmed.is_empty()
            {
                if let Ok(f) = trimmed.parse::<f64>() {
                    return Ok(serde_json::Number::from_f64(f)
                        .map(serde_json::Value::Number)
                        .unwrap_or_else(|| serde_json::Value::String(trimmed.to_string())));
                }
                if tolerant_mode {
                    let cleaned = trimmed.replace(',', "").replace(' ', "");
                    if let Ok(f) = cleaned.parse::<f64>() {
                        stats.coercion_fallbacks += 1;
                        if stats.coercion_samples.len() < 3 {
                            stats.coercion_samples.push(format!("'{}' -> {}", trimmed, f));
                        }
                        return Ok(serde_json::Number::from_f64(f)
                            .map(serde_json::Value::Number)
                            .unwrap_or_else(|| serde_json::Value::Number(0.into())));
                    }
                    stats.coercion_fallbacks += 1;
                    if stats.coercion_samples.len() < 3 {
                        stats.coercion_samples.push(format!(
                            "'{}' -> {}",
                            trimmed,
                            if needs_non_null { "0" } else { "NULL" }
                        ));
                    }
                    return Ok(if needs_non_null {
                        serde_json::Value::Number(0.into())
                    } else {
                        serde_json::Value::Null
                    });
                }
                Err(AppError::validation(format!(
                    "Column '{}' expects number, got '{}'",
                    mapping.target_name, trimmed
                )))
            } else if (t == "BOOL" || t == "BOOLEAN") && !trimmed.is_empty() {
                let b = matches!(
                    trimmed.to_lowercase().as_str(),
                    "true" | "1" | "yes" | "y" | "ya" | "on"
                );
                Ok(serde_json::Value::Bool(b))
            } else {
                Ok(serde_json::Value::String(s.clone()))
            }
        }
        other => Ok(other.clone()),
    }
}

struct ImportSessionState {
    started_tx: bool,
    saved_sql_mode: Option<String>,
    fk_disabled: bool,
}

async fn prepare_import_session(
    session: &ManagedSession,
    engine: DatabaseEngine,
    opts: &QueryOptions,
    disable_fk_checks: bool,
    tolerant_mode: bool,
) -> ImportSessionState {
    let mut state = ImportSessionState {
        started_tx: false,
        saved_sql_mode: None,
        fk_disabled: false,
    };

    if !disable_fk_checks && !tolerant_mode {
        return state;
    }

    match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            if !session.driver_session.in_transaction().await {
                if session.driver_session.begin_transaction().await.is_ok() {
                    state.started_tx = true;
                }
            }
            if disable_fk_checks {
                if session
                    .driver_session
                    .execute_query("SET FOREIGN_KEY_CHECKS = 0", opts, CancellationToken::new())
                    .await
                    .is_ok()
                {
                    state.fk_disabled = true;
                }
            }
            if tolerant_mode {
                if let Ok(res) = session
                    .driver_session
                    .execute_query("SELECT @@SESSION.sql_mode", opts, CancellationToken::new())
                    .await
                {
                    if let Some(mode) = res
                        .first()
                        .and_then(|r| r.rows.first())
                        .and_then(|row| row.first())
                        .and_then(|v| v.as_str())
                    {
                        state.saved_sql_mode = Some(mode.to_string());
                    }
                }
                let _ = session
                    .driver_session
                    .execute_query(
                        "SET SESSION sql_mode = 'NO_AUTO_VALUE_ON_ZERO'",
                        opts,
                        CancellationToken::new(),
                    )
                    .await;
            }
        }
        DatabaseEngine::Sqlite => {
            if disable_fk_checks {
                if session
                    .driver_session
                    .execute_query("PRAGMA foreign_keys = OFF", opts, CancellationToken::new())
                    .await
                    .is_ok()
                {
                    state.fk_disabled = true;
                }
            }
        }
        _ => {}
    }

    state
}

async fn restore_import_session(
    session: &ManagedSession,
    engine: DatabaseEngine,
    opts: &QueryOptions,
    state: &ImportSessionState,
) {
    match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            if state.fk_disabled {
                let _ = session
                    .driver_session
                    .execute_query("SET FOREIGN_KEY_CHECKS = 1", opts, CancellationToken::new())
                    .await;
            }
            if let Some(ref mode) = state.saved_sql_mode {
                let escaped = mode.replace('\'', "''");
                let _ = session
                    .driver_session
                    .execute_query(
                        &format!("SET SESSION sql_mode = '{}'", escaped),
                        opts,
                        CancellationToken::new(),
                    )
                    .await;
            }
            if state.started_tx {
                let _ = session.driver_session.commit_transaction().await;
            }
        }
        DatabaseEngine::Sqlite => {
            if state.fk_disabled {
                let _ = session
                    .driver_session
                    .execute_query("PRAGMA foreign_keys = ON", opts, CancellationToken::new())
                    .await;
            }
        }
        _ => {}
    }
}

fn strip_sql_ident(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(';').trim_end_matches('(').trim();
    let last_part = trimmed.rsplit('.').next().unwrap_or(trimmed);
    last_part
        .trim_matches(|c| c == '`' || c == '"' || c == '[' || c == ']')
        .to_string()
}

fn extract_sql_touched_table(sql: &str) -> Option<String> {
    let tokens: Vec<&str> = sql.split_whitespace().take(8).collect();
    if tokens.len() < 3 {
        return None;
    }
    let t0 = tokens[0].to_uppercase();
    let t1 = tokens[1].to_uppercase();
    match (t0.as_str(), t1.as_str()) {
        ("INSERT", "INTO") | ("REPLACE", "INTO") => Some(strip_sql_ident(tokens[2])),
        ("INSERT", "IGNORE") | ("INSERT", "OR") => {
            let into_pos = tokens.iter().position(|t| t.eq_ignore_ascii_case("INTO"))?;
            tokens.get(into_pos + 1).map(|t| strip_sql_ident(t))
        }
        ("ALTER", "TABLE") => {
            if tokens.get(2).map(|t| t.eq_ignore_ascii_case("ONLY")).unwrap_or(false) {
                tokens.get(3).map(|t| strip_sql_ident(t))
            } else {
                Some(strip_sql_ident(tokens[2]))
            }
        }
        ("CREATE", "TABLE") => {
            if tokens.len() >= 6
                && tokens[2].eq_ignore_ascii_case("IF")
                && tokens[3].eq_ignore_ascii_case("NOT")
                && tokens[4].eq_ignore_ascii_case("EXISTS")
            {
                Some(strip_sql_ident(tokens[5]))
            } else {
                Some(strip_sql_ident(tokens[2]))
            }
        }
        _ => None,
    }
    .filter(|s| !s.is_empty())
}

fn extract_create_table_target(sql: &str) -> Option<String> {
    let tokens: Vec<&str> = sql.split_whitespace().take(8).collect();
    if tokens.len() < 3 {
        return None;
    }
    if !tokens[0].eq_ignore_ascii_case("CREATE") {
        return None;
    }
    let mut idx = 1usize;
    if tokens
        .get(idx)
        .map(|t| t.eq_ignore_ascii_case("TEMP") || t.eq_ignore_ascii_case("TEMPORARY") || t.eq_ignore_ascii_case("UNLOGGED"))
        .unwrap_or(false)
    {
        idx += 1;
    }
    if !tokens.get(idx).map(|t| t.eq_ignore_ascii_case("TABLE")).unwrap_or(false) {
        return None;
    }
    idx += 1;
    if tokens.get(idx).map(|t| t.eq_ignore_ascii_case("IF")).unwrap_or(false)
        && tokens.get(idx + 1).map(|t| t.eq_ignore_ascii_case("NOT")).unwrap_or(false)
        && tokens.get(idx + 2).map(|t| t.eq_ignore_ascii_case("EXISTS")).unwrap_or(false)
    {
        idx += 3;
    }
    let raw = tokens.get(idx)?;
    let cleaned = raw.split('(').next().unwrap_or(raw).trim().trim_end_matches(';');
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

fn is_bare_transaction_control(sql: &str) -> bool {
    let cleaned = sql.trim().trim_end_matches(';').trim().to_uppercase();
    matches!(
        cleaned.as_str(),
        "BEGIN"
            | "BEGIN TRANSACTION"
            | "BEGIN WORK"
            | "START TRANSACTION"
            | "COMMIT"
            | "COMMIT TRANSACTION"
            | "COMMIT WORK"
            | "END"
            | "END TRANSACTION"
    )
}

fn is_set_fk_checks_on(sql: &str) -> bool {
    let compact: String = sql
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    compact.contains("FOREIGN_KEY_CHECKS=1")
        || compact.contains("FOREIGN_KEY_CHECKS=@OLD_FOREIGN_KEY_CHECKS")
}

fn is_fk_error(err_lower: &str) -> bool {
    err_lower.contains("1452")
        || err_lower.contains("1451")
        || err_lower.contains("foreign key constraint")
        || err_lower.contains("23503")
        || err_lower.contains("violates foreign key")
        || err_lower.contains("conflicted with the foreign key")
}

fn is_duplicate_entry_error(err_lower: &str) -> bool {
    err_lower.contains("1062")
        || err_lower.contains("duplicate entry")
        || err_lower.contains("23505")
        || err_lower.contains("duplicate key value")
        || err_lower.contains("unique constraint failed")
}

fn try_heal_sql_statement(
    sql: &str,
    err_msg: &str,
    engine: DatabaseEngine,
) -> Option<(Option<String>, ImportDataNotice)> {
    let err_lower = err_msg.to_lowercase();
    let trimmed = sql.trim();
    let upper = trimmed.to_uppercase();
    let tbl = extract_sql_touched_table(trimmed);

    // 1. Foreign Key constraint failure
    if is_fk_error(&err_lower) {
        match engine {
            DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
                return Some((
                    Some(trimmed.to_string()),
                    ImportDataNotice {
                        severity: "warning".into(),
                        category: "constraint_relaxed".into(),
                        table: tbl,
                        column: None,
                        affected_count: 1,
                        message: "Constraint Foreign Key tetap diterapkan dengan melewati validasi sementara agar data masuk tanpa error.".into(),
                        detail: Some(err_msg.to_string()),
                    },
                ));
            }
            DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
                if upper.starts_with("ALTER TABLE")
                    && upper.contains("ADD CONSTRAINT")
                    && upper.contains("FOREIGN KEY")
                    && !upper.contains("NOT VALID")
                {
                    let rewritten = format!("{} NOT VALID", trimmed.trim_end_matches(';'));
                    return Some((
                        Some(rewritten),
                        ImportDataNotice {
                            severity: "warning".into(),
                            category: "constraint_relaxed".into(),
                            table: tbl,
                            column: None,
                            affected_count: 1,
                            message: "Foreign Key ditambahkan dengan mode NOT VALID karena ada data referensi yang belum lengkap; data tetap masuk.".into(),
                            detail: Some(err_msg.to_string()),
                        },
                    ));
                }
            }
            DatabaseEngine::Mssql => {
                if upper.starts_with("ALTER TABLE")
                    && upper.contains("ADD CONSTRAINT")
                    && !upper.contains("NOCHECK")
                {
                    if let Some(pos) = upper.find("ADD CONSTRAINT") {
                        let rewritten = format!(
                            "{}WITH NOCHECK {}",
                            &trimmed[..pos],
                            &trimmed[pos..]
                        );
                        return Some((
                            Some(rewritten),
                            ImportDataNotice {
                                severity: "warning".into(),
                                category: "constraint_relaxed".into(),
                                table: tbl,
                                column: None,
                                affected_count: 1,
                                message: "Foreign Key ditambahkan dengan WITH NOCHECK karena ada data referensi yang belum lengkap; data tetap masuk.".into(),
                                detail: Some(err_msg.to_string()),
                            },
                        ));
                    }
                }
            }
            DatabaseEngine::Sqlite => {}
        }
    }

    // 2. Duplicate entry on INSERT -> retry with IGNORE / ON CONFLICT DO NOTHING
    if is_duplicate_entry_error(&err_lower) && upper.starts_with("INSERT INTO") {
        let rewritten = match engine {
            DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
                Some(format!("INSERT IGNORE {}", &trimmed[7..]))
            }
            DatabaseEngine::Sqlite => Some(format!("INSERT OR IGNORE {}", &trimmed[7..])),
            DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
                if !upper.contains("ON CONFLICT") {
                    Some(format!(
                        "{} ON CONFLICT DO NOTHING",
                        trimmed.trim_end_matches(';')
                    ))
                } else {
                    None
                }
            }
            DatabaseEngine::Mssql => None,
        };
        if let Some(new_sql) = rewritten {
            return Some((
                Some(new_sql),
                ImportDataNotice {
                    severity: "info".into(),
                    category: "duplicate_handled".into(),
                    table: tbl,
                    column: None,
                    affected_count: 1,
                    message: "Data duplikat pada INSERT dilewati otomatis agar baris lainnya tetap masuk.".into(),
                    detail: Some(err_msg.to_string()),
                },
            ));
        }
    }

    // 3. Table already exists on CREATE TABLE
    if (err_lower.contains("1050")
        || err_lower.contains("already exists")
        || err_lower.contains("42p07"))
        && upper.starts_with("CREATE TABLE")
    {
        if !upper.contains("IF NOT EXISTS") {
            let rest = trimmed[12..].trim_start();
            let rewritten = format!("CREATE TABLE IF NOT EXISTS {}", rest);
            return Some((
                Some(rewritten),
                ImportDataNotice {
                    severity: "info".into(),
                    category: "schema_adjusted".into(),
                    table: tbl,
                    column: None,
                    affected_count: 1,
                    message: "Tabel sudah ada sebelumnya; struktur dipertahankan dan impor dilanjutkan.".into(),
                    detail: None,
                },
            ));
        }
        return Some((
            None,
            ImportDataNotice {
                severity: "info".into(),
                category: "schema_adjusted".into(),
                table: tbl,
                column: None,
                affected_count: 1,
                message: "Tabel sudah ada sebelumnya; pernyataan CREATE TABLE dilewati.".into(),
                detail: None,
            },
        ));
    }

    // 4. Duplicate object / key / constraint / index / type / sequence / schema / view / function
    if err_lower.contains("1061")
        || err_lower.contains("1826")
        || err_lower.contains("duplicate key name")
        || err_lower.contains("duplicate foreign key")
        || err_lower.contains("42710")
        || (err_lower.contains("already exists")
            && (upper.starts_with("ALTER TABLE")
                || upper.starts_with("CREATE INDEX")
                || upper.starts_with("CREATE UNIQUE INDEX")
                || upper.starts_with("CREATE TYPE")
                || upper.starts_with("CREATE SEQUENCE")
                || upper.starts_with("CREATE SCHEMA")
                || upper.starts_with("CREATE DOMAIN")
                || upper.starts_with("CREATE EXTENSION")
                || upper.starts_with("CREATE FUNCTION")
                || upper.starts_with("CREATE PROCEDURE")
                || upper.starts_with("CREATE TRIGGER")
                || upper.starts_with("CREATE VIEW")
                || upper.starts_with("CREATE MATERIALIZED VIEW")
                || upper.starts_with("CREATE RULE")))
    {
        return Some((
            None,
            ImportDataNotice {
                severity: "info".into(),
                category: "schema_adjusted".into(),
                table: tbl,
                column: None,
                affected_count: 1,
                message: "Objek/index/constraint/tipe sudah ada sebelumnya; dilewati dengan aman.".into(),
                detail: Some(err_msg.to_string()),
            },
        ));
    }

    // 5. DROP TABLE on non-existent table
    if (err_lower.contains("1051")
        || err_lower.contains("unknown table")
        || err_lower.contains("42p01")
        || err_lower.contains("no such table"))
        && upper.starts_with("DROP TABLE")
    {
        return Some((
            None,
            ImportDataNotice {
                severity: "info".into(),
                category: "schema_adjusted".into(),
                table: tbl,
                column: None,
                affected_count: 1,
                message: "Tabel target DROP belum ada; dilewati dengan aman.".into(),
                detail: None,
            },
        ));
    }

    None
}

async fn audit_missing_fk_references(
    session: &ManagedSession,
    engine: DatabaseEngine,
    opts: &QueryOptions,
    target_database: Option<&str>,
    target_schema: Option<&str>,
    touched_tables: &[String],
) -> Vec<ImportDataNotice> {
    let mut notices = Vec::new();

    match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let db_filter = match target_database.filter(|s| !s.trim().is_empty()) {
                Some(db) => format!("'{}'", db.replace('\'', "''")),
                None => "DATABASE()".to_string(),
            };
            let table_filter = if !touched_tables.is_empty() {
                let in_list: Vec<String> = touched_tables
                    .iter()
                    .map(|t| format!("'{}'", t.replace('\'', "''")))
                    .collect();
                format!(" AND TABLE_NAME IN ({})", in_list.join(", "))
            } else {
                String::new()
            };
            let fk_sql = format!(
                "SELECT DISTINCT TABLE_NAME, COLUMN_NAME, CONSTRAINT_NAME, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
                 FROM information_schema.KEY_COLUMN_USAGE \
                 WHERE TABLE_SCHEMA = {} AND REFERENCED_TABLE_NAME IS NOT NULL{} \
                 ORDER BY TABLE_NAME, CONSTRAINT_NAME \
                 LIMIT 100",
                db_filter, table_filter
            );

            if let Ok(res) = session
                .driver_session
                .execute_query(&fk_sql, opts, CancellationToken::new())
                .await
            {
                let rows = res.into_iter().next().map(|r| r.rows).unwrap_or_default();
                for row in rows {
                    let child_tbl = row.first().and_then(|v| v.as_str()).unwrap_or("");
                    let child_col = row.get(1).and_then(|v| v.as_str()).unwrap_or("");
                    let fk_name = row.get(2).and_then(|v| v.as_str()).unwrap_or("");
                    let parent_tbl = row.get(3).and_then(|v| v.as_str()).unwrap_or("");
                    let parent_col = row.get(4).and_then(|v| v.as_str()).unwrap_or("");
                    if child_tbl.is_empty()
                        || child_col.is_empty()
                        || parent_tbl.is_empty()
                        || parent_col.is_empty()
                    {
                        continue;
                    }

                    let q_child = quote_ident(child_tbl, engine);
                    let q_child_col = quote_ident(child_col, engine);
                    let q_parent = quote_ident(parent_tbl, engine);
                    let q_parent_col = quote_ident(parent_col, engine);

                    let check_sql = format!(
                        "SELECT COUNT(*) AS missing_cnt, \
                         SUBSTRING_INDEX(GROUP_CONCAT(DISTINCT CAST(c.{cc} AS CHAR) ORDER BY c.{cc} SEPARATOR ', '), ', ', 5) AS sample_vals \
                         FROM {ct} c \
                         LEFT JOIN {pt} p ON c.{cc} = p.{pc} \
                         WHERE c.{cc} IS NOT NULL AND p.{pc} IS NULL",
                        ct = q_child,
                        cc = q_child_col,
                        pt = q_parent,
                        pc = q_parent_col
                    );

                    if let Ok(chk) = session
                        .driver_session
                        .execute_query(&check_sql, opts, CancellationToken::new())
                        .await
                    {
                        if let Some(first_row) = chk.first().and_then(|r| r.rows.first()) {
                            let missing_cnt = first_row
                                .first()
                                .and_then(|v| {
                                    v.as_u64()
                                        .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
                                })
                                .unwrap_or(0) as usize;

                            if missing_cnt > 0 {
                                let sample = first_row
                                    .get(1)
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.trim())
                                    .filter(|s| !s.is_empty());

                                notices.push(ImportDataNotice {
                                    severity: "warning".into(),
                                    category: "missing_reference".into(),
                                    table: Some(child_tbl.to_string()),
                                    column: Some(child_col.to_string()),
                                    affected_count: missing_cnt,
                                    message: format!(
                                        "Data tetap masuk, namun ditemukan {} baris di `{}` dengan `{}` yang tidak ditemukan di `{}`.`{}` (FK `{}`).",
                                        missing_cnt, child_tbl, child_col, parent_tbl, parent_col, fk_name
                                    ),
                                    detail: sample.map(|s| {
                                        format!(
                                            "Contoh nilai `{}` yang belum ada di `{}`: {}",
                                            child_col, parent_tbl, s
                                        )
                                    }),
                                });
                            }
                        }
                    }
                }
            }
        }
        DatabaseEngine::Sqlite => {
            if let Ok(res) = session
                .driver_session
                .execute_query("PRAGMA foreign_key_check", opts, CancellationToken::new())
                .await
            {
                let rows = res.into_iter().next().map(|r| r.rows).unwrap_or_default();
                let mut grouped: BTreeMap<(String, String), usize> = BTreeMap::new();
                for row in rows {
                    let tbl = row
                        .first()
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                        .to_string();
                    let parent = row
                        .get(2)
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                        .to_string();
                    *grouped.entry((tbl, parent)).or_insert(0) += 1;
                }
                for ((tbl, parent), cnt) in grouped {
                    notices.push(ImportDataNotice {
                        severity: "warning".into(),
                        category: "missing_reference".into(),
                        table: Some(tbl.clone()),
                        column: None,
                        affected_count: cnt,
                        message: format!(
                            "Data tetap masuk, namun ditemukan {} baris di `{}` dengan referensi yang tidak ada di tabel `{}`.",
                            cnt, tbl, parent
                        ),
                        detail: None,
                    });
                }
            }
        }
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
            for tbl in touched_tables.iter().take(50) {
                let tref = TableRef {
                    database: target_database.map(str::to_string),
                    schema: target_schema.map(str::to_string),
                    table: tbl.clone(),
                };
                if let Ok(rels) = session.driver_session.get_table_relations(&tref).await {
                    for rel in rels {
                        if rel.source_table.eq_ignore_ascii_case(tbl)
                            && rel.source_columns.len() == 1
                            && rel.target_columns.len() == 1
                        {
                            let child_col = &rel.source_columns[0];
                            let parent_col = &rel.target_columns[0];
                            let check_sql = format!(
                                "SELECT COUNT(*) FROM {} c LEFT JOIN {} p ON c.{} = p.{} WHERE c.{} IS NOT NULL AND p.{} IS NULL",
                                quote_ident(&rel.source_table, engine),
                                quote_ident(&rel.target_table, engine),
                                quote_ident(child_col, engine),
                                quote_ident(parent_col, engine),
                                quote_ident(child_col, engine),
                                quote_ident(parent_col, engine),
                            );
                            if let Ok(chk) = session
                                .driver_session
                                .execute_query(&check_sql, opts, CancellationToken::new())
                                .await
                            {
                                let missing_cnt = chk
                                    .first()
                                    .and_then(|r| r.rows.first())
                                    .and_then(|row| row.first())
                                    .and_then(|v| {
                                        v.as_u64().or_else(|| {
                                            v.as_str().and_then(|s| s.parse::<u64>().ok())
                                        })
                                    })
                                    .unwrap_or(0) as usize;
                                if missing_cnt > 0 {
                                    notices.push(ImportDataNotice {
                                        severity: "warning".into(),
                                        category: "missing_reference".into(),
                                        table: Some(rel.source_table.clone()),
                                        column: Some(child_col.clone()),
                                        affected_count: missing_cnt,
                                        message: format!(
                                            "Data tetap masuk, namun ditemukan {} baris di `{}` dengan `{}` yang tidak ditemukan di `{}`.`{}` (FK `{}`).",
                                            missing_cnt,
                                            rel.source_table,
                                            child_col,
                                            rel.target_table,
                                            parent_col,
                                            rel.constraint_name
                                        ),
                                        detail: None,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        DatabaseEngine::Mssql => {}
    }

    notices
}

fn build_batch_insert_sql(
    fq_table: &str,
    target_cols: &[String],
    batch_rows: &[Vec<serde_json::Value>],
    strategy: &str,
    conflict_keys: &[String],
    engine: DatabaseEngine,
) -> String {
    let q_cols: Vec<String> = target_cols.iter().map(|c| quote_ident(c, engine)).collect();
    let values_tuples: Vec<String> = batch_rows
        .iter()
        .map(|r| {
            let lits: Vec<String> = r.iter().map(json_value_to_sql_literal).collect();
            format!("({})", lits.join(", "))
        })
        .collect();

    match (strategy, engine) {
        ("ignore_duplicates", DatabaseEngine::Mysql | DatabaseEngine::Mariadb) => format!(
            "INSERT IGNORE INTO {} ({}) VALUES\n{};",
            fq_table,
            q_cols.join(", "),
            values_tuples.join(",\n")
        ),
        ("ignore_duplicates", DatabaseEngine::Postgres) => format!(
            "INSERT INTO {} ({}) VALUES\n{}\nON CONFLICT DO NOTHING;",
            fq_table,
            q_cols.join(", "),
            values_tuples.join(",\n")
        ),
        ("ignore_duplicates", DatabaseEngine::Sqlite) => format!(
            "INSERT OR IGNORE INTO {} ({}) VALUES\n{};",
            fq_table,
            q_cols.join(", "),
            values_tuples.join(",\n")
        ),
        ("upsert", DatabaseEngine::Mysql | DatabaseEngine::Mariadb) => {
            let updates: Vec<String> = target_cols
                .iter()
                .map(|c| {
                    let qc = quote_ident(c, engine);
                    format!("{} = VALUES({})", qc, qc)
                })
                .collect();
            format!(
                "INSERT INTO {} ({}) VALUES\n{}\nON DUPLICATE KEY UPDATE {};",
                fq_table,
                q_cols.join(", "),
                values_tuples.join(",\n"),
                updates.join(", ")
            )
        }
        ("upsert", DatabaseEngine::Postgres | DatabaseEngine::Sqlite) => {
            let keys: Vec<String> = if conflict_keys.is_empty() {
                vec![q_cols[0].clone()]
            } else {
                conflict_keys.iter().map(|k| quote_ident(k, engine)).collect()
            };
            let updates: Vec<String> = target_cols
                .iter()
                .map(|c| {
                    let qc = quote_ident(c, engine);
                    format!("{} = EXCLUDED.{}", qc, qc)
                })
                .collect();
            format!(
                "INSERT INTO {} ({}) VALUES\n{}\nON CONFLICT ({}) DO UPDATE SET {};",
                fq_table,
                q_cols.join(", "),
                values_tuples.join(",\n"),
                keys.join(", "),
                updates.join(", ")
            )
        }
        _ => format!(
            "INSERT INTO {} ({}) VALUES\n{};",
            fq_table,
            q_cols.join(", "),
            values_tuples.join(",\n")
        ),
    }
}

pub type ImportProgressMap = Mutex<HashMap<String, ImportProgressSnapshot>>;

fn update_import_progress(
    progress: Option<(&ImportProgressMap, &str)>,
    updater: impl FnOnce(&mut ImportProgressSnapshot),
) {
    if let Some((map, job_id)) = progress {
        if let Ok(mut guard) = map.lock() {
            let entry = guard
                .entry(job_id.to_string())
                .or_insert_with(|| ImportProgressSnapshot {
                    job_id: job_id.to_string(),
                    phase: "parsing".into(),
                    current_table: None,
                    total_items: 0,
                    processed_items: 0,
                    executed_items: 0,
                    skipped_items: 0,
                    failed_items: 0,
                    tables: Vec::new(),
                    finished: false,
                });
            updater(entry);
        }
    }
}

pub(crate) async fn execute_resilient_sql_statements(
    session: &ManagedSession,
    stmts: &[crate::query::ParsedStatement],
    opts: &QueryOptions,
    target_database: Option<&str>,
    target_schema: Option<&str>,
    disable_fk_checks: bool,
    tolerant_mode: bool,
    replace_existing_tables: bool,
    abort_on_error: bool,
    logger: Option<&crate::storage::LocalStore>,
    progress: Option<(&ImportProgressMap, &str)>,
    cancel_token: CancellationToken,
) -> (usize, usize, Vec<ImportRowError>, Vec<ImportDataNotice>) {
    let engine = session.profile.engine;
    let total = stmts.len();
    let conn_name = Some(session.profile.name.as_str());

    // Pre-scan statements to build ordered per-table progress list
    let mut table_order: Vec<String> = Vec::new();
    let mut table_index_by_name: HashMap<String, usize> = HashMap::new();
    let mut stmt_table_indices: Vec<usize> = Vec::with_capacity(total);
    let mut table_counts: Vec<usize> = Vec::new();
    for s in stmts {
        let label = extract_sql_touched_table(&s.sql)
            .unwrap_or_else(|| "Setup / Session".to_string());
        let t_idx = if let Some(&existing) = table_index_by_name.get(&label) {
            existing
        } else {
            let next = table_order.len();
            table_order.push(label.clone());
            table_index_by_name.insert(label, next);
            table_counts.push(0);
            next
        };
        table_counts[t_idx] += 1;
        stmt_table_indices.push(t_idx);
    }

    let initial_tables: Vec<ImportTableProgress> = table_order
        .iter()
        .enumerate()
        .map(|(i, name)| ImportTableProgress {
            name: name.clone(),
            status: "pending".into(),
            total_statements: table_counts[i],
            executed_statements: 0,
            skipped_statements: 0,
            failed_statements: 0,
        })
        .collect();

    update_import_progress(progress, |p| {
        p.phase = "preparing".into();
        p.total_items = total;
        p.processed_items = 0;
        p.executed_items = 0;
        p.skipped_items = 0;
        p.failed_items = 0;
        p.tables = initial_tables;
        p.current_table = None;
        p.finished = false;
    });

    if let Some(store) = logger {
        store.append_log(
            "INFO",
            "import",
            conn_name,
            &format!(
                "SQL import started: {} statement(s) across {} section(s) (tolerant={}, bypass_fk={})",
                total,
                table_order.len(),
                tolerant_mode,
                disable_fk_checks
            ),
        );
    }

    let sess_state = prepare_import_session(
        session,
        engine,
        opts,
        disable_fk_checks,
        tolerant_mode,
    )
    .await;

    update_import_progress(progress, |p| {
        p.phase = "importing".into();
    });

    let mut executed = 0usize;
    let mut skipped = 0usize;
    let mut errors = Vec::new();
    let mut notices = Vec::new();
    let mut touched_set: HashSet<String> = HashSet::new();
    let mut last_progress_log = Instant::now();
    let mut logged_errors = 0usize;
    let mut logged_notices = 0usize;
    let mut was_cancelled = false;
    let mut aborted_on_error = false;

    for (idx, s) in stmts.iter().enumerate() {
        if cancel_token.is_cancelled() {
            was_cancelled = true;
            if let Some(store) = logger {
                store.append_log(
                    "WARN",
                    "import",
                    conn_name,
                    &format!(
                        "SQL import dihentikan oleh pengguna pada statement {}/{} ({} ok, {} skipped, {} failed)",
                        idx,
                        total,
                        executed,
                        skipped,
                        errors.len()
                    ),
                );
            }
            notices.push(ImportDataNotice {
                severity: "warning".into(),
                category: "schema_adjusted".into(),
                table: None,
                column: None,
                affected_count: total.saturating_sub(idx),
                message: format!(
                    "Impor dihentikan oleh pengguna pada statement {} dari {}.",
                    idx, total
                ),
                detail: None,
            });
            break;
        }
        let t_idx = stmt_table_indices[idx];
        let t_name = &table_order[t_idx];
        update_import_progress(progress, |p| {
            p.current_table = Some(t_name.clone());
            if let Some(tp) = p.tables.get_mut(t_idx) {
                if tp.status == "pending" {
                    tp.status = "running".into();
                }
            }
        });

        if let Some(store) = logger {
            if idx > 0 && (idx % 250 == 0 || last_progress_log.elapsed().as_secs() >= 5) {
                store.append_log(
                    "INFO",
                    "import",
                    conn_name,
                    &format!(
                        "SQL import progress: {}/{} statements [{}] ({} ok, {} skipped, {} failed)",
                        idx,
                        total,
                        t_name,
                        executed,
                        skipped,
                        errors.len()
                    ),
                );
                last_progress_log = Instant::now();
            }
        }
        let mut stmt_outcome: u8 = 0; // 0 = executed, 1 = skipped, 2 = failed
        if (disable_fk_checks
            && matches!(engine, DatabaseEngine::Mysql | DatabaseEngine::Mariadb)
            && is_set_fk_checks_on(&s.sql))
            || (tolerant_mode
                && matches!(engine, DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb)
                && is_bare_transaction_control(&s.sql))
        {
            executed += 1;
            update_import_progress(progress, |p| {
                p.processed_items += 1;
                p.executed_items += 1;
                if let Some(tp) = p.tables.get_mut(t_idx) {
                    tp.executed_statements += 1;
                    let done = tp.executed_statements + tp.skipped_statements + tp.failed_statements;
                    if done >= tp.total_statements {
                        tp.status = if tp.failed_statements > 0 { "error".into() } else { "done".into() };
                    }
                }
            });
            continue;
        }

        if let Some(tbl) = extract_sql_touched_table(&s.sql) {
            touched_set.insert(tbl);
        }

        if replace_existing_tables {
            if let Some(target_ident) = extract_create_table_target(&s.sql) {
                let drop_sql = match engine {
                    DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
                        format!("DROP TABLE IF EXISTS {} CASCADE", target_ident)
                    }
                    _ => format!("DROP TABLE IF EXISTS {}", target_ident),
                };
                if let Some(store) = logger {
                    store.append_log(
                        "INFO",
                        "import",
                        conn_name,
                        &format!("Replace table: {}", drop_sql),
                    );
                }
                let _ = session
                    .driver_session
                    .execute_query(&drop_sql, opts, cancel_token.clone())
                    .await;
            }
        }

        let mut should_break = false;
        let exec_res = match session
            .driver_session
            .execute_query(&s.sql, opts, cancel_token.clone())
            .await
        {
            Ok(v) => Ok(v),
            Err(e)
                if !cancel_token.is_cancelled()
                    && matches!(engine, DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb)
                    && e.message
                        .to_lowercase()
                        .contains("current transaction is aborted") =>
            {
                let _ = session
                    .driver_session
                    .execute_query("ROLLBACK", opts, cancel_token.clone())
                    .await;
                session
                    .driver_session
                    .execute_query(&s.sql, opts, cancel_token.clone())
                    .await
            }
            Err(e) => Err(e),
        };

        match exec_res {
            Ok(_) => {
                executed += 1;
                stmt_outcome = 0;
            }
            Err(e) => {
                let mut recovered = false;
                if tolerant_mode || disable_fk_checks {
                    if let Some((retry_opt, notice)) =
                        try_heal_sql_statement(&s.sql, &e.message, engine)
                    {
                        match retry_opt {
                            Some(retry_sql) => {
                                let is_mysql_fk = matches!(
                                    engine,
                                    DatabaseEngine::Mysql | DatabaseEngine::Mariadb
                                ) && is_fk_error(&e.message.to_lowercase());

                                let effective_retry = if is_mysql_fk && !sess_state.started_tx {
                                    // Stateless connection (e.g. HTTP Tunnel): keep FK disable in same batch
                                    format!(
                                        "SET FOREIGN_KEY_CHECKS = 0;\n{};\nSET FOREIGN_KEY_CHECKS = 1",
                                        retry_sql.trim().trim_end_matches(';')
                                    )
                                } else {
                                    if is_mysql_fk {
                                        let _ = session
                                            .driver_session
                                            .execute_query(
                                                "SET FOREIGN_KEY_CHECKS = 0",
                                                opts,
                                                CancellationToken::new(),
                                            )
                                            .await;
                                    }
                                    retry_sql
                                };

                                if session
                                    .driver_session
                                    .execute_query(&effective_retry, opts, CancellationToken::new())
                                    .await
                                    .is_ok()
                                {
                                    executed += 1;
                                    stmt_outcome = 0;
                                    if let Some(store) = logger {
                                        if logged_notices < 25 {
                                            store.append_log(
                                                "WARN",
                                                "import",
                                                conn_name,
                                                &format!(
                                                    "Statement #{} auto-healed ({}): {}",
                                                    idx + 1,
                                                    notice.category,
                                                    notice.message
                                                ),
                                            );
                                            logged_notices += 1;
                                        }
                                    }
                                    notices.push(notice);
                                    recovered = true;
                                }
                            }
                            None => {
                                skipped += 1;
                                stmt_outcome = 1;
                                if let Some(store) = logger {
                                    if logged_notices < 25 {
                                        store.append_log(
                                            "WARN",
                                            "import",
                                            conn_name,
                                            &format!(
                                                "Statement #{} skipped ({}): {}",
                                                idx + 1,
                                                notice.category,
                                                notice.message
                                            ),
                                        );
                                        logged_notices += 1;
                                    }
                                }
                                notices.push(notice);
                                recovered = true;
                            }
                        }
                    }
                }

                if !recovered {
                    stmt_outcome = 2;
                    if let Some(store) = logger {
                        if logged_errors < 25 {
                            store.append_log(
                                "ERROR",
                                "import",
                                conn_name,
                                &format!("Statement #{} failed: {}", idx + 1, e.message),
                            );
                            logged_errors += 1;
                        }
                    }
                    errors.push(ImportRowError {
                        row_number: idx + 1,
                        reason: e.message,
                    });
                    if abort_on_error {
                        aborted_on_error = true;
                        if let Some(store) = logger {
                            store.append_log(
                                "ERROR",
                                "import",
                                conn_name,
                                &format!(
                                    "SQL import dihentikan otomatis karena error pada statement #{}",
                                    idx + 1
                                ),
                            );
                        }
                        should_break = true;
                    }
                }
            }
        }

        update_import_progress(progress, |p| {
            p.processed_items += 1;
            match stmt_outcome {
                0 => p.executed_items += 1,
                1 => p.skipped_items += 1,
                _ => p.failed_items += 1,
            }
            if let Some(tp) = p.tables.get_mut(t_idx) {
                match stmt_outcome {
                    0 => tp.executed_statements += 1,
                    1 => tp.skipped_statements += 1,
                    _ => tp.failed_statements += 1,
                }
                let done = tp.executed_statements + tp.skipped_statements + tp.failed_statements;
                if done >= tp.total_statements {
                    tp.status = if tp.failed_statements > 0 {
                        "error".into()
                    } else {
                        "done".into()
                    };
                }
            }
        });

        if should_break {
            break;
        }
    }

    if !was_cancelled && !aborted_on_error && (disable_fk_checks || tolerant_mode) {
        update_import_progress(progress, |p| {
            p.phase = "auditing".into();
        });
        let touched_list: Vec<String> = touched_set.into_iter().collect();
        let fk_notices = audit_missing_fk_references(
            session,
            engine,
            opts,
            target_database,
            target_schema,
            &touched_list,
        )
        .await;
        notices.extend(fk_notices);
    }

    update_import_progress(progress, |p| {
        p.phase = "restoring".into();
    });
    restore_import_session(session, engine, opts, &sess_state).await;

    update_import_progress(progress, |p| {
        p.phase = if was_cancelled {
            "cancelled".into()
        } else if aborted_on_error {
            "error".into()
        } else {
            "done".into()
        };
        p.finished = true;
        for tp in &mut p.tables {
            if tp.status == "running" {
                tp.status = if tp.failed_statements > 0 {
                    "error".into()
                } else {
                    "done".into()
                };
            }
        }
    });

    if let Some(store) = logger {
        let level = if errors.is_empty() { "INFO" } else { "WARN" };
        store.append_log(
            level,
            "import",
            conn_name,
            &format!(
                "SQL import finished: {}/{} executed, {} skipped, {} failed",
                executed,
                total,
                skipped,
                errors.len()
            ),
        );
    }

    (executed, skipped, errors, notices)
}

pub async fn execute_data_import(
    session: &ManagedSession,
    req: &ImportExecuteRequest,
    logger: Option<&crate::storage::LocalStore>,
    progress: Option<(&ImportProgressMap, &str)>,
    cancel_token: CancellationToken,
) -> AppResult<ImportExecutionReport> {
    if session.profile.read_only && !req.preview_only {
        return Err(AppError::new(
            ErrorCategory::ReadOnlyViolation,
            "Cannot import data while connection is in Read-Only mode.",
        ));
    }

    let start = Instant::now();
    let engine = session.profile.engine;

    // SQL script import shortcut
    if req.source.format.eq_ignore_ascii_case("sql") {
        if !req.preview_only {
            update_import_progress(progress, |p| {
                p.phase = "parsing".into();
                p.finished = false;
            });
        }
        let bytes = resolve_source_bytes(&req.source).await?;
        let text = String::from_utf8_lossy(&bytes).to_string();
        let stmts = split_sql_statements(&text);
        let preview: Vec<String> = stmts.iter().take(10).map(|s| s.sql.clone()).collect();

        if req.preview_only {
            return Ok(ImportExecutionReport {
                total_source_rows: stmts.len(),
                inserted_rows: 0,
                skipped_rows: 0,
                failed_rows: 0,
                errors: Vec::new(),
                notices: Vec::new(),
                generated_sql_preview: preview,
                duration_ms: start.elapsed().as_millis() as u64,
            });
        }

        let opts = QueryOptions {
            database: req.target_database.clone(),
            limit: None,
            timeout_secs: Some(120),
            confirmed_destructive: true,
            explain: false,
            explain_analyze: false,
        };

        let (executed, skipped, errors, notices) = execute_resilient_sql_statements(
            session,
            &stmts,
            &opts,
            req.target_database.as_deref(),
            req.target_schema.as_deref(),
            req.disable_fk_checks,
            req.tolerant_mode,
            req.replace_existing_tables,
            req.error_policy == "abort",
            logger,
            progress,
            cancel_token,
        )
        .await;

        return Ok(ImportExecutionReport {
            total_source_rows: stmts.len(),
            inserted_rows: executed,
            skipped_rows: skipped,
            failed_rows: errors.len(),
            errors,
            notices,
            generated_sql_preview: preview,
            duration_ms: start.elapsed().as_millis() as u64,
        });
    }

    let (_, _, _, _, raw_rows) = parse_dataset(&req.source).await?;
    let active_mappings: Vec<&ImportColumnMapping> =
        req.mappings.iter().filter(|m| m.include && !m.target_name.trim().is_empty()).collect();

    if active_mappings.is_empty() {
        return Err(AppError::validation(
            "Select at least one mapped column to import.",
        ));
    }

    let tref = TableRef {
        database: req.target_database.clone(),
        schema: req.target_schema.clone(),
        table: req.target_table.trim().to_string(),
    };
    let fq_table = qualified_table_name(&tref, engine);
    let target_cols: Vec<String> = active_mappings
        .iter()
        .map(|m| m.target_name.trim().to_string())
        .collect();

    let target_col_map: HashMap<String, ColumnInfo> = if !req.create_table_if_new {
        session
            .driver_session
            .get_table_structure(&tref)
            .await
            .map(|st| {
                st.columns
                    .into_iter()
                    .map(|c| (c.name.to_lowercase(), c))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        HashMap::new()
    };

    let mut preview_stmts = Vec::new();
    if req.replace_existing_tables && req.create_table_if_new {
        let drop_sql = match engine {
            DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
                format!("DROP TABLE IF EXISTS {} CASCADE;", fq_table)
            }
            _ => format!("DROP TABLE IF EXISTS {};", fq_table),
        };
        preview_stmts.push(drop_sql);
    }
    if req.create_table_if_new {
        let create_spec = CreateTableSpec {
            database: req.target_database.clone(),
            schema: req.target_schema.clone(),
            table_name: req.target_table.trim().to_string(),
            columns: active_mappings
                .iter()
                .map(|m| ColumnDraft {
                    name: m.target_name.trim().to_string(),
                    data_type: if m.target_type.trim().is_empty() {
                        "TEXT".to_string()
                    } else {
                        m.target_type.trim().to_string()
                    },
                    length: None,
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    unique: false,
                    comment: None,
                })
                .collect(),
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
            comment: None,
        };
        preview_stmts.extend(generate_create_table_ddl(&create_spec, engine)?);
    }

    if req.strategy == "truncate_insert" || (req.replace_existing_tables && !req.create_table_if_new) {
        let trunc_sql = if engine == DatabaseEngine::Sqlite {
            format!("DELETE FROM {};", fq_table)
        } else {
            format!("TRUNCATE TABLE {};", fq_table)
        };
        preview_stmts.push(trunc_sql);
    }

    let mut valid_rows: Vec<(usize, Vec<serde_json::Value>)> = Vec::with_capacity(raw_rows.len());
    let mut errors: Vec<ImportRowError> = Vec::new();
    let mut notices: Vec<ImportDataNotice> = Vec::new();
    let mut col_stats: Vec<ColumnCoercionStats> = active_mappings
        .iter()
        .map(|_| ColumnCoercionStats::default())
        .collect();
    let mut short_rows_count = 0usize;

    for (r_idx, row) in raw_rows.iter().enumerate() {
        if row.len() < active_mappings.len() {
            short_rows_count += 1;
        }
        let mut mapped = Vec::with_capacity(active_mappings.len());
        let mut row_err = None;
        for (m_idx, m) in active_mappings.iter().enumerate() {
            let col_info = target_col_map.get(&m.target_name.trim().to_lowercase());
            match coerce_mapped_cell(
                row.get(m.source_index),
                m,
                col_info,
                req.tolerant_mode,
                &mut col_stats[m_idx],
            ) {
                Ok(v) => mapped.push(v),
                Err(e) => {
                    row_err = Some(e.message);
                    break;
                }
            }
        }
        if let Some(reason) = row_err {
            errors.push(ImportRowError {
                row_number: r_idx + 1,
                reason,
            });
            if req.error_policy == "abort" && !req.preview_only {
                return Err(AppError::validation(format!(
                    "Row {} validation failed: {}",
                    r_idx + 1,
                    errors.last().unwrap().reason
                )));
            }
        } else {
            valid_rows.push((r_idx + 1, mapped));
        }
    }

    if short_rows_count > 0 {
        notices.push(ImportDataNotice {
            severity: "info".into(),
            category: "missing_value".into(),
            table: Some(tref.table.clone()),
            column: None,
            affected_count: short_rows_count,
            message: format!(
                "{} baris sumber memiliki jumlah kolom lebih sedikit dari header; kolom yang kurang diisi nilai default/NULL agar data tetap masuk.",
                short_rows_count
            ),
            detail: None,
        });
    }
    for (m_idx, st) in col_stats.iter().enumerate() {
        let col_name = &active_mappings[m_idx].target_name;
        if st.missing_filled > 0 {
            notices.push(ImportDataNotice {
                severity: "warning".into(),
                category: "missing_value".into(),
                table: Some(tref.table.clone()),
                column: Some(col_name.clone()),
                affected_count: st.missing_filled,
                message: format!(
                    "Kolom NOT NULL `{}` kosong pada {} baris → otomatis diisi `{}` agar data tetap masuk.",
                    col_name,
                    st.missing_filled,
                    st.missing_fallback_sample.as_deref().unwrap_or("default")
                ),
                detail: None,
            });
        }
        if st.coercion_fallbacks > 0 {
            notices.push(ImportDataNotice {
                severity: "warning".into(),
                category: "type_coercion".into(),
                table: Some(tref.table.clone()),
                column: Some(col_name.clone()),
                affected_count: st.coercion_fallbacks,
                message: format!(
                    "Kolom `{}` memiliki {} nilai yang tidak sesuai tipe → disesuaikan otomatis agar data tetap masuk.",
                    col_name, st.coercion_fallbacks
                ),
                detail: if st.coercion_samples.is_empty() {
                    None
                } else {
                    Some(format!("Contoh penyesuaian: {}", st.coercion_samples.join(", ")))
                },
            });
        }
    }

    let setup_stmts_count = preview_stmts.len();
    let batch_size = req.batch_size.clamp(1, 2000);
    if let Some(first_chunk) = valid_rows.chunks(batch_size.min(5)).next() {
        let sample_vals: Vec<Vec<serde_json::Value>> =
            first_chunk.iter().map(|(_, v)| v.clone()).collect();
        preview_stmts.push(build_batch_insert_sql(
            &fq_table,
            &target_cols,
            &sample_vals,
            &req.strategy,
            &req.conflict_keys,
            engine,
        ));
    }

    if req.preview_only {
        return Ok(ImportExecutionReport {
            total_source_rows: raw_rows.len(),
            inserted_rows: 0,
            skipped_rows: 0,
            failed_rows: errors.len(),
            errors,
            notices,
            generated_sql_preview: preview_stmts,
            duration_ms: start.elapsed().as_millis() as u64,
        });
    }

    let opts = QueryOptions {
        database: req.target_database.clone(),
        limit: None,
        timeout_secs: Some(120),
        confirmed_destructive: true,
        explain: false,
        explain_analyze: false,
    };

    let sess_state = prepare_import_session(
        session,
        engine,
        &opts,
        req.disable_fk_checks,
        req.tolerant_mode,
    )
    .await;

    for setup_sql in preview_stmts.iter().take(setup_stmts_count) {
        if let Err(e) = session
            .driver_session
            .execute_query(setup_sql, &opts, CancellationToken::new())
            .await
        {
            if req.tolerant_mode {
                if let Some((retry_opt, notice)) =
                    try_heal_sql_statement(setup_sql, &e.message, engine)
                {
                    if let Some(retry_sql) = retry_opt {
                        let _ = session
                            .driver_session
                            .execute_query(&retry_sql, &opts, CancellationToken::new())
                            .await;
                    }
                    notices.push(notice);
                    continue;
                }
            }
            restore_import_session(session, engine, &opts, &sess_state).await;
            return Err(e);
        }
    }

    let mut inserted_rows = 0usize;
    let mut duplicate_skipped_rows = 0usize;
    let total_valid = valid_rows.len();
    update_import_progress(progress, |p| {
        p.phase = "importing".into();
        p.current_table = Some(tref.table.clone());
        p.total_items = total_valid;
        p.processed_items = 0;
        p.executed_items = 0;
        p.skipped_items = 0;
        p.failed_items = 0;
        p.tables = vec![ImportTableProgress {
            name: tref.table.clone(),
            status: "running".into(),
            total_statements: total_valid,
            executed_statements: 0,
            skipped_statements: 0,
            failed_statements: 0,
        }];
        p.finished = false;
    });

    for chunk in valid_rows.chunks(batch_size) {
        if cancel_token.is_cancelled() {
            if let Some(store) = logger {
                store.append_log(
                    "WARN",
                    "import",
                    Some(session.profile.name.as_str()),
                    &format!("Data import dihentikan oleh pengguna ({} baris masuk).", inserted_rows),
                );
            }
            notices.push(ImportDataNotice {
                severity: "warning".into(),
                category: "schema_adjusted".into(),
                table: Some(tref.table.clone()),
                column: None,
                affected_count: total_valid.saturating_sub(inserted_rows),
                message: "Impor dihentikan oleh pengguna sebelum selesai.".into(),
                detail: None,
            });
            break;
        }
        let vals: Vec<Vec<serde_json::Value>> = chunk.iter().map(|(_, r)| r.clone()).collect();
        let batch_sql = build_batch_insert_sql(
            &fq_table,
            &target_cols,
            &vals,
            &req.strategy,
            &req.conflict_keys,
            engine,
        );
        match session
            .driver_session
            .execute_query(&batch_sql, &opts, cancel_token.clone())
            .await
        {
            Ok(res) => {
                let aff = res
                    .first()
                    .and_then(|s| s.affected_rows)
                    .map(|a| a as usize)
                    .unwrap_or(chunk.len());
                inserted_rows += aff;
            }
            Err(e) => {
                if req.error_policy == "abort" && !req.tolerant_mode {
                    restore_import_session(session, engine, &opts, &sess_state).await;
                    return Err(e);
                }
                for (row_no, single_row) in chunk {
                    let single_sql = build_batch_insert_sql(
                        &fq_table,
                        &target_cols,
                        std::slice::from_ref(single_row),
                        &req.strategy,
                        &req.conflict_keys,
                        engine,
                    );
                    match session
                        .driver_session
                        .execute_query(&single_sql, &opts, CancellationToken::new())
                        .await
                    {
                        Ok(_) => inserted_rows += 1,
                        Err(row_e) => {
                            if req.tolerant_mode
                                && is_duplicate_entry_error(&row_e.message.to_lowercase())
                            {
                                let ignore_sql = build_batch_insert_sql(
                                    &fq_table,
                                    &target_cols,
                                    std::slice::from_ref(single_row),
                                    "ignore_duplicates",
                                    &req.conflict_keys,
                                    engine,
                                );
                                if session
                                    .driver_session
                                    .execute_query(&ignore_sql, &opts, CancellationToken::new())
                                    .await
                                    .is_ok()
                                {
                                    duplicate_skipped_rows += 1;
                                    continue;
                                }
                            }
                            errors.push(ImportRowError {
                                row_number: *row_no,
                                reason: row_e.message,
                            });
                            if req.error_policy == "abort" {
                                break;
                            }
                        }
                    }
                }
                if req.error_policy == "abort" && !errors.is_empty() {
                    break;
                }
            }
        }
        let processed_so_far = (inserted_rows + duplicate_skipped_rows + errors.len()).min(total_valid);
        update_import_progress(progress, |p| {
            p.processed_items = processed_so_far;
            p.executed_items = inserted_rows;
            p.skipped_items = duplicate_skipped_rows;
            p.failed_items = errors.len();
            if let Some(tp) = p.tables.first_mut() {
                tp.executed_statements = inserted_rows;
                tp.skipped_statements = duplicate_skipped_rows;
                tp.failed_statements = errors.len();
            }
        });
    }

    update_import_progress(progress, |p| {
        p.phase = "done".into();
        p.finished = true;
        if let Some(tp) = p.tables.first_mut() {
            tp.status = if tp.failed_statements > 0 { "error".into() } else { "done".into() };
        }
    });

    if duplicate_skipped_rows > 0 {
        notices.push(ImportDataNotice {
            severity: "info".into(),
            category: "duplicate_handled".into(),
            table: Some(tref.table.clone()),
            column: None,
            affected_count: duplicate_skipped_rows,
            message: format!(
                "{} baris duplikat dilewati otomatis agar sisa data tetap masuk tanpa error.",
                duplicate_skipped_rows
            ),
            detail: None,
        });
    }

    if req.disable_fk_checks || req.tolerant_mode {
        let fk_notices = audit_missing_fk_references(
            session,
            engine,
            &opts,
            req.target_database.as_deref(),
            req.target_schema.as_deref(),
            std::slice::from_ref(&tref.table),
        )
        .await;
        notices.extend(fk_notices);
    }

    restore_import_session(session, engine, &opts, &sess_state).await;

    let skipped_rows = raw_rows
        .len()
        .saturating_sub(inserted_rows + errors.len());

    Ok(ImportExecutionReport {
        total_source_rows: raw_rows.len(),
        inserted_rows,
        skipped_rows,
        failed_rows: errors.len(),
        errors,
        notices,
        generated_sql_preview: preview_stmts,
        duration_ms: start.elapsed().as_millis() as u64,
    })
}

/// Streaming/chunked multi-format database & table exporter supporting CSV, TSV, XLSX, JSON, SQL, and GZIP/ZIP compression.
pub async fn execute_rich_export(
    session: &ManagedSession,
    req: &RichExportRequest,
) -> AppResult<RichExportResult> {
    let start = Instant::now();
    let engine = session.profile.engine;
    let fmt = req.format.trim().to_lowercase();

    let all_schema_tables: Option<Vec<String>> = if req.tables.is_empty() || fmt == "sql_dump" {
        let objs = session
            .driver_session
            .list_objects(req.database.as_deref(), req.schema.as_deref())
            .await?;
        Some(objs.tables.into_iter().map(|t| t.name).collect())
    } else {
        None
    };

    let target_tables = if !req.tables.is_empty() {
        req.tables.clone()
    } else {
        all_schema_tables.clone().unwrap_or_default()
    };

    if target_tables.is_empty() {
        return Err(AppError::validation(
            "Select at least one table to export.",
        ));
    }

    let is_full_schema = match &all_schema_tables {
        Some(all) => {
            !all.is_empty()
                && all.len() == target_tables.len()
                && all.iter().all(|t| target_tables.contains(t))
        }
        None => false,
    };

    let base_label = if target_tables.len() == 1 {
        target_tables[0].clone()
    } else {
        req.schema
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| req.database.clone())
            .unwrap_or_else(|| "database_export".to_string())
    };

    let (raw_bytes, inner_ext, mut mime, rows_exported) = if fmt == "sql_dump" || !req.include_data {
        let sql = session
            .driver_session
            .export_schema(
                &ExportScope {
                    database: req.database.clone(),
                    schema: req.schema.clone(),
                    tables: if is_full_schema {
                        Vec::new()
                    } else {
                        target_tables
                    },
                },
                &SchemaExportOptions {
                    include_structure: req.include_structure,
                    include_data: req.include_data,
                    include_drop_table: req.include_drop_table,
                    max_rows_per_table: req.max_rows_per_table.filter(|&n| n > 0),
                },
            )
            .await?;
        let approx_rows = sql.matches("INSERT INTO").count();
        (sql.into_bytes(), "sql", "application/sql".to_string(), approx_rows)
    } else {
        // Fetch rows from primary selected table (chunked via preview_table_data)
        let tbl_name = &target_tables[0];
        let max_rows = req.max_rows_per_table.unwrap_or(25_000).clamp(1, 200_000);
        let page = session
            .driver_session
            .preview_table_data(&DataPreviewRequest {
                table: TableRef {
                    database: req.database.clone(),
                    schema: req.schema.clone(),
                    table: tbl_name.clone(),
                },
                page: 1,
                page_size: max_rows.min(5000),
                sort: None,
                filter: None,
                quick_search: None,
            })
            .await?;

        let selected_indices: Vec<usize> = if let Some(ref wanted) = req.selected_columns {
            page.columns
                .iter()
                .enumerate()
                .filter(|(_, c)| wanted.contains(&c.name))
                .map(|(i, _)| i)
                .collect()
        } else {
            (0..page.columns.len()).collect()
        };

        let headers: Vec<String> = selected_indices
            .iter()
            .map(|&i| page.columns[i].name.clone())
            .collect();

        let filtered_rows: Vec<Vec<serde_json::Value>> = page
            .rows
            .into_iter()
            .map(|r| {
                selected_indices
                    .iter()
                    .map(|&i| r.get(i).cloned().unwrap_or(serde_json::Value::Null))
                    .collect()
            })
            .collect();

        let row_cnt = filtered_rows.len();

        match fmt.as_str() {
            "xlsx" => {
                let bytes = write_xlsx_bytes(&headers, &filtered_rows)?;
                (
                    bytes,
                    "xlsx",
                    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_string(),
                    row_cnt,
                )
            }
            "json" => {
                let mut objs = Vec::with_capacity(row_cnt);
                for r in &filtered_rows {
                    let mut map = serde_json::Map::new();
                    for (idx, h) in headers.iter().enumerate() {
                        map.insert(h.clone(), r.get(idx).cloned().unwrap_or(serde_json::Value::Null));
                    }
                    objs.push(serde_json::Value::Object(map));
                }
                let json_bytes = serde_json::to_vec_pretty(&objs)
                    .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
                (json_bytes, "json", "application/json".to_string(), row_cnt)
            }
            "sql_insert" => {
                let mut out = String::new();
                let qcols: Vec<String> = headers.iter().map(|h| quote_ident(h, engine)).collect();
                let qt = quote_ident(tbl_name, engine);
                for r in &filtered_rows {
                    let vals: Vec<String> = r.iter().map(json_value_to_sql_literal).collect();
                    out.push_str(&format!(
                        "INSERT INTO {} ({}) VALUES ({});\n",
                        qt,
                        qcols.join(", "),
                        vals.join(", ")
                    ));
                }
                (out.into_bytes(), "sql", "application/sql".to_string(), row_cnt)
            }
            _ => {
                let sep = if fmt == "tsv" {
                    b'\t'
                } else {
                    req.delimiter
                        .as_deref()
                        .and_then(|s| s.bytes().next())
                        .unwrap_or(b',')
                };
                let mut wtr = csv::WriterBuilder::new()
                    .delimiter(sep)
                    .from_writer(Vec::new());
                wtr.write_record(&headers)
                    .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
                for r in &filtered_rows {
                    let rec: Vec<String> = r
                        .iter()
                        .map(|v| match v {
                            serde_json::Value::Null => String::new(),
                            serde_json::Value::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .collect();
                    wtr.write_record(&rec)
                        .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
                }
                let bytes = wtr
                    .into_inner()
                    .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
                let ext = if fmt == "tsv" { "tsv" } else { "csv" };
                (bytes, ext, "text/csv".to_string(), row_cnt)
            }
        }
    };

    let inner_filename = format!("{}.{}", base_label, inner_ext);
    let (final_bytes, final_filename) = match req.compression.trim().to_lowercase().as_str() {
        "gzip" => {
            let mut enc = GzEncoder::new(Vec::new(), Compression::default());
            enc.write_all(&raw_bytes)
                .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
            let gz = enc
                .finish()
                .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
            mime = "application/gzip".to_string();
            (gz, format!("{}.gz", inner_filename))
        }
        "zip" => {
            let cursor = Cursor::new(Vec::new());
            let mut zw = ZipWriter::new(cursor);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zw.start_file(&inner_filename, opts)
                .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
            zw.write_all(&raw_bytes)
                .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?;
            let out = zw
                .finish()
                .map_err(|e| AppError::new(ErrorCategory::ImportExportError, e.to_string()))?
                .into_inner();
            mime = "application/zip".to_string();
            (out, format!("{}.zip", base_label))
        }
        _ => (raw_bytes, inner_filename),
    };

    let bytes_written = final_bytes.len();

    if let Some(ref out_path) = req
        .output_file_path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let safe_path = validate_safe_file_path(out_path)?;
        tokio::fs::write(&safe_path, &final_bytes)
            .await
            .map_err(|e| AppError::new(ErrorCategory::FileAccessError, e.to_string()))?;

        return Ok(RichExportResult {
            suggested_file_name: final_filename,
            saved_file_path: Some(safe_path.to_string_lossy().to_string()),
            download_base64: None,
            mime_type: mime,
            rows_exported,
            bytes_written,
            duration_ms: start.elapsed().as_millis() as u64,
        });
    }

    let b64 = base64::engine::general_purpose::STANDARD.encode(&final_bytes);
    Ok(RichExportResult {
        suggested_file_name: final_filename,
        saved_file_path: None,
        download_base64: Some(b64),
        mime_type: mime,
        rows_exported,
        bytes_written,
        duration_ms: start.elapsed().as_millis() as u64,
    })
}
