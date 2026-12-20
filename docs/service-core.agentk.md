# Service core

T-003, T-004 and T-005 core implementation is ready for opt-in Simple-profile
use on macOS and Linux. The Rust crate implements the service core, SQLite
history, Unix socket IPC, automatic session discovery, background daemon with
remote CLI controls, and opt-in `install`/`uninstall` commands (macOS launchd
and Linux systemd user service). No provider hooks or machine-level services
are installed automatically until the user runs `artemis-arma install`.

## Run

From the repository root:

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo run -- simulate
cargo run -- serve-sim
```

The simulation database defaults to `runtime/artemis-sim.sqlite`.
Pass a separate database path after `simulate` to start a fresh registry.
The controller prints its available commands on startup.

For example, enter these commands one at a time, substituting your actual
absolute worktree path in the registration command:

```
register codex demo-session /absolute/worktree/path
rename 1 Notes
rule add global allow operation git:status
rule add global block operation git:push
mode 1 whitelist 500
request 1 first Bash shell git git:status eligible
status
history outcome automatic
off all
quit
```

The request starts a countdown. Once 500 milliseconds have elapsed, the
controller prints a simulated approval if the current mode and rules still
permit it. Use `cancel 1 first` before the countdown expires to cancel it.
The controller never executes the example operation.

## Simulation IPC

Run `cargo run -- serve-sim` in a dedicated controller terminal. By default
the Unix socket is under `runtime/ipc/`. You can choose a separate database
and socket directory with `serve-sim <database-path> <socket-directory>`.
Use a short absolute path, as Unix sockets have platform-specific path limits.

Register and configure a session on the controller, then issue its capability:

```
register codex demo-session /absolute/worktree/path
mode 1 all 500
issue-token 1
```

A simulated adapter uses the displayed session capability on standard input
(not as a process argument) with the adapter client. For example, invoke
`cargo run -- adapter-sim runtime/ipc/sim.sock 1 status`, then supply the
capability followed by a newline. The adapter can send `request`, `status`,
`heartbeat` and `cancel` operations for its session only. A request takes the
structured fields used by the simulation console, with an explicit absolute
working directory.

The response is a single line beginning with OK, FALLBACK or
SIMULATED_APPROVAL. The client must treat transport errors and incomplete
responses as fallback. A real provider adapter cannot use these responses
directly.

The private directory and socket use 0700 and 0600 permissions respectively.
A 256-bit capability is generated from the OS random source, bound to the
session's live generation, and held only in memory. Rotating or revoking a
token cancels pending requests associated with the old connection. The server
checks socket disconnects before advancing countdowns. One connection carries
one request; malformed frames, excessive connections and incomplete frames
are bounded. On exit, the server removes its own socket.

The adapter protocol does not expose mode changes, rule edits, registration,
capability issuance or global history. This is role separation within the
simulation. The [user-control research](research/user-control-boundary.agentk.md)
describes the unresolved OS human-authorization and tamper-resistance boundary.

## Simple-profile provider bridge

The owner chose the user-level Simple profile for the initial release. Run
`cargo run -- profiles` to list profile availability.

```sh
cargo run -- serve-local
```

This uses a separate local database and socket from simulation mode. Register
an exact provider session ID and canonical launch worktree in the controller.
Choose a mode and create a private capability file with
`issue-file <session> <new-capability-file>`. The new file has mode 0600.
A capability is valid only for that current session generation and cannot be
reused after the service restarts.

The hook entry point is:

```text
artemis-arma hook <codex|claude|agy> <socket-path> <registry-session-id> <capability-file>
```

The hook reads the provider JSON from standard input, checks the event, and
forwards only normalized metadata using the private capability. The service
verifies that the provider and provider session ID match the registered
session, rejects uncertain classifications and checks working-directory
scope. A successful Simple decision is translated into the provider's
documented one-request approval response. Failure, an absent capability,
malformed input or any other response returns native fallback.

Initial automatic eligibility is limited to recognized, straightforward shell
commands. The decoder reports known file, network and MCP tool categories but
still returns them to native flow until fixtures verify their normalization.
Shell operators, expansion, redirections, interpreter/script wrappers and
unrecognized syntax also fall back. Raw arguments and prompts are not written
to history. Provider-generated tool-call IDs are used when available; otherwise
a unique invocation ID is generated. True provider retry correlation remains
a separate validation task.

This first implementation requires explicit session registration and
capability provisioning. Automatic discovery, opt-in hook installation, the
background service and uninstall tooling remain planned.

## Background daemon, discovery and install

For everyday Simple-profile use on macOS, Fedora, Omarchy and Ubuntu:

```sh
cargo build --release
./target/release/artemis-arma install
```

`install` copies `artemis-arma` to `~/.local/bin/artemis-arma`, creates private
`0700` data/runtime directories, wires opt-in hooks for Claude Code
(`~/.claude/settings.json`), Codex (`~/.codex/hooks.json`) and Antigravity
(`~/.gemini/config/hooks.json`) while preserving existing hooks, and installs a
user-level background service (`launchd` on macOS, `systemd --user` on Linux).
Pass `--providers claude,agy`, `--no-service` or `--dry-run` as needed.

When a configured CLI triggers a hook, `artemis-arma hook <provider>` uses the
daemon's private `hook.cap` capability to auto-discover `(provider, session_id,
canonical_cwd)` in `Native` mode (never auto-approving new or restarted
sessions). Control the running daemon from any terminal:

```sh
artemis-arma status
artemis-arma watch
artemis-arma rule add global allow operation git:status
artemis-arma mode 1 whitelist 500
artemis-arma off all
artemis-arma history
artemis-arma uninstall
```

## Implementation

| File | Responsibility |
|---|---|
| `src/model.rs` | Session keys, approval modes, structured request metadata and rules |
| `src/store.rs` | SQLite settings, history, deduplication and retention |
| `src/service.rs` | Session lifecycle, effective rules, countdowns and cancellation |
| `src/paths.rs` | Cross-platform XDG/macOS user paths and git branch detection |
| `src/ipc.rs` | Adapter IPC, auto-discovery capability, and background control socket |
| `src/adapters.rs` | Provider event normalization and single-request response formats |
| `src/install.rs` | Opt-in hook wiring, launchd/systemd user units, manifest and uninstall |
| `src/tui.rs` | Interactive terminal dashboard (`artemis-arma ui`) over `control.sock` |
| `src/main.rs` | Daemon, remote CLI controller, live watch, install/uninstall and simulation |
| `tests/service.rs` | State-machine and persistence integration tests |
| `tests/ipc.rs` | Socket, capability and authorization tests |
| `tests/adapters.rs` | Provider JSON and conservative classification tests |
| `tests/install.rs` | Install/uninstall, service unit rendering and end-to-end daemon tests |
| `tests/tui.rs` | TUI state, rendering, filtering and daemon JSON endpoint tests |
| `tests/verify_service_invariants.rs` | Bounded exhaustive state-machine invariant verifier |

Each exact provider, provider session ID and canonical worktree combination
gets a distinct registry ID. Registration after restart begins in Native
mode while retaining the saved mode, delay, rules and metadata. A session
with no heartbeat or request for 30 minutes becomes stale in the simulation.
The timeout and 1–60,000 ms delay bounds are implementation defaults to test
against provider limits before production.

Rules match exact structured tool, category, command type or operation labels,
or canonical directory scope. A session rule with the same selector and
value replaces the inherited global rule. Suppression removes that inherited
rule from evaluation. The effective blacklist wins any remaining conflict,
including a broad category block and a specific operation allow. This
explicitly preserves unrelated global rules.

The controller accepts structured operation labels such as `git:status`,
and does not accept raw shell command payloads for classification. Provider
adapters must establish eligibility, sanitize metadata and handle compound
commands before calling the production decision core. This is still to be
verified.

The SQLite database holds remembered settings, rules and separate event rows.
It deduplicates requests per session. Provider outcomes are recorded separately
from Artemis decisions, including simulated manual approvals or denials when
explicitly observed. Unknown outcomes remain empty. History is deleted after ten days and
reports matching operation frequencies from retained records. Startup
cancels interrupted pending rows. New file-backed databases use permission
mode 0600, SQLite secure deletion, and an exclusive owner connection.

## Verification

- Six Rust integration tests pass, including exact countdown boundaries,
  session-level and global rules, cancellation, duplicate delivery, stale
  sessions, restart, worktree identity, provider-outcome recording, exclusive
  database ownership and retention.
- Seven IPC integration tests pass, including token scope, prohibited policy
  mutation, concurrent countdowns, cancellation, revocation, disconnect,
  re-registration, shutdown, malformed frames and private directory checks.
- A multi-process controller/adapter smoke test passed for capability
  authentication, the countdown, emergency off and service failure.
- Three provider decoder integration tests pass. A three-provider synthetic
  bridge smoke test verified approval, blacklist, wrong session, compound
  fallback, emergency off and unavailable-service fallback. An isolated live
  Claude Code test using the actual Simple-profile bridge succeeded in
  whitelist mode and returned to native denial in Native mode.
- Four install and daemon integration tests pass, covering hook preservation
  on install/uninstall, idempotent reinstall, macOS launchd and Linux systemd
  unit generation, git branch detection, and end-to-end background daemon
  auto-discovery + remote CLI controls.
- Live isolated Antigravity (`agy`) end-to-end test through `artemis-arma
  daemon` + `hook agy` passed: turn 1 auto-discovered the session in Native
  mode (denied in headless mode), and turn 2 auto-approved `printf` after
  204 ms in whitelist mode (200 ms configured).
- Clippy passes with warnings treated as errors.
- A CLI smoke test registered separate Codex and Claude simulations,
  whitelisted a harmless operation, observed the automatic outcome and two
  native fallbacks, filtered history, and reopened the saved settings with
  both sessions inactive in Native mode.

## Remaining work

- The approved Simple profile relies on the trusted user-level controller and
  same-account trust model. Implement the optional stronger Protected profile
  independently, with OS-backed human authorization.
- Verify provider request normalization, redaction and cancellation signals.
- Validate the new Simple-profile bridge against all three actual CLIs in
  isolated fixtures, then add session discovery and opt-in hook installation.
- Validate Linux behavior, per-machine profile installation, uninstall and lifecycle.
