<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue';
import {
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Code2,
  Columns3,
  Copy,
  Download,
  Filter,
  KeyRound,
  Layers,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  Trash2,
  Upload,
  X,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import FilterBuilderBar from '@/components/data-grid/FilterBuilderBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { formatRowsForClipboard } from '@/services/sqlTools';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type {
  DataPage,
  FilterGroup,
  RowMutation,
  SortSpec,
  TableRef,
  WorkspaceTab,
} from '@/types/database';

const props = defineProps<{
  tab: WorkspaceTab;
}>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const workspaceStore = useWorkspaceStore();
const toasts = useToastStore();

const loading = ref(false);
const applyingCrud = ref(false);
const previewingSql = ref(false);
const loadingLabel = ref('Loading table rows…');
const pageData = ref<DataPage | null>(null);
const page = ref(1);
const pageSize = ref(100);
const sort = ref<SortSpec | null>(null);
const quickSearch = ref('');
const showFilterBuilder = ref(false);
const filterGroup = ref<FilterGroup>({ logic: 'AND', rules: [] });
const hiddenColumns = reactive<Record<string, boolean>>({});
const columnsMenuOpen = ref(false);
const columnsMenuRef = ref<HTMLElement | null>(null);
const rowActionsOpen = ref(false);
const rowActionsRef = ref<HTMLElement | null>(null);

const visibleColumnEntries = computed(() => {
  const cols = pageData.value?.columns ?? [];
  return cols
    .map((col, cIdx) => ({ col, cIdx }))
    .filter(({ col }) => !hiddenColumns[col.name]);
});

const hiddenColumnCount = computed(() => {
  const cols = pageData.value?.columns ?? [];
  return cols.filter((c) => hiddenColumns[c.name]).length;
});

function showAllColumns() {
  Object.keys(hiddenColumns).forEach((k) => delete hiddenColumns[k]);
}

function handleColMenuDocClick(e: MouseEvent) {
  if (columnsMenuOpen.value && columnsMenuRef.value && !columnsMenuRef.value.contains(e.target as Node)) {
    columnsMenuOpen.value = false;
  }
  if (rowActionsOpen.value && rowActionsRef.value && !rowActionsRef.value.contains(e.target as Node)) {
    rowActionsOpen.value = false;
  }
}

function handleColMenuKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape') {
    columnsMenuOpen.value = false;
    rowActionsOpen.value = false;
  }
}

onBeforeUnmount(() => {
  document.removeEventListener('click', handleColMenuDocClick);
  document.removeEventListener('keydown', handleColMenuKeydown);
  clearLongPressTimer();
  stopColResize();
});

const columnWidths = reactive<Record<string, number>>({});
let resizingCol: { name: string; startX: number; startWidth: number } | null = null;

function onColResizeMove(e: MouseEvent) {
  if (!resizingCol) return;
  const next = Math.round(resizingCol.startWidth + (e.clientX - resizingCol.startX));
  columnWidths[resizingCol.name] = Math.max(60, Math.min(1400, next));
}

function stopColResize() {
  resizingCol = null;
  window.removeEventListener('mousemove', onColResizeMove);
  window.removeEventListener('mouseup', stopColResize);
}

function startColResize(colName: string, e: MouseEvent) {
  const handle = e.currentTarget as HTMLElement | null;
  const th = handle?.closest('th');
  const startWidth = th ? th.getBoundingClientRect().width : (columnWidths[colName] ?? 160);
  resizingCol = { name: colName, startX: e.clientX, startWidth };
  window.addEventListener('mousemove', onColResizeMove);
  window.addEventListener('mouseup', stopColResize);
}

function resetColWidth(colName: string) {
  delete columnWidths[colName];
}

function colWidthStyle(colName: string): Record<string, string> | undefined {
  const w = columnWidths[colName];
  if (!w) return undefined;
  return { width: `${w}px`, minWidth: `${w}px`, maxWidth: `${w}px` };
}

const vCellFocus = {
  mounted(el: HTMLElement) {
    el.focus();
    if (el instanceof HTMLInputElement && el.type === 'text') {
      el.select();
    }
  },
};

const inlineEditCell = ref<{ rowIdx: number; colIdx: number; draft: string } | null>(null);
let longPressTimer: number | null = null;
let longPressStartPos: { x: number; y: number } | null = null;
let longPressTriggered = false;

// Staged CRUD state
const editedCells = reactive<Record<string, Record<string, unknown>>>({});
const deletedRows = reactive<Record<number, boolean>>({});
const insertedRows = ref<Record<string, unknown>[]>([]);
const selectedRowIdx = ref<number | null>(null);
const checkedRows = reactive<Record<number, boolean>>({});
const lastCheckedRowIdx = ref<number | null>(null);
const bulkDeleteConfirmOpen = ref(false);
const bulkCascadeDelete = ref(false);
const fkCascadeModal = ref<{ message: string; detail?: string | null } | null>(null);

const checkedRowIndices = computed<number[]>(() =>
  Object.keys(checkedRows)
    .map(Number)
    .filter((idx) => checkedRows[idx])
    .sort((a, b) => a - b),
);
const checkedRowCount = computed(() => checkedRowIndices.value.length);
const allPageRowsChecked = computed(() => {
  const len = pageData.value?.rows.length ?? 0;
  return len > 0 && checkedRowCount.value === len;
});
const somePageRowsChecked = computed(() => {
  const len = pageData.value?.rows.length ?? 0;
  return checkedRowCount.value > 0 && checkedRowCount.value < len;
});

function clearCheckedRows() {
  Object.keys(checkedRows).forEach((k) => delete checkedRows[Number(k)]);
  lastCheckedRowIdx.value = null;
}

function toggleCheckAllPageRows(checked: boolean) {
  clearCheckedRows();
  if (!checked || !pageData.value) return;
  for (let i = 0; i < pageData.value.rows.length; i++) {
    checkedRows[i] = true;
  }
}

function toggleCheckRow(rIdx: number, e: MouseEvent) {
  const nextVal = (e.target as HTMLInputElement).checked;
  if (e.shiftKey && lastCheckedRowIdx.value !== null) {
    const start = Math.min(lastCheckedRowIdx.value, rIdx);
    const end = Math.max(lastCheckedRowIdx.value, rIdx);
    for (let i = start; i <= end; i++) {
      checkedRows[i] = nextVal;
    }
  } else {
    checkedRows[rIdx] = nextVal;
  }
  lastCheckedRowIdx.value = rIdx;
}

function requestBulkDelete() {
  if (checkedRowCount.value === 0) return;
  if (!canEditTable()) return;
  bulkCascadeDelete.value = false;
  bulkDeleteConfirmOpen.value = true;
}

async function confirmBulkDelete(executeImmediately: boolean) {
  const cascade = bulkCascadeDelete.value;
  bulkDeleteConfirmOpen.value = false;
  if (checkedRowCount.value === 0) return;
  for (const idx of checkedRowIndices.value) {
    deletedRows[idx] = true;
  }
  clearCheckedRows();
  if (executeImmediately) {
    await applyPendingChanges(cascade);
  } else {
    toasts.push({
      kind: 'info',
      title: 'Baris ditandai untuk dihapus. Klik Apply Changes atau Preview SQL untuk mengeksekusi.',
    });
  }
}

const editingCell = ref<{ rowIdx: number; colIdx: number; draft: string; isNull: boolean } | null>(
  null,
);
const editingRow = ref<{
  rowIdx: number;
  fields: { colIdx: number; name: string; dataType: string; isPk: boolean; draft: string; isNull: boolean }[];
} | null>(null);

const allowUnsafeKeylessEdit = ref(false);
const sqlPreviewModal = ref<{ statements: string[] } | null>(null);

const session = computed(() =>
  connStore.sessions.find((s) => s.sessionId === props.tab.sessionId) ?? connStore.activeSession,
);

const tableRef = computed<TableRef>(() =>
  props.tab.tableRef ?? {
    database: props.tab.database,
    schema: props.tab.schema,
    table: props.tab.title,
  },
);

const totalPages = computed(() => {
  const total = pageData.value?.totalRows ?? 0;
  return Math.max(1, Math.ceil(total / pageSize.value));
});

const pendingMutationsCount = computed(() => {
  return (
    Object.keys(editedCells).length +
    Object.keys(deletedRows).filter((k) => deletedRows[Number(k)]).length +
    insertedRows.value.length
  );
});

function clearPendingChanges() {
  Object.keys(editedCells).forEach((k) => delete editedCells[k]);
  Object.keys(deletedRows).forEach((k) => delete deletedRows[Number(k)]);
  insertedRows.value = [];
  editingCell.value = null;
  inlineEditCell.value = null;
  clearCheckedRows();
}

async function fetchPage() {
  if (!session.value) return;
  loadingLabel.value = `Loading ${tableRef.value.table} (page ${page.value})…`;
  loading.value = true;
  clearPendingChanges();
  try {
    const res = await backendApi.previewTableData(session.value.sessionId, {
      table: tableRef.value,
      page: page.value,
      pageSize: pageSize.value,
      sort: sort.value,
      filter: filterGroup.value.rules.length > 0 ? filterGroup.value : null,
      quickSearch: quickSearch.value.trim() || null,
    });
    pageData.value = res;
    connStore.recordTableColumns(
      session.value.sessionId,
      tableRef.value.table,
      res.columns.map((c) => c.name),
    );
  } catch (e) {
    const err = normalizeAppError(e);
    toasts.push({ kind: 'error', title: err.message, detail: err.detail });
  } finally {
    loading.value = false;
  }
}

onMounted(() => {
  document.addEventListener('click', handleColMenuDocClick);
  document.addEventListener('keydown', handleColMenuKeydown);
  fetchPage();
});

watch(
  () => [props.tab.id, page.value, pageSize.value] as const,
  () => fetchPage(),
);

function toggleSort(colName: string) {
  if (!sort.value || sort.value.column !== colName) {
    sort.value = { column: colName, direction: 'ASC' };
  } else if (sort.value.direction === 'ASC') {
    sort.value = { column: colName, direction: 'DESC' };
  } else {
    sort.value = null;
  }
  fetchPage();
}

function getEffectiveCellValue(rowIdx: number, colIdx: number): unknown {
  const colName = pageData.value?.columns[colIdx]?.name;
  if (colName && editedCells[rowIdx] && colName in editedCells[rowIdx]) {
    return editedCells[rowIdx][colName];
  }
  return pageData.value?.rows[rowIdx]?.[colIdx];
}

function isCellDirty(rowIdx: number, colIdx: number): boolean {
  const colName = pageData.value?.columns[colIdx]?.name;
  return Boolean(colName && editedCells[rowIdx] && colName in editedCells[rowIdx]);
}

function isTextColumnType(dataType: string): boolean {
  const dt = dataType.toUpperCase();
  return (
    dt.includes('CHAR') ||
    dt.includes('TEXT') ||
    dt.includes('CLOB') ||
    dt.includes('STRING')
  );
}

function cellEditorKind(dataType: string): 'date' | 'datetime' | 'time' | 'text' {
  const dt = dataType.toUpperCase();
  if (dt.includes('DATETIME') || dt.includes('TIMESTAMP')) return 'datetime';
  if (dt === 'DATE' || dt.startsWith('DATE(')) return 'date';
  if (dt === 'TIME' || dt.startsWith('TIME(') || dt.includes('TIMETZ')) return 'time';
  return 'text';
}

function toDateInputValue(val: unknown): string {
  if (val === null || val === undefined) return '';
  const str = String(val).trim();
  const m = /^(\d{4}-\d{2}-\d{2})/.exec(str);
  return m ? m[1] : str;
}

function toDateTimeInputValue(val: unknown): string {
  if (val === null || val === undefined) return '';
  const str = String(val).trim();
  const m = /^(\d{4}-\d{2}-\d{2})[T ](\d{2}:\d{2}(?::\d{2})?)/.exec(str);
  if (m) {
    const timePart = m[2].length === 5 ? `${m[2]}:00` : m[2];
    return `${m[1]}T${timePart}`;
  }
  const dOnly = /^(\d{4}-\d{2}-\d{2})$/.exec(str);
  return dOnly ? `${dOnly[1]}T00:00:00` : str;
}

function toTimeInputValue(val: unknown): string {
  if (val === null || val === undefined) return '';
  const str = String(val).trim();
  const m = /(\d{2}:\d{2}(?::\d{2})?)/.exec(str);
  return m ? m[1] : str;
}

function parseDraftValue(draft: string, isNull: boolean, dataType: string): unknown {
  if (isNull) return null;
  const dt = dataType.toUpperCase();
  const kind = cellEditorKind(dataType);
  if (!isTextColumnType(dataType) && draft.trim() === '') {
    return null;
  }
  if (kind === 'datetime') {
    return draft.replace('T', ' ');
  }
  if (
    (dt.includes('INT') || dt.includes('NUMERIC') || dt.includes('DECIMAL') || dt.includes('FLOAT') || dt.includes('DOUBLE') || dt.includes('REAL')) &&
    draft.trim() !== '' &&
    !Number.isNaN(Number(draft))
  ) {
    return Number(draft);
  }
  if (dt === 'BOOL' || dt === 'BOOLEAN') {
    return draft.toLowerCase() === 'true' || draft === '1';
  }
  return draft;
}

function formatForInput(val: unknown): string {
  if (val === null || val === undefined) return '';
  return typeof val === 'object' ? JSON.stringify(val, null, 2) : String(val);
}

function canEditTable(): boolean {
  if (session.value?.server.readOnly) {
    toasts.push({ kind: 'warning', title: 'Connection is in Read-Only mode' });
    return false;
  }
  if (!pageData.value?.hasUniqueKey && !allowUnsafeKeylessEdit.value) {
    toasts.push({
      kind: 'warning',
      title: 'Table has no Primary / Unique Key',
      suggestion: 'Enable "Unlock keyless editing" banner if you want to edit using full-row predicates.',
    });
    return false;
  }
  return true;
}

function clearLongPressTimer() {
  if (longPressTimer !== null) {
    window.clearTimeout(longPressTimer);
    longPressTimer = null;
  }
  longPressStartPos = null;
}

function onCellMouseDown(rIdx: number, cIdx: number, e: MouseEvent) {
  if (e.button !== 0) return;
  if (inlineEditCell.value?.rowIdx === rIdx && inlineEditCell.value?.colIdx === cIdx) {
    return;
  }
  longPressTriggered = false;
  clearLongPressTimer();
  longPressStartPos = { x: e.clientX, y: e.clientY };
  longPressTimer = window.setTimeout(() => {
    longPressTimer = null;
    longPressTriggered = true;
    startCellModalEdit(rIdx, cIdx);
  }, 450);
}

function onCellMouseMove(e: MouseEvent) {
  if (!longPressStartPos || longPressTimer === null) return;
  const dx = e.clientX - longPressStartPos.x;
  const dy = e.clientY - longPressStartPos.y;
  if (dx * dx + dy * dy > 36) {
    clearLongPressTimer();
  }
}

function onCellMouseUp() {
  clearLongPressTimer();
}

function startCellModalEdit(rowIdx: number, colIdx: number) {
  if (!canEditTable()) return;
  inlineEditCell.value = null;
  const current = getEffectiveCellValue(rowIdx, colIdx);
  editingCell.value = {
    rowIdx,
    colIdx,
    draft: formatForInput(current),
    isNull: current === null || current === undefined,
  };
}

function startInlineCellEdit(rowIdx: number, colIdx: number) {
  clearLongPressTimer();
  if (longPressTriggered) {
    longPressTriggered = false;
    return;
  }
  if (!canEditTable() || !pageData.value) return;
  const col = pageData.value.columns[colIdx];
  const current = getEffectiveCellValue(rowIdx, colIdx);
  const kind = cellEditorKind(col?.dataType ?? '');
  const draft =
    kind === 'date'
      ? toDateInputValue(current)
      : kind === 'datetime'
        ? toDateTimeInputValue(current)
        : kind === 'time'
          ? toTimeInputValue(current)
          : formatForInput(current);
  inlineEditCell.value = { rowIdx, colIdx, draft };
}

function applyCellValue(rowIdx: number, colIdx: number, parsed: unknown) {
  if (!pageData.value) return;
  const col = pageData.value.columns[colIdx];
  const orig = pageData.value.rows[rowIdx][colIdx];
  if (parsed === orig) {
    if (editedCells[rowIdx]) {
      delete editedCells[rowIdx][col.name];
      if (Object.keys(editedCells[rowIdx]).length === 0) delete editedCells[rowIdx];
    }
  } else {
    if (!editedCells[rowIdx]) editedCells[rowIdx] = {};
    editedCells[rowIdx][col.name] = parsed;
  }
}

function commitInlineCellEdit() {
  if (!inlineEditCell.value || !pageData.value) return;
  const { rowIdx, colIdx, draft } = inlineEditCell.value;
  const col = pageData.value.columns[colIdx];
  const parsed = parseDraftValue(draft, false, col.dataType);
  applyCellValue(rowIdx, colIdx, parsed);
  inlineEditCell.value = null;
  if (pendingMutationsCount.value > 0) {
    void applyPendingChanges();
  }
}

function setInlineCellNull() {
  if (!inlineEditCell.value || !pageData.value) return;
  const { rowIdx, colIdx } = inlineEditCell.value;
  applyCellValue(rowIdx, colIdx, null);
  inlineEditCell.value = null;
  if (pendingMutationsCount.value > 0) {
    void applyPendingChanges();
  }
}

function resetInlineCell() {
  if (!inlineEditCell.value || !pageData.value) return;
  const { rowIdx, colIdx } = inlineEditCell.value;
  const col = pageData.value.columns[colIdx];
  if (editedCells[rowIdx]) {
    delete editedCells[rowIdx][col.name];
    if (Object.keys(editedCells[rowIdx]).length === 0) {
      delete editedCells[rowIdx];
    }
  }
  inlineEditCell.value = null;
}

function cancelInlineCellEdit() {
  inlineEditCell.value = null;
}

function commitCellEdit(saveImmediately = false) {
  if (!editingCell.value || !pageData.value) return;
  const { rowIdx, colIdx, draft, isNull } = editingCell.value;
  const col = pageData.value.columns[colIdx];
  const parsed = parseDraftValue(draft, isNull, col.dataType);
  applyCellValue(rowIdx, colIdx, parsed);
  editingCell.value = null;
  if (saveImmediately && pendingMutationsCount.value > 0) {
    void applyPendingChanges();
  }
}

function startRowEdit(rowIdx: number) {
  if (!pageData.value || !canEditTable()) return;
  selectedRowIdx.value = rowIdx;
  const fields = pageData.value.columns.map((col, colIdx) => {
    const current = getEffectiveCellValue(rowIdx, colIdx);
    return {
      colIdx,
      name: col.name,
      dataType: col.dataType,
      isPk: pageData.value!.primaryKeys.includes(col.name),
      draft: formatForInput(current),
      isNull: current === null || current === undefined,
    };
  });
  editingRow.value = { rowIdx, fields };
}

function commitRowEdit(saveImmediately = false) {
  if (!editingRow.value || !pageData.value) return;
  const { rowIdx, fields } = editingRow.value;
  for (const f of fields) {
    const orig = pageData.value.rows[rowIdx][f.colIdx];
    const parsed = parseDraftValue(f.draft, f.isNull, f.dataType);
    if (parsed === orig) {
      if (editedCells[rowIdx]) {
        delete editedCells[rowIdx][f.name];
        if (Object.keys(editedCells[rowIdx]).length === 0) delete editedCells[rowIdx];
      }
    } else {
      if (!editedCells[rowIdx]) editedCells[rowIdx] = {};
      editedCells[rowIdx][f.name] = parsed;
    }
  }
  editingRow.value = null;
  if (saveImmediately && pendingMutationsCount.value > 0) {
    void applyPendingChanges();
  }
}

function addInsertedRow() {
  if (!pageData.value) return;
  if (session.value?.server.readOnly) {
    toasts.push({ kind: 'warning', title: 'Connection is in Read-Only mode' });
    return;
  }
  const blank: Record<string, unknown> = {};
  pageData.value.columns.forEach((c) => {
    blank[c.name] = null;
  });
  insertedRows.value.push(blank);
}

function toggleDeleteSelectedRow() {
  if (selectedRowIdx.value === null) return;
  const idx = selectedRowIdx.value;
  deletedRows[idx] = !deletedRows[idx];
}

function extractRowKeys(rowIdx: number): Record<string, unknown> {
  const keys: Record<string, unknown> = {};
  if (!pageData.value) return keys;
  const pkCols =
    pageData.value.primaryKeys.length > 0
      ? pageData.value.primaryKeys
      : pageData.value.columns.map((c) => c.name);

  pkCols.forEach((pk) => {
    const cIdx = pageData.value!.columns.findIndex((c) => c.name === pk);
    if (cIdx !== -1) {
      keys[pk] = pageData.value!.rows[rowIdx][cIdx];
    }
  });
  return keys;
}

function buildMutations(): RowMutation[] {
  const mutations: RowMutation[] = [];

  // Inserts
  for (const ins of insertedRows.value) {
    const nonNullEntries = Object.fromEntries(
      Object.entries(ins).filter(([, v]) => v !== null && v !== ''),
    );
    if (Object.keys(nonNullEntries).length > 0) {
      mutations.push({ kind: 'insert', values: nonNullEntries });
    }
  }

  // Updates
  for (const [rKey, changes] of Object.entries(editedCells)) {
    const rIdx = Number(rKey);
    if (deletedRows[rIdx]) continue;
    mutations.push({
      kind: 'update',
      keys: extractRowKeys(rIdx),
      changes,
    });
  }

  // Deletes
  for (const [rKey, isDel] of Object.entries(deletedRows)) {
    if (!isDel) continue;
    mutations.push({
      kind: 'delete',
      keys: extractRowKeys(Number(rKey)),
    });
  }

  return mutations;
}

async function previewPendingSql() {
  if (!session.value) return;
  previewingSql.value = true;
  try {
    const statements = await backendApi.generateTableCrudSql(session.value.sessionId, {
      table: tableRef.value,
      mutations: buildMutations(),
      allowUnsafeWithoutPk: allowUnsafeKeylessEdit.value,
    });
    sqlPreviewModal.value = { statements };
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    previewingSql.value = false;
  }
}

function isForeignKeyViolation(err: { message: string; detail?: string | null }): boolean {
  const hay = `${err.message} ${err.detail ?? ''}`.toLowerCase();
  return (
    hay.includes('violates foreign key') ||
    hay.includes('foreign key constraint') ||
    hay.includes('reference constraint') ||
    hay.includes('1451') ||
    hay.includes('23503')
  );
}

async function applyPendingChanges(cascadeDelete = false) {
  if (!session.value) return;
  applyingCrud.value = true;
  fkCascadeModal.value = null;
  try {
    const mutations = buildMutations();
    if (mutations.length === 0) return;
    await backendApi.applyTableCrud(session.value.sessionId, {
      table: tableRef.value,
      mutations,
      allowUnsafeWithoutPk: allowUnsafeKeylessEdit.value,
      cascadeDelete,
    });
    sqlPreviewModal.value = null;
    toasts.push({
      kind: 'success',
      title: cascadeDelete
        ? `Berhasil menghapus ${mutations.length} baris beserta data terkait (Cascade) pada ${tableRef.value.table}`
        : `Applied ${mutations.length} row change(s) to ${tableRef.value.table}`,
    });
    await fetchPage();
  } catch (e) {
    const err = normalizeAppError(e);
    const hasDeletes = buildMutations().some((m) => m.kind === 'delete');
    if (!cascadeDelete && hasDeletes && isForeignKeyViolation(err)) {
      fkCascadeModal.value = { message: err.message, detail: err.detail };
    } else {
      toasts.push({ kind: 'error', title: err.message, detail: err.detail });
    }
  } finally {
    applyingCrud.value = false;
  }
}

function copySelectedRowAs(format: 'sql' | 'json' | 'csv') {
  if (!pageData.value) return;
  const targetIndices =
    checkedRowCount.value > 0
      ? checkedRowIndices.value
      : selectedRowIdx.value !== null
        ? [selectedRowIdx.value]
        : [];
  if (targetIndices.length === 0) return;
  const quote = session.value?.capabilities.identifierQuote ?? '`';
  const rows = targetIndices.map((i) => pageData.value!.rows[i]);
  const text = formatRowsForClipboard(
    pageData.value.columns,
    rows,
    format,
    tableRef.value.table,
    quote,
  );
  navigator.clipboard.writeText(text);
  toasts.push({
    kind: 'info',
    title: `Copied ${rows.length} row(s) as ${format === 'sql' ? 'SQL INSERT' : format.toUpperCase()}`,
  });
}

function copyCellValue(rIdx: number, cIdx: number) {
  const val = getEffectiveCellValue(rIdx, cIdx);
  const text =
    val === null || val === undefined
      ? 'NULL'
      : typeof val === 'object'
        ? JSON.stringify(val)
        : String(val);
  navigator.clipboard.writeText(text);
  toasts.push({ kind: 'info', title: 'Copied cell value' });
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-950 text-xs">
    <!-- Data Browser Toolbar -->
    <div class="px-3 py-2 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between gap-2 select-none">
      <div class="flex items-center gap-1.5">
        <button
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1"
          @click="fetchPage"
        >
          <RefreshCw class="w-3.5 h-3.5" :class="loading ? 'animate-spin' : ''" />
          Refresh
        </button>

        <button
          type="button"
          class="px-2.5 py-1.5 rounded-md border transition inline-flex items-center gap-1"
          :class="
            showFilterBuilder || filterGroup.rules.length > 0
              ? 'border-blue-500 bg-blue-500/10 text-blue-600 dark:text-blue-400'
              : 'border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800'
          "
          @click="showFilterBuilder = !showFilterBuilder"
        >
          <Filter class="w-3.5 h-3.5" />
          Filter
          <span v-if="filterGroup.rules.length" class="font-bold">({{ filterGroup.rules.length }})</span>
        </button>

        <div class="relative">
          <Search class="w-3.5 h-3.5 text-slate-400 absolute left-2.5 top-2" />
          <input
            v-model="quickSearch"
            type="text"
            placeholder="Quick search rows..."
            class="pl-8 pr-7 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 w-48 focus:outline-none focus:border-blue-500"
            @keyup.enter="page = 1; fetchPage()"
          />
          <button
            v-if="quickSearch"
            type="button"
            title="Clear search"
            class="absolute right-1.5 top-1.5 p-0.5 rounded text-slate-400 hover:text-slate-600 dark:hover:text-slate-200"
            @click="quickSearch = ''; page = 1; fetchPage()"
          >
            <X class="w-3.5 h-3.5" />
          </button>
        </div>

        <!-- Column Visibility Picker -->
        <div v-if="pageData && pageData.columns.length > 0" ref="columnsMenuRef" class="relative">
          <button
            type="button"
            class="px-2.5 py-1.5 rounded-md border transition inline-flex items-center gap-1"
            :class="
              hiddenColumnCount > 0
                ? 'border-blue-500 bg-blue-500/10 text-blue-600 dark:text-blue-400'
                : 'border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800'
            "
            title="Show / Hide Columns"
            @click.stop="columnsMenuOpen = !columnsMenuOpen"
          >
            <Columns3 class="w-3.5 h-3.5" />
            Columns
            <span v-if="hiddenColumnCount > 0" class="font-bold">
              ({{ visibleColumnEntries.length }}/{{ pageData.columns.length }})
            </span>
          </button>
          <div
            v-if="columnsMenuOpen"
            class="absolute left-0 mt-1.5 w-56 max-h-72 overflow-y-auto rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl p-2 z-50 space-y-1 text-xs"
            @click.stop
          >
            <div class="flex items-center justify-between pb-1 border-b border-slate-200 dark:border-slate-800 text-[10px]">
              <span class="font-semibold text-slate-400 uppercase">Visible Columns</span>
              <button
                type="button"
                class="text-blue-500 hover:underline"
                @click="showAllColumns"
              >
                Show All
              </button>
            </div>
            <label
              v-for="col in pageData.columns"
              :key="col.name"
              class="flex items-center gap-2 px-1.5 py-1 rounded hover:bg-slate-100 dark:hover:bg-slate-800 cursor-pointer font-mono text-[11px]"
            >
              <input
                type="checkbox"
                :checked="!hiddenColumns[col.name]"
                class="rounded"
                @change="hiddenColumns[col.name] = !($event.target as HTMLInputElement).checked"
              />
              <span class="truncate">{{ col.name }}</span>
            </label>
          </div>
        </div>

        <div class="h-4 w-px bg-slate-300 dark:bg-slate-700 mx-1" />

        <!-- Grouped Row Actions Dropdown (Insert, Edit, Delete, Copy INSERT/JSON/CSV) -->
        <div ref="rowActionsRef" class="relative">
          <button
            type="button"
            class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1.5 font-medium"
            title="Row Actions (Insert, Edit, Delete, Copy as INSERT / JSON / CSV)"
            @click.stop="rowActionsOpen = !rowActionsOpen"
          >
            <Pencil class="w-3.5 h-3.5 text-blue-500" />
            <span>Row Actions</span>
            <ChevronDown
              class="w-3 h-3 text-slate-400 transition-transform"
              :class="rowActionsOpen ? 'rotate-180' : ''"
            />
          </button>

          <div
            v-if="rowActionsOpen"
            class="absolute left-0 mt-1.5 w-60 rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl py-1.5 z-50 text-xs"
            @click.stop
          >
            <button
              type="button"
              class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-start gap-2.5"
              @click="rowActionsOpen = false; addInsertedRow()"
            >
              <Plus class="w-3.5 h-3.5 text-emerald-500 shrink-0 mt-0.5" />
              <div class="min-w-0">
                <div class="font-medium leading-tight">Insert Row</div>
                <div class="text-[10px] text-slate-500 dark:text-slate-400 leading-tight mt-0.5">
                  Add a new row to this table
                </div>
              </div>
            </button>

            <button
              type="button"
              :disabled="selectedRowIdx === null"
              class="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent flex items-start gap-2.5"
              @click="rowActionsOpen = false; selectedRowIdx !== null && startRowEdit(selectedRowIdx)"
            >
              <Pencil class="w-3.5 h-3.5 text-blue-500 shrink-0 mt-0.5" />
              <div class="min-w-0">
                <div class="font-medium leading-tight">Edit Row</div>
                <div class="text-[10px] text-slate-500 dark:text-slate-400 leading-tight mt-0.5">
                  Edit all columns of selected row
                </div>
              </div>
            </button>

            <button
              type="button"
              :disabled="selectedRowIdx === null"
              class="w-full px-3 py-2 text-left hover:bg-rose-500/10 text-rose-500 disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent flex items-start gap-2.5"
              @click="rowActionsOpen = false; toggleDeleteSelectedRow()"
            >
              <Trash2 class="w-3.5 h-3.5 shrink-0 mt-0.5" />
              <div class="min-w-0">
                <div class="font-medium leading-tight">Delete Row</div>
                <div class="text-[10px] text-rose-400/80 leading-tight mt-0.5">
                  Mark selected row for deletion
                </div>
              </div>
            </button>

            <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
            <div class="px-3 py-1 text-[10px] font-semibold uppercase tracking-wide text-slate-400">
              Copy Selected Row
            </div>

            <button
              type="button"
              :disabled="selectedRowIdx === null && checkedRowCount === 0"
              class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent flex items-center gap-2"
              @click="rowActionsOpen = false; copySelectedRowAs('sql')"
            >
              <Code2 class="w-3.5 h-3.5 text-indigo-500 shrink-0" />
              <span>Copy as SQL INSERT</span>
            </button>

            <button
              type="button"
              :disabled="selectedRowIdx === null && checkedRowCount === 0"
              class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent flex items-center gap-2"
              @click="rowActionsOpen = false; copySelectedRowAs('json')"
            >
              <Copy class="w-3.5 h-3.5 text-amber-500 shrink-0" />
              <span>Copy as JSON</span>
            </button>

            <button
              type="button"
              :disabled="selectedRowIdx === null && checkedRowCount === 0"
              class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:bg-transparent flex items-center gap-2"
              @click="rowActionsOpen = false; copySelectedRowAs('csv')"
            >
              <Copy class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
              <span>Copy as CSV</span>
            </button>
          </div>
        </div>

        <!-- Bulk Selection Actions -->
        <template v-if="checkedRowCount > 0">
          <div class="h-4 w-px bg-slate-300 dark:bg-slate-700 mx-1" />
          <span class="px-2 py-1 rounded bg-blue-500/15 text-blue-600 dark:text-blue-400 font-semibold">
            {{ checkedRowCount }} dipilih
          </span>
          <button
            type="button"
            class="px-2.5 py-1.5 rounded-md bg-rose-600 hover:bg-rose-500 text-white font-semibold inline-flex items-center gap-1"
            @click="requestBulkDelete"
          >
            <Trash2 class="w-3.5 h-3.5" />
            Hapus Masal ({{ checkedRowCount }})
          </button>
          <button
            type="button"
            title="Batal pilih semua"
            class="p-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 text-slate-500"
            @click="clearCheckedRows"
          >
            <X class="w-3.5 h-3.5" />
          </button>
        </template>
      </div>

      <!-- Right Actions: Pending CRUD + Structure + Export -->
      <div class="flex items-center gap-1.5">
        <template v-if="pendingMutationsCount > 0">
          <span class="px-2 py-1 rounded bg-amber-500/15 text-amber-500 font-semibold">
            {{ pendingMutationsCount }} pending
          </span>
          <button
            type="button"
            :disabled="previewingSql || applyingCrud"
            class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 disabled:opacity-55 inline-flex items-center gap-1"
            @click="previewPendingSql"
          >
            <Loader2 v-if="previewingSql" class="w-3.5 h-3.5 animate-spin text-blue-500" />
            <Code2 v-else class="w-3.5 h-3.5 text-blue-500" />
            Preview SQL
          </button>
          <button
            type="button"
            :disabled="applyingCrud"
            class="px-3 py-1.5 rounded-md bg-emerald-600 hover:bg-emerald-500 disabled:opacity-65 text-white font-semibold inline-flex items-center gap-1"
            @click="applyPendingChanges(false)"
          >
            <Loader2 v-if="applyingCrud" class="w-3.5 h-3.5 animate-spin" />
            <Check v-else class="w-3.5 h-3.5" />
            {{ applyingCrud ? 'Applying…' : 'Apply' }}
          </button>
          <button
            type="button"
            class="px-2 py-1.5 rounded-md border border-slate-300 dark:border-slate-700"
            title="Discard Changes"
            @click="clearPendingChanges"
          >
            <RotateCcw class="w-3.5 h-3.5" />
          </button>
        </template>

        <button
          v-if="session"
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1"
          @click="workspaceStore.openTableStructureTab(session.sessionId, tableRef)"
        >
          <Layers class="w-3.5 h-3.5 text-indigo-400" />
          Structure
        </button>

        <button
          v-if="session"
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1"
          title="Import CSV / XLSX / JSON into this Table"
          @click="workspaceStore.openImportTab(session.sessionId, { tableRef })"
        >
          <Upload class="w-3.5 h-3.5 text-emerald-500" />
          Import
        </button>
        <button
          v-if="session"
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1"
          title="Export CSV / XLSX / JSON / ZIP"
          @click="workspaceStore.openExportTab(session.sessionId, { tableRef })"
        >
          <Download class="w-3.5 h-3.5 text-sky-500" />
          Export
        </button>
      </div>
    </div>

    <!-- Keyless Table Warning Banner (Spec Section 7) -->
    <div
      v-if="pageData && !pageData.hasUniqueKey"
      class="px-3 py-1.5 bg-amber-500/10 border-b border-amber-500/30 text-amber-600 dark:text-amber-300 flex items-center justify-between"
    >
      <span class="inline-flex items-center gap-1.5">
        <AlertTriangle class="w-3.5 h-3.5 shrink-0" />
        This table has no Primary Key or Unique Key. Inline UPDATE/DELETE may match duplicate rows.
      </span>
      <label class="inline-flex items-center gap-1.5 cursor-pointer font-medium">
        <input v-model="allowUnsafeKeylessEdit" type="checkbox" class="rounded" />
        <span>Unlock keyless editing</span>
      </label>
    </div>

    <!-- Visual Filter Builder -->
    <FilterBuilderBar
      v-if="showFilterBuilder && session && pageData"
      v-model="filterGroup"
      :session-id="session.sessionId"
      :columns="pageData.columns"
      @apply="page = 1; fetchPage()"
      @reset="filterGroup = { logic: 'AND', rules: [] }; page = 1; fetchPage()"
    />

    <IndeterminateBar :active="loading || applyingCrud" />

    <!-- Data Grid -->
    <div class="flex-1 min-h-0 overflow-auto relative">
      <!-- Prominent Loading / Refreshing / Saving Overlay -->
      <div
        v-if="loading || applyingCrud"
        class="sticky top-0 left-0 right-0 z-20 w-full h-full min-h-[240px] bg-white/75 dark:bg-surface-950/75 backdrop-blur-xs flex flex-col items-center justify-center gap-2.5 pointer-events-auto"
      >
        <div class="px-4 py-3 rounded-xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-lg flex items-center gap-3">
          <Loader2 class="w-5 h-5 animate-spin text-blue-500 shrink-0" />
          <div class="text-left">
            <div class="font-semibold text-slate-800 dark:text-slate-100">
              {{ applyingCrud ? 'Applying row changes to database…' : loadingLabel }}
            </div>
            <div v-if="activityStore.primaryElapsedLabel" class="text-[11px] font-mono text-blue-500">
              Elapsed: {{ activityStore.primaryElapsedLabel }}
            </div>
          </div>
        </div>
      </div>

      <table v-if="pageData" class="min-w-full w-max border-collapse text-left font-mono text-[11px]">
        <thead class="sticky top-0 z-10 bg-slate-100 dark:bg-surface-850 border-b border-slate-200 dark:border-slate-700 select-none">
          <tr>
            <th class="px-2 py-1.5 w-8 text-center border-r border-slate-200 dark:border-slate-800">
              <input
                type="checkbox"
                class="rounded cursor-pointer accent-blue-500"
                title="Pilih semua baris di halaman ini"
                :checked="allPageRowsChecked"
                :indeterminate="somePageRowsChecked"
                @change="toggleCheckAllPageRows(($event.target as HTMLInputElement).checked)"
              />
            </th>
            <th class="px-2.5 py-1.5 w-10 text-slate-400 font-normal border-r border-slate-200 dark:border-slate-800">#</th>
            <th
              v-for="{ col } in visibleColumnEntries"
              :key="col.name"
              :style="colWidthStyle(col.name)"
              class="relative px-3 py-1.5 border-r border-slate-200 dark:border-slate-800 cursor-pointer hover:bg-slate-200/70 dark:hover:bg-slate-800 whitespace-nowrap"
              @click="toggleSort(col.name)"
            >
              <div class="flex items-center justify-between gap-2">
                <span class="inline-flex items-center gap-1 font-semibold text-slate-700 dark:text-slate-200 truncate">
                  <KeyRound
                    v-if="pageData.primaryKeys.includes(col.name)"
                    class="w-3 h-3 text-amber-400 shrink-0"
                  />
                  {{ col.name }}
                </span>
                <ArrowUp
                  v-if="sort?.column === col.name && sort.direction === 'ASC'"
                  class="w-3 h-3 text-blue-500 shrink-0"
                />
                <ArrowDown
                  v-else-if="sort?.column === col.name && sort.direction === 'DESC'"
                  class="w-3 h-3 text-blue-500 shrink-0"
                />
              </div>
              <div class="text-[9px] font-normal text-slate-400 truncate">{{ col.dataType }}</div>
              <div
                class="absolute top-0 right-0 bottom-0 w-2 -mr-1 cursor-col-resize hover:bg-blue-500/60 active:bg-blue-500 z-10 transition-colors"
                title="Geser untuk ubah lebar kolom · Double-click untuk reset"
                @click.stop
                @mousedown.stop.prevent="startColResize(col.name, $event)"
                @dblclick.stop="resetColWidth(col.name)"
              />
            </th>
          </tr>
        </thead>

        <tbody>
          <!-- New Inserted Rows -->
          <tr
            v-for="(newRow, insIdx) in insertedRows"
            :key="`ins-${insIdx}`"
            class="bg-emerald-500/10 border-b border-emerald-500/30"
          >
            <td class="px-2 py-1 text-center border-r border-emerald-500/20" />
            <td class="px-2.5 py-1 text-emerald-500 font-bold border-r border-emerald-500/20">+</td>
            <td
              v-for="{ col } in visibleColumnEntries"
              :key="col.name"
              class="px-2 py-1 border-r border-emerald-500/20"
            >
              <input
                v-model="newRow[col.name]"
                type="text"
                placeholder="NULL / default"
                class="w-full bg-white dark:bg-surface-900 rounded border border-emerald-500/40 px-1.5 py-0.5 focus:outline-none"
              />
            </td>
          </tr>

          <!-- Existing Page Rows -->
          <tr
            v-for="(_row, rIdx) in pageData.rows"
            :key="rIdx"
            class="group border-b border-slate-100 dark:border-slate-800/70 transition-colors"
            :class="[
              deletedRows[rIdx]
                ? 'bg-rose-500/15 line-through opacity-60'
                : checkedRows[rIdx]
                ? 'bg-blue-500/10'
                : selectedRowIdx === rIdx
                ? 'bg-blue-500/15'
                : 'hover:bg-slate-50 dark:hover:bg-surface-900/60',
            ]"
            @click="selectedRowIdx = rIdx"
          >
            <td
              class="px-2 py-1 text-center border-r border-slate-100 dark:border-slate-800/70"
              @click.stop
            >
              <input
                type="checkbox"
                class="rounded cursor-pointer accent-blue-500"
                title="Pilih baris (Shift+Klik untuk pilih rentang)"
                :checked="Boolean(checkedRows[rIdx])"
                @click="toggleCheckRow(rIdx, $event)"
              />
            </td>
            <td class="px-2 py-1 text-slate-400 border-r border-slate-100 dark:border-slate-800/70 whitespace-nowrap">
              <div class="flex items-center justify-between gap-1.5">
                <span>{{ (page - 1) * pageSize + rIdx + 1 }}</span>
                <button
                  type="button"
                  title="Edit Row"
                  class="opacity-0 group-hover:opacity-100 p-0.5 rounded hover:bg-blue-500/20 text-blue-500 transition"
                  :class="selectedRowIdx === rIdx ? '!opacity-100' : ''"
                  @click.stop="startRowEdit(rIdx)"
                >
                  <Pencil class="w-3 h-3" />
                </button>
              </div>
            </td>
            <td
              v-for="{ col, cIdx } in visibleColumnEntries"
              :key="cIdx"
              :style="colWidthStyle(col.name)"
              class="px-3 py-1 border-r border-slate-100 dark:border-slate-800/70 truncate cursor-pointer"
              :class="[
                columnWidths[col.name] ? '' : 'max-w-xs',
                inlineEditCell?.rowIdx === rIdx && inlineEditCell?.colIdx === cIdx
                  ? 'p-0.5 bg-blue-500/10'
                  : isCellDirty(rIdx, cIdx)
                    ? 'bg-amber-500/20 font-semibold'
                    : '',
              ]"
              title="Double-click untuk edit langsung · Tekan lama (hold) untuk popup modal · Klik kanan untuk copy"
              @mousedown="onCellMouseDown(rIdx, cIdx, $event)"
              @mousemove="onCellMouseMove"
              @mouseup="onCellMouseUp"
              @mouseleave="onCellMouseUp"
              @dblclick="startInlineCellEdit(rIdx, cIdx)"
              @contextmenu.prevent.stop="copyCellValue(rIdx, cIdx)"
            >
              <div
                v-if="inlineEditCell?.rowIdx === rIdx && inlineEditCell?.colIdx === cIdx"
                class="flex items-center gap-1 min-w-[120px]"
                @click.stop
                @dblclick.stop
                @mousedown.stop
              >
                <input
                  v-if="cellEditorKind(col.dataType) === 'date'"
                  v-model="inlineEditCell.draft"
                  v-cell-focus
                  type="date"
                  class="w-full rounded border border-blue-500 bg-white dark:bg-surface-900 px-1.5 py-0.5 text-[11px] font-mono focus:outline-none"
                  @keydown.enter.prevent="commitInlineCellEdit"
                  @keydown.esc.prevent="cancelInlineCellEdit"
                  @blur="commitInlineCellEdit"
                />
                <input
                  v-else-if="cellEditorKind(col.dataType) === 'datetime'"
                  v-model="inlineEditCell.draft"
                  v-cell-focus
                  type="datetime-local"
                  step="1"
                  class="w-full rounded border border-blue-500 bg-white dark:bg-surface-900 px-1.5 py-0.5 text-[11px] font-mono focus:outline-none"
                  @keydown.enter.prevent="commitInlineCellEdit"
                  @keydown.esc.prevent="cancelInlineCellEdit"
                  @blur="commitInlineCellEdit"
                />
                <input
                  v-else-if="cellEditorKind(col.dataType) === 'time'"
                  v-model="inlineEditCell.draft"
                  v-cell-focus
                  type="time"
                  step="1"
                  class="w-full rounded border border-blue-500 bg-white dark:bg-surface-900 px-1.5 py-0.5 text-[11px] font-mono focus:outline-none"
                  @keydown.enter.prevent="commitInlineCellEdit"
                  @keydown.esc.prevent="cancelInlineCellEdit"
                  @blur="commitInlineCellEdit"
                />
                <input
                  v-else
                  v-model="inlineEditCell.draft"
                  v-cell-focus
                  type="text"
                  class="w-full rounded border border-blue-500 bg-white dark:bg-surface-900 px-1.5 py-0.5 text-[11px] font-mono focus:outline-none"
                  @keydown.enter.prevent="commitInlineCellEdit"
                  @keydown.esc.prevent="cancelInlineCellEdit"
                  @blur="commitInlineCellEdit"
                />
                <button
                  v-if="isTextColumnType(col.dataType)"
                  type="button"
                  title="Set nilai NULL"
                  class="px-1.5 py-0.5 rounded bg-slate-200 dark:bg-slate-700 hover:bg-rose-500/20 hover:text-rose-500 text-[9px] font-bold shrink-0"
                  @mousedown.prevent
                  @click.stop="setInlineCellNull"
                >
                  NULL
                </button>
                <button
                  type="button"
                  title="Reset ke nilai awal"
                  class="p-1 rounded bg-slate-200 dark:bg-slate-700 hover:bg-amber-500/20 hover:text-amber-500 shrink-0"
                  @mousedown.prevent
                  @click.stop="resetInlineCell"
                >
                  <RotateCcw class="w-3 h-3" />
                </button>
              </div>
              <template v-else>
                <span
                  v-if="getEffectiveCellValue(rIdx, cIdx) === null || getEffectiveCellValue(rIdx, cIdx) === undefined"
                  class="px-1.5 py-0.2 rounded bg-slate-200/70 dark:bg-slate-800 text-slate-400 italic text-[10px]"
                >NULL</span>
                <span v-else>
                  {{
                    typeof getEffectiveCellValue(rIdx, cIdx) === 'object'
                      ? JSON.stringify(getEffectiveCellValue(rIdx, cIdx))
                      : String(getEffectiveCellValue(rIdx, cIdx))
                  }}
                </span>
              </template>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <!-- Pagination Footer -->
    <div
      v-if="pageData"
      class="px-3 py-1.5 border-t border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between text-[11px] text-slate-500 select-none"
    >
      <div class="flex items-center gap-3">
        <span>Total rows: <strong>{{ pageData.totalRows ?? pageData.rows.length }}</strong></span>
        <span>Fetched in {{ pageData.durationMs }} ms</span>
        <span class="font-mono truncate max-w-md opacity-75">{{ pageData.executedSql }}</span>
      </div>

      <div class="flex items-center gap-2">
        <select
          v-model.number="pageSize"
          class="rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-0.5"
        >
          <option :value="50">50 / page</option>
          <option :value="100">100 / page</option>
          <option :value="250">250 / page</option>
          <option :value="500">500 / page</option>
        </select>

        <button
          type="button"
          :disabled="page <= 1"
          class="p-1 rounded border border-slate-300 dark:border-slate-700 disabled:opacity-40"
          @click="page--"
        >
          <ChevronLeft class="w-3.5 h-3.5" />
        </button>
        <span>Page {{ page }} / {{ totalPages }}</span>
        <button
          type="button"
          :disabled="page >= totalPages"
          class="p-1 rounded border border-slate-300 dark:border-slate-700 disabled:opacity-40"
          @click="page++"
        >
          <ChevronRight class="w-3.5 h-3.5" />
        </button>
      </div>
    </div>

    <!-- Edit Cell Popup Modal -->
    <div
      v-if="editingCell && pageData"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 backdrop-blur-xs p-4"
      @click="editingCell = null"
    >
      <div
        class="w-full max-w-lg rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl overflow-hidden"
        @click.stop
      >
        <div class="flex items-center justify-between px-5 py-3 border-b border-slate-200 dark:border-slate-800">
          <div class="flex items-center gap-2 min-w-0">
            <Pencil class="w-4 h-4 text-blue-500 shrink-0" />
            <h3 class="text-sm font-semibold truncate">
              Edit Cell: <span class="font-mono text-blue-600 dark:text-blue-400">{{ pageData.columns[editingCell.colIdx]?.name }}</span>
            </h3>
            <span class="px-1.5 py-0.5 rounded bg-slate-200/70 dark:bg-slate-800 font-mono text-[10px] text-slate-500 shrink-0">
              {{ pageData.columns[editingCell.colIdx]?.dataType }}
            </span>
          </div>
          <button
            type="button"
            class="p-1 rounded-lg hover:bg-slate-100 dark:hover:bg-slate-800 text-slate-400"
            @click="editingCell = null"
          >
            <X class="w-4 h-4" />
          </button>
        </div>

        <div class="p-5 space-y-3">
          <div class="flex items-center justify-between text-[11px] text-slate-400">
            <span>Row #{{ (page - 1) * pageSize + editingCell.rowIdx + 1 }}</span>
            <label class="inline-flex items-center gap-1.5 cursor-pointer text-slate-600 dark:text-slate-300 font-medium">
              <input v-model="editingCell.isNull" type="checkbox" class="rounded" />
              Set value to NULL
            </label>
          </div>

          <textarea
            v-model="editingCell.draft"
            :disabled="editingCell.isNull"
            rows="6"
            autofocus
            placeholder="Enter cell value..."
            class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono text-xs focus:outline-none focus:border-blue-500 disabled:opacity-40 resize-y"
            @keydown.ctrl.enter.prevent="commitCellEdit(false)"
            @keydown.esc.prevent="editingCell = null"
          />
          <div class="text-[10px] text-slate-400 flex items-center justify-between">
            <span>Tip: Press <kbd class="font-mono px-1 rounded bg-slate-200 dark:bg-slate-800">Ctrl+Enter</kbd> to apply</span>
            <span v-if="!editingCell.isNull">{{ editingCell.draft.length }} chars</span>
          </div>
        </div>

        <div class="px-5 py-3 border-t border-slate-200 dark:border-slate-800 flex items-center justify-end gap-2">
          <button
            type="button"
            class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800"
            @click="editingCell = null"
          >
            Cancel
          </button>
          <button
            type="button"
            class="px-3.5 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 text-white font-semibold"
            @click="commitCellEdit(false)"
          >
            Apply to Grid
          </button>
          <button
            type="button"
            class="px-3.5 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 text-white font-semibold inline-flex items-center gap-1"
            @click="commitCellEdit(true)"
          >
            <Check class="w-3.5 h-3.5" />
            Save Now
          </button>
        </div>
      </div>
    </div>

    <!-- Edit Row Popup Modal -->
    <div
      v-if="editingRow && pageData"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 backdrop-blur-xs p-4"
      @click="editingRow = null"
    >
      <div
        class="w-full max-w-2xl max-h-[85vh] rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl flex flex-col overflow-hidden"
        @click.stop
      >
        <div class="flex items-center justify-between px-5 py-3 border-b border-slate-200 dark:border-slate-800 shrink-0">
          <div class="flex items-center gap-2">
            <Pencil class="w-4 h-4 text-blue-500" />
            <h3 class="text-sm font-semibold">
              Edit Row #{{ (page - 1) * pageSize + editingRow.rowIdx + 1 }}
            </h3>
            <span class="text-[11px] text-slate-400">
              ({{ editingRow.fields.length }} columns)
            </span>
          </div>
          <button
            type="button"
            class="p-1 rounded-lg hover:bg-slate-100 dark:hover:bg-slate-800 text-slate-400"
            @click="editingRow = null"
          >
            <X class="w-4 h-4" />
          </button>
        </div>

        <div class="flex-1 overflow-y-auto p-5 space-y-3">
          <div
            v-for="field in editingRow.fields"
            :key="field.name"
            class="space-y-1"
          >
            <div class="flex items-center justify-between gap-2">
              <label class="inline-flex items-center gap-1.5 font-mono text-xs font-semibold text-slate-700 dark:text-slate-200">
                <KeyRound v-if="field.isPk" class="w-3 h-3 text-amber-400 shrink-0" />
                <span>{{ field.name }}</span>
                <span class="px-1.5 py-0.2 rounded bg-slate-200/70 dark:bg-slate-800 text-[10px] font-normal text-slate-500">
                  {{ field.dataType }}
                </span>
              </label>
              <label class="inline-flex items-center gap-1 text-[11px] text-slate-500 cursor-pointer shrink-0">
                <input v-model="field.isNull" type="checkbox" class="rounded" />
                NULL
              </label>
            </div>
            <textarea
              v-if="field.draft.length > 80 || field.draft.includes('\n') || /text|json|clob/i.test(field.dataType)"
              v-model="field.draft"
              :disabled="field.isNull"
              rows="3"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono text-xs focus:outline-none focus:border-blue-500 disabled:opacity-40 resize-y"
            />
            <input
              v-else
              v-model="field.draft"
              :disabled="field.isNull"
              type="text"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono text-xs focus:outline-none focus:border-blue-500 disabled:opacity-40"
            />
          </div>
        </div>

        <div class="px-5 py-3 border-t border-slate-200 dark:border-slate-800 flex items-center justify-end gap-2 shrink-0">
          <button
            type="button"
            class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800"
            @click="editingRow = null"
          >
            Cancel
          </button>
          <button
            type="button"
            class="px-3.5 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 text-white font-semibold"
            @click="commitRowEdit(false)"
          >
            Apply to Grid
          </button>
          <button
            type="button"
            class="px-3.5 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 text-white font-semibold inline-flex items-center gap-1"
            @click="commitRowEdit(true)"
          >
            <Check class="w-3.5 h-3.5" />
            Save Now
          </button>
        </div>
      </div>
    </div>

    <!-- Bulk Delete Confirmation Modal -->
    <div
      v-if="bulkDeleteConfirmOpen"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 backdrop-blur-xs p-4"
    >
      <div class="w-full max-w-md rounded-xl border border-rose-500/40 bg-white dark:bg-surface-900 p-5 space-y-4 shadow-2xl">
        <div class="flex items-start gap-3">
          <div class="p-2 rounded-full bg-rose-500/15 text-rose-500 shrink-0">
            <Trash2 class="w-5 h-5" />
          </div>
          <div class="space-y-1">
            <h3 class="text-sm font-bold text-slate-900 dark:text-white">
              Konfirmasi Hapus Masal ({{ checkedRowCount }} Baris)
            </h3>
            <p class="text-xs text-slate-600 dark:text-slate-300">
              Anda memilih <strong>{{ checkedRowCount }} baris</strong> dari tabel
              <code class="text-rose-500">{{ tableRef.table }}</code>.
              Pilih <strong>Hapus Sekarang</strong> untuk langsung menghapus dari database, atau <strong>Tandai Pending</strong> untuk meninjau SQL terlebih dahulu.
            </p>
            <label class="flex items-start gap-2 pt-2 cursor-pointer text-xs text-amber-600 dark:text-amber-400">
              <input v-model="bulkCascadeDelete" type="checkbox" class="rounded mt-0.5 accent-amber-500" />
              <span>Hapus sekalian data terkait di tabel lain (Cascade Foreign Key)</span>
            </label>
          </div>
        </div>
        <div class="flex items-center justify-end gap-2 pt-1">
          <button
            type="button"
            class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800"
            @click="bulkDeleteConfirmOpen = false"
          >
            Batal
          </button>
          <button
            type="button"
            class="px-3 py-1.5 rounded-lg border border-amber-500/40 text-amber-600 dark:text-amber-400 hover:bg-amber-500/10 font-semibold"
            @click="confirmBulkDelete(false)"
          >
            Tandai Pending
          </button>
          <button
            type="button"
            class="px-4 py-1.5 rounded-lg bg-rose-600 hover:bg-rose-500 text-white font-semibold inline-flex items-center gap-1.5"
            @click="confirmBulkDelete(true)"
          >
            <Trash2 class="w-3.5 h-3.5" />
            Hapus Sekarang
          </button>
        </div>
      </div>
    </div>

    <!-- Foreign Key Cascade Delete Prompt Modal -->
    <div
      v-if="fkCascadeModal"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 backdrop-blur-xs p-4"
    >
      <div class="w-full max-w-lg rounded-xl border border-amber-500/40 bg-white dark:bg-surface-900 p-5 space-y-4 shadow-2xl">
        <div class="flex items-start gap-3">
          <div class="p-2 rounded-full bg-amber-500/15 text-amber-500 shrink-0">
            <AlertTriangle class="w-5 h-5" />
          </div>
          <div class="space-y-1.5 min-w-0">
            <h3 class="text-sm font-bold text-slate-900 dark:text-white">
              Data Masih Direferensikan oleh Tabel Lain (Foreign Key)
            </h3>
            <p class="text-xs text-slate-600 dark:text-slate-300">
              Baris pada tabel <code class="text-amber-500">{{ tableRef.table }}</code> tidak bisa langsung dihapus karena masih digunakan oleh tabel lain.
            </p>
            <div class="p-2.5 rounded-lg bg-rose-500/10 border border-rose-500/30 font-mono text-[11px] text-rose-500 break-words">
              {{ fkCascadeModal.message }}
              <div v-if="fkCascadeModal.detail" class="opacity-80 mt-1">{{ fkCascadeModal.detail }}</div>
            </div>
            <p class="text-xs text-slate-500 dark:text-slate-400">
              Apakah Anda ingin <strong>menghapus sekalian seluruh data terkait</strong> di tabel anak yang mereferensikan baris ini secara otomatis?
            </p>
          </div>
        </div>
        <div class="flex items-center justify-end gap-2 pt-1">
          <button
            type="button"
            class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800"
            @click="fkCascadeModal = null"
          >
            Batal
          </button>
          <button
            type="button"
            :disabled="applyingCrud"
            class="px-4 py-1.5 rounded-lg bg-rose-600 hover:bg-rose-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1.5"
            @click="applyPendingChanges(true)"
          >
            <Trash2 class="w-3.5 h-3.5" />
            Hapus Sekalian Data Terkait (Cascade)
          </button>
        </div>
      </div>
    </div>

    <!-- CRUD SQL Preview Modal -->
    <div
      v-if="sqlPreviewModal"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 backdrop-blur-xs p-4"
    >
      <div class="w-full max-w-2xl rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 p-5 space-y-4 shadow-2xl">
        <h3 class="text-sm font-semibold">Generated CRUD SQL Preview</h3>
        <pre class="p-3 rounded-lg bg-slate-950 text-emerald-300 font-mono text-[11px] max-h-72 overflow-auto">{{ sqlPreviewModal.statements.join('\n') }}</pre>
        <div class="flex justify-end gap-2">
          <button
            type="button"
            class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700"
            @click="sqlPreviewModal = null"
          >
            Close
          </button>
          <button
            type="button"
            class="px-4 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 text-white font-semibold"
            @click="applyPendingChanges(false)"
          >
            Execute Changes
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
