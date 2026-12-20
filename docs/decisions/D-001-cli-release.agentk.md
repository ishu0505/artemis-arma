---
id: D-001
status: accepted
date: 2026-12-20
supersedes: none
source_paths: [PLAN.agentk.md]
---

# D-001: Initial CLI release scope

- **Decision:** Build a standalone Rust service and CLI controller for Codex, Claude Code and Antigravity in the first release. Target macOS, Omarchy, Fedora and Ubuntu. Offer standalone executables and an optional macOS background service. Desktop agent adapters are deferred.
- **Why:** The owner explicitly chose CLI integration first, Rust, these four platforms and standalone installation.
- **Rejected:** Desktop-first integration is deferred by the owner. Other language choices are described in the plan.
- **Evidence:** The [CLI compatibility research](../research/cli-compatibility.agentk.md) records initial macOS approval and native fallback tests for all three CLIs.
- **Reverse if:** Platform or provider compatibility requires changing the release scope; review with the owner.
- **Open:** Linux service packaging and compatibility tests, binary names, and eventual desktop UI.
