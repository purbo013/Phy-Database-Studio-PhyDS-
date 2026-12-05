# Spesifikasi Aplikasi Database Manager

> Dokumen kebutuhan produk dan teknis untuk membangun aplikasi desktop
> pengelola database multi-engine, dengan kemampuan setara
> SQLyog/DBeaver untuk kebutuhan administrasi, query, migrasi,
> impor-ekspor, dan perbandingan database.

## 1. Ringkasan Produk

Bangun aplikasi **Database Manager** berbasis desktop yang memungkinkan
pengguna mengelola berbagai jenis database dari satu aplikasi. Pengguna
dapat terhubung ke database lokal maupun server remote, menggunakan
koneksi langsung atau SSH Tunnel, menjalankan query, mengelola struktur
dan data, melakukan backup/restore, import/export, serta membandingkan
dan menyinkronkan dua database.

Aplikasi harus terasa seperti aplikasi database profesional: cepat,
stabil untuk dataset besar, mendukung banyak koneksi dan tab, memiliki
SQL editor yang nyaman, serta menyediakan konfirmasi dan perlindungan
untuk operasi berisiko.

### Tujuan utama

1.  Satu aplikasi untuk banyak database engine.
2.  Koneksi lokal, jaringan, remote server, dan SSH tunnel.
3.  SQL editor dengan syntax highlighting, autocomplete, formatter,
    query history, dan hasil query berbentuk grid.
4.  Manajemen database, schema, table, view, function, procedure,
    trigger, index, user, dan permission sesuai kemampuan engine.
5.  Import, export, backup, restore, serta transfer data.
6.  Perbandingan struktur dan data antar database.
7.  Eksekusi query yang aman, terukur, dan mudah diaudit.

### Target platform

-   Prioritas: Windows 10/11 64-bit.
-   Arsitektur disiapkan agar dapat dikembangkan ke Linux dan macOS.
-   Aplikasi desktop, bukan aplikasi web yang hanya berjalan di browser.
-   Dapat bekerja dengan database lokal maupun server yang dapat
    dijangkau melalui jaringan.

## 2. Teknologi yang Direkomendasikan

Gunakan arsitektur desktop dengan pemisahan UI dan engine koneksi
database.

  Bagian                      Teknologi
  --------------------------- ---------------------------------------------------------
  Desktop shell               Tauri 2
  Frontend                    Vue 3 + TypeScript
  UI                          Tailwind CSS atau Bootstrap 5 dengan komponen konsisten
  State management            Pinia
  SQL editor                  Monaco Editor
  Grid data                   AG Grid Community atau grid virtualisasi setara
  Backend desktop             Rust
  Database drivers            Adapter/driver per engine
  SSH tunnel                  SSH client library di backend Rust
  Penyimpanan konfigurasi     SQLite lokal
  Secure credential storage   OS keychain/credential vault
  Logging                     tracing di Rust + log viewer di UI
  Packaging                   Installer Windows (.msi/.exe), auto-update opsional

**Catatan arsitektur:** jangan menjalankan koneksi database langsung
dari browser/frontend. Semua koneksi, kredensial, SSH tunnel, query,
file I/O, dan operasi database harus dilakukan oleh backend desktop.
Frontend berkomunikasi melalui command/API internal Tauri.

Jika implementasi driver Rust untuk suatu engine belum matang, buat
adapter terpisah yang dapat memakai driver native resmi atau proses
helper. Jangan mengorbankan stabilitas aplikasi hanya demi memaksakan
satu library.

## 3. Dukungan Database Engine

### Prioritas implementasi

  ------------------------------------------------------------------------
  Engine                                   Prioritas Fitur inti
  --------------------- ---------------------------- ---------------------
  MySQL                                           P0 Connect, browse,
                                                     query, CRUD,
                                                     import/export,
                                                     backup, compare

  MariaDB                                         P0 Fitur setara MySQL
                                                     dengan penyesuaian
                                                     kompatibilitas

  PostgreSQL                                      P0 Database, schema,
                                                     table, sequence,
                                                     view, function, query

  SQLite                                          P1 Buka file lokal,
                                                     browse, query,
                                                     import/export, backup

  Microsoft SQL Server                            P1 Connect, browse,
                                                     query, CRUD,
                                                     import/export

  Oracle Database                                 P2 Adapter terpisah;
                                                     koneksi dan fitur
                                                     inti

  CockroachDB                                     P2 Kompatibilitas
                                                     PostgreSQL dengan
                                                     pemeriksaan fitur

  DuckDB                                          P2 File/database lokal
                                                     dan analitik

  Redis                                           P3 Dukungan sebagai
                                                     key-value browser,
                                                     bukan SQL editor
                                                     penuh
  ------------------------------------------------------------------------

Buat sistem **Driver Adapter** agar engine baru dapat ditambahkan tanpa
mengubah seluruh aplikasi.

### Kontrak adapter

Setiap adapter minimal menyediakan:

-   `connect(config)`
-   `disconnect(connectionId)`
-   `testConnection(config)`
-   `getServerInfo(connectionId)`
-   `listDatabases(connectionId)`
-   `listSchemas(connectionId, database)`
-   `listTables(connectionId, schema)`
-   `getTableStructure(connectionId, tableRef)`
-   `getTableIndexes(connectionId, tableRef)`
-   `getTableConstraints(connectionId, tableRef)`
-   `getTableRelations(connectionId, tableRef)`
-   `previewTableData(connectionId, tableRef, pagination)`
-   `executeQuery(connectionId, sql, options)`
-   `cancelQuery(queryId)`
-   `beginTransaction(connectionId)`
-   `commitTransaction(connectionId)`
-   `rollbackTransaction(connectionId)`
-   `exportSchema(connectionId, scope, options)`
-   `getCapabilities(connectionId)`

Adapter wajib mengembalikan daftar kapabilitas engine. UI hanya
menampilkan tindakan yang memang didukung engine tersebut. Jangan
mengasumsikan semua database memiliki fitur, sintaks, atau metadata yang
sama.

## 4. Manajemen Koneksi

### 4.1 Buat koneksi

Form koneksi minimal memiliki:

-   Nama koneksi dan warna/ikon penanda.
-   Engine database.
-   Host/IP atau socket.
-   Port default sesuai engine, tetapi dapat diubah.
-   Username dan password.
-   Database awal (opsional).
-   Authentication mode jika engine mendukung.
-   Connection timeout dan query timeout.
-   SSL/TLS mode dan opsi sertifikat.
-   Encoding/charset jika relevan.
-   Opsi advanced yang spesifik per engine.

Sediakan tombol **Test Connection**, **Save**, dan **Connect**.
Tampilkan pesan kesalahan yang jelas dan dapat disalin.

### 4.2 Jenis koneksi

-   Localhost.
-   Local network/LAN.
-   Remote server melalui TCP.
-   Unix socket/named pipe jika didukung.
-   SSH Tunnel.
-   SSL/TLS langsung.
-   SSH Tunnel + SSL/TLS database jika diperlukan.

### 4.3 SSH Tunnel

Dukung:

-   SSH host, port, username.
-   Password authentication.
-   Private key authentication (OpenSSH PEM/format yang didukung).
-   Passphrase private key.
-   Local forwarding ke host dan port database tujuan.
-   Jump host/bastion opsional.
-   Keep-alive dan reconnect.
-   Validasi host key dan penyimpanan known-hosts.
-   Status tunnel: connecting, connected, disconnected, error.
-   Tombol test SSH dan test database melalui tunnel.

**Keamanan SSH:** - Jangan menonaktifkan verifikasi host key secara
default. - Jangan menulis password, private key, atau passphrase ke
log. - Simpan rahasia di OS keychain/credential vault. - Jangan
menyimpan rahasia dalam bentuk plaintext di file konfigurasi. - Tutup
tunnel ketika koneksi dilepas atau aplikasi keluar.

### 4.4 Manajemen koneksi tersimpan

-   Folder/group koneksi.
-   Favorite/pinned connection.
-   Duplikasi konfigurasi koneksi tanpa menyalin rahasia secara tidak
    aman.
-   Export/import profil koneksi tanpa password secara default.
-   Koneksi terakhir dan reconnect.
-   Indikator koneksi aktif.
-   Multi-connection dalam satu sesi.
-   Rename, edit, delete, dan test koneksi.

## 5. Antarmuka dan Navigasi

### Layout utama

1.  **Sidebar kiri:** daftar koneksi, database, schema, dan objek.
2.  **Area tengah:** tab SQL editor, table data, struktur, dan compare.
3.  **Panel bawah:** hasil query, messages, execution plan, dan log.
4.  **Toolbar atas:** koneksi aktif, database aktif, tombol run, stop,
    commit, rollback, import/export.
5.  **Status bar:** engine, host, database, user, durasi query, jumlah
    row, status transaksi.

### Prinsip UX

-   Modern, clean, profesional, tidak terlalu ramai.
-   Mendukung light mode dan dark mode.
-   Tab dapat ditutup, dipin, dan dipulihkan.
-   Panel dapat di-resize.
-   Context menu sesuai objek.
-   Search cepat untuk koneksi dan objek.
-   Shortcut keyboard dapat dikustomisasi.
-   Operasi panjang menampilkan progress dan tombol cancel.
-   Jangan memblokir UI ketika query atau transfer berjalan.

### Object Explorer

Tampilkan tree yang menyesuaikan engine:

-   Connections
-   Databases
-   Schemas
-   Tables
-   Views
-   Materialized Views jika tersedia
-   Functions
-   Stored Procedures
-   Triggers
-   Sequences
-   Indexes
-   Users/Roles
-   Extensions atau objek khusus engine

Fitur explorer:

-   Refresh node.
-   Filter/search objek.
-   Sort nama objek.
-   Expand/collapse.
-   Open table.
-   View structure.
-   Generate SQL.
-   Create, alter, drop sesuai permission.
-   Copy nama objek dan qualified name.
-   Tampilkan ukuran tabel/database jika tersedia.

## 6. SQL Editor

SQL editor merupakan fitur inti aplikasi.

### Fitur wajib

-   Syntax highlighting sesuai dialect.
-   Autocomplete keyword, database, schema, table, column, alias,
    function.
-   SQL formatter per dialect.
-   Find/replace.
-   Multi-cursor dan multi-tab.
-   Line number dan bracket matching.
-   Comment/uncomment.
-   Indent/outdent.
-   Error underline jika parser mendukung.
-   Execute current statement.
-   Execute selected SQL.
-   Execute entire script.
-   Stop/cancel query.
-   Query timeout.
-   Parameterized query support bila memungkinkan.
-   SQL snippets/template.
-   Query history.
-   Save/open SQL file.
-   Tab unsaved indicator.
-   Result set lebih dari satu jika driver mendukung.
-   Copy result, copy as SQL/JSON/CSV.
-   Export result langsung.

### Eksekusi query

-   `Run` untuk statement aktif/seleksi.
-   `Run All` untuk seluruh script.
-   `Explain` / `Explain Analyze` sesuai engine.
-   Tampilkan durasi, row count, affected rows, dan pesan engine.
-   Tampilkan error dengan nomor baris/kolom jika tersedia.
-   Query yang berjalan harus dapat dibatalkan.
-   Jangan menganggap query berhasil hanya karena koneksi tidak error;
    tampilkan status eksekusi dari driver.
-   Untuk query multi-statement, tampilkan setiap result set secara
    terpisah.

### Perlindungan query

-   Konfirmasi tambahan untuk `DROP`, `TRUNCATE`, `DELETE` tanpa
    `WHERE`, perubahan massal, dan operasi destruktif lain.
-   Opsi konfirmasi dapat disesuaikan per koneksi, tetapi perlindungan
    berisiko tinggi aktif secara default.
-   Tampilkan koneksi/database target secara jelas sebelum eksekusi
    berisiko.
-   Sediakan read-only mode per koneksi.
-   Jangan otomatis menjalankan SQL hasil generate tanpa persetujuan
    pengguna.
-   Sediakan opsi transaksi manual/auto-commit sesuai kemampuan engine.

## 7. Table Data Browser

Setiap tabel dapat dibuka dalam tab khusus.

### Tampilan data

-   Grid dengan virtual scrolling.
-   Pagination server-side.
-   Sort kolom.
-   Filter per kolom.
-   Search data.
-   Hide/show dan reorder kolom.
-   Resize kolom.
-   Format tanggal, waktu, angka, boolean, JSON, binary.
-   Copy cell, row, dan selected range.
-   Copy sebagai TSV, CSV, JSON, atau SQL INSERT.
-   Export data yang sedang ditampilkan atau seluruh data.

### CRUD

-   Insert row.
-   Edit cell/row.
-   Delete selected row.
-   Bulk update/delete dengan filter.
-   NULL handling yang jelas.
-   Generate INSERT/UPDATE/DELETE SQL.
-   Apply/Cancel perubahan.
-   Transaction-aware editing bila engine mendukung.
-   Deteksi primary key atau unique key untuk identifikasi row.

Jangan mengizinkan inline edit yang ambigu pada tabel tanpa primary
key/unique key tanpa peringatan. Tampilkan bahwa update/delete mungkin
tidak dapat mengidentifikasi satu row secara aman.

### Filter builder

Sediakan filter visual:

-   AND/OR group.
-   Operator `=`, `!=`, `>`, `>=`, `<`, `<=`, `LIKE`, `IN`, `BETWEEN`,
    `IS NULL`, `IS NOT NULL`.
-   Value input sesuai tipe kolom.
-   Preview SQL.
-   Apply, reset, dan simpan filter.

## 8. Struktur dan Desain Database

### Table structure

Tampilkan:

-   Column name.
-   Data type.
-   Length/precision/scale.
-   Nullable.
-   Default value.
-   Primary key.
-   Auto increment/identity.
-   Generated/computed column.
-   Comment.
-   Collation/charset jika tersedia.

### Objek database

Dukung operasi create/alter/drop untuk:

-   Database.
-   Schema.
-   Table.
-   Column.
-   Primary key.
-   Foreign key.
-   Unique constraint.
-   Check constraint.
-   Index.
-   View.
-   Function.
-   Stored procedure.
-   Trigger.
-   Sequence.

Form editor harus menyesuaikan kemampuan masing-masing engine. Sediakan
tab **Structure**, **Indexes**, **Foreign Keys**, **Constraints**,
**Triggers**, dan **SQL Preview** jika relevan.

### Visual relation / ERD

-   Generate diagram relasi dari foreign key.
-   Tampilkan table, kolom, PK, FK, dan relasi.
-   Zoom, pan, drag table.
-   Auto layout.
-   Export diagram ke PNG/SVG/PDF.
-   Pilih schema/tabel yang ingin dimasukkan.
-   Jangan mengarang relasi bila foreign key tidak tersedia; relasi
    manual harus ditandai sebagai relasi buatan pengguna.

## 9. Import Data

Sediakan wizard import bertahap:

1.  Pilih sumber file.
2.  Pilih target connection/database/schema/table.
3.  Preview data.
4.  Deteksi delimiter, quote, encoding, header.
5.  Mapping kolom sumber ke kolom target.
6.  Atur tipe data dan format tanggal/angka.
7.  Pilih strategi import.
8.  Preview SQL/aksi.
9.  Jalankan dan tampilkan progress.

### Format import

-   CSV.
-   TSV.
-   Excel XLSX.
-   JSON.
-   SQL dump/script.
-   XML opsional.
-   Copy/paste dari clipboard.

### Strategi import

-   Insert only.
-   Replace/truncate lalu insert (wajib konfirmasi).
-   Upsert jika engine mendukung.
-   Ignore duplicate.
-   Update existing berdasarkan key.
-   Append.
-   Import ke tabel baru.
-   Batch insert dengan ukuran batch yang dapat diatur.

### Fitur tambahan

-   Mapping kolom tersimpan sebagai template.
-   Preview sample data.
-   Deteksi encoding.
-   Penanganan NULL, empty string, dan default.
-   Validasi tipe data.
-   Skip/error row policy.
-   Log row gagal beserta nomor baris dan penyebab.
-   Resume/retry jika aman dan memungkinkan.
-   Progress jumlah berhasil/gagal/dilewati.

## 10. Export Data dan Schema

### Format export

-   CSV.
-   TSV.
-   XLSX.
-   JSON.
-   SQL INSERT.
-   SQL dump.
-   XML opsional.
-   Clipboard.

### Opsi export

-   Seluruh database.
-   Schema tertentu.
-   Tabel tertentu.
-   Selected rows.
-   Hasil query.
-   Struktur saja.
-   Data saja.
-   Struktur + data.
-   Pilih tabel/kolom.
-   Include indexes, constraints, views, routines, triggers sesuai
    dukungan engine.
-   Kompresi ZIP/GZIP opsional.
-   Encoding dan delimiter.
-   Chunking/streaming untuk data besar.
-   Progress, cancel, dan log.

### Backup dan restore

-   Backup per database/schema/table.
-   Restore dari dump yang didukung.
-   Pilihan include structure/data.
-   Progress dan log.
-   Validasi target sebelum restore.
-   Peringatan jika restore menimpa objek.
-   Sediakan integrasi native utility seperti `mysqldump`, `mysql`,
    `pg_dump`, `pg_restore`, atau tool resmi engine bila lebih
    aman/andal.
-   Deteksi versi utility dan tampilkan jika belum terpasang.
-   Jangan mengklaim backup konsisten jika metode yang digunakan tidak
    menjaminnya.

## 11. Database Compare dan Synchronization

Fitur pembeda penting: membandingkan dua koneksi/database, termasuk
antar server.

### 11.1 Schema comparison

Pengguna memilih:

-   Source connection/database/schema.
-   Target connection/database/schema.
-   Objek yang dibandingkan.
-   Rules/ignore list.

Bandingkan:

-   Database/schema.
-   Table.
-   Column dan tipe data.
-   Default, nullable, collation.
-   Primary key.
-   Foreign key.
-   Index.
-   Unique/check constraint.
-   View.
-   Function/procedure.
-   Trigger.
-   Sequence.
-   Table options yang relevan.

Status hasil:

-   Same.
-   Only in source.
-   Only in target.
-   Different.
-   Unsupported/Not comparable.

Tampilkan detail perbedaan secara berdampingan dan highlight bagian yang
berubah.

### 11.2 Data comparison

-   Pilih tabel yang akan dibandingkan.
-   Tentukan primary key atau key pembanding.
-   Pilih kolom yang dibandingkan.
-   Bandingkan row yang sama, hanya di source, hanya di target, dan
    nilai yang berbeda.
-   Mendukung filter agar tidak harus membandingkan seluruh tabel.
-   Pagination/chunking untuk tabel besar.
-   Tampilkan ringkasan jumlah row berbeda.
-   Opsi checksum/hash untuk mempercepat identifikasi kandidat berbeda,
    dengan verifikasi detail untuk hasil akhir.
-   Tangani NULL, collation, timezone, numeric precision, dan perbedaan
    tipe data secara eksplisit.

### 11.3 Generate synchronization SQL

Setelah compare, pengguna dapat memilih perubahan yang ingin diterapkan:

-   Source → Target.
-   Target → Source.
-   Pilih objek tertentu.
-   Generate SQL preview.
-   Review sebelum execute.
-   Simpan script hasil generate.
-   Jalankan dalam transaction bila didukung.
-   Tampilkan log hasil per objek.

**Aturan keselamatan wajib:** - Compare tidak boleh otomatis mengubah
database. - Synchronization selalu memerlukan preview dan persetujuan
pengguna. - Tampilkan arah sinkronisasi dan target dengan jelas. -
Sediakan opsi backup sebelum perubahan. - Beri peringatan untuk operasi
drop, truncate, destructive alter, dan konflik data. - Jangan jalankan
generated SQL secara otomatis setelah compare.

## 12. Data Transfer dan Database Migration

-   Transfer tabel antar koneksi.
-   Transfer schema dan data.
-   Pilih tabel/kolom.
-   Mapping tipe data antar engine.
-   Mapping nama schema/database.
-   Batch transfer.
-   Progress dan cancel.
-   Error log per tabel/row.
-   Retry untuk batch yang gagal jika aman.
-   Opsi truncate target (konfirmasi wajib).
-   Opsi create target table.
-   Opsi transfer data saja atau schema + data.
-   Estimasi jumlah row dan ukuran bila dapat dihitung.

Buat mapping tipe data lintas engine yang eksplisit. Tampilkan warning
jika tipe sumber tidak memiliki padanan tepat di target. Jangan
diam-diam mengubah presisi, timezone, unsigned, JSON, enum, binary, atau
tipe khusus engine.

## 13. Query History, Snippets, dan Workspace

### Query history

-   Simpan query yang dijalankan.
-   Catat waktu, koneksi, database, durasi, status, dan error ringkas.
-   Search/filter berdasarkan teks, tanggal, koneksi, dan status.
-   Pin/favorite query.
-   Re-run query.
-   Copy query.
-   Atur retensi history.
-   Opsi mengecualikan query sensitif dari history.

### Snippets

-   Snippet bawaan per engine.
-   Snippet custom.
-   Kategori dan shortcut.
-   Placeholder variabel.
-   Contoh: select table, describe table, find duplicate, row count,
    table size, create index.

### Workspace

-   Simpan layout tab.
-   Simpan SQL editor per workspace.
-   Reopen session terakhir secara opsional.
-   Pisahkan workspace berdasarkan proyek/server.
-   Jangan menyimpan password di workspace.

## 14. User, Role, dan Permission

Untuk engine yang mendukung:

-   List user/role.
-   Create/edit/drop user atau role.
-   Grant/revoke permission.
-   Lihat privilege per database/schema/table.
-   Generate SQL permission.
-   Tampilkan warning sebelum revoke atau perubahan akses.
-   Fitur yang membutuhkan privilege tinggi harus dinonaktifkan atau
    menjelaskan permission yang dibutuhkan.

Jangan menampilkan password lama atau mencoba mengambil password yang
tersimpan di server.

## 15. Monitoring dan Tools Tambahan

Sesuai kemampuan engine:

-   Active connections.
-   Running queries/process list.
-   Kill/cancel query.
-   Database/table size.
-   Table row estimate.
-   Index information.
-   Server version dan uptime.
-   Lock/wait information.
-   Explain plan.
-   Query timing.
-   Basic server metrics.

Tandai fitur yang membutuhkan privilege khusus. Monitoring tidak boleh
menjalankan query berat secara otomatis tanpa persetujuan pengguna.

## 16. Keamanan

Keamanan adalah persyaratan wajib, bukan fitur tambahan.

-   Rahasia disimpan menggunakan OS credential vault/keychain.
-   Enkripsi konfigurasi lokal yang sensitif.
-   Jangan log password, token, private key, atau connection string
    lengkap.
-   TLS/SSL didukung dan verifikasi sertifikat tidak dimatikan secara
    default.
-   SSH host key diverifikasi.
-   Validasi path file import/export.
-   Proteksi terhadap path traversal.
-   Batas ukuran file dan memori.
-   Query execution memiliki timeout dan cancellation.
-   Konfirmasi operasi destruktif.
-   Read-only mode.
-   Masking informasi sensitif di log.
-   Lock aplikasi opsional.
-   Hapus credential saat koneksi dihapus jika pengguna memilih.
-   Tidak mengirim data database ke layanan cloud.
-   Telemetry nonaktif secara default atau harus opt-in secara jelas.

## 17. Performa dan Skalabilitas

-   Gunakan streaming untuk hasil query besar.
-   Jangan memuat seluruh tabel ke RAM.
-   Pagination dilakukan di server/database.
-   Grid menggunakan virtual scrolling.
-   Import/export menggunakan batch dan streaming.
-   Query berjalan di background task.
-   Cancellation harus diteruskan ke driver.
-   Batasi jumlah koneksi paralel sesuai konfigurasi.
-   Cache metadata dengan tombol refresh.
-   Cache dapat dibersihkan.
-   Tampilkan indikator bahwa data berasal dari cache.
-   Uji tabel dengan jutaan row dan hasil query besar.
-   Hindari blocking UI thread.

## 18. Error Handling dan Logging

Kategori error:

-   Connection failed.
-   Authentication failed.
-   SSH failed.
-   TLS/certificate error.
-   Permission denied.
-   SQL syntax error.
-   Query timeout.
-   Query cancelled.
-   Import/export error.
-   Driver unavailable.
-   Unsupported feature.
-   File access error.

Setiap error harus menampilkan: - Pesan yang mudah dipahami. - Detail
teknis yang dapat diperluas. - Engine dan koneksi terkait (tanpa
rahasia). - Saran tindakan bila memungkinkan. - Tombol copy error
detail.

Log aplikasi dapat difilter berdasarkan waktu, level, koneksi, dan
modul. Sediakan export log untuk debugging dengan rahasia otomatis
disensor.

## 19. Pengaturan Aplikasi

-   Theme light/dark/system.
-   Font dan ukuran SQL editor.
-   Tab size dan word wrap.
-   SQL formatter preferences.
-   Default limit row.
-   Default query timeout.
-   Default auto-commit.
-   Konfirmasi query berisiko.
-   Lokasi default export.
-   Pengaturan backup.
-   Pengaturan query history.
-   Driver/tool paths.
-   Bahasa UI.
-   Shortcut keyboard.
-   Proxy/network jika dibutuhkan.

## 20. Struktur Proyek yang Disarankan

Contoh struktur awal:

``` text
database-manager/
├── src/
│   ├── app/
│   ├── components/
│   │   ├── layout/
│   │   ├── connection/
│   │   ├── object-explorer/
│   │   ├── sql-editor/
│   │   ├── data-grid/
│   │   ├── import-export/
│   │   └── compare/
│   ├── views/
│   │   ├── WorkspaceView.vue
│   │   ├── ConnectionManagerView.vue
│   │   ├── QueryHistoryView.vue
│   │   ├── ImportExportView.vue
│   │   ├── CompareView.vue
│   │   └── SettingsView.vue
│   ├── stores/
│   ├── composables/
│   ├── services/
│   ├── types/
│   └── router/
├── src-tauri/
│   ├── src/
│   │   ├── commands/
│   │   ├── connection/
│   │   ├── drivers/
│   │   │   ├── mysql/
│   │   │   ├── postgres/
│   │   │   ├── sqlite/
│   │   │   ├── mssql/
│   │   │   └── ...
│   │   ├── ssh/
│   │   ├── query/
│   │   ├── metadata/
│   │   ├── import_export/
│   │   ├── compare/
│   │   ├── security/
│   │   └── storage/
│   └── tauri.conf.json
├── docs/
├── tests/
└── README.md
```

Struktur dapat disesuaikan saat implementasi, tetapi pemisahan frontend,
command layer, driver, SSH, keamanan, dan modul operasi harus
dipertahankan.

## 21. Model Data Lokal

Gunakan SQLite lokal untuk menyimpan metadata aplikasi, bukan isi
database remote.

Tabel lokal yang disarankan:

-   `connection_profiles`
-   `connection_groups`
-   `connection_options`
-   `workspace_sessions`
-   `saved_queries`
-   `query_history`
-   `sql_snippets`
-   `import_templates`
-   `compare_profiles`
-   `app_settings`
-   `recent_files`

Password dan private key tidak boleh disimpan langsung pada tabel ini.
Simpan referensi credential vault/keychain saja.

## 22. Testing dan Quality Assurance

### Unit test

-   SQL dialect formatting.
-   Mapping tipe data.
-   Filter builder.
-   Query risk detection.
-   Schema diff.
-   Data diff.
-   Import parsing.
-   Credential redaction.

### Integration test

Gunakan container/test database untuk: - MySQL. - MariaDB. -
PostgreSQL. - SQLite. - SQL Server jika environment tersedia.

Uji: - Direct connection. - SSH tunnel. - TLS. - Reconnect. - Query
cancel. - Transaction rollback. - Import/export. - Backup/restore. -
Schema compare. - Data compare. - Cross-engine transfer.

### Acceptance test

Aplikasi dianggap layak untuk rilis awal jika:

1.  Pengguna dapat menyimpan dan mengelola beberapa koneksi.
2.  MySQL, MariaDB, PostgreSQL, dan SQLite dapat digunakan untuk fitur
    inti.
3.  Koneksi lokal dan remote berhasil.
4.  SSH tunnel dapat digunakan dengan password dan private key.
5.  SQL editor dapat menjalankan query dan menampilkan hasil.
6.  Table browser dapat membaca dan mengedit data dengan aman.
7.  Import CSV/JSON/XLSX dan export CSV/JSON/XLSX/SQL berjalan.
8.  Backup/restore berjalan untuk engine yang didukung.
9.  Schema compare menghasilkan perbedaan yang benar.
10. Data compare dapat membandingkan tabel berdasarkan key.
11. Synchronization menghasilkan SQL preview dan tidak mengeksekusi
    tanpa persetujuan.
12. Operasi panjang tidak membuat UI freeze.
13. Kredensial tidak muncul di log atau file konfigurasi plaintext.

## 23. Tahapan Pengembangan

Jangan membangun semua fitur sekaligus. Bangun fondasi yang bisa diuji,
lalu tambah modul secara bertahap.

### Phase 1 --- Foundation dan koneksi

-   Setup Tauri 2 + Vue 3 + TypeScript.
-   Layout utama.
-   Connection manager.
-   Driver adapter contract.
-   MySQL, MariaDB, PostgreSQL, SQLite.
-   Direct connection.
-   SSH tunnel.
-   Secure credential storage.
-   Object explorer dasar.

**Hasil:** pengguna dapat menyimpan koneksi dan menjelajahi database.

### Phase 2 --- SQL Editor dan Data Browser

-   Monaco editor.
-   Syntax highlighting dan autocomplete.
-   Execute selected/current/all.
-   Query cancellation.
-   Result grid.
-   Query history.
-   Table data browser.
-   CRUD dan filter builder.

**Hasil:** aplikasi sudah dapat dipakai untuk pekerjaan SQL harian.

### Phase 3 --- Structure dan Administration

-   Table structure editor.
-   Index, key, constraint.
-   View, routine, trigger.
-   User/role/permission.
-   ERD dasar.
-   Explain plan dan process monitor.

**Hasil:** fitur administrasi database inti.

### Phase 4 --- Import, Export, Backup, Restore

-   CSV, TSV, JSON, XLSX, SQL.
-   Import wizard dan mapping.
-   Export wizard.
-   Native backup/restore tools.
-   Progress, cancel, error report.

**Hasil:** perpindahan data dan backup operasional.

### Phase 5 --- Compare dan Synchronization

-   Schema compare.
-   Data compare.
-   Diff viewer.
-   Generate synchronization SQL.
-   Review, backup reminder, dan approval sebelum execute.

**Hasil:** perbandingan dan sinkronisasi dua database.

### Phase 6 --- Advanced dan Polish

-   SQL Server.
-   Oracle dan engine tambahan.
-   Cross-engine migration.
-   Advanced monitoring.
-   Workspace.
-   Plugin/driver extension.
-   Installer, updater, dokumentasi, dan optimasi.

## 24. Prioritas MVP

Agar proyek tidak terlalu besar sejak awal, MVP wajib mencakup:

-   Desktop app Tauri + Vue 3.
-   MySQL/MariaDB/PostgreSQL/SQLite.
-   Direct connection dan SSH tunnel.
-   Connection manager.
-   Object explorer.
-   SQL editor dan result grid.
-   Table browser dan CRUD.
-   Query history.
-   Import CSV/JSON.
-   Export CSV/JSON/SQL.
-   Schema compare dasar.
-   Secure credential storage.

Fitur seperti Oracle, SQL Server, ERD lanjutan, data compare skala
besar, dan cross-engine migration dapat masuk fase berikutnya.

## 25. Instruksi Implementasi untuk AI Coding Agent

Bangun aplikasi ini sebagai produk nyata, bukan sekadar mockup UI.

1.  Mulai dengan membaca dan memahami seluruh spesifikasi.
2.  Buat `docs/architecture.md`, `docs/roadmap.md`, dan
    `docs/driver-contract.md`.
3.  Buat project skeleton dan pastikan aplikasi dapat dijalankan serta
    dibuild.
4.  Implementasikan satu alur end-to-end terlebih dahulu: tambah koneksi
    MySQL → test → connect → browse database → buka tabel → jalankan
    query → tampilkan hasil.
5.  Setelah alur tersebut stabil, implementasikan PostgreSQL, MariaDB,
    SQLite, lalu SSH tunnel.
6.  Buat abstraction driver sebelum menambahkan banyak engine.
7.  Semua tombol UI harus memiliki fungsi nyata. Jangan membuat tombol
    dekoratif atau aksi palsu.
8.  Jangan menampilkan fitur seolah sudah didukung jika backend belum
    mengimplementasikannya. Gunakan status `Coming soon` atau
    sembunyikan.
9.  Setiap fase harus memiliki test dan catatan perubahan.
10. Jangan menulis seluruh aplikasi dalam satu file besar.
11. Jangan menaruh password di frontend state yang persisten, log, atau
    konfigurasi plaintext.
12. Jangan melakukan operasi destruktif tanpa konfirmasi.
13. Gunakan pagination/streaming untuk data besar.
14. Pertahankan konsistensi desain dan pola komponen.
15. Jika ada keputusan teknis yang belum jelas, dokumentasikan asumsi
    dan pilih solusi yang paling stabil serta mudah dirawat.

### Definition of Done setiap modul

-   UI selesai dan terhubung ke backend nyata.
-   Loading, empty, success, dan error state tersedia.
-   Validasi input tersedia.
-   Operasi dapat dibatalkan jika relevan.
-   Tidak ada credential bocor.
-   Unit/integration test yang relevan lulus.
-   Dokumentasi penggunaan dan batasan fitur diperbarui.

------------------------------------------------------------------------

## 26. Prinsip Produk

Aplikasi ini ditujukan sebagai **database workbench desktop
multi-engine**, bukan hanya SQL query runner. Prioritas utama adalah
keandalan koneksi, keamanan, kecepatan untuk data besar, dan ketepatan
operasi database.

Utamakan fitur inti yang benar-benar stabil sebelum mengejar banyaknya
daftar fitur. Semua perbedaan perilaku antar-engine harus ditangani
melalui driver capability dan dialect masing-masing, bukan dengan asumsi
bahwa semua SQL kompatibel.
