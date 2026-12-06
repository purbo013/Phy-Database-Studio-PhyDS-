<script setup lang="ts">
import { ref } from 'vue';
import { Lock, Unlock } from 'lucide-vue-next';
import { useAppLockStore } from '@/stores/appLockStore';

const appLock = useAppLockStore();
const pinInput = ref('');
const errorMsg = ref<string | null>(null);
const checking = ref(false);

async function submitUnlock() {
  if (!pinInput.value.trim()) return;
  checking.value = true;
  errorMsg.value = null;
  try {
    const ok = await appLock.verifyAndUnlock(pinInput.value);
    if (ok) {
      pinInput.value = '';
    } else {
      errorMsg.value = 'Incorrect PIN. Please try again.';
    }
  } finally {
    checking.value = false;
  }
}
</script>

<template>
  <div
    v-if="appLock.isLocked"
    class="fixed inset-0 z-[100] flex items-center justify-center bg-slate-950/90 backdrop-blur-md p-4 select-none"
  >
    <form
      class="w-full max-w-xs rounded-2xl border border-slate-700/80 bg-surface-900 p-6 shadow-2xl space-y-4 text-center"
      @submit.prevent="submitUnlock"
    >
      <div class="flex flex-col items-center gap-2">
        <div
          class="w-12 h-12 rounded-xl bg-gradient-to-br from-blue-600 via-sky-500 to-cyan-400 flex flex-col items-center justify-center text-white shadow-lg ring-1 ring-white/20 leading-none"
        >
          <span class="text-[13px] font-black tracking-wider">PHY</span>
          <span class="text-[12px] font-bold tracking-widest text-cyan-100 mt-[1px]">DS</span>
        </div>
        <h2 class="text-sm font-bold text-slate-100 flex items-center gap-1.5">
          <Lock class="w-3.5 h-3.5 text-amber-400" />
          PhyDS Locked
        </h2>
        <p class="text-[11px] text-slate-400">
          Enter your local App Lock PIN to resume your database session.
        </p>
      </div>

      <div class="space-y-2 text-left">
        <input
          v-model="pinInput"
          type="password"
          autofocus
          placeholder="Enter PIN"
          class="w-full rounded-lg border border-slate-700 bg-surface-850 px-3 py-2 text-center font-mono text-sm tracking-widest text-slate-100 focus:outline-none focus:border-blue-500"
        />
        <p v-if="errorMsg" class="text-[11px] text-rose-400 text-center">
          {{ errorMsg }}
        </p>
      </div>

      <button
        type="submit"
        :disabled="checking || !pinInput.trim()"
        class="w-full py-2 rounded-lg bg-blue-600 hover:bg-blue-500 disabled:opacity-50 text-white text-xs font-semibold inline-flex items-center justify-center gap-1.5"
      >
        <Unlock class="w-3.5 h-3.5" />
        Unlock
      </button>
    </form>
  </div>
</template>
