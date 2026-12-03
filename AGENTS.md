# Repository Contributor Guidelines

## Mandatory MCP <-> CLI Parity Invariant

Every feature exposed by the built-in MCP server (`crates/apdt-core/src/mcp.rs`) **MUST** stay in strict 1:1 parity with the `apdt` CLI (`crates/apdt-cli`).

Whenever you add, rename, or remove an MCP tool in `crates/apdt-core/src/mcp.rs`:

1. Update `CLI_MCP_PARITY` and the corresponding command handler in `crates/apdt-cli/src/parity.rs` (or `crates/apdt-cli/src/main.rs`).
2. Update `help()` and `dispatch()` in `crates/apdt-cli/src/main.rs` so the command and flags are documented and routed.
3. Update `docs/CLI_AND_MCP.md` to document the new or changed CLI command/flags alongside the MCP tool.
4. Route new CLI commands through `apdt_core::mcp::invoke_tool_json(...)` where possible so TCC guards, validation, and host callbacks are never duplicated.

### CLI-only wait loops

`apdt quartus-fit wait`, `run` and `watch` are CLI-only loops over MCP tools, with no MCP tool of their own, so they are exempt from the 1:1 rule. `wait`/`run` poll `pocket_quartus_fit_status`/`pocket_quartus_fit_pull`; `watch` polls `pocket_quartus_fit_events`. Every MCP call they make stays bounded (55 s max). Keep their exit codes (`0, 10, 11, 12, 20, 30, 40, 2, 1`) in sync with `docs/CLI_AND_MCP.md` and `apdt quartus-fit --help`.

This invariant is enforced automatically in CI by `cli_and_mcp_stay_in_strict_1_to_1_parity` in `crates/apdt-cli/tests/mcp_stdio.rs`.

## Release Checklist (every release, in this order)

A release is not ready to tag until all of this is committed. The `preflight` job in `.github/workflows/release.yml` fails the tag build if the notes, versions or doc version line are missing.

1. **Version bump** to `X.Y.Z` in `Cargo.toml` (workspace), `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, `ui/package.json` and the first two `"version"` entries of `ui/package-lock.json`; run `cargo check` in the root and in `src-tauri` so both `Cargo.lock` files follow; set the `(`vX.Y.Z`)` version line at the top of `docs/CLI_AND_MCP.md`.
2. **Release notes**: write `docs/release-notes/vX.Y.Z.md`, starting with `## What's New in vX.Y.Z`, then `###` sections of bullets in the style of earlier releases (the in-app changelog parses headings, bullets, `` `code` `` and `**bold**` only). The release workflow publishes this file as the GitHub release body, which is what the in-app **Release History & Changelog** shows. Describe user-visible changes only, and only what is verified in the code.
3. **Documentation**, whenever the release touches them:
   - `README.md`: MCP tool count (appears three times: the developer-reference line at the top, the MCP Server feature bullet, and the MCP section; `documented_tool_counts_match_the_live_tool_list` in `crates/apdt-cli/tests/mcp_stdio.rs` fails if any count, here or in `docs/CLI_AND_MCP.md` or `apdt --help`, is stale), the "What's Included" feature bullets, the Quartus workflow bullets, and the CLI quick reference (keep subcommand lists identical to `apdt --help`).
   - `docs/CLI_AND_MCP.md`: tool counts (the parity line, the Table of Contents entry and the section 3 heading), the tool table row and hint badge (`RO`/`W`/`D`) for every added or changed MCP tool, CLI flags, exit codes, and event kinds.
   - In-app Help renders `docs/CLI_AND_MCP.md` through `?raw` at build time, so it is only current if the doc is updated **before** the tag. Never fix docs after tagging and expect the shipped app to change.
4. **Checks** (all must pass; fix real failures, never skip them): `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, the same clippy in `src-tauri`, and in `ui`: `npm run check`, `npm run build`, `node scripts/ui-audit.cjs` and the Playwright smoke test `scripts/apdt-smoke-test.cjs`. When you rename or move a UI control, update that smoke test in the same change.
5. **Clean-clone check**: clone the repository fresh and run the tests there. `.gitignore` excludes `*.log`; new test fixtures with that extension need an explicit `!` rule, or CI will not see them.
6. **Cross-platform guard**: macOS-only APIs (for example `set_badge_label`, `NSApplication`) must be behind `#[cfg(target_os = "macos")]`; code and imports used only inside `#[cfg(unix)]` tests must not trigger unused warnings on Windows.
7. **Tag and push** only after the above is committed and pushed to `main`: `git tag -a vX.Y.Z`, then push the tag. Never move or delete a published tag without the owner's say-so.
8. After the workflow finishes, confirm the release has all assets plus `SHA256SUMS.txt` and that its body is the notes file.

## Git Attribution

- Commit solely under the repository owner's configured git identity (`Abel Santos <alfatreze@gmail.com>`). Never add `Co-Authored-By:` or AI attribution trailers.
