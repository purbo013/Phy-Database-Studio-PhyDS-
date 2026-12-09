use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::models::{
    CrudBatchRequest, DatabaseEngine, FilterGroup, RiskAnalysis, RiskLevel, RowMutation, SortSpec,
    TableRef, TableStructure,
};

#[derive(Debug, Clone)]
pub struct ParsedStatement {
    pub sql: String,
    pub start_offset: usize,
    pub end_offset: usize,
}

/// Splits a SQL script into individual statements while respecting single quotes,
/// double quotes, backticks, PostgreSQL dollar-quoted blocks (`$$...$$`), line comments (`--`),
/// and block comments (`/* ... */`).
pub fn split_sql_statements(script: &str) -> Vec<ParsedStatement> {
    let bytes = script.as_bytes();
    let len = bytes.len();
    let mut statements = Vec::new();

    let mut stmt_start = 0usize;
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut dollar_tag: Option<String> = None;

    while i < len {
        let b = bytes[i];

        if let Some(ref tag) = dollar_tag {
            if script[i..].starts_with(tag) {
                i += tag.len();
                dollar_tag = None;
                continue;
            }
            i += 1;
            continue;
        }

        if in_single {
            if b == b'\\' && i + 1 < len {
                i += 2;
                continue;
            }
            if b == b'\'' {
                if i + 1 < len && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }

        if in_double {
            if b == b'"' {
                if i + 1 < len && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }

        if in_backtick {
            if b == b'`' {
                in_backtick = false;
            }
            i += 1;
            continue;
        }

        // Line comments: -- or #
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Block comments: /* ... */
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }

        // Dollar quoting: $tag$
        if b == b'$' {
            let mut j = i + 1;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j < len && bytes[j] == b'$' {
                let tag = script[i..=j].to_string();
                dollar_tag = Some(tag);
                i = j + 1;
                continue;
            }
        }

        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'`' => in_backtick = true,
            b';' => {
                let raw_slice = &script[stmt_start..i];
                let trimmed = strip_leading_comments_and_ws(raw_slice).trim();
                if !trimmed.is_empty() {
                    statements.push(ParsedStatement {
                        sql: trimmed.to_string(),
                        start_offset: stmt_start,
                        end_offset: i + 1,
                    });
                }
                stmt_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }

    if stmt_start < len {
        let raw_slice = &script[stmt_start..len];
        let trimmed = strip_leading_comments_and_ws(raw_slice).trim();
        if !trimmed.is_empty() {
            statements.push(ParsedStatement {
                sql: trimmed.to_string(),
                start_offset: stmt_start,
                end_offset: len,
            });
        }
    }

    statements
}

pub fn statement_at_offset(script: &str, offset: usize) -> Option<String> {
    let stmts = split_sql_statements(script);
    if stmts.is_empty() {
        return None;
    }
    for s in &stmts {
        if offset >= s.start_offset && offset <= s.end_offset {
            return Some(s.sql.clone());
        }
    }
    stmts.last().map(|s| s.sql.clone())
}

fn strip_leading_comments_and_ws(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if s.starts_with("--") || s.starts_with('#') {
            if let Some(pos) = s.find('\n') {
                s = &s[pos + 1..];
            } else {
                return "";
            }
        } else if s.starts_with("/*") {
            if let Some(pos) = s.find("*/") {
                s = &s[pos + 2..];
            } else {
                return "";
            }
        } else {
            return s;
        }
    }
}

fn normalize_tokens(stmt: &str) -> Vec<String> {
    // Replace string literals so keywords inside quotes do not trigger false positives
    let mut cleaned = String::with_capacity(stmt.len());
    let chars: Vec<char> = stmt.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\'' {
            cleaned.push(' ');
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if i + 1 < chars.len() && chars[i + 1] == '\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
        } else {
            cleaned.push(chars[i]);
            i += 1;
        }
    }

    cleaned
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|t| !t.is_empty())
        .map(|t| t.to_uppercase())
        .collect()
}

pub fn is_select_like(stmt: &str) -> bool {
    let tokens = normalize_tokens(strip_leading_comments_and_ws(stmt));
    matches!(
        tokens.first().map(|s| s.as_str()),
        Some("SELECT" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN" | "PRAGMA" | "WITH" | "VALUES")
    )
}

/// Evaluates SQL statements for destructive or mutating behavior according to Section 6 & 16.
pub fn analyze_sql_risk(sql: &str, read_only: bool) -> RiskAnalysis {
    let stmts = split_sql_statements(sql);
    let mut reasons = Vec::new();
    let mut highest = RiskLevel::Safe;

    for s in &stmts {
        let tokens = normalize_tokens(&s.sql);
        let Some(first) = tokens.first().map(|t| t.as_str()) else {
            continue;
        };

        let is_mutating = matches!(
            first,
            "INSERT"
                | "UPDATE"
                | "DELETE"
                | "DROP"
                | "TRUNCATE"
                | "ALTER"
                | "CREATE"
                | "REPLACE"
                | "GRANT"
                | "REVOKE"
                | "MERGE"
                | "VACUUM"
        );

        if read_only && is_mutating {
            return RiskAnalysis {
                level: RiskLevel::BlockedReadOnly,
                reasons: vec![format!(
                    "Statement '{}' is blocked because this connection is in Read-Only mode.",
                    first
                )],
                statements_count: stmts.len(),
                requires_confirmation: false,
            };
        }

        match first {
            "DROP" => {
                highest = RiskLevel::High;
                reasons.push("Contains DROP statement which permanently removes database objects.".into());
            }
            "TRUNCATE" => {
                highest = RiskLevel::High;
                reasons.push("Contains TRUNCATE statement which removes all rows in the target table.".into());
            }
            "DELETE" => {
                if !tokens.iter().any(|t| t == "WHERE") {
                    highest = RiskLevel::High;
                    reasons.push("DELETE statement has no WHERE clause and will delete every row in the table.".into());
                } else if highest == RiskLevel::Safe {
                    highest = RiskLevel::Warning;
                }
            }
            "UPDATE" => {
                if !tokens.iter().any(|t| t == "WHERE") {
                    highest = RiskLevel::High;
                    reasons.push("UPDATE statement has no WHERE clause and will overwrite every row in the table.".into());
                }
            }
            "ALTER" => {
                if tokens.iter().any(|t| t == "DROP") {
                    highest = RiskLevel::High;
                    reasons.push("ALTER ... DROP statement may permanently drop columns or constraints.".into());
                }
            }
            "GRANT" | "REVOKE" => {
                if highest != RiskLevel::High {
                    highest = RiskLevel::Warning;
                }
                reasons.push(format!("Modifies database privileges ({}).", first));
            }
            _ => {}
        }
    }

    reasons.dedup();
    RiskAnalysis {
        level: highest,
        requires_confirmation: highest == RiskLevel::High,
        reasons,
        statements_count: stmts.len(),
    }
}

pub fn quote_ident(ident: &str, engine: DatabaseEngine) -> String {
    if engine == DatabaseEngine::Mssql {
        return format!("[{}]", ident.replace(']', "]]"));
    }
    let q = engine.identifier_quote();
    let escaped = ident.replace(q, &format!("{}{}", q, q));
    format!("{}{}{}", q, escaped, q)
}

pub fn qualified_table_name(table: &TableRef, engine: DatabaseEngine) -> String {
    match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let db = table.database.as_deref().or(table.schema.as_deref());
            if let Some(d) = db.filter(|s| !s.is_empty()) {
                format!("{}.{}", quote_ident(d, engine), quote_ident(&table.table, engine))
            } else {
                quote_ident(&table.table, engine)
            }
        }
        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
            if let Some(s) = table.schema.as_deref().filter(|s| !s.is_empty()) {
                format!("{}.{}", quote_ident(s, engine), quote_ident(&table.table, engine))
            } else {
                quote_ident(&table.table, engine)
            }
        }
        DatabaseEngine::Mssql => {
            let schema = table
                .schema
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("dbo");
            match table.database.as_deref().filter(|s| !s.is_empty()) {
                Some(d) => format!(
                    "{}.{}.{}",
                    quote_ident(d, engine),
                    quote_ident(schema, engine),
                    quote_ident(&table.table, engine)
                ),
                None => format!(
                    "{}.{}",
                    quote_ident(schema, engine),
                    quote_ident(&table.table, engine)
                ),
            }
        }
        DatabaseEngine::Sqlite => quote_ident(&table.table, engine),
    }
}

pub fn escape_sql_literal(val: &str) -> String {
    format!("'{}'", val.replace('\'', "''"))
}

pub fn json_value_to_sql_literal(val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::Null => "NULL".to_string(),
        serde_json::Value::Bool(b) => {
            if *b {
                "TRUE".to_string()
            } else {
                "FALSE".to_string()
            }
        }
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => escape_sql_literal(s),
        other => escape_sql_literal(&other.to_string()),
    }
}

/// Builds a safe WHERE clause from the visual FilterBuilder + optional quick search across text columns.
pub fn build_where_clause(
    filter: Option<&FilterGroup>,
    quick_search: Option<&str>,
    searchable_columns: &[String],
    engine: DatabaseEngine,
) -> AppResult<Option<String>> {
    let mut parts = Vec::new();

    if let Some(fg) = filter {
        let joiner = if fg.logic.eq_ignore_ascii_case("OR") {
            " OR "
        } else {
            " AND "
        };
        let mut rule_exprs = Vec::new();

        for rule in fg.rules.iter().filter(|r| r.enabled && !r.column.trim().is_empty()) {
            let col = quote_ident(rule.column.trim(), engine);
            let op = rule.operator.trim().to_uppercase();
            let v1 = rule.value.as_deref().unwrap_or("");
            let v2 = rule.second_value.as_deref().unwrap_or("");

            let expr = match op.as_str() {
                "IS NULL" => format!("{} IS NULL", col),
                "IS NOT NULL" => format!("{} IS NOT NULL", col),
                "=" | "!=" | "<>" | ">" | ">=" | "<" | "<=" | "LIKE" | "NOT LIKE" => {
                    let lit = if v1.parse::<f64>().is_ok() && !op.contains("LIKE") {
                        v1.to_string()
                    } else {
                        escape_sql_literal(v1)
                    };
                    format!("{} {} {}", col, op, lit)
                }
                "IN" => {
                    let items: Vec<String> = v1
                        .split(',')
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(|s| {
                            if s.parse::<f64>().is_ok() {
                                s.to_string()
                            } else {
                                escape_sql_literal(s)
                            }
                        })
                        .collect();
                    if items.is_empty() {
                        return Err(AppError::validation("IN filter requires at least one value."));
                    }
                    format!("{} IN ({})", col, items.join(", "))
                }
                "BETWEEN" => {
                    let l1 = if v1.parse::<f64>().is_ok() {
                        v1.to_string()
                    } else {
                        escape_sql_literal(v1)
                    };
                    let l2 = if v2.parse::<f64>().is_ok() {
                        v2.to_string()
                    } else {
                        escape_sql_literal(v2)
                    };
                    format!("{} BETWEEN {} AND {}", col, l1, l2)
                }
                _ => {
                    return Err(AppError::validation(format!(
                        "Unsupported filter operator: {}",
                        op
                    )))
                }
            };
            rule_exprs.push(expr);
        }

        if !rule_exprs.is_empty() {
            parts.push(format!("({})", rule_exprs.join(joiner)));
        }
    }

    if let Some(q) = quick_search.map(str::trim).filter(|s| !s.is_empty()) {
        if !searchable_columns.is_empty() {
            let pattern = escape_sql_literal(&format!("%{}%", q));
            let col_likes: Vec<String> = searchable_columns
                .iter()
                .map(|c| {
                    let ident = quote_ident(c, engine);
                    match engine {
                        DatabaseEngine::Postgres | DatabaseEngine::Cockroachdb => {
                            format!("CAST({} AS TEXT) ILIKE {}", ident, pattern)
                        }
                        DatabaseEngine::Mssql => {
                            format!("CAST({} AS NVARCHAR(MAX)) LIKE {}", ident, pattern)
                        }
                        DatabaseEngine::Sqlite => format!("CAST({} AS TEXT) LIKE {}", ident, pattern),
                        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
                            format!("CAST({} AS CHAR) LIKE {}", ident, pattern)
                        }
                    }
                })
                .collect();
            parts.push(format!("({})", col_likes.join(" OR ")));
        }
    }

    if parts.is_empty() {
        Ok(None)
    } else {
        Ok(Some(parts.join(" AND ")))
    }
}

pub fn build_order_clause(sort: Option<&SortSpec>, engine: DatabaseEngine) -> Option<String> {
    let s = sort?;
    if s.column.trim().is_empty() {
        return None;
    }
    let dir = if s.direction.eq_ignore_ascii_case("DESC") {
        "DESC"
    } else {
        "ASC"
    };
    Some(format!("{} {}", quote_ident(s.column.trim(), engine), dir))
}

/// Generates safe, PK-validated INSERT/UPDATE/DELETE SQL statements for Data Browser CRUD.
pub fn generate_crud_statements(
    req: &CrudBatchRequest,
    structure: &TableStructure,
    engine: DatabaseEngine,
) -> AppResult<Vec<String>> {
    let needs_row_key = req
        .mutations
        .iter()
        .any(|m| matches!(m, RowMutation::Update { .. } | RowMutation::Delete { .. }));

    if needs_row_key && !structure.has_unique_identifier && !req.allow_unsafe_without_pk {
        return Err(AppError::validation(
            "This table has no Primary Key or Unique Key. Inline UPDATE/DELETE is blocked by default to prevent modifying unintended duplicate rows.",
        ));
    }

    let fq_table = qualified_table_name(&req.table, engine);
    let mut stmts = Vec::with_capacity(req.mutations.len());

    for mutation in &req.mutations {
        match mutation {
            RowMutation::Insert { values } => {
                if values.is_empty() {
                    continue;
                }
                let mut cols: Vec<&String> = values.keys().collect();
                cols.sort();
                let col_list: Vec<String> = cols.iter().map(|c| quote_ident(c, engine)).collect();
                let val_list: Vec<String> = cols
                    .iter()
                    .map(|c| json_value_to_sql_literal(&values[*c]))
                    .collect();
                stmts.push(format!(
                    "INSERT INTO {} ({}) VALUES ({});",
                    fq_table,
                    col_list.join(", "),
                    val_list.join(", ")
                ));
            }
            RowMutation::Update { keys, changes } => {
                if changes.is_empty() {
                    continue;
                }
                if keys.is_empty() {
                    return Err(AppError::validation(
                        "Cannot generate UPDATE without row key predicates.",
                    ));
                }
                let mut change_cols: Vec<&String> = changes.keys().collect();
                change_cols.sort();
                let set_clause: Vec<String> = change_cols
                    .iter()
                    .map(|c| {
                        format!(
                            "{} = {}",
                            quote_ident(c, engine),
                            json_value_to_sql_literal(&changes[*c])
                        )
                    })
                    .collect();

                let where_clause = build_key_predicate(keys, engine);
                let limit_suffix = match engine {
                    DatabaseEngine::Mysql | DatabaseEngine::Mariadb
                        if !structure.has_unique_identifier =>
                    {
                        " LIMIT 1"
                    }
                    _ => "",
                };
                stmts.push(format!(
                    "UPDATE {} SET {} WHERE {}{};",
                    fq_table,
                    set_clause.join(", "),
                    where_clause,
                    limit_suffix
                ));
            }
            RowMutation::Delete { keys } => {
                if keys.is_empty() {
                    return Err(AppError::validation(
                        "Cannot generate DELETE without row key predicates.",
                    ));
                }
                let where_clause = build_key_predicate(keys, engine);
                let limit_suffix = match engine {
                    DatabaseEngine::Mysql | DatabaseEngine::Mariadb
                        if !structure.has_unique_identifier =>
                    {
                        " LIMIT 1"
                    }
                    _ => "",
                };
                stmts.push(format!(
                    "DELETE FROM {} WHERE {}{};",
                    fq_table, where_clause, limit_suffix
                ));
            }
        }
    }

    Ok(stmts)
}

fn build_key_predicate(keys: &HashMap<String, serde_json::Value>, engine: DatabaseEngine) -> String {
    let mut key_cols: Vec<&String> = keys.keys().collect();
    key_cols.sort();
    key_cols
        .into_iter()
        .map(|k| {
            let ident = quote_ident(k, engine);
            let val = &keys[k];
            if val.is_null() {
                format!("{} IS NULL", ident)
            } else {
                format!("{} = {}", ident, json_value_to_sql_literal(val))
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

#[derive(Clone, Default)]
pub struct QueryCancelRegistry {
    tokens: Arc<Mutex<HashMap<String, (String, CancellationToken)>>>,
}

impl QueryCancelRegistry {
    pub fn register(&self, query_id: &str, session_id: &str) -> CancellationToken {
        let token = CancellationToken::new();
        if let Ok(mut guard) = self.tokens.lock() {
            guard.insert(
                query_id.to_string(),
                (session_id.to_string(), token.clone()),
            );
        }
        token
    }

    pub fn cancel(&self, query_id: &str) -> Option<String> {
        if let Ok(mut guard) = self.tokens.lock() {
            if let Some((session_id, token)) = guard.remove(query_id) {
                token.cancel();
                return Some(session_id);
            }
        }
        None
    }

    pub fn remove(&self, query_id: &str) {
        if let Ok(mut guard) = self.tokens.lock() {
            guard.remove(query_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ColumnInfo, FilterRule};

    #[test]
    fn test_split_sql_statements_respects_quotes_and_dollar_blocks() {
        let sql = r#"
            -- header comment
            SELECT 'a;b' AS x FROM users;
            CREATE FUNCTION test_fn() RETURNS void AS $$
            BEGIN
                PERFORM 1;
            END;
            $$ LANGUAGE plpgsql;
            DELETE FROM logs WHERE id = 5
        "#;
        let parts = split_sql_statements(sql);
        assert_eq!(parts.len(), 3);
        assert!(parts[0].sql.starts_with("SELECT 'a;b'"));
        assert!(parts[1].sql.starts_with("CREATE FUNCTION"));
        assert!(parts[2].sql.starts_with("DELETE FROM logs"));
    }

    #[test]
    fn test_risk_analyzer_detects_destructive_and_readonly() {
        let r1 = analyze_sql_risk("DELETE FROM orders;", false);
        assert_eq!(r1.level, RiskLevel::High);
        assert!(r1.requires_confirmation);

        let r2 = analyze_sql_risk("DELETE FROM orders WHERE id = 10;", false);
        assert_eq!(r2.level, RiskLevel::Warning);
        assert!(!r2.requires_confirmation);

        let r3 = analyze_sql_risk("INSERT INTO orders(id) VALUES (1);", true);
        assert_eq!(r3.level, RiskLevel::BlockedReadOnly);

        let r4 = analyze_sql_risk("SELECT * FROM orders WHERE note = 'DROP TABLE x';", true);
        assert_eq!(r4.level, RiskLevel::Safe);
    }

    #[test]
    fn test_filter_builder_sql_generation() {
        let fg = FilterGroup {
            logic: "AND".into(),
            rules: vec![
                FilterRule {
                    id: "1".into(),
                    enabled: true,
                    column: "status".into(),
                    operator: "=".into(),
                    value: Some("paid".into()),
                    second_value: None,
                },
                FilterRule {
                    id: "2".into(),
                    enabled: true,
                    column: "deleted_at".into(),
                    operator: "IS NULL".into(),
                    value: None,
                    second_value: None,
                },
            ],
        };
        let clause = build_where_clause(Some(&fg), None, &[], DatabaseEngine::Postgres)
            .unwrap()
            .unwrap();
        assert_eq!(clause, r#"("status" = 'paid' AND "deleted_at" IS NULL)"#);
    }

    #[test]
    fn test_crud_blocks_keyless_update_unless_explicitly_allowed() {
        let structure = TableStructure {
            table: TableRef {
                database: None,
                schema: None,
                table: "audit_log".into(),
            },
            columns: vec![ColumnInfo {
                name: "msg".into(),
                data_type: "text".into(),
                column_type: "text".into(),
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
            }],
            primary_key_columns: vec![],
            has_unique_identifier: false,
            comment: None,
        };

        let mut keys = HashMap::new();
        keys.insert("msg".into(), serde_json::Value::String("old".into()));
        let mut changes = HashMap::new();
        changes.insert("msg".into(), serde_json::Value::String("new".into()));

        let req = CrudBatchRequest {
            table: structure.table.clone(),
            mutations: vec![RowMutation::Update { keys, changes }],
            allow_unsafe_without_pk: false,
            cascade_delete: false,
        };

        assert!(generate_crud_statements(&req, &structure, DatabaseEngine::Sqlite).is_err());
    }
}
