<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import {
  Clipboard,
  Download,
  RefreshCw,
  Terminal,
  Trash2,
  X,
} from 'lucide-vue-next';
import { saveTextContentDialog } from '@/services/platform';
import { useLogStore } from '@/stores/logStore';

const logStore = useLogStore();

const levelFilter = ref<'ALL' | 'INFO' | 'WARN' | 'ERROR'>('ALL');
const search = ref('');
const copied = ref(false);

const filteredEntries = computed(() => {
  const q = search.value.trim().toLowerCase();
  return logStore.entries.filter((l) => {
    if (levelFilter.value !== 'ALL' && l.level !== levelFilter.value) return false;
    if (!q) return true;
    return (
      l.module.toLowerCase().includes(q) ||
      l.message.toLowerCase().includes(q) ||
      (l.connectionName ?? '').toLowerCase().includes(q)
    );
  });
});

let pollTimer: number | null = null;

function stopPolling() {
  if (pollTimer !== null) {
    window.clearInterval(pollTimer);
    pollTimer = null;
  }
}

watch(
  () => logStore.drawerOpen,
  (open) => {
    stopPolling();
    if (open) {
      void logStore.refreshFromBackend();
      pollTimer = window.setInterval(() => {
        void logStore.refreshFromBackend();
      }, 2500);
    }
  },
  { immediate: true },
);

onBeforeUnmount(stopPolling);

function formatLogLines(): string {
  return filteredEntries.value
    .map(
      (l) =>
        `[${l.timestamp}] [${l.level}] [${l.module}]${l.connectionName ? ` [${l.connectionName}]` : ''} ${l.message}`,
    )
    .join('\n');
}

async function copyAll() {
  const text = formatLogLines();
  await navigator.clipboard.writeText(text);
  copied.value = true;
  window.setTimeout(() => {
    copied.value = false;
  }, 1500);
}

async function exportLogs() {
  await saveTextContentDialog({
    defaultFileName: `phyds-logs-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, '-')}.log`,
    extension: 'log',
    content: formatLogLines(),
  });
}

function levelBadgeClass(level: string): string {
  if (level === 'ERROR') return 'bg-rose-500/15 text-rose-500';
  if (level === 'WARN') return 'bg-amber-500/15 text-amber-500';
  return 'bg-blue-500/15 text-blue-500';
}
</script>

<template>
  <section
    v-if="logStore.drawerOpen"
    class="h-64 shrink-0 border-t border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 flex flex-col text-xs"
  >
    <!-- Header -->
    <div class="px-3 py-1.5 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-950 flex items-center justify-between gap-2 select-none">
      <div class="flex items-center gap-2 min-w-0">
        <span class="inline-flex items-center gap-1.5 font-bold text-slate-700 dark:text-slate-200 shrink-0">
          <Terminal class="w-3.5 h-3.5 text-blue-500" />
          Activity &amp; Error Logs
        </span>
        <div class="flex items-center gap-1">
          <button
            v-for="lvl in (['ALL', 'INFO', 'WARN', 'ERROR'] as const)"
            :key="lvl"
            type="button"
            class="px-2 py-0.5 rounded text-[10px] font-semibold transition"
            :class="
              levelFilter === lvl
                ? 'bg-blue-600 text-white'
                : 'bg-slate-200/70 dark:bg-slate-800 text-slate-600 dark:text-slate-300 hover:bg-slate-300/70 dark:hover:bg-slate-700'
            "
            @click="levelFilter = lvl"
          >
            {{ lvl }}
            <span v-if="lvl === 'ALL'" class="opacity-75">({{ logStore.entries.length }})</span>
            <span v-else-if="lvl === 'WARN' && logStore.warnCount > 0" class="opacity-90">({{ logStore.warnCount }})</span>
            <span v-else-if="lvl === 'ERROR' && logStore.errorCount > 0" class="opacity-90">({{ logStore.errorCount }})</span>
          </button>
        </div>
        <input
          v-model="search"
          type="text"
          placeholder="Filter module, connection, or message..."
          class="w-56 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-0.5 text-[11px] focus:outline-none focus:border-blue-500"
        />
      </div>

      <div class="flex items-center gap-1.5 shrink-0">
        <button
          type="button"
          class="px-2 py-0.5 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1 text-[11px]"
          @click="logStore.refreshFromBackend"
        >
          <RefreshCw class="w-3 h-3" :class="logStore.loading ? 'animate-spin' : ''" />
          Refresh
        </button>
        <button
          type="button"
          class="px-2 py-0.5 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1 text-[11px]"
          @click="copyAll"
        >
          <Clipboard class="w-3 h-3" />
          {{ copied ? 'Copied' : 'Copy' }}
        </button>
        <button
          type="button"
          class="px-2 py-0.5 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1 text-[11px]"
          @click="exportLogs"
        >
          <Download class="w-3 h-3" />
          Export
        </button>
        <button
          type="button"
          class="px-2 py-0.5 rounded border border-slate-300 dark:border-slate-700 hover:bg-rose-500/10 text-rose-500 inline-flex items-center gap-1 text-[11px]"
          @click="logStore.clear"
        >
          <Trash2 class="w-3 h-3" />
          Clear
        </button>
        <button
          type="button"
          title="Close Logs"
          class="p-1 rounded hover:bg-slate-200 dark:hover:bg-slate-800 text-slate-500"
          @click="logStore.closeDrawer"
        >
          <X class="w-3.5 h-3.5" />
        </button>
      </div>
    </div>

    <!-- Log Rows -->
    <div class="flex-1 overflow-y-auto font-mono text-[11px] divide-y divide-slate-100 dark:divide-slate-800/60">
      <div
        v-for="l in filteredEntries"
        :key="l.id"
        class="px-3 py-1 flex items-start gap-2 hover:bg-slate-50 dark:hover:bg-surface-850/70"
      >
        <span class="text-slate-400 shrink-0">{{ l.timestamp.slice(11, 23) }}</span>
        <span
          class="px-1.5 py-0.2 rounded text-[10px] font-bold shrink-0"
          :class="levelBadgeClass(l.level)"
        >
          {{ l.level }}
        </span>
        <span class="text-sky-500 shrink-0">[{{ l.module }}]</span>
        <span v-if="l.connectionName" class="text-emerald-500 shrink-0">({{ l.connectionName }})</span>
        <span class="text-slate-700 dark:text-slate-200 break-all">{{ l.message }}</span>
      </div>
      <div v-if="filteredEntries.length === 0" class="p-6 text-center text-slate-400">
        Belum ada log yang cocok dengan filter.
      </div>
    </div>
  </section>
</template>
