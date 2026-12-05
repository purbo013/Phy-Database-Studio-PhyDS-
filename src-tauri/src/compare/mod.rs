use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::admin::inspect_object_ddl;
use crate::connection::ManagedSession;
use crate::ddl::{generate_alter_table_ddl, generate_create_table_ddl};
use crate::error::{AppError, AppResult, ErrorCategory};
use crate::models::{
    AlterTableAction, AlterTableSpec, ColumnDraft, ColumnInfo, CompareStatus, CreateTableSpec,
    DataCompareRequest, DataCompareResult, DataRowDiff, DatabaseEngine, IndexDraft, IndexInfo,
    QueryOptions, SchemaCompareRequest, SchemaCompareResult, SchemaDiffItem, SyncExecutionRequest,
    SyncExecutionResult, SyncStatementLog, TableRef, TableStructure,
};
use crate::query::{json_value_to_sql_literal, qualified_table_name, quote_ident};

fn normalize_type_str(dtype: &str) -> String {
    let up = dtype.trim().to_uppercase();
    match up.as_str() {
        "INT" | "INT4" | "INTEGER" => "INTEGER".to_string(),
        "INT8" | "BIGINT" => "BIGINT".to_string(),
        "INT2" | "SMALLINT" => "SMALLINT".to_string(),
        "BOOL" | "BOOLEAN" | "TINYINT(1)" => "BOOLEAN".to_string(),
        "CHARACTER VARYING" => "VARCHAR".to_string(),
        _ => up,
    }
}

fn col_info_to_draft(c: &ColumnInfo) -> ColumnDraft {
    ColumnDraft {
        name: c.name.clone(),
        data_type: c.column_type.clone(),
        length: None,
        nullable: c.is_nullable,
        default_value: c.default_value.clone(),
        primary_key: c.is_primary_key,
        auto_increment: c.is_auto_increment,
        unique: false,
        comment: c.comment.clone(),
    }
}

/// Pure structural diff between two `TableStructure` + `IndexInfo` sets, returning
/// human-readable differences plus bidirectional synchronization SQL!
pub fn diff_table_structures(
    table_name: &str,
    src_st: &TableStructure,
    src_ixs: &[IndexInfo],
    tgt_st: &TableStructure,
    tgt_ixs: &[IndexInfo],
    src_engine: DatabaseEngine,
    tgt_engine: DatabaseEngine,
    ignore_collation: bool,
    ignore_comments: bool,
) -> (Vec<String>, Vec<String>, Vec<String>, bool) {
    let mut diffs = Vec::new();
    let mut actions_s2t: Vec<AlterTableAction> = Vec::new();
    let mut actions_t2s: Vec<AlterTableAction> = Vec::new();
    let mut destructive = false;

    let src_cols: BTreeMap<&str, &ColumnInfo> =
        src_st.columns.iter().map(|c| (c.name.as_str(), c)).collect();
    let tgt_cols: BTreeMap<&str, &ColumnInfo> =
        tgt_st.columns.iter().map(|c| (c.name.as_str(), c)).collect();

    // Columns in Source
    for sc in &src_st.columns {
        match tgt_cols.get(sc.name.as_str()) {
            None => {
                diffs.push(format!(
                    "Column '{}' ({}) exists only in Source.",
                    sc.name, sc.column_type
                ));
                actions_s2t.push(AlterTableAction::AddColumn {
                    column: col_info_to_draft(sc),
                });
                actions_t2s.push(AlterTableAction::DropColumn {
                    name: sc.name.clone(),
                });
                destructive = true;
            }
            Some(tc) => {
                let mut col_diffs = Vec::new();
                if normalize_type_str(&sc.data_type) != normalize_type_str(&tc.data_type)
                    || sc.character_max_length != tc.character_max_length
                {
                    col_diffs.push(format!("type {} vs {}", sc.column_type, tc.column_type));
                }
                if sc.is_nullable != tc.is_nullable {
                    col_diffs.push(format!(
                        "nullable {} vs {}",
                        sc.is_nullable, tc.is_nullable
                    ));
                }
                if sc.default_value.as_deref().unwrap_or("") != tc.default_value.as_deref().unwrap_or("") {
                    col_diffs.push(format!(
                        "default {:?} vs {:?}",
                        sc.default_value, tc.default_value
                    ));
                }
                if !ignore_collation && sc.collation != tc.collation && src_engine == tgt_engine {
                    col_diffs.push(format!(
                        "collation {:?} vs {:?}",
                        sc.collation, tc.collation
                    ));
                }
                if !ignore_comments && sc.comment != tc.comment && src_engine == tgt_engine {
                    col_diffs.push(format!("comment {:?} vs {:?}", sc.comment, tc.comment));
                }

                if !col_diffs.is_empty() {
                    diffs.push(format!(
                        "Column '{}' differs: {}",
                        sc.name,
                        col_diffs.join("; ")
                    ));
                    actions_s2t.push(AlterTableAction::ModifyColumn {
                        original_name: tc.name.clone(),
                        column: col_info_to_draft(sc),
                    });
                    actions_t2s.push(AlterTableAction::ModifyColumn {
                        original_name: sc.name.clone(),
                        column: col_info_to_draft(tc),
                    });
                }
            }
        }
    }

    // Columns only in Target
    for tc in &tgt_st.columns {
        if !src_cols.contains_key(tc.name.as_str()) {
            diffs.push(format!(
                "Column '{}' ({}) exists only in Target.",
                tc.name, tc.column_type
            ));
            actions_s2t.push(AlterTableAction::DropColumn {
                name: tc.name.clone(),
            });
            actions_t2s.push(AlterTableAction::AddColumn {
                column: col_info_to_draft(tc),
            });
            destructive = true;
        }
    }

    if src_st.primary_key_columns != tgt_st.primary_key_columns {
        diffs.push(format!(
            "Primary Key differs: ({}) vs ({})",
            src_st.primary_key_columns.join(", "),
            tgt_st.primary_key_columns.join(", ")
        ));
    }

    // Secondary Indexes comparison
    let src_ix_map: BTreeMap<&str, &IndexInfo> = src_ixs
        .iter()
        .filter(|i| !i.is_primary)
        .map(|i| (i.name.as_str(), i))
        .collect();
    let tgt_ix_map: BTreeMap<&str, &IndexInfo> = tgt_ixs
        .iter()
        .filter(|i| !i.is_primary)
        .map(|i| (i.name.as_str(), i))
        .collect();

    for (iname, six) in &src_ix_map {
        match tgt_ix_map.get(iname) {
            None => {
                diffs.push(format!(
                    "Index '{}' ({}) exists only in Source.",
                    iname,
                    six.columns.join(", ")
                ));
                actions_s2t.push(AlterTableAction::AddIndex {
                    index: IndexDraft {
                        name: six.name.clone(),
                        columns: six.columns.clone(),
                        unique: six.is_unique,
                        index_type: six.index_type.clone(),
                    },
                });
                actions_t2s.push(AlterTableAction::DropIndex {
                    name: six.name.clone(),
                });
            }
            Some(tix) => {
                if six.columns != tix.columns || six.is_unique != tix.is_unique {
                    diffs.push(format!(
                        "Index '{}' differs: cols {:?} (unique={}) vs {:?} (unique={})",
                        iname, six.columns, six.is_unique, tix.columns, tix.is_unique
                    ));
                }
            }
        }
    }

    for (iname, tix) in &tgt_ix_map {
        if !src_ix_map.contains_key(iname) {
            diffs.push(format!(
                "Index '{}' ({}) exists only in Target.",
                iname,
                tix.columns.join(", ")
            ));
            actions_s2t.push(AlterTableAction::DropIndex {
                name: tix.name.clone(),
            });
            actions_t2s.push(AlterTableAction::AddIndex {
                index: IndexDraft {
                    name: tix.name.clone(),
                    columns: tix.columns.clone(),
                    unique: tix.is_unique,
                    index_type: tix.index_type.clone(),
                },
            });
        }
    }

    let sql_s2t = if actions_s2t.is_empty() {
        Vec::new()
    } else {
        generate_alter_table_ddl(
            &AlterTableSpec {
                table: tgt_st.table.clone(),
                actions: actions_s2t,
            },
            tgt_engine,
        )
        .unwrap_or_else(|e| vec![format!("-- Manual review required for '{}': {}", table_name, e.message)])
    };

    let sql_t2s = if actions_t2s.is_empty() {
        Vec::new()
    } else {
        generate_alter_table_ddl(
            &AlterTableSpec {
                table: src_st.table.clone(),
                actions: actions_t2s,
            },
            src_engine,
        )
        .unwrap_or_else(|e| vec![format!("-- Manual review required for '{}': {}", table_name, e.message)])
    };

    (diffs, sql_s2t, sql_t2s, destructive)
}

fn structure_to_create_ddl(
    st: &TableStructure,
    ixs: &[IndexInfo],
    target_db: Option<String>,
    target_schema: Option<String>,
    target_engine: DatabaseEngine,
) -> Vec<String> {
    let spec = CreateTableSpec {
        database: target_db,
        schema: target_schema,
        table_name: st.table.table.clone(),
        columns: st.columns.iter().map(col_info_to_draft).collect(),
        indexes: ixs
            .iter()
            .filter(|i| !i.is_primary)
            .map(|i| IndexDraft {
                name: i.name.clone(),
                columns: i.columns.clone(),
                unique: i.is_unique,
                index_type: i.index_type.clone(),
            })
            .collect(),
        foreign_keys: Vec::new(),
        comment: st.comment.clone(),
    };
    generate_create_table_ddl(&spec, target_engine)
        .unwrap_or_else(|e| vec![format!("-- Unable to synthesize CREATE TABLE: {}", e.message)])
}

/// Compares schemas (Tables, Views, Routines, Triggers) across two sessions/databases.
pub async fn run_schema_compare(
    src_session: &ManagedSession,
    tgt_session: &ManagedSession,
    req: &SchemaCompareRequest,
) -> AppResult<SchemaCompareResult> {
    let start = Instant::now();
    let src_eng = src_session.profile.engine;
    let tgt_eng = tgt_session.profile.engine;

    let src_objs = src_session
        .driver_session
        .list_objects(req.source_database.as_deref(), req.source_schema.as_deref())
        .await?;
    let tgt_objs = tgt_session
        .driver_session
        .list_objects(req.target_database.as_deref(), req.target_schema.as_deref())
        .await?;

    let ignored: BTreeSet<String> = req
        .ignore_tables
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let mut items: Vec<SchemaDiffItem> = Vec::new();

    // 1. Compare Tables
    let src_tables: BTreeSet<String> = src_objs
        .tables
        .iter()
        .map(|t| t.name.clone())
        .filter(|n| !ignored.contains(&n.to_lowercase()))
        .collect();
    let tgt_tables: BTreeSet<String> = tgt_objs
        .tables
        .iter()
        .map(|t| t.name.clone())
        .filter(|n| !ignored.contains(&n.to_lowercase()))
        .collect();
    let all_tables: BTreeSet<String> = src_tables.union(&tgt_tables).cloned().collect();

    for tbl in all_tables {
        let in_src = src_tables.contains(&tbl);
        let in_tgt = tgt_tables.contains(&tbl);

        let src_ref = TableRef {
            database: req.source_database.clone(),
            schema: req.source_schema.clone(),
            table: tbl.clone(),
        };
        let tgt_ref = TableRef {
            database: req.target_database.clone(),
            schema: req.target_schema.clone(),
            table: tbl.clone(),
        };

        match (in_src, in_tgt) {
            (true, false) => {
                let st = src_session.driver_session.get_table_structure(&src_ref).await?;
                let ixs = src_session.driver_session.get_table_indexes(&src_ref).await?;
                let src_ddl = inspect_object_ddl(
                    src_session,
                    "table",
                    req.source_database.clone(),
                    req.source_schema.clone(),
                    &tbl,
                )
                .await
                .ok();
                let s2t = structure_to_create_ddl(
                    &st,
                    &ixs,
                    req.target_database.clone(),
                    req.target_schema.clone(),
                    tgt_eng,
                );
                let t2s = vec![format!(
                    "DROP TABLE IF EXISTS {};",
                    qualified_table_name(&src_ref, src_eng)
                )];
                items.push(SchemaDiffItem {
                    object_name: tbl,
                    object_kind: "table".into(),
                    status: CompareStatus::OnlyInSource,
                    differences: vec!["Table exists only in Source database.".into()],
                    source_ddl: src_ddl,
                    target_ddl: None,
                    sync_sql_source_to_target: s2t,
                    sync_sql_target_to_source: t2s,
                    has_destructive_change: false,
                });
            }
            (false, true) => {
                let st = tgt_session.driver_session.get_table_structure(&tgt_ref).await?;
                let ixs = tgt_session.driver_session.get_table_indexes(&tgt_ref).await?;
                let tgt_ddl = inspect_object_ddl(
                    tgt_session,
                    "table",
                    req.target_database.clone(),
                    req.target_schema.clone(),
                    &tbl,
                )
                .await
                .ok();
                let s2t = vec![format!(
                    "DROP TABLE IF EXISTS {};",
                    qualified_table_name(&tgt_ref, tgt_eng)
                )];
                let t2s = structure_to_create_ddl(
                    &st,
                    &ixs,
                    req.source_database.clone(),
                    req.source_schema.clone(),
                    src_eng,
                );
                items.push(SchemaDiffItem {
                    object_name: tbl,
                    object_kind: "table".into(),
                    status: CompareStatus::OnlyInTarget,
                    differences: vec!["Table exists only in Target database.".into()],
                    source_ddl: None,
                    target_ddl: tgt_ddl,
                    sync_sql_source_to_target: s2t,
                    sync_sql_target_to_source: t2s,
                    has_destructive_change: true,
                });
            }
            (true, true) => {
                let (src_st, src_ixs, tgt_st, tgt_ixs) = tokio::try_join!(
                    src_session.driver_session.get_table_structure(&src_ref),
                    src_session.driver_session.get_table_indexes(&src_ref),
                    tgt_session.driver_session.get_table_structure(&tgt_ref),
                    tgt_session.driver_session.get_table_indexes(&tgt_ref),
                )?;

                let (diffs, sql_s2t, sql_t2s, destructive) = diff_table_structures(
                    &tbl,
                    &src_st,
                    &src_ixs,
                    &tgt_st,
                    &tgt_ixs,
                    src_eng,
                    tgt_eng,
                    req.ignore_collation,
                    req.ignore_comments,
                );

                let (src_ddl, tgt_ddl) = if !diffs.is_empty() {
                    let s = inspect_object_ddl(
                        src_session,
                        "table",
                        req.source_database.clone(),
                        req.source_schema.clone(),
                        &tbl,
                    )
                    .await
                    .ok();
                    let t = inspect_object_ddl(
                        tgt_session,
                        "table",
                        req.target_database.clone(),
                        req.target_schema.clone(),
                        &tbl,
                    )
                    .await
                    .ok();
                    (s, t)
                } else {
                    (None, None)
                };

                items.push(SchemaDiffItem {
                    object_name: tbl,
                    object_kind: "table".into(),
                    status: if diffs.is_empty() {
                        CompareStatus::Same
                    } else {
                        CompareStatus::Different
                    },
                    differences: diffs,
                    source_ddl: src_ddl,
                    target_ddl: tgt_ddl,
                    sync_sql_source_to_target: sql_s2t,
                    sync_sql_target_to_source: sql_t2s,
                    has_destructive_change: destructive,
                });
            }
            _ => {}
        }
    }

    // 2. Optional Views / Routines / Triggers DDL Comparison
    let mut extra_groups: Vec<(&str, Vec<String>, Vec<String>, bool)> = Vec::new();
    if req.include_views {
        extra_groups.push((
            "view",
            src_objs.views.iter().map(|v| v.name.clone()).collect(),
            tgt_objs.views.iter().map(|v| v.name.clone()).collect(),
            src_session.driver_session.capabilities().supports_views
                && tgt_session.driver_session.capabilities().supports_views,
        ));
    }
    if req.include_routines {
        extra_groups.push((
            "function",
            src_objs.functions.iter().map(|v| v.name.clone()).collect(),
            tgt_objs.functions.iter().map(|v| v.name.clone()).collect(),
            src_session.driver_session.capabilities().supports_routines
                && tgt_session.driver_session.capabilities().supports_routines,
        ));
    }
    if req.include_triggers {
        extra_groups.push((
            "trigger",
            src_objs.triggers.iter().map(|v| v.name.clone()).collect(),
            tgt_objs.triggers.iter().map(|v| v.name.clone()).collect(),
            src_session.driver_session.capabilities().supports_triggers
                && tgt_session.driver_session.capabilities().supports_triggers,
        ));
    }

    for (kind, s_list, t_list, both_supported) in extra_groups {
        let s_set: BTreeSet<String> = s_list.into_iter().collect();
        let t_set: BTreeSet<String> = t_list.into_iter().collect();
        for name in s_set.union(&t_set) {
            if !both_supported {
                items.push(SchemaDiffItem {
                    object_name: name.clone(),
                    object_kind: kind.to_string(),
                    status: CompareStatus::Unsupported,
                    differences: vec![format!(
                        "{} comparison is not supported across {:?} and {:?}.",
                        kind, src_eng, tgt_eng
                    )],
                    source_ddl: None,
                    target_ddl: None,
                    sync_sql_source_to_target: Vec::new(),
                    sync_sql_target_to_source: Vec::new(),
                    has_destructive_change: false,
                });
                continue;
            }
            let s_ddl = if s_set.contains(name) {
                inspect_object_ddl(
                    src_session,
                    kind,
                    req.source_database.clone(),
                    req.source_schema.clone(),
                    name,
                )
                .await
                .ok()
            } else {
                None
            };
            let t_ddl = if t_set.contains(name) {
                inspect_object_ddl(
                    tgt_session,
                    kind,
                    req.target_database.clone(),
                    req.target_schema.clone(),
                    name,
                )
                .await
                .ok()
            } else {
                None
            };

            match (&s_ddl, &t_ddl) {
                (Some(sd), None) => items.push(SchemaDiffItem {
                    object_name: name.clone(),
                    object_kind: kind.to_string(),
                    status: CompareStatus::OnlyInSource,
                    differences: vec![format!("{} '{}' exists only in Source.", kind, name)],
                    source_ddl: Some(sd.clone()),
                    target_ddl: None,
                    sync_sql_source_to_target: vec![sd.clone()],
                    sync_sql_target_to_source: vec![format!(
                        "DROP {} IF EXISTS {};",
                        kind.to_uppercase(),
                        quote_ident(name, src_eng)
                    )],
                    has_destructive_change: false,
                }),
                (None, Some(td)) => items.push(SchemaDiffItem {
                    object_name: name.clone(),
                    object_kind: kind.to_string(),
                    status: CompareStatus::OnlyInTarget,
                    differences: vec![format!("{} '{}' exists only in Target.", kind, name)],
                    source_ddl: None,
                    target_ddl: Some(td.clone()),
                    sync_sql_source_to_target: vec![format!(
                        "DROP {} IF EXISTS {};",
                        kind.to_uppercase(),
                        quote_ident(name, tgt_eng)
                    )],
                    sync_sql_target_to_source: vec![td.clone()],
                    has_destructive_change: true,
                }),
                (Some(sd), Some(td)) => {
                    let norm_s: String = sd.split_whitespace().collect::<Vec<_>>().join(" ");
                    let norm_t: String = td.split_whitespace().collect::<Vec<_>>().join(" ");
                    let same = norm_s.eq_ignore_ascii_case(&norm_t);
                    items.push(SchemaDiffItem {
                        object_name: name.clone(),
                        object_kind: kind.to_string(),
                        status: if same {
                            CompareStatus::Same
                        } else {
                            CompareStatus::Different
                        },
                        differences: if same {
                            Vec::new()
                        } else {
                            vec![format!("Definition of {} '{}' differs.", kind, name)]
                        },
                        source_ddl: Some(sd.clone()),
                        target_ddl: Some(td.clone()),
                        sync_sql_source_to_target: if same {
                            Vec::new()
                        } else {
                            vec![
                                format!(
                                    "DROP {} IF EXISTS {};",
                                    kind.to_uppercase(),
                                    quote_ident(name, tgt_eng)
                                ),
                                sd.clone(),
                            ]
                        },
                        sync_sql_target_to_source: if same {
                            Vec::new()
                        } else {
                            vec![
                                format!(
                                    "DROP {} IF EXISTS {};",
                                    kind.to_uppercase(),
                                    quote_ident(name, src_eng)
                                ),
                                td.clone(),
                            ]
                        },
                        has_destructive_change: !same,
                    });
                }
                _ => {}
            }
        }
    }

    let same_count = items.iter().filter(|i| i.status == CompareStatus::Same).count();
    let only_in_source_count = items
        .iter()
        .filter(|i| i.status == CompareStatus::OnlyInSource)
        .count();
    let only_in_target_count = items
        .iter()
        .filter(|i| i.status == CompareStatus::OnlyInTarget)
        .count();
    let different_count = items
        .iter()
        .filter(|i| i.status == CompareStatus::Different)
        .count();
    let unsupported_count = items
        .iter()
        .filter(|i| i.status == CompareStatus::Unsupported)
        .count();

    Ok(SchemaCompareResult {
        source_engine: src_eng,
        target_engine: tgt_eng,
        same_count,
        only_in_source_count,
        only_in_target_count,
        different_count,
        unsupported_count,
        items,
        duration_ms: start.elapsed().as_millis() as u64,
    })
}

fn canonical_cell_key(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => "<NULL>".to_string(),
        serde_json::Value::Bool(b) => if *b { "1" } else { "0" }.to_string(),
        serde_json::Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 {
                    format!("{:.0}", f)
                } else {
                    format!("{}", f)
                }
            } else {
                n.to_string()
            }
        }
        serde_json::Value::String(s) => {
            if let Ok(f) = s.parse::<f64>() {
                if s.contains('.') && f.fract() == 0.0 {
                    return format!("{:.0}", f);
                }
            }
            format!("S:{}", s)
        }
        other => other.to_string(),
    }
}

fn row_sha256(row: &[serde_json::Value]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for cell in row {
        hasher.update(canonical_cell_key(cell).as_bytes());
        hasher.update(b"\x1f");
    }
    hasher.finalize().into()
}

fn build_row_insert_sql(
    table: &TableRef,
    cols: &[String],
    row: &[serde_json::Value],
    engine: DatabaseEngine,
) -> String {
    let fq = qualified_table_name(table, engine);
    let qcols: Vec<String> = cols.iter().map(|c| quote_ident(c, engine)).collect();
    let vals: Vec<String> = row.iter().map(json_value_to_sql_literal).collect();
    format!(
        "INSERT INTO {} ({}) VALUES ({});",
        fq,
        qcols.join(", "),
        vals.join(", ")
    )
}

fn build_row_delete_sql(
    table: &TableRef,
    cols: &[String],
    key_indices: &[usize],
    row: &[serde_json::Value],
    engine: DatabaseEngine,
) -> String {
    let fq = qualified_table_name(table, engine);
    let preds: Vec<String> = key_indices
        .iter()
        .map(|&i| {
            let kcol = quote_ident(&cols[i], engine);
            let v = &row[i];
            if v.is_null() {
                format!("{} IS NULL", kcol)
            } else {
                format!("{} = {}", kcol, json_value_to_sql_literal(v))
            }
        })
        .collect();
    format!("DELETE FROM {} WHERE {};", fq, preds.join(" AND "))
}

fn build_row_update_sql(
    table: &TableRef,
    cols: &[String],
    key_indices: &[usize],
    changed_indices: &[usize],
    from_values: &[serde_json::Value],
    key_values_row: &[serde_json::Value],
    engine: DatabaseEngine,
) -> String {
    let fq = qualified_table_name(table, engine);
    let sets: Vec<String> = changed_indices
        .iter()
        .map(|&i| {
            format!(
                "{} = {}",
                quote_ident(&cols[i], engine),
                json_value_to_sql_literal(&from_values[i])
            )
        })
        .collect();
    let preds: Vec<String> = key_indices
        .iter()
        .map(|&i| {
            let kcol = quote_ident(&cols[i], engine);
            let v = &key_values_row[i];
            if v.is_null() {
                format!("{} IS NULL", kcol)
            } else {
                format!("{} = {}", kcol, json_value_to_sql_literal(v))
            }
        })
        .collect();
    format!(
        "UPDATE {} SET {} WHERE {};",
        fq,
        sets.join(", "),
        preds.join(" AND ")
    )
}

/// Result of an in-memory row diff.
pub struct DataDiffOutcome {
    pub same_count: usize,
    pub only_in_source: usize,
    pub only_in_target: usize,
    pub different: usize,
    /// Row-level results. Identical rows are included (status `Same`) when requested.
    pub rows: Vec<DataRowDiff>,
    pub notes: Vec<String>,
}

fn truncate_key_text(s: String) -> String {
    if s.chars().count() > 160 {
        let cut: String = s.chars().take(160).collect();
        format!("{}…", cut)
    } else {
        s
    }
}

fn same_row_entry(key_text: String, srow: Vec<serde_json::Value>, trow: Vec<serde_json::Value>) -> DataRowDiff {
    DataRowDiff {
        key_text,
        status: CompareStatus::Same,
        source_row: Some(srow),
        target_row: Some(trow),
        changed_columns: Vec::new(),
        sync_sql_source_to_target: String::new(),
        sync_sql_target_to_source: String::new(),
    }
}

/// Pure in-memory row diff engine.
///
/// * With `key_cols`: rows are matched by key; matched rows are `Same` or `Different`
///   (with the exact changed columns), unmatched rows are only-in-source / only-in-target.
/// * With empty `key_cols` (tables without any usable key): **full-row mode** — rows are
///   matched by all column values as a multiset, so duplicates are counted correctly.
///   A modified row then shows up as one only-in-source plus one only-in-target row.
#[allow(clippy::too_many_arguments)]
pub fn diff_keyed_datasets(
    cols: &[String],
    key_cols: &[String],
    src_rows: Vec<Vec<serde_json::Value>>,
    tgt_rows: Vec<Vec<serde_json::Value>>,
    src_table: &TableRef,
    tgt_table: &TableRef,
    src_engine: DatabaseEngine,
    tgt_engine: DatabaseEngine,
    include_identical: bool,
) -> AppResult<DataDiffOutcome> {
    let mut notes = Vec::new();
    let mut out = DataDiffOutcome {
        same_count: 0,
        only_in_source: 0,
        only_in_target: 0,
        different: 0,
        rows: Vec::new(),
        notes: Vec::new(),
    };

    // ---------------------------------------------------------------- full-row mode
    if key_cols.is_empty() {
        let all_idx: Vec<usize> = (0..cols.len()).collect();
        let make_key = |row: &[serde_json::Value]| -> String {
            all_idx
                .iter()
                .map(|&i| canonical_cell_key(row.get(i).unwrap_or(&serde_json::Value::Null)))
                .collect::<Vec<_>>()
                .join(" | ")
        };

        let mut src_map: BTreeMap<String, Vec<Vec<serde_json::Value>>> = BTreeMap::new();
        for r in src_rows {
            src_map.entry(make_key(&r)).or_default().push(r);
        }
        let mut tgt_map: BTreeMap<String, Vec<Vec<serde_json::Value>>> = BTreeMap::new();
        for r in tgt_rows {
            tgt_map.entry(make_key(&r)).or_default().push(r);
        }

        let all_keys: BTreeSet<String> = src_map.keys().chain(tgt_map.keys()).cloned().collect();
        let mut has_duplicates = false;

        for k in all_keys {
            let mut s = src_map.remove(&k).unwrap_or_default();
            let mut t = tgt_map.remove(&k).unwrap_or_default();
            if s.len() > 1 || t.len() > 1 {
                has_duplicates = true;
            }
            let common = s.len().min(t.len());
            for _ in 0..common {
                let (srow, trow) = (s.pop().unwrap(), t.pop().unwrap());
                out.same_count += 1;
                if include_identical {
                    out.rows.push(same_row_entry(truncate_key_text(k.clone()), srow, trow));
                }
            }
            for srow in s {
                out.only_in_source += 1;
                out.rows.push(DataRowDiff {
                    key_text: truncate_key_text(k.clone()),
                    status: CompareStatus::OnlyInSource,
                    sync_sql_source_to_target: build_row_insert_sql(tgt_table, cols, &srow, tgt_engine),
                    sync_sql_target_to_source: build_row_delete_sql(src_table, cols, &all_idx, &srow, src_engine),
                    source_row: Some(srow),
                    target_row: None,
                    changed_columns: Vec::new(),
                });
            }
            for trow in t {
                out.only_in_target += 1;
                out.rows.push(DataRowDiff {
                    key_text: truncate_key_text(k.clone()),
                    status: CompareStatus::OnlyInTarget,
                    sync_sql_source_to_target: build_row_delete_sql(tgt_table, cols, &all_idx, &trow, tgt_engine),
                    sync_sql_target_to_source: build_row_insert_sql(src_table, cols, &trow, src_engine),
                    source_row: None,
                    target_row: Some(trow),
                    changed_columns: Vec::new(),
                });
            }
        }

        notes.push(
            "No primary or unique key was found, so rows were matched by the values of ALL columns. \
             A modified row appears as one “only in source” plus one “only in target” row. \
             Enter key column(s) to see column-level differences."
                .to_string(),
        );
        if has_duplicates {
            notes.push(
                "Duplicate identical rows exist. Generated DELETE statements match every identical row, \
                 so review them before applying."
                    .to_string(),
            );
        }
        out.notes = notes;
        return Ok(out);
    }

    // ---------------------------------------------------------------- keyed mode
    let key_indices: Vec<usize> = key_cols
        .iter()
        .filter_map(|k| cols.iter().position(|c| c.eq_ignore_ascii_case(k)))
        .collect();

    if key_indices.len() != key_cols.len() {
        return Err(AppError::validation(
            "Every key column must exist in both tables (and in the compared columns).",
        ));
    }

    let make_key = |row: &[serde_json::Value]| -> String {
        key_indices
            .iter()
            .map(|&i| canonical_cell_key(row.get(i).unwrap_or(&serde_json::Value::Null)))
            .collect::<Vec<_>>()
            .join(" | ")
    };

    let mut dup_src = 0usize;
    let mut src_map: BTreeMap<String, Vec<serde_json::Value>> = BTreeMap::new();
    for r in src_rows {
        if src_map.insert(make_key(&r), r).is_some() {
            dup_src += 1;
        }
    }
    let mut dup_tgt = 0usize;
    let mut tgt_map: BTreeMap<String, Vec<serde_json::Value>> = BTreeMap::new();
    for r in tgt_rows {
        if tgt_map.insert(make_key(&r), r).is_some() {
            dup_tgt += 1;
        }
    }
    if dup_src + dup_tgt > 0 {
        notes.push(format!(
            "The chosen key is not unique ({} duplicate row(s) in Source, {} in Target); only the last row per key is compared. \
             Add more key columns for an exact result.",
            dup_src, dup_tgt
        ));
    }

    let all_keys: BTreeSet<String> = src_map.keys().chain(tgt_map.keys()).cloned().collect();

    for k in all_keys {
        match (src_map.remove(&k), tgt_map.remove(&k)) {
            (Some(srow), None) => {
                out.only_in_source += 1;
                out.rows.push(DataRowDiff {
                    key_text: k,
                    status: CompareStatus::OnlyInSource,
                    sync_sql_source_to_target: build_row_insert_sql(tgt_table, cols, &srow, tgt_engine),
                    sync_sql_target_to_source: build_row_delete_sql(src_table, cols, &key_indices, &srow, src_engine),
                    source_row: Some(srow),
                    target_row: None,
                    changed_columns: Vec::new(),
                });
            }
            (None, Some(trow)) => {
                out.only_in_target += 1;
                out.rows.push(DataRowDiff {
                    key_text: k,
                    status: CompareStatus::OnlyInTarget,
                    sync_sql_source_to_target: build_row_delete_sql(tgt_table, cols, &key_indices, &trow, tgt_engine),
                    sync_sql_target_to_source: build_row_insert_sql(src_table, cols, &trow, src_engine),
                    source_row: None,
                    target_row: Some(trow),
                    changed_columns: Vec::new(),
                });
            }
            (Some(srow), Some(trow)) => {
                // Fast SHA-256 hash check followed by exact column-by-column verification.
                let mut changed_indices = Vec::new();
                let mut changed_cols = Vec::new();
                if row_sha256(&srow) != row_sha256(&trow) || srow.len() != trow.len() {
                    for (i, cname) in cols.iter().enumerate() {
                        let sv = srow.get(i).unwrap_or(&serde_json::Value::Null);
                        let tv = trow.get(i).unwrap_or(&serde_json::Value::Null);
                        if canonical_cell_key(sv) != canonical_cell_key(tv) {
                            changed_indices.push(i);
                            changed_cols.push(cname.clone());
                        }
                    }
                }

                if changed_indices.is_empty() {
                    out.same_count += 1;
                    if include_identical {
                        out.rows.push(same_row_entry(k, srow, trow));
                    }
                } else {
                    out.different += 1;
                    let s2t = build_row_update_sql(
                        tgt_table, cols, &key_indices, &changed_indices, &srow, &trow, tgt_engine,
                    );
                    let t2s = build_row_update_sql(
                        src_table, cols, &key_indices, &changed_indices, &trow, &srow, src_engine,
                    );
                    out.rows.push(DataRowDiff {
                        key_text: k,
                        status: CompareStatus::Different,
                        source_row: Some(srow),
                        target_row: Some(trow),
                        changed_columns: changed_cols,
                        sync_sql_source_to_target: s2t,
                        sync_sql_target_to_source: t2s,
                    });
                }
            }
            _ => {}
        }
    }

    out.notes = notes;
    Ok(out)
}

/// Fetches slices from Source and Target tables and compares rows by key — or by all
/// column values when the table has no primary / unique key and none was specified.
pub async fn run_data_compare(
    src_session: &ManagedSession,
    tgt_session: &ManagedSession,
    req: &DataCompareRequest,
) -> AppResult<DataCompareResult> {
    let start = Instant::now();
    let src_eng = src_session.profile.engine;
    let tgt_eng = tgt_session.profile.engine;

    let (src_st, tgt_st) = tokio::try_join!(
        src_session.driver_session.get_table_structure(&req.source_table),
        tgt_session.driver_session.get_table_structure(&req.target_table),
    )?;

    let tgt_col_names: BTreeSet<String> = tgt_st
        .columns
        .iter()
        .map(|c| c.name.to_lowercase())
        .collect();

    let common_cols: Vec<String> = if !req.compare_columns.is_empty() {
        req.compare_columns.clone()
    } else {
        src_st
            .columns
            .iter()
            .filter(|c| tgt_col_names.contains(&c.name.to_lowercase()))
            .map(|c| c.name.clone())
            .collect()
    };

    if common_cols.is_empty() {
        return Err(AppError::validation(
            "Source and Target tables share no common column names to compare.",
        ));
    }

    let in_common = |cols: &[String]| -> bool {
        !cols.is_empty()
            && cols
                .iter()
                .all(|k| common_cols.iter().any(|c| c.eq_ignore_ascii_case(k)))
    };

    // Key resolution: explicit > source PK > target PK > source unique index > full-row mode.
    let mut notes: Vec<String> = Vec::new();
    let key_cols: Vec<String> = if !req.key_columns.is_empty() {
        req.key_columns.clone()
    } else if in_common(&src_st.primary_key_columns) {
        src_st.primary_key_columns.clone()
    } else if in_common(&tgt_st.primary_key_columns) {
        notes.push("Source has no primary key; the Target's primary key was used.".to_string());
        tgt_st.primary_key_columns.clone()
    } else {
        let unique = src_session
            .driver_session
            .get_table_indexes(&src_st.table)
            .await
            .ok()
            .and_then(|idx| {
                idx.into_iter()
                    .find(|i| i.is_unique && in_common(&i.columns))
                    .map(|i| i.columns)
            });
        match unique {
            Some(cols) => {
                notes.push(format!(
                    "No primary key; unique index on ({}) was used as the key.",
                    cols.join(", ")
                ));
                cols
            }
            None => Vec::new(),
        }
    };
    let full_row_mode = key_cols.is_empty();

    let cap = req.max_rows.clamp(10, 50_000);
    let where_frag = req
        .where_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|w| format!(" WHERE {}", w))
        .unwrap_or_default();

    let build_fetch_sql = |tref: &TableRef, eng: DatabaseEngine| -> String {
        let sel_cols: Vec<String> = common_cols.iter().map(|c| quote_ident(c, eng)).collect();
        let order_source: &Vec<String> = if full_row_mode { &common_cols } else { &key_cols };
        // SQL Server cannot ORDER BY text/ntext/image/xml columns; skip ordering there in full-row mode.
        let order = if full_row_mode && eng == DatabaseEngine::Mssql {
            String::new()
        } else {
            format!(
                " ORDER BY {} ASC",
                order_source
                    .iter()
                    .map(|k| quote_ident(k, eng))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let fq = qualified_table_name(tref, eng);
        if eng == DatabaseEngine::Mssql {
            format!(
                "SELECT TOP {} {} FROM {}{}{}",
                cap + 1,
                sel_cols.join(", "),
                fq,
                where_frag,
                order
            )
        } else {
            format!(
                "SELECT {} FROM {}{}{} LIMIT {}",
                sel_cols.join(", "),
                fq,
                where_frag,
                order,
                cap + 1
            )
        }
    };

    let src_sql = build_fetch_sql(&src_st.table, src_eng);
    let tgt_sql = build_fetch_sql(&tgt_st.table, tgt_eng);

    let src_opts = QueryOptions {
        database: req.source_table.database.clone(),
        limit: Some(cap + 1),
        timeout_secs: Some(60),
        confirmed_destructive: false,
        explain: false,
        explain_analyze: false,
    };
    let tgt_opts = QueryOptions {
        database: req.target_table.database.clone(),
        limit: Some(cap + 1),
        timeout_secs: Some(60),
        confirmed_destructive: false,
        explain: false,
        explain_analyze: false,
    };

    let (src_res, tgt_res) = tokio::try_join!(
        src_session
            .driver_session
            .execute_query(&src_sql, &src_opts, CancellationToken::new()),
        tgt_session
            .driver_session
            .execute_query(&tgt_sql, &tgt_opts, CancellationToken::new()),
    )?;

    let mut src_rows = src_res
        .into_iter()
        .next()
        .map(|s| s.rows)
        .unwrap_or_default();
    let mut tgt_rows = tgt_res
        .into_iter()
        .next()
        .map(|s| s.rows)
        .unwrap_or_default();

    let truncated = src_rows.len() > cap as usize || tgt_rows.len() > cap as usize;
    src_rows.truncate(cap as usize);
    tgt_rows.truncate(cap as usize);
    if truncated {
        notes.push(format!(
            "Only the first {} rows per table were compared; rows beyond the limit are not reported as missing.",
            cap
        ));
    }

    let outcome = diff_keyed_datasets(
        &common_cols,
        &key_cols,
        src_rows,
        tgt_rows,
        &src_st.table,
        &tgt_st.table,
        src_eng,
        tgt_eng,
        req.include_identical,
    )?;
    notes.extend(outcome.notes);

    Ok(DataCompareResult {
        columns: common_cols,
        key_columns: key_cols,
        compare_mode: if full_row_mode { "full_row" } else { "key" }.to_string(),
        notes,
        same_count: outcome.same_count,
        only_in_source_count: outcome.only_in_source,
        only_in_target_count: outcome.only_in_target,
        different_count: outcome.different,
        truncated,
        row_diffs: outcome.rows,
        duration_ms: start.elapsed().as_millis() as u64,
    })
}

/// Executes user-approved Synchronization SQL statements against the selected target session,
/// optionally wrapped in a transaction with per-statement audit logging.
pub async fn execute_synchronization_script(
    target_session: &ManagedSession,
    req: &SyncExecutionRequest,
) -> AppResult<SyncExecutionResult> {
    if target_session.profile.read_only {
        return Err(AppError::new(
            ErrorCategory::ReadOnlyViolation,
            "Target connection is in Read-Only mode. Synchronization is blocked.",
        ));
    }
    if !req.confirmed_approval {
        return Err(AppError::validation(
            "Explicit user approval is required before executing synchronization SQL.",
        ));
    }

    let start = Instant::now();
    let supports_tx = target_session
        .driver_session
        .capabilities()
        .supports_transactions;
    let started_tx = if req.use_transaction && supports_tx && !target_session.driver_session.in_transaction().await {
        target_session.driver_session.begin_transaction().await.is_ok()
    } else {
        false
    };

    let opts = QueryOptions {
        database: req.target_database.clone(),
        limit: None,
        timeout_secs: Some(120),
        confirmed_destructive: true,
        explain: false,
        explain_analyze: false,
    };

    let mut logs = Vec::with_capacity(req.statements.len());
    let mut executed = 0usize;
    let mut all_ok = true;

    for (idx, sql) in req.statements.iter().enumerate() {
        let trimmed = sql.trim();
        if trimmed.is_empty() || trimmed.starts_with("--") {
            continue;
        }
        match target_session
            .driver_session
            .execute_query(trimmed, &opts, CancellationToken::new())
            .await
        {
            Ok(res) => {
                executed += 1;
                let msg = res
                    .first()
                    .map(|r| r.message.clone())
                    .unwrap_or_else(|| "Executed".to_string());
                logs.push(SyncStatementLog {
                    index: idx + 1,
                    sql: trimmed.to_string(),
                    success: true,
                    message: msg,
                });
            }
            Err(e) => {
                all_ok = false;
                logs.push(SyncStatementLog {
                    index: idx + 1,
                    sql: trimmed.to_string(),
                    success: false,
                    message: e.message,
                });
                break;
            }
        }
    }

    if started_tx {
        if all_ok {
            let _ = target_session.driver_session.commit_transaction().await;
        } else {
            let _ = target_session.driver_session.rollback_transaction().await;
        }
    }

    Ok(SyncExecutionResult {
        succeeded: all_ok,
        statements_executed: executed,
        logs,
        duration_ms: start.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_col(name: &str, dtype: &str, nullable: bool, pk: bool) -> ColumnInfo {
        ColumnInfo {
            name: name.to_string(),
            data_type: dtype.to_string(),
            column_type: dtype.to_string(),
            ordinal_position: 1,
            is_nullable: nullable,
            default_value: None,
            is_primary_key: pk,
            is_auto_increment: false,
            is_generated: false,
            character_max_length: None,
            numeric_precision: None,
            numeric_scale: None,
            collation: None,
            comment: None,
        }
    }

    #[test]
    fn test_schema_diff_detects_missing_and_modified_columns() {
        let src = TableStructure {
            table: TableRef {
                database: Some("app".into()),
                schema: None,
                table: "users".into(),
            },
            columns: vec![
                make_col("id", "BIGINT", false, true),
                make_col("email", "VARCHAR(255)", false, false),
                make_col("phone", "VARCHAR(50)", true, false),
            ],
            primary_key_columns: vec!["id".into()],
            has_unique_identifier: true,
            comment: None,
        };

        let tgt = TableStructure {
            table: TableRef {
                database: Some("app".into()),
                schema: None,
                table: "users".into(),
            },
            columns: vec![
                make_col("id", "BIGINT", false, true),
                make_col("email", "VARCHAR(255)", true, false), // nullable differs
            ],
            primary_key_columns: vec!["id".into()],
            has_unique_identifier: true,
            comment: None,
        };

        let (diffs, sql_s2t, _sql_t2s, _destr) = diff_table_structures(
            "users",
            &src,
            &[],
            &tgt,
            &[],
            DatabaseEngine::Mysql,
            DatabaseEngine::Mysql,
            true,
            true,
        );

        assert_eq!(diffs.len(), 2);
        assert!(sql_s2t.iter().any(|s| s.contains("MODIFY COLUMN `email`")));
        assert!(sql_s2t.iter().any(|s| s.contains("ADD COLUMN `phone`")));
    }

    #[test]
    fn test_data_diff_detects_source_only_target_only_and_modified_rows() {
        let cols = vec!["id".to_string(), "name".to_string(), "score".to_string()];
        let keys = vec!["id".to_string()];
        let src_rows = vec![
            vec![serde_json::json!(1), serde_json::json!("Alice"), serde_json::json!(10)],
            vec![serde_json::json!(2), serde_json::json!("Bob_Updated"), serde_json::json!(25)],
            vec![serde_json::json!(3), serde_json::json!("Charlie"), serde_json::json!(30)],
        ];
        let tgt_rows = vec![
            vec![serde_json::json!(1), serde_json::json!("Alice"), serde_json::json!(10)],
            vec![serde_json::json!(2), serde_json::json!("Bob"), serde_json::json!(20)],
            vec![serde_json::json!(4), serde_json::json!("Diana"), serde_json::json!(40)],
        ];

        let tref = TableRef {
            database: None,
            schema: Some("public".into()),
            table: "players".into(),
        };

        let o = diff_keyed_datasets(
            &cols,
            &keys,
            src_rows,
            tgt_rows,
            &tref,
            &tref,
            DatabaseEngine::Postgres,
            DatabaseEngine::Postgres,
            false,
        )
        .unwrap();
        let (same, only_src, only_tgt, modified, diffs) = (o.same_count, o.only_in_source, o.only_in_target, o.different, o.rows);

        assert_eq!(same, 1);
        assert_eq!(only_src, 1);
        assert_eq!(only_tgt, 1);
        assert_eq!(modified, 1);
        assert_eq!(diffs.len(), 3);
        assert!(diffs
            .iter()
            .any(|d| d.status == CompareStatus::Different && d.sync_sql_source_to_target.starts_with("UPDATE")));
    }

    #[test]
    fn test_data_diff_full_row_mode_without_key() {
        let cols = vec!["a".to_string(), "b".to_string()];
        let r = |x: i64, y: &str| vec![serde_json::json!(x), serde_json::json!(y)];
        let src = vec![r(1, "x"), r(1, "x"), r(2, "y")];
        let tgt = vec![r(1, "x"), r(3, "z")];
        let tref = TableRef { database: None, schema: Some("public".into()), table: "t".into() };
        let o = diff_keyed_datasets(&cols, &[], src, tgt, &tref, &tref, DatabaseEngine::Postgres, DatabaseEngine::Postgres, true).unwrap();
        assert_eq!(o.same_count, 1);
        assert_eq!(o.only_in_source, 2);
        assert_eq!(o.only_in_target, 1);
        assert!(!o.notes.is_empty());
        assert!(o.rows.iter().any(|d| d.sync_sql_source_to_target.starts_with("INSERT") || d.sync_sql_source_to_target.starts_with("DELETE")));
    }}
