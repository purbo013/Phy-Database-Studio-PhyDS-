import { defineStore } from 'pinia';
import { ref } from 'vue';

interface StoredAppLock {
  salt: string;
  hash: string;
  idleMinutes: number;
}

const STORAGE_KEY = 'phyds:appLock';

async function sha256Hex(text: string): Promise<string> {
  const data = new TextEncoder().encode(text);
  const digest = await crypto.subtle.digest('SHA-256', data);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
}

function randomSalt(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes)
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
}

function loadStored(): StoredAppLock | null {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as StoredAppLock;
    if (parsed && typeof parsed.salt === 'string' && typeof parsed.hash === 'string') {
      return parsed;
    }
  } catch {
    // ignore corrupt storage
  }
  return null;
}

export const useAppLockStore = defineStore('appLock', () => {
  const initial = loadStored();
  const isEnabled = ref<boolean>(Boolean(initial));
  const idleMinutes = ref<number>(initial?.idleMinutes ?? 15);
  const isLocked = ref<boolean>(Boolean(initial));
  const lastActivityAt = ref<number>(Date.now());

  async function enablePin(pin: string, idleMins: number) {
    const clean = pin.trim();
    if (clean.length < 4) {
      throw new Error('PIN must be at least 4 characters.');
    }
    const salt = randomSalt();
    const hash = await sha256Hex(`${salt}:${clean}`);
    const payload: StoredAppLock = { salt, hash, idleMinutes: idleMins };
    localStorage.setItem(STORAGE_KEY, JSON.stringify(payload));
    isEnabled.value = true;
    idleMinutes.value = idleMins;
    isLocked.value = false;
    lastActivityAt.value = Date.now();
  }

  function updateIdleMinutes(idleMins: number) {
    const stored = loadStored();
    if (!stored) return;
    stored.idleMinutes = idleMins;
    localStorage.setItem(STORAGE_KEY, JSON.stringify(stored));
    idleMinutes.value = idleMins;
  }

  function disablePin() {
    localStorage.removeItem(STORAGE_KEY);
    isEnabled.value = false;
    isLocked.value = false;
  }

  function lockNow() {
    if (isEnabled.value) {
      isLocked.value = true;
    }
  }

  async function verifyAndUnlock(pin: string): Promise<boolean> {
    const stored = loadStored();
    if (!stored) {
      isLocked.value = false;
      return true;
    }
    const candidate = await sha256Hex(`${stored.salt}:${pin.trim()}`);
    if (candidate === stored.hash) {
      isLocked.value = false;
      lastActivityAt.value = Date.now();
      return true;
    }
    return false;
  }

  function touchActivity() {
    if (!isLocked.value) {
      lastActivityAt.value = Date.now();
    }
  }

  function checkIdle() {
    if (!isEnabled.value || isLocked.value || idleMinutes.value <= 0) return;
    if (Date.now() - lastActivityAt.value >= idleMinutes.value * 60_000) {
      isLocked.value = true;
    }
  }

  return {
    isEnabled,
    idleMinutes,
    isLocked,
    enablePin,
    updateIdleMinutes,
    disablePin,
    lockNow,
    verifyAndUnlock,
    touchActivity,
    checkIdle,
  };
});
