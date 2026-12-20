---
id: D-005
status: accepted
date: 2026-12-20
supersedes: none
source_paths: [src/ipc.rs, src/main.rs, src/service.rs, tests/ipc.rs]
---

# D-005: Separate simulation controller and adapter IPC

- **Decision:** Use a private Unix-domain socket for the simulation adapter interface, a random in-memory capability tied to the live generation of one exact session, and controller-only mode, rule and capability administration. On disconnect, revocation, cancellation or service failure, the simulation must never return a second or unauthorized approval.
- **Why:** This implementation choice tests the approved per-session isolation and cancellation requirements while the production human-control boundary is being investigated.
- **Rejected:** A single shared IPC command interface would allow the simulated adapter to invoke policy mutation commands.
- **Evidence:** The [IPC tests](../../tests/ipc.rs) and multi-process smoke test verify scope isolation, prohibited mutation, timing, cancellation, revocation, socket cleanup and malformed-frame handling.
- **Reverse if:** The protected production authority requires a different transport. Preserve the role separation and session-specific tests.
- **Open:** OS-backed human authorization and protection from an unrestricted same-user process. See [user-control research](../research/user-control-boundary.agentk.md).
