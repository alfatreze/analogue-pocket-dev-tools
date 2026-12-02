<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { Badge, Button, EmptyState, Icon, Tabs } from '@ui';
  import { errorMessage } from './backend';
  import {
    githubAuthStatus,
    githubDevicePoll,
    githubDeviceStart,
    hideToBackground,
    mcpClientConfigure,
    mcpClientsList,
    mcpServerSetAutostart,
    mcpServerStart,
    mcpServerStatus,
    mcpServerStop,
    openExternalUrl,
    openMacosFolderPermissions,
    skillCheckUpdate,
    skillLearningDelete,
    skillLearningPreview,
    skillLearningSave,
    skillLearningSubmitPr,
    skillLearningsList,
    skillOverview,
    skillReadDoc,
    skillSearch,
    skillSetAutoUpdate,
    skillSyncTarget,
  } from './tau-api';
  import type {
    DeviceFlowStart,
    GitHubAuthStatus,
    LearningDraft,
    LearningKind,
    LearningPreview,
    McpClientEntry,
    McpServerStatus,
    SkillOverviewDto,
    SkillSearchHit,
  } from './types';

  export let onStatusChange: (running: boolean) => void = () => {};
  export let runInBackground = true;
  export let onToggleBackground: (enabled: boolean) => void = () => {};

  type TabId = 'server' | 'skill' | 'learn';
  let tab: TabId = 'server';
  const TABS = [
    { id: 'server', label: 'Exposed MCP Server' },
    { id: 'skill', label: 'Skill & Knowledge Base' },
    { id: 'learn', label: 'Learn & Pull Requests' },
  ];

  // Exposed MCP state
  let status: McpServerStatus | null = null;
  let clients: McpClientEntry[] = [];
  let portInput = 41737;
  let exposeLan = false;
  let autoStart = true;
  let busy = false;
  let serverError = '';
  let copiedWhich = '';
  let pollTimer: ReturnType<typeof setInterval> | null = null;

  // Skill & KB browser state
  let skillData: SkillOverviewDto | null = null;
  let skillQuery = '';
  let skillStatusFilter = 'all';
  let skillHits: SkillSearchHit[] | null = null;
  let selectedDocPath = 'SKILL.md';
  let docContent = '';
  let skillError = '';
  let skillNote = '';
  let skillBusy = false;

  // /learn & PR state
  let learnings: LearningDraft[] = [];
  let ghAuth: GitHubAuthStatus | null = null;
  let deviceFlow: DeviceFlowStart | null = null;
  let ghPollTimer: ReturnType<typeof setTimeout> | null = null;
  let editId = '';
  let kind: LearningKind = 'new_entry';
  let targetKbId = '';
  let titleContains = '';
  let title = '';
  let entryStatus = 'community-reported';
  let confidence = 'low';
  let tagsText = '';
  let appliesTo = 'Analogue Pocket openFPGA';
  let claim = '';
  let evidence = '';
  let howToValidate = '';
  let sourcesText = '';
  let localOnly = false;
  let preview: LearningPreview | null = null;
  let learnBusy = false;
  let learnError = '';
  let learnNote = '';
  let submittingId = '';

  const STATUS_OPTIONS = [
    'community-reported',
    'docs-verified',
    'source-verified',
    'hardware-validated',
    'disputed',
    'refuted',
  ];

  function statusTone(s: string | null | undefined): 'accent' | 'info' | 'warn' | 'danger' | 'neutral' {
    switch (s) {
      case 'hardware-validated':
        return 'accent';
      case 'source-verified':
      case 'docs-verified':
        return 'info';
      case 'disputed':
        return 'warn';
      case 'refuted':
        return 'danger';
      default:
        return 'neutral';
    }
  }

  onMount(async () => {
    await refreshServer();
    await refreshSkill(true);
    ghAuth = await githubAuthStatus().catch(() => null);
    pollTimer = setInterval(() => {
      if (tab === 'server' && status?.running) {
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
    if (ghPollTimer) clearTimeout(ghPollTimer);
  });

  async function refreshServer() {
    try {
      const [s, c] = await Promise.all([mcpServerStatus(), mcpClientsList()]);
      status = s;
      clients = c;
      portInput = s.port || 41737;
      exposeLan = s.expose_lan;
      autoStart = s.auto_start;
      onStatusChange(s.running);
    } catch (e) {
      serverError = errorMessage(e);
    }
  }

  async function toggleServer() {
    busy = true;
    serverError = '';
    try {
      status = status?.running
        ? await mcpServerStop()
        : await mcpServerStart(Number(portInput) || 41737, exposeLan, autoStart);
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
      status = await mcpServerStart(Number(portInput) || 41737, exposeLan, autoStart);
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

  async function refreshSkill(loadInitialDoc = false) {
    skillError = '';
    try {
      const data = await skillOverview();
      skillData = data;
      learnings = data.learnings;
      if (loadInitialDoc) {
        await openSkillDoc(selectedDocPath || 'SKILL.md');
      }
    } catch (e) {
      skillError = errorMessage(e);
    }
  }

  async function openSkillDoc(target: string) {
    skillError = '';
    try {
      const res = await skillReadDoc(target);
      selectedDocPath = res.path;
      docContent = res.content;
    } catch (e) {
      skillError = errorMessage(e);
    }
  }

  async function runSkillSearch() {
    if (!skillQuery.trim() && skillStatusFilter === 'all') {
      skillHits = null;
      return;
    }
    try {
      skillHits = await skillSearch(skillQuery.trim(), skillStatusFilter === 'all' ? null : skillStatusFilter);
    } catch (e) {
      skillError = errorMessage(e);
    }
  }

  async function checkUpdates() {
    skillBusy = true;
    skillError = '';
    skillNote = '';
    try {
      const res = await skillCheckUpdate(false);
      skillData = res.overview;
      learnings = res.overview.learnings;
      skillNote = res.updated
        ? `Updated to commit ${res.commit_sha.slice(0, 8)}${res.commit_message ? ` — ${res.commit_message}` : ''}`
        : `Already up to date (${res.commit_sha.slice(0, 8)}).`;
      await openSkillDoc(selectedDocPath);
    } catch (e) {
      skillError = errorMessage(e);
    } finally {
      skillBusy = false;
    }
  }

  async function toggleSkillAutoUpdate(enabled: boolean) {
    try {
      skillData = await skillSetAutoUpdate(enabled);
    } catch (e) {
      skillError = errorMessage(e);
    }
  }

  async function syncSkillTarget(id: string, remove: boolean) {
    skillError = '';
    try {
      const next = await skillSyncTarget(id, remove);
      if (skillData) {
        skillData = { ...skillData, installed_targets: next };
      }
    } catch (e) {
      skillError = errorMessage(e);
    }
  }

  function jumpToLearnUpdate(kbId: string, kbTitle: string) {
    editId = '';
    kind = 'evidence_update';
    targetKbId = kbId;
    titleContains = kbTitle.split(/\s+/).slice(0, 3).join(' ');
    title = kbTitle;
    entryStatus = 'hardware-validated';
    confidence = 'high';
    claim = '';
    evidence = '';
    howToValidate = '';
    sourcesText = '';
    localOnly = false;
    preview = null;
    tab = 'learn';
  }

  function currentDraftPayload(): LearningDraft {
    return {
      id: editId,
      kind,
      target_kb_id: kind === 'evidence_update' ? targetKbId.trim() || null : null,
      title_contains: kind === 'evidence_update' ? titleContains.trim() || null : null,
      title: title.trim(),
      status: entryStatus,
      confidence,
      tags: tagsText
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean),
      applies_to: appliesTo.trim(),
      claim: claim.trim(),
      evidence: evidence.trim(),
      how_to_validate: howToValidate.trim(),
      sources: sourcesText
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean),
      created_at: 0,
      created_by: 'user',
      pr_url: null,
      pr_number: null,
      assigned_kb_id: null,
      local_only: localOnly,
    };
  }

  function loadDraftIntoForm(d: LearningDraft) {
    editId = d.id;
    kind = d.kind;
    targetKbId = d.target_kb_id ?? '';
    titleContains = d.title_contains ?? '';
    title = d.title;
    entryStatus = d.status || 'community-reported';
    confidence = d.confidence || 'low';
    tagsText = d.tags.join(', ');
    appliesTo = d.applies_to || 'Analogue Pocket openFPGA';
    claim = d.claim;
    evidence = d.evidence;
    howToValidate = d.how_to_validate;
    sourcesText = d.sources.join('\n');
    localOnly = Boolean(d.local_only);
    preview = null;
    learnNote = '';
    learnError = '';
  }

  function resetLearnForm() {
    editId = '';
    kind = 'new_entry';
    targetKbId = '';
    titleContains = '';
    title = '';
    entryStatus = 'community-reported';
    confidence = 'low';
    tagsText = '';
    appliesTo = 'Analogue Pocket openFPGA';
    claim = '';
    evidence = '';
    howToValidate = '';
    sourcesText = '';
    localOnly = false;
    preview = null;
  }

  async function previewLearn() {
    learnError = '';
    try {
      preview = await skillLearningPreview(currentDraftPayload());
    } catch (e) {
      learnError = errorMessage(e);
    }
  }

  async function saveLearn() {
    learnBusy = true;
    learnError = '';
    learnNote = '';
    try {
      const saved = await skillLearningSave(currentDraftPayload());
      learnings = await skillLearningsList();
      if (skillData) skillData = { ...skillData, learnings };
      learnNote = `Saved draft "${saved.title || saved.target_kb_id}" to queue.`;
      resetLearnForm();
    } catch (e) {
      learnError = errorMessage(e);
    } finally {
      learnBusy = false;
    }
  }

  async function deleteLearn(id: string) {
    learnError = '';
    try {
      learnings = await skillLearningDelete(id);
      if (skillData) skillData = { ...skillData, learnings };
      if (editId === id) resetLearnForm();
    } catch (e) {
      learnError = errorMessage(e);
    }
  }

  async function submitLearnPr(id: string) {
    submittingId = id;
    learnError = '';
    learnNote = '';
    try {
      const res = await skillLearningSubmitPr(id);
      learnings = await skillLearningsList();
      if (skillData) skillData = { ...skillData, learnings };
      learnNote = `Opened Pull Request #${res.pr_number} (${res.kb_id}) against analogue-pocket-dev-skill.`;
    } catch (e) {
      learnError = errorMessage(e);
    } finally {
      submittingId = '';
    }
  }

  async function quickOauthSignIn() {
    learnError = '';
    try {
      const start = await githubDeviceStart(null);
      deviceFlow = start;
      await openExternalUrl(start.verification_uri).catch(() => {});
      const poll = async (waitSecs: number) => {
        if (!deviceFlow) return;
        ghPollTimer = setTimeout(async () => {
          if (!deviceFlow) return;
          try {
            const res = await githubDevicePoll(deviceFlow.device_code, waitSecs, deviceFlow.client_id_used);
            if (res.status === 'authorized' && res.auth) {
              ghAuth = res.auth;
              deviceFlow = null;
              return;
            }
            void poll(Math.max(1, res.interval || waitSecs));
          } catch (e) {
            learnError = errorMessage(e);
            deviceFlow = null;
          }
        }, Math.max(500, waitSecs * 1000));
      };
      void poll(Math.max(1, start.interval || 5));
    } catch (e) {
      learnError = errorMessage(e);
    }
  }

  $: displayedDocs = skillHits
    ? skillHits.map((h) => ({
        path: h.path,
        title: h.title,
        kind: h.kind,
        kb: h.id
          ? {
              id: h.id,
              path: h.path,
              title: h.title,
              status: h.status ?? 'community-reported',
              confidence: h.confidence ?? 'low',
              first_seen: '',
              last_verified: '',
              tags: h.tags,
              applies_to: '',
            }
          : null,
      }))
    : (skillData?.overview.docs ?? []);

  $: selectedDocMeta = skillData?.overview.docs.find((d) => d.path === selectedDocPath) ?? null;
  $: liveEndpoint = status?.url || `http://127.0.0.1:${portInput}/mcp`;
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
    status?.running && (Number(portInput) !== status.port || exposeLan !== status.expose_lan),
  );
</script>

<section class="page mcp" aria-labelledby="mcp-title">
  <header>
    <div>
      <p class="eyebrow">AGENT PROTOCOL &amp; LIVING KNOWLEDGE BASE</p>
      <h1 id="mcp-title">MCP &amp; Skill</h1>
      <p class="lede">
        Run the exposed local HTTP MCP server for AI agents, serve the auto-updating
        <code>analogue-pocket-dev</code> skill &amp; KB, and capture new Pocket findings via <code>/learn</code> PRs.
      </p>
    </div>
  </header>

  <Tabs
    items={[
      { id: 'server', label: 'Exposed MCP Server', icon: 'cpu', dot: Boolean(status?.running) },
      { id: 'skill', label: 'Skill & Knowledge Base', icon: 'info', count: skillData?.overview.kb_count ?? null },
      { id: 'learn', label: 'Learn & Pull Requests', icon: 'plus', count: learnings.length || null },
    ]}
    value={tab}
    ariaLabel="MCP and skill tools"
    onChange={(id) => (tab = id as TabId)}
  />

  {#if tab === 'server'}
    <div class="ms-panel">
      <div class="ms-sec">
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

        <div class="ms-opts">
          <label class="ms-port">
            <span>Listen Port</span>
            <input type="number" min="1024" max="65535" bind:value={portInput} />
          </label>
          <label class="ms-chk">
            <input
              type="checkbox"
              checked={autoStart}
              on:change={(e) => toggleAutostart((e.currentTarget as HTMLInputElement).checked)}
            />
            <span>Auto-start exposed MCP server when app opens</span>
          </label>
          <label class="ms-chk">
            <input
              type="checkbox"
              checked={runInBackground}
              on:change={(e) => onToggleBackground((e.currentTarget as HTMLInputElement).checked)}
            />
            <span>Keep running in background (menu bar / tray icon)</span>
          </label>
          <label class="ms-chk">
            <input type="checkbox" bind:checked={exposeLan} />
            <span>Expose on local network (<code>0.0.0.0</code> — only enable on trusted LANs)</span>
          </label>
        </div>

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
            <Button variant="secondary" size="xs" on:click={openFolderPermissions}>
              <Icon name="gear" size={13} />
              Open Files &amp; Folders Settings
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

      <div class="ms-sec">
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

      <div class="ms-sec ms-two">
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

      <div class="ms-sec">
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
      </div>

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
  {:else if tab === 'skill'}
    <div class="ms-panel">
      <div class="ms-sec">
        <div class="ms-row">
          <div>
            <strong><code>alfatreze/analogue-pocket-dev-skill</code></strong>
            <p class="ms-hint">
              {#if skillData}
                {skillData.overview.total_docs} docs ({skillData.overview.kb_count} KB entries) ·
                source <code>{skillData.overview.sync.source}</code> ({skillData.overview.sync.commit_sha.slice(0, 8)})
                {#if skillData.overview.sync.commit_message} · {skillData.overview.sync.commit_message}{/if}
              {/if}
            </p>
          </div>
          <div class="ms-btns">
            <label class="ms-chk">
              <input
                type="checkbox"
                checked={skillData?.auto_update ?? true}
                on:change={(e) => toggleSkillAutoUpdate((e.currentTarget as HTMLInputElement).checked)}
              />
              <span>Auto-update from GitHub</span>
            </label>
            <Button variant="primary" size="sm" disabled={skillBusy} on:click={checkUpdates}>
              {skillBusy ? 'Checking…' : 'Check for Updates'}
            </Button>
          </div>
        </div>

        {#if skillData}
          <div class="ms-row ms-subbar">
            <div class="ms-btns">
              <span class="ms-hint">Direct HTTP URL:</span>
              <code>{skillData.skill_url}</code>
              <Button variant="ghost" size="xs" on:click={() => skillData && copyText('skill-url', skillData.skill_url)}>
                {copiedWhich === 'skill-url' ? 'Copied' : 'Copy'}
              </Button>
            </div>
            <div class="ms-btns">
              <span class="ms-hint">Local AI Skill Folders:</span>
              {#each skillData.installed_targets as target}
                <Button
                  variant={target.installed ? 'primary' : 'ghost'}
                  size="xs"
                  on:click={() => syncSkillTarget(target.id, target.installed)}
                  title={target.path}
                >
                  {target.installed ? `${target.name} ✓` : `Sync ${target.name}`}
                </Button>
              {/each}
            </div>
          </div>
        {/if}

        {#if skillNote}<p class="ms-ok" role="status">{skillNote}</p>{/if}
        {#if skillError}<p class="ms-err" role="alert">{skillError}</p>{/if}
      </div>

      <div class="ms-sec">
        <div class="ms-row">
          <input
            class="ms-grow"
            autocorrect="off"
            autocapitalize="none"
            spellcheck={false}
            placeholder="Search KB entries, BRIDGE commands, save flush, timing, JSON limits…"
            aria-label="Search skill knowledge base"
            bind:value={skillQuery}
            on:input={runSkillSearch}
          />
          <select aria-label="Filter KB trust status" bind:value={skillStatusFilter} on:change={runSkillSearch}>
            <option value="all">All trust levels</option>
            {#each STATUS_OPTIONS as st}
              <option value={st}>{st}</option>
            {/each}
          </select>
        </div>

        <div class="ms-skill-split">
          <nav class="ms-doc-list" aria-label="Skill documents and KB entries">
            {#each displayedDocs as doc (doc.path)}
              <button
                type="button"
                class="ms-doc-item"
                class:active={selectedDocPath === doc.path}
                aria-current={selectedDocPath === doc.path ? 'true' : undefined}
                on:click={() => openSkillDoc(doc.path)}
              >
                <div class="ms-doc-top">
                  <strong>{doc.kb ? doc.kb.id : doc.path.split('/').pop()}</strong>
                  {#if doc.kb}
                    <Badge tone={statusTone(doc.kb.status)}>{doc.kb.status}</Badge>
                  {/if}
                </div>
                <small>{doc.title}</small>
              </button>
            {/each}
          </nav>

          <div class="ms-doc-reader">
            <div class="ms-row ms-reader-head">
              <div>
                <strong>{selectedDocMeta?.title || selectedDocPath}</strong>
                <small class="ms-hint">{selectedDocPath}</small>
              </div>
              {#if selectedDocMeta?.kb}
                <Button
                  variant="ghost"
                  size="xs"
                  on:click={() => selectedDocMeta?.kb && jumpToLearnUpdate(selectedDocMeta.kb.id, selectedDocMeta.kb.title)}
                >
                  Add Evidence / Promote (/learn)
                </Button>
              {/if}
            </div>
            <pre class="ms-md">{docContent}</pre>
          </div>
        </div>
      </div>
    </div>
  {:else}
    <div class="ms-panel">
      <div class="ms-sec">
        <div class="ms-row">
          <div>
            <h3>GitHub Account for Pull Requests</h3>
            <p class="ms-hint">
              {#if ghAuth?.connected}
                Linked as <strong>@{ghAuth.login}</strong> — PRs target <code>alfatreze/analogue-pocket-dev-skill</code> directly (or via auto-fork).
              {:else}
                Sign in with GitHub OAuth to open Knowledge Base Pull Requests with one click.
              {/if}
            </p>
          </div>
          {#if !ghAuth?.connected}
            <Button variant="primary" size="sm" on:click={quickOauthSignIn}>
              Sign in with GitHub (OAuth)
            </Button>
          {/if}
        </div>
        {#if deviceFlow}
          <div class="ms-device" role="status">
            <span>Enter verification code on GitHub: <code>{deviceFlow.user_code}</code></span>
            <Button variant="ghost" size="xs" on:click={() => deviceFlow && openExternalUrl(deviceFlow.verification_uri)}>
              Open GitHub
            </Button>
          </div>
        {/if}
      </div>

      <div class="ms-sec">
        <div class="ms-row">
          <h3>{editId ? 'Edit Learning Draft' : 'Capture Pocket Learning (/learn)'}</h3>
          <div class="ms-btns">
            <Button variant={kind === 'new_entry' ? 'primary' : 'ghost'} size="xs" on:click={() => (kind = 'new_entry')}>
              New KB Entry
            </Button>
            <Button variant={kind === 'evidence_update' ? 'primary' : 'ghost'} size="xs" on:click={() => (kind = 'evidence_update')}>
              Update Existing KB
            </Button>
          </div>
        </div>

        <div class="ms-cols-2">
          {#if kind === 'evidence_update'}
            <label class="ms-field">
              <span>Target KB ID</span>
              <input autocorrect="off" autocapitalize="none" spellcheck={false} bind:value={targetKbId} placeholder="e.g. KB-260" />
            </label>
            <label class="ms-field">
              <span>Title Contains Guard</span>
              <input bind:value={titleContains} placeholder="Distinctive phrase from target KB title" />
            </label>
          {:else}
            <label class="ms-field">
              <span>Entry Title</span>
              <input bind:value={title} placeholder="Concise empirical claim headline" />
            </label>
          {/if}
          <div class="ms-cols-2">
            <label class="ms-field">
              <span>Evidence Status</span>
              <select bind:value={entryStatus}>
                {#each STATUS_OPTIONS as st}<option value={st}>{st}</option>{/each}
              </select>
            </label>
            <label class="ms-field">
              <span>Confidence</span>
              <select bind:value={confidence}>
                <option value="low">low</option>
                <option value="medium">medium</option>
                <option value="high">high</option>
              </select>
            </label>
          </div>
          <label class="ms-field">
            <span>Tags (comma-separated)</span>
            <input autocorrect="off" autocapitalize="none" spellcheck={false} bind:value={tagsText} placeholder="bridge, sdram, timing" />
          </label>
          <label class="ms-field">
            <span>Applies To (firmware / hardware scope)</span>
            <input bind:value={appliesTo} placeholder="Analogue Pocket OS 2.x, Cyclone V" />
          </label>
        </div>

        {#if kind === 'new_entry'}
          <label class="ms-field">
            <span>Claim</span>
            <textarea rows="3" bind:value={claim} placeholder="Specific falsifiable finding (public-safe, no private project names)."></textarea>
          </label>
        {/if}

        <label class="ms-field">
          <span>Evidence (observed test IDs, screenshot/TPG reports, or RTL citations)</span>
          <textarea rows="3" bind:value={evidence} placeholder="First-hand check run / hardware observation or verbatim source reference."></textarea>
        </label>

        <div class="ms-cols-2">
          <label class="ms-field">
            <span>How to Validate on Hardware</span>
            <textarea rows="2" bind:value={howToValidate} placeholder="Minimal test steps on Pocket"></textarea>
          </label>
          <label class="ms-field">
            <span>Sources (one per line)</span>
            <textarea rows="2" bind:value={sourcesText} placeholder="first-hand hardware test (2026-12-01)"></textarea>
          </label>
        </div>

        <label class="ms-chk">
          <input type="checkbox" bind:checked={localOnly} />
          <span>Local only (project-private note — never submitted as a PR)</span>
        </label>

        <div class="ms-btns">
          <Button variant="ghost" size="sm" on:click={previewLearn}>Preview Markdown</Button>
          <Button variant="primary" size="sm" disabled={learnBusy} on:click={saveLearn}>
            Save to Learn Queue
          </Button>
          {#if editId}
            <Button variant="ghost" size="sm" on:click={resetLearnForm}>Cancel Edit</Button>
          {/if}
        </div>

        {#if learnError}<p class="ms-err" role="alert">{learnError}</p>{/if}
        {#if learnNote}<p class="ms-ok" role="status">{learnNote}</p>{/if}

        {#if preview}
          <div class="ms-preview">
            <strong>Target: <code>{preview.filename}</code></strong>
            {#if preview.duplicates.length}
              <p class="ms-hint">
                Related existing entries: {preview.duplicates.map((d) => d.id || d.path).join(', ')}
              </p>
            {/if}
            <pre class="ms-md">{preview.markdown}</pre>
          </div>
        {/if}
      </div>

      <div class="ms-sec">
        <h3>Collected Learnings ({learnings.length})</h3>
        {#if !learnings.length}
          <EmptyState
            title="No pending learnings"
            description="Save findings here or ask any connected MCP agent to run pocket_skill_learn — drafts queue here for PR review."
          />
        {:else}
          <ul class="ms-list">
            {#each learnings as item (item.id)}
              <li class="ms-learn-row">
                <div class="ms-learn-meta">
                  <div class="ms-btns">
                    <strong>{item.title || item.target_kb_id || item.id}</strong>
                    <Badge tone={statusTone(item.status)}>{item.status}</Badge>
                    {#if item.local_only}<Badge tone="warn">Local Only</Badge>{/if}
                    {#if item.created_by === 'mcp-agent'}<Badge tone="info">Agent</Badge>{/if}
                    {#if item.pr_url}
                      <button class="ms-link" on:click={() => item.pr_url && openExternalUrl(item.pr_url)}>
                        PR #{item.pr_number} ({item.assigned_kb_id})
                      </button>
                    {/if}
                  </div>
                  <small>{item.evidence}</small>
                </div>
                <div class="ms-btns">
                  <Button variant="ghost" size="xs" on:click={() => loadDraftIntoForm(item)}>Edit</Button>
                  <Button variant="ghost" size="xs" on:click={() => deleteLearn(item.id)}>Delete</Button>
                  {#if !item.pr_url && !item.local_only}
                    <Button
                      variant="primary"
                      size="xs"
                      disabled={submittingId === item.id}
                      on:click={() => submitLearnPr(item.id)}
                    >
                      {submittingId === item.id ? 'Creating PR…' : 'Open Pull Request'}
                    </Button>
                  {/if}
                </div>
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    </div>
  {/if}
</section>

<style>
  .ms-panel{padding-top:20px;display:grid;gap:22px}
  .ms-sec{display:grid;gap:14px;padding-top:18px;border-top:1px solid var(--border-subtle)}
  .ms-sec:first-child{padding-top:0;border-top:0}
  .ms-sec h3{margin:0;font-size:13px;font-weight:700;letter-spacing:.04em;text-transform:uppercase;color:var(--text-secondary)}
  .ms-row{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap}
  .ms-subbar{padding-top:6px;border-top:1px solid var(--border-subtle)}
  .ms-perm-copy{display:grid;gap:2px;min-width:0}
  .ms-status-ident,.ms-btns{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
  .ms-url{font-size:13px;font-weight:600;padding:3px 8px;border-radius:6px;background:var(--bg-input);border:1px solid var(--border)}
  .ms-opts{display:flex;gap:18px;flex-wrap:wrap;align-items:center}
  .ms-port{display:inline-flex;align-items:center;gap:8px;font-size:12.5px;color:var(--text-secondary)}
  .ms-port input{width:94px}
  .ms-chk{display:inline-flex;align-items:center;gap:6px;font-size:12.5px;color:var(--text-secondary);cursor:pointer}
  .ms-hint{margin:0;font-size:12px;color:var(--text-muted)}
  .ms-err{margin:0;font-size:12.5px;color:var(--danger-text)}
  .ms-ok{margin:0;font-size:12.5px;color:var(--accent-soft-text)}
  .ms-grow{flex:1;min-width:220px}
  .ms-list{list-style:none;margin:0;padding:0;border-top:1px solid var(--border-subtle)}
  .ms-list li{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap;padding:10px 0;border-bottom:1px solid var(--border-subtle);font-size:13px}
  .ms-client-info,.ms-learn-meta{display:grid;gap:2px;min-width:0;flex:1}
  .ms-client-info small,.ms-learn-meta small{font-size:11.5px;color:var(--text-muted);overflow-wrap:anywhere}
  .ms-two{grid-template-columns:repeat(2,minmax(0,1fr));gap:18px}
  .ms-snip{display:grid;gap:8px}
  .ms-snip pre,.ms-md{margin:0;padding:12px;border-radius:8px;border:1px solid var(--border);background:var(--bg-input);font-size:11.5px;overflow:auto;line-height:1.5;white-space:pre-wrap}
  .ms-md{max-height:500px}
  .ms-details summary{cursor:pointer;font-size:12.5px;color:var(--text-secondary)}
  .ms-cap-list{margin:10px 0 0;padding-left:18px;display:grid;gap:5px;font-size:12px;color:var(--text-muted)}
  .ms-skill-split{display:grid;grid-template-columns:280px minmax(0,1fr);gap:20px;align-items:start}
  .ms-doc-list{display:grid;gap:2px;max-height:540px;overflow-y:auto;padding-right:10px;border-right:1px solid var(--border-subtle)}
  .ms-doc-item{display:grid;gap:3px;width:100%;padding:8px 10px;border:0;border-radius:7px;background:transparent;color:var(--text-secondary);font:inherit;text-align:left;cursor:pointer}
  .ms-doc-item:hover{background:var(--bg-hover);color:var(--text)}
  .ms-doc-item.active{background:var(--accent-soft-bg);color:var(--accent-soft-text)}
  .ms-doc-top{display:flex;align-items:center;justify-content:space-between;gap:6px}
  .ms-doc-item strong{font-size:12.5px}
  .ms-doc-item small{font-size:11.5px;color:var(--text-muted);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
  .ms-doc-reader{min-width:0;display:grid;gap:10px}
  .ms-reader-head{padding-bottom:8px;border-bottom:1px solid var(--border-subtle)}
  .ms-reader-head small{display:block}
  .ms-cols-2{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:14px 18px}
  .ms-field{display:grid;gap:5px;font-size:12.5px;font-weight:500;color:var(--text)}
  .ms-device{display:flex;align-items:center;gap:10px;padding:8px 12px;border-radius:8px;border:1px solid var(--border);background:var(--bg-subtle);font-size:12.5px}
  .ms-preview{display:grid;gap:8px;padding-top:8px}
  .ms-link{background:none;border:0;padding:0;color:var(--accent);text-decoration:underline;cursor:pointer;font:inherit;font-size:12px}
  @media(max-width:920px){
    .ms-two,.ms-cols-2,.ms-skill-split{grid-template-columns:1fr}
    .ms-doc-list{border-right:0;border-bottom:1px solid var(--border-subtle);padding-right:0;padding-bottom:12px;max-height:220px}
  }
</style>
