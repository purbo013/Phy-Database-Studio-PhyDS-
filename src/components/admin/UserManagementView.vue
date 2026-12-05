<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue';
import {
  AlertTriangle,
  Check,
  KeyRound,
  Loader2,
  Lock,
  Plus,
  RefreshCw,
  Shield,
  ShieldAlert,
  Trash2,
  UserCheck,
} from 'lucide-vue-next';
import IndeterminateBar from '@/components/common/IndeterminateBar.vue';
import { backendApi, normalizeAppError } from '@/services/api';
import { useActivityStore } from '@/stores/activityStore';
import { useConnectionStore } from '@/stores/connectionStore';
import { useToastStore } from '@/stores/toastStore';
import type { DbUserInfo, WorkspaceTab } from '@/types/database';

const props = defineProps<{ tab: WorkspaceTab }>();

const activityStore = useActivityStore();
const connStore = useConnectionStore();
const toasts = useToastStore();

const session = computed(() =>
  connStore.sessions.find((s) => s.sessionId === props.tab.sessionId) ?? connStore.activeSession,
);

const supportsUsers = computed(() => session.value?.capabilities.supportsUsersRoles ?? false);
const isMysqlFamily = computed(() =>
  ['mysql', 'mariadb'].includes(session.value?.server.engine ?? ''),
);

const loadingUsers = ref(false);
const loadingGrants = ref(false);
const executingSql = ref(false);

const users = ref<DbUserInfo[]>([]);
const selectedUser = ref<DbUserInfo | null>(null);
const grants = ref<string[]>([]);
const loadError = ref<string | null>(null);

const createModalOpen = ref(false);
const newUserDraft = reactive({
  username: '',
  host: '%',
  password: '',
  isRoleOnly: false,
  isSuperuser: false,
});

const PRIV_OPTIONS = [
  'SELECT',
  'INSERT',
  'UPDATE',
  'DELETE',
  'CREATE',
  'ALTER',
  'INDEX',
  'DROP',
  'ALL PRIVILEGES',
];

const privDraft = reactive({
  database: '',
  table: '*',
  privileges: ['SELECT'] as string[],
  isRevoke: false,
  withGrantOption: false,
});

const approvalModal = ref<{ sql: string; isDestructive: boolean; title: string } | null>(null);

async function loadUsers() {
  if (!session.value || !supportsUsers.value) return;
  loadingUsers.value = true;
  loadError.value = null;
  try {
    users.value = await backendApi.listDbUsers(session.value.sessionId);
    if (users.value.length > 0 && !selectedUser.value) {
      await selectUser(users.value[0]);
    }
  } catch (e) {
    loadError.value = normalizeAppError(e).message;
  } finally {
    loadingUsers.value = false;
  }
}

async function selectUser(u: DbUserInfo) {
  if (!session.value) return;
  selectedUser.value = u;
  privDraft.database = connStore.activeDatabase ?? '*';
  loadingGrants.value = true;
  try {
    grants.value = await backendApi.getUserGrants(session.value.sessionId, u.name, u.host);
  } catch (e) {
    grants.value = [`-- Unable to inspect grants: ${normalizeAppError(e).message}`];
  } finally {
    loadingGrants.value = false;
  }
}

onMounted(loadUsers);
watch(() => props.tab.id, loadUsers);

function togglePrivilege(p: string) {
  if (privDraft.privileges.includes(p)) {
    privDraft.privileges = privDraft.privileges.filter((x) => x !== p);
  } else {
    privDraft.privileges.push(p);
  }
}

async function previewCreateUser() {
  if (!session.value) return;
  try {
    const sql = await backendApi.generateCreateUserSql(session.value.sessionId, {
      username: newUserDraft.username,
      host: isMysqlFamily.value ? newUserDraft.host : null,
      password: newUserDraft.password || null,
      isRoleOnly: newUserDraft.isRoleOnly,
      isSuperuser: newUserDraft.isSuperuser,
    });
    createModalOpen.value = false;
    approvalModal.value = {
      title: 'Confirm Create User / Role',
      sql,
      isDestructive: false,
    };
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  }
}

async function previewDropUser(u: DbUserInfo) {
  if (!session.value) return;
  try {
    const sql = await backendApi.generateDropUserSql(session.value.sessionId, u.name, u.host);
    approvalModal.value = {
      title: `Drop User / Role '${u.name}'`,
      sql,
      isDestructive: true,
    };
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  }
}

async function previewGrantRevoke() {
  if (!session.value || !selectedUser.value) return;
  try {
    const sql = await backendApi.generatePrivilegeSql(session.value.sessionId, {
      grantee: selectedUser.value.name,
      host: selectedUser.value.host,
      database: privDraft.database || '*',
      table: privDraft.table || '*',
      privileges: privDraft.privileges,
      isRevoke: privDraft.isRevoke,
      withGrantOption: privDraft.withGrantOption,
    });
    approvalModal.value = {
      title: privDraft.isRevoke ? 'Confirm REVOKE Privileges' : 'Confirm GRANT Privileges',
      sql,
      isDestructive: privDraft.isRevoke,
    };
  } catch (e) {
    toasts.push({ kind: 'error', title: normalizeAppError(e).message });
  }
}

async function executeApprovedSql() {
  if (!session.value || !approvalModal.value) return;
  executingSql.value = true;
  try {
    await backendApi.executeSql(session.value.sessionId, approvalModal.value.sql, {
      database: connStore.activeDatabase,
      limit: null,
      timeoutSecs: 20,
      confirmedDestructive: true,
      explain: false,
      explainAnalyze: false,
    });
    toasts.push({ kind: 'success', title: 'Account / privilege statement executed' });
    approvalModal.value = null;
    newUserDraft.password = '';
    await loadUsers();
    if (selectedUser.value) {
      await selectUser(selectedUser.value);
    }
  } catch (e) {
    const err = normalizeAppError(e);
    toasts.push({
      kind: 'error',
      title: err.message,
      detail: err.detail,
      suggestion: 'Administrative privileges (SUPER / CREATEROLE / GRANT OPTION) are required.',
    });
  } finally {
    executingSql.value = false;
  }
}
</script>

<template>
  <div class="h-full flex flex-col bg-white dark:bg-surface-950 text-xs">
    <!-- Header -->
    <div class="px-4 py-2.5 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-surface-900 flex items-center justify-between">
      <div class="flex items-center gap-2">
        <Shield class="w-4 h-4 text-blue-500" />
        <span class="font-semibold text-sm">Users, Roles & Permissions</span>
        <span class="text-slate-400">({{ session?.server.version }})</span>
      </div>

      <div v-if="supportsUsers" class="flex items-center gap-2">
        <button
          type="button"
          class="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 inline-flex items-center gap-1"
          @click="loadUsers"
        >
          <RefreshCw class="w-3.5 h-3.5" :class="loadingUsers ? 'animate-spin text-blue-500' : ''" />
          Refresh
        </button>
        <button
          type="button"
          class="px-3 py-1.5 rounded-md bg-blue-600 hover:bg-blue-500 text-white font-semibold inline-flex items-center gap-1"
          @click="createModalOpen = true"
        >
          <Plus class="w-3.5 h-3.5" />
          New User / Role
        </button>
      </div>
    </div>

    <IndeterminateBar :active="loadingUsers || loadingGrants || executingSql" />

    <!-- Unsupported Engine Notice (SQLite) -->
    <div v-if="!supportsUsers" class="flex-1 flex flex-col items-center justify-center p-8 text-center text-slate-500 gap-2">
      <Lock class="w-8 h-8 opacity-40" />
      <div class="font-semibold text-sm">User & Role Administration Not Applicable</div>
      <p class="max-w-md">
        SQLite databases are standalone local files protected by OS filesystem permissions rather than database-level users or GRANT/REVOKE roles.
      </p>
    </div>

    <div v-else class="flex-1 min-h-0 flex overflow-hidden relative">
      <!-- Loading Overlay -->
      <div
        v-if="loadingUsers"
        class="absolute inset-0 z-20 bg-white/75 dark:bg-surface-950/75 backdrop-blur-xs flex items-center justify-center"
      >
        <div class="px-4 py-3 rounded-xl border border-blue-500/30 bg-white dark:bg-surface-900 shadow-lg flex items-center gap-3">
          <Loader2 class="w-5 h-5 animate-spin text-blue-500" />
          <div>
            <div class="font-semibold">Loading database accounts & roles…</div>
            <div v-if="activityStore.primaryElapsedLabel" class="font-mono text-[11px] text-blue-500">
              {{ activityStore.primaryElapsedLabel }}
            </div>
          </div>
        </div>
      </div>

      <!-- Left Users List -->
      <div class="w-72 border-r border-slate-200 dark:border-slate-800 overflow-y-auto p-2 space-y-1 shrink-0">
        <div v-if="loadError" class="p-3 rounded-lg bg-rose-500/10 text-rose-500 space-y-1">
          <div class="font-semibold flex items-center gap-1">
            <ShieldAlert class="w-3.5 h-3.5" />
            Permission Restricted
          </div>
          <div>{{ loadError }}</div>
        </div>

        <div
          v-for="u in users"
          :key="`${u.name}@${u.host ?? ''}`"
          class="group px-3 py-2 rounded-lg cursor-pointer flex items-center justify-between transition"
          :class="
            selectedUser?.name === u.name && selectedUser?.host === u.host
              ? 'bg-blue-500/15 text-blue-600 dark:text-blue-300 font-semibold'
              : 'hover:bg-slate-100 dark:hover:bg-surface-900'
          "
          @click="selectUser(u)"
        >
          <div class="min-w-0">
            <div class="flex items-center gap-1.5 font-mono truncate">
              <UserCheck class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
              <span class="truncate">{{ u.name }}</span>
              <span v-if="u.host" class="text-slate-400">@{{ u.host }}</span>
            </div>
            <div class="flex items-center gap-1 mt-0.5">
              <span v-if="u.isSuperuser" class="px-1.5 rounded bg-amber-500/15 text-amber-500 text-[9px] font-bold">SUPERUSER</span>
              <span v-if="!u.canLogin" class="px-1.5 rounded bg-slate-500/15 text-slate-400 text-[9px]">ROLE / NOLOGIN</span>
              <span v-if="u.accountLocked" class="px-1.5 rounded bg-rose-500/15 text-rose-500 text-[9px]">LOCKED</span>
            </div>
          </div>

          <button
            type="button"
            title="Drop User / Role"
            class="opacity-0 group-hover:opacity-100 p-1 rounded text-rose-500 hover:bg-rose-500/15"
            @click.stop="previewDropUser(u)"
          >
            <Trash2 class="w-3.5 h-3.5" />
          </button>
        </div>
      </div>

      <!-- Right Grants Inspector & Privilege Builder -->
      <div class="flex-1 overflow-y-auto p-5 space-y-5">
        <template v-if="selectedUser">
          <div class="space-y-2">
            <div class="flex items-center justify-between">
              <h3 class="text-sm font-semibold font-mono">
                Active Privileges for {{ selectedUser.name }}{{ selectedUser.host ? `@${selectedUser.host}` : '' }}
              </h3>
              <Loader2 v-if="loadingGrants" class="w-4 h-4 animate-spin text-blue-500" />
            </div>
            <pre class="p-3.5 rounded-xl bg-slate-950 text-slate-200 font-mono text-[11px] max-h-48 overflow-auto">{{ grants.join(';\n') || '-- No explicit grants found' }}</pre>
          </div>

          <!-- GRANT / REVOKE Builder -->
          <div class="p-4 rounded-xl border border-slate-200 dark:border-slate-800 bg-slate-50/60 dark:bg-surface-900 space-y-3">
            <div class="flex items-center justify-between">
              <span class="font-semibold text-sm flex items-center gap-1.5">
                <KeyRound class="w-4 h-4 text-amber-500" />
                Grant / Revoke Permission Builder
              </span>

              <div class="flex items-center gap-2">
                <button
                  type="button"
                  class="px-2.5 py-1 rounded font-semibold"
                  :class="!privDraft.isRevoke ? 'bg-emerald-600 text-white' : 'border border-slate-300 dark:border-slate-700'"
                  @click="privDraft.isRevoke = false"
                >
                  GRANT
                </button>
                <button
                  type="button"
                  class="px-2.5 py-1 rounded font-semibold"
                  :class="privDraft.isRevoke ? 'bg-rose-600 text-white' : 'border border-slate-300 dark:border-slate-700'"
                  @click="privDraft.isRevoke = true"
                >
                  REVOKE
                </button>
              </div>
            </div>

            <div class="grid grid-cols-2 gap-3">
              <div>
                <label class="block font-medium mb-1">Database / Schema Scope</label>
                <input
                  v-model="privDraft.database"
                  type="text"
                  placeholder="* or database_name"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
                />
              </div>
              <div>
                <label class="block font-medium mb-1">Table Scope</label>
                <input
                  v-model="privDraft.table"
                  type="text"
                  placeholder="* or table_name"
                  class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
                />
              </div>
            </div>

            <div>
              <label class="block font-medium mb-1.5">Privileges</label>
              <div class="flex flex-wrap gap-1.5">
                <button
                  v-for="p in PRIV_OPTIONS"
                  :key="p"
                  type="button"
                  class="px-2.5 py-1 rounded-md font-mono text-[11px] border transition"
                  :class="
                    privDraft.privileges.includes(p)
                      ? 'border-blue-500 bg-blue-500/15 text-blue-600 dark:text-blue-300 font-semibold'
                      : 'border-slate-300 dark:border-slate-700 text-slate-500'
                  "
                  @click="togglePrivilege(p)"
                >
                  {{ p }}
                </button>
              </div>
            </div>

            <div class="flex items-center justify-between pt-1">
              <label v-if="!privDraft.isRevoke" class="inline-flex items-center gap-2 cursor-pointer">
                <input v-model="privDraft.withGrantOption" type="checkbox" class="rounded" />
                <span>Include <code>WITH GRANT OPTION</code></span>
              </label>
              <span v-else class="text-rose-500 inline-flex items-center gap-1">
                <AlertTriangle class="w-3.5 h-3.5" />
                Revoking permissions immediately restricts access for connected applications.
              </span>

              <button
                type="button"
                class="px-4 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 text-white font-semibold"
                @click="previewGrantRevoke"
              >
                Preview Permission SQL
              </button>
            </div>
          </div>
        </template>
      </div>
    </div>

    <!-- Create User / Role Modal -->
    <div
      v-if="createModalOpen"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/70 p-4"
    >
      <div class="w-full max-w-md rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 p-5 space-y-3 shadow-2xl">
        <h3 class="text-sm font-semibold">Create Database User / Role</h3>
        <div>
          <label class="block mb-1">Username / Role Name</label>
          <input
            v-model="newUserDraft.username"
            type="text"
            placeholder="app_reader"
            class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
          />
        </div>
        <div v-if="isMysqlFamily">
          <label class="block mb-1">Allowed Host</label>
          <input
            v-model="newUserDraft.host"
            type="text"
            placeholder="% or 127.0.0.1"
            class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5 font-mono"
          />
        </div>
        <div v-if="!newUserDraft.isRoleOnly">
          <label class="block mb-1">New Password</label>
          <input
            v-model="newUserDraft.password"
            type="password"
            placeholder="Strong password"
            class="w-full rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-surface-850 px-3 py-1.5"
          />
        </div>
        <div class="flex items-center gap-4 pt-1">
          <label class="inline-flex items-center gap-1.5 cursor-pointer">
            <input v-model="newUserDraft.isRoleOnly" type="checkbox" class="rounded" />
            <span>Role Only (No Login)</span>
          </label>
          <label v-if="!isMysqlFamily" class="inline-flex items-center gap-1.5 cursor-pointer">
            <input v-model="newUserDraft.isSuperuser" type="checkbox" class="rounded" />
            <span>Superuser</span>
          </label>
        </div>
        <div class="flex justify-end gap-2 pt-2">
          <button type="button" class="px-3 py-1.5 rounded border border-slate-300 dark:border-slate-700" @click="createModalOpen = false">
            Cancel
          </button>
          <button type="button" class="px-4 py-1.5 rounded bg-blue-600 text-white font-semibold" @click="previewCreateUser">
            Preview SQL
          </button>
        </div>
      </div>
    </div>

    <!-- SQL Review & Approval Modal -->
    <div
      v-if="approvalModal"
      class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/75 p-4"
    >
      <div class="w-full max-w-xl rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 p-5 space-y-4 shadow-2xl">
        <div class="flex items-center justify-between">
          <h3 class="text-sm font-semibold">{{ approvalModal.title }}</h3>
          <span
            v-if="approvalModal.isDestructive"
            class="px-2 py-0.5 rounded bg-rose-500/15 text-rose-500 font-semibold text-[11px] inline-flex items-center gap-1"
          >
            <AlertTriangle class="w-3.5 h-3.5" />
            Access Change Warning
          </span>
        </div>
        <pre class="p-3 rounded-lg bg-slate-950 text-emerald-300 font-mono text-[11px] overflow-auto">{{ approvalModal.sql }}</pre>
        <div class="flex justify-end gap-2">
          <button type="button" class="px-3 py-1.5 rounded border border-slate-300 dark:border-slate-700" @click="approvalModal = null">
            Cancel
          </button>
          <button
            type="button"
            :disabled="executingSql"
            class="px-4 py-1.5 rounded bg-emerald-600 hover:bg-emerald-500 text-white font-semibold inline-flex items-center gap-1.5"
            @click="executeApprovedSql"
          >
            <Loader2 v-if="executingSql" class="w-3.5 h-3.5 animate-spin" />
            <Check v-else class="w-3.5 h-3.5" />
            Execute SQL
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
