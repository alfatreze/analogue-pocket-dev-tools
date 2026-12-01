<script context="module" lang="ts">
  import type { IconName } from '../icons/phosphor';

  export type TabItem = {
    id: string;
    label: string;
    icon?: IconName | string;
    count?: number | null;
    badge?: string;
    dot?: boolean;
    disabled?: boolean;
    title?: string;
    testId?: string;
  };
</script>

<script lang="ts">
  // Global accessible tablist with keyboard navigation (ArrowLeft/ArrowRight/Home/End), optional icons/counters/dots,
  // scroll-into-view on selection, and aria-selected-driven pseudo-element underline so tabs never shift width.
  import { createEventDispatcher } from 'svelte';
  import Icon from './Icon.svelte';

  export let items: TabItem[] = [];
  export let value = '';
  export let ariaLabel = '';
  export let idPrefix = 'tabs';
  export let variant: 'underline' | 'pill' = 'underline';
  export let className = '';
  export let onChange: ((id: string) => void) | undefined = undefined;

  const dispatch = createEventDispatcher<{ change: string }>();

  function select(id: string) {
    if (value === id) return;
    value = id;
    onChange?.(id);
    dispatch('change', id);
    requestAnimationFrame(() => {
      document.getElementById(`${idPrefix}-tab-${id}`)?.scrollIntoView({
        block: 'nearest',
        inline: 'nearest',
      });
    });
  }

  function onKeyDown(e: KeyboardEvent) {
    const enabled = items.filter((it) => !it.disabled);
    if (!enabled.length) return;
    const i = Math.max(0, enabled.findIndex((it) => it.id === value));
    let nextIdx = -1;
    if (e.key === 'ArrowRight') nextIdx = (i + 1) % enabled.length;
    else if (e.key === 'ArrowLeft') nextIdx = (i + enabled.length - 1) % enabled.length;
    else if (e.key === 'Home') nextIdx = 0;
    else if (e.key === 'End') nextIdx = enabled.length - 1;
    if (nextIdx < 0) return;
    e.preventDefault();
    const nextId = enabled[nextIdx].id;
    select(nextId);
    requestAnimationFrame(() => document.getElementById(`${idPrefix}-tab-${nextId}`)?.focus());
  }
</script>

<div
  class={`ui-tabs v-${variant} ${className}`.trim()}
  role="tablist"
  aria-label={ariaLabel || undefined}
  tabindex="-1"
  on:keydown={onKeyDown}
>
  {#each items as item (item.id)}
    <button
      id={`${idPrefix}-tab-${item.id}`}
      type="button"
      role="tab"
      class="ui-tab"
      class:current={value === item.id}
      disabled={item.disabled}
      title={item.title || undefined}
      data-testid={item.testId}
      aria-selected={value === item.id}
      tabindex={value === item.id ? 0 : -1}
      on:click={() => select(item.id)}
    >
      {#if item.icon}
        <Icon name={item.icon} size={14} className="tab-ic" />
      {/if}
      <span class="tab-label">{item.label}</span>
      {#if item.count !== undefined && item.count !== null}<span class="tab-n">{item.count}</span>{/if}
      {#if item.badge}<span class="tab-badge">{item.badge}</span>{/if}
      {#if item.dot}<span class="tab-dot" aria-hidden="true"></span>{/if}
    </button>
  {/each}
</div>

<style>
  .ui-tabs {
    display: flex;
    gap: 2px;
    flex-wrap: nowrap;
    overflow-x: auto;
    scroll-snap-type: inline proximity;
    border-bottom: 1px solid var(--border);
    scrollbar-width: none;
  }

  .ui-tabs::-webkit-scrollbar {
    display: none;
  }

  .ui-tabs.v-pill {
    gap: 6px;
    flex-wrap: wrap;
    border-bottom: 0;
  }

  button.ui-tab {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex: none;
    white-space: nowrap;
    scroll-snap-align: start;
    padding: 10px 12px;
    background: transparent;
    border: 0;
    border-radius: 6px 6px 0 0;
    color: var(--text-muted);
    font: inherit;
    font-size: 13px;
    font-weight: 550;
    cursor: pointer;
    transition: color 0.14s ease, background-color 0.14s ease;
  }

  button.ui-tab:hover:not(:disabled) {
    color: var(--text);
  }

  button.ui-tab[aria-selected='true'] {
    color: var(--accent);
  }

  .ui-tabs.v-underline button.ui-tab[aria-selected='true']::after {
    content: '';
    position: absolute;
    inset: auto 0 0;
    border-block-end: 2px solid var(--accent);
  }

  button.ui-tab :global(.tab-ic) {
    opacity: 0.78;
    transition: opacity 0.14s ease;
  }

  button.ui-tab[aria-selected='true'] :global(.tab-ic) {
    opacity: 1;
  }

  .ui-tabs.v-pill button.ui-tab {
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 6px 12px;
    font-size: 12.5px;
    background: transparent;
  }

  .ui-tabs.v-pill button.ui-tab[aria-selected='true'] {
    background: var(--accent-soft-bg);
    border-color: var(--accent-soft-border);
    color: var(--accent-soft-text);
  }

  button.ui-tab:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .tab-n {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 18px;
    height: 17px;
    padding: 0 5px;
    border-radius: 999px;
    background: var(--bg-hover);
    color: var(--text-secondary);
    font-size: 10.5px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  button.ui-tab[aria-selected='true'] .tab-n {
    background: var(--accent-soft-bg);
    color: var(--accent);
  }

  .tab-dot {
    width: 7px;
    height: 7px;
    border-radius: 999px;
    background: var(--accent-solid);
  }

  .tab-badge {
    display: inline-flex;
    align-items: center;
    padding: 1px 6px;
    border-radius: 999px;
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    background: var(--info-bg);
    color: var(--info-text);
  }
</style>
