<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue';
import {
  AlertTriangle,
  ArrowRight,
  Bookmark,
  CheckCircle2,
  ClipboardPaste,
  Clock,
  FileSpreadsheet,
  FolderOpen,
  Info,
  Loader2,
  Play,
  Save,
  ShieldCheck,
  Square,
  Terminal,
  Trash2,
  Upload,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { pickUploadFileDialog } from '@/services/platform';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useLogStore } from '@/stores/logStore';
import { useToastStore } from '@/stores/toastStore';
import type {
  ImportColumnMapping,
  ImportExecutionReport,
  ImportMappingTemplate,
  ImportPreviewRequest,
  ImportPreviewResponse,
  ImportProgressSnapshot,
  WorkspaceTab,
} from '@/types/database';

const props = defineProps<{ tab: WorkspaceTab }>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const logStore = useLogStore();
const toasts = useToastStore();

const session = computed(() =>
  connStore.sessions.find((s) => s.sessionId === props.tab.sessionId) ?? connStore.activeSession,
);

const step = ref<1 | 2 | 3>(1);
const parsing = ref(false);
const executing = ref(false);

const sourceFileName = ref('');
const pasteMode = ref(false);
const source = reactive<ImportPreviewRequest>({
  format: 'csv',
  filePath: null,
  contentBase64: null,
  rawText: null,
  delimiter: '',
  hasHeader: true,
});

const preview = ref<ImportPreviewResponse | null>(null);

const targetDatabase = ref<string>('');
const targetSchema = ref<string>('');
const targetTable = ref<string>('');
const createTableIfNew = ref(false);

const strategy = ref<'insert' | 'truncate_insert' | 'ignore_duplicates' | 'upsert'>('insert');
const confirmTruncate = ref(false);
const conflictKeyInput = ref('id');
const batchSize = ref(250);
const errorPolicy = ref<'abort' | 'skip_log'>('skip_log');
const disableFkChecks = ref(true);
const tolerantMode = ref(true);
const replaceExistingTables = ref(false);

const mappings = ref<ImportColumnMapping[]>([]);
const templates = ref<ImportMappingTemplate[]>([]);
const templateNameDraft = ref('');

const sqlPreviewStatements = ref<string[]>([]);
const report = ref<ImportExecutionReport | null>(null);

const knownTables = computed(() => {
  if (!session.value) return [];
  return connStore.getKnownIdentifiers(session.value.sessionId).tables;
});

onMounted(async () => {
  targetDatabase.value = props.tab.database ?? connStore.activeDatabase ?? '';
  targetSchema.value = props.tab.schema ?? connStore.activeSchema ?? '';
  targetTable.value = props.tab.tableRef?.table ?? '';
  templates.value = await backendApi.listImportTemplates();
});

async function chooseFile() {
  const extMap: Record<string, string[]> = {
    csv: ['csv', 'txt'],
    tsv: ['tsv', 'txt'],
    xlsx: ['xlsx'],
    json: ['json'],
    sql: ['sql'],
  };
  const picked = await pickUploadFileDialog(extMap[source.format] ?? ['csv', 'xlsx', 'json', 'sql']);
  if (!picked) return;

  pasteMode.value = false;
  sourceFileName.value = picked.name;
  source.filePath = picked.filePath ?? null;
  source.contentBase64 = picked.base64Content ?? null;
  source.rawText = null;

  const lower = picked.name.toLowerCase();
  if (lower.endsWith('.xlsx')) source.format = 'xlsx';
  else if (lower.endsWith('.json')) source.format = 'json';
  else if (lower.endsWith('.tsv')) source.format = 'tsv';
  else if (lower.endsWith('.sql')) source.format = 'sql';
  else source.format = 'csv';

  if (!targetTable.value) {
    targetTable.value = picked.name.replace(/\.[^.]+$/, '').replace(/[^a-zA-Z0-9_]/g, '_');
    if (!knownTables.value.includes(targetTable.value)) {
      createTableIfNew.value = true;
    }
  }

  await loadPreview();
}

async function loadPreview() {
  if (!source.filePath && !source.contentBase64 && !source.rawText?.trim()) {
    return;
  }
  parsing.value = true;
  report.value = null;
  try {
    const res = await backendApi.previewDataImport({
      ...source,
      delimiter: source.delimiter || null,
    });
    preview.value = res;
    mappings.value = res.sourceColumns.map((col, idx) => ({
      sourceIndex: idx,
      sourceName: col,
      targetName: col.replace(/[^a-zA-Z0-9_]/g, '_'),
      targetType: session.value?.server.engine === 'sqlite' ? 'TEXT' : 'VARCHAR(255)',
      include: true,
      emptyAsNull: true,
      defaultValue: null,
    }));
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    parsing.value = false;
  }
}

watch(
  () => [source.delimiter, source.hasHeader, source.format] as const,
  () => {
    if (source.filePath || source.contentBase64 || source.rawText?.trim()) {
      loadPreview();
    }
  },
);

async function autoMatchExistingTableColumns() {
  if (!session.value || !targetTable.value.trim() || createTableIfNew.value) return;
  try {
    const st = await backendApi.getTableStructure(session.value.sessionId, {
      database: targetDatabase.value || null,
      schema: targetSchema.value || null,
      table: targetTable.value.trim(),
    });
    mappings.value.forEach((m) => {
      const found = st.columns.find(
        (c) => c.name.toLowerCase() === m.sourceName.toLowerCase(),
      );
      if (found) {
        m.targetName = found.name;
        m.targetType = found.columnType;
      }
    });
  } catch {
    // Table might not exist yet
  }
}

async function saveCurrentTemplate() {
  if (!templateNameDraft.value.trim()) return;
  await backendApi.saveImportTemplate(templateNameDraft.value.trim(), mappings.value);
  templateNameDraft.value = '';
  templates.value = await backendApi.listImportTemplates();
  toasts.push({ kind: 'success', title: 'Column mapping template saved' });
}

function applyTemplate(tpl: ImportMappingTemplate) {
  mappings.value.forEach((m) => {
    const match = tpl.mappings.find((tm) => tm.sourceName === m.sourceName);
    if (match) {
      m.targetName = match.targetName;
      m.targetType = match.targetType;
      m.include = match.include;
      m.emptyAsNull = match.emptyAsNull;
    }
  });
  toasts.push({ kind: 'info', title: `Applied mapping template '${tpl.name}'` });
}

async function deleteTemplate(id: string) {
  await backendApi.deleteImportTemplate(id);
  templates.value = await backendApi.listImportTemplates();
}

async function goToStep3() {
  if (!session.value) return;
  if (source.format !== 'sql' && !targetTable.value.trim()) {
    toasts.push({ kind: 'warning', title: 'Target table name is required' });
    return;
  }
  step.value = 3;
  await refreshSqlPreview();
}

async function refreshSqlPreview() {
  if (!session.value) return;
  parsing.value = true;
  try {
    const dryRun = await backendApi.executeDataImport(session.value.sessionId, {
      source: { ...source, delimiter: source.delimiter || null },
      targetDatabase: targetDatabase.value || null,
      targetSchema: targetSchema.value || null,
      targetTable: targetTable.value.trim(),
      createTableIfNew: createTableIfNew.value,
      strategy: strategy.value,
      conflictKeys: conflictKeyInput.value
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean),
      batchSize: batchSize.value,
      errorPolicy: errorPolicy.value,
      mappings: mappings.value,
      previewOnly: true,
      disableFkChecks: disableFkChecks.value,
      tolerantMode: tolerantMode.value,
      replaceExistingTables: replaceExistingTables.value,
    });
    sqlPreviewStatements.value = dryRun.generatedSqlPreview;
  } catch (e) {
    sqlPreviewStatements.value = [`-- ${normalizeAppError(e).message}`];
  } finally {
    parsing.value = false;
  }
}

watch([strategy, createTableIfNew, conflictKeyInput], () => {
  if (step.value === 3) refreshSqlPreview();
});

const progressSnap = ref<ImportProgressSnapshot | null>(null);
const currentJobId = ref<string | null>(null);
const cancelling = ref(false);
let progressPollTimer: number | null = null;

async function cancelImportNow() {
  if (!currentJobId.value || cancelling.value) return;
  cancelling.value = true;
  try {
    await backendApi.cancelDataImport(currentJobId.value);
    toasts.push({ kind: 'warning', title: 'Menghentikan proses impor…' });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  }
}

function stopProgressPolling() {
  if (progressPollTimer !== null) {
    window.clearInterval(progressPollTimer);
    progressPollTimer = null;
  }
}

onBeforeUnmount(stopProgressPolling);

const progressPercent = computed(() => {
  const snap = progressSnap.value;
  if (!snap || snap.totalItems === 0) return 0;
  return Math.min(100, Math.round((snap.processedItems / snap.totalItems) * 100));
});

const completedTablesCount = computed(() => {
  const snap = progressSnap.value;
  if (!snap) return 0;
  return snap.tables.filter((t) => t.status === 'done' || t.status === 'error').length;
});

function phaseLabel(phase?: string): string {
  switch (phase) {
    case 'parsing':
      return 'Membaca & Memecah File SQL…';
    case 'preparing':
      return 'Menyiapkan Sesi Database…';
    case 'importing':
      return 'Mengimpor Data per Tabel…';
    case 'auditing':
      return 'Audit Referensi Foreign Key…';
    case 'restoring':
      return 'Mengembalikan Pengaturan Sesi…';
    case 'done':
      return 'Selesai';
    case 'cancelled':
      return 'Dihentikan oleh Pengguna';
    case 'error':
      return 'Dihentikan Karena Error';
    default:
      return 'Memproses…';
  }
}

async function runImportNow() {
  if (!session.value) return;
  if (strategy.value === 'truncate_insert' && !confirmTruncate.value) {
    toasts.push({
      kind: 'warning',
      title: 'Please confirm TRUNCATE warning before replacing table rows',
    });
    return;
  }

  const jobId = crypto.randomUUID();
  currentJobId.value = jobId;
  cancelling.value = false;
  executing.value = true;
  report.value = null;
  progressSnap.value = {
    jobId,
    phase: 'parsing',
    currentTable: null,
    totalItems: 0,
    processedItems: 0,
    executedItems: 0,
    skippedItems: 0,
    failedItems: 0,
    tables: [],
    finished: false,
  };
  stopProgressPolling();
  progressPollTimer = window.setInterval(async () => {
    try {
      const snap = await backendApi.getImportProgress(jobId);
      if (snap) progressSnap.value = snap;
    } catch {
      // ignore transient polling error
    }
  }, 500);

  try {
    const res = await backendApi.executeDataImport(session.value.sessionId, {
      source: { ...source, delimiter: source.delimiter || null },
      targetDatabase: targetDatabase.value || null,
      targetSchema: targetSchema.value || null,
      targetTable: targetTable.value.trim(),
      createTableIfNew: createTableIfNew.value,
      strategy: strategy.value,
      conflictKeys: conflictKeyInput.value
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean),
      batchSize: batchSize.value,
      errorPolicy: errorPolicy.value,
      mappings: mappings.value,
      previewOnly: false,
      disableFkChecks: disableFkChecks.value,
      tolerantMode: tolerantMode.value,
      replaceExistingTables: replaceExistingTables.value,
      jobId,
    });
    report.value = res;
    await connStore.loadObjects(
      session.value.sessionId,
      targetDatabase.value || connStore.activeDatabase,
      targetSchema.value || connStore.activeSchema,
      true,
    );
    const noticeCount = res.notices?.length ?? 0;
    toasts.push({
      kind: res.failedRows > 0 ? 'warning' : 'success',
      title:
        res.failedRows === 0 && noticeCount > 0
          ? `Import selesai: ${res.insertedRows} masuk tanpa error, ${noticeCount} info kekurangan/penyesuaian data (${res.durationMs} ms)`
          : `Import finished: ${res.insertedRows} inserted, ${res.failedRows} failed (${res.durationMs} ms)`,
    });
  } catch (e) {
    const err = normalizeAppError(e);
    toasts.push({ kind: 'error', title: err.message, detail: err.detail });
  } finally {
    stopProgressPolling();
    executing.value = false;
    cancelling.value = false;
    currentJobId.value = null;
  }
}

function noticeCategoryLabel(category: string): string {
  switch (category) {
    case 'missing_reference':
      return 'Kekurangan Data Referensi (FK)';
    case 'missing_value':
      return 'Nilai Kosong Diisi Otomatis';
    case 'type_coercion':
      return 'Penyesuaian Tipe Data';
    case 'duplicate_handled':
      return 'Duplikat Dilewati';
    case 'schema_adjusted':
      return 'Penyesuaian Skema';
    case 'constraint_relaxed':
      return 'Constraint Disesuaikan';
    default:
      return category;
  }
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-950 text-xs">
    <!-- Wizard Step Header -->
    <div class="px-4 py-2.5 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between select-none">
      <div class="flex items-center gap-2">
        <Upload class="w-4 h-4 text-emerald-500" />
        <span class="font-semibold text-sm">Data Import Wizard</span>
      </div>

      <div class="flex items-center gap-2">
        <button
          v-for="s in [
            { n: 1, label: '1. Source & Preview' },
            { n: 2, label: '2. Target & Mapping' },
            { n: 3, label: '3. Strategy & Execute' },
          ]"
          :key="s.n"
          type="button"
          :disabled="s.n > 1 && !preview"
          class="px-3 py-1 rounded-full font-medium transition disabled:opacity-40"
          :class="
            step === s.n
              ? 'bg-blue-600 text-white'
              : 'bg-slate-200 dark:bg-slate-800 text-slate-500'
          "
          @click="s.n === 3 ? goToStep3() : (step = s.n as 1 | 2 | 3)"
        >
          {{ s.label }}
        </button>
      </div>
    </div>

    <IndeterminateBar :active="parsing || executing" />

    <div class="flex-1 min-h-0 overflow-auto p-5 relative">
      <!-- Visible Loading & Per-Table Progress Overlay -->
      <div
        v-if="parsing || executing"
        class="absolute inset-0 z-20 bg-white/80 dark:bg-surface-950/85 backdrop-blur-xs flex items-center justify-center p-4"
      >
        <!-- Simple Parsing Spinner -->
        <div
          v-if="!executing"
          class="px-4 py-3 rounded-xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-lg flex items-center gap-3"
        >
          <Loader2 class="w-5 h-5 animate-spin text-blue-500" />
          <div>
            <div class="font-semibold">Parsing &amp; analyzing source dataset…</div>
            <div v-if="activityStore.primaryElapsedLabel" class="font-mono text-[11px] text-blue-500">
              Elapsed: {{ activityStore.primaryElapsedLabel }}
            </div>
          </div>
        </div>

        <!-- Detailed Per-Stage & Per-Table Progress Card -->
        <div
          v-else
          class="w-full max-w-xl rounded-2xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-2xl p-5 space-y-4"
        >
          <div class="flex items-start justify-between gap-3">
            <div class="flex items-center gap-2.5 min-w-0">
              <Loader2 class="w-5 h-5 animate-spin text-blue-500 shrink-0" />
              <div class="min-w-0">
                <div class="font-bold text-sm text-slate-900 dark:text-white truncate">
                  {{ phaseLabel(progressSnap?.phase) }}
                </div>
                <div class="text-[11px] text-slate-500 dark:text-slate-400 flex items-center gap-2 flex-wrap">
                  <span v-if="progressSnap?.currentTable">
                    Aktif: <code class="text-blue-500 font-semibold">{{ progressSnap.currentTable }}</code>
                  </span>
                  <span v-if="activityStore.primaryElapsedLabel" class="font-mono">
                    · Elapsed: {{ activityStore.primaryElapsedLabel }}
                  </span>
                </div>
              </div>
            </div>
            <div class="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                class="px-2.5 py-1 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1 text-[11px]"
                @click="logStore.openDrawer()"
              >
                <Terminal class="w-3.5 h-3.5 text-blue-500" />
                Lihat Logs
              </button>
              <button
                type="button"
                :disabled="cancelling || !currentJobId"
                class="px-2.5 py-1 rounded-lg bg-rose-600 hover:bg-rose-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1 text-[11px]"
                @click="cancelImportNow"
              >
                <Square class="w-3 h-3 fill-current" />
                {{ cancelling ? 'Stopping…' : 'Stop' }}
              </button>
            </div>
          </div>

          <!-- Overall Progress Bar -->
          <div class="space-y-1.5">
            <div class="flex items-center justify-between text-[11px]">
              <span class="font-semibold text-slate-700 dark:text-slate-200">
                Total Progress: {{ progressPercent }}%
                <span v-if="progressSnap && progressSnap.totalItems > 0" class="font-mono text-slate-400 font-normal">
                  ({{ progressSnap.processedItems.toLocaleString() }} / {{ progressSnap.totalItems.toLocaleString() }})
                </span>
              </span>
              <span v-if="progressSnap && progressSnap.tables.length > 0" class="font-mono text-slate-400">
                Tabel: {{ completedTablesCount }} / {{ progressSnap.tables.length }} selesai
              </span>
            </div>
            <div class="h-2 w-full rounded-full bg-slate-200 dark:bg-slate-800 overflow-hidden">
              <div
                class="h-full bg-blue-500 transition-all duration-300"
                :style="{ width: `${progressPercent}%` }"
              />
            </div>
            <div v-if="progressSnap && progressSnap.totalItems > 0" class="flex items-center gap-3 text-[11px] font-mono">
              <span class="text-emerald-500">OK: {{ progressSnap.executedItems.toLocaleString() }}</span>
              <span v-if="progressSnap.skippedItems > 0" class="text-amber-500">
                Skip: {{ progressSnap.skippedItems.toLocaleString() }}
              </span>
              <span v-if="progressSnap.failedItems > 0" class="text-rose-500">
                Error: {{ progressSnap.failedItems.toLocaleString() }}
              </span>
            </div>
          </div>

          <!-- Per-Table Checklist -->
          <div
            v-if="progressSnap && progressSnap.tables.length > 0"
            class="rounded-xl border border-slate-200 dark:border-slate-800 max-h-64 overflow-y-auto divide-y divide-slate-100 dark:divide-slate-800/70"
          >
            <div
              v-for="(tbl, idx) in progressSnap.tables"
              :key="tbl.name"
              class="px-3 py-2 flex items-center justify-between gap-3 text-xs transition"
              :class="
                tbl.status === 'running'
                  ? 'bg-blue-500/10 text-blue-700 dark:text-blue-300 font-semibold'
                  : tbl.status === 'done'
                    ? 'text-slate-600 dark:text-slate-300'
                    : tbl.status === 'error'
                      ? 'bg-rose-500/5 text-rose-600 dark:text-rose-300'
                      : 'text-slate-400'
              "
            >
              <div class="flex items-center gap-2 min-w-0">
                <CheckCircle2 v-if="tbl.status === 'done'" class="w-4 h-4 text-emerald-500 shrink-0" />
                <Loader2 v-else-if="tbl.status === 'running'" class="w-4 h-4 animate-spin text-blue-500 shrink-0" />
                <AlertTriangle v-else-if="tbl.status === 'error'" class="w-4 h-4 text-rose-500 shrink-0" />
                <Clock v-else class="w-3.5 h-3.5 text-slate-400 shrink-0" />
                <span class="text-[10px] font-mono text-slate-400 shrink-0">{{ idx + 1 }}.</span>
                <span class="font-mono truncate">{{ tbl.name }}</span>
              </div>
              <div class="flex items-center gap-2 shrink-0 font-mono text-[11px]">
                <span>
                  {{ (tbl.executedStatements + tbl.skippedStatements + tbl.failedStatements).toLocaleString() }}
                  / {{ tbl.totalStatements.toLocaleString() }}
                </span>
                <span
                  class="px-1.5 py-0.5 rounded text-[10px] font-sans font-semibold"
                  :class="
                    tbl.status === 'done'
                      ? 'bg-emerald-500/15 text-emerald-500'
                      : tbl.status === 'running'
                        ? 'bg-blue-500/15 text-blue-500'
                        : tbl.status === 'error'
                          ? 'bg-rose-500/15 text-rose-500'
                          : 'bg-slate-200 dark:bg-slate-800 text-slate-400'
                  "
                >
                  {{
                    tbl.status === 'done'
                      ? 'Selesai'
                      : tbl.status === 'running'
                        ? 'Memproses…'
                        : tbl.status === 'error'
                          ? `Error (${tbl.failedStatements})`
                          : 'Menunggu'
                  }}
                </span>
              </div>
            </div>
          </div>
        </div>
      </div>

      <!-- STEP 1: SOURCE & PREVIEW -->
      <div v-if="step === 1" class="space-y-4 max-w-5xl mx-auto">
        <div class="grid grid-cols-12 gap-3 items-end p-4 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/70 dark:bg-surface-900">
          <div class="col-span-3">
            <label class="block font-medium mb-1">Source Format</label>
            <select
              v-model="source.format"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
            >
              <option value="csv">CSV (Delimited)</option>
              <option value="tsv">TSV (Tab-Separated)</option>
              <option value="xlsx">Excel Workbook (.xlsx)</option>
              <option value="json">JSON Array (.json)</option>
              <option value="sql">SQL Script / Dump (.sql)</option>
            </select>
          </div>

          <div v-if="source.format === 'csv'" class="col-span-2">
            <label class="block font-medium mb-1">Delimiter</label>
            <select
              v-model="source.delimiter"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
            >
              <option value="">Auto-detect</option>
              <option value=",">Comma (,)</option>
              <option value=";">Semicolon (;)</option>
              <option value="|">Pipe (|)</option>
              <option value="\t">Tab (\t)</option>
            </select>
          </div>

          <div v-if="['csv', 'tsv', 'xlsx'].includes(source.format)" class="col-span-2 pb-2">
            <label class="inline-flex items-center gap-2 cursor-pointer">
              <input v-model="source.hasHeader" type="checkbox" class="rounded" />
              <span>First row is Header</span>
            </label>
          </div>

          <div class="col-span-5 flex items-center gap-2 justify-end">
            <button
              type="button"
              class="px-3.5 py-2 rounded-lg bg-blue-600 hover:bg-blue-500 text-white font-semibold inline-flex items-center gap-1.5"
              @click="chooseFile"
            >
              <FolderOpen class="w-4 h-4" />
              Choose File…
            </button>
            <button
              type="button"
              class="px-3 py-2 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1.5"
              @click="pasteMode = !pasteMode"
            >
              <ClipboardPaste class="w-4 h-4" />
              Paste Clipboard
            </button>
          </div>
        </div>

        <div v-if="pasteMode" class="space-y-2">
          <textarea
            v-model="source.rawText"
            rows="5"
            placeholder="Paste CSV, TSV, JSON array, or SQL script here..."
            class="w-full rounded-xl border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 p-3 font-mono text-[11px]"
          />
          <div class="flex justify-end">
            <button
              type="button"
              class="px-3.5 py-1.5 rounded-lg bg-emerald-600 text-white font-semibold"
              @click="source.filePath = null; source.contentBase64 = null; loadPreview()"
            >
              Parse Pasted Content
            </button>
          </div>
        </div>

        <div v-if="preview" class="space-y-3">
          <div class="flex items-center justify-between">
            <div class="flex items-center gap-3 text-slate-500">
              <span v-if="sourceFileName" class="font-semibold text-slate-800 dark:text-slate-100 inline-flex items-center gap-1">
                <FileSpreadsheet class="w-4 h-4 text-emerald-500" />
                {{ sourceFileName }}
              </span>
              <span>Detected rows/items: <strong>{{ preview.totalRows }}</strong></span>
              <span>Columns: <strong>{{ preview.sourceColumns.length }}</strong></span>
            </div>

            <button
              type="button"
              class="px-4 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 text-white font-semibold inline-flex items-center gap-1.5"
              @click="source.format === 'sql' ? goToStep3() : (step = 2)"
            >
              Next: Configure Target
              <ArrowRight class="w-3.5 h-3.5" />
            </button>
          </div>

          <div class="rounded-xl border border-slate-200 dark:border-slate-800 overflow-auto max-h-80">
            <table class="w-full border-collapse font-mono text-[11px]">
              <thead class="sticky top-0 bg-slate-100 dark:bg-surface-850 border-b border-slate-200 dark:border-slate-700">
                <tr>
                  <th
                    v-for="col in preview.sourceColumns"
                    :key="col"
                    class="py-2 px-3 text-left font-semibold"
                  >
                    {{ col }}
                  </th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="(row, rIdx) in preview.sampleRows"
                  :key="rIdx"
                  class="border-b border-slate-100 dark:border-slate-800/70"
                >
                  <td
                    v-for="(cell, cIdx) in row"
                    :key="cIdx"
                    class="py-1.5 px-3 max-w-xs truncate"
                  >
                    {{ cell === null ? 'NULL' : String(cell) }}
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
      </div>

      <!-- STEP 2: TARGET & COLUMN MAPPING -->
      <div v-else-if="step === 2" class="space-y-4 max-w-5xl mx-auto">
        <div class="p-4 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/70 dark:bg-surface-900 grid grid-cols-12 gap-3 items-end">
          <div class="col-span-4">
            <label class="block font-medium mb-1">Target Database</label>
            <input
              v-model="targetDatabase"
              type="text"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
            />
          </div>
          <div class="col-span-5">
            <label class="block font-medium mb-1">Target Table</label>
            <datalist id="import-target-tables">
              <option v-for="t in knownTables" :key="t" :value="t" />
            </datalist>
            <input
              v-model="targetTable"
              list="import-target-tables"
              type="text"
              placeholder="existing_or_new_table"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
              @change="autoMatchExistingTableColumns"
            />
          </div>
          <div class="col-span-3 pb-1.5">
            <label class="inline-flex items-center gap-2 cursor-pointer font-medium text-emerald-600 dark:text-emerald-400">
              <input v-model="createTableIfNew" type="checkbox" class="rounded" />
              <span>Create as New Table</span>
            </label>
          </div>
        </div>

        <!-- Mapping Templates Bar -->
        <div class="flex items-center justify-between gap-2">
          <div class="flex items-center gap-2 flex-wrap">
            <span class="inline-flex items-center gap-1 text-slate-400">
              <Bookmark class="w-3.5 h-3.5" />
              Templates:
            </span>
            <div
              v-for="tpl in templates"
              :key="tpl.id"
              class="inline-flex items-center gap-1 px-2 py-0.5 rounded bg-slate-200 dark:bg-slate-800"
            >
              <button type="button" class="hover:underline font-medium" @click="applyTemplate(tpl)">
                {{ tpl.name }}
              </button>
              <button type="button" class="text-rose-500" @click="deleteTemplate(tpl.id)">
                <Trash2 class="w-3 h-3" />
              </button>
            </div>
          </div>

          <div class="flex items-center gap-1.5">
            <input
              v-model="templateNameDraft"
              type="text"
              placeholder="Save mapping as template..."
              class="rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2.5 py-1"
            />
            <button
              type="button"
              class="px-2.5 py-1 rounded border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
              @click="saveCurrentTemplate"
            >
              <Save class="w-3 h-3" />
              Save
            </button>
          </div>
        </div>

        <!-- Column Mapping Grid -->
        <table class="w-full border-collapse font-mono text-[11px]">
          <thead>
            <tr class="border-b border-slate-200 dark:border-slate-700 text-left text-slate-500">
              <th class="py-2 px-2">Import</th>
              <th class="py-2 px-2">Source Column</th>
              <th class="py-2 px-2">Target Column</th>
              <th class="py-2 px-2">Target SQL Type</th>
              <th class="py-2 px-2">Empty → NULL</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="m in mappings"
              :key="m.sourceIndex"
              class="border-b border-slate-100 dark:border-slate-800/70"
            >
              <td class="py-1.5 px-2">
                <input v-model="m.include" type="checkbox" class="rounded" />
              </td>
              <td class="py-1.5 px-2 text-slate-400">{{ m.sourceName }}</td>
              <td class="py-1.5 px-2">
                <input
                  v-model="m.targetName"
                  type="text"
                  class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1"
                />
              </td>
              <td class="py-1.5 px-2">
                <input
                  v-model="m.targetType"
                  type="text"
                  class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 text-sky-500"
                />
              </td>
              <td class="py-1.5 px-2">
                <input v-model="m.emptyAsNull" type="checkbox" class="rounded" />
              </td>
            </tr>
          </tbody>
        </table>

        <div class="flex justify-end">
          <button
            type="button"
            class="px-4 py-2 rounded-lg bg-blue-600 hover:bg-blue-500 text-white font-semibold inline-flex items-center gap-1.5"
            @click="goToStep3"
          >
            Next: Strategy & SQL Preview
            <ArrowRight class="w-3.5 h-3.5" />
          </button>
        </div>
      </div>

      <!-- STEP 3: STRATEGY, PREVIEW & EXECUTION -->
      <div v-else-if="step === 3" class="space-y-4 max-w-5xl mx-auto">
        <div
          v-if="source.format !== 'sql'"
          class="p-4 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/70 dark:bg-surface-900 grid grid-cols-3 gap-4"
        >
          <div>
            <label class="block font-medium mb-1">Import Strategy</label>
            <select
              v-model="strategy"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
            >
              <option value="insert">Insert / Append Only</option>
              <option value="ignore_duplicates">Ignore Duplicate Keys</option>
              <option value="upsert">Upsert (Update on Conflict)</option>
              <option value="truncate_insert">Truncate Target Table then Insert</option>
            </select>
          </div>

          <div>
            <label class="block font-medium mb-1">Batch Size (rows / query)</label>
            <input
              v-model.number="batchSize"
              type="number"
              min="1"
              max="2000"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
            />
          </div>

          <div>
            <label class="block font-medium mb-1">Row Error Policy</label>
            <select
              v-model="errorPolicy"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
            >
              <option value="skip_log">Skip Failed Rows & Log Reason</option>
              <option value="abort">Stop Immediately on First Error</option>
            </select>
          </div>

          <div v-if="strategy === 'upsert'" class="col-span-3">
            <label class="block font-medium mb-1">Conflict / Primary Key Column(s) (comma-separated)</label>
            <input
              v-model="conflictKeyInput"
              type="text"
              placeholder="id"
              class="w-64 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
            />
          </div>
        </div>

        <div
          v-if="strategy === 'truncate_insert'"
          class="p-3 rounded-xl border border-rose-500/40 bg-rose-500/10 text-rose-500 flex items-center justify-between"
        >
          <span class="inline-flex items-center gap-2 font-semibold">
            <AlertTriangle class="w-4 h-4" />
            TRUNCATE will permanently delete all existing rows in '{{ targetTable }}' before importing!
          </span>
          <label class="inline-flex items-center gap-2 cursor-pointer font-semibold">
            <input v-model="confirmTruncate" type="checkbox" class="rounded" />
            <span>I confirm truncating '{{ targetTable }}'</span>
          </label>
        </div>

        <!-- Dynamic & Integrity Controls (applies to SQL & structured formats) -->
        <div class="p-4 rounded-xl border border-emerald-500/30 bg-emerald-500/5 grid grid-cols-1 md:grid-cols-2 gap-3">
          <label class="flex items-start gap-2.5 cursor-pointer">
            <input v-model="tolerantMode" type="checkbox" class="rounded mt-0.5" />
            <div>
              <div class="font-semibold text-slate-800 dark:text-slate-100 inline-flex items-center gap-1.5">
                <ShieldCheck class="w-3.5 h-3.5 text-emerald-500" />
                Dynamic Tolerant Mode (Masuk Tanpa Error)
              </div>
              <p class="text-[11px] text-slate-500 dark:text-slate-400 mt-0.5">
                Otomatis menangani nilai kosong, tipe data, duplikat, tabel yang sudah ada, dan strict SQL mode agar data tetap masuk.
              </p>
            </div>
          </label>

          <label class="flex items-start gap-2.5 cursor-pointer">
            <input v-model="disableFkChecks" type="checkbox" class="rounded mt-0.5" />
            <div>
              <div class="font-semibold text-slate-800 dark:text-slate-100 inline-flex items-center gap-1.5">
                <Info class="w-3.5 h-3.5 text-amber-500" />
                Bypass Foreign Key &amp; Audit Kekurangan Data
              </div>
              <p class="text-[11px] text-slate-500 dark:text-slate-400 mt-0.5">
                Nonaktifkan sementara cek Foreign Key saat impor, lalu tampilkan konfirmasi info data referensi yang kurang setelah data masuk.
              </p>
            </div>
          </label>

          <label class="flex items-start gap-2.5 cursor-pointer">
            <input v-model="replaceExistingTables" type="checkbox" class="rounded mt-0.5" />
            <div>
              <div class="font-semibold text-slate-800 dark:text-slate-100 inline-flex items-center gap-1.5">
                <Trash2 class="w-3.5 h-3.5 text-amber-500" />
                Replace Tabel yang Sudah Ada (DROP TABLE IF EXISTS)
              </div>
              <p class="text-[11px] text-slate-500 dark:text-slate-400 mt-0.5">
                Hapus tabel lama sebelum membuat ulang tabel dari file impor agar struktur &amp; data terganti bersih.
              </p>
            </div>
          </label>

          <label class="flex items-start gap-2.5 cursor-pointer">
            <input
              :checked="errorPolicy === 'abort'"
              type="checkbox"
              class="rounded mt-0.5"
              @change="errorPolicy = ($event.target as HTMLInputElement).checked ? 'abort' : 'skip_log'"
            />
            <div>
              <div class="font-semibold text-slate-800 dark:text-slate-100 inline-flex items-center gap-1.5">
                <AlertTriangle class="w-3.5 h-3.5 text-rose-500" />
                Stop Otomatis Jika Terjadi Error
              </div>
              <p class="text-[11px] text-slate-500 dark:text-slate-400 mt-0.5">
                Hentikan proses impor seketika begitu ada statement/baris yang gagal (tidak bisa dipulihkan).
              </p>
            </div>
          </label>
        </div>

        <div class="space-y-1.5">
          <div class="font-semibold text-slate-500">Generated SQL Preview (Sample Batch)</div>
          <pre class="p-3.5 rounded-xl bg-slate-950 text-emerald-300 font-mono text-[11px] max-h-52 overflow-auto">{{ sqlPreviewStatements.join('\n\n') }}</pre>
        </div>

        <div class="flex justify-end">
          <button
            type="button"
            :disabled="executing"
            class="px-5 py-2 rounded-lg bg-emerald-600 hover:bg-emerald-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-2"
            @click="runImportNow"
          >
            <Loader2 v-if="executing" class="w-4 h-4 animate-spin" />
            <Play v-else class="w-4 h-4 fill-current" />
            {{ executing ? 'Importing…' : 'Start Import Execution' }}
          </button>
        </div>

        <!-- Execution Summary Report -->
        <div
          v-if="report"
          class="p-4 rounded-xl border border-emerald-500/40 bg-emerald-500/5 space-y-3"
        >
          <div class="flex items-center justify-between flex-wrap gap-2">
            <div class="flex items-center gap-2 font-bold text-sm text-emerald-600 dark:text-emerald-400">
              <CheckCircle2 class="w-5 h-5" />
              Import Completed in {{ report.durationMs }} ms
            </div>
            <div class="flex items-center gap-4 font-mono">
              <span>Source: <strong>{{ report.totalSourceRows }}</strong></span>
              <span class="text-emerald-500">Inserted: <strong>{{ report.insertedRows }}</strong></span>
              <span class="text-amber-500">Skipped: <strong>{{ report.skippedRows }}</strong></span>
              <span v-if="report.notices && report.notices.length > 0" class="text-sky-500">
                Notices: <strong>{{ report.notices.length }}</strong>
              </span>
              <span class="text-rose-500">Failed: <strong>{{ report.failedRows }}</strong></span>
            </div>
          </div>

          <!-- Missing Data / Adjustment Confirmation Notices -->
          <div v-if="report.notices && report.notices.length > 0" class="space-y-2">
            <div class="flex items-center justify-between">
              <div class="font-semibold text-amber-600 dark:text-amber-400 inline-flex items-center gap-1.5">
                <AlertTriangle class="w-4 h-4" />
                Konfirmasi Info Kekurangan &amp; Penyesuaian Data ({{ report.notices.length }})
              </div>
              <span class="px-2 py-0.5 rounded-full text-[10px] font-semibold bg-emerald-500/15 text-emerald-600 dark:text-emerald-400 border border-emerald-500/30">
                Data Tetap Masuk
              </span>
            </div>
            <div class="max-h-56 overflow-auto rounded-lg border border-amber-500/30 bg-slate-950 p-3 space-y-2">
              <div
                v-for="(notice, nIdx) in report.notices"
                :key="nIdx"
                class="p-2.5 rounded-lg border text-[11px] space-y-1"
                :class="
                  notice.severity === 'warning'
                    ? 'border-amber-500/30 bg-amber-500/10 text-amber-200'
                    : 'border-sky-500/30 bg-sky-500/10 text-sky-200'
                "
              >
                <div class="flex items-center gap-2 flex-wrap">
                  <span
                    class="px-1.5 py-0.5 rounded font-semibold text-[10px]"
                    :class="
                      notice.severity === 'warning'
                        ? 'bg-amber-500/20 text-amber-300'
                        : 'bg-sky-500/20 text-sky-300'
                    "
                  >
                    {{ noticeCategoryLabel(notice.category) }}
                  </span>
                  <span v-if="notice.table" class="font-mono text-slate-300">
                    {{ notice.table }}<template v-if="notice.column">.{{ notice.column }}</template>
                  </span>
                  <span class="ml-auto font-mono text-[10px] text-slate-400">
                    {{ notice.affectedCount }} baris/item
                  </span>
                </div>
                <div class="leading-relaxed">{{ notice.message }}</div>
                <div v-if="notice.detail" class="font-mono text-[10px] text-slate-400 break-all">
                  {{ notice.detail }}
                </div>
              </div>
            </div>
          </div>

          <div v-if="report.errors.length > 0" class="space-y-1">
            <div class="font-semibold text-rose-500">Failed Row Log:</div>
            <div class="max-h-40 overflow-auto rounded bg-slate-950 p-2.5 font-mono text-[11px] text-rose-300 space-y-1">
              <div v-for="err in report.errors" :key="err.rowNumber">
                Row #{{ err.rowNumber }}: {{ err.reason }}
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
