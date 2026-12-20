---
id: D-002
status: accepted
date: 2026-12-20
supersedes: none
source_paths: [PLAN.agentk.md]
---

# D-002: Session modes and approval rules

- **Decision:** Native, Approve all and Whitelist only modes operate per session. Global whitelist and blacklist defaults may be overridden or suppressed by explicit session rules. Effective blacklist matches take priority. Remember settings across restart, with automation disabled and pending approvals discarded.
- **Why:** The owner requested global rules, local session precedence, independent modes and original provider behavior when off.
- **Rejected:** A single shared mode cannot express the requested isolated session settings.
- **Evidence:** The [plan](../../PLAN.agentk.md) records the agreed behavior. Production policy enforcement is still to be implemented and verified.
- **Reverse if:** The owner's workflow or the verified provider event contract requires a change.
- **Open:** Rule syntax, user-control authentication and provider-specific normalization.
