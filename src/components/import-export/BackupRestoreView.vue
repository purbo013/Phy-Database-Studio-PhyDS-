<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  FolderOpen,
  HardDriveDownload,
  HardDriveUpload,
  Info,
  Loader2,
  RefreshCw,
  Terminal,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { isTauriRuntime, pickUploadFileDialog, triggerBase64Download } from '@/services/platform';
import { formatBytes } from '@/services/sqlTools';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import type {
  BackupResult,
  NativeToolStatus,
  RestoreResult,
  WorkspaceTab,
} from '@/types/database';

const props = defineProps<{ tab: WorkspaceTab }>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const toasts = useToastStore();

const session = computed(() =>
  connStore.sessions.find((s) => s.sessionId === props.tab.sessionId) ?? connStore.activeSession,
);

const mode = ref<'backup' | 'restore'>('backup');
const checkingTools = ref(false);
const running = ref(false);
const tools = ref<NativeToolStatus[]>([]);

const availableSchemas = ref<string[]>([]);

const backupForm = reactive({
  database: '',
  schema: '',
  includeStructure: true,
  includeData: true,
  preferNativeCli: true,
  compressGzip: false,
});
const backupResult = ref<BackupResult | null>(null);

const restoreFileName = ref('');
const restoreForm = reactive({
  targetDatabase: '',
  filePath: null as string | null,
  contentBase64: null as string | null,
  isGzipped: false,
  preferNativeCli: true,
  confirmedOverwrite: false,
});
const restoreResult = ref<RestoreResult | null>(null);

async function loadTools() {
  checkingTools.value = true;
  try {
    tools.value = await backendApi.detectNativeBackupTools();
  } finally {
    checkingTools.value = false;
  }
}

async function loadSchemas() {
  if (!session.value?.capabilities.supportsSchemas) {
    availableSchemas.value = [];
    return;
  }
  try {
    const items = await backendApi.listSchemas(
      session.value.sessionId,
      backupForm.database || null,
    );
    availableSchemas.value = items
      .map((s) => s.name)
      .filter((n) => n !== 'pg_catalog' && n !== 'information_schema');
  } catch {
    availableSchemas.value = [];
  }
}

onMounted(() => {
  const db = props.tab.database ?? connStore.activeDatabase ?? '';
  backupForm.database = db;
  backupForm.schema = props.tab.schema ?? '';
  restoreForm.targetDatabase = db;
  loadTools();
  loadSchemas();
});

async function handleRunBackup() {
  if (!session.value) return;
  let outputFilePath: string | null = null;
  if (isTauriRuntime()) {
    const { save } = await import('@tauri-apps/plugin-dialog');
    const ext = backupForm.compressGzip ? 'gz' : 'sql';
    const defaultName = backupForm.compressGzip
      ? `${backupForm.database || 'backup'}.sql.gz`
      : `${backupForm.database || 'backup'}.sql`;
    const picked = await save({
      defaultPath: defaultName,
      filters: [{ name: 'Database Backup', extensions: [ext] }],
    });
    if (!picked) return;
    outputFilePath = picked;
  }

  running.value = true;
  backupResult.value = null;
  try {
    const res = await backendApi.runDatabaseBackup(session.value.sessionId, {
      database: backupForm.database || null,
      schema: backupForm.schema || null,
      tables: [],
      includeStructure: backupForm.includeStructure,
      includeData: backupForm.includeData,
      preferNativeCli: backupForm.preferNativeCli,
      compressGzip: backupForm.compressGzip,
      outputFilePath,
    });
    backupResult.value = res;
    if (res.downloadBase64) {
      triggerBase64Download(
        res.downloadBase64,
        res.suggestedFileName,
        backupForm.compressGzip ? 'application/gzip' : 'application/sql',
      );
    }
    toasts.push({
      kind: 'success',
      title: `Backup finished via ${res.methodUsed}`,
      detail: `${formatBytes(res.sizeBytes)} in ${res.durationMs} ms`,
    });
  } catch (e) {
    const err = normalizeAppError(e);
    toasts.push({ kind: 'error', title: err.message, detail: err.detail });
  } finally {
    running.value = false;
  }
}

async function chooseRestoreFile() {
  const picked = await pickUploadFileDialog(['sql', 'gz']);
  if (!picked) return;
  restoreFileName.value = picked.name;
  restoreForm.filePath = picked.filePath ?? null;
  restoreForm.contentBase64 = picked.base64Content ?? null;
  restoreForm.isGzipped = picked.name.toLowerCase().endsWith('.gz');
}

async function handleRunRestore() {
  if (!session.value) return;
  if (!restoreForm.confirmedOverwrite) {
    toasts.push({
      kind: 'warning',
      title: 'Please check the overwrite confirmation box before restoring',
    });
    return;
  }

  running.value = true;
  restoreResult.value = null;
  try {
    const res = await backendApi.runDatabaseRestore(session.value.sessionId, {
      targetDatabase: restoreForm.targetDatabase || null,
      filePath: restoreForm.filePath,
      contentBase64: restoreForm.contentBase64,
      rawSql: null,
      isGzipped: restoreForm.isGzipped,
      preferNativeCli: restoreForm.preferNativeCli,
      confirmedOverwrite: restoreForm.confirmedOverwrite,
    });
    restoreResult.value = res;
    await connStore.loadDatabases(session.value.sessionId, true);
    await connStore.loadObjects(
      session.value.sessionId,
      restoreForm.targetDatabase || connStore.activeDatabase,
      connStore.activeSchema,
      true,
    );
    toasts.push({
      kind: res.warnings.length > 0 ? 'warning' : 'success',
      title: `Restore completed (${res.statementsExecuted} statement(s) in ${res.durationMs} ms)`,
    });
  } catch (e) {
    const err = normalizeAppError(e);
    toasts.push({ kind: 'error', title: err.message, detail: err.detail });
  } finally {
    running.value = false;
  }
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-950 text-xs">
    <!-- Top Bar -->
    <div class="px-4 py-2.5 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between select-none">
      <div class="flex items-center gap-4">
        <button
          type="button"
          class="py-1 border-b-2 font-semibold inline-flex items-center gap-1.5"
          :class="mode === 'backup' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500'"
          @click="mode = 'backup'"
        >
          <HardDriveDownload class="w-4 h-4" />
          Database Backup
        </button>
        <button
          type="button"
          class="py-1 border-b-2 font-semibold inline-flex items-center gap-1.5"
          :class="mode === 'restore' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500'"
          @click="mode = 'restore'"
        >
          <HardDriveUpload class="w-4 h-4" />
          Database Restore
        </button>
      </div>

      <button
        type="button"
        class="px-2.5 py-1 rounded border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
        @click="loadTools"
      >
        <RefreshCw class="w-3 h-3" :class="checkingTools ? 'animate-spin text-blue-500' : ''" />
        Re-detect CLI Tools
      </button>
    </div>

    <IndeterminateBar :active="checkingTools || running" />

    <div class="flex-1 min-h-0 overflow-auto p-5 space-y-5 relative">
      <!-- Visible Loading Overlay -->
      <div
        v-if="running"
        class="absolute inset-0 z-20 bg-white/75 dark:bg-surface-950/75 backdrop-blur-xs flex items-center justify-center"
      >
        <div class="px-4 py-3 rounded-xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-lg flex items-center gap-3">
          <Loader2 class="w-5 h-5 animate-spin text-blue-500" />
          <div>
            <div class="font-semibold">
              {{ mode === 'backup' ? 'Creating database backup dump…' : 'Restoring SQL dump into target database…' }}
            </div>
            <div v-if="activityStore.primaryElapsedLabel" class="font-mono text-[11px] text-blue-500">
              Elapsed: {{ activityStore.primaryElapsedLabel }}
            </div>
          </div>
        </div>
      </div>

      <!-- Native CLI Utility Detection Card (Spec Section 10) -->
      <div class="max-w-4xl mx-auto p-3.5 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/70 dark:bg-surface-900 space-y-2">
        <div class="flex items-center gap-2 font-semibold text-slate-600 dark:text-slate-300">
          <Terminal class="w-4 h-4 text-blue-500" />
          Official Engine CLI Utilities Status
        </div>
        <div class="grid grid-cols-5 gap-2">
          <div
            v-for="t in tools"
            :key="t.name"
            class="p-2 rounded-lg border font-mono text-[11px]"
            :class="
              t.available
                ? 'border-emerald-500/40 bg-emerald-500/10 text-emerald-600 dark:text-emerald-300'
                : 'border-slate-200 dark:border-slate-800 text-slate-400'
            "
          >
            <div class="font-bold">{{ t.name }}</div>
            <div class="text-[10px] truncate" :title="t.version ?? 'Not found in PATH'">
              {{ t.available ? t.version : 'Not installed (uses built-in driver)' }}
            </div>
          </div>
        </div>
      </div>

      <!-- BACKUP VIEW -->
      <div v-if="mode === 'backup'" class="max-w-4xl mx-auto space-y-4">
        <div class="p-4 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/60 dark:bg-surface-900 space-y-3">
          <div class="flex flex-wrap gap-4">
            <div>
              <label class="block font-medium mb-1">Database to Backup</label>
              <input
                v-model="backupForm.database"
                type="text"
                placeholder="Active database"
                class="w-72 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
                @change="loadSchemas"
              />
            </div>

            <div v-if="session?.capabilities.supportsSchemas">
              <label class="block font-medium mb-1">Schema</label>
              <select
                v-model="backupForm.schema"
                class="w-60 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
              >
                <option value="">All Schemas (Full Database)</option>
                <option v-for="sch in availableSchemas" :key="sch" :value="sch">
                  {{ sch }}
                </option>
              </select>
            </div>
          </div>

          <div class="space-y-2 pt-1">
            <label class="flex items-center gap-2 cursor-pointer">
              <input v-model="backupForm.includeStructure" type="checkbox" class="rounded" />
              <span>Include Structure (DDL Tables / Views)</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer">
              <input v-model="backupForm.includeData" type="checkbox" class="rounded" />
              <span>Include Row Data</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer">
              <input v-model="backupForm.preferNativeCli" type="checkbox" class="rounded" />
              <span>Prefer Official Native CLI (<code>mysqldump --single-transaction</code> / <code>pg_dump</code>) when installed</span>
            </label>
            <label class="flex items-center gap-2 cursor-pointer">
              <input v-model="backupForm.compressGzip" type="checkbox" class="rounded" />
              <span>Compress Backup with GZIP (<code>.sql.gz</code>)</span>
            </label>
          </div>

          <div class="pt-2">
            <button
              type="button"
              :disabled="running"
              class="px-4 py-2 rounded-lg bg-blue-600 hover:bg-blue-500 text-white font-semibold inline-flex items-center gap-1.5"
              @click="handleRunBackup"
            >
              <Archive class="w-4 h-4" />
              Start Backup Now
            </button>
          </div>
        </div>

        <div
          v-if="backupResult"
          class="p-4 rounded-xl border border-emerald-500/40 bg-emerald-500/10 space-y-1.5"
        >
          <div class="font-bold text-emerald-600 dark:text-emerald-300 flex items-center gap-2">
            <CheckCircle2 class="w-4 h-4" />
            Backup Succeeded ({{ formatBytes(backupResult.sizeBytes) }} in {{ backupResult.durationMs }} ms)
          </div>
          <div>Method: <strong>{{ backupResult.methodUsed }}</strong></div>
          <div class="flex items-center gap-1.5 text-[11px] text-slate-600 dark:text-slate-300">
            <Info class="w-3.5 h-3.5 text-blue-500 shrink-0" />
            <span>{{ backupResult.consistencyNote }}</span>
          </div>
        </div>
      </div>

      <!-- RESTORE VIEW -->
      <div v-else class="max-w-4xl mx-auto space-y-4">
        <div class="p-4 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/60 dark:bg-surface-900 space-y-3">
          <div class="grid grid-cols-2 gap-3">
            <div>
              <label class="block font-medium mb-1">Target Database</label>
              <input
                v-model="restoreForm.targetDatabase"
                type="text"
                class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
              />
            </div>
            <div>
              <label class="block font-medium mb-1">Backup File (.sql or .sql.gz)</label>
              <div class="flex items-center gap-2">
                <input
                  :value="restoreFileName || restoreForm.filePath || ''"
                  readonly
                  type="text"
                  placeholder="Choose a .sql or .sql.gz dump..."
                  class="flex-1 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
                />
                <button
                  type="button"
                  class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
                  @click="chooseRestoreFile"
                >
                  <FolderOpen class="w-3.5 h-3.5" />
                  Browse
                </button>
              </div>
            </div>
          </div>

          <label class="flex items-center gap-2 cursor-pointer">
            <input v-model="restoreForm.preferNativeCli" type="checkbox" class="rounded" />
            <span>Prefer Official Native CLI (<code>mysql</code> / <code>psql</code>) when installed</span>
          </label>

          <div class="p-3 rounded-lg border border-amber-500/40 bg-amber-500/10 text-amber-600 dark:text-amber-300 space-y-2">
            <div class="font-semibold flex items-center gap-1.5">
              <AlertTriangle class="w-4 h-4 shrink-0" />
              Overwrite Warning
            </div>
            <p class="text-[11px]">
              Restoring a SQL dump may drop, overwrite, or mutate existing tables and rows in
              <strong>{{ restoreForm.targetDatabase || 'the active database' }}</strong>.
            </p>
            <label class="inline-flex items-center gap-2 cursor-pointer font-semibold">
              <input v-model="restoreForm.confirmedOverwrite" type="checkbox" class="rounded" />
              <span>I understand and confirm restoring into '{{ restoreForm.targetDatabase || 'active database' }}'</span>
            </label>
          </div>

          <div>
            <button
              type="button"
              :disabled="running"
              class="px-4 py-2 rounded-lg bg-rose-600 hover:bg-rose-500 text-white font-semibold inline-flex items-center gap-1.5"
              @click="handleRunRestore"
            >
              <HardDriveUpload class="w-4 h-4" />
              Execute Restore
            </button>
          </div>
        </div>

        <div
          v-if="restoreResult"
          class="p-4 rounded-xl border border-emerald-500/40 bg-emerald-500/10 space-y-2"
        >
          <div class="font-bold text-emerald-600 dark:text-emerald-300 flex items-center gap-2">
            <CheckCircle2 class="w-4 h-4" />
            Restore Completed ({{ restoreResult.statementsExecuted }} statements in {{ restoreResult.durationMs }} ms)
          </div>
          <div>Method: <strong>{{ restoreResult.methodUsed }}</strong></div>
          <div v-if="restoreResult.warnings.length > 0" class="p-2.5 rounded bg-slate-950 text-amber-300 font-mono text-[11px] max-h-36 overflow-auto">
            <div v-for="(w, i) in restoreResult.warnings" :key="i">{{ w }}</div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
