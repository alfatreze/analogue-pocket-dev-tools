import { writable } from 'svelte/store';
import { disabledCores } from './tau-api';
import type { DisabledCore } from './types';

export const disabledList = writable<DisabledCore[]>([]);

export async function refreshDisabled(card: string): Promise<void> {
  if (!card) {
    disabledList.set([]);
    return;
  }
  try {
    disabledList.set(await disabledCores(card));
  } catch {
    disabledList.set([]);
  }
}
