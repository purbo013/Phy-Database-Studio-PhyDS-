pub mod xlsx;

use std::io::{Cursor, Write};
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
    ColumnDraft, CreateTableSpec, DataPreviewRequest, DatabaseEngine, ExportScope,
    ImportColumnMapping, ImportExecuteRequest, ImportExecutionReport, ImportPreviewRequest,
    ImportPreviewResponse, ImportRowError, QueryOptions, RichExportRequest, RichExportResult,
    SchemaExportOptions, TableRef,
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

fn coerce_mapped_cell(
    raw: Option<&serde_json::Value>,
    mapping: &ImportColumnMapping,
) -> AppResult<serde_json::Value> {
    let Some(val) = raw else {
        return Ok(mapping
            .default_value
            .as_ref()
            .map(|d| serde_json::Value::String(d.clone()))
            .unwrap_or(serde_json::Value::Null));
    };

    match val {
        serde_json::Value::Null => Ok(serde_json::Value::Null),
        serde_json::Value::String(s) if s.is_empty() && mapping.empty_as_null => {
            Ok(serde_json::Value::Null)
        }
        serde_json::Value::String(s) if s.eq_ignore_ascii_case("NULL") && mapping.empty_as_null => {
            Ok(serde_json::Value::Null)
        }
        serde_json::Value::String(s) => {
            let t = mapping.target_type.to_uppercase();
            let trimmed = s.trim();
            if t.contains("INT") && !trimmed.is_empty() {
                let n = trimmed.parse::<i64>().map_err(|_| {
                    AppError::validation(format!(
                        "Column '{}' expects integer, got '{}'",
                        mapping.target_name, trimmed
                    ))
                })?;
                Ok(serde_json::Value::Number(n.into()))
            } else if (t.contains("FLOAT")
                || t.contains("DOUBLE")
                || t.contains("REAL")
                || t.contains("NUMERIC")
                || t.contains("DECIMAL"))
                && !trimmed.is_empty()
            {
                let f = trimmed.parse::<f64>().map_err(|_| {
                    AppError::validation(format!(
                        "Column '{}' expects number, got '{}'",
                        mapping.target_name, trimmed
                    ))
                })?;
                Ok(serde_json::Number::from_f64(f)
                    .map(serde_json::Value::Number)
                    .unwrap_or_else(|| serde_json::Value::String(trimmed.to_string())))
            } else if (t == "BOOL" || t == "BOOLEAN") && !trimmed.is_empty() {
                let b = matches!(trimmed.to_lowercase().as_str(), "true" | "1" | "yes" | "y");
                Ok(serde_json::Value::Bool(b))
            } else {
                Ok(serde_json::Value::String(s.clone()))
            }
        }
        other => Ok(other.clone()),
    }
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

pub async fn execute_data_import(
    session: &ManagedSession,
    req: &ImportExecuteRequest,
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
        let mut executed = 0usize;
        let mut errors = Vec::new();
        for (idx, s) in stmts.iter().enumerate() {
            match session
                .driver_session
                .execute_query(&s.sql, &opts, CancellationToken::new())
                .await
            {
                Ok(_) => executed += 1,
                Err(e) => {
                    errors.push(ImportRowError {
                        row_number: idx + 1,
                        reason: e.message,
                    });
                    if req.error_policy == "abort" {
                        break;
                    }
                }
            }
        }
        return Ok(ImportExecutionReport {
            total_source_rows: stmts.len(),
            inserted_rows: executed,
            skipped_rows: 0,
            failed_rows: errors.len(),
            errors,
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

    let mut preview_stmts = Vec::new();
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

    if req.strategy == "truncate_insert" {
        let trunc_sql = if engine == DatabaseEngine::Sqlite {
            format!("DELETE FROM {};", fq_table)
        } else {
            format!("TRUNCATE TABLE {};", fq_table)
        };
        preview_stmts.push(trunc_sql);
    }

    let mut valid_rows: Vec<(usize, Vec<serde_json::Value>)> = Vec::with_capacity(raw_rows.len());
    let mut errors: Vec<ImportRowError> = Vec::new();

    for (r_idx, row) in raw_rows.iter().enumerate() {
        let mut mapped = Vec::with_capacity(active_mappings.len());
        let mut row_err = None;
        for m in &active_mappings {
            match coerce_mapped_cell(row.get(m.source_index), m) {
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

    // Execute optional CREATE TABLE or TRUNCATE setup statements
    for setup_sql in preview_stmts.iter().take(preview_stmts.len().saturating_sub(1)) {
        session
            .driver_session
            .execute_query(setup_sql, &opts, CancellationToken::new())
            .await?;
    }

    let mut inserted_rows = 0usize;
    for chunk in valid_rows.chunks(batch_size) {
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
            .execute_query(&batch_sql, &opts, CancellationToken::new())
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
                if req.error_policy == "abort" {
                    return Err(e);
                }
                // Retry row-by-row in this batch so good rows succeed and exact failing row is logged!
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
                        Err(row_e) => errors.push(ImportRowError {
                            row_number: *row_no,
                            reason: row_e.message,
                        }),
                    }
                }
            }
        }
    }

    let skipped_rows = raw_rows
        .len()
        .saturating_sub(inserted_rows + errors.len());

    Ok(ImportExecutionReport {
        total_source_rows: raw_rows.len(),
        inserted_rows,
        skipped_rows,
        failed_rows: errors.len(),
        errors,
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
