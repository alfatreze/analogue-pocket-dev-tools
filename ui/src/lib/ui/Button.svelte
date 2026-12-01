<script lang="ts">
  // Global button primitive for consistent heights, spacing, variants, and focus states across all views.
  export let variant: 'primary' | 'secondary' | 'ghost' | 'danger' | 'danger-solid' = 'secondary';
  export let size: 'xs' | 'sm' | 'md' = 'sm';
  export let iconOnly = false;
  export let pill = false;
  export let active = false;
  export let disabled = false;
  export let autofocus = false;
  export let type: 'button' | 'submit' | 'reset' = 'button';
  export let title = '';
  export let ariaLabel = '';
  export let ariaPressed: boolean | undefined = undefined;
  export let ariaExpanded: boolean | undefined = undefined;
  export let ariaHaspopup: 'menu' | 'listbox' | 'dialog' | undefined = undefined;
  export let ariaControls: string | undefined = undefined;
  export let role: string | undefined = undefined;
  export let ariaChecked: boolean | undefined = undefined;
  export let className = '';
  export let el: HTMLButtonElement | undefined = undefined;
</script>

<button
  bind:this={el}
  {type}
  {disabled}
  {role}
  title={title || undefined}
  aria-label={ariaLabel || undefined}
  aria-pressed={ariaPressed}
  aria-expanded={ariaExpanded}
  aria-haspopup={ariaHaspopup}
  aria-controls={ariaControls}
  aria-checked={ariaChecked}
  data-autofocus={autofocus ? '' : undefined}
  {...$$restProps}
  class={`ui-btn v-${variant} s-${size} ${variant === 'primary' ? 'primary' : ''} ${variant === 'danger-solid' ? 'danger' : ''} ${iconOnly ? 'is-icon' : ''} ${pill ? 'is-pill' : ''} ${active ? 'is-active' : ''} ${className}`.trim()}
  on:click
>
  <slot />
</button>

<style>
  button.ui-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    margin: 0;
    box-sizing: border-box;
    font: inherit;
    line-height: 1;
    white-space: nowrap;
    border-radius: var(--ctrl-radius);
    border: 1px solid transparent;
    cursor: pointer;
    flex: none;
    transition: background-color 0.14s ease, border-color 0.14s ease, color 0.14s ease, filter 0.14s ease;
  }

  button.ui-btn.s-xs {
    height: var(--ctrl-h-xs);
    padding: 0 9px;
    font-size: var(--ctrl-font-xs);
  }

  button.ui-btn.s-sm {
    height: var(--ctrl-h-sm);
    padding: 0 12px;
    font-size: var(--ctrl-font-sm);
  }

  button.ui-btn.s-md {
    height: var(--ctrl-h-md);
    padding: 0 14px;
    font-size: var(--ctrl-font-md);
  }

  button.ui-btn.s-xs.is-icon {
    width: var(--ctrl-h-xs);
    padding: 0;
  }

  button.ui-btn.s-sm.is-icon {
    width: var(--ctrl-h-sm);
    padding: 0;
  }

  button.ui-btn.s-md.is-icon {
    width: var(--ctrl-h-md);
    padding: 0;
  }

  button.ui-btn.is-pill {
    height: auto;
    padding: 4px 10px;
    font-size: 11.5px;
    border-radius: 999px;
  }

  button.ui-btn.v-primary {
    background: var(--accent-solid);
    color: var(--accent-on-solid);
    border-color: transparent;
    font-weight: 600;
  }
  button.ui-btn.v-primary:hover:not(:disabled) {
    filter: brightness(1.06);
  }

  button.ui-btn.v-secondary {
    background: var(--bg-surface);
    color: var(--text);
    border-color: var(--border-strong);
    font-weight: 500;
  }
  button.ui-btn.v-secondary:hover:not(:disabled) {
    background: var(--bg-hover);
    border-color: var(--accent);
    color: var(--accent);
  }

  button.ui-btn.v-ghost {
    background: transparent;
    color: var(--text-secondary);
    border-color: transparent;
    font-weight: 500;
  }
  button.ui-btn.v-ghost:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--text);
  }

  button.ui-btn.v-danger {
    background: transparent;
    color: var(--danger-text);
    border-color: var(--danger-border);
    font-weight: 500;
  }
  button.ui-btn.v-danger:hover:not(:disabled) {
    background: var(--danger-bg);
  }

  button.ui-btn.v-danger-solid {
    background: var(--danger-text);
    color: var(--danger-bg);
    border-color: transparent;
    font-weight: 700;
  }
  button.ui-btn.v-danger-solid:hover:not(:disabled) {
    filter: brightness(1.06);
  }

  button.ui-btn.is-active {
    background: var(--accent-soft-bg);
    border-color: var(--accent-soft-border);
    color: var(--accent);
  }

  button.ui-btn:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  button.ui-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
</style>
