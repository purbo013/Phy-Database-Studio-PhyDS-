<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import {
  Bookmark,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Clipboard,
  Clock,
  Download,
  FileText,
  History,
  Loader2,
  Play,
  Plus,
  RefreshCw,
  ShieldAlert,
  Square,
  Star,
  Trash2,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { isTauriRuntime, saveTextContentDialog } from '@/services/platform';
import { formatRowsForClipboard } from '@/services/sqlTools';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useLogStore } from '@/stores/logStore';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type {
  LogEntry,
  QueryHistoryEntry,
  SqlSnippet,
  StatementResult,
  WorkspaceTab,
} from '@/types/database';

const props = defineProps<{
  tab: WorkspaceTab;
}>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const logStore = useLogStore();
const workspaceStore = useWorkspaceStore();
const toasts = useToastStore();

const activeResultIdx = ref(0);
const historyItems = ref<QueryHistoryEntry[]>([]);
const loadingHistory = ref(false);
const historySearch = ref('');
const historyFavoritesOnly = ref(false);
const selectedHistoryMonth = ref<string>('ALL');
const historyPage = ref(1);
const historyPageSize = ref(20);

function historyMonthKey(executedAt: string): string {
  const d = new Date(executedAt);
  if (Number.isNaN(d.getTime())) return 'unknown';
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, '0');
  return `${y}-${m}`;
}

function formatHistoryMonthLabel(key: string): string {
  if (key === 'unknown') return 'Lainnya';
  const [y, m] = key.split('-').map(Number);
  const d = new Date(y, (m || 1) - 1, 1);
  return d.toLocaleDateString('id-ID', { month: 'short', year: 'numeric' });
}

const historyMonthTabs = computed<{ key: string; label: string; count: number }[]>(() => {
  const counts = new Map<string, number>();
  for (const item of historyItems.value) {
    const k = historyMonthKey(item.executedAt);
    counts.set(k, (counts.get(k) ?? 0) + 1);
  }
  const monthKeys = Array.from(counts.keys()).sort((a, b) => b.localeCompare(a));
  return [
    { key: 'ALL', label: 'Semua', count: historyItems.value.length },
    ...monthKeys.map((k) => ({
      key: k,
      label: formatHistoryMonthLabel(k),
      count: counts.get(k) ?? 0,
    })),
  ];
});

const filteredHistoryItems = computed<QueryHistoryEntry[]>(() => {
  if (selectedHistoryMonth.value === 'ALL') return historyItems.value;
  return historyItems.value.filter(
    (item) => historyMonthKey(item.executedAt) === selectedHistoryMonth.value,
  );
});

const historyTotalPages = computed(() =>
  Math.max(1, Math.ceil(filteredHistoryItems.value.length / historyPageSize.value)),
);

const pagedHistoryItems = computed<QueryHistoryEntry[]>(() => {
  const safePage = Math.min(Math.max(historyPage.value, 1), historyTotalPages.value);
  const start = (safePage - 1) * historyPageSize.value;
  return filteredHistoryItems.value.slice(start, start + historyPageSize.value);
});

watch([selectedHistoryMonth, historyPageSize], () => {
  historyPage.value = 1;
});

const snippets = ref<SqlSnippet[]>([]);
const loadingSnippets = ref(false);
const newSnippetOpen = ref(false);
const snippetDraft = ref<SqlSnippet>({
  id: '',
  title: '',
  category: 'Custom',
  dialect: 'all',
  sqlTemplate: '',
  description: '',
  isBuiltin: false,
});

const logs = computed<LogEntry[]>(() => logStore.entries);
const loadingLogs = computed(() => logStore.loading);
const logLevelFilter = ref<string>('ALL');
const logSearch = ref('');

watch(
  () => props.tab.lastResponse,
  () => {
    activeResultIdx.value = 0;
  },
);

const currentResult = computed<StatementResult | null>(() => {
  const list = props.tab.lastResponse?.results ?? [];
  return list[activeResultIdx.value] ?? list[0] ?? null;
});

// Lightweight row virtualization for large result sets (> 150 rows)
const ROW_HEIGHT = 26;
const OVERSCAN = 15;
const resultScrollTop = ref(0);
const resultViewportHeight = ref(360);
const resultScrollRef = ref<HTMLElement | null>(null);

watch(currentResult, () => {
  resultScrollTop.value = 0;
  if (resultScrollRef.value) resultScrollRef.value.scrollTop = 0;
});

function onResultScroll(e: Event) {
  const el = e.target as HTMLElement | null;
  if (!el) return;
  resultScrollTop.value = el.scrollTop;
  if (el.clientHeight > 0) resultViewportHeight.value = el.clientHeight;
}

const virtualWindow = computed(() => {
  const rows = currentResult.value?.rows ?? [];
  const total = rows.length;
  if (total <= 150) {
    return { start: 0, items: rows, topPad: 0, bottomPad: 0 };
  }
  const start = Math.max(0, Math.floor(resultScrollTop.value / ROW_HEIGHT) - OVERSCAN);
  const visibleCount = Math.ceil(resultViewportHeight.value / ROW_HEIGHT) + OVERSCAN * 2;
  const end = Math.min(total, start + visibleCount);
  return {
    start,
    items: rows.slice(start, end),
    topPad: start * ROW_HEIGHT,
    bottomPad: Math.max(0, (total - end) * ROW_HEIGHT),
  };
});

async function loadHistory() {
  loadingHistory.value = true;
  try {
    historyItems.value = await backendApi.listQueryHistory({
      search: historySearch.value.trim() || null,
      favoritesOnly: historyFavoritesOnly.value,
      limit: 1000,
    });
    if (
      selectedHistoryMonth.value !== 'ALL' &&
      !historyMonthTabs.value.some((t) => t.key === selectedHistoryMonth.value)
    ) {
      selectedHistoryMonth.value = 'ALL';
    }
    historyPage.value = 1;
  } finally {
    loadingHistory.value = false;
  }
}

async function loadSnippets() {
  loadingSnippets.value = true;
  try {
    snippets.value = await backendApi.listSqlSnippets();
  } finally {
    loadingSnippets.value = false;
  }
}

async function loadLogs() {
  await logStore.refreshFromBackend();
}

async function stopActiveQuery() {
  if (!props.tab.runningQueryId) return;
  await backendApi.cancelRunningQuery(props.tab.runningQueryId);
}

watch(
  () => workspaceStore.bottomDrawerTab,
  (tabName) => {
    if (tabName === 'history') loadHistory();
    if (tabName === 'snippets') loadSnippets();
    if (tabName === 'logs') loadLogs();
  },
  { immediate: true },
);

onMounted(() => {
  loadSnippets();
});

function formatCell(val: unknown): string {
  if (val === null || val === undefined) return 'NULL';
  if (typeof val === 'object') return JSON.stringify(val);
  return String(val);
}

function copyText(text: string) {
  navigator.clipboard.writeText(text);
  toasts.push({ kind: 'info', title: 'Copied to clipboard' });
}

function copyResultAs(mode: 'tsv' | 'csv' | 'json' | 'sql') {
  if (!currentResult.value) return;
  const quote = connStore.activeSession?.capabilities.identifierQuote ?? '`';
  const text = formatRowsForClipboard(
    currentResult.value.columns,
    currentResult.value.rows,
    mode,
    'query_result',
    quote,
  );
  navigator.clipboard.writeText(text);
  toasts.push({ kind: 'info', title: `Copied ${currentResult.value.rows.length} row(s) as ${mode.toUpperCase()}` });
}

async function exportResultFile(format: 'csv' | 'json' | 'sql') {
  if (!currentResult.value) return;
  try {
    if (isTauriRuntime()) {
      const { save } = await import('@tauri-apps/plugin-dialog');
      const filePath = await save({
        defaultPath: `query_result.${format}`,
        filters: [{ name: format.toUpperCase(), extensions: [format] }],
      });
      if (!filePath) return;

      const count = await backendApi.exportRowsToFile({
        sessionId: connStore.activeSessionId,
        filePath,
        format,
        tableName: 'query_result',
        columns: currentResult.value.columns,
        rows: currentResult.value.rows,
      });
      toasts.push({ kind: 'success', title: `Exported ${count} row(s) to ${filePath}` });
    } else {
      const quote = connStore.activeSession?.capabilities.identifierQuote ?? '`';
      const content = formatRowsForClipboard(
        currentResult.value.columns,
        currentResult.value.rows,
        format,
        'query_result',
        quote,
      );
      await saveTextContentDialog({
        defaultFileName: `query_result.${format}`,
        extension: format,
        content,
      });
      toasts.push({
        kind: 'success',
        title: `Downloaded ${currentResult.value.rows.length} row(s) as ${format.toUpperCase()}`,
      });
    }
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  }
}

async function toggleFavoriteHistory(entry: QueryHistoryEntry) {
  await backendApi.toggleHistoryFavorite(entry.id, !entry.isFavorite);
  await loadHistory();
}

function insertIntoActiveEditor(sql: string) {
  if (props.tab.kind === 'sql') {
    props.tab.sqlContent = sql;
    props.tab.dirty = true;
  } else {
    workspaceStore.newSqlTab({ sql, sessionId: connStore.activeSessionId });
  }
}

async function saveCustomSnippet() {
  if (!snippetDraft.value.title.trim() || !snippetDraft.value.sqlTemplate.trim()) return;
  await backendApi.saveSqlSnippet(snippetDraft.value);
  newSnippetOpen.value = false;
  snippetDraft.value = {
    id: '',
    title: '',
    category: 'Custom',
    dialect: 'all',
    sqlTemplate: '',
    description: '',
    isBuiltin: false,
  };
  await loadSnippets();
  toasts.push({ kind: 'success', title: 'SQL snippet saved' });
}

async function deleteCustomSnippet(id: string) {
  await backendApi.deleteSqlSnippet(id);
  await loadSnippets();
}

const filteredLogs = computed(() => {
  const q = logSearch.value.trim().toLowerCase();
  return logs.value.filter((l) => {
    if (logLevelFilter.value !== 'ALL' && l.level !== logLevelFilter.value) return false;
    if (!q) return true;
    return (
      l.module.toLowerCase().includes(q) ||
      (l.connectionName ?? '').toLowerCase().includes(q) ||
      l.message.toLowerCase().includes(q)
    );
  });
});

async function exportSanitizedLogs() {
  const content = logs.value
    .map(
      (l) =>
        `[${l.timestamp}] [${l.level}] [${l.module}]${l.connectionName ? ` (${l.connectionName})` : ''} ${l.message}`,
    )
    .join('\n');
  const saved = await saveTextContentDialog({
    defaultFileName: 'phyds_sanitized.log',
    extension: 'log',
    content,
  });
  if (saved) {
    toasts.push({ kind: 'success', title: 'Sanitized logs exported', detail: saved });
  }
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-900 border-t border-slate-200 dark:border-slate-800 text-xs">
    <!-- Drawer Navigation Tabs -->
    <div class="px-3 border-b border-slate-200 dark:border-slate-800 flex items-center justify-between bg-slate-50 dark:bg-surface-950 select-none">
      <div class="flex items-center gap-4">
        <button
          type="button"
          class="py-2 border-b-2 font-medium transition"
          :class="workspaceStore.bottomDrawerTab === 'results' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500'"
          @click="workspaceStore.bottomDrawerTab = 'results'"
        >
          Results
          <span
            v-if="tab.lastResponse?.results.length"
            class="ml-1 px-1.5 py-0.2 rounded-full text-[10px] bg-blue-500/15 text-blue-500"
          >{{ tab.lastResponse.results.length }}</span>
        </button>
        <button
          type="button"
          class="py-2 border-b-2 font-medium transition"
          :class="workspaceStore.bottomDrawerTab === 'messages' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500'"
          @click="workspaceStore.bottomDrawerTab = 'messages'"
        >
          Messages
          <span v-if="tab.lastError" class="ml-1 w-2 h-2 inline-block rounded-full bg-rose-500" />
        </button>
        <button
          type="button"
          class="py-2 border-b-2 font-medium transition inline-flex items-center gap-1"
          :class="workspaceStore.bottomDrawerTab === 'history' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500'"
          @click="workspaceStore.bottomDrawerTab = 'history'"
        >
          <History class="w-3.5 h-3.5" />
          Query History
        </button>
        <button
          type="button"
          class="py-2 border-b-2 font-medium transition inline-flex items-center gap-1"
          :class="workspaceStore.bottomDrawerTab === 'snippets' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500'"
          @click="workspaceStore.bottomDrawerTab = 'snippets'"
        >
          <Bookmark class="w-3.5 h-3.5" />
          Snippets
        </button>
        <button
          type="button"
          class="py-2 border-b-2 font-medium transition inline-flex items-center gap-1"
          :class="workspaceStore.bottomDrawerTab === 'logs' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500'"
          @click="workspaceStore.bottomDrawerTab = 'logs'"
        >
          <FileText class="w-3.5 h-3.5" />
          App Logs
        </button>
      </div>

      <!-- Result Actions -->
      <div
        v-if="workspaceStore.bottomDrawerTab === 'results' && currentResult && currentResult.columns.length > 0"
        class="flex items-center gap-1.5 py-1"
      >
        <button
          type="button"
          class="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-200/60 dark:hover:bg-slate-800 inline-flex items-center gap-1"
          @click="copyResultAs('csv')"
        >
          <Clipboard class="w-3 h-3" />
          Copy CSV
        </button>
        <button
          type="button"
          class="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-200/60 dark:hover:bg-slate-800"
          @click="copyResultAs('json')"
        >
          Copy JSON
        </button>
        <button
          type="button"
          class="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-200/60 dark:hover:bg-slate-800"
          @click="copyResultAs('sql')"
        >
          Copy SQL
        </button>
        <button
          type="button"
          class="px-2 py-1 rounded bg-blue-600 hover:bg-blue-500 text-white font-medium inline-flex items-center gap-1"
          @click="exportResultFile('csv')"
        >
          <Download class="w-3 h-3" />
          Export CSV
        </button>
        <button
          type="button"
          class="px-2 py-1 rounded border border-blue-500/40 text-blue-500 hover:bg-blue-500/10"
          @click="exportResultFile('json')"
        >
          JSON
        </button>
      </div>
    </div>

    <IndeterminateBar
      :active="Boolean(tab.runningQueryId) || loadingHistory || loadingSnippets || loadingLogs"
    />

    <!-- RESULTS PANEL -->
    <div v-if="workspaceStore.bottomDrawerTab === 'results'" class="flex-1 min-h-0 flex flex-col relative">
      <!-- Prominent Executing Query Overlay -->
      <div
        v-if="tab.runningQueryId"
        class="absolute inset-0 z-20 bg-white/85 dark:bg-surface-950/85 backdrop-blur-xs flex flex-col items-center justify-center gap-3 p-6 text-center"
      >
        <div class="w-11 h-11 rounded-full bg-blue-500/15 border border-blue-500/30 flex items-center justify-center">
          <Loader2 class="w-6 h-6 animate-spin text-blue-500" />
        </div>
        <div class="space-y-1">
          <div class="text-sm font-semibold text-slate-800 dark:text-slate-100">
            Executing SQL Query…
          </div>
          <div class="text-slate-500 font-mono text-[11px]">
            {{ connStore.activeSession?.profileName ?? 'Database' }}
            <span v-if="connStore.activeDatabase">· {{ connStore.activeDatabase }}</span>
            <span v-if="activityStore.primaryElapsedLabel"> · {{ activityStore.primaryElapsedLabel }}</span>
          </div>
        </div>
        <button
          type="button"
          class="px-3.5 py-1.5 rounded-lg bg-rose-600 hover:bg-rose-500 text-white font-semibold inline-flex items-center gap-1.5 shadow-sm"
          @click="stopActiveQuery"
        >
          <Square class="w-3 h-3 fill-current" />
          Cancel Running Query
        </button>
      </div>
      <!-- Multi-statement switcher -->
      <div
        v-if="(tab.lastResponse?.results.length ?? 0) > 1"
        class="shrink-0 px-3 py-1.5 border-b border-slate-200 dark:border-slate-800 flex items-center gap-1.5 overflow-x-auto bg-slate-50/50 dark:bg-surface-900"
      >
        <button
          v-for="(res, idx) in tab.lastResponse!.results"
          :key="idx"
          type="button"
          class="px-2.5 py-0.5 rounded text-[11px] font-medium shrink-0"
          :class="activeResultIdx === idx ? 'bg-blue-600 text-white' : 'bg-slate-200 dark:bg-slate-800 text-slate-500'"
          @click="activeResultIdx = idx"
        >
          Result #{{ idx + 1 }} ({{ res.affectedRows ?? res.rows.length }})
        </button>
      </div>

      <div v-if="!currentResult" class="flex-1 flex items-center justify-center text-slate-400">
        Execute a SQL query (Ctrl+Enter) to view results here.
      </div>

      <div
        v-else-if="!currentResult.isQuery || currentResult.columns.length === 0"
        class="flex-1 min-h-0 overflow-auto p-5 flex items-start gap-3"
      >
        <CheckCircle2 class="w-5 h-5 text-emerald-500 shrink-0 mt-0.5" />
        <div class="space-y-1 min-w-0 flex-1">
          <div class="font-semibold text-sm">{{ currentResult.message }}</div>
          <div class="text-slate-500">Completed in {{ currentResult.durationMs }} ms</div>
          <pre class="mt-2 p-2.5 rounded bg-slate-100 dark:bg-surface-850 font-mono text-[11px] overflow-x-auto">{{ currentResult.sql }}</pre>
        </div>
      </div>

      <div
        v-else
        ref="resultScrollRef"
        class="flex-1 min-h-0 overflow-auto"
        @scroll="onResultScroll"
      >
        <table class="w-full border-collapse text-left font-mono text-[11px]">
          <thead class="sticky top-0 z-10 bg-slate-100 dark:bg-surface-850 border-b border-slate-200 dark:border-slate-700">
            <tr>
              <th class="px-2.5 py-1.5 text-slate-400 font-normal border-r border-slate-200 dark:border-slate-800 w-10">#</th>
              <th
                v-for="col in currentResult.columns"
                :key="col.name"
                class="px-3 py-1.5 font-semibold text-slate-700 dark:text-slate-200 border-r border-slate-200 dark:border-slate-800 whitespace-nowrap"
              >
                <div>{{ col.name }}</div>
                <div class="text-[9px] font-normal text-slate-400">{{ col.dataType }}</div>
              </th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="virtualWindow.topPad > 0" aria-hidden="true">
              <td :colspan="currentResult.columns.length + 1" :style="{ height: `${virtualWindow.topPad}px`, padding: 0 }" />
            </tr>
            <tr
              v-for="(row, rIdx) in virtualWindow.items"
              :key="virtualWindow.start + rIdx"
              class="border-b border-slate-100 dark:border-slate-800/70 hover:bg-blue-500/5 h-[26px]"
            >
              <td class="px-2.5 py-1 text-slate-400 border-r border-slate-100 dark:border-slate-800/70">
                {{ virtualWindow.start + rIdx + 1 }}
              </td>
              <td
                v-for="(cell, cIdx) in row"
                :key="cIdx"
                class="px-3 py-1 border-r border-slate-100 dark:border-slate-800/70 max-w-xs truncate"
                :title="formatCell(cell)"
                @dblclick="copyText(formatCell(cell))"
              >
                <span
                  v-if="cell === null || cell === undefined"
                  class="px-1.5 py-0.2 rounded bg-slate-200/70 dark:bg-slate-800 text-slate-400 italic text-[10px]"
                >NULL</span>
                <span v-else>{{ formatCell(cell) }}</span>
              </td>
            </tr>
            <tr v-if="virtualWindow.bottomPad > 0" aria-hidden="true">
              <td :colspan="currentResult.columns.length + 1" :style="{ height: `${virtualWindow.bottomPad}px`, padding: 0 }" />
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- MESSAGES PANEL -->
    <div v-else-if="workspaceStore.bottomDrawerTab === 'messages'" class="flex-1 overflow-y-auto p-4 space-y-3">
      <div
        v-if="tab.lastError"
        class="p-3.5 rounded-lg border border-rose-500/40 bg-rose-500/10 text-rose-600 dark:text-rose-300 space-y-1.5"
      >
        <div class="flex items-center justify-between">
          <div class="flex items-center gap-2 font-semibold">
            <ShieldAlert class="w-4 h-4" />
            <span>{{ tab.lastError.message }}</span>
          </div>
          <button
            type="button"
            class="px-2 py-0.5 rounded border border-rose-500/40 text-[11px]"
            @click="copyText(`${tab.lastError.message}\n${tab.lastError.detail ?? ''}`)"
          >
            Copy Error
          </button>
        </div>
        <div v-if="tab.lastError.detail" class="font-mono text-[11px] opacity-85 break-all">
          {{ tab.lastError.detail }}
        </div>
        <div v-if="tab.lastError.suggestion" class="text-amber-500">
          Suggestion: {{ tab.lastError.suggestion }}
        </div>
      </div>

      <div
        v-for="res in tab.lastResponse?.results ?? []"
        :key="res.statementIndex"
        class="p-2.5 rounded-lg border border-slate-200 dark:border-slate-800 flex items-center justify-between"
      >
        <div class="min-w-0">
          <div class="font-semibold text-emerald-600 dark:text-emerald-400">
            Statement #{{ res.statementIndex + 1 }}: {{ res.message }}
          </div>
          <div class="font-mono text-[11px] text-slate-500 truncate">{{ res.sql }}</div>
        </div>
        <span class="text-slate-400 shrink-0 ml-3 inline-flex items-center gap-1">
          <Clock class="w-3 h-3" />
          {{ res.durationMs }} ms
        </span>
      </div>
    </div>

    <!-- QUERY HISTORY PANEL -->
    <div v-else-if="workspaceStore.bottomDrawerTab === 'history'" class="flex-1 min-h-0 flex flex-col">
      <div class="px-3 py-2 border-b border-slate-200 dark:border-slate-800 flex items-center justify-between gap-2">
        <div class="flex items-center gap-2 flex-1">
          <input
            v-model="historySearch"
            type="text"
            placeholder="Search executed SQL history..."
            class="w-72 rounded-md border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2.5 py-1"
            @input="loadHistory"
          />
          <label class="inline-flex items-center gap-1.5 cursor-pointer">
            <input v-model="historyFavoritesOnly" type="checkbox" class="rounded" @change="loadHistory" />
            <span>Favorites only</span>
          </label>
        </div>
        <button
          type="button"
          class="px-2.5 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-rose-500/10 text-rose-500 inline-flex items-center gap-1"
          @click="backendApi.clearQueryHistory(true).then(loadHistory)"
        >
          <Trash2 class="w-3 h-3" />
          Clear Unpinned
        </button>
      </div>

      <!-- Monthly Filter Tabs -->
      <div
        v-if="historyItems.length > 0"
        class="shrink-0 px-3 py-1.5 border-b border-slate-200 dark:border-slate-800 bg-slate-50/70 dark:bg-surface-900/70 flex items-center gap-1.5 overflow-x-auto no-scrollbar"
      >
        <button
          v-for="mt in historyMonthTabs"
          :key="mt.key"
          type="button"
          class="px-2.5 py-0.5 rounded-full text-[11px] font-medium shrink-0 transition"
          :class="
            selectedHistoryMonth === mt.key
              ? 'bg-blue-600 text-white'
              : 'bg-slate-200/80 dark:bg-slate-800 text-slate-600 dark:text-slate-300 hover:bg-slate-300/70 dark:hover:bg-slate-700'
          "
          @click="selectedHistoryMonth = mt.key"
        >
          {{ mt.label }} ({{ mt.count }})
        </button>
      </div>

      <div class="flex-1 min-h-0 overflow-y-auto divide-y divide-slate-100 dark:divide-slate-800 relative">
        <div
          v-if="loadingHistory"
          class="p-4 flex items-center justify-center gap-2 text-blue-500 font-medium"
        >
          <Loader2 class="w-4 h-4 animate-spin" />
          <span>Loading query history…</span>
        </div>
        <div
          v-else-if="pagedHistoryItems.length === 0"
          class="p-6 text-center text-slate-400"
        >
          Tidak ada riwayat query pada filter/bulan ini.
        </div>
        <div
          v-for="item in pagedHistoryItems"
          :key="item.id"
          class="px-3 py-2 hover:bg-slate-50 dark:hover:bg-surface-850 flex items-center justify-between gap-3"
        >
          <div class="min-w-0 flex-1">
            <div class="flex items-center gap-2 text-[11px] text-slate-400">
              <span
                class="px-1.5 rounded font-semibold uppercase text-[9px]"
                :class="item.status === 'success' ? 'bg-emerald-500/15 text-emerald-500' : 'bg-rose-500/15 text-rose-500'"
              >{{ item.status }}</span>
              <span>{{ item.profileName ?? item.engine }}</span>
              <span v-if="item.databaseName" class="font-mono text-sky-500">{{ item.databaseName }}</span>
              <span>{{ item.durationMs }} ms</span>
              <span>{{ new Date(item.executedAt).toLocaleString() }}</span>
            </div>
            <div class="font-mono text-[11px] truncate mt-0.5">{{ item.sqlText }}</div>
          </div>
          <div class="flex items-center gap-1 shrink-0">
            <button
              type="button"
              class="p-1 rounded hover:bg-slate-200 dark:hover:bg-slate-800"
              @click="toggleFavoriteHistory(item)"
            >
              <Star
                class="w-3.5 h-3.5"
                :class="item.isFavorite ? 'text-amber-400 fill-amber-400' : 'text-slate-400'"
              />
            </button>
            <button
              type="button"
              class="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-200 dark:hover:bg-slate-800 inline-flex items-center gap-1"
              @click="insertIntoActiveEditor(item.sqlText)"
            >
              <Play class="w-3 h-3 text-emerald-500" />
              Load in Editor
            </button>
          </div>
        </div>
      </div>

      <!-- Pagination Footer -->
      <div
        v-if="filteredHistoryItems.length > 0"
        class="shrink-0 px-3 py-1.5 border-t border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between text-[11px] text-slate-500 select-none"
      >
        <span>
          Total: <strong>{{ filteredHistoryItems.length }}</strong> query
        </span>
        <div class="flex items-center gap-2">
          <select
            v-model.number="historyPageSize"
            class="rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-0.5"
          >
            <option :value="20">20 / page</option>
            <option :value="50">50 / page</option>
            <option :value="100">100 / page</option>
          </select>
          <button
            type="button"
            :disabled="historyPage <= 1"
            class="p-1 rounded border border-slate-300 dark:border-slate-700 disabled:opacity-40"
            @click="historyPage--"
          >
            <ChevronLeft class="w-3.5 h-3.5" />
          </button>
          <span>Page {{ historyPage }} / {{ historyTotalPages }}</span>
          <button
            type="button"
            :disabled="historyPage >= historyTotalPages"
            class="p-1 rounded border border-slate-300 dark:border-slate-700 disabled:opacity-40"
            @click="historyPage++"
          >
            <ChevronRight class="w-3.5 h-3.5" />
          </button>
        </div>
      </div>
    </div>

    <!-- SNIPPETS PANEL -->
    <div v-else-if="workspaceStore.bottomDrawerTab === 'snippets'" class="flex-1 min-h-0 flex flex-col">
      <div class="px-3 py-2 border-b border-slate-200 dark:border-slate-800 flex items-center justify-between">
        <span class="text-slate-500">Reusable SQL Templates</span>
        <button
          type="button"
          class="px-2.5 py-1 rounded bg-blue-600 hover:bg-blue-500 text-white font-semibold inline-flex items-center gap-1"
          @click="newSnippetOpen = !newSnippetOpen"
        >
          <Plus class="w-3.5 h-3.5" />
          New Snippet
        </button>
      </div>

      <div v-if="newSnippetOpen" class="p-3 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-850 space-y-2">
        <div class="grid grid-cols-3 gap-2">
          <input
            v-model="snippetDraft.title"
            type="text"
            placeholder="Snippet title"
            class="rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1"
          />
          <input
            v-model="snippetDraft.category"
            type="text"
            placeholder="Category"
            class="rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1"
          />
          <select
            v-model="snippetDraft.dialect"
            class="rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1"
          >
            <option value="all">All Dialects</option>
            <option value="mysql">MySQL / MariaDB</option>
            <option value="postgres">PostgreSQL</option>
            <option value="sqlite">SQLite</option>
          </select>
        </div>
        <textarea
          v-model="snippetDraft.sqlTemplate"
          rows="2"
          placeholder="SELECT * FROM ..."
          class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 p-2 font-mono"
        />
        <div class="flex justify-end gap-2">
          <button type="button" class="px-2.5 py-1 rounded border border-slate-300 dark:border-slate-700" @click="newSnippetOpen = false">
            Cancel
          </button>
          <button type="button" class="px-3 py-1 rounded bg-blue-600 text-white font-semibold" @click="saveCustomSnippet">
            Save Snippet
          </button>
        </div>
      </div>

      <div class="flex-1 overflow-y-auto grid grid-cols-2 gap-2 p-3">
        <div
          v-for="sn in snippets"
          :key="sn.id"
          class="p-2.5 rounded-lg border border-slate-200 dark:border-slate-800 flex flex-col justify-between gap-2"
        >
          <div>
            <div class="flex items-center justify-between">
              <span class="font-semibold">{{ sn.title }}</span>
              <span class="text-[10px] px-1.5 rounded bg-slate-200 dark:bg-slate-800 uppercase">{{ sn.dialect }}</span>
            </div>
            <div v-if="sn.description" class="text-[11px] text-slate-400">{{ sn.description }}</div>
            <pre class="mt-1.5 p-1.5 rounded bg-slate-100 dark:bg-surface-950 font-mono text-[10px] overflow-x-auto">{{ sn.sqlTemplate }}</pre>
          </div>
          <div class="flex justify-end gap-1.5">
            <button
              v-if="!sn.isBuiltin"
              type="button"
              class="p-1 rounded text-rose-500 hover:bg-rose-500/10"
              @click="deleteCustomSnippet(sn.id)"
            >
              <Trash2 class="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              class="px-2.5 py-1 rounded bg-blue-600/15 text-blue-600 dark:text-blue-400 hover:bg-blue-600/25 font-medium"
              @click="insertIntoActiveEditor(sn.sqlTemplate)"
            >
              Insert SQL
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- APP LOGS PANEL -->
    <div v-else-if="workspaceStore.bottomDrawerTab === 'logs'" class="flex-1 min-h-0 flex flex-col">
      <div class="px-3 py-1.5 border-b border-slate-200 dark:border-slate-800 flex items-center justify-between">
        <div class="flex items-center gap-2">
          <select
            v-model="logLevelFilter"
            class="rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-1"
          >
            <option value="ALL">All Levels</option>
            <option value="INFO">INFO</option>
            <option value="WARN">WARN</option>
            <option value="ERROR">ERROR</option>
          </select>
          <input
            v-model="logSearch"
            type="text"
            placeholder="Filter module, connection, or message..."
            class="w-64 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2.5 py-1 text-xs focus:outline-none focus:border-blue-500"
          />
          <button
            type="button"
            class="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
            @click="loadLogs"
          >
            <RefreshCw class="w-3 h-3" />
            Refresh
          </button>
        </div>
        <div class="flex items-center gap-2">
          <button
            type="button"
            class="px-2.5 py-1 rounded border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
            @click="exportSanitizedLogs"
          >
            <Download class="w-3 h-3" />
            Export Sanitized Logs
          </button>
          <button
            type="button"
            class="px-2.5 py-1 rounded border border-slate-300 dark:border-slate-700 text-rose-500"
            @click="logStore.clear()"
          >
            Clear
          </button>
        </div>
      </div>
      <div class="flex-1 overflow-y-auto font-mono text-[11px] divide-y divide-slate-100 dark:divide-slate-800/60">
        <div v-for="l in filteredLogs" :key="l.id" class="px-3 py-1.5 flex items-center gap-2">
          <span class="text-slate-400 shrink-0">{{ new Date(l.timestamp).toLocaleTimeString() }}</span>
          <span
            class="px-1.5 rounded text-[10px] font-bold shrink-0"
            :class="
              l.level === 'ERROR'
                ? 'bg-rose-500/20 text-rose-500'
                : l.level === 'WARN'
                ? 'bg-amber-500/20 text-amber-500'
                : 'bg-sky-500/15 text-sky-500'
            "
          >{{ l.level }}</span>
          <span class="text-slate-400 shrink-0">[{{ l.module }}]</span>
          <span v-if="l.connectionName" class="text-emerald-500 shrink-0">({{ l.connectionName }})</span>
          <span class="truncate">{{ l.message }}</span>
        </div>
      </div>
    </div>
  </div>
</template>
