<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { Badge, Button, Icon, ToggleSwitch } from '@ui';
  import { errorMessage } from './backend';
  import {
    cliSyncNow,
    cliSyncStatus,
    hideToBackground,
    mcpClientConfigure,
    mcpClientsList,
    mcpServerSetAutostart,
    mcpServerStart,
    mcpServerStatus,
    mcpServerStop,
    openMacosFolderPermissions,
  } from './tau-api';
  import type { CliSyncStatus, McpClientEntry, McpServerStatus } from './types';

  export let onStatusChange: (running: boolean) => void = () => {};
  export let runInBackground = true;
  export let onToggleBackground: (enabled: boolean) => void = () => {};

  let status: McpServerStatus | null = null;
  let cliStatus: CliSyncStatus | null = null;
  let cliSyncBusy = false;
  let clients: McpClientEntry[] = [];
  let portInput = '41737';
  let exposeLan = false;
  let autoStart = true;
  let busy = false;
  let serverError = '';
  let copiedWhich = '';
  let pollTimer: ReturnType<typeof setInterval> | null = null;

  onMount(async () => {
    await refreshServer();
    pollTimer = setInterval(() => {
      if (status?.running) {
        void mcpServerStatus()
          .then((s) => {
            status = s;
            onStatusChange(s.running);
          })
          .catch(() => {});
      }
    }, 2500);
  });

  onDestroy(() => {
    if (pollTimer) clearInterval(pollTimer);
  });

  async function refreshServer() {
    try {
      const [s, c, cs] = await Promise.all([mcpServerStatus(), mcpClientsList(), cliSyncStatus()]);
      status = s;
      clients = c;
      cliStatus = cs;
      portInput = String(s.port || 41737);
      exposeLan = s.expose_lan;
      autoStart = s.auto_start;
      onStatusChange(s.running);
    } catch (e) {
      serverError = errorMessage(e);
    }
  }

  async function syncCliNow() {
    cliSyncBusy = true;
    serverError = '';
    try {
      cliStatus = await cliSyncNow();
      if (cliStatus.error) {
        serverError = cliStatus.error;
      }
    } catch (e) {
      serverError = errorMessage(e);
    } finally {
      cliSyncBusy = false;
    }
  }

  function parsedPort(): number {
    const n = Number(portInput.trim());
    return Number.isInteger(n) && n >= 1024 && n <= 65535 ? n : 41737;
  }

  async function toggleServer() {
    busy = true;
    serverError = '';
    try {
      status = status?.running
        ? await mcpServerStop()
        : await mcpServerStart(parsedPort(), exposeLan, autoStart);
      onStatusChange(Boolean(status?.running));
    } catch (e) {
      serverError = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function applyAndRestart() {
    busy = true;
    serverError = '';
    try {
      status = await mcpServerStart(parsedPort(), exposeLan, autoStart);
      onStatusChange(Boolean(status?.running));
    } catch (e) {
      serverError = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function openFolderPermissions() {
    serverError = '';
    try {
      await openMacosFolderPermissions();
    } catch (e) {
      serverError = errorMessage(e);
    }
  }

  async function toggleAutostart(next: boolean) {
    autoStart = next;
    try {
      status = await mcpServerSetAutostart(next);
    } catch (e) {
      serverError = errorMessage(e);
    }
  }

  async function configureClient(clientId: string, mode: 'http' | 'stdio' | 'remove') {
    serverError = '';
    try {
      clients = await mcpClientConfigure(clientId, mode);
    } catch (e) {
      serverError = errorMessage(e);
    }
  }

  async function copyText(which: string, text: string) {
    await navigator.clipboard?.writeText(text).catch(() => {});
    copiedWhich = which;
    setTimeout(() => {
      copiedWhich = '';
    }, 1800);
  }

  $: liveEndpoint = status?.url || `http://127.0.0.1:${parsedPort()}/mcp`;
  $: httpServerConfig =
    status?.auth_required && status.auth_token
      ? {
          url: liveEndpoint,
          headers: { Authorization: `Bearer ${status.auth_token}` },
        }
      : { url: liveEndpoint };
  $: httpSnippet = JSON.stringify(
    { mcpServers: { 'analogue-pocket-dev-tools': httpServerConfig } },
    null,
    2,
  );
  $: stdioSnippet = JSON.stringify(
    { mcpServers: { 'analogue-pocket-dev-tools': { command: 'apdt', args: ['mcp'] } } },
    null,
    2,
  );
  $: serverConfigDirty = Boolean(
    status?.running && (parsedPort() !== status.port || exposeLan !== status.expose_lan),
  );
</script>

<section class="page mcp" aria-labelledby="mcp-title">
  <header>
    <div>
      <p class="eyebrow">LOCAL AGENT PROTOCOL</p>
      <h1 id="mcp-title">MCP Server</h1>
      <p class="lede">
        Run the exposed local Streamable HTTP MCP server for AI clients and manage one-click client integrations.
      </p>
    </div>
  </header>

  <div class="ms-stack">
    <div class="ms-card">
      <div class="ms-row">
        <div class="ms-status-ident">
          <Badge tone={status?.running ? 'accent' : 'neutral'}>
            {status?.running ? 'Exposed & Running' : 'Stopped'}
          </Badge>
          <code class="ms-url">{liveEndpoint}</code>
          <Button variant="ghost" size="xs" on:click={() => copyText('url', liveEndpoint)}>
            {copiedWhich === 'url' ? 'Copied URL' : 'Copy URL'}
          </Button>
          <Button variant="ghost" size="xs" on:click={() => copyText('http-top', httpSnippet)}>
            {copiedWhich === 'http-top' ? 'Copied Config' : 'Copy Client Config'}
          </Button>
        </div>
        <div class="ms-btns">
          {#if serverConfigDirty}
            <Button variant="ghost" size="sm" disabled={busy} on:click={applyAndRestart}>
              Apply &amp; Restart
            </Button>
          {/if}
          <Button variant={status?.running ? 'ghost' : 'primary'} size="sm" disabled={busy} on:click={toggleServer}>
            {status?.running ? 'Stop Server' : 'Start Exposed Server'}
          </Button>
          {#if runInBackground}
            <Button variant="ghost" size="sm" on:click={() => hideToBackground()}>
              Hide to Tray
            </Button>
          {/if}
        </div>
      </div>

      {#if serverError || status?.last_error}
        <p class="ms-err" role="alert">{serverError || status?.last_error}</p>
      {/if}

      <fieldset class="ms-fieldset">
        <legend>Server Settings</legend>

        <div class="ms-field ms-port-field">
          <label for="mcp-port">Listen Port</label>
          <input
            id="mcp-port"
            name="port"
            type="text"
            inputmode="numeric"
            pattern="[0-9]*"
            bind:value={portInput}
            aria-describedby="mcp-port-hint"
          />
          <span id="mcp-port-hint" class="field-hint">Loopback Streamable HTTP port (default <code>41737</code>, valid 1024–65535).</span>
        </div>

        <div class="ms-switch-list">
          <div class="ms-switch-row">
            <div>
              <strong>Auto-start exposed MCP server when app opens</strong>
              <p class="ms-hint">Keeps tools available immediately for Claude Code, Cursor, Codex, and Windsurf.</p>
            </div>
            <ToggleSwitch
              checked={autoStart}
              label="Auto-start exposed MCP server when app opens"
              on:click={() => toggleAutostart(!autoStart)}
            />
          </div>

          <div class="ms-switch-row">
            <div>
              <strong>Keep running in background</strong>
              <p class="ms-hint">Minimize to the macOS menu bar icon instead of stopping the MCP server when closing the window.</p>
            </div>
            <ToggleSwitch
              checked={runInBackground}
              label="Keep running in background"
              on:click={() => onToggleBackground(!runInBackground)}
            />
          </div>

          <div class="ms-switch-row">
            <div>
              <strong>Expose on local network (<code>0.0.0.0</code>)</strong>
              <p class="ms-hint">Requires Bearer token auth and binds all interfaces — only enable on trusted LANs.</p>
            </div>
            <ToggleSwitch
              checked={exposeLan}
              label="Expose on local network"
              on:click={() => (exposeLan = !exposeLan)}
            />
          </div>
        </div>
      </fieldset>

      {#if status?.running && status.auth_required && status.auth_token}
        <div class="ms-row ms-subbar">
          <div class="ms-status-ident">
            <Badge tone="info">LAN Bearer Auth</Badge>
            <code class="ms-url">{status.auth_token}</code>
          </div>
          <Button variant="ghost" size="xs" on:click={() => copyText('token', status?.auth_token ?? '')}>
            {copiedWhich === 'token' ? 'Copied Token' : 'Copy Token'}
          </Button>
        </div>
      {/if}

      {#if status?.macos_folder_permissions}
        <div class="ms-row ms-subbar">
          <div class="ms-perm-copy">
            <strong>macOS Folder Access</strong>
            <span class="ms-hint">
              Grant <strong>Analogue Pocket Dev Tools</strong> access in <em>Files &amp; Folders</em> so MCP tools can read repos under <code>~/Downloads</code>, <code>~/Documents</code>, and SD cards.
            </span>
          </div>
          <Button variant="secondary" size="sm" on:click={openFolderPermissions}>
            <Icon name="gear" size={14} />
            Open Files &amp; Folders Settings
          </Button>
        </div>
      {/if}

      {#if cliStatus}
        <div class="ms-row ms-subbar">
          <div class="ms-perm-copy">
            <div class="ms-status-ident">
              <strong>Standalone <code>apdt</code> CLI</strong>
              <Badge tone={cliStatus.in_sync && !cliStatus.path_mismatch ? 'accent' : cliStatus.bundled_available ? 'warn' : 'neutral'}>
                {#if cliStatus.in_sync && cliStatus.path_mismatch}
                  PATH copy differs from app v{cliStatus.app_version}
                {:else if cliStatus.in_sync}
                  v{cliStatus.installed_version || cliStatus.app_version} · in sync
                {:else if cliStatus.bundled_available}
                  Out of sync (app v{cliStatus.app_version})
                {:else}
                  Sidecar not bundled
                {/if}
              </Badge>
            </div>
            <span class="ms-hint">
              {#if cliStatus.primary_path}
                Auto-synced on launch to <code>{cliStatus.primary_path}</code>.
              {:else}
                Synced automatically to user PATH on launch.
              {/if}
              {#if cliStatus.path_mismatch}
                <strong>Mismatch:</strong>
                {#each cliStatus.path_copies.filter((c) => !c.matches_bundled) as c (c.path)}
                  <code>{c.path}</code>{c.first ? ' (first on PATH)' : ''}{c.version ? ` v${c.version}` : ''}{' '}
                {/each}
                differs from the bundled CLI. Use Sync CLI, then restart running <code>apdt mcp</code> servers.
              {/if}
            </span>
          </div>
          <Button
            variant="secondary"
            size="sm"
            disabled={cliSyncBusy || !cliStatus.bundled_available}
            on:click={syncCliNow}
          >
            {cliSyncBusy ? 'Syncing…' : cliStatus.in_sync ? 'Re-sync CLI' : 'Sync CLI'}
          </Button>
        </div>
      {/if}

      {#if status?.discovery_file}
        <p class="ms-hint">
          Discovery beacon: <code>{status.discovery_file}</code> · HTTP Skill URL: <code>{liveEndpoint.replace(/\/mcp$/, '/skill/SKILL.md')}</code> · Origin check: localhost-only{status?.auth_required ? ' · LAN Bearer auth active' : ''} · Health: <code>/health</code>
        </p>
      {:else}
        <p class="ms-hint">
          Origin check: localhost-only{status?.auth_required ? ' · LAN Bearer auth active' : ''} · Health: <code>{liveEndpoint.replace(/\/mcp$/, '/health')}</code>
        </p>
      {/if}
    </div>

    <div class="ms-card">
      <div class="ms-row">
        <div>
          <h3>One-Click Local AI Client Setup</h3>
          <p class="ms-hint">Connect local AI tools directly to the exposed endpoint or CLI stdio without hand-editing JSON.</p>
        </div>
        <Button variant="ghost" size="xs" on:click={refreshServer}>Refresh Clients</Button>
      </div>
      <ul class="ms-list">
        {#each clients as c}
          <li>
            <div class="ms-client-info">
              <strong>{c.name}</strong>
              <small>{c.config_path}</small>
            </div>
            <div class="ms-btns">
              <Badge
                tone={c.status === 'connected_http'
                  ? 'accent'
                  : c.status === 'connected_stdio'
                    ? 'info'
                    : 'neutral'}
              >
                {c.status === 'connected_http'
                  ? 'Connected (HTTP)'
                  : c.status === 'connected_stdio'
                    ? 'Connected (stdio)'
                    : 'Not configured'}
              </Badge>
              {#if c.supports_http !== false}
                <Button variant="ghost" size="xs" on:click={() => configureClient(c.id, 'http')}>
                  Connect (HTTP)
                </Button>
              {/if}
              <Button variant="ghost" size="xs" on:click={() => configureClient(c.id, 'stdio')}>
                Connect (stdio)
              </Button>
              {#if c.status !== 'not_configured'}
                <Button variant="ghost" size="xs" on:click={() => configureClient(c.id, 'remove')}>
                  Remove
                </Button>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    </div>

    <div class="ms-card ms-two">
      <div class="ms-snip">
        <div class="ms-row">
          <strong>Streamable HTTP Config</strong>
          <Button variant="ghost" size="xs" on:click={() => copyText('http', httpSnippet)}>
            {copiedWhich === 'http' ? 'Copied' : 'Copy JSON'}
          </Button>
        </div>
        <pre>{httpSnippet}</pre>
      </div>
      <div class="ms-snip">
        <div class="ms-row">
          <strong>CLI Stdio Fallback</strong>
          <Button variant="ghost" size="xs" on:click={() => copyText('stdio', stdioSnippet)}>
            {copiedWhich === 'stdio' ? 'Copied' : 'Copy JSON'}
          </Button>
        </div>
        <pre>{stdioSnippet}</pre>
      </div>
    </div>

    <div class="ms-card">
      <div class="ms-row">
        <h3>Live Activity ({status?.request_count ?? 0} requests)</h3>
        <Button variant="ghost" size="xs" on:click={refreshServer}>Refresh</Button>
      </div>
      {#if !status?.recent_requests.length}
        <p class="ms-hint">No HTTP MCP requests received yet this session.</p>
      {:else}
        <ul class="ms-list">
          {#each status.recent_requests.slice(0, 12) as req}
            <li>
              <span>
                <code>{req.method}</code>
                {#if req.tool_name}<strong>{req.tool_name}</strong>{/if}
              </span>
              <span class="ms-btns">
                <Badge tone={req.ok ? 'accent' : 'danger'}>{req.ok ? 'OK' : 'Error'}</Badge>
                <small>{req.detail}</small>
              </span>
            </li>
          {/each}
        </ul>
      {/if}

      {#if status}
        <details class="ms-details">
          <summary>
            Exposed Capabilities ({status.tools.length} Tools · {status.resources.length} Resources · {status.prompts.length} Prompts)
          </summary>
          <ul class="ms-cap-list">
            {#each status.tools as t}
              <li><code>{t.name}</code> — <span>{t.description}</span></li>
            {/each}
          </ul>
        </details>
      {/if}
    </div>
  </div>
</section>

<style>
  .ms-stack { padding-top: 22px; display: grid; gap: 20px; max-width: 980px; }
  .ms-card {
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    border-radius: 12px;
    padding: 24px 26px;
    display: grid;
    gap: 20px;
  }
  .ms-card h3 { margin: 0; font-size: 12.5px; font-weight: 700; letter-spacing: 0.05em; text-transform: uppercase; color: var(--text-secondary); }
  .ms-row { display: flex; justify-content: space-between; align-items: center; gap: 14px; flex-wrap: wrap; }
  .ms-subbar { padding-top: 14px; border-top: 1px solid var(--border-subtle); }
  .ms-perm-copy { display: grid; gap: 3px; min-width: 0; }
  .ms-status-ident, .ms-btns { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .ms-url { font-size: 13px; font-weight: 600; padding: 4px 10px; border-radius: 7px; background: var(--bg-input); border: 1px solid var(--border); }
  .ms-fieldset { display: grid; gap: 16px; padding-top: 14px; border-top: 1px solid var(--border-subtle); }
  .ms-fieldset > legend {
    font-size: 11.5px;
    font-weight: 700;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-muted);
    margin-bottom: 10px;
    padding: 0;
  }
  .ms-field { display: grid; gap: 7px; align-content: start; }
  .ms-field label { font-size: 13px; font-weight: 600; color: var(--text); }
  .ms-port-field { max-width: 320px; }
  .ms-port-field input { height: var(--ctrl-h-md); padding: 0 13px; font-size: var(--ctrl-font-md); width: 100%; }
  .ms-switch-list { display: grid; gap: 10px; }
  .ms-switch-row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 16px;
    padding: 12px 14px;
    border-radius: 10px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-subtle);
  }
  .ms-switch-row strong { display: block; font-size: 13px; margin-bottom: 2px; }
  .ms-hint { margin: 0; font-size: 12.5px; color: var(--text-muted); line-height: 1.45; }
  .ms-err { margin: 0; font-size: 12.5px; color: var(--danger-text); }
  .ms-list { list-style: none; margin: 0; padding: 0; border-top: 1px solid var(--border-subtle); }
  .ms-list li { display: flex; justify-content: space-between; align-items: center; gap: 14px; flex-wrap: wrap; padding: 14px 0; border-bottom: 1px solid var(--border-subtle); font-size: 13px; }
  .ms-client-info { display: grid; gap: 3px; min-width: 0; flex: 1; }
  .ms-client-info small { font-size: 12px; color: var(--text-muted); overflow-wrap: anywhere; }
  .ms-two { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 20px; }
  .ms-snip { display: grid; gap: 10px; }
  .ms-snip pre { margin: 0; padding: 14px; border-radius: 9px; border: 1px solid var(--border); background: var(--bg-input); font-size: 12px; overflow: auto; line-height: 1.5; white-space: pre-wrap; }
  .ms-details summary { cursor: pointer; font-size: 13px; color: var(--text-secondary); }
  .ms-cap-list { margin: 12px 0 0; padding-left: 18px; display: grid; gap: 6px; font-size: 12px; color: var(--text-muted); }
  @media (max-width: 920px) {
    .ms-two { grid-template-columns: 1fr; }
  }
</style>
