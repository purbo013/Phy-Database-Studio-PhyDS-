# System Architecture — PhyDS (Database Manager)

## 1. Overview

**PhyDS** is a desktop multi-engine database workbench built on **Tauri 2**, **Rust**, and **Vue 3 + TypeScript**. It is engineered around strict process separation: the WebView2 frontend handles presentation, tab workspace state, Monaco SQL editing, and virtualized grid rendering, while **all** database sockets, SSH tunnels, OS keychain operations, SQLite local persistence, query cancellation, and file I/O execute exclusively inside the Rust desktop backend.

```mermaid
flowchart LR
    subgraph Frontend["Vue 3 + TypeScript + Pinia (WebView2)"]
        UI["Workbench Shell & Resizable Panes"]
        CM["Connection Manager"]
        OE["Object Explorer Tree"]
        SE["Monaco SQL Editor + Risk Guard"]
        DB["Table Data Browser + Filter Builder"]
        QH["Query History & Snippets"]
    end

    subgraph IPC["Tauri 2 Typed Command & Event Layer"]
        CMD["Tauri Commands (invoke)"]
        EVT["Async Events (progress / logs)"]
    end

    subgraph Backend["Rust Core Engine (src-tauri)"]
        MGR["Connection & Session Manager"]
        SSH["SSH Tunnel Manager (Local Port Forward + Jump Host)"]
        QRY["Query Executor, Risk Analyzer & Cancellation Registry"]
        ADP["Driver Adapter Trait (DatabaseDriver)"]
        SEC["OS Credential Vault (Windows Credential Manager / Keyring)"]
        STO["Local Metadata Store (SQLite via rusqlite)"]
    end

    subgraph Drivers["Engine Adapters"]
        MY["MySQL / MariaDB Adapter (sqlx)"]
        PG["PostgreSQL Adapter (tokio-postgres / sqlx)"]
        SQ["SQLite Adapter (sqlx / rusqlite)"]
    end

    Frontend <--> IPC
    IPC <--> Backend
    MGR --> SSH
    MGR --> SEC
    MGR --> STO
    MGR --> ADP
    QRY --> ADP
    ADP --> MY
    ADP --> PG
    ADP --> SQ
```

## 2. Core Architectural Principles

1. **Zero Frontend Direct Network/Credential Exposure**
   - Passwords, SSH private keys, and passphrases are never persisted in Pinia/localStorage, SQLite plaintext columns, or log files.
   - Secrets are stored in the OS native vault (`keyring` crate -> Windows Credential Manager on Windows, Keychain on macOS, Secret Service on Linux) keyed by `phyds:<profile_id>:<secret_kind>` (service `com.phyds.studio`; legacy `dbeditor:` entries are migrated on first read).
   - When editing an existing connection, the UI receives `hasPassword: boolean` / `hasSshSecret: boolean` indicators rather than raw secrets.

2. **Capability-Driven Driver Architecture**
   - Every engine implements the async `DatabaseDriver` trait (`src-tauri/src/drivers/mod.rs`).
   - Each driver reports a `DriverCapabilities` manifest (schemas support, transactions, explain analyze, triggers, routines, sequences, SSL, SSH tunnel compatibility).
   - The UI dynamically adapts tree nodes, toolbar actions, and SQL dialect features to `DriverCapabilities` rather than hardcoding engine checks across views.

3. **SSH Tunnel Lifecycle & Security**
   - When a connection profile enables SSH tunneling, `SshTunnelManager` establishes an authenticated SSH session (password or OpenSSH private key + passphrase, with optional jump/bastion host) and binds an ephemeral local loopback listener (`127.0.0.1:0`).
   - Host keys are verified against `~/.ssh/known_hosts` (and an app-managed known-hosts store with explicit fingerprint prompt/trust policy; host key verification is **enabled by default**).
   - The database driver connects to `127.0.0.1:<local_port>`, forwarding traffic encrypted over the SSH channel to `<remote_db_host>:<remote_db_port>`.
   - Tunnels are automatically torn down when a session disconnects or when the application exits.

4. **Safe Query Execution & Cancellation**
   - Before execution, queries pass through `analyze_sql_risk` to detect destructive statements (`DROP`, `TRUNCATE`, `ALTER ... DROP`, `DELETE` without `WHERE`, `UPDATE` without `WHERE`). High-risk statements require explicit user confirmation unless overridden, and **Read-Only Mode** connections reject mutating statements outright in the Rust layer.
   - Every running query registers a `CancellationToken` (plus engine-level cancel handle such as MySQL `KILL QUERY` / Postgres cancel token where applicable) keyed by `query_id`, enabling non-blocking UI cancellation.

5. **Scalable Data Browser & Server-Side Pagination**
   - Table browsing never loads unbounded tables into memory.
   - `preview_table_data` builds parameterized/escaped `SELECT` + `COUNT(*)` queries with server-side `LIMIT`/`OFFSET`, column sorting, and structured filter predicates.
   - Inline edits, inserts, and deletes inspect `TableStructure` primary/unique keys first; tables lacking unique row identifiers warn the user and prevent ambiguous silent mutations.

## 3. Directory Structure

```text
PhyDS/
├── Docs/
│   ├── spesifikasi-database-manager.md
│   ├── architecture.md
│   ├── roadmap.md
│   └── driver-contract.md
├── src/
│   ├── components/
│   │   ├── layout/          # AppShell, TopToolbar, SidebarExplorer, BottomPanel, StatusBar
│   │   ├── connection/      # ConnectionModal, SshConfigForm, ConnectionList
│   │   ├── object-explorer/ # ObjectTree, TreeContextMenu
│   │   ├── sql-editor/      # MonacoSqlEditor, ResultGrid, RiskConfirmModal, QueryHistoryPanel
│   │   ├── data-grid/       # TableDataTab, TableStructureTab, FilterBuilder, RowEditModal
│   │   └── common/          # Modal, Toast, SplitPane, Badge
│   ├── composables/         # useShortcuts, useTheme
│   ├── services/            # Tauri IPC typed client (api.ts), SQL dialect autocomplete/formatter
│   ├── stores/              # connectionStore, workspaceStore, explorerStore, historyStore, settingsStore
│   ├── types/               # Strict TypeScript interfaces mirroring Rust DTOs
│   ├── App.vue
│   └── main.ts
├── src-tauri/
│   ├── src/
│   │   ├── commands/        # Tauri #[tauri::command] handlers
│   │   ├── connection/      # Active session registry & connection manager
│   │   ├── drivers/         # Trait contract + mysql, mariadb, postgres, sqlite adapters
│   │   ├── ssh/             # SSH tunnel + jump host + known_hosts verification
│   │   ├── query/           # SQL statement splitter, risk analyzer, cancellation registry
│   │   ├── security/        # OS Credential Vault wrapper & log redaction
│   │   ├── storage/         # Local SQLite metadata schema & repositories
│   │   ├── error.rs         # Categorized AppError with user message, technical detail, remediation
│   │   └── lib.rs
│   ├── Cargo.toml
│   └── tauri.conf.json
└── tests/                   # Frontend unit tests (Vitest)
```

## 4. Local Metadata Schema (SQLite)

Stored in the platform application data directory (`app_data_dir/phyds_meta.sqlite`):

- `connection_groups` — folder grouping for saved connections.
- `connection_profiles` — connection metadata, color badge, host/port/file, SSL mode, SSH config, read-only & risk confirmation flags, and credential vault key references (no plaintext secrets).
- `connection_options` — engine-specific key/value driver options.
- `workspace_sessions` — open tabs and layout state per workspace.
- `saved_queries` — user-saved named SQL scripts.
- `query_history` — executed SQL audit trail (timestamp, connection_id, database, duration_ms, row_count, status, redacted error).
- `sql_snippets` — built-in and custom SQL templates per dialect.
- `app_settings` — theme, editor font/size, default row limit, query timeout, auto-commit, risky query guard defaults.
