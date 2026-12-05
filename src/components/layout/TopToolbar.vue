<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';
import {
  Activity,
  Archive,
  ArrowLeftRight,
  Check,
  ChevronDown,
  Database,
  Download,
  FolderOpen,
  GitCompare,
  Layers,
  Loader2,
  Moon,
  Network,
  Play,
  Plus,
  RotateCcw,
  Settings,
  Shield,
  ShieldCheck,
  Sun,
  Upload,
} from 'lucide-vue-next';
import { backendApi, normalizeAppError } from '@/services/api';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useSettingsStore } from '@/stores/settingsStore';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';

const emit = defineEmits<{
  (e: 'open-connection-modal'): void;
  (e: 'open-settings'): void;
  (e: 'open-workspaces'): void;
}>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const workspaceStore = useWorkspaceStore();
const settingsStore = useSettingsStore();
const toasts = useToastStore();

const txBusy = ref(false);
const toolsMenuOpen = ref(false);
const toolsMenuRef = ref<HTMLElement | null>(null);

function handleDocumentClick(e: MouseEvent) {
  if (!toolsMenuOpen.value) return;
  if (toolsMenuRef.value && !toolsMenuRef.value.contains(e.target as Node)) {
    toolsMenuOpen.value = false;
  }
}

function handleKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape') toolsMenuOpen.value = false;
}

onMounted(() => {
  document.addEventListener('click', handleDocumentClick);
  document.addEventListener('keydown', handleKeydown);
});

onBeforeUnmount(() => {
  document.removeEventListener('click', handleDocumentClick);
  document.removeEventListener('keydown', handleKeydown);
});

const activeDatabases = computed(() => {
  if (!connStore.activeSessionId) return [];
  return connStore.explorerCache[connStore.activeSessionId]?.databases ?? [];
});

async function handleBeginTx() {
  if (!connStore.activeSessionId || txBusy.value) return;
  txBusy.value = true;
  try {
    await backendApi.beginTransaction(connStore.activeSessionId);
    await connStore.refreshSessionState();
    toasts.push({ kind: 'info', title: 'Transaction started (manual commit required)' });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    txBusy.value = false;
  }
}

async function handleCommitTx() {
  if (!connStore.activeSessionId || txBusy.value) return;
  txBusy.value = true;
  try {
    await backendApi.commitTransaction(connStore.activeSessionId);
    await connStore.refreshSessionState();
    toasts.push({ kind: 'success', title: 'Transaction committed' });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    txBusy.value = false;
  }
}

async function handleRollbackTx() {
  if (!connStore.activeSessionId || txBusy.value) return;
  txBusy.value = true;
  try {
    await backendApi.rollbackTransaction(connStore.activeSessionId);
    await connStore.refreshSessionState();
    toasts.push({ kind: 'warning', title: 'Transaction rolled back' });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    txBusy.value = false;
  }
}
</script>

<template>
  <header
    class="h-12 px-3 border-b border-slate-200 dark:border-slate-800 bg-white dark:bg-surface-900 flex items-center justify-between gap-3 select-none"
  >
    <!-- Left Brand + Active Connection/Database Selectors -->
    <div class="flex items-center gap-2.5 min-w-0">
      <div class="flex items-center gap-2 pr-2 border-r border-slate-200 dark:border-slate-800">
        <div class="w-7 h-7 rounded-lg bg-gradient-to-br from-blue-600 to-cyan-500 flex items-center justify-center text-white shadow-xs">
          <Database class="w-4 h-4" />
        </div>
        <div class="leading-tight">
          <div class="text-xs font-bold tracking-tight">PhyDS</div>
          <div class="text-[10px] text-slate-400">Database Studio</div>
        </div>
      </div>

      <!-- Active Session Switcher -->
      <select
        :value="connStore.activeSessionId ?? ''"
        class="rounded-lg border border-slate-200 dark:border-slate-700/80 bg-slate-50 dark:bg-surface-850 px-2.5 py-1.5 text-xs font-medium min-w-[170px] focus:outline-none focus:border-blue-500"
        @change="connStore.selectSession(($event.target as HTMLSelectElement).value)"
      >
        <option value="" disabled>No active connection</option>
        <option v-for="s in connStore.sessions" :key="s.sessionId" :value="s.sessionId">
          {{ s.profileName }} ({{ s.server.engine.toUpperCase() }})
        </option>
      </select>

      <!-- Active Database Switcher -->
      <select
        v-if="connStore.activeSession && activeDatabases.length > 0"
        v-model="connStore.activeDatabase"
        class="rounded-lg border border-slate-200 dark:border-slate-700/80 bg-slate-50 dark:bg-surface-850 px-2.5 py-1.5 text-xs font-mono min-w-[140px] focus:outline-none focus:border-blue-500"
      >
        <option v-for="db in activeDatabases" :key="db.name" :value="db.name">
          {{ db.name }}
        </option>
      </select>

      <!-- Phase 3 Quick Tools when Connected -->
      <template v-if="connStore.activeSession">
        <button
          type="button"
          title="Visual Create Table Designer"
          class="px-2.5 py-1.5 rounded-lg border border-slate-200 dark:border-slate-700/80 hover:bg-slate-100 dark:hover:bg-slate-800 text-xs font-medium inline-flex items-center gap-1.5 whitespace-nowrap"
          @click="
            workspaceStore.openTableDesignerTab(connStore.activeSession.sessionId, {
              database: connStore.activeDatabase,
              schema: connStore.activeSchema,
            })
          "
        >
          <Plus class="w-3.5 h-3.5 text-amber-500" />
          Table
        </button>
      </template>
    </div>

    <!-- Center Active Transaction Controls (only visible when TX is active) -->
    <div
      v-if="connStore.activeSession?.capabilities.supportsTransactions && connStore.activeSession.inTransaction"
      class="flex items-center gap-1.5 text-xs"
    >
        <span class="px-2 py-1 rounded-md bg-amber-500/15 text-amber-500 font-semibold text-[11px]">
          TX ACTIVE
        </span>
        <button
          type="button"
          class="px-2.5 py-1 rounded-lg bg-emerald-600 hover:bg-emerald-500 text-white font-semibold inline-flex items-center gap-1"
          @click="handleCommitTx"
        >
          <Check class="w-3.5 h-3.5" />
          Commit
        </button>
        <button
          type="button"
          class="px-2.5 py-1 rounded-lg bg-rose-600 hover:bg-rose-500 text-white font-semibold inline-flex items-center gap-1"
          @click="handleRollbackTx"
        >
          <RotateCcw class="w-3.5 h-3.5" />
          Rollback
        </button>
    </div>

    <!-- Right Utilities + Live Activity Pill -->
    <div class="flex items-center gap-1.5 text-xs">
      <div
        v-if="activityStore.primaryTask"
        class="px-2.5 py-1 rounded-full bg-blue-500/15 border border-blue-500/30 text-blue-600 dark:text-blue-300 font-medium inline-flex items-center gap-1.5 animate-pulse"
      >
        <Loader2 class="w-3.5 h-3.5 animate-spin text-blue-500 shrink-0" />
        <span class="max-w-[200px] truncate">{{ activityStore.primaryTask.label }}</span>
        <span class="font-mono text-[10px] opacity-80">{{ activityStore.primaryElapsedLabel }}</span>
      </div>

      <template v-if="connStore.activeSession">
        <button
          type="button"
          class="px-2.5 py-1.5 rounded-lg border border-slate-200 dark:border-slate-700/80 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1.5"
          title="Import CSV / Excel XLSX / JSON / SQL"
          @click="
            workspaceStore.openImportTab(connStore.activeSession.sessionId, {
              database: connStore.activeDatabase,
              schema: connStore.activeSchema,
            })
          "
        >
          <Upload class="w-3.5 h-3.5 text-emerald-500" />
          Import
        </button>

        <button
          type="button"
          class="px-2.5 py-1.5 rounded-lg border border-slate-200 dark:border-slate-700/80 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1.5"
          title="Export CSV / XLSX / JSON / SQL / ZIP / GZIP"
          @click="
            workspaceStore.openExportTab(connStore.activeSession.sessionId, {
              database: connStore.activeDatabase,
              schema: connStore.activeSchema,
            })
          "
        >
          <Download class="w-3.5 h-3.5 text-sky-500" />
          Export
        </button>

        <button
          type="button"
          class="px-2.5 py-1.5 rounded-lg border border-slate-200 dark:border-slate-700/80 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1.5"
          title="Database Backup & Restore"
          @click="
            workspaceStore.openBackupTab(
              connStore.activeSession.sessionId,
              connStore.activeSession.profileName,
              connStore.activeDatabase,
            )
          "
        >
          <Archive class="w-3.5 h-3.5 text-amber-500" />
          Backup
        </button>
      </template>

      <button
        type="button"
        class="px-2.5 py-1.5 rounded-lg border border-slate-200 dark:border-slate-700/80 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1.5 font-medium"
        title="Schema Compare, Data Compare & Synchronization SQL Generator"
        @click="
          workspaceStore.openCompareTab(
            connStore.activeSessionId,
            connStore.activeDatabase,
          )
        "
      >
        <GitCompare class="w-3.5 h-3.5 text-indigo-500" />
        <span>Compare</span>
      </button>

      <button
        type="button"
        class="px-2.5 py-1.5 rounded-lg border border-slate-200 dark:border-slate-700/80 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1.5 font-medium"
        title="Cross-engine data transfer & type mapping"
        @click="
          workspaceStore.openTransferTab(
            connStore.activeSessionId,
            connStore.activeDatabase,
          )
        "
      >
        <ArrowLeftRight class="w-3.5 h-3.5 text-teal-500" />
        <span>Transfer</span>
      </button>

      <!-- Grouped Tools Dropdown (ERD, Monitor, Users, Begin Tx) -->
      <div v-if="connStore.activeSession" ref="toolsMenuRef" class="relative">
        <button
          type="button"
          title="Tools (ERD, Monitor, Users, Transaction)"
          class="px-2.5 py-1.5 rounded-lg border border-slate-200 dark:border-slate-700/80 hover:bg-slate-100 dark:hover:bg-slate-800 text-xs font-medium inline-flex items-center gap-1.5"
          @click.stop="toolsMenuOpen = !toolsMenuOpen"
        >
          <Layers class="w-3.5 h-3.5 text-cyan-500" />
          Tools
          <ChevronDown class="w-3 h-3 text-slate-400 transition-transform" :class="toolsMenuOpen ? 'rotate-180' : ''" />
        </button>

        <div
          v-if="toolsMenuOpen"
          class="absolute right-0 mt-1.5 w-48 rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-xl py-1 z-50 text-xs"
        >
          <button
            type="button"
            class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
            title="Entity-Relationship Diagram (ERD)"
            @click="
              toolsMenuOpen = false;
              workspaceStore.openErdTab(
                connStore.activeSession.sessionId,
                connStore.activeDatabase,
                connStore.activeSchema,
              );
            "
          >
            <Network class="w-3.5 h-3.5 text-cyan-500 shrink-0" />
            <span>ERD</span>
          </button>

          <button
            type="button"
            class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
            title="Server Process Monitor & Storage Metrics"
            @click="
              toolsMenuOpen = false;
              workspaceStore.openMonitoringTab(
                connStore.activeSession.sessionId,
                connStore.activeSession.profileName,
                connStore.activeDatabase,
              );
            "
          >
            <Activity class="w-3.5 h-3.5 text-purple-400 shrink-0" />
            <span>Monitor</span>
          </button>

          <button
            v-if="connStore.activeSession.capabilities.supportsUsersRoles"
            type="button"
            class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
            title="Database Users, Roles & Permissions"
            @click="
              toolsMenuOpen = false;
              workspaceStore.openUsersTab(
                connStore.activeSession.sessionId,
                connStore.activeSession.profileName,
                connStore.activeDatabase,
              );
            "
          >
            <Shield class="w-3.5 h-3.5 text-rose-400 shrink-0" />
            <span>Users</span>
          </button>

          <template v-if="connStore.activeSession.capabilities.supportsTransactions && !connStore.activeSession.inTransaction">
            <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
            <button
              type="button"
              class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
              title="Start Manual Transaction"
              @click="
                toolsMenuOpen = false;
                handleBeginTx();
              "
            >
              <Play class="w-3.5 h-3.5 text-amber-500 shrink-0" />
              <span>Begin Tx</span>
            </button>
          </template>
        </div>
      </div>

      <span
        v-if="connStore.activeSession?.server.readOnly"
        class="px-2 py-1 rounded-md bg-amber-500/15 text-amber-500 font-semibold text-[11px] inline-flex items-center gap-1"
      >
        <ShieldCheck class="w-3.5 h-3.5" />
        Read-Only
      </span>

      <button
        type="button"
        title="Toggle Dark / Light Theme"
        class="p-2 rounded-lg hover:bg-slate-100 dark:hover:bg-slate-800 text-slate-500 dark:text-slate-300"
        @click="settingsStore.toggleDarkLight"
      >
        <Sun v-if="settingsStore.isDark" class="w-4 h-4" />
        <Moon v-else class="w-4 h-4" />
      </button>

      <button
        type="button"
        title="Save / restore SQL workspaces"
        class="p-2 rounded-lg hover:bg-slate-100 dark:hover:bg-slate-800 text-slate-500 dark:text-slate-300"
        @click="emit('open-workspaces')"
      >
        <FolderOpen class="w-4 h-4" />
      </button>

      <button
        type="button"
        title="Application Settings"
        class="p-2 rounded-lg hover:bg-slate-100 dark:hover:bg-slate-800 text-slate-500 dark:text-slate-300"
        @click="emit('open-settings')"
      >
        <Settings class="w-4 h-4" />
      </button>
    </div>
  </header>
</template>
