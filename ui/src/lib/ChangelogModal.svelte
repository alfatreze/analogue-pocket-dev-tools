<script lang="ts">
  import { onMount } from 'svelte';
  import { Badge, Button, Icon, Modal } from '@ui';
  import { errorMessage } from './backend';
  import { appUpdateHistory } from './tau-api';
  import type {
    AppReleaseHistoryEntry,
    AppUpdateProgress,
    AppUpdateStatus,
  } from './types';

  export let currentVersion: string;
  export let updateStatus: AppUpdateStatus | null = null;
  export let updateProgress: AppUpdateProgress | null = null;
  export let updateBusy = false;
  export let onInstall: () => void;
  export let onOpenExternal: (url: string) => void;
  export let onClose: () => void;

  type InlineToken = { kind: 'text' | 'code' | 'bold'; text: string };
  type NoteBlock =
    | { kind: 'heading'; text: string }
    | { kind: 'bullet'; tokens: InlineToken[] }
    | { kind: 'paragraph'; tokens: InlineToken[] };

  let loading = true;
  let error = '';
  let entries: AppReleaseHistoryEntry[] = [];

  async function loadHistory(forceRefresh = false) {
    loading = true;
    error = '';
    try {
      entries = await appUpdateHistory(forceRefresh);
    } catch (e) {
      error = errorMessage(e);
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    void loadHistory(false);
  });

  function tokenizeInline(line: string): InlineToken[] {
    const out: InlineToken[] = [];
    const pattern = /(`[^`]+`|\*\*[^*]+\*\*)/g;
    let lastIndex = 0;
    for (const match of line.matchAll(pattern)) {
      const idx = match.index ?? 0;
      if (idx > lastIndex) {
        out.push({ kind: 'text', text: line.slice(lastIndex, idx) });
      }
      const raw = match[0];
      if (raw.startsWith('`') && raw.endsWith('`')) {
        out.push({ kind: 'code', text: raw.slice(1, -1) });
      } else if (raw.startsWith('**') && raw.endsWith('**')) {
        out.push({ kind: 'bold', text: raw.slice(2, -2) });
      }
      lastIndex = idx + raw.length;
    }
    if (lastIndex < line.length) {
      out.push({ kind: 'text', text: line.slice(lastIndex) });
    }
    return out.length ? out : [{ kind: 'text', text: line }];
  }

  function parseNotes(raw: string): NoteBlock[] {
    const blocks: NoteBlock[] = [];
    for (const rawLine of raw.split('\n')) {
      const line = rawLine.trim();
      if (!line) continue;
      const heading = line.match(/^#{1,6}\s+(.+)$/);
      if (heading) {
        blocks.push({ kind: 'heading', text: heading[1].trim() });
        continue;
      }
      const bullet = line.match(/^[-*]\s+(.+)$/);
      if (bullet) {
        blocks.push({ kind: 'bullet', tokens: tokenizeInline(bullet[1].trim()) });
        continue;
      }
      blocks.push({ kind: 'paragraph', tokens: tokenizeInline(line) });
    }
    return blocks;
  }

  function formatDate(iso: string): string {
    if (!iso) return '';
    return iso.slice(0, 10);
  }
</script>

<Modal
  title="Release History & Changelog"
  eyebrow={`Installed v${currentVersion}`}
  size="lg"
  on:close={onClose}
>
  <div class="cl-body">
    <div class="cl-toolbar">
      <p class="cl-sub">Past GitHub Releases and changelogs for Analogue Pocket Dev Tools.</p>
      <div class="cl-toolbar-actions">
        <Button
          variant="ghost"
          size="xs"
          disabled={loading}
          on:click={() => loadHistory(true)}
        >
          <Icon name="arrow-clockwise" size={13} />
          {loading ? 'Refreshing…' : 'Refresh'}
        </Button>
      </div>
    </div>

    {#if updateStatus?.update_available && updateStatus.latest_version}
      <div class="cl-banner">
        <div class="cl-banner-copy">
          <strong>Update v{updateStatus.latest_version} is ready</strong>
          <small>
            {#if updateStatus.asset_name}
              Verified SHA-256 package: <code>{updateStatus.asset_name}</code>
            {:else}
              Ready to install with SHA-256 verification.
            {/if}
          </small>
        </div>
        <Button variant="primary" size="xs" disabled={updateBusy} on:click={onInstall}>
          <Icon name="download-simple" size={13} />
          {updateStatus.can_install_in_place ? 'Update & Restart' : 'Download Installer'}
        </Button>
      </div>
    {/if}

    {#if updateProgress}
      <div class="cl-prog">
        <small>{updateProgress.message} ({updateProgress.percent}%)</small>
        <div class="cl-bar" aria-hidden="true">
          <span style={`width: ${updateProgress.percent}%`}></span>
        </div>
      </div>
    {/if}

    {#if loading && entries.length === 0}
      <p class="cl-state">Loading release history from GitHub…</p>
    {:else if error}
      <div class="cl-err" role="alert">
        <p>{error}</p>
        <Button variant="ghost" size="xs" on:click={() => loadHistory(true)}>Retry</Button>
      </div>
    {:else if entries.length === 0}
      <p class="cl-state">No published GitHub releases found yet.</p>
    {:else}
      <div class="cl-list">
        {#each entries as entry (entry.tag_name)}
          <article class="cl-card" class:is-current={entry.is_current}>
            <header class="cl-card-head">
              <div class="cl-card-title">
                <strong>v{entry.version}</strong>
                {#if entry.title && entry.title !== entry.tag_name}
                  <span class="cl-title-text">{entry.title}</span>
                {/if}
              </div>
              <div class="cl-card-meta">
                {#if entry.is_newer}
                  <Badge tone="accent" size="sm">Update available</Badge>
                {/if}
                {#if entry.is_current}
                  <Badge tone="accent" size="sm">
                    <Icon name="check" size={11} />
                    Installed
                  </Badge>
                {/if}
                {#if entry.prerelease}
                  <Badge tone="warn" size="sm">Pre-release</Badge>
                {/if}
                {#if entry.published_at}
                  <time class="cl-date" datetime={entry.published_at}>
                    {formatDate(entry.published_at)}
                  </time>
                {/if}
                {#if entry.html_url}
                  <Button
                    variant="ghost"
                    size="xs"
                    on:click={() => onOpenExternal(entry.html_url)}
                  >
                    GitHub
                  </Button>
                {/if}
              </div>
            </header>

            {#if entry.notes.trim()}
              <div class="cl-notes">
                {#each parseNotes(entry.notes) as block}
                  {#if block.kind === 'heading'}
                    <h4>{block.text}</h4>
                  {:else if block.kind === 'bullet'}
                    <div class="cl-bullet">
                      <span class="cl-dot" aria-hidden="true">•</span>
                      <span>
                        {#each block.tokens as tok}
                          {#if tok.kind === 'code'}
                            <code>{tok.text}</code>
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
                        {:else if tok.kind === 'bold'}
                          <strong>{tok.text}</strong>
                        {:else}
                          {tok.text}
                        {/if}
                      {/each}
                    </p>
                  {/if}
                {/each}
              </div>
            {:else}
              <p class="cl-empty-notes">No release notes provided for this tag.</p>
            {/if}
          </article>
        {/each}
      </div>
    {/if}
  </div>
</Modal>

<style>
  .cl-body{display:grid;gap:12px}
  .cl-toolbar{display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap}
  .cl-sub{margin:0;font-size:12.5px;color:var(--text-secondary)}
  .cl-toolbar-actions{display:flex;gap:8px;align-items:center}
  .cl-banner{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:10px 12px;border-radius:8px;background:var(--accent-soft-bg);border:1px solid var(--border)}
  .cl-banner-copy{display:grid;gap:2px}
  .cl-banner-copy strong{font-size:12.5px}
  .cl-banner-copy small{font-size:11.5px;color:var(--text-secondary)}
  .cl-prog{display:grid;gap:5px}
  .cl-prog small{font-size:11.5px;color:var(--text-secondary)}
  .cl-bar{height:5px;border-radius:999px;background:var(--bg-subtle);overflow:hidden}
  .cl-bar span{display:block;height:100%;background:var(--accent-solid);transition:width .18s ease}
  .cl-state,.cl-empty-notes{margin:0;font-size:12.5px;color:var(--text-secondary)}
  .cl-err{display:flex;align-items:center;justify-content:space-between;gap:10px;padding:10px 12px;border-radius:8px;background:var(--bg-subtle);border:1px solid var(--border);color:var(--danger-text);font-size:12.5px}
  .cl-err p{margin:0}
  .cl-list{display:grid;gap:10px}
  .cl-card{padding:12px 14px;border-radius:10px;background:var(--bg-subtle);border:1px solid var(--border-subtle);display:grid;gap:8px}
  .cl-card.is-current{border-color:var(--accent-solid)}
  .cl-card-head{display:flex;align-items:flex-start;justify-content:space-between;gap:10px;flex-wrap:wrap}
  .cl-card-title{display:flex;align-items:baseline;gap:8px;flex-wrap:wrap}
  .cl-card-title strong{font-size:14px}
  .cl-title-text{font-size:12.5px;color:var(--text-secondary)}
  .cl-card-meta{display:flex;align-items:center;gap:6px;flex-wrap:wrap}
  .cl-date{font-size:11.5px;color:var(--text-secondary)}
  .cl-notes{display:grid;gap:5px;font-size:12.5px;line-height:1.45;color:var(--text-primary)}
  .cl-notes h4{margin:4px 0 0;font-size:12px;text-transform:uppercase;letter-spacing:.04em;color:var(--text-secondary)}
  .cl-notes p{margin:0}
  .cl-bullet{display:flex;align-items:flex-start;gap:7px}
  .cl-dot{color:var(--text-secondary);line-height:1.35}
  .cl-notes code,.cl-banner code{font-size:11.5px;padding:1px 5px;border-radius:4px;background:var(--bg-card);border:1px solid var(--border-subtle)}
</style>
