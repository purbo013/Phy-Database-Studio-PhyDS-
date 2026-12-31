import { defineStore } from 'pinia';
import { computed, ref } from 'vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type {
  ActiveSessionInfo,
  ConnectionGroup,
  ConnectionInput,
  ConnectionProfile,
  DatabaseItem,
  SchemaItem,
  SchemaObjects,
} from '@/types/database';

export interface SessionExplorerCache {
  databases: DatabaseItem[];
  schemasByDb: Record<string, SchemaItem[]>;
  objectsByKey: Record<string, SchemaObjects>;
  columnsByTableKey: Record<string, string[]>;
  fromCache: boolean;
}

export const useConnectionStore = defineStore('connections', () => {
  const groups = ref<ConnectionGroup[]>([]);
  const profiles = ref<ConnectionProfile[]>([]);
  const sessions = ref<ActiveSessionInfo[]>([]);
  const activeSessionId = ref<string | null>(null);
  const activeDatabase = ref<string | null>(null);
  const activeSchema = ref<string | null>(null);
  const selectedObject = ref<{
    kind: 'database' | 'table';
    database: string;
    schema?: string | null;
    table?: string;
  } | null>(null);
  const connectingProfileId = ref<string | null>(null);
  const initializing = ref<boolean>(true);
  const explorerCache = ref<Record<string, SessionExplorerCache>>({});
  const sessionContextMap = ref<Record<string, { database: string | null; schema: string | null }>>({});

  function loadSavedFailed(): Record<string, { message: string; at: string }> {
    try {
      const raw = localStorage.getItem('phyds:failedConnections');
      if (raw) {
        const parsed = JSON.parse(raw);
        if (parsed && typeof parsed === 'object') return parsed;
      }
    } catch {
      // ignore storage errors
    }
    return {};
  }

  const failedConnections = ref<Record<string, { message: string; at: string }>>(loadSavedFailed());

  function persistFailed() {
    try {
      localStorage.setItem('phyds:failedConnections', JSON.stringify(failedConnections.value));
    } catch {
      // ignore
    }
  }

  function clearFailedConnection(profileId: string) {
    if (failedConnections.value[profileId]) {
      const next = { ...failedConnections.value };
      delete next[profileId];
      failedConnections.value = next;
      persistFailed();
    }
  }

  function clearAllFailedConnections() {
    failedConnections.value = {};
    persistFailed();
  }

  const activeSession = computed<ActiveSessionInfo | null>(
    () => sessions.value.find((s) => s.sessionId === activeSessionId.value) ?? null,
  );

  async function loadAll() {
    initializing.value = true;
    try {
      const [g, p, s] = await Promise.all([
        backendApi.listConnectionGroups(),
        backendApi.listConnectionProfiles(),
        backendApi.listActiveSessions(),
      ]);
      groups.value = g;
      profiles.value = p;
      sessions.value = s;
      if (!activeSessionId.value && s.length > 0) {
        selectSession(s[0].sessionId);
      }
    } finally {
      initializing.value = false;
    }
  }

  function ensureCache(sessionId: string): SessionExplorerCache {
    if (!explorerCache.value[sessionId]) {
      explorerCache.value[sessionId] = {
        databases: [],
        schemasByDb: {},
        objectsByKey: {},
        columnsByTableKey: {},
        fromCache: false,
      };
    }
    return explorerCache.value[sessionId];
  }

  function selectSession(sessionId: string) {
    if (activeSessionId.value && activeSessionId.value !== sessionId) {
      sessionContextMap.value[activeSessionId.value] = {
        database: activeDatabase.value,
        schema: activeSchema.value,
      };
    }
    activeSessionId.value = sessionId;
    const found = sessions.value.find((s) => s.sessionId === sessionId);
    const savedCtx = sessionContextMap.value[sessionId];
    if (savedCtx) {
      activeDatabase.value = savedCtx.database;
      activeSchema.value = savedCtx.schema;
      selectedObject.value = activeDatabase.value
        ? { kind: 'database', database: activeDatabase.value }
        : null;
    } else if (found) {
      activeDatabase.value = found.server.activeDatabase ?? null;
      activeSchema.value = found.capabilities.supportsSchemas
        ? found.server.engine === 'mssql'
          ? 'dbo'
          : 'public'
        : found.server.activeDatabase ?? null;
      sessionContextMap.value[sessionId] = {
        database: activeDatabase.value,
        schema: activeSchema.value,
      };
      selectedObject.value = activeDatabase.value
        ? { kind: 'database', database: activeDatabase.value }
        : null;
    }
  }

  async function saveProfile(input: ConnectionInput): Promise<ConnectionProfile> {
    const saved = await backendApi.saveConnectionProfile(input);
    profiles.value = await backendApi.listConnectionProfiles();
    return saved;
  }

  async function duplicateProfile(profileId: string) {
    const dup = await backendApi.duplicateConnectionProfile(profileId);
    profiles.value = await backendApi.listConnectionProfiles();
    return dup;
  }

  async function deleteProfile(profileId: string, deleteCredentials = true) {
    // Disconnect any active session using this profile first
    const matching = sessions.value.filter((s) => s.profileId === profileId);
    for (const m of matching) {
      await disconnect(m.sessionId);
    }
    await backendApi.deleteConnectionProfile(profileId, deleteCredentials);
    clearFailedConnection(profileId);
    profiles.value = await backendApi.listConnectionProfiles();
  }

  async function connect(profileId: string, opts?: { forceNew?: boolean }): Promise<ActiveSessionInfo | null> {
    const toasts = useToastStore();
    connectingProfileId.value = profileId;
    try {
      if (!opts?.forceNew) {
        const existing = sessions.value.find((s) => s.profileId === profileId);
        if (existing) {
          selectSession(existing.sessionId);
          return existing;
        }
      }
      const session = await backendApi.connectProfile(profileId);
      clearFailedConnection(profileId);
      sessions.value.push(session);
      selectSession(session.sessionId);
      await loadDatabases(session.sessionId, true);
      profiles.value = await backendApi.listConnectionProfiles();
      toasts.push({
        kind: 'success',
        title: `Connected to ${session.profileName}`,
        detail: `${session.server.version} (${session.server.latencyMs} ms)`,
      });
      return session;
    } catch (e) {
      const err = normalizeAppError(e);
      const prof = profiles.value.find((p) => p.id === profileId);
      const vpnHint = prof?.requiresVpn
        ? 'This connection requires VPN. Please verify your VPN is connected and retry.'
        : undefined;
      const combinedSuggestion = [err.suggestion, vpnHint].filter(Boolean).join(' ');
      failedConnections.value = {
        ...failedConnections.value,
        [profileId]: {
          message: prof?.requiresVpn ? `[VPN Required] ${err.message}` : err.message,
          at: new Date().toISOString(),
        },
      };
      persistFailed();
      toasts.push({
        kind: 'error',
        title: err.message,
        detail: err.detail,
        suggestion: combinedSuggestion || undefined,
      });
      return null;
    } finally {
      connectingProfileId.value = null;
    }
  }

  async function reconnect(sessionId: string): Promise<ActiveSessionInfo | null> {
    const existing = sessions.value.find((s) => s.sessionId === sessionId);
    if (!existing) return null;
    const prevDb = activeSessionId.value === sessionId ? activeDatabase.value : existing.server.activeDatabase ?? null;
    const prevSchema = activeSessionId.value === sessionId ? activeSchema.value : null;
    const profileId = existing.profileId;
    try {
      await backendApi.disconnectSession(sessionId);
    } catch {
      // Session may already be dropped server-side; continue reconnecting cleanly
    }
    delete explorerCache.value[sessionId];
    sessions.value = sessions.value.filter((s) => s.sessionId !== sessionId);
    const next = await connect(profileId);
    if (next) {
      if (prevDb) activeDatabase.value = prevDb;
      if (prevSchema) activeSchema.value = prevSchema;
      const ws = useWorkspaceStore();
      for (const tab of ws.tabs) {
        if (tab.sessionId === sessionId) {
          tab.sessionId = next.sessionId;
        }
      }
    }
    return next;
  }

  async function disconnect(sessionId: string) {
    await backendApi.disconnectSession(sessionId);
    delete explorerCache.value[sessionId];
    delete sessionContextMap.value[sessionId];
    sessions.value = sessions.value.filter((s) => s.sessionId !== sessionId);
    if (activeSessionId.value === sessionId) {
      const next = sessions.value[0];
      if (next) {
        selectSession(next.sessionId);
      } else {
        activeSessionId.value = null;
        activeDatabase.value = null;
        activeSchema.value = null;
        selectedObject.value = null;
      }
    }
  }

  async function loadDatabases(sessionId: string, force = false): Promise<DatabaseItem[]> {
    const cache = ensureCache(sessionId);
    if (!force && cache.databases.length > 0) {
      cache.fromCache = true;
      return cache.databases;
    }
    const list = await backendApi.listDatabases(sessionId);
    cache.databases = list;
    cache.fromCache = false;
    if (!activeDatabase.value && list.length > 0 && activeSessionId.value === sessionId) {
      const preferred =
        list.find((d) => !['information_schema', 'performance_schema', 'mysql', 'sys'].includes(d.name)) ??
        list[0];
      activeDatabase.value = preferred.name;
    }
    return list;
  }

  async function loadSchemas(sessionId: string, database: string, force = false): Promise<SchemaItem[]> {
    const cache = ensureCache(sessionId);
    if (!force && cache.schemasByDb[database]) {
      cache.fromCache = true;
      return cache.schemasByDb[database];
    }
    const list = await backendApi.listSchemas(sessionId, database);
    cache.schemasByDb[database] = list;
    cache.fromCache = false;
    return list;
  }

  async function loadObjects(
    sessionId: string,
    database?: string | null,
    schema?: string | null,
    force = false,
  ): Promise<SchemaObjects> {
    const cache = ensureCache(sessionId);
    const key = `${database ?? ''}::${schema ?? ''}`;
    if (!force && cache.objectsByKey[key]) {
      cache.fromCache = true;
      return cache.objectsByKey[key];
    }
    const objs = await backendApi.listSchemaObjects(sessionId, database, schema);
    cache.objectsByKey[key] = objs;
    cache.fromCache = false;
    return objs;
  }

  function clearMetadataCache(sessionId: string) {
    delete explorerCache.value[sessionId];
  }

  async function refreshSessionState() {
    sessions.value = await backendApi.listActiveSessions();
  }

  function getKnownIdentifiers(sessionId?: string | null): {
    databases: string[];
    tables: string[];
    columns: string[];
  } {
    if (!sessionId || !explorerCache.value[sessionId]) {
      return { databases: [], tables: [], columns: [] };
    }
    const c = explorerCache.value[sessionId];
    const databases = c.databases.map((d) => d.name);
    const tableSet = new Set<string>();
    Object.values(c.objectsByKey).forEach((o) => {
      o.tables.forEach((t) => tableSet.add(t.name));
      o.views.forEach((v) => tableSet.add(v.name));
    });
    const colSet = new Set<string>();
    Object.values(c.columnsByTableKey).forEach((cols) => cols.forEach((col) => colSet.add(col)));
    return {
      databases,
      tables: Array.from(tableSet),
      columns: Array.from(colSet),
    };
  }

  function recordTableColumns(sessionId: string, tableName: string, cols: string[]) {
    const cache = ensureCache(sessionId);
    cache.columnsByTableKey[tableName] = cols;
  }

  return {
    groups,
    profiles,
    sessions,
    activeSessionId,
    activeSession,
    activeDatabase,
    activeSchema,
    selectedObject,
    connectingProfileId,
    initializing,
    explorerCache,
    sessionContextMap,
    failedConnections,
    clearFailedConnection,
    clearAllFailedConnections,
    loadAll,
    selectSession,
    saveProfile,
    duplicateProfile,
    deleteProfile,
    connect,
    reconnect,
    disconnect,
    loadDatabases,
    loadSchemas,
    loadObjects,
    clearMetadataCache,
    refreshSessionState,
    getKnownIdentifiers,
    recordTableColumns,
  };
});
