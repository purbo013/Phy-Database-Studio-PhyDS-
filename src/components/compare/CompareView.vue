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
  SyncExecutionResult,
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
const schemaResult = ref<SchemaCompareResult | null>(null);
const statusFilter = ref<'all' | CompareStatus>('all');
const selectedSchemaItem = ref<SchemaDiffItem | null>(null);
const checkedObjects = reactive<Record<string, boolean>>({});

const dataResult = ref<DataCompareResult | null>(null);
const checkedRows = reactive<Record<string, boolean>>({});

// Synchronization modal
const syncDirection = ref<'s2t' | 't2s'>('s2t');
const syncModalOpen = ref(false);
const syncUseTx = ref(true);
const syncApproved = ref(false);
const syncExecResult = ref<SyncExecutionResult | null>(null);

// Saved Compare Profiles
const profiles = ref<CompareProfile[]>([]);
const profileNameDraft = ref('');

const sourceDatabases = computed(() => {
  if (!sourceSessionId.value) return [];
  return connStore.explorerCache[sourceSessionId.value]?.databases ?? [];
});

const targetDatabases = computed(() => {
  if (!targetSessionId.value) return [];
  return connStore.explorerCache[targetSessionId.value]?.databases ?? [];
});

const sourceTables = computed(() => {
  if (!sourceSessionId.value) return [];
  return connStore.getKnownIdentifiers(sourceSessionId.value).tables;
});

const targetTables = computed(() => {
  if (!targetSessionId.value) return [];
  return connStore.getKnownIdentifiers(targetSessionId.value).tables;
});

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
  if (sid && db) {
    await connStore.loadObjects(sid, db, sourceSchema.value || db);
  }
});

watch([targetSessionId, targetDatabase], async ([sid, db]) => {
  if (sid && db) {
    await connStore.loadObjects(sid, db, targetSchema.value || db);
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

  comparing.value = true;
  syncExecResult.value = null;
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
      res.items.forEach((it) => {
        if (it.status !== 'same' && it.status !== 'unsupported') {
          checkedObjects[`${it.objectKind}::${it.objectName}`] = true;
        }
      });
      selectedSchemaItem.value =
        res.items.find((i) => i.status !== 'same') ?? res.items[0] ?? null;
    } else {
      if (!sourceTable.value.trim() || !targetTable.value.trim()) {
        toasts.push({
          kind: 'warning',
          title: 'Select both Source Table and Target Table for Data Compare',
        });
        return;
      }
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
      dataFilter.value = 'all';
      res.rowDiffs.forEach((rd, i) => {
        checkedRows[String(i)] = rd.status !== 'same';
      });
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

const generatedSyncStatements = computed<string[]>(() => {
  const out: string[] = [];
  if (mode.value === 'schema' && schemaResult.value) {
    for (const item of schemaResult.value.items) {
      if (!checkedObjects[`${item.objectKind}::${item.objectName}`]) continue;
      const stmts =
        syncDirection.value === 's2t'
          ? item.syncSqlSourceToTarget
          : item.syncSqlTargetToSource;
      out.push(...stmts);
    }
  } else if (mode.value === 'data' && dataResult.value) {
    for (const [i, rd] of dataResult.value.rowDiffs.entries()) {
      if (rd.status === 'same' || !checkedRows[String(i)]) continue;
      out.push(
        syncDirection.value === 's2t'
          ? rd.syncSqlSourceToTarget
          : rd.syncSqlTargetToSource,
      );
    }
  }
  return out;
});

const syncHasDestructive = computed(() =>
  generatedSyncStatements.value.some((s) => /\b(DROP|DELETE|TRUNCATE)\b/i.test(s)),
);

const syncTargetSummary = computed(() => {
  const sid = syncDirection.value === 's2t' ? targetSessionId.value : sourceSessionId.value;
  const db = syncDirection.value === 's2t' ? targetDatabase.value : sourceDatabase.value;
  const sess = connStore.sessions.find((s) => s.sessionId === sid);
  return {
    sessionId: sid,
    connectionName: sess?.profileName ?? 'Unknown Connection',
    database: db || 'default',
  };
});

function openSyncGenerator(dir: 's2t' | 't2s') {
  syncDirection.value = dir;
  syncApproved.value = false;
  syncExecResult.value = null;
  if (generatedSyncStatements.value.length === 0) {
    toasts.push({
      kind: 'info',
      title: 'Select at least one differing object/row to generate synchronization SQL',
    });
    return;
  }
  syncModalOpen.value = true;
}

async function saveSyncScriptFile() {
  const script = generatedSyncStatements.value.join('\n\n');
  const saved = await saveTextContentDialog({
    defaultFileName: `sync_${syncTargetSummary.value.database}.sql`,
    extension: 'sql',
    content: script,
  });
  if (saved) {
    toasts.push({ kind: 'success', title: 'Synchronization SQL saved', detail: saved });
  }
}

function openSyncInSqlEditor() {
  workspaceStore.newSqlTab({
    title: `Sync → ${syncTargetSummary.value.database}`,
    sql: generatedSyncStatements.value.join('\n\n'),
    sessionId: syncTargetSummary.value.sessionId,
    database: syncTargetSummary.value.database,
  });
  syncModalOpen.value = false;
}

function backupTargetBeforeSync() {
  const target = syncTargetSummary.value;
  workspaceStore.openBackupTab(target.sessionId, target.connectionName, target.database);
  syncModalOpen.value = false;
}

async function executeSyncNow() {
  if (!syncApproved.value) {
    toasts.push({
      kind: 'warning',
      title: 'Please check the approval confirmation box before executing synchronization',
    });
    return;
  }
  syncing.value = true;
  try {
    const res = await backendApi.executeSyncSql({
      targetSessionId: syncTargetSummary.value.sessionId,
      targetDatabase: syncTargetSummary.value.database || null,
      statements: generatedSyncStatements.value,
      useTransaction: syncUseTx.value,
      confirmedApproval: true,
    });
    syncExecResult.value = res;
    toasts.push({
      kind: res.succeeded ? 'success' : 'error',
      title: res.succeeded
        ? `Synchronized ${res.statementsExecuted} statement(s) in ${res.durationMs} ms`
        : 'Synchronization encountered an error (rolled back if transactional)',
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
          v-if="schemaResult || dataResult"
          type="button"
          class="px-3 py-1.5 rounded-lg border border-emerald-500/40 text-emerald-600 dark:text-emerald-400 hover:bg-emerald-500/10 font-semibold inline-flex items-center gap-1"
          @click="openSyncGenerator('s2t')"
        >
          Sync Source → Target
        </button>
        <button
          v-if="schemaResult || dataResult"
          type="button"
          class="px-3 py-1.5 rounded-lg border border-amber-500/40 text-amber-600 dark:text-amber-400 hover:bg-amber-500/10 font-semibold inline-flex items-center gap-1"
          @click="openSyncGenerator('t2s')"
        >
          Sync Target → Source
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
        <div class="col-span-5 p-2.5 rounded-xl border border-emerald-500/30 bg-emerald-500/5 grid grid-cols-3 gap-2">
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
          <div v-else>
            <label class="block text-[10px] font-bold uppercase text-emerald-500 mb-0.5">Schema (Optional)</label>
            <input
              v-model="sourceSchema"
              type="text"
              placeholder="public"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono"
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
        <div class="col-span-5 p-2.5 rounded-xl border border-sky-500/30 bg-sky-500/5 grid grid-cols-3 gap-2">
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
          <div v-else>
            <label class="block text-[10px] font-bold uppercase text-sky-500 mb-0.5">Schema (Optional)</label>
            <input
              v-model="targetSchema"
              type="text"
              placeholder="public"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono"
            />
          </div>
        </div>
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
          <div class="px-4 py-1.5 border-b border-slate-200 dark:border-slate-800 flex items-center gap-1.5 text-[11px]">
            <button
              v-for="f in dataFilterChips"
              :key="f.id"
              class="px-2 py-0.5 rounded border"
              :class="dataFilter === f.id ? 'bg-brand-500/20 border-brand-500 text-brand-400' : 'border-slate-300 dark:border-slate-700 text-slate-400'"
              @click="dataFilter = f.id"
            >{{ f.label }} ({{ f.count }})</button>
          </div>

          <div v-if="filteredDataRows.length === 0" class="flex-1 flex items-center justify-center text-emerald-500 font-semibold gap-2">
            <CheckCircle2 class="w-5 h-5" />
            No rows match this filter.
          </div>

          <div v-else class="flex-1 overflow-auto">
            <table class="w-full border-collapse font-mono text-[11px]">
              <thead class="sticky top-0 bg-slate-100 dark:bg-surface-850 border-b border-slate-200 dark:border-slate-700">
                <tr>
                  <th class="py-2 px-2.5 w-8">Sync</th>
                  <th class="py-2 px-2.5 text-left">Status</th>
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
                    'opacity-60': rd.status === 'same',
                  }"
                >
                  <td class="py-1.5 px-2.5 text-center">
                    <input v-if="rd.status !== 'same'" v-model="checkedRows[String(ri)]" type="checkbox" class="rounded" />
                  </td>
                  <td class="py-1.5 px-2.5 whitespace-nowrap">
                    <span class="px-1.5 py-0.5 rounded font-bold uppercase text-[9px]" :class="statusBadgeClass(rd.status)">
                      {{ rd.status.replaceAll('_', ' ') }}
                    </span>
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
            Synchronization SQL Review & Approval
          </h3>
          <span class="px-2.5 py-0.5 rounded-full bg-blue-500/15 text-blue-500 font-bold text-[11px]">
            {{ syncDirection === 's2t' ? 'SOURCE → TARGET' : 'TARGET → SOURCE' }}
          </span>
        </div>

        <!-- Target Identification & Backup Reminder -->
        <div class="p-3 rounded-lg border border-slate-200 dark:border-slate-700 bg-slate-50 dark:bg-surface-850 flex items-center justify-between gap-3">
          <div>
            <div class="text-slate-400 text-[11px]">Changes will be applied to:</div>
            <div class="font-semibold">
              {{ syncTargetSummary.connectionName }} · <code class="text-sky-500">{{ syncTargetSummary.database }}</code>
            </div>
          </div>

          <button
            type="button"
            class="px-3 py-1.5 rounded-lg border border-amber-500/40 text-amber-600 dark:text-amber-400 hover:bg-amber-500/10 font-semibold inline-flex items-center gap-1.5 shrink-0"
            @click="backupTargetBeforeSync"
          >
            <Archive class="w-3.5 h-3.5" />
            Backup Target First
          </button>
        </div>

        <div
          v-if="syncHasDestructive"
          class="p-2.5 rounded-lg border border-rose-500/40 bg-rose-500/10 text-rose-500 flex items-center gap-2 font-semibold"
        >
          <AlertTriangle class="w-4 h-4 shrink-0" />
          Warning: This synchronization script contains DROP or DELETE operations!
        </div>

        <pre class="p-3.5 rounded-xl bg-slate-950 text-emerald-300 font-mono text-[11px] overflow-auto flex-1 min-h-[160px]">{{ generatedSyncStatements.join('\n\n') }}</pre>

        <div v-if="syncExecResult" class="p-3 rounded-lg border border-slate-200 dark:border-slate-700 max-h-36 overflow-auto font-mono text-[11px] space-y-1">
          <div
            v-for="l in syncExecResult.logs"
            :key="l.index"
            :class="l.success ? 'text-emerald-500' : 'text-rose-500'"
          >
            [#{{ l.index }}] {{ l.success ? 'OK' : 'ERR' }} — {{ l.message }}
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
              <span>I have reviewed the generated SQL and approve applying it to {{ syncTargetSummary.database }}</span>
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
              :disabled="syncing"
              class="px-4 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1.5"
              @click="executeSyncNow"
            >
              <Loader2 v-if="syncing" class="w-3.5 h-3.5 animate-spin" />
              <Check v-else class="w-3.5 h-3.5" />
              {{ syncing ? 'Synchronizing…' : 'Execute Sync' }}
            </button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
