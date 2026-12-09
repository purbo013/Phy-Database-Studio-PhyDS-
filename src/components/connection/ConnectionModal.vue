<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue';
import { pickLocalPathDialog, saveTextContentDialog } from '@/services/platform';
import {
  CheckCircle2,
  Copy,
  Database,
  Download,
  FolderOpen,
  Globe,
  KeyRound,
  Loader2,
  Network,
  ShieldAlert,
  ShieldCheck,
  Terminal,
  X,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import type {
  ConnectionInput,
  ConnectionProfile,
  DatabaseEngine,
  GeneratedHttpTunnelScript,
  HttpTunnelConfig,
  StructuredAppError,
  VpnConfig,
  VpnProvider,
  VpnToolsDetection,
} from '@/types/database';

const props = defineProps<{
  open: boolean;
  editingProfile?: ConnectionProfile | null;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'connected'): void;
}>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const toasts = useToastStore();

const activeTab = ref<'general' | 'vpn' | 'ssh' | 'http' | 'ssl' | 'safety'>('general');
const generatedScript = ref<GeneratedHttpTunnelScript | null>(null);
const generatingScript = ref(false);
const testingDb = ref(false);
const testingSsh = ref(false);
const testingVpn = ref(false);
const vpnTools = ref<VpnToolsDetection | null>(null);
const pasteVpnConfig = ref(false);
const savingOnly = ref(false);
const savingConnect = ref(false);
const isModalBusy = computed(
  () =>
    testingDb.value ||
    testingSsh.value ||
    testingVpn.value ||
    savingOnly.value ||
    savingConnect.value,
);
const busyMessage = computed(() => {
  if (testingVpn.value) {
    return `Testing isolated Local VPN/Proxy (${form.vpn?.provider || 'vpn'})…`;
  }
  if (testingSsh.value) {
    return `Testing SSH Tunnel to ${form.ssh.host || 'server'}:${form.ssh.port || 22}…`;
  }
  if (testingDb.value) {
    const viaParts: string[] = [];
    if (form.vpn?.enabled && form.vpn.provider !== 'none') viaParts.push(`Local ${form.vpn.provider}`);
    if (form.ssh.enabled) viaParts.push('SSH Tunnel');
    return form.engine === 'sqlite'
      ? 'Verifying SQLite database file…'
      : `Testing ${form.engine.toUpperCase()} connection to ${form.host}:${form.port}${viaParts.length ? ` (via ${viaParts.join(' + ')})` : ''}…`;
  }
  if (savingConnect.value) {
    return `Saving profile & opening live session to ${form.engine === 'sqlite' ? (form.filePath || 'SQLite') : `${form.host}:${form.port}`}…`;
  }
  if (savingOnly.value) {
    return 'Saving connection profile & storing credentials in OS Vault…';
  }
  return '';
});

const testSuccessMsg = ref<string | null>(null);
const testError = ref<StructuredAppError | null>(null);

const COLORS = ['#3b82f6', '#10b981', '#f59e0b', '#ef4444', '#8b5cf6', '#ec4899', '#06b6d4'];

function defaultHttpTunnel(): HttpTunnelConfig {
  return {
    enabled: false,
    url: '',
    timeoutSecs: 30,
    useSocket: false,
    socketPath: '',
    allowInsecureHttp: false,
    verifyTls: true,
  };
}

function defaultVpnConfig(): VpnConfig {
  return {
    enabled: false,
    provider: 'wireguard',
    configFilePath: '',
    proxyHost: '127.0.0.1',
    proxyPort: 1080,
    username: '',
    controlUrl: '',
    binaryPath: '',
    openvpnMode: 'docker',
    timeoutSecs: 25,
  };
}

function defaultDraft(): ConnectionInput {
  return {
    id: null,
    name: '',
    groupId: connStore.groups[0]?.id ?? null,
    color: '#3b82f6',
    isFavorite: false,
    engine: 'mysql',
    host: '127.0.0.1',
    port: 3306,
    username: 'root',
    dbPassword: '',
    clearDbPassword: false,
    defaultDatabase: '',
    filePath: '',
    createIfMissing: true,
    sslMode: 'prefer',
    sslCaCertPath: '',
    charset: 'utf8mb4',
    connectTimeoutSecs: 15,
    queryTimeoutSecs: 30,
    readOnly: false,
    confirmDestructive: true,
    requiresVpn: false,
    notes: '',
    ssh: {
      enabled: false,
      host: '',
      port: 22,
      username: 'ubuntu',
      authMethod: 'password',
      privateKeyPath: '',
      strictHostKeyChecking: true,
      jumpHost: '',
      jumpPort: 22,
      jumpUsername: '',
      jumpAuthMethod: 'password',
      jumpPrivateKeyPath: '',
      keepaliveSecs: 30,
    },
    sshPassword: '',
    sshPassphrase: '',
    jumpSecret: '',
    httpTunnel: defaultHttpTunnel(),
    httpTunnelSecret: '',
    vpn: defaultVpnConfig(),
    vpnSecret: '',
    vpnConfigText: '',
    options: {},
  };
}

const form = reactive<ConnectionInput>(defaultDraft());
const showJumpHost = ref(false);
const pastePrivateKey = ref(false);

watch(
  () => [props.open, props.editingProfile] as const,
  ([isOpen, prof]) => {
    if (!isOpen) return;
    testSuccessMsg.value = null;
    testError.value = null;
    generatedScript.value = null;
    activeTab.value = 'general';

    if (prof) {
      Object.assign(form, {
        id: prof.id,
        name: prof.name,
        groupId: prof.groupId ?? null,
        color: prof.color,
        isFavorite: prof.isFavorite,
        engine: prof.engine,
        host: prof.host,
        port: prof.port,
        username: prof.username,
        dbPassword: '',
        clearDbPassword: false,
        defaultDatabase: prof.defaultDatabase ?? '',
        filePath: prof.filePath ?? '',
        createIfMissing: prof.createIfMissing,
        sslMode: prof.sslMode,
        sslCaCertPath: prof.sslCaCertPath ?? '',
        charset: prof.charset ?? '',
        connectTimeoutSecs: prof.connectTimeoutSecs,
        queryTimeoutSecs: prof.queryTimeoutSecs,
        readOnly: prof.readOnly,
        confirmDestructive: prof.confirmDestructive,
        requiresVpn: prof.requiresVpn ?? false,
        notes: prof.notes ?? '',
        ssh: { ...prof.ssh },
        sshPassword: '',
        sshPassphrase: '',
        jumpSecret: '',
        httpTunnel: { ...defaultHttpTunnel(), ...(prof.httpTunnel ?? {}) },
        httpTunnelSecret: '',
        vpn: {
          ...defaultVpnConfig(),
          ...(prof.vpn ?? {}),
          provider: prof.vpn?.provider && prof.vpn.provider !== 'none' ? prof.vpn.provider : 'wireguard',
        },
        vpnSecret: '',
        vpnConfigText: '',
        options: { ...prof.options },
      });
      showJumpHost.value = Boolean(prof.ssh.jumpHost);
      pastePrivateKey.value = Boolean(prof.ssh.privateKeyPath?.includes('BEGIN '));
      pasteVpnConfig.value = Boolean(prof.hasVpnConfigText && !prof.vpn?.configFilePath);
    } else {
      Object.assign(form, defaultDraft());
      showJumpHost.value = false;
      pastePrivateKey.value = false;
      pasteVpnConfig.value = false;
    }
    if (!vpnTools.value) {
      backendApi.detectVpnTools().then((t) => { vpnTools.value = t; }).catch(() => {});
    }
  },
  { immediate: true },
);

const supportsHttpTunnel = computed(() =>
  ['mysql', 'mariadb', 'postgres', 'cockroachdb'].includes(form.engine),
);

function onToggleHttpTunnel() {
  if (form.httpTunnel?.enabled) {
    form.ssh.enabled = false;
    if (form.vpn) form.vpn.enabled = false;
  }
}

function onToggleVpn() {
  if (form.vpn?.enabled) {
    if (form.vpn.provider === 'none') form.vpn.provider = 'wireguard';
    if (form.httpTunnel) form.httpTunnel.enabled = false;
  }
}

function onSelectVpnProvider(provider: VpnProvider) {
  if (!form.vpn) return;
  form.vpn.provider = provider;
  if (provider === 'socks5' && (!form.vpn.proxyPort || form.vpn.proxyPort === 8080 || form.vpn.proxyPort === 1055)) {
    form.vpn.proxyPort = 1080;
  } else if (provider === 'http_proxy' && (!form.vpn.proxyPort || form.vpn.proxyPort === 1080 || form.vpn.proxyPort === 1055)) {
    form.vpn.proxyPort = 8080;
  } else if (provider === 'tailscale' && (!form.vpn.proxyPort || form.vpn.proxyPort === 1080 || form.vpn.proxyPort === 8080)) {
    form.vpn.proxyPort = 1055;
  }
}

async function browseVpnConfigFile() {
  if (!form.vpn) return;
  const isWg = form.vpn.provider === 'wireguard';
  const selected = await pickLocalPathDialog({
    title: isWg ? 'Select WireGuard Config (.conf)' : 'Select OpenVPN Config (.ovpn)',
    extensions: isWg ? ['conf'] : ['ovpn', 'conf'],
    placeholder: isWg ? 'C:\\vpn\\wg0.conf' : 'C:\\vpn\\client.ovpn',
  });
  if (selected) {
    form.vpn.configFilePath = selected;
    pasteVpnConfig.value = false;
  }
}

async function handleTestVpn() {
  testingVpn.value = true;
  testSuccessMsg.value = null;
  testError.value = null;
  try {
    const res = await backendApi.testVpnConfig(buildPayload());
    const warnSuffix = res.warnings.length ? ` — Note: ${res.warnings[0]}` : '';
    testSuccessMsg.value = `${res.summary} (${res.latencyMs} ms)${warnSuffix}`;
  } catch (e) {
    testError.value = normalizeAppError(e);
  } finally {
    testingVpn.value = false;
  }
}

async function handleGenerateTunnelScript() {
  generatingScript.value = true;
  try {
    const res = await backendApi.generateHttpTunnelScript(
      form.httpTunnelSecret?.trim() || null,
    );
    generatedScript.value = res;
    form.httpTunnelSecret = res.secretHex;
    toasts.push({
      kind: 'success',
      title: 'Generated hardened PHP tunnel script & 256-bit key',
      detail: `Suggested filename: ${res.suggestedFilename}`,
    });
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  } finally {
    generatingScript.value = false;
  }
}

async function copyTunnelScript() {
  if (!generatedScript.value) return;
  await navigator.clipboard.writeText(generatedScript.value.phpScript);
  toasts.push({ kind: 'info', title: 'Copied PHP tunnel script to clipboard' });
}

async function saveTunnelScript() {
  if (!generatedScript.value) return;
  const saved = await saveTextContentDialog({
    defaultFileName: generatedScript.value.suggestedFilename,
    extension: 'php',
    content: generatedScript.value.phpScript,
  });
  if (saved) {
    toasts.push({ kind: 'success', title: 'Saved PHP tunnel script', detail: saved });
  }
}

function onEngineChange(engine: DatabaseEngine) {
  form.engine = engine;
  if (engine === 'mysql' || engine === 'mariadb') {
    form.port = 3306;
    if (!form.username) form.username = 'root';
    if (!form.charset) form.charset = 'utf8mb4';
  } else if (engine === 'postgres') {
    form.port = 5432;
    if (!form.username || form.username === 'root') form.username = 'postgres';
  } else if (engine === 'cockroachdb') {
    form.port = 26257;
    if (!form.username || form.username === 'root') form.username = 'root';
    if (!form.defaultDatabase) form.defaultDatabase = 'defaultdb';
  } else if (engine === 'mssql') {
    form.port = 1433;
    if (!form.username || form.username === 'root') form.username = 'sa';
  } else if (engine === 'sqlite') {
    form.port = 0;
    form.ssh.enabled = false;
  }
}

const isSqlite = computed(() => form.engine === 'sqlite');

const ENGINE_LABELS: Record<DatabaseEngine, string> = {
  mysql: 'MySQL',
  mariadb: 'MariaDB',
  postgres: 'PostgreSQL',
  sqlite: 'SQLite',
  mssql: 'SQL Server',
  cockroachdb: 'CockroachDB',
};

async function browseSqliteFile() {
  const selected = await pickLocalPathDialog({
    title: 'Select SQLite Database File',
    extensions: ['sqlite', 'sqlite3', 'db'],
    placeholder: 'C:\\Users\\Public\\sample.sqlite',
  });
  if (selected) {
    form.filePath = selected;
    if (!form.name.trim()) {
      const base = selected.split(/[\\/]/).pop() ?? 'SQLite DB';
      form.name = base;
    }
  }
}

async function browsePrivateKey(isJump = false) {
  const selected = await pickLocalPathDialog({
    title: 'Select SSH Private Key (RSA / Ed25519 / PEM)',
    placeholder: 'C:\\Users\\you\\.ssh\\id_rsa',
  });
  if (selected) {
    if (isJump) {
      form.ssh.jumpPrivateKeyPath = selected;
    } else {
      form.ssh.privateKeyPath = selected;
      pastePrivateKey.value = false;
    }
  }
}

async function browseCaCert() {
  const selected = await pickLocalPathDialog({
    title: 'Select Root CA Certificate',
    extensions: ['pem', 'crt', 'cer'],
    placeholder: 'C:\\certs\\ca.pem',
  });
  if (selected) {
    form.sslCaCertPath = selected;
  }
}

function buildPayload(): ConnectionInput {
  return {
    ...form,
    name: form.name.trim() || `${form.engine.toUpperCase()} Connection`,
    ssh: {
      ...form.ssh,
      jumpHost: showJumpHost.value ? form.ssh.jumpHost : null,
    },
  };
}

async function handleTestSsh() {
  testingSsh.value = true;
  testSuccessMsg.value = null;
  testError.value = null;
  try {
    const res = await backendApi.testSshConfig(buildPayload());
    testSuccessMsg.value = `SSH Tunnel verified: ${res.endpoint} (${res.latencyMs} ms) — Key: ${res.fingerprint}`;
  } catch (e) {
    testError.value = normalizeAppError(e);
  } finally {
    testingSsh.value = false;
  }
}

async function handleTestConnection() {
  testingDb.value = true;
  testSuccessMsg.value = null;
  testError.value = null;
  try {
    const info = await backendApi.testConnectionConfig(buildPayload());
    testSuccessMsg.value = `Connected successfully to ${info.version} in ${info.latencyMs} ms${
      info.viaSshTunnel ? ' (via SSH Tunnel)' : ''
    }`;
  } catch (e) {
    testError.value = normalizeAppError(e);
  } finally {
    testingDb.value = false;
  }
}

async function handleSaveOnly() {
  savingOnly.value = true;
  testError.value = null;
  try {
    await connStore.saveProfile(buildPayload());
    toasts.push({ kind: 'success', title: 'Connection profile saved' });
    emit('close');
  } catch (e) {
    testError.value = normalizeAppError(e);
  } finally {
    savingOnly.value = false;
  }
}

async function handleSaveAndConnect() {
  savingConnect.value = true;
  testError.value = null;
  try {
    const saved = await connStore.saveProfile(buildPayload());
    const session = await connStore.connect(saved.id);
    if (session) {
      emit('connected');
      emit('close');
    }
  } catch (e) {
    testError.value = normalizeAppError(e);
  } finally {
    savingConnect.value = false;
  }
}

function copyErrorDetail() {
  if (!testError.value) return;
  const text = `${testError.value.message}\n${testError.value.detail ?? ''}`.trim();
  navigator.clipboard.writeText(text);
  toasts.push({ kind: 'info', title: 'Error details copied to clipboard' });
}
</script>

<template>
  <div
    v-if="open"
    class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/70 backdrop-blur-xs p-4"
  >
    <div
      class="w-full max-w-2xl rounded-xl border border-slate-200 dark:border-slate-700/80 bg-white dark:bg-surface-900 shadow-2xl flex flex-col max-h-[90vh]"
    >
      <!-- Header -->
      <div class="flex items-center justify-between px-5 py-3.5 border-b border-slate-200 dark:border-slate-800">
        <div class="flex items-center gap-2.5">
          <div
            class="w-3.5 h-3.5 rounded-full"
            :style="{ backgroundColor: form.color }"
          />
          <h2 class="text-base font-semibold">
            {{ editingProfile ? 'Edit Connection Profile' : 'New Database Connection' }}
          </h2>
        </div>
        <button
          type="button"
          class="p-1 rounded-lg text-slate-400 hover:text-slate-700 dark:hover:text-slate-200 hover:bg-slate-100 dark:hover:bg-slate-800"
          @click="emit('close')"
        >
          <X class="w-4 h-4" />
        </button>
      </div>

      <!-- Animated Progress Strip -->
      <IndeterminateBar :active="isModalBusy" />

      <!-- Engine selector bar -->
      <div class="px-5 pt-4 pb-2 grid grid-cols-3 gap-2">
        <button
          v-for="eng in (['mysql', 'mariadb', 'postgres', 'sqlite', 'mssql', 'cockroachdb'] as DatabaseEngine[])"
          :key="eng"
          type="button"
          class="flex items-center justify-center gap-2 py-2 px-3 rounded-lg border text-xs font-semibold uppercase tracking-wide transition"
          :class="
            form.engine === eng
              ? 'border-blue-500 bg-blue-500/10 text-blue-600 dark:text-blue-400'
              : 'border-slate-200 dark:border-slate-700/70 hover:bg-slate-100 dark:hover:bg-slate-800/60 text-slate-600 dark:text-slate-300'
          "
          @click="onEngineChange(eng)"
        >
          <Database class="w-3.5 h-3.5" />
          <span>{{ ENGINE_LABELS[eng] }}</span>
        </button>
      </div>

      <!-- Sub-tabs -->
      <div class="px-5 flex gap-4 border-b border-slate-200 dark:border-slate-800 text-xs font-medium mt-1">
        <button
          type="button"
          class="py-2.5 border-b-2 transition"
          :class="activeTab === 'general' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500 hover:text-slate-700 dark:hover:text-slate-300'"
          @click="activeTab = 'general'"
        >
          General
        </button>
        <button
          v-if="!isSqlite"
          type="button"
          class="py-2.5 border-b-2 transition flex items-center gap-1.5"
          :class="activeTab === 'vpn' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500 hover:text-slate-700 dark:hover:text-slate-300'"
          @click="activeTab = 'vpn'"
        >
          <Network class="w-3.5 h-3.5" />
          Local VPN / Proxy
          <span
            v-if="form.vpn?.enabled && form.vpn.provider !== 'none'"
            class="px-1.5 py-0.2 rounded-full text-[10px] bg-emerald-500/20 text-emerald-500 uppercase"
          >ON</span>
        </button>
        <button
          v-if="!isSqlite"
          type="button"
          class="py-2.5 border-b-2 transition flex items-center gap-1.5"
          :class="activeTab === 'ssh' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500 hover:text-slate-700 dark:hover:text-slate-300'"
          @click="activeTab = 'ssh'"
        >
          <Terminal class="w-3.5 h-3.5" />
          SSH Tunnel
          <span
            v-if="form.ssh.enabled"
            class="px-1.5 py-0.2 rounded-full text-[10px] bg-emerald-500/20 text-emerald-500"
          >ON</span>
        </button>
        <button
          v-if="supportsHttpTunnel"
          type="button"
          class="py-2.5 border-b-2 transition flex items-center gap-1.5"
          :class="activeTab === 'http' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500 hover:text-slate-700 dark:hover:text-slate-300'"
          @click="activeTab = 'http'"
        >
          <Globe class="w-3.5 h-3.5" />
          HTTP Tunnel
          <span
            v-if="form.httpTunnel?.enabled"
            class="px-1.5 py-0.2 rounded-full text-[10px] bg-violet-500/20 text-violet-500"
          >ON</span>
        </button>
        <button
          v-if="!isSqlite"
          type="button"
          class="py-2.5 border-b-2 transition"
          :class="activeTab === 'ssl' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500 hover:text-slate-700 dark:hover:text-slate-300'"
          @click="activeTab = 'ssl'"
        >
          SSL / TLS
        </button>
        <button
          type="button"
          class="py-2.5 border-b-2 transition"
          :class="activeTab === 'safety' ? 'border-blue-500 text-blue-600 dark:text-blue-400' : 'border-transparent text-slate-500 hover:text-slate-700 dark:hover:text-slate-300'"
          @click="activeTab = 'safety'"
        >
          Timeouts & Safety
        </button>
      </div>

      <!-- Body -->
      <div class="p-5 overflow-y-auto space-y-4 text-xs flex-1">
        <!-- GENERAL TAB -->
        <template v-if="activeTab === 'general'">
          <div class="grid grid-cols-12 gap-3">
            <div class="col-span-7">
              <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">Connection Name</label>
              <input
                v-model="form.name"
                type="text"
                placeholder="e.g. Prod Analytics Replica"
                class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 focus:outline-none focus:border-blue-500"
              />
            </div>
            <div class="col-span-5">
              <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">Folder / Group</label>
              <select
                v-model="form.groupId"
                class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 focus:outline-none focus:border-blue-500"
              >
                <option :value="null">Ungrouped</option>
                <option v-for="g in connStore.groups" :key="g.id" :value="g.id">
                  {{ g.name }}
                </option>
              </select>
            </div>
          </div>

          <div class="flex items-center justify-between gap-3">
            <div class="flex items-center gap-2">
              <span class="text-slate-500">Badge Color:</span>
              <button
                v-for="c in COLORS"
                :key="c"
                type="button"
                class="w-5 h-5 rounded-full transition-transform"
                :class="form.color === c ? 'ring-2 ring-offset-2 ring-blue-500 dark:ring-offset-surface-900 scale-110' : ''"
                :style="{ backgroundColor: c }"
                @click="form.color = c"
              />
            </div>
            <div class="flex items-center gap-4">
              <label
                class="inline-flex items-center gap-1.5 cursor-pointer"
                title="Show a VPN badge in the connection list as a reminder to connect VPN first"
              >
                <input v-model="form.requiresVpn" type="checkbox" class="rounded border-slate-600" />
                <span class="font-medium text-amber-600 dark:text-amber-400">Requires VPN</span>
              </label>
              <label class="inline-flex items-center gap-1.5 cursor-pointer">
                <input v-model="form.isFavorite" type="checkbox" class="rounded border-slate-600" />
                <span>Pin to Favorites</span>
              </label>
            </div>
          </div>

          <!-- SQLite File Picker -->
          <template v-if="isSqlite">
            <div>
              <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">SQLite Database File Path</label>
              <div class="flex gap-2">
                <input
                  v-model="form.filePath"
                  type="text"
                  placeholder="C:\path\to\database.sqlite"
                  class="flex-1 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono focus:outline-none focus:border-blue-500"
                />
                <button
                  type="button"
                  class="px-3 py-2 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-1.5"
                  @click="browseSqliteFile"
                >
                  <FolderOpen class="w-3.5 h-3.5" />
                  Browse
                </button>
              </div>
            </div>
            <label class="inline-flex items-center gap-2 cursor-pointer">
              <input v-model="form.createIfMissing" type="checkbox" class="rounded" />
              <span>Create SQLite file automatically if it does not exist yet</span>
            </label>
          </template>

          <!-- Network DB Fields -->
          <template v-else>
            <div class="grid grid-cols-12 gap-3">
              <div class="col-span-9">
                <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">Host / IP Address</label>
                <input
                  v-model="form.host"
                  type="text"
                  placeholder="127.0.0.1 or db.example.internal"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono focus:outline-none focus:border-blue-500"
                />
              </div>
              <div class="col-span-3">
                <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">Port</label>
                <input
                  v-model.number="form.port"
                  type="number"
                  min="1"
                  max="65535"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono focus:outline-none focus:border-blue-500"
                />
              </div>
            </div>

            <div class="grid grid-cols-2 gap-3">
              <div>
                <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">Username</label>
                <input
                  v-model="form.username"
                  type="text"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono focus:outline-none focus:border-blue-500"
                />
              </div>
              <div>
                <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">
                  Password
                  <span
                    v-if="editingProfile?.hasDbPassword && !form.clearDbPassword"
                    class="ml-1 text-[10px] text-emerald-500 font-normal"
                  >(Stored in OS Vault)</span>
                </label>
                <div class="relative">
                  <input
                    v-model="form.dbPassword"
                    type="password"
                    :placeholder="editingProfile?.hasDbPassword ? '•••••••• (unchanged)' : 'Stored securely in OS Keychain'"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 focus:outline-none focus:border-blue-500"
                  />
                </div>
              </div>
            </div>

            <div class="grid grid-cols-2 gap-3">
              <div>
                <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">Default Database (Optional)</label>
                <input
                  v-model="form.defaultDatabase"
                  type="text"
                  placeholder="Leave blank to list all databases"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono focus:outline-none focus:border-blue-500"
                />
              </div>
              <div v-if="form.engine === 'mysql' || form.engine === 'mariadb'">
                <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">Charset</label>
                <input
                  v-model="form.charset"
                  type="text"
                  placeholder="utf8mb4"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono focus:outline-none focus:border-blue-500"
                />
              </div>
            </div>
          </template>

          <div>
            <label class="block font-medium mb-1 text-slate-600 dark:text-slate-300">
              Notes / Description <span class="text-[11px] font-normal text-slate-400">(Optional)</span>
            </label>
            <textarea
              v-model="form.notes"
              rows="2"
              placeholder="e.g. Connect FortiClient VPN before opening, PIC: Infra team, read-only replica"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 text-xs focus:outline-none focus:border-blue-500 resize-y"
            />
          </div>
        </template>

        <!-- SSH TUNNEL TAB -->
        <template v-else-if="activeTab === 'ssh'">
          <label class="flex items-center justify-between p-3 rounded-lg border border-slate-200 dark:border-slate-700/80 bg-slate-50 dark:bg-surface-850 cursor-pointer">
            <div>
              <div class="font-semibold">Connect via SSH Tunnel</div>
              <div class="text-[11px] text-slate-500">
                Forwards a local loopback port securely over SSH to target database host:port
              </div>
            </div>
            <input v-model="form.ssh.enabled" type="checkbox" class="w-4 h-4 rounded" />
          </label>

          <div v-if="form.ssh.enabled" class="space-y-3 pt-1">
            <div class="grid grid-cols-12 gap-3">
              <div class="col-span-9">
                <label class="block font-medium mb-1">SSH Host</label>
                <input
                  v-model="form.ssh.host"
                  type="text"
                  placeholder="bastion.example.com"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                />
              </div>
              <div class="col-span-3">
                <label class="block font-medium mb-1">SSH Port</label>
                <input
                  v-model.number="form.ssh.port"
                  type="number"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                />
              </div>
            </div>

            <div class="grid grid-cols-2 gap-3">
              <div>
                <label class="block font-medium mb-1">SSH Username</label>
                <input
                  v-model="form.ssh.username"
                  type="text"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                />
              </div>
              <div>
                <label class="block font-medium mb-1">Authentication Method</label>
                <select
                  v-model="form.ssh.authMethod"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
                >
                  <option value="password">Password</option>
                  <option value="private_key">Private Key (OpenSSH / PEM)</option>
                </select>
              </div>
            </div>

            <div v-if="form.ssh.authMethod === 'password'">
              <label class="block font-medium mb-1">
                SSH Password
                <span v-if="editingProfile?.hasSshPassword" class="text-[10px] text-emerald-500">(Stored in OS Vault)</span>
              </label>
              <input
                v-model="form.sshPassword"
                type="password"
                :placeholder="editingProfile?.hasSshPassword ? '•••••••• (unchanged)' : 'Enter SSH password'"
                class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
              />
            </div>

            <div v-else class="space-y-3">
              <div>
                <div class="flex items-center justify-between mb-1">
                  <label class="block font-medium">
                    Private Key (RSA / Ed25519 / ECDSA / PEM)
                  </label>
                  <button
                    type="button"
                    class="text-[11px] text-blue-500 hover:underline font-medium"
                    @click="pastePrivateKey = !pastePrivateKey"
                  >
                    {{ pastePrivateKey ? 'Use File Path' : 'Paste RSA / PEM Key' }}
                  </button>
                </div>
                <div v-if="!pastePrivateKey" class="flex gap-2">
                  <input
                    v-model="form.ssh.privateKeyPath"
                    type="text"
                    placeholder="C:\Users\you\.ssh\id_rsa or id_ed25519 (.pem / .key)"
                    class="flex-1 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                  <button
                    type="button"
                    class="px-3 py-2 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-1"
                    @click="browsePrivateKey(false)"
                  >
                    <KeyRound class="w-3.5 h-3.5" />
                    Browse
                  </button>
                </div>
                <textarea
                  v-else
                  v-model="form.ssh.privateKeyPath"
                  rows="5"
                  placeholder="-----BEGIN RSA PRIVATE KEY-----&#10;...&#10;-----END RSA PRIVATE KEY-----"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 p-2.5 font-mono text-[11px]"
                />
                <p class="text-[10px] text-slate-400 mt-1">
                  Supports OpenSSH (<code>id_rsa</code>, <code>id_ed25519</code>), RSA PEM (<code>.pem</code>), PKCS#8, and auto-negotiates <code>rsa-sha2-512</code>, <code>rsa-sha2-256</code>, and legacy <code>ssh-rsa</code>.
                </p>
              </div>
              <div>
                <label class="block font-medium mb-1">Key Passphrase (Optional)</label>
                <input
                  v-model="form.sshPassphrase"
                  type="password"
                  :placeholder="editingProfile?.hasSshPassphrase ? '•••••••• (unchanged)' : 'Passphrase if key is encrypted'"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
                />
              </div>
            </div>

            <div class="flex items-center justify-between pt-1">
              <label class="inline-flex items-center gap-2 cursor-pointer">
                <input v-model="form.ssh.strictHostKeyChecking" type="checkbox" class="rounded" />
                <span>Verify SSH Host Key against <code>known_hosts</code> (Recommended)</span>
              </label>
              <label class="inline-flex items-center gap-2 cursor-pointer text-blue-500">
                <input v-model="showJumpHost" type="checkbox" class="rounded" />
                <span>Use Jump Host / Bastion</span>
              </label>
            </div>

            <div
              v-if="showJumpHost"
              class="p-3 rounded-lg border border-slate-200 dark:border-slate-700/80 bg-slate-50/60 dark:bg-surface-850/60 space-y-2.5"
            >
              <div class="font-semibold text-[11px] uppercase tracking-wider text-slate-400">Jump Host / Bastion</div>
              <div class="grid grid-cols-12 gap-2">
                <input
                  v-model="form.ssh.jumpHost"
                  type="text"
                  placeholder="jump.example.com"
                  class="col-span-6 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1.5 font-mono"
                />
                <input
                  v-model.number="form.ssh.jumpPort"
                  type="number"
                  placeholder="22"
                  class="col-span-2 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1.5 font-mono"
                />
                <input
                  v-model="form.ssh.jumpUsername"
                  type="text"
                  placeholder="jump user"
                  class="col-span-4 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1.5 font-mono"
                />
              </div>
              <div class="grid grid-cols-2 gap-2">
                <select
                  v-model="form.ssh.jumpAuthMethod"
                  class="rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1.5"
                >
                  <option value="password">Jump Password</option>
                  <option value="private_key">Jump Private Key</option>
                </select>
                <input
                  v-model="form.jumpSecret"
                  type="password"
                  placeholder="Jump password or key passphrase"
                  class="rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1.5"
                />
              </div>
              <div v-if="form.ssh.jumpAuthMethod === 'private_key'" class="flex gap-2">
                <input
                  v-model="form.ssh.jumpPrivateKeyPath"
                  type="text"
                  placeholder="Jump host private key path"
                  class="flex-1 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-2.5 py-1.5 font-mono"
                />
                <button
                  type="button"
                  class="px-2.5 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700"
                  @click="browsePrivateKey(true)"
                >
                  Browse
                </button>
              </div>
            </div>

            <div>
              <button
                type="button"
                :disabled="testingSsh"
                class="px-3 py-1.5 rounded-lg border border-blue-500/50 text-blue-600 dark:text-blue-400 hover:bg-blue-500/10 inline-flex items-center gap-1.5 font-medium"
                @click="handleTestSsh"
              >
                <Loader2 v-if="testingSsh" class="w-3.5 h-3.5 animate-spin" />
                <Terminal v-else class="w-3.5 h-3.5" />
                Test SSH Tunnel Only
              </button>
            </div>
          </div>
        </template>

        <!-- LOCAL VPN / PROXY TAB -->
        <template v-else-if="activeTab === 'vpn' && form.vpn">
          <div class="p-3 rounded-lg border border-emerald-500/30 bg-emerald-500/5 space-y-1 text-[11px]">
            <div class="font-semibold text-emerald-600 dark:text-emerald-400 flex items-center gap-1.5">
              <Network class="w-3.5 h-3.5 shrink-0" />
              Per-App Isolated VPN &amp; Proxy Tunnel (DbEditor Only)
            </div>
            <p class="text-slate-500 dark:text-slate-400">
              Routes only this database connection through a local loopback tunnel (127.0.0.1) without altering OS routing tables or affecting browsers/other apps. Can be chained with SSH Tunnel.
            </p>
          </div>

          <label class="flex items-center gap-2 font-medium cursor-pointer">
            <input
              v-model="form.vpn.enabled"
              type="checkbox"
              class="rounded"
              @change="onToggleVpn"
            />
            <span>Enable Isolated Local VPN / Proxy for this connection</span>
          </label>

          <div v-if="form.vpn.enabled" class="space-y-3 pt-1">
            <!-- Provider Selector -->
            <div class="grid grid-cols-5 gap-1.5">
              <button
                v-for="opt in ([
                  { id: 'wireguard', label: 'WireGuard' },
                  { id: 'openvpn', label: 'OpenVPN' },
                  { id: 'tailscale', label: 'Tailscale' },
                  { id: 'socks5', label: 'SOCKS5' },
                  { id: 'http_proxy', label: 'HTTP Proxy' },
                ] as const)"
                :key="opt.id"
                type="button"
                class="py-1.5 px-2 rounded-lg border text-[11px] font-semibold transition"
                :class="
                  form.vpn.provider === opt.id
                    ? 'border-emerald-500 bg-emerald-500/10 text-emerald-600 dark:text-emerald-400'
                    : 'border-slate-200 dark:border-slate-700/70 hover:bg-slate-100 dark:hover:bg-slate-800/60 text-slate-600 dark:text-slate-300'
                "
                @click="onSelectVpnProvider(opt.id)"
              >
                {{ opt.label }}
              </button>
            </div>

            <!-- WIREGUARD -->
            <div v-if="form.vpn.provider === 'wireguard'" class="space-y-3">
              <div
                v-if="vpnTools"
                class="px-2.5 py-1.5 rounded-lg border text-[11px] flex items-center justify-between"
                :class="
                  vpnTools.wireproxy.available
                    ? 'border-emerald-500/30 bg-emerald-500/5 text-emerald-600 dark:text-emerald-400'
                    : 'border-amber-500/30 bg-amber-500/5 text-amber-600 dark:text-amber-400'
                "
              >
                <span>
                  <strong>wireproxy</strong>:
                  {{ vpnTools.wireproxy.available ? `Detected (${vpnTools.wireproxy.path})` : 'Not found in PATH — set custom path below or install wireproxy' }}
                </span>
              </div>

              <div class="flex items-center justify-between">
                <label class="font-medium">WireGuard Config (.conf)</label>
                <button
                  type="button"
                  class="text-[11px] text-blue-500 hover:underline"
                  @click="pasteVpnConfig = !pasteVpnConfig"
                >
                  {{ pasteVpnConfig ? 'Use .conf File Path Instead' : 'Paste .conf Content (Stored in OS Vault)' }}
                </button>
              </div>

              <div v-if="!pasteVpnConfig" class="flex gap-2">
                <input
                  v-model="form.vpn.configFilePath"
                  type="text"
                  placeholder="C:\vpn\wg0.conf"
                  class="flex-1 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                />
                <button
                  type="button"
                  class="px-3 py-2 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1"
                  @click="browseVpnConfigFile"
                >
                  <FolderOpen class="w-3.5 h-3.5" />
                  Browse
                </button>
              </div>
              <textarea
                v-else
                v-model="form.vpnConfigText"
                rows="5"
                :placeholder="editingProfile?.hasVpnConfigText ? '(WireGuard .conf saved securely in OS Vault — paste here to replace)' : '[Interface]\nPrivateKey = ...\nAddress = 10.66.66.2/32\n\n[Peer]\nPublicKey = ...\nEndpoint = vpn.example.com:51820\nAllowedIPs = 10.66.66.0/24'"
                class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono text-[11px]"
              />

              <div class="grid grid-cols-12 gap-3">
                <div class="col-span-9">
                  <label class="block font-medium mb-1">Custom wireproxy Binary Path (Optional)</label>
                  <input
                    v-model="form.vpn.binaryPath"
                    type="text"
                    placeholder="Auto-detect from PATH or app folder"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                </div>
                <div class="col-span-3">
                  <label class="block font-medium mb-1">Timeout (s)</label>
                  <input
                    v-model.number="form.vpn.timeoutSecs"
                    type="number"
                    min="5"
                    max="120"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                </div>
              </div>
            </div>

            <!-- OPENVPN -->
            <div v-else-if="form.vpn.provider === 'openvpn'" class="space-y-3">
              <div class="grid grid-cols-12 gap-3">
                <div class="col-span-8">
                  <label class="block font-medium mb-1">Isolation Mode</label>
                  <select
                    v-model="form.vpn.openvpnMode"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
                  >
                    <option value="docker">Docker Isolated Container (Zero Host OS Route Changes)</option>
                    <option value="socks_bridge">Local OpenVPN SOCKS5 Bridge (Existing Proxy)</option>
                    <option value="binary">Custom Userspace OpenVPN Proxy Binary</option>
                  </select>
                </div>
                <div class="col-span-4">
                  <label class="block font-medium mb-1">Timeout (s)</label>
                  <input
                    v-model.number="form.vpn.timeoutSecs"
                    type="number"
                    min="5"
                    max="180"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                </div>
              </div>

              <div
                v-if="form.vpn.openvpnMode === 'docker' && vpnTools"
                class="px-2.5 py-1.5 rounded-lg border text-[11px]"
                :class="
                  vpnTools.docker.available
                    ? 'border-emerald-500/30 bg-emerald-500/5 text-emerald-600 dark:text-emerald-400'
                    : 'border-amber-500/30 bg-amber-500/5 text-amber-600 dark:text-amber-400'
                "
              >
                <strong>docker</strong>:
                {{ vpnTools.docker.available ? `Detected (${vpnTools.docker.path})` : 'Not detected — install Docker Desktop or switch to SOCKS5 Bridge mode' }}
              </div>

              <template v-if="form.vpn.openvpnMode === 'socks_bridge'">
                <div class="grid grid-cols-12 gap-3">
                  <div class="col-span-8">
                    <label class="block font-medium mb-1">Bridge SOCKS5 Host</label>
                    <input
                      v-model="form.vpn.proxyHost"
                      type="text"
                      placeholder="127.0.0.1"
                      class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                    />
                  </div>
                  <div class="col-span-4">
                    <label class="block font-medium mb-1">Bridge Port</label>
                    <input
                      v-model.number="form.vpn.proxyPort"
                      type="number"
                      placeholder="1080"
                      class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                    />
                  </div>
                </div>
              </template>
              <template v-else>
                <div class="flex items-center justify-between">
                  <label class="font-medium">OpenVPN Profile (.ovpn)</label>
                  <button
                    type="button"
                    class="text-[11px] text-blue-500 hover:underline"
                    @click="pasteVpnConfig = !pasteVpnConfig"
                  >
                    {{ pasteVpnConfig ? 'Use .ovpn File Path Instead' : 'Paste .ovpn Content (Stored in OS Vault)' }}
                  </button>
                </div>

                <div v-if="!pasteVpnConfig" class="flex gap-2">
                  <input
                    v-model="form.vpn.configFilePath"
                    type="text"
                    placeholder="C:\vpn\client.ovpn"
                    class="flex-1 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                  <button
                    type="button"
                    class="px-3 py-2 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1"
                    @click="browseVpnConfigFile"
                  >
                    <FolderOpen class="w-3.5 h-3.5" />
                    Browse
                  </button>
                </div>
                <textarea
                  v-else
                  v-model="form.vpnConfigText"
                  rows="5"
                  :placeholder="editingProfile?.hasVpnConfigText ? '(OpenVPN .ovpn saved securely in OS Vault — paste here to replace)' : 'client\ndev tun\nproto udp\nremote vpn.example.com 1194\n...'"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono text-[11px]"
                />

                <div class="grid grid-cols-12 gap-3">
                  <div class="col-span-6">
                    <label class="block font-medium mb-1">OpenVPN Username (Optional)</label>
                    <input
                      v-model="form.vpn.username"
                      type="text"
                      placeholder="vpn_user"
                      class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
                    />
                  </div>
                  <div class="col-span-6">
                    <label class="block font-medium mb-1">OpenVPN Password (OS Vault)</label>
                    <input
                      v-model="form.vpnSecret"
                      type="password"
                      :placeholder="editingProfile?.hasVpnSecret ? '•••••••• (saved in OS Vault)' : 'Optional password'"
                      class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
                    />
                  </div>
                </div>
              </template>
            </div>

            <!-- TAILSCALE / HEADSCALE -->
            <div v-else-if="form.vpn.provider === 'tailscale'" class="space-y-3">
              <div
                v-if="vpnTools"
                class="px-2.5 py-1.5 rounded-lg border text-[11px]"
                :class="
                  vpnTools.tailscaled.available
                    ? 'border-emerald-500/30 bg-emerald-500/5 text-emerald-600 dark:text-emerald-400'
                    : 'border-slate-300 dark:border-slate-700 bg-slate-50/50 dark:bg-surface-850/50 text-slate-500'
                "
              >
                <strong>tailscaled</strong>:
                {{ vpnTools.tailscaled.available ? `Detected (${vpnTools.tailscaled.path})` : 'Not detected in PATH — you can still connect via local Tailscale SOCKS5 (127.0.0.1:1055)' }}
              </div>

              <div class="grid grid-cols-12 gap-3">
                <div class="col-span-8">
                  <label class="block font-medium mb-1">Headscale Control URL (Leave blank for Tailscale Cloud)</label>
                  <input
                    v-model="form.vpn.controlUrl"
                    type="text"
                    placeholder="https://headscale.yourdomain.com"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                </div>
                <div class="col-span-4">
                  <label class="block font-medium mb-1">Timeout (s)</label>
                  <input
                    v-model.number="form.vpn.timeoutSecs"
                    type="number"
                    min="5"
                    max="120"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                </div>
              </div>

              <div>
                <label class="block font-medium mb-1">Tailscale / Headscale Auth Key (OS Vault — triggers isolated userspace tailscaled)</label>
                <input
                  v-model="form.vpnSecret"
                  type="password"
                  :placeholder="editingProfile?.hasVpnSecret ? '•••••••• (saved in OS Vault)' : 'tskey-auth-... (leave empty to use existing local SOCKS5 below)'"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                />
              </div>

              <div class="grid grid-cols-12 gap-3">
                <div class="col-span-8">
                  <label class="block font-medium mb-1">Local Tailscale SOCKS5 Host (if no Auth Key)</label>
                  <input
                    v-model="form.vpn.proxyHost"
                    type="text"
                    placeholder="127.0.0.1"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                </div>
                <div class="col-span-4">
                  <label class="block font-medium mb-1">SOCKS5 Port</label>
                  <input
                    v-model.number="form.vpn.proxyPort"
                    type="number"
                    placeholder="1055"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                </div>
              </div>
            </div>

            <!-- SOCKS5 / HTTP CONNECT PROXY -->
            <div v-else-if="form.vpn.provider === 'socks5' || form.vpn.provider === 'http_proxy'" class="space-y-3">
              <div class="px-2.5 py-1.5 rounded-lg border border-emerald-500/30 bg-emerald-500/5 text-emerald-600 dark:text-emerald-400 text-[11px]">
                Built-in pure Rust {{ form.vpn.provider === 'socks5' ? 'SOCKS5 (RFC 1928)' : 'HTTP CONNECT' }} forwarder — zero external binaries required.
              </div>
              <div class="grid grid-cols-12 gap-3">
                <div class="col-span-6">
                  <label class="block font-medium mb-1">Proxy Host</label>
                  <input
                    v-model="form.vpn.proxyHost"
                    type="text"
                    placeholder="127.0.0.1"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                </div>
                <div class="col-span-3">
                  <label class="block font-medium mb-1">Port</label>
                  <input
                    v-model.number="form.vpn.proxyPort"
                    type="number"
                    :placeholder="form.vpn.provider === 'socks5' ? '1080' : '8080'"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                </div>
                <div class="col-span-3">
                  <label class="block font-medium mb-1">Timeout (s)</label>
                  <input
                    v-model.number="form.vpn.timeoutSecs"
                    type="number"
                    min="3"
                    max="120"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                  />
                </div>
              </div>

              <div class="grid grid-cols-12 gap-3">
                <div class="col-span-6">
                  <label class="block font-medium mb-1">Proxy Username (Optional)</label>
                  <input
                    v-model="form.vpn.username"
                    type="text"
                    placeholder="Optional"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
                  />
                </div>
                <div class="col-span-6">
                  <label class="block font-medium mb-1">Proxy Password (OS Vault)</label>
                  <input
                    v-model="form.vpnSecret"
                    type="password"
                    :placeholder="editingProfile?.hasVpnSecret ? '•••••••• (saved in OS Vault)' : 'Optional'"
                    class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
                  />
                </div>
              </div>
            </div>

            <!-- Test Local VPN/Proxy button -->
            <div class="pt-1 flex justify-end">
              <button
                type="button"
                :disabled="isModalBusy"
                class="px-3 py-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/10 hover:bg-emerald-500/20 text-emerald-600 dark:text-emerald-400 font-semibold inline-flex items-center gap-1.5 disabled:opacity-50"
                @click="handleTestVpn"
              >
                <Loader2 v-if="testingVpn" class="w-3.5 h-3.5 animate-spin" />
                <Network v-else class="w-3.5 h-3.5" />
                Test Local VPN / Proxy
              </button>
            </div>
          </div>
        </template>

        <!-- HTTP TUNNEL TAB -->
        <template v-else-if="activeTab === 'http' && form.httpTunnel">
          <div class="p-3 rounded-lg border border-violet-500/30 bg-violet-500/5 space-y-1 text-[11px]">
            <div class="font-semibold text-violet-600 dark:text-violet-400 flex items-center gap-1.5">
              <ShieldCheck class="w-3.5 h-3.5 shrink-0" />
              Hardened Zero-Fingerprint HTTP Tunnel (MySQL / MariaDB / PostgreSQL)
            </div>
            <p class="text-slate-500 dark:text-slate-400">
              End-to-end AES-256-GCM + HMAC-SHA256 + replay nonce protection + 5-failure IP lockout + silent 404 for scanners.
            </p>
          </div>

          <label class="flex items-center gap-2 font-medium cursor-pointer">
            <input
              v-model="form.httpTunnel.enabled"
              type="checkbox"
              class="rounded"
              @change="onToggleHttpTunnel"
            />
            <span>Use Hardened HTTP Tunneling (disables SSH Tunnel)</span>
          </label>

          <div v-if="form.httpTunnel.enabled" class="space-y-3 pt-1">
            <div class="grid grid-cols-12 gap-3">
              <div class="col-span-9">
                <label class="block font-medium mb-1">Tunnel Endpoint URL (HTTPS Recommended)</label>
                <input
                  v-model="form.httpTunnel.url"
                  type="text"
                  placeholder="https://yourdomain.com/phyds_edge_xxxxxx.php"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono focus:outline-none focus:border-blue-500"
                />
              </div>
              <div class="col-span-3">
                <label class="block font-medium mb-1">Timeout (s)</label>
                <input
                  v-model.number="form.httpTunnel.timeoutSecs"
                  type="number"
                  min="5"
                  max="300"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
                />
              </div>
            </div>

            <div>
              <div class="flex items-center justify-between mb-1">
                <label class="font-medium">256-bit Tunnel Secret Key (stored in OS Vault)</label>
                <button
                  type="button"
                  :disabled="generatingScript"
                  class="px-2.5 py-1 rounded-md bg-violet-600 hover:bg-violet-500 text-white font-semibold inline-flex items-center gap-1 text-[11px]"
                  @click="handleGenerateTunnelScript"
                >
                  <Loader2 v-if="generatingScript" class="w-3 h-3 animate-spin" />
                  <KeyRound v-else class="w-3 h-3" />
                  Generate Key &amp; PHP Script
                </button>
              </div>
              <input
                v-model="form.httpTunnelSecret"
                type="password"
                :placeholder="editingProfile?.hasHttpTunnelSecret ? '•••••••• (saved in OS Vault)' : '64-char hex key — click Generate Key & PHP Script'"
                class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono focus:outline-none focus:border-blue-500"
              />
            </div>

            <div class="flex flex-wrap items-center gap-4 text-[11px]">
              <label class="inline-flex items-center gap-1.5 cursor-pointer">
                <input v-model="form.httpTunnel.verifyTls" type="checkbox" class="rounded" />
                <span>Verify HTTPS Certificate</span>
              </label>
              <label class="inline-flex items-center gap-1.5 cursor-pointer text-amber-600 dark:text-amber-400">
                <input v-model="form.httpTunnel.allowInsecureHttp" type="checkbox" class="rounded" />
                <span>Allow insecure http:// (local/private only)</span>
              </label>
            </div>

            <div
              v-if="form.engine === 'mysql' || form.engine === 'mariadb'"
              class="p-3 rounded-lg border border-slate-200 dark:border-slate-700/80 bg-slate-50/60 dark:bg-surface-850/60 space-y-2"
            >
              <label class="inline-flex items-center gap-2 cursor-pointer font-medium">
                <input v-model="form.httpTunnel.useSocket" type="checkbox" class="rounded" />
                <span>Use Unix Socket on Server</span>
              </label>
              <input
                v-if="form.httpTunnel.useSocket"
                v-model="form.httpTunnel.socketPath"
                type="text"
                placeholder="/var/run/mysqld/mysqld.sock"
                class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-900 px-3 py-1.5 font-mono"
              />
            </div>

            <!-- Generated PHP Script Box -->
            <div
              v-if="generatedScript"
              class="p-3 rounded-lg border border-emerald-500/40 bg-emerald-500/5 space-y-2"
            >
              <div class="flex items-center justify-between gap-2">
                <span class="font-semibold text-emerald-600 dark:text-emerald-400 font-mono text-[11px]">
                  {{ generatedScript.suggestedFilename }}
                </span>
                <div class="flex items-center gap-1.5">
                  <button
                    type="button"
                    class="px-2.5 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 inline-flex items-center gap-1 text-[11px]"
                    @click="copyTunnelScript"
                  >
                    <Copy class="w-3 h-3" />
                    Copy PHP
                  </button>
                  <button
                    type="button"
                    class="px-2.5 py-1 rounded bg-emerald-600 hover:bg-emerald-500 text-white inline-flex items-center gap-1 text-[11px] font-semibold"
                    @click="saveTunnelScript"
                  >
                    <Download class="w-3 h-3" />
                    Save .php
                  </button>
                </div>
              </div>
              <pre class="p-2.5 rounded-lg bg-slate-950 text-emerald-300 font-mono text-[10px] max-h-36 overflow-auto">{{ generatedScript.phpScript }}</pre>
            </div>
          </div>
        </template>

        <!-- SSL / TLS TAB -->
        <template v-else-if="activeTab === 'ssl'">
          <div>
            <label class="block font-medium mb-1">SSL / TLS Mode</label>
            <select
              v-model="form.sslMode"
              class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2"
            >
              <option value="prefer">Prefer (Use TLS if server supports it)</option>
              <option value="require">Require (Encrypt connection)</option>
              <option value="verify_ca">Verify CA Certificate</option>
              <option value="disable">Disable</option>
            </select>
          </div>

          <div>
            <label class="block font-medium mb-1">CA Certificate File (Optional)</label>
            <div class="flex gap-2">
              <input
                v-model="form.sslCaCertPath"
                type="text"
                placeholder="Path to root CA .pem / .crt"
                class="flex-1 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
              />
              <button
                type="button"
                class="px-3 py-2 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800"
                @click="browseCaCert"
              >
                Browse
              </button>
            </div>
          </div>
        </template>

        <!-- SAFETY & TIMEOUTS TAB -->
        <template v-else-if="activeTab === 'safety'">
          <div class="grid grid-cols-2 gap-3">
            <div>
              <label class="block font-medium mb-1">Connection Timeout (seconds)</label>
              <input
                v-model.number="form.connectTimeoutSecs"
                type="number"
                min="3"
                max="300"
                class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
              />
            </div>
            <div>
              <label class="block font-medium mb-1">Query Timeout (seconds)</label>
              <input
                v-model.number="form.queryTimeoutSecs"
                type="number"
                min="1"
                max="3600"
                class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-2 font-mono"
              />
            </div>
          </div>

          <label class="flex items-start gap-3 p-3 rounded-lg border border-slate-200 dark:border-slate-700/80 cursor-pointer">
            <input v-model="form.confirmDestructive" type="checkbox" class="mt-0.5 rounded" />
            <div>
              <div class="font-semibold">Confirm High-Risk SQL Statements (Recommended)</div>
              <div class="text-slate-500 text-[11px]">
                Prompts before running <code>DROP</code>, <code>TRUNCATE</code>, or <code>DELETE</code>/<code>UPDATE</code> without a <code>WHERE</code> clause.
              </div>
            </div>
          </label>

          <label class="flex items-start gap-3 p-3 rounded-lg border border-amber-500/30 bg-amber-500/5 cursor-pointer">
            <input v-model="form.readOnly" type="checkbox" class="mt-0.5 rounded" />
            <div>
              <div class="font-semibold text-amber-600 dark:text-amber-400">Read-Only Mode</div>
              <div class="text-slate-500 text-[11px]">
                Blocks all mutating SQL (<code>INSERT</code>, <code>UPDATE</code>, <code>DELETE</code>, <code>ALTER</code>, <code>DROP</code>) and inline grid edits at the Rust engine level.
              </div>
            </div>
          </label>
        </template>

        <!-- Live In-Progress Banner -->
        <div
          v-if="isModalBusy"
          class="p-3 rounded-lg border border-blue-500/40 bg-blue-500/10 text-blue-600 dark:text-blue-300 flex items-center justify-between gap-2 animate-pulse"
        >
          <div class="flex items-center gap-2.5 min-w-0">
            <Loader2 class="w-4 h-4 animate-spin text-blue-500 shrink-0" />
            <span class="font-medium truncate">{{ busyMessage }}</span>
          </div>
          <span
            v-if="activityStore.primaryElapsedLabel"
            class="font-mono text-[11px] px-2 py-0.5 rounded bg-blue-500/15 shrink-0"
          >
            {{ activityStore.primaryElapsedLabel }}
          </span>
        </div>

        <!-- Test Result Banner -->
        <div
          v-if="testSuccessMsg"
          class="p-3 rounded-lg border border-emerald-500/40 bg-emerald-500/10 text-emerald-600 dark:text-emerald-300 flex items-center gap-2"
        >
          <CheckCircle2 class="w-4 h-4 shrink-0" />
          <span>{{ testSuccessMsg }}</span>
        </div>

        <div
          v-if="testError"
          class="p-3 rounded-lg border border-rose-500/40 bg-rose-500/10 text-rose-600 dark:text-rose-300 space-y-1.5"
        >
          <div class="flex items-start justify-between gap-2">
            <div class="flex items-center gap-1.5 font-semibold">
              <ShieldAlert class="w-4 h-4 shrink-0" />
              <span>{{ testError.message }}</span>
            </div>
            <button
              type="button"
              class="px-2 py-0.5 rounded border border-rose-500/40 text-[11px] inline-flex items-center gap-1 hover:bg-rose-500/20"
              @click="copyErrorDetail"
            >
              <Copy class="w-3 h-3" />
              Copy
            </button>
          </div>
          <div v-if="testError.detail && testError.detail !== testError.message" class="font-mono text-[11px] opacity-85 break-all">
            {{ testError.detail }}
          </div>
          <div v-if="testError.suggestion" class="text-[11px] text-amber-600 dark:text-amber-300">
            Suggestion: {{ testError.suggestion }}
          </div>
        </div>
      </div>

      <!-- Footer -->
      <div class="px-5 py-3.5 border-t border-slate-200 dark:border-slate-800 flex items-center justify-between gap-2">
        <button
          type="button"
          :disabled="isModalBusy"
          class="px-3.5 py-2 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-55 text-xs font-medium inline-flex items-center gap-1.5"
          @click="handleTestConnection"
        >
          <Loader2 v-if="testingDb" class="w-3.5 h-3.5 animate-spin text-blue-500" />
          <span>{{ testingDb ? 'Testing Connection…' : 'Test Connection' }}</span>
        </button>

        <div class="flex items-center gap-2">
          <button
            type="button"
            :disabled="isModalBusy"
            class="px-3.5 py-2 rounded-lg text-xs text-slate-500 hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-50"
            @click="emit('close')"
          >
            Cancel
          </button>
          <button
            type="button"
            :disabled="isModalBusy"
            class="px-3.5 py-2 rounded-lg border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-55 text-xs font-medium inline-flex items-center gap-1.5"
            @click="handleSaveOnly"
          >
            <Loader2 v-if="savingOnly" class="w-3.5 h-3.5 animate-spin" />
            <span>{{ savingOnly ? 'Saving…' : 'Save' }}</span>
          </button>
          <button
            type="button"
            :disabled="isModalBusy"
            class="px-4 py-2 rounded-lg bg-blue-600 hover:bg-blue-500 disabled:opacity-65 text-white text-xs font-semibold inline-flex items-center gap-1.5"
            @click="handleSaveAndConnect"
          >
            <Loader2 v-if="savingConnect" class="w-3.5 h-3.5 animate-spin" />
            <span>{{ savingConnect ? 'Connecting…' : 'Save & Connect' }}</span>
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
