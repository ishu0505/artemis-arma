---
id: D-004
status: accepted
date: 2026-12-20
supersedes: none
source_paths: [src/service.rs, src/store.rs, src/main.rs]
---

# D-004: Test the service core before live integration

- **Decision:** Start the Rust implementation as a single-owner foreground simulation. Keep active modes and monotonic countdowns in memory. Persist remembered settings, global and session rules, and sanitized history in SQLite. The controller accepts explicitly simulated eligibility and structured classification, and cannot emit a provider hook response.
- **Why:** This is the implementation approach chosen for the owner's instruction to begin T-003. It allows testing session isolation, cancellation, policy precedence and restart while the production user-control boundary is still under investigation.
- **Rejected:** Publishing a live approval socket at this stage would require trusting caller identity and control authorization before these contracts are verified.
- **Evidence:** Integration tests in [service.rs](../../tests/service.rs) cover mode timing, duplicate handling, rules, cancellation, staleness, persistence and retention. The [service core guide](../service-core.agentk.md) records the CLI smoke test.
- **Reverse if:** Production adapter integration requires a different transport or concurrency model. Preserve the tested state-machine behavior.
- **Open:** Authenticated IPC, user-control authorization, provider normalization and the service lifecycle on target Linux distributions.
