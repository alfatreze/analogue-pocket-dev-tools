<script lang="ts">
  import { onMount } from 'svelte';
  import { open as pick, save as saveAs } from '@tauri-apps/plugin-dialog';
  import { Badge, Button, Tabs } from '@ui';
  import { errorMessage } from './backend';
  import ImageComposer from './ImageComposer.svelte';
  import { onFileDrop, zoneAt } from './dropTarget';
  import {
    pocketBinExportPng,
    pocketBinInspect,
    pocketImageBatchConvert,
    pocketImageReadDataUrl,
  } from './tau-api';
  import type { BatchItemResult, BinInspectResult, Fit, ImageSlot } from './types';

  let tab: 'create' | 'inspect' = 'create';
  const TABS = [
    { id: 'create', label: 'Create .bin', icon: 'image' },
    { id: 'inspect', label: 'Open .bin', icon: 'magnifying-glass' },
  ];

  const SLOTS: { id: ImageSlot; label: string; detail: string }[] = [
    { id: 'icon', label: 'Core icon', detail: '36 × 36' },
    { id: 'platform_banner', label: 'Platform banner', detail: '521 × 165' },
  ];
  const FITS: { id: Fit; label: string }[] = [
    { id: 'contain', label: 'Fit inside (keep proportions)' },
    { id: 'cover', label: 'Fill (crop the edges)' },
    { id: 'stretch', label: 'Stretch' },
  ];

  let slot: ImageSlot = 'icon';
  let source: { url: string; name: string; path?: string } | null = null;
  let error = '';
  let dragOver = false;

  // Batch
  let batchFit: Fit = 'contain';
  let batchSources: string[] = [];
  let batchDestDir = '';
  let batchResults: BatchItemResult[] = [];
  let batchBusy = false;

  // Open .bin
  let binPath = '';
  let inspectResult: BinInspectResult | null = null;
  let inspectError = '';
  let exportNotice = '';
  let inspectBusy = false;

  const baseName = (p: string) => p.split(/[\\/]/).pop() ?? p;

  async function loadPath(path: string) {
    error = '';
    try {
      if (/\.bin$/i.test(path)) {
        const res = await pocketBinInspect(path);
        slot = res.slot;
        source = { url: res.preview_data_url, name: baseName(path).replace(/\.bin$/i, '.png'), path };
      } else {
        source = { url: await pocketImageReadDataUrl(path), name: baseName(path), path };
      }
    } catch (e) {
      error = errorMessage(e);
    }
  }

  async function chooseSource() {
    const r = await pick({
      multiple: false,
      title: 'Choose a PNG, JPEG or Pocket .bin',
      filters: [{ name: 'Images and Pocket bitmaps', extensions: ['png', 'jpg', 'jpeg', 'bin'] }],
    });
    if (typeof r === 'string') await loadPath(r);
  }

  onMount(() =>
    onFileDrop((e) => {
      if (tab !== 'create') return;
      if (e.type === 'leave') dragOver = false;
      else if (e.type === 'over') dragOver = zoneAt(e.x, e.y) === 'image-source';
      else if (e.type === 'drop') {
        dragOver = false;
        if (zoneAt(e.x, e.y) === 'image-source' && e.paths[0]) void loadPath(e.paths[0]);
      }
    }),
  );

  async function pickBatchSources() {
    const r = await pick({
      multiple: true,
      title: 'Choose PNG or JPEG images to convert',
      filters: [{ name: 'Images', extensions: ['png', 'jpg', 'jpeg'] }],
    });
    if (Array.isArray(r)) {
      batchSources = r;
      batchResults = [];
    }
  }
  async function pickBatchDir() {
    const r = await pick({ directory: true, title: 'Choose the output folder for the .bin files' });
    if (typeof r === 'string') batchDestDir = r;
  }
  async function runBatch() {
    if (!batchSources.length || !batchDestDir.trim()) return;
    batchBusy = true;
    error = '';
    try {
      batchResults = await pocketImageBatchConvert(batchSources, batchDestDir.trim(), slot, batchFit);
    } catch (e) {
      error = errorMessage(e);
    } finally {
      batchBusy = false;
    }
  }

  async function chooseBin() {
    const r = await pick({
      multiple: false,
      title: 'Choose a Pocket .bin image',
      filters: [{ name: 'Pocket bitmap', extensions: ['bin'] }],
    });
    if (typeof r === 'string') {
      binPath = r;
      await inspectBin();
    }
  }
  async function inspectBin() {
    if (!binPath.trim()) return;
    inspectBusy = true;
    inspectError = '';
    exportNotice = '';
    try {
      inspectResult = await pocketBinInspect(binPath.trim());
    } catch (e) {
      inspectResult = null;
      inspectError = errorMessage(e);
    } finally {
      inspectBusy = false;
    }
  }
  async function exportPng() {
    if (!binPath.trim()) return;
    const out = await saveAs({
      title: 'Export PNG from Pocket .bin',
      defaultPath: binPath.trim().replace(/\.bin$/i, '.png'),
      filters: [{ name: 'PNG Image', extensions: ['png'] }],
    });
    if (!out) return;
    inspectBusy = true;
    inspectError = '';
    exportNotice = '';
    try {
      const res = await pocketBinExportPng(binPath.trim(), out);
      inspectResult = res;
      exportNotice = `Exported ${out} (${res.width}×${res.height}).`;
    } catch (e) {
      inspectError = errorMessage(e);
    } finally {
      inspectBusy = false;
    }
  }
  function editInspected() {
    if (!inspectResult) return;
    slot = inspectResult.slot;
    source = { url: inspectResult.preview_data_url, name: baseName(binPath).replace(/\.bin$/i, '.png'), path: binPath };
    tab = 'create';
  }
</script>

<section class="page converter" aria-labelledby="conv-title">
  <header>
    <div>
      <p class="eyebrow">POCKET IMAGES</p>
      <h1 id="conv-title">Icon &amp; Banner Editor</h1>
      <p class="lede">
        Place a picture on the exact Pocket canvas, then save it as <code>icon.bin</code> (36×36) or a platform
        <code>.bin</code> (521×165). What you see is what is written.
      </p>
    </div>
  </header>

  <Tabs items={TABS} value={tab} ariaLabel="Image tool mode" onChange={(id) => (tab = id as 'create' | 'inspect')} />

  {#if tab === 'create'}
    <div class="ic-top">
      <div class="ic-seg" role="group" aria-label="What are you making">
        {#each SLOTS as s}
          <button type="button" class:on={slot === s.id} aria-pressed={slot === s.id} on:click={() => (slot = s.id)}>
            <strong>{s.label}</strong><small>{s.detail}</small>
          </button>
        {/each}
      </div>
      <div class="ic-source">
        {#if source}<Badge tone="neutral">{source.name}</Badge>{/if}
        {#if source}<Button variant="ghost" on:click={chooseSource}>Change image…</Button>{/if}
      </div>
    </div>
    {#if error}<p class="ic-err" role="alert">{error}</p>{/if}

    <ImageComposer {slot} {source} {dragOver} onChoose={chooseSource} />

    <details class="ic-batch">
      <summary>Convert many images at once</summary>
      <p class="ic-sub">
        Each picture is placed automatically on the {slot === 'icon' ? 'icon' : 'banner'} canvas with the option below and saved as a
        <code>.bin</code>. Use the editor above when you want to position one yourself.
      </p>
      <div class="ic-row">
        <label class="ic-field">
          <span>Placement</span>
          <select bind:value={batchFit}>
            {#each FITS as f}<option value={f.id}>{f.label}</option>{/each}
          </select>
        </label>
        <Button variant="ghost" on:click={pickBatchSources}>Pick images{batchSources.length ? ` (${batchSources.length})` : ''}…</Button>
        <Button variant="ghost" on:click={pickBatchDir}>Output folder…</Button>
        <Button variant="primary" disabled={batchBusy || !batchSources.length || !batchDestDir.trim()} on:click={runBatch}>
          {batchBusy ? 'Converting…' : `Convert${batchSources.length ? ` ${batchSources.length}` : ''}`}
        </Button>
      </div>
      {#if batchDestDir}<p class="ic-sub">Saving to <code>{batchDestDir}</code></p>{/if}
      {#if batchResults.length}
        <ul class="ic-list" aria-label="Batch conversion results">
          {#each batchResults as item}
            <li>
              <span>{item.dest_path}</span>
              <Badge tone={item.ok ? 'accent' : 'danger'}>{item.ok ? `${item.preview?.bin_bytes ?? 0} B` : item.error ?? 'Failed'}</Badge>
            </li>
          {/each}
        </ul>
      {/if}
    </details>
  {:else}
    <div class="ic-inspect-pane">
      <div class="ic-row">
        <label class="ic-field ic-grow">
          <span>Pocket .bin file</span>
          <input autocorrect="off" autocapitalize="none" spellcheck={false} bind:value={binPath} placeholder="/path/to/icon.bin" on:keydown={(e) => e.key === 'Enter' && inspectBin()} />
        </label>
        <Button variant="ghost" on:click={chooseBin}>Choose .bin…</Button>
        <Button variant="primary" disabled={inspectBusy || !binPath.trim()} on:click={inspectBin}>Open</Button>
      </div>
      {#if inspectError}<p class="ic-err" role="alert">{inspectError}</p>{/if}
      {#if exportNotice}<p class="ic-ok" role="status">{exportNotice}</p>{/if}

      {#if inspectResult}
        <div class="ic-inspect-card">
          <div class="ic-frame" class:banner={inspectResult.slot === 'platform_banner'}>
            <img src={inspectResult.preview_data_url} alt="Decoded Analogue Pocket .bin output" />
          </div>
          <div class="ic-meta">
            <Badge tone="accent">{inspectResult.slot === 'icon' ? 'Core icon' : 'Platform banner'}</Badge>
            <Badge>{inspectResult.width} × {inspectResult.height} px</Badge>
            <Badge>{inspectResult.bin_bytes.toLocaleString()} bytes</Badge>
          </div>
          <div class="ic-row">
            <Button variant="primary" disabled={inspectBusy} on:click={editInspected}>Edit this image</Button>
            <Button variant="ghost" disabled={inspectBusy} on:click={exportPng}>Export PNG…</Button>
          </div>
        </div>
      {/if}
    </div>
  {/if}
</section>

<style>
  .ic-top{display:flex;justify-content:space-between;align-items:center;gap:14px;flex-wrap:wrap;padding:22px 0 14px}
  .ic-seg{display:inline-flex;gap:6px}
  .ic-seg button{display:grid;gap:1px;text-align:left;padding:8px 14px;background:var(--bg-surface);border:1px solid var(--border);border-radius:9px;cursor:pointer;font:inherit;color:var(--text)}
  .ic-seg button:hover{border-color:var(--border-strong)}
  .ic-seg button.on{border-color:var(--accent);background:var(--accent-soft-bg)}
  .ic-seg strong{font-size:13px;color:var(--text-strong)}
  .ic-seg small{font-size:11.5px;color:var(--text-muted)}
  .ic-source{display:flex;gap:10px;align-items:center}
  .ic-batch{border-top:1px solid var(--border-subtle);padding-top:18px;margin-top:28px;display:grid;gap:12px}
  .ic-batch summary{cursor:pointer;font-weight:600;font-size:13.5px}
  .ic-inspect-pane{padding-top:24px;display:grid;gap:18px;max-width:760px}
  .ic-field{display:grid;gap:6px;font-size:13px;font-weight:500;color:var(--text)}
  .ic-grow{flex:1;min-width:220px}
  .ic-row{display:flex;gap:10px;align-items:flex-end;flex-wrap:wrap}
  .ic-sub{color:var(--text-muted);font-size:12px;margin:0}
  .ic-frame{background:var(--bg-card);border:1px solid var(--border);border-radius:10px;padding:20px;display:flex;justify-content:center;align-items:center;min-height:140px;overflow:hidden}
  .ic-frame img{image-rendering:pixelated;filter:var(--lib-art-filter);max-width:100%;height:auto;display:block}
  .ic-frame:not(.banner) img{width:108px;height:108px}
  .ic-frame.banner{padding:0;min-height:0;display:block}
  .ic-frame.banner img{width:100%;height:auto;aspect-ratio:521/165;object-fit:contain}
  .ic-meta{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .ic-err{color:var(--danger-text);font-size:12.5px;margin:0}
  .ic-ok{color:var(--accent-soft-text);font-size:12.5px;margin:0}
  .ic-list{list-style:none;margin:0;padding:0;border-top:1px solid var(--border-subtle)}
  .ic-list li{display:flex;justify-content:space-between;gap:10px;padding:9px 0;border-bottom:1px solid var(--border-subtle);font-size:12.5px}
  .ic-inspect-card{display:grid;gap:14px;padding-top:12px;border-top:1px solid var(--border-subtle)}
</style>
