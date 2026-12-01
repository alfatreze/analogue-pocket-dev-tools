<script lang="ts">
  import { onMount } from 'svelte';
  import { open as pick } from '@tauri-apps/plugin-dialog';
  import { Button, Icon } from '@ui';
  import PackageEditorView from './lib/PackageEditorView.svelte';
  import ImageConverterView from './lib/ImageConverterView.svelte';
  import BuilderView from './lib/BuilderView.svelte';
  import BuildsView from './lib/BuildsView.svelte';
  import CheckView from './lib/CheckView.svelte';
  import ResultsView from './lib/ResultsView.svelte';
  import DiagnosticsView from './lib/DiagnosticsView.svelte';
  import AppToasts from './lib/AppToasts.svelte';
  import { refreshCores } from './lib/coresStore';
  import { refreshDisabled } from './lib/coreStateStore';
  import { cardLabel, refreshRole, roleOf, syncConfirmRealCard } from './lib/devStore';
  import { getPrefs, mountedCards, rememberRecentCard } from './lib/tau-api';
  import { setThemePreference, themePreference, type ThemePreference } from './lib/themeStore';
  import type { MountedCard } from './lib/types';

  type Page = 'package-editor' | 'converter' | 'builder' | 'builds' | 'check' | 'results' | 'diagnostics';
  let page: Page = 'package-editor';
  let card = '';
  let mounted: MountedCard[] = [];
  let recent: string[] = [];
  let navOpen = false;
  let showSwitcher = false;

  const NAV: { id: Page; label: string; icon: string }[] = [
    { id: 'package-editor', label: 'Package Editor', icon: 'sliders-horizontal' },
    { id: 'converter', label: 'Image Converter', icon: 'image' },
    { id: 'builder', label: 'Builder', icon: 'package' },
    { id: 'builds', label: 'Builds', icon: 'file-zip' },
    { id: 'check', label: 'Check', icon: 'magnifying-glass' },
    { id: 'results', label: 'Results', icon: 'list-bullets' },
    { id: 'diagnostics', label: 'Diagnostics', icon: 'warning' },
  ];

  onMount(async () => {
    await syncConfirmRealCard();
    try {
      const [m, p] = await Promise.all([mountedCards(), getPrefs()]);
      mounted = m;
      recent = p.recent_cards ?? [];
      if (mounted.length > 0) {
        await openCard(mounted[0].path);
      } else if (recent.length > 0) {
        await openCard(recent[0]);
      }
    } catch {
      /* ignore initial card scan errors */
    }
  });

  async function openCard(nextPath: string) {
    if (!nextPath.trim()) return;
    card = nextPath.trim();
    showSwitcher = false;
    try {
      recent = await rememberRecentCard(card);
    } catch {
      /* ignore */
    }
    await Promise.all([refreshCores(card), refreshDisabled(card), refreshRole(card)]);
  }

  async function pickCardFolder() {
    const r = await pick({ directory: true, title: 'Choose Analogue Pocket SD Card folder' });
    if (typeof r === 'string') await openCard(r);
  }

  const THEMES: ThemePreference[] = ['system', 'light', 'dark'];
  function nextTheme() {
    const idx = THEMES.indexOf($themePreference);
    setThemePreference(THEMES[(idx + 1) % THEMES.length]);
  }

  $: knownCards = Array.from(new Set([...mounted.map((m) => m.path), ...recent]));
</script>

<main>
  <button
    class="nav-toggle"
    aria-label="Menu"
    aria-expanded={navOpen}
    aria-controls="sidebar"
    on:click={() => (navOpen = !navOpen)}
  >
    <Icon name="list" size={20} />
  </button>
  {#if navOpen}
    <div class="nav-backdrop" role="presentation" on:click={() => (navOpen = false)}></div>
  {/if}

  <aside id="sidebar" class:open={navOpen} aria-label="Primary navigation">
    <div class="brand">
      <span class="mark">AP</span>
      <span>Pocket Dev Tools<small>Analogue Pocket SDK kit</small></span>
    </div>

    <div class="active-context">
      <button
        class="active-context-btn"
        on:click={() => (showSwitcher = !showSwitcher)}
        aria-expanded={showSwitcher}
        aria-label="Switch card"
      >
        <span class="active-context-icon" aria-hidden="true"><Icon name="sd-card" size={18} /></span>
        <span class="active-context-text">
          <strong>{card ? cardLabel(card) : 'No card open'}</strong>
          <small>{card ? ($roleOf.role === 'test' ? 'Test card' : 'Real card') : 'Pick an SD card'}</small>
        </span>
        <Icon name="caret-down" size={14} className={`active-context-chevron ${showSwitcher ? 'open' : ''}`} />
      </button>

      {#if showSwitcher}
        <div class="switcher-backdrop" role="presentation" on:click={() => (showSwitcher = false)}></div>
        <div class="switcher-panel">
          {#if knownCards.length}
            <p class="switcher-label">Cards</p>
            {#each knownCards as c}
              <button class="switcher-row" class:active={card === c} on:click={() => openCard(c)}>
                {cardLabel(c)}
              </button>
            {/each}
          {/if}
          <button class="switcher-manage" on:click={pickCardFolder}>Choose SD card folder…</button>
        </div>
      {/if}
    </div>

    <nav aria-label="Main">
      {#each NAV as item}
        <button
          class:active={page === item.id}
          on:click={() => {
            page = item.id;
            navOpen = false;
          }}
        >
          <span class="nav-ic"><Icon name={item.icon} size={16} /></span>
          <span>{item.label}</span>
        </button>
      {/each}
    </nav>

    <div class="sb-foot">
      <Button variant="ghost" on:click={nextTheme}>
        Theme: {$themePreference}
      </Button>
    </div>
  </aside>

  <div class="content">
    {#if page === 'package-editor'}
      <PackageEditorView {card} />
    {:else if page === 'converter'}
      <ImageConverterView />
    {:else if page === 'builder'}
      <BuilderView {card} />
    {:else if page === 'builds'}
      <BuildsView {card} />
    {:else if page === 'check'}
      <CheckView {card} />
    {:else if page === 'results'}
      <ResultsView {card} />
    {:else if page === 'diagnostics'}
      <DiagnosticsView {card} />
    {/if}
  </div>
</main>

<AppToasts />

<style>
  nav button{display:flex;align-items:center;gap:8px}
  .nav-ic{display:inline-flex;align-items:center;opacity:.85}
  .sb-foot{margin-top:auto;padding-top:12px;border-top:1px solid var(--border);display:grid}
</style>
