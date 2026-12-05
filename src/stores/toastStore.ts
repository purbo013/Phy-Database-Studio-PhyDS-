import { defineStore } from 'pinia';
import { ref } from 'vue';

export interface ToastItem {
  id: string;
  kind: 'success' | 'error' | 'warning' | 'info';
  title: string;
  detail?: string | null;
  suggestion?: string | null;
}

export const useToastStore = defineStore('toasts', () => {
  const items = ref<ToastItem[]>([]);

  function push(toast: Omit<ToastItem, 'id'>, ttlMs = 5500) {
    const id = crypto.randomUUID();
    items.value.push({ id, ...toast });
    if (ttlMs > 0) {
      setTimeout(() => dismiss(id), ttlMs);
    }
  }

  function dismiss(id: string) {
    items.value = items.value.filter((t) => t.id !== id);
  }

  return { items, push, dismiss };
});
