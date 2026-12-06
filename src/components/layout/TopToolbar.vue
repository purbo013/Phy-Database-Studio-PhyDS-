<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import {
  Activity,
  AlertTriangle,
  Archive,
  ArrowLeftRight,
  Check,
  ChevronDown,
  Download,
  Eraser,
  FolderOpen,
  GitCompare,
  Layers,
  Loader2,
  Lock,
  Moon,
  Network,
  Play,
  Plus,
  RotateCcw,
  Search,
  Settings,
  Shield,
  ShieldCheck,
  Sun,
  Trash2,
  Upload,
} from 'lucide-vue-next';
import { backendApi, normalizeAppError } from '@/services/api';
import { useActivityStore } from '@/stores/activityStore';
import { useAppLockStore } from '@/stores/appLockStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useSettingsStore } from '@/stores/settingsStore';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';

const emit = defineEmits<{
  (e: 'open-connection-modal'): void;
  (e: 'open-settings'): void;
  (e: 'open-workspaces'): void;
  (e: 'open-command-palette'): void;
}>();

const activityStore = useActivityStore();
const appLockStore = useAppLockStore();
const connStore = useConnectionStore();
const workspaceStore = useWorkspaceStore();
const settingsStore = useSettingsStore();
const toasts = useToastStore();

const txBusy = ref(false);
const toolsMenuOpen = ref(false);
const toolsMenuRef = ref<HTMLElement | null>(null);
const toolActionBusy = ref(false);
const confirmToolAction = ref<{
  kind: 'database' | 'table' | 'empty_database' | 'truncate_table';
  title: string;
  targetName: string;
  database?: string | null;
  schema?: string | null;
} | null>(null);

const isTableSelected = computed(
  () => connStore.selectedObject?.kind === 'table' && Boolean(connStore.selectedObject.table),
);

const selectedTable = computed(() =>
  isTableSelected.value ? connStore.selectedObject : null,
);

watch(
  () => workspaceStore.activeTab,
  (tab) => {
    if (tab?.tableRef?.table) {
      connStore.selectedObject = {
        kind: 'table',
        database: tab.tableRef.database ?? connStore.activeDatabase ?? '',
        schema: tab.tableRef.schema ?? connStore.activeSchema ?? null,
        table: tab.tableRef.table,
      };
    }
  },
);

function requestToolAction(kind: 'database' | 'table' | 'empty_database' | 'truncate_table') {
  toolsMenuOpen.value = false;
  if (kind === 'truncate_table' || kind === 'table') {
    const tbl = selectedTable.value;
    if (!tbl?.table) return;
    confirmToolAction.value = {
      kind,
      title:
        kind === 'truncate_table'
          ? `Truncate Table '${tbl.table}'?`
          : `Delete Table '${tbl.table}'?`,
      targetName: tbl.table,
      database: tbl.database || connStore.activeDatabase,
      schema: tbl.schema ?? connStore.activeSchema,
    };
    return;
  }
  const db = connStore.activeDatabase;
  if (!db) return;
  confirmToolAction.value = {
    kind,
    title:
      kind === 'empty_database'
        ? `Empty Database '${db}'?`
        : `Delete Database '${db}'?`,
    targetName: db,
    database: kind === 'empty_database' ? db : null,
    schema: kind === 'empty_database' ? connStore.activeSchema : null,
  };
}

async function submitToolAction() {
  if (!confirmToolAction.value || !connStore.activeSession) return;
  toolActionBusy.value = true;
  const sess = connStore.activeSession;
  const { kind, targetName, database, schema } = confirmToolAction.value;
  try {
    await backendApi.dropDatabaseObject(
      sess.sessionId,
      kind,
      targetName,
      kind === 'database' ? null : (database ?? null),
      schema ?? null,
    );
    if (kind === 'database') {
      if (connStore.activeDatabase === targetName) {
        connStore.activeDatabase = null;
      }
      if (connStore.selectedObject?.database === targetName) {
        connStore.selectedObject = null;
      }
      await connStore.loadDatabases(sess.sessionId, true);
      toasts.push({ kind: 'warning', title: `Deleted database '${targetName}'` });
    } else if (kind === 'table') {
      const db = database ?? connStore.activeDatabase;
      if (db) {
        await connStore.loadObjects(sess.sessionId, db, schema ?? db, true);
      }
      connStore.selectedObject = db ? { kind: 'database', database: db } : null;
      toasts.push({ kind: 'warning', title: `Deleted table '${targetName}'` });
    } else if (kind === 'empty_database') {
      await connStore.loadDatabases(sess.sessionId, true);
      await connStore.loadObjects(sess.sessionId, targetName, schema ?? targetName, true);
      toasts.push({ kind: 'warning', title: `Emptied database '${targetName}'` });
    } else {
      toasts.push({ kind: 'warning', title: `Truncated table '${targetName}'` });
    }
    confirmToolAction.value = null;
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    toolActionBusy.value = false;
  }
}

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
        <div
          class="w-7 h-7 rounded-lg bg-gradient-to-br from-blue-600 via-sky-500 to-cyan-400 flex flex-col items-center justify-center text-white shadow-xs ring-1 ring-white/20 leading-none select-none"
          title="Phy Database Studio (PhyDS)"
        >
          <span class="text-[8.5px] font-black tracking-wider">PHY</span>
          <span class="text-[8px] font-bold tracking-widest text-cyan-100 mt-[1px]">DS</span>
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
        @change="
          connStore.selectedObject = connStore.activeDatabase
            ? { kind: 'database', database: connStore.activeDatabase }
            : null
        "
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

      <!-- Grouped Tools Dropdown (Compare, Transfer, ERD, Monitor, Users, Tx & Maintenance) -->
      <div ref="toolsMenuRef" class="relative">
        <button
          type="button"
          title="Tools (Compare, Transfer, ERD, Monitor, Users, Transaction)"
          class="px-2.5 py-1.5 rounded-lg border border-slate-200 dark:border-slate-700/80 hover:bg-slate-100 dark:hover:bg-slate-800 text-xs font-medium inline-flex items-center gap-1.5"
          @click.stop="toolsMenuOpen = !toolsMenuOpen"
        >
          <Layers class="w-3.5 h-3.5 text-cyan-500" />
          Tools
          <ChevronDown class="w-3 h-3 text-slate-400 transition-transform" :class="toolsMenuOpen ? 'rotate-180' : ''" />
        </button>

        <div
          v-if="toolsMenuOpen"
          class="absolute right-0 mt-1.5 w-72 rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-xl py-1.5 z-50 text-xs"
        >
          <button
            type="button"
            class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-start gap-2.5"
            title="Schema Compare, Data Compare & Synchronization SQL Generator"
            @click="
              toolsMenuOpen = false;
              workspaceStore.openCompareTab(
                connStore.activeSessionId,
                connStore.activeDatabase,
              );
            "
          >
            <GitCompare class="w-4 h-4 text-indigo-500 shrink-0 mt-0.5" />
            <div class="min-w-0">
              <div class="font-medium leading-tight">Compare</div>
              <div class="text-[10px] text-slate-500 dark:text-slate-400 leading-tight mt-0.5">
                Compare schemas, table data &amp; sync SQL
              </div>
            </div>
          </button>

          <button
            type="button"
            class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-start gap-2.5"
            title="Cross-engine data transfer & type mapping"
            @click="
              toolsMenuOpen = false;
              workspaceStore.openTransferTab(
                connStore.activeSessionId,
                connStore.activeDatabase,
              );
            "
          >
            <ArrowLeftRight class="w-4 h-4 text-teal-500 shrink-0 mt-0.5" />
            <div class="min-w-0">
              <div class="font-medium leading-tight">Transfer</div>
              <div class="text-[10px] text-slate-500 dark:text-slate-400 leading-tight mt-0.5">
                Migrate tables across connections or engines
              </div>
            </div>
          </button>

          <template v-if="connStore.activeSession">
            <div class="my-1 border-t border-slate-200 dark:border-slate-800" />

            <button
              type="button"
              class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-start gap-2.5"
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
              <Network class="w-4 h-4 text-cyan-500 shrink-0 mt-0.5" />
              <div class="min-w-0">
                <div class="font-medium leading-tight">ERD</div>
                <div class="text-[10px] text-slate-500 dark:text-slate-400 leading-tight mt-0.5">
                  Visualize table relations &amp; foreign keys
                </div>
              </div>
            </button>

            <button
              type="button"
              class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-start gap-2.5"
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
              <Activity class="w-4 h-4 text-purple-400 shrink-0 mt-0.5" />
              <div class="min-w-0">
                <div class="font-medium leading-tight">Monitor</div>
                <div class="text-[10px] text-slate-500 dark:text-slate-400 leading-tight mt-0.5">
                  Inspect running queries, processes &amp; storage
                </div>
              </div>
            </button>

            <button
              v-if="connStore.activeSession.capabilities.supportsUsersRoles"
              type="button"
              class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-start gap-2.5"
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
              <Shield class="w-4 h-4 text-rose-400 shrink-0 mt-0.5" />
              <div class="min-w-0">
                <div class="font-medium leading-tight">Users</div>
                <div class="text-[10px] text-slate-500 dark:text-slate-400 leading-tight mt-0.5">
                  Manage database accounts &amp; privileges
                </div>
              </div>
            </button>

            <template v-if="connStore.activeSession.capabilities.supportsTransactions && !connStore.activeSession.inTransaction">
              <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
              <button
                type="button"
                class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-start gap-2.5"
                title="Start Manual Transaction"
                @click="
                  toolsMenuOpen = false;
                  handleBeginTx();
                "
              >
                <Play class="w-4 h-4 text-amber-500 shrink-0 mt-0.5" />
                <div class="min-w-0">
                  <div class="font-medium leading-tight">Begin Tx</div>
                  <div class="text-[10px] text-slate-500 dark:text-slate-400 leading-tight mt-0.5">
                    Start manual transaction with Commit/Rollback
                  </div>
                </div>
              </button>
            </template>

            <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
            <button
              type="button"
              :disabled="!isTableSelected"
              class="w-full px-3 py-2 text-left hover:bg-amber-500/10 text-amber-600 dark:text-amber-400 disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent flex items-start gap-2.5"
              @click="requestToolAction('truncate_table')"
            >
              <Eraser class="w-4 h-4 shrink-0 mt-0.5" />
              <div class="min-w-0">
                <div class="font-medium leading-tight">Truncate Table</div>
                <div class="text-[10px] text-slate-500 dark:text-slate-400 leading-tight mt-0.5">
                  Remove all rows, keep table structure
                </div>
              </div>
            </button>

            <button
              type="button"
              :disabled="isTableSelected || !connStore.activeDatabase"
              class="w-full px-3 py-2 text-left hover:bg-amber-500/10 text-amber-600 dark:text-amber-400 disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent flex items-start gap-2.5"
              @click="requestToolAction('empty_database')"
            >
              <Eraser class="w-4 h-4 shrink-0 mt-0.5" />
              <div class="min-w-0">
                <div class="font-medium leading-tight">Empty Database</div>
                <div class="text-[10px] text-slate-500 dark:text-slate-400 leading-tight mt-0.5">
                  Drop all tables &amp; views in active database
                </div>
              </div>
            </button>

            <button
              v-if="isTableSelected"
              type="button"
              class="w-full px-3 py-2 text-left hover:bg-rose-500/10 text-rose-500 flex items-start gap-2.5"
              @click="requestToolAction('table')"
            >
              <Trash2 class="w-4 h-4 shrink-0 mt-0.5" />
              <div class="min-w-0">
                <div class="font-medium leading-tight">Delete Table</div>
                <div class="text-[10px] text-rose-400/80 leading-tight mt-0.5">
                  Permanently drop selected table
                </div>
              </div>
            </button>

            <button
              v-else
              type="button"
              :disabled="!connStore.activeDatabase || !connStore.activeSession.capabilities.supportsDatabases"
              class="w-full px-3 py-2 text-left hover:bg-rose-500/10 text-rose-500 disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent flex items-start gap-2.5"
              @click="requestToolAction('database')"
            >
              <Trash2 class="w-4 h-4 shrink-0 mt-0.5" />
              <div class="min-w-0">
                <div class="font-medium leading-tight">Delete Database</div>
                <div class="text-[10px] text-rose-400/80 leading-tight mt-0.5">
                  Permanently drop active database
                </div>
              </div>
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
        title="Command Palette / Quick Jump (Ctrl+K)"
        class="px-2 py-1.5 rounded-lg border border-slate-200 dark:border-slate-700/80 hover:bg-slate-100 dark:hover:bg-slate-800 text-slate-500 dark:text-slate-300 inline-flex items-center gap-1.5"
        @click="emit('open-command-palette')"
      >
        <Search class="w-3.5 h-3.5" />
        <kbd class="text-[10px] font-mono text-slate-400">Ctrl+K</kbd>
      </button>

      <button
        v-if="appLockStore.isEnabled"
        type="button"
        title="Lock PhyDS Now"
        class="p-2 rounded-lg hover:bg-slate-100 dark:hover:bg-slate-800 text-amber-500"
        @click="appLockStore.lockNow()"
      >
        <Lock class="w-4 h-4" />
      </button>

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

  <!-- Confirmation Modal for Destructive Tools Actions -->
  <div
    v-if="confirmToolAction"
    class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 p-4"
  >
    <div class="w-full max-w-md rounded-xl border border-rose-500/40 bg-white dark:bg-surface-900 p-5 space-y-3 shadow-xl text-xs">
      <h3 class="text-sm font-semibold text-rose-500 flex items-center gap-2">
        <AlertTriangle class="w-4 h-4 shrink-0" />
        {{ confirmToolAction.title }}
      </h3>
      <p class="text-slate-600 dark:text-slate-300 leading-relaxed">
        <template v-if="confirmToolAction.kind === 'database'">
          This operation permanently deletes database <strong>{{ confirmToolAction.targetName }}</strong> and all its objects and data.
        </template>
        <template v-else-if="confirmToolAction.kind === 'table'">
          This operation permanently deletes table <strong>{{ confirmToolAction.targetName }}</strong> and all its data from <code>{{ confirmToolAction.database ?? 'database' }}</code>.
        </template>
        <template v-else-if="confirmToolAction.kind === 'empty_database'">
          This operation permanently drops all tables and views inside database <strong>{{ confirmToolAction.targetName }}</strong>, leaving an empty database.
        </template>
        <template v-else>
          This operation permanently removes all rows from table <strong>{{ confirmToolAction.targetName }}</strong>.
        </template>
      </p>
      <div class="flex justify-end gap-2 pt-1">
        <button
          type="button"
          class="px-3 py-1.5 rounded border border-slate-300 dark:border-slate-700"
          :disabled="toolActionBusy"
          @click="confirmToolAction = null"
        >
          Cancel
        </button>
        <button
          type="button"
          class="px-3.5 py-1.5 rounded bg-rose-600 hover:bg-rose-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1.5"
          :disabled="toolActionBusy"
          @click="submitToolAction"
        >
          <Loader2 v-if="toolActionBusy" class="w-3.5 h-3.5 animate-spin" />
          <span>Confirm</span>
        </button>
      </div>
    </div>
  </div>
</template>
