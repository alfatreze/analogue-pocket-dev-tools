<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { Badge, Button, EmptyState, Tabs, ToggleSwitch } from '@ui';
  import { errorMessage } from './backend';
  import {
    githubAuthStatus,
    githubDevicePoll,
    githubDeviceStart,
    openExternalUrl,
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
    SkillOverviewDto,
    SkillSearchHit,
  } from './types';

  type TabId = 'browse' | 'learn' | 'sync';
  let tab: TabId = 'browse';

  let skillData: SkillOverviewDto | null = null;
  let skillQuery = '';
  let skillStatusFilter = 'all';
  let skillHits: SkillSearchHit[] | null = null;
  let selectedDocPath = 'SKILL.md';
  let docContent = '';
  let skillError = '';
  let skillNote = '';
  let skillBusy = false;
  let copiedWhich = '';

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
    await refreshSkill(true);
    ghAuth = await githubAuthStatus().catch(() => null);
  });

  onDestroy(() => {
    if (ghPollTimer) clearTimeout(ghPollTimer);
  });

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
</script>

<section class="page skill-page" aria-labelledby="skill-title">
  <header>
    <div>
      <p class="eyebrow">LIVING KNOWLEDGE BASE</p>
      <h1 id="skill-title">Skill &amp; KB</h1>
      <p class="lede">
        Browse and sync the auto-updating <code>analogue-pocket-dev</code> openFPGA reference, search evidence-graded KB entries, and open <code>/learn</code> Pull Requests.
      </p>
    </div>
  </header>

  <Tabs
    items={[
      { id: 'browse', label: 'Browse', icon: 'info', count: skillData?.overview.kb_count ?? null },
      { id: 'learn', label: 'Learn & Pull Requests', icon: 'plus', count: learnings.length || null },
      { id: 'sync', label: 'Sync', icon: 'refresh' },
    ]}
    value={tab}
    ariaLabel="Skill and knowledge base views"
    onChange={(id) => (tab = id as TabId)}
  />

  {#if tab === 'browse'}
    <div class="sk-stack">
      <div class="sk-card">
        <search>
          <form class="sk-search-row" on:submit|preventDefault={runSkillSearch}>
            <div class="sk-search-input">
              <label class="visually-hidden" for="kb-search-q">Search skill knowledge base</label>
              <input
                id="kb-search-q"
                type="search"
                autocorrect="off"
                autocapitalize="none"
                spellcheck={false}
                placeholder="Search KB entries, BRIDGE commands, save flush, timing, JSON limits…"
                bind:value={skillQuery}
                on:input={runSkillSearch}
              />
            </div>
            <div class="sk-search-filter">
              <label class="visually-hidden" for="kb-status-filter">Filter KB trust status</label>
              <select id="kb-status-filter" bind:value={skillStatusFilter} on:change={runSkillSearch}>
                <option value="all">All trust levels</option>
                {#each STATUS_OPTIONS as st}
                  <option value={st}>{st}</option>
                {/each}
              </select>
            </div>
          </form>
        </search>

        <div class="sk-skill-split">
          <nav class="sk-doc-list" aria-label="Skill documents and KB entries">
            {#each displayedDocs as doc (doc.path)}
              <button
                type="button"
                class="sk-doc-item"
                class:active={selectedDocPath === doc.path}
                aria-current={selectedDocPath === doc.path ? 'true' : undefined}
                on:click={() => openSkillDoc(doc.path)}
              >
                <div class="sk-doc-top">
                  <strong>{doc.kb ? doc.kb.id : doc.path.split('/').pop()}</strong>
                  {#if doc.kb}
                    <Badge tone={statusTone(doc.kb.status)}>{doc.kb.status}</Badge>
                  {/if}
                </div>
                <small>{doc.title}</small>
              </button>
            {/each}
          </nav>

          <div class="sk-doc-reader">
            <div class="sk-row sk-reader-head">
              <div>
                <strong>{selectedDocMeta?.title || selectedDocPath}</strong>
                <small class="sk-hint">{selectedDocPath}</small>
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
            <pre class="sk-md">{docContent}</pre>
          </div>
        </div>
      </div>
    </div>
  {:else if tab === 'learn'}
    <div class="sk-stack">
      <div class="sk-card">
        <div class="sk-row">
          <div>
            <h3>GitHub Account for Pull Requests</h3>
            <p class="sk-hint">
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
          <div class="sk-device" role="status">
            <span>Enter verification code on GitHub: <code>{deviceFlow.user_code}</code></span>
            <Button variant="ghost" size="xs" on:click={() => deviceFlow && openExternalUrl(deviceFlow.verification_uri)}>
              Open GitHub
            </Button>
          </div>
        {/if}
      </div>

      <form class="sk-card sk-form" aria-labelledby="learn-form-title" on:submit|preventDefault={saveLearn}>
        <div class="sk-row">
          <div>
            <h2 id="learn-form-title">{editId ? 'Edit Learning Draft' : 'Capture Pocket Learning (/learn)'}</h2>
            <p class="sk-hint">Document reproducible hardware observations before publishing a KB PR or saving privately.</p>
          </div>
          <div class="sk-btns">
            <Button variant={kind === 'new_entry' ? 'primary' : 'ghost'} size="sm" on:click={() => (kind = 'new_entry')}>
              New KB Entry
            </Button>
            <Button variant={kind === 'evidence_update' ? 'primary' : 'ghost'} size="sm" on:click={() => (kind = 'evidence_update')}>
              Update Existing KB
            </Button>
          </div>
        </div>

        <fieldset class="sk-fieldset">
          <legend>Entry Details</legend>

          {#if kind === 'evidence_update'}
            <div class="sk-cols-guard">
              <div class="sk-field">
                <label for="learn-kb-id">Target KB ID <span class="req" aria-hidden="true">*</span></label>
                <input
                  id="learn-kb-id"
                  name="target_kb_id"
                  required
                  autocorrect="off"
                  autocapitalize="none"
                  spellcheck={false}
                  bind:value={targetKbId}
                  placeholder="e.g. KB-260"
                />
              </div>
              <div class="sk-field">
                <label for="learn-title-guard">Title Contains Guard <span class="req" aria-hidden="true">*</span></label>
                <input
                  id="learn-title-guard"
                  name="title_contains"
                  required
                  bind:value={titleContains}
                  placeholder="Distinctive phrase from target KB title"
                  aria-describedby="learn-guard-hint"
                />
                <span id="learn-guard-hint" class="field-hint">Prevents appending evidence to the wrong KB ID.</span>
              </div>
            </div>
          {:else}
            <div class="sk-field">
              <label for="learn-title">Entry Title</label>
              <input
                id="learn-title"
                name="title"
                bind:value={title}
                placeholder="Concise empirical claim headline"
              />
            </div>
          {/if}

          <div class="sk-cols-2">
            <div class="sk-field">
              <label for="learn-status">Evidence Status</label>
              <select id="learn-status" name="status" bind:value={entryStatus}>
                {#each STATUS_OPTIONS as st}<option value={st}>{st}</option>{/each}
              </select>
            </div>
            <div class="sk-field">
              <label for="learn-confidence">Confidence</label>
              <select id="learn-confidence" name="confidence" bind:value={confidence}>
                <option value="low">low</option>
                <option value="medium">medium</option>
                <option value="high">high</option>
              </select>
            </div>
            <div class="sk-field">
              <label for="learn-tags">Tags <span class="sk-opt">Comma-separated</span></label>
              <input
                id="learn-tags"
                name="tags"
                autocorrect="off"
                autocapitalize="none"
                spellcheck={false}
                bind:value={tagsText}
                placeholder="bridge, sdram, timing"
              />
            </div>
            <div class="sk-field">
              <label for="learn-applies">Applies To <span class="sk-opt">Firmware / hardware</span></label>
              <input
                id="learn-applies"
                name="applies_to"
                bind:value={appliesTo}
                placeholder="Analogue Pocket OS 2.x, Cyclone V"
              />
            </div>
          </div>
        </fieldset>

        <fieldset class="sk-fieldset">
          <legend>Finding &amp; Verification</legend>

          {#if kind === 'new_entry'}
            <div class="sk-field">
              <label for="learn-claim">Claim</label>
              <textarea
                id="learn-claim"
                name="claim"
                rows="3"
                bind:value={claim}
                placeholder="Specific falsifiable finding (public-safe, no private project names)."
              ></textarea>
            </div>
          {/if}

          <div class="sk-field">
            <label for="learn-evidence">Evidence <span class="req" aria-hidden="true">*</span></label>
            <textarea
              id="learn-evidence"
              name="evidence"
              required
              rows="3"
              bind:value={evidence}
              placeholder="First-hand check run / hardware observation, test IDs, or verbatim RTL citation."
            ></textarea>
          </div>

          <div class="sk-cols-2">
            <div class="sk-field">
              <label for="learn-validate">How to Validate on Hardware</label>
              <textarea
                id="learn-validate"
                name="how_to_validate"
                rows="2"
                bind:value={howToValidate}
                placeholder="Minimal test steps on Pocket"
              ></textarea>
            </div>
            <div class="sk-field">
              <label for="learn-sources">Sources <span class="sk-opt">One per line</span></label>
              <textarea
                id="learn-sources"
                name="sources"
                rows="2"
                bind:value={sourcesText}
                placeholder="first-hand hardware test (2026-12-01)"
              ></textarea>
            </div>
          </div>

          <div class="sk-switch-row">
            <div>
              <strong>Keep private to this workspace (Local Only)</strong>
              <p class="sk-hint">Stores this learning locally without ever submitting a public Pull Request.</p>
            </div>
            <ToggleSwitch
              checked={localOnly}
              label="Keep private to this workspace"
              on:click={() => (localOnly = !localOnly)}
            />
          </div>
        </fieldset>

        {#if learnError}<p class="sk-err" role="alert">{learnError}</p>{/if}
        {#if learnNote}<p class="sk-ok" role="status">{learnNote}</p>{/if}

        <div class="sk-actions">
          <div class="sk-btns">
            <Button type="submit" variant="primary" size="sm" disabled={learnBusy}>
              {learnBusy ? 'Saving…' : 'Save to Learn Queue'}
            </Button>
            <Button variant="secondary" size="sm" on:click={previewLearn}>Preview Markdown</Button>
          </div>
          {#if editId}
            <Button variant="ghost" size="sm" on:click={resetLearnForm}>Cancel Edit</Button>
          {/if}
        </div>

        {#if preview}
          <div class="sk-preview">
            <strong>Target: <code>{preview.filename}</code></strong>
            {#if preview.duplicates.length}
              <p class="sk-hint">
                Related existing entries: {preview.duplicates.map((d) => d.id || d.path).join(', ')}
              </p>
            {/if}
            <pre class="sk-md">{preview.markdown}</pre>
          </div>
        {/if}
      </form>

      <div class="sk-card">
        <h3>Collected Learnings ({learnings.length})</h3>
        {#if !learnings.length}
          <EmptyState
            title="No pending learnings"
            description="Save findings here or ask any connected MCP agent to run pocket_skill_learn — drafts queue here for PR review."
          />
        {:else}
          <ul class="sk-list">
            {#each learnings as item (item.id)}
              <li>
                <div class="sk-learn-meta">
                  <div class="sk-btns">
                    <strong>{item.title || item.target_kb_id || item.id}</strong>
                    <Badge tone={statusTone(item.status)}>{item.status}</Badge>
                    {#if item.local_only}<Badge tone="warn">Local Only</Badge>{/if}
                    {#if item.created_by === 'mcp-agent'}<Badge tone="info">Agent</Badge>{/if}
                    {#if item.pr_url}
                      <button type="button" class="sk-link" on:click={() => item.pr_url && openExternalUrl(item.pr_url)}>
                        PR #{item.pr_number} ({item.assigned_kb_id})
                      </button>
                    {/if}
                  </div>
                  <small>{item.evidence}</small>
                </div>
                <div class="sk-btns">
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
  {:else}
    <div class="sk-stack">
      <div class="sk-card">
        <div class="sk-row">
          <div class="sk-summary">
            <div class="sk-btns">
              <strong><code>alfatreze/analogue-pocket-dev-skill</code></strong>
              {#if skillData}
                <Badge tone="accent">{skillData.overview.kb_count} KB entries</Badge>
              {/if}
            </div>
            <p class="sk-hint">
              {#if skillData}
                {skillData.overview.total_docs} docs ·
                source <code>{skillData.overview.sync.source}</code> ({skillData.overview.sync.commit_sha.slice(0, 8)})
                {#if skillData.overview.sync.commit_message} · {skillData.overview.sync.commit_message}{/if}
              {/if}
            </p>
          </div>
          <Button variant="primary" size="sm" disabled={skillBusy} on:click={checkUpdates}>
            {skillBusy ? 'Checking…' : 'Check for Updates'}
          </Button>
        </div>

        <div class="sk-switch-row">
          <div>
            <strong>Auto-update from GitHub</strong>
            <p class="sk-hint">Checks at launch and every 6 hours while the app runs. Your own entries, notes and downloaded docs in the skill folders are kept.</p>
          </div>
          <ToggleSwitch
            checked={skillData?.auto_update ?? true}
            label="Auto-update from GitHub"
            on:click={() => toggleSkillAutoUpdate(!(skillData?.auto_update ?? true))}
          />
        </div>

        {#if skillData}
          <div class="sk-meta-grid">
            <div class="sk-btns">
              <span class="sk-hint">Direct HTTP URL:</span>
              <code class="sk-code">{skillData.skill_url}</code>
              <Button variant="ghost" size="xs" on:click={() => skillData && copyText('skill-url', skillData.skill_url)}>
                {copiedWhich === 'skill-url' ? 'Copied' : 'Copy'}
              </Button>
            </div>
            <div class="sk-btns">
              <span class="sk-hint">Local AI Skill Folders:</span>
              {#each skillData.installed_targets as target}
                <Button
                  variant={target.installed ? 'primary' : 'ghost'}
                  size="xs"
                  on:click={() => syncSkillTarget(target.id, target.installed)}
                  title={target.installed ? `Installed in ${target.path}. Click to remove it; your own entries come back when you sync it again.` : target.path}
                >
                  {target.installed ? `${target.name} ✓` : `Sync ${target.name}`}
                </Button>
              {/each}
            </div>
          </div>
        {/if}

        {#if skillNote}<p class="sk-ok" role="status">{skillNote}</p>{/if}
        {#if skillError}<p class="sk-err" role="alert">{skillError}</p>{/if}
      </div>
    </div>
  {/if}
</section>

<style>
  .sk-stack { padding-top: 22px; display: grid; gap: 20px; max-width: 1080px; }
  .sk-card { display: grid; gap: 20px; }
  .sk-card + .sk-card { padding-top: 22px; border-top: 1px solid var(--border-subtle); }
  .sk-form { max-width: 960px; gap: 24px; }
  .sk-card h2 { margin: 0 0 4px; font-size: 16px; letter-spacing: -0.015em; }
  .sk-card h3 { margin: 0; font-size: 12.5px; font-weight: 700; letter-spacing: 0.05em; text-transform: uppercase; color: var(--text-secondary); }
  .sk-row { display: flex; justify-content: space-between; align-items: center; gap: 14px; flex-wrap: wrap; }
  .sk-summary { display: grid; gap: 4px; }
  .sk-btns { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .sk-hint { margin: 0; font-size: 12.5px; color: var(--text-muted); line-height: 1.45; }
  .sk-code { font-size: 12px; padding: 3px 8px; border-radius: 6px; background: var(--bg-input); border: 1px solid var(--border); }
  .sk-err { margin: 0; font-size: 12.5px; color: var(--danger-text); }
  .sk-ok { margin: 0; font-size: 12.5px; color: var(--accent-soft-text); }
  .sk-meta-grid { display: grid; gap: 12px; padding-top: 14px; border-top: 1px solid var(--border-subtle); }
  .sk-switch-row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 16px;
    padding: 4px 0;
  }
  .sk-switch-row strong { display: block; font-size: 13px; margin-bottom: 2px; }
  .sk-search-row { display: flex; gap: 12px; align-items: center; flex-wrap: wrap; }
  .sk-search-input { flex: 1; min-width: 240px; }
  .sk-search-input input, .sk-search-filter select { width: 100%; height: var(--ctrl-h-md); }
  .sk-search-filter { min-width: 190px; }
  .sk-skill-split { display: grid; grid-template-columns: 290px minmax(0, 1fr); gap: 22px; align-items: start; }
  .sk-doc-list { display: grid; gap: 3px; max-height: 540px; overflow-y: auto; padding-right: 12px; border-right: 1px solid var(--border-subtle); }
  .sk-doc-item { display: grid; gap: 4px; width: 100%; padding: 9px 11px; border: 0; border-radius: 8px; background: transparent; color: var(--text-secondary); font: inherit; text-align: left; cursor: pointer; }
  .sk-doc-item:hover { background: var(--bg-hover); color: var(--text); }
  .sk-doc-item.active { background: var(--accent-soft-bg); color: var(--accent-soft-text); }
  .sk-doc-top { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
  .sk-doc-item strong { font-size: 12.5px; }
  .sk-doc-item small { font-size: 11.5px; color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .sk-doc-reader { min-width: 0; display: grid; gap: 12px; }
  .sk-reader-head { padding-bottom: 10px; border-bottom: 1px solid var(--border-subtle); }
  .sk-reader-head small { display: block; margin-top: 2px; }
  .sk-md { margin: 0; padding: 14px; border-radius: 9px; border: 1px solid var(--border); background: var(--bg-input); font-size: 12px; overflow: auto; line-height: 1.55; white-space: pre-wrap; max-height: 500px; }
  .sk-fieldset { display: grid; gap: 18px; }
  .sk-fieldset > legend {
    font-size: 11.5px;
    font-weight: 700;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-muted);
    margin-bottom: 12px;
    padding: 0;
  }
  .sk-cols-2 { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 18px 20px; }
  .sk-cols-guard { display: grid; grid-template-columns: minmax(150px, 1fr) minmax(0, 2fr); gap: 18px 20px; }
  .sk-field { display: grid; gap: 7px; align-content: start; }
  .sk-field label { display: flex; align-items: center; gap: 6px; font-size: 13px; font-weight: 600; color: var(--text); }
  .sk-field input:not([type="checkbox"]), .sk-field select { height: var(--ctrl-h-md); padding: 0 13px; font-size: var(--ctrl-font-md); width: 100%; }
  .sk-field textarea { min-height: 96px; padding: 10px 13px; font-size: var(--ctrl-font-md); }
  .sk-opt {
    margin-left: auto;
    font-size: 11px;
    font-weight: 500;
    color: var(--text-faint);
  }
  .sk-actions {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    padding-top: 18px;
    border-top: 1px solid var(--border-subtle);
  }
  .sk-device { display: flex; align-items: center; gap: 10px; padding: 10px 14px; border-radius: 9px; border: 1px solid var(--border); background: var(--bg-subtle); font-size: 13px; }
  .sk-preview { display: grid; gap: 10px; padding-top: 8px; }
  .sk-list { list-style: none; margin: 0; padding: 0; border-top: 1px solid var(--border-subtle); }
  .sk-list li { display: flex; justify-content: space-between; align-items: center; gap: 14px; flex-wrap: wrap; padding: 14px 0; border-bottom: 1px solid var(--border-subtle); font-size: 13px; }
  .sk-learn-meta { display: grid; gap: 4px; min-width: 0; flex: 1; }
  .sk-learn-meta small { font-size: 12px; color: var(--text-muted); overflow-wrap: anywhere; }
  .sk-link { background: none; border: 0; padding: 0; color: var(--accent); text-decoration: underline; cursor: pointer; font: inherit; font-size: 12px; }
  @media (max-width: 920px) {
    .sk-cols-2, .sk-cols-guard, .sk-skill-split { grid-template-columns: 1fr; }
    .sk-doc-list { border-right: 0; border-bottom: 1px solid var(--border-subtle); padding-right: 0; padding-bottom: 12px; max-height: 220px; }
  }
</style>
