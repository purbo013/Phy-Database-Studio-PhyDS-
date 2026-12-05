<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import {
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  Check,
  Code2,
  KeyRound,
  Link2,
  Loader2,
  Plus,
  RefreshCw,
  RotateCcw,
  Trash2,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type {
  AlterTableAction,
  ColumnDraft,
  ForeignKeyDraft,
  ForeignKeyRelation,
  IndexDraft,
  IndexInfo,
  TableStructure,
  WorkspaceTab,
} from '@/types/database';

const props = defineProps<{ tab: WorkspaceTab }>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const workspaceStore = useWorkspaceStore();
const toasts = useToastStore();

const session = computed(() =>
  connStore.sessions.find((s) => s.sessionId === props.tab.sessionId) ?? connStore.activeSession,
);

const isAlterMode = computed(() => Boolean(props.tab.tableRef));
const subTab = ref<'columns' | 'indexes' | 'fks' | 'sql'>('columns');

const loading = ref(false);
const executing = ref(false);
const previewModal = ref<{ statements: string[]; hasDestructive: boolean } | null>(null);

// Create-table / editable state
const tableName = ref('');
const tableComment = ref('');

interface DesignerColumnRow extends ColumnDraft {
  uid: string;
  originalName?: string | null; // present if loaded from existing table
  markedForDrop?: boolean;
  modified?: boolean;
}

const columns = ref<DesignerColumnRow[]>([]);
const existingIndexes = ref<IndexInfo[]>([]);
const droppedIndexNames = reactive<Record<string, boolean>>({});
const newIndexes = ref<IndexDraft[]>([]);

const existingFks = ref<ForeignKeyRelation[]>([]);
const droppedFkNames = reactive<Record<string, boolean>>({});
const newFks = ref<ForeignKeyDraft[]>([]);

const sqlPreviewText = ref('');

const DATA_TYPES_BY_ENGINE: Record<string, string[]> = {
  mysql: ['INT', 'BIGINT', 'VARCHAR', 'TEXT', 'DECIMAL', 'BOOLEAN', 'DATETIME', 'TIMESTAMP', 'DATE', 'JSON', 'BLOB'],
  mariadb: ['INT', 'BIGINT', 'VARCHAR', 'TEXT', 'DECIMAL', 'BOOLEAN', 'DATETIME', 'TIMESTAMP', 'DATE', 'JSON', 'BLOB'],
  postgres: ['INTEGER', 'BIGINT', 'VARCHAR', 'TEXT', 'NUMERIC', 'BOOLEAN', 'TIMESTAMPTZ', 'TIMESTAMP', 'DATE', 'UUID', 'JSONB', 'BYTEA'],
  sqlite: ['INTEGER', 'TEXT', 'REAL', 'NUMERIC', 'BLOB'],
};

const availableTypes = computed(() => {
  const eng = session.value?.server.engine ?? 'mysql';
  return DATA_TYPES_BY_ENGINE[eng] ?? DATA_TYPES_BY_ENGINE.mysql;
});

const knownTables = computed(() => {
  if (!session.value) return [];
  return connStore.getKnownIdentifiers(session.value.sessionId).tables;
});

function initNewTableDefaults() {
  const eng = session.value?.server.engine ?? 'mysql';
  tableName.value = 'new_table';
  tableComment.value = '';
  columns.value = [
    {
      uid: crypto.randomUUID(),
      name: 'id',
      dataType: eng === 'sqlite' ? 'INTEGER' : 'BIGINT',
      length: '',
      nullable: false,
      defaultValue: '',
      primaryKey: true,
      autoIncrement: true,
      unique: false,
      comment: '',
    },
    {
      uid: crypto.randomUUID(),
      name: 'name',
      dataType: eng === 'sqlite' ? 'TEXT' : 'VARCHAR',
      length: eng === 'sqlite' ? '' : '255',
      nullable: false,
      defaultValue: '',
      primaryKey: false,
      autoIncrement: false,
      unique: false,
      comment: '',
    },
    {
      uid: crypto.randomUUID(),
      name: 'created_at',
      dataType: eng === 'postgres' ? 'TIMESTAMPTZ' : eng === 'sqlite' ? 'TEXT' : 'DATETIME',
      length: '',
      nullable: false,
      defaultValue: 'CURRENT_TIMESTAMP',
      primaryKey: false,
      autoIncrement: false,
      unique: false,
      comment: '',
    },
  ];
  newIndexes.value = [];
  newFks.value = [];
}

async function loadExistingTable() {
  if (!session.value || !props.tab.tableRef) return;
  loading.value = true;
  try {
    const sid = session.value.sessionId;
    const tref = props.tab.tableRef;
    const [st, ixs, fks]: [TableStructure, IndexInfo[], ForeignKeyRelation[]] = await Promise.all([
      backendApi.getTableStructure(sid, tref),
      backendApi.getTableIndexes(sid, tref),
      backendApi.getTableRelations(sid, tref),
    ]);

    tableName.value = tref.table;
    tableComment.value = st.comment ?? '';
    columns.value = st.columns.map((c) => ({
      uid: crypto.randomUUID(),
      originalName: c.name,
      name: c.name,
      dataType: c.dataType.toUpperCase(),
      length: c.characterMaxLength ? String(c.characterMaxLength) : '',
      nullable: c.isNullable,
      defaultValue: c.defaultValue ?? '',
      primaryKey: c.isPrimaryKey,
      autoIncrement: c.isAutoIncrement,
      unique: false,
      comment: c.comment ?? '',
      markedForDrop: false,
      modified: false,
    }));

    existingIndexes.value = ixs.filter((i) => !i.isPrimary);
    existingFks.value = fks;
    Object.keys(droppedIndexNames).forEach((k) => delete droppedIndexNames[k]);
    Object.keys(droppedFkNames).forEach((k) => delete droppedFkNames[k]);
    newIndexes.value = [];
    newFks.value = [];
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loading.value = false;
  }
}

onMounted(() => {
  if (isAlterMode.value) {
    loadExistingTable();
  } else {
    initNewTableDefaults();
  }
});

watch(
  () => props.tab.id,
  () => {
    if (isAlterMode.value) loadExistingTable();
    else initNewTableDefaults();
  },
);

function addColumn() {
  const eng = session.value?.server.engine ?? 'mysql';
  columns.value.push({
    uid: crypto.randomUUID(),
    originalName: null,
    name: `col_${columns.value.length + 1}`,
    dataType: eng === 'sqlite' ? 'TEXT' : 'VARCHAR',
    length: eng === 'sqlite' ? '' : '255',
    nullable: true,
    defaultValue: '',
    primaryKey: false,
    autoIncrement: false,
    unique: false,
    comment: '',
  });
}

function moveColumn(idx: number, delta: number) {
  const target = idx + delta;
  if (target < 0 || target >= columns.value.length) return;
  const copy = [...columns.value];
  const [moved] = copy.splice(idx, 1);
  copy.splice(target, 0, moved);
  columns.value = copy;
}

function removeOrToggleDropColumn(idx: number) {
  const col = columns.value[idx];
  if (col.originalName) {
    col.markedForDrop = !col.markedForDrop;
  } else {
    columns.value.splice(idx, 1);
  }
}

function markModified(col: DesignerColumnRow) {
  if (col.originalName) {
    col.modified = true;
  }
}

function addIndexDraft() {
  const firstCol = columns.value.find((c) => !c.markedForDrop)?.name ?? '';
  newIndexes.value.push({
    name: `idx_${tableName.value || 'tbl'}_${newIndexes.value.length + 1}`,
    columns: firstCol ? [firstCol] : [],
    unique: false,
    indexType: 'BTREE',
  });
}

function addFkDraft() {
  const firstCol = columns.value.find((c) => !c.markedForDrop)?.name ?? '';
  newFks.value.push({
    name: `fk_${tableName.value || 'tbl'}_${newFks.value.length + 1}`,
    columns: firstCol ? [firstCol] : [],
    targetTable: knownTables.value[0] ?? '',
    targetColumns: ['id'],
    onDelete: 'RESTRICT',
    onUpdate: 'CASCADE',
  });
}

function buildAlterActions(): AlterTableAction[] {
  const actions: AlterTableAction[] = [];
  if (!props.tab.tableRef) return actions;

  if (tableName.value.trim() && tableName.value.trim() !== props.tab.tableRef.table) {
    actions.push({ kind: 'renameTable', newName: tableName.value.trim() });
  }

  for (const col of columns.value) {
    if (col.originalName && col.markedForDrop) {
      actions.push({ kind: 'dropColumn', name: col.originalName });
    } else if (!col.originalName) {
      actions.push({ kind: 'addColumn', column: cleanCol(col) });
    } else if (col.modified) {
      actions.push({
        kind: 'modifyColumn',
        originalName: col.originalName,
        column: cleanCol(col),
      });
    }
  }

  for (const [fkName, isDropped] of Object.entries(droppedFkNames)) {
    if (isDropped) {
      actions.push({
        kind: 'dropConstraint',
        name: fkName,
        constraintType: 'FOREIGN KEY',
      });
    }
  }

  for (const [ixName, isDropped] of Object.entries(droppedIndexNames)) {
    if (isDropped) {
      actions.push({ kind: 'dropIndex', name: ixName });
    }
  }

  for (const idx of newIndexes.value) {
    actions.push({ kind: 'addIndex', index: idx });
  }

  for (const fk of newFks.value) {
    actions.push({ kind: 'addForeignKey', fk });
  }

  return actions;
}

function cleanCol(c: DesignerColumnRow): ColumnDraft {
  return {
    name: c.name.trim(),
    dataType: c.dataType.trim(),
    length: c.length?.trim() || null,
    nullable: c.nullable,
    defaultValue: c.defaultValue?.trim() || null,
    primaryKey: c.primaryKey,
    autoIncrement: c.autoIncrement,
    unique: c.unique,
    comment: c.comment?.trim() || null,
  };
}

async function generateSqlStatements(): Promise<string[]> {
  if (!session.value) throw new Error('No active database session');
  if (isAlterMode.value && props.tab.tableRef) {
    const actions = buildAlterActions();
    return backendApi.generateAlterTableDdl(session.value.sessionId, {
      table: props.tab.tableRef,
      actions,
    });
  }
  return backendApi.generateCreateTableDdl(session.value.sessionId, {
    database: props.tab.database ?? connStore.activeDatabase,
    schema: props.tab.schema ?? connStore.activeSchema,
    tableName: tableName.value.trim(),
    columns: columns.value.map(cleanCol),
    indexes: newIndexes.value,
    foreignKeys: newFks.value,
    comment: tableComment.value.trim() || null,
  });
}

watch(subTab, async (t) => {
  if (t === 'sql') {
    try {
      const stmts = await generateSqlStatements();
      sqlPreviewText.value = stmts.join('\n\n');
    } catch (e) {
      sqlPreviewText.value = `-- ${normalizeAppError(e).message}`;
    }
  }
});

async function openPreviewAndApply() {
  try {
    const stmts = await generateSqlStatements();
    const hasDestructive = stmts.some((s) => /\bDROP\b/i.test(s));
    previewModal.value = { statements: stmts, hasDestructive };
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  }
}

async function executeDdlNow() {
  if (!session.value || !previewModal.value) return;
  executing.value = true;
  try {
    const sql = previewModal.value.statements.join('\n');
    await backendApi.executeSql(session.value.sessionId, sql, {
      database: props.tab.database ?? connStore.activeDatabase,
      limit: null,
      timeoutSecs: 30,
      confirmedDestructive: true,
      explain: false,
      explainAnalyze: false,
    });
    previewModal.value = null;

    // Refresh Explorer cache so new/modified table shows immediately
    await connStore.loadObjects(
      session.value.sessionId,
      props.tab.database ?? connStore.activeDatabase,
      props.tab.schema ?? connStore.activeSchema,
      true,
    );

    if (isAlterMode.value) {
      toasts.push({ kind: 'success', title: `Altered table '${tableName.value}' successfully` });
      await loadExistingTable();
    } else {
      const createdName = tableName.value.trim();
      toasts.push({ kind: 'success', title: `Created table '${createdName}' successfully` });
      workspaceStore.openTableStructureTab(session.value.sessionId, {
        database: props.tab.database ?? connStore.activeDatabase,
        schema: props.tab.schema ?? connStore.activeSchema,
        table: createdName,
      });
      workspaceStore.closeTab(props.tab.id);
    }
  } catch (e) {
    const err = normalizeAppError(e);
    toasts.push({ kind: 'error', title: err.message, detail: err.detail });
  } finally {
    executing.value = false;
  }
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-950 text-xs">
    <!-- Designer Header Bar -->
    <div class="px-4 py-2.5 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between gap-3">
      <div class="flex items-center gap-3">
        <span
          class="px-2 py-0.5 rounded font-bold uppercase text-[10px]"
          :class="isAlterMode ? 'bg-amber-500/15 text-amber-500' : 'bg-emerald-500/15 text-emerald-500'"
        >
          {{ isAlterMode ? 'Alter Table' : 'Create Table' }}
        </span>

        <div class="flex items-center gap-1.5">
          <label class="text-slate-400">Table:</label>
          <input
            v-model="tableName"
            type="text"
            placeholder="table_name"
            class="rounded-md border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2.5 py-1 font-mono font-semibold w-48 focus:outline-none focus:border-blue-500"
          />
        </div>

        <div v-if="!isAlterMode" class="flex items-center gap-1.5">
          <label class="text-slate-400">Comment:</label>
          <input
            v-model="tableComment"
            type="text"
            placeholder="Optional description"
            class="rounded-md border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2.5 py-1 w-52 focus:outline-none focus:border-blue-500"
          />
        </div>
      </div>

      <div class="flex items-center gap-2">
        <button
          v-if="isAlterMode"
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1"
          @click="loadExistingTable"
        >
          <RotateCcw class="w-3.5 h-3.5" />
          Reset Changes
        </button>

        <button
          type="button"
          :disabled="loading || executing"
          class="px-3.5 py-1.5 rounded-md bg-blue-600 hover:bg-blue-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1.5"
          @click="openPreviewAndApply"
        >
          <Code2 class="w-3.5 h-3.5" />
          {{ isAlterMode ? 'Preview & Apply ALTER' : 'Preview & Create Table' }}
        </button>
      </div>
    </div>

    <!-- Sub-Tabs -->
    <div class="px-4 border-b border-slate-200 dark:border-slate-800 flex items-center gap-5 bg-slate-50/50 dark:bg-surface-900/60 select-none">
      <button
        v-for="item in [
          { id: 'columns', label: `Columns (${columns.length})` },
          { id: 'indexes', label: `Indexes (${existingIndexes.length + newIndexes.length})` },
          { id: 'fks', label: `Foreign Keys (${existingFks.length + newFks.length})` },
          { id: 'sql', label: 'SQL DDL Preview' },
        ]"
        :key="item.id"
        type="button"
        class="py-2 border-b-2 font-medium transition"
        :class="subTab === item.id ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500'"
        @click="subTab = item.id as typeof subTab"
      >
        {{ item.label }}
      </button>
    </div>

    <IndeterminateBar :active="loading || executing" />

    <!-- Main Body -->
    <div class="flex-1 min-h-0 overflow-auto p-4 relative">
      <!-- Visible Loading Overlay -->
      <div
        v-if="loading || executing"
        class="absolute inset-0 z-20 bg-white/75 dark:bg-surface-950/75 backdrop-blur-xs flex items-center justify-center"
      >
        <div class="px-4 py-3 rounded-xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-lg flex items-center gap-3">
          <Loader2 class="w-5 h-5 animate-spin text-blue-500" />
          <div>
            <div class="font-semibold">
              {{ executing ? 'Executing DDL schema migration…' : 'Loading table schema metadata…' }}
            </div>
            <div v-if="activityStore.primaryElapsedLabel" class="font-mono text-[11px] text-blue-500">
              {{ activityStore.primaryElapsedLabel }}
            </div>
          </div>
        </div>
      </div>

      <!-- COLUMNS TAB -->
      <div v-if="subTab === 'columns'" class="space-y-3">
        <div class="flex items-center justify-between">
          <span class="text-slate-500">
            Define column names, engine types, nullability, primary keys, and defaults.
          </span>
          <button
            type="button"
            class="px-3 py-1.5 rounded-md bg-emerald-600 hover:bg-emerald-500 text-white font-semibold inline-flex items-center gap-1"
            @click="addColumn"
          >
            <Plus class="w-3.5 h-3.5" />
            Add Column
          </button>
        </div>

        <datalist id="engine-dtypes">
          <option v-for="dt in availableTypes" :key="dt" :value="dt" />
        </datalist>

        <table class="w-full border-collapse font-mono text-[11px]">
          <thead>
            <tr class="border-b border-slate-200 dark:border-slate-700 text-left text-slate-500">
              <th class="py-2 px-2">Name</th>
              <th class="py-2 px-2">Data Type</th>
              <th class="py-2 px-2 w-24">Length</th>
              <th class="py-2 px-2 text-center">PK</th>
              <th class="py-2 px-2 text-center">Auto Inc</th>
              <th class="py-2 px-2 text-center">Nullable</th>
              <th class="py-2 px-2 text-center">Unique</th>
              <th class="py-2 px-2">Default</th>
              <th class="py-2 px-2">Comment</th>
              <th class="py-2 px-2 text-right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="(col, idx) in columns"
              :key="col.uid"
              class="border-b border-slate-100 dark:border-slate-800/70"
              :class="{
                'bg-rose-500/10 line-through opacity-60': col.markedForDrop,
                'bg-emerald-500/5': isAlterMode && !col.originalName,
                'bg-amber-500/5': col.modified && !col.markedForDrop,
              }"
            >
              <td class="py-1.5 px-2">
                <input
                  v-model="col.name"
                  :disabled="col.markedForDrop"
                  type="text"
                  class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1"
                  @input="markModified(col)"
                />
              </td>
              <td class="py-1.5 px-2">
                <input
                  v-model="col.dataType"
                  :disabled="col.markedForDrop"
                  list="engine-dtypes"
                  type="text"
                  class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1 text-sky-500"
                  @input="markModified(col)"
                />
              </td>
              <td class="py-1.5 px-2">
                <input
                  v-model="col.length"
                  :disabled="col.markedForDrop"
                  type="text"
                  placeholder="e.g. 255"
                  class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1"
                  @input="markModified(col)"
                />
              </td>
              <td class="py-1.5 px-2 text-center">
                <input
                  v-model="col.primaryKey"
                  :disabled="col.markedForDrop || isAlterMode"
                  type="checkbox"
                  @change="if (col.primaryKey) col.nullable = false; markModified(col)"
                />
              </td>
              <td class="py-1.5 px-2 text-center">
                <input
                  v-model="col.autoIncrement"
                  :disabled="col.markedForDrop"
                  type="checkbox"
                  @change="markModified(col)"
                />
              </td>
              <td class="py-1.5 px-2 text-center">
                <input
                  v-model="col.nullable"
                  :disabled="col.markedForDrop || col.primaryKey"
                  type="checkbox"
                  @change="markModified(col)"
                />
              </td>
              <td class="py-1.5 px-2 text-center">
                <input
                  v-model="col.unique"
                  :disabled="col.markedForDrop || isAlterMode"
                  type="checkbox"
                  @change="markModified(col)"
                />
              </td>
              <td class="py-1.5 px-2">
                <input
                  v-model="col.defaultValue"
                  :disabled="col.markedForDrop"
                  type="text"
                  placeholder="NULL / expr"
                  class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1"
                  @input="markModified(col)"
                />
              </td>
              <td class="py-1.5 px-2">
                <input
                  v-model="col.comment"
                  :disabled="col.markedForDrop"
                  type="text"
                  class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1"
                  @input="markModified(col)"
                />
              </td>
              <td class="py-1.5 px-2 text-right whitespace-nowrap space-x-1">
                <button
                  v-if="!isAlterMode"
                  type="button"
                  class="p-1 rounded hover:bg-slate-200 dark:hover:bg-slate-800"
                  @click="moveColumn(idx, -1)"
                >
                  <ArrowUp class="w-3 h-3" />
                </button>
                <button
                  v-if="!isAlterMode"
                  type="button"
                  class="p-1 rounded hover:bg-slate-200 dark:hover:bg-slate-800"
                  @click="moveColumn(idx, 1)"
                >
                  <ArrowDown class="w-3 h-3" />
                </button>
                <button
                  type="button"
                  class="p-1 rounded text-rose-500 hover:bg-rose-500/15"
                  :title="col.originalName ? 'Mark Column for DROP' : 'Remove Column'"
                  @click="removeOrToggleDropColumn(idx)"
                >
                  <Trash2 class="w-3.5 h-3.5" />
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <!-- INDEXES TAB -->
      <div v-else-if="subTab === 'indexes'" class="space-y-4">
        <div class="flex items-center justify-between">
          <span class="text-slate-500">Secondary & unique indexes for fast lookup.</span>
          <button
            type="button"
            class="px-3 py-1.5 rounded-md bg-emerald-600 hover:bg-emerald-500 text-white font-semibold inline-flex items-center gap-1"
            @click="addIndexDraft"
          >
            <Plus class="w-3.5 h-3.5" />
            Add Index
          </button>
        </div>

        <div v-if="existingIndexes.length > 0" class="space-y-1.5">
          <div class="text-[11px] font-semibold uppercase text-slate-400">Existing Indexes</div>
          <div
            v-for="ix in existingIndexes"
            :key="ix.name"
            class="p-2.5 rounded-lg border border-slate-200 dark:border-slate-800 flex items-center justify-between font-mono"
            :class="droppedIndexNames[ix.name] ? 'bg-rose-500/10 line-through opacity-60' : ''"
          >
            <div class="flex items-center gap-2">
              <KeyRound class="w-3.5 h-3.5 text-sky-500" />
              <strong>{{ ix.name }}</strong>
              <span class="text-slate-400">({{ ix.columns.join(', ') }})</span>
              <span v-if="ix.isUnique" class="px-1.5 rounded bg-amber-500/15 text-amber-500 text-[10px]">UNIQUE</span>
            </div>
            <button
              type="button"
              class="px-2 py-1 rounded text-rose-500 hover:bg-rose-500/15 text-[11px]"
              @click="droppedIndexNames[ix.name] = !droppedIndexNames[ix.name]"
            >
              {{ droppedIndexNames[ix.name] ? 'Undo Drop' : 'Drop Index' }}
            </button>
          </div>
        </div>

        <div v-for="(ni, idx) in newIndexes" :key="idx" class="p-3 rounded-lg border border-emerald-500/30 bg-emerald-500/5 grid grid-cols-12 gap-2 items-center">
          <input
            v-model="ni.name"
            type="text"
            placeholder="index_name"
            class="col-span-4 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1.5 font-mono"
          />
          <input
            :value="ni.columns.join(', ')"
            type="text"
            placeholder="col1, col2"
            class="col-span-5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1.5 font-mono"
            @input="ni.columns = ($event.target as HTMLInputElement).value.split(',').map((s) => s.trim()).filter(Boolean)"
          />
          <label class="col-span-2 inline-flex items-center gap-1.5 cursor-pointer">
            <input v-model="ni.unique" type="checkbox" class="rounded" />
            <span>Unique</span>
          </label>
          <div class="col-span-1 text-right">
            <button type="button" class="p-1 text-rose-500" @click="newIndexes.splice(idx, 1)">
              <Trash2 class="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
      </div>

      <!-- FOREIGN KEYS TAB -->
      <div v-else-if="subTab === 'fks'" class="space-y-4">
        <div class="flex items-center justify-between">
          <span class="text-slate-500">Referential integrity constraints linking to parent tables.</span>
          <button
            type="button"
            class="px-3 py-1.5 rounded-md bg-emerald-600 hover:bg-emerald-500 text-white font-semibold inline-flex items-center gap-1"
            @click="addFkDraft"
          >
            <Plus class="w-3.5 h-3.5" />
            Add Foreign Key
          </button>
        </div>

        <div v-if="existingFks.length > 0" class="space-y-1.5">
          <div class="text-[11px] font-semibold uppercase text-slate-400">Existing Foreign Keys</div>
          <div
            v-for="fk in existingFks"
            :key="fk.constraintName"
            class="p-2.5 rounded-lg border border-slate-200 dark:border-slate-800 flex items-center justify-between font-mono"
            :class="droppedFkNames[fk.constraintName] ? 'bg-rose-500/10 line-through opacity-60' : ''"
          >
            <div class="flex items-center gap-2">
              <Link2 class="w-3.5 h-3.5 text-emerald-500" />
              <strong>{{ fk.constraintName }}</strong>
              <span>({{ fk.sourceColumns.join(', ') }}) → {{ fk.targetTable }}({{ fk.targetColumns.join(', ') }})</span>
            </div>
            <button
              type="button"
              class="px-2 py-1 rounded text-rose-500 hover:bg-rose-500/15 text-[11px]"
              @click="droppedFkNames[fk.constraintName] = !droppedFkNames[fk.constraintName]"
            >
              {{ droppedFkNames[fk.constraintName] ? 'Undo Drop' : 'Drop FK' }}
            </button>
          </div>
        </div>

        <datalist id="known-target-tables">
          <option v-for="t in knownTables" :key="t" :value="t" />
        </datalist>

        <div v-for="(fk, idx) in newFks" :key="idx" class="p-3 rounded-lg border border-emerald-500/30 bg-emerald-500/5 grid grid-cols-12 gap-2 items-center">
          <input
            v-model="fk.name"
            type="text"
            placeholder="fk_name"
            class="col-span-3 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1.5 font-mono"
          />
          <input
            :value="fk.columns.join(', ')"
            type="text"
            placeholder="source_col"
            class="col-span-2 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1.5 font-mono"
            @input="fk.columns = ($event.target as HTMLInputElement).value.split(',').map((s) => s.trim()).filter(Boolean)"
          />
          <input
            v-model="fk.targetTable"
            list="known-target-tables"
            type="text"
            placeholder="target_table"
            class="col-span-3 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1.5 font-mono"
          />
          <input
            :value="fk.targetColumns.join(', ')"
            type="text"
            placeholder="target_col (id)"
            class="col-span-2 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2 py-1.5 font-mono"
            @input="fk.targetColumns = ($event.target as HTMLInputElement).value.split(',').map((s) => s.trim()).filter(Boolean)"
          />
          <select
            v-model="fk.onDelete"
            class="col-span-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-1 py-1.5"
            title="ON DELETE rule"
          >
            <option value="RESTRICT">RESTRICT</option>
            <option value="CASCADE">CASCADE</option>
            <option value="SET NULL">SET NULL</option>
            <option value="NO ACTION">NO ACTION</option>
          </select>
          <div class="col-span-1 text-right">
            <button type="button" class="p-1 text-rose-500" @click="newFks.splice(idx, 1)">
              <Trash2 class="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
      </div>

      <!-- LIVE SQL PREVIEW TAB -->
      <div v-else-if="subTab === 'sql'" class="space-y-2">
        <div class="flex justify-end">
          <button
            type="button"
            class="px-2.5 py-1 rounded border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
            @click="generateSqlStatements().then((s) => (sqlPreviewText = s.join('\n\n'))).catch((e) => (sqlPreviewText = `-- ${normalizeAppError(e).message}`))"
          >
            <RefreshCw class="w-3 h-3" />
            Regenerate SQL
          </button>
        </div>
        <pre class="p-4 rounded-xl bg-slate-950 text-emerald-300 font-mono text-[11px] overflow-auto">{{ sqlPreviewText }}</pre>
      </div>
    </div>

    <!-- Approval Modal before Executing DDL -->
    <div
      v-if="previewModal"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 backdrop-blur-xs p-4"
    >
      <div class="w-full max-w-2xl rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 p-5 space-y-4 shadow-2xl">
        <div class="flex items-center justify-between">
          <h3 class="text-sm font-semibold">Review Generated DDL Statements</h3>
          <span
            v-if="previewModal.hasDestructive"
            class="px-2 py-0.5 rounded bg-rose-500/15 text-rose-500 font-semibold text-[11px] inline-flex items-center gap-1"
          >
            <AlertTriangle class="w-3.5 h-3.5" />
            Contains Destructive DROP Operation
          </span>
        </div>

        <pre class="p-3.5 rounded-lg bg-slate-950 text-emerald-300 font-mono text-[11px] max-h-72 overflow-auto">{{ previewModal.statements.join('\n\n') }}</pre>

        <div class="flex justify-end gap-2">
          <button
            type="button"
            :disabled="executing"
            class="px-3.5 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700"
            @click="previewModal = null"
          >
            Cancel
          </button>
          <button
            type="button"
            :disabled="executing"
            class="px-4 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 text-white font-semibold inline-flex items-center gap-1.5"
            @click="executeDdlNow"
          >
            <Loader2 v-if="executing" class="w-3.5 h-3.5 animate-spin" />
            <Check v-else class="w-3.5 h-3.5" />
            {{ executing ? 'Executing DDL…' : 'Approve & Execute SQL' }}
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
