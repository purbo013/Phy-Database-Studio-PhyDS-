export type DatabaseEngine =
  | 'mysql'
  | 'mariadb'
  | 'postgres'
  | 'sqlite'
  | 'mssql'
  | 'cockroachdb';

export type SslMode = 'disable' | 'prefer' | 'require' | 'verify_ca';

export type SshAuthMethod = 'password' | 'private_key';

export interface SshConfig {
  enabled: boolean;
  host: string;
  port: number;
  username: string;
  authMethod: SshAuthMethod;
  privateKeyPath?: string | null;
  strictHostKeyChecking: boolean;
  jumpHost?: string | null;
  jumpPort?: number | null;
  jumpUsername?: string | null;
  jumpAuthMethod?: SshAuthMethod | null;
  jumpPrivateKeyPath?: string | null;
  keepaliveSecs?: number | null;
}

export interface HttpTunnelConfig {
  enabled: boolean;
  url: string;
  timeoutSecs: number;
  useSocket: boolean;
  socketPath?: string | null;
  allowInsecureHttp: boolean;
  verifyTls: boolean;
}

export interface GeneratedHttpTunnelScript {
  secretHex: string;
  suggestedFilename: string;
  phpScript: string;
}

export type VpnProvider =
  | 'none'
  | 'wireguard'
  | 'openvpn'
  | 'tailscale'
  | 'socks5'
  | 'http_proxy';

export interface VpnConfig {
  enabled: boolean;
  provider: VpnProvider;
  configFilePath?: string | null;
  proxyHost: string;
  proxyPort: number;
  username?: string | null;
  controlUrl?: string | null;
  binaryPath?: string | null;
  openvpnMode?: 'docker' | 'socks_bridge' | 'binary' | string | null;
  timeoutSecs: number;
}

export interface VpnTestResult {
  connected: boolean;
  provider: VpnProvider;
  endpoint: string;
  localPort?: number | null;
  latencyMs: number;
  summary: string;
  warnings: string[];
}

export interface VpnToolStatus {
  name: string;
  available: boolean;
  path?: string | null;
  hint: string;
}

export interface VpnToolsDetection {
  wireproxy: VpnToolStatus;
  tailscaled: VpnToolStatus;
  tailscale: VpnToolStatus;
  openvpn: VpnToolStatus;
  docker: VpnToolStatus;
}

export interface ConnectionGroup {
  id: string;
  name: string;
  color?: string | null;
  sortOrder: number;
}

export interface ConnectionProfile {
  id: string;
  name: string;
  groupId?: string | null;
  color: string;
  isFavorite: boolean;
  engine: DatabaseEngine;
  host: string;
  port: number;
  username: string;
  defaultDatabase?: string | null;
  filePath?: string | null;
  createIfMissing: boolean;
  sslMode: SslMode;
  sslCaCertPath?: string | null;
  charset?: string | null;
  connectTimeoutSecs: number;
  queryTimeoutSecs: number;
  readOnly: boolean;
  confirmDestructive: boolean;
  requiresVpn: boolean;
  notes?: string | null;
  ssh: SshConfig;
  httpTunnel?: HttpTunnelConfig;
  vpn?: VpnConfig;
  options: Record<string, string>;
  hasDbPassword: boolean;
  hasSshPassword: boolean;
  hasSshPassphrase: boolean;
  hasJumpSecret: boolean;
  hasHttpTunnelSecret?: boolean;
  hasVpnSecret?: boolean;
  hasVpnConfigText?: boolean;
  lastConnectedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface ConnectionInput {
  id?: string | null;
  name: string;
  groupId?: string | null;
  color: string;
  isFavorite: boolean;
  engine: DatabaseEngine;
  host: string;
  port: number;
  username: string;
  dbPassword?: string | null;
  clearDbPassword?: boolean | null;
  defaultDatabase?: string | null;
  filePath?: string | null;
  createIfMissing?: boolean | null;
  sslMode: SslMode;
  sslCaCertPath?: string | null;
  charset?: string | null;
  connectTimeoutSecs?: number | null;
  queryTimeoutSecs?: number | null;
  readOnly: boolean;
  confirmDestructive: boolean;
  requiresVpn?: boolean | null;
  notes?: string | null;
  ssh: SshConfig;
  sshPassword?: string | null;
  sshPassphrase?: string | null;
  jumpSecret?: string | null;
  httpTunnel?: HttpTunnelConfig | null;
  httpTunnelSecret?: string | null;
  vpn?: VpnConfig | null;
  vpnSecret?: string | null;
  vpnConfigText?: string | null;
  options?: Record<string, string> | null;
}

export interface DriverCapabilities {
  engine: DatabaseEngine;
  supportsDatabases: boolean;
  supportsSchemas: boolean;
  supportsViews: boolean;
  supportsMaterializedViews: boolean;
  supportsRoutines: boolean;
  supportsTriggers: boolean;
  supportsSequences: boolean;
  supportsTransactions: boolean;
  supportsExplain: boolean;
  supportsExplainAnalyze: boolean;
  supportsSshTunnel: boolean;
  supportsSsl: boolean;
  supportsUsersRoles: boolean;
  identifierQuote: string;
}

export interface ServerInfo {
  engine: DatabaseEngine;
  version: string;
  currentUser?: string | null;
  activeDatabase?: string | null;
  hostSummary: string;
  viaSshTunnel: boolean;
  latencyMs: number;
  readOnly: boolean;
}

export interface ActiveSessionInfo {
  sessionId: string;
  profileId: string;
  profileName: string;
  color: string;
  server: ServerInfo;
  capabilities: DriverCapabilities;
  inTransaction: boolean;
  sshLocalPort?: number | null;
  vpnLocalPort?: number | null;
  vpnProvider?: VpnProvider | null;
}

export interface SshTestResult {
  connected: boolean;
  endpoint: string;
  viaJumpHost: boolean;
  fingerprint: string;
  latencyMs: number;
}

export interface DatabaseItem {
  name: string;
  sizeBytes?: number | null;
  charset?: string | null;
}

export interface SchemaItem {
  name: string;
  database?: string | null;
}

export interface ObjectItem {
  name: string;
  kind: string;
  schema?: string | null;
  database?: string | null;
  rowEstimate?: number | null;
  sizeBytes?: number | null;
  comment?: string | null;
}

export interface SchemaObjects {
  tables: ObjectItem[];
  views: ObjectItem[];
  functions: ObjectItem[];
  procedures: ObjectItem[];
  triggers: ObjectItem[];
  sequences: ObjectItem[];
}

export interface TableRef {
  database?: string | null;
  schema?: string | null;
  table: string;
}

export interface ColumnInfo {
  name: string;
  dataType: string;
  columnType: string;
  ordinalPosition: number;
  isNullable: boolean;
  defaultValue?: string | null;
  isPrimaryKey: boolean;
  isAutoIncrement: boolean;
  isGenerated: boolean;
  characterMaxLength?: number | null;
  numericPrecision?: number | null;
  numericScale?: number | null;
  collation?: string | null;
  comment?: string | null;
}

export interface TableStructure {
  table: TableRef;
  columns: ColumnInfo[];
  primaryKeyColumns: string[];
  hasUniqueIdentifier: boolean;
  comment?: string | null;
}

export interface IndexInfo {
  name: string;
  columns: string[];
  isUnique: boolean;
  isPrimary: boolean;
  indexType?: string | null;
}

export interface ConstraintInfo {
  name: string;
  constraintType: string;
  columns: string[];
  definition?: string | null;
}

export interface ForeignKeyRelation {
  constraintName: string;
  sourceSchema?: string | null;
  sourceTable: string;
  sourceColumns: string[];
  targetSchema?: string | null;
  targetTable: string;
  targetColumns: string[];
  onUpdate?: string | null;
  onDelete?: string | null;
}

export interface FilterRule {
  id: string;
  enabled: boolean;
  column: string;
  operator: string;
  value?: string | null;
  secondValue?: string | null;
}

export interface FilterGroup {
  logic: 'AND' | 'OR';
  rules: FilterRule[];
}

export interface SortSpec {
  column: string;
  direction: 'ASC' | 'DESC';
}

export interface DataPreviewRequest {
  table: TableRef;
  page: number;
  pageSize: number;
  sort?: SortSpec | null;
  filter?: FilterGroup | null;
  quickSearch?: string | null;
}

export interface ColumnMeta {
  name: string;
  dataType: string;
}

export interface DataPage {
  columns: ColumnMeta[];
  rows: unknown[][];
  totalRows?: number | null;
  page: number;
  pageSize: number;
  primaryKeys: string[];
  hasUniqueKey: boolean;
  executedSql: string;
  durationMs: number;
}

export type RowMutation =
  | { kind: 'insert'; values: Record<string, unknown> }
  | { kind: 'update'; keys: Record<string, unknown>; changes: Record<string, unknown> }
  | { kind: 'delete'; keys: Record<string, unknown> };

export interface CrudBatchRequest {
  table: TableRef;
  mutations: RowMutation[];
  allowUnsafeWithoutPk: boolean;
  cascadeDelete?: boolean;
}

export interface QueryOptions {
  database?: string | null;
  limit?: number | null;
  timeoutSecs?: number | null;
  confirmedDestructive: boolean;
  explain: boolean;
  explainAnalyze: boolean;
}

export interface StatementResult {
  statementIndex: number;
  sql: string;
  columns: ColumnMeta[];
  rows: unknown[][];
  affectedRows?: number | null;
  durationMs: number;
  message: string;
  isQuery: boolean;
}

export interface QueryExecutionResponse {
  queryId: string;
  results: StatementResult[];
  totalDurationMs: number;
  inTransaction: boolean;
}

export type RiskLevel = 'safe' | 'warning' | 'high' | 'blocked_read_only';

export interface RiskAnalysis {
  level: RiskLevel;
  reasons: string[];
  statementsCount: number;
  requiresConfirmation: boolean;
}

export interface ExportScope {
  database?: string | null;
  schema?: string | null;
  tables: string[];
}

export interface SchemaExportOptions {
  includeStructure: boolean;
  includeData: boolean;
  includeDropTable: boolean;
  maxRowsPerTable?: number | null;
}

export interface QueryHistoryEntry {
  id: string;
  profileId?: string | null;
  profileName?: string | null;
  engine: string;
  databaseName?: string | null;
  sqlText: string;
  durationMs: number;
  rowCount?: number | null;
  status: string;
  errorMessage?: string | null;
  isFavorite: boolean;
  executedAt: string;
}

export interface SqlSnippet {
  id: string;
  title: string;
  category: string;
  dialect: string;
  sqlTemplate: string;
  description?: string | null;
  isBuiltin: boolean;
}

export interface SavedQuery {
  id: string;
  name: string;
  profileId?: string | null;
  databaseName?: string | null;
  sqlText: string;
  updatedAt: string;
}

export interface AppSettings {
  theme: 'dark' | 'light' | 'system';
  editorFontFamily: string;
  editorFontSize: number;
  editorTabSize: number;
  editorWordWrap: boolean;
  defaultRowLimit: number;
  defaultQueryTimeoutSecs: number;
  defaultAutoCommit: boolean;
  confirmRiskyQueries: boolean;
  historyRetentionDays: number;
  excludeSensitiveHistory: boolean;
}

export interface LogEntry {
  id: string;
  timestamp: string;
  level: string;
  module: string;
  connectionName?: string | null;
  message: string;
}

export interface StructuredAppError {
  category: string;
  message: string;
  detail?: string | null;
  engine?: string | null;
  suggestion?: string | null;
}

export type WorkspaceTabKind =
  | 'sql'
  | 'table-data'
  | 'table-structure'
  | 'table-designer'
  | 'erd'
  | 'monitoring'
  | 'users'
  | 'import'
  | 'export'
  | 'backup'
  | 'compare'
  | 'transfer';

export interface ColumnDraft {
  name: string;
  dataType: string;
  length?: string | null;
  nullable: boolean;
  defaultValue?: string | null;
  primaryKey: boolean;
  autoIncrement: boolean;
  unique: boolean;
  comment?: string | null;
}

export interface IndexDraft {
  name: string;
  columns: string[];
  unique: boolean;
  indexType?: string | null;
}

export interface ForeignKeyDraft {
  name: string;
  columns: string[];
  targetTable: string;
  targetColumns: string[];
  onDelete?: string | null;
  onUpdate?: string | null;
}

export interface CreateTableSpec {
  database?: string | null;
  schema?: string | null;
  tableName: string;
  columns: ColumnDraft[];
  indexes: IndexDraft[];
  foreignKeys: ForeignKeyDraft[];
  comment?: string | null;
}

export type AlterTableAction =
  | { kind: 'addColumn'; column: ColumnDraft }
  | { kind: 'modifyColumn'; originalName: string; column: ColumnDraft }
  | { kind: 'dropColumn'; name: string }
  | { kind: 'addIndex'; index: IndexDraft }
  | { kind: 'dropIndex'; name: string }
  | { kind: 'addForeignKey'; fk: ForeignKeyDraft }
  | { kind: 'dropConstraint'; name: string; constraintType: string }
  | { kind: 'renameTable'; newName: string };

export interface AlterTableSpec {
  table: TableRef;
  actions: AlterTableAction[];
}

export interface ErdTableNode {
  table: TableRef;
  columns: ColumnInfo[];
  primaryKeys: string[];
}

export interface ErdDiagramData {
  database?: string | null;
  schema?: string | null;
  tables: ErdTableNode[];
  relations: ForeignKeyRelation[];
}

export interface ServerProcessItem {
  pid: number;
  user?: string | null;
  host?: string | null;
  database?: string | null;
  state?: string | null;
  durationSecs?: number | null;
  sqlText?: string | null;
}

export interface TableStorageMetric {
  tableName: string;
  rowEstimate?: number | null;
  dataBytes?: number | null;
  indexBytes?: number | null;
  totalBytes?: number | null;
}

export interface ServerMonitorSnapshot {
  engine: DatabaseEngine;
  serverVersion: string;
  uptimeSecs?: number | null;
  activeConnections: number;
  totalDatabaseBytes?: number | null;
  processes: ServerProcessItem[];
  tableMetrics: TableStorageMetric[];
  notes: string[];
}

export interface DbUserInfo {
  name: string;
  host?: string | null;
  isSuperuser: boolean;
  canLogin: boolean;
  accountLocked: boolean;
}

export interface UserAccountSpec {
  username: string;
  host?: string | null;
  password?: string | null;
  isRoleOnly: boolean;
  isSuperuser: boolean;
}

export interface PrivilegeChangeSpec {
  grantee: string;
  host?: string | null;
  database: string;
  table?: string | null;
  privileges: string[];
  isRevoke: boolean;
  withGrantOption: boolean;
}

export interface ImportPreviewRequest {
  format: string;
  filePath?: string | null;
  contentBase64?: string | null;
  rawText?: string | null;
  delimiter?: string | null;
  hasHeader?: boolean | null;
}

export interface ImportPreviewResponse {
  detectedFormat: string;
  detectedDelimiter: string;
  hasHeader: boolean;
  sourceColumns: string[];
  sampleRows: unknown[][];
  totalRows: number;
}

export interface ImportColumnMapping {
  sourceIndex: number;
  sourceName: string;
  targetName: string;
  targetType: string;
  include: boolean;
  emptyAsNull: boolean;
  defaultValue?: string | null;
}

export interface ImportExecuteRequest {
  source: ImportPreviewRequest;
  targetDatabase?: string | null;
  targetSchema?: string | null;
  targetTable: string;
  createTableIfNew: boolean;
  strategy: 'insert' | 'truncate_insert' | 'ignore_duplicates' | 'upsert';
  conflictKeys: string[];
  batchSize: number;
  errorPolicy: 'abort' | 'skip_log';
  mappings: ImportColumnMapping[];
  previewOnly: boolean;
  disableFkChecks?: boolean;
  tolerantMode?: boolean;
  replaceExistingTables?: boolean;
  jobId?: string | null;
}

export interface ImportTableProgress {
  name: string;
  status: 'pending' | 'running' | 'done' | 'error';
  totalStatements: number;
  executedStatements: number;
  skippedStatements: number;
  failedStatements: number;
}

export interface ImportProgressSnapshot {
  jobId: string;
  phase: 'parsing' | 'preparing' | 'importing' | 'auditing' | 'restoring' | 'done' | 'cancelled' | 'error';
  currentTable?: string | null;
  totalItems: number;
  processedItems: number;
  executedItems: number;
  skippedItems: number;
  failedItems: number;
  tables: ImportTableProgress[];
  finished: boolean;
}

export interface TransferTableProgress {
  sourceTable: string;
  targetTable: string;
  status: 'pending' | 'running' | 'succeeded' | 'partial' | 'failed' | 'cancelled';
  rowsTransferred: number;
  estimatedRows?: number | null;
  batchesFailed: number;
  errorSummary?: string | null;
}

export interface TransferProgressSnapshot {
  jobId: string;
  currentTable?: string | null;
  totalTables: number;
  completedTables: number;
  succeededTables: number;
  failedTables: number;
  totalRowsTransferred: number;
  tables: TransferTableProgress[];
  finished: boolean;
  cancelled: boolean;
}

export interface ImportRowError {
  rowNumber: number;
  reason: string;
}

export interface ImportDataNotice {
  severity: 'info' | 'warning';
  category:
    | 'missing_reference'
    | 'missing_value'
    | 'type_coercion'
    | 'duplicate_handled'
    | 'schema_adjusted'
    | 'constraint_relaxed';
  table?: string | null;
  column?: string | null;
  affectedCount: number;
  message: string;
  detail?: string | null;
}

export interface ImportExecutionReport {
  totalSourceRows: number;
  insertedRows: number;
  skippedRows: number;
  failedRows: number;
  errors: ImportRowError[];
  notices: ImportDataNotice[];
  generatedSqlPreview: string[];
  durationMs: number;
}

export interface ImportMappingTemplate {
  id: string;
  name: string;
  mappings: ImportColumnMapping[];
  createdAt: string;
}

export interface RichExportRequest {
  database?: string | null;
  schema?: string | null;
  tables: string[];
  selectedColumns?: string[] | null;
  format: 'csv' | 'tsv' | 'xlsx' | 'json' | 'sql_insert' | 'sql_dump';
  includeStructure: boolean;
  includeData: boolean;
  includeDropTable: boolean;
  delimiter?: string | null;
  compression: 'none' | 'gzip' | 'zip';
  maxRowsPerTable?: number | null;
  outputFilePath?: string | null;
}

export interface RichExportResult {
  suggestedFileName: string;
  savedFilePath?: string | null;
  downloadBase64?: string | null;
  mimeType: string;
  rowsExported: number;
  bytesWritten: number;
  durationMs: number;
}

export interface NativeToolStatus {
  name: string;
  available: boolean;
  version?: string | null;
  binaryPath?: string | null;
}

export interface BackupRequest {
  database?: string | null;
  schema?: string | null;
  tables: string[];
  includeStructure: boolean;
  includeData: boolean;
  preferNativeCli: boolean;
  compressGzip: boolean;
  outputFilePath?: string | null;
}

export interface BackupResult {
  methodUsed: string;
  consistencyNote: string;
  suggestedFileName: string;
  savedFilePath?: string | null;
  downloadBase64?: string | null;
  sizeBytes: number;
  durationMs: number;
}

export interface RestoreRequest {
  targetDatabase?: string | null;
  filePath?: string | null;
  contentBase64?: string | null;
  rawSql?: string | null;
  isGzipped: boolean;
  preferNativeCli: boolean;
  confirmedOverwrite: boolean;
}

export interface RestoreResult {
  methodUsed: string;
  statementsExecuted: number;
  durationMs: number;
  warnings: string[];
}

export type CompareStatus =
  | 'same'
  | 'only_in_source'
  | 'only_in_target'
  | 'different'
  | 'unsupported';

export interface SchemaCompareRequest {
  sourceSessionId: string;
  sourceDatabase?: string | null;
  sourceSchema?: string | null;
  targetSessionId: string;
  targetDatabase?: string | null;
  targetSchema?: string | null;
  includeViews: boolean;
  includeRoutines: boolean;
  includeTriggers: boolean;
  ignoreCollation: boolean;
  ignoreComments: boolean;
  ignoreTables: string[];
}

export interface SchemaDiffItem {
  objectName: string;
  objectKind: string;
  status: CompareStatus;
  differences: string[];
  sourceDdl?: string | null;
  targetDdl?: string | null;
  syncSqlSourceToTarget: string[];
  syncSqlTargetToSource: string[];
  hasDestructiveChange: boolean;
}

export interface SchemaCompareResult {
  sourceEngine: DatabaseEngine;
  targetEngine: DatabaseEngine;
  sameCount: number;
  onlyInSourceCount: number;
  onlyInTargetCount: number;
  differentCount: number;
  unsupportedCount: number;
  items: SchemaDiffItem[];
  durationMs: number;
}

export interface DataCompareRequest {
  sourceSessionId: string;
  sourceTable: TableRef;
  targetSessionId: string;
  targetTable: TableRef;
  keyColumns: string[];
  compareColumns: string[];
  whereFilter?: string | null;
  maxRows: number;
  includeIdentical?: boolean;
}

export interface DataRowDiff {
  keyText: string;
  status: CompareStatus;
  sourceRow?: unknown[] | null;
  targetRow?: unknown[] | null;
  changedColumns: string[];
  syncSqlSourceToTarget: string;
  syncSqlTargetToSource: string;
}

export interface DataCompareResult {
  columns: string[];
  keyColumns: string[];
  sameCount: number;
  onlyInSourceCount: number;
  onlyInTargetCount: number;
  differentCount: number;
  truncated: boolean;
  rowDiffs: DataRowDiff[];
  compareMode: 'key' | 'full_row';
  notes: string[];
  durationMs: number;
}

export interface SyncExecutionRequest {
  targetSessionId: string;
  targetDatabase?: string | null;
  statements: string[];
  useTransaction: boolean;
  confirmedApproval: boolean;
}

export interface SyncStatementLog {
  index: number;
  sql: string;
  success: boolean;
  message: string;
}

export interface SyncExecutionResult {
  succeeded: boolean;
  statementsExecuted: number;
  logs: SyncStatementLog[];
  durationMs: number;
}

export interface CompareProfile {
  id: string;
  name: string;
  mode: string;
  configJson: string;
  createdAt: string;
}

// ---------------------------------------------------------------------------
// Phase 6: Cross-engine Data Transfer & Workspace Sessions
// ---------------------------------------------------------------------------

export interface TypeMappingPreviewItem {
  columnName: string;
  sourceType: string;
  targetType: string;
  nullable: boolean;
  primaryKey: boolean;
  warning?: string | null;
}

export interface TableTransferPlan {
  sourceTable: string;
  targetTable: string;
  estimatedRows?: number | null;
  columns: TypeMappingPreviewItem[];
  generatedCreateDdl: string;
  warnings: string[];
}

export interface TransferPreviewRequest {
  sourceSessionId: string;
  sourceDatabase?: string | null;
  sourceSchema?: string | null;
  tables: string[];
  targetSessionId: string;
  targetDatabase?: string | null;
  targetSchema?: string | null;
}

export interface TransferPreviewResult {
  sourceEngine: DatabaseEngine;
  targetEngine: DatabaseEngine;
  plans: TableTransferPlan[];
  totalWarnings: number;
}

export type DataTransferMode = 'schema_and_data' | 'schema_only' | 'data_only';

export interface DataTransferTableSpec {
  sourceTable: string;
  targetTable: string;
  columnOverrides: Record<string, string>;
}

export interface DataTransferRequest {
  jobId?: string | null;
  sourceSessionId: string;
  sourceDatabase?: string | null;
  sourceSchema?: string | null;
  targetSessionId: string;
  targetDatabase?: string | null;
  targetSchema?: string | null;
  tables: DataTransferTableSpec[];
  mode: DataTransferMode;
  createTargetIfMissing: boolean;
  dropTargetFirst: boolean;
  truncateTargetFirst: boolean;
  batchSize: number;
  continueOnError: boolean;
  confirmedDestructive: boolean;
}

export interface TableTransferLog {
  sourceTable: string;
  targetTable: string;
  status: 'succeeded' | 'partial' | 'failed' | 'cancelled';
  schemaCreated: boolean;
  rowsTransferred: number;
  batchesFailed: number;
  durationMs: number;
  errors: string[];
  warnings?: string[];
}

export interface DataTransferResult {
  jobId: string;
  tablesSucceeded: number;
  tablesFailed: number;
  totalRowsTransferred: number;
  cancelled: boolean;
  durationMs: number;
  tableLogs: TableTransferLog[];
}

export interface WorkspaceSession {
  id: string;
  name: string;
  stateJson: string;
  updatedAt: string;
}

export interface WorkspaceTab {
  id: string;
  kind: WorkspaceTabKind;
  title: string;
  pinned: boolean;
  profileId?: string | null;
  sessionId?: string | null;
  database?: string | null;
  schema?: string | null;
  // SQL tab state
  sqlContent?: string;
  filePath?: string | null;
  dirty?: boolean;
  runningQueryId?: string | null;
  lastResponse?: QueryExecutionResponse | null;
  lastError?: StructuredAppError | null;
  // Table tab state
  tableRef?: TableRef;
}
