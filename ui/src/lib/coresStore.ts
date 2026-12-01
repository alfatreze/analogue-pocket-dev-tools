import { writable, derived } from 'svelte/store';
import { coresTree } from './tau-api';
import type { PlatformNode } from './types';

export const coresTreeStore = writable<PlatformNode[]>([]);
export const coresLoading = writable(false);
export const coresError = writable('');
export const coresTotal = derived(coresTreeStore, (t) => t.reduce((n, p) => n + p.cores.length, 0));

export async function refreshCores(card: string): Promise<void> {
  if (!card) {
    coresTreeStore.set([]);
    return;
  }
  coresLoading.set(true);
  coresError.set('');
  try {
    coresTreeStore.set(await coresTree(card));
  } catch (e) {
    coresError.set(
      e && typeof e === 'object' && 'message' in e
        ? String((e as { message: unknown }).message)
        : String(e),
    );
    coresTreeStore.set([]);
  } finally {
    coresLoading.set(false);
  }
}
