<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';
import { CopyPlus, Loader2, Plus, RefreshCw, X } from 'lucide-vue-next';
import { useConnectionStore } from '@/stores/connectionStore';
import type { ActiveSessionInfo } from '@/types/database';

const emit = defineEmits<{
  (e: 'open-connection-modal'): void;
}>();

const connStore = useConnectionStore();

const pickerOpen = ref(false);
const pickerPos = ref({ x: 8, y: 64 });
const pickerFilter = ref('');
const ctxMenu = ref<{ x: number; y: number; session: ActiveSessionInfo } | null>(null);

function togglePicker(e: MouseEvent) {
  ctxMenu.value = null;
  if (pickerOpen.value) {
    pickerOpen.value = false;
    return;
  }
  const btn = e.currentTarget as HTMLElement | null;
  if (btn) {
    const rect = btn.getBoundingClientRect();
    pickerPos.value = {
      x: Math.max(8, Math.min(rect.left, window.innerWidth - 300)),
      y: rect.bottom + 4,
    };
  }
  pickerOpen.value = true;
}

const profileSessionCounts = computed(() => {
  const counts: Record<string, number> = {};
  for (const s of connStore.sessions) {
    counts[s.profileId] = (counts[s.profileId] ?? 0) + 1;
  }
  return counts;
});

function sessionOrdinal(session: ActiveSessionInfo): number {
  let idx = 0;
  for (const s of connStore.sessions) {
    if (s.profileId === session.profileId) {
      idx += 1;
      if (s.sessionId === session.sessionId) return idx;
    }
  }
  return 1;
}

function sessionDbName(session: ActiveSessionInfo): string | null {
  if (connStore.activeSessionId === session.sessionId) {
    return connStore.activeDatabase ?? session.server.activeDatabase ?? null;
  }
  return (
    connStore.sessionContextMap[session.sessionId]?.database ??
    session.server.activeDatabase ??
    null
  );
}

function profileColor(profileId: string): string | null {
  return connStore.profiles.find((p) => p.id === profileId)?.color ?? null;
}

const filteredProfiles = computed(() => {
  const q = pickerFilter.value.trim().toLowerCase();
  if (!q) return connStore.profiles;
  return connStore.profiles.filter(
    (p) =>
      p.name.toLowerCase().includes(q) ||
      p.host.toLowerCase().includes(q) ||
      p.engine.toLowerCase().includes(q),
  );
});

async function openNewSessionTab(profileId: string) {
  pickerOpen.value = false;
  pickerFilter.value = '';
  await connStore.connect(profileId, { forceNew: true });
}

function openContextMenu(e: MouseEvent, session: ActiveSessionInfo) {
  pickerOpen.value = false;
  const x = Math.min(e.clientX, window.innerWidth - 220);
  const y = Math.min(e.clientY, window.innerHeight - 180);
  ctxMenu.value = { x: Math.max(8, x), y: Math.max(8, y), session };
}

function closeOverlays() {
  pickerOpen.value = false;
  ctxMenu.value = null;
}

async function closeOtherSessions(keepSessionId: string) {
  const others = connStore.sessions.filter((s) => s.sessionId !== keepSessionId);
  for (const s of others) {
    await connStore.disconnect(s.sessionId);
  }
}

function onKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape') {
    closeOverlays();
  }
}

onMounted(() => {
  window.addEventListener('click', closeOverlays);
  window.addEventListener('keydown', onKeydown);
});

onBeforeUnmount(() => {
  window.removeEventListener('click', closeOverlays);
  window.removeEventListener('keydown', onKeydown);
});
</script>

<template>
  <div
    v-if="connStore.sessions.length > 0"
    class="h-8 px-2 border-b border-slate-200 dark:border-slate-800 bg-slate-100/90 dark:bg-surface-900 flex items-end gap-1 select-none shrink-0 relative z-20"
  >
    <div class="flex items-end gap-1 overflow-x-auto no-scrollbar min-w-0 flex-1 pt-1">
      <div
        v-for="s in connStore.sessions"
        :key="s.sessionId"
        class="group relative flex items-center gap-1.5 px-2.5 h-7 rounded-t-md border border-b-0 text-xs cursor-pointer transition-colors shrink-0 max-w-[230px]"
        :class="
          connStore.activeSessionId === s.sessionId
            ? 'bg-white dark:bg-surface-950 border-slate-300 dark:border-slate-700 text-slate-900 dark:text-slate-100 font-semibold border-t-2 border-t-blue-500 -mb-px pb-px'
            : 'bg-slate-200/70 dark:bg-surface-850/70 border-slate-200/80 dark:border-slate-800 text-slate-600 dark:text-slate-400 hover:bg-slate-200 dark:hover:bg-slate-800'
        "
        :title="`${s.profileName} (${s.server.engine} · ${s.server.version})${sessionDbName(s) ? ` — ${sessionDbName(s)}` : ''}`"
        @click="connStore.selectSession(s.sessionId)"
        @auxclick.middle.prevent="connStore.disconnect(s.sessionId)"
        @contextmenu.prevent.stop="openContextMenu($event, s)"
      >
        <span
          class="w-2 h-2 rounded-full shrink-0"
          :style="{
            backgroundColor:
              profileColor(s.profileId) ||
              (connStore.activeSessionId === s.sessionId ? '#10b981' : '#64748b'),
          }"
        />
        <span class="truncate">{{ s.profileName }}</span>
        <span
          v-if="(profileSessionCounts[s.profileId] ?? 0) > 1"
          class="text-[10px] px-1 rounded bg-blue-500/15 text-blue-600 dark:text-blue-400 font-mono shrink-0"
        >
          #{{ sessionOrdinal(s) }}
        </span>
        <span
          v-if="sessionDbName(s)"
          class="text-[10px] text-slate-400 dark:text-slate-500 truncate max-w-[75px] font-normal"
        >
          · {{ sessionDbName(s) }}
        </span>
        <button
          type="button"
          class="ml-0.5 p-0.5 rounded hover:bg-slate-300/70 dark:hover:bg-slate-700 text-slate-400 hover:text-slate-700 dark:hover:text-slate-200 shrink-0"
          :class="
            connStore.activeSessionId === s.sessionId
              ? 'opacity-90'
              : 'opacity-0 group-hover:opacity-100'
          "
          title="Tutup tab koneksi ini"
          @click.stop="connStore.disconnect(s.sessionId)"
        >
          <X class="w-3 h-3" />
        </button>
      </div>

      <!-- "+" Button to open a new connection tab (including duplicate profile) -->
      <div class="relative shrink-0 pb-0.5 pl-0.5" @click.stop>
        <button
          type="button"
          class="h-6 w-6 rounded flex items-center justify-center text-slate-500 hover:text-blue-600 dark:text-slate-400 dark:hover:text-blue-400 hover:bg-slate-200 dark:hover:bg-slate-800 transition-colors"
          title="Buka tab koneksi baru (bisa pilih profil yang sama)"
          @click="togglePicker"
        >
          <Loader2
            v-if="connStore.connectingProfileId"
            class="w-3.5 h-3.5 animate-spin text-blue-500"
          />
          <Plus v-else class="w-4 h-4" />
        </button>

        <div
          v-if="pickerOpen"
          :style="{ left: `${pickerPos.x}px`, top: `${pickerPos.y}px` }"
          class="fixed w-72 rounded-lg border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl py-1.5 text-xs z-[90]"
        >
          <div class="px-2.5 pb-1.5 border-b border-slate-200 dark:border-slate-800">
            <div class="text-[11px] font-semibold text-slate-600 dark:text-slate-300 mb-1">
              Buka Tab Koneksi Baru
            </div>
            <input
              v-model="pickerFilter"
              type="text"
              placeholder="Cari profil koneksi..."
              class="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-slate-50 dark:bg-surface-950 text-xs outline-none focus:border-blue-500"
              autofocus
            />
          </div>
          <div class="max-h-64 overflow-y-auto py-1">
            <button
              v-for="prof in filteredProfiles"
              :key="prof.id"
              type="button"
              class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center justify-between gap-2"
              @click="openNewSessionTab(prof.id)"
            >
              <span class="flex items-center gap-2 min-w-0">
                <span
                  class="w-2 h-2 rounded-full shrink-0"
                  :style="{ backgroundColor: prof.color || '#3b82f6' }"
                />
                <span class="truncate font-medium text-slate-800 dark:text-slate-200">
                  {{ prof.name }}
                </span>
              </span>
              <span class="text-[10px] text-slate-400 uppercase shrink-0">
                {{ prof.engine }}
              </span>
            </button>
            <div
              v-if="filteredProfiles.length === 0"
              class="px-3 py-2 text-[11px] text-slate-400 text-center"
            >
              Profil tidak ditemukan
            </div>
          </div>
          <div class="pt-1 border-t border-slate-200 dark:border-slate-800 px-1.5">
            <button
              type="button"
              class="w-full px-2 py-1.5 rounded text-left text-blue-600 dark:text-blue-400 hover:bg-blue-500/10 flex items-center gap-1.5 font-medium"
              @click="
                pickerOpen = false;
                emit('open-connection-modal');
              "
            >
              <Plus class="w-3.5 h-3.5" />
              <span>Buat Koneksi Baru…</span>
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- Context Menu for Connection Tab -->
    <div
      v-if="ctxMenu"
      :style="{ left: `${ctxMenu.x}px`, top: `${ctxMenu.y}px` }"
      class="fixed z-[95] w-56 rounded-lg border border-slate-200 dark:border-slate-700 bg-white dark:bg-surface-900 shadow-2xl py-1 text-xs"
      @click.stop
    >
      <button
        type="button"
        class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
        @click="
          openNewSessionTab(ctxMenu.session.profileId);
          ctxMenu = null;
        "
      >
        <CopyPlus class="w-3.5 h-3.5 text-blue-500 shrink-0" />
        <span>Duplikat Tab (Sesi Baru)</span>
      </button>
      <button
        type="button"
        class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
        @click="
          connStore.reconnect(ctxMenu.session.sessionId);
          ctxMenu = null;
        "
      >
        <RefreshCw class="w-3.5 h-3.5 text-emerald-500 shrink-0" />
        <span>Reconnect Sesi Ini</span>
      </button>
      <div class="my-1 border-t border-slate-200 dark:border-slate-800" />
      <button
        type="button"
        class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
        @click="
          connStore.disconnect(ctxMenu.session.sessionId);
          ctxMenu = null;
        "
      >
        <X class="w-3.5 h-3.5 text-rose-500 shrink-0" />
        <span>Tutup Tab Koneksi</span>
      </button>
      <button
        v-if="connStore.sessions.length > 1"
        type="button"
        class="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-2"
        @click="
          closeOtherSessions(ctxMenu.session.sessionId);
          ctxMenu = null;
        "
      >
        <X class="w-3.5 h-3.5 text-slate-400 shrink-0" />
        <span>Tutup Tab Koneksi Lainnya</span>
      </button>
    </div>
  </div>
</template>
