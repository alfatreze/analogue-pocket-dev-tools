<script lang="ts">
  import { onMount } from 'svelte';
  import { Badge, Button, EmptyState, Icon, Tabs } from '@ui';
  import cliAndMcpDoc from '../../../docs/CLI_AND_MCP.md?raw';
  import DocSpans from './DocSpans.svelte';
  import {
    parseCliAndMcpManual,
    type DocChapter,
  } from './helpDocParser';
  import { cliSyncStatus, mcpServerStatus } from './tau-api';
  import type { CliSyncStatus, McpServerStatus } from './types';

  export let openMcpServer: () => void = () => {};

  const manual = parseCliAndMcpManual(cliAndMcpDoc);

  type ChapterTabId = string; // 'all' | chapter.id
  let activeTab: ChapterTabId = manual.chapters[0]?.id ?? 'all';
  let query = '';
  let copiedKey = '';
  let mcpStatus: McpServerStatus | null = null;
  let cliStatus: CliSyncStatus | null = null;

  onMount(async () => {
    try {
      const [m, c] = await Promise.all([
        mcpServerStatus().catch(() => null),
        cliSyncStatus().catch(() => null),
      ]);
      mcpStatus = m;
      cliStatus = c;
    } catch {
      /* ignore runtime lookup failure in static preview */
    }
  });

  async function copyText(key: string, text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copiedKey = key;
      setTimeout(() => {
        if (copiedKey === key) copiedKey = '';
      }, 1600);
    } catch {
      /* ignore clipboard refusal */
    }
  }

  function hintTone(text: string): 'accent' | 'info' | 'warn' | 'danger' | null {
    const t = text.trim();
    if (t === 'RO' || t === 'RO/Net') return 'accent';
    if (t === 'W' || t === 'W/Idem' || t === 'W/Idem/Net') return 'info';
    if (t === 'D' || t === 'D/Idem' || t === 'D/Net') return 'danger';
    return null;
  }

  $: trimmedQuery = query.trim().toLowerCase();
  $: isSearching = trimmedQuery.length > 0;

  function filteredSubsections(ch: DocChapter, q: string) {
    if (!q) return ch.subsections;
    return ch.subsections.filter((s) => s.searchText.includes(q));
  }

  $: visibleChapters = isSearching
    ? manual.chapters
        .map((ch) => ({
          ...ch,
          subsections: filteredSubsections(ch, trimmedQuery),
        }))
        .filter((ch) => ch.subsections.length > 0)
    : activeTab === 'all'
      ? manual.chapters
      : manual.chapters.filter((ch) => ch.id === activeTab);

  $: totalMatchingSections = visibleChapters.reduce((acc, ch) => acc + ch.subsections.length, 0);

  $: tabItems = [
    ...manual.chapters.map((ch) => ({
      id: ch.id,
      label: ch.tabLabel,
      icon: ch.id.includes('3-')
        ? 'cpu'
        : ch.id.includes('2-')
          ? 'squares-four'
          : ch.id.includes('1-')
            ? 'terminal'
            : 'list-bullets',
      count: ch.subsections.length || null,
    })),
    {
      id: 'all',
      label: 'Full Reference',
      icon: 'info',
      count: null,
    },
  ];
</script>

<section class="page hp" aria-labelledby="help-title">
  <header class="hp-header">
    <div>
      <p class="eyebrow">DEVELOPER DOCUMENTATION</p>
      <h1 id="help-title">Help &amp; CLI / MCP Docs</h1>
      <p class="lede">
        Complete offline reference for the <code>apdt</code> CLI, 1:1 parity MCP server, transports, schemas, and recipes.
      </p>
    </div>

    <div class="hp-header-actions">
      {#if mcpStatus}
        <button type="button" class="hp-live-chip" on:click={openMcpServer} title="Open MCP Server settings">
          <span class="hp-dot" class:on={mcpStatus.running} aria-hidden="true"></span>
          <span>
            MCP {mcpStatus.running ? `Live · ${mcpStatus.tools.length} tools` : `${mcpStatus.tools.length} tools`}
          </span>
        </button>
      {/if}
      {#if cliStatus}
        <Badge tone={cliStatus.in_sync ? 'accent' : 'neutral'} size="md">
          CLI v{cliStatus.installed_version || cliStatus.app_version}
        </Badge>
      {/if}
      <Button variant="secondary" size="sm" on:click={() => copyText('full-doc', cliAndMcpDoc)}>
        <Icon name={copiedKey === 'full-doc' ? 'check' : 'list-bullets'} size={14} />
        {copiedKey === 'full-doc' ? 'Copied Markdown' : 'Copy Full Docs'}
      </Button>
    </div>
  </header>

  <div class="hp-search-bar">
    <span class="hp-search-ic" aria-hidden="true">
      <Icon name="magnifying-glass" size={16} />
    </span>
    <input
      type="search"
      class="hp-search-input"
      aria-label="Search CLI and MCP documentation"
      placeholder="Search commands, flags (--virtual-pins), MCP tools (pocket_quartus_fit_start), endpoints, errors…"
      bind:value={query}
    />
    {#if isSearching}
      <span class="hp-search-count">
        {totalMatchingSections} {totalMatchingSections === 1 ? 'section' : 'sections'}
      </span>
      <Button variant="ghost" size="xs" on:click={() => (query = '')}>Clear</Button>
    {/if}
  </div>

  {#if !isSearching}
    <Tabs
      items={tabItems}
      value={activeTab}
      ariaLabel="Documentation chapters"
      onChange={(id) => (activeTab = id)}
    />
  {/if}

  <div class="hp-stack">
    {#if !isSearching && (activeTab === manual.chapters[0]?.id || activeTab === 'all')}
      <div class="hp-intro-card">
        {#each manual.introBlocks as block, bIdx (`intro-${bIdx}`)}
          {#if block.type === 'callout'}
            <div class={`hp-callout tone-${block.tone}`}>
              <Icon name={block.tone === 'important' || block.tone === 'warning' ? 'warning' : 'info'} size={16} />
              <div>
                <strong>{block.title}: </strong>
                <DocSpans spans={block.spans} />
              </div>
            </div>
          {:else if block.type === 'paragraph'}
            <p class="hp-intro-p">
              <DocSpans spans={block.spans} />
            </p>
          {/if}
        {/each}
      </div>
    {/if}

    {#if visibleChapters.length === 0}
      <EmptyState
        icon="magnifying-glass"
        title="No matching documentation sections"
        description={`No sections matched "${query}". Try searching a CLI subcommand like quartus-fit, an environment variable, or an MCP tool name.`}
      >
        <svelte:fragment slot="actions">
          <Button variant="secondary" size="sm" on:click={() => (query = '')}>Clear search</Button>
        </svelte:fragment>
      </EmptyState>
    {:else}
      {#each visibleChapters as chapter (chapter.id)}
        <section class="hp-chapter" aria-label={chapter.title}>
          <div class="hp-chapter-head">
            <h2>{chapter.title}</h2>
            <Badge tone="neutral">
              {chapter.subsections.length} {chapter.subsections.length === 1 ? 'section' : 'sections'}
            </Badge>
          </div>

          {#if !isSearching && chapter.introBlocks.length > 0}
            <div class="hp-chapter-intro">
              {#each chapter.introBlocks as block, bIdx (`ch-intro-${chapter.id}-${bIdx}`)}
                {#if block.type === 'callout'}
                  <div class={`hp-callout tone-${block.tone}`}>
                    <Icon name={block.tone === 'important' || block.tone === 'warning' ? 'warning' : 'info'} size={16} />
                    <div>
                      <strong>{block.title}: </strong>
                      <DocSpans spans={block.spans} />
                    </div>
                  </div>
                {:else if block.type === 'paragraph'}
                  <p class="hp-p">
                    <DocSpans spans={block.spans} />
                  </p>
                {:else if block.type === 'list'}
                  <ul class="hp-ul">
                    {#each block.items as li}
                      <li>
                        <span>
                          <DocSpans spans={li.spans} />
                        </span>
                      </li>
                    {/each}
                  </ul>
                {/if}
              {/each}
            </div>
          {/if}

          <div class="hp-sub-list">
            {#each chapter.subsections as sub (sub.id)}
              <article class="hp-card" id={sub.id}>
                <h3 class="hp-sub-title">{sub.title}</h3>

                {#each sub.blocks as block, bIdx (`blk-${sub.id}-${bIdx}`)}
                  {#if block.type === 'heading'}
                    <h4 class="hp-h4">{block.text.replace(/`/g, '')}</h4>
                  {:else if block.type === 'paragraph'}
                    <p class="hp-p">
                      <DocSpans spans={block.spans} />
                    </p>
                  {:else if block.type === 'callout'}
                    <div class={`hp-callout tone-${block.tone}`}>
                      <Icon name={block.tone === 'important' || block.tone === 'warning' ? 'warning' : 'info'} size={16} />
                      <div>
                        <strong>{block.title}: </strong>
                        <DocSpans spans={block.spans} />
                      </div>
                    </div>
                  {:else if block.type === 'code'}
                    {@const cKey = `${sub.id}-${bIdx}`}
                    <div class="hp-code-wrap">
                      <div class="hp-code-bar">
                        <span>{block.lang}</span>
                        <button type="button" class="hp-copy-btn" on:click={() => copyText(cKey, block.code)}>
                          <Icon name={copiedKey === cKey ? 'check' : 'terminal'} size={12} />
                          <span>{copiedKey === cKey ? 'Copied' : 'Copy'}</span>
                        </button>
                      </div>
                      <pre class="hp-pre"><code>{block.code}</code></pre>
                    </div>
                  {:else if block.type === 'list'}
                    <ul class="hp-ul">
                      {#each block.items as li}
                        <li>
                          <span>
                            <DocSpans spans={li.spans} />
                          </span>
                          {#if li.children.length > 0}
                            <ul class="hp-ul nested">
                              {#each li.children as child}
                                <li>
                                  <DocSpans spans={child.spans} />
                                </li>
                              {/each}
                            </ul>
                          {/if}
                        </li>
                      {/each}
                    </ul>
                  {:else if block.type === 'table'}
                    <div class="hp-table-wrap">
                      <table class="hp-table">
                        <thead>
                          <tr>
                            {#each block.headers as hdr}
                              <th>
                                <DocSpans spans={hdr} />
                              </th>
                            {/each}
                          </tr>
                        </thead>
                        <tbody>
                          {#each block.rows as row}
                            <tr>
                              {#each row as cell}
                                <td>
                                  {#each cell as sp}
                                    {#if sp.type === 'strong' && sp.children.length === 1 && sp.children[0].type === 'text'}
                                      {@const hTone = hintTone(sp.children[0].text)}
                                      {#if hTone}
                                        <Badge tone={hTone}>{sp.children[0].text}</Badge>
                                      {:else}
                                        <strong><DocSpans spans={sp.children} /></strong>
                                      {/if}
                                    {:else}
                                      <DocSpans spans={[sp]} />
                                    {/if}
                                  {/each}
                                </td>
                              {/each}
                            </tr>
                          {/each}
                        </tbody>
                      </table>
                    </div>
                  {:else if block.type === 'details'}
                    <details class="hp-details">
                      <summary>
                        <Icon name="caret-right" size={13} />
                        <span>{block.summary}</span>
                      </summary>
                      <div class="hp-details-inner">
                        {#each block.blocks as innerBlk, iIdx (`det-${sub.id}-${bIdx}-${iIdx}`)}
                          {#if innerBlk.type === 'paragraph'}
                            <p class="hp-p">
                              <DocSpans spans={innerBlk.spans} />
                            </p>
                          {:else if innerBlk.type === 'code'}
                            {@const dKey = `${sub.id}-${bIdx}-${iIdx}`}
                            <div class="hp-code-wrap">
                              <div class="hp-code-bar">
                                <span>{innerBlk.lang}</span>
                                <button type="button" class="hp-copy-btn" on:click={() => copyText(dKey, innerBlk.code)}>
                                  <Icon name={copiedKey === dKey ? 'check' : 'terminal'} size={12} />
                                  <span>{copiedKey === dKey ? 'Copied' : 'Copy'}</span>
                                </button>
                              </div>
                              <pre class="hp-pre"><code>{innerBlk.code}</code></pre>
                            </div>
                          {/if}
                        {/each}
                      </div>
                    </details>
                  {/if}
                {/each}
              </article>
            {/each}
          </div>
        </section>
      {/each}
    {/if}
  </div>
</section>

<style>
  .hp-header {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 16px;
    flex-wrap: wrap;
    max-width: 1060px;
  }
  .hp-header-actions {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
    padding-top: 6px;
  }
  .hp-live-chip {
    appearance: none;
    background: var(--bg-card);
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 5px 11px;
    display: inline-flex;
    align-items: center;
    gap: 7px;
    font: inherit;
    font-size: 12px;
    font-weight: 600;
    color: var(--text);
    cursor: pointer;
  }
  .hp-live-chip:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }
  .hp-dot {
    width: 7px;
    height: 7px;
    border-radius: 999px;
    background: var(--text-faint);
  }
  .hp-dot.on {
    background: var(--accent-solid);
  }

  .hp-search-bar {
    margin: 14px 0 12px;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 12px;
    height: var(--ctrl-h-md);
    border-radius: 10px;
    background: var(--bg-input);
    border: 1px solid var(--border-strong);
    max-width: 1060px;
  }
  .hp-search-bar:focus-within {
    border-color: var(--accent);
  }
  .hp-search-ic {
    display: inline-flex;
    color: var(--text-muted);
    flex-shrink: 0;
  }
  .hp-search-input {
    border: 0;
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: 13px;
    flex: 1;
    min-width: 0;
    outline: none;
    box-shadow: none;
  }
  .hp-search-input:focus {
    outline: none;
    box-shadow: none;
  }
  .hp-search-count {
    font-size: 12px;
    color: var(--text-muted);
    white-space: nowrap;
  }

  .hp-stack {
    padding-top: 18px;
    display: grid;
    gap: 20px;
    max-width: 1060px;
  }
  .hp-intro-card {
    display: grid;
    gap: 10px;
  }
  .hp-intro-p {
    margin: 0;
    font-size: 13.5px;
    line-height: 1.55;
    color: var(--text-secondary);
  }

  .hp-chapter {
    display: grid;
    gap: 14px;
  }
  .hp-chapter-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .hp-chapter-head h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 700;
    color: var(--text-strong);
  }
  .hp-chapter-intro {
    display: grid;
    gap: 10px;
  }

  .hp-sub-list {
    display: grid;
    gap: 16px;
  }
  .hp-card {
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    border-radius: 12px;
    padding: 20px 22px;
    display: grid;
    gap: 12px;
  }
  .hp-sub-title {
    margin: 0;
    font-size: 14.5px;
    font-weight: 700;
    color: var(--text-strong);
  }
  .hp-h4 {
    margin: 6px 0 0;
    font-size: 12.5px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-secondary);
  }
  .hp-p {
    margin: 0;
    font-size: 13px;
    line-height: 1.55;
    color: var(--text);
  }
  .hp-p :global(code),
  .hp-ul :global(code),
  .hp-callout :global(code),
  .hp-intro-p :global(code) {
    font-size: 12px;
    padding: 1px 5px;
    border-radius: 5px;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
  }

  .hp-callout {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 11px 14px;
    border-radius: 9px;
    border: 1px solid var(--info-border);
    background: var(--info-bg);
    color: var(--info-text);
    font-size: 12.5px;
    line-height: 1.45;
  }
  .hp-callout.tone-tip {
    background: var(--accent-soft-bg);
    border-color: var(--accent-soft-border);
    color: var(--accent-soft-text);
  }
  .hp-callout.tone-important,
  .hp-callout.tone-warning {
    background: var(--warn-bg);
    border-color: var(--warn-border);
    color: var(--warn-text);
  }
  .hp-callout :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
  }

  .hp-code-wrap {
    border: 1px solid var(--border);
    border-radius: 9px;
    overflow: hidden;
    background: var(--bg-input);
  }
  .hp-code-bar {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 5px 10px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-subtle);
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-muted);
  }
  .hp-copy-btn {
    appearance: none;
    background: transparent;
    border: 1px solid var(--border);
    border-radius: 5px;
    color: var(--text-secondary);
    font: inherit;
    font-size: 11px;
    text-transform: none;
    letter-spacing: 0;
    padding: 2px 7px;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    cursor: pointer;
  }
  .hp-copy-btn:hover {
    background: var(--bg-hover);
    color: var(--text-strong);
  }
  .hp-pre {
    margin: 0;
    padding: 12px 14px;
    font-size: 12px;
    line-height: 1.5;
    overflow-x: auto;
    color: var(--text);
  }

  .hp-ul {
    margin: 0;
    padding-left: 18px;
    display: grid;
    gap: 6px;
    font-size: 13px;
    line-height: 1.5;
    color: var(--text);
  }
  .hp-ul.nested {
    margin-top: 4px;
  }

  .hp-table-wrap {
    overflow-x: auto;
  }
  .hp-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 12.5px;
  }
  .hp-table th {
    text-align: left;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--text-muted);
    padding: 8px 10px;
    border-bottom: 1px solid var(--border-subtle);
    white-space: normal;
  }
  .hp-table td {
    padding: 9px 10px;
    border-bottom: 1px solid var(--border-subtle);
    vertical-align: top;
    line-height: 1.45;
    overflow-wrap: break-word;
  }
  .hp-table tr:last-child td {
    border-bottom: none;
  }
  .hp-table td :global(code) {
    font-size: 11.5px;
    padding: 1px 5px;
    border-radius: 5px;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    white-space: normal;
    overflow-wrap: break-word;
  }
  .hp-table td:first-child :global(code) {
    white-space: nowrap;
  }

  .hp-details {
    border: 1px solid var(--border-subtle);
    border-radius: 9px;
    padding: 10px 12px;
    background: var(--bg-subtle);
  }
  .hp-details summary {
    list-style: none;
    display: flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-strong);
  }
  .hp-details summary::-webkit-details-marker {
    display: none;
  }
  .hp-details[open] summary :global(svg) {
    transform: rotate(90deg);
  }
  .hp-details summary :global(svg) {
    transition: transform 0.16s ease;
  }
  .hp-details-inner {
    padding-top: 10px;
    display: grid;
    gap: 10px;
  }
</style>
