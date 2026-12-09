<script setup lang="ts">
import { computed } from 'vue';
import { Clock, Database, Loader2, Lock, Shield, Terminal } from 'lucide-vue-next';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useLogStore } from '@/stores/logStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const logStore = useLogStore();
const workspaceStore = useWorkspaceStore();

const lastExecSummary = computed(() => {
  const tab = workspaceStore.activeTab;
  if (!tab || tab.kind !== 'sql' || !tab.lastResponse) return null;
  const rows = tab.lastResponse.results.reduce(
    (acc, r) => acc + (r.affectedRows ?? r.rows.length),
    0,
  );
  return {
    durationMs: tab.lastResponse.totalDurationMs,
    rows,
  };
});
</script>

<template>
  <footer
    class="h-7 px-3 border-t border-slate-200 dark:border-slate-800 bg-slate-100 dark:bg-surface-950 text-[11px] text-slate-500 dark:text-slate-400 flex items-center justify-between select-none"
  >
    <div class="flex items-center gap-3 min-w-0">
      <template v-if="connStore.activeSession">
        <span class="inline-flex items-center gap-1.5 font-medium text-slate-700 dark:text-slate-200">
          <span
            class="w-2 h-2 rounded-full"
            :style="{ backgroundColor: connStore.activeSession.color }"
          />
          {{ connStore.activeSession.server.version }}
        </span>
        <span class="truncate">{{ connStore.activeSession.server.hostSummary }}</span>
        <span v-if="connStore.activeDatabase" class="inline-flex items-center gap-1 font-mono text-sky-500">
          <Database class="w-3 h-3" />
          {{ connStore.activeDatabase }}
        </span>
        <span v-if="connStore.activeSession.server.currentUser" class="font-mono">
          user: {{ connStore.activeSession.server.currentUser }}
        </span>
        <span
          v-if="connStore.activeSession.server.viaSshTunnel"
          class="inline-flex items-center gap-1 text-emerald-500"
        >
          <Terminal class="w-3 h-3" />
          SSH :{{ connStore.activeSession.sshLocalPort }}
        </span>
        <span
          v-if="connStore.activeSession.inTransaction"
          class="text-amber-500 font-semibold"
        >
          ● IN TRANSACTION
        </span>
      </template>
      <span v-else>Disconnected — Select or create a connection profile</span>
    </div>

    <div class="flex items-center gap-3">
      <span
        v-if="activityStore.primaryTask"
        class="inline-flex items-center gap-1.5 text-blue-600 dark:text-blue-400 font-semibold"
      >
        <Loader2 class="w-3 h-3 animate-spin" />
        {{ activityStore.primaryTask.label }} ({{ activityStore.primaryElapsedLabel }})
      </span>
      <span v-else-if="lastExecSummary" class="inline-flex items-center gap-1 text-slate-600 dark:text-slate-300">
        <Clock class="w-3 h-3" />
        {{ lastExecSummary.durationMs }} ms · {{ lastExecSummary.rows }} row(s)
      </span>
      <span class="inline-flex items-center gap-1 text-emerald-600 dark:text-emerald-400">
        <Shield class="w-3 h-3" />
        OS Vault Protected
      </span>
      <span v-if="connStore.activeSession?.server.readOnly" class="inline-flex items-center gap-1 text-amber-500">
        <Lock class="w-3 h-3" />
        Read-Only
      </span>
      <button
        type="button"
        title="Open Activity & Error Logs"
        class="inline-flex items-center gap-1 px-1.5 py-0.5 rounded hover:bg-slate-200 dark:hover:bg-slate-800 transition"
        :class="logStore.drawerOpen ? 'bg-blue-500/15 text-blue-600 dark:text-blue-400 font-semibold' : ''"
        @click="logStore.toggleDrawer"
      >
        <Terminal class="w-3 h-3" />
        <span>Logs</span>
        <span
          v-if="logStore.unreadErrors > 0"
          class="px-1 rounded-full bg-rose-500 text-white text-[9px] font-bold leading-tight"
        >
          {{ logStore.unreadErrors }}
        </span>
        <span v-else-if="logStore.entries.length > 0" class="text-[10px] opacity-70">
          ({{ logStore.entries.length }})
        </span>
      </button>
    </div>
  </footer>
</template>
