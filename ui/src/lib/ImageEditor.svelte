<script lang="ts">
  // Minimal pixel-accurate image editor for Pocket icons/banners. No dependencies: everything works on
  // ImageData with nearest-neighbour sampling, so small sprites are never smoothed or blurred.
  import { onMount, tick } from 'svelte';
  import { Button, Modal } from '@ui';

  export let src: string;
  export let targetW = 36;
  export let targetH = 36;
  export let targetLabel = 'Core Icon';
  export let busy = false;
  export let onSave: (pngDataUrl: string) => void;
  export let onCancel: () => void;

  type Tool = 'pencil' | 'eraser' | 'fill' | 'pick' | 'select';
  const TOOLS: { id: Tool; label: string; hint: string }[] = [
    { id: 'pencil', label: 'Pencil', hint: 'Draw with the chosen colour' },
    { id: 'eraser', label: 'Eraser', hint: 'Make pixels transparent (off on the Pocket)' },
    { id: 'fill', label: 'Fill', hint: 'Fill a region of the same colour' },
    { id: 'pick', label: 'Pick', hint: 'Take the colour of a pixel' },
    { id: 'select', label: 'Select', hint: 'Drag a rectangle, then Crop' },
  ];
  const MAX_SIDE = 2048;
  const MAX_UNDO = 50;

  let doc: ImageData | null = null;
  let undo: ImageData[] = [];
  let redo: ImageData[] = [];
  let canvas: HTMLCanvasElement;
  let tool: Tool = 'pencil';
  let color = '#ffffff';
  let brush = 1;
  let tolerance = 0;
  let zoom = 8;
  let showGrid = true;
  let pocketView = false;
  let brightness = 0;
  let contrast = 0;
  let threshold = 128;
  let resizeW = targetW;
  let resizeH = targetH;
  let sel: { x0: number; y0: number; x1: number; y1: number } | null = null;
  let loadError = '';

  $: docW = doc?.width ?? 0;
  $: docH = doc?.height ?? 0;
  $: dirtyAdjust = brightness !== 0 || contrast !== 0;
  $: if (canvas && doc) {
    void pocketView;
    void brightness;
    void contrast;
    render();
  }

  const clamp = (v: number) => (v < 0 ? 0 : v > 255 ? 255 : v);
  const cloneData = (d: ImageData) => new ImageData(new Uint8ClampedArray(d.data), d.width, d.height);

  function hexToRgb(hex: string): [number, number, number] {
    const n = parseInt(hex.replace('#', ''), 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }
  function rgbToHex(r: number, g: number, b: number) {
    return '#' + [r, g, b].map((v) => v.toString(16).padStart(2, '0')).join('');
  }

  onMount(() => {
    const img = new Image();
    img.onload = async () => {
      let w = img.naturalWidth;
      let h = img.naturalHeight;
      const k = Math.min(1, MAX_SIDE / Math.max(w, h));
      w = Math.max(1, Math.round(w * k));
      h = Math.max(1, Math.round(h * k));
      const c = document.createElement('canvas');
      c.width = w;
      c.height = h;
      const ctx = c.getContext('2d', { willReadFrequently: true })!;
      ctx.imageSmoothingEnabled = k < 1;
      ctx.drawImage(img, 0, 0, w, h);
      doc = ctx.getImageData(0, 0, w, h);
      zoom = Math.max(1, Math.min(32, Math.floor(Math.min(620 / w, 440 / h))));
      await tick();
    };
    img.onerror = () => (loadError = 'The image could not be opened.');
    img.src = src;
  });

  function render() {
    if (!doc || !canvas) return;
    if (canvas.width !== doc.width) canvas.width = doc.width;
    if (canvas.height !== doc.height) canvas.height = doc.height;
    const ctx = canvas.getContext('2d')!;
    if (!pocketView && !dirtyAdjust) {
      ctx.putImageData(doc, 0, 0);
      return;
    }
    const out = cloneData(doc);
    adjustInPlace(out, brightness, contrast);
    if (pocketView) {
      const d = out.data;
      for (let i = 0; i < d.length; i += 4) {
        const v = Math.round(((d[i] * 299 + d[i + 1] * 587 + d[i + 2] * 114) / 1000) * (d[i + 3] / 255));
        d[i] = d[i + 1] = d[i + 2] = v;
        d[i + 3] = 255;
      }
    }
    ctx.putImageData(out, 0, 0);
  }

  function adjustInPlace(img: ImageData, b: number, c: number) {
    if (b === 0 && c === 0) return;
    const f = 1 + c / 100;
    const add = b * 2.55;
    const d = img.data;
    for (let i = 0; i < d.length; i += 4) {
      d[i] = clamp((d[i] - 128) * f + 128 + add);
      d[i + 1] = clamp((d[i + 1] - 128) * f + 128 + add);
      d[i + 2] = clamp((d[i + 2] - 128) * f + 128 + add);
    }
  }

  function pushUndo() {
    if (!doc) return;
    undo = [...undo.slice(-(MAX_UNDO - 1)), cloneData(doc)];
    redo = [];
  }
  function commit(next: ImageData) {
    pushUndo();
    doc = next;
    sel = null;
  }
  function doUndo() {
    if (!undo.length || !doc) return;
    redo = [...redo, cloneData(doc)];
    doc = undo[undo.length - 1];
    undo = undo.slice(0, -1);
    sel = null;
  }
  function doRedo() {
    if (!redo.length || !doc) return;
    undo = [...undo, cloneData(doc)];
    doc = redo[redo.length - 1];
    redo = redo.slice(0, -1);
    sel = null;
  }

  // ---- whole-image operations
  function mapPixels(fn: (r: number, g: number, b: number, a: number) => [number, number, number, number]) {
    if (!doc) return;
    const out = cloneData(doc);
    const d = out.data;
    for (let i = 0; i < d.length; i += 4) {
      const [r, g, b, a] = fn(d[i], d[i + 1], d[i + 2], d[i + 3]);
      d[i] = r;
      d[i + 1] = g;
      d[i + 2] = b;
      d[i + 3] = a;
    }
    commit(out);
  }
  const invert = () => mapPixels((r, g, b, a) => [255 - r, 255 - g, 255 - b, a]);
  const grayscale = () =>
    mapPixels((r, g, b, a) => {
      const v = Math.round((r * 299 + g * 587 + b * 114) / 1000);
      return [v, v, v, a];
    });
  const makeThreshold = () =>
    mapPixels((r, g, b, a) => {
      const v = (r * 299 + g * 587 + b * 114) / 1000 >= threshold ? 255 : 0;
      return [v, v, v, a];
    });
  function bakeAdjust() {
    if (!doc || !dirtyAdjust) return;
    const out = cloneData(doc);
    adjustInPlace(out, brightness, contrast);
    brightness = 0;
    contrast = 0;
    commit(out);
  }

  function flip(horizontal: boolean) {
    if (!doc) return;
    const { width: w, height: h } = doc;
    const out = new ImageData(w, h);
    for (let y = 0; y < h; y++)
      for (let x = 0; x < w; x++) {
        const sx = horizontal ? w - 1 - x : x;
        const sy = horizontal ? y : h - 1 - y;
        out.data.set(doc.data.subarray((sy * w + sx) * 4, (sy * w + sx) * 4 + 4), (y * w + x) * 4);
      }
    commit(out);
  }
  function rotate(clockwise: boolean) {
    if (!doc) return;
    const { width: w, height: h } = doc;
    const out = new ImageData(h, w);
    for (let y = 0; y < h; y++)
      for (let x = 0; x < w; x++) {
        const nx = clockwise ? h - 1 - y : y;
        const ny = clockwise ? x : w - 1 - x;
        out.data.set(doc.data.subarray((y * w + x) * 4, (y * w + x) * 4 + 4), (ny * h + nx) * 4);
      }
    commit(out);
  }

  /** Nearest-neighbour scale of `src` into a `dw`×`dh` image, placed at (ox, oy) of a `cw`×`ch` canvas. */
  function scaleNearest(srcImg: ImageData, dw: number, dh: number, cw = dw, ch = dh, ox = 0, oy = 0) {
    const out = new ImageData(cw, ch);
    for (let y = 0; y < dh; y++) {
      const sy = Math.min(srcImg.height - 1, Math.floor(((y + 0.5) * srcImg.height) / dh));
      for (let x = 0; x < dw; x++) {
        const sx = Math.min(srcImg.width - 1, Math.floor(((x + 0.5) * srcImg.width) / dw));
        const tx = x + ox;
        const ty = y + oy;
        if (tx < 0 || ty < 0 || tx >= cw || ty >= ch) continue;
        out.data.set(srcImg.data.subarray((sy * srcImg.width + sx) * 4, (sy * srcImg.width + sx) * 4 + 4), (ty * cw + tx) * 4);
      }
    }
    return out;
  }
  function resizeStretch() {
    if (!doc) return;
    const w = Math.max(1, Math.min(MAX_SIDE, Math.round(resizeW)));
    const h = Math.max(1, Math.min(MAX_SIDE, Math.round(resizeH)));
    commit(scaleNearest(doc, w, h));
  }
  function fitInto() {
    if (!doc) return;
    const w = Math.max(1, Math.min(MAX_SIDE, Math.round(resizeW)));
    const h = Math.max(1, Math.min(MAX_SIDE, Math.round(resizeH)));
    const k = Math.min(w / doc.width, h / doc.height);
    const dw = Math.max(1, Math.round(doc.width * k));
    const dh = Math.max(1, Math.round(doc.height * k));
    commit(scaleNearest(doc, dw, dh, w, h, Math.floor((w - dw) / 2), Math.floor((h - dh) / 2)));
  }
  function setTargetSize() {
    resizeW = targetW;
    resizeH = targetH;
  }
  function cropToSelection() {
    if (!doc || !sel) return;
    const x0 = Math.min(sel.x0, sel.x1);
    const y0 = Math.min(sel.y0, sel.y1);
    const w = Math.abs(sel.x1 - sel.x0) + 1;
    const h = Math.abs(sel.y1 - sel.y0) + 1;
    const out = new ImageData(w, h);
    for (let y = 0; y < h; y++) {
      const from = ((y0 + y) * doc.width + x0) * 4;
      out.data.set(doc.data.subarray(from, from + w * 4), y * w * 4);
    }
    commit(out);
  }

  // ---- painting
  function pos(e: PointerEvent) {
    const r = canvas.getBoundingClientRect();
    return {
      x: Math.max(0, Math.min(docW - 1, Math.floor((e.clientX - r.left) / zoom))),
      y: Math.max(0, Math.min(docH - 1, Math.floor((e.clientY - r.top) / zoom))),
    };
  }
  function putPixel(x: number, y: number) {
    if (!doc) return;
    const [r, g, b] = hexToRgb(color);
    const half = Math.floor((brush - 1) / 2);
    for (let dy = 0; dy < brush; dy++)
      for (let dx = 0; dx < brush; dx++) {
        const px = x - half + dx;
        const py = y - half + dy;
        if (px < 0 || py < 0 || px >= doc.width || py >= doc.height) continue;
        const i = (py * doc.width + px) * 4;
        if (tool === 'eraser') {
          doc.data[i] = doc.data[i + 1] = doc.data[i + 2] = doc.data[i + 3] = 0;
        } else {
          doc.data[i] = r;
          doc.data[i + 1] = g;
          doc.data[i + 2] = b;
          doc.data[i + 3] = 255;
        }
      }
  }
  function line(x0: number, y0: number, x1: number, y1: number) {
    const dx = Math.abs(x1 - x0);
    const dy = -Math.abs(y1 - y0);
    const sx = x0 < x1 ? 1 : -1;
    const sy = y0 < y1 ? 1 : -1;
    let err = dx + dy;
    for (;;) {
      putPixel(x0, y0);
      if (x0 === x1 && y0 === y1) break;
      const e2 = 2 * err;
      if (e2 >= dy) {
        err += dy;
        x0 += sx;
      }
      if (e2 <= dx) {
        err += dx;
        y0 += sy;
      }
    }
  }
  function floodFill(x: number, y: number) {
    if (!doc) return;
    const out = cloneData(doc);
    const { width: w, height: h } = out;
    const d = out.data;
    const at = (px: number, py: number) => (py * w + px) * 4;
    const i0 = at(x, y);
    const target = [d[i0], d[i0 + 1], d[i0 + 2], d[i0 + 3]];
    const [r, g, b] = tool === 'eraser' ? [0, 0, 0] : hexToRgb(color);
    const a = 255;
    if (target[0] === r && target[1] === g && target[2] === b && target[3] === a && tolerance === 0) return;
    const same = (i: number) =>
      Math.abs(d[i] - target[0]) <= tolerance &&
      Math.abs(d[i + 1] - target[1]) <= tolerance &&
      Math.abs(d[i + 2] - target[2]) <= tolerance &&
      Math.abs(d[i + 3] - target[3]) <= tolerance;
    const seen = new Uint8Array(w * h);
    const stack = [x, y];
    while (stack.length) {
      const py = stack.pop()!;
      const px = stack.pop()!;
      if (px < 0 || py < 0 || px >= w || py >= h || seen[py * w + px]) continue;
      seen[py * w + px] = 1;
      const i = at(px, py);
      if (!same(i)) continue;
      d[i] = r;
      d[i + 1] = g;
      d[i + 2] = b;
      d[i + 3] = a;
      stack.push(px + 1, py, px - 1, py, px, py + 1, px, py - 1);
    }
    commit(out);
  }

  let dragging = false;
  let last = { x: 0, y: 0 };
  function onDown(e: PointerEvent) {
    if (!doc) return;
    const p = pos(e);
    if (tool === 'pick') {
      const i = (p.y * doc.width + p.x) * 4;
      if (doc.data[i + 3] > 0) color = rgbToHex(doc.data[i], doc.data[i + 1], doc.data[i + 2]);
      tool = 'pencil';
      return;
    }
    if (tool === 'fill') {
      floodFill(p.x, p.y);
      return;
    }
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    dragging = true;
    last = p;
    if (tool === 'select') {
      sel = { x0: p.x, y0: p.y, x1: p.x, y1: p.y };
      return;
    }
    pushUndo();
    putPixel(p.x, p.y);
    render();
  }
  function onMove(e: PointerEvent) {
    if (!dragging || !doc) return;
    const p = pos(e);
    if (tool === 'select' && sel) {
      sel = { ...sel, x1: p.x, y1: p.y };
      return;
    }
    line(last.x, last.y, p.x, p.y);
    last = p;
    render();
  }
  function onUp() {
    dragging = false;
  }

  function onKey(e: KeyboardEvent) {
    const mod = e.metaKey || e.ctrlKey;
    if (!mod || (e.target as HTMLElement | null)?.tagName === 'INPUT') return;
    if (e.key.toLowerCase() === 'z') {
      e.preventDefault();
      if (e.shiftKey) doRedo();
      else doUndo();
    } else if (e.key.toLowerCase() === 'y') {
      e.preventDefault();
      doRedo();
    }
  }

  function save() {
    if (!doc) return;
    bakeAdjust();
    const c = document.createElement('canvas');
    c.width = doc!.width;
    c.height = doc!.height;
    c.getContext('2d')!.putImageData(doc!, 0, 0);
    onSave(c.toDataURL('image/png'));
  }

  $: selStyle = sel
    ? `left:${Math.min(sel.x0, sel.x1) * zoom}px;top:${Math.min(sel.y0, sel.y1) * zoom}px;width:${(Math.abs(sel.x1 - sel.x0) + 1) * zoom}px;height:${(Math.abs(sel.y1 - sel.y0) + 1) * zoom}px`
    : '';
</script>

<svelte:window on:keydown={onKey} />

<Modal title="Edit image" eyebrow="POCKET IMAGE EDITOR" size="2xl" {busy} onClose={onCancel}>
  <div class="ie">
    <div class="ie-tools" role="toolbar" aria-label="Editor tools">
      <div class="ie-group">
        {#each TOOLS as t}
          <Button variant={tool === t.id ? 'primary' : 'ghost'} size="sm" title={t.hint} on:click={() => (tool = t.id)}>{t.label}</Button>
        {/each}
      </div>
      <label class="ie-inline">Colour <input type="color" bind:value={color} aria-label="Drawing colour" /></label>
      <label class="ie-inline">Brush <input type="number" min="1" max="8" bind:value={brush} aria-label="Brush size" /></label>
      <label class="ie-inline" title="Fill: how different a pixel may be and still be filled">Tolerance <input type="number" min="0" max="128" bind:value={tolerance} aria-label="Fill tolerance" /></label>
      <div class="ie-group">
        <Button variant="ghost" size="sm" disabled={!undo.length} on:click={doUndo}>Undo</Button>
        <Button variant="ghost" size="sm" disabled={!redo.length} on:click={doRedo}>Redo</Button>
      </div>
    </div>

    <div class="ie-main">
      <div class="ie-stage" aria-label="Image canvas">
        {#if loadError}
          <p class="ie-err" role="alert">{loadError}</p>
        {:else}
          <div class="ie-wrap" style={`width:${docW * zoom}px;height:${docH * zoom}px`}>
            <canvas
              bind:this={canvas}
              class="ie-canvas"
              class:checker={!pocketView}
              style={`width:${docW * zoom}px;height:${docH * zoom}px`}
              on:pointerdown={onDown}
              on:pointermove={onMove}
              on:pointerup={onUp}
              on:pointercancel={onUp}
            ></canvas>
            {#if showGrid && zoom >= 6}
              <div class="ie-grid" style={`background-size:${zoom}px ${zoom}px`}></div>
            {/if}
            {#if sel}<div class="ie-sel" style={selStyle}></div>{/if}
          </div>
        {/if}
      </div>

      <aside class="ie-side">
        <section>
          <h3>View</h3>
          <label class="ie-inline">Zoom <input type="range" min="1" max="32" bind:value={zoom} aria-label="Zoom" /> <span>{zoom}×</span></label>
          <label class="ie-check"><input type="checkbox" bind:checked={showGrid} /> Pixel grid</label>
          <label class="ie-check" title="Shows what the Pocket receives: brightness × opacity, white = on"><input type="checkbox" bind:checked={pocketView} /> Pocket view (white = on)</label>
          <small>{docW} × {docH} px · target {targetLabel} {targetW} × {targetH}</small>
        </section>

        <section>
          <h3>Transform</h3>
          <div class="ie-group wrap">
            <Button variant="ghost" size="sm" on:click={() => flip(true)}>Flip ↔</Button>
            <Button variant="ghost" size="sm" on:click={() => flip(false)}>Flip ↕</Button>
            <Button variant="ghost" size="sm" on:click={() => rotate(false)}>Rotate ⟲</Button>
            <Button variant="ghost" size="sm" on:click={() => rotate(true)}>Rotate ⟳</Button>
            <Button variant="ghost" size="sm" disabled={!sel} on:click={cropToSelection}>Crop to selection</Button>
          </div>
          <div class="ie-group">
            <input type="number" min="1" max={MAX_SIDE} bind:value={resizeW} aria-label="Resize width" />
            <span>×</span>
            <input type="number" min="1" max={MAX_SIDE} bind:value={resizeH} aria-label="Resize height" />
            <Button variant="ghost" size="sm" on:click={setTargetSize}>Target</Button>
          </div>
          <div class="ie-group wrap">
            <Button variant="ghost" size="sm" title="Nearest-neighbour; the picture is stretched to this size" on:click={resizeStretch}>Stretch</Button>
            <Button variant="ghost" size="sm" title="Nearest-neighbour; keeps the shape, empty space is transparent" on:click={fitInto}>Fit inside</Button>
          </div>
        </section>

        <section>
          <h3>Colour</h3>
          <div class="ie-group wrap">
            <Button variant="ghost" size="sm" title="Swap light and dark" on:click={invert}>Invert</Button>
            <Button variant="ghost" size="sm" on:click={grayscale}>Grayscale</Button>
          </div>
          <label class="ie-inline">Brightness <input type="range" min="-100" max="100" bind:value={brightness} /> <span>{brightness}</span></label>
          <label class="ie-inline">Contrast <input type="range" min="-100" max="100" bind:value={contrast} /> <span>{contrast}</span></label>
          <Button variant="ghost" size="sm" disabled={!dirtyAdjust} on:click={bakeAdjust}>Apply brightness / contrast</Button>
          <div class="ie-group">
            <input type="number" min="0" max="255" bind:value={threshold} aria-label="Threshold" />
            <Button variant="ghost" size="sm" title="Pure black and white at this brightness" on:click={makeThreshold}>Black / white</Button>
          </div>
        </section>
      </aside>
    </div>
  </div>

  <svelte:fragment slot="footer">
    <Button variant="ghost" disabled={busy} on:click={onCancel}>Cancel</Button>
    <Button variant="primary" disabled={busy || !doc} on:click={save}>{busy ? 'Saving…' : 'Use edited image'}</Button>
  </svelte:fragment>
</Modal>

<style>
  .ie { display: grid; gap: 12px; }
  .ie-tools { display: flex; flex-wrap: wrap; gap: 10px 16px; align-items: center; }
  .ie-group { display: flex; gap: 6px; align-items: center; }
  .ie-group.wrap { flex-wrap: wrap; }
  .ie-inline { display: inline-flex; gap: 6px; align-items: center; font-size: 12.5px; }
  .ie-inline input[type='number'], .ie-group input[type='number'] { width: 64px; }
  .ie-check { display: flex; gap: 6px; align-items: center; font-size: 12.5px; }
  .ie-main { display: grid; grid-template-columns: minmax(0, 1fr) 250px; gap: 16px; align-items: start; }
  .ie-stage { min-height: 300px; max-height: 62vh; overflow: auto; padding: 12px; border: 1px solid var(--border-subtle); border-radius: var(--ctrl-radius); background: var(--bg-subtle); display: grid; place-items: center; }
  .ie-wrap { position: relative; flex: none; }
  .ie-canvas { display: block; image-rendering: pixelated; cursor: crosshair; touch-action: none; background: #000; }
  .ie-canvas.checker { background: repeating-conic-gradient(#8884 0% 25%, #fff2 0% 50%) 0 0 / 16px 16px; }
  .ie-grid { position: absolute; inset: 0; pointer-events: none; background-image: linear-gradient(to right, #8886 1px, transparent 1px), linear-gradient(to bottom, #8886 1px, transparent 1px); }
  .ie-sel { position: absolute; pointer-events: none; border: 1px dashed var(--accent, #4af); box-sizing: border-box; background: #4af2; }
  .ie-side { display: grid; gap: 14px; }
  .ie-side section { display: grid; gap: 8px; }
  .ie-side h3 { margin: 0; font-size: 11px; text-transform: uppercase; letter-spacing: 0.05em; color: var(--text-muted); }
  .ie-side small { color: var(--text-muted); font-size: 11.5px; }
  .ie-err { color: var(--danger, #c33); }
  @media (max-width: 900px) { .ie-main { grid-template-columns: 1fr; } }
</style>
