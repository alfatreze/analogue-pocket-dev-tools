<script lang="ts">
  import { open as pick } from '@tauri-apps/plugin-dialog';
  import { Badge, Button, EmptyState, Tabs } from '@ui';
  import { errorMessage } from './backend';
  import {
    confirmRealCard,
    markTestCard,
    refreshRole,
    roleOf,
    setConfirmRealCard,
  } from './devStore';
  import {
    describePersistedLayout,
    diagRead,
    diagZip,
    listScreenshots,
    readCheckSummary,
    readImageDataUrl,
    readPersistedSettings,
    readQrReport,
  } from './tau-api';
  import type {
    CheckSummary,
    DiagView,
    LayoutView,
    PersistedSetting,
    ScreenshotEntry,
    TaudReport,
  } from './types';

  export let card = '';

  let tab: 'bundle' | 'settings' | 'qr' | 'role' = 'bundle';
  const TABS = [
    { id: 'bundle', label: 'Diagnostics Bundle' },
    { id: 'settings', label: 'Persisted Settings' },
    { id: 'qr', label: 'Screenshot QR / TPG Decoder' },
    { id: 'role', label: 'Card Role' },
  ];

  // Bundle state
  let diag: DiagView | null = null;
  let diagError = '';
  let zipSaved = '';
  let bundleBusy = false;

  // Settings / check summary state
  let persistPath = '';
  let settings: PersistedSetting[] = [];
  let summary: CheckSummary | null = null;
  let layout: LayoutView | null = null;
  let settingsError = '';

  // QR/TPG screenshot decoder state
  let shots: ScreenshotEntry[] = [];
  let selectedShot = '';
  let qrReport: TaudReport | null = null;
  let shotImageUrl = '';
  let qrError = '';

  // Role state
  let roleError = '';
  let lastCard = '';
  $: if (card && card !== lastCard) {
    lastCard = card;
    diag = null;
    zipSaved = '';
    void refreshRole(card);
    void loadShots();
  }

  async function scanCardDiag() {
    if (!card) return;
    bundleBusy = true;
    diagError = '';
    zipSaved = '';
    try {
      diag = await diagRead(card);
    } catch (e) {
      diag = null;
      diagError = errorMessage(e);
    } finally {
      bundleBusy = false;
    }
  }

  async function saveDiagZip() {
    if (!card) return;
    const dest = await pick({ directory: true, title: 'Choose folder for diagnostics zip' });
    if (typeof dest !== 'string') return;
    bundleBusy = true;
    diagError = '';
    try {
      zipSaved = await diagZip(card, dest);
    } catch (e) {
      diagError = errorMessage(e);
    } finally {
      bundleBusy = false;
    }
  }

  async function pickPersist() {
    const r = await pick({
      multiple: false,
      title: 'Choose interact_persist.json',
      filters: [{ name: 'JSON', extensions: ['json'] }],
    });
    if (typeof r === 'string') {
      persistPath = r;
      await inspectPersist();
    }
  }

  async function inspectPersist() {
    if (!persistPath.trim()) return;
    settingsError = '';
    try {
      const [s, c, l] = await Promise.all([
        readPersistedSettings(persistPath.trim()),
        readCheckSummary(persistPath.trim()),
        describePersistedLayout(persistPath.trim()),
      ]);
      settings = s;
      summary = c;
      layout = l;
    } catch (e) {
      settings = [];
      summary = null;
      layout = null;
      settingsError = errorMessage(e);
    }
  }

  async function loadShots() {
    if (!card) {
      shots = [];
      return;
    }
    try {
      shots = await listScreenshots(card);
    } catch {
      shots = [];
    }
  }

  async function pickScreenshot() {
    const r = await pick({
      multiple: false,
      title: 'Choose Pocket screenshot PNG',
      filters: [{ name: 'PNG Image', extensions: ['png'] }],
    });
    if (typeof r === 'string') await decodeShot(r);
  }

  async function decodeShot(path: string) {
    selectedShot = path;
    qrError = '';
    try {
      const [rep, url] = await Promise.all([
        readQrReport(path),
        readImageDataUrl(path).catch(() => ''),
      ]);
      qrReport = rep;
      shotImageUrl = url;
    } catch (e) {
      qrReport = null;
      shotImageUrl = '';
      qrError = errorMessage(e);
    }
  }

  async function toggleRole(test: boolean) {
    if (!card) return;
    roleError = '';
    try {
      await markTestCard(card, test);
    } catch (e) {
      roleError = errorMessage(e);
    }
  }
</script>

<section class="page diag" aria-labelledby="diag-title">
  <header>
    <div>
      <p class="eyebrow">POCKET DIAGNOSTICS</p>
      <h1 id="diag-title">Diagnostics & Card Inspector</h1>
      <p class="lede">
        Collect read-only Pocket diagnostic bundles, inspect <code>interact_persist.json</code> and
        Check summaries, decode QR/TPG screenshot reports, and manage Real/Test SD card markers.
      </p>
    </div>
  </header>

  <Tabs items={TABS} value={tab} ariaLabel="Diagnostics tools" onChange={(id) => (tab = id as typeof tab)} />

  {#if tab === 'bundle'}
    <div class="dg-card">
      <div class="dg-bar">
        <span>{card ? `Open card: ${card}` : 'Open a Pocket SD card above to inspect diagnostics.'}</span>
        <div class="dg-btns">
          <Button variant="ghost" disabled={!card || bundleBusy} on:click={scanCardDiag}>
            {bundleBusy ? 'Reading…' : 'Read Card Diagnostics'}
          </Button>
          <Button variant="primary" disabled={!card || bundleBusy} on:click={saveDiagZip}>
            Export Diagnostics Zip…
          </Button>
        </div>
      </div>
      {#if diagError}<p class="dg-err" role="alert">{diagError}</p>{/if}
      {#if zipSaved}<p class="dg-ok" role="status">Saved diagnostics zip to <code>{zipSaved}</code></p>{/if}
      {#if diag}
        <pre class="dg-pre">{diag.summary}</pre>
      {:else if card}
        <EmptyState
          title="Read-only card diagnostics"
          description="Click Read Card Diagnostics to inspect installed cores, Check summaries, and media counts."
        />
      {/if}
    </div>
  {:else if tab === 'settings'}
    <div class="dg-card">
      <div class="dg-bar">
        <input class="dg-grow" bind:value={persistPath} placeholder="/path/to/Settings/<core>/Interact/_core/interact_persist.json" />
        <Button variant="ghost" on:click={pickPersist}>Choose file…</Button>
        <Button variant="primary" disabled={!persistPath.trim()} on:click={inspectPersist}>Decode</Button>
      </div>
      {#if settingsError}<p class="dg-err" role="alert">{settingsError}</p>{/if}
      {#if summary}
        <div class="dg-sum">
          <Badge tone={summary.failed ? 'danger' : 'accent'}>{summary.verdict}</Badge>
          <span>{summary.profile} · {summary.passed} passed / {summary.failed} failed</span>
        </div>
      {/if}
      {#if layout}
        <h3>Decoded Values ({layout.layout})</h3>
        <ul class="dg-list">
          {#each layout.values as row}
            <li><strong>{row.label}</strong><span>{row.text}</span></li>
          {/each}
        </ul>
      {:else if settings.length}
        <ul class="dg-list">
          {#each settings as s}
            <li><strong>ID {s.id} ({s.kind})</strong><span>{JSON.stringify(s.value)}</span></li>
          {/each}
        </ul>
      {/if}
    </div>
  {:else if tab === 'qr'}
    <div class="dg-card">
      <div class="dg-bar">
        <span>{shots.length ? `${shots.length} screenshots on card` : 'Pick a PNG screenshot or open a card with Memories/Screenshots'}</span>
        <Button variant="ghost" on:click={pickScreenshot}>Choose PNG…</Button>
      </div>
      {#if shots.length}
        <div class="dg-shots">
          {#each shots.slice(0, 12) as s}
            <Button variant={selectedShot === s.path ? 'primary' : 'ghost'} on:click={() => decodeShot(s.path)}>
              {s.filename}
            </Button>
          {/each}
        </div>
      {/if}
      {#if qrError}<p class="dg-err" role="alert">{qrError}</p>{/if}
      {#if qrReport}
        <div class="dg-qr">
          <div class="dg-sum">
            <Badge tone={qrReport.verdict === 'PASS' ? 'accent' : 'danger'}>{qrReport.verdict}</Badge>
            <strong>{qrReport.profile}</strong>
            <span>{qrReport.tests.length} tests</span>
          </div>
          <ul class="dg-list">
            {#each qrReport.tests as t}
              <li>
                <strong>{t.name}</strong>
                <span><Badge tone={t.result === 'PASS' ? 'accent' : 'danger'}>{t.result}</Badge> {t.value}</span>
              </li>
            {/each}
          </ul>
        </div>
      {/if}
      {#if shotImageUrl}
        <img class="dg-img" src={shotImageUrl} alt="Selected Analogue Pocket screenshot" />
      {/if}
    </div>
  {:else}
    <div class="dg-card">
      <div class="dg-bar">
        <div>
          <strong>Current Card Role ({card || 'No card open'})</strong>
          <p class="dg-sub">
            Test cards carry <code>.omega-role</code> and bypass Real-card typed name confirmation when installing builds.
          </p>
        </div>
        <div class="dg-btns">
          <Button variant={$roleOf.role === 'real' ? 'primary' : 'ghost'} disabled={!card} on:click={() => toggleRole(false)}>
            Real Card
          </Button>
          <Button variant={$roleOf.role === 'test' ? 'primary' : 'ghost'} disabled={!card} on:click={() => toggleRole(true)}>
            Test Card
          </Button>
        </div>
      </div>
      {#if roleError}<p class="dg-err" role="alert">{roleError}</p>{/if}
      <label class="dg-chk">
        <input
          type="checkbox"
          checked={$confirmRealCard}
          on:change={(e) => setConfirmRealCard((e.currentTarget as HTMLInputElement).checked)}
        />
        <span>Ask to type the card name before installing builds onto a Real card</span>
      </label>
    </div>
  {/if}
</section>

<style>
  .dg-card{margin-top:16px;background:var(--bg-surface);border:1px solid var(--border);border-radius:12px;padding:16px;display:grid;gap:12px}
  .dg-bar{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap}
  .dg-btns,.dg-shots,.dg-sum{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .dg-grow{flex:1;min-width:240px}
  .dg-err{color:var(--danger-text);font-size:12.5px;margin:0}
  .dg-ok,.dg-sub{color:var(--text-muted);font-size:12.5px;margin:0}
  .dg-pre{background:var(--bg-input);border:1px solid var(--border);border-radius:9px;padding:12px;overflow:auto;font-size:12px;max-height:420px;margin:0}
  .dg-list{list-style:none;margin:0;padding:0;border:1px solid var(--border);border-radius:9px}
  .dg-list li{display:flex;justify-content:space-between;gap:12px;padding:8px 12px;border-bottom:1px solid var(--border);font-size:12.5px}
  .dg-list li:last-child{border:0}
  .dg-chk{display:flex;gap:8px;align-items:center;font-size:13px}
  .dg-img{max-width:360px;border:1px solid var(--border);border-radius:8px;image-rendering:pixelated}
</style>
