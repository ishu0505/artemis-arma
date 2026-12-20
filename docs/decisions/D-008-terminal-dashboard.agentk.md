---
id: D-008
status: accepted
date: 2026-12-21
supersedes: none
source_paths: [src/tui.rs, src/main.rs, Cargo.toml, README.md]
---

# D-008: Interactive terminal dashboard over the daemon control socket

- **Decision:** Build `artemis-arma ui` as a thin interactive terminal dashboard (`ratatui` + `crossterm`) that polls structured JSON snapshots (`status-json`, `rules-json`, `history-json`) from the running background daemon over `control.sock` and dispatches user actions (`mode`, `off`, `cancel`, `rename`) through the same control socket. Track verified sessions via hook auto-discovery, with optional `--path` / `/` filtering in the UI.
- **Why:** Users managing multiple concurrent Claude Code, Codex and Antigravity sessions across terminals need live countdown visibility and single-key control without hand-typing session IDs, while keeping all policy state and exclusive SQLite ownership strictly inside the daemon.
- **Rejected:** Direct SQLite reads from the UI (conflicts with exclusive DB locking and misses live in-memory countdowns); parsing human-formatted `status` text (fragile); desktop GUI/web UI first (heavier packaging and larger attack surface before CLI release).
- **Evidence:** The daemon already exposes a private `0600` `control.sock` with tab-delimited commands; `ratatui` + `crossterm` have zero C/system library dependencies and compile cleanly on macOS, Fedora, Omarchy and Ubuntu.
- **Reverse if:** A native desktop tray/menu-bar UI replaces the terminal dashboard or a protected transport changes how UI clients authenticate.
- **Open:** Optional Phase-2 read-only OS process radar for idle agents that have not fired their first hook yet.
