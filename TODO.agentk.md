# Todo

Next ID: 6

## T-001: Review and approve the design with the human

Category: task
Status: open
Priority: high
Added: 2026-12-20
From: agent-kit T-021
Refs: `README.md`, `PLAN.agentk.md`

Clarify use cases, named sessions, UI, control and authentication boundary, timer behavior, client limitations, language, installation and persistence. Write an understandable, human-approved design/ADR and agree on the PR sequence before implementing.

## T-002: Verify the provider approval contracts with harmless fixtures

Category: task
Status: open
Priority: high
Added: 2026-12-20
From: T-001
Refs: `PLAN.agentk.md`

Verify actual installed CLI and desktop versions, session IDs, supported approval events, trust and policy behavior, cancellation, and timing. Exercise harmless requests in isolated fixtures after design approval. Record unsupported request categories and observed results.

## T-003: Build the standalone service and multi-session registry

Category: task
Status: open
Priority: high
Added: 2026-12-20
From: T-002
Refs: `PLAN.agentk.md`

Implement the approved local service and user controls. Track separately named terminal and desktop sessions, current activity when known, on/off state, delay, pending requests and last-seen state. Test concurrent timers, duplicate requests, cancellation, off, restart, stale identities and control authorization.

## T-004: Integrate Claude Code and Codex through supported approval APIs

Category: task
Status: open
Priority: high
Added: 2026-12-20
From: T-003
Refs: `PLAN.agentk.md`

Add opt-in adapters and validate per-session enable/disable, configurable delays and existing hook compatibility with harmless fixtures. Document installation, uninstallation and supported local desktop behavior.

## T-005: Integrate Antigravity and the shared session control UI

Category: task
Status: open
Priority: high
Added: 2026-12-20
From: T-004
Refs: `PLAN.agentk.md`

Add the verified Antigravity adapter and multi-session status/countdown control. Validate supported desktop surfaces and optional agent-kit integration. Document supported platforms, provider constraints and installation packaging.
