#!/usr/bin/env node
// Automated guardrail verifying that Tau Omega views reuse @ui primitives and ui/src/lib/icons/phosphor.ts
// instead of introducing ad-hoc SVGs, tablists, modals, or Unicode control glyphs inside buttons.

const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '..');
const SRC = path.join(ROOT, 'src');
const PHOSPHOR_FILE = path.join(SRC, 'lib', 'icons', 'phosphor.ts');

// Custom data-viz and bespoke artwork illustrations intentionally allowed to render inline <svg>.
const SVG_ALLOWLIST = new Set([
  'src/lib/RingProgress.svelte',
  'src/lib/HalcyonView.svelte',
  'src/lib/SkipSilenceSheet.svelte',
  'src/lib/CoreScreenshotsTab.svelte',
]);

// Deliberate full-screen lightbox, slide-over side drawers, and hero-banner sheet outside the centered <Modal> shell.
const MODAL_ALLOWLIST = new Set([
  'src/lib/Lightbox.svelte',
  'src/lib/DetailsPanel.svelte',
  'src/lib/Workbench.svelte',
  'src/lib/MarketplaceView.svelte',
]);

function walkSvelte(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walkSvelte(full, out);
    else if (entry.isFile() && entry.name.endsWith('.svelte')) out.push(full);
  }
  return out;
}

function loadIconNames() {
  const src = fs.readFileSync(PHOSPHOR_FILE, 'utf8');
  const marker = src.includes('export const PHOSPHOR_ICONS') ? 'export const PHOSPHOR_ICONS' : 'export const ICONS';
  const start = src.indexOf(marker);
  if (start === -1) throw new Error('Could not find PHOSPHOR_ICONS / ICONS in phosphor.ts');
  const openBrace = src.indexOf('{', start);
  const closeBrace = src.indexOf('\n}', openBrace);
  const body = src.slice(openBrace + 1, closeBrace === -1 ? src.length : closeBrace);
  const names = new Set();
  for (const m of body.matchAll(/^\s*(?:'([^']+)'|"([^"]+)"|([a-zA-Z0-9_-]+))\s*:/gm)) {
    const key = m[1] || m[2] || m[3];
    if (key) names.add(key);
  }
  if (names.size === 0) throw new Error('Parsed 0 icon keys from phosphor.ts');
  return names;
}

function stripScriptAndStyle(src) {
  return src
    .replace(/<script\b[^>]*>[\s\S]*?<\/script>/g, (m) => m.replace(/[^\n]/g, ' '))
    .replace(/<style\b[^>]*>[\s\S]*?<\/style>/g, (m) => m.replace(/[^\n]/g, ' '));
}

function lineAt(src, idx) {
  return src.slice(0, idx).split('\n').length;
}

const iconNames = loadIconNames();
const files = walkSvelte(SRC);
const errors = [];

for (const abs of files) {
  const rel = path.relative(ROOT, abs).replace(/\\/g, '/');
  const raw = fs.readFileSync(abs, 'utf8');
  const tpl = stripScriptAndStyle(raw);
  const inUiDir = rel.startsWith('src/lib/ui/');

  // 1. Raw <svg> check
  if (!inUiDir && !SVG_ALLOWLIST.has(rel)) {
    for (const m of tpl.matchAll(/<svg\b/g)) {
      errors.push(`${rel}:${lineAt(tpl, m.index)}: raw <svg> outside @ui / allowlist (use <Icon /> from '@ui')`);
    }
  }

  // 2. Unicode control glyphs used as button icons inside <button> or <Button>
  for (const m of tpl.matchAll(/<(button|Button)\b[\s\S]*?<\/\1>/g)) {
    const inner = m[0].replace(/^<[^>]+>/, '').replace(/<\/(button|Button)>$/, '').trim();
    if (/^[✕‹›←]$/.test(inner)) {
      errors.push(`${rel}:${lineAt(tpl, m.index)}: Unicode control glyph inside <${m[1]}> (use <Icon /> from '@ui')`);
    }
  }

  // 3. Ad-hoc role="tablist"
  if (rel !== 'src/lib/ui/Tabs.svelte') {
    for (const m of tpl.matchAll(/role=["']tablist["']/g)) {
      errors.push(`${rel}:${lineAt(tpl, m.index)}: ad-hoc role="tablist" outside Tabs.svelte (use <Tabs /> from '@ui')`);
    }
  }

  // 4. Ad-hoc use:modal / aria-modal="true"
  if (rel !== 'src/lib/ui/Modal.svelte' && !MODAL_ALLOWLIST.has(rel)) {
    for (const m of tpl.matchAll(/\b(use:modal|aria-modal=["']true["'])/g)) {
      errors.push(`${rel}:${lineAt(tpl, m.index)}: ad-hoc ${m[1]} outside Modal.svelte (use <Modal /> from '@ui')`);
    }
  }

  // 5. Static <Icon name="..." /> validation against phosphor.ts
  for (const m of tpl.matchAll(/<Icon\b[^>]*\bname=["']([^"']+)["']/g)) {
    const name = m[1];
    if (!iconNames.has(name)) {
      errors.push(`${rel}:${lineAt(tpl, m.index)}: unknown <Icon name="${name}" /> (not found in phosphor.ts)`);
    }
  }
}

if (errors.length) {
  console.error(`ui-audit failed with ${errors.length} issue(s):`);
  for (const err of errors) console.error(`  - ${err}`);
  process.exit(1);
}

console.log(`ui-audit passed (${files.length} Svelte files checked, ${iconNames.size} icons registered).`);
