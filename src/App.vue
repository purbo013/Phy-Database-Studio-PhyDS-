<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue';
import {
  Activity,
  Archive,
  ArrowLeftRight,
  ChevronDown,
  Code2,
  Copy,
  Download,
  GitCompare,
  Layers,
  Loader2,
  Network,
  Pencil,
  Pin,
  Plus,
  RotateCcw,
  Shield,
  Table2,
  Upload,
  Wrench,
  X,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import ToastHost from '@/components/common/ToastHost.vue';
import UserManagementView from '@/components/admin/UserManagementView.vue';
import CompareView from '@/components/compare/CompareView.vue';
import TransferView from '@/components/transfer/TransferView.vue';
import ConnectionModal from '@/components/connection/ConnectionModal.vue';
import TableDataView from '@/components/data-grid/TableDataView.vue';
import TableStructureView from '@/components/data-grid/TableStructureView.vue';
import ErdDiagramView from '@/components/erd/ErdDiagramView.vue';
import BackupRestoreView from '@/components/import-export/BackupRestoreView.vue';
import ExportWizardView from '@/components/import-export/ExportWizardView.vue';
import ImportWizardView from '@/components/import-export/ImportWizardView.vue';
import AppLockOverlay from '@/components/layout/AppLockOverlay.vue';
import SettingsModal from '@/components/layout/SettingsModal.vue';
import WorkspaceManagerModal from '@/components/layout/WorkspaceManagerModal.vue';
import CommandPaletteModal from '@/components/layout/CommandPaletteModal.vue';
import GlobalLogsDrawer from '@/components/layout/GlobalLogsDrawer.vue';
import StatusBar from '@/components/layout/StatusBar.vue';
import TopToolbar from '@/components/layout/TopToolbar.vue';
import ConnectionTabBar from '@/components/layout/ConnectionTabBar.vue';
import MonitoringView from '@/components/monitoring/MonitoringView.vue';
import SidebarExplorer from '@/components/object-explorer/SidebarExplorer.vue';
import MonacoSqlEditor from '@/components/sql-editor/MonacoSqlEditor.vue';
import SqlBottomDrawer from '@/components/sql-editor/SqlBottomDrawer.vue';
import TableDesignerView from '@/components/structure/TableDesignerView.vue';
import { useActivityStore } from '@/stores/activityStore';
import { useAppLockStore } from '@/stores/appLockStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useLogStore } from '@/stores/logStore';
import { useSettingsStore } from '@/stores/settingsStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type { ConnectionProfile } from '@/types/database';

const activityStore = useActivityStore();
const appLockStore = useAppLockStore();
const connStore = useConnectionStore();
const logStore = useLogStore();
const workspaceStore = useWorkspaceStore();
const settingsStore = useSettingsStore();

const connectionModalOpen = ref(false);
const editingProfile = ref<ConnectionProfile | null>(null);
const settingsModalOpen = ref(false);
const workspaceModalOpen = ref(false);
const commandPaletteOpen = ref(false);

// Resizable pane dimensions (persisted in localStorage)
function readSavedNumber(key: string, fallback: number, min: number, max: number): number {
  try {
    const raw = Number(localStorage.getItem(key));
    if (Number.isFinite(raw) && raw >= min && raw <= max) return raw;
  } catch {
    // ignore storage errors
  }
  return fallback;
}

const sidebarWidth = ref(readSavedNumber('phyds:sidebarWidth', 280, 210, 520));
const bottomHeight = ref(readSavedNumber('phyds:bottomHeight', 285, 150, 560));
let resizingSidebar = false;
let resizingBottom = false;

const tabCtxMenu = ref<{ x: number; y: number; tabId: string; pinned: boolean; kind: string } | null>(null);
const renamingTabId = ref<string | null>(null);
const renameDraft = ref('');
const openTabsMenuOpen = ref(false);

function openTabContextMenu(e: MouseEvent, tabId: string, pinned: boolean, kind: string) {
  const x = Math.min(e.clientX, window.innerWidth - 210);
  const y = Math.min(e.clientY, window.innerHeight - 280);
  openTabsMenuOpen.value = false;
  tabCtxMenu.value = { x: Math.max(8, x), y: Math.max(8, y), tabId, pinned, kind };
}

function closeTabContextMenu() {
  tabCtxMenu.value = null;
  openTabsMenuOpen.value = false;
}

function startRenameTab(tabId: string, currentTitle: string) {
  renamingTabId.value = tabId;
  renameDraft.value = currentTitle;
}

function commitRenameTab() {
  if (renamingTabId.value) {
    workspaceStore.renameTab(renamingTabId.value, renameDraft.value);
    renamingTabId.value = null;
  }
}

function cancelRenameTab() {
  renamingTabId.value = null;
}

function openNewConnection() {
  editingProfile.value = null;
  connectionModalOpen.value = true;
}

function openEditConnection(profile: ConnectionProfile) {
  editingProfile.value = profile;
  connectionModalOpen.value = true;
}

function onPointerMove(e: MouseEvent) {
  if (resizingSidebar) {
    sidebarWidth.value = Math.min(520, Math.max(210, e.clientX));
  } else if (resizingBottom) {
    const fromBottom = window.innerHeight - e.clientY - 28;
    bottomHeight.value = Math.min(560, Math.max(150, fromBottom));
  }
}

function onPointerUp() {
  if (resizingSidebar) {
    try {
      localStorage.setItem('phyds:sidebarWidth', String(sidebarWidth.value));
    } catch {
      // ignore
    }
  }
  if (resizingBottom) {
    try {
      localStorage.setItem('phyds:bottomHeight', String(bottomHeight.value));
    } catch {
      // ignore
    }
  }
  resizingSidebar = false;
  resizingBottom = false;
}

function onGlobalKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape') {
    tabCtxMenu.value = null;
    openTabsMenuOpen.value = false;
    cancelRenameTab();
  }
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
    e.preventDefault();
    commandPaletteOpen.value = !commandPaletteOpen.value;
    return;
  }
  if ((e.ctrlKey || e.metaKey) && e.key === 'Tab') {
    e.preventDefault();
    workspaceStore.cycleTab(e.shiftKey ? -1 : 1);
    return;
  }
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'w') {
    if (workspaceStore.activeTab && !workspaceStore.activeTab.pinned) {
      e.preventDefault();
      workspaceStore.closeTab(workspaceStore.activeTab.id);
    }
    return;
  }
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 't' && e.shiftKey) {
    e.preventDefault();
    workspaceStore.restoreLastClosedTab();
  } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'n') {
    e.preventDefault();
    workspaceStore.newSqlTab({
      sessionId: connStore.activeSessionId,
      database: connStore.activeDatabase,
      schema: connStore.activeSchema,
    });
  }
}

let idleTimer: number | null = null;
function onUserActivity() {
  appLockStore.touchActivity();
}

function onWindowError(e: ErrorEvent) {
  logStore.record('ERROR', 'runtime', `Uncaught error: ${e.message}`);
}

function onUnhandledRejection(e: PromiseRejectionEvent) {
  const reason = e.reason instanceof Error ? e.reason.message : String(e.reason);
  logStore.record('ERROR', 'runtime', `Unhandled rejection: ${reason}`);
}

onMounted(async () => {
  window.addEventListener('mousemove', onPointerMove);
  window.addEventListener('mouseup', onPointerUp);
  window.addEventListener('keydown', onGlobalKeydown);
  window.addEventListener('click', closeTabContextMenu);
  window.addEventListener('pointerdown', onUserActivity);
  window.addEventListener('keydown', onUserActivity);
  window.addEventListener('error', onWindowError);
  window.addEventListener('unhandledrejection', onUnhandledRejection);
  idleTimer = window.setInterval(() => appLockStore.checkIdle(), 15_000);
  await settingsStore.load();
  await connStore.loadAll();
  await logStore.refreshFromBackend();
});

onBeforeUnmount(() => {
  window.removeEventListener('mousemove', onPointerMove);
  window.removeEventListener('mouseup', onPointerUp);
  window.removeEventListener('keydown', onGlobalKeydown);
  window.removeEventListener('click', closeTabContextMenu);
  window.removeEventListener('pointerdown', onUserActivity);
  window.removeEventListener('keydown', onUserActivity);
  window.removeEventListener('error', onWindowError);
  window.removeEventListener('unhandledrejection', onUnhandledRejection);
  if (idleTimer !== null) window.clearInterval(idleTimer);
});
</script>

<template>
  <div class="h-screen w-screen flex flex-col overflow-hidden bg-slate-50 dark:bg-surface-950 text-slate-900 dark:text-slate-100">
    <!-- Top Toolbar -->
    <TopToolbar
      @open-connection-modal="openNewConnection"
      @open-settings="settingsModalOpen = true"
      @open-workspaces="workspaceModalOpen = true"
      @open-command-palette="commandPaletteOpen = true"
    />

    <!-- Global Indeterminate Loading Strip -->
    <div class="h-0.5 w-full shrink-0 bg-transparent">
      <IndeterminateBar :active="activityStore.isBusy" />
    </div>

    <!-- Top Connection Tabs (SQLyog-style multi-session tabs, supports same profile in multiple tabs) -->
    <ConnectionTabBar @open-connection-modal="openNewConnection" />

    <!-- Main Workbench Body -->
    <div class="flex-1 min-h-0 flex overflow-hidden">
      <!-- Left Resizable Sidebar -->
      <div :style="{ width: `${sidebarWidth}px` }" class="shrink-0 h-full">
        <SidebarExplorer
          @new-connection="openNewConnection"
          @edit-connection="openEditConnection"
        />
      </div>

      <!-- Vertical Splitter -->
      <div
        class="w-1 cursor-col-resize bg-transparent hover:bg-blue-500/50 transition-colors shrink-0"
        @mousedown.prevent="resizingSidebar = true"
      />

      <!-- Center Workspace Area -->
      <main class="flex-1 min-w-0 h-full flex flex-col overflow-hidden">
        <!-- Multi-Tab Strip -->
        <div
          class="h-9 px-2 border-b border-slate-200 dark:border-slate-800 bg-slate-100 dark:bg-surface-900 flex items-center justify-between gap-2 select-none relative"
        >
          <div class="flex items-center gap-1 overflow-x-auto no-scrollbar py-0.5 min-w-0 flex-1">
            <!-- Scope Toggle (when multiple connections are active) -->
            <button
              v-if="connStore.sessions.length > 1"
              type="button"
              class="px-2 py-0.5 mr-1 rounded border text-[10px] font-semibold shrink-0 transition"
              :class="
                workspaceStore.tabScopeMode === 'current'
                  ? 'border-blue-500/40 bg-blue-500/10 text-blue-600 dark:text-blue-400'
                  : 'border-slate-300 dark:border-slate-700 bg-slate-200/70 dark:bg-slate-800 text-slate-600 dark:text-slate-300 hover:bg-slate-200 dark:hover:bg-slate-700'
              "
              :title="
                workspaceStore.tabScopeMode === 'all'
                  ? 'Showing all open tabs. Click to filter to active connection only.'
                  : 'Showing active connection tabs only. Click to show all open tabs.'
              "
              @click="
                workspaceStore.tabScopeMode =
                  workspaceStore.tabScopeMode === 'all' ? 'current' : 'all'
              "
            >
              {{
                workspaceStore.tabScopeMode === 'all'
                  ? `All (${workspaceStore.tabs.length})`
                  : connStore.activeSession?.profileName ?? 'Current'
              }}
            </button>

            <div
              v-for="tab in workspaceStore.visibleTabs"
              :key="tab.id"
              :title="workspaceStore.tabConnectionMeta(tab).tooltip"
              class="group flex items-center gap-1.5 px-2.5 py-1 rounded-t-md text-xs cursor-pointer border-x border-t transition shrink-0 relative"
              :class="
                workspaceStore.activeTabId === tab.id
                  ? 'bg-white dark:bg-surface-950 border-slate-300 dark:border-slate-700 text-slate-900 dark:text-white font-semibold shadow-2xs'
                  : 'border-transparent text-slate-500 dark:text-slate-400 hover:bg-slate-200/70 dark:hover:bg-slate-800/70'
              "
              :style="
                workspaceStore.activeTabId === tab.id
                  ? {
                      borderTopWidth: '2px',
                      borderTopColor: workspaceStore.tabConnectionMeta(tab).color || '#3b82f6',
                    }
                  : undefined
              "
              @click="workspaceStore.selectTab(tab.id)"
              @dblclick.stop="tab.kind === 'sql' && startRenameTab(tab.id, tab.title)"
              @auxclick.middle.prevent="workspaceStore.closeTab(tab.id)"
              @contextmenu.prevent.stop="openTabContextMenu($event, tab.id, tab.pinned, tab.kind)"
            >
              <!-- Connection Color Dot -->
              <span
                v-if="workspaceStore.tabConnectionMeta(tab).color"
                class="w-1.5 h-1.5 rounded-full shrink-0"
                :style="{ backgroundColor: workspaceStore.tabConnectionMeta(tab).color! }"
              />

              <Loader2
                v-if="tab.runningQueryId"
                class="w-3.5 h-3.5 animate-spin text-blue-500 shrink-0"
              />
              <Code2 v-else-if="tab.kind === 'sql'" class="w-3.5 h-3.5 text-blue-500 shrink-0" />
              <Table2 v-else-if="tab.kind === 'table-data'" class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
              <Wrench v-else-if="tab.kind === 'table-designer'" class="w-3.5 h-3.5 text-amber-500 shrink-0" />
              <Network v-else-if="tab.kind === 'erd'" class="w-3.5 h-3.5 text-cyan-500 shrink-0" />
              <Activity v-else-if="tab.kind === 'monitoring'" class="w-3.5 h-3.5 text-purple-400 shrink-0" />
              <Shield v-else-if="tab.kind === 'users'" class="w-3.5 h-3.5 text-rose-400 shrink-0" />
              <Upload v-else-if="tab.kind === 'import'" class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
              <Download v-else-if="tab.kind === 'export'" class="w-3.5 h-3.5 text-sky-500 shrink-0" />
              <Archive v-else-if="tab.kind === 'backup'" class="w-3.5 h-3.5 text-amber-400 shrink-0" />
              <GitCompare v-else-if="tab.kind === 'compare'" class="w-3.5 h-3.5 text-indigo-500 shrink-0" />
              <ArrowLeftRight v-else-if="tab.kind === 'transfer'" class="w-3.5 h-3.5 text-teal-500 shrink-0" />
              <Layers v-else class="w-3.5 h-3.5 text-indigo-400 shrink-0" />

              <!-- Inline Rename Input for SQL Tabs -->
              <input
                v-if="renamingTabId === tab.id"
                v-model="renameDraft"
                type="text"
                class="w-28 px-1 py-0 rounded border border-blue-500 bg-white dark:bg-surface-900 text-xs focus:outline-none"
                @click.stop
                @keydown.enter.prevent="commitRenameTab"
                @keydown.escape.prevent="cancelRenameTab"
                @blur="commitRenameTab"
              />
              <span v-else class="max-w-[150px] truncate">{{ tab.title }}</span>
              <span
                v-if="
                  renamingTabId !== tab.id &&
                  connStore.sessions.length > 1 &&
                  workspaceStore.tabScopeMode === 'all' &&
                  workspaceStore.tabConnectionMeta(tab).profileName
                "
                class="text-[10px] font-normal text-slate-400 max-w-[80px] truncate hidden sm:inline"
              >
                · {{ workspaceStore.tabConnectionMeta(tab).profileName }}
              </span>
              <span v-if="tab.dirty" class="w-1.5 h-1.5 rounded-full bg-amber-400 shrink-0" title="Unsaved SQL" />

              <button
                type="button"
                title="Pin / Unpin Tab"
                class="opacity-0 group-hover:opacity-100 transition p-0.5 rounded hover:bg-slate-200 dark:hover:bg-slate-800"
                :class="tab.pinned ? '!opacity-100 text-amber-500' : ''"
                @click.stop="workspaceStore.togglePinTab(tab.id)"
              >
                <Pin class="w-3 h-3" />
              </button>

              <button
                v-if="!tab.pinned"
                type="button"
                title="Close Tab (Ctrl+W)"
                class="opacity-50 group-hover:opacity-100 p-0.5 rounded hover:bg-rose-500/20 hover:text-rose-500"
                :class="workspaceStore.activeTabId === tab.id ? 'opacity-80' : ''"
                @click.stop="workspaceStore.closeTab(tab.id)"
              >
                <X class="w-3 h-3" />
              </button>
            </div>

            <button
              type="button"
              title="New SQL Editor Tab (Ctrl+N)"
              class="p-1 rounded hover:bg-slate-200 dark:hover:bg-slate-800 text-slate-500 shrink-0"
              @click="
                workspaceStore.newSqlTab({
                  sessionId: connStore.activeSessionId,
                  database: connStore.activeDatabase,
                  schema: connStore.activeSchema,
                })
              "
            >
              <Plus class="w-3.5 h-3.5" />
            </button>
          </div>

          <div class="flex items-center gap-1 shrink-0">
            <button
              v-if="workspaceStore.closedTabsStack.length > 0"
              type="button"
              title="Reopen Closed Tab (Ctrl+Shift+T)"
              class="px-2 py-0.5 rounded text-[11px] text-slate-500 hover:bg-slate-200 dark:hover:bg-slate-800 inline-flex items-center gap-1 shrink-0"
              @click="workspaceStore.restoreLastClosedTab"
            >
              <RotateCcw class="w-3 h-3" />
              <span class="hidden md:inline">Restore</span>
            </button>

            <!-- Open Tabs Dropdown List -->
            <button
              v-if="workspaceStore.visibleTabs.length > 1"
              type="button"
              title="List all open tabs"
              class="p-1 rounded hover:bg-slate-200 dark:hover:bg-slate-800 text-slate-500 inline-flex items-center gap-0.5 text-[10px]"
              @click.stop="openTabsMenuOpen = !openTabsMenuOpen"
            >
              <span>{{ workspaceStore.visibleTabs.length }}</span>
              <ChevronDown class="w-3.5 h-3.5" />
            </button>
          </div>

          <!-- Open Tabs Dropdown Popover -->
          <div
            v-if="openTabsMenuOpen"
            class="absolute right-2 top-9 z-50 w-72 max-h-80 overflow-y-auto rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl py-1 text-xs"
            @click.stop
          >
            <div class="px-3 py-1 text-[10px] font-bold uppercase tracking-wider text-slate-400 border-b border-slate-200 dark:border-slate-800">
              Open Tabs ({{ workspaceStore.visibleTabs.length }})
            </div>
            <button
              v-for="t in workspaceStore.visibleTabs"
              :key="t.id"
              type="button"
              class="w-full px-3 py-1.5 text-left flex items-center justify-between gap-2 hover:bg-slate-100 dark:hover:bg-slate-800"
              :class="workspaceStore.activeTabId === t.id ? 'bg-blue-500/10 text-blue-600 dark:text-blue-400 font-semibold' : ''"
              @click="
                workspaceStore.selectTab(t.id);
                openTabsMenuOpen = false;
              "
            >
              <div class="flex items-center gap-2 min-w-0">
                <span
                  class="w-2 h-2 rounded-full shrink-0"
                  :style="{ backgroundColor: workspaceStore.tabConnectionMeta(t).color || '#64748b' }"
                />
                <div class="min-w-0">
                  <div class="truncate">{{ t.title }}</div>
                  <div
                    v-if="workspaceStore.tabConnectionMeta(t).profileName || t.database"
                    class="text-[10px] text-slate-400 truncate font-normal"
                  >
                    {{ workspaceStore.tabConnectionMeta(t).profileName }}
                    <span v-if="t.database"> · {{ t.database }}</span>
                  </div>
                </div>
              </div>
              <span
                v-if="!t.pinned"
                class="p-0.5 rounded hover:bg-rose-500/20 hover:text-rose-500 text-slate-400 shrink-0"
                title="Close Tab"
                @click.stop="workspaceStore.closeTab(t.id)"
              >
                <X class="w-3 h-3" />
              </span>
            </button>
          </div>
        </div>

        <!-- Active Tab Body -->
        <template v-if="workspaceStore.activeTab">
          <!-- SQL Editor + Resizable Bottom Result/History Drawer -->
          <div
            v-if="workspaceStore.activeTab.kind === 'sql'"
            class="flex-1 min-h-0 flex flex-col overflow-hidden"
          >
            <div class="flex-1 min-h-0">
              <MonacoSqlEditor :tab="workspaceStore.activeTab" />
            </div>

            <div
              class="h-1 cursor-row-resize bg-transparent hover:bg-blue-500/50 transition-colors shrink-0"
              @mousedown.prevent="resizingBottom = true"
            />

            <div :style="{ height: `${bottomHeight}px` }" class="shrink-0">
              <SqlBottomDrawer :tab="workspaceStore.activeTab" />
            </div>
          </div>

          <!-- Table Data Browser -->
          <div
            v-else-if="workspaceStore.activeTab.kind === 'table-data'"
            class="flex-1 min-h-0"
          >
            <TableDataView :tab="workspaceStore.activeTab" />
          </div>

          <!-- Table Structure Inspector -->
          <div
            v-else-if="workspaceStore.activeTab.kind === 'table-structure'"
            class="flex-1 min-h-0"
          >
            <TableStructureView :tab="workspaceStore.activeTab" />
          </div>

          <!-- Visual Table Designer (Create / Alter) -->
          <div
            v-else-if="workspaceStore.activeTab.kind === 'table-designer'"
            class="flex-1 min-h-0"
          >
            <TableDesignerView :tab="workspaceStore.activeTab" />
          </div>

          <!-- Interactive ERD Diagram -->
          <div
            v-else-if="workspaceStore.activeTab.kind === 'erd'"
            class="flex-1 min-h-0"
          >
            <ErdDiagramView :tab="workspaceStore.activeTab" />
          </div>

          <!-- Server Monitoring & Process List -->
          <div
            v-else-if="workspaceStore.activeTab.kind === 'monitoring'"
            class="flex-1 min-h-0"
          >
            <MonitoringView :tab="workspaceStore.activeTab" />
          </div>

          <!-- User, Role & Privilege Manager -->
          <div
            v-else-if="workspaceStore.activeTab.kind === 'users'"
            class="flex-1 min-h-0"
          >
            <UserManagementView :tab="workspaceStore.activeTab" />
          </div>

          <!-- Data Import Wizard -->
          <div
            v-else-if="workspaceStore.activeTab.kind === 'import'"
            class="flex-1 min-h-0"
          >
            <ImportWizardView :tab="workspaceStore.activeTab" />
          </div>

          <!-- Data & Schema Export Wizard -->
          <div
            v-else-if="workspaceStore.activeTab.kind === 'export'"
            class="flex-1 min-h-0"
          >
            <ExportWizardView :tab="workspaceStore.activeTab" />
          </div>

          <!-- Database Backup & Restore Manager -->
          <div
            v-else-if="workspaceStore.activeTab.kind === 'backup'"
            class="flex-1 min-h-0"
          >
            <BackupRestoreView :tab="workspaceStore.activeTab" />
          </div>

          <!-- Schema & Data Compare + Synchronization SQL Generator -->
          <div
            v-else-if="workspaceStore.activeTab.kind === 'compare'"
            class="flex-1 min-h-0"
          >
            <CompareView :tab="workspaceStore.activeTab" />
          </div>

          <!-- Cross-Engine Data Transfer -->
          <div
            v-else-if="workspaceStore.activeTab.kind === 'transfer'"
            class="flex-1 min-h-0"
          >
            <TransferView :tab="workspaceStore.activeTab" />
          </div>
        </template>
      </main>
    </div>

    <!-- Global Activity & Error Logs Drawer -->
    <GlobalLogsDrawer />

    <!-- Bottom Status Bar -->
    <StatusBar />

    <!-- Modals & Toasts -->
    <ConnectionModal
      :open="connectionModalOpen"
      :editing-profile="editingProfile"
      @close="connectionModalOpen = false"
      @connected="connectionModalOpen = false"
    />
    <SettingsModal :open="settingsModalOpen" @close="settingsModalOpen = false" />
    <WorkspaceManagerModal :open="workspaceModalOpen" @close="workspaceModalOpen = false" />
    <!-- Tab Right-Click Context Menu -->
    <div
      v-if="tabCtxMenu"
      :style="{ left: `${tabCtxMenu.x}px`, top: `${tabCtxMenu.y}px` }"
      class="fixed z-50 w-48 rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl py-1 text-xs"
      @click.stop="closeTabContextMenu"
    >
      <template v-if="tabCtxMenu.kind === 'sql'">
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="
            startRenameTab(
              tabCtxMenu.tabId,
              workspaceStore.tabs.find((t) => t.id === tabCtxMenu?.tabId)?.title ?? '',
            )
          "
        >
          <Pencil class="w-3.5 h-3.5 text-blue-500 shrink-0" />
          <span>Rename Tab</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="workspaceStore.duplicateSqlTab(tabCtxMenu.tabId)"
        >
          <Copy class="w-3.5 h-3.5 text-slate-400 shrink-0" />
          <span>Duplicate Tab</span>
        </button>
        <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
      </template>
      <button
        type="button"
        class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
        @click="workspaceStore.togglePinTab(tabCtxMenu.tabId)"
      >
        <Pin class="w-3.5 h-3.5 text-amber-500 shrink-0" />
        <span>{{ tabCtxMenu.pinned ? 'Unpin Tab' : 'Pin Tab' }}</span>
      </button>
      <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
      <button
        type="button"
        :disabled="tabCtxMenu.pinned"
        class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-40 disabled:cursor-not-allowed flex items-center gap-2"
        @click="workspaceStore.closeTab(tabCtxMenu.tabId)"
      >
        <X class="w-3.5 h-3.5 shrink-0" />
        <span>Close</span>
      </button>
      <button
        type="button"
        class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800"
        @click="workspaceStore.closeOtherTabs(tabCtxMenu.tabId)"
      >
        Close Others
      </button>
      <button
        type="button"
        class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800"
        @click="workspaceStore.closeTabsToRight(tabCtxMenu.tabId)"
      >
        Close to the Right
      </button>
      <button
        type="button"
        class="w-full px-3 py-1.5 text-left hover:bg-rose-500/10 text-rose-500"
        @click="workspaceStore.closeAllUnpinnedTabs()"
      >
        Close All Unpinned
      </button>
      <template v-if="workspaceStore.closedTabsStack.length > 0">
        <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="workspaceStore.restoreLastClosedTab()"
        >
          <RotateCcw class="w-3.5 h-3.5 shrink-0" />
          <span>Reopen Closed Tab</span>
        </button>
      </template>
    </div>

    <CommandPaletteModal
      :open="commandPaletteOpen"
      @close="commandPaletteOpen = false"
      @open-connection-modal="openNewConnection"
      @open-settings="settingsModalOpen = true"
      @open-workspaces="workspaceModalOpen = true"
    />

    <AppLockOverlay />
    <ToastHost />
  </div>
</template>
