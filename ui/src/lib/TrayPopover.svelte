<script lang="ts">
  // Menu-bar popover: simplified Quartus VM usage/progress, MCP server toggle and
  // an update notice. Polls only while visible (or when background polling is on).
  import { onDestroy, onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import { ToggleSwitch } from '@ui';
  import { coreLevel, stageClass, stageShortName } from './quartusStages';
  import { errorMessage, invoke } from './backend';
  import {
    appUpdateStatus,
    mcpServerStatus,
    quartusVmConfigGet,
    quartusVmStatus,
  } from './tau-api';
  import type { ActiveFitSummary, AppUpdateStatus, FitStatusResult, McpServerStatus } from './types';

  const POLL_MS = 60_000;

  let visible = true;
  let bgPoll = false;
  let configured: boolean | null = null;
  let vm: FitStatusResult | null = null;
  let vmError = '';
  let vmLoading = false;
  let vmAt = 0;
  let mcp: McpServerStatus | null = null;
  let mcpBusy = false;
  let mcpError = '';
  let update: AppUpdateStatus | null = null;
  let timer: ReturnType<typeof setInterval> | undefined;
  let unlisten: Array<() => void> = [];

  $: cores = vm?.resources?.cpu_cores ?? null;
  $: cpuPct =
    vm?.resources?.load_1m != null && cores
      ? Math.min(100, Math.round((vm.resources.load_1m / cores) * 100))
      : null;
  $: memPct =
    vm?.resources?.mem_used_mb != null && vm.resources.mem_total_mb
      ? Math.round((vm.resources.mem_used_mb / vm.resources.mem_total_mb) * 100)
      : null;
  $: coresUsed =
    vm?.resources?.load_1m != null && cores
      ? Math.max(0, Math.min(cores, Math.round(vm.resources.load_1m)))
      : null;
  $: coreLvl = coreLevel(coresUsed ?? 0, cores ?? 0);
  $: void pushBadge(visible || bgPoll ? coresUsed : null, cores ?? 0);
  $: diskPct = vm?.resources?.disk_used_percent ?? null;
  $: fits = vm?.active_fits ?? [];
  $: queued = (vm?.recent_jobs ?? []).filter((j) => /queue|wait|pending/i.test(j.state));

  let lastBadge = '';
  async function pushBadge(used: number | null, total: number) {
    const key = `${used}/${total}`;
    if (key === lastBadge) return;
    lastBadge = key;
    try {
      await invoke('tray_set_cores', { used, total });
    } catch {
      /* browser dev */
    }
  }

  function gb(mb?: number | null) {
    return mb == null ? '–' : `${(mb / 1024).toFixed(1)} GB`;
  }
  function level(p: number | null) {
    return p == null ? '' : p >= 90 ? 'hot' : p >= 75 ? 'warm' : '';
  }
  /** Only the current stage gets a tag (running, else failed). */
  function currentPhases(f: ActiveFitSummary) {
    const p = f.phases.find((x) => x.state === 'running') ?? f.phases.find((x) => x.state === 'failed');
    return p ? [p] : [];
  }
  function fitTitle(f: ActiveFitSummary) {
    return f.label || f.project_name || f.project || f.job_id || 'Quartus job';
  }

  async function refreshLocal() {
    const [m, u] = await Promise.all([
      mcpServerStatus().catch(() => null),
      appUpdateStatus().catch(() => null),
    ]);
    if (m) mcp = m;
    if (u) update = u;
  }

  async function refreshVm() {
    if (vmLoading) return;
    vmLoading = true;
    try {
      if (configured === null || configured === false) {
        const cfg = await quartusVmConfigGet();
        configured = Boolean(cfg.config.host?.trim());
      }
      if (!configured) {
        vm = null;
        vmError = '';
        return;
      }
      vm = await quartusVmStatus();
      vmError = '';
      vmAt = Date.now();
    } catch (e) {
      vmError = errorMessage(e);
    } finally {
      vmLoading = false;
    }
  }

  function syncTimer() {
    const wanted = visible || bgPoll;
    if (wanted && !timer) {
      timer = setInterval(() => void refreshVm(), POLL_MS);
    } else if (!wanted && timer) {
      clearInterval(timer);
      timer = undefined;
    }
  }

  function setVisible(v: boolean) {
    visible = v;
    syncTimer();
    if (v) {
      void refreshLocal();
      void refreshVm();
    }
  }

  async function toggleMcp(e: Event) {
    const enabled = !(mcp?.running ?? false);
    e.preventDefault();
    mcpBusy = true;
    mcpError = '';
    try {
      mcp = await invoke<McpServerStatus>('tray_mcp_set_running', { enabled });
    } catch (err) {
      mcpError = errorMessage(err);
    } finally {
      mcpBusy = false;
    }
  }

  async function toggleBgPoll() {
    bgPoll = !bgPoll;
    syncTimer();
    try {
      await invoke('tray_popover_set_background_poll', { enabled: bgPoll });
    } catch {
      /* ignore */
    }
  }

  const openMain = (page?: string) => invoke('tray_open_main', { page: page ?? null }).catch(() => {});

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Escape') void invoke('tray_popover_hide').catch(() => {});
  }

  // Shrink the popover window to its content (no dead space under a short list).
  let rootEl: HTMLDivElement | undefined;
  let fitObs: ResizeObserver | undefined;
  let mutObs: MutationObserver | undefined;
  let lastFit = 0;
  function fit() {
    if (!rootEl) return;
    const kids = Array.from(rootEl.children) as HTMLElement[];
    const cs = getComputedStyle(rootEl);
    const gap = parseFloat(cs.rowGap) || 0;
    const pad = (parseFloat(cs.paddingTop) || 0) + (parseFloat(cs.paddingBottom) || 0);
    const h = Math.ceil(kids.reduce((n, k) => n + k.offsetHeight, 0) + gap * Math.max(0, kids.length - 1) + pad);
    if (Math.abs(h - lastFit) < 2) return;
    lastFit = h;
    void invoke('tray_popover_fit', { height: h }).catch(() => {});
  }
  function watchFit() {
    if (!rootEl) return;
    fitObs = new ResizeObserver(fit);
    const observeKids = () => {
      fitObs?.disconnect();
      Array.from(rootEl!.children).forEach((k) => fitObs!.observe(k));
      fit();
    };
    mutObs = new MutationObserver(observeKids);
    mutObs.observe(rootEl, { childList: true });
    observeKids();
  }

  onMount(async () => {
    watchFit();
    try {
      const s = await invoke<{ background_poll: boolean }>('tray_popover_settings_get');
      bgPoll = s.background_poll;
    } catch {
      /* ignore */
    }
    try {
      unlisten = [
        await listen<boolean>('tray-popover-visible', (ev) => setVisible(Boolean(ev.payload))),
        await listen<boolean>('mcp-state-changed', () => void refreshLocal()),
        await listen<AppUpdateStatus>('app-update-available', (ev) => (update = ev.payload)),
      ];
    } catch {
      /* browser dev */
    }
    setVisible(true);
  });

  onDestroy(() => {
    fitObs?.disconnect();
    mutObs?.disconnect();
    if (timer) clearInterval(timer);
    unlisten.forEach((u) => u());
  });
</script>

<svelte:window on:keydown={onKey} />

<div class="tp" bind:this={rootEl}>
  <div class="hd">
    <strong>Pocket Dev Tools</strong>
    <button class="link" on:click={() => openMain()}>Open app</button>
  </div>

  {#if update?.update_available}
    <section class="card update">
      <div>
        <strong>Update available</strong>
        <span class="muted">v{update.current_version} → v{update.latest_version}</span>
      </div>
      <button class="btn" on:click={() => openMain('updates')}>View</button>
    </section>
  {/if}

  <section class="card">
    <div class="row">
      <h2>Quartus VM</h2>
      {#if configured && vm}
        <span class="pill" class:busy={vm.vm_busy}>{vm.vm_busy ? 'Busy' : 'Idle'}</span>
      {/if}
      <button class="link right" disabled={vmLoading} on:click={refreshVm}>
        {vmLoading ? 'Updating…' : 'Refresh'}
      </button>
    </div>

    {#if configured === false}
      <p class="muted">No SSH host configured.</p>
      <button class="link" on:click={() => openMain('quartus')}>Set up Quartus VM</button>
    {:else}
      {#if vmError}<p class="err">{vmError}</p>{/if}
      {#if vm}
        <p class="muted host">{vm.host}</p>
        <div class="meters">
          {#each [{ n: 'CPU', p: cpuPct, d: cores && coresUsed != null ? `${coresUsed} / ${cores} cores in use` : '', c: coreLvl }, { n: 'RAM', p: memPct, d: `${gb(vm.resources?.mem_used_mb)} / ${gb(vm.resources?.mem_total_mb)}` }, { n: 'Disk', p: diskPct, d: vm.resources?.disk_mount ?? '' }] as m}
            <div class="meter">
              <div class="row"><span>{m.n}</span><span class="muted">{m.p == null ? '–' : `${m.p}%`}</span></div>
              <div class="bar"><i class={m.c ? `core-${m.c}` : level(m.p)} style:width="{m.p ?? 0}%"></i></div>
              <small class="muted">{m.d}</small>
            </div>
          {/each}
        </div>

        {#if fits.length === 0}
          <p class="muted">No fit running.</p>
        {/if}
        {#each fits as f}
                    <div class="fit">
            <div class="row">
              <strong class="ellip">{fitTitle(f)}</strong>
              <span class="muted right">{f.total_elapsed ?? ''}</span>
            </div>
            {#each currentPhases(f) as ph}
              <div class="phases">
                <span class="ph {stageClass(ph.id)} {ph.state}" title={ph.elapsed ?? ''}>
                  {stageShortName(ph.id, ph.label)}{ph.state === 'failed' ? ' ✕' : ''}
                </span>
              </div>
            {/each}
            <div class="seg" role="progressbar" aria-valuenow={f.phases.filter((p) => p.state === "done").length} aria-valuemin="0" aria-valuemax={f.phases.length}>
              {#each f.phases.filter((p) => p.state !== 'skipped') as ph}
                <i class="{stageClass(ph.id)} {ph.state}"></i>
              {/each}
            </div>
            <small class="muted">
              {f.current_phase_label ?? f.state}{f.agent ? ` · ${f.agent}` : ''}{f.git_branch ? ` · ${f.git_branch}` : ''}
            </small>
          </div>
        {/each}
        {#if queued.length}
          <p class="muted">{queued.length} job{queued.length === 1 ? '' : 's'} queued</p>
        {:else if vm.lock_busy && fits.length === 0}
          <p class="muted">VM locked{vm.lock_holder ? ` by ${vm.lock_holder.split(' ')[0]}` : ''}.</p>
        {/if}
        {#if vmAt}<small class="faint">Updated {new Date(vmAt).toLocaleTimeString()}</small>{/if}
      {:else if !vmError}
        <p class="muted">Loading…</p>
      {/if}
    {/if}
  </section>

  <section class="card">
    <div class="row">
      <h2>MCP server</h2>
      <span class="pill" class:on={mcp?.running}>{mcp?.running ? 'Running' : 'Stopped'}</span>
      <span class="right">
        <ToggleSwitch
          checked={mcp?.running ?? false}
          label="MCP server"
          disabled={mcpBusy || !mcp}
          on:click={toggleMcp}
        />
      </span>
    </div>
    {#if mcp?.running}<p class="muted url">{mcp.url}</p>{/if}
    {#if mcpError}<p class="err">{mcpError}</p>{/if}
  </section>

  <footer>
    <span class="muted">Keep updating when closed</span>
    <ToggleSwitch checked={bgPoll} label="Background polling" on:click={toggleBgPoll} />
  </footer>
</div>

<style>
  :global(html.tray-view), :global(html.tray-view body), :global(html.tray-view #app) { margin: 0; overflow: hidden; background: transparent !important; }
  .tp { height: 100vh; box-sizing: border-box; padding: 12px; display: flex; flex-direction: column; gap: 10px; overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; background: transparent; border-radius: 14px; font-size: 13px; scrollbar-width: thin; scrollbar-color: var(--border-strong) transparent; }
  .tp > :global(*) { flex: none; }
  :global(html.tray-view .tp::-webkit-scrollbar) { display: block; width: 8px; }
  :global(html.tray-view .tp::-webkit-scrollbar-thumb) { background: var(--border-strong); border-radius: 99px; }
  .hd, .row, footer { display: flex; align-items: center; gap: 8px; }
  .hd { justify-content: space-between; }
  footer { justify-content: space-between; margin-top: auto; padding-top: 4px; }
  h2 { margin: 0; font-size: 13px; font-weight: 600; }
  .right { margin-left: auto; }
  .card { background: color-mix(in srgb, var(--bg-card) 55%, transparent); border: 1px solid color-mix(in srgb, var(--border-subtle) 70%, transparent); border-radius: 12px; backdrop-filter: blur(12px) saturate(160%); -webkit-backdrop-filter: blur(12px) saturate(160%); padding: 10px 12px; display: flex; flex-direction: column; gap: 8px; }
  .card.update { flex-direction: row; align-items: center; justify-content: space-between; background: var(--accent-soft-bg); border-color: var(--accent-soft-border); color: var(--accent-soft-text); }
  .card.update .muted { display: block; color: inherit; opacity: 0.8; }
  .muted { color: var(--text-muted); margin: 0; }
  .faint { color: var(--text-faint); }
  .host, .url { font-size: 12px; word-break: break-all; }
  .err { color: var(--danger-text); margin: 0; font-size: 12px; }
  .ellip { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .link { background: none; border: 0; padding: 0; color: var(--accent); cursor: pointer; font: inherit; font-size: 12px; }
  .link:disabled { opacity: 0.5; cursor: default; }
  .btn { border: 1px solid var(--accent-soft-border); background: var(--accent-solid); color: var(--accent-on-solid); border-radius: 7px; padding: 4px 12px; font: inherit; cursor: pointer; }
  .pill { font-size: 11px; padding: 1px 8px; border-radius: 999px; background: var(--bg-subtle); border: 1px solid var(--border); color: var(--text-muted); }
  .pill.busy { background: var(--warn-bg); border-color: var(--warn-border); color: var(--warn-text); }
  .pill.on { background: var(--accent-soft-bg); border-color: var(--accent-soft-border); color: var(--accent-soft-text); }
  .meters { display: grid; grid-template-columns: repeat(3, 1fr); gap: 10px; }
  .meter { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .meter small { font-size: 10.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .bar { height: 6px; border-radius: 3px; background: var(--bg-elevated); overflow: hidden; }
  .bar i { display: block; height: 100%; background: var(--accent-solid); transition: width 0.3s; }
  .bar i.warm { background: var(--warn-border); }
  .bar i.core-green { background: var(--core-green); }
  .bar i.core-blue { background: var(--core-blue); }
  .bar i.core-yellow { background: var(--core-yellow); }
  .bar i.core-red { background: var(--core-red); }
  .bar i.hot { background: var(--danger-border); }
  .fit { display: flex; flex-direction: column; gap: 5px; padding-top: 6px; border-top: 1px solid var(--border-subtle); }
  .phases { display: flex; gap: 4px; flex-wrap: wrap; }
  .ph { font-size: 11px; padding: 1px 7px; border-radius: 5px; color: var(--text-muted); border: 1px solid color-mix(in srgb, var(--stage, var(--stage-other)) 45%, transparent); background: transparent; opacity: 0.7; }
  .ph.done { color: #fff; background: var(--stage); border-color: var(--stage); opacity: 1; }
  .ph.running { color: var(--text-strong); background: color-mix(in srgb, var(--stage) 28%, transparent); border-color: var(--stage); opacity: 1; animation: pulse 1.5s ease-in-out infinite; }
  .ph.failed { color: var(--danger-text); border-color: var(--danger-border); background: var(--danger-bg); opacity: 1; }
  .seg { display: flex; gap: 2px; height: 6px; }
  .seg i { flex: 1; border-radius: 3px; background: color-mix(in srgb, var(--stage, var(--stage-other)) 22%, var(--bg-elevated)); }
  .seg i.done { background: var(--stage); }
  .seg i.running { background: linear-gradient(90deg, var(--stage) 50%, color-mix(in srgb, var(--stage) 22%, var(--bg-elevated)) 50%); }
  .seg i.failed { background: var(--danger-border); }
  @keyframes pulse { 50% { opacity: 0.6; } }
</style>
