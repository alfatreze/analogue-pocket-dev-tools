# Backlog & Deferred Items

Tracked polish items logged from user and agent reviews for future releases.

## Quartus Fit Runner

- **Keep pulled baseline report sets per released fit**: Add `--keep-as <name>` on `quartus-fit pull` / `wait --pull` (saving pulled reports into a local baselines folder such as `~/.config/apdt/quartus-baselines/<name>`) or a `baseline save/list` command (with a matching MCP tool for 1:1 parity), so `quartus-compare` baselines survive VM cleanup. *(Logged from Claude feedback on 2026-12-03.)*
