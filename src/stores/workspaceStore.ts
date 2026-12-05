import { defineStore } from 'pinia';
import { computed, ref } from 'vue';
import type { TableRef, WorkspaceTab } from '@/types/database';

export const useWorkspaceStore = defineStore('workspace', () => {
  const tabs = ref<WorkspaceTab[]>([
    {
      id: 'sql-welcome',
      kind: 'sql',
      title: 'Query 1',
      pinned: false,
      sqlContent:
        '-- Welcome to PhyDS\n-- Connect to MySQL, MariaDB, PostgreSQL, or SQLite on the left sidebar,\n-- then press Ctrl+Enter to execute queries.\n\nSELECT 1 AS status;\n',
      dirty: false,
      lastResponse: null,
      lastError: null,
    },
  ]);

  const activeTabId = ref<string>('sql-welcome');
  const closedTabsStack = ref<WorkspaceTab[]>([]);
  const bottomDrawerTab = ref<'results' | 'messages' | 'history' | 'snippets' | 'logs'>('results');
  const sqlCounter = ref(2);

  const activeTab = computed<WorkspaceTab | null>(
    () => tabs.value.find((t) => t.id === activeTabId.value) ?? tabs.value[0] ?? null,
  );

  function newSqlTab(opts?: {
    title?: string;
    sql?: string;
    sessionId?: string | null;
    database?: string | null;
    schema?: string | null;
    filePath?: string | null;
  }) {
    const id = `sql-${crypto.randomUUID()}`;
    const title = opts?.title ?? `Query ${sqlCounter.value++}`;
    tabs.value.push({
      id,
      kind: 'sql',
      title,
      pinned: false,
      sessionId: opts?.sessionId ?? null,
      database: opts?.database ?? null,
      schema: opts?.schema ?? null,
      sqlContent: opts?.sql ?? '',
      filePath: opts?.filePath ?? null,
      dirty: false,
      lastResponse: null,
      lastError: null,
    });
    activeTabId.value = id;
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
      sessionId,
      database: database ?? null,
    });
    activeTabId.value = id;
    return id;
  }

  function openImportTab(sessionId: string, opts?: { database?: string | null; schema?: string | null; tableRef?: TableRef }) {
    const id = `imp-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'import',
      title: opts?.tableRef ? `Import → ${opts.tableRef.table}` : 'Import Wizard',
      pinned: false,
      sessionId,
      database: opts?.tableRef?.database ?? opts?.database ?? null,
      schema: opts?.tableRef?.schema ?? opts?.schema ?? null,
      tableRef: opts?.tableRef ? { ...opts.tableRef } : undefined,
    });
    activeTabId.value = id;
    return id;
  }

  function openExportTab(sessionId: string, opts?: { database?: string | null; schema?: string | null; tableRef?: TableRef }) {
    const id = `exp-${crypto.randomUUID()}`;
    tabs.value.push({
      id,
      kind: 'export',
      title: opts?.tableRef ? `Export: ${opts.tableRef.table}` : `Export: ${opts?.database ?? 'Database'}`,
      pinned: false,
      sessionId,
      database: opts?.tableRef?.database ?? opts?.database ?? null,
      schema: opts?.tableRef?.schema ?? opts?.schema ?? null,
      tableRef: opts?.tableRef ? { ...opts.tableRef } : undefined,
    });
    activeTabId.value = id;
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

    closedTabsStack.value.push(tab);
    tabs.value.splice(idx, 1);

    if (tabs.value.length === 0) {
      newSqlTab({ title: 'Query 1', sql: '' });
      return;
    }
    if (activeTabId.value === id) {
      const next = tabs.value[Math.min(idx, tabs.value.length - 1)];
      activeTabId.value = next.id;
    }
  }

  function restoreLastClosedTab() {
    const restored = closedTabsStack.value.pop();
    if (restored) {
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
    const toClose = tabs.value.filter((t) => t.id !== keepId && !t.pinned);
    for (const t of toClose) closedTabsStack.value.push(t);
    tabs.value = tabs.value.filter((t) => t.id === keepId || t.pinned);
    if (!tabs.value.some((t) => t.id === activeTabId.value)) {
      activeTabId.value = tabs.value[0]?.id ?? '';
    }
  }

  function closeTabsToRight(fromId: string) {
    const idx = tabs.value.findIndex((t) => t.id === fromId);
    if (idx === -1) return;
    const kept: WorkspaceTab[] = [];
    tabs.value.forEach((t, i) => {
      if (i > idx && !t.pinned) {
        closedTabsStack.value.push(t);
      } else {
        kept.push(t);
      }
    });
    tabs.value = kept;
    if (!tabs.value.some((t) => t.id === activeTabId.value)) {
      activeTabId.value = tabs.value[Math.min(idx, tabs.value.length - 1)]?.id ?? '';
    }
  }

  function closeAllUnpinnedTabs() {
    const toClose = tabs.value.filter((t) => !t.pinned);
    for (const t of toClose) closedTabsStack.value.push(t);
    tabs.value = tabs.value.filter((t) => t.pinned);
    if (tabs.value.length === 0) {
      newSqlTab({ title: 'Query 1', sql: '' });
    } else if (!tabs.value.some((t) => t.id === activeTabId.value)) {
      activeTabId.value = tabs.value[0].id;
    }
  }

  return {
    tabs,
    activeTabId,
    activeTab,
    closedTabsStack,
    bottomDrawerTab,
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
