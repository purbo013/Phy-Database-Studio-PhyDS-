use std::collections::HashMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseEngine {
    Mysql,
    Mariadb,
    Postgres,
    Sqlite,
    Mssql,
    Cockroachdb,
}

impl DatabaseEngine {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Mysql => "mysql",
            Self::Mariadb => "mariadb",
            Self::Postgres => "postgres",
            Self::Sqlite => "sqlite",
            Self::Mssql => "mssql",
            Self::Cockroachdb => "cockroachdb",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Mysql => "MySQL",
            Self::Mariadb => "MariaDB",
            Self::Postgres => "PostgreSQL",
            Self::Sqlite => "SQLite",
            Self::Mssql => "SQL Server",
            Self::Cockroachdb => "CockroachDB",
        }
    }

    pub fn default_port(&self) -> u16 {
        match self {
            Self::Mysql | Self::Mariadb => 3306,
            Self::Postgres => 5432,
            Self::Sqlite => 0,
            Self::Mssql => 1433,
            Self::Cockroachdb => 26257,
        }
    }

    pub fn identifier_quote(&self) -> char {
        match self {
            Self::Mysql | Self::Mariadb => '`',
            Self::Postgres | Self::Sqlite | Self::Cockroachdb => '"',
            Self::Mssql => ']',
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SslMode {
    Disable,
    Prefer,
    Require,
    VerifyCa,
}

impl Default for SslMode {
    fn default() -> Self {
        Self::Prefer
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshAuthMethod {
    Password,
    PrivateKey,
}

impl Default for SshAuthMethod {
    fn default() -> Self {
        Self::Password
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_method: SshAuthMethod,
    pub private_key_path: Option<String>,
    pub strict_host_key_checking: bool,
    pub jump_host: Option<String>,
    pub jump_port: Option<u16>,
    pub jump_username: Option<String>,
    pub jump_auth_method: Option<SshAuthMethod>,
    pub jump_private_key_path: Option<String>,
    pub keepalive_secs: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpTunnelConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_http_tunnel_timeout")]
    pub timeout_secs: u32,
    #[serde(default)]
    pub use_socket: bool,
    #[serde(default)]
    pub socket_path: Option<String>,
    #[serde(default)]
    pub allow_insecure_http: bool,
    #[serde(default = "default_true")]
    pub verify_tls: bool,
}

fn default_http_tunnel_timeout() -> u32 {
    30
}

impl Default for HttpTunnelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            timeout_secs: 30,
            use_socket: false,
            socket_path: None,
            allow_insecure_http: false,
            verify_tls: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpnProvider {
    None,
    Wireguard,
    Openvpn,
    Tailscale,
    Socks5,
    HttpProxy,
}

impl Default for VpnProvider {
    fn default() -> Self {
        Self::None
    }
}

impl VpnProvider {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Wireguard => "WireGuard (Userspace)",
            Self::Openvpn => "OpenVPN (Isolated)",
            Self::Tailscale => "Tailscale / Headscale",
            Self::Socks5 => "SOCKS5 Proxy",
            Self::HttpProxy => "HTTP CONNECT Proxy",
        }
    }
}

fn default_vpn_proxy_port() -> u16 {
    1080
}

fn default_vpn_timeout() -> u32 {
    25
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub provider: VpnProvider,
    #[serde(default)]
    pub config_file_path: Option<String>,
    #[serde(default)]
    pub proxy_host: String,
    #[serde(default = "default_vpn_proxy_port")]
    pub proxy_port: u16,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub control_url: Option<String>,
    #[serde(default)]
    pub binary_path: Option<String>,
    #[serde(default)]
    pub openvpn_mode: Option<String>,
    #[serde(default = "default_vpn_timeout")]
    pub timeout_secs: u32,
}

impl Default for VpnConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: VpnProvider::None,
            config_file_path: None,
            proxy_host: "127.0.0.1".to_string(),
            proxy_port: 1080,
            username: None,
            control_url: None,
            binary_path: None,
            openvpn_mode: Some("docker".to_string()),
            timeout_secs: 25,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionGroup {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub sort_order: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    pub group_id: Option<String>,
    pub color: String,
    pub is_favorite: bool,
    pub engine: DatabaseEngine,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub default_database: Option<String>,
    pub file_path: Option<String>,
    pub create_if_missing: bool,
    pub ssl_mode: SslMode,
    pub ssl_ca_cert_path: Option<String>,
    pub charset: Option<String>,
    pub connect_timeout_secs: u32,
    pub query_timeout_secs: u32,
    pub read_only: bool,
    pub confirm_destructive: bool,
    #[serde(default)]
    pub requires_vpn: bool,
    #[serde(default)]
    pub notes: Option<String>,
    pub ssh: SshConfig,
    #[serde(default)]
    pub http_tunnel: HttpTunnelConfig,
    #[serde(default)]
    pub vpn: VpnConfig,
    pub options: HashMap<String, String>,
    pub has_db_password: bool,
    pub has_ssh_password: bool,
    pub has_ssh_passphrase: bool,
    pub has_jump_secret: bool,
    #[serde(default)]
    pub has_http_tunnel_secret: bool,
    #[serde(default)]
    pub has_vpn_secret: bool,
    #[serde(default)]
    pub has_vpn_config_text: bool,
    pub last_connected_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInput {
    pub id: Option<String>,
    pub name: String,
    pub group_id: Option<String>,
    pub color: String,
    pub is_favorite: bool,
    pub engine: DatabaseEngine,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub db_password: Option<String>,
    pub clear_db_password: Option<bool>,
    pub default_database: Option<String>,
    pub file_path: Option<String>,
    pub create_if_missing: Option<bool>,
    pub ssl_mode: SslMode,
    pub ssl_ca_cert_path: Option<String>,
    pub charset: Option<String>,
    pub connect_timeout_secs: Option<u32>,
    pub query_timeout_secs: Option<u32>,
    pub read_only: bool,
    pub confirm_destructive: bool,
    #[serde(default)]
    pub requires_vpn: Option<bool>,
    #[serde(default)]
    pub notes: Option<String>,
    pub ssh: SshConfig,
    pub ssh_password: Option<String>,
    pub ssh_passphrase: Option<String>,
    pub jump_secret: Option<String>,
    #[serde(default)]
    pub http_tunnel: Option<HttpTunnelConfig>,
    #[serde(default)]
    pub http_tunnel_secret: Option<String>,
    #[serde(default)]
    pub vpn: Option<VpnConfig>,
    #[serde(default)]
    pub vpn_secret: Option<String>,
    #[serde(default)]
    pub vpn_config_text: Option<String>,
    pub options: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone)]
pub struct ResolvedConnectionConfig {
    pub profile: ConnectionProfile,
    pub effective_host: String,
    pub effective_port: u16,
    pub db_password: Option<String>,
    pub http_tunnel_secret: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverCapabilities {
    pub engine: DatabaseEngine,
    pub supports_databases: bool,
    pub supports_schemas: bool,
    pub supports_views: bool,
    pub supports_materialized_views: bool,
    pub supports_routines: bool,
    pub supports_triggers: bool,
    pub supports_sequences: bool,
    pub supports_transactions: bool,
    pub supports_explain: bool,
    pub supports_explain_analyze: bool,
    pub supports_ssh_tunnel: bool,
    pub supports_ssl: bool,
    pub supports_users_roles: bool,
    pub identifier_quote: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub engine: DatabaseEngine,
    pub version: String,
    pub current_user: Option<String>,
    pub active_database: Option<String>,
    pub host_summary: String,
    pub via_ssh_tunnel: bool,
    pub latency_ms: u64,
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSessionInfo {
    pub session_id: String,
    pub profile_id: String,
    pub profile_name: String,
    pub color: String,
    pub server: ServerInfo,
    pub capabilities: DriverCapabilities,
    pub in_transaction: bool,
    pub ssh_local_port: Option<u16>,
    #[serde(default)]
    pub vpn_local_port: Option<u16>,
    #[serde(default)]
    pub vpn_provider: Option<VpnProvider>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseItem {
    pub name: String,
    pub size_bytes: Option<i64>,
    pub charset: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaItem {
    pub name: String,
    pub database: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectItem {
    pub name: String,
    pub kind: String,
    pub schema: Option<String>,
    pub database: Option<String>,
    pub row_estimate: Option<i64>,
    pub size_bytes: Option<i64>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjects {
    pub tables: Vec<ObjectItem>,
    pub views: Vec<ObjectItem>,
    pub functions: Vec<ObjectItem>,
    pub procedures: Vec<ObjectItem>,
    pub triggers: Vec<ObjectItem>,
    pub sequences: Vec<ObjectItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRef {
    pub database: Option<String>,
    pub schema: Option<String>,
    pub table: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    pub column_type: String,
    pub ordinal_position: i32,
    pub is_nullable: bool,
    pub default_value: Option<String>,
    pub is_primary_key: bool,
    pub is_auto_increment: bool,
    pub is_generated: bool,
    pub character_max_length: Option<i64>,
    pub numeric_precision: Option<i64>,
    pub numeric_scale: Option<i64>,
    pub collation: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableStructure {
    pub table: TableRef,
    pub columns: Vec<ColumnInfo>,
    pub primary_key_columns: Vec<String>,
    pub has_unique_identifier: bool,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub is_unique: bool,
    pub is_primary: bool,
    pub index_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConstraintInfo {
    pub name: String,
    pub constraint_type: String,
    pub columns: Vec<String>,
    pub definition: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyRelation {
    pub constraint_name: String,
    pub source_schema: Option<String>,
    pub source_table: String,
    pub source_columns: Vec<String>,
    pub target_schema: Option<String>,
    pub target_table: String,
    pub target_columns: Vec<String>,
    pub on_update: Option<String>,
    pub on_delete: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterRule {
    pub id: String,
    pub enabled: bool,
    pub column: String,
    pub operator: String,
    pub value: Option<String>,
    pub second_value: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterGroup {
    pub logic: String, // "AND" | "OR"
    pub rules: Vec<FilterRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SortSpec {
    pub column: String,
    pub direction: String, // "ASC" | "DESC"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataPreviewRequest {
    pub table: TableRef,
    pub page: u32,
    pub page_size: u32,
    pub sort: Option<SortSpec>,
    pub filter: Option<FilterGroup>,
    pub quick_search: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnMeta {
    pub name: String,
    pub data_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataPage {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub total_rows: Option<u64>,
    pub page: u32,
    pub page_size: u32,
    pub primary_keys: Vec<String>,
    pub has_unique_key: bool,
    pub executed_sql: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum RowMutation {
    Insert {
        values: HashMap<String, serde_json::Value>,
    },
    Update {
        keys: HashMap<String, serde_json::Value>,
        changes: HashMap<String, serde_json::Value>,
    },
    Delete {
        keys: HashMap<String, serde_json::Value>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrudBatchRequest {
    pub table: TableRef,
    pub mutations: Vec<RowMutation>,
    pub allow_unsafe_without_pk: bool,
    #[serde(default)]
    pub cascade_delete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryOptions {
    pub database: Option<String>,
    pub limit: Option<u32>,
    pub timeout_secs: Option<u32>,
    pub confirmed_destructive: bool,
    pub explain: bool,
    pub explain_analyze: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementResult {
    pub statement_index: usize,
    pub sql: String,
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub affected_rows: Option<u64>,
    pub duration_ms: u64,
    pub message: String,
    pub is_query: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryExecutionResponse {
    pub query_id: String,
    pub results: Vec<StatementResult>,
    pub total_duration_ms: u64,
    pub in_transaction: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Safe,
    Warning,
    High,
    BlockedReadOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RiskAnalysis {
    pub level: RiskLevel,
    pub reasons: Vec<String>,
    pub statements_count: usize,
    pub requires_confirmation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportScope {
    pub database: Option<String>,
    pub schema: Option<String>,
    pub tables: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaExportOptions {
    pub include_structure: bool,
    pub include_data: bool,
    pub include_drop_table: bool,
    pub max_rows_per_table: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryHistoryEntry {
    pub id: String,
    pub profile_id: Option<String>,
    pub profile_name: Option<String>,
    pub engine: String,
    pub database_name: Option<String>,
    pub sql_text: String,
    pub duration_ms: u64,
    pub row_count: Option<u64>,
    pub status: String,
    pub error_message: Option<String>,
    pub is_favorite: bool,
    pub executed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlSnippet {
    pub id: String,
    pub title: String,
    pub category: String,
    pub dialect: String,
    pub sql_template: String,
    pub description: Option<String>,
    pub is_builtin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedQuery {
    pub id: String,
    pub name: String,
    pub profile_id: Option<String>,
    pub database_name: Option<String>,
    pub sql_text: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub theme: String, // "dark" | "light" | "system"
    pub editor_font_family: String,
    pub editor_font_size: u32,
    pub editor_tab_size: u32,
    pub editor_word_wrap: bool,
    pub default_row_limit: u32,
    pub default_query_timeout_secs: u32,
    pub default_auto_commit: bool,
    pub confirm_risky_queries: bool,
    pub history_retention_days: u32,
    pub exclude_sensitive_history: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "dark".to_string(),
            editor_font_family: "JetBrains Mono, Cascadia Code, Consolas, monospace".to_string(),
            editor_font_size: 13,
            editor_tab_size: 2,
            editor_word_wrap: false,
            default_row_limit: 200,
            default_query_timeout_secs: 30,
            default_auto_commit: true,
            confirm_risky_queries: true,
            history_retention_days: 90,
            exclude_sensitive_history: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub id: String,
    pub timestamp: String,
    pub level: String,
    pub module: String,
    pub connection_name: Option<String>,
    pub message: String,
}

// ---------------------------------------------------------------------------
// Phase 3: Visual Table Designer, ERD, Monitoring & User/Role Administration
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDraft {
    pub name: String,
    pub data_type: String,
    pub length: Option<String>,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub primary_key: bool,
    pub auto_increment: bool,
    pub unique: bool,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexDraft {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    pub index_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyDraft {
    pub name: String,
    pub columns: Vec<String>,
    pub target_table: String,
    pub target_columns: Vec<String>,
    pub on_delete: Option<String>,
    pub on_update: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTableSpec {
    pub database: Option<String>,
    pub schema: Option<String>,
    pub table_name: String,
    pub columns: Vec<ColumnDraft>,
    pub indexes: Vec<IndexDraft>,
    pub foreign_keys: Vec<ForeignKeyDraft>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum AlterTableAction {
    AddColumn {
        column: ColumnDraft,
    },
    ModifyColumn {
        original_name: String,
        column: ColumnDraft,
    },
    DropColumn {
        name: String,
    },
    AddIndex {
        index: IndexDraft,
    },
    DropIndex {
        name: String,
    },
    AddForeignKey {
        fk: ForeignKeyDraft,
    },
    DropConstraint {
        name: String,
        constraint_type: String, // "FOREIGN KEY" | "UNIQUE" | "CHECK"
    },
    RenameTable {
        new_name: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlterTableSpec {
    pub table: TableRef,
    pub actions: Vec<AlterTableAction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdTableNode {
    pub table: TableRef,
    pub columns: Vec<ColumnInfo>,
    pub primary_keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdDiagramData {
    pub database: Option<String>,
    pub schema: Option<String>,
    pub tables: Vec<ErdTableNode>,
    pub relations: Vec<ForeignKeyRelation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerProcessItem {
    pub pid: i64,
    pub user: Option<String>,
    pub host: Option<String>,
    pub database: Option<String>,
    pub state: Option<String>,
    pub duration_secs: Option<i64>,
    pub sql_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableStorageMetric {
    pub table_name: String,
    pub row_estimate: Option<i64>,
    pub data_bytes: Option<i64>,
    pub index_bytes: Option<i64>,
    pub total_bytes: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMonitorSnapshot {
    pub engine: DatabaseEngine,
    pub server_version: String,
    pub uptime_secs: Option<i64>,
    pub active_connections: usize,
    pub total_database_bytes: Option<i64>,
    pub processes: Vec<ServerProcessItem>,
    pub table_metrics: Vec<TableStorageMetric>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbUserInfo {
    pub name: String,
    pub host: Option<String>,
    pub is_superuser: bool,
    pub can_login: bool,
    pub account_locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserAccountSpec {
    pub username: String,
    pub host: Option<String>,
    pub password: Option<String>,
    pub is_role_only: bool,
    pub is_superuser: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivilegeChangeSpec {
    pub grantee: String,
    pub host: Option<String>,
    pub database: String,
    pub table: Option<String>,
    pub privileges: Vec<String>,
    pub is_revoke: bool,
    pub with_grant_option: bool,
}

// ---------------------------------------------------------------------------
// Phase 4: Import Wizard, Export Wizard, Backup & Restore
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreviewRequest {
    pub format: String, // "csv" | "tsv" | "xlsx" | "json" | "sql"
    pub file_path: Option<String>,
    pub content_base64: Option<String>,
    pub raw_text: Option<String>,
    pub delimiter: Option<String>,
    pub has_header: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreviewResponse {
    pub detected_format: String,
    pub detected_delimiter: String,
    pub has_header: bool,
    pub source_columns: Vec<String>,
    pub sample_rows: Vec<Vec<serde_json::Value>>,
    pub total_rows: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportColumnMapping {
    pub source_index: usize,
    pub source_name: String,
    pub target_name: String,
    pub target_type: String,
    pub include: bool,
    pub empty_as_null: bool,
    pub default_value: Option<String>,
}

fn default_import_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportExecuteRequest {
    pub source: ImportPreviewRequest,
    pub target_database: Option<String>,
    pub target_schema: Option<String>,
    pub target_table: String,
    pub create_table_if_new: bool,
    pub strategy: String, // "insert" | "truncate_insert" | "ignore_duplicates" | "upsert"
    pub conflict_keys: Vec<String>,
    pub batch_size: usize,
    pub error_policy: String, // "abort" | "skip_log"
    pub mappings: Vec<ImportColumnMapping>,
    pub preview_only: bool,
    #[serde(default = "default_import_true")]
    pub disable_fk_checks: bool,
    #[serde(default = "default_import_true")]
    pub tolerant_mode: bool,
    #[serde(default)]
    pub replace_existing_tables: bool,
    #[serde(default)]
    pub job_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportTableProgress {
    pub name: String,
    pub status: String, // "pending" | "running" | "done" | "error"
    pub total_statements: usize,
    pub executed_statements: usize,
    pub skipped_statements: usize,
    pub failed_statements: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportProgressSnapshot {
    pub job_id: String,
    pub phase: String, // "parsing" | "preparing" | "importing" | "auditing" | "restoring" | "done" | "error"
    pub current_table: Option<String>,
    pub total_items: usize,
    pub processed_items: usize,
    pub executed_items: usize,
    pub skipped_items: usize,
    pub failed_items: usize,
    pub tables: Vec<ImportTableProgress>,
    pub finished: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferTableProgress {
    pub source_table: String,
    pub target_table: String,
    pub status: String, // "pending" | "running" | "succeeded" | "partial" | "failed" | "cancelled"
    pub rows_transferred: u64,
    pub estimated_rows: Option<u64>,
    pub batches_failed: usize,
    pub error_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgressSnapshot {
    pub job_id: String,
    pub current_table: Option<String>,
    pub total_tables: usize,
    pub completed_tables: usize,
    pub succeeded_tables: usize,
    pub failed_tables: usize,
    pub total_rows_transferred: u64,
    pub tables: Vec<TransferTableProgress>,
    pub finished: bool,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRowError {
    pub row_number: usize,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportDataNotice {
    pub severity: String, // "info" | "warning"
    pub category: String, // "missing_reference" | "missing_value" | "type_coercion" | "duplicate_handled" | "schema_adjusted" | "constraint_relaxed"
    pub table: Option<String>,
    pub column: Option<String>,
    pub affected_count: usize,
    pub message: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportExecutionReport {
    pub total_source_rows: usize,
    pub inserted_rows: usize,
    pub skipped_rows: usize,
    pub failed_rows: usize,
    pub errors: Vec<ImportRowError>,
    #[serde(default)]
    pub notices: Vec<ImportDataNotice>,
    pub generated_sql_preview: Vec<String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportMappingTemplate {
    pub id: String,
    pub name: String,
    pub mappings: Vec<ImportColumnMapping>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RichExportRequest {
    pub database: Option<String>,
    pub schema: Option<String>,
    pub tables: Vec<String>,
    pub selected_columns: Option<Vec<String>>,
    pub format: String, // "csv" | "tsv" | "xlsx" | "json" | "sql_insert" | "sql_dump"
    pub include_structure: bool,
    pub include_data: bool,
    pub include_drop_table: bool,
    pub delimiter: Option<String>,
    pub compression: String, // "none" | "gzip" | "zip"
    pub max_rows_per_table: Option<u32>,
    pub output_file_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RichExportResult {
    pub suggested_file_name: String,
    pub saved_file_path: Option<String>,
    pub download_base64: Option<String>,
    pub mime_type: String,
    pub rows_exported: usize,
    pub bytes_written: usize,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeToolStatus {
    pub name: String,
    pub available: bool,
    pub version: Option<String>,
    pub binary_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRequest {
    pub database: Option<String>,
    pub schema: Option<String>,
    pub tables: Vec<String>,
    pub include_structure: bool,
    pub include_data: bool,
    pub prefer_native_cli: bool,
    pub compress_gzip: bool,
    pub output_file_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupResult {
    pub method_used: String,
    pub consistency_note: String,
    pub suggested_file_name: String,
    pub saved_file_path: Option<String>,
    pub download_base64: Option<String>,
    pub size_bytes: usize,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreRequest {
    pub target_database: Option<String>,
    pub file_path: Option<String>,
    pub content_base64: Option<String>,
    pub raw_sql: Option<String>,
    pub is_gzipped: bool,
    pub prefer_native_cli: bool,
    pub confirmed_overwrite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreResult {
    pub method_used: String,
    pub statements_executed: usize,
    pub duration_ms: u64,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// Phase 5: Schema Compare, Data Compare & Synchronization
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareStatus {
    Same,
    OnlyInSource,
    OnlyInTarget,
    Different,
    Unsupported,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaCompareRequest {
    pub source_session_id: String,
    pub source_database: Option<String>,
    pub source_schema: Option<String>,
    pub target_session_id: String,
    pub target_database: Option<String>,
    pub target_schema: Option<String>,
    pub include_views: bool,
    pub include_routines: bool,
    pub include_triggers: bool,
    pub ignore_collation: bool,
    pub ignore_comments: bool,
    pub ignore_tables: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffItem {
    pub object_name: String,
    pub object_kind: String, // "table" | "view" | "function" | "procedure" | "trigger"
    pub status: CompareStatus,
    pub differences: Vec<String>,
    pub source_ddl: Option<String>,
    pub target_ddl: Option<String>,
    pub sync_sql_source_to_target: Vec<String>,
    pub sync_sql_target_to_source: Vec<String>,
    pub has_destructive_change: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaCompareResult {
    pub source_engine: DatabaseEngine,
    pub target_engine: DatabaseEngine,
    pub same_count: usize,
    pub only_in_source_count: usize,
    pub only_in_target_count: usize,
    pub different_count: usize,
    pub unsupported_count: usize,
    pub items: Vec<SchemaDiffItem>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataCompareRequest {
    pub source_session_id: String,
    pub source_table: TableRef,
    pub target_session_id: String,
    pub target_table: TableRef,
    pub key_columns: Vec<String>,
    pub compare_columns: Vec<String>,
    pub where_filter: Option<String>,
    pub max_rows: u32,
    #[serde(default = "default_true")]
    pub include_identical: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataRowDiff {
    pub key_text: String,
    pub status: CompareStatus, // Same | OnlyInSource | OnlyInTarget | Different
    pub source_row: Option<Vec<serde_json::Value>>,
    pub target_row: Option<Vec<serde_json::Value>>,
    pub changed_columns: Vec<String>,
    pub sync_sql_source_to_target: String,
    pub sync_sql_target_to_source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataCompareResult {
    pub columns: Vec<String>,
    pub key_columns: Vec<String>,
    pub same_count: usize,
    pub only_in_source_count: usize,
    pub only_in_target_count: usize,
    pub different_count: usize,
    pub truncated: bool,
    pub row_diffs: Vec<DataRowDiff>,
    pub compare_mode: String,
    pub notes: Vec<String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncExecutionRequest {
    pub target_session_id: String,
    pub target_database: Option<String>,
    pub statements: Vec<String>,
    pub use_transaction: bool,
    pub confirmed_approval: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatementLog {
    pub index: usize,
    pub sql: String,
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncExecutionResult {
    pub succeeded: bool,
    pub statements_executed: usize,
    pub logs: Vec<SyncStatementLog>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareProfile {
    pub id: String,
    pub name: String,
    pub mode: String, // "schema" | "data"
    pub config_json: String,
    pub created_at: String,
}

// ---------------------------------------------------------------------------
// Phase 6: Cross-Engine Data Transfer, Type Mapping & Workspace Sessions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeMappingPreviewItem {
    pub column_name: String,
    pub source_type: String,
    pub target_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableTransferPlan {
    pub source_table: String,
    pub target_table: String,
    pub estimated_rows: Option<u64>,
    pub columns: Vec<TypeMappingPreviewItem>,
    pub generated_create_ddl: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferPreviewRequest {
    pub source_session_id: String,
    pub source_database: Option<String>,
    pub source_schema: Option<String>,
    pub tables: Vec<String>,
    pub target_session_id: String,
    pub target_database: Option<String>,
    pub target_schema: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferPreviewResult {
    pub source_engine: DatabaseEngine,
    pub target_engine: DatabaseEngine,
    pub plans: Vec<TableTransferPlan>,
    pub total_warnings: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataTransferMode {
    SchemaAndData,
    SchemaOnly,
    DataOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataTransferTableSpec {
    pub source_table: String,
    pub target_table: String,
    #[serde(default)]
    pub column_overrides: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataTransferRequest {
    pub job_id: Option<String>,
    pub source_session_id: String,
    pub source_database: Option<String>,
    pub source_schema: Option<String>,
    pub target_session_id: String,
    pub target_database: Option<String>,
    pub target_schema: Option<String>,
    pub tables: Vec<DataTransferTableSpec>,
    pub mode: DataTransferMode,
    pub create_target_if_missing: bool,
    pub drop_target_first: bool,
    pub truncate_target_first: bool,
    pub batch_size: u32,
    pub continue_on_error: bool,
    pub confirmed_destructive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableTransferLog {
    pub source_table: String,
    pub target_table: String,
    pub status: String, // "succeeded" | "partial" | "failed" | "cancelled"
    pub schema_created: bool,
    pub rows_transferred: u64,
    pub batches_failed: usize,
    pub duration_ms: u64,
    pub errors: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataTransferResult {
    pub job_id: String,
    pub tables_succeeded: usize,
    pub tables_failed: usize,
    pub total_rows_transferred: u64,
    pub cancelled: bool,
    pub duration_ms: u64,
    pub table_logs: Vec<TableTransferLog>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSession {
    pub id: String,
    pub name: String,
    pub state_json: String,
    pub updated_at: String,
}
