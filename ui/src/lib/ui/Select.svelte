<script lang="ts">
  // Global select primitive overriding macOS WKWebView native height collapse with canonical --ctrl-* sizing tokens.
  import Icon from './Icon.svelte';

  type SelectEvent = Event & { currentTarget: HTMLSelectElement };
  interface $$Events {
    change: SelectEvent;
    input: SelectEvent;
  }

  export let value: string | number = '';
  export let size: 'xs' | 'sm' | 'md' = 'sm';
  export let disabled = false;
  export let id: string | undefined = undefined;
  export let name: string | undefined = undefined;
  export let ariaLabel = '';
  export let title = '';
  export let fullWidth = false;
  export let className = '';
  export let el: HTMLSelectElement | undefined = undefined;
</script>

<div class={`ui-select-wrap s-${size} ${fullWidth ? 'full' : ''} ${className}`.trim()}>
  <select
    bind:this={el}
    bind:value
    {id}
    {name}
    {disabled}
    title={title || undefined}
    aria-label={ariaLabel || undefined}
    {...$$restProps}
    class="ui-select"
    on:change
    on:input
  >
    <slot />
  </select>
  <span class="ui-select-caret" aria-hidden="true">
    <Icon name="caret-down" size={13} />
  </span>
</div>

<style>
  .ui-select-wrap {
    position: relative;
    display: inline-flex;
    align-items: center;
    flex: 0 1 auto;
    max-width: 100%;
    min-width: 0;
  }

  .ui-select-wrap.full {
    display: flex;
    width: 100%;
  }

  select.ui-select {
    appearance: none;
    -webkit-appearance: none;
    background-image: none;
    width: 100%;
    box-sizing: border-box;
    margin: 0;
    font: inherit;
    line-height: 1.2;
    color: var(--text);
    background-color: var(--bg-input);
    border: 1px solid var(--border-strong);
    border-radius: var(--ctrl-radius);
    cursor: pointer;
    transition: border-color 0.14s ease;
  }

  .ui-select-wrap.s-xs select.ui-select {
    height: var(--ctrl-h-xs);
    padding: 0 26px 0 9px;
    font-size: var(--ctrl-font-xs);
  }

  .ui-select-wrap.s-sm select.ui-select {
    height: var(--ctrl-h-sm);
    padding: 0 30px 0 10px;
    font-size: var(--ctrl-font-sm);
  }

  .ui-select-wrap.s-md select.ui-select {
    height: var(--ctrl-h-md);
    padding: 0 32px 0 12px;
    font-size: var(--ctrl-font-md);
  }

  select.ui-select:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
    border-color: var(--accent);
  }

  select.ui-select:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }

  .ui-select-caret {
    position: absolute;
    right: 9px;
    pointer-events: none;
    display: inline-flex;
    align-items: center;
    color: var(--text-muted);
  }

  @media (forced-colors: active) {
    select.ui-select {
      appearance: auto;
      -webkit-appearance: auto;
      padding-right: 10px;
    }
    .ui-select-caret {
      display: none;
    }
  }
</style>
