# Driver Adapter Contract — Phy Database Studio (PhyDS)

Every supported database engine in PhyDS implements the `DatabaseDriver` trait in `src-tauri/src/drivers/mod.rs`. Neither Tauri command handlers nor Vue components assume universal SQL syntax; instead, behavior is governed by this contract and the returned `DriverCapabilities`.

## 1. Required Operations (`DatabaseDriver` Trait)

| Specification Method | Rust Trait Method | Purpose |
| --- | --- | --- |
| `connect(config)` | `connect(&self, config: &ResolvedConnectionConfig) -> AppResult<Box<dyn DriverSession>>` | Opens a pooled/managed connection (directly or via local SSH tunnel endpoint). |
| `disconnect(connectionId)` | `disconnect(&self)` (on `DriverSession`) | Gracefully closes active transactions and pool sockets. |
| `testConnection(config)` | `test_connection(&self, config: &ResolvedConnectionConfig) -> AppResult<ServerInfo>` | Verifies reachability, authentication, and returns engine version & latency without persisting state. |
| `getServerInfo(connectionId)` | `get_server_info(&self) -> AppResult<ServerInfo>` | Returns server version string, current user, active database, uptime (if permitted), and read-only state. |
| `listDatabases(connectionId)` | `list_databases(&self) -> AppResult<Vec<DatabaseItem>>` | Lists accessible databases/catalogs (or attached database files for SQLite). |
| `listSchemas(connectionId, database)` | `list_schemas(&self, database: Option<&str>) -> AppResult<Vec<SchemaItem>>` | Lists namespaces (`public`, custom schemas in Postgres; database acts as schema in MySQL/MariaDB; `main` in SQLite). |
| `listTables(connectionId, schema)` | `list_objects(&self, database: Option<&str>, schema: Option<&str>) -> AppResult<SchemaObjects>` | Lists tables, views, functions, procedures, triggers, and sequences with estimated row counts/sizes where available. |
| `getTableStructure(connectionId, tableRef)` | `get_table_structure(&self, table: &TableRef) -> AppResult<TableStructure>` | Returns ordered columns (name, type, length/precision, nullable, default, PK, auto-increment, comment, collation). |
| `getTableIndexes(connectionId, tableRef)` | `get_table_indexes(&self, table: &TableRef) -> AppResult<Vec<IndexInfo>>` | Returns primary, unique, and secondary indexes with participating columns. |
| `getTableConstraints(connectionId, tableRef)` | `get_table_constraints(&self, table: &TableRef) -> AppResult<Vec<ConstraintInfo>>` | Returns primary, unique, check, and foreign key constraints. |
| `getTableRelations(connectionId, tableRef)` | `get_table_relations(&self, table: &TableRef) -> AppResult<Vec<ForeignKeyRelation>>` | Returns outbound and inbound foreign key relationships for structure inspection and ERD generation. |
| `previewTableData(connectionId, tableRef, pagination)` | `preview_table_data(&self, req: &DataPreviewRequest) -> AppResult<DataPage>` | Server-side paginated (`LIMIT`/`OFFSET`), sorted, and filtered table read with total row count and PK metadata. |
| `executeQuery(connectionId, sql, options)` | `execute_query(&self, sql: &str, opts: &QueryOptions, cancel: CancellationToken) -> AppResult<Vec<StatementResult>>` | Runs one or more SQL statements, returning typed columns, rows, affected row counts, duration, and execution messages. |
| `cancelQuery(queryId)` | `cancel_running_query(&self, backend_pid: Option<i64>) -> AppResult<()>` | Signals engine-side query abort (`KILL QUERY <id>` on MySQL/MariaDB, cancel token/`pg_cancel_backend` on Postgres, interrupt/abort on SQLite) alongside Tokio task cancellation. |
| `beginTransaction(connectionId)` | `begin_transaction(&self) -> AppResult<()>` | Acquires a dedicated pinned connection and begins an explicit transaction. |
| `commitTransaction(connectionId)` | `commit_transaction(&self) -> AppResult<()>` | Commits the pinned transaction and releases transaction state. |
| `rollbackTransaction(connectionId)` | `rollback_transaction(&self) -> AppResult<()>` | Rolls back the pinned transaction safely. |
| `exportSchema(connectionId, scope, options)` | `export_schema(&self, scope: &ExportScope, opts: &SchemaExportOptions) -> AppResult<String>` | Generates accurate `CREATE TABLE` / `CREATE VIEW` DDL (and optional `INSERT` statements) using engine metadata (`SHOW CREATE TABLE` on MySQL/MariaDB, catalog reconstruction on Postgres, `sqlite_master` on SQLite). |
| `getCapabilities(connectionId)` | `capabilities(&self) -> DriverCapabilities` | Declares supported features and SQL dialect metadata. |

## 2. Capability Matrix (Phase 1 & 2 Engines)

| Capability | MySQL | MariaDB | PostgreSQL | SQLite |
| --- | :---: | :---: | :---: | :---: |
| `supports_databases` | Yes | Yes | Yes | File-based (`main`) |
| `supports_schemas` | Mapped to DB | Mapped to DB | Yes (`public`, etc.) | No (`main`) |
| `supports_views` | Yes | Yes | Yes | Yes |
| `supports_routines` | Yes | Yes | Yes (Functions/Procs) | No |
| `supports_triggers` | Yes | Yes | Yes | Yes |
| `supports_sequences` | No | Yes (10.3+) | Yes | No |
| `supports_transactions` | Yes | Yes | Yes | Yes |
| `supports_explain` | `EXPLAIN` | `EXPLAIN` | `EXPLAIN (ANALYZE)` | `EXPLAIN QUERY PLAN` |
| `supports_ssh_tunnel` | Yes | Yes | Yes | N/A (Local File) |
| `supports_ssl` | Yes | Yes | Yes | N/A (Local File) |
| `identifier_quote` | `` ` `` | `` ` `` | `"` | `"` |

## 3. Error Normalization Rules

Adapters must map low-level driver errors into `AppError` categories (`ConnectionFailed`, `AuthenticationFailed`, `SshFailed`, `TlsError`, `PermissionDenied`, `SqlSyntaxError`, `QueryTimeout`, `QueryCancelled`, `UnsupportedFeature`, `FileAccessError`) and strip any connection strings or passwords via `security::redact_sensitive`.
