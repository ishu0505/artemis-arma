# Todo

Next ID: 8

## T-001: Review and approve the design with the human

Category: task
Status: doing
Priority: high
Added: 2026-12-20
From: agent-kit T-021
Refs: `README.md`, `PLAN.agentk.md`

Clarify use cases, named sessions, UI, control and authentication boundary, timer behavior, CLI client limitations, approval modes, whitelist/blacklist matching, approval history and retention, language, installation and persistence. Record the agreed Rust, CLI-first, macOS/Omarchy/Fedora/Ubuntu, standalone installation, ten-day history and restart-disabled requirements. Functional requirements are agreed and recorded in the decision index. Simple user-level profile selected for the initial implementation. Protected authentication will be an optional per-machine install choice when validated. Complete transport and packaging details.

## T-002: Verify the provider approval contracts with harmless fixtures

Category: task
Status: doing
Priority: high
Added: 2026-12-20
From: T-001
Refs: `PLAN.agentk.md`, `docs/research/cli-compatibility.agentk.md`

Verify actual installed Codex, Claude Code and Antigravity CLI versions together in the first compatibility milestone, session IDs, supported approval events, trust and policy behavior, cancellation, and timing. Exercise harmless requests in isolated fixtures after design approval. Record unsupported request categories and observed results.

## T-003: Build the standalone service and multi-session registry

Category: task
Status: doing
Priority: high
Added: 2026-12-20
From: T-002
Refs: `PLAN.agentk.md`, `docs/service-core.agentk.md`, `docs/research/user-control-boundary.agentk.md`, `src/`, `tests/`

Implement the approved local service and user controls. Track separately named CLI sessions, current activity when known, mode, whitelist/blacklist rules, delay, pending requests and last-seen state. Implement Native, Approve all and Whitelist only modes. Inherit global whitelist/blacklist defaults with explicit per-session overrides, then apply blacklist precedence to the effective rules. Use the proposed local SQLite datastore for sanitized approval history and session settings. Retain history for ten days only. On restart, remember settings and history while starting in Native mode and discarding pending automatic approvals. Test concurrent timers, duplicate requests, cancellation, off, rule precedence, global inheritance, session override isolation, ambiguous matches, restart, stale identities and control authorization.

Progress: the initial Rust simulation, SQLite schema, policy engine, countdown and foreground controller are implemented. Six state-machine and seven IPC integration tests, Clippy and multi-process smoke checks pass. The simulation Unix socket authenticates session-scoped capabilities, excludes policy mutation commands, and handles revocation and disconnect. Simple-profile control path and private capability file provisioning are implemented. Next: validate integrated provider lifecycle and Linux behavior.

## T-004: Integrate Claude Code, Codex and Antigravity CLI approval APIs

Category: task
Status: doing
Priority: high
Added: 2026-12-20
From: T-003
Refs: `PLAN.agentk.md`, `docs/service-core.agentk.md`, `src/adapters.rs`, `tests/adapters.rs`

Add opt-in adapters and validate per-session modes, command/tool rules, configurable delays and existing hook compatibility with harmless fixtures. Document installation, uninstallation and supported CLI behavior.

Progress: built the three provider event decoders and the Simple-profile hook bridge with exact session identity checks, conservative command classification, and automatic session discovery (`hook <provider>` + `hook.cap`). All 20 integration tests pass. Live isolated Claude Code and Antigravity (`agy`) bridge tests passed (auto-discovery Native fallback + whitelist approval). Live Codex bridge (requires interactive hook-browser trust) and expanded non-shell tool coverage remain open.

## T-005: Complete the shared session control UI and installation

Category: task
Status: doing
Priority: high
Added: 2026-12-20
From: T-004
Refs: `PLAN.agentk.md`, `src/install.rs`, `src/paths.rs`, `src/main.rs`, `tests/install.rs`

Add the multi-session status/countdown control. Validate all three CLI adapters and optional agent-kit integration. Defer desktop integrations until after the CLI release. Validate installation and CLI behavior on macOS, Omarchy Linux, Fedora Linux and Ubuntu Linux. Provide standalone executables, with an optional macOS background service. Offer Simple and, once implemented on the target platform, Protected as per-machine installation profiles. Provide uninstall on every supported platform, disabling Artemis and removing only its own files and hook entries. Offer configuration removal and handle ten-day history retention. Document provider constraints and installation packaging.

Progress: implemented background `daemon`, remote CLI controls (`status`, `watch`, `mode`, `off`, `rule`, `history`, `stop`), XDG/macOS user paths, and cross-platform `install`/`uninstall` (macOS launchd + Linux systemd user unit, preserving existing hooks, install manifest). Remaining: live validation on Fedora and Omarchy Linux, and the deferred Protected profile.

## T-006: Build interactive terminal dashboard (TUI) for tracked agents

Category: task
Status: doing
Priority: high
Added: 2026-12-21
From: user idea
Refs: `src/main.rs`, `src/ipc.rs`, `src/service.rs`, `PLAN.agentk.md`

Deferred high-priority follow-up after initial macOS/Fedora/Omarchy CLI validation. Add an interactive `artemis-arma ui` (or `tui`) terminal dashboard (e.g. `ratatui` + `crossterm`) backed by a JSON `status-json` / `history-json` control endpoint over `control.sock`. Show live sessions, git branches, active countdown bars, pending requests, rules and recent history, with single-key controls to switch modes (`native`/`whitelist`/`all`), adjust delay, cancel a pending countdown, rename sessions, and trigger emergency `off all`.

## T-007: Add Phase-2 read-only OS process radar for idle agents in TUI

Category: task
Status: doing
Priority: medium
Added: 2026-12-21
From: T-006
Refs: `src/tui.rs`, `src/paths.rs`, `docs/decisions/D-008-terminal-dashboard.agentk.md`

Phase-2 enhancement to `artemis-arma ui`: optionally run a lightweight, read-only OS process check (`lsof` on macOS, `/proc/<pid>/cwd` on Linux) for running `claude`, `codex`, and `agy` CLI processes that have not yet fired their first hook. Display them as gray, read-only "unhooked / waiting for first command" rows showing agent + folder + git branch, and automatically upgrade/deduplicate once the real hook auto-discovers `(provider, session_id, git_root)`. Never guess session IDs or allow enabling automation on unhooked rows.
