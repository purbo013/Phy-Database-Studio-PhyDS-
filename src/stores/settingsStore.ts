import { defineStore } from 'pinia';
import { ref, watch } from 'vue';
import { backendApi } from '@/services/api';
import type { AppSettings } from '@/types/database';

export const useSettingsStore = defineStore('settings', () => {
  const settings = ref<AppSettings>({
    theme: 'dark',
    editorFontFamily: 'JetBrains Mono, Cascadia Code, Consolas, monospace',
    editorFontSize: 13,
    editorTabSize: 2,
    editorWordWrap: false,
    defaultRowLimit: 200,
    defaultQueryTimeoutSecs: 30,
    defaultAutoCommit: true,
    confirmRiskyQueries: true,
    historyRetentionDays: 90,
    excludeSensitiveHistory: true,
  });

  const isDark = ref(true);

  function applyTheme(theme: AppSettings['theme']) {
    const prefersDark =
      typeof window !== 'undefined' &&
      window.matchMedia?.('(prefers-color-scheme: dark)').matches;
    const dark = theme === 'dark' || (theme === 'system' && prefersDark);
    isDark.value = dark;
    if (typeof document !== 'undefined') {
      document.documentElement.classList.toggle('dark', dark);
    }
  }

  async function load() {
    try {
      const remote = await backendApi.getAppSettings();
      settings.value = remote;
      applyTheme(remote.theme);
    } catch {
      applyTheme(settings.value.theme);
    }
  }

  async function update(next: AppSettings) {
    const saved = await backendApi.saveAppSettings(next);
    settings.value = saved;
    applyTheme(saved.theme);
  }

  async function toggleDarkLight() {
    const nextTheme = isDark.value ? 'light' : 'dark';
    await update({ ...settings.value, theme: nextTheme });
  }

  watch(
    () => settings.value.theme,
    (t) => applyTheme(t),
    { immediate: true },
  );

  return {
    settings,
    isDark,
    load,
    update,
    toggleDarkLight,
  };
});
