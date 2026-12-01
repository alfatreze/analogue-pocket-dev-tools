<script lang="ts">
  // Unified QA & Diagnostics workspace: Check test runs + diffs, full Screenshot Decoder (TPG/TAUD1 Player/Info/Check reports),
  // install Run Notes, read-only Diagnostics Bundle export, and interact_persist.json inspection.
  import { open as pick } from '@tauri-apps/plugin-dialog';
  import { Badge, Button, EmptyState, Tabs } from '@ui';
  import { errorMessage } from './backend';
  import { cardLabel, localStamp } from './devStore';
  import { plural, size } from './coresFormat';
  import ReportDetail from './ReportDetail.svelte';
  import RunNotes from './RunNotes.svelte';
  import {
    describePersistedLayout,
    diagRead,
    diagZip,
    listScreenshots,
    readCheckSummary,
    readImageDataUrl,
    readPersistedSettings,
    readQrReport,
    resultsScan,
    setLastInstall,
  } from './tau-api';
  import type {
    CheckSummary,
    DiagView,
    LayoutView,
    PersistedSetting,
    ResultRun,
    ResultShot,
    ResultsView,
    ScreenshotEntry,
    TaudReport,
  } from './types';

  export let card = '';

  type TabId = 'runs' | 'decoder' | 'notes' | 'card';
  let tab: TabId = 'runs';
  const TABS = [
    { id: 'runs', label: 'Check Runs', icon: 'check' },
    { id: 'decoder', label: 'Screenshot Decoder', icon: 'magnifying-glass' },
    { id: 'notes', label: 'Run Notes', icon: 'list-bullets' },
    { id: 'card', label: 'Card & Settings', icon: 'sd-card' },
  ];

  // Check Runs state
  let results: ResultsView | null = null;
  let resultsError = '';
  let resultsNote = '';
  let resultsBusy = false;
  let showAll = false;
  let pics: Record<string, string> = {};
  let openPic = '';
  let openDetailProfile = '';

  // Screenshot Decoder state
  let shots: ScreenshotEntry[] = [];
  let shotFilter = '';
  let reportsOnly = false;
  let selectedShotPath = '';
  let selectedShotName = '';
  let qrReport: TaudReport | null = null;
  let shotImageUrl = '';
  let qrError = '';
  let qrBusy = false;

  // Card Bundle & Persisted Settings state
  let diag: DiagView | null = null;
  let diagError = '';
  let zipSaved = '';
  let bundleBusy = false;
  let persistPath = '';
  let settings: PersistedSetting[] = [];
  let summary: CheckSummary | null = null;
  let layout: LayoutView | null = null;
  let settingsError = '';

  let lastCard = '';
  $: if (card && card !== lastCard) {
    lastCard = card;
    diag = null;
    zipSaved = '';
    selectedShotPath = '';
    selectedShotName = '';
    qrReport = null;
    shotImageUrl = '';
    void Promise.all([scanResults(), loadShots()]);
  }

  const nice = (t: string | null) => (t ? t.replace('T', ' ') : 'unknown time');
  const CH: Record<string, string> = { better: 'Better', worse: 'Worse', changed: 'Changed' };
  const isCheckRun = (r: ResultRun) => {
    const cur = byName(r.latest)?.report;
    return Boolean(cur && (cur.tests.length > 0 || (cur.profile && cur.profile !== 'none')));
  };
  const byName = (n: string | null): ResultShot | undefined =>
    n ? results?.shots.find((s) => s.filename === n) : undefined;
  const failing = (r: ResultRun) =>
    byName(r.latest)?.report?.tests.filter((t) => t.result === 'FAIL').map((t) => t.name) ?? [];

  $: shownRuns = (results?.runs ?? []).filter((r) => isCheckRun(r) && (showAll || r.since_install));
  $: hiddenRuns = (results?.runs ?? []).filter((r) => isCheckRun(r) && !r.since_install).length;
  $: telemetryShots = (results?.shots ?? []).filter(
    (s) => s.report && s.report.tests.length === 0 && s.report.profile === 'none' && (showAll || s.since_install),
  );
  $: problems = (results?.shots ?? []).filter((s) => s.problem && (showAll || s.since_install));

  $: scannedMap = new Map((results?.shots ?? []).map((s) => [s.filename, s]));
  $: filteredShots = shots.filter((s) => {
    if (shotFilter.trim() && !s.filename.toLowerCase().includes(shotFilter.trim().toLowerCase())) {
      return false;
    }
    if (reportsOnly) {
      return Boolean(scannedMap.get(s.filename)?.report);
    }
    return true;
  });

  $: persistCandidates = (diag?.reading.cores ?? [])
    .filter((c) => Boolean(c.persist_path))
    .map((c) => ({ id: c.id, path: c.persist_path! }));

  async function scanResults() {
    if (!card) return;
    resultsBusy = true;
    resultsError = '';
    try {
      results = await resultsScan(card);
    } catch (e) {
      results = null;
      resultsError = errorMessage(e);
    } finally {
      resultsBusy = false;
    }
  }

  async function setBaseline(stamp: string | null, said: string) {
    if (!card) return;
    resultsNote = '';
    try {
      await setLastInstall(card, stamp);
      resultsNote = said;
      await scanResults();
    } catch (e) {
      resultsError = errorMessage(e);
    }
  }

  async function toggleShotPic(name: string) {
    if (openPic === name) {
      openPic = '';
      return;
    }
    openPic = name;
    const s = byName(name);
    if (s && !pics[name]) {
      try {
        pics[name] = await readImageDataUrl(s.path);
        pics = pics;
      } catch {
        /* screenshot image optional */
      }
    }
  }

  async function loadShots() {
    if (!card) {
      shots = [];
      return;
    }
    try {
      shots = await listScreenshots(card);
      if (shots.length && !selectedShotPath) {
        await decodeShot(shots[0].path, shots[0].filename);
      }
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
    if (typeof r === 'string') {
      await decodeShot(r, r.split(/[/\\]/).pop() ?? r);
    }
  }

  async function decodeShot(path: string, filename?: string) {
    selectedShotPath = path;
    selectedShotName = filename ?? path.split(/[/\\]/).pop() ?? path;
    qrBusy = true;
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
    } finally {
      qrBusy = false;
    }
  }

  function openTelemetryInDecoder(s: ResultShot) {
    tab = 'decoder';
    void decodeShot(s.path, s.filename);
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
</script>

<section class="page diag" aria-labelledby="diag-title">
  <header>
    <div>
      <p class="eyebrow">QA &amp; DIAGNOSTICS</p>
      <h1 id="diag-title">Diagnostics</h1>
      <p class="lede">
        Compare Pocket Check runs against previous builds, decode TPG / TAUD1 screenshot reports,
        track install run notes, and inspect card diagnostics.
      </p>
    </div>
  </header>

  <Tabs items={TABS} value={tab} ariaLabel="Diagnostics workspaces" onChange={(id) => (tab = id as TabId)} />

  {#if tab === 'runs'}
    <div class="dg-panel">
      {#if !card}
        <EmptyState
          title="Open an SD card first"
          description="Check runs are read from the mounted Pocket SD card's Memories/Screenshots folder."
        />
      {:else}
        <div class="dg-bar">
          <p class="dg-since" role="status">
            {results?.since
              ? `Showing screenshots saved since install on ${cardLabel(card)} (${nice(results.since)}).`
              : `Showing recent screenshots on ${cardLabel(card)} (no install baseline recorded yet).`}
          </p>
          <div class="dg-btns">
            <Button variant="ghost" size="sm" disabled={resultsBusy} on:click={scanResults}>Rescan</Button>
            <Button
              variant="ghost"
              size="sm"
              on:click={() => setBaseline(localStamp(), 'Baseline set to now: only newer screenshots count.')}
            >
              Start fresh
            </Button>
            {#if results?.since}
              <Button variant="ghost" size="sm" on:click={() => setBaseline(null, 'Showing all scanned runs.')}>
                Show all
              </Button>
            {/if}
            <label class="dg-chk">
              <input type="checkbox" bind:checked={showAll} /> Include older
            </label>
          </div>
        </div>

        {#if resultsNote}<p class="dg-ok" role="status">{resultsNote}</p>{/if}
        {#if resultsError}<p class="dg-err" role="alert">{resultsError}</p>{/if}
        {#if resultsBusy && !results}<p class="dg-sub" role="status">Scanning recent screenshots…</p>{/if}

        {#if results}
          {#if telemetryShots.length}
            <div class="dg-callout">
              <span>
                Found <strong>{plural(telemetryShots.length, 'Player / telemetry report')}</strong> among recent screenshots.
              </span>
              <Button variant="ghost" size="xs" on:click={() => openTelemetryInDecoder(telemetryShots[0])}>
                Inspect in Screenshot Decoder
              </Button>
            </div>
          {/if}

          {#if !shownRuns.length}
            <EmptyState
              title={`No Check suite runs ${results.since && !showAll ? 'since last install' : 'found'}`}
              description={`Run Check on Pocket and capture a report screenshot.${hiddenRuns > 0 ? ` ${plural(hiddenRuns, 'older run')} hidden (tick "Include older").` : ''}`}
            />
          {:else}
            {#each shownRuns as r (r.profile)}
              {@const cur = byName(r.latest)}
              {@const prev = byName(r.previous)}
              <article class="dg-run" aria-label={`${r.profile} run`}>
                <header class="dg-run-head">
                  <div>
                    <h2>{r.profile} <small>{nice(cur?.captured_at ?? null)}</small></h2>
                    <p class="dg-sub">
                      {cur?.report?.entries.build
                        ? `Firmware ${cur.report.entries.build.firmware} · bitstream ${cur.report.entries.build.bitstream}`
                        : 'No build metadata attached.'}
                    </p>
                  </div>
                  <Badge
                    tone={cur?.report?.verdict.includes('failed')
                      ? 'danger'
                      : cur?.report?.verdict.includes('passed')
                        ? 'accent'
                        : 'neutral'}
                  >
                    {cur?.report?.verdict ?? ''}
                  </Badge>
                </header>

                {#if failing(r).length}
                  <p class="dg-err">Failing tests: {failing(r).join(', ')}</p>
                {/if}

                <h3 class="dg-subhead-label">
                  {prev ? `Compared with previous ${r.profile} run (${nice(prev.captured_at)})` : 'First recorded run of this profile'}
                </h3>

                {#if !prev}
                  <p class="dg-sub">Baseline captured — run again after your next build to diff results.</p>
                {:else if !r.diff.length}
                  <p class="dg-ok">No measurable change compared with the previous run.</p>
                {:else}
                  <ul class="dg-diff" aria-label={`Changes in ${r.profile}`}>
                    {#each r.diff as d}
                      <li>
                        <Badge tone={d.change === 'worse' ? 'danger' : d.change === 'better' ? 'accent' : 'neutral'}>
                          {CH[d.change]}
                        </Badge>
                        <strong>{d.label}</strong>
                        <span class="dg-ba">{d.before} → {d.after}</span>
                      </li>
                    {/each}
                  </ul>
                {/if}

                <div class="dg-run-foot">
                  <Button
                    variant="ghost"
                    size="xs"
                    on:click={() => (openDetailProfile = openDetailProfile === r.profile ? '' : r.profile)}
                  >
                    {openDetailProfile === r.profile ? 'Hide full report' : 'Full report metrics'}
                  </Button>
                  <Button variant="ghost" size="xs" ariaExpanded={openPic === r.latest} on:click={() => toggleShotPic(r.latest)}>
                    {openPic === r.latest ? 'Hide screenshot' : 'Show screenshot'}
                  </Button>
                  <small>{r.latest}</small>
                </div>

                {#if openDetailProfile === r.profile && cur?.report}
                  <div class="dg-inline-detail">
                    <ReportDetail report={cur.report} />
                  </div>
                {/if}
                {#if openPic === r.latest && pics[r.latest]}
                  <img class="dg-img" src={pics[r.latest]} alt={`Screenshot ${r.latest}`} />
                {/if}
              </article>
            {/each}
          {/if}

          {#if problems.length}
            <h3 class="dg-subhead-label">Unreadable report screenshots ({problems.length})</h3>
            <ul class="dg-list">
              {#each problems as s}
                <li><strong>{s.filename}</strong><small class="dg-err">{s.problem}</small></li>
              {/each}
            </ul>
          {/if}
        {/if}
      {/if}
    </div>
  {:else if tab === 'decoder'}
    <div class="dg-panel">
      <div class="dg-bar">
        <div class="dg-btns dg-grow-row">
          <input
            class="dg-filter"
            autocorrect="off"
            autocapitalize="none"
            spellcheck={false}
            placeholder="Filter screenshot filename…"
            aria-label="Filter screenshots"
            bind:value={shotFilter}
          />
          {#if results?.shots.length}
            <label class="dg-chk">
              <input type="checkbox" bind:checked={reportsOnly} /> Decoded reports only
            </label>
          {/if}
        </div>
        <div class="dg-btns">
          <span class="dg-sub">{shots.length ? `${filteredShots.length} / ${shots.length} screenshots` : 'Any PNG supported'}</span>
          <Button variant="ghost" size="sm" on:click={pickScreenshot}>Choose PNG…</Button>
        </div>
      </div>

      {#if qrError}<p class="dg-err" role="alert">{qrError}</p>{/if}

      <div class="dg-dec-split">
        {#if shots.length}
          <nav class="dg-shot-list" aria-label="Screenshots on card">
            {#each filteredShots.slice(0, 200) as s (s.path)}
              {@const scanHit = scannedMap.get(s.filename)}
              <button
                type="button"
                class="dg-shot-item"
                class:active={selectedShotPath === s.path}
                aria-current={selectedShotPath === s.path ? 'true' : undefined}
                on:click={() => decodeShot(s.path, s.filename)}
              >
                <span class="dg-shot-name">{s.filename}</span>
                <small>
                  {s.captured_at ? nice(s.captured_at) : size(s.bytes)}
                  {#if scanHit?.report} · Report{/if}
                </small>
              </button>
            {/each}
          </nav>
        {/if}

        <div class="dg-dec-detail">
          {#if !selectedShotPath}
            <EmptyState
              title="Select a screenshot or choose a PNG"
              description="Decodes Analogue Pocket TPG lossless pixel grids and TAUD1 QR reports including Player Info, Check tests, and telemetry."
            />
          {:else}
            <div class="dg-dec-header">
              <strong>{selectedShotName}</strong>
              {#if qrBusy}<small class="dg-sub">Decoding…</small>{/if}
            </div>

            {#if qrReport}
              <ReportDetail report={qrReport} />
            {:else if !qrBusy && !qrError}
              <p class="dg-sub" role="status">
                No TPG pixel grid or TAUD1 QR report detected in this screenshot.
              </p>
            {/if}

            {#if shotImageUrl}
              <div class="dg-shot-preview">
                <img class="dg-img" src={shotImageUrl} alt="Selected Analogue Pocket screenshot" />
              </div>
            {/if}
          {/if}
        </div>
      </div>
    </div>
  {:else if tab === 'notes'}
    <div class="dg-panel">
      {#if !card}
        <EmptyState title="Open an SD card first" description="Run notes record installs and Check results per card." />
      {:else}
        <RunNotes {card} />
      {/if}
    </div>
  {:else}
    <div class="dg-panel">
      <div class="dg-sec-group">
        <div class="dg-bar">
          <div>
            <strong>Card Diagnostics Bundle</strong>
            <p class="dg-sub">{card ? `Open card: ${card}` : 'Open an SD card above to collect read-only diagnostics.'}</p>
          </div>
          <div class="dg-btns">
            <Button variant="ghost" size="sm" disabled={!card || bundleBusy} on:click={scanCardDiag}>
              {bundleBusy ? 'Reading…' : 'Read Card Diagnostics'}
            </Button>
            <Button variant="primary" size="sm" disabled={!card || bundleBusy} on:click={saveDiagZip}>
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
            description="Inspect installed cores, Check summaries, music library indexes, and export a shareable zip bundle."
          />
        {/if}
      </div>

      <div class="dg-sec-group">
        <div class="dg-bar">
          <div>
            <strong>Persisted Core Settings (<code>interact_persist.json</code>)</strong>
            <p class="dg-sub">Decode persisted interaction words, Check summaries, and Tau Alpha settings layouts.</p>
          </div>
          {#if persistCandidates.length}
            <select
              aria-label="Persisted files on open card"
              bind:value={persistPath}
              on:change={inspectPersist}
            >
              <option value="">Found on card…</option>
              {#each persistCandidates as c}<option value={c.path}>{c.id}</option>{/each}
            </select>
          {/if}
        </div>
        <div class="dg-bar plain">
          <input
            class="dg-grow"
            autocorrect="off"
            autocapitalize="none"
            spellcheck={false}
            bind:value={persistPath}
            placeholder="/path/to/Settings/<core>/Interact/_core/interact_persist.json"
          />
          <Button variant="ghost" size="sm" on:click={pickPersist}>Choose file…</Button>
          <Button variant="primary" size="sm" disabled={!persistPath.trim()} on:click={inspectPersist}>Decode</Button>
        </div>
        {#if settingsError}<p class="dg-err" role="alert">{settingsError}</p>{/if}
        {#if summary}
          <div class="dg-btns">
            <Badge tone={summary.failed ? 'danger' : 'accent'}>{summary.verdict}</Badge>
            <span class="dg-sub">{summary.profile} · {summary.passed} passed / {summary.failed} failed</span>
          </div>
        {/if}
        {#if layout}
          <h3 class="dg-subhead-label">Decoded Values ({layout.layout})</h3>
          <ul class="dg-list">
            {#each layout.values as row}
              <li><strong>{row.label}</strong><span>{row.text}</span></li>
            {/each}
          </ul>
        {:else if settings.length}
          <ul class="dg-list">
            {#each settings as s}
              <li><strong>ID {s.id} ({s.kind})</strong><code>{JSON.stringify(s.value)}</code></li>
            {/each}
          </ul>
        {/if}
      </div>
    </div>
  {/if}
</section>

<style>
  .dg-panel{padding-top:20px;display:grid;gap:20px}
  .dg-sec-group{display:grid;gap:14px;padding-top:18px;border-top:1px solid var(--border-subtle)}
  .dg-sec-group:first-child{padding-top:0;border-top:0}
  .dg-bar{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap;padding-bottom:14px;border-bottom:1px solid var(--border-subtle)}
  .dg-bar.plain{border-bottom:0;padding-bottom:0}
  .dg-btns{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .dg-grow-row{flex:1;min-width:240px}
  .dg-filter{min-width:200px;flex:1;max-width:300px}
  .dg-grow{flex:1;min-width:240px}
  .dg-since{margin:0;font-size:13px;color:var(--text-secondary)}
  .dg-err{color:var(--danger-text);font-size:12.5px;margin:0}
  .dg-ok{color:var(--accent-soft-text);font-size:12.5px;margin:0}
  .dg-sub{color:var(--text-muted);font-size:12.5px;margin:0}
  .dg-chk{display:inline-flex;gap:6px;align-items:center;font-size:12.5px;color:var(--text-secondary)}
  .dg-callout{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap;padding:10px 14px;border-radius:9px;border:1px solid var(--info-border);background:var(--info-bg);font-size:13px}

  .dg-run{border-bottom:1px solid var(--border-subtle);padding:6px 0 20px;display:grid;gap:10px}
  .dg-run-head{display:flex;justify-content:space-between;align-items:flex-start;gap:12px}
  .dg-run-head h2{margin:0;font-size:16px}
  .dg-run-head h2 small{font-size:12px;font-weight:400;color:var(--text-muted);margin-left:8px}
  .dg-subhead-label{margin:6px 0 2px;font-size:11px;letter-spacing:.09em;color:var(--text-secondary);text-transform:uppercase}
  .dg-diff{list-style:none;margin:0;padding:0;border-top:1px solid var(--border-subtle)}
  .dg-diff li{display:grid;grid-template-columns:84px minmax(0,1fr) auto;gap:10px;align-items:center;padding:8px 0;border-bottom:1px solid var(--border-subtle);font-size:13px}
  .dg-ba{color:var(--text-secondary);font-size:12.5px;font-variant-numeric:tabular-nums}
  .dg-run-foot{display:flex;gap:8px;align-items:center;flex-wrap:wrap;margin-top:4px}
  .dg-run-foot small{color:var(--text-muted);font-size:11.5px;margin-left:auto}
  .dg-inline-detail{padding-top:12px;border-top:1px solid var(--border-subtle)}

  .dg-dec-split{display:grid;grid-template-columns:236px minmax(0,1fr);gap:22px;align-items:start}
  .dg-shot-list{display:grid;gap:2px;max-height:600px;overflow-y:auto;padding-right:10px;border-right:1px solid var(--border-subtle)}
  .dg-shot-item{display:grid;gap:2px;width:100%;padding:8px 10px;border:0;border-radius:7px;background:transparent;color:var(--text-secondary);font:inherit;text-align:left;cursor:pointer}
  .dg-shot-item:hover{background:var(--bg-hover);color:var(--text)}
  .dg-shot-item.active{background:var(--accent-soft-bg);color:var(--accent-soft-text)}
  .dg-shot-name{font-size:12.5px;font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
  .dg-shot-item small{font-size:11px;color:var(--text-muted)}
  .dg-dec-detail{min-width:0;display:grid;gap:16px}
  .dg-dec-header{display:flex;align-items:baseline;justify-content:space-between;gap:10px}
  .dg-shot-preview{padding-top:12px;border-top:1px solid var(--border-subtle)}

  .dg-pre{background:var(--bg-input);border:1px solid var(--border);border-radius:9px;padding:14px;overflow:auto;font-size:12px;max-height:420px;margin:0}
  .dg-list{list-style:none;margin:0;padding:0;border-top:1px solid var(--border-subtle)}
  .dg-list li{display:flex;justify-content:space-between;gap:12px;padding:9px 0;border-bottom:1px solid var(--border-subtle);font-size:13px}
  .dg-img{max-width:380px;width:100%;border:1px solid var(--border);border-radius:8px;image-rendering:pixelated}
  @media(max-width:840px){
    .dg-dec-split{grid-template-columns:1fr}
    .dg-shot-list{border-right:0;border-bottom:1px solid var(--border-subtle);padding-right:0;padding-bottom:12px;max-height:220px}
  }
</style>
