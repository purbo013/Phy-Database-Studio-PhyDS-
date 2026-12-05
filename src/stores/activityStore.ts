import { defineStore } from 'pinia';
import { computed, ref } from 'vue';

export interface ActiveTask {
  id: string;
  label: string;
  startedAt: number;
}

export const useActivityStore = defineStore('activity', () => {
  const tasks = ref<ActiveTask[]>([]);
  const nowTick = ref<number>(Date.now());
  let timerHandle: ReturnType<typeof setInterval> | null = null;

  function ensureTicker() {
    if (timerHandle !== null) return;
    timerHandle = setInterval(() => {
      nowTick.value = Date.now();
      if (tasks.value.length === 0 && timerHandle !== null) {
        clearInterval(timerHandle);
        timerHandle = null;
      }
    }, 100);
  }

  function startTask(label: string): string {
    const id = crypto.randomUUID();
    const now = Date.now();
    nowTick.value = now;
    tasks.value.push({ id, label, startedAt: now });
    ensureTicker();
    return id;
  }

  function endTask(id: string) {
    tasks.value = tasks.value.filter((t) => t.id !== id);
  }

  async function track<T>(label: string, fn: () => Promise<T>): Promise<T> {
    const id = startTask(label);
    try {
      return await fn();
    } finally {
      endTask(id);
    }
  }

  const isBusy = computed(() => tasks.value.length > 0);

  const primaryTask = computed<ActiveTask | null>(
    () => tasks.value[tasks.value.length - 1] ?? null,
  );

  const primaryElapsedLabel = computed(() => {
    const task = primaryTask.value;
    if (!task) return '';
    const ms = Math.max(0, nowTick.value - task.startedAt);
    if (ms < 1000) return `${ms} ms`;
    return `${(ms / 1000).toFixed(1)}s`;
  });

  return {
    tasks,
    nowTick,
    isBusy,
    primaryTask,
    primaryElapsedLabel,
    startTask,
    endTask,
    track,
  };
});
