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

  // Verify 10-item sidebar navigation, live MCP dot, and Card Role switcher
  const nav = p.getByRole('navigation', { name: 'Main' });
  const navLabels = (await nav.locator('button').allInnerTexts()).map((s) => s.trim());
  assert.deepEqual(navLabels, [
    'Package Editor',
    'Image Editor',
    'Builds',
    'Check',
    'Diagnostics',
    'Quartus VM',
    'MCP Server',
    'Skill & KB',
    'Settings',
    'Help',
  ]);
  assert.ok(!navLabels.includes('Builder') && !navLabels.includes('Results'), 'Builder and Results must not appear in sidebar nav');
  await p.locator('#sidebar .nav-live-dot').waitFor({ state: 'visible' });
  ok('Sidebar shows 10-item nav and displays live MCP dot');

  // Settings page: run-in-background toggle
  await p.locator('#sidebar nav').getByRole('button', { name: 'Settings' }).click();
  const bgSwitch = p.locator('#settings-background').getByRole('switch', { name: 'Run in background' });
  await bgSwitch.waitFor({ state: 'visible' });
  assert.equal(await bgSwitch.getAttribute('aria-checked'), 'true');
  await bgSwitch.click();
  assert.equal(await bgSwitch.getAttribute('aria-checked'), 'false');
  await bgSwitch.click();
  assert.equal(await bgSwitch.getAttribute('aria-checked'), 'true');
  ok('Settings page Run in background switch toggles cleanly');
  const widgetSwitch = p.locator('#settings-widget').getByRole('switch', { name: 'Share Quartus fits with the widget' });
  await widgetSwitch.waitFor({ state: 'visible' });
  assert.equal(await widgetSwitch.getAttribute('aria-checked'), 'false');
  await widgetSwitch.click();
  await p.waitForFunction(() => document.querySelector('#settings-widget [role=switch]')?.getAttribute('aria-checked') === 'true');
  await widgetSwitch.click();
  await p.waitForFunction(() => document.querySelector('#settings-widget [role=switch]')?.getAttribute('aria-checked') === 'false');
  ok('Settings page widget data switch toggles cleanly');
  await p.locator('#sidebar nav').getByRole('button', { name: 'Package Editor' }).click();

  // Card Role (Real Card / Test Card) inside Sidebar Card Switcher popover
  const switchBtn = p.locator('#sidebar').getByRole('button', { name: 'Switch card' });
  await switchBtn.click();
  const switcherPanel = p.locator('#sidebar .switcher-panel');
  await switcherPanel.waitFor({ state: 'visible' });
  await switcherPanel.getByRole('button', { name: 'Real Card', exact: true }).click();
  assert.match(await switchBtn.innerText(), /Real card/);
  await switcherPanel.getByRole('button', { name: 'Test Card', exact: true }).click();
  assert.match(await switchBtn.innerText(), /Test card/);
  await switchBtn.click();
  await switcherPanel.waitFor({ state: 'hidden' });
  ok('Sidebar Card Switcher popover toggles Real Card / Test Card role');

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

  // Verify Save/Revert controls live in .pe-tabbar .pe-tabbar-acts and preview has no .pe-preview-head or heading
  const tabbarActs = p.locator('.pe-tabbar .pe-tabbar-acts');
  assert.equal(await tabbarActs.getByRole('button', { name: /Save \.zip/ }).count(), 1);
  assert.equal(await preview.locator('.pe-preview-head').count(), 0);
  assert.equal(await preview.getByText('openFPGA Library Card Preview', { exact: false }).count(), 0);
  ok('Save/Export controls sit in .pe-tabbar top-right row without .pe-preview-head heading in preview');

  // Verify redesigned openFPGA Library .lib-card structure and unclipped .pe-preview-pane
  const libCard = preview.locator('.lib-card');
  await libCard.waitFor({ state: 'visible' });
  for (const sel of ['.lib-banner', '.lib-title', '.lib-author', '.lib-cat', '.lib-footer']) {
    await libCard.locator(sel).waitFor({ state: 'visible' });
  }
  const footerBtns = libCard.locator('.lib-footer .lib-btn-group button');
  assert.equal(await footerBtns.count(), 3);
  assert.deepEqual(
    await footerBtns.evaluateAll((els) => els.map((el) => el.getAttribute('aria-label'))),
    ['Open source repository', 'Sponsor links preview', 'Download or save package zip'],
  );
  const verDateText = (await libCard.locator('.lib-footer .lib-ver-date').innerText()).trim();
  assert.match(verDateText, /\d+\.\d+\.\d+/);
  assert.match(verDateText, /\b(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\b/);
  assert.ok(!/Updated \d{4}-\d{2}-\d{2}/.test(verDateText), `Unexpected raw Updated date in: ${verDateText}`);

  const previewStyle = await preview.evaluate((el) => {
    const cs = getComputedStyle(el);
    return { position: cs.position, maxHeight: cs.maxHeight, overflowY: cs.overflowY };
  });
  assert.notEqual(previewStyle.position, 'sticky', 'Preview pane must not use position: sticky');
  assert.equal(previewStyle.maxHeight, 'none', 'Preview pane must not have max-height clipping');
  assert.notEqual(previewStyle.overflowY, 'auto', 'Preview pane must not clip with overflow-y: auto');
  assert.equal(await libCard.locator('.lib-footer').isVisible(), true);
  ok('openFPGA Library .lib-card renders banner, title, author, category, 3 footer actions, formatted version/date, and unclipped pane');

  // Verify Package Editor tabs render svg.tab-ic icons alongside labels
  const peTablist = p.getByRole('tablist', { name: 'Package editor sections' });
  const peTabs = peTablist.getByRole('tab');
  const peTabCount = await peTabs.count();
  assert.equal(peTabCount, 6);
  for (let i = 0; i < peTabCount; i++) {
    const tab = peTabs.nth(i);
    assert.equal(await tab.locator('svg.tab-ic').count(), 1, `Expected svg.tab-ic in Package Editor tab ${i}`);
    assert.equal(await tab.locator('.tab-label').count(), 1, `Expected .tab-label in Package Editor tab ${i}`);
  }
  ok('Package Editor tabs render svg.tab-ic icons alongside tab labels');

  // Edit Shortname to MyPocketCore, verify Unsaved badge & sidebar .nav-dirty-dot persist across navigation
  const peNavBtn = nav.locator('button', { hasText: 'Package Editor' });
  await p.getByLabel(/Shortname/).fill('MyPocketCore');
  await tabbarActs.getByText('Unsaved', { exact: true }).waitFor({ state: 'visible' });
  await peNavBtn.locator('.nav-dirty-dot').waitFor({ state: 'visible' });

  await nav.getByRole('button', { name: 'Builds', exact: true }).click();
  await p.locator('#builds-title').waitFor({ state: 'visible' });
  await peNavBtn.locator('.nav-dirty-dot').waitFor({ state: 'visible' });

  await peNavBtn.click();
  await p.locator('#pe-title').waitFor({ state: 'visible' });
  assert.equal(await p.getByLabel(/Shortname/).inputValue(), 'MyPocketCore');
  await tabbarActs.getByText('Unsaved', { exact: true }).waitFor({ state: 'visible' });
  await peNavBtn.locator('.nav-dirty-dot').waitFor({ state: 'visible' });
  ok('Package Editor preserves Shortname, Unsaved badge, and .nav-dirty-dot across sidebar navigation');

  // Unsaved-edits guards (role="alertdialog"): Cancel keeps edits, Revert confirms Discard Changes, Discard & Switch loads new core
  const cardSelect = p.getByLabel('Open core from SD card');
  await cardSelect.selectOption('spiritualized.GBA');
  const guardModal = p.getByRole('alertdialog');
  await guardModal.waitFor({ state: 'visible' });
  assert.ok((await guardModal.innerText()).includes('Unsaved edits on current core'));
  const switchGuardBtns = (await guardModal.locator('.pe-guard-acts button').allInnerTexts()).map((s) => s.trim());
  assert.deepEqual(switchGuardBtns, ['Discard & Switch', 'Cancel', 'Save .zip & Switch']);
  const isCancelFocused = await guardModal
    .getByRole('button', { name: 'Cancel', exact: true })
    .evaluate((el) => el === document.activeElement);
  assert.equal(isCancelFocused, true, 'Expected Cancel button to receive autofocus in switch guard');

  await guardModal.getByRole('button', { name: 'Cancel', exact: true }).click();
  await guardModal.waitFor({ state: 'hidden' });
  assert.equal(await p.getByLabel(/Shortname/).inputValue(), 'MyPocketCore');

  await tabbarActs.getByRole('button', { name: 'Revert', exact: true }).click();
  await guardModal.waitFor({ state: 'visible' });
  assert.ok((await guardModal.innerText()).includes('Discard unsaved edits?'));
  const revertGuardBtns = (await guardModal.locator('.pe-guard-acts button').allInnerTexts()).map((s) => s.trim());
  assert.deepEqual(revertGuardBtns, ['Discard Changes', 'Cancel']);

  await guardModal.getByRole('button', { name: 'Discard Changes', exact: true }).click();
  await guardModal.waitFor({ state: 'hidden' });
  assert.equal(await p.getByLabel(/Shortname/).inputValue(), 'ExampleCore');
  await tabbarActs.getByText('Unsaved', { exact: true }).waitFor({ state: 'hidden' });
  await tabbarActs.getByRole('button', { name: 'Revert', exact: true }).waitFor({ state: 'hidden' });
  await peNavBtn.locator('.nav-dirty-dot').waitFor({ state: 'hidden' });

  await p.getByLabel(/Shortname/).fill('DirtyBeforeSwitch');
  await tabbarActs.getByText('Unsaved', { exact: true }).waitFor({ state: 'visible' });
  await cardSelect.selectOption('spiritualized.GBA');
  await guardModal.waitFor({ state: 'visible' });
  await guardModal.getByRole('button', { name: 'Discard & Switch', exact: true }).click();
  await guardModal.waitFor({ state: 'hidden' });
  assert.equal(await cardSelect.inputValue(), 'spiritualized.GBA');
  await tabbarActs.getByText('Unsaved', { exact: true }).waitFor({ state: 'hidden' });
  await peNavBtn.locator('.nav-dirty-dot').waitFor({ state: 'hidden' });
  assert.equal(await p.getByLabel(/Shortname/).inputValue(), 'ExampleCore');
  ok('Unsaved-edits guards protect switching cores and reverting changes cleanly');

  // Re-load mock package zip and apply edits for downstream Card Preview & tab checks
  await p.locator('input[placeholder="/path/to/core-package.zip or unpacked folder"]').fill('/tmp/developer.ExampleCore.zip');
  await p.locator('.pe-src-input').getByRole('button', { name: 'Load', exact: true }).click();
  assert.equal(await cardSelect.inputValue(), '');

  await p.getByLabel(/Shortname/).fill('MyPocketCore');
  await p.getByLabel(/Description/).fill('Fast edited Pocket FPGA core');
  const previewTextAfterMeta = await preview.innerText();
  assert.ok(previewTextAfterMeta.includes('MyPocketCore'), 'Preview shortname updated');
  assert.ok(previewTextAfterMeta.includes('Fast edited Pocket FPGA core'), 'Preview description updated');
  assert.equal((await preview.locator('.pe-preview-meta .lib-meta code').innerText()).trim(), 'developer.MyPocketCore');
  assert.equal((await preview.locator('.lib-card .lib-desc').innerText()).trim(), 'Fast edited Pocket FPGA core');
  ok('editing Shortname and Description live-updates .pe-preview-meta and .lib-desc in preview');

  // Switch to Hardware tab: verify Analogue Dock, raw .rbf replacement, and Extra Package Files
  await p.getByRole('tab', { name: 'Hardware' }).click();
  const dockCheckbox = p.getByLabel('Analogue Dock supported');
  assert.equal(await dockCheckbox.isChecked(), true);
  await dockCheckbox.uncheck();
  assert.equal(await preview.locator('.lib-chips').getByText('Dock', { exact: true }).count(), 0);
  await dockCheckbox.check();
  assert.equal(await preview.locator('.lib-chips').getByText('Dock', { exact: true }).count(), 1);

  await p.locator('#pe-raw-rbf').fill('/tmp/output_files/core.rbf');
  await p.getByRole('button', { name: 'Add file', exact: true }).click();
  await p.getByLabel('Source path for extra file 1').fill('/tmp/fw.bin');
  await p.getByLabel('Package destination for extra file 1').fill('Cores/{id}/fw.bin');
  ok('Hardware tab supports Dock toggle, raw .rbf replacement, and Extra Package Files');

  // Switch to Artwork tab
  await p.getByRole('tab', { name: 'Artwork' }).click();
  await p.locator('img[alt="Pocket 36×36 core icon"]').waitFor({ state: 'visible' });
  await p.locator('img[alt="Platform monochrome banner"]').waitFor({ state: 'visible' });
  ok('Artwork tab renders 36x36 core icon and 521x165 platform banner previews');

  // Switch to Updaters & Ecosystem tab and exercise updaters.json, instance-packager.json & live Card Preview
  await p.getByRole('tab', { name: 'Updaters & Ecosystem' }).click();
  await p.getByPlaceholder('e.g. beta.bin or coinop.key (resolved in Licenses/)').fill('coinop.key');
  await p.getByPlaceholder('e.g. Claude, Copilot, Codex').fill('Claude');
  await p.getByRole('button', { name: 'Add AI Tool', exact: true }).click();
  await p.getByRole('button', { name: '+ jotego-analogizer-config', exact: true }).click();
  await p.getByRole('button', { name: 'Add previous ID', exact: true }).click();
  await p.getByLabel('Previous author').fill('olddev');
  await p.getByLabel('Previous shortname').fill('OldCore');
  await p.getByRole('button', { name: 'Create starter instance-packager.json', exact: true }).click();
  await p.locator('textarea.pe-code').waitFor({ state: 'visible' });

  const previewChipsText = await preview.locator('.lib-chips').innerText();
  assert.ok(previewChipsText.includes('License: coinop.key'), `Expected License chip, got: ${previewChipsText}`);
  assert.ok(previewChipsText.includes('AI: Claude'), `Expected AI chip, got: ${previewChipsText}`);
  assert.ok(previewChipsText.includes('1 plugin'), `Expected plugin count chip, got: ${previewChipsText}`);
  assert.ok(previewChipsText.includes('Instance Packager'), `Expected Instance Packager chip, got: ${previewChipsText}`);
  const replacesText = await preview.locator('.lib-replaces').innerText();
  assert.ok(replacesText.includes('Replaces: olddev.OldCore'), `Expected Replaces line, got: ${replacesText}`);
  ok('Updaters & Ecosystem tab updates Card Preview with license, AI, plugin, Instance Packager, and Replaces chips');

  // Switch to Advanced JSON & Files tab and verify .pe-json-nav -> variants.json + All files provenance badges
  await p.getByRole('tab', { name: 'Advanced JSON & Files' }).click();
  const jsonNav = p.locator('.pe-json-nav');
  await jsonNav.waitFor({ state: 'visible' });
  await jsonNav.getByRole('button', { name: /variants\.json/ }).click();
  const variantsTextarea = p.locator('#pe-json-variants_json');
  await variantsTextarea.waitFor({ state: 'visible' });
  assert.ok((await variantsTextarea.inputValue()).includes('APF_VER_1'), 'Expected variants.json JSON content');
  await jsonNav.getByRole('button', { name: /All files/ }).click();
  const coreEntryText = await p.locator('.pe-files li', { hasText: 'core.json' }).innerText();
  assert.ok(coreEntryText.includes('Analogue OS'), `Expected Analogue OS provenance badge, got: ${coreEntryText}`);
  assert.ok(coreEntryText.includes('openFPGA Library'), `Expected openFPGA Library provenance badge, got: ${coreEntryText}`);
  assert.ok(coreEntryText.includes('PocketSync'), `Expected PocketSync provenance badge, got: ${coreEntryText}`);
  assert.ok(coreEntryText.includes('pupdate'), `Expected pupdate provenance badge, got: ${coreEntryText}`);
  assert.ok(coreEntryText.includes('Tau Omega'), `Expected Tau Omega provenance badge, got: ${coreEntryText}`);
  ok('Advanced JSON & Files tab uses .pe-json-nav for variants.json and All files provenance badges');

  // Switch to Export tab
  await p.getByRole('tab', { name: 'Export', exact: true }).click();
  const savedBanner = p.locator('.pe-panel .pe-saved');
  assert.equal(await savedBanner.count(), 0, 'Saved banner should not appear before saving/exporting');

  await p.getByRole('button', { name: 'Save Package .zip…', exact: true }).click();
  await savedBanner.waitFor({ state: 'visible' });
  const savedText = await savedBanner.innerText();
  assert.ok(savedText.includes('developer.MyPocketCore'), `Expected saved core id, got: ${savedText}`);
  assert.ok(savedText.includes('passes Pocket pre-flight checks'), `Expected clean lint pass, got: ${savedText}`);
  await tabbarActs.getByText('Unsaved', { exact: true }).waitFor({ state: 'hidden' });
  await peNavBtn.locator('.nav-dirty-dot').waitFor({ state: 'hidden' });
  assert.equal(await savedBanner.getByRole('button', { name: 'Show in Builds', exact: true }).count(), 0);
  ok('Export tab Save Package .zip… saves package, displays clean lint summary, and clears dirty state');

  await p.getByRole('button', { name: 'Export to Builds', exact: true }).click();
  await savedBanner.getByRole('button', { name: 'Show in Builds', exact: true }).waitFor({ state: 'visible' });
  assert.ok((await savedBanner.innerText()).includes('/tmp/pocket-builds/developer.MyPocketCore_1.0.0.zip'));
  ok('Export tab Export to Builds exports package and reveals Show in Builds');

  const ghCard = p.getByRole('region', { name: 'GitHub Account Link' });
  await ghCard.waitFor({ state: 'visible' });
  assert.ok((await ghCard.innerText()).includes('@developer'), 'Expected linked @developer account');
  ok('Export tab shows linked @developer GitHub account');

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

  // Navigate to the Image Editor and test both mode tabs
  await nav.getByRole('button', { name: 'Image Editor', exact: true }).click();
  await p.locator('#conv-title').waitFor({ state: 'visible' });
  const icTablist = p.getByRole('tablist', { name: 'Image tool mode' });
  const icTabs = (await icTablist.getByRole('tab').allInnerTexts()).map((s) => s.trim());
  assert.deepEqual(icTabs, ['Create .bin', 'Open .bin']);
  assert.equal(await icTablist.locator('[role="tab"] svg.tab-ic').count(), 2);
  assert.equal(await p.getByRole('group', { name: 'What are you making' }).getByRole('button').count(), 2);
  await p.getByRole('button', { name: 'Choose image…', exact: true }).first().waitFor({ state: 'visible' });
  // The mock file dialog returns a path; place an image on the exact-size canvas, move it, scale it, undo.
  await p.getByRole('button', { name: 'Choose image…', exact: true }).first().click();
  const edCanvas = p.locator('canvas.cz-canvas');
  await edCanvas.waitFor({ state: 'visible' });
  const edBox = await edCanvas.boundingBox();
  await p.mouse.move(edBox.x + edBox.width / 2, edBox.y + edBox.height / 2);
  await p.mouse.down();
  await p.mouse.move(edBox.x + edBox.width / 2 + 20, edBox.y + edBox.height / 2 + 10);
  await p.mouse.up();
  await p.getByRole('button', { name: 'Fill', exact: true }).click();
  await p.getByRole('button', { name: 'Undo', exact: true }).click();
  await p.getByRole('button', { name: 'Save .bin…' }).waitFor({ state: 'visible' });
  ok('Image composer places, moves, scales and undoes on the exact-size canvas');
  await p.getByRole('tab', { name: 'Open .bin' }).click();
  await p.locator('input[placeholder="/path/to/icon.bin"]').fill('/tmp/icon.bin');
  await p.getByRole('button', { name: 'Open', exact: true }).click();
  await p.locator('img[alt="Decoded Analogue Pocket .bin output"]').waitFor({ state: 'visible' });
  ok('Image Editor renders both the create and open tabs cleanly');

  // Navigate through Builds and Check
  for (const [label, titleId] of [
    ['Builds', '#builds-title'],
    ['Check', '#check-title'],
  ]) {
    await nav.getByRole('button', { name: label, exact: true }).click();
    await p.locator(titleId).waitFor({ state: 'visible' });
  }
  ok('Builds and Check views navigate and render cleanly');

  // Unified Diagnostics view: verify 4 tabs + Screenshot Decoder telemetry
  await nav.getByRole('button', { name: 'Diagnostics', exact: true }).click();
  await p.locator('#diag-title').waitFor({ state: 'visible' });
  const diagTablist = p.getByRole('tablist', { name: 'Diagnostics workspaces' });
  const diagTabs = (await diagTablist.getByRole('tab').allInnerTexts()).map((s) => s.trim());
  assert.deepEqual(diagTabs, [
    'Check Runs',
    'Screenshot Decoder',
    'Run Notes',
    'Card & Settings',
  ]);
  assert.equal(await diagTablist.locator('[role="tab"] svg.tab-ic').count(), 4);
  await p.getByRole('tab', { name: 'Run Notes' }).click();
  await p.locator('.dg-panel').waitFor({ state: 'visible' });
  await p.getByRole('tab', { name: 'Card & Settings' }).click();
  await p.getByRole('button', { name: 'Read Card Diagnostics' }).waitFor({ state: 'visible' });

  await p.getByRole('tab', { name: 'Screenshot Decoder' }).click();
  const shotBtn = p.locator('.dg-shot-list').getByRole('button', { name: /20261201_114847\.png/ });
  await shotBtn.waitFor({ state: 'visible' });
  await shotBtn.click();
  const decDetail = p.locator('.dg-dec-detail');
  await decDetail.locator('.rd').waitFor({ state: 'visible' });
  const decText = await decDetail.innerText();
  assert.ok(decText.includes('Player / Info Report'), `Expected Player / Info Report, got: ${decText}`);
  assert.ok(decText.includes('Sunset Bridge.flac'), `Expected Sunset Bridge.flac, got: ${decText}`);
  assert.ok(decText.includes('FLAC 44.1 kHz / 16-bit'), `Expected FLAC codec row, got: ${decText}`);
  assert.ok(decText.includes('0.9.4'), `Expected firmware 0.9.4, got: ${decText}`);
  assert.ok(!decText.includes('0 tests'), 'Player / Info Report must never render "0 tests"');
  ok('Unified Diagnostics view renders all 4 tabs and decodes Screenshot Decoder telemetry cleanly');

  // Navigate to Quartus VM view and verify visual phases, collapsible process table, split refresh, dismissable alerts, Queue & Disk tabs, & VM config tab
  await nav.getByRole('button', { name: 'Quartus VM', exact: true }).click();
  await p.locator('#qv-title').waitFor({ state: 'visible' });
  await p.locator('.qv-metrics .qv-metric-card').first().waitFor({ state: 'visible' });
  assert.equal(await p.locator('.qv-metrics .qv-metric-card').count(), 3);
  await p.locator('.qv-fit-card').first().waitFor({ state: 'visible' });
  // Two external fits of the same owner and project must both render (duplicate list keys froze the page).
  assert.equal(await p.locator('.qv-fit-card').count(), 3, 'Expected three active fit cards');
  // Concurrent fits: the page shows how many slots are used and whether another fit would start.
  assert.match(await p.locator('#qv-capacity-badge').innerText(), /3\/4 fit slots/);
  const capNote = await p.locator('#qv-capacity-note').innerText();
  assert.ok(capNote.includes('Up to 4 fits run at once') && capNote.includes('14.0 GB RAM free') && capNote.includes('would start right away'), capNote);
  assert.ok((await p.locator('.qv-fit-card .qv-phase-box').count()) >= 4, 'Expected visual compile phase steps');
  assert.ok(
    (await p.locator('.qv-fit-card').first().innerText()).includes('Claude') &&
      (await p.locator('.qv-fit-card').first().innerText()).includes('feat/gpu-int5-l1n'),
    'Expected AI agent badge and git branch pill on active fit card',
  );
  // Open collapsible details drawer and add a custom detail
  const fitDetails = p.locator('.qv-fit-card details.qv-fit-details').first();
  await fitDetails.locator('summary').click();
  const procTableText = await fitDetails.locator('.qv-table').last().innerText();
  assert.ok(procTableText.includes('taualpha'), 'Expected process owner in collapsible details');
  await fitDetails.getByRole('button', { name: 'Add detail', exact: true }).click();
  await fitDetails.locator('input.qv-detail-input.label').fill('Note');
  await fitDetails.locator('input.qv-detail-input.value').fill('Testing timing closure');
  await fitDetails.getByRole('button', { name: 'Add', exact: true }).click();
  assert.ok((await fitDetails.innerText()).includes('Testing timing closure'), 'Expected custom detail row added');
  // Dismiss an alert and verify restore button works
  const initialAlertCount = await p.locator('.qv-alerts .qv-alert').count();
  assert.ok(initialAlertCount >= 1, 'Expected at least 1 VM alert to test dismissal');
  await p.locator('.qv-alerts .qv-alert .qv-alert-dismiss').first().click();
  assert.equal(await p.locator('.qv-alerts .qv-alert').count(), initialAlertCount - 1);
  await p.locator('.qv-restore-alerts').click();
  assert.equal(await p.locator('.qv-alerts .qv-alert').count(), initialAlertCount);
  // Test split auto-refresh menu
  await p.locator('.qv-split-timer').click();
  await p.getByRole('menuitemradio', { name: 'Every 5s' }).click();
  assert.match(await p.locator('.qv-split-timer').innerText(), /Auto · 5s/);
  await p.locator('.qv-split-timer').click();
  await p.getByRole('menuitemradio', { name: 'Off (Manual)' }).click();
  // Switch through Queue & Jobs, Disk & Folders, and VM Configuration tabs
  await p.getByRole('tab', { name: /^Queue/ }).click();
  await p.locator('.qv-queue-list li.running').first().waitFor({ state: 'visible' });
  assert.equal(await p.locator('.qv-queue-list li.waiting').count(), 3, 'three jobs wait in the Queue tab');
  assert.match(await p.locator('.qv-queue-list li.waiting').first().innerText(), /gpu_int6_seed1/, 'the ranked job is first in line');
  assert.ok(await p.getByRole('button', { name: /Move .* down/ }).first().isEnabled(), 'waiting jobs can be moved without dragging');
  assert.ok(await p.getByRole('button', { name: 'Pause' }).first().isVisible(), 'a running job can be paused');
  await p.getByRole('tab', { name: /^History/ }).click();
  await p.locator('.qv-jobs li.done').first().waitFor({ state: 'visible' });
  await p.getByRole('tab', { name: /Disk & Folders/ }).click();
  await p.locator('.qv-folders li').first().waitFor({ state: 'visible' });
  await p.getByRole('tab', { name: 'VM Configuration' }).click();
  await p.locator('#qvm-heading').waitFor({ state: 'visible' });
  await p.getByRole('tab', { name: /Live Monitor/ }).click();
  ok('Quartus VM view renders visual compile phases, agent/branch tags, dismissable alerts, split refresh, and all 5 tabs');

  // Navigate to MCP Server view and exercise server toggle, Hide to Tray, and client connect
  await nav.getByRole('button', { name: 'MCP Server', exact: true }).click();
  await p.locator('#mcp-title').waitFor({ state: 'visible' });
  await p.getByRole('button', { name: 'Hide to Tray', exact: true }).click();
  await p.getByRole('button', { name: 'Stop Server', exact: true }).click();
  await p.getByRole('button', { name: 'Start Exposed Server', exact: true }).waitFor({ state: 'visible' });
  await p.locator('#sidebar .nav-live-dot').waitFor({ state: 'hidden' });
  await p.getByRole('button', { name: 'Start Exposed Server', exact: true }).click();
  await p.getByRole('button', { name: 'Stop Server', exact: true }).waitFor({ state: 'visible' });
  await p.locator('#sidebar .nav-live-dot').waitFor({ state: 'visible' });

  await p.locator('.ms-list').first().getByRole('button', { name: 'Connect (HTTP)', exact: true }).first().click();
  await p.locator('.ms-list').first().getByText('Connected (HTTP)', { exact: true }).first().waitFor({ state: 'visible' });
  ok('MCP Server view toggles server, Hide to Tray, and Connect (HTTP)');

  // Navigate to Skill & KB view and exercise Browse, Learn & Pull Requests and Sync tabs
  await nav.getByRole('button', { name: 'Skill & KB', exact: true }).click();
  await p.locator('#skill-title').waitFor({ state: 'visible' });

  await p.getByLabel('Search skill knowledge base').fill('interact');
  await p.getByLabel('Filter KB trust status').selectOption('hardware-validated');
  const kb79Btn = p.locator('.sk-doc-list').getByRole('button', { name: /KB-079/ });
  await kb79Btn.waitFor({ state: 'visible' });
  await kb79Btn.click();
  const readerText = await p.locator('.sk-doc-reader').innerText();
  assert.ok(readerText.includes('KB-079'), 'Expected KB-079 in doc reader');
  assert.ok(readerText.includes('Analogue Pocket silently caps Interact UI variables.'), 'Expected KB-079 markdown body');
  ok('Skill & KB Browse tab filters KB entries and reads KB-079');

  await p.getByRole('tab', { name: /^Sync/ }).click();
  await p.getByRole('button', { name: 'Check for Updates', exact: true }).click();
  await p.locator('.sk-ok', { hasText: 'Updated to commit' }).waitFor({ state: 'visible' });
  ok('Skill & KB Sync tab checks updates');

  await p.getByRole('tab', { name: /Learn & Pull Requests/ }).click();
  await p.getByLabel('Entry Title').fill('SDRAM clock phase margin check');
  await p.getByLabel('Claim').fill('Shifting SDRAM clock by -2.5ns eliminates read errors at 133 MHz.');
  await p.locator('#learn-evidence').fill('Verified with 10 Quick Check runs on hardware.');
  await p.getByRole('button', { name: 'Preview Markdown', exact: true }).click();
  await p.locator('.sk-preview').waitFor({ state: 'visible' });
  await p.getByRole('button', { name: 'Save to Learn Queue', exact: true }).click();
  await p.locator('.sk-ok', { hasText: 'Saved draft "SDRAM clock phase margin check" to queue.' }).waitFor({ state: 'visible' });
  const newLearnRow = p.locator('.sk-list li', { hasText: 'SDRAM clock phase margin check' });
  await newLearnRow.waitFor({ state: 'visible' });
  await newLearnRow.getByRole('button', { name: 'Open Pull Request', exact: true }).click();
  await p.locator('.sk-ok', { hasText: 'Opened Pull Request #77' }).waitFor({ state: 'visible' });
  await newLearnRow.getByRole('button', { name: /PR #77/ }).waitFor({ state: 'visible' });
  ok('Skill & KB Learn & Pull Requests tab saves draft to queue and opens PR #77');

  // Navigate to Help documentation view and exercise search + chapter tabs
  await nav.getByRole('button', { name: 'Help', exact: true }).click();
  await p.locator('#help-title').waitFor({ state: 'visible' });
  await p.getByRole('tab', { name: /MCP Tools/ }).click();
  assert.ok((await p.locator('.hp-stack').innerText()).includes('pocket_quartus_fit_start'));
  await p.getByLabel('Search CLI and MCP documentation').fill('virtual-pins');
  assert.ok((await p.locator('.hp-stack').innerText()).includes('--virtual-pins'));
  await p.getByRole('button', { name: 'Clear', exact: true }).click();
  ok('Help view renders full MCP & CLI documentation tabs and live search');

  assert.deepEqual(errors, [], `No console/page/unmocked errors expected, got: ${errors.join('; ')}`);
  ok('no page errors and no unmocked commands');

  await browser.close();
  console.log(`\n${passed} checks passed`);
})().catch((e) => {
  console.error('\nFAILED:', e.message);
  process.exit(1);
});
