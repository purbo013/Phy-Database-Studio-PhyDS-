<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue';
import {
  AlertTriangle,
  ArrowLeftRight,
  ChevronDown,
  ChevronRight,
  Code2,
  Copy,
  Database,
  Edit3,
  Eraser,
  Eye,
  FileCode2,
  Folder,
  Layers,
  Loader2,
  Lock,
  Network,
  Play,
  Plug,
  PlugZap,
  Plus,
  RefreshCw,
  Search,
  Star,
  Table2,
  Trash2,
  Unplug,
  Wrench,
  X,
  Zap,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import CopyTableModal, { type CopyTableLaunchContext } from '@/components/transfer/CopyTableModal.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { formatBytes } from '@/services/sqlTools';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type {
  ActiveSessionInfo,
  ConnectionProfile,
  ObjectItem,
  SchemaObjects,
  TableRef,
} from '@/types/database';

const emit = defineEmits<{
  (e: 'new-connection'): void;
  (e: 'edit-connection', profile: ConnectionProfile): void;
}>();

const connStore = useConnectionStore();
const workspaceStore = useWorkspaceStore();
const toasts = useToastStore();

const filterQuery = ref('');
const connectionTab = ref<'all' | 'active' | 'failed' | 'ssh' | 'vpn'>('all');
const collapsedGroups = reactive<Record<string, boolean>>({});
const expandedSessions = reactive<Record<string, boolean>>({});
const expandedDbs = reactive<Record<string, boolean>>({});
const expandedSchemas = reactive<Record<string, boolean>>({});
const expandedCategories = reactive<Record<string, boolean>>({});
const loadingNode = reactive<Record<string, boolean>>({});
const generatingDdlKey = ref<string | null>(null);
const disconnectingSessionId = ref<string | null>(null);
const anyExplorerBusy = computed(
  () =>
    connStore.initializing ||
    Boolean(connStore.connectingProfileId) ||
    Boolean(generatingDdlKey.value) ||
    Object.values(loadingNode).some(Boolean),
);
const confirmDeleteProfile = ref<ConnectionProfile | null>(null);
const deleteVaultSecrets = ref(true);
const copyTableCtx = ref<CopyTableLaunchContext | null>(null);

const createDbModal = ref<{ session: ActiveSessionInfo; name: string; charset: string } | null>(null);
const creatingDb = ref(false);
const confirmDropObject = ref<{
  session: ActiveSessionInfo;
  kind: string;
  name: string;
  database?: string | null;
  schema?: string | null;
} | null>(null);
const droppingObject = ref(false);

type ExplorerContextTarget =
  | { kind: 'connection'; profile: ConnectionProfile }
  | { kind: 'database'; session: ActiveSessionInfo; dbName: string }
  | { kind: 'object'; session: ActiveSessionInfo; obj: ObjectItem }
  | { kind: 'multi-tables'; session: ActiveSessionInfo; tables: ObjectItem[] };

// Multi-table selection state
const selectedTablesMap = reactive<Record<string, ObjectItem>>({});
const selectedTableScope = ref<string | null>(null);
const lastSelectedTableKey = ref<string | null>(null);
const confirmBulkTableAction = ref<{
  session: ActiveSessionInfo;
  action: 'truncate' | 'drop';
  tables: ObjectItem[];
} | null>(null);
const runningBulkTableAction = ref(false);

function tableScopeKey(sessionId: string, obj: ObjectItem): string {
  return `${sessionId}::${obj.database ?? ''}::${obj.schema ?? ''}`;
}

function tableSelectionKey(sessionId: string, obj: ObjectItem): string {
  return `${tableScopeKey(sessionId, obj)}::${obj.name}`;
}

const selectedTableItems = computed<ObjectItem[]>(() => Object.values(selectedTablesMap));

function isTableSelected(sessionId: string, obj: ObjectItem): boolean {
  return Boolean(selectedTablesMap[tableSelectionKey(sessionId, obj)]);
}

function clearTableSelection() {
  Object.keys(selectedTablesMap).forEach((k) => delete selectedTablesMap[k]);
  selectedTableScope.value = null;
  lastSelectedTableKey.value = null;
}

function toggleTableSelect(
  session: ActiveSessionInfo,
  obj: ObjectItem,
  allTables: ObjectItem[],
  e: MouseEvent,
) {
  const scope = tableScopeKey(session.sessionId, obj);
  if (selectedTableScope.value && selectedTableScope.value !== scope) {
    clearTableSelection();
  }
  selectedTableScope.value = scope;

  const key = tableSelectionKey(session.sessionId, obj);
  if (e.shiftKey && lastSelectedTableKey.value) {
    const idxA = allTables.findIndex((t) => tableSelectionKey(session.sessionId, t) === lastSelectedTableKey.value);
    const idxB = allTables.findIndex((t) => tableSelectionKey(session.sessionId, t) === key);
    if (idxA !== -1 && idxB !== -1) {
      const start = Math.min(idxA, idxB);
      const end = Math.max(idxA, idxB);
      for (let i = start; i <= end; i++) {
        const item = allTables[i];
        selectedTablesMap[tableSelectionKey(session.sessionId, item)] = item;
      }
      lastSelectedTableKey.value = key;
      return;
    }
  }

  if (selectedTablesMap[key]) {
    delete selectedTablesMap[key];
    if (Object.keys(selectedTablesMap).length === 0) {
      selectedTableScope.value = null;
    }
  } else {
    selectedTablesMap[key] = obj;
  }
  lastSelectedTableKey.value = key;
}

function onTableRowClick(
  session: ActiveSessionInfo,
  obj: ObjectItem,
  allTables: ObjectItem[],
  e: MouseEvent,
) {
  if (e.ctrlKey || e.metaKey || e.shiftKey) {
    toggleTableSelect(session, obj, allTables, e);
    return;
  }
  openTableData(session, obj);
}

function onObjectContextMenu(e: MouseEvent, session: ActiveSessionInfo, obj: ObjectItem) {
  if (obj.kind === 'table') {
    const scope = tableScopeKey(session.sessionId, obj);
    if (
      selectedTableScope.value === scope &&
      selectedTableItems.value.length > 1 &&
      isTableSelected(session.sessionId, obj)
    ) {
      openContextMenu(e, {
        kind: 'multi-tables',
        session,
        tables: [...selectedTableItems.value],
      });
      return;
    }
  }
  openContextMenu(e, { kind: 'object', session, obj });
}

type ExplorerContextMenu = ExplorerContextTarget & { x: number; y: number };

const ctxMenu = ref<ExplorerContextMenu | null>(null);

function openContextMenu(e: MouseEvent, menu: ExplorerContextTarget) {
  const x = Math.min(e.clientX, window.innerWidth - 220);
  const y = Math.min(e.clientY, window.innerHeight - 300);
  ctxMenu.value = { ...menu, x: Math.max(8, x), y: Math.max(8, y) };
}

function closeContextMenu() {
  ctxMenu.value = null;
}

function handleCtxKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape') ctxMenu.value = null;
}

onMounted(() => {
  document.addEventListener('click', closeContextMenu);
  document.addEventListener('keydown', handleCtxKeydown);
});

onBeforeUnmount(() => {
  document.removeEventListener('click', closeContextMenu);
  document.removeEventListener('keydown', handleCtxKeydown);
});

function copyText(text: string, label: string) {
  navigator.clipboard.writeText(text);
  toasts.push({ kind: 'info', title: `Copied ${label}` });
}

const searchTerm = computed(() => filterQuery.value.trim().toLowerCase());

const ENGINE_LABELS: Record<string, string> = {
  mysql: 'MySQL',
  mariadb: 'MariaDB',
  postgres: 'PostgreSQL',
  sqlite: 'SQLite',
  mssql: 'SQL Server',
  cockroachdb: 'CockroachDB',
};

function engineLabel(engine: string): string {
  return ENGINE_LABELS[engine] ?? engine;
}

function has(text: string | null | undefined): boolean {
  return (text ?? '').toLowerCase().includes(searchTerm.value);
}

function objectLists(o: SchemaObjects): [string, ObjectItem[]][] {
  return [
    ['tables', o.tables],
    ['views', o.views],
    ['functions', o.functions],
    ['procedures', o.procedures],
    ['triggers', o.triggers],
    ['sequences', o.sequences],
  ];
}

function objectsMatch(o: SchemaObjects): boolean {
  return objectLists(o).some(([, list]) => list.some((i) => has(i.name)));
}

/** True when the connection itself (name, host, engine, file, default DB) matches. */
function profileMatchesSelf(p: ConnectionProfile): boolean {
  return (
    has(p.name) ||
    has(p.host) ||
    has(p.engine) ||
    has(p.filePath) ||
    has(p.defaultDatabase) ||
    has(p.username) ||
    has(p.notes) ||
    (p.requiresVpn && has('vpn')) ||
    (p.ssh?.enabled && (has('ssh') || has(p.ssh.host)))
  );
}

function dbHasObjectMatch(sessionId: string, dbName: string): boolean {
  const cache = connStore.explorerCache[sessionId];
  if (!cache) return false;
  return Object.entries(cache.objectsByKey).some(
    ([key, o]) => key.startsWith(`${dbName}::`) && objectsMatch(o),
  );
}

/** Connection is shown if it matches itself, or any loaded database/table under it matches. */
function profileHasDescendantMatch(p: ConnectionProfile): boolean {
  const s = connStore.sessions.find((x) => x.profileId === p.id);
  const cache = s ? connStore.explorerCache[s.sessionId] : undefined;
  if (!s || !cache) return false;
  return cache.databases.some((d) => has(d.name) || dbHasObjectMatch(s.sessionId, d.name));
}

const activeCount = computed(() =>
  connStore.profiles.filter((p) => connStore.sessions.some((s) => s.profileId === p.id)).length,
);

const failedCount = computed(() =>
  connStore.profiles.filter((p) => Boolean(connStore.failedConnections[p.id])).length,
);

const sshCount = computed(() =>
  connStore.profiles.filter((p) => Boolean(p.ssh?.enabled)).length,
);

const vpnCount = computed(() =>
  connStore.profiles.filter((p) => Boolean(p.requiresVpn)).length,
);

const filteredProfiles = computed(() => {
  let list = connStore.profiles;
  if (connectionTab.value === 'active') {
    list = list.filter((p) => connStore.sessions.some((s) => s.profileId === p.id));
  } else if (connectionTab.value === 'failed') {
    list = list.filter((p) => Boolean(connStore.failedConnections[p.id]));
  } else if (connectionTab.value === 'ssh') {
    list = list.filter((p) => Boolean(p.ssh?.enabled));
  } else if (connectionTab.value === 'vpn') {
    list = list.filter((p) => Boolean(p.requiresVpn));
  }
  if (!searchTerm.value) return list;
  return list.filter(
    (p) => profileMatchesSelf(p) || profileHasDescendantMatch(p),
  );
});

const groupedProfiles = computed(() => {
  const list = filteredProfiles.value;
  const knownGroupIds = new Set(connStore.groups.map((g) => g.id));
  const sections: {
    id: string;
    name: string;
    color: string;
    profiles: ConnectionProfile[];
  }[] = [];

  for (const g of connStore.groups) {
    const items = list.filter((p) => p.groupId === g.id);
    if (items.length > 0) {
      sections.push({
        id: g.id,
        name: g.name,
        color: g.color ?? '#64748b',
        profiles: items,
      });
    }
  }

  const ungrouped = list.filter((p) => !p.groupId || !knownGroupIds.has(p.groupId));
  if (ungrouped.length > 0) {
    sections.push({
      id: '__ungrouped__',
      name: 'Ungrouped',
      color: '#64748b',
      profiles: ungrouped,
    });
  }

  return sections;
});

function visibleDatabases(p: ConnectionProfile) {
  const s = connStore.sessions.find((x) => x.profileId === p.id);
  const dbs = s ? (connStore.explorerCache[s.sessionId]?.databases ?? []) : [];
  if (!searchTerm.value || profileMatchesSelf(p)) return dbs;
  return dbs.filter((d) => has(d.name) || dbHasObjectMatch(s!.sessionId, d.name));
}

/** When the connection or database name matched, show all of its objects instead of filtering. */
function ownerMatched(p: ConnectionProfile, dbName: string): boolean {
  return profileMatchesSelf(p) || has(dbName);
}

// Auto-expand the tree down to every loaded match while the user types.
watch(filterQuery, () => {
  if (!searchTerm.value) return;
  for (const prof of connStore.profiles) {
    const s = connStore.sessions.find((x) => x.profileId === prof.id);
    const cache = s ? connStore.explorerCache[s.sessionId] : undefined;
    if (!s || !cache) continue;

    let any = profileMatchesSelf(prof);
    for (const db of cache.databases) {
      let dbAny = false;
      for (const [key, o] of Object.entries(cache.objectsByKey)) {
        if (!key.startsWith(`${db.name}::`) || !objectsMatch(o)) continue;
        dbAny = true;
        const base = `${s.sessionId}::${db.name}`;
        let prefix = base;
        if (s.capabilities.supportsSchemas) {
          prefix = `${base}::${key.slice(db.name.length + 2)}`;
          expandedSchemas[prefix] = true;
        }
        for (const [cat, list] of objectLists(o)) {
          if (list.some((i) => has(i.name))) expandedCategories[`${prefix}::${cat}`] = true;
        }
      }
      if (dbAny) expandedDbs[`${s.sessionId}::${db.name}`] = true;
      if (dbAny || has(db.name)) any = true;
    }
    if (any) expandedSessions[s.sessionId] = true;
  }
});

function sessionForProfile(profileId: string): ActiveSessionInfo | undefined {
  if (connStore.activeSession?.profileId === profileId) {
    return connStore.activeSession;
  }
  return connStore.sessions.find((s) => s.profileId === profileId);
}

async function toggleProfileConnection(profile: ConnectionProfile) {
  const active = sessionForProfile(profile.id);
  if (active) {
    connStore.selectSession(active.sessionId);
    const next = !expandedSessions[active.sessionId];
    expandedSessions[active.sessionId] = next;
    if (next) {
      await ensureSessionExpanded(active);
    }
    return;
  }

  const session = await connStore.connect(profile.id);
  if (session) {
    expandedSessions[session.sessionId] = true;
    await ensureSessionExpanded(session);
  }
}

async function ensureSessionExpanded(session: ActiveSessionInfo) {
  loadingNode[session.sessionId] = true;
  try {
    const dbs = await connStore.loadDatabases(session.sessionId);
    if (dbs.length === 1) {
      const dbKey = `${session.sessionId}::${dbs[0].name}`;
      expandedDbs[dbKey] = true;
      await toggleDatabase(session, dbs[0].name, true);
    }
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loadingNode[session.sessionId] = false;
  }
}

async function toggleDatabase(session: ActiveSessionInfo, dbName: string, forceOpen = false) {
  const key = `${session.sessionId}::${dbName}`;
  const next = forceOpen ? true : !expandedDbs[key];
  expandedDbs[key] = next;
  connStore.selectSession(session.sessionId);
  connStore.activeDatabase = dbName;

  if (!next) return;
  loadingNode[key] = true;
  try {
    if (session.capabilities.supportsSchemas) {
      const schemas = await connStore.loadSchemas(session.sessionId, dbName);
      if (schemas.length > 0) {
        const defaultSchema = schemas.find((s) => s.name === 'public')?.name ?? schemas[0].name;
        const sKey = `${session.sessionId}::${dbName}::${defaultSchema}`;
        expandedSchemas[sKey] = true;
        connStore.activeSchema = defaultSchema;
        await connStore.loadObjects(session.sessionId, dbName, defaultSchema);
        expandedCategories[`${sKey}::tables`] = true;
      }
    } else {
      await connStore.loadObjects(session.sessionId, dbName, dbName);
      expandedCategories[`${key}::tables`] = true;
    }
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loadingNode[key] = false;
  }
}

async function refreshDatabase(session: ActiveSessionInfo, dbName: string) {
  const key = `${session.sessionId}::${dbName}`;
  expandedDbs[key] = true;
  loadingNode[key] = true;
  try {
    if (session.capabilities.supportsSchemas) {
      const schemas = await connStore.loadSchemas(session.sessionId, dbName, true);
      const expandedList = schemas.filter(
        (s) => expandedSchemas[`${session.sessionId}::${dbName}::${s.name}`],
      );
      const targets =
        expandedList.length > 0
          ? expandedList.map((s) => s.name)
          : schemas.length > 0
            ? [schemas.find((s) => s.name === 'public')?.name ?? schemas[0].name]
            : [];
      for (const schName of targets) {
        expandedSchemas[`${session.sessionId}::${dbName}::${schName}`] = true;
        await connStore.loadObjects(session.sessionId, dbName, schName, true);
      }
    } else {
      await connStore.loadObjects(session.sessionId, dbName, dbName, true);
      expandedCategories[`${key}::tables`] = true;
    }
    toasts.push({ kind: 'info', title: `Refreshed '${dbName}'` });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loadingNode[key] = false;
  }
}

async function toggleSchema(session: ActiveSessionInfo, dbName: string, schemaName: string) {
  const sKey = `${session.sessionId}::${dbName}::${schemaName}`;
  const next = !expandedSchemas[sKey];
  expandedSchemas[sKey] = next;
  connStore.selectSession(session.sessionId);
  connStore.activeDatabase = dbName;
  connStore.activeSchema = schemaName;

  if (!next) return;
  loadingNode[sKey] = true;
  try {
    await connStore.loadObjects(session.sessionId, dbName, schemaName);
    expandedCategories[`${sKey}::tables`] = true;
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loadingNode[sKey] = false;
  }
}

function getObjects(sessionId: string, dbName: string, schemaName?: string): SchemaObjects | null {
  const cache = connStore.explorerCache[sessionId];
  if (!cache) return null;
  const key = `${dbName}::${schemaName ?? dbName}`;
  return cache.objectsByKey[key] ?? null;
}

function filterItems(items: ObjectItem[], showAll = false): ObjectItem[] {
  const q = filterQuery.value.trim().toLowerCase();
  if (!q || showAll) return items;
  return items.filter((i) => i.name.toLowerCase().includes(q));
}

async function refreshSessionExplorer(session: ActiveSessionInfo) {
  connStore.clearMetadataCache(session.sessionId);
  await ensureSessionExpanded(session);
  toasts.push({ kind: 'info', title: `Refreshed metadata for ${session.profileName}` });
}

function openTableData(session: ActiveSessionInfo, item: ObjectItem) {
  connStore.selectSession(session.sessionId);
  const tref: TableRef = {
    database: item.database ?? connStore.activeDatabase,
    schema: item.schema ?? connStore.activeSchema,
    table: item.name,
  };
  workspaceStore.openTableDataTab(session.sessionId, tref);
}

function openTableStructure(session: ActiveSessionInfo, item: ObjectItem) {
  connStore.selectSession(session.sessionId);
  const tref: TableRef = {
    database: item.database ?? connStore.activeDatabase,
    schema: item.schema ?? connStore.activeSchema,
    table: item.name,
  };
  workspaceStore.openTableStructureTab(session.sessionId, tref);
}

async function generateTableDdl(session: ActiveSessionInfo, item: ObjectItem) {
  const key = `${session.sessionId}::${item.name}`;
  generatingDdlKey.value = key;
  try {
    const ddl = await backendApi.inspectObjectDdl(
      session.sessionId,
      item.kind,
      item.name,
      item.database ?? connStore.activeDatabase,
      item.schema ?? connStore.activeSchema,
    );
    workspaceStore.newSqlTab({
      title: `DDL: ${item.name}`,
      sql: ddl,
      sessionId: session.sessionId,
      database: item.database ?? connStore.activeDatabase,
      schema: item.schema ?? connStore.activeSchema,
    });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    generatingDdlKey.value = null;
  }
}

async function submitCreateDatabase() {
  if (!createDbModal.value || !createDbModal.value.name.trim()) return;
  creatingDb.value = true;
  try {
    const { session, name, charset } = createDbModal.value;
    await backendApi.createDatabase(session.sessionId, name.trim(), charset || null);
    await connStore.loadDatabases(session.sessionId, true);
    connStore.activeDatabase = name.trim();
    createDbModal.value = null;
    toasts.push({ kind: 'success', title: `Database '${name.trim()}' created` });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    creatingDb.value = false;
  }
}

async function submitDropObject() {
  if (!confirmDropObject.value) return;
  droppingObject.value = true;
  try {
    const { session, kind, name, database, schema } = confirmDropObject.value;
    await backendApi.dropDatabaseObject(session.sessionId, kind, name, database, schema);
    if (kind === 'database') {
      if (connStore.activeSessionId === session.sessionId && connStore.activeDatabase === name) {
        connStore.activeDatabase = null;
      }
      await connStore.loadDatabases(session.sessionId, true);
    } else if (kind === 'empty_database') {
      await connStore.loadDatabases(session.sessionId, true);
      await connStore.loadObjects(session.sessionId, name, schema ?? name, true);
    } else if (kind !== 'truncate_table') {
      await connStore.loadObjects(session.sessionId, database, schema ?? database, true);
    }
    confirmDropObject.value = null;
    const verb =
      kind === 'empty_database'
        ? `Emptied database '${name}'`
        : kind === 'truncate_table'
          ? `Truncated table '${name}'`
          : `Dropped ${kind} '${name}'`;
    toasts.push({ kind: 'warning', title: verb });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    droppingObject.value = false;
  }
}

async function handleDisconnect(sessionId: string) {
  disconnectingSessionId.value = sessionId;
  try {
    await connStore.disconnect(sessionId);
  } finally {
    disconnectingSessionId.value = null;
  }
}

function copyQualifiedName(session: ActiveSessionInfo, item: ObjectItem) {
  const q = session.capabilities.identifierQuote;
  const ns = session.capabilities.supportsSchemas ? item.schema : item.database;
  const text = ns ? `${q}${ns}${q}.${q}${item.name}${q}` : `${q}${item.name}${q}`;
  navigator.clipboard.writeText(text);
  toasts.push({ kind: 'info', title: `Copied ${text}` });
}

function copyMultipleTableNames(session: ActiveSessionInfo, tables: ObjectItem[], qualified: boolean) {
  const q = session.capabilities.identifierQuote;
  const text = tables
    .map((item) => {
      if (!qualified) return item.name;
      const ns = session.capabilities.supportsSchemas ? item.schema : item.database;
      return ns ? `${q}${ns}${q}.${q}${item.name}${q}` : `${q}${item.name}${q}`;
    })
    .join('\n');
  navigator.clipboard.writeText(text);
  toasts.push({
    kind: 'info',
    title: `Copied ${tables.length} table ${qualified ? 'qualified names' : 'names'}`,
  });
}

async function generateMultiTableDdl(session: ActiveSessionInfo, tables: ObjectItem[]) {
  try {
    const ddls: string[] = [];
    for (const item of tables) {
      const ddl = await backendApi.inspectObjectDdl(
        session.sessionId,
        item.kind,
        item.name,
        item.database,
        item.schema,
      );
      ddls.push(ddl);
    }
    workspaceStore.newSqlTab({
      title: `DDL: ${tables.length} tables`,
      sql: ddls.join('\n\n'),
      sessionId: session.sessionId,
      database: tables[0]?.database ?? connStore.activeDatabase,
      schema: tables[0]?.schema ?? connStore.activeSchema,
    });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  }
}

async function submitBulkTableAction() {
  if (!confirmBulkTableAction.value) return;
  runningBulkTableAction.value = true;
  const { session, action, tables } = confirmBulkTableAction.value;
  let ok = 0;
  let fail = 0;
  try {
    for (const tbl of tables) {
      try {
        await backendApi.dropDatabaseObject(
          session.sessionId,
          action === 'truncate' ? 'truncate_table' : 'table',
          tbl.name,
          tbl.database,
          tbl.schema,
        );
        ok += 1;
      } catch {
        fail += 1;
      }
    }
    if (action === 'drop' && tables[0]) {
      await connStore.loadObjects(
        session.sessionId,
        tables[0].database,
        tables[0].schema ?? tables[0].database,
        true,
      );
      clearTableSelection();
    }
    confirmBulkTableAction.value = null;
    toasts.push({
      kind: fail > 0 ? 'warning' : 'success',
      title: `${action === 'truncate' ? 'Truncate' : 'Drop'} selesai: ${ok} berhasil${fail > 0 ? `, ${fail} gagal` : ''}`,
    });
  } finally {
    runningBulkTableAction.value = false;
  }
}

async function handleDuplicate(profile: ConnectionProfile) {
  const dup = await connStore.duplicateProfile(profile.id);
  toasts.push({
    kind: 'info',
    title: `Duplicated '${dup.name}'`,
  });
}

async function confirmDeleteNow() {
  if (!confirmDeleteProfile.value) return;
  const name = confirmDeleteProfile.value.name;
  await connStore.deleteProfile(confirmDeleteProfile.value.id, deleteVaultSecrets.value);
  confirmDeleteProfile.value = null;
  toasts.push({ kind: 'info', title: `Deleted connection '${name}'` });
}
</script>

<template>
  <aside
    class="h-full flex flex-col bg-slate-100/80 dark:bg-surface-900 border-r border-slate-200 dark:border-slate-800 select-none"
  >
    <!-- Explorer Header -->
    <div class="px-3 py-2.5 border-b border-slate-200 dark:border-slate-800 flex items-center justify-between">
      <span class="text-[11px] font-bold uppercase tracking-wider text-slate-500 dark:text-slate-400">
        Object Explorer
      </span>
      <button
        type="button"
        title="New Connection"
        class="px-2 py-1 rounded-md bg-blue-600 hover:bg-blue-500 text-white text-[11px] font-semibold inline-flex items-center gap-1"
        @click="emit('new-connection')"
      >
        <Plus class="w-3.5 h-3.5" />
        New
      </button>
    </div>

    <!-- Explorer Progress Strip -->
    <IndeterminateBar :active="anyExplorerBusy" />

    <!-- Connection Filter Tabs -->
    <div class="px-2 pt-2 pb-1.5 border-b border-slate-200 dark:border-slate-800 flex items-center gap-1 text-[10px]">
      <button
        type="button"
        class="px-2 py-1 rounded-md font-semibold transition flex-1 text-center"
        :class="
          connectionTab === 'all'
            ? 'bg-blue-600 text-white'
            : 'bg-slate-200/70 dark:bg-slate-800/80 text-slate-500 hover:text-slate-700 dark:hover:text-slate-200'
        "
        @click="connectionTab = 'all'"
      >
        All ({{ connStore.profiles.length }})
      </button>
      <button
        type="button"
        class="px-2 py-1 rounded-md font-semibold transition flex-1 text-center"
        :class="
          connectionTab === 'active'
            ? 'bg-emerald-600 text-white'
            : 'bg-slate-200/70 dark:bg-slate-800/80 text-slate-500 hover:text-slate-700 dark:hover:text-slate-200'
        "
        @click="connectionTab = 'active'"
      >
        Active ({{ activeCount }})
      </button>
      <button
        type="button"
        class="px-2 py-1 rounded-md font-semibold transition flex-1 text-center"
        :class="
          connectionTab === 'failed'
            ? 'bg-rose-600 text-white'
            : failedCount > 0
              ? 'bg-rose-500/15 text-rose-500 hover:bg-rose-500/25'
              : 'bg-slate-200/70 dark:bg-slate-800/80 text-slate-500 hover:text-slate-700 dark:hover:text-slate-200'
        "
        @click="connectionTab = 'failed'"
      >
        Failed ({{ failedCount }})
      </button>
      <button
        type="button"
        class="px-1.5 py-1 rounded-md font-semibold transition flex-1 text-center"
        :class="
          connectionTab === 'ssh'
            ? 'bg-cyan-600 text-white'
            : 'bg-slate-200/70 dark:bg-slate-800/80 text-slate-500 hover:text-slate-700 dark:hover:text-slate-200'
        "
        @click="connectionTab = 'ssh'"
      >
        SSH ({{ sshCount }})
      </button>
      <button
        type="button"
        class="px-1.5 py-1 rounded-md font-semibold transition flex-1 text-center"
        :class="
          connectionTab === 'vpn'
            ? 'bg-amber-600 text-white'
            : vpnCount > 0
              ? 'bg-amber-500/15 text-amber-600 dark:text-amber-400 hover:bg-amber-500/25'
              : 'bg-slate-200/70 dark:bg-slate-800/80 text-slate-500 hover:text-slate-700 dark:hover:text-slate-200'
        "
        @click="connectionTab = 'vpn'"
      >
        VPN ({{ vpnCount }})
      </button>
    </div>

    <!-- Search Bar -->
    <div class="p-2 border-b border-slate-200 dark:border-slate-800">
      <div class="relative">
        <Search class="w-3.5 h-3.5 text-slate-400 absolute left-2.5 top-2" />
        <input
          v-model="filterQuery"
          type="text"
          placeholder="Search connections, databases, or tables..."
          class="w-full pl-8 pr-7 py-1.5 rounded-md text-xs bg-white dark:bg-surface-850 border border-slate-200 dark:border-slate-700/80 focus:outline-none focus:border-blue-500"
        />
        <button
          v-if="filterQuery"
          type="button"
          title="Clear search"
          class="absolute right-1.5 top-1.5 p-0.5 rounded text-slate-400 hover:text-slate-600 dark:hover:text-slate-200 hover:bg-slate-200/70 dark:hover:bg-slate-700/70"
          @click="filterQuery = ''"
        >
          <X class="w-3.5 h-3.5" />
        </button>
      </div>
    </div>

    <!-- Tree List -->
    <div class="flex-1 overflow-y-auto p-1.5 space-y-1 text-xs">
      <!-- Initial Startup Skeleton -->
      <div v-if="connStore.initializing" class="p-2 space-y-2.5">
        <div class="flex items-center gap-2 text-blue-500 font-medium px-1 py-1">
          <Loader2 class="w-3.5 h-3.5 animate-spin shrink-0" />
          <span>Loading saved connections…</span>
        </div>
        <div
          v-for="n in 4"
          :key="n"
          class="h-7 rounded-md bg-slate-200/80 dark:bg-slate-800/80 animate-pulse"
        />
      </div>

      <div
        v-else-if="filteredProfiles.length === 0 && searchTerm"
        class="p-6 text-center text-slate-500 space-y-2"
      >
        <Search class="w-8 h-8 mx-auto opacity-40" />
        <p class="font-medium">No results for “{{ filterQuery.trim() }}”</p>
        <p class="text-[11px]">
          Searches connections, databases, and tables of expanded databases. Expand a database to include its tables.
        </p>
      </div>

      <div
        v-else-if="filteredProfiles.length === 0 && connectionTab !== 'all'"
        class="p-6 text-center text-slate-500 space-y-2"
      >
        <Database class="w-8 h-8 mx-auto opacity-40" />
        <p class="font-medium">
          {{
            connectionTab === 'active'
              ? 'No active connections'
              : connectionTab === 'failed'
                ? 'No failed connections'
                : connectionTab === 'vpn'
                  ? 'No VPN-required connections'
                  : 'No SSH connections'
          }}
        </p>
        <button
          type="button"
          class="text-[11px] text-blue-500 hover:underline"
          @click="connectionTab = 'all'"
        >
          Show all connections
        </button>
      </div>

      <div
        v-else-if="filteredProfiles.length === 0"
        class="p-6 text-center text-slate-500 space-y-2"
      >
        <Database class="w-8 h-8 mx-auto opacity-40" />
        <p class="font-medium">No saved connections</p>
        <p class="text-[11px]">Add MySQL, MariaDB, PostgreSQL, or SQLite to begin.</p>
      </div>

      <div
        v-if="connectionTab === 'failed' && failedCount > 0"
        class="px-2 py-1 flex items-center justify-between text-[10px] text-rose-500 bg-rose-500/10 rounded-md"
      >
        <span>{{ failedCount }} connection(s) failed recently</span>
        <button
          type="button"
          class="underline hover:text-rose-400 font-semibold"
          @click="connStore.clearAllFailedConnections()"
        >
          Clear All
        </button>
      </div>

      <div v-if="selectedTableItems.length > 0" class="px-2.5 py-1.5 rounded-lg border border-blue-500/30 bg-blue-500/10 flex items-center justify-between gap-2 text-[11px]">
        <span class="text-blue-600 dark:text-blue-300 font-semibold truncate">
          {{ selectedTableItems.length }} tabel dipilih (klik kanan untuk aksi)
        </span>
        <button
          type="button"
          class="text-slate-500 hover:text-rose-500 shrink-0 font-medium"
          @click="clearTableSelection"
        >
          Clear
        </button>
      </div>

      <div v-for="grp in groupedProfiles" :key="grp.id" class="space-y-0.5 pt-2 first:pt-0">
        <button
          type="button"
          class="w-full flex items-center justify-between px-2 py-1 border-b border-slate-200/80 dark:border-slate-800/80 text-[10px] font-bold uppercase tracking-wider text-slate-500 dark:text-slate-400 hover:text-slate-700 dark:hover:text-slate-200"
          @click="collapsedGroups[grp.id] = !collapsedGroups[grp.id]"
        >
          <span class="flex items-center gap-1.5 min-w-0">
            <component
              :is="!collapsedGroups[grp.id] || searchTerm ? ChevronDown : ChevronRight"
              class="w-3 h-3 shrink-0"
            />
            <span class="truncate">{{ grp.name }}</span>
          </span>
          <span class="text-[9px] font-semibold text-slate-400">
            {{ grp.profiles.length }}
          </span>
        </button>

        <div v-if="!collapsedGroups[grp.id] || searchTerm" class="space-y-0.5">
          <div v-for="prof in grp.profiles" :key="prof.id" class="rounded-lg">
        <!-- Connection Row -->
        <div
          class="group flex items-center justify-between px-2 py-1.5 rounded-md cursor-pointer transition border"
          :class="
            connStore.connectingProfileId === prof.id
              ? 'border-blue-500/60 bg-blue-500/15 text-blue-600 dark:text-blue-300 animate-pulse'
              : sessionForProfile(prof.id)?.sessionId === connStore.activeSessionId
              ? 'border-transparent bg-blue-500/15 text-blue-700 dark:text-blue-300'
              : connStore.failedConnections[prof.id]
              ? 'border-rose-500/35 bg-rose-500/5 hover:bg-rose-500/10'
              : 'border-transparent hover:bg-slate-200/70 dark:hover:bg-slate-800/70'
          "
          @click="toggleProfileConnection(prof)"
          @contextmenu.prevent.stop="openContextMenu($event, { kind: 'connection', profile: prof })"
        >
          <div class="flex items-center gap-1.5 min-w-0">
            <Loader2
              v-if="connStore.connectingProfileId === prof.id"
              class="w-3.5 h-3.5 animate-spin text-blue-500 shrink-0"
            />
            <component
              :is="sessionForProfile(prof.id) && expandedSessions[sessionForProfile(prof.id)!.sessionId] ? ChevronDown : ChevronRight"
              v-else
              class="w-3.5 h-3.5 text-slate-400 shrink-0"
            />
            <span
              class="w-2.5 h-2.5 rounded-full shrink-0"
              :style="{ backgroundColor: prof.color }"
            />
            <PlugZap
              v-if="sessionForProfile(prof.id)"
              class="w-3.5 h-3.5 text-emerald-500 shrink-0"
            />
            <AlertTriangle
              v-else-if="connStore.failedConnections[prof.id]"
              :title="`Last connection failed: ${connStore.failedConnections[prof.id].message}`"
              class="w-3.5 h-3.5 text-rose-500 shrink-0"
            />
            <Plug v-else class="w-3.5 h-3.5 text-slate-400 shrink-0" />
            <div class="min-w-0 leading-tight">
              <div class="truncate font-medium flex items-center gap-1">
                <span class="truncate">{{ prof.name }}</span>
                <span
                  v-if="prof.requiresVpn"
                  :title="prof.notes ? `VPN Required — ${prof.notes}` : 'VPN Required before connecting'"
                  class="px-1 py-0 rounded bg-amber-500/15 text-amber-600 dark:text-amber-400 border border-amber-500/30 text-[9px] font-bold uppercase shrink-0"
                >
                  VPN
                </span>
                <span
                  v-if="connStore.failedConnections[prof.id] && !sessionForProfile(prof.id)"
                  :title="connStore.failedConnections[prof.id].message"
                  class="px-1 py-0 rounded bg-rose-500/15 text-rose-500 text-[9px] font-bold uppercase shrink-0"
                >
                  Failed
                </span>
              </div>
              <div
                class="truncate text-[10px] font-normal text-slate-400 flex items-center gap-1"
                :title="
                  prof.ssh?.enabled
                    ? `SSH Tunnel via ${prof.ssh.host}:${prof.ssh.port} → ${prof.host}:${prof.port}`
                    : prof.engine === 'sqlite'
                      ? (prof.filePath ?? '')
                      : `${prof.host}:${prof.port}`
                "
              >
                <span>{{ engineLabel(prof.engine) }}</span>
                <span
                  v-if="prof.vpn?.enabled && prof.vpn.provider !== 'none'"
                  :title="`Local Isolated VPN/Proxy (${prof.vpn.provider})`"
                  class="px-1 rounded bg-emerald-500/15 text-emerald-600 dark:text-emerald-400 font-semibold text-[9px] uppercase shrink-0"
                >
                  {{ prof.vpn.provider === 'wireguard' ? 'WG' : prof.vpn.provider === 'openvpn' ? 'OVPN' : prof.vpn.provider === 'tailscale' ? 'TS' : prof.vpn.provider === 'http_proxy' ? 'PROXY' : 'SOCKS5' }}
                </span>
                <span
                  v-if="prof.httpTunnel?.enabled"
                  class="px-1 rounded bg-violet-500/15 text-violet-600 dark:text-violet-400 font-semibold text-[9px] shrink-0"
                >
                  HTTP
                </span>
                <span
                  v-else-if="prof.ssh?.enabled"
                  class="px-1 rounded bg-cyan-500/15 text-cyan-600 dark:text-cyan-400 font-semibold text-[9px] shrink-0"
                >
                  SSH
                </span>
                <span
                  v-else-if="prof.engine === 'sqlite'"
                  class="px-1 rounded bg-slate-500/15 text-slate-500 dark:text-slate-400 font-semibold text-[9px] shrink-0"
                >
                  File
                </span>
                <span
                  v-else-if="prof.sslMode !== 'disable' && prof.sslMode !== 'prefer'"
                  class="px-1 rounded bg-emerald-500/15 text-emerald-600 dark:text-emerald-400 font-semibold text-[9px] shrink-0"
                >
                  SSL
                </span>
                <span
                  v-else
                  class="px-1 rounded bg-slate-500/15 text-slate-500 dark:text-slate-400 font-semibold text-[9px] shrink-0"
                >
                  Direct
                </span>
                <span v-if="prof.engine === 'sqlite'" class="truncate">· {{ (prof.filePath ?? '').split(/[\\/]/).pop() }}</span>
                <span v-else-if="prof.ssh?.enabled" class="truncate">· {{ prof.ssh.host }}</span>
                <span v-else class="truncate">· {{ prof.host }}:{{ prof.port }}</span>
              </div>
              <div
                v-if="prof.notes"
                class="truncate text-[10px] text-slate-500 dark:text-slate-400/90 mt-0.5"
                :title="prof.notes"
              >
                {{ prof.notes }}
              </div>
              <div
                v-if="connectionTab === 'failed' && connStore.failedConnections[prof.id]"
                class="truncate text-[10px] text-rose-500/90 mt-0.5"
                :title="connStore.failedConnections[prof.id].message"
              >
                {{ connStore.failedConnections[prof.id].message }}
              </div>
            </div>
            <span
              v-if="connStore.connectingProfileId === prof.id"
              class="px-1.5 py-0.2 rounded bg-blue-500/20 text-blue-500 text-[10px] font-semibold shrink-0"
            >
              Connecting…
            </span>
            <Star v-if="prof.isFavorite" class="w-3 h-3 text-amber-400 fill-amber-400 shrink-0" />
            <Lock
              v-if="prof.readOnly"
              title="Read-Only Mode"
              class="w-3 h-3 text-amber-500 shrink-0"
            />
          </div>

          <!-- Hover Quick Actions -->
          <div
            class="hidden group-hover:flex items-center gap-0.5 shrink-0"
            @click.stop
          >
            <button
              v-if="sessionForProfile(prof.id)"
              type="button"
              title="Disconnect"
              class="p-1 rounded hover:bg-rose-500/20 text-rose-500"
              @click="handleDisconnect(sessionForProfile(prof.id)!.sessionId)"
            >
              <Loader2
                v-if="disconnectingSessionId === sessionForProfile(prof.id)!.sessionId"
                class="w-3 h-3 animate-spin"
              />
              <Unplug v-else class="w-3 h-3" />
            </button>
            <button
              type="button"
              title="Edit Connection"
              class="p-1 rounded hover:bg-slate-300/60 dark:hover:bg-slate-700"
              @click="emit('edit-connection', prof)"
            >
              <Edit3 class="w-3 h-3" />
            </button>
            <button
              type="button"
              title="Duplicate Profile"
              class="p-1 rounded hover:bg-slate-300/60 dark:hover:bg-slate-700"
              @click="handleDuplicate(prof)"
            >
              <Copy class="w-3 h-3" />
            </button>
            <button
              type="button"
              title="Delete Connection"
              class="p-1 rounded hover:bg-rose-500/20 text-rose-500"
              @click="confirmDeleteProfile = prof"
            >
              <Trash2 class="w-3 h-3" />
            </button>
          </div>
        </div>

        <!-- Expanded Connected Database Tree -->
        <div
          v-if="sessionForProfile(prof.id) && expandedSessions[sessionForProfile(prof.id)!.sessionId]"
          class="pl-4 pr-1 py-1 space-y-0.5 border-l border-slate-200 dark:border-slate-800 ml-3"
        >
          <div
            v-if="loadingNode[sessionForProfile(prof.id)!.sessionId]"
            class="px-2 py-1.5 rounded bg-blue-500/10 text-blue-600 dark:text-blue-400 flex items-center gap-2 text-[11px]"
          >
            <Loader2 class="w-3.5 h-3.5 animate-spin shrink-0" />
            <span>Loading databases…</span>
          </div>

          <div
            v-if="connStore.explorerCache[sessionForProfile(prof.id)!.sessionId]?.fromCache"
            class="px-2 py-0.5 text-[10px] text-slate-400 flex items-center justify-between"
          >
            <span>Cached metadata</span>
            <button
              type="button"
              class="text-blue-500 hover:underline"
              @click="refreshSessionExplorer(sessionForProfile(prof.id)!)"
            >
              Refresh
            </button>
          </div>

          <div
            v-if="sessionForProfile(prof.id)!.capabilities.supportsDatabases"
            class="px-2 py-0.5 flex items-center justify-between"
          >
            <button
              type="button"
              class="text-[11px] text-blue-500 hover:underline inline-flex items-center gap-1 font-medium"
              @click="
                createDbModal = {
                  session: sessionForProfile(prof.id)!,
                  name: '',
                  charset: ['postgres', 'cockroachdb'].includes(sessionForProfile(prof.id)!.server.engine) ? 'UTF8' : 'utf8mb4',
                }
              "
            >
              <Plus class="w-3 h-3" />
              Create Database
            </button>
          </div>

          <div
            v-for="db in visibleDatabases(prof)"
            :key="db.name"
          >
            <div
              class="group/db flex items-center justify-between px-2 py-1 rounded hover:bg-slate-200/70 dark:hover:bg-slate-800/70 cursor-pointer"
              :class="connStore.activeDatabase === db.name && connStore.activeSessionId === sessionForProfile(prof.id)!.sessionId ? 'font-semibold text-blue-600 dark:text-blue-400' : ''"
              @click="toggleDatabase(sessionForProfile(prof.id)!, db.name)"
              @contextmenu.prevent.stop="openContextMenu($event, { kind: 'database', session: sessionForProfile(prof.id)!, dbName: db.name })"
            >
              <div class="flex items-center gap-1.5 min-w-0">
                <Loader2
                  v-if="loadingNode[`${sessionForProfile(prof.id)!.sessionId}::${db.name}`]"
                  class="w-3 h-3 animate-spin text-blue-500 shrink-0"
                />
                <component
                  :is="expandedDbs[`${sessionForProfile(prof.id)!.sessionId}::${db.name}`] ? ChevronDown : ChevronRight"
                  v-else
                  class="w-3 h-3 text-slate-400 shrink-0"
                />
                <Database class="w-3.5 h-3.5 text-sky-500 shrink-0" />
                <span class="truncate">{{ db.name }}</span>
              </div>
              <div class="flex items-center gap-1 shrink-0" @click.stop>
                <div class="hidden group-hover/db:flex items-center gap-0.5">
                  <button
                    type="button"
                    title="Refresh Database"
                    class="p-0.5 rounded hover:bg-slate-300 dark:hover:bg-slate-700"
                    @click="refreshDatabase(sessionForProfile(prof.id)!, db.name)"
                  >
                    <RefreshCw
                      class="w-3 h-3 text-blue-500"
                      :class="loadingNode[`${sessionForProfile(prof.id)!.sessionId}::${db.name}`] ? 'animate-spin' : ''"
                    />
                  </button>
                  <button
                    type="button"
                    title="New Table in this Database"
                    class="p-0.5 rounded hover:bg-slate-300 dark:hover:bg-slate-700"
                    @click="workspaceStore.openTableDesignerTab(sessionForProfile(prof.id)!.sessionId, { database: db.name })"
                  >
                    <Plus class="w-3 h-3 text-emerald-500" />
                  </button>
                </div>
                <span v-if="db.sizeBytes" class="text-[10px] text-slate-400 ml-1">
                  {{ formatBytes(db.sizeBytes) }}
                </span>
              </div>
            </div>

            <!-- PostgreSQL Schemas Level -->
            <div
              v-if="expandedDbs[`${sessionForProfile(prof.id)!.sessionId}::${db.name}`]"
              class="pl-3.5 space-y-0.5"
            >
              <div
                v-if="loadingNode[`${sessionForProfile(prof.id)!.sessionId}::${db.name}`]"
                class="px-2 py-1 rounded bg-blue-500/10 text-blue-600 dark:text-blue-400 flex items-center gap-1.5 text-[11px]"
              >
                <Loader2 class="w-3 h-3 animate-spin shrink-0" />
                <span>Loading database objects…</span>
              </div>

              <template v-if="sessionForProfile(prof.id)!.capabilities.supportsSchemas">
                <div
                  v-for="sch in connStore.explorerCache[sessionForProfile(prof.id)!.sessionId]?.schemasByDb[db.name] ?? []"
                  :key="sch.name"
                >
                  <div
                    class="flex items-center gap-1.5 px-2 py-1 rounded hover:bg-slate-200/70 dark:hover:bg-slate-800/70 cursor-pointer"
                    @click="toggleSchema(sessionForProfile(prof.id)!, db.name, sch.name)"
                  >
                    <Loader2
                      v-if="loadingNode[`${sessionForProfile(prof.id)!.sessionId}::${db.name}::${sch.name}`]"
                      class="w-3 h-3 animate-spin text-blue-500"
                    />
                    <component
                      :is="expandedSchemas[`${sessionForProfile(prof.id)!.sessionId}::${db.name}::${sch.name}`] ? ChevronDown : ChevronRight"
                      v-else
                      class="w-3 h-3 text-slate-400"
                    />
                    <Layers class="w-3.5 h-3.5 text-indigo-400" />
                    <span class="truncate">{{ sch.name }}</span>
                  </div>

                  <div
                    v-if="loadingNode[`${sessionForProfile(prof.id)!.sessionId}::${db.name}::${sch.name}`]"
                    class="pl-5 py-1 text-[11px] text-blue-500 flex items-center gap-1.5"
                  >
                    <Loader2 class="w-3 h-3 animate-spin shrink-0" />
                    <span>Loading schema objects…</span>
                  </div>

                  <!-- Schema Object Categories -->
                  <div
                    v-if="expandedSchemas[`${sessionForProfile(prof.id)!.sessionId}::${db.name}::${sch.name}`] && getObjects(sessionForProfile(prof.id)!.sessionId, db.name, sch.name)"
                    class="pl-3.5 space-y-0.5"
                  >
                    <template
                      v-for="cat in [
                        { key: 'tables', label: 'Tables', items: filterItems(getObjects(sessionForProfile(prof.id)!.sessionId, db.name, sch.name)!.tables, ownerMatched(prof, db.name)) },
                        { key: 'views', label: 'Views', items: filterItems(getObjects(sessionForProfile(prof.id)!.sessionId, db.name, sch.name)!.views, ownerMatched(prof, db.name)) },
                        { key: 'functions', label: 'Functions', items: filterItems(getObjects(sessionForProfile(prof.id)!.sessionId, db.name, sch.name)!.functions, ownerMatched(prof, db.name)) },
                        { key: 'procedures', label: 'Procedures', items: filterItems(getObjects(sessionForProfile(prof.id)!.sessionId, db.name, sch.name)!.procedures, ownerMatched(prof, db.name)) },
                        { key: 'triggers', label: 'Triggers', items: filterItems(getObjects(sessionForProfile(prof.id)!.sessionId, db.name, sch.name)!.triggers, ownerMatched(prof, db.name)) },
                        { key: 'sequences', label: 'Sequences', items: filterItems(getObjects(sessionForProfile(prof.id)!.sessionId, db.name, sch.name)!.sequences, ownerMatched(prof, db.name)) },
                      ]"
                      :key="cat.key"
                    >
                      <div v-if="cat.items.length > 0 || cat.key === 'tables'">
                        <div
                          class="flex items-center justify-between px-2 py-0.5 rounded hover:bg-slate-200/60 dark:hover:bg-slate-800/60 cursor-pointer text-[11px] text-slate-500"
                          @click="expandedCategories[`${sessionForProfile(prof.id)!.sessionId}::${db.name}::${sch.name}::${cat.key}`] = !expandedCategories[`${sessionForProfile(prof.id)!.sessionId}::${db.name}::${sch.name}::${cat.key}`]"
                        >
                          <span class="flex items-center gap-1">
                            <Folder class="w-3 h-3" />
                            {{ cat.label }}
                          </span>
                          <span class="text-[10px]">{{ cat.items.length }}</span>
                        </div>
                        <div
                          v-if="expandedCategories[`${sessionForProfile(prof.id)!.sessionId}::${db.name}::${sch.name}::${cat.key}`]"
                          class="pl-3 space-y-0.5"
                        >
                          <div
                            v-for="obj in cat.items"
                            :key="obj.name"
                            class="group/obj flex items-center justify-between px-2 py-1 rounded cursor-pointer"
                            :class="
                              cat.key === 'tables' && isTableSelected(sessionForProfile(prof.id)!.sessionId, obj)
                                ? 'bg-blue-500/15 text-blue-600 dark:text-blue-300 font-medium'
                                : 'hover:bg-slate-200/70 dark:hover:bg-slate-800'
                            "
                            @click="cat.key === 'tables' ? onTableRowClick(sessionForProfile(prof.id)!, obj, cat.items, $event) : cat.key === 'views' ? openTableData(sessionForProfile(prof.id)!, obj) : generateTableDdl(sessionForProfile(prof.id)!, obj)"
                            @contextmenu.prevent.stop="onObjectContextMenu($event, sessionForProfile(prof.id)!, obj)"
                          >
                            <div class="flex items-center gap-1.5 min-w-0">
                              <input
                                v-if="cat.key === 'tables'"
                                type="checkbox"
                                class="rounded cursor-pointer accent-blue-500 shrink-0 transition-opacity"
                                :class="
                                  isTableSelected(sessionForProfile(prof.id)!.sessionId, obj) || selectedTableItems.length > 0
                                    ? 'opacity-100'
                                    : 'opacity-0 group-hover/obj:opacity-100'
                                "
                                title="Pilih tabel (Shift+Klik untuk rentang · Ctrl+Klik di baris)"
                                :checked="isTableSelected(sessionForProfile(prof.id)!.sessionId, obj)"
                                @click.stop="toggleTableSelect(sessionForProfile(prof.id)!, obj, cat.items, $event)"
                              />
                              <Table2 v-if="cat.key === 'tables'" class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
                              <Eye v-else-if="cat.key === 'views'" class="w-3.5 h-3.5 text-purple-400 shrink-0" />
                              <Zap v-else-if="cat.key === 'triggers'" class="w-3.5 h-3.5 text-amber-400 shrink-0" />
                              <Code2 v-else class="w-3.5 h-3.5 text-slate-400 shrink-0" />
                              <span class="truncate">{{ obj.name }}</span>
                            </div>
                            <div
                              class="hidden group-hover/obj:flex items-center gap-0.5 shrink-0"
                              @click.stop
                            >
                              <button
                                v-if="cat.key === 'tables' || cat.key === 'views'"
                                type="button"
                                title="Browse Data"
                                class="p-0.5 rounded hover:bg-slate-300 dark:hover:bg-slate-700"
                                @click="openTableData(sessionForProfile(prof.id)!, obj)"
                              >
                                <Play class="w-3 h-3" />
                              </button>
                              <button
                                v-if="cat.key === 'tables'"
                                type="button"
                                title="Alter / Design Table"
                                class="p-0.5 rounded hover:bg-slate-300 dark:hover:bg-slate-700"
                                @click="workspaceStore.openTableDesignerTab(sessionForProfile(prof.id)!.sessionId, { tableRef: { database: obj.database, schema: obj.schema, table: obj.name } })"
                              >
                                <Wrench class="w-3 h-3 text-amber-500" />
                              </button>
                              <button
                                v-if="cat.key === 'tables' || cat.key === 'views'"
                                type="button"
                                title="Inspect Structure"
                                class="p-0.5 rounded hover:bg-slate-300 dark:hover:bg-slate-700"
                                @click="openTableStructure(sessionForProfile(prof.id)!, obj)"
                              >
                                <Layers class="w-3 h-3" />
                              </button>
                              <button
                                type="button"
                                title="Inspect SQL Definition"
                                class="p-0.5 rounded hover:bg-slate-300 dark:hover:bg-slate-700"
                                @click="generateTableDdl(sessionForProfile(prof.id)!, obj)"
                              >
                                <FileCode2 class="w-3 h-3" />
                              </button>
                              <button
                                v-if="cat.key === 'tables' || cat.key === 'views'"
                                type="button"
                                title="Drop Object"
                                class="p-0.5 rounded hover:bg-rose-500/20 text-rose-500"
                                @click="confirmDropObject = { session: sessionForProfile(prof.id)!, kind: obj.kind, name: obj.name, database: obj.database, schema: obj.schema }"
                              >
                                <Trash2 class="w-3 h-3" />
                              </button>
                            </div>
                          </div>
                        </div>
                      </div>
                    </template>
                  </div>
                </div>
              </template>

              <!-- MySQL / MariaDB / SQLite Direct Categories under DB -->
              <template v-else-if="getObjects(sessionForProfile(prof.id)!.sessionId, db.name, db.name)">
                <template
                  v-for="cat in [
                    { key: 'tables', label: 'Tables', items: filterItems(getObjects(sessionForProfile(prof.id)!.sessionId, db.name, db.name)!.tables, ownerMatched(prof, db.name)) },
                    { key: 'views', label: 'Views', items: filterItems(getObjects(sessionForProfile(prof.id)!.sessionId, db.name, db.name)!.views, ownerMatched(prof, db.name)) },
                    { key: 'functions', label: 'Functions', items: filterItems(getObjects(sessionForProfile(prof.id)!.sessionId, db.name, db.name)!.functions, ownerMatched(prof, db.name)) },
                    { key: 'procedures', label: 'Procedures', items: filterItems(getObjects(sessionForProfile(prof.id)!.sessionId, db.name, db.name)!.procedures, ownerMatched(prof, db.name)) },
                    { key: 'triggers', label: 'Triggers', items: filterItems(getObjects(sessionForProfile(prof.id)!.sessionId, db.name, db.name)!.triggers, ownerMatched(prof, db.name)) },
                  ]"
                  :key="cat.key"
                >
                  <div v-if="cat.items.length > 0 || cat.key === 'tables'">
                    <div
                      class="flex items-center justify-between px-2 py-0.5 rounded hover:bg-slate-200/60 dark:hover:bg-slate-800/60 cursor-pointer text-[11px] text-slate-500"
                      @click="expandedCategories[`${sessionForProfile(prof.id)!.sessionId}::${db.name}::${cat.key}`] = !expandedCategories[`${sessionForProfile(prof.id)!.sessionId}::${db.name}::${cat.key}`]"
                    >
                      <span class="flex items-center gap-1">
                        <Folder class="w-3 h-3" />
                        {{ cat.label }}
                      </span>
                      <span class="text-[10px]">{{ cat.items.length }}</span>
                    </div>
                    <div
                      v-if="expandedCategories[`${sessionForProfile(prof.id)!.sessionId}::${db.name}::${cat.key}`]"
                      class="pl-3 space-y-0.5"
                    >
                      <div
                        v-for="obj in cat.items"
                        :key="obj.name"
                        class="group/obj flex items-center justify-between px-2 py-1 rounded cursor-pointer"
                        :class="
                          cat.key === 'tables' && isTableSelected(sessionForProfile(prof.id)!.sessionId, obj)
                            ? 'bg-blue-500/15 text-blue-600 dark:text-blue-300 font-medium'
                            : 'hover:bg-slate-200/70 dark:hover:bg-slate-800'
                        "
                        @click="cat.key === 'tables' ? onTableRowClick(sessionForProfile(prof.id)!, obj, cat.items, $event) : cat.key === 'views' ? openTableData(sessionForProfile(prof.id)!, obj) : copyQualifiedName(sessionForProfile(prof.id)!, obj)"
                        @contextmenu.prevent.stop="onObjectContextMenu($event, sessionForProfile(prof.id)!, obj)"
                      >
                        <div class="flex items-center gap-1.5 min-w-0">
                          <input
                            v-if="cat.key === 'tables'"
                            type="checkbox"
                            class="rounded cursor-pointer accent-blue-500 shrink-0 transition-opacity"
                            :class="
                              isTableSelected(sessionForProfile(prof.id)!.sessionId, obj) || selectedTableItems.length > 0
                                ? 'opacity-100'
                                : 'opacity-0 group-hover/obj:opacity-100'
                            "
                            title="Pilih tabel (Shift+Klik untuk rentang · Ctrl+Klik di baris)"
                            :checked="isTableSelected(sessionForProfile(prof.id)!.sessionId, obj)"
                            @click.stop="toggleTableSelect(sessionForProfile(prof.id)!, obj, cat.items, $event)"
                          />
                          <Table2 v-if="cat.key === 'tables'" class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
                          <Eye v-else-if="cat.key === 'views'" class="w-3.5 h-3.5 text-purple-400 shrink-0" />
                          <Zap v-else-if="cat.key === 'triggers'" class="w-3.5 h-3.5 text-amber-400 shrink-0" />
                          <Code2 v-else class="w-3.5 h-3.5 text-slate-400 shrink-0" />
                          <span class="truncate">{{ obj.name }}</span>
                        </div>
                        <div
                          v-if="cat.key === 'tables' || cat.key === 'views'"
                          class="hidden group-hover/obj:flex items-center gap-0.5 shrink-0"
                          @click.stop
                        >
                          <button
                            type="button"
                            title="Browse Data"
                            class="p-0.5 rounded hover:bg-slate-300 dark:hover:bg-slate-700"
                            @click="openTableData(sessionForProfile(prof.id)!, obj)"
                          >
                            <Play class="w-3 h-3" />
                          </button>
                          <button
                            type="button"
                            title="Inspect Structure"
                            class="p-0.5 rounded hover:bg-slate-300 dark:hover:bg-slate-700"
                            @click="openTableStructure(sessionForProfile(prof.id)!, obj)"
                          >
                            <Layers class="w-3 h-3" />
                          </button>
                          <button
                            type="button"
                            title="Generate CREATE SQL"
                            class="p-0.5 rounded hover:bg-slate-300 dark:hover:bg-slate-700"
                            @click="generateTableDdl(sessionForProfile(prof.id)!, obj)"
                          >
                            <FileCode2 class="w-3 h-3" />
                          </button>
                        </div>
                      </div>
                    </div>
                  </div>
                </template>
              </template>
            </div>
          </div>
        </div>
          </div>
        </div>
      </div>
    </div>

    <!-- Delete Profile Confirmation Modal -->
    <div
      v-if="confirmDeleteProfile"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/70 p-4"
    >
      <div class="w-full max-w-md rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 p-5 space-y-4 shadow-xl text-xs">
        <h3 class="text-sm font-semibold text-rose-500">Delete Connection Profile?</h3>
        <p class="text-slate-600 dark:text-slate-300">
          Are you sure you want to delete <strong>{{ confirmDeleteProfile.name }}</strong>?
        </p>
        <label class="flex items-center gap-2 cursor-pointer">
          <input v-model="deleteVaultSecrets" type="checkbox" class="rounded" />
          <span>Also remove saved passwords/keys from OS Credential Vault</span>
        </label>
        <div class="flex justify-end gap-2">
          <button
            type="button"
            class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700"
            @click="confirmDeleteProfile = null"
          >
            Cancel
          </button>
          <button
            type="button"
            class="px-3 py-1.5 rounded-lg bg-rose-600 hover:bg-rose-500 text-white font-semibold"
            @click="confirmDeleteNow"
          >
            Delete
          </button>
        </div>
      </div>
    </div>

    <!-- Create Database Modal -->
    <div
      v-if="createDbModal"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/70 p-4"
    >
      <div class="w-full max-w-sm rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 p-5 space-y-3 shadow-xl text-xs">
        <h3 class="text-sm font-semibold">Create New Database</h3>
        <div>
          <label class="block mb-1">Database Name</label>
          <input
            v-model="createDbModal.name"
            type="text"
            placeholder="my_app_db"
            class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
            @keyup.enter="submitCreateDatabase"
          />
        </div>
        <div>
          <label class="block mb-1">Charset / Encoding</label>
          <input
            v-model="createDbModal.charset"
            type="text"
            class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
          />
        </div>
        <div class="flex justify-end gap-2 pt-1">
          <button type="button" class="px-3 py-1.5 rounded border border-slate-300 dark:border-slate-700" @click="createDbModal = null">
            Cancel
          </button>
          <button
            type="button"
            :disabled="creatingDb"
            class="px-3.5 py-1.5 rounded bg-blue-600 hover:bg-blue-500 text-white font-semibold inline-flex items-center gap-1.5"
            @click="submitCreateDatabase"
          >
            <Loader2 v-if="creatingDb" class="w-3.5 h-3.5 animate-spin" />
            <span>Create</span>
          </button>
        </div>
      </div>
    </div>

    <!-- Drop Object Confirmation Modal -->
    <div
      v-if="confirmDropObject"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 p-4"
    >
      <div class="w-full max-w-md rounded-xl border border-rose-500/40 bg-white dark:bg-surface-900 p-5 space-y-3 shadow-xl text-xs">
        <h3 class="text-sm font-semibold text-rose-500">
          <template v-if="confirmDropObject.kind === 'empty_database'">
            Empty Database '{{ confirmDropObject.name }}'?
          </template>
          <template v-else-if="confirmDropObject.kind === 'truncate_table'">
            Truncate Table '{{ confirmDropObject.name }}'?
          </template>
          <template v-else>
            Drop {{ confirmDropObject.kind.toUpperCase() }} '{{ confirmDropObject.name }}'?
          </template>
        </h3>
        <p class="text-slate-500">
          <template v-if="confirmDropObject.kind === 'empty_database'">
            This operation permanently drops all tables and views inside database <strong>{{ confirmDropObject.name }}</strong>, leaving an empty database.
          </template>
          <template v-else-if="confirmDropObject.kind === 'truncate_table'">
            This operation permanently removes all rows from table <strong>{{ confirmDropObject.name }}</strong>.
          </template>
          <template v-else>
            This operation permanently removes <strong>{{ confirmDropObject.name }}</strong> and its data<template v-if="confirmDropObject.kind !== 'database'">
              from <code>{{ confirmDropObject.database ?? 'database' }}</code>
            </template>.
          </template>
        </p>
        <div class="flex justify-end gap-2 pt-1">
          <button type="button" class="px-3 py-1.5 rounded border border-slate-300 dark:border-slate-700" @click="confirmDropObject = null">
            Cancel
          </button>
          <button
            type="button"
            :disabled="droppingObject"
            class="px-3.5 py-1.5 rounded bg-rose-600 hover:bg-rose-500 text-white font-semibold inline-flex items-center gap-1.5"
            @click="submitDropObject"
          >
            <Loader2 v-if="droppingObject" class="w-3.5 h-3.5 animate-spin" />
            <span>Drop Permanently</span>
          </button>
        </div>
      </div>
    </div>
    <!-- Right-Click Context Menu -->
    <div
      v-if="ctxMenu"
      :style="{ left: `${ctxMenu.x}px`, top: `${ctxMenu.y}px` }"
      class="fixed z-50 w-52 rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl py-1 text-xs"
      @click.stop="closeContextMenu"
    >
      <!-- Connection Context Menu -->
      <template v-if="ctxMenu.kind === 'connection'">
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="toggleProfileConnection(ctxMenu.profile)"
        >
          <PlugZap class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
          <span>{{ sessionForProfile(ctxMenu.profile.id) ? 'Expand / Collapse' : 'Connect' }}</span>
        </button>
        <template v-if="sessionForProfile(ctxMenu.profile.id)">
          <button
            type="button"
            class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
            @click="
              workspaceStore.newSqlTab({
                sessionId: sessionForProfile(ctxMenu.profile.id)!.sessionId,
                database: connStore.activeDatabase,
                schema: connStore.activeSchema,
              })
            "
          >
            <Code2 class="w-3.5 h-3.5 text-blue-500 shrink-0" />
            <span>New SQL Query</span>
          </button>
          <button
            type="button"
            class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
            @click="refreshSessionExplorer(sessionForProfile(ctxMenu.profile.id)!)"
          >
            <RefreshCw class="w-3.5 h-3.5 text-sky-500 shrink-0" />
            <span>Refresh Metadata</span>
          </button>
          <button
            type="button"
            class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
            @click="connStore.reconnect(sessionForProfile(ctxMenu.profile.id)!.sessionId)"
          >
            <RefreshCw class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
            <span>Reconnect Session</span>
          </button>
          <button
            type="button"
            class="w-full px-3 py-1.5 text-left hover:bg-rose-500/10 text-rose-500 flex items-center gap-2"
            @click="handleDisconnect(sessionForProfile(ctxMenu.profile.id)!.sessionId)"
          >
            <Unplug class="w-3.5 h-3.5 shrink-0" />
            <span>Disconnect</span>
          </button>
        </template>
        <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="emit('edit-connection', ctxMenu.profile)"
        >
          <Edit3 class="w-3.5 h-3.5 shrink-0" />
          <span>Edit Connection</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="handleDuplicate(ctxMenu.profile)"
        >
          <Copy class="w-3.5 h-3.5 shrink-0" />
          <span>Duplicate Profile</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-rose-500/10 text-rose-500 flex items-center gap-2"
          @click="confirmDeleteProfile = ctxMenu.profile"
        >
          <Trash2 class="w-3.5 h-3.5 shrink-0" />
          <span>Delete Connection</span>
        </button>
      </template>

      <!-- Database Context Menu -->
      <template v-else-if="ctxMenu.kind === 'database'">
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="
            connStore.selectSession(ctxMenu.session.sessionId);
            connStore.activeDatabase = ctxMenu.dbName;
            workspaceStore.newSqlTab({ sessionId: ctxMenu.session.sessionId, database: ctxMenu.dbName });
          "
        >
          <Code2 class="w-3.5 h-3.5 text-blue-500 shrink-0" />
          <span>New SQL Query</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="
            copyTableCtx = {
              sourceSession: ctxMenu.session,
              sourceDatabase: ctxMenu.dbName,
              sourceSchema: null,
              initialTable: null,
            }
          "
        >
          <ArrowLeftRight class="w-3.5 h-3.5 text-teal-500 shrink-0" />
          <span>Copy Table(s) To Different Host/Database…</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="workspaceStore.openTableDesignerTab(ctxMenu.session.sessionId, { database: ctxMenu.dbName })"
        >
          <Plus class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
          <span>New Table</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="workspaceStore.openErdTab(ctxMenu.session.sessionId, ctxMenu.dbName)"
        >
          <Network class="w-3.5 h-3.5 text-cyan-500 shrink-0" />
          <span>Open ERD Diagram</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="refreshDatabase(ctxMenu.session, ctxMenu.dbName)"
        >
          <RefreshCw class="w-3.5 h-3.5 text-sky-500 shrink-0" />
          <span>Refresh Database</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="copyText(ctxMenu.dbName, 'database name')"
        >
          <Copy class="w-3.5 h-3.5 shrink-0" />
          <span>Copy Name</span>
        </button>
        <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-amber-500/10 text-amber-600 dark:text-amber-400 flex items-center gap-2"
          @click="
            confirmDropObject = {
              session: ctxMenu.session,
              kind: 'empty_database',
              name: ctxMenu.dbName,
              database: ctxMenu.dbName,
              schema: null,
            }
          "
        >
          <Eraser class="w-3.5 h-3.5 shrink-0" />
          <span>Empty Database</span>
        </button>
        <button
          v-if="ctxMenu.session.capabilities.supportsDatabases"
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-rose-500/10 text-rose-500 flex items-center gap-2"
          @click="
            confirmDropObject = {
              session: ctxMenu.session,
              kind: 'database',
              name: ctxMenu.dbName,
              database: null,
              schema: null,
            }
          "
        >
          <Trash2 class="w-3.5 h-3.5 shrink-0" />
          <span>Drop Database</span>
        </button>
      </template>

      <!-- Multi-Table Context Menu -->
      <template v-else-if="ctxMenu.kind === 'multi-tables'">
        <div class="px-3 py-1 text-[10px] font-bold uppercase tracking-wider text-blue-500">
          {{ ctxMenu.tables.length }} tables selected
        </div>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-blue-500/10 text-blue-600 dark:text-blue-400 font-medium flex items-center gap-2"
          @click="
            copyTableCtx = {
              sourceSession: ctxMenu.session,
              sourceDatabase: ctxMenu.tables[0]?.database ?? null,
              sourceSchema: ctxMenu.tables[0]?.schema ?? null,
              initialTables: ctxMenu.tables.map((t) => t.name),
            }
          "
        >
          <ArrowLeftRight class="w-3.5 h-3.5 shrink-0" />
          <span>Copy {{ ctxMenu.tables.length }} Tables To Different Host/DB…</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="generateMultiTableDdl(ctxMenu.session, ctxMenu.tables)"
        >
          <FileCode2 class="w-3.5 h-3.5 text-sky-500 shrink-0" />
          <span>Generate CREATE SQL ({{ ctxMenu.tables.length }})</span>
        </button>
        <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="copyMultipleTableNames(ctxMenu.session, ctxMenu.tables, false)"
        >
          <Copy class="w-3.5 h-3.5 shrink-0" />
          <span>Copy Table Names</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="copyMultipleTableNames(ctxMenu.session, ctxMenu.tables, true)"
        >
          <Copy class="w-3.5 h-3.5 shrink-0" />
          <span>Copy Qualified Names</span>
        </button>
        <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-amber-500/10 text-amber-600 dark:text-amber-400 flex items-center gap-2"
          @click="confirmBulkTableAction = { session: ctxMenu.session, action: 'truncate', tables: ctxMenu.tables }"
        >
          <Eraser class="w-3.5 h-3.5 shrink-0" />
          <span>Truncate {{ ctxMenu.tables.length }} Tables</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-rose-500/10 text-rose-500 flex items-center gap-2"
          @click="confirmBulkTableAction = { session: ctxMenu.session, action: 'drop', tables: ctxMenu.tables }"
        >
          <Trash2 class="w-3.5 h-3.5 shrink-0" />
          <span>Drop {{ ctxMenu.tables.length }} Tables</span>
        </button>
        <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 text-slate-400 flex items-center gap-2"
          @click="clearTableSelection"
        >
          <X class="w-3.5 h-3.5 shrink-0" />
          <span>Clear Selection</span>
        </button>
      </template>

      <!-- Table / View / Object Context Menu -->
      <template v-else>
        <button
          v-if="ctxMenu.obj.kind === 'table'"
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-blue-500/10 text-blue-600 dark:text-blue-400 font-medium flex items-center gap-2"
          @click="
            copyTableCtx = {
              sourceSession: ctxMenu.session,
              sourceDatabase: ctxMenu.obj.database ?? null,
              sourceSchema: ctxMenu.obj.schema ?? null,
              initialTable: ctxMenu.obj.name,
            }
          "
        >
          <ArrowLeftRight class="w-3.5 h-3.5 shrink-0" />
          <span>Copy Table(s) To Different Host/Database…</span>
        </button>
        <div v-if="ctxMenu.obj.kind === 'table'" class="my-1 border-t border-slate-200 dark:border-slate-800" />
        <button
          v-if="ctxMenu.obj.kind === 'table' || ctxMenu.obj.kind === 'view'"
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="openTableData(ctxMenu.session, ctxMenu.obj)"
        >
          <Play class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
          <span>Browse Data</span>
        </button>
        <button
          v-if="ctxMenu.obj.kind === 'table' || ctxMenu.obj.kind === 'view'"
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="openTableStructure(ctxMenu.session, ctxMenu.obj)"
        >
          <Layers class="w-3.5 h-3.5 text-indigo-400 shrink-0" />
          <span>Inspect Structure</span>
        </button>
        <button
          v-if="ctxMenu.obj.kind === 'table'"
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="
            workspaceStore.openTableDesignerTab(ctxMenu.session.sessionId, {
              tableRef: {
                database: ctxMenu.obj.database,
                schema: ctxMenu.obj.schema,
                table: ctxMenu.obj.name,
              },
            })
          "
        >
          <Wrench class="w-3.5 h-3.5 text-amber-500 shrink-0" />
          <span>Alter / Design Table</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="generateTableDdl(ctxMenu.session, ctxMenu.obj)"
        >
          <FileCode2 class="w-3.5 h-3.5 text-sky-500 shrink-0" />
          <span>Generate CREATE SQL</span>
        </button>
        <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="copyText(ctxMenu.obj.name, 'object name')"
        >
          <Copy class="w-3.5 h-3.5 shrink-0" />
          <span>Copy Name</span>
        </button>
        <button
          type="button"
          class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
          @click="copyQualifiedName(ctxMenu.session, ctxMenu.obj)"
        >
          <Copy class="w-3.5 h-3.5 shrink-0" />
          <span>Copy Qualified Name</span>
        </button>
        <template v-if="ctxMenu.obj.kind === 'table' || ctxMenu.obj.kind === 'view'">
          <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
          <button
            v-if="ctxMenu.obj.kind === 'table'"
            type="button"
            class="w-full px-3 py-1.5 text-left hover:bg-amber-500/10 text-amber-600 dark:text-amber-400 flex items-center gap-2"
            @click="
              confirmDropObject = {
                session: ctxMenu.session,
                kind: 'truncate_table',
                name: ctxMenu.obj.name,
                database: ctxMenu.obj.database,
                schema: ctxMenu.obj.schema,
              }
            "
          >
            <Eraser class="w-3.5 h-3.5 shrink-0" />
            <span>Truncate Table</span>
          </button>
          <button
            type="button"
            class="w-full px-3 py-1.5 text-left hover:bg-rose-500/10 text-rose-500 flex items-center gap-2"
            @click="
              confirmDropObject = {
                session: ctxMenu.session,
                kind: ctxMenu.obj.kind,
                name: ctxMenu.obj.name,
                database: ctxMenu.obj.database,
                schema: ctxMenu.obj.schema,
              }
            "
          >
            <Trash2 class="w-3.5 h-3.5 shrink-0" />
            <span>Drop {{ ctxMenu.obj.kind === 'view' ? 'View' : 'Table' }}</span>
          </button>
        </template>
      </template>
    </div>

    <!-- Copy Table(s) To Different Host/Database Modal -->
    <CopyTableModal :context="copyTableCtx" @close="copyTableCtx = null" />

    <!-- Bulk Truncate / Drop Selected Tables Confirmation Modal -->
    <div
      v-if="confirmBulkTableAction"
      class="fixed inset-0 z-50 bg-black/60 backdrop-blur-xs flex items-center justify-center p-4"
    >
      <div class="w-full max-w-md rounded-2xl border border-rose-500/40 bg-white dark:bg-surface-900 shadow-2xl p-5 space-y-4 text-xs">
        <div class="flex items-start gap-3">
          <div class="p-2 rounded-full bg-rose-500/15 text-rose-500 shrink-0">
            <AlertTriangle class="w-5 h-5" />
          </div>
          <div class="space-y-1">
            <h3 class="font-bold text-sm text-slate-900 dark:text-white">
              {{ confirmBulkTableAction.action === 'truncate' ? 'Truncate' : 'Drop' }} {{ confirmBulkTableAction.tables.length }} Tabel Terpilih?
            </h3>
            <p class="text-slate-600 dark:text-slate-300">
              {{
                confirmBulkTableAction.action === 'truncate'
                  ? 'Semua baris data di tabel-tabel berikut akan dikosongkan:'
                  : 'Tabel-tabel berikut beserta seluruh datanya akan dihapus permanen:'
              }}
            </p>
            <div class="max-h-32 overflow-y-auto p-2 rounded-lg bg-slate-100 dark:bg-surface-950 font-mono text-[11px] space-y-0.5">
              <div v-for="t in confirmBulkTableAction.tables" :key="t.name">{{ t.name }}</div>
            </div>
          </div>
        </div>
        <div class="flex items-center justify-end gap-2">
          <button
            type="button"
            :disabled="runningBulkTableAction"
            class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700"
            @click="confirmBulkTableAction = null"
          >
            Batal
          </button>
          <button
            type="button"
            :disabled="runningBulkTableAction"
            class="px-4 py-1.5 rounded-lg bg-rose-600 hover:bg-rose-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1.5"
            @click="submitBulkTableAction"
          >
            <Loader2 v-if="runningBulkTableAction" class="w-3.5 h-3.5 animate-spin" />
            <span>{{ confirmBulkTableAction.action === 'truncate' ? 'Truncate Semua' : 'Drop Semua' }}</span>
          </button>
        </div>
      </div>
    </div>
  </aside>
</template>
