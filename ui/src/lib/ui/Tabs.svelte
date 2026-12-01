<script context="module" lang="ts">
  export type TabItem = {
    id: string;
    label: string;
    count?: number | null;
    badge?: string;
    dot?: boolean;
    disabled?: boolean;
    title?: string;
    testId?: string;
  };
</script>

<script lang="ts">
  // Global accessible tablist with keyboard navigation (ArrowLeft/ArrowRight/Home/End) and optional counters/dots.
  import { createEventDispatcher } from 'svelte';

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
      aria-controls={`${idPrefix}-panel-${item.id}`}
      tabindex={value === item.id ? 0 : -1}
      on:click={() => select(item.id)}
    >
      {item.label}{#if item.count !== undefined && item.count !== null}{' '}<span class="tab-n">{item.count}</span>{/if}{#if item.badge}{' '}<span class="tab-badge">{item.badge}</span>{/if}{#if item.dot}<span class="tab-dot" aria-hidden="true"></span>{/if}
    </button>
  {/each}
</div>

<style>
  .ui-tabs {
    display: flex;
    gap: 2px;
    flex-wrap: wrap;
    border-bottom: 1px solid var(--border);
  }

  .ui-tabs.v-pill {
    gap: 6px;
    border-bottom: 0;
  }

  button.ui-tab {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 8px 14px;
    background: transparent;
    border: 0;
    border-bottom: 2px solid transparent;
    border-radius: 6px 6px 0 0;
    color: var(--text-muted);
    font: inherit;
    font-size: 13px;
    font-weight: 500;
    margin-bottom: -1px;
    cursor: pointer;
    transition: color 0.14s ease, border-color 0.14s ease, background-color 0.14s ease;
  }

  button.ui-tab:hover:not(:disabled) {
    color: var(--text);
  }

  button.ui-tab.current {
    color: var(--accent);
    border-bottom-color: var(--accent);
    font-weight: 600;
  }

  .ui-tabs.v-pill button.ui-tab {
    border: 1px solid var(--border);
    border-radius: 999px;
    margin-bottom: 0;
    padding: 6px 12px;
    font-size: 12.5px;
    background: transparent;
  }

  .ui-tabs.v-pill button.ui-tab.current {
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

  button.ui-tab.current .tab-n {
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
