import { format as formatSqlLib, type SqlLanguage } from 'sql-formatter';
import type { ColumnMeta, DatabaseEngine } from '@/types/database';

export function engineToFormatterDialect(engine?: DatabaseEngine | null): SqlLanguage {
  switch (engine) {
    case 'mysql':
      return 'mysql';
    case 'mariadb':
      return 'mariadb';
    case 'postgres':
      return 'postgresql';
    case 'sqlite':
      return 'sqlite';
    default:
      return 'sql';
  }
}

export function engineToMonacoLanguage(engine?: DatabaseEngine | null): string {
  switch (engine) {
    case 'mysql':
    case 'mariadb':
      return 'mysql';
    case 'postgres':
      return 'pgsql';
    case 'sqlite':
    default:
      return 'sql';
  }
}

export function formatSql(
  sql: string,
  engine?: DatabaseEngine | null,
  tabWidth = 2,
): string {
  if (!sql.trim()) return sql;
  try {
    return formatSqlLib(sql, {
      language: engineToFormatterDialect(engine),
      tabWidth,
      keywordCase: 'upper',
    });
  } catch {
    return sql;
  }
}

export const SQL_KEYWORDS = [
  'SELECT',
  'FROM',
  'WHERE',
  'JOIN',
  'LEFT JOIN',
  'RIGHT JOIN',
  'INNER JOIN',
  'GROUP BY',
  'ORDER BY',
  'HAVING',
  'LIMIT',
  'OFFSET',
  'INSERT INTO',
  'VALUES',
  'UPDATE',
  'SET',
  'DELETE FROM',
  'CREATE TABLE',
  'ALTER TABLE',
  'DROP TABLE',
  'TRUNCATE TABLE',
  'DISTINCT',
  'UNION ALL',
  'WITH',
  'EXPLAIN',
  'BEGIN',
  'COMMIT',
  'ROLLBACK',
  'COUNT',
  'SUM',
  'AVG',
  'MIN',
  'MAX',
  'COALESCE',
  'NOW',
];

export function formatRowsForClipboard(
  columns: ColumnMeta[],
  rows: unknown[][],
  mode: 'tsv' | 'csv' | 'json' | 'sql',
  tableName = 'query_result',
  quoteChar = '`',
): string {
  if (mode === 'json') {
    const objs = rows.map((row) => {
      const item: Record<string, unknown> = {};
      columns.forEach((col, i) => {
        item[col.name] = row[i] ?? null;
      });
      return item;
    });
    return JSON.stringify(objs, null, 2);
  }

  if (mode === 'sql') {
    const q = (ident: string) => `${quoteChar}${ident.replaceAll(quoteChar, quoteChar + quoteChar)}${quoteChar}`;
    const colList = columns.map((c) => q(c.name)).join(', ');
    return rows
      .map((row) => {
        const vals = row
          .map((v) => {
            if (v === null || v === undefined) return 'NULL';
            if (typeof v === 'number' || typeof v === 'boolean') return String(v);
            const str = typeof v === 'object' ? JSON.stringify(v) : String(v);
            return `'${str.replaceAll("'", "''")}'`;
          })
          .join(', ');
        return `INSERT INTO ${q(tableName)} (${colList}) VALUES (${vals});`;
      })
      .join('\n');
  }

  const sep = mode === 'tsv' ? '\t' : ',';
  const esc = (v: unknown) => {
    if (v === null || v === undefined) return '';
    const s = typeof v === 'object' ? JSON.stringify(v) : String(v);
    if (s.includes(sep) || s.includes('"') || s.includes('\n')) {
      return `"${s.replaceAll('"', '""')}"`;
    }
    return s;
  };

  const lines = [columns.map((c) => esc(c.name)).join(sep)];
  for (const row of rows) {
    lines.push(row.map(esc).join(sep));
  }
  return lines.join('\n');
}

export function formatBytes(bytes?: number | null): string {
  if (bytes === null || bytes === undefined || bytes < 0) return '';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}
