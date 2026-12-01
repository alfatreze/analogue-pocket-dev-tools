<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { open as pick, save as saveAs } from '@tauri-apps/plugin-dialog';
  import { Badge, Button, EmptyState, Icon, Tabs } from '@ui';
  import { errorMessage } from './backend';
  import { coresTreeStore } from './coresStore';
  import { disabledList } from './coreStateStore';
  import { plural, size } from './coresFormat';
  import LintFindings from './LintFindings.svelte';
  import {
    githubAuthStatus,
    githubConnectPat,
    githubDevicePoll,
    githubDeviceStart,
    githubDisconnect,
    githubSaveOauthClientId,
    githubSubmitOpenfpgaCore,
    githubVerifySubmissionRepo,
    openExternalUrl,
    openfpgaPrefilledUrl,
    pkgEditorOpen,
    pkgEditorPreviewBanner,
    pkgEditorPreviewIcon,
    pkgEditorSaveZip,
  } from './tau-api';
  import type {
    DeviceFlowStart,
    Fit,
    FormattedSubmission,
    GitHubAuthStatus,
    PackageDocument,
    PackageSaveResult,
    RepoVerifyResult,
    SubmissionResult,
    TemplateSource,
  } from './types';

  export let card = '';

  let sourceKind: 'zip' | 'folder' | 'card' = 'zip';
  let sourcePath = '';
  let cardCoreId = '';
  let activeSource: TemplateSource | null = null;
  let doc: PackageDocument | null = null;
  let loadError = '';
  let busy = false;

  let tab: 'metadata' | 'hardware' | 'artwork' | 'json' | 'submit' = 'metadata';
  const TABS = [
    { id: 'metadata', label: 'Metadata & Platform' },
    { id: 'hardware', label: 'Hardware' },
    { id: 'artwork', label: 'Artwork' },
    { id: 'json', label: 'Advanced JSON & Files' },
    { id: 'submit', label: 'Submit to openFPGA Library' },
  ];

  const FITS: { id: Fit; label: string }[] = [
    { id: 'contain', label: 'Contain' },
    { id: 'cover', label: 'Cover' },
    { id: 'stretch', label: 'Stretch' },
  ];

  // Save state
  let saveResult: PackageSaveResult | null = null;
  let saveError = '';

  // Submission & GitHub linking state
  let ghAuth: GitHubAuthStatus = {
    connected: false,
    method: 'none',
    login: '',
    name: '',
    avatar_url: '',
    gh_cli_available: false,
    oauth_configured: false,
    oauth_source: 'none',
    oauth_client_id_hint: '',
  };
  let patInput = '';
  let clientIdInput = '';
  let showOauthSetup = false;
  let deviceFlow: DeviceFlowStart | null = null;
  let pollTimer: ReturnType<typeof setTimeout> | null = null;
  let countdownTimer: ReturnType<typeof setInterval> | null = null;
  let flowRemainingSecs = 0;
  let currentIntervalSecs = 5;
  let codeCopied = false;
  let authBusy = false;
  let authError = '';

  let subRepo = '';
  let subTitle = '';
  let subFilter = '';
  let subContentPath = '';
  let formatted: FormattedSubmission | null = null;
  let verifyResult: RepoVerifyResult | null = null;
  let submitResult: SubmissionResult | null = null;
  let submitError = '';
  let submitBusy = false;

  $: installedCores = [
    ...$coresTreeStore.flatMap((n) => n.cores.map((c) => ({ id: c.id, label: `${c.shortname} (${c.id})` }))),
    ...$disabledList.map((d) => ({ id: d.id, label: `${d.shortname || d.id} (${d.id}, disabled)` })),
  ];

  onMount(async () => {
    try {
      ghAuth = await githubAuthStatus();
    } catch {
      /* offline / unlinked */
    }
  });

  function clearDeviceTimers() {
    if (pollTimer) clearTimeout(pollTimer);
    if (countdownTimer) clearInterval(countdownTimer);
    pollTimer = null;
    countdownTimer = null;
  }

  onDestroy(() => {
    clearDeviceTimers();
  });

  async function pickSource(folder: boolean) {
    const r = await pick(
      folder
        ? { directory: true, title: 'Choose unpacked core folder' }
        : { multiple: false, title: 'Choose core package zip', filters: [{ name: 'Core zip', extensions: ['zip'] }] },
    );
    if (typeof r === 'string') {
      sourceKind = folder ? 'folder' : 'zip';
      sourcePath = r;
      await openSelected();
    }
  }

  async function openSelected() {
    let src: TemplateSource | null = null;
    if (sourceKind === 'card') {
      if (!card || !cardCoreId) return;
      src = { kind: 'card', card, id: cardCoreId };
    } else if (sourcePath.trim()) {
      src = sourceKind === 'zip' ? { kind: 'zip', path: sourcePath.trim() } : { kind: 'folder', path: sourcePath.trim() };
    }
    if (!src) return;
    busy = true;
    loadError = '';
    saveResult = null;
    saveError = '';
    try {
      const opened = await pkgEditorOpen(src);
      activeSource = src;
      doc = opened;
      subRepo = opened.url || (opened.author && opened.shortname ? `${opened.author}/${opened.shortname}` : '');
      subTitle = opened.shortname || opened.source_core_id;
      await refreshFormatted();
    } catch (e) {
      loadError = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function pickIcon() {
    if (!doc) return;
    const r = await pick({
      multiple: false,
      title: 'Choose icon PNG or JPEG',
      filters: [{ name: 'Images', extensions: ['png', 'jpg', 'jpeg'] }],
    });
    if (typeof r !== 'string') return;
    doc.new_icon_path = r;
    await updateIconPreview();
  }

  async function updateIconPreview() {
    if (!doc || !doc.new_icon_path) return;
    try {
      const p = await pkgEditorPreviewIcon(doc.new_icon_path, doc.new_icon_fit);
      doc.icon_preview_data_url = p.preview_data_url;
      doc = doc;
    } catch (e) {
      saveError = errorMessage(e);
    }
  }

  async function pickBanner() {
    if (!doc) return;
    const r = await pick({
      multiple: false,
      title: 'Choose platform banner PNG or JPEG (521×165)',
      filters: [{ name: 'Images', extensions: ['png', 'jpg', 'jpeg'] }],
    });
    if (typeof r !== 'string') return;
    doc.new_banner_path = r;
    await updateBannerPreview();
  }

  async function updateBannerPreview() {
    if (!doc || !doc.new_banner_path) return;
    try {
      const p = await pkgEditorPreviewBanner(doc.new_banner_path, doc.new_banner_fit);
      doc.banner_preview_data_url = p.preview_data_url;
      doc = doc;
    } catch (e) {
      saveError = errorMessage(e);
    }
  }

  function addBitstream() {
    if (!doc) return;
    const nextId = doc.cores.length ? Math.max(...doc.cores.map((c) => c.id)) + 1 : 0;
    doc.cores = [...doc.cores, { name: `slot_${nextId}`, id: nextId, filename: 'bitstream.rbf_r' }];
  }

  function removeBitstream(index: number) {
    if (!doc) return;
    doc.cores = doc.cores.filter((_, i) => i !== index);
  }

  async function savePackage() {
    if (!doc || !activeSource) return;
    const defaultName = `${doc.author.trim() || 'author'}.${doc.shortname.trim() || 'core'}_${doc.version.trim() || '1.0.0'}.zip`;
    const out = await saveAs({
      title: 'Save edited Analogue Pocket package zip',
      defaultPath: defaultName,
      filters: [{ name: 'Core zip', extensions: ['zip'] }],
    });
    if (!out) return;
    busy = true;
    saveError = '';
    saveResult = null;
    try {
      doc.platform_ids = doc.platform.id.trim()
        ? [doc.platform.id.trim(), ...doc.platform_ids.filter((x) => x !== doc!.platform.id.trim())]
        : doc.platform_ids;
      saveResult = await pkgEditorSaveZip(activeSource, doc, out);
    } catch (e) {
      saveError = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function refreshFormatted() {
    if (!subRepo.trim()) {
      formatted = null;
      return;
    }
    try {
      formatted = await openfpgaPrefilledUrl({
        repository: subRepo.trim(),
        title: subTitle.trim(),
        asset_filter: subFilter.trim() || null,
        content_path: subContentPath.trim() || null,
      });
    } catch {
      formatted = null;
    }
  }

  async function connectPat() {
    if (!patInput.trim()) return;
    authBusy = true;
    authError = '';
    try {
      ghAuth = await githubConnectPat(patInput.trim());
      patInput = '';
    } catch (e) {
      authError = errorMessage(e);
    } finally {
      authBusy = false;
    }
  }

  async function disconnectGh() {
    authBusy = true;
    authError = '';
    try {
      ghAuth = await githubDisconnect();
    } catch (e) {
      authError = errorMessage(e);
    } finally {
      authBusy = false;
    }
  }

  function cancelDeviceFlow() {
    clearDeviceTimers();
    deviceFlow = null;
    flowRemainingSecs = 0;
  }

  function scheduleNextPoll(waitSecs: number) {
    if (!deviceFlow) return;
    if (pollTimer) clearTimeout(pollTimer);
    pollTimer = setTimeout(async () => {
      if (!deviceFlow) return;
      try {
        const res = await githubDevicePoll(
          deviceFlow.device_code,
          currentIntervalSecs,
          deviceFlow.client_id_used || clientIdInput.trim() || null,
        );
        if (res.status === 'authorized' && res.auth) {
          ghAuth = res.auth;
          cancelDeviceFlow();
          return;
        }
        currentIntervalSecs = Math.max(1, res.interval || currentIntervalSecs);
        scheduleNextPoll(currentIntervalSecs);
      } catch (e) {
        authError = errorMessage(e);
        cancelDeviceFlow();
      }
    }, Math.max(500, waitSecs * 1000));
  }

  async function beginOauthFlow(explicitClientId?: string | null) {
    if (!explicitClientId && !clientIdInput.trim() && !ghAuth.oauth_configured) {
      showOauthSetup = true;
      return;
    }
    authBusy = true;
    authError = '';
    try {
      const started = await githubDeviceStart(explicitClientId ?? (clientIdInput.trim() || null));
      deviceFlow = started;
      showOauthSetup = false;
      currentIntervalSecs = Math.max(1, started.interval || 5);
      flowRemainingSecs = started.expires_in || 900;
      await openExternalUrl(started.verification_uri).catch(() => {});
      clearDeviceTimers();
      countdownTimer = setInterval(() => {
        if (flowRemainingSecs > 0) {
          flowRemainingSecs -= 1;
        } else {
          authError = 'Device code expired before GitHub authorization completed.';
          cancelDeviceFlow();
        }
      }, 1000);
      scheduleNextPoll(currentIntervalSecs);
    } catch (e) {
      authError = errorMessage(e);
    } finally {
      authBusy = false;
    }
  }

  async function saveClientIdAndStart() {
    if (!clientIdInput.trim()) return;
    authBusy = true;
    authError = '';
    try {
      ghAuth = await githubSaveOauthClientId(clientIdInput.trim());
      await beginOauthFlow(clientIdInput.trim());
    } catch (e) {
      authError = errorMessage(e);
    } finally {
      authBusy = false;
    }
  }

  async function copyUserCode() {
    if (!deviceFlow) return;
    await navigator.clipboard?.writeText(deviceFlow.user_code).catch(() => {});
    codeCopied = true;
    setTimeout(() => {
      codeCopied = false;
    }, 2000);
  }

  function formatCountdown(secs: number): string {
    const m = Math.floor(secs / 60);
    const s = secs % 60;
    return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
  }

  async function verifyRepo() {
    submitBusy = true;
    submitError = '';
    verifyResult = null;
    try {
      verifyResult = await githubVerifySubmissionRepo(
        subRepo.trim(),
        subFilter.trim() || null,
        subContentPath.trim() || null,
      );
    } catch (e) {
      submitError = errorMessage(e);
    } finally {
      submitBusy = false;
    }
  }

  async function submitDirect() {
    submitBusy = true;
    submitError = '';
    submitResult = null;
    try {
      submitResult = await githubSubmitOpenfpgaCore({
        repository: subRepo.trim(),
        title: subTitle.trim(),
        asset_filter: subFilter.trim() || null,
        content_path: subContentPath.trim() || null,
      });
    } catch (e) {
      submitError = errorMessage(e);
    } finally {
      submitBusy = false;
    }
  }

  async function launchBrowserForm() {
    await refreshFormatted();
    if (formatted?.browser_url) {
      await openExternalUrl(formatted.browser_url).catch((e) => {
        submitError = errorMessage(e);
      });
    }
  }

  $: previewCoreId = doc ? `${doc.author.trim() || 'author'}.${doc.shortname.trim() || 'core'}` : '';
  $: descLen = doc?.description.length ?? 0;
</script>

<section class="page pe" aria-labelledby="pe-title">
  <header>
    <div>
      <p class="eyebrow">PACKAGE STUDIO &amp; OPENFPGA LIBRARY</p>
      <h1 id="pe-title">Package Editor</h1>
      <p class="lede">
        Open any Pocket core package, manually edit every manifest field, hardware capability, artwork,
        and config JSON with a live openFPGA Library card preview, then submit directly via your linked GitHub account.
      </p>
    </div>
  </header>

  <div class="pe-source-bar">
    <div class="pe-src-tabs">
      <Button variant={sourceKind === 'zip' ? 'primary' : 'ghost'} size="sm" on:click={() => pickSource(false)}>
        Open .zip…
      </Button>
      <Button variant={sourceKind === 'folder' ? 'primary' : 'ghost'} size="sm" on:click={() => pickSource(true)}>
        Open folder…
      </Button>
      {#if installedCores.length}
        <select
          aria-label="Open core from SD card"
          bind:value={cardCoreId}
          on:change={() => {
            sourceKind = 'card';
            void openSelected();
          }}
        >
          <option value="">Open from card…</option>
          {#each installedCores as c}<option value={c.id}>{c.label}</option>{/each}
        </select>
      {/if}
    </div>
    <div class="pe-src-input">
      <input
        bind:value={sourcePath}
        placeholder="/path/to/core-package.zip or unpacked folder"
        on:keydown={(e) => e.key === 'Enter' && openSelected()}
      />
      <Button variant="ghost" size="sm" disabled={busy} on:click={openSelected}>Load</Button>
    </div>
  </div>

  {#if loadError}<p class="pe-err" role="alert">{loadError}</p>{/if}

  {#if !doc}
    <EmptyState
      icon="package"
      title="Open a core package to edit"
      description="Load a .zip archive, an unpacked core folder, or an installed core from the open SD card to edit every detail, preview its openFPGA Library card, and submit it to GitHub."
    />
  {:else}
    <div class="pe-workspace">
      <div class="pe-editor">
        <Tabs items={TABS} value={tab} ariaLabel="Package editor sections" onChange={(id) => (tab = id as typeof tab)} />

        {#if tab === 'metadata'}
          <div class="pe-panel">
            <div class="pe-cols">
              <label class="pe-f"><span>Author (GitHub handle)</span><input bind:value={doc.author} /></label>
              <label class="pe-f"><span>Shortname (max 31 chars)</span><input bind:value={doc.shortname} maxlength={31} /></label>
              <label class="pe-f"><span>Version (SemVer)</span><input bind:value={doc.version} placeholder="1.0.0" /></label>
              <label class="pe-f"><span>Release Date</span><input bind:value={doc.date_release} placeholder="2026-12-01" /></label>
            </div>
            <label class="pe-f">
              <span>Description <small>({descLen}/63 recommended, 255 Pocket max)</small></span>
              <input bind:value={doc.description} maxlength={255} />
            </label>
            <label class="pe-f">
              <span>Source URL (GitHub Repository)</span>
              <input
                bind:value={doc.url}
                placeholder="https://github.com/owner/repo"
                on:input={() => {
                  if (doc) subRepo = doc.url;
                  void refreshFormatted();
                }}
              />
            </label>

            <h3>Platform (`Platforms/{doc.platform.id || '...'}.json`)</h3>
            <div class="pe-cols">
              <label class="pe-f"><span>Platform ID</span><input bind:value={doc.platform.id} placeholder="gba" /></label>
              <label class="pe-f"><span>Platform Name</span><input bind:value={doc.platform.name} placeholder="Game Boy Advance" /></label>
              <label class="pe-f"><span>Category</span><input bind:value={doc.platform.category} placeholder="Handheld" /></label>
              <label class="pe-f"><span>Manufacturer</span><input bind:value={doc.platform.manufacturer} placeholder="Nintendo" /></label>
              <label class="pe-f"><span>Release Year</span><input type="number" bind:value={doc.platform.year} placeholder="2001" /></label>
            </div>

            <label class="pe-f">
              <span>`info.txt` notes shown on Pocket &amp; Library</span>
              <textarea rows="4" bind:value={doc.info_txt}></textarea>
            </label>
          </div>
        {:else if tab === 'hardware'}
          <div class="pe-panel">
            <div class="pe-cols">
              <label class="pe-f"><span>Target Product</span><input bind:value={doc.framework.target_product} /></label>
              <label class="pe-f"><span>Minimum Pocket Firmware</span><input bind:value={doc.framework.version_required} placeholder="1.1" /></label>
              <label class="pe-f"><span>Cartridge Adapter (-1 = none)</span><input type="number" bind:value={doc.framework.cartridge_adapter} /></label>
            </div>
            <div class="pe-checks">
              <label><input type="checkbox" bind:checked={doc.framework.dock_supported} /> Analogue Dock supported</label>
              <label><input type="checkbox" bind:checked={doc.framework.dock_analog_output} /> Dock analog video output (DAC)</label>
              <label><input type="checkbox" bind:checked={doc.framework.link_port} /> Pocket Link Port / multiplayer</label>
              <label><input type="checkbox" bind:checked={doc.framework.sleep_supported} /> Sleep &amp; Wake supported</label>
            </div>

            <div class="pe-subhead">
              <h3>Bitstreams (`core.json` → `cores[]`)</h3>
              <Button variant="ghost" size="xs" on:click={addBitstream}>Add slot</Button>
            </div>
            <ul class="pe-bs-list">
              {#each doc.cores as c, i}
                <li>
                  <input aria-label="Bitstream id" type="number" style="width:68px" bind:value={c.id} />
                  <input aria-label="Bitstream name" placeholder="default" bind:value={c.name} />
                  <input aria-label="Bitstream filename" placeholder="bitstream.rbf_r" bind:value={c.filename} />
                  <Button variant="ghost" size="xs" on:click={() => removeBitstream(i)}>Remove</Button>
                </li>
              {/each}
            </ul>
          </div>
        {:else if tab === 'artwork'}
          <div class="pe-panel">
            <div class="pe-art-box">
              <div class="pe-art-row">
                <div class="pe-art-thumb">
                  {#if doc.icon_preview_data_url}
                    <img src={doc.icon_preview_data_url} alt="Pocket 36×36 core icon" />
                  {:else}
                    <span>36×36</span>
                  {/if}
                </div>
                <div class="pe-art-ctrl">
                  <strong>Core Icon (`Cores/{previewCoreId}/icon.bin`, 36×36 monochrome)</strong>
                  <div class="pe-art-btns">
                    <Button variant="ghost" size="sm" on:click={pickIcon}>Choose PNG/JPEG…</Button>
                    <select bind:value={doc.new_icon_fit} on:change={updateIconPreview}>
                      {#each FITS as f}<option value={f.id}>{f.label}</option>{/each}
                    </select>
                  </div>
                  {#if doc.new_icon_path}<small>Queued: <code>{doc.new_icon_path}</code></small>{/if}
                </div>
              </div>
            </div>

            <div class="pe-art-box">
              <div class="pe-art-col">
                <strong>Platform Banner (`Platforms/_images/{doc.platform.id || 'platform'}.bin`, 521×165 monochrome)</strong>
                <div class="pe-banner-box">
                  {#if doc.banner_preview_data_url}
                    <img src={doc.banner_preview_data_url} alt="Platform monochrome banner" />
                  {:else}
                    <span>No 521×165 platform banner</span>
                  {/if}
                </div>
                <div class="pe-art-btns">
                  <Button variant="ghost" size="sm" on:click={pickBanner}>Choose Banner PNG/JPEG…</Button>
                  <select bind:value={doc.new_banner_fit} on:change={updateBannerPreview}>
                    {#each FITS as f}<option value={f.id}>{f.label}</option>{/each}
                  </select>
                </div>
                {#if doc.new_banner_path}<small>Queued: <code>{doc.new_banner_path}</code></small>{/if}
              </div>
            </div>
          </div>
        {:else if tab === 'json'}
          <div class="pe-panel">
            {#if doc.data_json !== null}
              <label class="pe-f"><span>`data.json`</span><textarea rows="6" class="pe-code" bind:value={doc.data_json}></textarea></label>
            {/if}
            {#if doc.interact_json !== null}
              <label class="pe-f"><span>`interact.json`</span><textarea rows="5" class="pe-code" bind:value={doc.interact_json}></textarea></label>
            {/if}
            {#if doc.video_json !== null}
              <label class="pe-f"><span>`video.json`</span><textarea rows="4" class="pe-code" bind:value={doc.video_json}></textarea></label>
            {/if}
            {#if doc.audio_json !== null}
              <label class="pe-f"><span>`audio.json`</span><textarea rows="4" class="pe-code" bind:value={doc.audio_json}></textarea></label>
            {/if}
            {#if doc.input_json !== null}
              <label class="pe-f"><span>`input.json`</span><textarea rows="4" class="pe-code" bind:value={doc.input_json}></textarea></label>
            {/if}

            <h3>Package Entries ({doc.files.length})</h3>
            <ul class="pe-files">
              {#each doc.files as [rel, bytes]}
                <li><code>{rel}</code><span>{size(bytes)}</span></li>
              {/each}
            </ul>
          </div>
        {:else}
          <div class="pe-panel">
            <section class="pe-gh-card" aria-label="GitHub Account Link">
              <div class="pe-gh-head">
                <div class="pe-gh-ident">
                  {#if ghAuth.connected && ghAuth.avatar_url}
                    <img class="pe-gh-avatar" src={ghAuth.avatar_url} alt="@{ghAuth.login}" />
                  {/if}
                  <div>
                    <strong>Your GitHub Account</strong>
                    {#if ghAuth.connected}
                      <small>
                        Linked as <strong>@{ghAuth.login}</strong> · {ghAuth.method === 'gh_cli' ? 'GitHub CLI' : ghAuth.method === 'pat' ? 'Personal Access Token' : 'GitHub OAuth Device Flow'}
                      </small>
                    {:else}
                      <small>Sign in with your own GitHub account via OAuth Device Flow to submit directly to openFPGA Library.</small>
                    {/if}
                  </div>
                </div>
                <div class="pe-gh-head-acts">
                  <Button
                    variant={ghAuth.connected ? 'ghost' : 'primary'}
                    size="sm"
                    disabled={authBusy}
                    on:click={() => beginOauthFlow(null)}
                  >
                    {ghAuth.connected ? 'Switch via OAuth' : 'Sign in with GitHub (OAuth)'}
                  </Button>
                  {#if ghAuth.connected && ghAuth.method !== 'gh_cli'}
                    <Button variant="ghost" size="sm" disabled={authBusy} on:click={disconnectGh}>Disconnect</Button>
                  {/if}
                </div>
              </div>

              {#if ghAuth.oauth_configured && !deviceFlow}
                <small class="pe-gh-hint">
                  OAuth App ID ready: <code>{ghAuth.oauth_client_id_hint}</code> ({ghAuth.oauth_source})
                </small>
              {/if}

              {#if showOauthSetup && !deviceFlow}
                <div class="pe-oauth-setup">
                  <p>
                    One-time setup: create a public GitHub OAuth App with <strong>Enable Device Flow</strong> checked (no client secret needed), then save its Client ID here.
                  </p>
                  <div class="pe-gh-row">
                    <input
                      bind:value={clientIdInput}
                      placeholder="GitHub OAuth App Client ID (e.g. Ov23li…)"
                    />
                    <Button variant="primary" size="sm" disabled={authBusy || !clientIdInput.trim()} on:click={saveClientIdAndStart}>
                      Save &amp; Sign In
                    </Button>
                    <Button variant="ghost" size="sm" on:click={() => openExternalUrl('https://github.com/settings/applications/new')}>
                      Register OAuth App…
                    </Button>
                  </div>
                </div>
              {/if}

              {#if deviceFlow}
                <div class="pe-device-box" role="status">
                  <div class="pe-device-top">
                    <span class="pe-device-label">Enter this verification code on GitHub</span>
                    <small>Expires in {formatCountdown(flowRemainingSecs)}</small>
                  </div>
                  <div class="pe-device-code-row">
                    <code class="pe-device-code">{deviceFlow.user_code}</code>
                    <Button variant="ghost" size="sm" on:click={copyUserCode}>
                      {codeCopied ? 'Copied' : 'Copy Code'}
                    </Button>
                    <Button variant="primary" size="sm" on:click={() => deviceFlow && openExternalUrl(deviceFlow.verification_uri)}>
                      Open GitHub
                    </Button>
                    <Button variant="ghost" size="sm" on:click={cancelDeviceFlow}>Cancel</Button>
                  </div>
                </div>
              {/if}

              <details class="pe-gh-adv">
                <summary>Advanced: Personal Access Token or Custom OAuth Client ID</summary>
                <div class="pe-gh-methods">
                  <div class="pe-gh-row">
                    <input
                      type="password"
                      bind:value={patInput}
                      placeholder="Paste Personal Access Token (public_repo scope)…"
                    />
                    <Button variant="ghost" size="sm" disabled={authBusy || !patInput.trim()} on:click={connectPat}>
                      Connect PAT
                    </Button>
                  </div>
                  <div class="pe-gh-row">
                    <input
                      bind:value={clientIdInput}
                      placeholder="Override GitHub OAuth App Client ID…"
                    />
                    <Button variant="ghost" size="sm" disabled={authBusy || !clientIdInput.trim()} on:click={saveClientIdAndStart}>
                      Save Client ID &amp; Sign In
                    </Button>
                  </div>
                </div>
              </details>

              {#if authError}<p class="pe-err" role="alert">{authError}</p>{/if}
            </section>

            <div class="pe-cols">
              <label class="pe-f">
                <span>GitHub Repository (`owner/repo` or URL)</span>
                <input bind:value={subRepo} placeholder="username/openfpga-mycore" on:input={refreshFormatted} />
              </label>
              <label class="pe-f">
                <span>Issue Title Suffix</span>
                <input bind:value={subTitle} placeholder="MyCore" on:input={refreshFormatted} />
              </label>
              <label class="pe-f">
                <span>Asset Filter RegEx (if multiple release zips)</span>
                <input bind:value={subFilter} placeholder="e.g. Author\\.Core_" on:input={refreshFormatted} />
              </label>
              <label class="pe-f">
                <span>Repo File Path (only if not using GitHub Releases)</span>
                <input bind:value={subContentPath} placeholder="e.g. releases/core.zip" on:input={refreshFormatted} />
              </label>
            </div>

            <div class="pe-sub-actions">
              <Button variant="ghost" size="sm" disabled={submitBusy || !subRepo.trim()} on:click={verifyRepo}>
                {submitBusy ? 'Checking…' : 'Verify Repo & Release'}
              </Button>
              <Button variant="primary" size="sm" disabled={submitBusy || !ghAuth.connected || !subRepo.trim()} on:click={submitDirect}>
                Submit directly to openFPGA Library
              </Button>
              <Button variant="ghost" size="sm" disabled={!subRepo.trim()} on:click={launchBrowserForm}>
                Open Pre-filled Form in Browser…
              </Button>
            </div>

            {#if verifyResult}
              <div class="pe-verify" role="status">
                <strong>Repo verified: {verifyResult.repository}</strong>
                <span>
                  Branch <code>{verifyResult.default_branch}</code>
                  {#if verifyResult.latest_release_tag} · Latest release <code>{verifyResult.latest_release_tag}</code>{/if}
                  {#if verifyResult.matched_assets.length} · Assets: {verifyResult.matched_assets.join(', ')}{/if}
                </span>
                {#each verifyResult.notes as n}<p class="pe-warn">{n}</p>{/each}
              </div>
            {/if}

            {#if submitError}<p class="pe-err" role="alert">{submitError}</p>{/if}
            {#if submitResult}
              <p class="pe-ok" role="status">
                Submitted issue #{submitResult.issue_number} as @{submitResult.submitted_as}:
                <button class="pe-link" on:click={() => submitResult && openExternalUrl(submitResult.html_url)}>
                  {submitResult.html_url}
                </button>
              </p>
            {/if}

            {#if formatted}
              <details class="pe-issue-preview">
                <summary>Generated Submission Issue Payload (`{formatted.issue_title}`)</summary>
                <pre>{formatted.issue_body}</pre>
              </details>
            {/if}
          </div>
        {/if}
      </div>

      <aside class="pe-preview-pane" aria-label="openFPGA Library card preview">
        <div class="pe-preview-head">
          <h2>openFPGA Library Card Preview</h2>
          <Button variant="primary" size="sm" disabled={busy} on:click={savePackage}>
            {busy ? 'Saving…' : 'Save Package .zip…'}
          </Button>
        </div>

        <article class="lib-card">
          <div class="lib-banner">
            {#if doc.banner_preview_data_url}
              <img src={doc.banner_preview_data_url} alt="Platform preview banner" />
            {:else}
              <div class="lib-banner-ph">
                <span>{doc.platform.name || doc.platform.id || 'Platform Banner'}</span>
                <small>521 × 165 monochrome</small>
              </div>
            {/if}
          </div>

          <div class="lib-body">
            <div class="lib-id">
              <div class="lib-icon">
                {#if doc.icon_preview_data_url}
                  <img src={doc.icon_preview_data_url} alt="Core preview icon" />
                {:else}
                  <Icon name="package" size={20} />
                {/if}
              </div>
              <div class="lib-titles">
                <strong>{doc.shortname || 'Core Shortname'}</strong>
                <small>
                  by {doc.author || 'author'} · <code>{previewCoreId}</code>
                </small>
              </div>
              {#if doc.version}<Badge tone="accent">v{doc.version}</Badge>{/if}
            </div>

            <div class="lib-meta">
              {#if doc.platform.category || doc.platform.manufacturer}
                <span>
                  {doc.platform.category || 'System'}
                  {#if doc.platform.manufacturer} › {doc.platform.manufacturer}{/if}
                  {#if doc.platform.year} ({doc.platform.year}){/if}
                </span>
              {/if}
              {#if doc.date_release}<span>Updated {doc.date_release}</span>{/if}
            </div>

            {#if doc.description}
              <p class="lib-desc">{doc.description}</p>
            {/if}

            <div class="lib-chips">
              {#if doc.framework.version_required}<Badge>Pocket {doc.framework.version_required}+</Badge>{/if}
              {#if doc.framework.dock_supported}<Badge tone="accent">Dock</Badge>{/if}
              {#if doc.framework.dock_analog_output}<Badge>Analog Out</Badge>{/if}
              {#if doc.framework.link_port}<Badge>Link Port</Badge>{/if}
              {#if doc.framework.sleep_supported}<Badge>Sleep</Badge>{/if}
              {#if doc.framework.cartridge_adapter >= 0}<Badge>Cart #{doc.framework.cartridge_adapter}</Badge>{/if}
            </div>

            {#if doc.assets_summary.length}
              <div class="lib-slots">
                <strong>Data Slots &amp; Required Files</strong>
                <ul>
                  {#each doc.assets_summary as slot}
                    <li>
                      <span>{slot.name || 'Slot'}</span>
                      <small>
                        {slot.filename || slot.extensions.map((e) => `.${e}`).join(', ') || 'any'}
                        {#if slot.required} · required{/if}
                      </small>
                    </li>
                  {/each}
                </ul>
              </div>
            {/if}

            {#if doc.info_txt.trim()}
              <pre class="lib-info">{doc.info_txt.trim()}</pre>
            {/if}
          </div>
        </article>

        {#if saveError}<p class="pe-err" role="alert">{saveError}</p>{/if}
        {#if saveResult}
          <div class="pe-saved" role="status">
            <strong>Saved {saveResult.zip}</strong>
            <small>
              <code>{saveResult.core_id}</code> · {size(saveResult.bytes)} · sha256 <code>{saveResult.sha256.slice(0, 16)}…</code>
            </small>
            {#if saveResult.lint.findings.length}
              <LintFindings lint={saveResult.lint} />
            {:else}
              <p class="pe-ok">{plural(saveResult.lint.errors, 'error')} — passes Pocket pre-flight checks.</p>
            {/if}
          </div>
        {/if}
      </aside>
    </div>
  {/if}
</section>

<style>
  .pe-source-bar{display:flex;gap:12px;flex-wrap:wrap;justify-content:space-between;align-items:center;background:var(--bg-surface);border:1px solid var(--border);border-radius:12px;padding:12px 14px;margin-bottom:16px}
  .pe-src-tabs,.pe-src-input{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .pe-src-input{flex:1;min-width:260px}
  .pe-src-input input{flex:1}
  .pe-workspace{display:grid;grid-template-columns:minmax(0,1.25fr) minmax(310px,.9fr);gap:18px;align-items:start}
  .pe-editor,.pe-preview-pane{background:var(--bg-surface);border:1px solid var(--border);border-radius:12px;padding:16px;display:grid;gap:12px}
  .pe-panel{display:grid;gap:12px;padding-top:6px}
  .pe-cols{display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:10px}
  .pe-f{display:grid;gap:5px;font-size:12.5px;color:var(--text-secondary)}
  .pe-f small{color:var(--text-muted);font-weight:400}
  .pe-panel h3,.pe-subhead h3{margin:6px 0 0;font-size:11px;letter-spacing:.08em;text-transform:uppercase;color:var(--text-secondary)}
  .pe-subhead{display:flex;justify-content:space-between;align-items:center}
  .pe-checks{display:grid;grid-template-columns:repeat(auto-fit,minmax(210px,1fr));gap:8px;font-size:13px}
  .pe-checks label{display:flex;gap:8px;align-items:center}
  .pe-bs-list,.pe-files{list-style:none;margin:0;padding:0;border:1px solid var(--border);border-radius:9px}
  .pe-bs-list li{display:flex;gap:8px;align-items:center;padding:8px;border-bottom:1px solid var(--border)}
  .pe-bs-list li:last-child,.pe-files li:last-child{border:0}
  .pe-files li{display:flex;justify-content:space-between;padding:6px 10px;border-bottom:1px solid var(--border);font-size:12px}
  .pe-art-box{border:1px solid var(--border);border-radius:10px;padding:12px}
  .pe-art-row{display:flex;gap:14px;align-items:center}
  .pe-art-col{display:grid;gap:10px}
  .pe-art-thumb{width:54px;height:54px;background:#111;border:1px solid var(--border);border-radius:8px;display:grid;place-items:center;color:#999;font-size:11px}
  .pe-art-thumb img{width:36px;height:36px;image-rendering:pixelated}
  .pe-art-ctrl{display:grid;gap:8px}
  .pe-art-btns{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .pe-banner-box{background:#111;border:1px solid var(--border);border-radius:8px;padding:10px;display:flex;justify-content:center;align-items:center;min-height:90px;color:#888;font-size:12px}
  .pe-banner-box img{max-width:100%;height:auto;image-rendering:pixelated}
  .pe-code{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12px}
  .pe-gh-card{border:1px solid var(--border-strong);border-radius:10px;padding:12px;display:grid;gap:10px;background:var(--bg-subtle)}
  .pe-gh-head{display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap}
  .pe-gh-ident{display:flex;align-items:center;gap:10px}
  .pe-gh-avatar{width:32px;height:32px;border-radius:50%;border:1px solid var(--border)}
  .pe-gh-head-acts{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .pe-gh-head strong{display:block;font-size:13.5px}
  .pe-gh-head small,.pe-gh-hint{font-size:12px;color:var(--text-muted)}
  .pe-oauth-setup,.pe-device-box{border:1px solid var(--border);border-radius:9px;padding:10px 12px;background:var(--bg-surface);display:grid;gap:8px}
  .pe-oauth-setup p{margin:0;font-size:12.5px;color:var(--text-secondary)}
  .pe-device-top{display:flex;justify-content:space-between;align-items:center;font-size:12px;color:var(--text-muted)}
  .pe-device-code-row{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .pe-device-code{font-size:18px;font-weight:700;letter-spacing:.12em;padding:6px 12px;border-radius:8px;background:var(--bg-input);border:1px solid var(--border-strong)}
  .pe-gh-adv summary{cursor:pointer;font-size:12px;color:var(--text-muted)}
  .pe-gh-methods{display:grid;gap:8px;padding-top:8px}
  .pe-gh-row{display:flex;gap:8px;align-items:center}
  .pe-gh-row input{flex:1}
  .pe-sub-actions{display:flex;gap:8px;flex-wrap:wrap}
  .pe-verify,.pe-saved{border:1px solid var(--border);border-radius:9px;padding:10px 12px;display:grid;gap:4px;font-size:12.5px}
  .pe-issue-preview pre{background:var(--bg-input);border:1px solid var(--border);border-radius:8px;padding:10px;font-size:12px;overflow:auto;margin:8px 0 0}
  .pe-preview-head{display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap}
  .pe-preview-head h2{margin:0;font-size:14px}
  .lib-card{border:1px solid var(--border-strong);border-radius:12px;overflow:hidden;background:var(--bg-elevated, var(--bg-surface))}
  .lib-banner{background:#0f1115;border-bottom:1px solid var(--border);display:flex;justify-content:center;align-items:center;min-height:110px}
  .lib-banner img{width:100%;height:auto;display:block;image-rendering:pixelated}
  .lib-banner-ph{display:grid;place-items:center;gap:2px;color:#8a94a6;padding:18px;font-size:13px}
  .lib-body{padding:14px;display:grid;gap:10px}
  .lib-id{display:flex;align-items:center;gap:10px}
  .lib-icon{width:44px;height:44px;border-radius:9px;background:#111;border:1px solid var(--border);display:grid;place-items:center;flex:none}
  .lib-icon img{width:36px;height:36px;image-rendering:pixelated}
  .lib-titles{flex:1;min-width:0;display:grid;gap:2px}
  .lib-titles strong{font-size:15px}
  .lib-titles small,.lib-meta{font-size:12px;color:var(--text-muted);display:flex;gap:10px;flex-wrap:wrap}
  .lib-desc{margin:0;font-size:13px;line-height:1.5;color:var(--text-secondary)}
  .lib-chips{display:flex;gap:6px;flex-wrap:wrap}
  .lib-slots strong{display:block;font-size:11px;text-transform:uppercase;letter-spacing:.06em;color:var(--text-secondary);margin-bottom:4px}
  .lib-slots ul{list-style:none;margin:0;padding:0;border:1px solid var(--border);border-radius:8px}
  .lib-slots li{display:flex;justify-content:space-between;padding:6px 10px;font-size:12px;border-bottom:1px solid var(--border)}
  .lib-slots li:last-child{border:0}
  .lib-info{margin:0;padding:9px 11px;background:var(--bg-input);border:1px solid var(--border);border-radius:8px;font-size:11.5px;white-space:pre-wrap;font-family:inherit;max-height:120px;overflow:auto}
  .pe-err{color:var(--danger-text);font-size:12.5px;margin:0}
  .pe-warn{color:var(--warn-text);font-size:12px;margin:0}
  .pe-ok{color:var(--accent-soft-text);font-size:12.5px;margin:0}
  .pe-link{background:none;border:0;padding:0;color:var(--accent);text-decoration:underline;cursor:pointer;font:inherit}
  @media(max-width:980px){.pe-workspace{grid-template-columns:1fr}}
</style>
