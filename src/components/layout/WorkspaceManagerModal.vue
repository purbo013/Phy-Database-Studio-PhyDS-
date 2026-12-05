<script setup lang="ts">
import { ref, watch } from 'vue';
import { FolderOpen, Loader2, Save, Trash2, X } from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { useToastStore } from '@/stores/toastStore';
import { useWorkspaceStore } from '@/stores/workspaceStore';
import type { WorkspaceSession } from '@/types/database';

const props = defineProps<{ open: boolean }>();
const emit = defineEmits<{ (e: 'close'): void }>();

const workspaceStore = useWorkspaceStore();
const toasts = useToastStore();

const sessions = ref<WorkspaceSession[]>([]);
const nameDraft = ref('');
const loading = ref(false);
const replaceExisting = ref(true);

function tabCount(s: WorkspaceSession): number {
  try {
    return (JSON.parse(s.stateJson).sqlTabs ?? []).length;
  } catch {
    return 0;
  }
}

async function refresh() {
  loading.value = true;
  try {
    sessions.value = await backendApi.listWorkspaceSessions();
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loading.value = false;
  }
}

watch(
  () => props.open,
  (o) => {
    if (o) void refresh();
  },
);

async function saveCurrent() {
  const name = nameDraft.value.trim();
  if (!name) {
    toasts.push({ kind: 'warning', title: 'Enter a workspace name' });
    return;
  }
  loading.value = true;
  try {
    await backendApi.saveWorkspaceSession(name, workspaceStore.exportWorkspaceState());
    nameDraft.value = '';
    toasts.push({ kind: 'success', title: `Workspace “${name}” saved` });
    sessions.value = await backendApi.listWorkspaceSessions();
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loading.value = false;
  }
}

function restore(s: WorkspaceSession) {
  const n = workspaceStore.restoreWorkspaceState(s.stateJson, replaceExisting.value);
  if (n === 0) {
    toasts.push({ kind: 'warning', title: 'This workspace has no SQL tabs to restore' });
    return;
  }
  toasts.push({ kind: 'success', title: `Restored ${n} SQL tab(s) from “${s.name}”` });
  emit('close');
}

async function remove(s: WorkspaceSession) {
  loading.value = true;
  try {
    await backendApi.deleteWorkspaceSession(s.id);
    sessions.value = sessions.value.filter((x) => x.id !== s.id);
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    loading.value = false;
  }
}
</script>

<template>
  <div v-if="open" class="fixed inset-0 z-50 flex items-center justify-center bg-black/50 backdrop-blur-xs" @mousedown.self="emit('close')">
    <div class="w-[520px] max-h-[80vh] flex flex-col rounded-2xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl text-xs overflow-hidden">
      <IndeterminateBar :active="loading" />
      <div class="px-5 py-3 border-b border-slate-200 dark:border-slate-800 flex items-center justify-between">
        <span class="font-bold text-sm inline-flex items-center gap-2"><FolderOpen class="w-4 h-4 text-blue-500" /> Workspaces</span>
        <button type="button" class="p-1 rounded hover:bg-slate-200 dark:hover:bg-slate-800" @click="emit('close')"><X class="w-4 h-4" /></button>
      </div>

      <div class="p-4 space-y-3 overflow-y-auto">
        <div class="flex items-center gap-2">
          <input v-model="nameDraft" type="text" placeholder="Workspace name (e.g. Billing project)" class="flex-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-1.5" @keydown.enter="saveCurrent" />
          <button type="button" class="px-3 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 text-white font-semibold inline-flex items-center gap-1.5 disabled:opacity-50" :disabled="loading" @click="saveCurrent">
            <Loader2 v-if="loading" class="w-3.5 h-3.5 animate-spin" />
            <Save v-else class="w-3.5 h-3.5" /> Save current
          </button>
        </div>
        <p class="text-slate-400">
          Saves your SQL editor tabs (text, target database, title). Connection passwords are never stored in a workspace;
          avoid pasting secrets into SQL tabs you intend to save.
        </p>

        <label class="flex items-center gap-1.5 cursor-pointer">
          <input v-model="replaceExisting" type="checkbox" class="rounded" /> Replace open (unpinned) SQL tabs when restoring
        </label>

        <div v-if="sessions.length === 0 && !loading" class="py-6 text-center text-slate-400">No saved workspaces yet.</div>
        <div v-for="s in sessions" :key="s.id" class="px-3 py-2 rounded-xl border border-slate-200 dark:border-slate-800 flex items-center justify-between">
          <div class="min-w-0">
            <div class="font-semibold truncate">{{ s.name }}</div>
            <div class="text-slate-400">{{ tabCount(s) }} SQL tab(s) · {{ new Date(s.updatedAt).toLocaleString() }}</div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button type="button" class="px-2.5 py-1 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 font-semibold" @click="restore(s)">Restore</button>
            <button type="button" title="Delete workspace" class="p-1.5 rounded hover:bg-rose-500/20 text-rose-500" @click="remove(s)"><Trash2 class="w-3.5 h-3.5" /></button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
