<script lang="ts">
  import { open as pick, save as saveAs } from '@tauri-apps/plugin-dialog';
  import { Badge, Button, EmptyState, Tabs } from '@ui';
  import { errorMessage } from './backend';
  import {
    pocketBinExportPng,
    pocketBinInspect,
    pocketImageBatchConvert,
    pocketImageConvert,
    pocketImagePreview,
  } from './tau-api';
  import type {
    BatchItemResult,
    BinInspectResult,
    Fit,
    ImageConvertPreview,
    ImageSlot,
  } from './types';

  let tab: 'encode' | 'inspect' = 'encode';
  const TABS = [
    { id: 'encode', label: 'PNG / JPEG → Pocket .bin' },
    { id: 'inspect', label: 'Inspect & Export .bin → PNG' },
  ];

  const SLOTS: { id: ImageSlot; label: string; detail: string }[] = [
    { id: 'icon', label: 'Core Icon (icon.bin)', detail: '36×36 monochrome (2,592 bytes)' },
    {
      id: 'platform_banner',
      label: 'Platform Banner (<platform>.bin)',
      detail: '521×165 monochrome (171,930 bytes)',
    },
  ];
  const FITS: { id: Fit; label: string }[] = [
    { id: 'contain', label: 'Contain (letterbox / pillbox)' },
    { id: 'cover', label: 'Cover (crop to fill)' },
    { id: 'stretch', label: 'Stretch' },
  ];

  // Encode state
  let slot: ImageSlot = 'icon';
  let fit: Fit = 'contain';
  let sourcePath = '';
  let destPath = '';
  let preview: ImageConvertPreview | null = null;
  let convertNotice = '';
  let error = '';
  let busy = false;

  // Batch state
  let batchSources: string[] = [];
  let batchDestDir = '';
  let batchResults: BatchItemResult[] = [];

  // Inspect state
  let binPath = '';
  let inspectResult: BinInspectResult | null = null;
  let inspectError = '';
  let exportNotice = '';

  async function chooseSource() {
    const r = await pick({
      multiple: false,
      title: 'Choose PNG or JPEG image',
      filters: [{ name: 'Images', extensions: ['png', 'jpg', 'jpeg'] }],
    });
    if (typeof r === 'string') {
      sourcePath = r;
      if (!destPath) {
        destPath = slot === 'icon' ? r.replace(/\.[^.]+$/, '.icon.bin') : r.replace(/\.[^.]+$/, '.bin');
      }
      await refreshPreview();
    }
  }

  async function refreshPreview() {
    if (!sourcePath.trim()) {
      preview = null;
      return;
    }
    busy = true;
    error = '';
    convertNotice = '';
    try {
      preview = await pocketImagePreview(sourcePath.trim(), slot, fit);
    } catch (e) {
      preview = null;
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function convertOne() {
    if (!sourcePath.trim()) return;
    let out = destPath.trim();
    if (!out) {
      const picked = await saveAs({
        title: 'Save Analogue Pocket .bin',
        defaultPath: slot === 'icon' ? 'icon.bin' : 'platform.bin',
        filters: [{ name: 'Pocket bitmap', extensions: ['bin'] }],
      });
      if (!picked) return;
      out = picked;
      destPath = out;
    }
    busy = true;
    error = '';
    convertNotice = '';
    try {
      const res = await pocketImageConvert(sourcePath.trim(), out, slot, fit);
      preview = res;
      convertNotice = `Saved ${out} (${res.width}×${res.height}, ${res.bin_bytes} bytes).`;
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function pickBatchSources() {
    const r = await pick({
      multiple: true,
      title: 'Choose PNG or JPEG images to batch convert',
      filters: [{ name: 'Images', extensions: ['png', 'jpg', 'jpeg'] }],
    });
    if (Array.isArray(r)) {
      batchSources = r;
      batchResults = [];
    }
  }

  async function pickBatchDir() {
    const r = await pick({ directory: true, title: 'Choose output folder for .bin files' });
    if (typeof r === 'string') batchDestDir = r;
  }

  async function runBatch() {
    if (!batchSources.length || !batchDestDir.trim()) return;
    busy = true;
    error = '';
    try {
      batchResults = await pocketImageBatchConvert(batchSources, batchDestDir.trim(), slot, fit);
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function chooseBin() {
    const r = await pick({
      multiple: false,
      title: 'Choose Pocket .bin image',
      filters: [{ name: 'Pocket bitmap', extensions: ['bin'] }],
    });
    if (typeof r === 'string') {
      binPath = r;
      await inspectBin();
    }
  }

  async function inspectBin() {
    if (!binPath.trim()) return;
    busy = true;
    inspectError = '';
    exportNotice = '';
    try {
      inspectResult = await pocketBinInspect(binPath.trim());
    } catch (e) {
      inspectResult = null;
      inspectError = errorMessage(e);
    } finally {
      busy = false;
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
    busy = true;
    inspectError = '';
    exportNotice = '';
    try {
      const res = await pocketBinExportPng(binPath.trim(), out);
      inspectResult = res;
      exportNotice = `Exported ${out} (${res.width}×${res.height}).`;
    } catch (e) {
      inspectError = errorMessage(e);
    } finally {
      busy = false;
    }
  }
</script>

<section class="page converter" aria-labelledby="conv-title">
  <header>
    <div>
      <p class="eyebrow">POCKET IMAGE CONVERTER</p>
      <h1 id="conv-title">Monochrome .bin Converter</h1>
      <p class="lede">
        Convert PNG or JPEG images into Analogue Pocket monochrome 16bpp column-rotated bitmaps
        (<code>icon.bin</code> 36×36 or <code>Platforms/_images/&lt;platform&gt;.bin</code> 521×165),
        or inspect and export existing <code>.bin</code> files back to PNG.
      </p>
    </div>
  </header>

  <Tabs items={TABS} value={tab} ariaLabel="Image converter mode" onChange={(id) => (tab = id as 'encode' | 'inspect')} />

  {#if tab === 'encode'}
    <div class="ic-grid">
      <div class="ic-form">
        <div class="ic-field">
          <span>Target Pocket slot</span>
          <div class="ic-radios">
            {#each SLOTS as s}
              <label class="ic-radio">
                <input
                  type="radio"
                  name="slot"
                  value={s.id}
                  checked={slot === s.id}
                  on:change={() => {
                    slot = s.id;
                    void refreshPreview();
                  }}
                />
                <span>
                  <strong>{s.label}</strong>
                  <small>{s.detail}</small>
                </span>
              </label>
            {/each}
          </div>
        </div>

        <label class="ic-field">
          <span>Scaling / fit mode</span>
          <select bind:value={fit} on:change={refreshPreview}>
            {#each FITS as f}
              <option value={f.id}>{f.label}</option>
            {/each}
          </select>
        </label>

        <div class="ic-row">
          <label class="ic-field ic-grow">
            <span>Source image (PNG or JPEG)</span>
            <input bind:value={sourcePath} placeholder="/path/to/artwork.png" on:change={refreshPreview} />
          </label>
          <Button variant="ghost" on:click={chooseSource}>Choose image…</Button>
        </div>

        <div class="ic-row">
          <label class="ic-field ic-grow">
            <span>Output .bin path</span>
            <input bind:value={destPath} placeholder="icon.bin or platform.bin" />
          </label>
          <Button variant="primary" disabled={busy || !sourcePath.trim()} on:click={convertOne}>
            {busy ? 'Converting…' : 'Convert & Save .bin'}
          </Button>
        </div>

        {#if error}<p class="ic-err" role="alert">{error}</p>{/if}
        {#if convertNotice}<p class="ic-ok" role="status">{convertNotice}</p>{/if}
      </div>

      <div class="ic-preview">
        <h2>Quantized Pocket Preview</h2>
        {#if preview}
          <div class="ic-frame" class:banner={preview.slot === 'platform_banner'}>
            <img src={preview.preview_data_url} alt="Converted Analogue Pocket monochrome preview" />
          </div>
          <div class="ic-meta">
            <Badge tone="accent">{preview.width} × {preview.height} px</Badge>
            <Badge>{preview.bin_bytes.toLocaleString()} bytes</Badge>
          </div>
        {:else}
          <EmptyState
            title="No image selected"
            description="Choose a PNG or JPEG image to preview the exact monochrome output written to the Pocket .bin file."
          />
        {/if}
      </div>
    </div>

    <section class="ic-batch" aria-labelledby="batch-title">
      <div class="ic-batch-head">
        <div>
          <h2 id="batch-title">Batch Convert Folder / Files</h2>
          <p class="ic-sub">Convert multiple PNG/JPEG files at once into the selected slot format and fit mode.</p>
        </div>
        <div class="ic-row">
          <Button variant="ghost" on:click={pickBatchSources}>Pick images ({batchSources.length})…</Button>
          <Button variant="ghost" on:click={pickBatchDir}>Output folder…</Button>
          <Button variant="primary" disabled={busy || !batchSources.length || !batchDestDir.trim()} on:click={runBatch}>
            Convert {batchSources.length || ''}
          </Button>
        </div>
      </div>
      {#if batchDestDir}<p class="ic-sub">Output directory: <code>{batchDestDir}</code></p>{/if}
      {#if batchResults.length}
        <ul class="ic-list" aria-label="Batch conversion results">
          {#each batchResults as item}
            <li>
              <span>{item.dest_path}</span>
              <Badge tone={item.ok ? 'accent' : 'danger'}>
                {item.ok ? `${item.preview?.bin_bytes ?? 0} B` : item.error ?? 'Failed'}
              </Badge>
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {:else}
    <div class="ic-form">
      <div class="ic-row">
        <label class="ic-field ic-grow">
          <span>Pocket .bin file (36×36 icon.bin or 521×165 platform.bin)</span>
          <input bind:value={binPath} placeholder="/path/to/icon.bin" on:keydown={(e) => e.key === 'Enter' && inspectBin()} />
        </label>
        <Button variant="ghost" on:click={chooseBin}>Choose .bin…</Button>
        <Button variant="primary" disabled={busy || !binPath.trim()} on:click={inspectBin}>Inspect</Button>
      </div>
      {#if inspectError}<p class="ic-err" role="alert">{inspectError}</p>{/if}
      {#if exportNotice}<p class="ic-ok" role="status">{exportNotice}</p>{/if}

      {#if inspectResult}
        <div class="ic-inspect-card">
          <div class="ic-frame" class:banner={inspectResult.slot === 'platform_banner'}>
            <img src={inspectResult.preview_data_url} alt="Decoded Analogue Pocket .bin output" />
          </div>
          <div class="ic-meta">
            <Badge tone="accent">{inspectResult.slot === 'icon' ? 'Core Icon' : 'Platform Banner'}</Badge>
            <Badge>{inspectResult.width} × {inspectResult.height} px</Badge>
            <Badge>{inspectResult.bin_bytes.toLocaleString()} bytes</Badge>
            <Button variant="primary" disabled={busy} on:click={exportPng}>Export PNG…</Button>
          </div>
        </div>
      {/if}
    </div>
  {/if}
</section>

<style>
  .ic-grid{display:grid;grid-template-columns:1.2fr .9fr;gap:18px;margin-top:16px;align-items:start}
  .ic-form,.ic-preview,.ic-batch{background:var(--bg-surface);border:1px solid var(--border);border-radius:12px;padding:16px;display:grid;gap:12px}
  .ic-batch{margin-top:18px}
  .ic-batch-head{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap}
  .ic-field{display:grid;gap:6px;font-size:12.5px;color:var(--text-secondary)}
  .ic-grow{flex:1;min-width:220px}
  .ic-row{display:flex;gap:10px;align-items:flex-end;flex-wrap:wrap}
  .ic-radios{display:grid;gap:8px}
  .ic-radio{display:flex;gap:10px;align-items:flex-start;padding:9px 11px;border:1px solid var(--border);border-radius:9px;cursor:pointer}
  .ic-radio strong{display:block;color:var(--text-primary);font-size:13px}
  .ic-radio small,.ic-sub{color:var(--text-muted);font-size:12px;margin:0}
  .ic-preview h2,.ic-batch h2{margin:0;font-size:14px}
  .ic-frame{background:#111;border:1px solid var(--border);border-radius:10px;padding:20px;display:flex;justify-content:center;align-items:center;min-height:140px}
  .ic-frame img{image-rendering:pixelated;max-width:100%;height:auto}
  .ic-frame:not(.banner) img{width:108px;height:108px}
  .ic-meta{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .ic-err{color:var(--danger-text);font-size:12.5px;margin:0}
  .ic-ok{color:var(--accent-soft-text);font-size:12.5px;margin:0}
  .ic-list{list-style:none;margin:0;padding:0;border:1px solid var(--border);border-radius:9px}
  .ic-list li{display:flex;justify-content:space-between;gap:10px;padding:8px 12px;border-bottom:1px solid var(--border);font-size:12.5px}
  .ic-list li:last-child{border:0}
  .ic-inspect-card{display:grid;gap:12px;padding-top:6px}
  @media(max-width:900px){.ic-grid{grid-template-columns:1fr}}
</style>
