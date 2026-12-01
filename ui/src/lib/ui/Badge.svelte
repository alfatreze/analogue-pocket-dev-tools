<script lang="ts">
  // Global pill/tag/status badge primitive replacing ad-hoc .chip, .cp-tag, .gv-badge, and .ov-badge classes.
  export let tone: 'neutral' | 'accent' | 'warn' | 'danger' | 'info' = 'neutral';
  export let size: 'sm' | 'md' = 'sm';
  export let pill = true;
  export let title = '';
  export let className = '';
</script>

<span
  title={title || undefined}
  class={`chip ui-badge tone-${tone} s-${size} ${tone === 'accent' ? 'capable' : ''} ${tone === 'warn' ? 'warn' : ''} ${tone === 'danger' ? 'bad' : ''} ${pill ? 'is-pill' : ''} ${className}`.trim()}
>
  <slot />
</span>

<style>
  .ui-badge {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    flex-shrink: 0;
    line-height: 1.25;
    font-weight: 600;
    white-space: nowrap;
  }

  .ui-badge.is-pill {
    border-radius: 999px;
  }

  .ui-badge:not(.is-pill) {
    border-radius: 6px;
  }

  .ui-badge.s-sm {
    padding: 3px 8px;
    font-size: 11px;
  }

  .ui-badge.s-md {
    padding: 5px 10px;
    font-size: 12px;
  }

  .ui-badge.tone-neutral {
    background: var(--bg-hover);
    color: var(--text-secondary);
  }

  .ui-badge.tone-accent {
    background: var(--accent-soft-bg);
    color: var(--accent-soft-text);
  }

  .ui-badge.tone-warn {
    background: var(--warn-bg);
    color: var(--warn-text);
  }

  .ui-badge.tone-danger {
    background: var(--danger-bg);
    color: var(--danger-text);
  }

  .ui-badge.tone-info {
    background: var(--info-bg);
    color: var(--info-text);
  }
</style>
