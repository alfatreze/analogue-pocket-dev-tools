<script lang="ts">
  import { onMount } from 'svelte';
  import { open as pick } from '@tauri-apps/plugin-dialog';
  import { Badge, Button, Icon } from '@ui';
  import { errorMessage } from './backend';
  import { quartusVmConfigGet, quartusVmConfigSave, quartusVmStatus } from './tau-api';
  import type { FitStatusResult, VmConfigResult, VmProbeResult } from './types';

  export let onConfiguredChange: (configured: boolean) => void = () => {};
  export let onSaved: (res: VmConfigResult) => void = () => {};

  let host = '';
  let port = '';
  let identityFile = '';
  let remoteBaseDir = '';
  let quartusBinDir = '';
  let lockFile = '';
  let configPath = '';
  let syncExcludes: string[] = [];
  let jobsDir: string | null = null;
  // Concurrency limits: blank means automatic (sized from the VM's cores and memory) or the default.
  let maxConcurrent = '';
  let memPerFit = '';
  let memReserveMb: number | null = null;
  let coresPerFit: number | null = null;

  let probe: VmProbeResult | null = null;
  let vmStatus: FitStatusResult | null = null;
  let busy = false;
  let note = '';
  let error = '';

  function hydrate(res: Awaited<ReturnType<typeof quartusVmConfigGet>>) {
    configPath = res.config_path;
    host = res.config.host ?? '';
    port = res.config.port ? String(res.config.port) : '';
    identityFile = res.config.identity_file ?? '';
    remoteBaseDir = res.config.remote_base_dir ?? '';
    quartusBinDir = res.config.quartus_bin_dir ?? '';
    lockFile = res.config.lock_file ?? '';
    jobsDir = res.config.jobs_dir ?? null;
    syncExcludes = res.config.sync_excludes ?? [];
    maxConcurrent = res.config.max_concurrent ? String(res.config.max_concurrent) : '';
    memPerFit = res.config.mem_per_fit_mb ? String(res.config.mem_per_fit_mb) : '';
    memReserveMb = res.config.mem_reserve_mb ?? null;
    coresPerFit = res.config.cores_per_fit ?? null;
    if (res.probe !== undefined) probe = res.probe ?? null;
    onConfiguredChange(Boolean(host.trim()));
  }

  onMount(async () => {
    try {
      const res = await quartusVmConfigGet();
      hydrate(res);
    } catch {
      /* ignore missing config outside desktop runtime */
    }
  });

  async function browseIdentityFile() {
    try {
      const selected = await pick({
        directory: false,
        multiple: false,
        title: 'Select SSH Private Key',
      });
      if (typeof selected === 'string' && selected.trim()) {
        identityFile = selected.trim();
      }
    } catch {
      /* ignore cancel or browser mock */
    }
  }

  async function saveConfig(testAfterSave: boolean) {
    if (!host.trim()) {
      error = 'Enter an SSH host (e.g. taualpha@127.0.0.1) or click Clear.';
      return;
    }
    const parsedPort = port.trim() ? Number(port.trim()) : null;
    if (parsedPort !== null && (!Number.isInteger(parsedPort) || parsedPort < 1 || parsedPort > 65535)) {
      error = 'SSH Port must be between 1 and 65535.';
      return;
    }
    const parsedMax = maxConcurrent.trim() ? Number(maxConcurrent.trim()) : null;
    if (parsedMax !== null && (!Number.isInteger(parsedMax) || parsedMax < 1 || parsedMax > 16)) {
      error = 'Max concurrent fits must be a whole number from 1 to 16, or blank for automatic.';
      return;
    }
    const parsedMem = memPerFit.trim() ? Number(memPerFit.trim()) : null;
    if (parsedMem !== null && (!Number.isInteger(parsedMem) || parsedMem < 256)) {
      error = 'Memory per fit must be a whole number of MB (256 or more), or blank for the default.';
      return;
    }
    busy = true;
    error = '';
    note = '';
    try {
      const res = await quartusVmConfigSave({
        config: {
          host: host.trim(),
          port: parsedPort,
          identity_file: identityFile.trim() || null,
          remote_base_dir: remoteBaseDir.trim() || null,
          quartus_bin_dir: quartusBinDir.trim() || null,
          lock_file: lockFile.trim() || null,
          jobs_dir: jobsDir,
          sync_excludes: syncExcludes,
          max_concurrent: parsedMax,
          mem_per_fit_mb: parsedMem,
          mem_reserve_mb: memReserveMb,
          cores_per_fit: coresPerFit,
        },
        test: testAfterSave,
        clear: false,
      });
      hydrate(res);
      onSaved(res);
      if (testAfterSave && res.probe) {
        note = res.probe.reachable
          ? `Connected to ${host.trim()} (${res.probe.uname ?? 'Linux'})`
          : `SSH probe failed: ${res.probe.error ?? 'unreachable'}`;
        if (!res.probe.reachable && res.probe.error) {
          error = res.probe.error;
        }
      } else {
        note = `Saved Quartus VM config to ${res.config_path}`;
      }
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function checkQueue() {
    busy = true;
    error = '';
    note = '';
    try {
      vmStatus = await quartusVmStatus();
      note = vmStatus.vm_busy ? `VM ${vmStatus.host} is currently busy.` : `VM ${vmStatus.host} is idle.`;
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function clearConfig() {
    busy = true;
    error = '';
    note = '';
    probe = null;
    vmStatus = null;
    try {
      const res = await quartusVmConfigSave({
        config: {
          host: null,
          port: null,
          identity_file: null,
          remote_base_dir: null,
          quartus_bin_dir: null,
          lock_file: null,
          jobs_dir: null,
          sync_excludes: [],
          max_concurrent: null,
          mem_per_fit_mb: null,
          mem_reserve_mb: null,
          cores_per_fit: null,
        },
        clear: true,
        test: false,
      });
      hydrate(res);
      onSaved(res);
      note = 'Cleared saved Quartus VM configuration.';
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }
</script>

<form class="qvm-card" aria-labelledby="qvm-heading" on:submit|preventDefault={() => saveConfig(false)}>
  <div class="qvm-head">
    <div class="qvm-title-wrap">
      <h2 id="qvm-heading">Quartus SSH VM (Shared UTM / Linux Fit Queue)</h2>
      <p class="qvm-lede">
        Shared across CLI (<code>apdt quartus-fit</code>) and MCP tools via <code>{configPath || 'quartus_vm.json'}</code>.
      </p>
    </div>
    <div class="qvm-badges">
      <Badge tone={host.trim() ? 'accent' : 'neutral'}>
        {host.trim() ? 'Configured' : 'Not configured'}
      </Badge>
      {#if probe}
        <Badge tone={probe.reachable ? 'accent' : 'danger'}>
          {probe.reachable ? 'SSH OK' : 'SSH Failed'}
        </Badge>
        {#if probe.reachable}
          <Badge tone={probe.has_flock ? 'accent' : 'neutral'}>
            {probe.has_flock ? 'flock OK' : 'No flock'}
          </Badge>
          <Badge tone={probe.quartus_sh_path ? 'accent' : 'danger'}>
            {probe.quartus_sh_path ? 'quartus_sh OK' : 'quartus_sh missing'}
          </Badge>
        {/if}
      {/if}
      {#if vmStatus}
        <Badge tone={vmStatus.vm_busy ? 'danger' : 'accent'}>
          {vmStatus.vm_busy ? 'VM Busy' : 'VM Idle'}
        </Badge>
      {/if}
    </div>
  </div>

  {#if error}<p class="qvm-err" role="alert">{error}</p>{/if}
  {#if note && !error}<p class="qvm-ok" role="status">{note}</p>{/if}

  <fieldset class="qvm-fieldset">
    <legend>Connection</legend>

    <div class="qvm-cols-conn">
      <div class="qvm-field">
        <label for="qvm-host">SSH Host <span class="req" aria-hidden="true">*</span></label>
        <input
          id="qvm-host"
          name="host"
          autocorrect="off"
          autocapitalize="none"
          spellcheck={false}
          bind:value={host}
          placeholder="taualpha@127.0.0.1"
          aria-describedby="qvm-host-hint"
        />
        <span id="qvm-host-hint" class="field-hint">User@host or SSH config alias (e.g. <code>taualpha@127.0.0.1</code>).</span>
      </div>

      <div class="qvm-field">
        <label for="qvm-port">SSH Port <span class="qvm-opt">Optional</span></label>
        <input
          id="qvm-port"
          name="port"
          type="text"
          inputmode="numeric"
          pattern="[0-9]*"
          bind:value={port}
          placeholder="2222"
          aria-describedby="qvm-port-hint"
        />
        <span id="qvm-port-hint" class="field-hint">Defaults to 22 (UTM NAT uses 2222).</span>
      </div>
    </div>

    <div class="qvm-field">
      <label for="qvm-identity">SSH Private Key <span class="qvm-opt">Optional</span></label>
      <div class="picker-row">
        <input
          id="qvm-identity"
          name="identity_file"
          autocorrect="off"
          autocapitalize="none"
          spellcheck={false}
          bind:value={identityFile}
          placeholder="~/.ssh/id_ed25519"
          aria-describedby="qvm-id-hint"
        />
        <Button variant="secondary" size="sm" disabled={busy} on:click={browseIdentityFile}>
          Browse…
        </Button>
      </div>
      <span id="qvm-id-hint" class="field-hint">Leave blank to use default SSH agent or <code>~/.ssh/config</code> identity.</span>
    </div>
  </fieldset>

  <fieldset class="qvm-fieldset">
    <legend>Remote Paths &amp; Queue Lock</legend>

    <div class="qvm-cols-2">
      <div class="qvm-field">
        <label for="qvm-base">Remote Base Directory <span class="qvm-opt">Optional</span></label>
        <input
          id="qvm-base"
          name="remote_base_dir"
          autocorrect="off"
          autocapitalize="none"
          spellcheck={false}
          bind:value={remoteBaseDir}
          placeholder="/home/taualpha/fpga-builds"
        />
      </div>

      <div class="qvm-field">
        <label for="qvm-qbin">Quartus bin Directory <span class="qvm-opt">Optional</span></label>
        <input
          id="qvm-qbin"
          name="quartus_bin_dir"
          autocorrect="off"
          autocapitalize="none"
          spellcheck={false}
          bind:value={quartusBinDir}
          placeholder="/opt/intelFPGA/22.1/quartus/bin"
          aria-describedby="qvm-qbin-hint"
        />
        <span id="qvm-qbin-hint" class="field-hint">Auto-discovered in common Intel/Altera paths when left blank.</span>
      </div>
    </div>

    <div class="qvm-field">
      <label for="qvm-lock">Shared Lock File <span class="qvm-opt">Optional</span></label>
      <input
        id="qvm-lock"
        name="lock_file"
        autocorrect="off"
        autocapitalize="none"
        spellcheck={false}
        bind:value={lockFile}
        placeholder="/tmp/apdt-quartus-fit.lock"
        aria-describedby="qvm-lock-hint"
      />
      <span id="qvm-lock-hint" class="field-hint">Coordinates fit slots and the queue alongside any external Quartus jobs running on the VM.</span>
    </div>

    <div class="qvm-cols-2">
      <div class="qvm-field">
        <label for="qvm-maxconc">Max Concurrent Fits <span class="qvm-opt">Optional</span></label>
        <input
          id="qvm-maxconc"
          name="max_concurrent"
          inputmode="numeric"
          bind:value={maxConcurrent}
          placeholder="Auto"
          aria-describedby="qvm-maxconc-hint"
        />
        <span id="qvm-maxconc-hint" class="field-hint">
          Blank sizes it from the VM's cores and memory{vmStatus?.capacity
            ? ` (currently ${vmStatus.capacity.auto_max_concurrent})`
            : ''}. Other users' fits count too.
        </span>
      </div>
      <div class="qvm-field">
        <label for="qvm-memfit">Memory Per Fit (MB) <span class="qvm-opt">Optional</span></label>
        <input
          id="qvm-memfit"
          name="mem_per_fit_mb"
          inputmode="numeric"
          bind:value={memPerFit}
          placeholder="6144"
          aria-describedby="qvm-memfit-hint"
        />
        <span id="qvm-memfit-hint" class="field-hint">A new fit starts only if this much memory, plus a safety reserve, is still free.</span>
      </div>
    </div>
  </fieldset>

  <div class="qvm-actions">
    <div class="qvm-btns">
      <Button type="submit" variant="primary" size="sm" disabled={busy}>
        <Icon name="check" size={14} />
        Save VM Config
      </Button>
      <Button variant="secondary" size="sm" disabled={busy} on:click={() => saveConfig(true)}>
        <Icon name="cpu" size={14} />
        Save &amp; Test SSH
      </Button>
      <Button variant="ghost" size="sm" disabled={busy || !host.trim()} on:click={checkQueue}>
        <Icon name="arrow-clockwise" size={14} />
        Check VM Queue
      </Button>
    </div>
    {#if host.trim()}
      <Button variant="ghost" size="sm" disabled={busy} on:click={clearConfig}>
        Clear
      </Button>
    {/if}
  </div>

  {#if probe?.quartus_sh_path || probe?.quartus_version || vmStatus}
    <dl class="qvm-status-grid">
      {#if probe?.quartus_sh_path}
        <div>
          <dt>Quartus Binary</dt>
          <dd>
            <code>{probe.quartus_sh_path}</code>
            {#if probe.quartus_version} ({probe.quartus_version}){/if}
            · rsync: {probe.has_rsync ? 'available' : 'missing (scp fallback)'}
          </dd>
        </div>
      {/if}
      {#if vmStatus?.lock_holder}
        <div>
          <dt>Lock Holder</dt>
          <dd><code>{vmStatus.lock_holder}</code></dd>
        </div>
      {/if}
      {#if vmStatus?.external_quartus_procs?.length}
        <div>
          <dt>Active Quartus ({vmStatus.external_quartus_procs.length})</dt>
          <dd><code>{vmStatus.external_quartus_procs[0]}</code></dd>
        </div>
      {/if}
      {#if vmStatus?.recent_jobs?.length}
        <div>
          <dt>Recent Jobs</dt>
          <dd>
            {#each vmStatus.recent_jobs.slice(0, 5) as j, idx}
              {idx > 0 ? ' · ' : ''}<code>{j.job_id}</code> ({j.state})
            {/each}
          </dd>
        </div>
      {/if}
    </dl>
  {/if}
</form>

<style>
  .qvm-card {
    max-width: 920px;
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    border-radius: 12px;
    padding: 24px 26px;
    display: grid;
    gap: 24px;
  }
  .qvm-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 16px;
    flex-wrap: wrap;
  }
  .qvm-title-wrap { display: grid; gap: 4px; min-width: 0; }
  .qvm-head h2 { margin: 0; font-size: 16px; letter-spacing: -0.015em; }
  .qvm-lede { margin: 0; font-size: 12.5px; color: var(--text-muted); line-height: 1.45; }
  .qvm-badges, .qvm-btns { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .qvm-err { margin: 0; font-size: 12.5px; color: var(--danger-text); }
  .qvm-ok { margin: 0; font-size: 12.5px; color: var(--accent-soft-text); }
  .qvm-fieldset { display: grid; gap: 18px; }
  .qvm-fieldset > legend {
    font-size: 11.5px;
    font-weight: 700;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-muted);
    margin-bottom: 12px;
    padding: 0;
  }
  .qvm-cols-conn { display: grid; grid-template-columns: minmax(0, 2fr) minmax(140px, 1fr); gap: 18px 20px; }
  .qvm-cols-2 { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 18px 20px; }
  .qvm-field { display: grid; gap: 7px; align-content: start; }
  .qvm-field label { display: flex; align-items: center; gap: 6px; font-size: 13px; font-weight: 600; color: var(--text); }
  .qvm-field input { height: var(--ctrl-h-md); padding: 0 13px; font-size: var(--ctrl-font-md); width: 100%; }
  .qvm-opt {
    margin-left: auto;
    font-size: 11px;
    font-weight: 500;
    color: var(--text-faint);
  }
  .qvm-actions {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    padding-top: 18px;
    border-top: 1px solid var(--border-subtle);
  }
  .qvm-status-grid {
    margin: 0;
    display: grid;
    gap: 10px;
    padding: 14px 16px;
    border-radius: 10px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-subtle);
  }
  .qvm-status-grid > div {
    display: grid;
    grid-template-columns: 160px minmax(0, 1fr);
    gap: 12px;
    align-items: baseline;
    font-size: 12.5px;
  }
  .qvm-status-grid dt { color: var(--text-muted); font-weight: 600; }
  .qvm-status-grid dd { margin: 0; color: var(--text-secondary); overflow-wrap: anywhere; }
  @media (max-width: 820px) {
    .qvm-cols-conn, .qvm-cols-2, .qvm-status-grid > div { grid-template-columns: 1fr; }
  }
</style>
