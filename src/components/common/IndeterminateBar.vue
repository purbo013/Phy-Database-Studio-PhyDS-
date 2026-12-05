<script setup lang="ts">
defineProps<{
  active: boolean;
  colorClass?: string;
}>();
</script>

<template>
  <div
    v-if="active"
    class="relative w-full h-0.5 overflow-hidden bg-blue-500/15 dark:bg-blue-400/15 pointer-events-none"
    role="progressbar"
    aria-busy="true"
  >
    <div
      class="absolute inset-y-0 w-2/5 rounded-full animate-indeterminate-bar"
      :class="colorClass ?? 'bg-gradient-to-r from-transparent via-blue-500 to-cyan-400'"
    />
  </div>
</template>
