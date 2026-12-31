pub mod mssql;
pub mod mysql;
pub mod postgres;
pub mod sqlite;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::error::AppResult;
use crate::models::{
    ConstraintInfo, DataPage, DataPreviewRequest, DatabaseEngine, DatabaseItem, DriverCapabilities,
    ExportScope, ForeignKeyRelation, IndexInfo, QueryOptions, ResolvedConnectionConfig,
    SchemaExportOptions, SchemaItem, SchemaObjects, ServerInfo, StatementResult, TableRef,
    TableStructure,
};

/// Contract implemented by every database engine adapter (Section 3 of Spec).
#[async_trait]
pub trait DatabaseDriver: Send + Sync {
    fn capabilities(&self) -> DriverCapabilities;
    async fn test_connection(&self, config: &ResolvedConnectionConfig) -> AppResult<ServerInfo>;
    async fn connect(
        &self,
        config: &ResolvedConnectionConfig,
    ) -> AppResult<Box<dyn DriverSession>>;
}

/// Live session bound to a connected database pool + optional pinned transaction connection.
#[async_trait]
pub trait DriverSession: Send + Sync {
    fn capabilities(&self) -> DriverCapabilities;
    async fn get_server_info(&self) -> AppResult<ServerInfo>;
    async fn list_databases(&self) -> AppResult<Vec<DatabaseItem>>;
    async fn list_schemas(&self, database: Option<&str>) -> AppResult<Vec<SchemaItem>>;
    async fn list_objects(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
    ) -> AppResult<SchemaObjects>;
    async fn get_table_structure(&self, table: &TableRef) -> AppResult<TableStructure>;
    async fn get_table_indexes(&self, table: &TableRef) -> AppResult<Vec<IndexInfo>>;
    async fn get_table_constraints(&self, table: &TableRef) -> AppResult<Vec<ConstraintInfo>>;
    async fn get_table_relations(&self, table: &TableRef) -> AppResult<Vec<ForeignKeyRelation>>;
    async fn preview_table_data(&self, req: &DataPreviewRequest) -> AppResult<DataPage>;
    async fn execute_query(
        &self,
        sql: &str,
        opts: &QueryOptions,
        cancel: CancellationToken,
    ) -> AppResult<Vec<StatementResult>>;
    async fn execute_raw_batch(
        &self,
        statements: &[String],
        opts: &QueryOptions,
        cancel: CancellationToken,
    ) -> AppResult<()> {
        if statements.is_empty() {
            return Ok(());
        }
        let joined = statements.join("\n");
        self.execute_query(&joined, opts, cancel).await?;
        Ok(())
    }
    async fn cancel_running_query(&self) -> AppResult<()>;
    async fn begin_transaction(&self) -> AppResult<()>;
    async fn commit_transaction(&self) -> AppResult<()>;
    async fn rollback_transaction(&self) -> AppResult<()>;
    async fn in_transaction(&self) -> bool;
    async fn export_schema(
        &self,
        scope: &ExportScope,
        opts: &SchemaExportOptions,
    ) -> AppResult<String>;
    async fn disconnect(&self) -> AppResult<()>;
}

pub fn get_driver(engine: DatabaseEngine) -> Box<dyn DatabaseDriver> {
    match engine {
        DatabaseEngine::Mysql => Box::new(mysql::MysqlDriver::new(false)),
        DatabaseEngine::Mariadb => Box::new(mysql::MysqlDriver::new(true)),
        DatabaseEngine::Postgres => Box::new(postgres::PostgresDriver::new(false)),
        DatabaseEngine::Cockroachdb => Box::new(postgres::PostgresDriver::new(true)),
        DatabaseEngine::Sqlite => Box::new(sqlite::SqliteDriver),
        DatabaseEngine::Mssql => Box::new(mssql::MssqlDriver),
    }
}

pub fn format_hex_preview(bytes: &[u8]) -> String {
    const MAX_PREVIEW: usize = 64;
    let slice = &bytes[..bytes.len().min(MAX_PREVIEW)];
    let mut out = String::with_capacity(2 + slice.len() * 2 + 8);
    out.push_str("0x");
    for b in slice {
        out.push_str(&format!("{:02x}", b));
    }
    if bytes.len() > MAX_PREVIEW {
        out.push_str(&format!("… ({} bytes)", bytes.len()));
    }
    out
}
