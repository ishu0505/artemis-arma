# Decisions

The index of project decisions, with the reason and evidence for each.
Each decision is one file in `docs/decisions/`, named
`D-NNN-<short-name>.agentk.md` (`DECISIONS_DIR` in
`.agents/agent-kit.conf`), written with the `lineage` skill. A file is never
rewritten; a changed mind is a new decision, and the old one's status
becomes `superseded by D-NNN`. `check.sh` keeps this table and the files in
step.

| ID | Decision | Status | Date |
|---|---|---|---|
| [D-001](docs/decisions/D-001-cli-release.agentk.md) | Initial CLI release scope | accepted | 2026-12-20 |
| [D-002](docs/decisions/D-002-session-policy.agentk.md) | Session modes and approval rules | accepted | 2026-12-20 |
| [D-003](docs/decisions/D-003-local-history.agentk.md) | Local approval history | accepted | 2026-12-20 |
| [D-004](docs/decisions/D-004-simulated-service-core.agentk.md) | Test the service core before live integration | accepted | 2026-12-20 |
| [D-005](docs/decisions/D-005-simulation-ipc.agentk.md) | Separate simulation controller and adapter IPC | accepted | 2026-12-20 |
| [D-006](docs/decisions/D-006-installation-profiles.agentk.md) | Per-machine installation profiles and uninstall | accepted | 2026-12-20 |
| [D-007](docs/decisions/D-007-simple-provider-bridge.agentk.md) | Simple-profile provider bridge and conservative classification | accepted | 2026-12-20 |
| [D-008](docs/decisions/D-008-terminal-dashboard.agentk.md) | Interactive terminal dashboard over the daemon control socket | accepted | 2026-12-21 |
