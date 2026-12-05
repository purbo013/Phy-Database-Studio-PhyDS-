<script setup lang="ts">
import { ref, watch } from 'vue';
import { Code, Filter, Plus, RotateCcw, Trash2 } from 'lucide-vue-next';
import { backendApi } from '@/services/api';
import type { ColumnMeta, FilterGroup, FilterRule } from '@/types/database';

const props = defineProps<{
  sessionId: string;
  columns: ColumnMeta[];
  modelValue: FilterGroup;
}>();

const emit = defineEmits<{
  (e: 'update:modelValue', value: FilterGroup): void;
  (e: 'apply'): void;
  (e: 'reset'): void;
}>();

const OPERATORS = [
  '=',
  '!=',
  '>',
  '>=',
  '<',
  '<=',
  'LIKE',
  'IN',
  'BETWEEN',
  'IS NULL',
  'IS NOT NULL',
];

const sqlPreview = ref<string>('');
const showSqlPreview = ref(false);

async function refreshPreview() {
  if (!props.modelValue.rules.length) {
    sqlPreview.value = '';
    return;
  }
  try {
    sqlPreview.value = await backendApi.previewFilterSql(props.sessionId, props.modelValue);
  } catch (e) {
    sqlPreview.value = String(e);
  }
}

watch(
  () => props.modelValue,
  () => {
    if (showSqlPreview.value) refreshPreview();
  },
  { deep: true },
);

function addRule() {
  const firstCol = props.columns[0]?.name ?? '';
  const nextRule: FilterRule = {
    id: crypto.randomUUID(),
    enabled: true,
    column: firstCol,
    operator: '=',
    value: '',
    secondValue: '',
  };
  emit('update:modelValue', {
    ...props.modelValue,
    rules: [...props.modelValue.rules, nextRule],
  });
}

function removeRule(id: string) {
  emit('update:modelValue', {
    ...props.modelValue,
    rules: props.modelValue.rules.filter((r) => r.id !== id),
  });
}

function toggleLogic() {
  emit('update:modelValue', {
    ...props.modelValue,
    logic: props.modelValue.logic === 'AND' ? 'OR' : 'AND',
  });
}
</script>

<template>
  <div class="border-b border-slate-200 dark:border-slate-800 bg-slate-50/80 dark:bg-surface-900 px-3 py-2 space-y-2 text-xs">
    <div class="flex items-center justify-between gap-2">
      <div class="flex items-center gap-2">
        <span class="inline-flex items-center gap-1 font-semibold text-slate-600 dark:text-slate-300">
          <Filter class="w-3.5 h-3.5 text-blue-500" />
          Filter Builder
        </span>
        <button
          type="button"
          class="px-2 py-0.5 rounded bg-blue-500/15 text-blue-600 dark:text-blue-400 font-mono font-bold text-[11px]"
          @click="toggleLogic"
        >
          {{ modelValue.logic }}
        </button>
        <button
          type="button"
          class="px-2 py-0.5 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-200/70 dark:hover:bg-slate-800 inline-flex items-center gap-1"
          @click="addRule"
        >
          <Plus class="w-3 h-3" />
          Add Condition
        </button>
      </div>

      <div class="flex items-center gap-1.5">
        <button
          type="button"
          class="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
          @click="
            showSqlPreview = !showSqlPreview;
            if (showSqlPreview) refreshPreview();
          "
        >
          <Code class="w-3 h-3" />
          Preview WHERE
        </button>
        <button
          type="button"
          class="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
          @click="emit('reset')"
        >
          <RotateCcw class="w-3 h-3" />
          Reset
        </button>
        <button
          type="button"
          class="px-3 py-1 rounded bg-blue-600 hover:bg-blue-500 text-white font-semibold"
          @click="emit('apply')"
        >
          Apply Filter
        </button>
      </div>
    </div>

    <div v-if="modelValue.rules.length > 0" class="space-y-1.5">
      <div
        v-for="rule in modelValue.rules"
        :key="rule.id"
        class="flex items-center gap-2"
      >
        <input v-model="rule.enabled" type="checkbox" class="rounded" />
        <select
          v-model="rule.column"
          class="rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-1 font-mono"
        >
          <option v-for="c in columns" :key="c.name" :value="c.name">
            {{ c.name }}
          </option>
        </select>

        <select
          v-model="rule.operator"
          class="rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-1 font-mono"
        >
          <option v-for="op in OPERATORS" :key="op" :value="op">{{ op }}</option>
        </select>

        <input
          v-if="rule.operator !== 'IS NULL' && rule.operator !== 'IS NOT NULL'"
          v-model="rule.value"
          type="text"
          :placeholder="rule.operator === 'IN' ? 'val1, val2, val3' : 'Value...'"
          class="flex-1 max-w-xs rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2.5 py-1 font-mono"
          @keyup.enter="emit('apply')"
        />

        <input
          v-if="rule.operator === 'BETWEEN'"
          v-model="rule.secondValue"
          type="text"
          placeholder="End value..."
          class="flex-1 max-w-xs rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2.5 py-1 font-mono"
          @keyup.enter="emit('apply')"
        />

        <button
          type="button"
          class="p-1 rounded text-rose-500 hover:bg-rose-500/15"
          @click="removeRule(rule.id)"
        >
          <Trash2 class="w-3.5 h-3.5" />
        </button>
      </div>
    </div>

    <div
      v-if="showSqlPreview && sqlPreview"
      class="p-2 rounded bg-slate-900 text-emerald-300 font-mono text-[11px]"
    >
      WHERE {{ sqlPreview }}
    </div>
  </div>
</template>
