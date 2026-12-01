import { writable } from 'svelte/store';
import {
  cardRole,
  getPrefs,
  runNoteRecord,
  setCardRole,
  setConfirmRealCardPref,
  setLastInstall,
} from './tau-api';

const CONFIRM_KEY = 'apdt.confirmRealCard';

export const confirmRealCard = writable(
  (() => {
    try {
      const saved = localStorage.getItem(CONFIRM_KEY);
      return saved === null ? true : saved === '1';
    } catch {
      return true;
    }
  })(),
);

confirmRealCard.subscribe((on) => {
  try {
    localStorage.setItem(CONFIRM_KEY, on ? '1' : '0');
  } catch {
    /* ignore */
  }
});

export async function setConfirmRealCard(confirm: boolean): Promise<void> {
  confirmRealCard.set(confirm);
  try {
    await setConfirmRealCardPref(confirm);
  } catch {
    /* keep local preference when mock/offline */
  }
}

export async function syncConfirmRealCard(): Promise<void> {
  try {
    const prefs = await getPrefs();
    confirmRealCard.set(prefs.confirm_real_card);
  } catch {
    /* ignore */
  }
}

export const roleOf = writable<{ card: string; role: 'real' | 'test' }>({ card: '', role: 'real' });

export async function refreshRole(card: string): Promise<void> {
  if (!card) {
    roleOf.set({ card: '', role: 'real' });
    return;
  }
  try {
    roleOf.set({ card, role: await cardRole(card) });
  } catch {
    roleOf.set({ card, role: 'real' });
  }
}

export async function markTestCard(card: string, test: boolean): Promise<void> {
  roleOf.set({ card, role: await setCardRole(card, test) });
}

export const cardLabel = (card: string) =>
  card.replace(/[\\/]+$/, '').split(/[\\/]/).filter(Boolean).pop() ?? card;

export function localStamp(d = new Date()): string {
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

export async function markInstalled(
  card: string,
  zip = '',
  report: { backup_dir: string; files_written: number } | null = null,
  lintOverrides: string[] = [],
): Promise<void> {
  const stamp = localStamp();
  try {
    await setLastInstall(card, stamp);
  } catch {
    /* ignore */
  }
  if (zip && report && report.files_written > 0) {
    try {
      await runNoteRecord(card, zip, report.backup_dir, report.files_written, stamp, lintOverrides);
    } catch {
      /* ignore */
    }
  }
}
