<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import {
  AlertTriangle,
  Archive,
  ArrowLeftRight,
  ArrowRight,
  Bookmark,
  Check,
  CheckCircle2,
  Code2,
  Download,
  GitCompare,
  Loader2,
  Play,
  Save,
  Trash2,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { saveTextContentDialog } from '@/services/platform';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type {
  CompareProfile,
  CompareStatus,
  DataCompareResult,
  DataRowDiff,
  SchemaCompareResult,
  SchemaDiffItem,
  WorkspaceTab,
} from '@/types/database';

defineProps<{ tab: WorkspaceTab }>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const workspaceStore = useWorkspaceStore();
const toasts = useToastStore();

const mode = ref<'schema' | 'data'>('schema');
const comparing = ref(false);
const syncing = ref(false);

// Source & Target selection
const sourceSessionId = ref('');
const sourceDatabase = ref('');
const sourceSchema = ref('');
const sourceTable = ref('');

const targetSessionId = ref('');
const targetDatabase = ref('');
const targetSchema = ref('');
const targetTable = ref('');

// Schema compare options
const schemaOpts = reactive({
  includeViews: true,
  includeRoutines: true,
  includeTriggers: true,
  ignoreCollation: true,
  ignoreComments: true,
  ignoreTablesCsv: '',
});

// Data compare options
const dataOpts = reactive({
  keyColumnsCsv: '',
  whereFilter: '',
  maxRows: 5000,
  includeIdentical: true,
});
const dataFilter = ref<'all' | CompareStatus>('all');


// Results
type StagedSyncAction = 'none' | 'apply_a_to_b' | 'apply_b_to_a';

const schemaResult = ref<SchemaCompareResult | null>(null);
const statusFilter = ref<'all' | CompareStatus>('all');
const selectedSchemaItem = ref<SchemaDiffItem | null>(null);
const checkedObjects = reactive<Record<string, boolean>>({});
const stagedSchemaActions = reactive<Record<string, StagedSyncAction>>({});

const dataResult = ref<DataCompareResult | null>(null);
const checkedRows = reactive<Record<string, boolean>>({});
const stagedRowActions = reactive<Record<string, StagedSyncAction>>({});

// Synchronization modal
const syncModalOpen = ref(false);
const syncUseTx = ref(true);
const syncApproved = ref(false);
const syncExecLogs = ref<{ side: 'A' | 'B'; index: number; success: boolean; message: string }[]>([]);
const mismatchWarningOpen = ref(false);

// Saved Compare Profiles
const profiles = ref<CompareProfile[]>([]);
const profileNameDraft = ref('');

const sourceSession = computed(() =>
  connStore.sessions.find((s) => s.sessionId === sourceSessionId.value),
);

const targetSession = computed(() =>
  connStore.sessions.find((s) => s.sessionId === targetSessionId.value),
);

const sourceDatabases = computed(() => {
  if (!sourceSessionId.value) return [];
  return connStore.explorerCache[sourceSessionId.value]?.databases ?? [];
});

const targetDatabases = computed(() => {
  if (!targetSessionId.value) return [];
  return connStore.explorerCache[targetSessionId.value]?.databases ?? [];
});

const sourceSchemas = computed(() => {
  if (!sourceSessionId.value || !sourceDatabase.value) return [];
  if (!sourceSession.value?.capabilities.supportsSchemas) return [];
  const list = connStore.explorerCache[sourceSessionId.value]?.schemasByDb[sourceDatabase.value] ?? [];
  return list.filter((s) => s.name !== 'pg_catalog' && s.name !== 'information_schema');
});

const targetSchemas = computed(() => {
  if (!targetSessionId.value || !targetDatabase.value) return [];
  if (!targetSession.value?.capabilities.supportsSchemas) return [];
  const list = connStore.explorerCache[targetSessionId.value]?.schemasByDb[targetDatabase.value] ?? [];
  return list.filter((s) => s.name !== 'pg_catalog' && s.name !== 'information_schema');
});

const sourceTables = computed(() => {
  if (!sourceSessionId.value) return [];
  return connStore.getKnownIdentifiers(sourceSessionId.value).tables;
});

const targetTables = computed(() => {
  if (!targetSessionId.value) return [];
  return connStore.getKnownIdentifiers(targetSessionId.value).tables;
});

const compareMismatchWarnings = computed<string[]>(() => {
  const warnings: string[] = [];
  if (
    sourceDatabase.value &&
    targetDatabase.value &&
    sourceDatabase.value !== targetDatabase.value
  ) {
    warnings.push(
      `Database berbeda: Source "${sourceDatabase.value}" vs Target "${targetDatabase.value}".`,
    );
  }
  if (
    mode.value === 'data' &&
    sourceTable.value.trim() &&
    targetTable.value.trim() &&
    sourceTable.value.trim() !== targetTable.value.trim()
  ) {
    warnings.push(
      `Table berbeda: Source "${sourceTable.value.trim()}" vs Target "${targetTable.value.trim()}".`,
    );
  }
  return warnings;
});

function pickPreferredSchema(
  schemas: { name: string }[],
  engine?: string,
  supportsSchemas?: boolean,
): string {
  if (!supportsSchemas) return '';
  if (engine === 'mssql' && schemas.some((s) => s.name === 'dbo')) return 'dbo';
  if (schemas.some((s) => s.name === 'public')) return 'public';
  return schemas[0]?.name ?? '';
}

onMounted(async () => {
  const s1 = connStore.activeSessionId ?? connStore.sessions[0]?.sessionId ?? '';
  const s2 = connStore.sessions[1]?.sessionId ?? s1;
  sourceSessionId.value = s1;
  targetSessionId.value = s2;

  if (s1) {
    await connStore.loadDatabases(s1);
    sourceDatabase.value =
      connStore.activeDatabase ?? connStore.explorerCache[s1]?.databases[0]?.name ?? '';
  }
  if (s2) {
    await connStore.loadDatabases(s2);
    const dbs = connStore.explorerCache[s2]?.databases ?? [];
    targetDatabase.value =
      s1 === s2 && dbs.length > 1
        ? (dbs.find((d) => d.name !== sourceDatabase.value)?.name ?? dbs[0]?.name ?? '')
        : (dbs[0]?.name ?? '');
  }

  profiles.value = await backendApi.listCompareProfiles();
});

watch([sourceSessionId, sourceDatabase], async ([sid, db]) => {
  if (!sid || !db) return;
  const sess = connStore.sessions.find((s) => s.sessionId === sid);
  if (sess?.capabilities.supportsSchemas) {
    await connStore.loadSchemas(sid, db);
    const available = sourceSchemas.value;
    if (sourceSchema.value && !available.some((s) => s.name === sourceSchema.value)) {
      sourceSchema.value = '';
    }
    if (!sourceSchema.value && available.length > 0) {
      sourceSchema.value = pickPreferredSchema(
        available,
        sess.server.engine,
        sess.capabilities.supportsSchemas,
      );
    }
  } else {
    sourceSchema.value = '';
  }
  await connStore.loadObjects(sid, db, sourceSchema.value || db);
});

watch(sourceSchema, async (sch) => {
  if (sourceSessionId.value && sourceDatabase.value) {
    await connStore.loadObjects(sourceSessionId.value, sourceDatabase.value, sch || sourceDatabase.value);
  }
});

watch([targetSessionId, targetDatabase], async ([sid, db]) => {
  if (!sid || !db) return;
  const sess = connStore.sessions.find((s) => s.sessionId === sid);
  if (sess?.capabilities.supportsSchemas) {
    await connStore.loadSchemas(sid, db);
    const available = targetSchemas.value;
    if (targetSchema.value && !available.some((s) => s.name === targetSchema.value)) {
      targetSchema.value = '';
    }
    if (!targetSchema.value && available.length > 0) {
      targetSchema.value = pickPreferredSchema(
        available,
        sess.server.engine,
        sess.capabilities.supportsSchemas,
      );
    }
  } else {
    targetSchema.value = '';
  }
  await connStore.loadObjects(sid, db, targetSchema.value || db);
});

watch(targetSchema, async (sch) => {
  if (targetSessionId.value && targetDatabase.value) {
    await connStore.loadObjects(targetSessionId.value, targetDatabase.value, sch || targetDatabase.value);
  }
});

function swapSourceAndTarget() {
  const tmpSid = sourceSessionId.value;
  const tmpDb = sourceDatabase.value;
  const tmpSch = sourceSchema.value;
  const tmpTbl = sourceTable.value;

  sourceSessionId.value = targetSessionId.value;
  sourceDatabase.value = targetDatabase.value;
  sourceSchema.value = targetSchema.value;
  sourceTable.value = targetTable.value;

  targetSessionId.value = tmpSid;
  targetDatabase.value = tmpDb;
  targetSchema.value = tmpSch;
  targetTable.value = tmpTbl;
}

async function runComparison() {
  if (!sourceSessionId.value || !targetSessionId.value) {
    toasts.push({ kind: 'warning', title: 'Connect at least one database session first' });
    return;
  }
  if (mode.value === 'data' && (!sourceTable.value.trim() || !targetTable.value.trim())) {
    toasts.push({
      kind: 'warning',
      title: 'Select both Source Table and Target Table for Data Compare',
    });
    return;
  }
  if (compareMismatchWarnings.value.length > 0) {
    mismatchWarningOpen.value = true;
    return;
  }
  await executeComparison();
}

async function confirmAndExecuteComparison() {
  mismatchWarningOpen.value = false;
  await executeComparison();
}

async function executeComparison() {
  comparing.value = true;
  syncExecLogs.value = [];
  try {
    if (mode.value === 'schema') {
      const res = await backendApi.runSchemaCompare({
        sourceSessionId: sourceSessionId.value,
        sourceDatabase: sourceDatabase.value || null,
        sourceSchema: sourceSchema.value || null,
        targetSessionId: targetSessionId.value,
        targetDatabase: targetDatabase.value || null,
        targetSchema: targetSchema.value || null,
        includeViews: schemaOpts.includeViews,
        includeRoutines: schemaOpts.includeRoutines,
        includeTriggers: schemaOpts.includeTriggers,
        ignoreCollation: schemaOpts.ignoreCollation,
        ignoreComments: schemaOpts.ignoreComments,
        ignoreTables: schemaOpts.ignoreTablesCsv
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean),
      });
      schemaResult.value = res;
      Object.keys(checkedObjects).forEach((k) => delete checkedObjects[k]);
      Object.keys(stagedSchemaActions).forEach((k) => delete stagedSchemaActions[k]);
      selectedSchemaItem.value =
        res.items.find((i) => i.status !== 'same') ?? res.items[0] ?? null;
    } else {
      const res = await backendApi.runDataCompare({
        sourceSessionId: sourceSessionId.value,
        sourceTable: {
          database: sourceDatabase.value || null,
          schema: sourceSchema.value || null,
          table: sourceTable.value.trim(),
        },
        targetSessionId: targetSessionId.value,
        targetTable: {
          database: targetDatabase.value || null,
          schema: targetSchema.value || null,
          table: targetTable.value.trim(),
        },
        keyColumns: dataOpts.keyColumnsCsv
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean),
        compareColumns: [],
        whereFilter: dataOpts.whereFilter.trim() || null,
        maxRows: dataOpts.maxRows,
        includeIdentical: dataOpts.includeIdentical,
      });
      dataResult.value = res;
      Object.keys(checkedRows).forEach((k) => delete checkedRows[k]);
      Object.keys(stagedRowActions).forEach((k) => delete stagedRowActions[k]);
      dataFilter.value = 'all';
    }
  } catch (e) {
    const err = normalizeAppError(e);
    toasts.push({ kind: 'error', title: err.message, detail: err.detail });
  } finally {
    comparing.value = false;
  }
}

const filteredSchemaItems = computed(() => {
  const list = schemaResult.value?.items ?? [];
  if (statusFilter.value === 'all') return list;
  return list.filter((i) => i.status === statusFilter.value);
});

// Compute side-by-side line diff for selected schema item
const ddlDiffLines = computed(() => {
  const sLines = (selectedSchemaItem.value?.sourceDdl ?? '').split('\n');
  const tLines = (selectedSchemaItem.value?.targetDdl ?? '').split('\n');
  const tSet = new Set(tLines.map((l) => l.trim()));
  const sSet = new Set(sLines.map((l) => l.trim()));

  const maxLen = Math.max(sLines.length, tLines.length);
  const rows: {
    lineNo: number;
    src: string;
    tgt: string;
    srcChanged: boolean;
    tgtChanged: boolean;
  }[] = [];

  for (let i = 0; i < maxLen; i++) {
    const src = sLines[i] ?? '';
    const tgt = tLines[i] ?? '';
    rows.push({
      lineNo: i + 1,
      src,
      tgt,
      srcChanged: Boolean(src.trim()) && !tSet.has(src.trim()),
      tgtChanged: Boolean(tgt.trim()) && !sSet.has(tgt.trim()),
    });
  }
  return rows;
});

const selectedRowCount = computed(() =>
  Object.values(checkedRows).filter(Boolean).length,
);

const selectedSchemaCount = computed(() =>
  Object.values(checkedObjects).filter(Boolean).length,
);

function stageSelectedRows(action: StagedSyncAction) {
  if (!dataResult.value) return;
  let count = 0;
  dataResult.value.rowDiffs.forEach((rd, i) => {
    if (rd.status === 'same') return;
    const key = String(i);
    if (!checkedRows[key]) return;
    if (action === 'none') {
      delete stagedRowActions[key];
    } else {
      stagedRowActions[key] = action;
    }
    count++;
  });
  if (count === 0) {
    toasts.push({ kind: 'info', title: 'Select at least one differing row first' });
  }
}

function cycleRowAction(rowIndex: number) {
  const key = String(rowIndex);
  const cur = stagedRowActions[key] ?? 'none';
  if (cur === 'none') stagedRowActions[key] = 'apply_a_to_b';
  else if (cur === 'apply_a_to_b') stagedRowActions[key] = 'apply_b_to_a';
  else delete stagedRowActions[key];
}

function stageSelectedSchemaObjects(action: StagedSyncAction) {
  if (!schemaResult.value) return;
  let count = 0;
  for (const it of schemaResult.value.items) {
    if (it.status === 'same' || it.status === 'unsupported') continue;
    const key = `${it.objectKind}::${it.objectName}`;
    if (!checkedObjects[key]) continue;
    if (action === 'none') {
      delete stagedSchemaActions[key];
    } else {
      stagedSchemaActions[key] = action;
    }
    count++;
  }
  if (count === 0) {
    toasts.push({ kind: 'info', title: 'Select at least one differing object first' });
  }
}

function clearAllStagedActions() {
  if (mode.value === 'schema') {
    Object.keys(stagedSchemaActions).forEach((k) => delete stagedSchemaActions[k]);
  } else {
    Object.keys(stagedRowActions).forEach((k) => delete stagedRowActions[k]);
  }
}

function rowActionLabel(action: StagedSyncAction | undefined, status: CompareStatus): string {
  if (!action || action === 'none') return '—';
  if (action === 'apply_a_to_b') {
    if (status === 'only_in_source') return 'Insert → B';
    if (status === 'only_in_target') return 'Delete in B';
    return 'Update → B';
  }
  if (status === 'only_in_target') return 'Insert → A';
  if (status === 'only_in_source') return 'Delete in A';
  return 'Update → A';
}

const stagedStatementsToB = computed<string[]>(() => {
  const out: string[] = [];
  if (mode.value === 'schema' && schemaResult.value) {
    for (const item of schemaResult.value.items) {
      const key = `${item.objectKind}::${item.objectName}`;
      if (stagedSchemaActions[key] === 'apply_a_to_b') {
        out.push(...item.syncSqlSourceToTarget);
      }
    }
  } else if (mode.value === 'data' && dataResult.value) {
    for (const [i, rd] of dataResult.value.rowDiffs.entries()) {
      if (rd.status === 'same') continue;
      if (stagedRowActions[String(i)] === 'apply_a_to_b' && rd.syncSqlSourceToTarget.trim()) {
        out.push(rd.syncSqlSourceToTarget);
      }
    }
  }
  return out;
});

const stagedStatementsToA = computed<string[]>(() => {
  const out: string[] = [];
  if (mode.value === 'schema' && schemaResult.value) {
    for (const item of schemaResult.value.items) {
      const key = `${item.objectKind}::${item.objectName}`;
      if (stagedSchemaActions[key] === 'apply_b_to_a') {
        out.push(...item.syncSqlTargetToSource);
      }
    }
  } else if (mode.value === 'data' && dataResult.value) {
    for (const [i, rd] of dataResult.value.rowDiffs.entries()) {
      if (rd.status === 'same') continue;
      if (stagedRowActions[String(i)] === 'apply_b_to_a' && rd.syncSqlTargetToSource.trim()) {
        out.push(rd.syncSqlTargetToSource);
      }
    }
  }
  return out;
});

const totalStagedCount = computed(
  () => stagedStatementsToB.value.length + stagedStatementsToA.value.length,
);

const syncHasDestructive = computed(() =>
  [...stagedStatementsToB.value, ...stagedStatementsToA.value].some((s) =>
    /\b(DROP|DELETE|TRUNCATE)\b/i.test(s),
  ),
);

const sourceSummary = computed(() => {
  const sess = connStore.sessions.find((s) => s.sessionId === sourceSessionId.value);
  return {
    sessionId: sourceSessionId.value,
    connectionName: sess?.profileName ?? 'Unknown Connection',
    database: sourceDatabase.value || 'default',
  };
});

const targetSummary = computed(() => {
  const sess = connStore.sessions.find((s) => s.sessionId === targetSessionId.value);
  return {
    sessionId: targetSessionId.value,
    connectionName: sess?.profileName ?? 'Unknown Connection',
    database: targetDatabase.value || 'default',
  };
});

function combinedSyncScript(): string {
  const parts: string[] = [];
  if (stagedStatementsToB.value.length > 0) {
    parts.push(
      `-- === Apply to Target (B): ${targetSummary.value.connectionName} / ${targetSummary.value.database} ===\n\n` +
        stagedStatementsToB.value.join('\n\n'),
    );
  }
  if (stagedStatementsToA.value.length > 0) {
    parts.push(
      `-- === Apply to Source (A): ${sourceSummary.value.connectionName} / ${sourceSummary.value.database} ===\n\n` +
        stagedStatementsToA.value.join('\n\n'),
    );
  }
  return parts.join('\n\n');
}

function openExecuteModal() {
  syncApproved.value = false;
  syncExecLogs.value = [];
  if (totalStagedCount.value === 0) {
    toasts.push({
      kind: 'info',
      title: 'Stage at least one change first (select rows → Apply A → B or Apply B → A)',
    });
    return;
  }
  syncModalOpen.value = true;
}

async function saveSyncScriptFile() {
  const script = combinedSyncScript();
  const saved = await saveTextContentDialog({
    defaultFileName: `sync_${targetSummary.value.database}.sql`,
    extension: 'sql',
    content: script,
  });
  if (saved) {
    toasts.push({ kind: 'success', title: 'Synchronization SQL saved', detail: saved });
  }
}

function openSyncInSqlEditor() {
  const primary = stagedStatementsToB.value.length > 0 ? targetSummary.value : sourceSummary.value;
  workspaceStore.newSqlTab({
    title: `Sync → ${primary.database}`,
    sql: combinedSyncScript(),
    sessionId: primary.sessionId,
    database: primary.database,
  });
  syncModalOpen.value = false;
}

function backupSideBeforeSync(side: 'A' | 'B') {
  const target = side === 'B' ? targetSummary.value : sourceSummary.value;
  workspaceStore.openBackupTab(target.sessionId, target.connectionName, target.database);
  syncModalOpen.value = false;
}

async function executeSyncNow() {
  if (!syncApproved.value) {
    toasts.push({
      kind: 'warning',
      title: 'Please check the approval confirmation box before executing changes',
    });
    return;
  }
  syncing.value = true;
  syncExecLogs.value = [];
  let totalExecuted = 0;
  let totalMs = 0;
  let allSucceeded = true;

  try {
    if (stagedStatementsToB.value.length > 0) {
      const resB = await backendApi.executeSyncSql({
        targetSessionId: targetSummary.value.sessionId,
        targetDatabase: targetSummary.value.database || null,
        statements: stagedStatementsToB.value,
        useTransaction: syncUseTx.value,
        confirmedApproval: true,
      });
      totalExecuted += resB.statementsExecuted;
      totalMs += resB.durationMs;
      if (!resB.succeeded) allSucceeded = false;
      resB.logs.forEach((l) => syncExecLogs.value.push({ side: 'B', ...l }));
    }

    if (stagedStatementsToA.value.length > 0) {
      const resA = await backendApi.executeSyncSql({
        targetSessionId: sourceSummary.value.sessionId,
        targetDatabase: sourceSummary.value.database || null,
        statements: stagedStatementsToA.value,
        useTransaction: syncUseTx.value,
        confirmedApproval: true,
      });
      totalExecuted += resA.statementsExecuted;
      totalMs += resA.durationMs;
      if (!resA.succeeded) allSucceeded = false;
      resA.logs.forEach((l) => syncExecLogs.value.push({ side: 'A', ...l }));
    }

    if (allSucceeded) {
      clearAllStagedActions();
    }

    toasts.push({
      kind: allSucceeded ? 'success' : 'error',
      title: allSucceeded
        ? `Executed ${totalExecuted} statement(s) in ${totalMs} ms`
        : 'Execution encountered an error (rolled back if transactional)',
    });
  } catch (e) {
    const err = normalizeAppError(e);
    toasts.push({ kind: 'error', title: err.message, detail: err.detail });
  } finally {
    syncing.value = false;
  }
}

async function saveProfileNow() {
  if (!profileNameDraft.value.trim()) return;
  const cfg = JSON.stringify({
    mode: mode.value,
    sourceDatabase: sourceDatabase.value,
    sourceTable: sourceTable.value,
    targetDatabase: targetDatabase.value,
    targetTable: targetTable.value,
  });
  await backendApi.saveCompareProfile(profileNameDraft.value.trim(), cfg);
  profileNameDraft.value = '';
  profiles.value = await backendApi.listCompareProfiles();
  toasts.push({ kind: 'success', title: 'Compare profile saved' });
}

function loadProfile(p: CompareProfile) {
  try {
    const cfg = JSON.parse(p.configJson);
    if (cfg.mode) mode.value = cfg.mode;
    if (cfg.sourceDatabase !== undefined) sourceDatabase.value = cfg.sourceDatabase;
    if (cfg.sourceTable !== undefined) sourceTable.value = cfg.sourceTable;
    if (cfg.targetDatabase !== undefined) targetDatabase.value = cfg.targetDatabase;
    if (cfg.targetTable !== undefined) targetTable.value = cfg.targetTable;
    toasts.push({ kind: 'info', title: `Loaded compare profile '${p.name}'` });
  } catch {
    // ignore malformed
  }
}

async function deleteProfile(id: string) {
  await backendApi.deleteCompareProfile(id);
  profiles.value = await backendApi.listCompareProfiles();
}

const filteredDataRows = computed<[number, DataRowDiff][]>(() => {
  const rows = dataResult.value?.rowDiffs ?? [];
  const out: [number, DataRowDiff][] = [];
  rows.forEach((rd, i) => {
    if (dataFilter.value === 'all' || rd.status === dataFilter.value) out.push([i, rd]);
  });
  return out;
});

const dataFilterChips = computed(() => {
  const r = dataResult.value;
  const rows = r?.rowDiffs ?? [];
  return [
    { id: 'all' as const, label: 'All', count: rows.length },
    { id: 'same' as const, label: 'Identical', count: r?.sameCount ?? 0 },
    { id: 'only_in_source' as const, label: 'Only in Source', count: r?.onlyInSourceCount ?? 0 },
    { id: 'only_in_target' as const, label: 'Only in Target', count: r?.onlyInTargetCount ?? 0 },
    { id: 'different' as const, label: 'Different', count: r?.differentCount ?? 0 },
  ];
});

const syncableVisibleRows = computed(() =>
  filteredDataRows.value.filter(([, rd]) => rd.status !== 'same'),
);

const allVisibleChecked = computed(
  () =>
    syncableVisibleRows.value.length > 0 &&
    syncableVisibleRows.value.every(([ri]) => !!checkedRows[String(ri)]),
);

const someVisibleChecked = computed(
  () =>
    syncableVisibleRows.value.some(([ri]) => !!checkedRows[String(ri)]) &&
    !allVisibleChecked.value,
);

function toggleAllVisibleRows(checked: boolean) {
  for (const [ri] of syncableVisibleRows.value) {
    checkedRows[String(ri)] = checked;
  }
}

function statusBoxClass(st: CompareStatus, side: 'a' | 'b'): string {
  const green =
    'bg-emerald-500/20 border-emerald-500/60 text-emerald-600 dark:text-emerald-400';
  const yellow =
    'bg-amber-500/20 border-amber-500/60 text-amber-600 dark:text-amber-400';
  const missing =
    'bg-slate-400/20 dark:bg-slate-600/30 border-slate-400/40 dark:border-slate-600/50 text-slate-400 dark:text-slate-500 opacity-80';
  if (st === 'same') return green;
  if (st === 'different') return yellow;
  if (st === 'only_in_source') return side === 'a' ? green : missing;
  if (st === 'only_in_target') return side === 'b' ? green : missing;
  return missing;
}

function statusTooltip(st: CompareStatus): string {
  switch (st) {
    case 'same':
      return 'Identical in Source (A) and Target (B)';
    case 'different':
      return 'Different values between Source (A) and Target (B)';
    case 'only_in_source':
      return 'Exists only in Source (A) — missing in Target (B)';
    case 'only_in_target':
      return 'Exists only in Target (B) — missing in Source (A)';
    case 'unsupported':
      return 'Unsupported';
  }
}

function statusBadgeClass(st: CompareStatus): string {
  switch (st) {
    case 'same':
      return 'bg-slate-500/15 text-slate-400';
    case 'only_in_source':
      return 'bg-emerald-500/15 text-emerald-500';
    case 'only_in_target':
      return 'bg-rose-500/15 text-rose-500';
    case 'different':
      return 'bg-amber-500/15 text-amber-500';
    case 'unsupported':
      return 'bg-purple-500/15 text-purple-400';
  }
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-950 text-xs">
    <!-- Top Mode & Sync Bar -->
    <div class="px-4 py-2.5 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between gap-3 select-none">
      <div class="flex items-center gap-4">
        <span class="inline-flex items-center gap-1.5 font-bold text-sm">
          <GitCompare class="w-4 h-4 text-blue-500" />
          Compare & Synchronization
        </span>

        <div class="flex items-center rounded-lg border border-slate-300 dark:border-slate-700 overflow-hidden">
          <button
            type="button"
            class="px-3 py-1 font-semibold transition"
            :class="mode === 'schema' ? 'bg-blue-600 text-white' : 'bg-white dark:bg-surface-850 text-slate-500'"
            @click="mode = 'schema'"
          >
            Schema Compare
          </button>
          <button
            type="button"
            class="px-3 py-1 font-semibold transition"
            :class="mode === 'data' ? 'bg-blue-600 text-white' : 'bg-white dark:bg-surface-850 text-slate-500'"
            @click="mode = 'data'"
          >
            Data Compare
          </button>
        </div>

        <!-- Saved Profiles -->
        <div v-if="profiles.length > 0" class="hidden xl:flex items-center gap-1.5">
          <Bookmark class="w-3.5 h-3.5 text-slate-400" />
          <div
            v-for="p in profiles.slice(0, 3)"
            :key="p.id"
            class="px-2 py-0.5 rounded bg-slate-200 dark:bg-slate-800 inline-flex items-center gap-1"
          >
            <button type="button" class="hover:underline" @click="loadProfile(p)">{{ p.name }}</button>
            <button type="button" class="text-rose-500" @click="deleteProfile(p.id)">
              <Trash2 class="w-3 h-3" />
            </button>
          </div>
        </div>
      </div>

      <div class="flex items-center gap-2">
        <button
          v-if="(mode === 'schema' && schemaResult) || (mode === 'data' && dataResult)"
          type="button"
          :disabled="totalStagedCount === 0"
          class="px-3.5 py-1.5 rounded-lg font-semibold inline-flex items-center gap-1.5 transition"
          :class="
            totalStagedCount > 0
              ? 'bg-emerald-600 hover:bg-emerald-500 text-white shadow-sm'
              : 'border border-slate-300 dark:border-slate-700 text-slate-400 opacity-60 cursor-not-allowed'
          "
          title="Review and execute all staged changes"
          @click="openExecuteModal"
        >
          <Play class="w-3.5 h-3.5" />
          Execute Changes ({{ totalStagedCount }})
        </button>
        <button
          type="button"
          :disabled="comparing"
          class="px-4 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1.5"
          @click="runComparison"
        >
          <Loader2 v-if="comparing" class="w-3.5 h-3.5 animate-spin" />
          <Play v-else class="w-3.5 h-3.5 fill-current" />
          {{ comparing ? 'Comparing…' : 'Run Compare' }}
        </button>
      </div>
    </div>

    <IndeterminateBar :active="comparing || syncing" />

    <!-- Source <-> Target Picker Strip -->
    <div class="px-4 py-3 border-b border-slate-200 dark:border-slate-800 bg-slate-50/50 dark:bg-surface-900/50 space-y-2.5">
      <div class="grid grid-cols-11 gap-3 items-center">
        <!-- SOURCE -->
        <div
          class="col-span-5 p-2.5 rounded-xl border border-emerald-500/30 bg-emerald-500/5 grid gap-2"
          :class="mode === 'data' ? 'grid-cols-2' : 'grid-cols-3'"
        >
          <div>
            <label class="block text-[10px] font-bold uppercase text-emerald-500 mb-0.5">Source Connection</label>
            <select
              v-model="sourceSessionId"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1"
            >
              <option v-for="s in connStore.sessions" :key="s.sessionId" :value="s.sessionId">
                {{ s.profileName }}
              </option>
            </select>
          </div>
          <div>
            <label class="block text-[10px] font-bold uppercase text-emerald-500 mb-0.5">Source DB</label>
            <select
              v-model="sourceDatabase"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono"
            >
              <option v-for="d in sourceDatabases" :key="d.name" :value="d.name">{{ d.name }}</option>
            </select>
          </div>
          <div>
            <label class="block text-[10px] font-bold uppercase text-emerald-500 mb-0.5">Schema</label>
            <select
              v-model="sourceSchema"
              :disabled="!sourceSession?.capabilities.supportsSchemas"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono disabled:opacity-60"
            >
              <option v-if="!sourceSession?.capabilities.supportsSchemas" value="">(N/A)</option>
              <template v-else>
                <option value="">All / Default</option>
                <option v-for="sch in sourceSchemas" :key="sch.name" :value="sch.name">
                  {{ sch.name }}
                </option>
              </template>
            </select>
          </div>
          <div v-if="mode === 'data'">
            <label class="block text-[10px] font-bold uppercase text-emerald-500 mb-0.5">Source Table</label>
            <datalist id="cmp-src-tables">
              <option v-for="t in sourceTables" :key="t" :value="t" />
            </datalist>
            <input
              v-model="sourceTable"
              list="cmp-src-tables"
              type="text"
              placeholder="table_name"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono"
              @change="targetTable = targetTable || sourceTable"
            />
          </div>
        </div>

        <!-- SWAP -->
        <div class="col-span-1 flex justify-center">
          <button
            type="button"
            title="Swap Source & Target"
            class="p-2 rounded-full border border-slate-300 dark:border-slate-700 hover:bg-slate-200 dark:hover:bg-slate-800"
            @click="swapSourceAndTarget"
          >
            <ArrowLeftRight class="w-4 h-4 text-blue-500" />
          </button>
        </div>

        <!-- TARGET -->
        <div
          class="col-span-5 p-2.5 rounded-xl border border-sky-500/30 bg-sky-500/5 grid gap-2"
          :class="mode === 'data' ? 'grid-cols-2' : 'grid-cols-3'"
        >
          <div>
            <label class="block text-[10px] font-bold uppercase text-sky-500 mb-0.5">Target Connection</label>
            <select
              v-model="targetSessionId"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1"
            >
              <option v-for="s in connStore.sessions" :key="s.sessionId" :value="s.sessionId">
                {{ s.profileName }}
              </option>
            </select>
          </div>
          <div>
            <label class="block text-[10px] font-bold uppercase text-sky-500 mb-0.5">Target DB</label>
            <select
              v-model="targetDatabase"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono"
            >
              <option v-for="d in targetDatabases" :key="d.name" :value="d.name">{{ d.name }}</option>
            </select>
          </div>
          <div>
            <label class="block text-[10px] font-bold uppercase text-sky-500 mb-0.5">Schema</label>
            <select
              v-model="targetSchema"
              :disabled="!targetSession?.capabilities.supportsSchemas"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono disabled:opacity-60"
            >
              <option v-if="!targetSession?.capabilities.supportsSchemas" value="">(N/A)</option>
              <template v-else>
                <option value="">All / Default</option>
                <option v-for="sch in targetSchemas" :key="sch.name" :value="sch.name">
                  {{ sch.name }}
                </option>
              </template>
            </select>
          </div>
          <div v-if="mode === 'data'">
            <label class="block text-[10px] font-bold uppercase text-sky-500 mb-0.5">Target Table</label>
            <datalist id="cmp-tgt-tables">
              <option v-for="t in targetTables" :key="t" :value="t" />
            </datalist>
            <input
              v-model="targetTable"
              list="cmp-tgt-tables"
              type="text"
              placeholder="table_name"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono"
            />
          </div>
        </div>
      </div>

      <!-- Mismatch Warning Banner -->
      <div
        v-if="compareMismatchWarnings.length > 0"
        class="px-3 py-1.5 rounded-lg border border-amber-500/40 bg-amber-500/10 text-amber-600 dark:text-amber-300 flex items-center gap-2 text-[11px]"
      >
        <AlertTriangle class="w-3.5 h-3.5 shrink-0 text-amber-500" />
        <span class="font-semibold">Perhatian:</span>
        <span>{{ compareMismatchWarnings.join(' ') }}</span>
      </div>

      <!-- Mode-specific Rules Row -->
      <div v-if="mode === 'schema'" class="flex items-center justify-between gap-4 text-[11px]">
        <div class="flex items-center gap-3 flex-wrap">
          <label class="inline-flex items-center gap-1.5 cursor-pointer">
            <input v-model="schemaOpts.includeViews" type="checkbox" class="rounded" />
            <span>Views</span>
          </label>
          <label class="inline-flex items-center gap-1.5 cursor-pointer">
            <input v-model="schemaOpts.includeRoutines" type="checkbox" class="rounded" />
            <span>Functions</span>
          </label>
          <label class="inline-flex items-center gap-1.5 cursor-pointer">
            <input v-model="schemaOpts.includeTriggers" type="checkbox" class="rounded" />
            <span>Triggers</span>
          </label>
          <label class="inline-flex items-center gap-1.5 cursor-pointer">
            <input v-model="schemaOpts.ignoreCollation" type="checkbox" class="rounded" />
            <span>Ignore Collation</span>
          </label>
          <input
            v-model="schemaOpts.ignoreTablesCsv"
            type="text"
            placeholder="Ignore tables (comma-separated)..."
            class="w-56 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-0.5 font-mono"
          />
        </div>

        <div class="flex items-center gap-1.5">
          <input
            v-model="profileNameDraft"
            type="text"
            placeholder="Save compare profile..."
            class="rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-0.5"
          />
          <button
            type="button"
            class="px-2 py-0.5 rounded border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
            @click="saveProfileNow"
          >
            <Save class="w-3 h-3" />
            Save
          </button>
        </div>
      </div>

      <div v-else class="flex items-center gap-3 text-[11px]">
        <div class="flex items-center gap-1.5">
          <span class="text-slate-400">Key Column(s):</span>
          <input
            v-model="dataOpts.keyColumnsCsv"
            type="text"
            placeholder="Auto-detect key (else compares all columns)"
            class="w-48 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-0.5 font-mono"
          />
        </div>
        <label class="flex items-center gap-1 cursor-pointer">
          <input v-model="dataOpts.includeIdentical" type="checkbox" class="rounded" />
          <span class="text-slate-400">Show identical rows</span>
        </label>
        <div class="flex items-center gap-1.5 flex-1">
          <span class="text-slate-400">WHERE Filter:</span>
          <input
            v-model="dataOpts.whereFilter"
            type="text"
            placeholder="Optional SQL predicate, e.g. created_at >= '2026-01-01'"
            class="flex-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-0.5 font-mono"
          />
        </div>
        <div class="flex items-center gap-1.5">
          <span class="text-slate-400">Max Rows:</span>
          <input
            v-model.number="dataOpts.maxRows"
            type="number"
            min="10"
            max="50000"
            class="w-24 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-0.5 font-mono"
          />
        </div>
      </div>
    </div>

    <!-- Main Results Area -->
    <div class="flex-1 min-h-0 relative flex overflow-hidden">
      <!-- Prominent Loading Overlay -->
      <div
        v-if="comparing"
        class="absolute inset-0 z-30 bg-white/80 dark:bg-surface-950/80 backdrop-blur-xs flex items-center justify-center"
      >
        <div class="px-5 py-3.5 rounded-xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-xl flex items-center gap-3">
          <Loader2 class="w-5 h-5 animate-spin text-blue-500" />
          <div>
            <div class="font-semibold">
              {{ mode === 'schema' ? 'Comparing database schemas & DDL structures…' : 'Fetching rows & computing SHA-256 data diffs…' }}
            </div>
            <div v-if="activityStore.primaryElapsedLabel" class="font-mono text-[11px] text-blue-500">
              Elapsed: {{ activityStore.primaryElapsedLabel }}
            </div>
          </div>
        </div>
      </div>

      <!-- SCHEMA COMPARE RESULTS -->
      <template v-if="mode === 'schema'">
        <div v-if="!schemaResult" class="flex-1 flex items-center justify-center text-slate-400">
          Select Source & Target databases above, then click "Run Compare".
        </div>

        <div v-else class="flex-1 min-h-0 flex overflow-hidden">
          <!-- Left Object List -->
          <div class="w-80 border-r border-slate-200 dark:border-slate-800 flex flex-col shrink-0">
            <div class="p-2 border-b border-slate-200 dark:border-slate-800 flex flex-wrap gap-1 text-[10px]">
              <button
                v-for="f in [
                  { id: 'all', label: `All (${schemaResult.items.length})` },
                  { id: 'different', label: `Diff (${schemaResult.differentCount})` },
                  { id: 'only_in_source', label: `+Src (${schemaResult.onlyInSourceCount})` },
                  { id: 'only_in_target', label: `+Tgt (${schemaResult.onlyInTargetCount})` },
                  { id: 'same', label: `Same (${schemaResult.sameCount})` },
                ]"
                :key="f.id"
                type="button"
                class="px-2 py-0.5 rounded font-semibold"
                :class="statusFilter === f.id ? 'bg-blue-600 text-white' : 'bg-slate-200 dark:bg-slate-800 text-slate-500'"
                @click="statusFilter = f.id as typeof statusFilter"
              >
                {{ f.label }}
              </button>
            </div>

            <div class="p-2 border-b border-slate-200 dark:border-slate-800 bg-slate-50/70 dark:bg-surface-900/70 flex flex-wrap items-center gap-1 text-[10px]">
              <span class="text-slate-400 mr-1">{{ selectedSchemaCount }} sel:</span>
              <button
                type="button"
                :disabled="selectedSchemaCount === 0"
                class="px-2 py-0.5 rounded border border-emerald-500/40 text-emerald-600 dark:text-emerald-400 hover:bg-emerald-500/10 disabled:opacity-40 font-semibold"
                title="Stage selected objects: make Target (B) match Source (A)"
                @click="stageSelectedSchemaObjects('apply_a_to_b')"
              >
                Apply A → B
              </button>
              <button
                type="button"
                :disabled="selectedSchemaCount === 0"
                class="px-2 py-0.5 rounded border border-amber-500/40 text-amber-600 dark:text-amber-400 hover:bg-amber-500/10 disabled:opacity-40 font-semibold"
                title="Stage selected objects: make Source (A) match Target (B)"
                @click="stageSelectedSchemaObjects('apply_b_to_a')"
              >
                Apply B → A
              </button>
              <button
                type="button"
                :disabled="selectedSchemaCount === 0"
                class="px-1.5 py-0.5 rounded border border-slate-300 dark:border-slate-700 text-slate-400 hover:text-slate-200 disabled:opacity-40"
                @click="stageSelectedSchemaObjects('none')"
              >
                Clear
              </button>
            </div>

            <div class="flex-1 overflow-y-auto divide-y divide-slate-100 dark:divide-slate-800/70">
              <div
                v-for="it in filteredSchemaItems"
                :key="`${it.objectKind}::${it.objectName}`"
                class="px-3 py-2 flex items-center justify-between gap-2 cursor-pointer"
                :class="
                  selectedSchemaItem?.objectName === it.objectName &&
                  selectedSchemaItem?.objectKind === it.objectKind
                    ? 'bg-blue-500/15'
                    : 'hover:bg-slate-50 dark:hover:bg-surface-900'
                "
                @click="selectedSchemaItem = it"
              >
                <div class="flex items-center gap-2 min-w-0">
                  <input
                    v-if="it.status !== 'same' && it.status !== 'unsupported'"
                    v-model="checkedObjects[`${it.objectKind}::${it.objectName}`]"
                    type="checkbox"
                    class="rounded"
                    @click.stop
                  />
                  <div class="min-w-0">
                    <div class="font-mono font-semibold truncate">{{ it.objectName }}</div>
                    <div class="text-[10px] text-slate-400 uppercase">{{ it.objectKind }}</div>
                  </div>
                </div>

                <div class="flex items-center gap-1 shrink-0">
                  <span
                    v-if="stagedSchemaActions[`${it.objectKind}::${it.objectName}`] === 'apply_a_to_b'"
                    class="px-1.5 py-0.5 rounded bg-emerald-500/20 text-emerald-400 font-bold text-[9px]"
                  >
                    A→B
                  </span>
                  <span
                    v-else-if="stagedSchemaActions[`${it.objectKind}::${it.objectName}`] === 'apply_b_to_a'"
                    class="px-1.5 py-0.5 rounded bg-amber-500/20 text-amber-400 font-bold text-[9px]"
                  >
                    B→A
                  </span>
                  <AlertTriangle
                    v-if="it.hasDestructiveChange"
                    title="Includes DROP operation in sync"
                    class="w-3.5 h-3.5 text-amber-500"
                  />
                  <span
                    class="px-1.5 py-0.5 rounded font-bold uppercase text-[9px]"
                    :class="statusBadgeClass(it.status)"
                  >
                    {{ it.status.replaceAll('_', ' ') }}
                  </span>
                </div>
              </div>
            </div>
          </div>

          <!-- Right Side-by-Side Diff Viewer -->
          <div class="flex-1 overflow-y-auto p-4 space-y-4">
            <template v-if="selectedSchemaItem">
              <div class="space-y-1.5">
                <div class="flex items-center justify-between">
                  <h3 class="text-sm font-bold font-mono">
                    {{ selectedSchemaItem.objectKind.toUpperCase() }}: {{ selectedSchemaItem.objectName }}
                  </h3>
                  <span class="text-slate-400">Compared in {{ schemaResult.durationMs }} ms</span>
                </div>

                <ul
                  v-if="selectedSchemaItem.differences.length > 0"
                  class="p-3 rounded-xl border border-amber-500/30 bg-amber-500/5 list-disc pl-6 space-y-0.5 text-amber-600 dark:text-amber-300"
                >
                  <li v-for="(d, i) in selectedSchemaItem.differences" :key="i">{{ d }}</li>
                </ul>
                <div v-else class="p-3 rounded-xl bg-emerald-500/10 text-emerald-500 font-medium">
                  Object structure is identical in Source and Target.
                </div>
              </div>

              <!-- Side-by-Side DDL Diff Table -->
              <div
                v-if="selectedSchemaItem.sourceDdl || selectedSchemaItem.targetDdl"
                class="rounded-xl border border-slate-200 dark:border-slate-800 overflow-hidden"
              >
                <div class="grid grid-cols-2 bg-slate-100 dark:bg-surface-850 border-b border-slate-200 dark:border-slate-700 font-semibold text-[11px]">
                  <div class="px-3 py-1.5 text-emerald-600 dark:text-emerald-400 border-r border-slate-200 dark:border-slate-700">
                    Source DDL ({{ sourceDatabase }})
                  </div>
                  <div class="px-3 py-1.5 text-sky-600 dark:text-sky-400">
                    Target DDL ({{ targetDatabase }})
                  </div>
                </div>

                <div class="max-h-96 overflow-auto bg-slate-950 font-mono text-[11px] text-slate-200">
                  <div
                    v-for="row in ddlDiffLines"
                    :key="row.lineNo"
                    class="grid grid-cols-2 border-b border-slate-900/80"
                  >
                    <div
                      class="px-3 py-0.5 whitespace-pre-wrap break-all border-r border-slate-800"
                      :class="row.srcChanged ? 'bg-emerald-500/20 text-emerald-200' : ''"
                    >
                      <span class="text-slate-600 mr-2 select-none">{{ row.lineNo }}</span>{{ row.src }}
                    </div>
                    <div
                      class="px-3 py-0.5 whitespace-pre-wrap break-all"
                      :class="row.tgtChanged ? 'bg-rose-500/20 text-rose-200' : ''"
                    >
                      <span class="text-slate-600 mr-2 select-none">{{ row.lineNo }}</span>{{ row.tgt }}
                    </div>
                  </div>
                </div>
              </div>
            </template>
          </div>
        </div>
      </template>

      <!-- DATA COMPARE RESULTS -->
      <template v-else>
        <div v-if="!dataResult" class="flex-1 flex items-center justify-center text-slate-400">
          Choose Source & Target tables above, then click "Run Compare".
        </div>

        <div v-else class="flex-1 min-h-0 flex flex-col overflow-hidden">
          <!-- Summary Bar -->
          <div class="px-4 py-2 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between">
            <div class="flex items-center gap-4 font-mono">
              <span>Identical: <strong>{{ dataResult.sameCount }}</strong></span>
              <span class="text-emerald-500">Only in Source: <strong>{{ dataResult.onlyInSourceCount }}</strong></span>
              <span class="text-rose-500">Only in Target: <strong>{{ dataResult.onlyInTargetCount }}</strong></span>
              <span class="text-amber-500">Different Values: <strong>{{ dataResult.differentCount }}</strong></span>
            </div>
            <span class="text-slate-400">
              Key: <code>{{ dataResult.compareMode === 'full_row' ? 'All columns (no key found)' : dataResult.keyColumns.join(', ') }}</code> · {{ dataResult.durationMs }} ms
              <span v-if="dataResult.truncated" class="text-amber-500 ml-1">(Capped at max rows)</span>
            </span>
          </div>

          <div v-if="dataResult.notes.length" class="px-4 py-1.5 border-b border-sky-500/30 bg-sky-500/10 text-sky-400 text-[11px] space-y-0.5">
            <div v-for="(n, ni) in dataResult.notes" :key="ni">{{ n }}</div>
          </div>
          <div class="px-4 py-1.5 border-b border-slate-200 dark:border-slate-800 flex flex-wrap items-center justify-between gap-2 text-[11px]">
            <div class="flex items-center gap-1.5 flex-wrap">
              <button
                v-for="f in dataFilterChips"
                :key="f.id"
                class="px-2 py-0.5 rounded border"
                :class="dataFilter === f.id ? 'bg-brand-500/20 border-brand-500 text-brand-400' : 'border-slate-300 dark:border-slate-700 text-slate-400'"
                @click="dataFilter = f.id"
              >{{ f.label }} ({{ f.count }})</button>
            </div>

            <!-- Stage 1 Action Bar: Select rows -> Assign Action -> Stage 2 Execute -->
            <div class="flex items-center gap-1.5 flex-wrap">
              <span class="text-slate-400 font-mono text-[10px] mr-1">
                {{ selectedRowCount }} selected
              </span>
              <button
                type="button"
                :disabled="selectedRowCount === 0"
                class="px-2.5 py-1 rounded border border-emerald-500/40 text-emerald-600 dark:text-emerald-400 hover:bg-emerald-500/10 disabled:opacity-40 disabled:cursor-not-allowed font-semibold"
                title="Stage selected rows: make Target (B) match Source (A)"
                @click="stageSelectedRows('apply_a_to_b')"
              >
                Apply A → B
              </button>
              <button
                type="button"
                :disabled="selectedRowCount === 0"
                class="px-2.5 py-1 rounded border border-amber-500/40 text-amber-600 dark:text-amber-400 hover:bg-amber-500/10 disabled:opacity-40 disabled:cursor-not-allowed font-semibold"
                title="Stage selected rows: make Source (A) match Target (B)"
                @click="stageSelectedRows('apply_b_to_a')"
              >
                Apply B → A
              </button>
              <button
                type="button"
                :disabled="selectedRowCount === 0"
                class="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 text-slate-500 dark:text-slate-300 hover:bg-slate-200/50 dark:hover:bg-slate-800 disabled:opacity-40 disabled:cursor-not-allowed"
                title="Clear staged action from selected rows"
                @click="stageSelectedRows('none')"
              >
                Clear Action
              </button>
              <button
                v-if="totalStagedCount > 0"
                type="button"
                class="px-2 py-1 rounded border border-rose-500/40 text-rose-500 hover:bg-rose-500/10"
                title="Reset all staged actions"
                @click="clearAllStagedActions"
              >
                Reset All ({{ totalStagedCount }})
              </button>
            </div>
          </div>

          <div v-if="filteredDataRows.length === 0" class="flex-1 flex items-center justify-center text-emerald-500 font-semibold gap-2">
            <CheckCircle2 class="w-5 h-5" />
            No rows match this filter.
          </div>

          <div v-else class="flex-1 overflow-auto">
            <table class="w-full border-collapse font-mono text-[11px]">
              <thead class="sticky top-0 bg-slate-100 dark:bg-surface-850 border-b border-slate-200 dark:border-slate-700">
                <tr>
                  <th class="py-2 px-2.5 w-10 text-center" title="Check / Uncheck all visible syncable rows">
                    <input
                      type="checkbox"
                      class="rounded cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
                      :checked="allVisibleChecked"
                      :indeterminate.prop="someVisibleChecked"
                      :disabled="syncableVisibleRows.length === 0"
                      @change="toggleAllVisibleRows(($event.target as HTMLInputElement).checked)"
                    />
                  </th>
                  <th class="py-2 px-2.5 text-left whitespace-nowrap" title="A = Source, B = Target">Status (A/B)</th>
                  <th class="py-2 px-2.5 text-left whitespace-nowrap" title="Staged action (click pill to cycle)">Action</th>
                  <th
                    v-for="col in dataResult.columns"
                    :key="col"
                    class="py-2 px-3 text-left"
                  >
                    {{ col }}
                  </th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="[ri, rd] in filteredDataRows"
                  :key="ri"
                  class="border-b border-slate-100 dark:border-slate-800/70"
                  :class="{
                    'bg-emerald-500/5': rd.status === 'only_in_source',
                    'bg-rose-500/5': rd.status === 'only_in_target',
                  }"
                >
                  <td class="py-1.5 px-2.5 text-center">
                    <input v-if="rd.status !== 'same'" v-model="checkedRows[String(ri)]" type="checkbox" class="rounded cursor-pointer" />
                  </td>
                  <td class="py-1.5 px-2.5 whitespace-nowrap" :title="statusTooltip(rd.status)">
                    <div class="inline-flex items-center gap-1 select-none">
                      <span
                        class="inline-flex items-center justify-center w-5 h-5 rounded border font-bold text-[10px]"
                        :class="statusBoxClass(rd.status, 'a')"
                      >A</span>
                      <span
                        class="inline-flex items-center justify-center w-5 h-5 rounded border font-bold text-[10px]"
                        :class="statusBoxClass(rd.status, 'b')"
                      >B</span>
                    </div>
                  </td>
                  <td class="py-1.5 px-2.5 whitespace-nowrap">
                    <button
                      v-if="rd.status !== 'same'"
                      type="button"
                      class="px-2 py-0.5 rounded border text-[10px] font-semibold transition cursor-pointer"
                      :class="
                        stagedRowActions[String(ri)] === 'apply_a_to_b'
                          ? 'bg-emerald-500/20 border-emerald-500/60 text-emerald-500 dark:text-emerald-400'
                          : stagedRowActions[String(ri)] === 'apply_b_to_a'
                            ? 'bg-amber-500/20 border-amber-500/60 text-amber-600 dark:text-amber-400'
                            : 'border-dashed border-slate-400/50 text-slate-400 hover:border-slate-300'
                      "
                      title="Click to cycle staged action (None → Apply A → B → Apply B → A)"
                      @click="cycleRowAction(ri)"
                    >
                      {{ rowActionLabel(stagedRowActions[String(ri)], rd.status) }}
                    </button>
                    <span v-else class="text-slate-500">—</span>
                  </td>
                  <td
                    v-for="(col, cIdx) in dataResult.columns"
                    :key="col"
                    class="py-1.5 px-3 max-w-xs truncate"
                    :class="rd.changedColumns.includes(col) ? 'bg-amber-500/20 font-semibold' : ''"
                  >
                    <template v-if="rd.status === 'different' && rd.changedColumns.includes(col)">
                      <span class="text-emerald-500">{{ rd.sourceRow?.[cIdx] ?? 'NULL' }}</span>
                      <ArrowRight class="w-3 h-3 inline mx-1 text-slate-400" />
                      <span class="text-rose-400">{{ rd.targetRow?.[cIdx] ?? 'NULL' }}</span>
                    </template>
                    <template v-else>
                      {{ (rd.sourceRow ?? rd.targetRow)?.[cIdx] ?? 'NULL' }}
                    </template>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
      </template>
    </div>

    <!-- Synchronization SQL Review & Mandatory Approval Modal (Spec Section 11.3) -->
    <div
      v-if="syncModalOpen"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 backdrop-blur-xs p-4"
    >
      <div class="w-full max-w-3xl rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 p-5 space-y-4 shadow-2xl max-h-[90vh] flex flex-col">
        <div class="flex items-center justify-between">
          <h3 class="text-sm font-bold flex items-center gap-2">
            <Code2 class="w-4 h-4 text-blue-500" />
            Staged Changes — SQL Review & Approval
          </h3>
          <div class="flex items-center gap-1.5 text-[11px] font-bold">
            <span
              v-if="stagedStatementsToB.length > 0"
              class="px-2.5 py-0.5 rounded-full bg-emerald-500/15 text-emerald-500"
            >
              A → B ({{ stagedStatementsToB.length }})
            </span>
            <span
              v-if="stagedStatementsToA.length > 0"
              class="px-2.5 py-0.5 rounded-full bg-amber-500/15 text-amber-500"
            >
              B → A ({{ stagedStatementsToA.length }})
            </span>
          </div>
        </div>

        <!-- Target Identification & Backup Reminder -->
        <div class="space-y-2">
          <div
            v-if="stagedStatementsToB.length > 0"
            class="p-2.5 rounded-lg border border-emerald-500/30 bg-slate-50 dark:bg-surface-850 flex items-center justify-between gap-3"
          >
            <div>
              <div class="text-slate-400 text-[11px]">Apply to Target (B) — {{ stagedStatementsToB.length }} statement(s):</div>
              <div class="font-semibold">
                {{ targetSummary.connectionName }} · <code class="text-sky-500">{{ targetSummary.database }}</code>
              </div>
            </div>

            <button
              type="button"
              class="px-3 py-1.5 rounded-lg border border-amber-500/40 text-amber-600 dark:text-amber-400 hover:bg-amber-500/10 font-semibold inline-flex items-center gap-1.5 shrink-0"
              @click="backupSideBeforeSync('B')"
            >
              <Archive class="w-3.5 h-3.5" />
              Backup B First
            </button>
          </div>

          <div
            v-if="stagedStatementsToA.length > 0"
            class="p-2.5 rounded-lg border border-amber-500/30 bg-slate-50 dark:bg-surface-850 flex items-center justify-between gap-3"
          >
            <div>
              <div class="text-slate-400 text-[11px]">Apply to Source (A) — {{ stagedStatementsToA.length }} statement(s):</div>
              <div class="font-semibold">
                {{ sourceSummary.connectionName }} · <code class="text-sky-500">{{ sourceSummary.database }}</code>
              </div>
            </div>

            <button
              type="button"
              class="px-3 py-1.5 rounded-lg border border-amber-500/40 text-amber-600 dark:text-amber-400 hover:bg-amber-500/10 font-semibold inline-flex items-center gap-1.5 shrink-0"
              @click="backupSideBeforeSync('A')"
            >
              <Archive class="w-3.5 h-3.5" />
              Backup A First
            </button>
          </div>
        </div>

        <div
          v-if="compareMismatchWarnings.length > 0"
          class="p-2.5 rounded-lg border border-amber-500/40 bg-amber-500/10 text-amber-600 dark:text-amber-300 flex items-start gap-2 font-semibold"
        >
          <AlertTriangle class="w-4 h-4 shrink-0 mt-0.5 text-amber-500" />
          <div>
            <div>Perhatian: Database atau Table antara Source dan Target berbeda:</div>
            <ul class="list-disc pl-4 font-normal mt-0.5">
              <li v-for="(w, wi) in compareMismatchWarnings" :key="wi">{{ w }}</li>
            </ul>
          </div>
        </div>

        <div
          v-if="syncHasDestructive"
          class="p-2.5 rounded-lg border border-rose-500/40 bg-rose-500/10 text-rose-500 flex items-center gap-2 font-semibold"
        >
          <AlertTriangle class="w-4 h-4 shrink-0" />
          Warning: This synchronization script contains DROP or DELETE operations!
        </div>

        <pre class="p-3.5 rounded-xl bg-slate-950 text-emerald-300 font-mono text-[11px] overflow-auto flex-1 min-h-[160px]">{{ combinedSyncScript() }}</pre>

        <div v-if="syncExecLogs.length > 0" class="p-3 rounded-lg border border-slate-200 dark:border-slate-700 max-h-36 overflow-auto font-mono text-[11px] space-y-1">
          <div
            v-for="(l, li) in syncExecLogs"
            :key="li"
            :class="l.success ? 'text-emerald-500' : 'text-rose-500'"
          >
            [{{ l.side }} #{{ l.index }}] {{ l.success ? 'OK' : 'ERR' }} — {{ l.message }}
          </div>
        </div>

        <div class="flex items-center justify-between gap-4 pt-1">
          <div class="space-y-1">
            <label class="flex items-center gap-2 cursor-pointer">
              <input v-model="syncUseTx" type="checkbox" class="rounded" />
              <span>Execute inside a Transaction (rollback on error if supported)</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer font-semibold text-blue-600 dark:text-blue-400">
              <input v-model="syncApproved" type="checkbox" class="rounded" />
              <span>I have reviewed the generated SQL and approve executing all {{ totalStagedCount }} staged change(s)</span>
            </label>
          </div>

          <div class="flex items-center gap-2 shrink-0">
            <button
              type="button"
              class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
              @click="saveSyncScriptFile"
            >
              <Download class="w-3.5 h-3.5" />
              Save .sql
            </button>
            <button
              type="button"
              class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700"
              @click="openSyncInSqlEditor"
            >
              Open in Editor
            </button>
            <button
              type="button"
              class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700"
              @click="syncModalOpen = false"
            >
              Close
            </button>
            <button
              type="button"
              :disabled="syncing || totalStagedCount === 0"
              class="px-4 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1.5"
              @click="executeSyncNow"
            >
              <Loader2 v-if="syncing" class="w-3.5 h-3.5 animate-spin" />
              <Check v-else class="w-3.5 h-3.5" />
              {{ syncing ? 'Executing…' : 'Execute All Changes' }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- Mismatch Confirmation Warning Modal before running compare -->
    <div
      v-if="mismatchWarningOpen"
      class="fixed inset-0 z-50 bg-black/60 backdrop-blur-xs flex items-center justify-center p-4"
    >
      <div class="w-full max-w-md rounded-2xl border border-amber-500/40 bg-white dark:bg-surface-900 shadow-2xl p-5 space-y-4">
        <div class="flex items-start gap-3">
          <div class="p-2 rounded-full bg-amber-500/15 text-amber-500 shrink-0">
            <AlertTriangle class="w-5 h-5" />
          </div>
          <div class="space-y-1">
            <h3 class="font-bold text-sm text-slate-900 dark:text-white">
              Konfirmasi Compare Berbeda
            </h3>
            <p class="text-slate-600 dark:text-slate-300 text-xs">
              Source dan Target yang akan di-compare memiliki nama Database atau Table yang berbeda:
            </p>
            <ul class="list-disc pl-4 text-xs text-amber-600 dark:text-amber-300 space-y-0.5 pt-1">
              <li v-for="(w, wi) in compareMismatchWarnings" :key="wi">{{ w }}</li>
            </ul>
          </div>
        </div>
        <div class="flex items-center justify-end gap-2 pt-1">
          <button
            type="button"
            class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800"
            @click="mismatchWarningOpen = false"
          >
            Batal
          </button>
          <button
            type="button"
            class="px-4 py-1.5 rounded-lg bg-amber-600 hover:bg-amber-500 text-white font-semibold inline-flex items-center gap-1.5"
            @click="confirmAndExecuteComparison"
          >
            <Play class="w-3.5 h-3.5" />
            Tetap Jalankan Compare
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
