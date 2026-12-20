# Artemis Arma — proposed design

Draft for human review. Research checked 2026-12-20. The primary use case is personal notes, documentation and personal code. The user selects a session, enables automatic approval for all requests the client exposes for programmatic resolution, chooses a delay, and can disable this during work. The service does not classify requests as personal versus company work or add an independent allowlist. Client-imposed restrictions and human-only consent remain limitations of the integration.

### What the clients support

| Surface | Official integration | Feasibility |
|---|---|---|
| Claude Code CLI and local Claude Desktop Code | `PermissionRequest` command hook; SDK `canUseTool` for a client that owns the session | Good candidate; hook runs at the approval boundary, and an SDK host can render its own countdown. Explicit restrictions and human-input tools still apply. |
| Codex CLI and local Codex/Work in ChatGPT desktop | `PermissionRequest` command hook; app-server JSON-RPC request/response for a custom client | Good candidate; hook decisions can resolve eligible requests before the native dialog, and a custom client can display a countdown. Trust and managed-hook requirements apply. |
| Antigravity CLI and App | Native `PreToolUse` hook supports `auto_approve` for eligible default prompts | Good candidate subject to a version-specific test and enterprise policy. Ordinary `allow` preserves the normal permission flow. Portable plugin hooks currently have a more limited decision contract. |
| Claude Cowork and ChatGPT Work Cloud/general chat | Provider-managed approvals or limited managed hooks | No universal local timed-approval interface was found. Use supported mode settings where the administrator allows them; do not treat desktop consent dialogs as generic approval APIs. |

Official references: [Claude hooks](https://code.claude.com/docs/en/hooks), [Claude managed settings](https://code.claude.com/docs/en/settings), [Codex hooks](https://learn.chatgpt.com/docs/hooks), [Codex app-server approvals](https://learn.chatgpt.com/docs/app-server#approvals), [Codex managed configuration](https://learn.chatgpt.com/docs/enterprise/managed-configuration), [Antigravity hooks](https://antigravity.google/docs/hooks/), [Antigravity enterprise controls](https://antigravity.google/docs/business/security/), [Claude Cowork controls](https://support.claude.com/en/articles/13345190-get-started-with-claude-cowork), [ChatGPT cloud local access](https://learn.chatgpt.com/docs/enterprise/cloud-local-access).

Installed versions checked locally: Codex CLI 0.176.0, Claude Code 2.1.353, Antigravity CLI 1.6.1, Antigravity App 2.41.3, ChatGPT desktop 26.1215.22330, Claude desktop 19.39161.4. Official contracts are documented; actual permission-event behavior on these accounts has not been tested.

### Proposed design for review

Use one external, user-controlled local approval service and a thin adapter for
each supported agent. The service runs independently of agent conversations
and worktrees. The user selects a running session, turns automatic approval on,
and supplies the delay. While enabled, every approval request in that session
which the provider exposes through an authorized programmatic interface is
resolved automatically after that delay. Other sessions retain their own
settings. The service does not add an enterprise-specific approval layer.

```mermaid
flowchart TD
    U[User control panel or CLI] --> S[Local approval service]
    C[Claude Code approval hook] --> S
    O[Codex approval hook or owned app-server client] --> S
    A[Antigravity native tool hook] --> S
    S --> Q{Session enabled and decision permitted?}
    Q -->|No| M[Normal provider approval]
    Q -->|Yes| T[Show request and start countdown]
    T --> R{Cancelled, disabled, or restriction changed?}
    R -->|Yes| M
    R -->|No| Y[Return one authorized approval]
```

#### Project and implementation language

Recommendation for human approval: build the daemon and its command-line
controller as a standalone Rust project in this repository. Distribute
one installable executable per platform, running as the logged-in user without
administrator or root privileges. Agent-kit supplies optional thin adapters and
installation guidance, and points to an installed service rather than bundling
or starting it automatically. This keeps the service usable in repos without
agent-kit and in supported standalone desktop sessions.

| Language | Fit |
|---|---|
| POSIX shell/Bash | Good for a small hook adapter or installer. Concurrent timers, structured JSON, session tracking, and portable IPC become difficult to maintain in shell. |
| C/C++ | Good runtime performance and native OS APIs. More memory, concurrency and build complexity than necessary for this local service. |
| Rust | Recommended for the long-running process, concurrent requests, typed messages and portable packaged executables. |
| Python | Useful for a disposable feasibility probe or fixture. Installing a long-running service with interpreter and environment dependencies is less convenient. |

Start macOS-first because this is the user's current environment. An opt-in
per-user launch agent can keep the executable running across sessions; add
Linux and Windows user-level service support after the transport and adapter
contracts are verified. Provide install/uninstall and clean shutdown. This local planning repository has been created under `~/Projects/pers_random/artemis-arma/`. Distribution method and dependencies remain design choices. Use a small optional integration PR in agent-kit after the protocol is working. The design still needs human review before implementation.

#### Service and control

- Keep control data outside repositories and agent-writable directories.
  Prefer a local authenticated IPC channel (Unix socket on macOS/Linux, a
  supported local transport on Windows) over a network listener. The exact
  transport and launch mechanism need a platform spike.
- Expose user-facing controls for `status`, `on <session> --delay-ms <n>`,
  `off <session>` and emergency `off --all`. These are proposed commands, not
  existing commands. A menu/tray control can show the agent, exact worktree,
  session identifier, enabled state, delay and pending requests. Only explicit
  human authorization enables a session. An agent's tool call must not be able
  to enable its own automatic approvals or broaden its authority. Same-user
  process identity alone is insufficient proof of human intent; verify the
  control boundary in the spike.
- Keep the service disabled by default. Registration uses the provider's
  session/conversation ID plus agent and canonical launch scope; never pick a
  session by its repo name alone. A live toggle takes effect on subsequent
  requests and pending countdowns in that session without restarting the
  agent after the adapter has been installed and trusted. Initial hook setup
  or client trust may still require a fresh session.
- Maintain a local session registry across multiple simultaneous terminals and
  desktop sessions. Each row shows a user-editable session name, agent/client,
  provider session ID, terminal identifier when available, launch folder and
  branch, short task/activity description, on/off state, configured delay,
  pending request count and last-seen time. Do not infer a terminal identity or
  current activity when the provider cannot supply it. Preserve last-known
  information on restart and mark closed or stale sessions; an expired or
  uncertain session must not automatically inherit a grant. Users can rename,
  select, inspect and clear sessions individually. Store minimal metadata only;
  avoid raw prompts, secrets and full tool transcripts.
- Display the request with its agent, session, scope, action and countdown in
  the external UI. Use a monotonic timer, configured in integer milliseconds
  (5, 500, 2000, 5000 and other validated values). At expiry, recheck that the
  original request is still pending and the session remains enabled, then
  submit one supported approval. A 5 ms setting is near-immediate automation;
  it cannot provide a meaningful human veto or guarantee exact wall-clock
  latency. A longer interval allows cancel/deny before expiry.
- Disabling a session invalidates its pending automatic decisions. Handle
  duplicate deliveries, cancellations, session closure, stale IDs, concurrent
  requests and missing or invalid state. Service failure or lack of an
  authorized decision leaves the provider's normal permission flow in place.
  Use existing provider approval interfaces and preserve the normal flow when
  a request cannot be resolved through them.

#### Integration and acceptance checks

Claude Code and Codex should use their documented `PermissionRequest` hooks
where enabled. For Antigravity, test the native `PreToolUse` decision contract.
The service should receive only the context necessary for a decision and return
through the provider's supported hook or owned client protocol. Native dialogs
may be suppressed by hook approvals, so display an external countdown instead.
Cloud-orchestrated and general chat surfaces are feature-dependent and must be
validated separately. The service must not claim support for a request category
that has no supported approval API.

Acceptance checks: two simultaneous terminals or desktop sessions with different names, activity, delays and persisted metadata; one run
with approval enabled and one disabled; toggle off while the timer runs;
multiple pending approvals; duplicate requests and cancelled or completed
actions; app/service restart; default-off behavior; blocked or human-required
requests; an agent attempting to change its own policy; unchanged existing
hooks and enterprise settings. Measure configured delay and total observed
latency separately. Start by exercising harmless read/test fixtures with the
user's authorization, then verify each supported CLI and desktop surface.

### Planned PRs

1. Research spike and runnable harmless fixtures for the three CLI approval
   contracts, session IDs, managed policy behavior, and version compatibility.
2. Implement the local service, session registry, countdown state
   machine and user control interface. Test cancellation, isolation, failure
   behavior and the control boundary with simulated requests.
3. Add the Claude Code and Codex adapters through official hooks, with opt-in
   installation and preservation of existing hooks. Verify end-to-end timing
   and live toggling.
4. Add the Antigravity adapter, supported desktop integrations, optional agent-kit installer integration and a shared
   visible countdown/status control. Document supported modes and approved
   enterprise deployment. Keep unsupported surfaces on native review.

### Decisions still needed

- Confirm the implementation language, binary and command names, IPC transport,
  service launch strategy, persistent session store and first user interface.
- Discuss the session list and naming UX. Sessions may be interleaved across
  terminals and apps; distinguish live from stale sessions without guessing
  activity, and decide which metadata survives restart.

- Confirm the first client to use for the harmless feasibility spike and
  whether an external countdown notification is acceptable where the native
  dialog is not shown.
- Verify which decisions the installed clients expose for programmatic resolution on the intended accounts, and distinguish unsupported or human-only requests.
- Choose the form of user-only local control after testing the security
  boundary. The desired behavior is per-session automatic approval with a
  configurable delay, and a global emergency off switch.
