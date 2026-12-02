# Repository Contributor Guidelines

## Mandatory MCP <-> CLI Parity Invariant

Every feature exposed by the built-in MCP server (`crates/apdt-core/src/mcp.rs`) **MUST** stay in strict 1:1 parity with the `apdt` CLI (`crates/apdt-cli`).

Whenever you add, rename, or remove an MCP tool in `crates/apdt-core/src/mcp.rs`:

1. Update `CLI_MCP_PARITY` and the corresponding command handler in `crates/apdt-cli/src/parity.rs` (or `crates/apdt-cli/src/main.rs`).
2. Update `help()` and `dispatch()` in `crates/apdt-cli/src/main.rs` so the command and flags are documented and routed.
3. Update `docs/CLI_AND_MCP.md` to document the new or changed CLI command/flags alongside the MCP tool.
4. Route new CLI commands through `apdt_core::mcp::invoke_tool_json(...)` where possible so TCC guards, validation, and host callbacks are never duplicated.

This invariant is enforced automatically in CI by `cli_and_mcp_stay_in_strict_1_to_1_parity` in `crates/apdt-cli/tests/mcp_stdio.rs`.

## Git Attribution

- Commit solely under the repository owner's configured git identity (`Abel Santos <alfatreze@gmail.com>`). Never add `Co-Authored-By:` or AI attribution trailers.
