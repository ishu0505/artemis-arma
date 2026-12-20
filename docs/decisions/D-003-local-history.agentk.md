---
id: D-003
status: accepted
date: 2026-12-20
supersedes: none
source_paths: [PLAN.agentk.md]
---

# D-003: Local approval history

- **Decision:** Keep approval history and session settings separately in a local SQLite database. Retain sanitized history for ten days only, and preserve settings on service restart.
- **Why:** The owner delegated the storage choice for future desktop use and explicitly specified ten-day history retention. SQLite was selected for local structured queries and a single portable datastore.
- **Rejected:** Unlimited or 90-day event retention would conflict with the owner's ten-day limit. Raw prompts and complete tool arguments are excluded by the project requirements.
- **Evidence:** No storage benchmark yet. Validate schema, retention, restart and failure behavior in T-003.
- **Reverse if:** Measured storage or platform requirements warrant review with the owner.
- **Open:** Provider-specific redaction and final production datastore location.
