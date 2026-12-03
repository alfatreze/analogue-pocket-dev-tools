# Quartus fits widget (macOS)

A WidgetKit extension (small, medium and large) that shows the Quartus fits in progress. It is
built without an Xcode project and embedded in the app bundle at `Contents/PlugIns/QuartusWidget.appex`.

## How it works

- The widget is sandboxed and cannot reach the VM. The desktop app polls the VM once a minute (the
  same poll as Quartus notifications) and writes `widget-snapshot.json` into its config directory
  (`~/Library/Application Support/com.alfatreze.analogue-pocket-dev-tools/`). The writer is
  `crates/apdt-core/src/quartus_widget.rs`; it only runs while **Settings → macOS widget → Share Quartus
  fits with the widget** is on (off by default).
- The widget reads that one file through a read-only `home-relative-path` sandbox exception
  (`QuartusWidget.entitlements`). App Groups are not used: they need a Team ID, and the app ships
  ad-hoc signed.
- Sizes: small shows one fit as a segmented progress bar with dots for the others; medium shows one fit
  with its phases, progress and ETA (`est`); large shows the phase timeline of one fit plus up to three
  others. With several fits the widget rotates through them every 15 s.

## Build

```bash
node widget/build.cjs        # from src-tauri; writes widget/build/QuartusWidget.appex
```

Tauri runs it as `beforeBundleCommand` and copies the result in with `bundle.macOS.files`. It does
nothing off macOS. Set `APPLE_SIGNING_IDENTITY` to sign with a real identity (adds the hardened runtime).

## Signing rules that matter

- The extension must carry the `app-sandbox` entitlement, or macOS will not load it.
- Sign the `.appex` on its own, with its entitlements, then sign the app **without** `--deep`. `--deep`
  re-signs nested code without its entitlements and the extension stops registering.
- Test from `~/Applications` or `/Applications`; widgets are not picked up from other folders.

## Tests

- Rust: `cargo test -p apdt-core --test quartus_widget` (snapshot contents, ordering, atomic write).
- Swift (decoding, formatting, rotation, staleness):

```bash
mkdir -p /tmp/w && cp widget/Tests/ModelTests.swift /tmp/w/main.swift \
  && swiftc -O widget/Sources/Model.swift /tmp/w/main.swift -o /tmp/w/t && /tmp/w/t
```
