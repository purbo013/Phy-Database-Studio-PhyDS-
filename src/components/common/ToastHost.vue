<script setup lang="ts">
import { AlertTriangle, CheckCircle2, Info, ShieldAlert, X } from 'lucide-vue-next';
import { useToastStore } from '@/stores/toastStore';

const toasts = useToastStore();
</script>

<template>
  <div class="fixed bottom-9 right-4 z-50 flex flex-col gap-2 max-w-md pointer-events-none">
    <div
      v-for="item in toasts.items"
      :key="item.id"
      class="pointer-events-auto rounded-xl border p-3 shadow-xl backdrop-blur-md text-xs flex items-start gap-2.5 bg-white/95 dark:bg-surface-900/95"
      :class="{
        'border-emerald-500/40': item.kind === 'success',
        'border-rose-500/40': item.kind === 'error',
        'border-amber-500/40': item.kind === 'warning',
        'border-blue-500/40': item.kind === 'info',
      }"
    >
      <CheckCircle2 v-if="item.kind === 'success'" class="w-4 h-4 text-emerald-500 shrink-0 mt-0.5" />
      <ShieldAlert v-else-if="item.kind === 'error'" class="w-4 h-4 text-rose-500 shrink-0 mt-0.5" />
      <AlertTriangle v-else-if="item.kind === 'warning'" class="w-4 h-4 text-amber-500 shrink-0 mt-0.5" />
      <Info v-else class="w-4 h-4 text-blue-500 shrink-0 mt-0.5" />

      <div class="flex-1 min-w-0 space-y-0.5">
        <div class="font-semibold">{{ item.title }}</div>
        <div v-if="item.detail" class="text-[11px] text-slate-500 dark:text-slate-400 break-all">
          {{ item.detail }}
        </div>
        <div v-if="item.suggestion" class="text-[11px] text-amber-500">
          {{ item.suggestion }}
        </div>
      </div>

      <button
        type="button"
        class="p-0.5 rounded text-slate-400 hover:text-slate-700 dark:hover:text-slate-200"
        @click="toasts.dismiss(item.id)"
      >
        <X class="w-3.5 h-3.5" />
      </button>
    </div>
  </div>
</template>
