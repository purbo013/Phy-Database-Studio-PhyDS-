//! Cross-engine data transfer & explicit type mapping (Spec Section 12).
//!
//! Design rules (per spec):
//! * Every type conversion is explicit and surfaced as a warning in the preview; nothing is
//!   silently widened/narrowed.
//! * Binary columns are **not** transferred: drivers expose only a 64-byte hex preview of BLOB
//!   values, so copying them would silently corrupt data. They are created as nullable columns
//!   and filled with `NULL`, with a prominent warning.
//! * Destructive options (drop / truncate target) require `confirmed_destructive`.
//! * Nothing runs against a read-only target profile.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::connection::ManagedSession;
use crate::error::{AppError, AppResult, ErrorCategory};
use crate::models::{
    ColumnInfo, DataPreviewRequest, DataTransferMode, DataTransferRequest, DataTransferResult,
    DataTransferTableSpec, DatabaseEngine, QueryOptions, SortSpec, TableRef, TableTransferLog,
    TableTransferPlan, TransferPreviewRequest, TransferPreviewResult, TransferProgressSnapshot,
    TransferTableProgress, TypeMappingPreviewItem,
};
use crate::query::{qualified_table_name, quote_ident};

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    SmallInt,
    Int,
    BigInt,
    Bool,
    Decimal(u32, u32),
    Float,
    Double,
    Char(u32),
    Varchar(u32),
    Text,
    Blob,
    Date,
    Time,
    DateTime,
    TimestampTz,
    Json,
    Uuid,
}

#[derive(Debug, Clone)]
pub struct PlannedCol {
    pub name: String,
    pub ty: String,
    pub nullable: bool,
    pub auto_inc: bool,
    pub primary_key: bool,
    pub kind: Kind,
    pub default_expr: Option<String>,
}

fn family(e: DatabaseEngine) -> u8 {
    match e {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => 0,
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => 1,
        DatabaseEngine::Sqlite => 2,
        DatabaseEngine::Mssql => 3,
    }
}

/// Classifies a source column into an engine-neutral [`Kind`] plus warnings.
pub fn classify(col: &ColumnInfo, src: DatabaseEngine) -> (Kind, Vec<String>) {
    let mut w = Vec::new();
    let raw = col.data_type.trim().to_lowercase();
    let dt = raw.split('(').next().unwrap_or("").trim().to_string();
    let ct = col.column_type.to_lowercase();
    let unsigned = ct.contains("unsigned");
    let len = col
        .character_max_length
        .filter(|l| *l > 0)
        .map(|l| l as u32);

    let kind = match dt.as_str() {
        "tinyint" if ct.starts_with("tinyint(1)") => {
            w.push("tinyint(1) is interpreted as BOOLEAN.".to_string());
            Kind::Bool
        }
        "tinyint" | "year" => Kind::SmallInt,
        "smallint" | "int2" => {
            if unsigned {
                w.push("UNSIGNED SMALLINT widened to INT.".into());
                Kind::Int
            } else {
                Kind::SmallInt
            }
        }
        "int" | "integer" | "int4" | "mediumint" | "serial" => {
            if src == DatabaseEngine::Sqlite {
                Kind::BigInt
            } else if unsigned {
                w.push("UNSIGNED INT widened to BIGINT.".into());
                Kind::BigInt
            } else {
                Kind::Int
            }
        }
        "bigint" | "int8" | "bigserial" => {
            if unsigned {
                w.push("UNSIGNED BIGINT mapped to DECIMAL(20,0).".into());
                Kind::Decimal(20, 0)
            } else {
                Kind::BigInt
            }
        }
        "bit" | "bool" | "boolean" => Kind::Bool,
        "decimal" | "numeric" | "number" | "money" | "smallmoney" => {
            match (col.numeric_precision, col.numeric_scale) {
                (Some(p), s) if p > 0 => Kind::Decimal(p as u32, s.unwrap_or(0).max(0) as u32),
                _ => {
                    w.push("Unconstrained numeric mapped to DECIMAL(38,10); verify precision.".into());
                    Kind::Decimal(38, 10)
                }
            }
        }
        "float" if col.numeric_precision == Some(53) => Kind::Double,
        "float" | "real" | "float4" => Kind::Float,
        "double" | "double precision" | "float8" => Kind::Double,
        "varchar" | "nvarchar" | "character varying" | "varying character" | "string" | "varchar2"
        | "nvarchar2" => match len {
            Some(l) if l <= 65_535 => Kind::Varchar(l),
            _ => Kind::Text,
        },
        "char" | "nchar" | "character" | "bpchar" => Kind::Char(len.unwrap_or(1)),
        "text" | "tinytext" | "mediumtext" | "longtext" | "ntext" | "clob" | "citext" | "name" => {
            Kind::Text
        }
        "blob" | "tinyblob" | "mediumblob" | "longblob" | "bytea" | "binary" | "varbinary"
        | "image" | "bytes" => {
            w.push(
                "Binary data cannot be transferred losslessly; column is created nullable and filled with NULL."
                    .into(),
            );
            Kind::Blob
        }
        "date" => Kind::Date,
        "time" | "time without time zone" => Kind::Time,
        "datetime" | "datetime2" | "smalldatetime" | "timestamp" | "timestamp without time zone" => {
            Kind::DateTime
        }
        "timestamptz" | "timestamp with time zone" | "datetimeoffset" | "timetz" => {
            Kind::TimestampTz
        }
        "json" | "jsonb" => Kind::Json,
        "uuid" | "uniqueidentifier" => Kind::Uuid,
        "enum" | "set" => {
            w.push(format!("{} has no direct equivalent; mapped to text.", dt.to_uppercase()));
            Kind::Text
        }
        "" => {
            w.push("Column has no declared type; mapped to text.".into());
            Kind::Text
        }
        other => {
            w.push(format!(
                "Unrecognized source type '{}' mapped to text; verify values.",
                other.to_uppercase()
            ));
            Kind::Text
        }
    };
    (kind, w)
}

/// Renders a neutral [`Kind`] as a concrete type for the target engine.
pub fn render_type(kind: &Kind, tgt: DatabaseEngine, w: &mut Vec<String>) -> String {
    let clamp_dec = |p: u32, s: u32, max_p: u32, w: &mut Vec<String>| -> (u32, u32) {
        let mut p2 = p.clamp(1, max_p);
        if p2 != p {
            w.push(format!("Precision {} exceeds target maximum {}; clamped.", p, max_p));
        }
        let s2 = s.min(p2);
        if s2 != s {
            w.push(format!("Scale {} clamped to {}.", s, s2));
        }
        if p2 < s2 {
            p2 = s2;
        }
        (p2, s2)
    };

    match family(tgt) {
        0 => match kind {
            Kind::SmallInt => "SMALLINT".into(),
            Kind::Int => "INT".into(),
            Kind::BigInt => "BIGINT".into(),
            Kind::Bool => "TINYINT(1)".into(),
            Kind::Decimal(p, s) => {
                let (p, s) = clamp_dec(*p, (*s).min(30), 65, w);
                format!("DECIMAL({},{})", p, s)
            }
            Kind::Float => "FLOAT".into(),
            Kind::Double => "DOUBLE".into(),
            Kind::Char(n) if *n <= 255 => format!("CHAR({})", n),
            Kind::Char(n) | Kind::Varchar(n) if *n <= 16_000 => format!("VARCHAR({})", n),
            Kind::Char(_) | Kind::Varchar(_) | Kind::Text => "LONGTEXT".into(),
            Kind::Blob => "LONGBLOB".into(),
            Kind::Date => "DATE".into(),
            Kind::Time => "TIME(6)".into(),
            Kind::DateTime => "DATETIME(6)".into(),
            Kind::TimestampTz => {
                w.push("Time zone offset is dropped (DATETIME has no zone).".into());
                "DATETIME(6)".into()
            }
            Kind::Json => "JSON".into(),
            Kind::Uuid => "CHAR(36)".into(),
        },
        1 => match kind {
            Kind::SmallInt => "SMALLINT".into(),
            Kind::Int => "INTEGER".into(),
            Kind::BigInt => "BIGINT".into(),
            Kind::Bool => "BOOLEAN".into(),
            Kind::Decimal(p, s) => {
                let (p, s) = clamp_dec(*p, *s, 1000, w);
                format!("NUMERIC({},{})", p, s)
            }
            Kind::Float => "REAL".into(),
            Kind::Double => "DOUBLE PRECISION".into(),
            Kind::Char(n) => format!("CHAR({})", n),
            Kind::Varchar(n) => format!("VARCHAR({})", n),
            Kind::Text => "TEXT".into(),
            Kind::Blob => "BYTEA".into(),
            Kind::Date => "DATE".into(),
            Kind::Time => "TIME".into(),
            Kind::DateTime => "TIMESTAMP".into(),
            Kind::TimestampTz => "TIMESTAMPTZ".into(),
            Kind::Json => "JSONB".into(),
            Kind::Uuid => "UUID".into(),
        },
        2 => match kind {
            Kind::SmallInt | Kind::Int | Kind::BigInt | Kind::Bool => "INTEGER".into(),
            Kind::Decimal(..) => {
                w.push("SQLite NUMERIC has no fixed precision; large decimals may lose exactness.".into());
                "NUMERIC".into()
            }
            Kind::Float | Kind::Double => "REAL".into(),
            Kind::Char(_) | Kind::Varchar(_) | Kind::Text | Kind::Json | Kind::Uuid => "TEXT".into(),
            Kind::Blob => "BLOB".into(),
            Kind::Date | Kind::Time | Kind::DateTime | Kind::TimestampTz => {
                w.push("Date/time values are stored as ISO-8601 TEXT in SQLite.".into());
                "TEXT".into()
            }
        },
        _ => match kind {
            Kind::SmallInt => "SMALLINT".into(),
            Kind::Int => "INT".into(),
            Kind::BigInt => "BIGINT".into(),
            Kind::Bool => "BIT".into(),
            Kind::Decimal(p, s) => {
                let (p, s) = clamp_dec(*p, *s, 38, w);
                format!("DECIMAL({},{})", p, s)
            }
            Kind::Float => "REAL".into(),
            Kind::Double => "FLOAT".into(),
            Kind::Char(n) if *n <= 4000 => format!("NCHAR({})", n),
            Kind::Char(n) | Kind::Varchar(n) if *n <= 4000 => format!("NVARCHAR({})", n),
            Kind::Char(_) | Kind::Varchar(_) | Kind::Text => "NVARCHAR(MAX)".into(),
            Kind::Blob => "VARBINARY(MAX)".into(),
            Kind::Date => "DATE".into(),
            Kind::Time => "TIME".into(),
            Kind::DateTime => "DATETIME2".into(),
            Kind::TimestampTz => "DATETIMEOFFSET".into(),
            Kind::Json => {
                w.push("JSON is stored as NVARCHAR(MAX) (no native JSON type).".into());
                "NVARCHAR(MAX)".into()
            }
            Kind::Uuid => "UNIQUEIDENTIFIER".into(),
        },
    }
}

fn is_integer_type(ty: &str) -> bool {
    matches!(ty, "SMALLINT" | "INT" | "INTEGER" | "BIGINT")
}

/// Maps one source column onto the target engine.
pub fn map_column(
    col: &ColumnInfo,
    src: DatabaseEngine,
    tgt: DatabaseEngine,
    override_type: Option<&str>,
) -> (PlannedCol, Vec<String>) {
    let (kind, mut warnings) = classify(col, src);
    let mut ty;

    if let Some(o) = override_type.map(str::trim).filter(|s| !s.is_empty()) {
        ty = o.to_string();
        warnings.retain(|w| w.starts_with("Binary"));
        warnings.push(format!("Target type manually overridden to {}.", o));
    } else if family(src) == family(tgt) && kind != Kind::Blob {
        ty = col.column_type.clone();
        warnings.clear();
    } else {
        let mut extra = Vec::new();
        ty = render_type(&kind, tgt, &mut extra);
        // Key columns cannot be unbounded text on MySQL / SQL Server.
        if col.is_primary_key && matches!(kind, Kind::Text | Kind::Json) {
            match family(tgt) {
                0 => {
                    ty = "VARCHAR(255)".into();
                    extra.push("Primary-key text column limited to VARCHAR(255).".into());
                }
                3 => {
                    ty = "NVARCHAR(450)".into();
                    extra.push("Primary-key text column limited to NVARCHAR(450).".into());
                }
                _ => {}
            }
        }
        warnings.extend(extra);
    }

    let is_blob = kind == Kind::Blob;
    let default_expr = if col.is_auto_increment || is_blob {
        None
    } else {
        translate_portable_default(col.default_value.as_deref(), tgt, &kind)
    };
    (
        PlannedCol {
            name: col.name.clone(),
            ty,
            nullable: col.is_nullable || is_blob,
            auto_inc: col.is_auto_increment && !is_blob,
            primary_key: col.is_primary_key,
            kind,
            default_expr,
        },
        warnings,
    )
}

fn translate_portable_default(
    raw: Option<&str>,
    tgt: DatabaseEngine,
    kind: &Kind,
) -> Option<String> {
    let mut s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    // Strip outer parens commonly added by MSSQL/Postgres (e.g. `((0))` or `('active')`)
    while s.starts_with('(') && s.ends_with(')') && s.len() >= 2 {
        s = s[1..s.len() - 1].trim();
    }
    // Strip Postgres type cast suffix like `'active'::character varying`
    if let Some((head, _)) = s.split_once("::") {
        s = head.trim();
    }
    let upper = s.to_uppercase();
    if upper == "NULL" {
        return None;
    }
    if matches!(
        upper.as_str(),
        "CURRENT_TIMESTAMP" | "CURRENT_TIMESTAMP()" | "NOW()" | "GETDATE()" | "SYSDATETIME()"
    ) {
        return Some(match tgt {
            DatabaseEngine::Mssql => "GETDATE()".into(),
            _ => "CURRENT_TIMESTAMP".into(),
        });
    }
    if upper == "TRUE" || upper == "FALSE" {
        let b = upper == "TRUE";
        return Some(bool_lit(tgt, b));
    }
    if *kind == Kind::Bool && (s == "0" || s == "1") {
        return Some(bool_lit(tgt, s == "1"));
    }
    // Pure numeric literal
    if s.parse::<f64>().is_ok() {
        return Some(s.to_string());
    }
    // Single-quoted string literal (avoid engine function calls)
    if s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2 {
        let inner = &s[1..s.len() - 1];
        if !inner.contains('\'') || inner.replace("''", "").find('\'').is_none() {
            return Some(if tgt == DatabaseEngine::Mssql {
                format!("N{}", s)
            } else {
                s.to_string()
            });
        }
    }
    None
}

/// Builds `CREATE [UNIQUE] INDEX` statements for non-PK indexes.
pub fn build_index_ddls(
    tgt: DatabaseEngine,
    fq_name: &str,
    indexes: &[crate::models::IndexInfo],
    cols: &[PlannedCol],
) -> Vec<String> {
    let blob_cols: std::collections::HashSet<&str> = cols
        .iter()
        .filter(|c| c.kind == Kind::Blob)
        .map(|c| c.name.as_str())
        .collect();
    let mut out = Vec::new();
    for idx in indexes {
        if idx.is_primary || idx.columns.is_empty() || idx.name.trim().is_empty() {
            continue;
        }
        if idx.columns.iter().any(|c| blob_cols.contains(c.as_str())) {
            continue;
        }
        let unique = if idx.is_unique { "UNIQUE " } else { "" };
        let col_list: Vec<String> = idx
            .columns
            .iter()
            .map(|c| quote_ident(c, tgt))
            .collect();
        out.push(format!(
            "CREATE {}INDEX {} ON {} ({});",
            unique,
            quote_ident(idx.name.trim(), tgt),
            fq_name,
            col_list.join(", ")
        ));
    }
    out
}

/// Builds a `CREATE TABLE` statement in the target dialect.
pub fn build_create_table(
    tgt: DatabaseEngine,
    fq_name: &str,
    cols: &[PlannedCol],
    pks: &[String],
) -> String {
    let sqlite_inline_pk = tgt == DatabaseEngine::Sqlite
        && pks.len() == 1
        && cols
            .iter()
            .any(|c| c.name == pks[0] && c.auto_inc && is_integer_type(&c.ty.to_uppercase()));

    let mut lines = Vec::with_capacity(cols.len() + 1);
    for c in cols {
        let q = quote_ident(&c.name, tgt);
        let not_null = !c.nullable || c.primary_key;
        let ty_upper = c.ty.to_uppercase();
        let mut def = match family(tgt) {
            0 => {
                let mut d = format!("{} {}", q, c.ty);
                d.push_str(if not_null { " NOT NULL" } else { " NULL" });
                if c.auto_inc {
                    d.push_str(" AUTO_INCREMENT");
                }
                d
            }
            1 => {
                if c.auto_inc && is_integer_type(&ty_upper) {
                    format!("{} {} GENERATED BY DEFAULT AS IDENTITY", q, c.ty)
                } else {
                    let mut d = format!("{} {}", q, c.ty);
                    if not_null {
                        d.push_str(" NOT NULL");
                    }
                    d
                }
            }
            2 => {
                if sqlite_inline_pk && c.name == pks[0] {
                    format!("{} INTEGER PRIMARY KEY AUTOINCREMENT", q)
                } else {
                    let mut d = format!("{} {}", q, c.ty);
                    if not_null {
                        d.push_str(" NOT NULL");
                    }
                    d
                }
            }
            _ => {
                let mut d = format!("{} {}", q, c.ty);
                if c.auto_inc && is_integer_type(&ty_upper) {
                    d.push_str(" IDENTITY(1,1)");
                }
                d.push_str(if not_null { " NOT NULL" } else { " NULL" });
                d
            }
        };
        if let Some(ref dflt) = c.default_expr {
            if !c.auto_inc {
                def.push_str(&format!(" DEFAULT {}", dflt));
            }
        }
        def.insert_str(0, "  ");
        lines.push(def);
    }
    if !pks.is_empty() && !sqlite_inline_pk {
        let list: Vec<String> = pks.iter().map(|p| quote_ident(p, tgt)).collect();
        lines.push(format!("  PRIMARY KEY ({})", list.join(", ")));
    }
    format!("CREATE TABLE {} (\n{}\n);", fq_name, lines.join(",\n"))
}

fn bool_lit(engine: DatabaseEngine, b: bool) -> String {
    match engine {
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
            if b { "TRUE" } else { "FALSE" }.to_string()
        }
        _ => if b { "1" } else { "0" }.to_string(),
    }
}

fn quote_string(engine: DatabaseEngine, s: &str) -> String {
    let esc = if matches!(engine, DatabaseEngine::Mysql | DatabaseEngine::Mariadb) {
        s.replace('\\', "\\\\").replace('\'', "''")
    } else {
        s.replace('\'', "''")
    };
    if engine == DatabaseEngine::Mssql {
        format!("N'{}'", esc)
    } else {
        format!("'{}'", esc)
    }
}

/// Renders a JSON cell as a literal in the target dialect.
pub fn sql_literal(engine: DatabaseEngine, v: &Value, as_bool: bool) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Bool(b) => bool_lit(engine, *b),
        Value::Number(n) => {
            if as_bool {
                if let Some(i) = n.as_i64() {
                    return bool_lit(engine, i != 0);
                }
            }
            n.to_string()
        }
        Value::String(s) => {
            if as_bool {
                match s.to_lowercase().as_str() {
                    "1" | "true" | "t" => return bool_lit(engine, true),
                    "0" | "false" | "f" => return bool_lit(engine, false),
                    _ => {}
                }
            }
            quote_string(engine, s)
        }
        other => quote_string(engine, &other.to_string()),
    }
}

fn drop_table_sql(engine: DatabaseEngine, fq: &str) -> String {
    if engine == DatabaseEngine::Mssql {
        format!("IF OBJECT_ID(N'{}', N'U') IS NOT NULL DROP TABLE {};", fq.replace('\'', "''"), fq)
    } else {
        format!("DROP TABLE IF EXISTS {};", fq)
    }
}

fn clear_table_sql(engine: DatabaseEngine, fq: &str) -> String {
    if engine == DatabaseEngine::Sqlite {
        format!("DELETE FROM {};", fq)
    } else {
        format!("TRUNCATE TABLE {};", fq)
    }
}

struct TablePlan {
    plan: TableTransferPlan,
    cols: Vec<PlannedCol>,
    index_ddls: Vec<String>,
    create_table_ddl: String,
    source_structure: crate::models::TableStructure,
    target_ref: TableRef,
}

async fn plan_table(
    src: &ManagedSession,
    tgt: &ManagedSession,
    spec: &DataTransferTableSpec,
    src_db: &Option<String>,
    src_schema: &Option<String>,
    tgt_db: &Option<String>,
    tgt_schema: &Option<String>,
    estimates: &HashMap<String, u64>,
) -> AppResult<TablePlan> {
    let src_engine = src.profile.engine;
    let tgt_engine = tgt.profile.engine;
    let src_ref = TableRef {
        database: src_db.clone(),
        schema: src_schema.clone(),
        table: spec.source_table.clone(),
    };
    let structure = src.driver_session.get_table_structure(&src_ref).await?;
    let target_ref = TableRef {
        database: tgt_db.clone(),
        schema: tgt_schema.clone(),
        table: spec.target_table.trim().to_string(),
    };
    if target_ref.table.is_empty() {
        return Err(AppError::validation("Target table name cannot be empty."));
    }

    let mut cols = Vec::with_capacity(structure.columns.len());
    let mut items = Vec::with_capacity(structure.columns.len());
    let mut warnings = Vec::new();
    for c in &structure.columns {
        let (pc, ws) = map_column(
            c,
            src_engine,
            tgt_engine,
            spec.column_overrides.get(&c.name).map(|s| s.as_str()),
        );
        items.push(TypeMappingPreviewItem {
            column_name: c.name.clone(),
            source_type: c.column_type.clone(),
            target_type: pc.ty.clone(),
            nullable: pc.nullable,
            primary_key: pc.primary_key,
            warning: if ws.is_empty() { None } else { Some(ws.join(" ")) },
        });
        for w in &ws {
            warnings.push(format!("{}: {}", c.name, w));
        }
        cols.push(pc);
    }

    if structure.primary_key_columns.is_empty() {
        warnings.push(
            "Source table has no primary key; rows are paged without a unique ordering. Run on quiescent data."
                .into(),
        );
    } else if structure.primary_key_columns.len() > 1 && src_engine != DatabaseEngine::Mssql {
        warnings.push(
            "Composite primary key: pagination is not strictly ordered. Run on quiescent data.".into(),
        );
    }
    if structure.columns.iter().any(|c| c.default_value.is_some()) {
        warnings.push("Column DEFAULT expressions are not transferred.".into());
    }
    if cols.iter().any(|c| c.auto_inc)
        && matches!(
            family(tgt_engine),
            1 | 3
        )
    {
        warnings.push(
            "Identity/sequence counters on the target are not re-seeded after load.".into(),
        );
    }
    if family(src_engine) != family(tgt_engine) {
        warnings.push(
            "Indexes, foreign keys, unique and check constraints are not recreated (primary key only).".into(),
        );
    }

    let fq = qualified_table_name(&target_ref, tgt_engine);
    let create_table_ddl = build_create_table(tgt_engine, &fq, &cols, &structure.primary_key_columns);
    let indexes = src
        .driver_session
        .get_table_indexes(&src_ref)
        .await
        .unwrap_or_default();
    let index_ddls = build_index_ddls(tgt_engine, &fq, &indexes, &cols);
    let preview_ddl = if index_ddls.is_empty() {
        create_table_ddl.clone()
    } else {
        format!("{}\n{}", create_table_ddl, index_ddls.join("\n"))
    };

    Ok(TablePlan {
        plan: TableTransferPlan {
            source_table: spec.source_table.clone(),
            target_table: target_ref.table.clone(),
            estimated_rows: estimates.get(&spec.source_table).copied(),
            columns: items,
            generated_create_ddl: preview_ddl,
            warnings,
        },
        cols,
        index_ddls,
        create_table_ddl,
        source_structure: structure,
        target_ref,
    })
}

async fn row_estimates(
    src: &ManagedSession,
    db: &Option<String>,
    schema: &Option<String>,
) -> HashMap<String, u64> {
    match src
        .driver_session
        .list_objects(db.as_deref(), schema.as_deref())
        .await
    {
        Ok(o) => o
            .tables
            .into_iter()
            .filter_map(|t| t.row_estimate.filter(|r| *r >= 0).map(|r| (t.name, r as u64)))
            .collect(),
        Err(_) => HashMap::new(),
    }
}

/// Dry-run: previews type mapping, DDL, and warnings without touching the target.
pub async fn preview_transfer(
    src: &ManagedSession,
    tgt: &ManagedSession,
    req: &TransferPreviewRequest,
) -> AppResult<TransferPreviewResult> {
    if req.tables.is_empty() {
        return Err(AppError::validation("Select at least one table to transfer."));
    }
    let estimates = row_estimates(src, &req.source_database, &req.source_schema).await;
    let mut plans = Vec::with_capacity(req.tables.len());
    let mut total_warnings = 0usize;
    for t in &req.tables {
        let spec = DataTransferTableSpec {
            source_table: t.clone(),
            target_table: t.clone(),
            column_overrides: HashMap::new(),
        };
        let tp = plan_table(
            src,
            tgt,
            &spec,
            &req.source_database,
            &req.source_schema,
            &req.target_database,
            &req.target_schema,
            &estimates,
        )
        .await?;
        total_warnings += tp.plan.warnings.len();
        plans.push(tp.plan);
    }
    Ok(TransferPreviewResult {
        source_engine: src.profile.engine,
        target_engine: tgt.profile.engine,
        plans,
        total_warnings,
    })
}

fn target_opts(db: &Option<String>) -> QueryOptions {
    QueryOptions {
        database: db.clone(),
        limit: None,
        timeout_secs: Some(300),
        confirmed_destructive: true,
        explain: false,
        explain_analyze: false,
    }
}

const MAX_ROWS_PER_INSERT: usize = 2500;
const DEFAULT_MAX_INSERT_SQL_BYTES: usize = 3_500_000;
const PARALLEL_TABLE_WORKERS: usize = 4;

async fn detect_max_insert_bytes(tgt: &ManagedSession) -> usize {
    if !matches!(
        tgt.profile.engine,
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb
    ) {
        return DEFAULT_MAX_INSERT_SQL_BYTES;
    }
    let opts = target_opts(&None);
    if let Ok(stmts) = tgt
        .driver_session
        .execute_query(
            "SHOW VARIABLES LIKE 'max_allowed_packet';",
            &opts,
            CancellationToken::new(),
        )
        .await
    {
        if let Some(first) = stmts.first() {
            if let Some(row) = first.rows.first() {
                if let Some(val) = row.get(1) {
                    let parsed = val
                        .as_u64()
                        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<u64>().ok()));
                    if let Some(pkt) = parsed {
                        return ((pkt * 70) / 100).clamp(512_000, 4_000_000) as usize;
                    }
                }
            }
        }
    }
    DEFAULT_MAX_INSERT_SQL_BYTES
}

fn source_opts(db: &Option<String>) -> QueryOptions {
    QueryOptions {
        database: db.clone(),
        limit: None,
        timeout_secs: Some(300),
        confirmed_destructive: false,
        explain: false,
        explain_analyze: false,
    }
}

fn wrap_transaction_statements(tgt_engine: DatabaseEngine, chunks: &[(usize, String)]) -> Vec<String> {
    let mut stmts = Vec::with_capacity(chunks.len() + 2);
    let begin = match tgt_engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => "START TRANSACTION;",
        DatabaseEngine::Mssql => "BEGIN TRANSACTION;",
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb | DatabaseEngine::Sqlite => "BEGIN;",
    };
    stmts.push(begin.to_string());
    for (_, s) in chunks {
        stmts.push(s.clone());
    }
    stmts.push("COMMIT;".to_string());
    stmts
}

fn build_insert_chunks(
    rows: &[Vec<Value>],
    transferable: &[&PlannedCol],
    col_idx: &[usize],
    tgt_engine: DatabaseEngine,
    fq: &str,
    col_list: &str,
    has_identity: bool,
    max_insert_bytes: usize,
) -> Vec<(usize, String)> {
    let mut chunks = Vec::new();
    let prefix = format!("INSERT INTO {} ({}) VALUES ", fq, col_list);
    let mut current_values: Vec<String> = Vec::new();
    let mut current_bytes = prefix.len() + 2;

    for row in rows {
        let cells: Vec<String> = transferable
            .iter()
            .zip(col_idx)
            .map(|(c, i)| {
                sql_literal(
                    tgt_engine,
                    row.get(*i).unwrap_or(&Value::Null),
                    c.kind == Kind::Bool,
                )
            })
            .collect();
        let row_sql = format!("({})", cells.join(", "));
        let add_bytes = row_sql.len() + 2;

        if !current_values.is_empty()
            && (current_values.len() >= MAX_ROWS_PER_INSERT
                || current_bytes + add_bytes > max_insert_bytes)
        {
            let count = current_values.len();
            let insert = format!("{}{};", prefix, current_values.join(", "));
            let script = if has_identity {
                format!(
                    "SET IDENTITY_INSERT {fq} ON; {insert} SET IDENTITY_INSERT {fq} OFF;",
                    fq = fq,
                    insert = insert
                )
            } else {
                insert
            };
            chunks.push((count, script));
            current_values.clear();
            current_bytes = prefix.len() + 2;
        }

        current_bytes += add_bytes;
        current_values.push(row_sql);
    }

    if !current_values.is_empty() {
        let count = current_values.len();
        let insert = format!("{}{};", prefix, current_values.join(", "));
        let script = if has_identity {
            format!(
                "SET IDENTITY_INSERT {fq} ON; {insert} SET IDENTITY_INSERT {fq} OFF;",
                fq = fq,
                insert = insert
            )
        } else {
            insert
        };
        chunks.push((count, script));
    }

    chunks
}

async fn fetch_transfer_page(
    src: &ManagedSession,
    src_ref: &TableRef,
    src_opts: &QueryOptions,
    select_col_list: &str,
    keyset_pk_col: Option<&str>,
    last_pk_literal: Option<&str>,
    sort_col: Option<&str>,
    offset: u64,
    page_size: u32,
    cancel: &CancellationToken,
) -> AppResult<(Vec<String>, Vec<Vec<Value>>)> {
    let src_engine = src.profile.engine;
    if src_engine == DatabaseEngine::Mssql {
        let page_no = (offset / (page_size as u64)).saturating_add(1) as u32;
        let page = src
            .driver_session
            .preview_table_data(&DataPreviewRequest {
                table: src_ref.clone(),
                page: page_no,
                page_size,
                sort: sort_col.map(|c| SortSpec {
                    column: c.to_string(),
                    direction: "ASC".into(),
                }),
                filter: None,
                quick_search: None,
            })
            .await?;
        let cols = page.columns.into_iter().map(|c| c.name).collect();
        return Ok((cols, page.rows));
    }

    let src_fq = qualified_table_name(src_ref, src_engine);
    let sql = if let Some(pk) = keyset_pk_col {
        let pk_q = quote_ident(pk, src_engine);
        if let Some(last_lit) = last_pk_literal {
            format!(
                "SELECT {} FROM {} WHERE {} > {} ORDER BY {} ASC LIMIT {};",
                select_col_list, src_fq, pk_q, last_lit, pk_q, page_size
            )
        } else {
            format!(
                "SELECT {} FROM {} ORDER BY {} ASC LIMIT {};",
                select_col_list, src_fq, pk_q, page_size
            )
        }
    } else if let Some(pk) = sort_col {
        let pk_q = quote_ident(pk, src_engine);
        format!(
            "SELECT {} FROM {} ORDER BY {} ASC LIMIT {} OFFSET {};",
            select_col_list, src_fq, pk_q, page_size, offset
        )
    } else {
        format!(
            "SELECT {} FROM {} LIMIT {} OFFSET {};",
            select_col_list, src_fq, page_size, offset
        )
    };

    let mut stmts = src
        .driver_session
        .execute_query(&sql, src_opts, cancel.clone())
        .await?;
    let first = stmts.drain(..).next().ok_or_else(|| {
        AppError::new(
            ErrorCategory::InternalError,
            "Source query returned no result set.",
        )
    })?;
    let cols = first.columns.into_iter().map(|c| c.name).collect();
    Ok((cols, first.rows))
}

pub type TransferProgressMap = Mutex<HashMap<String, TransferProgressSnapshot>>;

fn update_transfer_progress(
    progress: Option<(&TransferProgressMap, &str)>,
    updater: impl FnOnce(&mut TransferProgressSnapshot),
) {
    if let Some((map, job_id)) = progress {
        if let Ok(mut guard) = map.lock() {
            if let Some(entry) = guard.get_mut(job_id) {
                updater(entry);
            }
        }
    }
}

fn major_version_from_str(ver: &str) -> Option<u32> {
    for token in ver.split(|c: char| !c.is_ascii_digit() && c != '.') {
        if let Some((maj, _)) = token.split_once('.') {
            if let Ok(n) = maj.parse::<u32>() {
                if n > 0 {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn sanitize_mysql_ddl_for_compat(ddl: &str) -> (String, Vec<String>) {
    let mut out = ddl.to_string();
    let mut notes = Vec::new();

    if out.to_uppercase().contains(" JSON") {
        let re = regex::Regex::new(r"(?i)\bJSON\b").unwrap();
        out = re.replace_all(&out, "LONGTEXT").into_owned();
        notes.push("Tipe kolom JSON disesuaikan menjadi LONGTEXT agar kompatibel dengan versi MySQL target.".into());
    }
    if out.contains("utf8mb4_0900_") || out.contains("utf8mb4_uca1400_") {
        let re = regex::Regex::new(r"(?i)utf8mb4_(0900|uca1400)_[a-z0-9_]+").unwrap();
        out = re.replace_all(&out, "utf8mb4_general_ci").into_owned();
        notes.push("Collation MySQL 8 (utf8mb4_0900_*) disesuaikan menjadi utf8mb4_general_ci.".into());
    }
    if out.contains("utf8mb3") {
        out = out.replace("utf8mb3", "utf8");
        notes.push("Charset utf8mb3 disesuaikan menjadi utf8 agar kompatibel dengan MySQL 5.".into());
    }
    (out, notes)
}

fn strip_incompatible_defaults(ddl: &str) -> String {
    // Strip DEFAULT CURRENT_TIMESTAMP(...) or DEFAULT (...) expression defaults that older MySQL 5 rejects
    let re_expr = regex::Regex::new(r"(?i)\s+DEFAULT\s+\([^)]+\)").unwrap();
    let step1 = re_expr.replace_all(ddl, "").into_owned();
    let re_ts = regex::Regex::new(r"(?i)\s+DEFAULT\s+CURRENT_TIMESTAMP(\(\d*\))?").unwrap();
    re_ts.replace_all(&step1, "").into_owned()
}

fn sanitize_zero_dates_in_sql(sql: &str) -> (String, bool) {
    let mut changed = false;
    let mut out = sql.to_string();
    for pat in ["'0000-00-00 00:00:00'", "'0000-00-00'"] {
        if out.contains(pat) {
            out = out.replace(pat, "NULL");
            changed = true;
        }
    }
    (out, changed)
}

async fn transfer_one(
    src: &ManagedSession,
    tgt: &ManagedSession,
    src_ver: &str,
    tgt_ver: &str,
    max_insert_bytes: usize,
    req: &DataTransferRequest,
    spec: &DataTransferTableSpec,
    estimates: &HashMap<String, u64>,
    cancel: &CancellationToken,
    log: &mut TableTransferLog,
    progress: Option<(&TransferProgressMap, &str, usize)>,
) -> AppResult<()> {
    let src_engine = src.profile.engine;
    let tgt_engine = tgt.profile.engine;
    let tp = plan_table(
        src,
        tgt,
        spec,
        &req.source_database,
        &req.source_schema,
        &req.target_database,
        &req.target_schema,
        estimates,
    )
    .await?;
    let fq = qualified_table_name(&tp.target_ref, tgt_engine);
    let opts = target_opts(&req.target_database);

    // Carry over column type-mapping warnings into transfer log so user sees exact adjustments
    for w in &tp.plan.warnings {
        if !log.warnings.contains(w) {
            log.warnings.push(w.clone());
        }
    }

    // Detect engine/version differences (e.g. MySQL 5 vs MySQL 8) and relax MySQL session guards
    let is_mysql_tgt = matches!(tgt_engine, DatabaseEngine::Mysql | DatabaseEngine::Mariadb);
    let src_maj = major_version_from_str(src_ver);
    let tgt_maj = major_version_from_str(tgt_ver);
    if src_engine != tgt_engine {
        log.warnings.push(format!(
            "Lintas engine ({:?} → {:?}): tipe kolom & sintaks DDL disesuaikan otomatis.",
            src_engine, tgt_engine
        ));
    } else if src_maj.is_some() && tgt_maj.is_some() && src_maj != tgt_maj {
        log.warnings.push(format!(
            "Beda versi server ({} → {}): mode kompatibilitas aktif (penyesuaian DDL, collation, dan strict mode).",
            src_ver, tgt_ver
        ));
    }

    if is_mysql_tgt {
        let _ = tgt
            .driver_session
            .execute_query(
                "SET FOREIGN_KEY_CHECKS = 0; SET UNIQUE_CHECKS = 0; SET SESSION sql_mode = 'NO_AUTO_VALUE_ON_ZERO';",
                &opts,
                cancel.clone(),
            )
            .await;
    }

    let mut exists = tgt
        .driver_session
        .get_table_structure(&tp.target_ref)
        .await
        .map(|s| !s.columns.is_empty())
        .unwrap_or(false);

    if req.mode != DataTransferMode::DataOnly {
        if exists && req.drop_target_first {
            let drop_sql = match tgt_engine {
                DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
                    format!("DROP TABLE IF EXISTS {} CASCADE;", fq)
                }
                _ => drop_table_sql(tgt_engine, &fq),
            };
            tgt.driver_session
                .execute_query(&drop_sql, &opts, cancel.clone())
                .await?;
            exists = false;
        }
        if exists && req.mode == DataTransferMode::SchemaOnly {
            if is_mysql_tgt {
                let _ = tgt
                    .driver_session
                    .execute_query(
                        "SET FOREIGN_KEY_CHECKS = 1; SET UNIQUE_CHECKS = 1;",
                        &opts,
                        CancellationToken::new(),
                    )
                    .await;
            }
            return Err(AppError::validation(format!(
                "Target table '{}' already exists. Enable 'drop target first' to recreate it.",
                tp.target_ref.table
            )));
        }
    }
    let mut created_new_table = false;
    if !exists && (req.mode != DataTransferMode::DataOnly || req.create_target_if_missing) {
        let create_res = tgt
            .driver_session
            .execute_query(&tp.create_table_ddl, &opts, cancel.clone())
            .await;
        if let Err(first_err) = create_res {
            if is_mysql_tgt {
                let (mut compat_ddl, compat_notes) =
                    sanitize_mysql_ddl_for_compat(&tp.create_table_ddl);
                let retry1 = if compat_ddl != tp.create_table_ddl {
                    tgt.driver_session
                        .execute_query(&compat_ddl, &opts, cancel.clone())
                        .await
                } else {
                    Err(first_err.clone())
                };
                match retry1 {
                    Ok(_) => {
                        log.warnings.extend(compat_notes);
                    }
                    Err(_) => {
                        compat_ddl = strip_incompatible_defaults(&compat_ddl);
                        tgt.driver_session
                            .execute_query(&compat_ddl, &opts, cancel.clone())
                            .await
                            .map_err(|_| first_err)?;
                        log.warnings.extend(compat_notes);
                        log.warnings.push(
                            "Ekspresi DEFAULT yang tidak didukung versi MySQL target dilewati agar tabel tetap bisa dibuat."
                                .into(),
                        );
                    }
                }
            } else {
                return Err(first_err);
            }
        }
        // Defer secondary indexes until after data load when transferring rows
        if req.mode == DataTransferMode::SchemaOnly {
            for idx_sql in &tp.index_ddls {
                if let Err(idx_err) = tgt
                    .driver_session
                    .execute_query(idx_sql, &opts, cancel.clone())
                    .await
                {
                    log.warnings.push(format!(
                        "Index dilewati karena tidak kompatibel dengan target: {}",
                        idx_err.message
                    ));
                }
            }
        } else {
            created_new_table = true;
        }
        log.schema_created = true;
        exists = true;
    }
    if !exists {
        return Err(AppError::validation(format!(
            "Target table '{}' does not exist. Enable 'create target table' or choose Schema + Data.",
            tp.target_ref.table
        )));
    }
    if req.mode == DataTransferMode::SchemaOnly {
        return Ok(());
    }

    if req.truncate_target_first {
        tgt.driver_session
            .execute_query(&clear_table_sql(tgt_engine, &fq), &opts, cancel.clone())
            .await?;
    }

    // Transfer-eligible columns (binary columns are intentionally excluded -> NULL).
    let transferable: Vec<&PlannedCol> = tp.cols.iter().filter(|c| c.kind != Kind::Blob).collect();
    if transferable.is_empty() {
        return Err(AppError::validation("No transferable columns in this table."));
    }
    let col_list = transferable
        .iter()
        .map(|c| quote_ident(&c.name, tgt_engine))
        .collect::<Vec<_>>()
        .join(", ");
    let src_select_cols = transferable
        .iter()
        .map(|c| quote_ident(&c.name, src_engine))
        .collect::<Vec<_>>()
        .join(", ");
    let has_identity = tgt_engine == DatabaseEngine::Mssql && transferable.iter().any(|c| c.auto_inc);
    let src_ref = tp.source_structure.table.clone();

    // Fast Path (SQLyog-style): Same-host server-side INSERT INTO ... SELECT ... (zero client data transfer)
    let same_host = src.profile.id == tgt.profile.id && src_engine == tgt_engine;
    let can_server_side_copy = same_host
        && (matches!(
            tgt_engine,
            DatabaseEngine::Mysql
                | DatabaseEngine::Mariadb
                | DatabaseEngine::Sqlite
                | DatabaseEngine::Mssql
        ) || (matches!(
            tgt_engine,
            DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb
        ) && req.source_database == req.target_database));

    if can_server_side_copy {
        let src_fq = qualified_table_name(&src_ref, src_engine);
        let direct_insert = format!(
            "INSERT INTO {} ({}) SELECT {} FROM {};",
            fq, col_list, src_select_cols, src_fq
        );
        let direct_script = if has_identity {
            format!(
                "SET IDENTITY_INSERT {fq} ON; {direct_insert} SET IDENTITY_INSERT {fq} OFF;",
                fq = fq,
                direct_insert = direct_insert
            )
        } else {
            direct_insert
        };
        if let Ok(stmts) = tgt
            .driver_session
            .execute_query(&direct_script, &opts, cancel.clone())
            .await
        {
            let affected = stmts
                .iter()
                .filter_map(|s| s.affected_rows)
                .sum::<u64>();
            let transferred = if affected > 0 {
                affected
            } else {
                estimates.get(&spec.source_table).copied().unwrap_or(0)
            };
            log.rows_transferred = transferred;
            if let Some((map, jid, t_idx)) = progress {
                update_transfer_progress(Some((map, jid)), |p| {
                    if let Some(tp_prog) = p.tables.get_mut(t_idx) {
                        let prev = tp_prog.rows_transferred;
                        tp_prog.rows_transferred = transferred;
                        if transferred > prev {
                            p.total_rows_transferred += transferred - prev;
                        }
                    }
                });
            }
            if created_new_table {
                for idx_sql in &tp.index_ddls {
                    if let Err(idx_err) = tgt
                        .driver_session
                        .execute_query(idx_sql, &opts, cancel.clone())
                        .await
                    {
                        log.warnings.push(format!(
                            "Index dilewati karena tidak kompatibel dengan target: {}",
                            idx_err.message
                        ));
                    }
                }
            }
            if is_mysql_tgt {
                let _ = tgt
                    .driver_session
                    .execute_query(
                        "SET FOREIGN_KEY_CHECKS = 1; SET UNIQUE_CHECKS = 1;",
                        &opts,
                        CancellationToken::new(),
                    )
                    .await;
            }
            return Ok(());
        }
    }

    let page_size = req.batch_size.clamp(100, 5000);
    let single_pk = if tp.source_structure.primary_key_columns.len() == 1 {
        Some(tp.source_structure.primary_key_columns[0].as_str())
    } else {
        None
    };
    let keyset_pk = single_pk.filter(|pk| {
        transferable
            .iter()
            .find(|c| c.name == *pk)
            .map(|c| matches!(c.kind, Kind::SmallInt | Kind::Int | Kind::BigInt))
            .unwrap_or(false)
    });
    let src_opts = source_opts(&req.source_database);

    let (mut cur_cols, mut cur_rows) = fetch_transfer_page(
        src,
        &src_ref,
        &src_opts,
        &src_select_cols,
        keyset_pk,
        None,
        single_pk,
        0,
        page_size,
        cancel,
    )
    .await?;

    let mut page_no = 1u32;
    let mut offset: u64 = 0;

    while !cur_rows.is_empty() {
        if cancel.is_cancelled() {
            log.status = "cancelled".into();
            if is_mysql_tgt {
                let _ = tgt
                    .driver_session
                    .execute_query(
                        "SET FOREIGN_KEY_CHECKS = 1; SET UNIQUE_CHECKS = 1;",
                        &opts,
                        CancellationToken::new(),
                    )
                    .await;
            }
            return Ok(());
        }

        let idx: Vec<usize> = transferable
            .iter()
            .map(|c| {
                cur_cols
                    .iter()
                    .position(|m| m == &c.name)
                    .ok_or_else(|| {
                        AppError::new(
                            ErrorCategory::InternalError,
                            format!("Column '{}' missing from source result.", c.name),
                        )
                    })
            })
            .collect::<AppResult<_>>()?;

        let fetched = cur_rows.len();
        let has_more = fetched == page_size as usize;
        let next_last_pk_lit = if has_more {
            keyset_pk.and_then(|pk_name| {
                let pos = cur_cols.iter().position(|m| m == pk_name)?;
                let val = cur_rows.last()?.get(pos)?;
                if val.is_null() {
                    None
                } else {
                    Some(sql_literal(src_engine, val, false))
                }
            })
        } else {
            None
        };
        let next_offset = offset + fetched as u64;

        let chunks = build_insert_chunks(
            &cur_rows,
            &transferable,
            &idx,
            tgt_engine,
            &fq,
            &col_list,
            has_identity,
            max_insert_bytes,
        );

        let can_tx_batch = !req.continue_on_error
            || !matches!(tgt_engine, DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb);
        let tx_stmts = if can_tx_batch && !chunks.is_empty() {
            Some(wrap_transaction_statements(tgt_engine, &chunks))
        } else {
            None
        };

        let insert_fut = async {
            if let Some(ref stmts) = tx_stmts {
                if tgt
                    .driver_session
                    .execute_raw_batch(stmts, &opts, cancel.clone())
                    .await
                    .is_ok()
                {
                    let total_in_page: usize = chunks.iter().map(|(c, _)| *c).sum();
                    return Ok((total_in_page as u64, false));
                }
            }
            // Fallback per-chunk (handles zero-date auto-heal, continue_on_error, or granular error)
            let mut added = 0u64;
            for (row_count, script) in &chunks {
                if cancel.is_cancelled() {
                    return Ok((added, true));
                }
                match tgt
                    .driver_session
                    .execute_query(script, &opts, cancel.clone())
                    .await
                {
                    Ok(_) => added += *row_count as u64,
                    Err(e) => {
                        if has_identity {
                            let _ = tgt
                                .driver_session
                                .execute_query(
                                    &format!("SET IDENTITY_INSERT {} OFF;", fq),
                                    &opts,
                                    CancellationToken::new(),
                                )
                                .await;
                        }
                        if e.category == ErrorCategory::QueryCancelled {
                            return Ok((added, true));
                        }
                        if is_mysql_tgt {
                            let (sanitized, changed) = sanitize_zero_dates_in_sql(script);
                            if changed
                                && tgt
                                    .driver_session
                                    .execute_query(&sanitized, &opts, cancel.clone())
                                    .await
                                    .is_ok()
                            {
                                added += *row_count as u64;
                                let note = "Nilai tanggal '0000-00-00' disesuaikan menjadi NULL agar diterima oleh MySQL target.".to_string();
                                if !log.warnings.contains(&note) {
                                    log.warnings.push(note);
                                }
                                continue;
                            }
                        }
                        log.batches_failed += 1;
                        if log.errors.len() < 20 {
                            log.errors.push(format!(
                                "Page {} batch failed ({} rows): {}",
                                page_no, row_count, e.message
                            ));
                        }
                        if !req.continue_on_error {
                            return Err(e);
                        }
                    }
                }
            }
            Ok((added, false))
        };

        let prefetch_fut = async {
            if has_more && !cancel.is_cancelled() {
                let effective_keyset = if next_last_pk_lit.is_some() { keyset_pk } else { None };
                fetch_transfer_page(
                    src,
                    &src_ref,
                    &src_opts,
                    &src_select_cols,
                    effective_keyset,
                    next_last_pk_lit.as_deref(),
                    single_pk,
                    next_offset,
                    page_size,
                    cancel,
                )
                .await
                .map(Some)
            } else {
                Ok(None)
            }
        };

        let (insert_res, prefetch_res) = tokio::join!(insert_fut, prefetch_fut);
        let (added, was_cancelled) = insert_res?;
        log.rows_transferred += added;

        if let Some((map, jid, t_idx)) = progress {
            update_transfer_progress(Some((map, jid)), |p| {
                if let Some(tp) = p.tables.get_mut(t_idx) {
                    let prev = tp.rows_transferred;
                    tp.rows_transferred = log.rows_transferred;
                    tp.batches_failed = log.batches_failed;
                    tp.error_summary = log.errors.last().cloned();
                    if log.rows_transferred > prev {
                        p.total_rows_transferred += log.rows_transferred - prev;
                    }
                }
            });
        }

        if was_cancelled {
            log.status = "cancelled".into();
            if is_mysql_tgt {
                let _ = tgt
                    .driver_session
                    .execute_query(
                        "SET FOREIGN_KEY_CHECKS = 1; SET UNIQUE_CHECKS = 1;",
                        &opts,
                        CancellationToken::new(),
                    )
                    .await;
            }
            return Ok(());
        }

        match prefetch_res? {
            Some((next_cols, next_rows)) => {
                cur_cols = next_cols;
                cur_rows = next_rows;
                offset = next_offset;
                page_no += 1;
            }
            None => break,
        }
    }
    if created_new_table {
        for idx_sql in &tp.index_ddls {
            if let Err(idx_err) = tgt
                .driver_session
                .execute_query(idx_sql, &opts, cancel.clone())
                .await
            {
                log.warnings.push(format!(
                    "Index dilewati karena tidak kompatibel dengan target: {}",
                    idx_err.message
                ));
            }
        }
    }
    if is_mysql_tgt {
        let _ = tgt
            .driver_session
            .execute_query(
                "SET FOREIGN_KEY_CHECKS = 1; SET UNIQUE_CHECKS = 1;",
                &opts,
                CancellationToken::new(),
            )
            .await;
    }
    Ok(())
}

/// Runs the transfer for every requested table, honouring cancellation between batches.
pub async fn execute_transfer(
    src: &ManagedSession,
    tgt: &ManagedSession,
    req: &DataTransferRequest,
    job_id: &str,
    cancel: CancellationToken,
    logger: Option<&crate::storage::LocalStore>,
    progress: Option<&TransferProgressMap>,
) -> AppResult<DataTransferResult> {
    if tgt.profile.read_only {
        return Err(AppError::new(
            ErrorCategory::ReadOnlyViolation,
            "The target connection is Read-Only; transfers are blocked.",
        ));
    }
    if req.tables.is_empty() {
        return Err(AppError::validation("Select at least one table to transfer."));
    }
    if (req.drop_target_first || req.truncate_target_first) && !req.confirmed_destructive {
        return Err(AppError::validation(
            "Dropping or truncating target tables requires explicit confirmation.",
        ));
    }

    let started = Instant::now();
    let estimates = row_estimates(src, &req.source_database, &req.source_schema).await;
    let (src_info_res, tgt_info_res, max_insert_bytes) = tokio::join!(
        src.driver_session.get_server_info(),
        tgt.driver_session.get_server_info(),
        detect_max_insert_bytes(tgt)
    );
    let src_ver = src_info_res.ok().map(|s| s.version).unwrap_or_default();
    let tgt_ver = tgt_info_res.ok().map(|s| s.version).unwrap_or_default();

    if let Some(map) = progress {
        let initial_tables: Vec<TransferTableProgress> = req
            .tables
            .iter()
            .map(|spec| TransferTableProgress {
                source_table: spec.source_table.clone(),
                target_table: spec.target_table.clone(),
                status: "pending".into(),
                rows_transferred: 0,
                estimated_rows: estimates.get(&spec.source_table).copied(),
                batches_failed: 0,
                error_summary: None,
            })
            .collect();
        if let Ok(mut guard) = map.lock() {
            guard.insert(
                job_id.to_string(),
                TransferProgressSnapshot {
                    job_id: job_id.to_string(),
                    current_table: None,
                    total_tables: req.tables.len(),
                    completed_tables: 0,
                    succeeded_tables: 0,
                    failed_tables: 0,
                    total_rows_transferred: 0,
                    tables: initial_tables,
                    finished: false,
                    cancelled: false,
                },
            );
        }
    }

    if let Some(store) = logger {
        store.append_log(
            "INFO",
            "transfer",
            Some(&tgt.profile.name),
            &format!(
                "Transfer started: {} table(s) ({} -> {})",
                req.tables.len(),
                src.profile.name,
                tgt.profile.name
            ),
        );
    }

    let progress_ref = progress.map(|m| (m, job_id));
    let concurrency = if req.tables.len() <= 1 || tgt.profile.engine == DatabaseEngine::Sqlite {
        1
    } else {
        PARALLEL_TABLE_WORKERS
    };
    let sem = tokio::sync::Semaphore::new(concurrency);
    let exec_cancel = cancel.child_token();
    let stop_on_error = std::sync::atomic::AtomicBool::new(false);

    let futs = req.tables.iter().enumerate().map(|(t_idx, spec)| {
        let sem_ref = &sem;
        let exec_cancel_ref = &exec_cancel;
        let user_cancel_ref = &cancel;
        let stop_ref = &stop_on_error;
        let src_ver_ref = &src_ver;
        let tgt_ver_ref = &tgt_ver;
        let estimates_ref = &estimates;
        async move {
            let _permit = sem_ref.acquire().await.ok();
            let t0 = Instant::now();
            let mut log = TableTransferLog {
                source_table: spec.source_table.clone(),
                target_table: spec.target_table.clone(),
                status: "succeeded".into(),
                schema_created: false,
                rows_transferred: 0,
                batches_failed: 0,
                duration_ms: 0,
                errors: Vec::new(),
                warnings: Vec::new(),
            };

            if user_cancel_ref.is_cancelled() || stop_ref.load(std::sync::atomic::Ordering::SeqCst) {
                log.status = "cancelled".into();
                log.duration_ms = 0;
                if user_cancel_ref.is_cancelled() {
                    update_transfer_progress(progress_ref, |p| {
                        p.cancelled = true;
                        if let Some(tp) = p.tables.get_mut(t_idx) {
                            tp.status = "cancelled".into();
                        }
                    });
                }
                return log;
            }

            update_transfer_progress(progress_ref, |p| {
                p.current_table = Some(spec.source_table.clone());
                if let Some(tp) = p.tables.get_mut(t_idx) {
                    tp.status = "running".into();
                }
            });

            let table_prog = progress.map(|m| (m, job_id, t_idx));
            match transfer_one(
                src,
                tgt,
                src_ver_ref,
                tgt_ver_ref,
                max_insert_bytes,
                req,
                spec,
                estimates_ref,
                exec_cancel_ref,
                &mut log,
                table_prog,
            )
            .await
            {
                Ok(()) => {
                    if log.status == "cancelled" {
                        // keep cancelled
                    } else if log.batches_failed > 0 {
                        log.status = "partial".into();
                    }
                }
                Err(e) => {
                    log.status = if log.rows_transferred > 0 { "partial" } else { "failed" }.into();
                    log.errors.push(e.message.clone());
                }
            }
            log.duration_ms = t0.elapsed().as_millis() as u64;

            let final_status = log.status.clone();
            let final_rows = log.rows_transferred;
            let final_batches_failed = log.batches_failed;
            let final_err = log.errors.first().cloned();
            update_transfer_progress(progress_ref, |p| {
                p.completed_tables += 1;
                if final_status == "succeeded" {
                    p.succeeded_tables += 1;
                } else if final_status == "failed" || final_status == "partial" {
                    p.failed_tables += 1;
                }
                if final_status == "cancelled" && user_cancel_ref.is_cancelled() {
                    p.cancelled = true;
                }
                if let Some(tp) = p.tables.get_mut(t_idx) {
                    let prev = tp.rows_transferred;
                    tp.status = final_status.clone();
                    tp.rows_transferred = final_rows;
                    tp.batches_failed = final_batches_failed;
                    tp.error_summary = final_err.clone();
                    if final_rows > prev {
                        p.total_rows_transferred += final_rows - prev;
                    }
                }
            });

            if let Some(store) = logger {
                let lvl = if log.status == "succeeded" {
                    "INFO"
                } else if log.status == "failed" {
                    "ERROR"
                } else {
                    "WARN"
                };
                let err_note = log
                    .errors
                    .first()
                    .map(|e| format!(" — {}", e))
                    .unwrap_or_default();
                store.append_log(
                    lvl,
                    "transfer",
                    Some(&tgt.profile.name),
                    &format!(
                        "Table {}/{} '{}' → '{}': {} ({} rows, {}ms){}",
                        t_idx + 1,
                        req.tables.len(),
                        log.source_table,
                        log.target_table,
                        log.status.to_uppercase(),
                        log.rows_transferred,
                        log.duration_ms,
                        err_note
                    ),
                );
            }

            if log.status == "failed" && !req.continue_on_error {
                stop_ref.store(true, std::sync::atomic::Ordering::SeqCst);
                exec_cancel_ref.cancel();
            }
            log
        }
    });

    let logs = futures::future::join_all(futs).await;
    let cancelled = cancel.is_cancelled() || logs.iter().any(|l| l.status == "cancelled" && cancel.is_cancelled());

    update_transfer_progress(progress_ref, |p| {
        p.finished = true;
        p.cancelled = cancelled;
        p.current_table = None;
    });

    Ok(DataTransferResult {
        job_id: job_id.to_string(),
        tables_succeeded: logs.iter().filter(|l| l.status == "succeeded").count(),
        tables_failed: logs
            .iter()
            .filter(|l| l.status == "failed" || l.status == "partial")
            .count(),
        total_rows_transferred: logs.iter().map(|l| l.rows_transferred).sum(),
        cancelled,
        duration_ms: started.elapsed().as_millis() as u64,
        table_logs: logs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, data_type: &str, column_type: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            column_type: column_type.into(),
            ordinal_position: 1,
            is_nullable: true,
            default_value: None,
            is_primary_key: false,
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
    fn mysql_to_postgres_maps_types_with_warnings() {
        let mut c = col("age", "int", "int unsigned");
        c.is_nullable = false;
        let (pc, w) = map_column(&c, DatabaseEngine::Mysql, DatabaseEngine::Postgres, None);
        assert_eq!(pc.ty, "BIGINT");
        assert!(w.iter().any(|m| m.contains("UNSIGNED")));

        let flag = col("active", "tinyint", "tinyint(1)");
        let (pc, _) = map_column(&flag, DatabaseEngine::Mysql, DatabaseEngine::Postgres, None);
        assert_eq!(pc.ty, "BOOLEAN");

        let mut name = col("name", "varchar", "varchar(80)");
        name.character_max_length = Some(80);
        let (pc, w) = map_column(&name, DatabaseEngine::Mysql, DatabaseEngine::Mssql, None);
        assert_eq!(pc.ty, "NVARCHAR(80)");
        assert!(w.is_empty());
    }

    #[test]
    fn same_family_keeps_type_and_blobs_are_nulled() {
        let c = col("price", "decimal", "decimal(10,2)");
        let (pc, w) = map_column(&c, DatabaseEngine::Mysql, DatabaseEngine::Mariadb, None);
        assert_eq!(pc.ty, "decimal(10,2)");
        assert!(w.is_empty());

        let b = col("avatar", "blob", "blob");
        let (pc, w) = map_column(&b, DatabaseEngine::Mysql, DatabaseEngine::Mysql, None);
        assert!(pc.nullable);
        assert!(w.iter().any(|m| m.contains("Binary")));
    }

    #[test]
    fn create_table_ddl_per_dialect() {
        let cols = vec![
            PlannedCol {
                name: "id".into(),
                ty: "INTEGER".into(),
                nullable: false,
                auto_inc: true,
                primary_key: true,
                kind: Kind::Int,
                default_expr: None,
            },
            PlannedCol {
                name: "label".into(),
                ty: "NVARCHAR(50)".into(),
                nullable: true,
                auto_inc: false,
                primary_key: false,
                kind: Kind::Varchar(50),
                default_expr: Some("'untitled'".into()),
            },
        ];
        let pks = vec!["id".to_string()];
        let sqlite = build_create_table(DatabaseEngine::Sqlite, "\"t\"", &cols, &pks);
        assert!(sqlite.contains("\"id\" INTEGER PRIMARY KEY AUTOINCREMENT"));
        assert!(!sqlite.contains("PRIMARY KEY (\"id\")"));

        let mssql = build_create_table(DatabaseEngine::Mssql, "[dbo].[t]", &cols, &pks);
        assert!(mssql.contains("[id] INTEGER IDENTITY(1,1) NOT NULL"));
        assert!(mssql.contains("PRIMARY KEY ([id])"));

        let pg = build_create_table(DatabaseEngine::Postgres, "\"t\"", &cols, &pks);
        assert!(pg.contains("GENERATED BY DEFAULT AS IDENTITY"));
    }

    #[test]
    fn literals_are_dialect_aware() {
        assert_eq!(
            sql_literal(DatabaseEngine::Mysql, &Value::String("a\\b'c".into()), false),
            "'a\\\\b''c'"
        );
        assert_eq!(
            sql_literal(DatabaseEngine::Mssql, &Value::String("é".into()), false),
            "N'é'"
        );
        assert_eq!(
            sql_literal(DatabaseEngine::Postgres, &serde_json::json!(1), true),
            "TRUE"
        );
        assert_eq!(
            sql_literal(DatabaseEngine::Sqlite, &Value::Bool(false), false),
            "0"
        );
    }

    #[test]
    fn portable_defaults_and_indexes() {
        assert_eq!(
            translate_portable_default(Some("NOW()"), DatabaseEngine::Mssql, &Kind::DateTime),
            Some("GETDATE()".into())
        );
        assert_eq!(
            translate_portable_default(Some("'active'::character varying"), DatabaseEngine::Mysql, &Kind::Varchar(20)),
            Some("'active'".into())
        );
        assert_eq!(
            translate_portable_default(Some("nextval('seq')"), DatabaseEngine::Mysql, &Kind::Int),
            None
        );

        let cols = vec![PlannedCol {
            name: "email".into(),
            ty: "VARCHAR(100)".into(),
            nullable: false,
            auto_inc: false,
            primary_key: false,
            kind: Kind::Varchar(100),
            default_expr: None,
        }];
        let idxs = vec![crate::models::IndexInfo {
            name: "idx_users_email".into(),
            columns: vec!["email".into()],
            is_unique: true,
            is_primary: false,
            index_type: None,
        }];
        let ddls = build_index_ddls(DatabaseEngine::Postgres, "\"users\"", &idxs, &cols);
        assert_eq!(ddls.len(), 1);
        assert_eq!(ddls[0], "CREATE UNIQUE INDEX \"idx_users_email\" ON \"users\" (\"email\");");
    }
}
