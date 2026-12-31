import { defineStore } from 'pinia';
import { computed, ref, watch } from 'vue';
import { useConnectionStore } from '@/stores/connectionStore';
import type { TableRef, WorkspaceTab } from '@/types/database';

function isSharedTab(tab: WorkspaceTab): boolean {
  return tab.kind === 'compare' || tab.kind === 'transfer';
}

export const useWorkspaceStore = defineStore('workspace', () => {
  const connStore = useConnectionStore();

  const tabs = ref<WorkspaceTab[]>([
    {
      id: 'sql-welcome',
      kind: 'sql',
      title: 'Query 1',
      pinned: false,
      profileId: null,
      sqlContent:
        '-- Welcome to PhyDS\n-- Connect to MySQL, MariaDB, PostgreSQL, or SQLite on the left sidebar,\n-- then press Ctrl+Enter to execute queries.\n\nSELECT 1 AS status;\n',
      dirty: false,
      lastResponse: null,
      lastError: null,
    },
  ]);

  const activeTabId = ref<string>('sql-welcome');
  const activeTabByScope = ref<Record<string, string>>({ __global__: 'sql-welcome' });
  const tabScopeMode = ref<'all' | 'current'>('current');
  const closedTabsStack = ref<WorkspaceTab[]>([]);
  const bottomDrawerTab = ref<'results' | 'messages' | 'history' | 'snippets' | 'logs'>('results');
  let switchingFromTabSelect = false;

  const activeProfileId = computed<string | null>(() => connStore.activeSession?.profileId ?? null);
  const activeScopeKey = computed<string>(() => activeProfileId.value ?? '__global__');

  function resolveProfileId(sessionId?: string | null): string | null {
    if (sessionId) {
      const found = connStore.sessions.find((s) => s.sessionId === sessionId);
      if (found) return found.profileId;
    }
    return connStore.activeSession?.profileId ?? null;
  }

  function nextQueryTitle(profileId: string | null): string {
    const existing = tabs.value.filter(
      (t) => t.kind === 'sql' && (t.profileId ?? null) === profileId,
    );
    let maxNum = 0;
    for (const t of existing) {
      const m = /^Query\s+(\d+)$/i.exec(t.title.trim());
      if (m) {
        maxNum = Math.max(maxNum, parseInt(m[1], 10));
      }
    }
    return `Query ${maxNum + 1}`;
  }

  const visibleTabs = computed<WorkspaceTab[]>(() => {
    if (tabScopeMode.value === 'all') {
      return tabs.value;
    }
    const sid = connStore.activeSessionId;
    if (!sid) {
      return tabs.value.filter((t) => isSharedTab(t) || (t.profileId ?? null) === null);
    }
    return tabs.value.filter((t) => isSharedTab(t) || (t.sessionId ?? null) === sid);
  });

  const activeTab = computed<WorkspaceTab | null>(
    () =>
      visibleTabs.value.find((t) => t.id === activeTabId.value) ??
      visibleTabs.value[0] ??
      null,
  );

  function tabConnectionMeta(tab: WorkspaceTab): {
    profileName: string | null;
    color: string | null;
    tooltip: string;
  } {
    if (isSharedTab(tab)) {
      return {
        profileName: null,
        color: null,
        tooltip: `${tab.title} (Shared across connections)`,
      };
    }
    const sess =
      (tab.sessionId && connStore.sessions.find((s) => s.sessionId === tab.sessionId)) ||
      (tab.profileId && connStore.sessions.find((s) => s.profileId === tab.profileId)) ||
      null;
    const prof =
      !sess && tab.profileId
        ? connStore.profiles.find((p) => p.id === tab.profileId) ?? null
        : null;
    const profileName = sess?.profileName ?? prof?.name ?? null;
    const color = sess?.color ?? prof?.color ?? null;
    const parts = [tab.title];
    if (profileName) parts.push(profileName);
    if (tab.database) parts.push(tab.schema ? `${tab.database}.${tab.schema}` : tab.database);
    return {
      profileName,
      color,
      tooltip: parts.join(' · '),
    };
  }

  function selectTab(id: string) {
    const tab = tabs.value.find((t) => t.id === id);
    if (!tab) return;
    activeTabId.value = id;

    // Sync active connection session when clicking a tab bound to another connected session
    if (!isSharedTab(tab)) {
      const targetSession =
        (tab.sessionId && connStore.sessions.find((s) => s.sessionId === tab.sessionId)) ||
        (tab.profileId && connStore.sessions.find((s) => s.profileId === tab.profileId)) ||
        null;
      if (targetSession && connStore.activeSessionId !== targetSession.sessionId) {
        switchingFromTabSelect = true;
        connStore.selectSession(targetSession.sessionId);
        switchingFromTabSelect = false;
      }
      if (tab.database && targetSession) {
        connStore.activeDatabase = tab.database;
        if (tab.schema !== undefined) {
          connStore.activeSchema = tab.schema;
        }
      }
    }
  }

  function renameTab(id: string, newTitle: string) {
    const trimmed = newTitle.trim();
    if (!trimmed) return;
    const tab = tabs.value.find((t) => t.id === id);
    if (tab) {
      tab.title = trimmed;
    }
  }

  function duplicateSqlTab(id: string) {
    const src = tabs.value.find((t) => t.id === id && t.kind === 'sql');
    if (!src) return;
    newSqlTab({
      title: `${src.title} (Copy)`,
      sql: src.sqlContent ?? '',
      profileId: src.profileId ?? null,
      sessionId: src.sessionId ?? null,
      database: src.database ?? null,
      schema: src.schema ?? null,
    });
  }

  function cycleTab(delta: 1 | -1) {
    const list = visibleTabs.value;
    if (list.length <= 1) return;
    const curIdx = list.findIndex((t) => t.id === activeTabId.value);
    const nextIdx = (curIdx + delta + list.length) % list.length;
    selectTab(list[nextIdx].id);
  }

  watch(activeTabId, (newId) => {
    if (newId && visibleTabs.value.some((t) => t.id === newId)) {
      activeTabByScope.value[activeScopeKey.value] = newId;
    }
  });

  watch(
    () => [connStore.activeSession?.profileId ?? null, connStore.activeSession?.sessionId ?? null] as const,
    ([pid, sid]) => {
      const scopeKey = sid ?? pid ?? '__global__';
      if (pid && sid) {
        const activeSessionIds = new Set(connStore.sessions.map((s) => s.sessionId));
        // Only bind tabs of this profile that have no active session (e.g. restored or reconnected),
        // never steal tabs belonging to another active session of the same profile.
        for (const t of tabs.value) {
          if (t.profileId === pid && (!t.sessionId || !activeSessionIds.has(t.sessionId))) {
            t.sessionId = sid;
          }
        }
        // Adopt the clean initial welcome tab on first connection instead of spawning a duplicate Query 1
        const welcome = tabs.value.find(
          (t) => t.id === 'sql-welcome' && t.profileId === null && !t.dirty,
        );
        const ownTabs = tabs.value.filter((t) => t.sessionId === sid);
        if (ownTabs.length === 0) {
          if (welcome) {
            welcome.profileId = pid;
            welcome.sessionId = sid;
            welcome.database = connStore.activeDatabase;
            welcome.schema = connStore.activeSchema;
          } else if (!switchingFromTabSelect) {
            newSqlTab({
              sessionId: sid,
              profileId: pid,
              database: connStore.activeDatabase,
              schema: connStore.activeSchema,
            });
            return;
          }
        }
      }

      // If the user switched session by clicking a tab, or is on a shared tab (Compare/Transfer), don't yank them away
      if (switchingFromTabSelect) return;
      const current = tabs.value.find((t) => t.id === activeTabId.value);
      if (current && isSharedTab(current)) return;

      if (tabScopeMode.value === 'current') {
        const remembered = activeTabByScope.value[scopeKey];
        const target =
          visibleTabs.value.find((t) => t.id === remembered) ??
          visibleTabs.value.find((t) => (t.sessionId ?? null) === sid) ??
          visibleTabs.value[0];
        if (target) {
          activeTabId.value = target.id;
        }
      }
    },
  );

  function newSqlTab(opts?: {
    title?: string;
    sql?: string;
    profileId?: string | null;
    sessionId?: string | null;
    database?: string | null;
    schema?: string | null;
    filePath?: string | null;
  }) {
    const id = `sql-${crypto.randomUUID()}`;
    const sid = opts?.sessionId !== undefined ? opts.sessionId : connStore.activeSessionId;
    const pid = opts?.profileId !== undefined ? opts.profileId : resolveProfileId(sid);
    const title = opts?.title ?? nextQueryTitle(pid);
    tabs.value.push({
      id,
      kind: 'sql',
      title,
      pinned: false,
      profileId: pid,
      sessionId: sid ?? null,
      database: opts?.database ?? null,
      schema: opts?.schema ?? null,
      sqlContent: opts?.sql ?? '',
      filePath: opts?.filePath ?? null,
      dirty: false,
      lastResponse: null,
      lastError: null,
    });
    activeTabId.value = id;
    activeTabByScope.value[pid ?? '__global__'] = id;
    return id;
  }

  function openTableDataTab(sessionId: string, tableRef: TableRef) {
    const existing = tabs.value.find(
      (t) =>
        t.kind === 'table-data' &&
        t.sessionId === sessionId &&
        t.tableRef?.table === tableRef.table &&
        t.tableRef?.database === tableRef.database &&
        t.tableRef?.schema === tableRef.schema,
    );
    if (existing) {
      activeTabId.value = existing.id;
      return existing.id;
    }
    const id = `tbl-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'table-data',
      title: tableRef.table,
      pinned: false,
      profileId: resolveProfileId(sessionId),
      sessionId,
      database: tableRef.database ?? null,
      schema: tableRef.schema ?? null,
      tableRef: { ...tableRef },
    });
    activeTabId.value = id;
    return id;
  }

  function openTableStructureTab(sessionId: string, tableRef: TableRef) {
    const existing = tabs.value.find(
      (t) =>
        t.kind === 'table-structure' &&
        t.sessionId === sessionId &&
        t.tableRef?.table === tableRef.table &&
        t.tableRef?.database === tableRef.database &&
        t.tableRef?.schema === tableRef.schema,
    );
    if (existing) {
      activeTabId.value = existing.id;
      return existing.id;
    }
    const id = `str-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'table-structure',
      title: `${tableRef.table} [Structure]`,
      pinned: false,
      profileId: resolveProfileId(sessionId),
      sessionId,
      database: tableRef.database ?? null,
      schema: tableRef.schema ?? null,
      tableRef: { ...tableRef },
    });
    activeTabId.value = id;
    return id;
  }

  function openTableDesignerTab(
    sessionId: string,
    opts?: {
      tableRef?: TableRef | null;
      database?: string | null;
      schema?: string | null;
    },
  ) {
    if (opts?.tableRef) {
      const existing = tabs.value.find(
        (t) =>
          t.kind === 'table-designer' &&
          t.sessionId === sessionId &&
          t.tableRef?.table === opts.tableRef?.table &&
          t.tableRef?.database === opts.tableRef?.database,
      );
      if (existing) {
        activeTabId.value = existing.id;
        return existing.id;
      }
    }
    const id = `des-${crypto.randomUUID()}`;
    const title = opts?.tableRef ? `Design: ${opts.tableRef.table}` : 'New Table';
    tabs.value.push({
      id,
      kind: 'table-designer',
      title,
      pinned: false,
      profileId: resolveProfileId(sessionId),
      sessionId,
      database: opts?.tableRef?.database ?? opts?.database ?? null,
      schema: opts?.tableRef?.schema ?? opts?.schema ?? null,
      tableRef: opts?.tableRef ? { ...opts.tableRef } : undefined,
    });
    activeTabId.value = id;
    return id;
  }

  function openErdTab(sessionId: string, database?: string | null, schema?: string | null) {
    const existing = tabs.value.find(
      (t) =>
        t.kind === 'erd' &&
        t.sessionId === sessionId &&
        t.database === (database ?? null) &&
        t.schema === (schema ?? null),
    );
    if (existing) {
      activeTabId.value = existing.id;
      return existing.id;
    }
    const id = `erd-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'erd',
      title: `ERD: ${schema || database || 'Schema'}`,
      pinned: false,
      profileId: resolveProfileId(sessionId),
      sessionId,
      database: database ?? null,
      schema: schema ?? null,
    });
    activeTabId.value = id;
    return id;
  }

  function openMonitoringTab(sessionId: string, profileName: string, database?: string | null) {
    const existing = tabs.value.find(
      (t) => t.kind === 'monitoring' && t.sessionId === sessionId,
    );
    if (existing) {
      existing.database = database ?? existing.database;
      activeTabId.value = existing.id;
      return existing.id;
    }
    const id = `mon-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'monitoring',
      title: `Monitor: ${profileName}`,
      pinned: false,
      profileId: resolveProfileId(sessionId),
      sessionId,
      database: database ?? null,
    });
    activeTabId.value = id;
    return id;
  }

  function openUsersTab(sessionId: string, profileName: string, database?: string | null) {
    const existing = tabs.value.find((t) => t.kind === 'users' && t.sessionId === sessionId);
    if (existing) {
      activeTabId.value = existing.id;
      return existing.id;
    }
    const id = `usr-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'users',
      title: `Users: ${profileName}`,
      pinned: false,
      profileId: resolveProfileId(sessionId),
      sessionId,
      database: database ?? null,
    });
    activeTabId.value = id;
    return id;
  }

  function openImportTab(sessionId: string, opts?: { database?: string | null; schema?: string | null; tableRef?: TableRef }) {
    const db = opts?.tableRef?.database ?? opts?.database ?? null;
    const sch = opts?.tableRef?.schema ?? opts?.schema ?? null;
    const tbl = opts?.tableRef?.table ?? null;
    const existing = tabs.value.find(
      (t) =>
        t.kind === 'import' &&
        t.sessionId === sessionId &&
        (t.database ?? null) === db &&
        (t.schema ?? null) === sch &&
        (t.tableRef?.table ?? null) === tbl,
    );
    if (existing) {
      selectTab(existing.id);
      return existing.id;
    }
    const id = `imp-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'import',
      title: opts?.tableRef ? `Import → ${opts.tableRef.table}` : 'Import Wizard',
      pinned: false,
      profileId: resolveProfileId(sessionId),
      sessionId,
      database: db,
      schema: sch,
      tableRef: opts?.tableRef ? { ...opts.tableRef } : undefined,
    });
    selectTab(id);
    return id;
  }

  function openExportTab(sessionId: string, opts?: { database?: string | null; schema?: string | null; tableRef?: TableRef }) {
    const db = opts?.tableRef?.database ?? opts?.database ?? null;
    const sch = opts?.tableRef?.schema ?? opts?.schema ?? null;
    const tbl = opts?.tableRef?.table ?? null;
    const existing = tabs.value.find(
      (t) =>
        t.kind === 'export' &&
        t.sessionId === sessionId &&
        (t.database ?? null) === db &&
        (t.schema ?? null) === sch &&
        (t.tableRef?.table ?? null) === tbl,
    );
    if (existing) {
      selectTab(existing.id);
      return existing.id;
    }
    const id = `exp-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'export',
      title: opts?.tableRef ? `Export: ${opts.tableRef.table}` : `Export: ${opts?.database ?? 'Database'}`,
      pinned: false,
      profileId: resolveProfileId(sessionId),
      sessionId,
      database: db,
      schema: sch,
      tableRef: opts?.tableRef ? { ...opts.tableRef } : undefined,
    });
    selectTab(id);
    return id;
  }

  function openBackupTab(sessionId: string, profileName: string, database?: string | null) {
    const existing = tabs.value.find((t) => t.kind === 'backup' && t.sessionId === sessionId);
    if (existing) {
      existing.database = database ?? existing.database;
      activeTabId.value = existing.id;
      return existing.id;
    }
    const id = `bak-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'backup',
      title: `Backup: ${profileName}`,
      pinned: false,
      profileId: resolveProfileId(sessionId),
      sessionId,
      database: database ?? null,
    });
    activeTabId.value = id;
    return id;
  }

  function openCompareTab(sessionId?: string | null, database?: string | null) {
    const existing = tabs.value.find((t) => t.kind === 'compare');
    if (existing) {
      activeTabId.value = existing.id;
      return existing.id;
    }
    const id = `cmp-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'compare',
      title: 'Compare & Sync',
      pinned: false,
      sessionId: sessionId ?? null,
      database: database ?? null,
    });
    activeTabId.value = id;
    return id;
  }

  /**
   * Serializes the restorable part of the workspace (SQL editor tabs only).
   * Never includes connection sessions, result sets, or credentials.
   */
  function exportWorkspaceState(): string {
    const sqlTabs = tabs.value
      .filter((t) => t.kind === 'sql')
      .map((t) => ({
        title: t.title,
        sql: t.sqlContent ?? '',
        database: t.database ?? null,
        schema: t.schema ?? null,
        pinned: t.pinned,
        filePath: t.filePath ?? null,
      }));
    const activeIdx = tabs.value
      .filter((t) => t.kind === 'sql')
      .findIndex((t) => t.id === activeTabId.value);
    return JSON.stringify({ version: 1, activeIndex: activeIdx, sqlTabs });
  }

  /** Restores SQL tabs from a saved workspace; returns the number of tabs restored. */
  function restoreWorkspaceState(stateJson: string, replaceExisting: boolean): number {
    let parsed: {
      activeIndex?: number;
      sqlTabs?: {
        title?: string;
        sql?: string;
        database?: string | null;
        schema?: string | null;
        pinned?: boolean;
        filePath?: string | null;
      }[];
    };
    try {
      parsed = JSON.parse(stateJson);
    } catch {
      return 0;
    }
    const saved = Array.isArray(parsed.sqlTabs) ? parsed.sqlTabs : [];
    if (saved.length === 0) return 0;

    if (replaceExisting) {
      tabs.value = tabs.value.filter((t) => t.kind !== 'sql' || t.pinned);
    }
    const ids: string[] = [];
    for (const s of saved) {
      ids.push(
        newSqlTab({
          title: s.title || undefined,
          sql: s.sql ?? '',
          database: s.database ?? null,
          schema: s.schema ?? null,
          filePath: s.filePath ?? null,
        }),
      );
    }
    const idx = parsed.activeIndex ?? 0;
    activeTabId.value = ids[Math.min(Math.max(idx, 0), ids.length - 1)];
    return ids.length;
  }

  function openTransferTab(sessionId?: string | null, database?: string | null) {
    const existing = tabs.value.find((t) => t.kind === 'transfer');
    if (existing) {
      activeTabId.value = existing.id;
      return existing.id;
    }
    const id = `trf-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'transfer',
      title: 'Data Transfer',
      pinned: false,
      sessionId: sessionId ?? null,
      database: database ?? null,
    });
    activeTabId.value = id;
    return id;
  }

  function closeTab(id: string) {
    const idx = tabs.value.findIndex((t) => t.id === id);
    if (idx === -1) return;
    const tab = tabs.value[idx];
    if (tab.pinned) return;

    const visIdx = visibleTabs.value.findIndex((t) => t.id === id);
    closedTabsStack.value.push(tab);
    tabs.value.splice(idx, 1);

    const remaining = visibleTabs.value;
    if (remaining.length === 0) {
      newSqlTab({
        title: 'Query 1',
        sql: '',
        profileId: activeProfileId.value,
        sessionId: connStore.activeSessionId,
        database: connStore.activeDatabase,
        schema: connStore.activeSchema,
      });
      return;
    }
    if (activeTabId.value === id) {
      const next = remaining[Math.min(Math.max(visIdx, 0), remaining.length - 1)];
      activeTabId.value = next.id;
    }
  }

  function restoreLastClosedTab() {
    const pid = activeProfileId.value;
    let stackIdx = -1;
    for (let i = closedTabsStack.value.length - 1; i >= 0; i--) {
      const t = closedTabsStack.value[i];
      if (isSharedTab(t) || (t.profileId ?? null) === pid) {
        stackIdx = i;
        break;
      }
    }
    const restored =
      stackIdx >= 0
        ? closedTabsStack.value.splice(stackIdx, 1)[0]
        : closedTabsStack.value.pop();
    if (restored) {
      if (!isSharedTab(restored)) {
        restored.profileId = pid;
        restored.sessionId = connStore.activeSessionId;
      }
      tabs.value.push(restored);
      activeTabId.value = restored.id;
    }
  }

  function togglePinTab(id: string) {
    const idx = tabs.value.findIndex((item) => item.id === id);
    if (idx === -1) return;
    const t = tabs.value[idx];
    t.pinned = !t.pinned;
    // Keep pinned tabs grouped on the left
    const pinned = tabs.value.filter((x) => x.pinned);
    const unpinned = tabs.value.filter((x) => !x.pinned);
    tabs.value = [...pinned, ...unpinned];
  }

  function closeOtherTabs(keepId: string) {
    const visIds = new Set(visibleTabs.value.map((t) => t.id));
    const toClose = tabs.value.filter((t) => visIds.has(t.id) && t.id !== keepId && !t.pinned);
    for (const t of toClose) closedTabsStack.value.push(t);
    const closeIds = new Set(toClose.map((t) => t.id));
    tabs.value = tabs.value.filter((t) => !closeIds.has(t.id));
    if (!visibleTabs.value.some((t) => t.id === activeTabId.value)) {
      activeTabId.value = visibleTabs.value[0]?.id ?? '';
    }
  }

  function closeTabsToRight(fromId: string) {
    const vis = visibleTabs.value;
    const visIdx = vis.findIndex((t) => t.id === fromId);
    if (visIdx === -1) return;
    const closeIds = new Set<string>();
    vis.forEach((t, i) => {
      if (i > visIdx && !t.pinned) {
        closedTabsStack.value.push(t);
        closeIds.add(t.id);
      }
    });
    tabs.value = tabs.value.filter((t) => !closeIds.has(t.id));
    if (!visibleTabs.value.some((t) => t.id === activeTabId.value)) {
      const rem = visibleTabs.value;
      activeTabId.value = rem[Math.min(visIdx, rem.length - 1)]?.id ?? '';
    }
  }

  function closeAllUnpinnedTabs() {
    const visIds = new Set(visibleTabs.value.map((t) => t.id));
    const toClose = tabs.value.filter((t) => visIds.has(t.id) && !t.pinned);
    for (const t of toClose) closedTabsStack.value.push(t);
    const closeIds = new Set(toClose.map((t) => t.id));
    tabs.value = tabs.value.filter((t) => !closeIds.has(t.id));
    if (visibleTabs.value.length === 0) {
      newSqlTab({
        title: 'Query 1',
        sql: '',
        profileId: activeProfileId.value,
        sessionId: connStore.activeSessionId,
        database: connStore.activeDatabase,
        schema: connStore.activeSchema,
      });
    } else if (!visibleTabs.value.some((t) => t.id === activeTabId.value)) {
      activeTabId.value = visibleTabs.value[0].id;
    }
  }

  return {
    tabs,
    visibleTabs,
    tabScopeMode,
    activeTabId,
    activeTab,
    closedTabsStack,
    bottomDrawerTab,
    tabConnectionMeta,
    selectTab,
    renameTab,
    duplicateSqlTab,
    cycleTab,
    newSqlTab,
    openTableDataTab,
    openTableStructureTab,
    openTableDesignerTab,
    openErdTab,
    openMonitoringTab,
    openUsersTab,
    openImportTab,
    openExportTab,
    openBackupTab,
    openCompareTab,
    openTransferTab,
    exportWorkspaceState,
    restoreWorkspaceState,
    closeTab,
    closeOtherTabs,
    closeTabsToRight,
    closeAllUnpinnedTabs,
    restoreLastClosedTab,
    togglePinTab,
  };
});
