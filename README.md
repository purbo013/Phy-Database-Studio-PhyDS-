# Phy Database Studio (PhyDS) — Multi-Engine Desktop Database Workbench

A modern desktop database management workbench inspired by SQLyog, DBeaver, and TablePlus — built on **Tauri 2**, **Rust**, **Vue 3 + TypeScript**, **Monaco Editor**, and **Tailwind CSS**.

## Features

- **Multi-engine driver adapters**
  - **MySQL** & **MariaDB** (TCP, SSL/TLS, SSH tunnel, Hardened HTTP Tunnel, metadata introspection, DDL export, `KILL QUERY` cancellation, safe `VARCHAR`/`VARBINARY` decoding)
  - **PostgreSQL** & **CockroachDB** (catalogs, schemas, tables, views, routines, triggers, sequences, indexes, FK relations, Hardened HTTP Tunnel, `pg_cancel_backend` cancellation)
  - **SQLite** (open existing or create new local `.sqlite` / `.db` files)
  - **Microsoft SQL Server** (`tiberius`: browse, query, `EXPLAIN` via `SHOWPLAN_TEXT`, CRUD, Visual Table Designer DDL, Users & Privileges, transactions, export)
- **SSH & Hardened HTTP Tunneling**
  - **SSH Tunnel** — password and OpenSSH private key (+ passphrase), optional jump host, `known_hosts` verification, standalone SSH test
  - **Hardened HTTP Tunnel** — AES-256-GCM E2E encryption, HMAC-SHA256 request signing, timestamp + nonce replay protection, IP rate-limit lockout, stealth HTTP 404 on invalid/scanner requests, optional IP allowlist & DB host whitelist, built-in PHP script generator
- **Security first**
  - Secrets live only in the **OS Credential Vault** (Windows Credential Manager / macOS Keychain / Linux Secret Service)
  - **Encrypted Connection Backup** (AES-256-GCM + PBKDF2-HMAC-SHA256) plus direct UI import for **SQLyog (`.sycs`)** and **HeidiSQL (`.txt`)**
  - Optional local **App Lock (PIN)** with salted SHA-256 hash and idle auto-lock
  - Production / Read-Only safety banner in SQL Editor, **Requires VPN** badge & filter tab, connection notes, and automatic secret redaction across logs and error messages
- **Monaco SQL editor & Workbench UX**
  - Multi-tab workspace with right-click tab management, `Ctrl+Shift+T` reopen closed tab, Command Palette (`Ctrl+K`), resizable pane persistence
  - Dialect-aware highlighting, schema-aware autocomplete, SQL formatter, parameterized queries (`:param`), virtualized result grid for large datasets, quick **Reconnect**, `EXPLAIN`, query cancellation, manual transactions, destructive-SQL confirmation, query history and snippets
- **Table data browser & structure inspector** — server-side pagination, sorting, visual filter builder, column hide/show picker, copy row as `INSERT`/`JSON`/`CSV`, PK-aware CRUD with SQL preview, structure / indexes / constraints / foreign keys / DDL
- **Structure design & administration** — visual table designer, interactive ERD, live server monitor, user / role / privilege manager, grouped **Tools ▾** menu with descriptive sub-labels
- **Import / export / backup** — CSV, TSV, XLSX, JSON, SQL; GZIP / ZIP; native `mysqldump` / `pg_dump` integration with a built-in SQL dump fallback
- **Compare & synchronization** — schema compare with side-by-side DDL diff, data compare with PK/unique-key/full-row fallback, 2-stage A/B action staging (`Apply A → B` / `Apply B → A`) with single combined SQL Review & Approval
- **Cross-engine data transfer** — explicit type mapping with warnings, portable `DEFAULT` & non-PK index transfer, generated target DDL preview, batched transfer with cancel and per-table logs
- **Workspaces** — save and restore SQL editor tabs (never stores credentials)
- Dark / light themes, `PHY/DS` monogram icon, and visible loading feedback on every long-running operation

> Known limits (SQL Server administration and sync SQL, binary-column transfer, Oracle / DuckDB / Redis) are tracked honestly in [Docs/roadmap.md](Docs/roadmap.md).

## Documentation

- [Product Specification](Docs/spesifikasi-database-manager.md)
- [System Architecture](Docs/architecture.md)
- [Development Roadmap](Docs/roadmap.md)
- [Driver Adapter Contract](Docs/driver-contract.md)

## Development Commands

```powershell
# Install frontend dependencies
npm install

# Frontend type check and unit tests
npm run typecheck
npm test

# Rust backend unit and SQLite integration tests
cargo test --lib --manifest-path src-tauri/Cargo.toml

# Launch the Tauri desktop app in development mode
npm run tauri dev

# Build the production Windows installer
npm run tauri build
```
