<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import {
  AlertTriangle,
  ArrowLeftRight,
  ArrowRight,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Loader2,
  Play,
  Search,
  Square,
  XCircle,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import type {
  DataTransferMode,
  DataTransferResult,
  TableTransferPlan,
  TransferPreviewResult,
  WorkspaceTab,
} from '@/types/database';

defineProps<{ tab: WorkspaceTab }>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const toasts = useToastStore();

const sourceSessionId = ref('');
const sourceDatabase = ref('');
const sourceSchema = ref('');
const targetSessionId = ref('');
const targetDatabase = ref('');
const targetSchema = ref('');

const tableNames = ref<string[]>([]);
const loadingTables = ref(false);
const tableFilter = ref('');
const selected = reactive<Record<string, boolean>>({});

const opts = reactive({
  mode: 'schema_and_data' as DataTransferMode,
  createTargetIfMissing: true,
  dropTargetFirst: false,
  truncateTargetFirst: false,
  batchSize: 1000,
  continueOnError: true,
});
const destructiveConfirmed = ref(false);

const analyzing = ref(false);
const running = ref(false);
const preview = ref<TransferPreviewResult | null>(null);
const result = ref<DataTransferResult | null>(null);
const currentJobId = ref<string | null>(null);
const expanded = reactive<Record<string, boolean>>({});
// overrides[table][column] = custom target type
const overrides = reactive<Record<string, Record<string, string>>>({});

const sourceSession = computed(() =>
  connStore.sessions.find((s) => s.sessionId === sourceSessionId.value),
);
const targetSession = computed(() =>
  connStore.sessions.find((s) => s.sessionId === targetSessionId.value),
);

const sourceDatabases = computed(
  () => connStore.explorerCache[sourceSessionId.value]?.databases ?? [],
);
const targetDatabases = computed(
  () => connStore.explorerCache[targetSessionId.value]?.databases ?? [],
);

const filteredTables = computed(() => {
  const q = tableFilter.value.trim().toLowerCase();
  return q ? tableNames.value.filter((t) => t.toLowerCase().includes(q)) : tableNames.value;
});
const selectedTables = computed(() => tableNames.value.filter((t) => selected[t]));

const isDestructive = computed(() => opts.dropTargetFirst || opts.truncateTargetFirst);
const targetReadOnly = computed(() => targetSession.value?.server.readOnly ?? false);
const isBusy = computed(() => analyzing.value || running.value || loadingTables.value);

function defaultSchema(sessionId: string): string {
  const s = connStore.sessions.find((x) => x.sessionId === sessionId);
  if (!s || !s.capabilities.supportsSchemas) return '';
  return s.server.engine === 'mssql' ? 'dbo' : 'public';
}

onMounted(async () => {
  const s1 = connStore.activeSessionId ?? connStore.sessions[0]?.sessionId ?? '';
  const s2 = connStore.sessions.find((s) => s.sessionId !== s1)?.sessionId ?? s1;
  sourceSessionId.value = s1;
  targetSessionId.value = s2;
  sourceSchema.value = defaultSchema(s1);
  targetSchema.value = defaultSchema(s2);
  if (s1) {
    await connStore.loadDatabases(s1);
    sourceDatabase.value =
      connStore.activeDatabase ?? connStore.explorerCache[s1]?.databases[0]?.name ?? '';
  }
  if (s2) {
    await connStore.loadDatabases(s2);
    const dbs = connStore.explorerCache[s2]?.databases ?? [];
    targetDatabase.value =
      s1 === s2
        ? (dbs.find((d) => d.name !== sourceDatabase.value)?.name ?? dbs[0]?.name ?? '')
        : (dbs[0]?.name ?? '');
  }
});

watch(sourceSessionId, async (sid) => {
  sourceSchema.value = defaultSchema(sid);
  if (sid) {
    await connStore.loadDatabases(sid);
    sourceDatabase.value = connStore.explorerCache[sid]?.databases[0]?.name ?? '';
  }
});
watch(targetSessionId, async (sid) => {
  targetSchema.value = defaultSchema(sid);
  if (sid) {
    await connStore.loadDatabases(sid);
    targetDatabase.value = connStore.explorerCache[sid]?.databases[0]?.name ?? '';
  }
});

async function loadSourceTables() {
  if (!sourceSessionId.value) return;
  loadingTables.value = true;
  preview.value = null;
  result.value = null;
  try {
    const objs = await backendApi.listSchemaObjects(
      sourceSessionId.value,
      sourceDatabase.value || null,
      sourceSchema.value || null,
    );
    tableNames.value = objs.tables.map((t) => t.name);
    Object.keys(selected).forEach((k) => delete selected[k]);
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loadingTables.value = false;
  }
}

watch([sourceSessionId, sourceDatabase, sourceSchema], () => {
  void loadSourceTables();
});

function selectAllVisible(on: boolean) {
  filteredTables.value.forEach((t) => (selected[t] = on));
}

function swap() {
  const a = [sourceSessionId.value, sourceDatabase.value, sourceSchema.value];
  sourceSessionId.value = targetSessionId.value;
  sourceDatabase.value = targetDatabase.value;
  sourceSchema.value = targetSchema.value;
  targetSessionId.value = a[0];
  targetDatabase.value = a[1];
  targetSchema.value = a[2];
}

async function analyze() {
  if (selectedTables.value.length === 0) {
    toasts.push({ kind: 'warning', title: 'Select at least one table first' });
    return;
  }
  analyzing.value = true;
  result.value = null;
  try {
    preview.value = await backendApi.previewDataTransfer({
      sourceSessionId: sourceSessionId.value,
      sourceDatabase: sourceDatabase.value || null,
      sourceSchema: sourceSchema.value || null,
      tables: selectedTables.value,
      targetSessionId: targetSessionId.value,
      targetDatabase: targetDatabase.value || null,
      targetSchema: targetSchema.value || null,
    });
    Object.keys(overrides).forEach((k) => delete overrides[k]);
    preview.value.plans.forEach((p) => {
      expanded[p.sourceTable] = p.warnings.length > 0;
    });
  } catch (e) {
    preview.value = null;
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    analyzing.value = false;
  }
}

function setOverride(plan: TableTransferPlan, column: string, original: string, value: string) {
  const v = value.trim();
  const bucket = (overrides[plan.sourceTable] ??= {});
  if (!v || v === original) delete bucket[column];
  else bucket[column] = v;
}

async function startTransfer() {
  if (!preview.value) return;
  if (isDestructive.value && !destructiveConfirmed.value) {
    toasts.push({ kind: 'warning', title: 'Confirm the destructive options first' });
    return;
  }
  const jobId = crypto.randomUUID();
  currentJobId.value = jobId;
  running.value = true;
  result.value = null;
  try {
    result.value = await backendApi.executeDataTransfer({
      jobId,
      sourceSessionId: sourceSessionId.value,
      sourceDatabase: sourceDatabase.value || null,
      sourceSchema: sourceSchema.value || null,
      targetSessionId: targetSessionId.value,
      targetDatabase: targetDatabase.value || null,
      targetSchema: targetSchema.value || null,
      tables: preview.value.plans.map((p) => ({
        sourceTable: p.sourceTable,
        targetTable: p.targetTable,
        columnOverrides: { ...(overrides[p.sourceTable] ?? {}) },
      })),
      mode: opts.mode,
      createTargetIfMissing: opts.createTargetIfMissing,
      dropTargetFirst: opts.dropTargetFirst,
      truncateTargetFirst: opts.truncateTargetFirst,
      batchSize: opts.batchSize,
      continueOnError: opts.continueOnError,
      confirmedDestructive: destructiveConfirmed.value,
    });
    const r = result.value;
    toasts.push({
      kind: r.cancelled ? 'warning' : r.tablesFailed === 0 ? 'success' : 'warning',
      title: r.cancelled
        ? 'Transfer cancelled'
        : `Transfer finished: ${r.totalRowsTransferred.toLocaleString()} row(s)`,
    });
    if (targetSessionId.value && targetDatabase.value) {
      await connStore.loadObjects(
        targetSessionId.value,
        targetDatabase.value,
        targetSchema.value || targetDatabase.value,
        true,
      );
    }
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    running.value = false;
    currentJobId.value = null;
  }
}

async function cancelTransfer() {
  if (!currentJobId.value) return;
  try {
    await backendApi.cancelDataTransfer(currentJobId.value);
    toasts.push({ kind: 'info', title: 'Cancelling after the current batch…' });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  }
}

function statusClass(s: string) {
  switch (s) {
    case 'succeeded':
      return 'bg-emerald-500/15 text-emerald-500';
    case 'partial':
      return 'bg-amber-500/15 text-amber-500';
    case 'cancelled':
      return 'bg-slate-500/20 text-slate-400';
    default:
      return 'bg-rose-500/15 text-rose-500';
  }
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-950 text-xs relative">
    <IndeterminateBar :active="isBusy" />

    <!-- Header -->
    <div class="px-4 py-2.5 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between select-none">
      <span class="inline-flex items-center gap-1.5 font-bold text-sm">
        <ArrowLeftRight class="w-4 h-4 text-blue-500" />
        Cross-Engine Data Transfer
      </span>
      <div class="flex items-center gap-2">
        <button
          type="button"
          class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1.5 font-semibold disabled:opacity-50"
          :disabled="isBusy || selectedTables.length === 0"
          @click="analyze"
        >
          <Loader2 v-if="analyzing" class="w-3.5 h-3.5 animate-spin" />
          <Search v-else class="w-3.5 h-3.5" />
          Analyze &amp; Preview Mapping
        </button>
        <button
          v-if="!running"
          type="button"
          class="px-3 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 text-white inline-flex items-center gap-1.5 font-semibold disabled:opacity-50"
          :disabled="isBusy || !preview || targetReadOnly || (isDestructive && !destructiveConfirmed)"
          :title="targetReadOnly ? 'Target connection is Read-Only' : ''"
          @click="startTransfer"
        >
          <Play class="w-3.5 h-3.5" />
          Start Transfer
        </button>
        <button
          v-else
          type="button"
          class="px-3 py-1.5 rounded-lg bg-rose-600 hover:bg-rose-500 text-white inline-flex items-center gap-1.5 font-semibold"
          @click="cancelTransfer"
        >
          <Square class="w-3.5 h-3.5" />
          Cancel
        </button>
      </div>
    </div>

    <!-- Source / Target selectors -->
    <div class="px-4 py-3 border-b border-slate-200 dark:border-slate-800 grid grid-cols-12 gap-3 items-end">
      <div class="col-span-5 p-2.5 rounded-xl border border-emerald-500/30 bg-emerald-500/5 grid grid-cols-3 gap-2">
        <div>
          <label class="block text-[10px] font-bold uppercase text-emerald-500 mb-0.5">Source</label>
          <select v-model="sourceSessionId" class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1">
            <option v-for="s in connStore.sessions" :key="s.sessionId" :value="s.sessionId">
              {{ s.profileName }} ({{ s.server.engine }})
            </option>
          </select>
        </div>
        <div>
          <label class="block text-[10px] font-bold uppercase text-emerald-500 mb-0.5">Database</label>
          <select v-model="sourceDatabase" class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono">
            <option v-for="d in sourceDatabases" :key="d.name" :value="d.name">{{ d.name }}</option>
          </select>
        </div>
        <div>
          <label class="block text-[10px] font-bold uppercase text-emerald-500 mb-0.5">Schema</label>
          <input v-model="sourceSchema" type="text" class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono" />
        </div>
      </div>

      <div class="col-span-2 flex flex-col items-center gap-1">
        <button type="button" title="Swap Source & Target" class="p-2 rounded-full border border-slate-300 dark:border-slate-700 hover:bg-slate-200 dark:hover:bg-slate-800" @click="swap">
          <ArrowRight class="w-4 h-4 text-blue-500" />
        </button>
        <span v-if="sourceSession && targetSession" class="font-mono text-[10px] text-slate-400">
          {{ sourceSession.server.engine }} → {{ targetSession.server.engine }}
        </span>
      </div>

      <div class="col-span-5 p-2.5 rounded-xl border border-sky-500/30 bg-sky-500/5 grid grid-cols-3 gap-2">
        <div>
          <label class="block text-[10px] font-bold uppercase text-sky-500 mb-0.5">Target</label>
          <select v-model="targetSessionId" class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1">
            <option v-for="s in connStore.sessions" :key="s.sessionId" :value="s.sessionId">
              {{ s.profileName }} ({{ s.server.engine }})
            </option>
          </select>
        </div>
        <div>
          <label class="block text-[10px] font-bold uppercase text-sky-500 mb-0.5">Database</label>
          <select v-model="targetDatabase" class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono">
            <option v-for="d in targetDatabases" :key="d.name" :value="d.name">{{ d.name }}</option>
          </select>
        </div>
        <div>
          <label class="block text-[10px] font-bold uppercase text-sky-500 mb-0.5">Schema</label>
          <input v-model="targetSchema" type="text" class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 font-mono" />
        </div>
      </div>
    </div>

    <div v-if="connStore.sessions.length === 0" class="flex-1 flex items-center justify-center text-slate-400">
      Connect to at least one database to start a transfer.
    </div>

    <div v-else class="flex-1 min-h-0 flex overflow-hidden relative">
      <!-- Running overlay -->
      <div v-if="running" class="absolute inset-0 z-30 bg-white/80 dark:bg-surface-950/80 backdrop-blur-xs flex items-center justify-center">
        <div class="px-5 py-3.5 rounded-xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-xl flex items-center gap-3">
          <Loader2 class="w-5 h-5 animate-spin text-blue-500" />
          <div>
            <div class="font-semibold">Transferring data in batches…</div>
            <div v-if="activityStore.primaryElapsedLabel" class="font-mono text-[11px] text-blue-500">
              Elapsed: {{ activityStore.primaryElapsedLabel }}
            </div>
            <div class="text-slate-400">Use Cancel to stop after the current batch.</div>
          </div>
        </div>
      </div>

      <!-- Left: tables + options -->
      <div class="w-80 shrink-0 border-r border-slate-200 dark:border-slate-800 flex flex-col">
        <div class="p-2 border-b border-slate-200 dark:border-slate-800 flex items-center gap-1.5">
          <input v-model="tableFilter" type="text" placeholder="Filter tables…" class="flex-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-1" />
          <button type="button" class="px-1.5 py-1 rounded border border-slate-300 dark:border-slate-700" @click="selectAllVisible(true)">All</button>
          <button type="button" class="px-1.5 py-1 rounded border border-slate-300 dark:border-slate-700" @click="selectAllVisible(false)">None</button>
        </div>
        <div class="flex-1 overflow-y-auto divide-y divide-slate-100 dark:divide-slate-800/70">
          <div v-if="loadingTables" class="p-4 flex items-center gap-2 text-blue-500">
            <Loader2 class="w-4 h-4 animate-spin" /> Loading tables…
          </div>
          <label v-for="t in filteredTables" :key="t" class="px-3 py-1.5 flex items-center gap-2 cursor-pointer hover:bg-slate-50 dark:hover:bg-surface-900">
            <input v-model="selected[t]" type="checkbox" class="rounded" />
            <span class="font-mono truncate">{{ t }}</span>
          </label>
          <div v-if="!loadingTables && tableNames.length === 0" class="p-4 text-slate-400">
            No tables found in the selected source.
          </div>
        </div>

        <div class="p-3 border-t border-slate-200 dark:border-slate-800 space-y-2">
          <div>
            <label class="block text-[10px] font-bold uppercase text-slate-400 mb-0.5">Mode</label>
            <select v-model="opts.mode" class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1">
              <option value="schema_and_data">Schema + Data</option>
              <option value="schema_only">Schema only</option>
              <option value="data_only">Data only</option>
            </select>
          </div>
          <label class="flex items-center gap-1.5 cursor-pointer">
            <input v-model="opts.createTargetIfMissing" type="checkbox" class="rounded" /> Create target table if missing
          </label>
          <label class="flex items-center gap-1.5 cursor-pointer">
            <input v-model="opts.continueOnError" type="checkbox" class="rounded" /> Continue after failed batch
          </label>
          <div class="flex items-center gap-2">
            <span class="text-slate-400">Batch size</span>
            <input v-model.number="opts.batchSize" type="number" min="100" max="5000" step="100" class="w-24 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-0.5 font-mono" />
          </div>
          <div class="p-2 rounded-lg border border-rose-500/30 bg-rose-500/5 space-y-1.5">
            <div class="font-bold text-rose-500 inline-flex items-center gap-1"><AlertTriangle class="w-3.5 h-3.5" /> Destructive options</div>
            <label class="flex items-center gap-1.5 cursor-pointer">
              <input v-model="opts.dropTargetFirst" type="checkbox" class="rounded" /> Drop target table first
            </label>
            <label class="flex items-center gap-1.5 cursor-pointer">
              <input v-model="opts.truncateTargetFirst" type="checkbox" class="rounded" /> Truncate target rows first
            </label>
            <label v-if="isDestructive" class="flex items-start gap-1.5 cursor-pointer text-rose-500 font-semibold">
              <input v-model="destructiveConfirmed" type="checkbox" class="rounded mt-0.5" />
              I understand existing target data will be permanently removed.
            </label>
          </div>
          <div v-if="targetReadOnly" class="text-amber-500 font-semibold">Target connection is Read-Only — transfers are blocked.</div>
        </div>
      </div>

      <!-- Right: preview / results -->
      <div class="flex-1 min-w-0 overflow-y-auto p-4 space-y-4">
        <div v-if="!preview && !result" class="h-full flex items-center justify-center text-slate-400 text-center">
          Select tables, then click “Analyze &amp; Preview Mapping” to review type conversions before anything is written.
        </div>

        <!-- Result -->
        <div v-if="result" class="rounded-xl border border-slate-200 dark:border-slate-800 overflow-hidden">
          <div class="px-4 py-2.5 bg-slate-50 dark:bg-surface-900 flex items-center justify-between font-semibold">
            <span class="inline-flex items-center gap-1.5">
              <CheckCircle2 v-if="result.tablesFailed === 0 && !result.cancelled" class="w-4 h-4 text-emerald-500" />
              <XCircle v-else class="w-4 h-4 text-amber-500" />
              Transfer result
            </span>
            <span class="font-mono text-slate-400">
              {{ result.totalRowsTransferred.toLocaleString() }} rows · {{ result.durationMs }} ms
            </span>
          </div>
          <table class="w-full">
            <thead class="text-left text-slate-400">
              <tr><th class="px-3 py-1.5">Table</th><th class="px-3 py-1.5">Status</th><th class="px-3 py-1.5">Rows</th><th class="px-3 py-1.5">Schema</th><th class="px-3 py-1.5">Details</th></tr>
            </thead>
            <tbody class="divide-y divide-slate-100 dark:divide-slate-800/70">
              <tr v-for="l in result.tableLogs" :key="l.sourceTable" class="align-top">
                <td class="px-3 py-1.5 font-mono">{{ l.sourceTable }} → {{ l.targetTable }}</td>
                <td class="px-3 py-1.5"><span class="px-1.5 py-0.5 rounded font-bold uppercase text-[9px]" :class="statusClass(l.status)">{{ l.status }}</span></td>
                <td class="px-3 py-1.5 font-mono">{{ l.rowsTransferred.toLocaleString() }}</td>
                <td class="px-3 py-1.5">{{ l.schemaCreated ? 'created' : '—' }}</td>
                <td class="px-3 py-1.5 text-rose-500">
                  <div v-for="(er, i) in l.errors" :key="i">{{ er }}</div>
                  <span v-if="l.batchesFailed" class="text-amber-500">{{ l.batchesFailed }} failed batch(es)</span>
                </td>
              </tr>
            </tbody>
          </table>
        </div>

        <!-- Preview -->
        <template v-if="preview">
          <div class="flex items-center justify-between">
            <span class="font-bold text-sm">
              Plan: {{ preview.sourceEngine }} → {{ preview.targetEngine }}
            </span>
            <span v-if="preview.totalWarnings > 0" class="text-amber-500 inline-flex items-center gap-1 font-semibold">
              <AlertTriangle class="w-3.5 h-3.5" /> {{ preview.totalWarnings }} warning(s) — review before starting
            </span>
          </div>

          <div v-for="p in preview.plans" :key="p.sourceTable" class="rounded-xl border border-slate-200 dark:border-slate-800 overflow-hidden">
            <button type="button" class="w-full px-3 py-2 bg-slate-50 dark:bg-surface-900 flex items-center justify-between" @click="expanded[p.sourceTable] = !expanded[p.sourceTable]">
              <span class="inline-flex items-center gap-1.5 font-mono font-semibold">
                <ChevronDown v-if="expanded[p.sourceTable]" class="w-3.5 h-3.5" />
                <ChevronRight v-else class="w-3.5 h-3.5" />
                {{ p.sourceTable }} → {{ p.targetTable }}
              </span>
              <span class="text-slate-400">
                ~{{ p.estimatedRows != null ? p.estimatedRows.toLocaleString() : '?' }} rows ·
                <span :class="p.warnings.length ? 'text-amber-500' : 'text-emerald-500'">{{ p.warnings.length }} warning(s)</span>
              </span>
            </button>

            <div v-if="expanded[p.sourceTable]" class="p-3 space-y-3">
              <ul v-if="p.warnings.length" class="p-2.5 rounded-lg border border-amber-500/30 bg-amber-500/5 list-disc pl-6 space-y-0.5 text-amber-600 dark:text-amber-300">
                <li v-for="(w, i) in p.warnings" :key="i">{{ w }}</li>
              </ul>

              <table class="w-full">
                <thead class="text-left text-slate-400">
                  <tr><th class="py-1">Column</th><th class="py-1">Source type</th><th class="py-1">Target type (editable)</th><th class="py-1">Null</th><th class="py-1">PK</th></tr>
                </thead>
                <tbody class="divide-y divide-slate-100 dark:divide-slate-800/70 font-mono">
                  <tr v-for="c in p.columns" :key="c.columnName">
                    <td class="py-1">{{ c.columnName }}</td>
                    <td class="py-1 text-slate-400">{{ c.sourceType }}</td>
                    <td class="py-1">
                      <input
                        :value="overrides[p.sourceTable]?.[c.columnName] ?? c.targetType"
                        type="text"
                        class="w-48 rounded border bg-white dark:bg-surface-850 px-1.5 py-0.5"
                        :class="c.warning ? 'border-amber-500/60' : 'border-slate-300 dark:border-slate-700'"
                        :title="c.warning ?? ''"
                        @change="setOverride(p, c.columnName, c.targetType, ($event.target as HTMLInputElement).value)"
                      />
                    </td>
                    <td class="py-1">{{ c.nullable ? 'yes' : 'no' }}</td>
                    <td class="py-1">{{ c.primaryKey ? '●' : '' }}</td>
                  </tr>
                </tbody>
              </table>

              <div>
                <div class="text-[10px] font-bold uppercase text-slate-400 mb-1">Generated target DDL (preview — types edited above apply when the transfer runs)</div>
                <pre class="p-2.5 rounded-lg bg-slate-950 text-slate-200 font-mono text-[11px] overflow-auto max-h-60">{{ p.generatedCreateDdl }}</pre>
              </div>
            </div>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>
