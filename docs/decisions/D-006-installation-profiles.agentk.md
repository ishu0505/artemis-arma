---
id: D-006
status: accepted
date: 2026-12-20
supersedes: none
source_paths: [PLAN.agentk.md, docs/research/user-control-boundary.agentk.md]
---

# D-006: Per-machine installation profiles and uninstall

- **Decision:** Implement the simple user-level control profile first. Provide a per-machine installation choice between simple and stronger OS-protected control when both are available. The simple profile trusts the user-level controller and separates adapter capabilities from policy controls. It does not promise protection against an unrestricted process running under the same OS account.
- **Why:** The owner chose the simple profile for initial development and requested a choice for each installed system, as well as the ability to uninstall from a MacBook, PC or server.
- **Rejected:** Requiring a privileged helper for every initial installation would conflict with the selected simple starting point.
- **Evidence:** The [user-control research](../research/user-control-boundary.agentk.md) describes the platform trade-off. Existing IPC tests verify role separation under the simple model.
- **Reverse if:** The owner changes the preferred trust model or a platform requires the stronger option for safe deployment.
- **Open:** Implement and validate the protected option before listing it as available. Define platform install manifests, owned hook removal and optional settings removal.
