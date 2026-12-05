<script setup lang="ts">
import { reactive, watch } from 'vue';
import { X } from 'lucide-vue-next';
import { useSettingsStore } from '@/stores/settingsStore';
import { useToastStore } from '@/stores/toastStore';
import type { AppSettings } from '@/types/database';

const props = defineProps<{ open: boolean }>();
const emit = defineEmits<{ (e: 'close'): void }>();

const settingsStore = useSettingsStore();
const toasts = useToastStore();

const draft = reactive<AppSettings>({ ...settingsStore.settings });

watch(
  () => props.open,
  (isOpen) => {
    if (isOpen) {
      Object.assign(draft, settingsStore.settings);
    }
  },
);

async function save() {
  await settingsStore.update({ ...draft });
  toasts.push({ kind: 'success', title: 'Preferences saved' });
  emit('close');
}
</script>

<template>
  <div
    v-if="open"
    class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/70 backdrop-blur-xs p-4"
  >
    <div class="w-full max-w-lg rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl text-xs">
      <div class="px-5 py-3.5 border-b border-slate-200 dark:border-slate-800 flex items-center justify-between">
        <h2 class="text-sm font-semibold">Application Settings</h2>
        <button type="button" class="p-1 rounded hover:bg-slate-100 dark:hover:bg-slate-800" @click="emit('close')">
          <X class="w-4 h-4" />
        </button>
      </div>

      <div class="p-5 space-y-4">
        <div class="grid grid-cols-2 gap-3">
          <div>
            <label class="block font-medium mb-1">Theme</label>
            <select
              v-model="draft.theme"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
            >
              <option value="dark">Dark</option>
              <option value="light">Light</option>
              <option value="system">System</option>
            </select>
          </div>
          <div>
            <label class="block font-medium mb-1">Editor Font Size (px)</label>
            <input
              v-model.number="draft.editorFontSize"
              type="number"
              min="10"
              max="24"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
            />
          </div>
        </div>

        <div class="grid grid-cols-2 gap-3">
          <div>
            <label class="block font-medium mb-1">Default Row Limit</label>
            <input
              v-model.number="draft.defaultRowLimit"
              type="number"
              min="10"
              max="10000"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
            />
          </div>
          <div>
            <label class="block font-medium mb-1">Default Query Timeout (s)</label>
            <input
              v-model.number="draft.defaultQueryTimeoutSecs"
              type="number"
              min="1"
              max="3600"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
            />
          </div>
        </div>

        <div class="space-y-2 pt-1">
          <label class="flex items-center gap-2 cursor-pointer">
            <input v-model="draft.editorWordWrap" type="checkbox" class="rounded" />
            <span>Enable Word Wrap in Monaco SQL Editor</span>
          </label>
          <label class="flex items-center gap-2 cursor-pointer">
            <input v-model="draft.confirmRiskyQueries" type="checkbox" class="rounded" />
            <span>Require confirmation before running destructive SQL statements</span>
          </label>
          <label class="flex items-center gap-2 cursor-pointer">
            <input v-model="draft.excludeSensitiveHistory" type="checkbox" class="rounded" />
            <span>Exclude queries containing passwords / user secrets from Query History</span>
          </label>
        </div>
      </div>

      <div class="px-5 py-3 border-t border-slate-200 dark:border-slate-800 flex justify-end gap-2">
        <button
          type="button"
          class="px-3.5 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700"
          @click="emit('close')"
        >
          Cancel
        </button>
        <button
          type="button"
          class="px-4 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 text-white font-semibold"
          @click="save"
        >
          Save Settings
        </button>
      </div>
    </div>
  </div>
</template>
