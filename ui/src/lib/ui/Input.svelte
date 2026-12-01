<script lang="ts">
  // Global single-line text/search/URL input primitive using canonical --ctrl-* sizing tokens.
  type InputEvent = Event & { currentTarget: HTMLInputElement };
  interface $$Events {
    input: InputEvent;
    change: InputEvent;
    keydown: KeyboardEvent & { currentTarget: HTMLInputElement };
    blur: FocusEvent & { currentTarget: HTMLInputElement };
    focus: FocusEvent & { currentTarget: HTMLInputElement };
  }
  export let value = '';
  export let type: 'text' | 'search' | 'url' | 'number' = 'text';
  export let size: 'xs' | 'sm' | 'md' = 'sm';
  export let placeholder = '';
  export let disabled = false;
  export let id: string | undefined = undefined;
  export let name: string | undefined = undefined;
  export let ariaLabel = '';
  export let title = '';
  export let className = '';
  export let el: HTMLInputElement | undefined = undefined;
</script>

<input
  bind:this={el}
  {type}
  {value}
  {id}
  {name}
  {placeholder}
  {disabled}
  title={title || undefined}
  aria-label={ariaLabel || undefined}
  {...$$restProps}
  class={`ui-input s-${size} ${className}`.trim()}
  on:input={(e) => {
    value = e.currentTarget.value;
  }}
  on:input
  on:change
  on:keydown
  on:blur
  on:focus
/>

<style>
  input.ui-input {
    display: block;
    flex: 1 1 auto;
    min-width: 0;
    width: 100%;
    box-sizing: border-box;
    margin: 0;
    appearance: none;
    -webkit-appearance: none;
    font: inherit;
    line-height: 1.2;
    color: var(--text);
    background: var(--bg-input);
    border: 1px solid var(--border-strong);
    border-radius: var(--ctrl-radius);
    transition: border-color 0.14s ease;
  }

  input.ui-input.s-xs {
    height: var(--ctrl-h-xs);
    padding: 0 9px;
    font-size: var(--ctrl-font-xs);
  }

  input.ui-input.s-sm {
    height: var(--ctrl-h-sm);
    padding: 0 11px;
    font-size: var(--ctrl-font-sm);
  }

  input.ui-input.s-md {
    height: var(--ctrl-h-md);
    padding: 0 12px;
    font-size: var(--ctrl-font-md);
  }

  input.ui-input::placeholder {
    color: var(--text-faint);
  }

  input.ui-input:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
    border-color: var(--accent);
  }

  input.ui-input:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }
</style>
