<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import {
  Activity,
  Clock,
  Database,
  HardDrive,
  Layers,
  Loader2,
  RefreshCw,
  Search,
  Slash,
  Trash2,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { formatBytes } from '@/services/sqlTools';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type { ServerMonitorSnapshot, ServerProcessItem, WorkspaceTab } from '@/types/database';

const props = defineProps<{ tab: WorkspaceTab }>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const workspaceStore = useWorkspaceStore();
const toasts = useToastStore();

const loading = ref(false);
const killingPid = ref<number | null>(null);
const snapshot = ref<ServerMonitorSnapshot | null>(null);
const subView = ref<'processes' | 'storage'>('processes');
const procFilter = ref('');
const autoRefreshSecs = ref(0); // Off by default per Spec Section 15
let refreshTimer: ReturnType<typeof setInterval> | null = null;

const confirmKillTarget = ref<{ proc: ServerProcessItem; queryOnly: boolean } | null>(null);

const session = computed(() =>
  connStore.sessions.find((s) => s.sessionId === props.tab.sessionId) ?? connStore.activeSession,
);

function formatUptime(secs?: number | null): string {
  if (secs === null || secs === undefined) return 'N/A';
  const days = Math.floor(secs / 86400);
  const hrs = Math.floor((secs % 86400) / 3600);
  const mins = Math.floor((secs % 3600) / 60);
  if (days > 0) return `${days}d ${hrs}h ${mins}m`;
  if (hrs > 0) return `${hrs}h ${mins}m`;
  return `${mins}m ${secs % 60}s`;
}

async function refreshMonitor() {
  if (!session.value) return;
  loading.value = true;
  try {
    snapshot.value = await backendApi.getServerMonitor(
      session.value.sessionId,
      props.tab.database ?? connStore.activeDatabase,
    );
    if (snapshot.value.engine === 'sqlite') {
      subView.value = 'storage';
    }
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loading.value = false;
  }
}

watch(autoRefreshSecs, (secs) => {
  if (refreshTimer) {
    clearInterval(refreshTimer);
    refreshTimer = null;
  }
  if (secs > 0) {
    refreshTimer = setInterval(() => {
      if (!loading.value) refreshMonitor();
    }, secs * 1000);
  }
});

onMounted(refreshMonitor);
onBeforeUnmount(() => {
  if (refreshTimer) clearInterval(refreshTimer);
});

const filteredProcesses = computed(() => {
  const list = snapshot.value?.processes ?? [];
  const q = procFilter.value.trim().toLowerCase();
  if (!q) return list;
  return list.filter(
    (p) =>
      String(p.pid).includes(q) ||
      (p.user ?? '').toLowerCase().includes(q) ||
      (p.database ?? '').toLowerCase().includes(q) ||
      (p.sqlText ?? '').toLowerCase().includes(q),
  );
});

const maxTableBytes = computed(() => {
  const vals = (snapshot.value?.tableMetrics ?? []).map((t) => t.totalBytes ?? 0);
  return Math.max(1, ...vals);
});

async function executeKill() {
  if (!session.value || !confirmKillTarget.value) return;
  const { proc, queryOnly } = confirmKillTarget.value;
  killingPid.value = proc.pid;
  try {
    await backendApi.killServerProcess(session.value.sessionId, proc.pid, queryOnly);
    toasts.push({
      kind: 'success',
      title: queryOnly ? `Cancelled query on PID ${proc.pid}` : `Terminated session PID ${proc.pid}`,
    });
    confirmKillTarget.value = null;
    await refreshMonitor();
  } catch (e) {
    const err = normalizeAppError(e);
    toasts.push({ kind: 'error', title: err.message, detail: err.detail });
  } finally {
    killingPid.value = null;
  }
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-950 text-xs">
    <!-- Toolbar -->
    <div class="px-4 py-2.5 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between gap-3 select-none">
      <div class="flex items-center gap-4">
        <button
          type="button"
          class="py-1 border-b-2 font-semibold transition"
          :class="subView === 'processes' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500'"
          @click="subView = 'processes'"
        >
          Running Queries & Processes ({{ snapshot?.processes.length ?? 0 }})
        </button>
        <button
          type="button"
          class="py-1 border-b-2 font-semibold transition"
          :class="subView === 'storage' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500'"
          @click="subView = 'storage'"
        >
          Table & Index Sizes ({{ snapshot?.tableMetrics.length ?? 0 }})
        </button>
      </div>

      <div class="flex items-center gap-2">
        <label class="text-slate-400">Auto-Refresh:</label>
        <select
          v-model.number="autoRefreshSecs"
          class="rounded-md border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-1"
        >
          <option :value="0">Manual Only (Safe)</option>
          <option :value="5">Every 5s</option>
          <option :value="15">Every 15s</option>
          <option :value="30">Every 30s</option>
        </select>

        <button
          type="button"
          :disabled="loading"
          class="px-3 py-1.5 rounded-md bg-blue-600 hover:bg-blue-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1.5"
          @click="refreshMonitor"
        >
          <RefreshCw class="w-3.5 h-3.5" :class="loading ? 'animate-spin' : ''" />
          {{ loading ? 'Refreshing…' : 'Refresh Snapshot' }}
        </button>
      </div>
    </div>

    <IndeterminateBar :active="loading || Boolean(killingPid)" />

    <div class="flex-1 min-h-0 overflow-auto p-4 space-y-4 relative">
      <!-- Visible Loading Overlay -->
      <div
        v-if="loading"
        class="absolute inset-0 z-20 bg-white/75 dark:bg-surface-950/75 backdrop-blur-xs flex items-center justify-center"
      >
        <div class="px-4 py-3 rounded-xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-lg flex items-center gap-3">
          <Loader2 class="w-5 h-5 animate-spin text-blue-500" />
          <div>
            <div class="font-semibold">Collecting server process & storage metrics…</div>
            <div v-if="activityStore.primaryElapsedLabel" class="font-mono text-[11px] text-blue-500">
              {{ activityStore.primaryElapsedLabel }}
            </div>
          </div>
        </div>
      </div>

      <!-- Summary KPI Cards -->
      <div v-if="snapshot" class="grid grid-cols-4 gap-3">
        <div class="p-3.5 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/70 dark:bg-surface-900">
          <div class="text-slate-400 text-[11px] flex items-center gap-1.5">
            <Database class="w-3.5 h-3.5 text-blue-500" />
            Server Version
          </div>
          <div class="mt-1 text-sm font-bold truncate">{{ snapshot.serverVersion }}</div>
        </div>

        <div class="p-3.5 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/70 dark:bg-surface-900">
          <div class="text-slate-400 text-[11px] flex items-center gap-1.5">
            <Clock class="w-3.5 h-3.5 text-emerald-500" />
            Server Uptime
          </div>
          <div class="mt-1 text-sm font-bold font-mono">{{ formatUptime(snapshot.uptimeSecs) }}</div>
        </div>

        <div class="p-3.5 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/70 dark:bg-surface-900">
          <div class="text-slate-400 text-[11px] flex items-center gap-1.5">
            <Activity class="w-3.5 h-3.5 text-amber-500" />
            Active Connections
          </div>
          <div class="mt-1 text-sm font-bold font-mono">{{ snapshot.activeConnections }}</div>
        </div>

        <div class="p-3.5 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/70 dark:bg-surface-900">
          <div class="text-slate-400 text-[11px] flex items-center gap-1.5">
            <HardDrive class="w-3.5 h-3.5 text-purple-400" />
            Database Size ({{ tab.database ?? connStore.activeDatabase ?? 'Active' }})
          </div>
          <div class="mt-1 text-sm font-bold font-mono">
            {{ formatBytes(snapshot.totalDatabaseBytes) || '—' }}
          </div>
        </div>
      </div>

      <!-- Engine / Privilege Notes -->
      <div
        v-for="(note, idx) in snapshot?.notes ?? []"
        :key="idx"
        class="p-2.5 rounded-lg border border-amber-500/30 bg-amber-500/10 text-amber-600 dark:text-amber-300 text-[11px]"
      >
        {{ note }}
      </div>

      <!-- PROCESSES VIEW -->
      <div v-if="subView === 'processes'" class="space-y-2.5">
        <div class="relative w-72">
          <Search class="w-3.5 h-3.5 text-slate-400 absolute left-2.5 top-2" />
          <input
            v-model="procFilter"
            type="text"
            placeholder="Filter by PID, user, DB, or SQL..."
            class="w-full pl-8 pr-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850"
          />
        </div>

        <table class="w-full border-collapse font-mono text-[11px]">
          <thead>
            <tr class="border-b border-slate-200 dark:border-slate-700 text-left text-slate-500">
              <th class="py-2 px-3">PID</th>
              <th class="py-2 px-3">User</th>
              <th class="py-2 px-3">Client Host</th>
              <th class="py-2 px-3">Database</th>
              <th class="py-2 px-3">State</th>
              <th class="py-2 px-3">Time (s)</th>
              <th class="py-2 px-3">Current SQL</th>
              <th class="py-2 px-3 text-right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="filteredProcesses.length === 0">
              <td colspan="8" class="py-8 text-center text-slate-400 font-sans">
                No active queries or client processes reported.
              </td>
            </tr>
            <tr
              v-for="proc in filteredProcesses"
              :key="proc.pid"
              class="border-b border-slate-100 dark:border-slate-800/70 hover:bg-slate-50 dark:hover:bg-surface-900/60"
            >
              <td class="py-2 px-3 font-semibold text-blue-500">{{ proc.pid }}</td>
              <td class="py-2 px-3">{{ proc.user ?? '—' }}</td>
              <td class="py-2 px-3 text-slate-400">{{ proc.host ?? '—' }}</td>
              <td class="py-2 px-3 text-sky-500">{{ proc.database ?? '—' }}</td>
              <td class="py-2 px-3">
                <span class="px-1.5 py-0.5 rounded bg-slate-200 dark:bg-slate-800 text-[10px]">
                  {{ proc.state ?? 'idle' }}
                </span>
              </td>
              <td class="py-2 px-3">{{ proc.durationSecs ?? 0 }}s</td>
              <td class="py-2 px-3 max-w-md truncate" :title="proc.sqlText ?? ''">
                {{ proc.sqlText ?? '—' }}
              </td>
              <td class="py-2 px-3 text-right whitespace-nowrap space-x-1">
                <button
                  type="button"
                  class="px-2 py-0.5 rounded border border-amber-500/40 text-amber-500 hover:bg-amber-500/15 inline-flex items-center gap-1"
                  @click="confirmKillTarget = { proc, queryOnly: true }"
                >
                  <Slash class="w-3 h-3" />
                  Cancel Query
                </button>
                <button
                  type="button"
                  class="px-2 py-0.5 rounded border border-rose-500/40 text-rose-500 hover:bg-rose-500/15 inline-flex items-center gap-1"
                  @click="confirmKillTarget = { proc, queryOnly: false }"
                >
                  <Trash2 class="w-3 h-3" />
                  Kill
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <!-- STORAGE & INDEX FOOTPRINT VIEW -->
      <div v-else class="space-y-2">
        <table class="w-full border-collapse font-mono text-[11px]">
          <thead>
            <tr class="border-b border-slate-200 dark:border-slate-700 text-left text-slate-500">
              <th class="py-2 px-3">Table</th>
              <th class="py-2 px-3">Estimated Rows</th>
              <th class="py-2 px-3">Data Size</th>
              <th class="py-2 px-3">Index Size</th>
              <th class="py-2 px-3">Total Size</th>
              <th class="py-2 px-3 w-48">Distribution</th>
              <th class="py-2 px-3 text-right">Inspect</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="m in snapshot?.tableMetrics ?? []"
              :key="m.tableName"
              class="border-b border-slate-100 dark:border-slate-800/70"
            >
              <td class="py-2 px-3 font-semibold">{{ m.tableName }}</td>
              <td class="py-2 px-3">{{ m.rowEstimate ?? '—' }}</td>
              <td class="py-2 px-3 text-sky-500">{{ formatBytes(m.dataBytes) || '—' }}</td>
              <td class="py-2 px-3 text-purple-400">{{ formatBytes(m.indexBytes) || '—' }}</td>
              <td class="py-2 px-3 font-semibold">{{ formatBytes(m.totalBytes) || '—' }}</td>
              <td class="py-2 px-3">
                <div class="w-full h-2 rounded-full bg-slate-200 dark:bg-slate-800 overflow-hidden">
                  <div
                    class="h-full bg-gradient-to-r from-blue-500 to-purple-500"
                    :style="{ width: `${Math.max(4, Math.round(((m.totalBytes ?? 0) / maxTableBytes) * 100))}%` }"
                  />
                </div>
              </td>
              <td class="py-2 px-3 text-right">
                <button
                  v-if="session"
                  type="button"
                  class="px-2 py-0.5 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1"
                  @click="
                    workspaceStore.openTableStructureTab(session.sessionId, {
                      database: tab.database ?? connStore.activeDatabase,
                      schema: tab.schema ?? connStore.activeSchema,
                      table: m.tableName,
                    })
                  "
                >
                  <Layers class="w-3 h-3 text-indigo-400" />
                  Indexes & Structure
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Kill Confirmation Modal -->
    <div
      v-if="confirmKillTarget"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 p-4"
    >
      <div class="w-full max-w-md rounded-xl border border-rose-500/40 bg-white dark:bg-surface-900 p-5 space-y-3 shadow-2xl">
        <h3 class="text-sm font-semibold text-rose-500">
          {{ confirmKillTarget.queryOnly ? 'Cancel Running Query?' : 'Terminate Database Session?' }}
        </h3>
        <p class="text-slate-500">
          Target PID <strong>{{ confirmKillTarget.proc.pid }}</strong>
          (user: <code>{{ confirmKillTarget.proc.user ?? 'unknown' }}</code>)
        </p>
        <pre v-if="confirmKillTarget.proc.sqlText" class="p-2.5 rounded bg-slate-950 text-slate-200 font-mono text-[11px] max-h-28 overflow-auto">{{ confirmKillTarget.proc.sqlText }}</pre>
        <div class="flex justify-end gap-2 pt-2">
          <button type="button" class="px-3 py-1.5 rounded border border-slate-300 dark:border-slate-700" @click="confirmKillTarget = null">
            Cancel
          </button>
          <button
            type="button"
            :disabled="Boolean(killingPid)"
            class="px-3.5 py-1.5 rounded bg-rose-600 hover:bg-rose-500 text-white font-semibold inline-flex items-center gap-1.5"
            @click="executeKill"
          >
            <Loader2 v-if="killingPid" class="w-3.5 h-3.5 animate-spin" />
            <span>Confirm</span>
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
