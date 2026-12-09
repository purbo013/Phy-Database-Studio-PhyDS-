import { invoke } from '@tauri-apps/api/core';
import { getActivePinia } from 'pinia';
import { isTauriRuntime } from '@/services/platform';
import { useActivityStore } from '@/stores/activityStore';
import { useLogStore } from '@/stores/logStore';
import type {
  ActiveSessionInfo,
  AlterTableSpec,
  AppSettings,
  BackupRequest,
  BackupResult,
  ColumnMeta,
  CompareProfile,
  ConnectionGroup,
  ConnectionInput,
  ConnectionProfile,
  ConstraintInfo,
  CreateTableSpec,
  CrudBatchRequest,
  DataCompareRequest,
  DataCompareResult,
  DataPage,
  DataPreviewRequest,
  DataTransferRequest,
  DataTransferResult,
  DatabaseItem,
  DbUserInfo,
  ErdDiagramData,
  ExportScope,
  FilterGroup,
  ForeignKeyRelation,
  GeneratedHttpTunnelScript,
  ImportColumnMapping,
  ImportExecuteRequest,
  ImportExecutionReport,
  ImportMappingTemplate,
  ImportPreviewRequest,
  ImportPreviewResponse,
  ImportProgressSnapshot,
  IndexInfo,
  LogEntry,
  NativeToolStatus,
  PrivilegeChangeSpec,
  QueryExecutionResponse,
  QueryHistoryEntry,
  QueryOptions,
  RestoreRequest,
  RestoreResult,
  RichExportRequest,
  RichExportResult,
  RiskAnalysis,
  SavedQuery,
  SchemaCompareRequest,
  SchemaCompareResult,
  SchemaExportOptions,
  SchemaItem,
  SchemaObjects,
  ServerInfo,
  ServerMonitorSnapshot,
  SqlSnippet,
  SshTestResult,
  StructuredAppError,
  VpnTestResult,
  VpnToolsDetection,
  SyncExecutionRequest,
  SyncExecutionResult,
  TableRef,
  TableStructure,
  TransferPreviewRequest,
  TransferPreviewResult,
  TransferProgressSnapshot,
  UserAccountSpec,
  WorkspaceSession,
} from '@/types/database';

export function normalizeAppError(err: unknown): StructuredAppError {
  if (err && typeof err === 'object') {
    const obj = err as Record<string, unknown>;
    if (typeof obj.message === 'string') {
      return {
        category: typeof obj.category === 'string' ? obj.category : 'internal_error',
        message: obj.message,
        detail: typeof obj.detail === 'string' ? obj.detail : null,
        engine: typeof obj.engine === 'string' ? obj.engine : null,
        suggestion: typeof obj.suggestion === 'string' ? obj.suggestion : null,
      };
    }
  }
  if (typeof err === 'string') {
    try {
      const parsed = JSON.parse(err);
      if (parsed && typeof parsed.message === 'string') {
        return parsed as StructuredAppError;
      }
    } catch {
      // plain string error
    }
    return {
      category: 'internal_error',
      message: err,
      detail: null,
      engine: null,
      suggestion: null,
    };
  }
  return {
    category: 'internal_error',
    message: 'An unexpected error occurred.',
    detail: String(err),
    engine: null,
    suggestion: null,
  };
}

const CMD_LABELS: Record<string, string> = {
  list_connection_profiles: 'Loading saved connections…',
  save_connection_profile: 'Saving connection profile…',
  export_connections_encrypted: 'Encrypting connection backup…',
  import_connections_encrypted: 'Decrypting & importing connections…',
  generate_http_tunnel_script: 'Generating hardened HTTP tunnel script…',
  duplicate_connection_profile: 'Duplicating connection profile…',
  delete_connection_profile: 'Deleting connection profile…',
  test_ssh_config: 'Testing SSH tunnel…',
  test_connection_config: 'Testing database connection…',
  connect_profile: 'Opening database connection…',
  disconnect_session: 'Closing database session…',
  list_databases: 'Loading databases…',
  list_schemas: 'Loading schemas…',
  list_schema_objects: 'Loading tables & database objects…',
  get_table_structure: 'Inspecting table structure…',
  get_table_indexes: 'Loading table indexes…',
  get_table_constraints: 'Loading table constraints…',
  get_table_relations: 'Loading foreign keys…',
  execute_sql: 'Executing SQL query…',
  begin_transaction: 'Starting transaction…',
  commit_transaction: 'Committing transaction…',
  rollback_transaction: 'Rolling back transaction…',
  preview_table_data: 'Fetching table rows…',
  generate_table_crud_sql: 'Generating SQL preview…',
  apply_table_crud: 'Applying row changes…',
  export_schema_sql: 'Generating SQL schema dump…',
  export_rows_to_file: 'Exporting data to file…',
  list_query_history: 'Loading query history…',
  generate_create_table_ddl: 'Generating CREATE TABLE SQL…',
  generate_alter_table_ddl: 'Generating ALTER TABLE SQL…',
  create_database: 'Creating database…',
  drop_database_object: 'Dropping database object…',
  inspect_object_ddl: 'Loading object SQL definition…',
  get_erd_diagram: 'Building Entity-Relationship Diagram…',
  get_server_monitor: 'Collecting server process & size metrics…',
  kill_server_process: 'Sending cancel/kill signal to process…',
  list_db_users: 'Loading database users & roles…',
  get_user_grants: 'Inspecting user privileges…',
  preview_data_import: 'Parsing & previewing import source…',
  execute_data_import: 'Importing dataset into database…',
  execute_rich_export: 'Building export archive…',
  detect_native_backup_tools: 'Checking installed CLI backup utilities…',
  run_database_backup: 'Running database backup…',
  run_database_restore: 'Restoring database from backup…',
  run_schema_compare: 'Comparing database schemas & DDL…',
  run_data_compare: 'Comparing table rows & computing SHA-256 checksums…',
  execute_sync_sql: 'Executing approved synchronization script…',
  preview_data_transfer: 'Analysing tables & mapping column types…',
  execute_data_transfer: 'Transferring data between databases…',
  list_workspace_sessions: 'Loading saved workspaces…',
  save_workspace_session: 'Saving workspace…',
  delete_workspace_session: 'Deleting workspace…',
};

/**
 * Calls the Rust backend via native Tauri IPC when inside the desktop WebView2 shell,
 * or transparently via the local loopback RPC bridge (`/__phyds_rpc` -> `127.0.0.1:14215`)
 * when opened inside Vite browser preview (`http://localhost:1420`).
 */
const SILENT_LOG_CMDS = new Set([
  'list_app_logs',
  'clear_app_logs',
  'append_app_log',
  'get_import_progress',
  'get_transfer_progress',
]);

function moduleForCmd(cmd: string): string {
  if (cmd.includes('import')) return 'import';
  if (cmd.includes('export')) return 'export';
  if (cmd.includes('backup') || cmd.includes('restore')) return 'backup';
  if (cmd.includes('compare') || cmd.includes('sync')) return 'compare';
  if (cmd.includes('transfer')) return 'transfer';
  if (cmd.includes('sql') || cmd.includes('query') || cmd.includes('transaction')) return 'query';
  if (cmd.includes('connection') || cmd.includes('profile') || cmd.includes('ssh') || cmd.includes('vpn') || cmd.includes('session')) return 'connection';
  if (cmd.includes('database') || cmd.includes('schema') || cmd.includes('table') || cmd.includes('erd') || cmd.includes('ddl') || cmd.includes('crud')) return 'schema';
  if (cmd.includes('user') || cmd.includes('grant') || cmd.includes('privilege')) return 'users';
  if (cmd.includes('monitor') || cmd.includes('process')) return 'monitor';
  if (cmd.includes('workspace') || cmd.includes('settings')) return 'workspace';
  return 'app';
}

async function callBackend<T>(
  cmd: string,
  args: Record<string, unknown> = {},
): Promise<T> {
  const label = CMD_LABELS[cmd];
  const pinia = getActivePinia();
  const activity = pinia && label ? useActivityStore() : null;
  const logStore = pinia && !SILENT_LOG_CMDS.has(cmd) ? useLogStore() : null;
  const taskId = activity && label ? activity.startTask(label) : null;
  const startedAt = performance.now();
  const mod = moduleForCmd(cmd);
  const actionTitle = label ? label.replace(/…$/, '') : cmd;

  if (logStore && label) {
    logStore.record('INFO', mod, `${actionTitle} (${cmd})…`);
  }

  try {
    let result: T;
    if (isTauriRuntime()) {
      result = await invoke<T>(cmd, args);
    } else {
      let res: Response;
      try {
        res = await fetch('/__phyds_rpc', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ cmd, args }),
        });
      } catch (netErr) {
        throw {
          category: 'connection_failed',
          message: 'PhyDS Rust desktop backend is not reachable.',
          detail: String(netErr),
          suggestion: 'Ensure `npm run tauri dev` is running so the Rust backend engine is active.',
        } satisfies StructuredAppError;
      }

      const payload = await res.json().catch(() => null);
      if (!res.ok) {
        throw (
          payload ?? {
            category: 'internal_error',
            message: `Backend RPC failed with HTTP ${res.status}`,
          }
        );
      }
      result = payload as T;
    }

    if (logStore) {
      const elapsed = Math.round(performance.now() - startedAt);
      if (label || elapsed >= 250) {
        logStore.record('INFO', mod, `${actionTitle} — OK (${elapsed} ms)`);
      }
    }
    return result;
  } catch (err) {
    if (logStore) {
      const elapsed = Math.round(performance.now() - startedAt);
      const norm = normalizeAppError(err);
      const detailSuffix = norm.detail ? ` | ${norm.detail}` : '';
      logStore.record('ERROR', mod, `${actionTitle} (${cmd}) FAILED (${elapsed} ms): ${norm.message}${detailSuffix}`);
    }
    throw err;
  } finally {
    if (activity && taskId) {
      activity.endTask(taskId);
    }
  }
}

export const backendApi = {
  listConnectionGroups: () => callBackend<ConnectionGroup[]>('list_connection_groups'),
  saveConnectionGroup: (name: string, color?: string | null, id?: string | null) =>
    callBackend<ConnectionGroup>('save_connection_group', {
      id: id ?? null,
      name,
      color: color ?? null,
    }),
  deleteConnectionGroup: (groupId: string) =>
    callBackend<void>('delete_connection_group', { groupId }),

  listConnectionProfiles: () => callBackend<ConnectionProfile[]>('list_connection_profiles'),
  saveConnectionProfile: (input: ConnectionInput) =>
    callBackend<ConnectionProfile>('save_connection_profile', { input }),
  exportConnectionsEncrypted: (masterPassword: string) =>
    callBackend<string>('export_connections_encrypted', { masterPassword }),
  importConnectionsEncrypted: (payloadJson: string, masterPassword: string) =>
    callBackend<{ imported: number; skipped: number }>('import_connections_encrypted', {
      payloadJson,
      masterPassword,
    }),
  generateHttpTunnelScript: (existingSecretHex?: string | null) =>
    callBackend<GeneratedHttpTunnelScript>('generate_http_tunnel_script', {
      existingSecretHex: existingSecretHex ?? null,
    }),
  duplicateConnectionProfile: (profileId: string) =>
    callBackend<ConnectionProfile>('duplicate_connection_profile', { profileId }),
  deleteConnectionProfile: (profileId: string, deleteCredentials: boolean) =>
    callBackend<void>('delete_connection_profile', { profileId, deleteCredentials }),

  testSshConfig: (input: ConnectionInput) =>
    callBackend<SshTestResult>('test_ssh_config', { input }),
  detectVpnTools: () => callBackend<VpnToolsDetection>('detect_vpn_tools'),
  testVpnConfig: (input: ConnectionInput) =>
    callBackend<VpnTestResult>('test_vpn_config', { input }),
  testConnectionConfig: (input: ConnectionInput) =>
    callBackend<ServerInfo>('test_connection_config', { input }),
  connectProfile: (profileId: string) =>
    callBackend<ActiveSessionInfo>('connect_profile', { profileId }),
  disconnectSession: (sessionId: string) =>
    callBackend<void>('disconnect_session', { sessionId }),
  listActiveSessions: () => callBackend<ActiveSessionInfo[]>('list_active_sessions'),

  listDatabases: (sessionId: string) =>
    callBackend<DatabaseItem[]>('list_databases', { sessionId }),
  listSchemas: (sessionId: string, database?: string | null) =>
    callBackend<SchemaItem[]>('list_schemas', { sessionId, database: database ?? null }),
  listSchemaObjects: (sessionId: string, database?: string | null, schema?: string | null) =>
    callBackend<SchemaObjects>('list_schema_objects', {
      sessionId,
      database: database ?? null,
      schema: schema ?? null,
    }),

  getTableStructure: (sessionId: string, table: TableRef) =>
    callBackend<TableStructure>('get_table_structure', { sessionId, table }),
  getTableIndexes: (sessionId: string, table: TableRef) =>
    callBackend<IndexInfo[]>('get_table_indexes', { sessionId, table }),
  getTableConstraints: (sessionId: string, table: TableRef) =>
    callBackend<ConstraintInfo[]>('get_table_constraints', { sessionId, table }),
  getTableRelations: (sessionId: string, table: TableRef) =>
    callBackend<ForeignKeyRelation[]>('get_table_relations', { sessionId, table }),

  checkSqlRisk: (sessionId: string, sql: string) =>
    callBackend<RiskAnalysis>('check_sql_risk', { sessionId, sql }),
  extractStatementAtCursor: (sql: string, cursorOffset: number) =>
    callBackend<string | null>('extract_statement_at_cursor', { sql, cursorOffset }),
  executeSql: (
    sessionId: string,
    sql: string,
    options: QueryOptions,
    queryId?: string | null,
  ) =>
    callBackend<QueryExecutionResponse>('execute_sql', {
      sessionId,
      queryId: queryId ?? null,
      sql,
      options,
    }),
  cancelRunningQuery: (queryId: string) =>
    callBackend<boolean>('cancel_running_query', { queryId }),

  beginTransaction: (sessionId: string) =>
    callBackend<void>('begin_transaction', { sessionId }),
  commitTransaction: (sessionId: string) =>
    callBackend<void>('commit_transaction', { sessionId }),
  rollbackTransaction: (sessionId: string) =>
    callBackend<void>('rollback_transaction', { sessionId }),

  previewTableData: (sessionId: string, request: DataPreviewRequest) =>
    callBackend<DataPage>('preview_table_data', { sessionId, request }),
  previewFilterSql: (sessionId: string, filter: FilterGroup) =>
    callBackend<string>('preview_filter_sql', { sessionId, filter }),
  generateTableCrudSql: (sessionId: string, request: CrudBatchRequest) =>
    callBackend<string[]>('generate_table_crud_sql', { sessionId, request }),
  applyTableCrud: (sessionId: string, request: CrudBatchRequest) =>
    callBackend<QueryExecutionResponse>('apply_table_crud', { sessionId, request }),

  exportSchemaSql: (sessionId: string, scope: ExportScope, options: SchemaExportOptions) =>
    callBackend<String>('export_schema_sql', { sessionId, scope, options }) as Promise<string>,
  exportRowsToFile: (payload: {
    sessionId?: string | null;
    filePath: string;
    format: 'csv' | 'tsv' | 'json' | 'sql';
    tableName?: string | null;
    columns: ColumnMeta[];
    rows: unknown[][];
  }) => callBackend<number>('export_rows_to_file', payload),

  listQueryHistory: (params?: {
    search?: string | null;
    profileId?: string | null;
    favoritesOnly?: boolean;
    limit?: number;
  }) =>
    callBackend<QueryHistoryEntry[]>('list_query_history', {
      search: params?.search ?? null,
      profileId: params?.profileId ?? null,
      favoritesOnly: params?.favoritesOnly ?? false,
      limit: params?.limit ?? 200,
    }),
  toggleHistoryFavorite: (id: string, isFavorite: boolean) =>
    callBackend<void>('toggle_history_favorite', { id, isFavorite }),
  clearQueryHistory: (keepFavorites: boolean) =>
    callBackend<void>('clear_query_history', { keepFavorites }),

  listSqlSnippets: () => callBackend<SqlSnippet[]>('list_sql_snippets'),
  saveSqlSnippet: (snippet: SqlSnippet) =>
    callBackend<SqlSnippet>('save_sql_snippet', { snippet }),
  deleteSqlSnippet: (id: string) => callBackend<void>('delete_sql_snippet', { id }),

  listSavedQueries: () => callBackend<SavedQuery[]>('list_saved_queries'),
  saveNamedQuery: (query: SavedQuery) =>
    callBackend<SavedQuery>('save_named_query', { query }),

  getAppSettings: () => callBackend<AppSettings>('get_app_settings'),
  saveAppSettings: (settings: AppSettings) =>
    callBackend<AppSettings>('save_app_settings', { settings }),

  listAppLogs: () => callBackend<LogEntry[]>('list_app_logs'),
  clearAppLogs: () => callBackend<void>('clear_app_logs'),

  // Phase 3: Structure Designer, ERD, Monitoring & User Management
  generateCreateTableDdl: (sessionId: string, spec: CreateTableSpec) =>
    callBackend<string[]>('generate_create_table_ddl', { sessionId, spec }),
  generateAlterTableDdl: (sessionId: string, spec: AlterTableSpec) =>
    callBackend<string[]>('generate_alter_table_ddl', { sessionId, spec }),
  createDatabase: (sessionId: string, name: string, charset?: string | null) =>
    callBackend<void>('create_database', { sessionId, name, charset: charset ?? null }),
  dropDatabaseObject: (
    sessionId: string,
    kind: string,
    name: string,
    database?: string | null,
    schema?: string | null,
  ) =>
    callBackend<void>('drop_database_object', {
      sessionId,
      kind,
      name,
      database: database ?? null,
      schema: schema ?? null,
    }),
  inspectObjectDdl: (
    sessionId: string,
    kind: string,
    name: string,
    database?: string | null,
    schema?: string | null,
  ) =>
    callBackend<string>('inspect_object_ddl', {
      sessionId,
      kind,
      name,
      database: database ?? null,
      schema: schema ?? null,
    }),
  getErdDiagram: (sessionId: string, database?: string | null, schema?: string | null) =>
    callBackend<ErdDiagramData>('get_erd_diagram', {
      sessionId,
      database: database ?? null,
      schema: schema ?? null,
    }),
  getServerMonitor: (sessionId: string, database?: string | null) =>
    callBackend<ServerMonitorSnapshot>('get_server_monitor', {
      sessionId,
      database: database ?? null,
    }),
  killServerProcess: (sessionId: string, pid: number, queryOnly: boolean) =>
    callBackend<void>('kill_server_process', { sessionId, pid, queryOnly }),
  listDbUsers: (sessionId: string) => callBackend<DbUserInfo[]>('list_db_users', { sessionId }),
  getUserGrants: (sessionId: string, username: string, host?: string | null) =>
    callBackend<string[]>('get_user_grants', { sessionId, username, host: host ?? null }),
  generateCreateUserSql: (sessionId: string, spec: UserAccountSpec) =>
    callBackend<string>('generate_create_user_sql', { sessionId, spec }),
  generateDropUserSql: (sessionId: string, username: string, host?: string | null) =>
    callBackend<string>('generate_drop_user_sql', { sessionId, username, host: host ?? null }),
  generatePrivilegeSql: (sessionId: string, spec: PrivilegeChangeSpec) =>
    callBackend<string>('generate_privilege_sql', { sessionId, spec }),

  // Phase 4: Import, Export, Backup & Restore
  previewDataImport: (source: ImportPreviewRequest) =>
    callBackend<ImportPreviewResponse>('preview_data_import', { source }),
  executeDataImport: (sessionId: string, request: ImportExecuteRequest) =>
    callBackend<ImportExecutionReport>('execute_data_import', { sessionId, request }),
  cancelDataImport: (jobId: string) =>
    callBackend<boolean>('cancel_data_import', { jobId }),
  getImportProgress: (jobId: string) =>
    callBackend<ImportProgressSnapshot | null>('get_import_progress', { jobId }),
  listImportTemplates: () =>
    callBackend<ImportMappingTemplate[]>('list_import_templates'),
  saveImportTemplate: (name: string, mappings: ImportColumnMapping[]) =>
    callBackend<ImportMappingTemplate>('save_import_template', { name, mappings }),
  deleteImportTemplate: (id: string) =>
    callBackend<void>('delete_import_template', { id }),
  executeRichExport: (sessionId: string, request: RichExportRequest) =>
    callBackend<RichExportResult>('execute_rich_export', { sessionId, request }),
  detectNativeBackupTools: () =>
    callBackend<NativeToolStatus[]>('detect_native_backup_tools'),
  runDatabaseBackup: (sessionId: string, request: BackupRequest) =>
    callBackend<BackupResult>('run_database_backup', { sessionId, request }),
  runDatabaseRestore: (sessionId: string, request: RestoreRequest) =>
    callBackend<RestoreResult>('run_database_restore', { sessionId, request }),

  // Phase 5: Schema Compare, Data Compare & Synchronization
  runSchemaCompare: (request: SchemaCompareRequest) =>
    callBackend<SchemaCompareResult>('run_schema_compare', { request }),
  runDataCompare: (request: DataCompareRequest) =>
    callBackend<DataCompareResult>('run_data_compare', { request }),
  executeSyncSql: (request: SyncExecutionRequest) =>
    callBackend<SyncExecutionResult>('execute_sync_sql', { request }),
  listCompareProfiles: () =>
    callBackend<CompareProfile[]>('list_compare_profiles'),
  saveCompareProfile: (name: string, configJson: string) =>
    callBackend<CompareProfile>('save_compare_profile', { name, configJson }),
  deleteCompareProfile: (id: string) =>
    callBackend<void>('delete_compare_profile', { id }),

  // Phase 6: Cross-engine Data Transfer & Workspaces
  previewDataTransfer: (request: TransferPreviewRequest) =>
    callBackend<TransferPreviewResult>('preview_data_transfer', { request }),
  executeDataTransfer: (request: DataTransferRequest) =>
    callBackend<DataTransferResult>('execute_data_transfer', { request }),
  cancelDataTransfer: (jobId: string) =>
    callBackend<boolean>('cancel_data_transfer', { jobId }),
  getTransferProgress: (jobId: string) =>
    callBackend<TransferProgressSnapshot | null>('get_transfer_progress', { jobId }),
  listWorkspaceSessions: () =>
    callBackend<WorkspaceSession[]>('list_workspace_sessions'),
  saveWorkspaceSession: (name: string, stateJson: string) =>
    callBackend<WorkspaceSession>('save_workspace_session', { name, stateJson }),
  deleteWorkspaceSession: (id: string) =>
    callBackend<void>('delete_workspace_session', { id }),
};
