# Development Roadmap — PhyDS

This roadmap follows Section 23–25 of `spesifikasi-database-manager.md`, prioritizing deep reliability on core workflows over shallow decorative buttons. Features not yet backed by real Rust implementations are explicitly marked `Coming soon` in the UI rather than faked.

## Phase 1 — Foundation, Security, SSH & Multi-Engine Connections (Current Iteration)
- [x] Architecture, Roadmap, and Driver Contract documentation (`Docs/`).
- [x] Tauri 2 + Vue 3 + TypeScript + Pinia + Tailwind CSS desktop workbench (Light & Dark mode).
- [x] Local SQLite metadata store (`connection_profiles`, `connection_groups`, `query_history`, `sql_snippets`, `saved_queries`, `workspace_sessions`, `app_settings`).
- [x] OS Credential Vault integration (`keyring` / Windows Credential Manager) + automatic credential redaction in logs/errors.
- [x] `DatabaseDriver` trait contract + `DriverCapabilities` system.
- [x] Real database adapters for **MySQL**, **MariaDB**, **PostgreSQL**, and **SQLite**.
- [x] **SSH Tunnel Manager** supporting password, OpenSSH private key + passphrase, optional jump/bastion host, `known_hosts` verification, standalone SSH test, and automatic tunnel teardown.
- [x] Connection Manager UI (groups, color tags, favorites, duplicate without copying raw secrets unsafely, test connection, connect/disconnect, multi-connection support).
- [x] Dynamic **Object Explorer** (Databases, Schemas, Tables, Views, Functions/Procedures, Triggers, Indexes) with search filter, node refresh, structure inspection, and SQL DDL generation.

## Phase 2 — SQL Editor, Risk Protection & Table Data Browser (Current Iteration)
- [x] **Monaco SQL Editor** with multi-tab workspace, unsaved indicators, open/save `.sql` files, and dialect-aware syntax highlighting & schema-driven autocomplete (keywords, databases, tables, columns, functions).
- [x] Built-in SQL Formatter per dialect (`mysql`, `mariadb`, `postgresql`, `sqlite`).
- [x] Statement execution modes: **Run Current/Selected**, **Run All** (multi-statement result sets), and **Explain**.
- [x] **Query Cancellation** (`Stop`) wired to backend cancellation tokens + engine cancel/kill support, plus configurable query timeouts.
- [x] **Query Protection Guard**: read-only connection enforcement, manual transaction controls (`Begin` / `Commit` / `Rollback`), and destructive SQL confirmation modal (`DROP`, `TRUNCATE`, `DELETE`/`UPDATE` without `WHERE`).
- [x] Result Grid with virtualized rendering, column resize, copy cell/row/CSV/JSON/SQL INSERT, and quick result export (CSV/JSON/SQL).
- [x] **Query History & Snippets** with search, status filter, favorites/pinning, re-run, and custom snippets.
- [x] **Table Data Browser** with server-side pagination, column sorting, visual **Filter Builder** (`AND`/`OR`, `=`, `!=`, `>`, `<`, `LIKE`, `IN`, `BETWEEN`, `IS NULL`, `IS NOT NULL` + SQL preview), and **PK-aware CRUD** (insert row, inline/modal edit, delete row, explicit `NULL` handling, SQL preview before apply, warning on keyless tables).

## Phase 3 — Schema Design, Administration & Monitoring (Completed)
- [x] Visual Table Creator / Alter Table editor (columns, PK, FK, unique/check constraints, indexes, SQL preview).
- [x] Routine, View, and Trigger live SQL DDL inspection (`SHOW CREATE` / `pg_get_*def` / `sqlite_master`).
- [x] User, Role, and Privilege manager (`CREATE USER/ROLE`, `DROP`, `GRANT` / `REVOKE` wizard with SQL approval).
- [x] Interactive ERD canvas from real foreign keys with zoom/pan/drag/auto-layout, dashed virtual relations, and SVG/PNG export.
- [x] Live Server Monitor (running process list, `KILL` query/session, database & table/index storage metrics).

## Phase 4 — Data Import, Export, Backup & Restore Wizards (Completed)
- [x] Step-by-step Import Wizard (CSV, TSV, XLSX, JSON, SQL script, Clipboard) with column mapping templates, upsert/ignore/replace strategies, batch size, and row-level error logs.
- [x] Streaming Export Wizard (database/schema/table/column scope, CSV/TSV/XLSX/JSON/SQL, ZIP/GZIP compression).
- [x] Native Backup & Restore integration (`mysqldump`, `mysql`, `pg_dump`, `pg_restore`, `psql`) with version detection + built-in driver SQL dump/restore fallback and honest consistency notes.

## Phase 5 — Schema Compare, Data Compare & Synchronization (Completed)
- [x] Cross-connection Schema Compare (Same, Only in Source, Only in Target, Different) across Tables, Columns, Indexes, Primary Keys, Views, Functions/Procedures, and Triggers with side-by-side DDL diff.
- [x] Key-based chunked Data Compare with SHA-256 checksum pre-filtering, row-level value comparison, and `INSERT` / `UPDATE` / `DELETE` synchronization SQL generation.
- [x] Saved Compare Profiles in local SQLite metadata store.
- [x] Synchronization SQL Generator & Execution modal with mandatory review, direction banner (`Source → Target` or `Target → Source`), destructive statement detection, transaction wrapping, per-statement execution log, and one-click Backup Target Database shortcut.

## Phase 6 — Additional Engines, Cross-Engine Transfer & Workspaces (Completed, with documented limits)
- [x] **Microsoft SQL Server** adapter (`tiberius`): connect/test (TLS modes), databases/schemas, tables/views/procedures/functions/triggers, structure/indexes/constraints/foreign keys, paginated Data Browser (`OFFSET … FETCH`), SQL editor, manual transactions, schema/data export. Query cancel/timeout resets the connection (open transaction is rolled back by the server).
- [x] **CockroachDB** via the PostgreSQL wire protocol (default port 26257, `defaultdb`, catalog queries that avoid unsupported `pg_*` size functions).
- [x] **Cross-engine Data Transfer** (`src-tauri/src/transfer`): explicit type mapping with per-column warnings and editable target types, generated target `CREATE TABLE` preview, Schema+Data / Schema only / Data only, create/drop/truncate target (destructive options need explicit confirmation), batched multi-row `INSERT`, progress overlay, cancel, per-table logs, read-only target blocking.
- [x] **Workspaces**: save/restore SQL editor tabs (no credentials, sessions or results are stored).
- [ ] Not yet implemented (honest limits): SQL Server user/role administration, DDL designer & compare sync SQL for SQL Server, `EXPLAIN` on SQL Server, Oracle, DuckDB, Redis; transfer does **not** copy binary columns (drivers expose a 64-byte preview only — they are created nullable and filled with `NULL`), indexes/foreign keys/defaults, or re-seed identity counters.
- [ ] Installer signing / auto-updater (needs signing certificate; out of scope for local build).
