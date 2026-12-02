<script lang="ts">
  import { tick } from 'svelte';
  import { Badge, Button, Icon, ToggleSwitch } from '@ui';
  import { parseReleaseNotes } from './releaseNotes';
  import type { AppUpdateProgress, AppUpdateStatus } from './types';

  export let open = false;
  export let anchorEl: HTMLButtonElement | undefined = undefined;
  export let updateStatus: AppUpdateStatus | null = null;
  export let updateProgress: AppUpdateProgress | null = null;
  export let updateBusy = false;
  export let updateError = '';
  export let updateNote = '';
  export let onInstall: () => void;
  export let onCheck: () => void;
  export let onToggleAutoCheck: (enabled: boolean) => void;
  export let onOpenChangelog: () => void;
  export let onOpenExternal: (url: string) => void;
  export let onClose: () => void;

  const FALLBACK_POPOVER_WIDTH = 376;
  const VIEWPORT_MARGIN = 12;

  let panelEl: HTMLDivElement | undefined;
  let fallbackStyle = '';
  let prevOpen = false;

  const hasAnchorSupport = (): boolean =>
    typeof CSS !== 'undefined' &&
    typeof CSS.supports === 'function' &&
    CSS.supports('position-area: block-start');

  function updateFallbackPosition() {
    if (!open || hasAnchorSupport()) {
      fallbackStyle = '';
      return;
    }
    if (!anchorEl) {
      fallbackStyle = `left: ${VIEWPORT_MARGIN}px; bottom: 64px;`;
      return;
    }
    const rect = anchorEl.getBoundingClientRect();
    const maxLeft = Math.max(
      VIEWPORT_MARGIN,
      window.innerWidth - FALLBACK_POPOVER_WIDTH - VIEWPORT_MARGIN,
    );
    const left = Math.max(VIEWPORT_MARGIN, Math.min(rect.left, maxLeft));
    const bottom = Math.max(VIEWPORT_MARGIN, window.innerHeight - rect.top + 8);
    fallbackStyle = `left: ${Math.round(left)}px; bottom: ${Math.round(bottom)}px;`;
  }

  function closePopover(restoreFocus: boolean) {
    onClose();
    if (restoreFocus) {
      queueMicrotask(() => anchorEl?.focus());
    }
  }

  function onWindowKeydown(e: KeyboardEvent) {
    if (open && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closePopover(true);
    }
  }

  function onWindowResize() {
    if (open) updateFallbackPosition();
  }

  $: if (open && !prevOpen) {
    prevOpen = true;
    void tick().then(() => {
      updateFallbackPosition();
    });
  } else if (!open && prevOpen) {
    prevOpen = false;
    fallbackStyle = '';
  }

  $: currentVersion = updateStatus?.current_version ?? '0.3.0';
  $: isUpdateAvailable = Boolean(updateStatus?.update_available && updateStatus?.latest_version);
  $: hasCompatibleAsset = Boolean(updateStatus?.asset_name);
  $: hasReleaseNotes = Boolean(isUpdateAvailable && updateStatus?.release_notes?.trim());
  $: parsedNotes = hasReleaseNotes
    ? parseReleaseNotes(updateStatus?.release_notes ?? '', { maxBlocks: 8 })
    : null;
  $: displayError = updateError || updateStatus?.error || '';
  $: displayNote =
    updateNote && !(isUpdateAvailable && /^Update v.+ is ready\.?$/i.test(updateNote.trim()))
      ? updateNote
      : '';
</script>

<svelte:window on:keydown={onWindowKeydown} on:resize={onWindowResize} />

{#if open}
  <div class="upd-backdrop" role="presentation" on:click={() => closePopover(false)}></div>
  <div
    bind:this={panelEl}
    class="update-panel"
    style={fallbackStyle || undefined}
    role="dialog"
    aria-label="App updates"
  >
    <div class="upd-head">
      <div class="upd-title-group">
        <strong>App Updates</strong>
        {#if isUpdateAvailable && hasCompatibleAsset}
          <Badge tone="accent" size="sm">Update ready</Badge>
        {:else if isUpdateAvailable}
          <Badge tone="warn" size="sm">Release building</Badge>
        {:else}
          <Badge tone="neutral" size="sm">v{currentVersion}</Badge>
        {/if}
      </div>
      <Button
        variant="ghost"
        size="xs"
        iconOnly
        ariaLabel="Close app updates"
        title="Close"
        on:click={() => closePopover(true)}
      >
        <Icon name="x" size={14} />
      </Button>
    </div>

    <div class="upd-body">
      {#if isUpdateAvailable && updateStatus?.latest_version}
        <section class="upd-hero" aria-label="Available version">
          <div class="upd-version-line">
            <span class="upd-version-new">Version v{updateStatus.latest_version}</span>
            <span class="upd-version-from">from v{currentVersion}</span>
          </div>

          <div class="upd-meta">
            <Icon name="package" size={13} />
            {#if updateStatus.asset_name}
              <code class="upd-asset" title={updateStatus.asset_name}>{updateStatus.asset_name}</code>
              <span class="upd-verified">
                <Icon name="check" size={11} />
                SHA-256
              </span>
            {:else}
              <span class="upd-asset-label">Release assets uploading for this platform…</span>
            {/if}
          </div>
        </section>

        {#if parsedNotes && parsedNotes.blocks.length > 0}
          <section class="upd-notes-wrap" aria-label="Release notes">
            <div class="upd-notes-head">
              <span class="upd-notes-label">What's new</span>
              <div class="upd-notes-links">
                <Button variant="ghost" size="xs" on:click={onOpenChangelog}>
                  <Icon name="clock-counter-clockwise" size={12} />
                  Changelog
                </Button>
                {#if updateStatus.release_url}
                  <Button
                    variant="ghost"
                    size="xs"
                    on:click={() => updateStatus?.release_url && onOpenExternal(updateStatus.release_url)}
                  >
                    <Icon name="github-logo" size={12} />
                    GitHub
                  </Button>
                {/if}
              </div>
            </div>

            <div class="upd-notes">
              {#each parsedNotes.blocks as block}
                {#if block.kind === 'heading'}
                  <h4>{block.text}</h4>
                {:else if block.kind === 'bullet'}
                  <div class="upd-bullet">
                    <span class="upd-bullet-dot" aria-hidden="true">•</span>
                    <span>
                      {#each block.tokens as tok}
                        {#if tok.kind === 'code'}
                          <code>{tok.text}</code>
                        {:else if tok.kind === 'bold-code'}
                          <strong><code>{tok.text}</code></strong>
                        {:else if tok.kind === 'bold'}
                          <strong>{tok.text}</strong>
                        {:else}
                          {tok.text}
                        {/if}
                      {/each}
                    </span>
                  </div>
                {:else}
                  <p>
                    {#each block.tokens as tok}
                      {#if tok.kind === 'code'}
                        <code>{tok.text}</code>
                      {:else if tok.kind === 'bold-code'}
                        <strong><code>{tok.text}</code></strong>
                      {:else if tok.kind === 'bold'}
                        <strong>{tok.text}</strong>
                      {:else}
                        {tok.text}
                      {/if}
                    {/each}
                  </p>
                {/if}
              {/each}

              {#if parsedNotes.truncated}
                <button type="button" class="upd-read-more" on:click={onOpenChangelog}>
                  Read full changelog
                </button>
              {/if}
            </div>
          </section>
        {/if}
      {:else}
        <section class="upd-up-to-date" aria-label="Update status">
          <span class="upd-status-badge" aria-hidden="true">
            <Icon name="check" size={14} />
          </span>
          <div class="upd-status-copy">
            <strong>{updateBusy ? 'Checking for updates…' : "You're up to date"}</strong>
            <small>Installed v{currentVersion} · GitHub Releases</small>
          </div>
        </section>
      {/if}

      {#if updateProgress}
        <div class="upd-prog">
          <div class="upd-prog-row">
            <small>{updateProgress.message}</small>
            <small class="upd-prog-pct">{updateProgress.percent}%</small>
          </div>
          <div class="upd-bar" aria-hidden="true">
            <span style={`width: ${updateProgress.percent}%`}></span>
          </div>
        </div>
      {/if}

      {#if displayError}
        <div class="upd-err" role="alert">
          <Icon name="warning" size={14} />
          <span>{displayError}</span>
        </div>
      {/if}

      {#if displayNote}
        <p class="upd-note" role="status">{displayNote}</p>
      {/if}
    </div>

    <div class="upd-pref">
      <span class="upd-pref-label">Auto-check on launch</span>
      <ToggleSwitch
        checked={updateStatus?.auto_check ?? true}
        label="Auto-check on launch"
        on:click={() => onToggleAutoCheck(!(updateStatus?.auto_check ?? true))}
      />
    </div>

    <footer class="upd-actions">
      {#if isUpdateAvailable && updateStatus}
        <Button
          variant="primary"
          size="sm"
          className="upd-primary"
          disabled={updateBusy || !hasCompatibleAsset}
          on:click={onInstall}
        >
          <Icon name="download-simple" size={14} />
          {#if !hasCompatibleAsset}
            Waiting for installer…
          {:else}
            {updateStatus.can_install_in_place ? 'Update & Restart' : 'Download Installer'}
          {/if}
        </Button>
        <Button
          variant="secondary"
          size="sm"
          iconOnly
          disabled={updateBusy}
          title="Check for updates now"
          ariaLabel="Check for updates now"
          on:click={onCheck}
        >
          <Icon name="arrow-clockwise" size={14} />
        </Button>
      {:else}
        <Button
          variant="secondary"
          size="sm"
          className="upd-primary"
          disabled={updateBusy}
          on:click={onCheck}
        >
          <Icon name="arrow-clockwise" size={14} />
          {updateBusy ? 'Checking…' : 'Check Now'}
        </Button>
        <Button variant="ghost" size="sm" on:click={onOpenChangelog}>
          <Icon name="clock-counter-clockwise" size={14} />
          Changelog
        </Button>
        {#if updateStatus?.release_url}
          <Button
            variant="ghost"
            size="sm"
            iconOnly
            title="View release on GitHub"
            ariaLabel="View release on GitHub"
            on:click={() => updateStatus?.release_url && onOpenExternal(updateStatus.release_url)}
          >
            <Icon name="github-logo" size={15} />
          </Button>
        {/if}
      {/if}
    </footer>

    {#if isUpdateAvailable && !hasReleaseNotes}
      <div class="upd-secondary-links">
        <Button variant="ghost" size="xs" on:click={onOpenChangelog}>
          <Icon name="clock-counter-clockwise" size={12} />
          Changelog
        </Button>
        {#if updateStatus?.release_url}
          <Button
            variant="ghost"
            size="xs"
            on:click={() => updateStatus?.release_url && onOpenExternal(updateStatus.release_url)}
          >
            <Icon name="github-logo" size={12} />
            GitHub
          </Button>
        {/if}
      </div>
    {/if}
  </div>
{/if}

<style>
  .upd-backdrop {
    position: fixed;
    inset: 0;
    z-index: 39;
    background: transparent;
  }

  .update-panel {
    position: fixed;
    left: 12px;
    bottom: 64px;
    width: min(376px, calc(100vw - 24px));
    max-height: calc(100vh - 32px);
    z-index: 40;
    background: var(--bg-card);
    border: 1px solid var(--border);
    border-radius: 12px;
    box-shadow: 0 12px 32px var(--shadow);
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    color: var(--text);
    transform-origin: bottom left;
    animation: upd-fade 140ms ease-out both;
  }

  @supports (position-area: block-start) {
    .update-panel {
      position-anchor: --upd-trigger;
      inset: auto;
      margin: 0 0 8px 0;
      position-area: block-start span-inline-end;
      position-try-fallbacks: flip-block, flip-inline;
    }
  }

  @media (prefers-reduced-motion: no-preference) {
    .update-panel {
      animation: upd-grow 200ms ease-out both, upd-fade 140ms ease-out both;
      animation:
        upd-grow 240ms linear(0, 0.45 18%, 1.04 48%, 0.99 72%, 1) both,
        upd-fade 140ms ease-out both;
    }
  }

  @keyframes upd-fade {
    from {
      opacity: 0;
    }
  }

  @keyframes upd-grow {
    from {
      scale: 0.96;
    }
  }

  .upd-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    min-width: 0;
  }

  .upd-title-group {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    flex: 1;
  }

  .upd-title-group strong {
    font-size: 13.5px;
    font-weight: 700;
    letter-spacing: -0.01em;
    color: var(--text-strong);
    white-space: nowrap;
  }

  .upd-body {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
    overflow: hidden;
  }

  .upd-hero {
    display: flex;
    flex-direction: column;
    gap: 7px;
    min-width: 0;
  }

  .upd-version-line {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
    font-variant-numeric: tabular-nums;
    min-width: 0;
  }

  .upd-version-new {
    font-size: 14px;
    font-weight: 700;
    color: var(--text-strong);
    letter-spacing: -0.015em;
  }

  .upd-version-from {
    font-size: 12px;
    color: var(--text-muted);
    white-space: nowrap;
  }

  .upd-meta {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    padding: 6px 8px;
    border-radius: 8px;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    font-size: 11.5px;
  }

  .upd-meta > :global(svg) {
    flex: none;
    color: var(--text-muted);
  }

  .upd-asset {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: ui-monospace, SFMono-Regular, 'SF Mono', Menlo, Consolas, monospace;
    font-size: 11px;
    color: var(--text);
  }

  .upd-asset-label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-secondary);
  }

  .upd-verified {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    flex: none;
    padding: 2px 6px;
    border-radius: 999px;
    background: var(--accent-soft-bg);
    color: var(--accent-soft-text);
    font-size: 10.5px;
    font-weight: 600;
    white-space: nowrap;
  }

  .upd-notes-wrap {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }

  .upd-notes-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    min-width: 0;
  }

  .upd-notes-label {
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--text-muted);
  }

  .upd-notes-links {
    display: flex;
    align-items: center;
    gap: 2px;
    flex: none;
  }

  .upd-notes {
    max-height: 152px;
    overflow-y: auto;
    padding: 10px 11px;
    border-radius: 8px;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    display: grid;
    gap: 6px;
    font-size: 12px;
    line-height: 1.45;
    color: var(--text-secondary);
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .upd-notes h4 {
    margin: 3px 0 0;
    font-size: 11px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-strong);
  }

  .upd-notes h4:first-child {
    margin-top: 0;
  }

  .upd-notes p {
    margin: 0;
  }

  .upd-notes strong {
    color: var(--text-strong);
    font-weight: 600;
  }

  .upd-notes code {
    font-family: ui-monospace, SFMono-Regular, 'SF Mono', Menlo, Consolas, monospace;
    font-size: 11px;
    padding: 1px 4px;
    border-radius: 4px;
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    color: var(--text);
  }

  .upd-bullet {
    display: flex;
    align-items: flex-start;
    gap: 6px;
  }

  .upd-bullet-dot {
    color: var(--text-muted);
    line-height: 1.4;
    flex: none;
  }

  .upd-read-more {
    justify-self: start;
    padding: 2px 0 0;
    margin-top: 2px;
    background: transparent;
    border: 0;
    font: inherit;
    font-size: 11.5px;
    font-weight: 600;
    color: var(--accent);
    cursor: pointer;
  }

  .upd-read-more:hover {
    text-decoration: underline;
  }

  .upd-read-more:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
    border-radius: 4px;
  }

  .upd-up-to-date {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 11px;
    border-radius: 9px;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    min-width: 0;
  }

  .upd-status-badge {
    width: 28px;
    height: 28px;
    border-radius: 999px;
    background: var(--accent-soft-bg);
    color: var(--accent-soft-text);
    display: grid;
    place-items: center;
    flex: none;
  }

  .upd-status-copy {
    display: grid;
    gap: 2px;
    min-width: 0;
  }

  .upd-status-copy strong {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-strong);
  }

  .upd-status-copy small {
    font-size: 11.5px;
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }

  .upd-prog {
    display: grid;
    gap: 5px;
  }

  .upd-prog-row {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    color: var(--text-secondary);
    font-size: 11.5px;
  }

  .upd-prog-pct {
    font-variant-numeric: tabular-nums;
    flex: none;
  }

  .upd-bar {
    height: 5px;
    border-radius: 999px;
    background: var(--bg-subtle);
    overflow: hidden;
  }

  .upd-bar span {
    display: block;
    height: 100%;
    background: var(--accent-solid);
    transition: width 0.18s ease;
  }

  .upd-err {
    display: flex;
    align-items: flex-start;
    gap: 7px;
    padding: 8px 10px;
    border-radius: 8px;
    background: var(--danger-bg);
    border: 1px solid var(--danger-border);
    color: var(--danger-text);
    font-size: 11.5px;
    line-height: 1.4;
  }

  .upd-err > :global(svg) {
    flex: none;
    margin-top: 1px;
  }

  .upd-note {
    margin: 0;
    font-size: 11.5px;
    color: var(--accent);
    line-height: 1.4;
  }

  .upd-pref {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding-top: 10px;
    border-top: 1px solid var(--border-subtle);
  }

  .upd-pref-label {
    font-size: 12px;
    color: var(--text-secondary);
  }

  .upd-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .upd-actions :global(.upd-primary) {
    flex: 1 1 auto;
    min-width: 0;
  }

  .upd-secondary-links {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 4px;
    margin-top: -6px;
  }
</style>
