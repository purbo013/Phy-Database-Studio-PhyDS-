<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue';
import * as monaco from 'monaco-editor';
import editorWorker from 'monaco-editor/esm/vs/editor/editor.worker?worker';
import { openTextFileDialog, saveTextContentDialog } from '@/services/platform';
import {
  AlertTriangle,
  FolderOpen,
  Gauge,
  Loader2,
  Play,
  PlayCircle,
  RefreshCw,
  Save,
  ShieldAlert,
  Sparkles,
  Square,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import {
  engineToMonacoLanguage,
  extractSqlParameters,
  formatSql,
  SQL_KEYWORDS,
  substituteSqlParameters,
  type SqlParamValue,
} from '@/services/sqlTools';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useSettingsStore } from '@/stores/settingsStore';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type { RiskAnalysis, WorkspaceTab } from '@/types/database';

// Configure Monaco web worker for Vite without needing external CDN
(self as unknown as { MonacoEnvironment?: { getWorker: () => Worker } }).MonacoEnvironment = {
  getWorker() {
    return new editorWorker();
  },
};

const props = defineProps<{
  tab: WorkspaceTab;
}>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const settingsStore = useSettingsStore();
const workspaceStore = useWorkspaceStore();
const toasts = useToastStore();

const editorContainer = ref<HTMLElement | null>(null);
let editorInstance: monaco.editor.IStandaloneCodeEditor | null = null;
let completionDisposable: monaco.IDisposable | null = null;

const pendingRisk = ref<{
  analysis: RiskAnalysis;
  sql: string;
  explain: boolean;
} | null>(null);

const pendingParams = ref<{
  sql: string;
  explain: boolean;
  names: string[];
} | null>(null);
const paramValues = reactive<Record<string, SqlParamValue>>({});

async function runWithBoundParameters() {
  if (!pendingParams.value) return;
  const { sql, explain } = pendingParams.value;
  const bound = substituteSqlParameters(sql, paramValues);
  pendingParams.value = null;
  await prepareAndExecute(bound, explain, false, true);
}

const effectiveSession = computed(() => {
  if (props.tab.sessionId) {
    const found = connStore.sessions.find((s) => s.sessionId === props.tab.sessionId);
    if (found) return found;
  }
  return connStore.activeSession;
});

const isRunning = computed(() => Boolean(props.tab.runningQueryId));

function registerSqlCompletion(lang: string) {
  completionDisposable?.dispose();
  completionDisposable = monaco.languages.registerCompletionItemProvider(lang, {
    provideCompletionItems(model, position) {
      const word = model.getWordUntilPosition(position);
      const range = {
        startLineNumber: position.lineNumber,
        endLineNumber: position.lineNumber,
        startColumn: word.startColumn,
        endColumn: word.endColumn,
      };

      const known = connStore.getKnownIdentifiers(effectiveSession.value?.sessionId);
      const suggestions: monaco.languages.CompletionItem[] = [
        ...SQL_KEYWORDS.map((kw) => ({
          label: kw,
          kind: monaco.languages.CompletionItemKind.Keyword,
          insertText: kw,
          range,
        })),
        ...known.databases.map((db) => ({
          label: db,
          kind: monaco.languages.CompletionItemKind.Module,
          detail: 'Database',
          insertText: db,
          range,
        })),
        ...known.tables.map((tbl) => ({
          label: tbl,
          kind: monaco.languages.CompletionItemKind.Class,
          detail: 'Table / View',
          insertText: tbl,
          range,
        })),
        ...known.columns.map((col) => ({
          label: col,
          kind: monaco.languages.CompletionItemKind.Field,
          detail: 'Column',
          insertText: col,
          range,
        })),
      ];
      return { suggestions };
    },
  });
}

onMounted(() => {
  if (!editorContainer.value) return;
  const lang = engineToMonacoLanguage(effectiveSession.value?.server.engine);
  registerSqlCompletion(lang);

  editorInstance = monaco.editor.create(editorContainer.value, {
    value: props.tab.sqlContent ?? '',
    language: lang,
    theme: settingsStore.isDark ? 'vs-dark' : 'vs',
    automaticLayout: true,
    minimap: { enabled: false },
    fontSize: settingsStore.settings.editorFontSize,
    fontFamily: settingsStore.settings.editorFontFamily,
    tabSize: settingsStore.settings.editorTabSize,
    wordWrap: settingsStore.settings.editorWordWrap ? 'on' : 'off',
    lineNumbers: 'on',
    matchBrackets: 'always',
    scrollBeyondLastLine: false,
    padding: { top: 10, bottom: 10 },
  });

  editorInstance.onDidChangeModelContent(() => {
    const val = editorInstance?.getValue() ?? '';
    props.tab.sqlContent = val;
    props.tab.dirty = true;
  });

  editorInstance.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.Enter, () => {
    runCurrentOrSelected(false);
  });
  editorInstance.addCommand(
    monaco.KeyMod.CtrlCmd | monaco.KeyMod.Shift | monaco.KeyCode.Enter,
    () => {
      runAllScript();
    },
  );
  editorInstance.addCommand(
    monaco.KeyMod.Shift | monaco.KeyMod.Alt | monaco.KeyCode.KeyF,
    () => {
      handleFormatSql();
    },
  );
});

onBeforeUnmount(() => {
  completionDisposable?.dispose();
  editorInstance?.dispose();
});

watch(
  () => props.tab.id,
  () => {
    if (editorInstance && editorInstance.getValue() !== (props.tab.sqlContent ?? '')) {
      editorInstance.setValue(props.tab.sqlContent ?? '');
    }
  },
);

watch(
  () => props.tab.sqlContent,
  (next) => {
    if (editorInstance && next !== undefined && editorInstance.getValue() !== next) {
      editorInstance.setValue(next);
    }
  },
);

watch(
  () => [settingsStore.isDark, settingsStore.settings] as const,
  ([dark, cfg]) => {
    monaco.editor.setTheme(dark ? 'vs-dark' : 'vs');
    editorInstance?.updateOptions({
      fontSize: cfg.editorFontSize,
      fontFamily: cfg.editorFontFamily,
      tabSize: cfg.editorTabSize,
      wordWrap: cfg.editorWordWrap ? 'on' : 'off',
    });
  },
  { deep: true },
);

watch(
  () => effectiveSession.value?.server.engine,
  (eng) => {
    const lang = engineToMonacoLanguage(eng);
    const model = editorInstance?.getModel();
    if (model) {
      monaco.editor.setModelLanguage(model, lang);
      registerSqlCompletion(lang);
    }
  },
);

async function getTargetSql(allScript: boolean): Promise<string> {
  if (!editorInstance) return props.tab.sqlContent ?? '';
  const model = editorInstance.getModel();
  const selection = editorInstance.getSelection();

  if (!allScript && model && selection && !selection.isEmpty()) {
    return model.getValueInRange(selection);
  }
  const full = editorInstance.getValue();
  if (allScript || !model) {
    return full;
  }

  const pos = editorInstance.getPosition();
  const offset = pos ? model.getOffsetAt(pos) : 0;
  const currentStmt = await backendApi.extractStatementAtCursor(full, offset);
  return currentStmt ?? full;
}

async function runCurrentOrSelected(explain = false) {
  const sql = (await getTargetSql(false)).trim();
  await prepareAndExecute(sql, explain);
}

async function runAllScript() {
  const sql = (await getTargetSql(true)).trim();
  await prepareAndExecute(sql, false);
}

async function prepareAndExecute(
  sql: string,
  explain: boolean,
  confirmed = false,
  paramsBound = false,
) {
  if (!sql) {
    toasts.push({ kind: 'warning', title: 'SQL editor is empty' });
    return;
  }
  const session = effectiveSession.value;
  if (!session) {
    toasts.push({
      kind: 'warning',
      title: 'No active database connection',
      suggestion: 'Connect to a database profile in the left sidebar first.',
    });
    return;
  }

  if (!paramsBound) {
    const paramNames = extractSqlParameters(sql);
    if (paramNames.length > 0) {
      for (const name of paramNames) {
        if (!paramValues[name]) {
          paramValues[name] = { value: '', isNull: false, raw: false };
        }
      }
      pendingParams.value = { sql, explain, names: paramNames };
      return;
    }
  }

  try {
    if (!confirmed && !explain) {
      const risk = await backendApi.checkSqlRisk(session.sessionId, sql);
      if (risk.level === 'blocked_read_only') {
        toasts.push({
          kind: 'error',
          title: 'Blocked by Read-Only Mode',
          detail: risk.reasons.join(' '),
        });
        return;
      }
      if (risk.requiresConfirmation && settingsStore.settings.confirmRiskyQueries) {
        pendingRisk.value = { analysis: risk, sql, explain };
        return;
      }
    }

    const queryId = crypto.randomUUID();
    props.tab.runningQueryId = queryId;
    props.tab.lastError = null;
    workspaceStore.bottomDrawerTab = 'results';

    const response = await backendApi.executeSql(
      session.sessionId,
      sql,
      {
        database: connStore.activeDatabase,
        limit: settingsStore.settings.defaultRowLimit,
        timeoutSecs: settingsStore.settings.defaultQueryTimeoutSecs,
        confirmedDestructive: confirmed,
        explain,
        explainAnalyze: false,
      },
      queryId,
    );

    props.tab.lastResponse = response;
    await connStore.refreshSessionState();
  } catch (e) {
    const err = normalizeAppError(e);
    props.tab.lastError = err;
    workspaceStore.bottomDrawerTab = 'messages';
  } finally {
    props.tab.runningQueryId = null;
  }
}

async function confirmRiskyExecution() {
  if (!pendingRisk.value) return;
  const { sql, explain } = pendingRisk.value;
  pendingRisk.value = null;
  await prepareAndExecute(sql, explain, true);
}

async function handleStopQuery() {
  if (!props.tab.runningQueryId) return;
  await backendApi.cancelRunningQuery(props.tab.runningQueryId);
}

function handleFormatSql() {
  if (!editorInstance) return;
  const formatted = formatSql(
    editorInstance.getValue(),
    effectiveSession.value?.server.engine,
    settingsStore.settings.editorTabSize,
  );
  editorInstance.setValue(formatted);
}

async function handleOpenSqlFile() {
  const picked = await openTextFileDialog(['sql', 'txt']);
  if (picked) {
    props.tab.sqlContent = picked.content;
    props.tab.filePath = picked.path;
    props.tab.title = picked.name;
    props.tab.dirty = false;
    editorInstance?.setValue(picked.content);
  }
}

async function handleSaveSqlFile() {
  const savedName = await saveTextContentDialog({
    defaultFileName: `${props.tab.title.replace(/\s+/g, '_')}.sql`,
    extension: 'sql',
    content: editorInstance?.getValue() ?? props.tab.sqlContent ?? '',
    existingPath: props.tab.filePath,
  });
  if (!savedName) return;
  props.tab.title = savedName.split(/[\\/]/).pop() ?? props.tab.title;
  props.tab.dirty = false;
  toasts.push({ kind: 'success', title: 'SQL script saved', detail: savedName });
}

const activeProfileMeta = computed(() => {
  const sess = effectiveSession.value;
  if (!sess) return null;
  const prof = connStore.profiles.find((p) => p.id === sess.profileId);
  if (!prof) return null;
  const grp = connStore.groups.find((g) => g.id === prof.groupId);
  const isProd =
    Boolean(grp?.name.toLowerCase().includes('prod')) ||
    prof.color.toLowerCase() === '#ef4444' ||
    prof.color.toLowerCase() === '#f43f5e';
  return { prof, grp, isProd };
});

const reconnecting = ref(false);
async function handleReconnect() {
  const sess = effectiveSession.value;
  if (!sess || reconnecting.value) return;
  reconnecting.value = true;
  try {
    await connStore.reconnect(sess.sessionId);
  } finally {
    reconnecting.value = false;
  }
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-950">
    <!-- SQL Action Bar -->
    <div
      class="px-3 py-1.5 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between gap-2 text-xs select-none"
    >
      <div class="flex items-center gap-1.5">
        <button
          type="button"
          :disabled="isRunning"
          title="Execute Current Statement or Selection (Ctrl+Enter)"
          class="px-3 py-1.5 rounded-md bg-emerald-600 hover:bg-emerald-500 disabled:opacity-65 text-white font-semibold inline-flex items-center gap-1.5"
          @click="runCurrentOrSelected(false)"
        >
          <Loader2 v-if="isRunning" class="w-3.5 h-3.5 animate-spin" />
          <Play v-else class="w-3.5 h-3.5 fill-current" />
          {{ isRunning ? 'Running…' : 'Run' }}
        </button>

        <button
          type="button"
          :disabled="isRunning"
          title="Execute Entire Script (Ctrl+Shift+Enter)"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 disabled:opacity-50 font-medium inline-flex items-center gap-1.5"
          @click="runAllScript"
        >
          <PlayCircle class="w-3.5 h-3.5 text-emerald-500" />
          Run All
        </button>

        <template v-if="isRunning">
          <button
            type="button"
            class="px-2.5 py-1.5 rounded-md bg-rose-600 hover:bg-rose-500 text-white font-semibold inline-flex items-center gap-1.5"
            @click="handleStopQuery"
          >
            <Square class="w-3 h-3 fill-current" />
            Stop
          </button>
          <span class="px-2.5 py-1 rounded-full bg-blue-500/15 border border-blue-500/30 text-blue-600 dark:text-blue-300 font-mono text-[11px] inline-flex items-center gap-1.5 animate-pulse">
            <Loader2 class="w-3 h-3 animate-spin" />
            Executing SQL {{ activityStore.primaryElapsedLabel }}
          </span>
        </template>

        <button
          v-if="effectiveSession?.capabilities.supportsExplain"
          type="button"
          :disabled="isRunning"
          title="Explain Execution Plan"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1.5"
          @click="runCurrentOrSelected(true)"
        >
          <Gauge class="w-3.5 h-3.5 text-amber-500" />
          Explain
        </button>

        <button
          type="button"
          title="Format SQL (Shift+Alt+F)"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1.5"
          @click="handleFormatSql"
        >
          <Sparkles class="w-3.5 h-3.5 text-purple-400" />
          Format
        </button>
      </div>

      <div class="flex items-center gap-1.5">
        <button
          v-if="effectiveSession"
          type="button"
          :disabled="reconnecting"
          title="Reconnect active database session (useful after idle timeout or VPN reconnect)"
          class="px-2 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1 text-emerald-600 dark:text-emerald-400"
          @click="handleReconnect"
        >
          <RefreshCw class="w-3.5 h-3.5" :class="reconnecting ? 'animate-spin' : ''" />
          Reconnect
        </button>
        <button
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1"
          @click="handleOpenSqlFile"
        >
          <FolderOpen class="w-3.5 h-3.5" />
          Open .sql
        </button>
        <button
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1"
          @click="handleSaveSqlFile"
        >
          <Save class="w-3.5 h-3.5" />
          Save
        </button>
      </div>
    </div>

    <IndeterminateBar :active="isRunning" />

    <!-- Production / Read-Only / VPN Safety Banner -->
    <div
      v-if="activeProfileMeta && (activeProfileMeta.isProd || activeProfileMeta.prof.readOnly)"
      class="px-3 py-1 border-b text-[11px] flex items-center justify-between gap-2 select-none"
      :class="
        activeProfileMeta.isProd
          ? 'bg-rose-500/10 border-rose-500/30 text-rose-700 dark:text-rose-300'
          : 'bg-amber-500/10 border-amber-500/30 text-amber-700 dark:text-amber-300'
      "
    >
      <div class="flex items-center gap-2 min-w-0">
        <ShieldAlert class="w-3.5 h-3.5 shrink-0" />
        <span class="font-bold uppercase tracking-wide shrink-0">
          {{ activeProfileMeta.isProd ? 'Production' : 'Read-Only' }}
        </span>
        <span class="truncate opacity-90">
          {{ activeProfileMeta.prof.name }}
          <template v-if="connStore.activeDatabase"> · {{ connStore.activeDatabase }}</template>
          <template v-if="activeProfileMeta.prof.notes"> — {{ activeProfileMeta.prof.notes }}</template>
        </span>
      </div>
      <div class="flex items-center gap-1.5 shrink-0">
        <span
          v-if="activeProfileMeta.prof.requiresVpn"
          class="px-1.5 py-0.2 rounded bg-amber-500/20 text-amber-600 dark:text-amber-300 font-semibold text-[10px]"
        >
          VPN
        </span>
        <span
          v-if="activeProfileMeta.prof.readOnly"
          class="px-1.5 py-0.2 rounded bg-amber-500/20 text-amber-600 dark:text-amber-300 font-semibold text-[10px]"
        >
          READ-ONLY
        </span>
      </div>
    </div>

    <!-- Monaco Surface -->
    <div ref="editorContainer" class="flex-1 min-h-0 w-full" />

    <!-- Parameterized Query Input Modal -->
    <div
      v-if="pendingParams"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 backdrop-blur-xs p-4"
    >
      <form
        class="w-full max-w-md rounded-xl border border-blue-500/40 bg-white dark:bg-surface-900 p-5 space-y-4 shadow-2xl text-xs"
        @submit.prevent="runWithBoundParameters"
      >
        <div>
          <h3 class="text-sm font-bold text-blue-600 dark:text-blue-400">Query Parameters</h3>
          <p class="text-[11px] text-slate-400 mt-0.5">
            Enter values for <code>:param</code> placeholders. Numbers stay unquoted; strings are escaped automatically unless Raw is checked.
          </p>
        </div>

        <div class="space-y-2.5 max-h-72 overflow-y-auto pr-1">
          <div
            v-for="name in pendingParams.names"
            :key="name"
            class="space-y-1"
          >
            <div class="flex items-center justify-between">
              <label class="font-mono font-semibold text-slate-700 dark:text-slate-200">
                :{{ name }}
              </label>
              <div class="flex items-center gap-3 text-[11px] text-slate-400">
                <label class="inline-flex items-center gap-1 cursor-pointer">
                  <input v-model="paramValues[name].isNull" type="checkbox" class="rounded" />
                  NULL
                </label>
                <label class="inline-flex items-center gap-1 cursor-pointer" title="Insert value as raw SQL without quoting">
                  <input
                    v-model="paramValues[name].raw"
                    :disabled="paramValues[name].isNull"
                    type="checkbox"
                    class="rounded"
                  />
                  Raw
                </label>
              </div>
            </div>
            <input
              v-model="paramValues[name].value"
              :disabled="paramValues[name].isNull"
              type="text"
              :placeholder="paramValues[name].isNull ? 'NULL' : `Value for :${name}`"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2.5 py-1.5 font-mono focus:outline-none focus:border-blue-500 disabled:opacity-50"
            />
          </div>
        </div>

        <div class="flex justify-end gap-2 pt-1">
          <button
            type="button"
            class="px-3.5 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700"
            @click="pendingParams = null"
          >
            Cancel
          </button>
          <button
            type="submit"
            class="px-4 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 text-white font-semibold inline-flex items-center gap-1.5"
          >
            <Play class="w-3.5 h-3.5" />
            Run Query
          </button>
        </div>
      </form>
    </div>

    <!-- Destructive SQL Protection Modal -->
    <div
      v-if="pendingRisk"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 backdrop-blur-xs p-4"
    >
      <div class="w-full max-w-lg rounded-xl border border-amber-500/50 bg-white dark:bg-surface-900 p-5 space-y-4 shadow-2xl text-xs">
        <div class="flex items-center gap-2.5 text-amber-500">
          <AlertTriangle class="w-5 h-5 shrink-0" />
          <h3 class="text-sm font-bold">High-Risk SQL Confirmation Required</h3>
        </div>

        <div class="p-3 rounded-lg bg-slate-100 dark:bg-surface-850 space-y-1">
          <div>
            <span class="text-slate-500">Target Connection:</span>
            <strong class="ml-1.5">{{ effectiveSession?.profileName }}</strong>
            <span class="ml-1 text-slate-400">({{ effectiveSession?.server.hostSummary }})</span>
          </div>
          <div>
            <span class="text-slate-500">Target Database:</span>
            <strong class="ml-1.5 font-mono text-sky-500">{{ connStore.activeDatabase ?? 'default' }}</strong>
          </div>
        </div>

        <ul class="list-disc pl-5 space-y-1 text-rose-600 dark:text-rose-300">
          <li v-for="(reason, idx) in pendingRisk.analysis.reasons" :key="idx">
            {{ reason }}
          </li>
        </ul>

        <pre class="p-2.5 rounded-lg bg-slate-950 text-slate-200 font-mono text-[11px] max-h-36 overflow-auto">{{ pendingRisk.sql }}</pre>

        <div class="flex justify-end gap-2 pt-1">
          <button
            type="button"
            class="px-3.5 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700"
            @click="pendingRisk = null"
          >
            Cancel
          </button>
          <button
            type="button"
            class="px-4 py-1.5 rounded-lg bg-rose-600 hover:bg-rose-500 text-white font-semibold"
            @click="confirmRiskyExecution"
          >
            Execute Statement Anyway
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
