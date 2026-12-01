<script lang="ts">
  // Global icon-only List / Grid view mode toggle aligned to 32px toolbar height.
  import Icon from './Icon.svelte';

  export let value: 'list' | 'grid' = 'list';
  export let onChange: (mode: 'list' | 'grid') => void = () => {};
  export let label = 'View mode';
</script>

<div class="vt" role="group" aria-label={label}>
  <button
    type="button"
    class="vt-btn"
    class:active={value === 'list'}
    aria-label="List"
    title="List view"
    aria-pressed={value === 'list'}
    on:click={() => onChange('list')}
  >
    <Icon name="list-bullets" size={15} />
  </button>
  <button
    type="button"
    class="vt-btn"
    class:active={value === 'grid'}
    aria-label="Grid"
    title="Grid view"
    aria-pressed={value === 'grid'}
    on:click={() => onChange('grid')}
  >
    <Icon name="squares-four" size={15} />
  </button>
</div>

<style>
  .vt {
    display: inline-flex;
    align-items: center;
    height: var(--ctrl-h-sm);
    padding: 2px;
    gap: 2px;
    background: var(--bg-input);
    border: 1px solid var(--border-strong);
    border-radius: var(--ctrl-radius);
    flex: none;
    box-sizing: border-box;
  }

  button.vt-btn {
    display: grid;
    place-items: center;
    width: calc(var(--ctrl-h-sm) - 4px);
    height: calc(var(--ctrl-h-sm) - 6px);
    padding: 0;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    transition: background-color 0.14s ease, color 0.14s ease;
  }

  button.vt-btn:hover {
    color: var(--text);
  }

  button.vt-btn.active {
    background: var(--bg-hover);
    color: var(--accent);
  }

  button.vt-btn:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
</style>
