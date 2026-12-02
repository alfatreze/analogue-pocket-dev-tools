<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { Badge, Button, EmptyState, Icon, Tabs, ToggleSwitch } from '@ui';
  import QuartusVmCard from './QuartusVmCard.svelte';
  import { errorMessage } from './backend';
  import { quartusVmCancelJob, quartusVmConfigGet, quartusVmStatus } from './tau-api';
  import type { FitStatusResult, QuartusVmConfig, VmConfigResult, VmFolderUsage } from './types';

  export let onStatusChange: (badge: 'idle' | 'busy' | 'warn' | 'err' | null) => void = () => {};

  type TabId = 'monitor' | 'config';
  type AlertItem = {
    id: string;
    tone: 'danger' | 'warn' | 'info' | 'accent';
    icon: string;
    title: string;
    detail: string;
  };

  let tab: TabId = 'monitor';
  let config: QuartusVmConfig | null = null;
  let status: FitStatusResult | null = null;
  let loading = false;
  let cancelingJobId = '';
  let sshError = '';
  let lastUpdated = '';
  let autoRefresh = false;
  let pollTimer: ReturnType<typeof setInterval> | null = null;

  onMount(async () => {
    try {
      const res = await quartusVmConfigGet();
      config = res.config;
      if (res.config.host?.trim()) {
        await refreshStatus();
      } else {
        onStatusChange(null);
      }
    } catch {
      onStatusChange(null);
    }
  });

  onDestroy(() => {
    stopPolling();
  });

  function stopPolling() {
    if (pollTimer) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  }

  $: {
    stopPolling();
    if (autoRefresh && tab === 'monitor' && config?.host?.trim()) {
      pollTimer = setInterval(() => {
        if (!loading && !cancelingJobId) {
          void refreshStatus();
        }
      }, 10000);
    }
  }

  async function refreshStatus() {
    if (!config?.host?.trim()) {
      status = null;
      sshError = '';
      onStatusChange(null);
      return;
    }
    loading = true;
    sshError = '';
    try {
      const next = await quartusVmStatus();
      status = next;
      lastUpdated = new Date().toLocaleTimeString([], {
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
      });
    } catch (e) {
      sshError = errorMessage(e);
    } finally {
      loading = false;
    }
  }

  async function handleConfigSaved(res: VmConfigResult) {
    config = res.config;
    if (res.config.host?.trim()) {
      await refreshStatus();
    } else {
      status = null;
      sshError = '';
      onStatusChange(null);
    }
  }

  async function cancelJob(jobId: string) {
    cancelingJobId = jobId;
    sshError = '';
    try {
      status = await quartusVmCancelJob(jobId);
      lastUpdated = new Date().toLocaleTimeString([], {
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
      });
    } catch (e) {
      sshError = errorMessage(e);
    } finally {
      cancelingJobId = '';
    }
  }

  function formatKb(kb: number | null | undefined): string {
    if (kb == null || !Number.isFinite(kb)) return '—';
    const gb = kb / (1024 * 1024);
    if (gb >= 1) return `${gb.toFixed(1)} GB`;
    const mb = kb / 1024;
    if (mb >= 1) return `${Math.round(mb)} MB`;
    return `${kb} KB`;
  }

  function formatMb(mb: number | null | undefined): string {
    if (mb == null || !Number.isFinite(mb)) return '—';
    if (mb >= 1024) return `${(mb / 1024).toFixed(1)} GB`;
    return `${mb} MB`;
  }

  function toneClass(pct: number | null | undefined): 'ok' | 'warn' | 'err' {
    if (pct == null) return 'ok';
    if (pct >= 92) return 'err';
    if (pct >= 80) return 'warn';
    return 'ok';
  }

  function jobTone(state: string): 'neutral' | 'accent' | 'warn' | 'danger' | 'info' {
    switch (state) {
      case 'succeeded':
        return 'accent';
      case 'running':
      case 'queued':
        return 'info';
      case 'lost':
      case 'canceled':
        return 'warn';
      case 'failed':
        return 'danger';
      default:
        return 'neutral';
    }
  }

  function maxFolderKb(folders: VmFolderUsage[] | undefined): number {
    if (!folders?.length) return 1;
    return Math.max(1, ...folders.map((f) => f.size_kb));
  }

  $: hostConfigured = Boolean(config?.host?.trim());
  $: res = status?.resources ?? null;
  $: procs = status?.active_processes ?? [];
  $: externalProcs = procs.filter((p) => p.source !== 'apdt');
  $: apdtProcs = procs.filter((p) => p.source === 'apdt');
  $: lostJobs = (status?.recent_jobs ?? []).filter((j) => j.state === 'lost');

  $: memPct =
    res?.mem_total_mb && res.mem_used_mb != null && res.mem_total_mb > 0
      ? Math.min(100, Math.round((res.mem_used_mb / res.mem_total_mb) * 100))
      : null;

  $: cpuPct =
    res?.load_1m != null && res.cpu_cores && res.cpu_cores > 0
      ? Math.min(100, Math.round((res.load_1m / res.cpu_cores) * 100))
      : null;

  $: diskPct = res?.disk_used_percent ?? null;

  $: alerts = (() => {
    const items: AlertItem[] = [];
    if (!hostConfigured) return items;

    if (sshError) {
      items.push({
        id: 'ssh-err',
        tone: 'danger',
        icon: 'warning',
        title: 'SSH connection failed',
        detail: sshError,
      });
    }

    if (diskPct != null && diskPct >= 92) {
      items.push({
        id: 'disk-crit',
        tone: 'danger',
        icon: 'hard-drive',
        title: `Critical VM disk usage (${diskPct}%)`,
        detail: `Only ${formatKb(res?.disk_avail_kb)} free on ${res?.disk_path ?? res?.disk_mount ?? 'VM disk'}. Clean old Quartus builds or db/ folders before starting new fits.`,
      });
    } else if (diskPct != null && diskPct >= 85) {
      items.push({
        id: 'disk-warn',
        tone: 'warn',
        icon: 'hard-drive',
        title: `Low VM disk space (${diskPct}% used)`,
        detail: `${formatKb(res?.disk_avail_kb)} remaining on ${res?.disk_path ?? res?.disk_mount ?? 'VM disk'}.`,
      });
    }

    if (memPct != null && memPct >= 92) {
      items.push({
        id: 'mem-crit',
        tone: 'danger',
        icon: 'memory',
        title: `High memory pressure (${memPct}% RAM used)`,
        detail: `${formatMb(res?.mem_available_mb)} available. Quartus Fitter may hit OOM if another job launches concurrently.`,
      });
    } else if (memPct != null && memPct >= 85) {
      items.push({
        id: 'mem-warn',
        tone: 'warn',
        icon: 'memory',
        title: `Elevated VM memory usage (${memPct}%)`,
        detail: `${formatMb(res?.mem_used_mb)} / ${formatMb(res?.mem_total_mb)} in use.`,
      });
    }

    if (externalProcs.length > 0) {
      const owners = Array.from(new Set(externalProcs.map((p) => p.user))).join(', ');
      items.push({
        id: 'ext-procs',
        tone: 'warn',
        icon: 'warning',
        title: `${externalProcs.length} external Quartus process${externalProcs.length === 1 ? '' : 'es'} running (${owners})`,
        detail:
          'Started outside apdt — new queued fits will automatically wait until these Quartus processes finish.',
      });
    } else if (status?.vm_busy) {
      items.push({
        id: 'apdt-busy',
        tone: 'info',
        icon: 'cpu',
        title: 'APDT fit active on VM',
        detail: status.lock_holder
          ? `Lock held by ${status.lock_holder}.`
          : `${apdtProcs.length || 1} managed fit process running.`,
      });
    }

    if (lostJobs.length > 0) {
      items.push({
        id: 'lost-jobs',
        tone: 'warn',
        icon: 'clock-counter-clockwise',
        title: `${lostJobs.length} recent job${lostJobs.length === 1 ? '' : 's'} stopped unexpectedly ("lost")`,
        detail: `Check job fit.log for OOM kills or shell aborts (${lostJobs.map((j) => j.job_id).join(', ')}).`,
      });
    }

    return items;
  })();

  $: {
    if (!hostConfigured) {
      onStatusChange(null);
    } else if (sshError || alerts.some((a) => a.tone === 'danger')) {
      onStatusChange('err');
    } else if (alerts.some((a) => a.tone === 'warn')) {
      onStatusChange('warn');
    } else if (status?.vm_busy) {
      onStatusChange('busy');
    } else if (status) {
      onStatusChange('idle');
    }
  }
</script>

<section class="page qv" aria-labelledby="qv-title">
  <header class="qv-header">
    <div>
      <p class="eyebrow">REMOTE LINUX FIT WORKER</p>
      <h1 id="qv-title">Quartus VM</h1>
      <p class="lede">
        {#if hostConfigured}
          Live VM resource monitor, process ownership, folder disk footprint, and fit queue for
          <code>{config?.host}{config?.port ? `:${config.port}` : ''}</code>.
        {:else}
          Monitor CPU, memory, disk space, and who is running Quartus builds on your shared UTM / Linux VM.
        {/if}
      </p>
    </div>

    {#if hostConfigured}
      <div class="qv-header-ctrls">
        <div class="qv-auto">
          <ToggleSwitch
            checked={autoRefresh}
            label="Auto-refresh every 10 seconds"
            on:click={() => (autoRefresh = !autoRefresh)}
          />
          <span class="qv-auto-lbl">Auto-refresh (10s)</span>
        </div>
        <Button variant="secondary" size="sm" disabled={loading} on:click={refreshStatus}>
          <Icon name="arrow-clockwise" size={14} />
          {loading ? 'Refreshing…' : 'Refresh Now'}
        </Button>
      </div>
    {/if}
  </header>

  <Tabs
    items={[
      {
        id: 'monitor',
        label: 'Monitor & Queue',
        icon: 'cpu',
        dot: Boolean(status?.vm_busy || alerts.some((a) => a.tone === 'danger' || a.tone === 'warn')),
      },
      { id: 'config', label: 'VM Configuration', icon: 'gear', dot: hostConfigured },
    ]}
    value={tab}
    ariaLabel="Quartus VM sections"
    onChange={(id) => (tab = id as TabId)}
  />

  <div class="qv-stack" hidden={tab !== 'monitor'}>
    {#if !hostConfigured}
      <EmptyState
        icon="desktop-tower"
        title="No Quartus VM configured yet"
        description="Connect your Linux or UTM virtual machine over SSH to monitor CPU load, RAM pressure, disk occupancy, running Quartus processes, and queued fits in real time."
      >
        <svelte:fragment slot="actions">
          <Button variant="primary" size="md" on:click={() => (tab = 'config')}>
            <Icon name="gear" size={15} />
            Configure Quartus VM
          </Button>
        </svelte:fragment>
      </EmptyState>
    {:else}
      <div class="qv-status-bar">
        <div class="qv-badges">
          <Badge tone={sshError ? 'danger' : status?.vm_busy ? 'info' : 'accent'}>
            {sshError ? 'SSH Unreachable' : status?.vm_busy ? 'VM Busy' : 'VM Idle'}
          </Badge>
          <Badge tone={status?.lock_busy ? 'info' : 'neutral'}>
            {status?.lock_busy ? 'flock Held' : 'Lock Free'}
          </Badge>
          {#if status?.lock_holder}
            <code class="qv-holder" title={status.lock_holder}>{status.lock_holder}</code>
          {/if}
        </div>
        {#if lastUpdated}
          <span class="qv-ts">Updated {lastUpdated}</span>
        {/if}
      </div>

      {#if alerts.length > 0}
        <div class="qv-alerts" aria-label="VM Alerts">
          {#each alerts as al (al.id)}
            <div
              class={`qv-alert tone-${al.tone}`}
              role={al.tone === 'danger' || al.tone === 'warn' ? 'alert' : 'status'}
            >
              <span class="qv-alert-ic" aria-hidden="true"><Icon name={al.icon} size={18} /></span>
              <div class="qv-alert-body">
                <strong>{al.title}</strong>
                <p>{al.detail}</p>
              </div>
            </div>
          {/each}
        </div>
      {/if}

      <div class="qv-metrics">
        <article class="qv-metric-card">
          <div class="qv-metric-head">
            <span class="qv-metric-label"><Icon name="cpu" size={15} /> CPU &amp; Load</span>
            <Badge tone={cpuPct != null && cpuPct >= 90 ? 'warn' : 'neutral'}>
              {res?.cpu_cores ? `${res.cpu_cores} cores` : 'Cores —'}
            </Badge>
          </div>
          <div class="qv-metric-val">
            <strong>{res?.load_1m != null ? res.load_1m.toFixed(2) : '—'}</strong>
            <small>1m load avg</small>
          </div>
          <div class="qv-meter" role="progressbar" aria-valuenow={cpuPct ?? 0} aria-valuemin={0} aria-valuemax={100}>
            <div class={`qv-meter-fill tone-${toneClass(cpuPct)}`} style={`width:${cpuPct ?? 0}%`}></div>
          </div>
          <p class="qv-metric-sub">
            1m / 5m / 15m: {res?.load_1m != null ? res.load_1m.toFixed(2) : '—'} ·
            {res?.load_5m != null ? res.load_5m.toFixed(2) : '—'} ·
            {res?.load_15m != null ? res.load_15m.toFixed(2) : '—'}
          </p>
        </article>

        <article class="qv-metric-card">
          <div class="qv-metric-head">
            <span class="qv-metric-label"><Icon name="memory" size={15} /> Memory (RAM)</span>
            <Badge tone={memPct != null && memPct >= 92 ? 'danger' : memPct != null && memPct >= 85 ? 'warn' : 'neutral'}>
              {memPct != null ? `${memPct}%` : '—'}
            </Badge>
          </div>
          <div class="qv-metric-val">
            <strong>{formatMb(res?.mem_used_mb)}</strong>
            <small>of {formatMb(res?.mem_total_mb)}</small>
          </div>
          <div class="qv-meter" role="progressbar" aria-valuenow={memPct ?? 0} aria-valuemin={0} aria-valuemax={100}>
            <div class={`qv-meter-fill tone-${toneClass(memPct)}`} style={`width:${memPct ?? 0}%`}></div>
          </div>
          <p class="qv-metric-sub">
            Available: {formatMb(res?.mem_available_mb)}
            {#if res?.swap_used_mb}
              · Swap used: {formatMb(res.swap_used_mb)} / {formatMb(res.swap_total_mb)}
            {/if}
          </p>
        </article>

        <article class="qv-metric-card">
          <div class="qv-metric-head">
            <span class="qv-metric-label"><Icon name="hard-drive" size={15} /> Disk Space</span>
            <Badge tone={diskPct != null && diskPct >= 92 ? 'danger' : diskPct != null && diskPct >= 85 ? 'warn' : 'neutral'}>
              {diskPct != null ? `${diskPct}%` : '—'}
            </Badge>
          </div>
          <div class="qv-metric-val">
            <strong>{formatKb(res?.disk_used_kb)}</strong>
            <small>of {formatKb(res?.disk_total_kb)}</small>
          </div>
          <div class="qv-meter" role="progressbar" aria-valuenow={diskPct ?? 0} aria-valuemin={0} aria-valuemax={100}>
            <div class={`qv-meter-fill tone-${toneClass(diskPct)}`} style={`width:${diskPct ?? 0}%`}></div>
          </div>
          <p class="qv-metric-sub" title={res?.disk_path ?? undefined}>
            Free: {formatKb(res?.disk_avail_kb)} · Mount {res?.disk_mount ?? '—'}
          </p>
        </article>
      </div>

      <article class="qv-card">
        <div class="qv-card-head">
          <div>
            <h2>Active Quartus Processes</h2>
            <p class="qv-sub">Shows what is currently compiling on the VM and which user or job owns it.</p>
          </div>
          <Badge tone={procs.length ? 'info' : 'neutral'}>
            {procs.length} {procs.length === 1 ? 'process' : 'processes'}
          </Badge>
        </div>

        {#if procs.length === 0}
          <p class="qv-empty-note">No Quartus processes are currently running on the VM.</p>
        {:else}
          <div class="qv-table-wrap">
            <table class="qv-table">
              <thead>
                <tr>
                  <th>Source</th>
                  <th>Owner</th>
                  <th>Command</th>
                  <th class="num">CPU%</th>
                  <th class="num">RAM%</th>
                  <th class="num">Elapsed</th>
                  <th class="num">PID</th>
                </tr>
              </thead>
              <tbody>
                {#each procs as proc (proc.pid)}
                  <tr>
                    <td>
                      {#if proc.source === 'apdt'}
                        <Badge tone="accent" title={proc.job_id ?? undefined}>
                          apdt{proc.job_label ? ` · ${proc.job_label}` : ''}
                        </Badge>
                      {:else}
                        <Badge tone="warn">External</Badge>
                      {/if}
                    </td>
                    <td><code>{proc.user}</code></td>
                    <td class="qv-cmd" title={proc.command}><code>{proc.command}</code></td>
                    <td class="num">{proc.cpu_percent.toFixed(1)}%</td>
                    <td class="num">{proc.mem_percent.toFixed(1)}%</td>
                    <td class="num">{proc.elapsed}</td>
                    <td class="num">{proc.pid}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </article>

      <div class="qv-two">
        <article class="qv-card">
          <div class="qv-card-head">
            <div>
              <h2>Occupied Space by Folder</h2>
              <p class="qv-sub">Top build &amp; job folders under <code>{res?.disk_path ?? 'remote base dir'}</code>.</p>
            </div>
            <Icon name="folder" size={18} />
          </div>

          {#if !res?.folders?.length}
            <p class="qv-empty-note">No build or job folders found yet on the VM.</p>
          {:else}
            {@const topKb = maxFolderKb(res.folders)}
            <ul class="qv-folders">
              {#each res.folders as f (f.path)}
                <li>
                  <div class="qv-folder-row">
                    <div class="qv-folder-name">
                      <strong>{f.name}</strong>
                      <small title={f.path}>{f.path}</small>
                    </div>
                    <span class="qv-folder-sz">{formatKb(f.size_kb)}</span>
                  </div>
                  <div class="qv-bar-track">
                    <div class="qv-bar-fill" style={`width:${Math.max(4, Math.round((f.size_kb / topKb) * 100))}%`}></div>
                  </div>
                </li>
              {/each}
            </ul>
          {/if}
        </article>

        <article class="qv-card">
          <div class="qv-card-head">
            <div>
              <h2>Fit Queue &amp; Recent Jobs</h2>
              <p class="qv-sub">Detached <code>apdt</code> jobs tracked on the VM.</p>
            </div>
            <Badge tone="neutral">{status?.recent_jobs?.length ?? 0}</Badge>
          </div>

          {#if !status?.recent_jobs?.length}
            <p class="qv-empty-note">No <code>apdt quartus-fit</code> jobs recorded yet.</p>
          {:else}
            <ul class="qv-jobs">
              {#each status.recent_jobs as job (job.job_id)}
                <li>
                  <div class="qv-job-main">
                    <div class="qv-job-title">
                      <Badge tone={jobTone(job.state)}>{job.state}</Badge>
                      <strong>{job.label || job.job_id}</strong>
                      {#if job.exit_code != null}
                        <span class="qv-exit">exit {job.exit_code}</span>
                      {/if}
                    </div>
                    <small class="qv-job-meta">
                      <code>{job.job_id}</code>
                      {#if job.queued_at} · {job.queued_at}{/if}
                    </small>
                    {#if job.remote_dir}
                      <small class="qv-job-dir" title={job.remote_dir}>{job.remote_dir}</small>
                    {/if}
                  </div>
                  {#if job.state === 'queued' || job.state === 'running'}
                    <Button
                      variant="danger"
                      size="sm"
                      disabled={cancelingJobId === job.job_id}
                      on:click={() => cancelJob(job.job_id)}
                    >
                      <Icon name="prohibit" size={14} />
                      {cancelingJobId === job.job_id ? 'Canceling…' : 'Cancel'}
                    </Button>
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}
        </article>
      </div>
    {/if}
  </div>

  <div class="qv-stack" hidden={tab !== 'config'}>
    <QuartusVmCard
      onConfiguredChange={(configured) => {
        if (!configured) onStatusChange(null);
      }}
      onSaved={handleConfigSaved}
    />
  </div>
</section>

<style>
  .qv-header { display: flex; justify-content: space-between; align-items: flex-start; gap: 16px; flex-wrap: wrap; }
  .qv-header-ctrls { display: flex; align-items: center; gap: 14px; flex-wrap: wrap; padding-top: 6px; }
  .qv-auto { display: inline-flex; align-items: center; gap: 8px; }
  .qv-auto-lbl { font-size: 12.5px; color: var(--text-secondary); }
  .qv-stack { padding-top: 22px; display: grid; gap: 18px; max-width: 1040px; }
  .qv-stack[hidden] { display: none; }
  .qv-status-bar { display: flex; justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap; }
  .qv-badges { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .qv-holder { font-size: 12px; padding: 3px 8px; border-radius: 6px; background: var(--bg-input); border: 1px solid var(--border); max-width: 440px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .qv-ts { font-size: 12px; color: var(--text-muted); font-variant-numeric: tabular-nums; }

  .qv-alerts { display: grid; gap: 10px; }
  .qv-alert {
    display: flex;
    align-items: flex-start;
    gap: 12px;
    padding: 13px 16px;
    border-radius: 10px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-card);
  }
  .qv-alert.tone-danger { background: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text); }
  .qv-alert.tone-warn { background: var(--warn-bg); border-color: var(--warn-border); color: var(--warn-text); }
  .qv-alert.tone-info { background: var(--info-bg); border-color: var(--info-border); color: var(--info-text); }
  .qv-alert-ic { display: inline-flex; padding-top: 2px; flex-shrink: 0; }
  .qv-alert-body { display: grid; gap: 2px; font-size: 13px; }
  .qv-alert-body p { margin: 0; opacity: 0.92; line-height: 1.45; }

  .qv-metrics { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 16px; }
  .qv-metric-card, .qv-card {
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    border-radius: 12px;
    padding: 20px 22px;
    display: grid;
    gap: 12px;
    align-content: start;
  }
  .qv-metric-head, .qv-card-head { display: flex; justify-content: space-between; align-items: flex-start; gap: 10px; }
  .qv-metric-label { display: inline-flex; align-items: center; gap: 6px; font-size: 12.5px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.04em; color: var(--text-secondary); }
  .qv-metric-val { display: flex; align-items: baseline; gap: 8px; font-variant-numeric: tabular-nums; }
  .qv-metric-val strong { font-size: 24px; font-weight: 700; color: var(--text-strong); letter-spacing: -0.02em; }
  .qv-metric-val small { font-size: 12.5px; color: var(--text-muted); }
  .qv-metric-sub { margin: 0; font-size: 12px; color: var(--text-muted); font-variant-numeric: tabular-nums; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .qv-meter { height: 8px; border-radius: 999px; background: var(--bg-subtle); border: 1px solid var(--border-subtle); overflow: hidden; }
  .qv-meter-fill { height: 100%; border-radius: 999px; transition: width 0.25s ease; }
  .qv-meter-fill.tone-ok { background: var(--accent-solid); }
  .qv-meter-fill.tone-warn { background: var(--warn-border); }
  .qv-meter-fill.tone-err { background: var(--danger-border); }

  .qv-card h2 { margin: 0; font-size: 14px; font-weight: 700; color: var(--text-strong); }
  .qv-sub { margin: 2px 0 0; font-size: 12.5px; color: var(--text-muted); }
  .qv-empty-note { margin: 0; font-size: 13px; color: var(--text-muted); padding: 10px 0 4px; }

  .qv-table-wrap { overflow-x: auto; }
  .qv-table { width: 100%; border-collapse: collapse; font-size: 12.5px; font-variant-numeric: tabular-nums; }
  .qv-table th { text-align: left; font-size: 11px; text-transform: uppercase; letter-spacing: 0.05em; color: var(--text-muted); padding: 8px 10px; border-bottom: 1px solid var(--border-subtle); }
  .qv-table td { padding: 10px; border-bottom: 1px solid var(--border-subtle); vertical-align: middle; }
  .qv-table th.num, .qv-table td.num { text-align: right; white-space: nowrap; }
  .qv-cmd { max-width: 340px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .qv-two { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 16px; }
  .qv-folders, .qv-jobs { list-style: none; margin: 0; padding: 0; display: grid; gap: 12px; }
  .qv-folders li { display: grid; gap: 6px; }
  .qv-folder-row { display: flex; justify-content: space-between; align-items: baseline; gap: 12px; }
  .qv-folder-name { display: grid; min-width: 0; }
  .qv-folder-name strong { font-size: 13px; color: var(--text); }
  .qv-folder-name small { font-size: 11.5px; color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .qv-folder-sz { font-size: 12.5px; font-weight: 600; font-variant-numeric: tabular-nums; white-space: nowrap; }
  .qv-bar-track { height: 6px; border-radius: 999px; background: var(--bg-subtle); overflow: hidden; }
  .qv-bar-fill { height: 100%; border-radius: 999px; background: var(--accent-solid); opacity: 0.85; }

  .qv-jobs li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    padding: 10px 0;
    border-top: 1px solid var(--border-subtle);
  }
  .qv-jobs li:first-child { border-top: none; padding-top: 0; }
  .qv-job-main { display: grid; gap: 3px; min-width: 0; }
  .qv-job-title { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; font-size: 13px; }
  .qv-exit { font-size: 11.5px; color: var(--text-muted); font-variant-numeric: tabular-nums; }
  .qv-job-meta, .qv-job-dir { font-size: 11.5px; color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  @media (max-width: 960px) {
    .qv-metrics, .qv-two { grid-template-columns: 1fr; }
  }
</style>
