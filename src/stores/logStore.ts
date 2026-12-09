import { invoke } from '@tauri-apps/api/core';
import { defineStore } from 'pinia';
import { computed, ref } from 'vue';
import { isTauriRuntime } from '@/services/platform';
import type { LogEntry } from '@/types/database';

export type AppLogLevel = 'INFO' | 'WARN' | 'ERROR';

const MAX_LOCAL_LOGS = 2000;

async function rawBackendCall<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (isTauriRuntime()) {
    return await invoke<T>(cmd, args);
  }
  const res = await fetch('/__phyds_rpc', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ cmd, args }),
  });
  if (!res.ok) {
    throw new Error(`RPC ${cmd} failed (${res.status})`);
  }
  return (await res.json()) as T;
}

export const useLogStore = defineStore('logs', () => {
  const entries = ref<LogEntry[]>([]);
  const drawerOpen = ref(false);
  const unreadErrors = ref(0);
  const loading = ref(false);

  const errorCount = computed(() => entries.value.filter((e) => e.level === 'ERROR').length);
  const warnCount = computed(() => entries.value.filter((e) => e.level === 'WARN').length);

  let lastDedupKey = '';
  let lastDedupAt = 0;

  function record(
    level: AppLogLevel,
    module: string,
    message: string,
    connectionName?: string | null,
  ) {
    const cleanMsg = message.trim();
    if (!cleanMsg) return;

    const now = Date.now();
    const dedupKey = `${level}|${module}|${cleanMsg}`;
    if (dedupKey === lastDedupKey && now - lastDedupAt < 1000) {
      return;
    }
    lastDedupKey = dedupKey;
    lastDedupAt = now;

    const entry: LogEntry = {
      id: crypto.randomUUID(),
      timestamp: new Date(now).toISOString(),
      level,
      module,
      connectionName: connectionName ?? null,
      message: cleanMsg,
    };

    entries.value.unshift(entry);
    if (entries.value.length > MAX_LOCAL_LOGS) {
      entries.value.length = MAX_LOCAL_LOGS;
    }
    if (level === 'ERROR' && !drawerOpen.value) {
      unreadErrors.value += 1;
    }

    // Persist to Rust backend log buffer without triggering callBackend recursion
    void rawBackendCall<void>('append_app_log', {
      level,
      module,
      connectionName: connectionName ?? null,
      message: cleanMsg,
    }).catch(() => {
      // ignore if backend is unreachable
    });
  }

  async function refreshFromBackend() {
    loading.value = true;
    try {
      const backendLogs = await rawBackendCall<LogEntry[]>('list_app_logs');
      entries.value = backendLogs;
    } catch {
      // keep existing local entries if backend temporarily busy
    } finally {
      loading.value = false;
    }
  }

  async function clear() {
    entries.value = [];
    unreadErrors.value = 0;
    try {
      await rawBackendCall<void>('clear_app_logs');
    } catch {
      // ignore
    }
  }

  function openDrawer() {
    drawerOpen.value = true;
    unreadErrors.value = 0;
    void refreshFromBackend();
  }

  function closeDrawer() {
    drawerOpen.value = false;
  }

  function toggleDrawer() {
    if (drawerOpen.value) closeDrawer();
    else openDrawer();
  }

  return {
    entries,
    drawerOpen,
    unreadErrors,
    loading,
    errorCount,
    warnCount,
    record,
    refreshFromBackend,
    clear,
    openDrawer,
    closeDrawer,
    toggleDrawer,
  };
});
