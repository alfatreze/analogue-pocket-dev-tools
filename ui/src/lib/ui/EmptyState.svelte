<script lang="ts">
  // Global empty state container preserving .empty class for theme/test selectors.
  import Icon from './Icon.svelte';
  import type { IconName } from '../icons/phosphor';

  export let icon: IconName | '' = '';
  export let title = '';
  export let description = '';
  export let compact = false;
  export let dashed = true;
  export let className = '';
</script>

<section
  class={`empty ui-empty ${compact ? 'is-compact' : ''} ${dashed ? 'is-dashed' : ''} ${className}`.trim()}
>
  {#if $$slots.media}
    <div class="ui-empty-media"><slot name="media" /></div>
  {:else if icon}
    <div class="empty-art ui-empty-icon"><Icon name={icon} size={32} /></div>
  {/if}
  {#if title}<h2>{title}</h2>{/if}
  {#if description}<p>{description}</p>{/if}
  <slot />
  {#if $$slots.actions}
    <div class="ui-empty-actions"><slot name="actions" /></div>
  {/if}
</section>

<style>
  .ui-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    padding: 52px 20px;
    border-radius: 14px;
    border: 1px solid transparent;
  }

  .ui-empty.is-dashed {
    border: 1px dashed var(--border-strong);
  }

  .ui-empty.is-compact {
    padding: 28px 16px;
  }

  .ui-empty-media,
  .ui-empty-icon {
    color: var(--text-muted);
    margin-bottom: 12px;
  }

  .ui-empty h2 {
    margin: 0 0 6px;
    font-size: 16px;
  }

  .ui-empty p {
    margin: 0;
    color: var(--text-secondary);
    line-height: 1.55;
    max-width: 52ch;
    font-size: 13px;
  }

  .ui-empty-actions {
    margin-top: 16px;
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    justify-content: center;
  }
</style>
