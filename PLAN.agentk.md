# Artemis Arma — proposed design

Functional design agreed; implementation of the simulated service core has started. Research checked 2026-12-20. The primary use case is personal notes, documentation and personal code. The user selects a CLI session, chooses an approval mode, configures command and tool rules and a delay, and can return to the client's original behavior during work. The initial release targets Claude Code CLI, Codex CLI and Antigravity (agy) CLI. Desktop and cloud integration research is retained below for later consideration. Client-imposed restrictions and human-only consent remain limitations of the integration.

### What the clients support

| Surface | Official integration | Feasibility |
|---|---|---|
| Claude Code CLI and local Claude Desktop Code | `PermissionRequest` command hook; SDK `canUseTool` for a client that owns the session | Good candidate; hook runs at the approval boundary, and an SDK host can render its own countdown. Explicit restrictions and human-input tools still apply. |
| Codex CLI and local Codex/Work in ChatGPT desktop | `PermissionRequest` command hook; app-server JSON-RPC request/response for a custom client | Good candidate; hook decisions can resolve eligible requests before the native dialog, and a custom client can display a countdown. Trust and managed-hook requirements apply. |
| Antigravity CLI and App | Native `PreToolUse` hook supports `auto_approve` for eligible default prompts | Good candidate subject to a version-specific test and enterprise policy. Ordinary `allow` preserves the normal permission flow. Portable plugin hooks currently have a more limited decision contract. |
| Claude Cowork and ChatGPT Work Cloud/general chat | Provider-managed approvals or limited managed hooks | No universal local timed-approval interface was found. Use supported mode settings where the administrator allows them; do not treat desktop consent dialogs as generic approval APIs. |

Official references: [Claude hooks](https://code.claude.com/docs/en/hooks), [Claude managed settings](https://code.claude.com/docs/en/settings), [Codex hooks](https://learn.chatgpt.com/docs/hooks), [Codex app-server approvals](https://learn.chatgpt.com/docs/app-server#approvals), [Codex managed configuration](https://learn.chatgpt.com/docs/enterprise/managed-configuration), [Antigravity hooks](https://antigravity.google/docs/hooks/), [Antigravity enterprise controls](https://antigravity.google/docs/business/security/), [Claude Cowork controls](https://support.claude.com/en/articles/13345190-get-started-with-claude-cowork), [ChatGPT cloud local access](https://learn.chatgpt.com/docs/enterprise/cloud-local-access).

Installed versions checked locally: Codex CLI 0.179.0, Claude Code 2.1.353, Antigravity CLI 1.6.1, Antigravity App 2.41.3, ChatGPT desktop 26.1215.22330, Claude desktop 19.39161.4. Initial macOS permission-event and fallback probes passed for all three CLIs. Other request types, concurrent sessions, cancellation and Linux behavior have further verification pending. See [CLI compatibility research](docs/research/cli-compatibility.agentk.md) for the updated CLI matrix and test plan.

### Proposed design for review

Use one external, user-controlled local approval service and a thin adapter for
each supported agent. The service runs independently of agent conversations
and worktrees. The user selects a running CLI session, chooses a policy mode
and supplies the delay. Requests that match the session policy and are eligible
for programmatic approval are resolved after that delay. Each session has its own
settings. Provider restrictions continue to apply.

```mermaid
flowchart TD
    U[User control panel or CLI] --> S[Local approval service]
    C[Claude Code approval hook] --> S
    O[Codex CLI approval hook] --> S
    A[Antigravity native tool hook] --> S
    S --> Q{Mode and rules permit automatic approval?}
    Q -->|No| M[Normal provider approval]
    Q -->|Yes| T[Show request and start countdown]
    T --> R{Cancelled, disabled, or restriction changed?}
    R -->|Yes| M
    R -->|No| Y[Return one authorized approval]
```

#### Project and implementation language

Agreed implementation language: build the daemon and its command-line
controller as a standalone Rust project in this repository. Distribute
one installable executable per platform, running as the logged-in user without
administrator or root privileges. Agent-kit supplies optional thin adapters and
installation guidance, and points to an installed service rather than bundling
or starting it automatically. This keeps the service usable in repos without
agent-kit and in supported standalone CLI sessions.

| Language | Fit |
|---|---|
| POSIX shell/Bash | Good for a small hook adapter or installer. Concurrent timers, structured JSON, session tracking, and portable IPC become difficult to maintain in shell. |
| C/C++ | Good runtime performance and native OS APIs. More memory, concurrency and build complexity than necessary for this local service. |
| Rust | Recommended for the long-running process, concurrent requests, typed messages and portable packaged executables. |
| Python | Useful for a disposable feasibility probe or fixture. Installing a long-running service with interpreter and environment dependencies is less convenient. |

Target macOS, Omarchy Linux, Fedora Linux and Ubuntu Linux for the initial
CLI release. Develop and run the first local feasibility tests on macOS,
then validate the CLI, transport, installation and lifecycle on each target
Linux distribution. Distribute standalone executables. Offer an optional
macOS per-user launch agent to keep the service running across sessions.
The Linux user-level service strategy is to be confirmed during the platform
spike. Provide install/uninstall and clean shutdown. This local planning repository has been created under `~/Projects/pers_random/artemis-arma/`. Distribution method and dependencies remain design choices. Use a small optional integration PR in agent-kit after the protocol is working. The owner approved starting the simulated core and selected the simple user-level control profile for the first implementation. The stronger OS-protected profile will be an optional per-machine installation choice after it is implemented and validated.

#### Service and control

- Keep control data outside repositories and agent-writable directories.
  Prefer a local authenticated Unix socket on macOS and Linux. The simple profile uses the user-level controller and the authenticated adapter interface. The protected profile requires platform-specific authentication and protected authority research.
- Expose user-facing controls for `status`, `on <session> --delay-ms <n>`,
  `off <session>`, mode and rule management, history queries, and emergency
  `off --all`. These are proposed controls. The CLI controller will show the
  agent, exact worktree, session identifier, approval mode, delay and pending
  requests. A menu-bar or tray interface can be added later. Only the controller can enable a session or broaden its authority. Adapter
  requests have no policy-mutation commands. The simple profile trusts the
  controller and same-user environment, with the accepted narrower guarantee
  against unrestricted processes under the same account. The stronger profile
  will require OS-backed human authorization and protected authority.
- Keep the service disabled by default. Registration uses the provider's
  session/conversation ID plus agent and canonical launch scope; never pick a
  session by its repo name alone. Live mode and rule changes take effect on subsequent
  requests and pending countdowns in that session without restarting the
  agent after the adapter has been installed and trusted. Initial hook setup
  or client trust may still require a fresh session.
- Maintain a local session registry across multiple simultaneous terminals and
  worktrees. Each row shows a user-editable session name, agent/client,
  provider session ID, terminal identifier when available, launch folder and
  branch, short task/activity description, approval mode, session rule overrides,
  configured delay,
  pending request count and last-seen time. Do not infer a terminal identity or
  current activity when the provider cannot supply it. Persist session settings
  and history across service restarts, and mark closed or stale sessions.
  Every restart begins with automatic approval disabled (Native mode), even
  when a previously enabled mode is remembered. Pending approvals expire and
  are never replayed. The user must explicitly re-enable each session. Users can rename,
  select, inspect and clear sessions individually. Store minimal metadata only;
  avoid raw prompts, secrets and full tool transcripts.
- Display the request with its agent, session, scope, action and countdown in
  the external UI. Use a monotonic timer, configured in integer milliseconds
  (5, 500, 2000, 5000 and other validated values). At expiry, recheck that the
  original request is still pending and the session remains enabled, then
  submit one supported approval. A 5 ms setting is near-immediate automation;
  it cannot provide a meaningful human veto or guarantee exact wall-clock
  latency. A longer interval allows cancel/deny before expiry.
- Disabling automation or changing its policy invalidates affected pending automatic decisions. Handle
  duplicate deliveries, cancellations, session closure, stale IDs, concurrent
  requests and missing or invalid state. Service failure or lack of an
  authorized decision leaves the provider's normal permission flow in place.
  Use existing provider approval interfaces and preserve the normal flow when
  a request cannot be resolved through them.

#### Session approval modes and rules

Each session starts in Native mode, including after a service restart.
The user can change modes and rules live,
without restarting the CLI after the adapter is trusted.

| Mode | Requests Artemis automatically approves |
|---|---|
| Native (off) | None. The provider keeps its original permission behavior. |
| Approve all | All eligible requests that do not match the blacklist. |
| Whitelist only | Eligible requests that match the whitelist and do not match the blacklist. |

- The whitelist (allowlist) describes commands, tools or categories eligible for
  automatic approval. The blacklist (denylist) excludes matching requests from
  automatic approval. A blacklist match wins over a whitelist match, in either
  automation mode. A blacklisted request returns to the provider's original
  permission flow. A hard execution block is a separate capability to evaluate.
- Maintain a global whitelist and blacklist as defaults for all sessions.
  Each session may add a rule, override a matching global rule, or explicitly
  suppress an inherited rule. Resolve session overrides before evaluating
  the effective whitelist and blacklist. If both effective lists match,
  the blacklist wins. An explicit session override can change the inherited
  decision for that scope. Unrelated sessions retain their global defaults
  and their own overrides.
- Rules should support provider-specific tool names, action categories (shell,
  file read, file write, network, MCP), executable/command type, subcommand or
  operation, and working directory scope when the adapter exposes that context.
  Examples are a whitelist rule for `git status` and a blacklist rule for
  `git push`. The exact rule syntax and matching semantics need design review.
- Evaluate the complete request, including compound shell operations, executable
  arguments, redirections and nested invocations where the adapter exposes them.
  Uncertain or incomplete matches return to the native permission flow.
- Recheck rules and mode at countdown expiry. A user can change or cancel a
  pending decision. Emergency off switches every session to native behavior.
- Provider restrictions, eligibility and human-only prompts still apply. The
  service can only evaluate requests exposed through the supported CLI interfaces.
  Test which requests reach the adapter under each provider's native settings.

#### Approval history and statistics

Keep the approval history separate from the session registry. Record one
structured, sanitized event per observed request, linked to its exact session,
and update its outcome when known.

| Information | Example |
|---|---|
| Agent and session | Codex, session A |
| Tool name | exec_command, apply_patch |
| Action category | Shell, file read, file write, network, MCP |
| Command type | git, npm, cargo, python |
| Operation | git status, git push |
| Working directory | Project or canonical worktree path |
| Approval mode and rule result | Whitelist only, matching rule ID |
| Approval outcome | Automatic, manual, denied, cancelled, native fallback, unknown |
| Configured delay | 500 ms |
| Actual approval latency | 523 ms |
| Timestamp | When the request arrived |
| Frequency | Count of similar requests over a selected period |

- Record a request identifier for deduplication, the decision timestamp when
  available, and the reason for the decision (mode, matching rule, cancellation,
  provider restriction or service failure).
- Record manual outcomes and latency only where a provider supplies that
  information. Mark unresolved native decisions as unknown. History measures
  observed requests and cannot count actions the provider never exposes.
- Store sanitized operation details for ten days only; prune expired records
  automatically, including after service startup, and allow earlier deletion.
  Strip credentials, secret-bearing arguments and other sensitive values before
  persistence. Avoid raw prompts, complete tool payloads and full transcripts.
- Derive frequency and summaries from retained events. Enable filtering by
  session, provider, tool, operation, outcome and time period. This supports
  approval statistics, repeated-request analysis and later rule suggestions.
- Use SQLite as the proposed local datastore for both history and session
  settings. It fits local structured queries and can remain behind the service
  when a future desktop UI is added. Validate the schema and storage behavior
  during implementation.

#### Integration and acceptance checks

Claude Code and Codex should use their documented `PermissionRequest` hooks
where enabled. For Antigravity, test the native `PreToolUse` decision contract.
The service should receive only the context necessary for a decision and return
through the provider's supported hook or owned client protocol. Native dialogs
may be suppressed by hook approvals, so display an external countdown instead.
Desktop, cloud-orchestrated and general chat surfaces are deferred from the initial CLI release. The service must not claim support for a request category
that has no supported approval API.

Acceptance checks:

- Simultaneous CLI sessions with different names, activity, delays, rules and
  persisted metadata.
- Each of the three modes, whitelist matches and misses, blacklist precedence,
  global-rule inheritance, session override precedence, isolation between
  sessions, and ambiguous or compound requests.
- Live mode and rule changes, emergency off, multiple pending approvals,
  duplicate requests, cancelled or completed actions, and service restart.
- Sanitized history, retention, duplicate event handling and unknown native
  outcomes.
- Default-off behavior, blocked or human-required requests, an agent attempting
  to change its own policy, and preservation of existing hooks and provider
  settings.

Measure configured delay and total observed latency separately. Start with
harmless read/test fixtures with the user's authorization, then verify each
supported CLI surface.

### Planned PRs

1. Research spike and runnable harmless fixtures for the three CLI approval
   contracts, session IDs, managed policy behavior, and version compatibility.
   Research and validate Codex CLI, Claude Code CLI and Antigravity CLI in
   the same initial compatibility milestone.
2. Implement the local service, session registry, countdown state
   machine, session policy, approval history, and user control interface.
   Test cancellation, rule precedence, isolation, failure behavior and the
   control boundary with simulated requests.
3. Add Claude Code, Codex and Antigravity CLI adapters through supported hooks,
   with opt-in installation and preservation of existing hooks. Verify
   end-to-end timing and live toggling for all three.
4. Add optional agent-kit installer integration and shared visible countdown/
   status control. Document supported modes and constraints.
   Desktop integration can be considered after the CLI release.

### Installation profiles and removal

The installer will let the user choose the profile independently on each
supported machine: macOS, Omarchy, Fedora or Ubuntu. Implement Simple first,
as a standalone user-level service. Offer Protected as a selectable profile
only after the relevant platform authentication and protected authority have
been implemented and validated. The selected profile must be visible in status.

Provide an uninstall command for every supported platform. It must:

- Turn off automatic approval, cancel pending decisions and stop Artemis.
- Disable or remove only Artemis-owned provider hook entries and service
  registration. Preserve existing hooks and native provider permissions.
- Remove Artemis-owned executable and installation files.
- Offer an explicit choice to preserve configuration or remove local data.
  Delete approval history on uninstall unless a user-controlled export is
  explicitly requested; uninterrupted ten-day retention cannot be guaranteed
  when the service is removed.
- Report any file changed since installation and avoid silently removing
  user-owned changes. Verify that providers return to native behavior.

Testing and development remain inside this repository. No installer will
modify a machine's live settings without the owner's authorization.

### Implementation progress

The initial Rust simulation implements persistent session settings, global and session rules, monotonic countdowns, cancellation, duplicate handling, SQLite approval history, and startup-disabled behavior. The simulation also includes a private Unix socket with session-scoped capabilities and a restricted adapter interface. The first Simple-profile bridge can decode all three native provider event shapes and return a one-request approval or native fallback; it requires explicit session registration and capability provisioning and is being tested in isolated fixtures. See [service core](docs/service-core.agentk.md) for commands and tests, and [user-control research](docs/research/user-control-boundary.agentk.md) for the remaining production authorization choice.

### Decisions still needed

- Confirm binary and command names, exact IPC authentication, Linux service
  launch strategy and the SQLite schema. The agreed release targets, language,
  CLI interface, storage direction, retention and restart behavior are recorded
  above.
- Discuss the session list and naming UX. Sessions may be interleaved across
  terminals; distinguish live from stale sessions without guessing
  activity, and decide which metadata survives restart.

- Include Codex CLI, Claude Code CLI and Antigravity CLI in the feasibility
  spike. Confirm the external countdown presentation where the native dialog
  is suppressed.
- Verify which decisions the installed clients expose for programmatic resolution on the intended accounts, and distinguish unsupported or human-only requests.
- Implement the selected simple controller trust model first. Investigate the
  optional protected profile, including OS authentication and protected policy
  state, as a separate installation option.
- Agree on rule matching syntax, rule editing UX, policy persistence, and
  redaction rules. Global whitelist/blacklist defaults with explicit per-session
  overrides are agreed. History retention is fixed at ten days.
