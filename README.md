# Phy Database Studio (PhyDS) — Multi-Engine Desktop Database Workbench

A modern desktop database management workbench inspired by SQLyog, DBeaver, and TablePlus — built on **Tauri 2**, **Rust**, **Vue 3 + TypeScript**, **Monaco Editor**, and **Tailwind CSS**.

## Features

- **Multi-engine driver adapters**
  - **MySQL** & **MariaDB** (TCP, SSL/TLS, SSH tunnel, metadata introspection, DDL export, `KILL QUERY` cancellation)
  - **PostgreSQL** (catalogs, schemas, tables, views, routines, triggers, sequences, indexes, FK relations, `pg_cancel_backend` cancellation)
  - **CockroachDB** (PostgreSQL wire protocol, default port 26257)
  - **SQLite** (open existing or create new local `.sqlite` / `.db` files)
  - **Microsoft SQL Server** (`tiberius`: browse, query, CRUD, transactions, export)
- **SSH tunneling** — password and OpenSSH private key (+ passphrase), optional jump host, `known_hosts` verification, standalone SSH test
- **Security first**
  - Secrets live only in the **OS Credential Vault** (Windows Credential Manager / macOS Keychain / Linux Secret Service)
  - Local configuration is stored in SQLite (`phyds_meta.sqlite`) without plaintext passwords or private keys
  - Automatic secret redaction across logs and error messages
- **Monaco SQL editor** — multi-tab workspace, dialect-aware highlighting, schema-aware autocomplete, SQL formatter, execute selected / current / all, `EXPLAIN`, query cancellation, manual transactions, read-only lock, destructive-SQL confirmation, query history and snippets
- **Table data browser & structure inspector** — server-side pagination, sorting, visual filter builder, PK-aware CRUD with SQL preview, structure / indexes / constraints / foreign keys / DDL
- **Structure design & administration** — visual table designer, interactive ERD, live server monitor, user / role / privilege manager
- **Import / export / backup** — CSV, TSV, XLSX, JSON, SQL; GZIP / ZIP; native `mysqldump` / `pg_dump` integration with a built-in SQL dump fallback
- **Compare & synchronization** — schema compare with side-by-side DDL diff, key-based data compare with checksum pre-filtering, reviewed and approved synchronization SQL
- **Cross-engine data transfer** — explicit type mapping with warnings, generated target DDL preview, batched transfer with cancel and per-table logs
- **Workspaces** — save and restore SQL editor tabs (never stores credentials)
- Dark / light themes and visible loading feedback on every long-running operation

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
