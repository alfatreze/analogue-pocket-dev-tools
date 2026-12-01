<script context="module" lang="ts">
  export type OverflowMenuItem = {
    id: string;
    label: string;
    disabled?: boolean;
    danger?: boolean;
    active?: boolean;
    onSelect: () => void;
  };
</script>

<script lang="ts">
  // Global three-dot overflow options menu for secondary toolbar actions.
  import { onDestroy } from 'svelte';
  import Button from './Button.svelte';
  import Icon from './Icon.svelte';

  export let items: OverflowMenuItem[] = [];
  export let label = 'More options';
  export let disabled = false;

  let open = false;
  let wrapEl: HTMLDivElement | undefined;

  function toggle() {
    if (disabled) return;
    open = !open;
  }

  function pick(item: OverflowMenuItem) {
    if (item.disabled) return;
    open = false;
    item.onSelect();
  }

  function onWindowPointerDown(e: PointerEvent) {
    if (!open || !wrapEl) return;
    if (!wrapEl.contains(e.target as Node)) open = false;
  }

  function onWindowKeyDown(e: KeyboardEvent) {
    if (!open) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      open = false;
    }
  }

  if (typeof window !== 'undefined') {
    window.addEventListener('pointerdown', onWindowPointerDown);
    window.addEventListener('keydown', onWindowKeyDown);
  }

  onDestroy(() => {
    if (typeof window !== 'undefined') {
      window.removeEventListener('pointerdown', onWindowPointerDown);
      window.removeEventListener('keydown', onWindowKeyDown);
    }
  });
</script>

<div class="om-wrap" bind:this={wrapEl}>
  <Button
    variant="secondary"
    size="sm"
    iconOnly={true}
    {disabled}
    ariaLabel={label}
    title={label}
    ariaHaspopup="menu"
    ariaExpanded={open}
    on:click={toggle}
  >
    <Icon name="dots-three" size={16} />
  </Button>

  {#if open && items.length}
    <div class="om-menu" role="menu" aria-label={label}>
      {#each items as item (item.id)}
        <button
          type="button"
          role="menuitem"
          disabled={item.disabled}
          class="om-item"
          class:is-danger={item.danger}
          class:is-active={item.active}
          on:click={() => pick(item)}
        >
          <span>{item.label}</span>
          {#if item.active}
            <Icon name="check" size={13} />
          {/if}
        </button>
      {/each}
    </div>
  {/if}
</div>

<style>
  .om-wrap {
    position: relative;
    flex: none;
  }

  .om-menu {
    position: absolute;
    top: calc(100% + 6px);
    right: 0;
    z-index: 45;
    min-width: 176px;
    padding: 5px;
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    border-radius: 10px;
    box-shadow: 0 12px 28px var(--shadow);
    display: grid;
    gap: 2px;
  }

  button.om-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    width: 100%;
    padding: 7px 10px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: 12.5px;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    white-space: nowrap;
  }

  button.om-item:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--accent);
  }

  button.om-item.is-active {
    color: var(--accent);
    background: var(--accent-soft-bg);
  }

  button.om-item.is-danger {
    color: var(--danger-text);
  }
  button.om-item.is-danger:hover:not(:disabled) {
    background: var(--danger-bg);
    color: var(--danger-text);
  }

  button.om-item:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
</style>
