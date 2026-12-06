<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import {
  CheckCircle2,
  Download,
  FileArchive,
  FileSpreadsheet,
  Loader2,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { isTauriRuntime, triggerBase64Download } from '@/services/platform';
import { formatBytes } from '@/services/sqlTools';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import type { RichExportRequest, RichExportResult, WorkspaceTab } from '@/types/database';

const props = defineProps<{ tab: WorkspaceTab }>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const toasts = useToastStore();

const session = computed(() =>
  connStore.sessions.find((s) => s.sessionId === props.tab.sessionId) ?? connStore.activeSession,
);

const loadingMeta = ref(false);
const exporting = ref(false);
const availableTables = ref<string[]>([]);
const selectedTables = ref<string[]>([]);
const availableColumns = ref<string[]>([]);
const selectedColumns = ref<string[]>([]);

const form = reactive<Omit<RichExportRequest, 'tables' | 'selectedColumns'>>({
  database: '',
  schema: '',
  format: 'csv',
  includeStructure: true,
  includeData: true,
  includeDropTable: false,
  delimiter: ',',
  compression: 'none',
  maxRowsPerTable: 25000,
  outputFilePath: null,
});

const lastResult = ref<RichExportResult | null>(null);

async function loadTables() {
  if (!session.value) return;
  loadingMeta.value = true;
  try {
    form.database = props.tab.database ?? connStore.activeDatabase ?? '';
    form.schema = props.tab.schema ?? connStore.activeSchema ?? '';
    const objs = await backendApi.listSchemaObjects(
      session.value.sessionId,
      form.database || null,
      form.schema || null,
    );
    availableTables.value = objs.tables.map((t) => t.name);
    if (props.tab.tableRef?.table) {
      selectedTables.value = [props.tab.tableRef.table];
    } else if (availableTables.value.length > 0) {
      selectedTables.value = [availableTables.value[0]];
    }
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loadingMeta.value = false;
  }
}

watch(
  () => selectedTables.value,
  async (tbls) => {
    if (!session.value || tbls.length !== 1) {
      availableColumns.value = [];
      selectedColumns.value = [];
      return;
    }
    try {
      const st = await backendApi.getTableStructure(session.value.sessionId, {
        database: form.database || null,
        schema: form.schema || null,
        table: tbls[0],
      });
      availableColumns.value = st.columns.map((c) => c.name);
      selectedColumns.value = [...availableColumns.value];
    } catch {
      availableColumns.value = [];
    }
  },
  { deep: true },
);

onMounted(loadTables);

function toggleTable(name: string) {
  if (selectedTables.value.includes(name)) {
    selectedTables.value = selectedTables.value.filter((t) => t !== name);
  } else {
    selectedTables.value = [...selectedTables.value, name];
  }
}

function toggleColumn(name: string) {
  if (selectedColumns.value.includes(name)) {
    selectedColumns.value = selectedColumns.value.filter((c) => c !== name);
  } else {
    selectedColumns.value = [...selectedColumns.value, name];
  }
}

async function runExport() {
  if (!session.value) return;
  if (selectedTables.value.length === 0) {
    toasts.push({ kind: 'warning', title: 'Select at least one table to export' });
    return;
  }

  let outputFilePath: string | null = null;
  if (isTauriRuntime()) {
    const { save } = await import('@tauri-apps/plugin-dialog');
    const baseExt =
      form.format === 'sql_dump' || form.format === 'sql_insert' ? 'sql' : form.format;
    const finalExt =
      form.compression === 'zip'
        ? 'zip'
        : form.compression === 'gzip'
        ? 'gz'
        : baseExt;
    const baseName =
      selectedTables.value.length === 1 ? selectedTables.value[0] : form.database || 'export';
    const picked = await save({
      defaultPath: `${baseName}.${finalExt}`,
      filters: [{ name: finalExt.toUpperCase(), extensions: [finalExt] }],
    });
    if (!picked) return;
    outputFilePath = picked;
  }

  exporting.value = true;
  lastResult.value = null;
  try {
    const res = await backendApi.executeRichExport(session.value.sessionId, {
      ...form,
      tables: selectedTables.value,
      selectedColumns:
        selectedTables.value.length === 1 && selectedColumns.value.length > 0
          ? selectedColumns.value
          : null,
      outputFilePath,
    });
    lastResult.value = res;
    if (res.downloadBase64) {
      triggerBase64Download(res.downloadBase64, res.suggestedFileName, res.mimeType);
    }
    toasts.push({
      kind: 'success',
      title: `Exported ${res.suggestedFileName} (${formatBytes(res.bytesWritten)})`,
    });
  } catch (e) {
    const err = normalizeAppError(e);
    toasts.push({ kind: 'error', title: err.message, detail: err.detail });
  } finally {
    exporting.value = false;
  }
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-950 text-xs">
    <div class="px-4 py-2.5 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between">
      <div class="flex items-center gap-2">
        <FileSpreadsheet class="w-4 h-4 text-blue-500" />
        <span class="font-semibold text-sm">Data & Schema Export Wizard</span>
      </div>

      <button
        type="button"
        :disabled="exporting || loadingMeta"
        class="px-4 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1.5"
        @click="runExport"
      >
        <Loader2 v-if="exporting" class="w-3.5 h-3.5 animate-spin" />
        <Download v-else class="w-3.5 h-3.5" />
        {{ exporting ? 'Exporting…' : 'Run Export' }}
      </button>
    </div>

    <IndeterminateBar :active="loadingMeta || exporting" />

    <div class="flex-1 min-h-0 overflow-auto p-5 relative">
      <!-- Visible Loading Overlay -->
      <div
        v-if="loadingMeta || exporting"
        class="absolute inset-0 z-20 bg-white/75 dark:bg-surface-950/75 backdrop-blur-xs flex items-center justify-center"
      >
        <div class="px-4 py-3 rounded-xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-lg flex items-center gap-3">
          <Loader2 class="w-5 h-5 animate-spin text-blue-500" />
          <div>
            <div class="font-semibold">
              {{ exporting ? 'Streaming & compressing export archive…' : 'Loading database tables…' }}
            </div>
            <div v-if="activityStore.primaryElapsedLabel" class="font-mono text-[11px] text-blue-500">
              Elapsed: {{ activityStore.primaryElapsedLabel }}
            </div>
          </div>
        </div>
      </div>

      <div class="max-w-5xl mx-auto grid grid-cols-12 gap-5">
        <!-- Left Table & Column Selector -->
        <div class="col-span-5 space-y-4">
          <div class="p-3.5 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/60 dark:bg-surface-900 space-y-2">
            <div class="flex items-center justify-between">
              <span class="font-semibold">Tables ({{ selectedTables.length }} / {{ availableTables.length }})</span>
              <div class="space-x-2 text-[11px] text-blue-500">
                <button type="button" @click="selectedTables = [...availableTables]">All</button>
                <button type="button" @click="selectedTables = []">None</button>
              </div>
            </div>
            <div class="max-h-56 overflow-y-auto space-y-1 font-mono text-[11px]">
              <label
                v-for="t in availableTables"
                :key="t"
                class="flex items-center gap-2 py-0.5 cursor-pointer"
              >
                <input
                  type="checkbox"
                  :checked="selectedTables.includes(t)"
                  class="rounded"
                  @change="toggleTable(t)"
                />
                <span>{{ t }}</span>
              </label>
            </div>
          </div>

          <div
            v-if="selectedTables.length === 1 && availableColumns.length > 0 && form.format !== 'sql_dump'"
            class="p-3.5 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/60 dark:bg-surface-900 space-y-2"
          >
            <div class="font-semibold">Included Columns ({{ selectedColumns.length }})</div>
            <div class="max-h-48 overflow-y-auto space-y-1 font-mono text-[11px]">
              <label
                v-for="c in availableColumns"
                :key="c"
                class="flex items-center gap-2 py-0.5 cursor-pointer"
              >
                <input
                  type="checkbox"
                  :checked="selectedColumns.includes(c)"
                  class="rounded"
                  @change="toggleColumn(c)"
                />
                <span>{{ c }}</span>
              </label>
            </div>
          </div>
        </div>

        <!-- Right Format & Compression Settings -->
        <div class="col-span-7 space-y-4">
          <div class="p-4 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/60 dark:bg-surface-900 space-y-4">
            <div class="grid grid-cols-2 gap-3">
              <div>
                <label class="block font-medium mb-1">Export Format</label>
                <select
                  v-model="form.format"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
                >
                  <option value="csv">CSV (.csv)</option>
                  <option value="tsv">TSV (.tsv)</option>
                  <option value="xlsx">Excel Workbook (.xlsx)</option>
                  <option value="json">JSON (.json)</option>
                  <option value="sql_insert">SQL INSERT Statements (.sql)</option>
                  <option value="sql_dump">Full SQL Schema + Data Dump (.sql)</option>
                </select>
              </div>

              <div>
                <label class="block font-medium mb-1 flex items-center gap-1">
                  <FileArchive class="w-3.5 h-3.5 text-amber-500" />
                  Compression
                </label>
                <select
                  v-model="form.compression"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
                >
                  <option value="none">Uncompressed</option>
                  <option value="gzip">GZIP (.gz)</option>
                  <option value="zip">ZIP Archive (.zip)</option>
                </select>
              </div>
            </div>

            <div class="grid grid-cols-2 gap-3">
              <div>
                <label class="block font-medium mb-1">
                  Max Rows per Table
                  <span v-if="form.format === 'sql_dump'" class="text-slate-400 font-normal">(0 = unlimited)</span>
                </label>
                <input
                  v-model.number="form.maxRowsPerTable"
                  type="number"
                  :min="form.format === 'sql_dump' ? 0 : 1"
                  max="200000"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                />
              </div>

              <div v-if="form.format === 'csv'">
                <label class="block font-medium mb-1">CSV Delimiter</label>
                <select
                  v-model="form.delimiter"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                >
                  <option value=",">Comma (,)</option>
                  <option value=";">Semicolon (;)</option>
                  <option value="|">Pipe (|)</option>
                </select>
              </div>
            </div>

            <div v-if="form.format === 'sql_dump'" class="space-y-2 pt-1">
              <label class="flex items-center gap-2 cursor-pointer">
                <input v-model="form.includeStructure" type="checkbox" class="rounded" />
                <span>Include Full Schema DDL (types/enums, sequences, tables, FKs, indexes, functions, triggers)</span>
              </label>
              <label class="flex items-center gap-2 cursor-pointer">
                <input v-model="form.includeData" type="checkbox" class="rounded" />
                <span>Include Table Data (<code>INSERT INTO</code>) &amp; sequence values</span>
              </label>
              <label class="flex items-center gap-2 cursor-pointer">
                <input v-model="form.includeDropTable" type="checkbox" class="rounded" />
                <span>Include <code>DROP TABLE IF EXISTS</code> (safe order, no <code>CASCADE</code>)</span>
              </label>
            </div>
          </div>

          <div
            v-if="lastResult"
            class="p-4 rounded-xl border border-emerald-500/40 bg-emerald-500/10 text-emerald-600 dark:text-emerald-300 space-y-1"
          >
            <div class="font-bold flex items-center gap-2">
              <CheckCircle2 class="w-4 h-4" />
              Export Succeeded ({{ lastResult.durationMs }} ms)
            </div>
            <div>File: <code>{{ lastResult.savedFilePath ?? lastResult.suggestedFileName }}</code></div>
            <div>Rows: <strong>{{ lastResult.rowsExported }}</strong> · Size: <strong>{{ formatBytes(lastResult.bytesWritten) }}</strong></div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
