<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import {
  Download,
  KeyRound,
  LayoutGrid,
  Link2,
  Loader2,
  Maximize2,
  Plus,
  RefreshCw,
  ZoomIn,
  ZoomOut,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { saveTextContentDialog } from '@/services/platform';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import type { ErdDiagramData, ErdTableNode, WorkspaceTab } from '@/types/database';

const props = defineProps<{ tab: WorkspaceTab }>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const toasts = useToastStore();

const CARD_WIDTH = 250;
const HEADER_HEIGHT = 34;
const ROW_HEIGHT = 22;

const loading = ref(false);
const diagram = ref<ErdDiagramData | null>(null);
const positions = reactive<Record<string, { x: number; y: number }>>({});
const hiddenTables = reactive<Record<string, boolean>>({});
const zoom = ref(1);
const pan = reactive({ x: 40, y: 40 });

// User-defined virtual relations (explicitly marked per Spec Section 8)
interface VirtualRelation {
  id: string;
  sourceTable: string;
  sourceColumn: string;
  targetTable: string;
  targetColumn: string;
}
const manualRelations = ref<VirtualRelation[]>([]);
const manualModalOpen = ref(false);
const manualDraft = reactive({
  sourceTable: '',
  sourceColumn: '',
  targetTable: '',
  targetColumn: '',
});

let draggingTable: { name: string; startX: number; startY: number; origX: number; origY: number } | null = null;
let panningCanvas: { startX: number; startY: number; origX: number; origY: number } | null = null;

const session = computed(() =>
  connStore.sessions.find((s) => s.sessionId === props.tab.sessionId) ?? connStore.activeSession,
);

const visibleTables = computed<ErdTableNode[]>(() => {
  return (diagram.value?.tables ?? []).filter((t) => !hiddenTables[t.table.table]);
});

function cardHeight(node: ErdTableNode): number {
  return HEADER_HEIGHT + Math.max(1, node.columns.length) * ROW_HEIGHT + 10;
}

function autoLayout() {
  const list = visibleTables.value;
  if (!list.length) return;
  const colsCount = Math.max(2, Math.ceil(Math.sqrt(list.length)));
  const xGap = 330;
  const yGap = 48;

  const colHeights = new Array<number>(colsCount).fill(40);
  list.forEach((node, idx) => {
    const colIdx = idx % colsCount;
    positions[node.table.table] = {
      x: 40 + colIdx * xGap,
      y: colHeights[colIdx],
    };
    colHeights[colIdx] += cardHeight(node) + yGap;
  });
  pan.x = 20;
  pan.y = 20;
  zoom.value = 1;
}

async function fetchErd() {
  if (!session.value) return;
  loading.value = true;
  try {
    const data = await backendApi.getErdDiagram(
      session.value.sessionId,
      props.tab.database ?? connStore.activeDatabase,
      props.tab.schema ?? connStore.activeSchema,
    );
    diagram.value = data;
    autoLayout();
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loading.value = false;
  }
}

onMounted(fetchErd);
watch(() => props.tab.id, fetchErd);

interface RenderedEdge {
  id: string;
  path: string;
  label: string;
  isManual: boolean;
  midX: number;
  midY: number;
}

const edges = computed<RenderedEdge[]>(() => {
  if (!diagram.value) return [];
  const tableMap = new Map<string, ErdTableNode>();
  visibleTables.value.forEach((t) => tableMap.set(t.table.table, t));

  const out: RenderedEdge[] = [];

  const pushEdge = (
    id: string,
    srcTbl: string,
    srcCol: string,
    tgtTbl: string,
    tgtCol: string,
    isManual: boolean,
  ) => {
    const srcNode = tableMap.get(srcTbl);
    const tgtNode = tableMap.get(tgtTbl);
    const p1 = positions[srcTbl];
    const p2 = positions[tgtTbl];
    if (!srcNode || !tgtNode || !p1 || !p2) return;

    const srcIdx = Math.max(
      0,
      srcNode.columns.findIndex((c) => c.name === srcCol),
    );
    const tgtIdx = Math.max(
      0,
      tgtNode.columns.findIndex((c) => c.name === tgtCol),
    );

    const y1 = p1.y + HEADER_HEIGHT + srcIdx * ROW_HEIGHT + ROW_HEIGHT / 2;
    const y2 = p2.y + HEADER_HEIGHT + tgtIdx * ROW_HEIGHT + ROW_HEIGHT / 2;

    const rightToLeft = p1.x + CARD_WIDTH < p2.x;
    const x1 = rightToLeft ? p1.x + CARD_WIDTH : p1.x;
    const x2 = rightToLeft ? p2.x : p2.x + CARD_WIDTH;
    const dx = Math.max(60, Math.abs(x2 - x1) * 0.45);
    const c1x = rightToLeft ? x1 + dx : x1 - dx;
    const c2x = rightToLeft ? x2 - dx : x2 + dx;

    out.push({
      id,
      path: `M ${x1} ${y1} C ${c1x} ${y1}, ${c2x} ${y2}, ${x2} ${y2}`,
      label: isManual ? 'USER-DEFINED' : `${srcCol} → ${tgtCol}`,
      isManual,
      midX: (x1 + x2) / 2,
      midY: (y1 + y2) / 2 - 6,
    });
  };

  diagram.value.relations.forEach((rel) => {
    pushEdge(
      `fk-${rel.constraintName}-${rel.sourceTable}`,
      rel.sourceTable,
      rel.sourceColumns[0] ?? '',
      rel.targetTable,
      rel.targetColumns[0] ?? '',
      false,
    );
  });

  manualRelations.value.forEach((vr) => {
    pushEdge(vr.id, vr.sourceTable, vr.sourceColumn, vr.targetTable, vr.targetColumn, true);
  });

  return out;
});

function startDragTable(name: string, e: MouseEvent) {
  const pos = positions[name] ?? { x: 0, y: 0 };
  draggingTable = {
    name,
    startX: e.clientX,
    startY: e.clientY,
    origX: pos.x,
    origY: pos.y,
  };
}

function startPanCanvas(e: MouseEvent) {
  panningCanvas = {
    startX: e.clientX,
    startY: e.clientY,
    origX: pan.x,
    origY: pan.y,
  };
}

function onMouseMove(e: MouseEvent) {
  if (draggingTable) {
    const dx = (e.clientX - draggingTable.startX) / zoom.value;
    const dy = (e.clientY - draggingTable.startY) / zoom.value;
    positions[draggingTable.name] = {
      x: Math.round(draggingTable.origX + dx),
      y: Math.round(draggingTable.origY + dy),
    };
  } else if (panningCanvas) {
    pan.x = panningCanvas.origX + (e.clientX - panningCanvas.startX);
    pan.y = panningCanvas.origY + (e.clientY - panningCanvas.startY);
  }
}

function onMouseUp() {
  draggingTable = null;
  panningCanvas = null;
}

function onWheel(e: WheelEvent) {
  const delta = e.deltaY < 0 ? 0.08 : -0.08;
  zoom.value = Math.min(2.0, Math.max(0.35, Number((zoom.value + delta).toFixed(2))));
}

function addManualRelation() {
  if (!manualDraft.sourceTable || !manualDraft.targetTable) return;
  manualRelations.value.push({
    id: `manual-${crypto.randomUUID()}`,
    sourceTable: manualDraft.sourceTable,
    sourceColumn: manualDraft.sourceColumn || 'id',
    targetTable: manualDraft.targetTable,
    targetColumn: manualDraft.targetColumn || 'id',
  });
  manualModalOpen.value = false;
  toasts.push({
    kind: 'info',
    title: 'Added user-defined virtual relation (marked dashed)',
  });
}

function generateStandaloneSvg(): string {
  let maxX = 900;
  let maxY = 600;
  visibleTables.value.forEach((t) => {
    const p = positions[t.table.table] ?? { x: 0, y: 0 };
    maxX = Math.max(maxX, p.x + CARD_WIDTH + 80);
    maxY = Math.max(maxY, p.y + cardHeight(t) + 80);
  });

  const edgeSvg = edges.value
    .map(
      (e) =>
        `<path d="${e.path}" fill="none" stroke="${e.isManual ? '#f59e0b' : '#3b82f6'}" stroke-width="2" ${
          e.isManual ? 'stroke-dasharray="6,4"' : ''
        } />`,
    )
    .join('\n');

  const cardSvg = visibleTables.value
    .map((t) => {
      const p = positions[t.table.table] ?? { x: 0, y: 0 };
      const h = cardHeight(t);
      const cols = t.columns
        .map(
          (c, i) =>
            `<text x="${p.x + 12}" y="${p.y + HEADER_HEIGHT + i * ROW_HEIGHT + 15}" fill="#e2e8f0" font-family="monospace" font-size="11">${
              c.isPrimaryKey ? '🔑 ' : ''
            }${c.name}: ${c.dataType}</text>`,
        )
        .join('\n');
      return `<g>
        <rect x="${p.x}" y="${p.y}" width="${CARD_WIDTH}" height="${h}" rx="8" fill="#0f172a" stroke="#334155" stroke-width="1.5" />
        <rect x="${p.x}" y="${p.y}" width="${CARD_WIDTH}" height="${HEADER_HEIGHT}" rx="8" fill="#1e293b" />
        <text x="${p.x + 12}" y="${p.y + 21}" fill="#60a5fa" font-family="sans-serif" font-weight="bold" font-size="12">${t.table.table}</text>
        ${cols}
      </g>`;
    })
    .join('\n');

  return `<svg xmlns="http://www.w3.org/2000/svg" width="${maxX}" height="${maxY}" viewBox="0 0 ${maxX} ${maxY}">
    <rect width="100%" height="100%" fill="#090e1a" />
    ${edgeSvg}
    ${cardSvg}
  </svg>`;
}

async function exportSvg() {
  const svg = generateStandaloneSvg();
  const saved = await saveTextContentDialog({
    defaultFileName: `${props.tab.database ?? 'schema'}_erd.svg`,
    extension: 'svg',
    content: svg,
  });
  if (saved) {
    toasts.push({ kind: 'success', title: 'ERD exported as SVG', detail: saved });
  }
}

async function exportPng() {
  const svg = generateStandaloneSvg();
  const blob = new Blob([svg], { type: 'image/svg+xml;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const img = new Image();
  img.onload = () => {
    const canvas = document.createElement('canvas');
    canvas.width = img.width;
    canvas.height = img.height;
    const ctx = canvas.getContext('2d');
    if (ctx) {
      ctx.drawImage(img, 0, 0);
      canvas.toBlob((pngBlob) => {
        if (!pngBlob) return;
        const dlUrl = URL.createObjectURL(pngBlob);
        const a = document.createElement('a');
        a.href = dlUrl;
        a.download = `${props.tab.database ?? 'schema'}_erd.png`;
        document.body.appendChild(a);
        a.click();
        document.body.removeChild(a);
        URL.revokeObjectURL(dlUrl);
        toasts.push({ kind: 'success', title: 'ERD exported as PNG' });
      }, 'image/png');
    }
    URL.revokeObjectURL(url);
  };
  img.src = url;
}
</script>

<template>
  <div
    class="h-full flex flex-col bg-slate-100 dark:bg-surface-950 text-xs select-none"
    @mousemove="onMouseMove"
    @mouseup="onMouseUp"
  >
    <!-- ERD Toolbar -->
    <div class="px-3 py-2 border-b border-slate-200 dark:border-slate-800 bg-white dark:bg-surface-900 flex items-center justify-between gap-2">
      <div class="flex items-center gap-1.5">
        <button
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1"
          @click="fetchErd"
        >
          <RefreshCw class="w-3.5 h-3.5" :class="loading ? 'animate-spin text-blue-500' : ''" />
          Refresh
        </button>
        <button
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1"
          @click="autoLayout"
        >
          <LayoutGrid class="w-3.5 h-3.5 text-blue-500" />
          Auto Layout
        </button>
        <button
          type="button"
          class="p-1.5 rounded-md border border-slate-300 dark:border-slate-700"
          title="Zoom Out"
          @click="zoom = Math.max(0.35, Number((zoom - 0.15).toFixed(2)))"
        >
          <ZoomOut class="w-3.5 h-3.5" />
        </button>
        <span class="px-2 font-mono text-[11px]">{{ Math.round(zoom * 100) }}%</span>
        <button
          type="button"
          class="p-1.5 rounded-md border border-slate-300 dark:border-slate-700"
          title="Zoom In"
          @click="zoom = Math.min(2.0, Number((zoom + 0.15).toFixed(2)))"
        >
          <ZoomIn class="w-3.5 h-3.5" />
        </button>
        <button
          type="button"
          class="p-1.5 rounded-md border border-slate-300 dark:border-slate-700"
          title="Reset Pan & Zoom"
          @click="pan.x = 30; pan.y = 30; zoom = 1"
        >
          <Maximize2 class="w-3.5 h-3.5" />
        </button>

        <button
          type="button"
          class="ml-2 px-2.5 py-1.5 rounded-md border border-amber-500/40 text-amber-600 dark:text-amber-400 hover:bg-amber-500/10 inline-flex items-center gap-1"
          @click="
            manualDraft.sourceTable = visibleTables[0]?.table.table ?? '';
            manualDraft.targetTable = visibleTables[1]?.table.table ?? visibleTables[0]?.table.table ?? '';
            manualModalOpen = true;
          "
        >
          <Plus class="w-3.5 h-3.5" />
          Virtual Relation
        </button>
      </div>

      <div class="flex items-center gap-2">
        <span class="text-slate-400 hidden lg:inline">
          {{ visibleTables.length }} table(s) · {{ diagram?.relations.length ?? 0 }} FK(s)
        </span>
        <button
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
          @click="exportSvg"
        >
          <Download class="w-3.5 h-3.5 text-emerald-500" />
          SVG
        </button>
        <button
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
          @click="exportPng"
        >
          <Download class="w-3.5 h-3.5 text-blue-500" />
          PNG
        </button>
      </div>
    </div>

    <IndeterminateBar :active="loading" />

    <div class="flex-1 min-h-0 flex overflow-hidden relative">
      <!-- Loading Overlay -->
      <div
        v-if="loading"
        class="absolute inset-0 z-30 bg-white/75 dark:bg-surface-950/75 backdrop-blur-xs flex items-center justify-center"
      >
        <div class="px-4 py-3 rounded-xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-lg flex items-center gap-3">
          <Loader2 class="w-5 h-5 animate-spin text-blue-500" />
          <div>
            <div class="font-semibold">Building Entity-Relationship Diagram…</div>
            <div v-if="activityStore.primaryElapsedLabel" class="font-mono text-[11px] text-blue-500">
              {{ activityStore.primaryElapsedLabel }}
            </div>
          </div>
        </div>
      </div>

      <!-- Left Table Filter Checklist -->
      <div class="w-48 border-r border-slate-200 dark:border-slate-800 bg-white dark:bg-surface-900 p-2.5 overflow-y-auto space-y-1.5 shrink-0">
        <div class="text-[10px] font-bold uppercase tracking-wider text-slate-400">Included Tables</div>
        <label
          v-for="t in diagram?.tables ?? []"
          :key="t.table.table"
          class="flex items-center gap-2 py-0.5 cursor-pointer truncate"
        >
          <input
            type="checkbox"
            :checked="!hiddenTables[t.table.table]"
            class="rounded"
            @change="hiddenTables[t.table.table] = !hiddenTables[t.table.table]"
          />
          <span class="truncate font-mono text-[11px]">{{ t.table.table }}</span>
        </label>
      </div>

      <!-- Interactive Pan & Zoom Canvas -->
      <div
        class="flex-1 relative overflow-hidden cursor-grab active:cursor-grabbing"
        style="background-image: radial-gradient(rgba(100,116,139,0.22) 1px, transparent 1px); background-size: 20px 20px;"
        @mousedown.self="startPanCanvas"
        @wheel.prevent="onWheel"
      >
        <div
          v-if="!loading && visibleTables.length === 0"
          class="h-full flex items-center justify-center text-slate-400"
        >
          No tables found in this database/schema.
        </div>

        <div
          class="origin-top-left absolute top-0 left-0"
          :style="{
            transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})`,
          }"
        >
          <!-- SVG Relation Lines -->
          <svg class="overflow-visible pointer-events-none absolute top-0 left-0 w-1 h-1">
            <g v-for="edge in edges" :key="edge.id">
              <path
                :d="edge.path"
                fill="none"
                :stroke="edge.isManual ? '#f59e0b' : '#3b82f6'"
                stroke-width="2"
                :stroke-dasharray="edge.isManual ? '6,4' : undefined"
              />
              <text
                :x="edge.midX"
                :y="edge.midY"
                text-anchor="middle"
                class="text-[9px] font-mono"
                :fill="edge.isManual ? '#f59e0b' : '#64748b'"
              >
                {{ edge.label }}
              </text>
            </g>
          </svg>

          <!-- Draggable Table Nodes -->
          <div
            v-for="node in visibleTables"
            :key="node.table.table"
            class="absolute rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-lg overflow-hidden"
            :style="{
              width: `${CARD_WIDTH}px`,
              left: `${positions[node.table.table]?.x ?? 0}px`,
              top: `${positions[node.table.table]?.y ?? 0}px`,
            }"
          >
            <div
              class="h-[34px] px-3 bg-slate-100 dark:bg-surface-850 border-b border-slate-200 dark:border-slate-800 flex items-center justify-between cursor-move font-semibold text-blue-600 dark:text-blue-400"
              @mousedown.stop="startDragTable(node.table.table, $event)"
            >
              <span class="truncate font-mono">{{ node.table.table }}</span>
              <span class="text-[10px] text-slate-400">{{ node.columns.length }}</span>
            </div>

            <div class="py-1 font-mono text-[11px]">
              <div
                v-for="col in node.columns"
                :key="col.name"
                class="h-[22px] px-2.5 flex items-center justify-between gap-2 hover:bg-slate-50 dark:hover:bg-slate-800/50"
              >
                <span class="flex items-center gap-1.5 truncate">
                  <KeyRound v-if="col.isPrimaryKey" class="w-3 h-3 text-amber-400 shrink-0" />
                  <Link2
                    v-else-if="diagram?.relations.some((r) => r.sourceTable === node.table.table && r.sourceColumns.includes(col.name))"
                    class="w-3 h-3 text-emerald-500 shrink-0"
                  />
                  <span class="truncate">{{ col.name }}</span>
                </span>
                <span class="text-[10px] text-slate-400 shrink-0">{{ col.dataType }}</span>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- User-Defined Virtual Relation Modal -->
    <div
      v-if="manualModalOpen"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/70 p-4"
    >
      <div class="w-full max-w-md rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 p-5 space-y-3 shadow-xl">
        <h3 class="text-sm font-semibold text-amber-500">Add Virtual (User-Defined) Relation</h3>
        <p class="text-[11px] text-slate-500">
          Draws a visual dashed line for documentation only without altering the database schema.
        </p>
        <div class="grid grid-cols-2 gap-2">
          <div>
            <label class="block text-[11px] mb-1">Source Table</label>
            <select
              v-model="manualDraft.sourceTable"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-1.5 font-mono"
            >
              <option v-for="t in visibleTables" :key="t.table.table" :value="t.table.table">
                {{ t.table.table }}
              </option>
            </select>
          </div>
          <div>
            <label class="block text-[11px] mb-1">Source Column</label>
            <input
              v-model="manualDraft.sourceColumn"
              type="text"
              placeholder="user_id"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-1.5 font-mono"
            />
          </div>
          <div>
            <label class="block text-[11px] mb-1">Target Table</label>
            <select
              v-model="manualDraft.targetTable"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-1.5 font-mono"
            >
              <option v-for="t in visibleTables" :key="t.table.table" :value="t.table.table">
                {{ t.table.table }}
              </option>
            </select>
          </div>
          <div>
            <label class="block text-[11px] mb-1">Target Column</label>
            <input
              v-model="manualDraft.targetColumn"
              type="text"
              placeholder="id"
              class="w-full rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-1.5 font-mono"
            />
          </div>
        </div>
        <div class="flex justify-end gap-2 pt-2">
          <button type="button" class="px-3 py-1.5 rounded border border-slate-300 dark:border-slate-700" @click="manualModalOpen = false">
            Cancel
          </button>
          <button type="button" class="px-3.5 py-1.5 rounded bg-amber-600 hover:bg-amber-500 text-white font-semibold" @click="addManualRelation">
            Add Virtual Line
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
