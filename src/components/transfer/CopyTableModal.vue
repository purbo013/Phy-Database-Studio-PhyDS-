<script setup lang="ts">
import { computed, onBeforeUnmount, reactive, ref, watch } from 'vue';
import {
  AlertTriangle,
  ArrowLeftRight,
  CheckCircle2,
  Clock,
  Database,
  Info,
  Loader2,
  Square,
  Table2,
  Terminal,
  X,
  XCircle,
} from 'lucide-vue-next';
import { backendApi, normalizeAppError } from '@/services/api';
import { useConnectionStore } from '@/stores/connectionStore';
import { useLogStore } from '@/stores/logStore';
import { useToastStore } from '@/stores/toastStore';
import type {
  ActiveSessionInfo,
  DataTransferMode,
  DataTransferResult,
  TransferProgressSnapshot,
  TransferTableProgress,
} from '@/types/database';

export interface CopyTableLaunchContext {
  sourceSession: ActiveSessionInfo;
  sourceDatabase: string | null;
  sourceSchema: string | null;
  initialTable?: string | null;
  initialTables?: string[];
}

const props = defineProps<{
  context: CopyTableLaunchContext | null;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
}>();

const connStore = useConnectionStore();
const logStore = useLogStore();
const toasts = useToastStore();

const tableNames = ref<string[]>([]);
const loadingTables = ref(false);
const tableFilter = ref('');
const selected = reactive<Record<string, boolean>>({});

const targetSessionId = ref('');
const targetDatabase = ref('');
const targetSchema = ref('');

const mode = ref<DataTransferMode>('schema_and_data');
const dropIfExists = ref(true);
const useBulkInsert = ref(true);
const continueOnError = ref(true);

const running = ref(false);
const cancelling = ref(false);
const currentJobId = ref<string | null>(null);
const progressSnap = ref<TransferProgressSnapshot | null>(null);
const result = ref<DataTransferResult | null>(null);
const showSummary = ref(false);
let pollTimer: number | null = null;

function stopPolling() {
  if (pollTimer !== null) {
    window.clearInterval(pollTimer);
    pollTimer = null;
  }
}

onBeforeUnmount(stopPolling);

const sourceSession = computed(() => props.context?.sourceSession ?? null);
const targetSession = computed(
  () => connStore.sessions.find((s) => s.sessionId === targetSessionId.value) ?? null,
);

const targetDatabases = computed(
  () => connStore.explorerCache[targetSessionId.value]?.databases ?? [],
);
const targetSchemas = computed(() => {
  if (!targetSessionId.value || !targetDatabase.value) return [];
  if (!targetSession.value?.capabilities.supportsSchemas) return [];
  const list =
    connStore.explorerCache[targetSessionId.value]?.schemasByDb[targetDatabase.value] ?? [];
  return list.filter((s) => s.name !== 'pg_catalog' && s.name !== 'information_schema');
});

const filteredTables = computed(() => {
  const q = tableFilter.value.trim().toLowerCase();
  return q ? tableNames.value.filter((t) => t.toLowerCase().includes(q)) : tableNames.value;
});
const selectedTables = computed(() => tableNames.value.filter((t) => selected[t]));

function majorVersion(ver?: string | null): number | null {
  if (!ver) return null;
  const m = /(\d+)\.\d+/.exec(ver);
  return m ? Number(m[1]) : null;
}

const compatNotice = computed<{ title: string; bullets: string[] } | null>(() => {
  if (!sourceSession.value || !targetSession.value) return null;
  const srcEng = sourceSession.value.server.engine;
  const tgtEng = targetSession.value.server.engine;
  const srcVer = sourceSession.value.server.version;
  const tgtVer = targetSession.value.server.version;
  const srcMaj = majorVersion(srcVer);
  const tgtMaj = majorVersion(tgtVer);

  if (srcEng !== tgtEng) {
    return {
      title: `Beda Engine Database (${srcEng.toUpperCase()} → ${tgtEng.toUpperCase()})`,
      bullets: [
        'Tipe kolom, auto-increment, dan sintaks DDL otomatis dikonversi agar tabel tetap dapat dibuat & di-replace.',
        'Detail penyesuaian per tabel akan ditampilkan di ringkasan (Show Summary) setelah selesai.',
      ],
    };
  }
  if (srcMaj !== null && tgtMaj !== null && srcMaj !== tgtMaj) {
    return {
      title: `Beda Versi Database (${srcVer} → ${tgtVer})`,
      bullets: [
        'Collation MySQL 8 (utf8mb4_0900_*) otomatis disesuaikan ke utf8mb4_general_ci, dan tipe JSON/DEFAULT yang tidak didukung versi target akan disesuaikan otomatis.',
        'FOREIGN_KEY_CHECKS=0 & mode kompatibilitas (termasuk tanggal 0000-00-00 → NULL) aktif sementara agar replace & copy tetap berhasil.',
        'Semua penyesuaian yang dilakukan akan tercatat di Show Summary & Activity Logs.',
      ],
    };
  }
  return null;
});

const tableProgressByName = computed<Record<string, TransferTableProgress>>(() => {
  const map: Record<string, TransferTableProgress> = {};
  for (const t of progressSnap.value?.tables ?? []) {
    map[t.sourceTable] = t;
  }
  return map;
});

function tablePercent(tbl: TransferTableProgress): number | null {
  if (tbl.status === 'succeeded') return 100;
  if (tbl.status === 'pending') return 0;
  if (tbl.estimatedRows && tbl.estimatedRows > 0) {
    const raw = Math.round((tbl.rowsTransferred / tbl.estimatedRows) * 100);
    return tbl.status === 'running' ? Math.min(99, Math.max(0, raw)) : Math.min(100, Math.max(0, raw));
  }
  return tbl.status === 'running' ? null : tbl.status === 'failed' ? 0 : 100;
}

const overallPercent = computed(() => {
  const snap = progressSnap.value;
  if (!snap || snap.totalTables === 0) return 0;
  if (snap.finished) return 100;
  let units = 0;
  for (const t of snap.tables) {
    if (['succeeded', 'failed', 'partial', 'cancelled'].includes(t.status)) units += 1;
    else if (t.status === 'running') units += (tablePercent(t) ?? 15) / 100;
  }
  return Math.min(99, Math.round((units / snap.totalTables) * 100));
});

const totalWarningsCount = computed(() =>
  (result.value?.tableLogs ?? []).reduce((acc, l) => acc + (l.warnings?.length ?? 0), 0),
);

watch(
  () => props.context,
  async (ctx) => {
    stopPolling();
    running.value = false;
    cancelling.value = false;
    progressSnap.value = null;
    result.value = null;
    showSummary.value = false;
    tableFilter.value = '';
    Object.keys(selected).forEach((k) => delete selected[k]);
    tableNames.value = [];

    if (!ctx) return;

    // Default target: another connected session if available, else same session
    const other = connStore.sessions.find((s) => s.sessionId !== ctx.sourceSession.sessionId);
    targetSessionId.value = other?.sessionId ?? ctx.sourceSession.sessionId;

    // Load source tables
    loadingTables.value = true;
    try {
      const objs = await backendApi.listSchemaObjects(
        ctx.sourceSession.sessionId,
        ctx.sourceDatabase,
        ctx.sourceSchema,
      );
      tableNames.value = objs.tables.map((t) => t.name);
      if (ctx.initialTables && ctx.initialTables.length > 0) {
        const set = new Set(ctx.initialTables);
        tableNames.value.forEach((t) => {
          if (set.has(t)) selected[t] = true;
        });
      } else if (ctx.initialTable && tableNames.value.includes(ctx.initialTable)) {
        selected[ctx.initialTable] = true;
      } else if (!ctx.initialTable) {
        tableNames.value.forEach((t) => (selected[t] = true));
      }
    } catch (e) {
      toasts.push({ kind: 'error', title: normalizeAppError(e).message });
    } finally {
      loadingTables.value = false;
    }
  },
  { immediate: true },
);

watch(targetSessionId, async (sid) => {
  if (!sid) return;
  await connStore.loadDatabases(sid);
  const dbs = connStore.explorerCache[sid]?.databases ?? [];
  const srcDb = props.context?.sourceDatabase;
  if (sid === props.context?.sourceSession.sessionId && dbs.length > 1) {
    targetDatabase.value = dbs.find((d) => d.name !== srcDb)?.name ?? dbs[0]?.name ?? '';
  } else {
    targetDatabase.value = dbs.find((d) => d.name === srcDb)?.name ?? dbs[0]?.name ?? '';
  }
});

watch([targetSessionId, targetDatabase], async ([sid, db]) => {
  if (!sid || !db) return;
  const sess = connStore.sessions.find((s) => s.sessionId === sid);
  if (sess?.capabilities.supportsSchemas) {
    await connStore.loadSchemas(sid, db);
    const list = targetSchemas.value;
    const srcSch = props.context?.sourceSchema;
    if (srcSch && list.some((s) => s.name === srcSch)) {
      targetSchema.value = srcSch;
    } else if (list.some((s) => s.name === 'public')) {
      targetSchema.value = 'public';
    } else if (list.some((s) => s.name === 'dbo')) {
      targetSchema.value = 'dbo';
    } else {
      targetSchema.value = list[0]?.name ?? '';
    }
  } else {
    targetSchema.value = '';
  }
});

function selectAllVisible(on: boolean) {
  filteredTables.value.forEach((t) => (selected[t] = on));
}

async function runCopyNow() {
  if (!props.context || !targetSession.value) return;
  if (selectedTables.value.length === 0) {
    toasts.push({ kind: 'warning', title: 'Pilih minimal 1 tabel untuk disalin.' });
    return;
  }
  if (targetSession.value.server.readOnly) {
    toasts.push({ kind: 'warning', title: 'Target connection sedang dalam mode Read-Only.' });
    return;
  }

  const jobId = crypto.randomUUID();
  currentJobId.value = jobId;
  cancelling.value = false;
  running.value = true;
  result.value = null;
  showSummary.value = false;

  progressSnap.value = {
    jobId,
    currentTable: null,
    totalTables: selectedTables.value.length,
    completedTables: 0,
    succeededTables: 0,
    failedTables: 0,
    totalRowsTransferred: 0,
    tables: selectedTables.value.map((t) => ({
      sourceTable: t,
      targetTable: t,
      status: 'pending',
      rowsTransferred: 0,
      estimatedRows: null,
      batchesFailed: 0,
      errorSummary: null,
    })),
    finished: false,
    cancelled: false,
  };

  stopPolling();
  pollTimer = window.setInterval(async () => {
    try {
      const snap = await backendApi.getTransferProgress(jobId);
      if (snap) progressSnap.value = snap;
    } catch {
      // ignore transient error
    }
  }, 300);

  try {
    result.value = await backendApi.executeDataTransfer({
      jobId,
      sourceSessionId: props.context.sourceSession.sessionId,
      sourceDatabase: props.context.sourceDatabase,
      sourceSchema: props.context.sourceSchema,
      targetSessionId: targetSessionId.value,
      targetDatabase: targetDatabase.value || null,
      targetSchema: targetSchema.value || null,
      tables: selectedTables.value.map((t) => ({
        sourceTable: t,
        targetTable: t,
        columnOverrides: {},
      })),
      mode: mode.value,
      createTargetIfMissing: true,
      dropTargetFirst: dropIfExists.value,
      truncateTargetFirst: false,
      batchSize: useBulkInsert.value ? 2000 : 100,
      continueOnError: continueOnError.value,
      confirmedDestructive: true,
    });

    const r = result.value;
    if (targetSessionId.value && targetDatabase.value) {
      await connStore.loadObjects(
        targetSessionId.value,
        targetDatabase.value,
        targetSchema.value || targetDatabase.value,
        true,
      );
    }
    const warnCnt = totalWarningsCount.value;
    toasts.push({
      kind: r.cancelled ? 'warning' : r.tablesFailed === 0 ? 'success' : 'warning',
      title: r.cancelled
        ? 'Copy dibatalkan'
        : warnCnt > 0
          ? `Copy selesai: ${r.tablesSucceeded} tabel berhasil (${r.totalRowsTransferred.toLocaleString()} baris) · ${warnCnt} info penyesuaian`
          : `Copy selesai: ${r.tablesSucceeded} tabel berhasil (${r.totalRowsTransferred.toLocaleString()} baris)`,
    });
    if (r.tablesFailed > 0 || warnCnt > 0) {
      showSummary.value = true;
    }
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    stopPolling();
    running.value = false;
    cancelling.value = false;
    currentJobId.value = null;
  }
}

async function stopCopyNow() {
  if (!currentJobId.value || cancelling.value) return;
  cancelling.value = true;
  try {
    await backendApi.cancelDataTransfer(currentJobId.value);
    toasts.push({ kind: 'warning', title: 'Menghentikan proses copy…' });
  } catch (e) {
    cancelling.value = false;
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  }
}
</script>

<template>
  <div
    v-if="context"
    class="fixed inset-0 z-50 bg-black/60 backdrop-blur-xs flex items-center justify-center p-4 text-xs"
  >
    <div
      class="w-full max-w-4xl max-h-[88vh] flex flex-col rounded-2xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl overflow-hidden"
    >
      <!-- Modal Header -->
      <div class="px-5 py-3 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-950 flex items-center justify-between select-none">
        <div class="flex items-center gap-2.5">
          <div class="p-1.5 rounded-lg bg-blue-500/15 text-blue-500">
            <ArrowLeftRight class="w-4 h-4" />
          </div>
          <div>
            <h3 class="font-bold text-sm text-slate-900 dark:text-white">
              Copy Table(s) To Different Host / Database
            </h3>
            <p class="text-[11px] text-slate-500 dark:text-slate-400">
              Salin tabel beserta struktur &amp; datanya antar database atau antar host secara langsung.
            </p>
          </div>
        </div>
        <button
          type="button"
          class="p-1 rounded-lg hover:bg-slate-200 dark:hover:bg-slate-800 text-slate-500"
          :disabled="running"
          @click="emit('close')"
        >
          <X class="w-4 h-4" />
        </button>
      </div>

      <!-- Main 2-Column Body (matching SQLyog Copy Database layout) -->
      <div class="flex-1 min-h-0 overflow-y-auto p-5 grid grid-cols-1 md:grid-cols-12 gap-4">
        <!-- LEFT: Source {Connection - Database} + Object(s) Checklist -->
        <div class="md:col-span-6 flex flex-col rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/50 dark:bg-surface-950/40 overflow-hidden min-h-[340px]">
          <div class="px-3 py-2 border-b border-slate-200 dark:border-slate-800 space-y-1.5">
            <div class="text-[10px] font-bold uppercase tracking-wider text-emerald-500">
              Source {Connection - Database}
            </div>
            <div class="font-semibold text-slate-800 dark:text-slate-100 truncate flex items-center gap-1.5">
              <Database class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
              <span class="truncate">
                {{ context.sourceSession.profileName }} — {{ context.sourceDatabase ?? 'default' }}
                <span v-if="context.sourceSchema" class="text-slate-400">.{{ context.sourceSchema }}</span>
              </span>
            </div>
            <div class="flex items-center gap-1.5 pt-0.5">
              <input
                v-model="tableFilter"
                type="text"
                placeholder="Filter tables…"
                class="flex-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 text-[11px] focus:outline-none focus:border-blue-500"
              />
              <button
                type="button"
                class="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 text-[11px]"
                @click="selectAllVisible(true)"
              >
                All
              </button>
              <button
                type="button"
                class="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 text-[11px]"
                @click="selectAllVisible(false)"
              >
                None
              </button>
            </div>
          </div>

          <div class="flex-1 overflow-y-auto divide-y divide-slate-100 dark:divide-slate-800/60 max-h-80">
            <div v-if="loadingTables" class="p-4 flex items-center gap-2 text-blue-500">
              <Loader2 class="w-4 h-4 animate-spin" />
              Memuat daftar tabel…
            </div>
            <label
              v-for="t in filteredTables"
              :key="t"
              class="px-3 py-1.5 flex items-center justify-between gap-2 cursor-pointer hover:bg-slate-100 dark:hover:bg-surface-900"
              :class="tableProgressByName[t]?.status === 'running' ? 'bg-blue-500/10' : ''"
            >
              <span class="flex items-center gap-2 min-w-0">
                <input
                  v-model="selected[t]"
                  type="checkbox"
                  :disabled="running"
                  class="rounded accent-blue-500 shrink-0"
                />
                <Table2 class="w-3.5 h-3.5 text-slate-400 shrink-0" />
                <span class="font-mono truncate">{{ t }}</span>
              </span>
              <span
                v-if="tableProgressByName[t]"
                class="inline-flex items-center gap-1 shrink-0 font-mono text-[10px]"
              >
                <span v-if="tablePercent(tableProgressByName[t]) !== null" class="text-slate-400">
                  {{ tablePercent(tableProgressByName[t]) }}%
                </span>
                <CheckCircle2 v-if="tableProgressByName[t].status === 'succeeded'" class="w-3.5 h-3.5 text-emerald-500" />
                <Loader2 v-else-if="tableProgressByName[t].status === 'running'" class="w-3.5 h-3.5 animate-spin text-blue-500" />
                <XCircle v-else-if="tableProgressByName[t].status === 'failed'" class="w-3.5 h-3.5 text-rose-500" />
                <AlertTriangle v-else-if="tableProgressByName[t].status === 'partial'" class="w-3.5 h-3.5 text-amber-500" />
                <Clock v-else class="w-3 h-3 text-slate-400" />
              </span>
            </label>
            <div v-if="!loadingTables && tableNames.length === 0" class="p-4 text-slate-400">
              Tidak ada tabel di database/schema ini.
            </div>
          </div>

          <div class="px-3 py-1.5 border-t border-slate-200 dark:border-slate-800 text-[11px] text-slate-500 flex items-center justify-between">
            <span>Terpilih: <strong>{{ selectedTables.length }}</strong> / {{ tableNames.length }} tabel</span>
          </div>
        </div>

        <!-- RIGHT: Target + Mode + Options + Compatibility Info -->
        <div class="md:col-span-6 space-y-3">
          <!-- Target Box -->
          <div class="p-3.5 rounded-xl border border-sky-500/30 bg-sky-500/5 space-y-2.5">
            <div class="text-[10px] font-bold uppercase tracking-wider text-sky-500">Target</div>
            <p class="text-[11px] text-slate-500 dark:text-slate-400 leading-relaxed">
              Untuk menyalin ke host berbeda, pastikan koneksi tujuan sudah terkoneksi di sidebar kiri agar muncul di daftar Connection di bawah.
            </p>
            <div>
              <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">Connection</label>
              <select
                v-model="targetSessionId"
                :disabled="running"
                class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1.5"
              >
                <option v-for="s in connStore.sessions" :key="s.sessionId" :value="s.sessionId">
                  {{ s.profileName }} ({{ s.server.engine }} · {{ s.server.version }})
                </option>
              </select>
            </div>
            <div class="grid gap-2" :class="targetSession?.capabilities.supportsSchemas ? 'grid-cols-2' : 'grid-cols-1'">
              <div>
                <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">Database</label>
                <select
                  v-model="targetDatabase"
                  :disabled="running"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1.5 font-mono"
                >
                  <option v-for="d in targetDatabases" :key="d.name" :value="d.name">{{ d.name }}</option>
                </select>
              </div>
              <div v-if="targetSession?.capabilities.supportsSchemas">
                <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">Schema</label>
                <select
                  v-model="targetSchema"
                  :disabled="running"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1.5 font-mono"
                >
                  <option v-for="sch in targetSchemas" :key="sch.name" :value="sch.name">{{ sch.name }}</option>
                </select>
              </div>
            </div>
          </div>

          <!-- Compatibility Notice (when MySQL 5 <-> 8 or cross-engine) -->
          <div
            v-if="compatNotice"
            class="p-3 rounded-xl border border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-300 space-y-1"
          >
            <div class="font-semibold flex items-center gap-1.5">
              <Info class="w-4 h-4 shrink-0 text-amber-500" />
              <span>{{ compatNotice.title }}</span>
            </div>
            <ul class="list-disc pl-5 text-[11px] space-y-0.5 opacity-95">
              <li v-for="(b, i) in compatNotice.bullets" :key="i">{{ b }}</li>
            </ul>
          </div>

          <!-- Mode Radio -->
          <div class="p-3 rounded-xl border border-slate-200 dark:border-slate-800 space-y-1.5">
            <label class="flex items-center gap-2 cursor-pointer">
              <input v-model="mode" type="radio" value="schema_and_data" :disabled="running" class="accent-blue-500" />
              <span class="font-medium">Structure and data</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer">
              <input v-model="mode" type="radio" value="schema_only" :disabled="running" class="accent-blue-500" />
              <span class="font-medium">Structure only</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer">
              <input v-model="mode" type="radio" value="data_only" :disabled="running" class="accent-blue-500" />
              <span class="font-medium">Data only</span>
            </label>
          </div>

          <!-- Options Checkboxes -->
          <div class="p-3 rounded-xl border border-slate-200 dark:border-slate-800 space-y-1.5">
            <label class="flex items-center gap-2 cursor-pointer">
              <input v-model="dropIfExists" type="checkbox" :disabled="running" class="rounded accent-blue-500" />
              <span>Drop if exists in target (replace tabel lama)</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer">
              <input v-model="useBulkInsert" type="checkbox" :disabled="running" class="rounded accent-blue-500" />
              <span>Use bulk INSERT</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer">
              <input v-model="continueOnError" type="checkbox" :disabled="running" class="rounded accent-blue-500" />
              <span>Lanjutkan tabel berikutnya jika ada error batch</span>
            </label>
          </div>

          <!-- Live Progress Strip (when running) -->
          <div
            v-if="running && progressSnap"
            class="p-3 rounded-xl border border-blue-500/40 bg-blue-500/10 space-y-1.5"
          >
            <div class="flex items-center justify-between text-[11px]">
              <span class="inline-flex items-center gap-1.5 font-semibold text-blue-600 dark:text-blue-400">
                <Loader2 class="w-3.5 h-3.5 animate-spin" />
                {{ overallPercent }}% ({{ progressSnap.completedTables }}/{{ progressSnap.totalTables }} tabel)
              </span>
              <span class="font-mono text-slate-500 dark:text-slate-300">
                {{ progressSnap.totalRowsTransferred.toLocaleString() }} baris
              </span>
            </div>
            <div class="h-1.5 w-full rounded-full bg-slate-200 dark:bg-slate-800 overflow-hidden">
              <div class="h-full bg-blue-500 transition-all duration-300" :style="{ width: `${overallPercent}%` }" />
            </div>
            <div v-if="progressSnap.currentTable" class="text-[11px] text-slate-500 dark:text-slate-300 truncate">
              Aktif: <code class="text-blue-500 font-semibold">{{ progressSnap.currentTable }}</code>
            </div>
          </div>
        </div>
      </div>

      <!-- Summary & Compatibility Adjustments Drawer (when Show Summary is open) -->
      <div
        v-if="showSummary && result"
        class="px-5 py-3 border-t border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-950 max-h-56 overflow-y-auto space-y-2"
      >
        <div class="flex items-center justify-between">
          <span class="font-bold text-slate-800 dark:text-slate-100">
            Ringkasan Copy &amp; Info Penyesuaian ({{ result.tablesSucceeded }} berhasil, {{ result.tablesFailed }} gagal/sebagian · {{ result.totalRowsTransferred.toLocaleString() }} baris · {{ result.durationMs }} ms)
          </span>
          <button
            type="button"
            class="text-[11px] text-blue-500 hover:underline inline-flex items-center gap-1"
            @click="logStore.openDrawer()"
          >
            <Terminal class="w-3 h-3" />
            Buka Logs
          </button>
        </div>
        <div class="divide-y divide-slate-200 dark:divide-slate-800 rounded-lg border border-slate-200 dark:border-slate-800 bg-white dark:bg-surface-900">
          <div v-for="l in result.tableLogs" :key="l.sourceTable" class="px-3 py-2 space-y-1">
            <div class="flex items-center justify-between gap-2">
              <span class="font-mono font-semibold flex items-center gap-1.5">
                <CheckCircle2 v-if="l.status === 'succeeded'" class="w-3.5 h-3.5 text-emerald-500" />
                <XCircle v-else-if="l.status === 'failed'" class="w-3.5 h-3.5 text-rose-500" />
                <AlertTriangle v-else class="w-3.5 h-3.5 text-amber-500" />
                {{ l.sourceTable }} → {{ l.targetTable }}
              </span>
              <span class="font-mono text-[11px] text-slate-400">
                {{ l.rowsTransferred.toLocaleString() }} baris · {{ l.durationMs }} ms
              </span>
            </div>
            <ul v-if="l.warnings && l.warnings.length > 0" class="pl-5 list-disc text-[11px] text-amber-600 dark:text-amber-300 space-y-0.5">
              <li v-for="(w, wi) in l.warnings" :key="wi">{{ w }}</li>
            </ul>
            <ul v-if="l.errors.length > 0" class="pl-5 list-disc text-[11px] text-rose-500 space-y-0.5">
              <li v-for="(er, ei) in l.errors" :key="ei">{{ er }}</li>
            </ul>
          </div>
        </div>
      </div>

      <!-- Footer Buttons -->
      <div class="px-5 py-3 border-t border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-950 flex items-center justify-between gap-2">
        <button
          type="button"
          class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 disabled:opacity-40 font-medium"
          :disabled="!result"
          @click="showSummary = !showSummary"
        >
          {{ showSummary ? 'Hide Summary' : 'Show Summary…' }}
          <span v-if="result && totalWarningsCount > 0" class="ml-1 text-amber-500 font-bold">
            ({{ totalWarningsCount }} info)
          </span>
        </button>

        <div class="flex items-center gap-2">
          <button
            v-if="running"
            type="button"
            :disabled="cancelling"
            class="px-4 py-1.5 rounded-lg bg-rose-600 hover:bg-rose-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1.5"
            @click="stopCopyNow"
          >
            <Square class="w-3 h-3 fill-current" />
            {{ cancelling ? 'Stopping…' : 'Stop' }}
          </button>
          <button
            v-else
            type="button"
            :disabled="selectedTables.length === 0 || !targetSessionId || !targetDatabase || targetSession?.server.readOnly"
            class="px-5 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 disabled:opacity-50 text-white font-semibold"
            @click="runCopyNow"
          >
            Copy
          </button>
          <button
            type="button"
            :disabled="running"
            class="px-4 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 disabled:opacity-40"
            @click="emit('close')"
          >
            Close
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
