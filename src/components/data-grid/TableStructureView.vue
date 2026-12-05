<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import { Copy, KeyRound, Loader2, Play, RefreshCw, Wrench } from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type {
  ConstraintInfo,
  ForeignKeyRelation,
  IndexInfo,
  TableRef,
  TableStructure,
  WorkspaceTab,
} from '@/types/database';

const props = defineProps<{ tab: WorkspaceTab }>();

const connStore = useConnectionStore();
const workspaceStore = useWorkspaceStore();
const toasts = useToastStore();

const subTab = ref<'columns' | 'indexes' | 'constraints' | 'relations' | 'ddl'>('columns');
const loading = ref(false);
const structure = ref<TableStructure | null>(null);
const indexes = ref<IndexInfo[]>([]);
const constraints = ref<ConstraintInfo[]>([]);
const relations = ref<ForeignKeyRelation[]>([]);
const ddlSql = ref('');

const session = computed(() =>
  connStore.sessions.find((s) => s.sessionId === props.tab.sessionId) ?? connStore.activeSession,
);

const tableRef = computed<TableRef>(() =>
  props.tab.tableRef ?? {
    database: props.tab.database,
    schema: props.tab.schema,
    table: props.tab.title.replace(' [Structure]', ''),
  },
);

async function loadAllMetadata() {
  if (!session.value) return;
  loading.value = true;
  try {
    const sid = session.value.sessionId;
    const [st, ix, cs, rel, ddl] = await Promise.all([
      backendApi.getTableStructure(sid, tableRef.value),
      backendApi.getTableIndexes(sid, tableRef.value),
      backendApi.getTableConstraints(sid, tableRef.value),
      backendApi.getTableRelations(sid, tableRef.value),
      backendApi.exportSchemaSql(
        sid,
        {
          database: tableRef.value.database,
          schema: tableRef.value.schema,
          tables: [tableRef.value.table],
        },
        {
          includeStructure: true,
          includeData: false,
          includeDropTable: false,
        },
      ),
    ]);
    structure.value = st;
    indexes.value = ix;
    constraints.value = cs;
    relations.value = rel;
    ddlSql.value = ddl;
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loading.value = false;
  }
}

onMounted(loadAllMetadata);
watch(() => props.tab.id, loadAllMetadata);

function copyDdl() {
  navigator.clipboard.writeText(ddlSql.value);
  toasts.push({ kind: 'info', title: 'Copied CREATE TABLE DDL' });
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-950 text-xs">
    <div class="px-4 py-2 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between">
      <div class="flex items-center gap-4">
        <button
          v-for="item in [
            { id: 'columns', label: `Columns (${structure?.columns.length ?? 0})` },
            { id: 'indexes', label: `Indexes (${indexes.length})` },
            { id: 'constraints', label: `Constraints (${constraints.length})` },
            { id: 'relations', label: `Foreign Keys (${relations.length})` },
            { id: 'ddl', label: 'SQL Preview' },
          ]"
          :key="item.id"
          type="button"
          class="py-1.5 border-b-2 font-medium transition"
          :class="subTab === item.id ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500'"
          @click="subTab = item.id as typeof subTab"
        >
          {{ item.label }}
        </button>
      </div>

      <div class="flex items-center gap-2">
        <button
          v-if="session"
          type="button"
          class="px-2.5 py-1 rounded border border-amber-500/40 text-amber-600 dark:text-amber-400 hover:bg-amber-500/10 inline-flex items-center gap-1 font-medium"
          @click="workspaceStore.openTableDesignerTab(session.sessionId, { tableRef })"
        >
          <Wrench class="w-3 h-3" />
          Alter / Design Table
        </button>
        <button
          v-if="session"
          type="button"
          class="px-2.5 py-1 rounded border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
          @click="workspaceStore.openTableDataTab(session.sessionId, tableRef)"
        >
          <Play class="w-3 h-3 text-emerald-500" />
          Browse Data
        </button>
        <button
          type="button"
          class="px-2.5 py-1 rounded border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
          @click="loadAllMetadata"
        >
          <RefreshCw class="w-3 h-3" :class="loading ? 'animate-spin' : ''" />
          Refresh
        </button>
      </div>
    </div>

    <IndeterminateBar :active="loading" />

    <div v-if="loading && !structure" class="flex-1 flex flex-col items-center justify-center gap-3 text-slate-500">
      <Loader2 class="w-6 h-6 animate-spin text-blue-500" />
      <span class="font-medium">Inspecting table columns, indexes, constraints & DDL…</span>
    </div>

    <div v-else class="flex-1 overflow-auto p-4 relative">
      <div
        v-if="loading"
        class="absolute inset-0 z-20 bg-white/70 dark:bg-surface-950/70 backdrop-blur-xs flex items-center justify-center"
      >
        <div class="px-4 py-2.5 rounded-xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-lg flex items-center gap-2.5">
          <Loader2 class="w-4 h-4 animate-spin text-blue-500" />
          <span class="font-semibold">Refreshing table metadata…</span>
        </div>
      </div>
      <!-- COLUMNS -->
      <table v-if="subTab === 'columns' && structure" class="w-full border-collapse font-mono text-[11px]">
        <thead>
          <tr class="border-b border-slate-200 dark:border-slate-700 text-left text-slate-500">
            <th class="py-2 px-3">#</th>
            <th class="py-2 px-3">Column</th>
            <th class="py-2 px-3">Type</th>
            <th class="py-2 px-3">Nullable</th>
            <th class="py-2 px-3">Default</th>
            <th class="py-2 px-3">Attributes</th>
            <th class="py-2 px-3">Collation / Comment</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="col in structure.columns"
            :key="col.name"
            class="border-b border-slate-100 dark:border-slate-800/70"
          >
            <td class="py-2 px-3 text-slate-400">{{ col.ordinalPosition }}</td>
            <td class="py-2 px-3 font-semibold flex items-center gap-1.5">
              <KeyRound v-if="col.isPrimaryKey" class="w-3.5 h-3.5 text-amber-400" />
              {{ col.name }}
            </td>
            <td class="py-2 px-3 text-sky-500">{{ col.columnType }}</td>
            <td class="py-2 px-3">{{ col.isNullable ? 'YES' : 'NOT NULL' }}</td>
            <td class="py-2 px-3 text-slate-400">{{ col.defaultValue ?? '—' }}</td>
            <td class="py-2 px-3 space-x-1">
              <span v-if="col.isPrimaryKey" class="px-1.5 py-0.5 rounded bg-amber-500/15 text-amber-500 text-[10px]">PK</span>
              <span v-if="col.isAutoIncrement" class="px-1.5 py-0.5 rounded bg-emerald-500/15 text-emerald-500 text-[10px]">AUTO_INC</span>
              <span v-if="col.isGenerated" class="px-1.5 py-0.5 rounded bg-purple-500/15 text-purple-400 text-[10px]">GENERATED</span>
            </td>
            <td class="py-2 px-3 text-slate-400">
              {{ [col.collation, col.comment].filter(Boolean).join(' · ') || '—' }}
            </td>
          </tr>
        </tbody>
      </table>

      <!-- INDEXES -->
      <table v-else-if="subTab === 'indexes'" class="w-full border-collapse font-mono text-[11px]">
        <thead>
          <tr class="border-b border-slate-200 dark:border-slate-700 text-left text-slate-500">
            <th class="py-2 px-3">Index Name</th>
            <th class="py-2 px-3">Columns</th>
            <th class="py-2 px-3">Unique</th>
            <th class="py-2 px-3">Primary</th>
            <th class="py-2 px-3">Method</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="ix in indexes" :key="ix.name" class="border-b border-slate-100 dark:border-slate-800/70">
            <td class="py-2 px-3 font-semibold">{{ ix.name }}</td>
            <td class="py-2 px-3 text-sky-500">{{ ix.columns.join(', ') }}</td>
            <td class="py-2 px-3">{{ ix.isUnique ? 'YES' : 'NO' }}</td>
            <td class="py-2 px-3">{{ ix.isPrimary ? 'YES' : 'NO' }}</td>
            <td class="py-2 px-3 text-slate-400">{{ ix.indexType ?? 'BTREE' }}</td>
          </tr>
        </tbody>
      </table>

      <!-- CONSTRAINTS -->
      <table v-else-if="subTab === 'constraints'" class="w-full border-collapse font-mono text-[11px]">
        <thead>
          <tr class="border-b border-slate-200 dark:border-slate-700 text-left text-slate-500">
            <th class="py-2 px-3">Constraint</th>
            <th class="py-2 px-3">Type</th>
            <th class="py-2 px-3">Columns</th>
            <th class="py-2 px-3">Definition</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="cs in constraints" :key="cs.name" class="border-b border-slate-100 dark:border-slate-800/70">
            <td class="py-2 px-3 font-semibold">{{ cs.name }}</td>
            <td class="py-2 px-3">{{ cs.constraintType }}</td>
            <td class="py-2 px-3 text-sky-500">{{ cs.columns.join(', ') }}</td>
            <td class="py-2 px-3 text-slate-400">{{ cs.definition ?? '—' }}</td>
          </tr>
        </tbody>
      </table>

      <!-- RELATIONS -->
      <table v-else-if="subTab === 'relations'" class="w-full border-collapse font-mono text-[11px]">
        <thead>
          <tr class="border-b border-slate-200 dark:border-slate-700 text-left text-slate-500">
            <th class="py-2 px-3">Constraint Name</th>
            <th class="py-2 px-3">Source Columns</th>
            <th class="py-2 px-3">Target Table</th>
            <th class="py-2 px-3">Target Columns</th>
            <th class="py-2 px-3">ON UPDATE / DELETE</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="fk in relations" :key="fk.constraintName" class="border-b border-slate-100 dark:border-slate-800/70">
            <td class="py-2 px-3 font-semibold">{{ fk.constraintName }}</td>
            <td class="py-2 px-3">{{ fk.sourceColumns.join(', ') }}</td>
            <td class="py-2 px-3 text-emerald-500">{{ fk.targetTable }}</td>
            <td class="py-2 px-3">{{ fk.targetColumns.join(', ') }}</td>
            <td class="py-2 px-3 text-slate-400">
              {{ fk.onUpdate ?? 'NO ACTION' }} / {{ fk.onDelete ?? 'NO ACTION' }}
            </td>
          </tr>
        </tbody>
      </table>

      <!-- DDL PREVIEW -->
      <div v-else-if="subTab === 'ddl'" class="space-y-2">
        <div class="flex justify-end gap-2">
          <button
            type="button"
            class="px-3 py-1 rounded border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
            @click="copyDdl"
          >
            <Copy class="w-3.5 h-3.5" />
            Copy DDL
          </button>
          <button
            type="button"
            class="px-3 py-1 rounded bg-blue-600 text-white font-semibold"
            @click="
              workspaceStore.newSqlTab({
                title: `DDL: ${tableRef.table}`,
                sql: ddlSql,
                sessionId: session?.sessionId,
              })
            "
          >
            Open in SQL Editor
          </button>
        </div>
        <pre class="p-4 rounded-xl bg-slate-950 text-slate-100 font-mono text-[11px] overflow-auto">{{ ddlSql }}</pre>
      </div>
    </div>
  </div>
</template>
