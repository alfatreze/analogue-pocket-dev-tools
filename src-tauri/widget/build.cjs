#!/usr/bin/env node
// Builds the Quartus fits WidgetKit extension (a universal, sandboxed .appex) without Xcode
// projects: swiftc per architecture, lipo, hand-assembled bundle, inside-out ad-hoc signing.
// No-op off macOS so it can run as Tauri's beforeBundleCommand on every platform.
//
//   node widget/build.cjs [--out <dir>]
//
// Env: APPLE_SIGNING_IDENTITY  signing identity (default "-", ad-hoc); WIDGET_VERSION  override
// the bundle version (default: read from tauri.conf.json).
'use strict';
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

if (process.platform !== 'darwin') {
  console.log('widget: skipped (macOS only)');
  process.exit(0);
}

const here = __dirname;
const outIdx = process.argv.indexOf('--out');
const out = path.resolve(outIdx > 0 ? process.argv[outIdx + 1] : path.join(here, 'build'));
const appex = path.join(out, 'QuartusWidget.appex');
const run = (cmd, args) => execFileSync(cmd, args, { stdio: 'inherit' });

const version =
  process.env.WIDGET_VERSION ||
  JSON.parse(fs.readFileSync(path.join(here, '..', 'tauri.conf.json'), 'utf8')).version;
const identity = process.env.APPLE_SIGNING_IDENTITY || '-';

fs.rmSync(out, { recursive: true, force: true });
fs.mkdirSync(path.join(appex, 'Contents', 'MacOS'), { recursive: true });

const sources = ['Model.swift', 'Views.swift', 'Widget.swift'].map((f) => path.join(here, 'Sources', f));
const slices = [];
for (const arch of ['arm64', 'x86_64']) {
  const bin = path.join(out, `QuartusWidget-${arch}`);
  run('swiftc', [
    '-parse-as-library', '-O',
    '-target', `${arch}-apple-macos14.0`,
    '-application-extension',
    '-Xlinker', '-e', '-Xlinker', '_NSExtensionMain',
    '-framework', 'SwiftUI', '-framework', 'WidgetKit',
    ...sources, '-o', bin,
  ]);
  slices.push(bin);
}
run('lipo', ['-create', ...slices, '-output', path.join(appex, 'Contents', 'MacOS', 'QuartusWidget')]);
slices.forEach((s) => fs.rmSync(s));

const plist = fs
  .readFileSync(path.join(here, 'Info.plist'), 'utf8')
  .replace(/(<key>CFBundleShortVersionString<\/key><string>)[^<]*/, `$1${version}`);
fs.writeFileSync(path.join(appex, 'Contents', 'Info.plist'), plist);

// The extension must be sandboxed or macOS refuses to load it. Sign the .appex alone, with its
// entitlements, and never re-sign it afterwards with --deep (that strips them).
const signArgs = ['--force', '--sign', identity, '--entitlements', path.join(here, 'QuartusWidget.entitlements')];
if (identity !== '-') signArgs.push('--options', 'runtime', '--timestamp');
run('codesign', [...signArgs, appex]);
run('codesign', ['--verify', '--strict', '-v', appex]);
console.log(`widget: built ${appex} (v${version}, identity ${identity === '-' ? 'ad-hoc' : identity})`);
