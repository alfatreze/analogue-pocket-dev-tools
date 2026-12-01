// Playwright smoke & behaviour checks for Analogue Pocket Dev Tools against the dev mock.
// Usage: (npm run dev &) && NODE_PATH=$(npm root -g) node scripts/apdt-smoke-test.cjs
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { chromium } = require('playwright');

const findBrowser = () => {
  for (const p of [
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    '/Applications/Chromium.app/Contents/MacOS/Chromium',
  ]) {
    if (fs.existsSync(p)) return p;
  }
  return undefined;
};

let passed = 0;
const ok = (msg) => {
  passed++;
  console.log('ok - ' + msg);
};

(async () => {
  const baseUrl = process.env.BASE_URL || process.env.URL || process.env.UI || 'http://localhost:5173';
  const executablePath = process.env.CHROMIUM_PATH || findBrowser();
  const browser = await chromium.launch({ executablePath });
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const p = await ctx.newPage();

  const errors = [];
  p.on('pageerror', (e) => errors.push(`pageerror: ${e.message}`));
  p.on('console', (m) => {
    const text = m.text();
    if (m.type() === 'error') errors.push(`console.error: ${text}`);
    else if (text.includes('[dev-mock] unmocked')) errors.push(`console.warn: ${text}`);
  });

  await p.goto(baseUrl, { waitUntil: 'networkidle' });
  await p.locator('#pe-title').waitFor({ state: 'visible' });
  ok('Package Editor loads as the initial view');

  // Provide deterministic responses for Tauri plugin-dialog open/save in browser dev mode.
  await p.evaluate(() => {
    const tauri = window.__TAURI_INTERNALS__;
    if (tauri && typeof tauri.invoke === 'function') {
      const origInvoke = tauri.invoke.bind(tauri);
      tauri.invoke = async (cmd, args) => {
        if (cmd === 'plugin:dialog|save') return '/tmp/developer.MyPocketCore_1.0.0.zip';
        if (cmd === 'plugin:dialog|open') return '/tmp/mock.png';
        return origInvoke(cmd, args);
      };
    }
  });

  // Load a mock package zip via the source input + Load button
  await p.locator('input[placeholder="/path/to/core-package.zip or unpacked folder"]').fill('/tmp/developer.ExampleCore.zip');
  await p.locator('.pe-src-input').getByRole('button', { name: 'Load', exact: true }).click();
  const preview = p.getByLabel('openFPGA Library card preview');
  await preview.waitFor({ state: 'visible' });
  assert.match(await preview.innerText(), /ExampleCore/);
  ok('opens mock core package zip into Package Editor with live card preview');

  // Edit Shortname and Description, verify live preview updates
  await p.getByLabel(/Shortname/).fill('MyPocketCore');
  await p.getByLabel(/Description/).fill('Fast edited Pocket FPGA core');
  const previewTextAfterMeta = await preview.innerText();
  assert.ok(previewTextAfterMeta.includes('MyPocketCore'), 'Preview shortname updated');
  assert.ok(previewTextAfterMeta.includes('Fast edited Pocket FPGA core'), 'Preview description updated');
  ok('editing Shortname and Description live-updates the openFPGA Library Card Preview');

  // Switch to Hardware tab and toggle Analogue Dock supported
  await p.getByRole('tab', { name: 'Hardware' }).click();
  const dockCheckbox = p.getByLabel('Analogue Dock supported');
  assert.equal(await dockCheckbox.isChecked(), true);
  await dockCheckbox.uncheck();
  assert.equal(await preview.locator('.lib-chips').getByText('Dock', { exact: true }).count(), 0);
  await dockCheckbox.check();
  assert.equal(await preview.locator('.lib-chips').getByText('Dock', { exact: true }).count(), 1);
  ok('toggling Analogue Dock supported live-updates the Dock badge in Card Preview');

  // Save Package .zip...
  await preview.getByRole('button', { name: /Save Package \.zip/ }).click();
  const savedBanner = preview.locator('.pe-saved');
  await savedBanner.waitFor({ state: 'visible' });
  const savedText = await savedBanner.innerText();
  assert.ok(savedText.includes('developer.MyPocketCore'), `Expected saved core id, got: ${savedText}`);
  assert.ok(savedText.includes('passes Pocket pre-flight checks'), `Expected clean lint pass, got: ${savedText}`);
  ok('Save Package .zip saves and displays clean lint summary');

  // Switch to Artwork tab
  await p.getByRole('tab', { name: 'Artwork' }).click();
  await p.locator('img[alt="Pocket 36×36 core icon"]').waitFor({ state: 'visible' });
  await p.locator('img[alt="Platform monochrome banner"]').waitFor({ state: 'visible' });
  ok('Artwork tab renders 36x36 core icon and 521x165 platform banner previews');

  // Switch to Submit to openFPGA Library tab
  await p.getByRole('tab', { name: 'Submit to openFPGA Library' }).click();
  const ghCard = p.getByRole('region', { name: 'GitHub Account Link' });
  await ghCard.waitFor({ state: 'visible' });
  assert.ok((await ghCard.innerText()).includes('@developer'), 'Expected linked @developer account');
  ok('Submit tab shows linked @developer GitHub account');

  await p.getByRole('button', { name: 'Verify Repo & Release' }).click();
  const verifyBox = p.locator('.pe-verify');
  await verifyBox.waitFor({ state: 'visible' });
  assert.ok((await verifyBox.innerText()).includes('Repo verified:'));
  ok('Verify Repo & Release validates repository and release assets');

  await p.getByRole('button', { name: 'Submit directly to openFPGA Library' }).click();
  const submitStatus = p.locator('.pe-panel p.pe-ok[role="status"]');
  await submitStatus.waitFor({ state: 'visible' });
  assert.ok((await submitStatus.innerText()).includes('#4242'), 'Expected submitted issue #4242');
  ok('Submit directly to openFPGA Library reports created issue #4242');

  // First-class GitHub OAuth Device Flow: Switch via OAuth -> code + countdown -> poll to @oauth-dev -> Disconnect
  await ghCard.getByRole('button', { name: 'Switch via OAuth' }).click();
  const deviceBox = ghCard.locator('.pe-device-box');
  await deviceBox.waitFor({ state: 'visible' });
  assert.equal(await deviceBox.locator('.pe-device-code').innerText(), 'APDT-7429');
  assert.equal(await deviceBox.getByRole('button', { name: 'Copy Code' }).count(), 1);
  assert.equal(await deviceBox.getByRole('button', { name: 'Open GitHub' }).count(), 1);
  assert.match(await deviceBox.innerText(), /Expires in \d{2}:\d{2}/);
  ok('Switch via OAuth displays verification code APDT-7429, Copy Code, Open GitHub, and countdown timer');

  await p.waitForFunction(
    () => (document.querySelector('.pe-gh-card')?.textContent ?? '').includes('@oauth-dev'),
    { timeout: 10000 },
  );
  assert.match(await ghCard.innerText(), /GitHub OAuth Device Flow/);
  await deviceBox.waitFor({ state: 'hidden' });
  ok('OAuth Device Flow polls cleanly to @oauth-dev via GitHub OAuth Device Flow');

  await ghCard.getByRole('button', { name: 'Disconnect' }).click();
  await ghCard.getByRole('button', { name: 'Sign in with GitHub (OAuth)' }).waitFor({ state: 'visible' });
  ok('Disconnect clears linked account and reveals Sign in with GitHub (OAuth) CTA');

  // Sidebar MCP Server modal
  await p.locator('#sidebar').getByRole('button', { name: 'MCP Server', exact: true }).click();
  const mcpDialog = p.getByRole('dialog', { name: 'Built-in MCP Server (apdt mcp)' });
  await mcpDialog.waitFor({ state: 'visible' });
  const mcpJson = JSON.parse(await mcpDialog.locator('.mcp-code').innerText());
  assert.deepEqual(mcpJson.mcpServers['analogue-pocket-dev-tools'], { command: 'apdt', args: ['mcp'] });
  await mcpDialog.locator('footer').getByRole('button', { name: 'Close' }).click();
  await mcpDialog.waitFor({ state: 'hidden' });
  ok('Sidebar MCP Server button opens MCP config modal with apdt mcp JSON and closes cleanly');

  // Navigate to Image Converter and test both mode tabs
  const nav = p.getByRole('navigation', { name: 'Main' });
  await nav.getByRole('button', { name: 'Image Converter', exact: true }).click();
  await p.locator('#conv-title').waitFor({ state: 'visible' });
  const icTabs = await p.getByRole('tablist', { name: 'Image converter mode' }).getByRole('tab').allInnerTexts();
  assert.deepEqual(icTabs, ['PNG / JPEG → Pocket .bin', 'Inspect & Export .bin → PNG']);
  await p.locator('input[placeholder="/path/to/artwork.png"]').fill('/tmp/sample.png');
  await p.locator('input[placeholder="/path/to/artwork.png"]').dispatchEvent('change');
  await p.locator('img[alt="Converted Analogue Pocket monochrome preview"]').waitFor({ state: 'visible' });
  await p.getByRole('tab', { name: 'Inspect & Export .bin → PNG' }).click();
  await p.locator('input[placeholder="/path/to/icon.bin"]').fill('/tmp/icon.bin');
  await p.getByRole('button', { name: 'Inspect', exact: true }).click();
  await p.locator('img[alt="Decoded Analogue Pocket .bin output"]').waitFor({ state: 'visible' });
  ok('Image Converter renders both encode and inspect/export tabs cleanly');

  // Navigate through Builder, Builds, Check, Results
  for (const [label, titleId] of [
    ['Builder', '#builder-title'],
    ['Builds', '#builds-title'],
    ['Check', '#check-title'],
    ['Results', '#results-title'],
  ]) {
    await nav.getByRole('button', { name: label, exact: true }).click();
    await p.locator(titleId).waitFor({ state: 'visible' });
  }
  ok('Builder, Builds, Check, and Results views navigate and render cleanly');

  // Navigate to Diagnostics and check all 4 tabs
  await nav.getByRole('button', { name: 'Diagnostics', exact: true }).click();
  await p.locator('#diag-title').waitFor({ state: 'visible' });
  const diagTabs = await p.getByRole('tablist', { name: 'Diagnostics tools' }).getByRole('tab').allInnerTexts();
  assert.deepEqual(diagTabs, [
    'Diagnostics Bundle',
    'Persisted Settings',
    'Screenshot QR / TPG Decoder',
    'Card Role',
  ]);
  for (const tabLabel of diagTabs) {
    await p.getByRole('tab', { name: tabLabel }).click();
    await p.locator('.dg-card').waitFor({ state: 'visible' });
  }
  ok('Diagnostics view renders all 4 tabs cleanly');

  assert.deepEqual(errors, [], `No console/page/unmocked errors expected, got: ${errors.join('; ')}`);
  ok('no page errors and no unmocked commands');

  await browser.close();
  console.log(`\n${passed} checks passed`);
})().catch((e) => {
  console.error('\nFAILED:', e.message);
  process.exit(1);
});
