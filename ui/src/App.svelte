<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { listen, type UnlistenFn } from '@tauri-apps/api/event';
  import { open as pick } from '@tauri-apps/plugin-dialog';
  import { BrandMark, Button, Icon } from '@ui';
  import PackageEditorView from './lib/PackageEditorView.svelte';
  import ImageConverterView from './lib/ImageConverterView.svelte';
  import BuildsView from './lib/BuildsView.svelte';
  import CheckView from './lib/CheckView.svelte';
  import DiagnosticsView from './lib/DiagnosticsView.svelte';
  import McpServerView from './lib/McpServerView.svelte';
  import AppToasts from './lib/AppToasts.svelte';
  import ChangelogModal from './lib/ChangelogModal.svelte';
  import { packageEditorDirty } from './lib/packageEditorStore';
  import { errorMessage } from './lib/backend';
  import { refreshCores } from './lib/coresStore';
  import { refreshDisabled } from './lib/coreStateStore';
  import {
    cardLabel,
    confirmRealCard,
    markTestCard,
    refreshRole,
    roleOf,
    setConfirmRealCard,
    syncConfirmRealCard,
  } from './lib/devStore';
  import {
    appUpdateCheck,
    appUpdateInstall,
    appUpdateSetAutoCheck,
    appUpdateStatus,
    getPrefs,
    mcpServerStatus,
    mountedCards,
    openExternalUrl,
    rememberRecentCard,
    setRunInBackground,
  } from './lib/tau-api';
  import { setThemePreference, themePreference, type ThemePreference } from './lib/themeStore';
  import type { AppUpdateProgress, AppUpdateStatus, MountedCard } from './lib/types';

  type Page = 'package-editor' | 'converter' | 'builds' | 'check' | 'diagnostics' | 'mcp';
  let page: Page = 'package-editor';
  let card = '';
  let mounted: MountedCard[] = [];
  let recent: string[] = [];
  let navOpen = false;
  let showSwitcher = false;
  let mcpRunning = false;
  let runInBackground = true;
  let roleError = '';
  let updateStatus: AppUpdateStatus | null = null;
  let updateProgress: AppUpdateProgress | null = null;
  let showUpdatePanel = false;
  let showChangelogModal = false;
  let updateBusy = false;
  let updateError = '';
  let updateNote = '';
  const unlisteners: UnlistenFn[] = [];

  const NAV: { id: Page; label: string; icon: string }[] = [
    { id: 'package-editor', label: 'Package Editor', icon: 'sliders-horizontal' },
    { id: 'converter', label: 'Image Converter', icon: 'image' },
    { id: 'builds', label: 'Builds', icon: 'file-zip' },
    { id: 'check', label: 'Check', icon: 'magnifying-glass' },
    { id: 'diagnostics', label: 'Diagnostics', icon: 'warning' },
    { id: 'mcp', label: 'MCP & Skill', icon: 'cpu' },
  ];

  onMount(async () => {
    try {
      unlisteners.push(
        await listen<AppUpdateStatus>('app-update-available', (ev) => {
          updateStatus = ev.payload;
        }),
        await listen<AppUpdateProgress>('app-update-progress', (ev) => {
          updateProgress = ev.payload;
        }),
        await listen('app-update-check-requested', () => {
          showUpdatePanel = true;
          void checkAppUpdates();
        }),
      );
    } catch {
      /* ignore event bridge errors outside Tauri runtime */
    }
    await syncConfirmRealCard();
    try {
      const [m, p, mcp, upd] = await Promise.all([
        mountedCards(),
        getPrefs(),
        mcpServerStatus().catch(() => null),
        appUpdateStatus().catch(() => null),
      ]);
      mounted = m;
      recent = p.recent_cards ?? [];
      runInBackground = p.run_in_background ?? true;
      mcpRunning = Boolean(mcp?.running);
      if (upd) updateStatus = upd;
      if (mounted.length > 0) {
        await openCard(mounted[0].path);
      } else if (recent.length > 0) {
        await openCard(recent[0]);
      }
    } catch {
      /* ignore initial card scan errors */
    }
  });

  onDestroy(() => {
    for (const unlisten of unlisteners) unlisten();
  });

  async function checkAppUpdates() {
    updateBusy = true;
    updateError = '';
    updateNote = '';
    try {
      const res = await appUpdateCheck();
      updateStatus = res;
      updateNote = res.update_available && res.latest_version
        ? `Update v${res.latest_version} is ready.`
        : `Up to date (v${res.current_version}).`;
    } catch (e) {
      updateError = errorMessage(e);
    } finally {
      updateBusy = false;
    }
  }

  async function installAppUpdate() {
    updateBusy = true;
    updateError = '';
    updateNote = '';
    try {
      const res = await appUpdateInstall();
      updateNote = res.message;
    } catch (e) {
      updateError = errorMessage(e);
    } finally {
      updateBusy = false;
      updateProgress = null;
    }
  }

  async function toggleAppAutoUpdate(enabled: boolean) {
    updateError = '';
    try {
      updateStatus = await appUpdateSetAutoCheck(enabled);
    } catch (e) {
      updateError = errorMessage(e);
    }
  }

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

  async function switchRole(test: boolean) {
    if (!card) return;
    roleError = '';
    try {
      await markTestCard(card, test);
    } catch (e) {
      roleError = errorMessage(e);
    }
  }

  async function toggleBackground(enabled: boolean) {
    try {
      runInBackground = await setRunInBackground(enabled);
    } catch {
      /* ignore */
    }
  }

  const THEMES: ThemePreference[] = ['system', 'light', 'dark'];
  function nextTheme() {
    const idx = THEMES.indexOf($themePreference);
    setThemePreference(THEMES[(idx + 1) % THEMES.length]);
  }

  $: knownCards = Array.from(new Set([...mounted.map((m) => m.path), ...recent]));

  function onWindowBeforeUnload(e: BeforeUnloadEvent) {
    if ($packageEditorDirty) {
      e.preventDefault();
      e.returnValue = '';
    }
  }
</script>

<svelte:window on:beforeunload={onWindowBeforeUnload} />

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
      <BrandMark size={34} />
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

          {#if card}
            <div class="switcher-role">
              <p class="switcher-label">Card Safety &amp; Role</p>
              <div class="role-pills">
                <Button variant={$roleOf.role === 'real' ? 'primary' : 'ghost'} size="xs" on:click={() => switchRole(false)}>
                  Real Card
                </Button>
                <Button variant={$roleOf.role === 'test' ? 'primary' : 'ghost'} size="xs" on:click={() => switchRole(true)}>
                  Test Card
                </Button>
              </div>
              <label class="role-chk">
                <input
                  type="checkbox"
                  checked={$confirmRealCard}
                  on:change={(e) => setConfirmRealCard((e.currentTarget as HTMLInputElement).checked)}
                />
                <span>Confirm name before Real-card writes</span>
              </label>
              {#if roleError}<p class="role-err" role="alert">{roleError}</p>{/if}
            </div>
          {/if}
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
          {#if item.id === 'package-editor' && $packageEditorDirty}
            <span class="nav-dirty-dot" title="Unsaved package edits" aria-hidden="true"></span>
          {/if}
          {#if item.id === 'mcp' && mcpRunning}
            <span class="nav-live-dot" title="Exposed MCP HTTP server running" aria-hidden="true"></span>
          {/if}
        </button>
      {/each}
    </nav>

    <div class="sb-foot">
      <Button variant="ghost" size="sm" on:click={() => (showUpdatePanel = !showUpdatePanel)}>
        {#if updateStatus?.update_available}
          <span class="upd-dot" aria-hidden="true"></span>
          Update v{updateStatus.latest_version}
        {:else}
          v{updateStatus?.current_version ?? '0.2.2'} · Updates
        {/if}
      </Button>
      <Button variant="ghost" size="sm" on:click={() => toggleBackground(!runInBackground)}>
        Background: {runInBackground ? 'On' : 'Off'}
      </Button>
      <Button variant="ghost" size="sm" on:click={nextTheme}>
        Theme: {$themePreference}
      </Button>
    </div>

    {#if showUpdatePanel}
      <div class="switcher-backdrop" role="presentation" on:click={() => (showUpdatePanel = false)}></div>
      <div class="update-panel" role="dialog" aria-label="App updates">
        <div class="upd-head">
          <strong>App Updates</strong>
          <small>Installed v{updateStatus?.current_version ?? '0.2.2'}</small>
        </div>

        {#if updateStatus?.update_available && updateStatus.latest_version}
          <p class="upd-summary">
            Version <strong>v{updateStatus.latest_version}</strong> is available
            {#if updateStatus.asset_name}
              (<code>{updateStatus.asset_name}</code>)
            {/if}
            with SHA-256 verification.
          </p>
        {:else}
          <p class="upd-summary">Checking GitHub Releases for newer desktop builds.</p>
        {/if}

        {#if updateStatus?.release_notes && updateStatus.update_available}
          <pre class="upd-notes">{updateStatus.release_notes.slice(0, 420)}</pre>
        {/if}

        {#if updateProgress}
          <div class="upd-prog">
            <small>{updateProgress.message} ({updateProgress.percent}%)</small>
            <div class="upd-bar" aria-hidden="true">
              <span style={`width: ${updateProgress.percent}%`}></span>
            </div>
          </div>
        {/if}

        {#if updateError || updateStatus?.error}
          <p class="role-err" role="alert">{updateError || updateStatus?.error}</p>
        {/if}
        {#if updateNote}
          <p class="upd-note" role="status">{updateNote}</p>
        {/if}

        <label class="role-chk">
          <input
            type="checkbox"
            checked={updateStatus?.auto_check ?? true}
            on:change={(e) => toggleAppAutoUpdate((e.currentTarget as HTMLInputElement).checked)}
          />
          <span>Auto-check on launch</span>
        </label>

        <div class="upd-actions">
          {#if updateStatus?.update_available}
            <Button variant="primary" size="xs" disabled={updateBusy} on:click={installAppUpdate}>
              {updateStatus.can_install_in_place ? 'Update & Restart' : 'Download Installer'}
            </Button>
          {/if}
          <Button variant="ghost" size="xs" disabled={updateBusy} on:click={checkAppUpdates}>
            {updateBusy ? 'Checking…' : 'Check Now'}
          </Button>
          <Button
            variant="ghost"
            size="xs"
            on:click={() => {
              showUpdatePanel = false;
              showChangelogModal = true;
            }}
          >
            <Icon name="clock-counter-clockwise" size={13} />
            Changelog
          </Button>
          {#if updateStatus?.release_url}
            <Button variant="ghost" size="xs" on:click={() => updateStatus?.release_url && openExternalUrl(updateStatus.release_url)}>
              GitHub
            </Button>
          {/if}
        </div>
      </div>
    {/if}
  </aside>

  <div class="content">
    {#if page === 'package-editor'}
      <PackageEditorView {card} openBuilds={() => (page = 'builds')} />
    {:else if page === 'converter'}
      <ImageConverterView />
    {:else if page === 'builds'}
      <BuildsView {card} />
    {:else if page === 'check'}
      <CheckView {card} />
    {:else if page === 'diagnostics'}
      <DiagnosticsView {card} />
    {:else if page === 'mcp'}
      <McpServerView
        {runInBackground}
        onToggleBackground={toggleBackground}
        onStatusChange={(running) => (mcpRunning = running)}
      />
    {/if}
  </div>
</main>

<AppToasts />

{#if showChangelogModal}
  <ChangelogModal
    currentVersion={updateStatus?.current_version ?? '0.2.2'}
    {updateStatus}
    {updateProgress}
    {updateBusy}
    onInstall={installAppUpdate}
    onOpenExternal={(url) => openExternalUrl(url)}
    onClose={() => (showChangelogModal = false)}
  />
{/if}

<style>
  nav button{display:flex;align-items:center;gap:8px}
  .nav-ic{display:inline-flex;align-items:center;opacity:.85}
  .nav-live-dot{width:7px;height:7px;border-radius:999px;background:var(--accent-solid);margin-left:auto}
  .nav-dirty-dot{width:7px;height:7px;border-radius:999px;background:var(--warn-text);margin-left:auto}
  .sb-foot{margin-top:auto;padding-top:14px;border-top:1px solid var(--border-subtle);display:grid;gap:6px}
  .switcher-role{margin-top:8px;padding-top:8px;border-top:1px solid var(--border-subtle);display:grid;gap:7px}
  .role-pills{display:flex;gap:6px}
  .role-chk{display:flex;gap:6px;align-items:flex-start;font-size:11.5px;color:var(--text-secondary);line-height:1.35;cursor:pointer}
  .role-err{margin:0;font-size:11.5px;color:var(--danger-text)}
  .upd-dot{display:inline-block;width:7px;height:7px;border-radius:999px;background:var(--accent-solid);margin-right:6px;vertical-align:middle}
  .update-panel{position:fixed;left:12px;bottom:56px;width:min(336px,calc(100vw - 24px));z-index:40;background:var(--bg-card);border:1px solid var(--border);border-radius:10px;box-shadow:0 10px 28px var(--shadow);padding:14px;display:grid;gap:10px}
  .upd-head{display:flex;justify-content:space-between;align-items:baseline;gap:8px;font-size:13px}
  .upd-head small,.upd-summary,.upd-prog small{color:var(--text-secondary);font-size:12px;margin:0;line-height:1.4}
  .upd-notes{margin:0;max-height:110px;overflow:auto;padding:8px;border-radius:6px;background:var(--bg-subtle);border:1px solid var(--border-subtle);font-size:11.5px;white-space:pre-wrap;color:var(--text-secondary)}
  .upd-prog{display:grid;gap:5px}
  .upd-bar{height:5px;border-radius:999px;background:var(--bg-subtle);overflow:hidden}
  .upd-bar span{display:block;height:100%;background:var(--accent-solid);transition:width .18s ease}
  .upd-note{margin:0;font-size:11.5px;color:var(--accent)}
  .upd-actions{display:flex;gap:6px;flex-wrap:wrap}
</style>
