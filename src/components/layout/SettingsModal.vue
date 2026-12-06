<script setup lang="ts">
import { reactive, ref, watch } from 'vue';
import { Download, Loader2, Lock, ShieldCheck, Upload, X } from 'lucide-vue-next';
import { backendApi, normalizeAppError } from '@/services/api';
import {
  parseHeidiConfigTxt,
  parseSqlyogSycs,
  type ImportedConnectionEntry,
} from '@/services/connectionImporters';
import { openTextFileDialog, saveTextContentDialog } from '@/services/platform';
import { useAppLockStore } from '@/stores/appLockStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useSettingsStore } from '@/stores/settingsStore';
import { useToastStore } from '@/stores/toastStore';
import type { AppSettings, ConnectionInput } from '@/types/database';

const props = defineProps<{ open: boolean }>();
const emit = defineEmits<{ (e: 'close'): void }>();

const appLock = useAppLockStore();
const connStore = useConnectionStore();
const settingsStore = useSettingsStore();
const toasts = useToastStore();

const pinDraft = ref('');
const pinIdleDraft = ref<number>(appLock.idleMinutes);

async function saveAppLockPin() {
  try {
    await appLock.enablePin(pinDraft.value, pinIdleDraft.value);
    pinDraft.value = '';
    toasts.push({ kind: 'success', title: 'App Lock PIN saved' });
  } catch (e) {
    toasts.push({ kind: 'warning', title: normalizeAppError(e).message });
  }
}

function removeAppLockPin() {
  appLock.disablePin();
  pinDraft.value = '';
  toasts.push({ kind: 'info', title: 'App Lock PIN disabled' });
}

const draft = reactive<AppSettings>({ ...settingsStore.settings });
const transferringProfiles = ref(false);
const includeSecretsOnExport = ref(true);
const masterPwdPrompt = ref<{
  mode: 'export' | 'import';
  password: string;
  confirmPassword: string;
  pendingJson?: string;
} | null>(null);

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

async function exportConnectionsJson() {
  if (includeSecretsOnExport.value) {
    masterPwdPrompt.value = { mode: 'export', password: '', confirmPassword: '' };
    return;
  }
  const groupNameById = new Map(connStore.groups.map((g) => [g.id, g.name]));
  const payload = {
    format: 'phyds-connections',
    version: 1,
    exportedAt: new Date().toISOString(),
    note: 'Passwords, SSH passphrases, and vault secrets are intentionally excluded.',
    groups: connStore.groups.map((g) => ({
      name: g.name,
      color: g.color ?? '#64748b',
    })),
    profiles: connStore.profiles.map((p) => ({
      name: p.name,
      groupName: p.groupId ? groupNameById.get(p.groupId) ?? null : null,
      color: p.color,
      isFavorite: p.isFavorite,
      engine: p.engine,
      host: p.host,
      port: p.port,
      username: p.username,
      defaultDatabase: p.defaultDatabase ?? null,
      filePath: p.filePath ?? null,
      createIfMissing: p.createIfMissing,
      sslMode: p.sslMode,
      sslCaCertPath: p.sslCaCertPath ?? null,
      charset: p.charset ?? null,
      connectTimeoutSecs: p.connectTimeoutSecs,
      queryTimeoutSecs: p.queryTimeoutSecs,
      readOnly: p.readOnly,
      confirmDestructive: p.confirmDestructive,
      requiresVpn: p.requiresVpn,
      notes: p.notes ?? null,
      ssh: { ...p.ssh },
      options: { ...p.options },
    })),
  };

  const saved = await saveTextContentDialog({
    defaultFileName: 'phyds-connections.json',
    extension: 'json',
    content: JSON.stringify(payload, null, 2),
  });
  if (saved) {
    toasts.push({
      kind: 'success',
      title: `Exported ${payload.profiles.length} connection(s) (without secrets)`,
      detail: saved,
    });
  }
}

async function importExternalEntries(entries: ImportedConnectionEntry[], sourceLabel: string) {
  transferringProfiles.value = true;
  try {
    const groupIdByName = new Map<string, string>(
      connStore.groups.map((g) => [g.name.toLowerCase(), g.id]),
    );
    const existingKeys = new Set(
      connStore.profiles.map(
        (p) => `${p.name.toLowerCase()}|${p.engine}|${p.host}|${p.port}|${p.filePath ?? ''}`,
      ),
    );

    let imported = 0;
    let skipped = 0;
    for (const entry of entries) {
      const item = entry.input;
      const dedupKey = `${item.name.toLowerCase()}|${item.engine}|${item.host}|${item.port}|${item.filePath ?? ''}`;
      if (existingKeys.has(dedupKey)) {
        skipped++;
        continue;
      }
      const groupKey = entry.groupName.trim().toLowerCase();
      let groupId = groupIdByName.get(groupKey) ?? null;
      if (!groupId && entry.groupName.trim()) {
        const created = await backendApi.saveConnectionGroup(entry.groupName.trim(), item.color);
        groupId = created.id;
        groupIdByName.set(groupKey, created.id);
      }
      await backendApi.saveConnectionProfile({ ...item, groupId });
      existingKeys.add(dedupKey);
      imported++;
    }

    await connStore.loadAll();
    toasts.push({
      kind: 'success',
      title: `Imported ${imported} ${sourceLabel} connection(s)${skipped > 0 ? ` (${skipped} skipped)` : ''}`,
      detail: 'Passwords were imported securely into your OS Credential Vault.',
    });
  } finally {
    transferringProfiles.value = false;
  }
}

async function importConnectionsJson() {
  const file = await openTextFileDialog(['json', 'sycs', 'txt']);
  if (!file) return;
  try {
    const lowerName = file.name.toLowerCase();
    if (lowerName.endsWith('.sycs') || file.content.trimStart().startsWith('<')) {
      const entries = parseSqlyogSycs(file.content);
      if (entries.length === 0) {
        throw new Error('No connections found in SQLyog (.sycs) file.');
      }
      await importExternalEntries(entries, 'SQLyog');
      return;
    }
    if (lowerName.endsWith('.txt') || file.content.includes('<|||>')) {
      const entries = parseHeidiConfigTxt(file.content);
      if (entries.length === 0) {
        throw new Error('No connections found in HeidiSQL config (.txt) file.');
      }
      await importExternalEntries(entries, 'HeidiSQL');
      return;
    }

    const parsed = JSON.parse(file.content);
    if (parsed?.format === 'phyds-connections-encrypted') {
      masterPwdPrompt.value = {
        mode: 'import',
        password: '',
        confirmPassword: '',
        pendingJson: file.content,
      };
      return;
    }
    if (!parsed || !Array.isArray(parsed.profiles)) {
      throw new Error('Invalid PhyDS connections JSON file (missing profiles array).');
    }
    transferringProfiles.value = true;

    // Ensure groups exist by name
    const groupIdByName = new Map<string, string>(
      connStore.groups.map((g) => [g.name.toLowerCase(), g.id]),
    );
    if (Array.isArray(parsed.groups)) {
      for (const g of parsed.groups) {
        if (!g?.name || typeof g.name !== 'string') continue;
        const key = g.name.trim().toLowerCase();
        if (!groupIdByName.has(key)) {
          const created = await backendApi.saveConnectionGroup(
            g.name.trim(),
            typeof g.color === 'string' ? g.color : '#64748b',
          );
          groupIdByName.set(key, created.id);
        }
      }
    }

    const existingKeys = new Set(
      connStore.profiles.map(
        (p) => `${p.name.toLowerCase()}|${p.engine}|${p.host}|${p.port}|${p.filePath ?? ''}`,
      ),
    );

    let imported = 0;
    let skipped = 0;
    for (const item of parsed.profiles) {
      if (!item?.name || !item?.engine) {
        skipped++;
        continue;
      }
      const dedupKey = `${String(item.name).toLowerCase()}|${item.engine}|${item.host ?? ''}|${item.port ?? 0}|${item.filePath ?? ''}`;
      if (existingKeys.has(dedupKey)) {
        skipped++;
        continue;
      }
      const groupId =
        typeof item.groupName === 'string'
          ? groupIdByName.get(item.groupName.trim().toLowerCase()) ?? null
          : null;
      const input: ConnectionInput = {
        id: null,
        name: String(item.name),
        groupId,
        color: typeof item.color === 'string' ? item.color : '#3b82f6',
        isFavorite: Boolean(item.isFavorite),
        engine: item.engine,
        host: String(item.host ?? '127.0.0.1'),
        port: Number(item.port ?? 3306),
        username: String(item.username ?? ''),
        defaultDatabase: item.defaultDatabase ?? null,
        filePath: item.filePath ?? null,
        createIfMissing: Boolean(item.createIfMissing),
        sslMode: item.sslMode ?? 'prefer',
        sslCaCertPath: item.sslCaCertPath ?? null,
        charset: item.charset ?? null,
        connectTimeoutSecs: Number(item.connectTimeoutSecs ?? 10),
        queryTimeoutSecs: Number(item.queryTimeoutSecs ?? 30),
        readOnly: Boolean(item.readOnly),
        confirmDestructive: item.confirmDestructive !== false,
        requiresVpn: Boolean(item.requiresVpn),
        notes: typeof item.notes === 'string' ? item.notes : null,
        ssh: item.ssh ?? {
          enabled: false,
          host: '',
          port: 22,
          username: '',
          authType: 'password',
          strictHostKeyCheck: true,
        },
        options: item.options ?? {},
      };
      await backendApi.saveConnectionProfile(input);
      existingKeys.add(dedupKey);
      imported++;
    }

    await connStore.loadAll();
    toasts.push({
      kind: 'success',
      title: `Imported ${imported} connection(s)${skipped > 0 ? ` (${skipped} skipped)` : ''}`,
      detail: 'Passwords are not stored in JSON backups — edit each connection to set its password.',
    });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    transferringProfiles.value = false;
  }
}

async function submitMasterPassword() {
  if (!masterPwdPrompt.value) return;
  const { mode, password, confirmPassword, pendingJson } = masterPwdPrompt.value;
  if (password.length < 4) {
    toasts.push({ kind: 'warning', title: 'Master password must be at least 4 characters' });
    return;
  }
  if (mode === 'export' && password !== confirmPassword) {
    toasts.push({ kind: 'warning', title: 'Master passwords do not match' });
    return;
  }

  transferringProfiles.value = true;
  try {
    if (mode === 'export') {
      const encryptedJson = await backendApi.exportConnectionsEncrypted(password);
      masterPwdPrompt.value = null;
      const saved = await saveTextContentDialog({
        defaultFileName: 'phyds-connections-encrypted.json',
        extension: 'json',
        content: encryptedJson,
      });
      if (saved) {
        toasts.push({
          kind: 'success',
          title: `Exported ${connStore.profiles.length} encrypted connection(s) with passwords`,
          detail: saved,
        });
      }
    } else if (pendingJson) {
      const res = await backendApi.importConnectionsEncrypted(pendingJson, password);
      masterPwdPrompt.value = null;
      await connStore.loadAll();
      toasts.push({
        kind: 'success',
        title: `Imported ${res.imported} connection(s) with passwords${res.skipped > 0 ? ` (${res.skipped} skipped)` : ''}`,
        detail: 'Credentials were restored directly into your OS Credential Vault.',
      });
    }
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    transferringProfiles.value = false;
  }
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

        <!-- Connection Profiles Backup (No Secrets) -->
        <div class="pt-3 border-t border-slate-200 dark:border-slate-800 space-y-2">
          <div class="flex items-center justify-between">
            <div>
              <div class="font-semibold text-slate-700 dark:text-slate-200">
                Connection Profiles Backup
              </div>
              <div class="text-[11px] text-slate-400 flex items-center gap-1 mt-0.5">
                <ShieldCheck class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
                <span>
                  {{
                    includeSecretsOnExport
                      ? 'AES-256-GCM encrypted backup — includes DB & SSH passwords safely.'
                      : 'Metadata only — passwords are excluded and must be re-entered after import.'
                  }}
                </span>
              </div>
            </div>
          </div>
          <label class="flex items-center gap-2 cursor-pointer text-[11px]">
            <input v-model="includeSecretsOnExport" type="checkbox" class="rounded" />
            <span>Include passwords (encrypt with Master Password)</span>
          </label>
          <div class="flex items-center gap-2 pt-1">
            <button
              type="button"
              :disabled="transferringProfiles"
              class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1.5 font-medium"
              @click="exportConnectionsJson"
            >
              <Download class="w-3.5 h-3.5 text-sky-500" />
              Export Connections (.json)
            </button>
            <button
              type="button"
              :disabled="transferringProfiles"
              class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1.5 font-medium"
              @click="importConnectionsJson"
            >
              <Loader2 v-if="transferringProfiles" class="w-3.5 h-3.5 animate-spin text-blue-500" />
              <Upload v-else class="w-3.5 h-3.5 text-emerald-500" />
              Import (.json / .sycs / HeidiSQL)
            </button>
          </div>
        </div>

        <div class="border-t border-slate-200 dark:border-slate-800 pt-3 space-y-2">
          <div class="flex items-center justify-between">
            <div class="font-semibold text-slate-700 dark:text-slate-200 flex items-center gap-1.5">
              <Lock class="w-3.5 h-3.5 text-amber-500" />
              Local App Lock (PIN)
            </div>
            <span
              class="text-[10px] font-semibold px-1.5 py-0.5 rounded"
              :class="appLock.isEnabled ? 'bg-emerald-500/15 text-emerald-500' : 'bg-slate-200 dark:bg-slate-800 text-slate-400'"
            >
              {{ appLock.isEnabled ? 'Enabled' : 'Disabled' }}
            </span>
          </div>
          <p class="text-[11px] text-slate-500">
            Optionally require a local PIN (stored as salted SHA-256 hash) on startup or after idle timeout.
          </p>
          <div class="flex items-center gap-2">
            <input
              v-model="pinDraft"
              type="password"
              :placeholder="appLock.isEnabled ? 'New PIN (min. 4 chars)' : 'Set PIN (min. 4 chars)'"
              class="flex-1 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2.5 py-1.5 font-mono"
            />
            <select
              v-model.number="pinIdleDraft"
              class="rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-2 py-1.5"
              @change="appLock.isEnabled && appLock.updateIdleMinutes(pinIdleDraft)"
            >
              <option :value="0">Manual only</option>
              <option :value="5">5 min idle</option>
              <option :value="15">15 min idle</option>
              <option :value="30">30 min idle</option>
            </select>
            <button
              type="button"
              :disabled="pinDraft.trim().length < 4"
              class="px-3 py-1.5 rounded-lg bg-amber-600 hover:bg-amber-500 disabled:opacity-40 text-white font-semibold"
              @click="saveAppLockPin"
            >
              {{ appLock.isEnabled ? 'Update PIN' : 'Enable PIN' }}
            </button>
            <button
              v-if="appLock.isEnabled"
              type="button"
              class="px-2.5 py-1.5 rounded-lg border border-rose-500/40 text-rose-500 hover:bg-rose-500/10 font-medium"
              @click="removeAppLockPin"
            >
              Disable
            </button>
          </div>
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
    <!-- Master Password Prompt Modal (Encrypted Export / Import) -->
    <div
      v-if="masterPwdPrompt"
      class="fixed inset-0 z-60 flex items-center justify-center bg-slate-950/75 p-4"
      @click="masterPwdPrompt = null"
    >
      <form
        class="w-full max-w-sm rounded-xl border border-blue-500/40 bg-white dark:bg-surface-900 p-5 space-y-3.5 shadow-2xl text-xs"
        @click.stop
        @submit.prevent="submitMasterPassword"
      >
        <div class="flex items-center gap-2 text-blue-600 dark:text-blue-400">
          <Lock class="w-4 h-4 shrink-0" />
          <h3 class="text-sm font-bold">
            {{ masterPwdPrompt.mode === 'export' ? 'Set Master Password' : 'Enter Master Password' }}
          </h3>
        </div>
        <p class="text-[11px] text-slate-400">
          {{
            masterPwdPrompt.mode === 'export'
              ? 'Your connections and passwords will be encrypted with AES-256-GCM (PBKDF2-HMAC-SHA256). Remember this password to import later.'
              : 'Enter the Master Password used when exporting this encrypted PhyDS backup.'
          }}
        </p>

        <div class="space-y-2">
          <input
            v-model="masterPwdPrompt.password"
            type="password"
            autofocus
            placeholder="Master password (min. 4 characters)"
            class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 focus:outline-none focus:border-blue-500"
          />
          <input
            v-if="masterPwdPrompt.mode === 'export'"
            v-model="masterPwdPrompt.confirmPassword"
            type="password"
            placeholder="Confirm master password"
            class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 focus:outline-none focus:border-blue-500"
          />
        </div>

        <div class="flex justify-end gap-2 pt-1">
          <button
            type="button"
            class="px-3 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700"
            :disabled="transferringProfiles"
            @click="masterPwdPrompt = null"
          >
            Cancel
          </button>
          <button
            type="submit"
            :disabled="transferringProfiles"
            class="px-4 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 disabled:opacity-60 text-white font-semibold inline-flex items-center gap-1.5"
          >
            <Loader2 v-if="transferringProfiles" class="w-3.5 h-3.5 animate-spin" />
            <span>{{ masterPwdPrompt.mode === 'export' ? 'Encrypt & Export' : 'Decrypt & Import' }}</span>
          </button>
        </div>
      </form>
    </div>
  </div>
</template>
