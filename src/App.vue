<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue';
import {
  Activity,
  Archive,
  ArrowLeftRight,
  Code2,
  Download,
  GitCompare,
  Layers,
  Loader2,
  Network,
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
import StatusBar from '@/components/layout/StatusBar.vue';
import TopToolbar from '@/components/layout/TopToolbar.vue';
import MonitoringView from '@/components/monitoring/MonitoringView.vue';
import SidebarExplorer from '@/components/object-explorer/SidebarExplorer.vue';
import MonacoSqlEditor from '@/components/sql-editor/MonacoSqlEditor.vue';
import SqlBottomDrawer from '@/components/sql-editor/SqlBottomDrawer.vue';
import TableDesignerView from '@/components/structure/TableDesignerView.vue';
import { useActivityStore } from '@/stores/activityStore';
import { useAppLockStore } from '@/stores/appLockStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useSettingsStore } from '@/stores/settingsStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type { ConnectionProfile } from '@/types/database';

const activityStore = useActivityStore();
const appLockStore = useAppLockStore();
const connStore = useConnectionStore();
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

const tabCtxMenu = ref<{ x: number; y: number; tabId: string; pinned: boolean } | null>(null);

function openTabContextMenu(e: MouseEvent, tabId: string, pinned: boolean) {
  const x = Math.min(e.clientX, window.innerWidth - 210);
  const y = Math.min(e.clientY, window.innerHeight - 240);
  tabCtxMenu.value = { x: Math.max(8, x), y: Math.max(8, y), tabId, pinned };
}

function closeTabContextMenu() {
  tabCtxMenu.value = null;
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
  if (e.key === 'Escape') tabCtxMenu.value = null;
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
    e.preventDefault();
    commandPaletteOpen.value = !commandPaletteOpen.value;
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

onMounted(async () => {
  window.addEventListener('mousemove', onPointerMove);
  window.addEventListener('mouseup', onPointerUp);
  window.addEventListener('keydown', onGlobalKeydown);
  window.addEventListener('click', closeTabContextMenu);
  window.addEventListener('pointerdown', onUserActivity);
  window.addEventListener('keydown', onUserActivity);
  idleTimer = window.setInterval(() => appLockStore.checkIdle(), 15_000);
  await settingsStore.load();
  await connStore.loadAll();
});

onBeforeUnmount(() => {
  window.removeEventListener('mousemove', onPointerMove);
  window.removeEventListener('mouseup', onPointerUp);
  window.removeEventListener('keydown', onGlobalKeydown);
  window.removeEventListener('click', closeTabContextMenu);
  window.removeEventListener('pointerdown', onUserActivity);
  window.removeEventListener('keydown', onUserActivity);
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
          class="h-9 px-2 border-b border-slate-200 dark:border-slate-800 bg-slate-100 dark:bg-surface-900 flex items-center justify-between gap-2 select-none"
        >
          <div class="flex items-center gap-1 overflow-x-auto no-scrollbar py-1">
            <span
              v-if="connStore.activeSession"
              class="px-2 py-0.5 mr-1 rounded bg-slate-200/80 dark:bg-slate-800 text-[10px] font-semibold text-slate-600 dark:text-slate-300 shrink-0 max-w-[140px] truncate"
              :title="`Tabs for ${connStore.activeSession.profileName}`"
            >
              {{ connStore.activeSession.profileName }}
            </span>
            <div
              v-for="tab in workspaceStore.visibleTabs"
              :key="tab.id"
              class="group flex items-center gap-1.5 px-2.5 py-1 rounded-md text-xs cursor-pointer border transition shrink-0"
              :class="
                workspaceStore.activeTabId === tab.id
                  ? 'bg-white dark:bg-surface-950 border-slate-300 dark:border-slate-700 text-blue-600 dark:text-blue-400 font-semibold shadow-2xs'
                  : 'border-transparent text-slate-500 hover:bg-slate-200/70 dark:hover:bg-slate-800/70'
              "
              @click="workspaceStore.activeTabId = tab.id"
              @auxclick.middle.prevent="workspaceStore.closeTab(tab.id)"
              @contextmenu.prevent.stop="openTabContextMenu($event, tab.id, tab.pinned)"
            >
              <Loader2
                v-if="tab.runningQueryId"
                class="w-3.5 h-3.5 animate-spin text-blue-500"
              />
              <Code2 v-else-if="tab.kind === 'sql'" class="w-3.5 h-3.5 text-blue-500" />
              <Table2 v-else-if="tab.kind === 'table-data'" class="w-3.5 h-3.5 text-emerald-500" />
              <Wrench v-else-if="tab.kind === 'table-designer'" class="w-3.5 h-3.5 text-amber-500" />
              <Network v-else-if="tab.kind === 'erd'" class="w-3.5 h-3.5 text-cyan-500" />
              <Activity v-else-if="tab.kind === 'monitoring'" class="w-3.5 h-3.5 text-purple-400" />
              <Shield v-else-if="tab.kind === 'users'" class="w-3.5 h-3.5 text-rose-400" />
              <Upload v-else-if="tab.kind === 'import'" class="w-3.5 h-3.5 text-emerald-500" />
              <Download v-else-if="tab.kind === 'export'" class="w-3.5 h-3.5 text-sky-500" />
              <Archive v-else-if="tab.kind === 'backup'" class="w-3.5 h-3.5 text-amber-400" />
              <GitCompare v-else-if="tab.kind === 'compare'" class="w-3.5 h-3.5 text-indigo-500" />
              <ArrowLeftRight v-else-if="tab.kind === 'transfer'" class="w-3.5 h-3.5 text-teal-500" />
              <Layers v-else class="w-3.5 h-3.5 text-indigo-400" />

              <span class="max-w-[160px] truncate">{{ tab.title }}</span>
              <span v-if="tab.dirty" class="w-1.5 h-1.5 rounded-full bg-amber-400" title="Unsaved SQL" />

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
                title="Close Tab"
                class="opacity-60 hover:opacity-100 p-0.5 rounded hover:bg-rose-500/20 hover:text-rose-500"
                @click.stop="workspaceStore.closeTab(tab.id)"
              >
                <X class="w-3 h-3" />
              </button>
            </div>

            <button
              type="button"
              title="New SQL Editor Tab (Ctrl+N)"
              class="p-1 rounded hover:bg-slate-200 dark:hover:bg-slate-800 text-slate-500"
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

          <button
            v-if="workspaceStore.closedTabsStack.length > 0"
            type="button"
            title="Reopen Closed Tab (Ctrl+Shift+T)"
            class="px-2 py-0.5 rounded text-[11px] text-slate-500 hover:bg-slate-200 dark:hover:bg-slate-800 inline-flex items-center gap-1 shrink-0"
            @click="workspaceStore.restoreLastClosedTab"
          >
            <RotateCcw class="w-3 h-3" />
            Restore Tab
          </button>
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
