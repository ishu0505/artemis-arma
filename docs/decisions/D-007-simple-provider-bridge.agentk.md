---
id: D-007
status: accepted
date: 2026-12-20
supersedes: none
source_paths: [src/adapters.rs, src/ipc.rs, src/main.rs, tests/adapters.rs]
---

# D-007: Simple-profile provider bridge and conservative classification

- **Decision:** Implement a separate Simple-profile socket and hook executable entry point for the three documented native CLI hook shapes. Require a controller-issued private capability file and exact provider/session identity. Normalize in memory and retain only structured metadata. Initially consider straightforward recognized shell commands eligible. Compound commands, unknown executables, script wrappers, human-input tools and unverified tool categories fall back to native behavior.
- **Why:** The owner chose the simple profile for the first implementation. The initial compatibility research verified shell approval events, and the agreed rules require uncertain requests to follow native handling.
- **Rejected:** Treating every hook event or arbitrary command string as already classified would undermine whitelist and blacklist matching and trustworthy history.
- **Evidence:** The provider decoder, Simple-profile IPC tests and three-provider synthetic bridge smoke test check official response shapes, exact session identity, rule denial, compound fallback and service failure.
- **Reverse if:** Additional provider-specific fixtures establish reliable classification of compound operations, file tools, MCP tools or other request types.
- **Open:** Automatic session discovery, provider cancellation correlations, expanded tool coverage, installation/uninstall and the Protected profile.
