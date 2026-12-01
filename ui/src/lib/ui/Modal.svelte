<script lang="ts">
  // Global accessible modal dialog shell using lib/a11y.ts `use:modal` focus trap and standardized close/header/footer slots.
  import { createEventDispatcher } from 'svelte';
  import { modal } from '../a11y';
  import Button from './Button.svelte';
  import Icon from './Icon.svelte';

  export let title = '';
  export let eyebrow = '';
  export let titleId = 'ui-modal-title';
  export let ariaLabel = '';
  export let ariaDescribedby: string | undefined = undefined;
  export let role: 'dialog' | 'alertdialog' = 'dialog';
  export let size: 'sm' | 'md' | 'lg' | 'xl' | '2xl' = 'md';
  export let busy = false;
  export let closeLabel = '';
  export let closeAriaLabel = '';
  export let autofocusClose = false;
  export let showClose = true;
  export let hideHeader = false;
  export let flush = false;
  export let className = '';
  export let onClose: (() => void) | undefined = undefined;

  let modalEl: HTMLDivElement | undefined;
  const dispatch = createEventDispatcher<{ close: void }>();

  function handleClose() {
    if (busy) return;
    onClose?.();
    dispatch('close');
  }

  function onKeyDown(e: KeyboardEvent) {
    if (e.key !== 'Escape' || busy) return;
    const all = document.querySelectorAll('[aria-modal="true"]');
    if (all.length && modalEl && all[all.length - 1] !== modalEl) return;
    e.stopPropagation();
    handleClose();
  }
</script>

<svelte:window on:keydown={onKeyDown} />
<div class="ui-modal-layer">
  <div class="ui-modal-backdrop" role="presentation" on:click={handleClose}></div>
  <div
    bind:this={modalEl}
    class={`ui-modal s-${size} ${flush ? 'flush' : ''} ${className}`.trim()}
    {role}
    tabindex="-1"
    aria-modal="true"
    aria-labelledby={!ariaLabel && (title || titleId !== 'ui-modal-title') ? titleId : undefined}
    aria-label={ariaLabel || undefined}
    aria-describedby={ariaDescribedby}
    {...$$restProps}
    use:modal
  >
    {#if $$slots.header}
      <slot name="header" />
    {:else if !hideHeader}
      <header class="ui-modal-head">
        <div class="ui-modal-titles">
          {#if eyebrow}<p class="eyebrow">{eyebrow}</p>{/if}
          {#if title}<h2 id={titleId}>{title}</h2>{/if}
        </div>
        {#if showClose}
          {#if closeLabel}
            <Button
              variant="ghost"
              size="sm"
              disabled={busy}
              autofocus={autofocusClose}
              ariaLabel={closeAriaLabel}
              on:click={handleClose}
            >
              {closeLabel}
            </Button>
          {:else}
            <Button
              variant="ghost"
              size="sm"
              iconOnly={true}
              disabled={busy}
              autofocus={autofocusClose}
              ariaLabel={closeAriaLabel || 'Close'}
              title={closeAriaLabel || 'Close'}
              on:click={handleClose}
            >
              <Icon name="x" size={14} />
            </Button>
          {/if}
        {/if}
      </header>
    {/if}

    <div class="ui-modal-body">
      <slot />
    </div>

    {#if $$slots.footer}
      <footer class="ui-modal-foot">
        <slot name="footer" />
      </footer>
    {/if}
  </div>
</div>

<style>
  .ui-modal-layer {
    position: fixed;
    inset: 0;
    z-index: 100;
    display: grid;
    place-items: center;
    padding: 24px 16px;
    box-sizing: border-box;
  }

  .ui-modal-backdrop {
    position: absolute;
    inset: 0;
    background: var(--bg-backdrop);
  }

  .ui-modal {
    position: relative;
    z-index: 1;
    max-height: calc(100vh - 48px);
    overflow: auto;
    background: var(--bg-card);
    border: 1px solid var(--border);
    border-radius: 14px;
    padding: 22px 24px;
    box-shadow: 0 20px 60px var(--shadow);
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .ui-modal.s-sm {
    width: min(460px, calc(100vw - 32px));
  }
  .ui-modal.s-md {
    width: min(620px, calc(100vw - 32px));
  }
  .ui-modal.s-lg {
    width: min(740px, calc(100vw - 32px));
  }
  .ui-modal.s-xl {
    width: min(880px, calc(100vw - 32px));
  }
  .ui-modal.s-2xl {
    width: min(1160px, calc(100vw - 36px));
    height: min(90vh, 860px);
  }
  .ui-modal.flush {
    padding: 0;
    overflow: hidden;
    gap: 0;
  }
  .ui-modal.flush > .ui-modal-body {
    flex: 1;
    min-height: 0;
    gap: 0;
    overflow: hidden;
  }

  .ui-modal-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 12px;
    flex: none;
  }

  .ui-modal-titles {
    min-width: 0;
    flex: 1;
  }

  .ui-modal-titles .eyebrow {
    margin: 0 0 3px;
  }

  .ui-modal-titles h2 {
    margin: 0;
  }

  .ui-modal-body {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .ui-modal-foot {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    margin-top: 4px;
    flex: none;
  }
</style>
