<script lang="ts">
  // Pocket image composer: the canvas is the exact output size (36×36 icon or 521×165 banner). The source picture is
  // placed on it: drag to move, scroll or use the controls to scale, and what is shown is what is written to the .bin.
  import { onDestroy, onMount, tick } from 'svelte';
  import { save as saveAs } from '@tauri-apps/plugin-dialog';
  import { Badge, Button } from '@ui';
  import { errorMessage } from './backend';
  import { pocketImageConvertDataUrl, pocketImageSavePng } from './tau-api';
  import type { ImageSlot } from './types';

  export let slot: ImageSlot = 'icon';
  /** The picture to place. `path` is only used to suggest where to save. */
  export let source: { url: string; name: string; path?: string } | null = null;
  export let dragOver = false;
  export let onChoose: () => void = () => {};

  type Tool = 'move' | 'pencil' | 'eraser';
  type Placement = { cx: number; cy: number; sx: number; sy: number; rot: number; flipH: boolean; flipV: boolean };
  type Look = { invert: boolean; brightness: number; contrast: number; bw: boolean; threshold: number; smooth: boolean };
  type Snap = { pl: Placement; look: Look; paint: Uint8ClampedArray; erased: Uint8Array; gen: number };

  const defaultLook = (): Look => ({ invert: false, brightness: 0, contrast: 0, bw: false, threshold: 128, smooth: true });
  const MIN_SCALE = 0.005;
  const MAX_SCALE = 64;
  const MAX_HISTORY = 60;

  let img: HTMLImageElement | null = null;
  let loadedUrl = '';
  let loadError = '';
  let pl: Placement = { cx: 0, cy: 0, sx: 1, sy: 1, rot: 0, flipH: false, flipV: false };
  let look: Look = defaultLook();
  let lockAspect = true;
  let tool: Tool = 'move';
  let color = '#ffffff';
  let brush = 1;
  let pocketView = true;
  let zoomUser: number | null = null;
  let stageW = 640;

  let paint = new Uint8ClampedArray(0);
  let erased = new Uint8Array(0);
  let paintGen = 0;

  let hist: Snap[] = [];
  let hi = -1;

  let dc: HTMLCanvasElement | undefined;
  let thumb: HTMLCanvasElement | undefined;
  const layer = typeof document !== 'undefined' ? document.createElement('canvas') : (null as unknown as HTMLCanvasElement);
  const mips = new Map<number, HTMLCanvasElement>();

  let notice = '';
  let error = '';
  let busy = false;
  let lastBin = '';

  $: W = slot === 'icon' ? 36 : 521;
  $: H = slot === 'icon' ? 36 : 165;
  $: M = Math.round(Math.min(40, Math.max(W, H) * 0.3));
  $: autoZoom = Math.max(1, Math.min(24, Math.floor(Math.min((stageW - 24) / (W + 2 * M), 440 / (H + 2 * M)))));
  $: zoom = zoomUser ?? autoZoom;
  $: srcW = img?.naturalWidth ?? 1;
  $: srcH = img?.naturalHeight ?? 1;
  $: odd = pl.rot % 2 === 1;
  $: boxW = odd ? srcH * pl.sy : srcW * pl.sx;
  $: boxH = odd ? srcW * pl.sx : srcH * pl.sy;
  $: uniform = Math.abs(pl.sx - pl.sy) < 1e-9;
  $: pct = pl.sx * 100;
  $: scaleSlider = Math.log(Math.max(MIN_SCALE, Math.min(MAX_SCALE, pl.sx)));
  $: canUndo = hi > 0;
  $: canRedo = hi < hist.length - 1;
  $: hasTouchUps = (void paintGen, paint.some((v, i) => i % 4 === 3 && v > 0) || erased.some((v) => v > 0));

  let lastSlot: ImageSlot = slot;
  $: if (slot !== lastSlot) {
    lastSlot = slot;
    allocLayers();
    if (img) fit('contain');
    resetHistory();
  }
  $: if (source && source.url !== loadedUrl) loadImage(source.url);
  $: if (!source && loadedUrl) {
    loadedUrl = '';
    img = null;
  }
  $: {
    void [pl, look, paintGen, pocketView, zoom, W, H, img];
    scheduleRender();
  }

  const clamp = (v: number, lo: number, hi2: number) => Math.min(hi2, Math.max(lo, v));
  const round1 = (v: number) => Math.round(v * 10) / 10;

  function allocLayers() {
    paint = new Uint8ClampedArray(W * H * 4);
    erased = new Uint8Array(W * H);
    paintGen++;
  }

  function loadImage(url: string) {
    loadError = '';
    const el = new Image();
    el.onload = () => {
      mips.clear();
      img = el;
      loadedUrl = url;
      look = defaultLook();
      tool = 'move';
      allocLayers();
      pl = { cx: W / 2, cy: H / 2, sx: 1, sy: 1, rot: 0, flipH: false, flipV: false };
      fit('contain');
      resetHistory();
    };
    el.onerror = () => {
      loadError = 'That image could not be opened.';
      loadedUrl = url;
    };
    el.src = url;
  }

  // ---- placement
  function fit(mode: 'contain' | 'cover' | 'stretch') {
    if (!img) return;
    // Read the picture's own size: the reactive srcW/srcH may not have caught up when this runs right after loading.
    const iw = img.naturalWidth;
    const ih = img.naturalHeight;
    const bw = pl.rot % 2 ? ih : iw;
    const bh = pl.rot % 2 ? iw : ih;
    let sx: number;
    let sy: number;
    if (mode === 'stretch') {
      sx = pl.rot % 2 ? H / iw : W / iw;
      sy = pl.rot % 2 ? W / ih : H / ih;
      lockAspect = false;
    } else {
      const s = mode === 'contain' ? Math.min(W / bw, H / bh) : Math.max(W / bw, H / bh);
      sx = sy = s;
      lockAspect = true;
    }
    pl = { ...pl, cx: W / 2, cy: H / 2, sx, sy };
  }
  function setUniform(s: number) {
    const k = clamp(s, MIN_SCALE, MAX_SCALE) / pl.sx;
    pl = { ...pl, sx: pl.sx * k, sy: pl.sy * k };
  }
  function setPercent(v: number) {
    if (Number.isFinite(v) && v > 0) setUniform(v / 100);
  }
  function setBoxW(v: number) {
    if (!(v > 0)) return;
    const ratio = v / boxW;
    if (odd) pl = { ...pl, sy: pl.sy * ratio, sx: lockAspect ? pl.sx * ratio : pl.sx };
    else pl = { ...pl, sx: pl.sx * ratio, sy: lockAspect ? pl.sy * ratio : pl.sy };
  }
  function setBoxH(v: number) {
    if (!(v > 0)) return;
    const ratio = v / boxH;
    if (odd) pl = { ...pl, sx: pl.sx * ratio, sy: lockAspect ? pl.sy * ratio : pl.sy };
    else pl = { ...pl, sy: pl.sy * ratio, sx: lockAspect ? pl.sx * ratio : pl.sx };
  }
  function setX(v: number) {
    if (Number.isFinite(v)) pl = { ...pl, cx: v + boxW / 2 };
  }
  function setY(v: number) {
    if (Number.isFinite(v)) pl = { ...pl, cy: v + boxH / 2 };
  }
  function center() {
    pl = { ...pl, cx: W / 2, cy: H / 2 };
  }
  function actualSize() {
    setUniform(1);
  }
  function rotate() {
    pl = { ...pl, rot: (pl.rot + 1) % 4 };
  }
  function resetAll() {
    if (!img) return;
    look = defaultLook();
    allocLayers();
    pl = { ...pl, rot: 0, flipH: false, flipV: false };
    fit('contain');
    recordSoon();
  }

  // ---- compositing
  function pickSource(): HTMLImageElement | HTMLCanvasElement {
    if (!img) throw new Error('no image');
    const s = Math.min(Math.abs(pl.sx), Math.abs(pl.sy));
    if (!look.smooth || s >= 0.5) return img;
    const n = Math.max(0, Math.ceil(-Math.log2(s)) - 1);
    if (n === 0) return img;
    let cached = mips.get(n);
    if (!cached) {
      let prev: CanvasImageSource = img;
      let w = img.naturalWidth;
      let h = img.naturalHeight;
      for (let i = 0; i < n; i++) {
        w = Math.max(1, Math.round(w / 2));
        h = Math.max(1, Math.round(h / 2));
        const c = document.createElement('canvas');
        c.width = w;
        c.height = h;
        const cx = c.getContext('2d')!;
        cx.imageSmoothingEnabled = true;
        cx.imageSmoothingQuality = 'high';
        cx.drawImage(prev, 0, 0, w, h);
        prev = c;
        cached = c;
      }
      mips.set(n, cached!);
    }
    return cached!;
  }

  function drawPlaced(ctx: CanvasRenderingContext2D, ox: number, oy: number, alpha: number) {
    if (!img) return;
    const src = pickSource();
    ctx.save();
    ctx.globalAlpha = alpha;
    ctx.imageSmoothingEnabled = look.smooth;
    ctx.imageSmoothingQuality = 'high';
    ctx.translate(ox + pl.cx, oy + pl.cy);
    ctx.scale(pl.flipH ? -1 : 1, pl.flipV ? -1 : 1);
    ctx.rotate((pl.rot * Math.PI) / 2);
    ctx.scale(pl.sx, pl.sy);
    ctx.drawImage(src, -srcW / 2, -srcH / 2, srcW, srcH);
    ctx.restore();
  }

  function hexToRgb(hex: string): [number, number, number] {
    const n = parseInt(hex.replace('#', ''), 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }

  /** The output picture: the placed image with the look applied, then the touch-ups. Exactly what is written. */
  function compose(): ImageData {
    layer.width = W;
    layer.height = H;
    const lctx = layer.getContext('2d', { willReadFrequently: true })!;
    lctx.clearRect(0, 0, W, H);
    drawPlaced(lctx, 0, 0, 1);
    const out = lctx.getImageData(0, 0, W, H);
    const d = out.data;
    const f = 1 + look.contrast / 100;
    const add = look.brightness * 2.55;
    const adjust = look.contrast !== 0 || look.brightness !== 0;
    for (let i = 0; i < d.length; i += 4) {
      let r = d[i];
      let g = d[i + 1];
      let b = d[i + 2];
      if (adjust) {
        r = clamp((r - 128) * f + 128 + add, 0, 255);
        g = clamp((g - 128) * f + 128 + add, 0, 255);
        b = clamp((b - 128) * f + 128 + add, 0, 255);
      }
      if (look.bw) {
        const v = (r * 299 + g * 587 + b * 114) / 1000 >= look.threshold ? 255 : 0;
        r = g = b = v;
      }
      if (look.invert) {
        r = 255 - r;
        g = 255 - g;
        b = 255 - b;
      }
      const px = i >> 2;
      if (erased[px]) {
        d[i] = d[i + 1] = d[i + 2] = d[i + 3] = 0;
      } else if (paint[i + 3] > 0) {
        d[i] = paint[i];
        d[i + 1] = paint[i + 1];
        d[i + 2] = paint[i + 2];
        d[i + 3] = 255;
      } else {
        d[i] = r;
        d[i + 1] = g;
        d[i + 2] = b;
      }
    }
    return out;
  }

  /** What the Pocket receives: brightness times opacity, white = on. */
  function toPocket(out: ImageData): ImageData {
    const d = out.data;
    const res = new ImageData(out.width, out.height);
    for (let i = 0; i < d.length; i += 4) {
      const v = Math.round(((d[i] * 299 + d[i + 1] * 587 + d[i + 2] * 114) / 1000) * (d[i + 3] / 255));
      res.data[i] = res.data[i + 1] = res.data[i + 2] = v;
      res.data[i + 3] = 255;
    }
    return res;
  }

  let raf = 0;
  function scheduleRender() {
    if (raf || typeof requestAnimationFrame === 'undefined') return;
    raf = requestAnimationFrame(() => {
      raf = 0;
      render();
    });
  }
  function render() {
    if (!img || !dc) return;
    const tw = W + 2 * M;
    const th = H + 2 * M;
    if (dc.width !== tw) dc.width = tw;
    if (dc.height !== th) dc.height = th;
    const ctx = dc.getContext('2d')!;
    ctx.clearRect(0, 0, tw, th);
    drawPlaced(ctx, M, M, 0.3); // the part outside the output, dimmed
    const out = compose();
    const shown = pocketView ? toPocket(out) : out;
    ctx.putImageData(shown, M, M);
    if (thumb) {
      if (thumb.width !== W) thumb.width = W;
      if (thumb.height !== H) thumb.height = H;
      thumb.getContext('2d')!.putImageData(shown, 0, 0);
    }
  }

  // ---- history
  function snap(): Snap {
    return { pl: { ...pl }, look: { ...look }, paint: paint.slice(), erased: erased.slice(), gen: paintGen };
  }
  function resetHistory() {
    hist = [snap()];
    hi = 0;
  }
  function record() {
    if (!img) return;
    const last = hist[hi];
    if (last && last.gen === paintGen && JSON.stringify(last.pl) === JSON.stringify(pl) && JSON.stringify(last.look) === JSON.stringify(look)) return;
    hist = [...hist.slice(0, hi + 1), snap()].slice(-MAX_HISTORY);
    hi = hist.length - 1;
  }
  const recordSoon = () => void tick().then(record);
  function restore(s: Snap) {
    pl = { ...s.pl };
    look = { ...s.look };
    paint = s.paint.slice();
    erased = s.erased.slice();
    paintGen = s.gen + 1;
  }
  function undo() {
    if (hi <= 0) return;
    hi--;
    restore(hist[hi]);
  }
  function redo() {
    if (hi >= hist.length - 1) return;
    hi++;
    restore(hist[hi]);
  }
  function clearTouchUps() {
    allocLayers();
    recordSoon();
  }

  // ---- pointer interaction
  let drag: { x: number; y: number; cx: number; cy: number } | null = null;
  let painting = false;
  let last = { x: 0, y: 0 };
  let wheelTimer = 0;

  function outPos(e: PointerEvent | WheelEvent) {
    const r = dc!.getBoundingClientRect();
    return { x: (e.clientX - r.left) / zoom - M, y: (e.clientY - r.top) / zoom - M };
  }
  function putPixel(x: number, y: number) {
    const [r, g, b] = hexToRgb(color);
    const half = Math.floor((brush - 1) / 2);
    for (let dy = 0; dy < brush; dy++)
      for (let dx = 0; dx < brush; dx++) {
        const px = x - half + dx;
        const py = y - half + dy;
        if (px < 0 || py < 0 || px >= W || py >= H) continue;
        const i = py * W + px;
        if (tool === 'eraser') {
          erased[i] = 1;
          paint[i * 4 + 3] = 0;
        } else {
          erased[i] = 0;
          paint[i * 4] = r;
          paint[i * 4 + 1] = g;
          paint[i * 4 + 2] = b;
          paint[i * 4 + 3] = 255;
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
  function onDown(e: PointerEvent) {
    if (!img || e.button !== 0) return;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    if (tool === 'move') {
      drag = { x: e.clientX, y: e.clientY, cx: pl.cx, cy: pl.cy };
      return;
    }
    const p = outPos(e);
    last = { x: Math.floor(p.x), y: Math.floor(p.y) };
    painting = true;
    putPixel(last.x, last.y);
    paintGen++;
  }
  function onMove(e: PointerEvent) {
    if (drag) {
      pl = { ...pl, cx: drag.cx + (e.clientX - drag.x) / zoom, cy: drag.cy + (e.clientY - drag.y) / zoom };
    } else if (painting) {
      const p = outPos(e);
      const x = Math.floor(p.x);
      const y = Math.floor(p.y);
      line(last.x, last.y, x, y);
      last = { x, y };
      paintGen++;
    }
  }
  function onUp() {
    const was = drag || painting;
    drag = null;
    painting = false;
    if (was) recordSoon();
  }
  function onWheel(e: WheelEvent) {
    if (!img) return;
    const p = outPos(e);
    const f = clamp(Math.exp(-e.deltaY * 0.0015), 0.5, 2);
    const ns = clamp(pl.sx * f, MIN_SCALE, MAX_SCALE) / pl.sx;
    pl = { ...pl, sx: pl.sx * ns, sy: pl.sy * ns, cx: p.x + (pl.cx - p.x) * ns, cy: p.y + (pl.cy - p.y) * ns };
    clearTimeout(wheelTimer);
    wheelTimer = window.setTimeout(recordSoon, 300);
  }
  function onKey(e: KeyboardEvent) {
    const t = e.target as HTMLElement | null;
    if (t && ['INPUT', 'SELECT', 'TEXTAREA'].includes(t.tagName) && !(t as HTMLInputElement).type?.match(/range|checkbox/)) return;
    const mod = e.metaKey || e.ctrlKey;
    if (mod && e.key.toLowerCase() === 'z') {
      e.preventDefault();
      if (e.shiftKey) redo();
      else undo();
      return;
    }
    if (mod && e.key.toLowerCase() === 'y') {
      e.preventDefault();
      redo();
      return;
    }
    if (!img || tool !== 'move' || mod) return;
    const step = e.shiftKey ? 10 : 1;
    const moves: Record<string, [number, number]> = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] };
    const m = moves[e.key];
    if (m && t?.closest('.cz-stage')) {
      e.preventDefault();
      pl = { ...pl, cx: pl.cx + m[0], cy: pl.cy + m[1] };
      clearTimeout(wheelTimer);
      wheelTimer = window.setTimeout(recordSoon, 300);
    }
  }

  // ---- saving
  function composedPng(): string {
    const c = document.createElement('canvas');
    c.width = W;
    c.height = H;
    c.getContext('2d')!.putImageData(compose(), 0, 0);
    return c.toDataURL('image/png');
  }
  function suggestedPath(ext: 'bin' | 'png') {
    const base = (source?.name ?? 'image').replace(/\.[^.]+$/, '').replace(/\.edited$/, '');
    const name = ext === 'bin' && slot === 'icon' ? 'icon.bin' : `${base}.${ext}`;
    const dir = source?.path && source.path.includes('/') ? source.path.slice(0, source.path.lastIndexOf('/') + 1) : '';
    if (ext === 'bin' && lastBin) return lastBin;
    return dir + name;
  }
  async function saveBin() {
    if (!img) return;
    error = '';
    notice = '';
    const dest = await saveAs({
      title: slot === 'icon' ? 'Save icon.bin' : 'Save platform image .bin',
      defaultPath: suggestedPath('bin'),
      filters: [{ name: 'Pocket bitmap', extensions: ['bin'] }],
    });
    if (!dest) return;
    busy = true;
    try {
      const res = await pocketImageConvertDataUrl(dest, composedPng(), slot);
      lastBin = dest;
      notice = `Saved ${dest} (${res.width}×${res.height}, ${res.bin_bytes.toLocaleString()} bytes).`;
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }
  async function savePng() {
    if (!img) return;
    error = '';
    notice = '';
    const dest = await saveAs({
      title: 'Save the composed image as PNG',
      defaultPath: suggestedPath('png'),
      filters: [{ name: 'PNG image', extensions: ['png'] }],
    });
    if (!dest) return;
    busy = true;
    try {
      await pocketImageSavePng(dest, composedPng());
      notice = `Saved ${dest} (${W}×${H}).`;
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    allocLayers();
  });
  onDestroy(() => {
    if (raf && typeof cancelAnimationFrame !== 'undefined') cancelAnimationFrame(raf);
    clearTimeout(wheelTimer);
  });

  $: cursor = tool === 'move' ? (drag ? 'grabbing' : 'grab') : 'crosshair';
</script>

<svelte:window on:keydown={onKey} />

<div class="cz" class:empty={!img} data-drop-zone="image-source" class:over={dragOver}>
  <div class="cz-main">
    {#if img}
    <div class="cz-bar">
      <div class="cz-seg" role="group" aria-label="Tool">
        <button type="button" class:on={tool === 'move'} aria-pressed={tool === 'move'} disabled={!img} title="Drag the picture; scroll to scale" on:click={() => (tool = 'move')}>Move</button>
        <button type="button" class:on={tool === 'pencil'} aria-pressed={tool === 'pencil'} disabled={!img} title="Paint single pixels" on:click={() => (tool = 'pencil')}>Pencil</button>
        <button type="button" class:on={tool === 'eraser'} aria-pressed={tool === 'eraser'} disabled={!img} title="Clear pixels (off on the Pocket)" on:click={() => (tool = 'eraser')}>Eraser</button>
      </div>
      {#if tool !== 'move'}
        {#if tool === 'pencil'}<label class="cz-inline">Colour <input type="color" bind:value={color} aria-label="Pencil colour" /></label>{/if}
        <label class="cz-inline">Brush <input type="number" min="1" max="8" bind:value={brush} aria-label="Brush size" /></label>
      {/if}
      <span class="cz-spacer"></span>
      <label class="cz-check" title="Show what the Pocket receives: brightness times opacity, white is on"><input type="checkbox" bind:checked={pocketView} /> Pocket view</label>
      <div class="cz-zoom" role="group" aria-label="Zoom">
        <button type="button" aria-label="Zoom out" disabled={zoom <= 1} on:click={() => (zoomUser = Math.max(1, zoom - 1))}>−</button>
        <button type="button" class="cz-zoom-val" title="Back to automatic zoom" on:click={() => (zoomUser = null)}>{zoom}×</button>
        <button type="button" aria-label="Zoom in" disabled={zoom >= 32} on:click={() => (zoomUser = Math.min(32, zoom + 1))}>+</button>
      </div>
    </div>
    {/if}

    <div class="cz-stage" class:pocket={pocketView} bind:clientWidth={stageW} tabindex="-1">
      {#if img}
        <div class="cz-wrap" style={`width:${(W + 2 * M) * zoom}px;height:${(H + 2 * M) * zoom}px`}>
          <canvas
            bind:this={dc}
            class="cz-canvas"
            aria-label={`Composition, ${W} by ${H} pixels`}
            style={`width:${(W + 2 * M) * zoom}px;height:${(H + 2 * M) * zoom}px;cursor:${cursor}`}
            on:pointerdown={onDown}
            on:pointermove={onMove}
            on:pointerup={onUp}
            on:pointercancel={onUp}
            on:wheel|preventDefault={onWheel}
          ></canvas>
          <div class="cz-frame" style={`left:${M * zoom}px;top:${M * zoom}px;width:${W * zoom}px;height:${H * zoom}px`} aria-hidden="true"></div>
        </div>
      {:else}
        <div class="cz-empty">
          <p class="cz-empty-title">{loadError || 'Pick a picture to start'}</p>
          <p class="cz-empty-sub">Drop a PNG, JPEG or Pocket .bin here, or choose one. It is placed on a {W} × {H} px canvas, exactly as it will be written.</p>
          <Button variant="primary" on:click={onChoose}>Choose image…</Button>
        </div>
      {/if}
    </div>

    {#if img}
    <div class="cz-info">
      <Badge tone="accent">{W} × {H} px output</Badge>
      {#if img}
        <span>shown at {zoom}×; the bright frame is the output, the faded part is outside it</span>
        {#if zoom > 1}
          <span class="cz-thumb-wrap" title="Actual size">Actual size <canvas bind:this={thumb} class="cz-thumb" width={W} height={H}></canvas></span>
        {/if}
      {/if}
    </div>
    {/if}
  </div>

  {#if img}
  <aside class="cz-side" aria-label="Image settings">
    <section>
      <h3>Placement</h3>
      <div class="cz-row">
        <Button variant="ghost" size="sm" disabled={!img} title="Whole picture inside, empty space stays off" on:click={() => { fit('contain'); recordSoon(); }}>Fit</Button>
        <Button variant="ghost" size="sm" disabled={!img} title="Fill the canvas, the rest is cropped" on:click={() => { fit('cover'); recordSoon(); }}>Fill</Button>
        <Button variant="ghost" size="sm" disabled={!img} title="Stretch to the canvas, ignoring proportions" on:click={() => { fit('stretch'); recordSoon(); }}>Stretch</Button>
        <Button variant="ghost" size="sm" disabled={!img} title="One picture pixel per output pixel" on:click={() => { actualSize(); recordSoon(); }}>100%</Button>
        <Button variant="ghost" size="sm" disabled={!img} on:click={() => { center(); recordSoon(); }}>Center</Button>
      </div>
      <label class="cz-field">
        <span>Scale <output>{round1(pct)}%</output></span>
        <input
          type="range"
          min={Math.log(MIN_SCALE)}
          max={Math.log(MAX_SCALE)}
          step="0.01"
          value={scaleSlider}
          disabled={!img}
          aria-label="Scale"
          on:input={(e) => setUniform(Math.exp(Number(e.currentTarget.value)))}
          on:change={recordSoon}
        />
      </label>
      <div class="cz-grid2">
        <label class="cz-field"><span>Width px</span><input type="number" step="1" min="1" disabled={!img} value={round1(boxW)} aria-label="Picture width in output pixels" on:change={(e) => { setBoxW(Number(e.currentTarget.value)); recordSoon(); }} /></label>
        <label class="cz-field"><span>Height px</span><input type="number" step="1" min="1" disabled={!img} value={round1(boxH)} aria-label="Picture height in output pixels" on:change={(e) => { setBoxH(Number(e.currentTarget.value)); recordSoon(); }} /></label>
        <label class="cz-field"><span>X</span><input type="number" step="1" disabled={!img} value={round1(pl.cx - boxW / 2)} aria-label="Left position" on:change={(e) => { setX(Number(e.currentTarget.value)); recordSoon(); }} /></label>
        <label class="cz-field"><span>Y</span><input type="number" step="1" disabled={!img} value={round1(pl.cy - boxH / 2)} aria-label="Top position" on:change={(e) => { setY(Number(e.currentTarget.value)); recordSoon(); }} /></label>
      </div>
      <label class="cz-check"><input type="checkbox" bind:checked={lockAspect} disabled={!img} /> Keep proportions{#if !uniform && lockAspect} (picture is stretched now){/if}</label>
      <div class="cz-row">
        <Button variant="ghost" size="sm" disabled={!img} on:click={() => { rotate(); recordSoon(); }}>Rotate 90°</Button>
        <Button variant="ghost" size="sm" disabled={!img} aria-pressed={pl.flipH} on:click={() => { pl = { ...pl, flipH: !pl.flipH }; recordSoon(); }}>Flip left/right</Button>
        <Button variant="ghost" size="sm" disabled={!img} aria-pressed={pl.flipV} on:click={() => { pl = { ...pl, flipV: !pl.flipV }; recordSoon(); }}>Flip up/down</Button>
      </div>
    </section>

    <section>
      <h3>Look</h3>
      <div class="cz-seg" role="group" aria-label="Resampling">
        <button type="button" class:on={look.smooth} aria-pressed={look.smooth} disabled={!img} title="Best for photos and artwork" on:click={() => { look.smooth = true; recordSoon(); }}>Smooth</button>
        <button type="button" class:on={!look.smooth} aria-pressed={!look.smooth} disabled={!img} title="Hard pixels, best for pixel art" on:click={() => { look.smooth = false; recordSoon(); }}>Sharp pixels</button>
      </div>
      <label class="cz-check"><input type="checkbox" bind:checked={look.invert} disabled={!img} on:change={recordSoon} /> Invert light and dark</label>
      <label class="cz-field"><span>Brightness <output>{look.brightness}</output></span><input type="range" min="-100" max="100" bind:value={look.brightness} disabled={!img} on:change={recordSoon} /></label>
      <label class="cz-field"><span>Contrast <output>{look.contrast}</output></span><input type="range" min="-100" max="100" bind:value={look.contrast} disabled={!img} on:change={recordSoon} /></label>
      <label class="cz-check"><input type="checkbox" bind:checked={look.bw} disabled={!img} on:change={recordSoon} /> Pure black and white</label>
      {#if look.bw}
        <label class="cz-field"><span>Cut-off <output>{look.threshold}</output></span><input type="range" min="1" max="254" bind:value={look.threshold} on:change={recordSoon} /></label>
      {/if}
    </section>

    {#if hasTouchUps}
      <section>
        <h3>Touch-ups</h3>
        <Button variant="ghost" size="sm" on:click={clearTouchUps}>Clear pencil and eraser marks</Button>
      </section>
    {/if}
  </aside>
  {/if}
</div>

{#if img}
<div class="cz-actions">
  <div class="cz-row">
    <Button variant="ghost" disabled={!canUndo} on:click={undo}>Undo</Button>
    <Button variant="ghost" disabled={!canRedo} on:click={redo}>Redo</Button>
    <Button variant="ghost" disabled={!img} title="Back to the starting placement" on:click={resetAll}>Reset</Button>
  </div>
  <div class="cz-row">
    <Button variant="ghost" disabled={!img || busy} on:click={savePng}>Save PNG…</Button>
    <Button variant="primary" disabled={!img || busy} on:click={saveBin}>{busy ? 'Saving…' : 'Save .bin…'}</Button>
  </div>
</div>
{/if}
{#if error}<p class="cz-err" role="alert">{error}</p>{/if}
{#if notice}<p class="cz-ok" role="status">{notice}</p>{/if}

<style>
  .cz { display: grid; grid-template-columns: minmax(0, 1fr) 270px; gap: 24px; align-items: start; border-radius: var(--ctrl-radius); }
  .cz.empty { grid-template-columns: 1fr; }
  .cz.over { outline: 2px dashed var(--accent); outline-offset: 6px; }
  .cz-main { display: grid; gap: 10px; min-width: 0; }
  .cz-bar { display: flex; flex-wrap: wrap; align-items: center; gap: 10px 14px; }
  .cz-spacer { flex: 1; }
  .cz-seg { display: inline-flex; padding: 2px; gap: 2px; border: 1px solid var(--border); border-radius: var(--ctrl-radius); background: var(--bg-subtle); }
  .cz-seg button { border: 0; background: transparent; padding: 4px 12px; border-radius: calc(var(--ctrl-radius) - 2px); font: inherit; font-size: 12.5px; color: var(--text); cursor: pointer; }
  .cz-seg button.on { background: var(--bg-surface, var(--bg)); box-shadow: 0 0 0 1px var(--border); font-weight: 600; }
  .cz-seg button:disabled { opacity: 0.5; cursor: default; }
  .cz-inline, .cz-check { display: inline-flex; gap: 6px; align-items: center; font-size: 12.5px; }
  .cz-inline input[type='number'] { width: 56px; }
  .cz-zoom { display: inline-flex; border: 1px solid var(--border); border-radius: var(--ctrl-radius); overflow: hidden; }
  .cz-zoom button { border: 0; background: var(--bg-subtle); padding: 3px 10px; font: inherit; font-size: 12.5px; cursor: pointer; color: var(--text); }
  .cz-zoom button:disabled { opacity: 0.4; cursor: default; }
  .cz-zoom-val { min-width: 44px; font-variant-numeric: tabular-nums; }
  .cz.empty .cz-stage { min-height: 360px; border-style: dashed; }
  .cz-stage { min-height: 320px; padding: 12px; border: 1px solid var(--border-subtle); border-radius: var(--ctrl-radius); background: var(--bg-subtle); display: grid; place-items: center; overflow: auto; }
  .cz-wrap { position: relative; flex: none; }
  .cz-canvas { display: block; image-rendering: pixelated; touch-action: none; background: repeating-conic-gradient(#8883 0% 25%, #fff1 0% 50%) 0 0 / 16px 16px; }
  .cz-stage.pocket .cz-canvas { background: #0b0b0c; }
  .cz-frame { position: absolute; pointer-events: none; box-sizing: border-box; outline: 1px solid var(--accent, #4af); outline-offset: 0; box-shadow: 0 0 0 1px #0006; }
  .cz-empty { display: grid; gap: 8px; justify-items: center; text-align: center; max-width: 380px; padding: 24px; }
  .cz-empty-title { margin: 0; font-weight: 600; }
  .cz-empty-sub { margin: 0 0 6px; color: var(--text-muted); font-size: 12.5px; }
  .cz-info { display: flex; flex-wrap: wrap; gap: 10px 14px; align-items: center; font-size: 12px; color: var(--text-muted); }
  .cz-thumb-wrap { display: inline-flex; gap: 8px; align-items: center; }
  .cz-thumb { image-rendering: pixelated; background: #0b0b0c; outline: 1px solid var(--border); }
  .cz-side { display: grid; gap: 18px; }
  .cz-side section { display: grid; gap: 9px; }
  .cz-side h3 { margin: 0; font-size: 11px; text-transform: uppercase; letter-spacing: 0.05em; color: var(--text-muted); }
  .cz-row { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
  .cz-field { display: grid; gap: 3px; font-size: 12px; }
  .cz-field span { display: flex; justify-content: space-between; color: var(--text-muted); }
  .cz-field output { font-variant-numeric: tabular-nums; color: var(--text); }
  .cz-grid2 { display: grid; grid-template-columns: 1fr 1fr; gap: 8px; }
  .cz-grid2 input { width: 100%; box-sizing: border-box; }
  .cz-actions { display: flex; justify-content: space-between; flex-wrap: wrap; gap: 10px; padding-top: 14px; margin-top: 14px; border-top: 1px solid var(--border-subtle); }
  .cz-err { color: var(--danger, #c33); margin: 8px 0 0; }
  .cz-ok { color: var(--ok, var(--accent)); margin: 8px 0 0; word-break: break-all; }
  @media (max-width: 900px) { .cz { grid-template-columns: 1fr; } }
</style>
