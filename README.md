# Artemis Arma

A standalone, local approval manager for **Claude Code**, **Codex**, and **Antigravity (`agy`)** CLI sessions on **macOS** and **Linux** (Fedora, Omarchy / Arch, Ubuntu).

When you run multiple AI coding sessions at once, Artemis lets you pick **which exact session** can auto-approve safe commands, set a short **countdown delay** (for example `500 ms` or `2000 ms`) so you can cancel before it runs, and keep **every other session** in its normal native prompt flow.

- **Off by default:** Every new or restarted session starts in `native` mode (zero surprise approvals).
- **Isolated per session & folder:** Two terminals in different repos or worktrees never share settings.
- **Blacklist always wins:** Blocked rules override allow rules and `all` mode.
- **No prompts or secrets stored:** Only sanitized operation labels (`git:status`, `rg`, etc.) are kept in local SQLite for 10 days.
- **Clean uninstall:** Removes only Artemis-owned files and hook entries; your existing hooks and settings stay untouched.

---

## Install

### Prerequisites
- Rust toolchain (`cargo`) — install from [rustup.rs](https://rustup.rs/) if you don't have it yet.
- Make sure `~/.local/bin` is on your `PATH`.

### macOS (MacBook)

```sh
git clone git@github.com:ishu0505/artemis-arma.git
cd artemis-arma
cargo build --release

# Preview what will be installed (optional):
./target/release/artemis-arma install --dry-run

# Install binary, provider hooks, and macOS launchd background service:
./target/release/artemis-arma install
```

What `install` sets up on macOS:
- Binary: `~/.local/bin/artemis-arma`
- Background service: `~/Library/LaunchAgents/io.artemis-arma.daemon.plist` (loaded via `launchctl`)
- Data & sockets (`0700` private): `~/.local/share/artemis-arma/`

### Fedora Linux

```sh
# Install Rust if needed:
sudo dnf install -y rust cargo

git clone git@github.com:ishu0505/artemis-arma.git
cd artemis-arma
cargo build --release
./target/release/artemis-arma install
```

### Omarchy / Arch Linux

```sh
# Install Rust if needed:
sudo pacman -S --needed rust

git clone git@github.com:ishu0505/artemis-arma.git
cd artemis-arma
cargo build --release
./target/release/artemis-arma install
```

### Ubuntu Linux

```sh
# Install Rust if needed (or use rustup):
sudo apt update && sudo apt install -y cargo rustc

git clone git@github.com:ishu0505/artemis-arma.git
cd artemis-arma
cargo build --release
./target/release/artemis-arma install
```

What `install` sets up on Linux (Fedora, Omarchy, Ubuntu):
- Binary: `~/.local/bin/artemis-arma`
- Background service: `~/.config/systemd/user/artemis-arma.service` (enabled via `systemctl --user enable --now`)
- Data (`0700`): `~/.local/share/artemis-arma/` (or `$XDG_DATA_HOME/artemis-arma/`)
- Runtime sockets (`0700`): `$XDG_RUNTIME_DIR/artemis-arma/`

> **Install options:**
> - Only wire specific CLIs: `artemis-arma install --providers claude,agy`
> - Skip background service (run manually with `artemis-arma daemon`): `artemis-arma install --no-service`

---

## Everyday Usage

### 1. Open the interactive terminal dashboard

```sh
artemis-arma ui
# Or focus on sessions inside one folder/repo:
artemis-arma ui --path ~/Projects/my-repo
```

Dashboard keys:
- `↑` / `↓` (or `j`/`k`) — select a tracked agent session
- `m` — cycle mode (`native` → `whitelist` → `all`)
- `+` / `-` — step countdown delay (`5`, `200`, `500`, `2000`, `5000` ms)
- `c` — cancel an active countdown
- `r` — rename the selected session
- `p` (or `*`) — pin/unpin the selected session into the **★ Active** tab (shared with Web UI)
- `a` — toggle between **★ Active** (pinned only) and **All** sessions
- `/` — search sessions by session name, repo path, branch, or agent (`Esc` restores/clears)
- `Tab` (or `1`/`2`/`3`) — switch between **Pending**, **Rules**, and **History**
- `o` — switch selected session back to `native`
- `X` (Shift+X) — **emergency off all** (immediately switches every session to `native`)
- `q` — quit dashboard (background daemon keeps running)

### 2. Or open the clickable local Web UI

```sh
artemis-arma web
# Options: --port <port>, --no-open, --path <folder>, --search <name>
```

Serves a lightweight embedded dashboard strictly on `127.0.0.1` with a fresh per-run auth token (`#token=...`), `Host`/`Origin` CSRF protection, **★ Active / All Sessions** pinning tabs, and live search (`/`). Close the terminal (`Ctrl+C`) when done; zero background browser/Electron overhead.

### 3. Or control from any terminal CLI

```sh
# See all auto-discovered sessions:
artemis-arma status

# Allow a safe operation globally (all sessions inherit unless overridden):
artemis-arma rule add global allow operation git:status
artemis-arma rule add global allow operation rg

# Block something globally (blacklist always wins):
artemis-arma rule add global block operation git:push

# Enable session #1 in whitelist mode with a 500ms countdown:
artemis-arma mode 1 whitelist 500

# Emergency stop every session back to native prompts:
artemis-arma off all

# View recent 10-day approval history:
artemis-arma history
```

---

## Provider Notes

Artemis uses each CLI's official hook interface and preserves all your existing hooks and settings:

| Agent CLI | Hook config wired | Notes |
|---|---|---|
| **Claude Code** (`claude`) | `~/.claude/settings.json` (`PermissionRequest`) | Works out of the box after `install`. Start a fresh session if one was already open. |
| **Antigravity** (`agy`) | `~/.gemini/config/hooks.json` (`PreToolUse`) | Uses `auto_approve` for eligible default prompts; `strict` mode stays authoritative. |
| **Codex** (`codex`) | `~/.codex/hooks.json` (`PermissionRequest`) | Codex requires you to review and trust the hook once in its interactive hook browser. |

**How sessions appear (opt-in only):** Artemis does **not** spam your dashboard with every open terminal, subagent, or `--yolo` / `--dangerously-skip-permissions` session. To track a specific session, type **`/artemis`** (or **`/artemis my-label`**) inside that Claude Code, Codex, or Antigravity session. It registers in `native` mode so you can enable `whitelist`/`all` mode or click **Remove** (`d` in TUI) whenever you're done.

---

## Uninstall

```sh
# Stop daemon, remove service, unwire only Artemis hooks, remove binary & history:
artemis-arma uninstall

# Keep your SQLite rules/settings:
artemis-arma uninstall --keep-config

# Remove all local Artemis directories completely:
artemis-arma uninstall --remove-data
```

---

## Security Profiles

- **Simple profile (available now):** Runs as your normal user account with `0700`/`0600` private sockets (`agent.sock` has zero policy-mutation commands; `control.sock` handles CLI/TUI commands). Requires no `sudo` or admin setup.
- **Protected profile (planned / deferred):** Optional future per-machine install using OS human-presence checks (macOS Touch ID / Linux polkit) and a separate protected helper so an unsandboxed same-user process cannot widen rules.

---

## Development & Docs

```sh
cargo test
cargo clippy --all-targets -- -D warnings
sh .agents/kit/check.sh
```

| File | Purpose |
|---|---|
| [PLAN.agentk.md](PLAN.agentk.md) | Architecture, acceptance criteria and design notes |
| [DECISIONS.agentk.md](DECISIONS.agentk.md) | Recorded architecture decisions (`D-001`–`D-008`) |
| [docs/service-core.agentk.md](docs/service-core.agentk.md) | Detailed commands, IPC protocol and verification notes |
| [TODO.agentk.md](TODO.agentk.md) | Active backlog |
