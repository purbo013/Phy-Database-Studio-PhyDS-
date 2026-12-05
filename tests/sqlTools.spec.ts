import { describe, expect, it } from 'vitest';
import { setActivePinia, createPinia } from 'pinia';
import {
  extractSqlParameters,
  formatBytes,
  formatRowsForClipboard,
  formatSql,
  substituteSqlParameters,
} from '@/services/sqlTools';
import { normalizeAppError } from '@/services/api';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import { useActivityStore } from '@/stores/activityStore';

describe('sqlTools utilities', () => {
  it('formats SQL keywords in uppercase per engine dialect', () => {
    const out = formatSql('select id, name from users where active = 1', 'mysql', 2);
    expect(out).toContain('SELECT');
    expect(out).toContain('FROM');
    expect(out).toContain('WHERE');
  });

  it('exports rows as CSV, JSON, and SQL INSERT with proper escaping', () => {
    const cols = [
      { name: 'id', dataType: 'INT' },
      { name: 'name', dataType: 'VARCHAR' },
      { name: 'note', dataType: 'TEXT' },
    ];
    const rows = [[1, "O'Reilly", null]];

    const csv = formatRowsForClipboard(cols, rows, 'csv', 'authors', '`');
    expect(csv).toBe("id,name,note\n1,O'Reilly,");

    const json = JSON.parse(formatRowsForClipboard(cols, rows, 'json', 'authors', '`'));
    expect(json).toEqual([{ id: 1, name: "O'Reilly", note: null }]);

    const sql = formatRowsForClipboard(cols, rows, 'sql', 'authors', '"');
    expect(sql).toBe(
      `INSERT INTO "authors" ("id", "name", "note") VALUES (1, 'O''Reilly', NULL);`,
    );
  });

  it('formats byte sizes cleanly', () => {
    expect(formatBytes(512)).toBe('512 B');
    expect(formatBytes(2048)).toBe('2.0 KB');
    expect(formatBytes(5 * 1024 * 1024)).toBe('5.0 MB');
  });

  it('extracts and substitutes named SQL parameters while ignoring strings, comments, and casts', () => {
    const sql = `
      -- ignore :comment_param
      SELECT id::text, ':literal_param' AS s
      FROM users
      WHERE id = :user_id AND name = :user_name AND deleted_at IS NOT :deleted
    `;
    expect(extractSqlParameters(sql)).toEqual(['user_id', 'user_name', 'deleted']);

    const bound = substituteSqlParameters(sql, {
      user_id: { value: '42', isNull: false, raw: false },
      user_name: { value: "O'Brien", isNull: false, raw: false },
      deleted: { value: '', isNull: true, raw: false },
    });
    expect(bound).toContain('id::text');
    expect(bound).toContain("':literal_param'");
    expect(bound).toContain('-- ignore :comment_param');
    expect(bound).toContain("WHERE id = 42 AND name = 'O''Brien' AND deleted_at IS NOT NULL");
  });
});

describe('workspaceStore tab lifecycle', () => {
  it('supports creating, pinning, closing, and restoring tabs', () => {
    setActivePinia(createPinia());
    const store = useWorkspaceStore();

    const newId = store.newSqlTab({ title: 'Analytics.sql', sql: 'SELECT 42;' });
    expect(store.activeTabId).toBe(newId);

    // Pinned tab cannot be closed accidentally
    store.togglePinTab(newId);
    store.closeTab(newId);
    expect(store.tabs.some((t) => t.id === newId)).toBe(true);

    // Unpin, close, then restore
    store.togglePinTab(newId);
    store.closeTab(newId);
    expect(store.tabs.some((t) => t.id === newId)).toBe(false);

    store.restoreLastClosedTab();
    expect(store.tabs.some((t) => t.id === newId)).toBe(true);
  });

  it('normalizes structured backend errors', () => {
    const err = normalizeAppError({
      category: 'authentication_failed',
      message: 'Access denied',
      suggestion: 'Check password',
    });
    expect(err.category).toBe('authentication_failed');
    expect(err.message).toBe('Access denied');
    expect(err.suggestion).toBe('Check password');
  });

  it('tracks active loading tasks in activityStore', async () => {
    setActivePinia(createPinia());
    const activity = useActivityStore();
    expect(activity.isBusy).toBe(false);

    const id = activity.startTask('Executing SQL query…');
    expect(activity.isBusy).toBe(true);
    expect(activity.primaryTask?.label).toBe('Executing SQL query…');

    activity.endTask(id);
    expect(activity.isBusy).toBe(false);
  });

  it('opens and deduplicates Phase 3 Designer, ERD, Monitor, and Users tabs', () => {
    setActivePinia(createPinia());
    const ws = useWorkspaceStore();

    const erd1 = ws.openErdTab('sess-1', 'shop_db', null);
    const erd2 = ws.openErdTab('sess-1', 'shop_db', null);
    expect(erd1).toBe(erd2);

    const mon1 = ws.openMonitoringTab('sess-1', 'Local MySQL', 'shop_db');
    expect(ws.activeTab?.kind).toBe('monitoring');
    expect(mon1).toBeTruthy();

    const usr1 = ws.openUsersTab('sess-1', 'Local MySQL', 'shop_db');
    expect(ws.activeTab?.kind).toBe('users');
    expect(usr1).toBeTruthy();

    const des1 = ws.openTableDesignerTab('sess-1', { database: 'shop_db' });
    expect(ws.activeTab?.kind).toBe('table-designer');
    expect(des1).toBeTruthy();

    const imp = ws.openImportTab('sess-1', { database: 'shop_db' });
    expect(ws.activeTab?.kind).toBe('import');
    expect(imp).toBeTruthy();

    const exp = ws.openExportTab('sess-1', { database: 'shop_db' });
    expect(ws.activeTab?.kind).toBe('export');
    expect(exp).toBeTruthy();

    const bak1 = ws.openBackupTab('sess-1', 'Local MySQL', 'shop_db');
    const bak2 = ws.openBackupTab('sess-1', 'Local MySQL', 'shop_db');
    expect(bak1).toBe(bak2);

    const cmp1 = ws.openCompareTab('sess-1', 'shop_db');
    const cmp2 = ws.openCompareTab('sess-2', 'shop_staging');
    expect(cmp1).toBe(cmp2);
    expect(ws.activeTab?.kind).toBe('compare');

    const t1 = ws.openTransferTab('sess-1', 'shop_db');
    const t2 = ws.openTransferTab('sess-2', 'other');
    expect(t1).toBe(t2);
    expect(ws.activeTab?.kind).toBe('transfer');
  });

  it('exports and restores SQL workspaces without sessions or results', () => {
    setActivePinia(createPinia());
    const ws = useWorkspaceStore();
    ws.newSqlTab({ title: 'Billing', sql: 'SELECT * FROM invoices;', database: 'shop_db', sessionId: 'secret-session' });

    const json = ws.exportWorkspaceState();
    expect(json).not.toContain('secret-session');
    expect(JSON.parse(json).sqlTabs.some((t: { title: string }) => t.title === 'Billing')).toBe(true);

    setActivePinia(createPinia());
    const fresh = useWorkspaceStore();
    const restored = fresh.restoreWorkspaceState(json, true);
    expect(restored).toBeGreaterThanOrEqual(2);
    expect(fresh.tabs.some((t) => t.title === 'Billing' && t.sqlContent === 'SELECT * FROM invoices;')).toBe(true);
    expect(fresh.restoreWorkspaceState('not json', false)).toBe(0);
  });
});
