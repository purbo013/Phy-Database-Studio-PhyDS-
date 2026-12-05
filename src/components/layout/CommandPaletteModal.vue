<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue';
import {
  Activity,
  Archive,
  ArrowLeftRight,
  Code2,
  Database,
  Download,
  FolderOpen,
  GitCompare,
  Moon,
  Network,
  Plug,
  Plus,
  Search,
  Settings,
  Shield,
  Sun,
  Table2,
  Terminal,
  Upload,
  Wrench,
} from 'lucide-vue-next';
import { useConnectionStore } from '@/stores/connectionStore';
import { useSettingsStore } from '@/stores/settingsStore';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';

const props = defineProps<{
  open: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'open-connection-modal'): void;
  (e: 'open-settings'): void;
  (e: 'open-workspaces'): void;
}>();

const connStore = useConnectionStore();
const workspaceStore = useWorkspaceStore();
const settingsStore = useSettingsStore();
const toasts = useToastStore();

const query = ref('');
const selectedIndex = ref(0);
const inputRef = ref<HTMLInputElement | null>(null);

interface PaletteItem {
  id: string;
  category: 'Action' | 'Connection' | 'Database' | 'Table';
  label: string;
  sublabel?: string;
  icon: unknown;
  iconClass?: string;
  run: () => unknown;
}

const allItems = computed<PaletteItem[]>(() => {
  const items: PaletteItem[] = [];
  const sess = connStore.activeSession;

  // 1. Actions
  items.push(
    {
      id: 'act:new-sql',
      category: 'Action',
      label: 'New SQL Query Tab',
      sublabel: 'Ctrl+N',
      icon: Code2,
      iconClass: 'text-blue-500',
      run: () =>
        workspaceStore.newSqlTab({
          sessionId: connStore.activeSessionId,
          database: connStore.activeDatabase,
          schema: connStore.activeSchema,
        }),
    },
    {
      id: 'act:new-conn',
      category: 'Action',
      label: 'New Database Connection',
      icon: Plus,
      iconClass: 'text-emerald-500',
      run: () => emit('open-connection-modal'),
    },
    {
      id: 'act:compare',
      category: 'Action',
      label: 'Schema & Data Compare',
      icon: GitCompare,
      iconClass: 'text-indigo-500',
      run: () =>
        workspaceStore.openCompareTab(connStore.activeSessionId, connStore.activeDatabase),
    },
    {
      id: 'act:transfer',
      category: 'Action',
      label: 'Cross-Engine Data Transfer',
      icon: ArrowLeftRight,
      iconClass: 'text-teal-500',
      run: () =>
        workspaceStore.openTransferTab(connStore.activeSessionId, connStore.activeDatabase),
    },
    {
      id: 'act:workspaces',
      category: 'Action',
      label: 'Save / Restore Workspaces',
      icon: FolderOpen,
      iconClass: 'text-amber-500',
      run: () => emit('open-workspaces'),
    },
    {
      id: 'act:logs',
      category: 'Action',
      label: 'Open Application Logs',
      sublabel: 'Sanitized diagnostics & export',
      icon: Terminal,
      iconClass: 'text-sky-500',
      run: () => {
        const sqlTab = workspaceStore.tabs.find((t) => t.kind === 'sql');
        if (sqlTab) {
          workspaceStore.activeTabId = sqlTab.id;
        } else {
          workspaceStore.newSqlTab({
            sessionId: connStore.activeSessionId,
            database: connStore.activeDatabase,
          });
        }
        workspaceStore.bottomDrawerTab = 'logs';
      },
    },
    {
      id: 'act:theme',
      category: 'Action',
      label: settingsStore.isDark ? 'Switch to Light Mode' : 'Switch to Dark Mode',
      icon: settingsStore.isDark ? Sun : Moon,
      iconClass: 'text-amber-400',
      run: () => settingsStore.toggleDarkLight(),
    },
    {
      id: 'act:settings',
      category: 'Action',
      label: 'Application Settings',
      icon: Settings,
      iconClass: 'text-slate-400',
      run: () => emit('open-settings'),
    },
  );

  if (sess) {
    items.push(
      {
        id: 'act:new-table',
        category: 'Action',
        label: 'Create New Table (Visual Designer)',
        sublabel: connStore.activeDatabase ?? sess.profileName,
        icon: Wrench,
        iconClass: 'text-amber-500',
        run: () =>
          workspaceStore.openTableDesignerTab(sess.sessionId, {
            database: connStore.activeDatabase,
            schema: connStore.activeSchema,
          }),
      },
      {
        id: 'act:erd',
        category: 'Action',
        label: 'Open ERD Diagram',
        sublabel: connStore.activeDatabase ?? sess.profileName,
        icon: Network,
        iconClass: 'text-cyan-500',
        run: () =>
          workspaceStore.openErdTab(
            sess.sessionId,
            connStore.activeDatabase,
            connStore.activeSchema,
          ),
      },
      {
        id: 'act:monitor',
        category: 'Action',
        label: 'Server Process Monitor & Metrics',
        sublabel: sess.profileName,
        icon: Activity,
        iconClass: 'text-purple-400',
        run: () =>
          workspaceStore.openMonitoringTab(
            sess.sessionId,
            sess.profileName,
            connStore.activeDatabase,
          ),
      },
      {
        id: 'act:import',
        category: 'Action',
        label: 'Import Data Wizard',
        icon: Upload,
        iconClass: 'text-emerald-500',
        run: () =>
          workspaceStore.openImportTab(sess.sessionId, {
            database: connStore.activeDatabase,
            schema: connStore.activeSchema,
          }),
      },
      {
        id: 'act:export',
        category: 'Action',
        label: 'Export Data & Schema Wizard',
        icon: Download,
        iconClass: 'text-sky-500',
        run: () =>
          workspaceStore.openExportTab(sess.sessionId, {
            database: connStore.activeDatabase,
            schema: connStore.activeSchema,
          }),
      },
      {
        id: 'act:backup',
        category: 'Action',
        label: 'Backup & Restore',
        icon: Archive,
        iconClass: 'text-amber-500',
        run: () =>
          workspaceStore.openBackupTab(
            sess.sessionId,
            sess.profileName,
            connStore.activeDatabase,
          ),
      },
    );
    if (sess.capabilities.supportsUsersRoles) {
      items.push({
        id: 'act:users',
        category: 'Action',
        label: 'Database Users & Roles',
        sublabel: sess.profileName,
        icon: Shield,
        iconClass: 'text-rose-400',
        run: () =>
          workspaceStore.openUsersTab(
            sess.sessionId,
            sess.profileName,
            connStore.activeDatabase,
          ),
      });
    }
  }

  // 2. Saved Connections
  for (const prof of connStore.profiles) {
    const active = connStore.sessions.find((s) => s.profileId === prof.id);
    items.push({
      id: `conn:${prof.id}`,
      category: 'Connection',
      label: prof.name,
      sublabel: `${prof.engine.toUpperCase()} · ${prof.engine === 'sqlite' ? prof.filePath : `${prof.host}:${prof.port}`}${active ? ' · Connected' : ''}`,
      icon: Plug,
      iconClass: active ? 'text-emerald-500' : 'text-slate-400',
      run: async () => {
        if (active) {
          connStore.selectSession(active.sessionId);
        } else {
          try {
            const s = await connStore.connect(prof.id);
            if (s) {
              await connStore.loadDatabases(s.sessionId, false);
              toasts.push({ kind: 'success', title: `Connected to ${prof.name}` });
            }
          } catch (e) {
            toasts.push({ kind: 'error', title: `Failed to connect to ${prof.name}`, detail: String(e) });
          }
        }
      },
    });
  }

  // 3. Loaded Databases & Tables across active sessions
  for (const s of connStore.sessions) {
    const cache = connStore.explorerCache[s.sessionId];
    if (!cache) continue;
    for (const db of cache.databases) {
      items.push({
        id: `db:${s.sessionId}:${db.name}`,
        category: 'Database',
        label: db.name,
        sublabel: s.profileName,
        icon: Database,
        iconClass: 'text-sky-500',
        run: () => {
          connStore.selectSession(s.sessionId);
          connStore.activeDatabase = db.name;
          connStore.selectedObject = { kind: 'database', database: db.name };
        },
      });
    }
    for (const objs of Object.values(cache.objectsByKey)) {
      for (const tbl of objs.tables) {
        items.push({
          id: `tbl:${s.sessionId}:${tbl.database ?? ''}:${tbl.schema ?? ''}:${tbl.name}`,
          category: 'Table',
          label: tbl.name,
          sublabel: `${s.profileName} · ${tbl.database ?? tbl.schema ?? ''}`,
          icon: Table2,
          iconClass: 'text-emerald-500',
          run: () => {
            connStore.selectSession(s.sessionId);
            if (tbl.database) connStore.activeDatabase = tbl.database;
            connStore.selectedObject = {
              kind: 'table',
              database: tbl.database ?? connStore.activeDatabase ?? '',
              schema: tbl.schema ?? null,
              table: tbl.name,
            };
            workspaceStore.openTableDataTab(s.sessionId, {
              database: tbl.database ?? connStore.activeDatabase,
              schema: tbl.schema ?? null,
              table: tbl.name,
            });
          },
        });
      }
    }
  }

  return items;
});

const filteredItems = computed(() => {
  const q = query.value.trim().toLowerCase();
  if (!q) return allItems.value.slice(0, 30);
  const terms = q.split(/\s+/).filter(Boolean);
  return allItems.value
    .filter((item) => {
      const hay = `${item.category} ${item.label} ${item.sublabel ?? ''}`.toLowerCase();
      return terms.every((t) => hay.includes(t));
    })
    .slice(0, 40);
});

watch(
  () => props.open,
  async (val) => {
    if (val) {
      query.value = '';
      selectedIndex.value = 0;
      await nextTick();
      inputRef.value?.focus();
    }
  },
);

watch(filteredItems, () => {
  selectedIndex.value = 0;
});

async function executeItem(item: PaletteItem) {
  emit('close');
  await item.run();
}

function handleKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape') {
    e.preventDefault();
    emit('close');
  } else if (e.key === 'ArrowDown') {
    e.preventDefault();
    if (filteredItems.value.length > 0) {
      selectedIndex.value = (selectedIndex.value + 1) % filteredItems.value.length;
    }
  } else if (e.key === 'ArrowUp') {
    e.preventDefault();
    if (filteredItems.value.length > 0) {
      selectedIndex.value =
        (selectedIndex.value - 1 + filteredItems.value.length) % filteredItems.value.length;
    }
  } else if (e.key === 'Enter') {
    e.preventDefault();
    const item = filteredItems.value[selectedIndex.value];
    if (item) executeItem(item);
  }
}

onMounted(() => {
  if (props.open) inputRef.value?.focus();
});
</script>

<template>
  <div
    v-if="open"
    class="fixed inset-0 z-50 flex items-start justify-center pt-[12vh] bg-slate-950/70 backdrop-blur-xs p-4"
    @click="emit('close')"
  >
    <div
      class="w-full max-w-xl rounded-2xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl overflow-hidden text-xs"
      @click.stop
      @keydown="handleKeydown"
    >
      <div class="flex items-center gap-2.5 px-4 py-3 border-b border-slate-200 dark:border-slate-800">
        <Search class="w-4 h-4 text-slate-400 shrink-0" />
        <input
          ref="inputRef"
          v-model="query"
          type="text"
          placeholder="Jump to connection, database, table, or command…"
          class="flex-1 bg-transparent text-sm focus:outline-none placeholder:text-slate-400"
        />
        <kbd class="px-1.5 py-0.5 rounded border border-slate-300 dark:border-slate-700 text-[10px] text-slate-400 font-mono">
          ESC
        </kbd>
      </div>

      <div class="max-h-80 overflow-y-auto py-1.5">
        <div
          v-if="filteredItems.length === 0"
          class="px-4 py-8 text-center text-slate-400"
        >
          No matching commands, connections, databases, or tables.
        </div>
        <button
          v-for="(item, idx) in filteredItems"
          :key="item.id"
          type="button"
          class="w-full px-4 py-2 text-left flex items-center justify-between gap-3 transition"
          :class="
            idx === selectedIndex
              ? 'bg-blue-500/15 text-blue-600 dark:text-blue-300'
              : 'hover:bg-slate-100 dark:hover:bg-slate-800/70'
          "
          @mouseenter="selectedIndex = idx"
          @click="executeItem(item)"
        >
          <div class="flex items-center gap-2.5 min-w-0">
            <component :is="item.icon" class="w-4 h-4 shrink-0" :class="item.iconClass" />
            <div class="min-w-0">
              <div class="font-medium truncate">{{ item.label }}</div>
              <div v-if="item.sublabel" class="text-[10px] text-slate-400 truncate">
                {{ item.sublabel }}
              </div>
            </div>
          </div>
          <span class="px-1.5 py-0.5 rounded bg-slate-200/70 dark:bg-slate-800 text-[10px] text-slate-500 dark:text-slate-400 shrink-0">
            {{ item.category }}
          </span>
        </button>
      </div>

      <div class="px-4 py-2 border-t border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-950/60 flex items-center justify-between text-[10px] text-slate-400">
        <span>↑↓ Navigate · Enter Execute · Esc Close</span>
        <span>Ctrl+K</span>
      </div>
    </div>
  </div>
</template>
