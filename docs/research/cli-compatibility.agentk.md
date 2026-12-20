# CLI compatibility research

Date: 2026-12-20

Scope: Codex, Claude Code and Antigravity CLI on macOS, Omarchy Linux, Fedora Linux and Ubuntu Linux. All three are part of the first milestone.

## Locally installed versions

| CLI | Version observed | Executable |
|---|---|---|
| Codex | 0.179.0 | /opt/homebrew/bin/codex |
| Claude Code | 2.1.353 | ~/.local/bin/claude |
| Antigravity | 1.6.1 | ~/.local/bin/agy |

Verified with each CLI's `--version` and `--help` flags. Initial runtime tests on macOS are recorded below.

## Documented mechanisms

| Feature | Codex | Claude Code | Antigravity |
|---|---|---|---|
| Event | PermissionRequest | PermissionRequest | Native PreToolUse |
| Trigger | Approval boundary | Approval boundary | Before tool execution |
| Session identifier | session_id | session_id | conversationId |
| Tool context | tool_name, tool_input | tool_name, tool_input | toolCall.name, toolCall.args |
| Request correlation | turn_id; approval-specific tool ID unconfirmed | No tool_use_id on this event | toolCall.id |
| Native fallback | Return no decision | Return no decision | decision: allow |
| Approval coverage | Shell, patch, MCP and managed network approval paths | Permission prompts, excluding sandbox network requests | Default permission prompts for intercepted tools |

Sources:

- [Codex hook reference](https://learn.chatgpt.com/docs/hooks)
- [Claude Code hook reference](https://code.claude.com/docs/en/hooks)
- [Antigravity hook reference](https://antigravity.google/docs/hooks/)

## Compatibility implications

- Codex requires non-managed hooks to be reviewed and trusted. Multiple hooks can execute concurrently. A deny decision takes precedence. Native fallback alone does not prevent another hook from approving a request.
- Claude Code exposes a permission request without a tool-use ID. Do not assume identical commands are duplicate requests. Sandbox network approval needs separate investigation. Native deny rules remain authoritative.
- Antigravity exposes pre-tool events, including calls that might already be allowed by native settings. Its native auto-approval decision applies only to default prompts and respects explicit rules. Distinguish observed tool calls from confirmed approval prompts in history. The documented root conversation ID can help distinguish subagents. Whether cancellation and normal permission outcomes are observable needs testing.

All three have candidate documented mechanisms. They differ in the timing and detail of the events, so the service needs provider-specific adapters.

## Fixture matrix

Use fresh isolated test workspaces, harmless read or temporary-file operations, and explicitly approved test-only hook configuration. Retain native permissions and managed rules. Avoid modifying user, system or managed configuration. Begin on macOS, then repeat on the target Linux platforms.

| Test | Expected observation |
|---|---|
| Session metadata | Separate session IDs for two isolated CLI sessions |
| Native mode | Original provider behavior with a no-decision hook |
| Existing native permissions | Explicit native allow/deny decisions preserve their behavior |
| Scoped harmless approval | Hook event and one response for a deliberately selected harmless request |
| Unknown request | Native flow when the adapter cannot identify a request |
| Countdown cancellation | Interrupt or off before expiry prevents an automatic response |
| Duplicate command | Two distinct invocations remain distinct |
| Service failure | No approval is returned; observe native behavior |
| History | Record available identifiers and sanitized action metadata; unknown native outcomes remain unknown |
| Concurrent hooks | Observe how another hook's decision interacts with fallback |
| Timing | Record hook startup, configured delay and response latency separately |
| Provider limits | Record unsupported categories and differences among CLI versions |

The live tests must establish whether each event fires as documented, how tool IDs are correlated, and whether the request is still pending when a timer completes. The service's user-control boundary and mode evaluation need their own simulated tests before enabling live automation.

## Observed macOS probe results

The user authorized live tests in isolated directories beneath
`runtime/cli-probes/`, with normal CLI bookkeeping permitted. Each test hook
matched the fixture directory, provider event, tool and one exact harmless
command. The approval response was delayed by 500 ms. Only sanitized fixture
metadata was recorded. No global permission configuration was edited.

| Client and test | Hook result | Command outcome |
|---|---|---|
| Claude Code, manual mode, fixture-specific Ask rule, approval | PermissionRequest, 501 ms | Ran |
| Claude Code, same settings, native fallback | PermissionRequest, no decision | Permission not granted in headless mode |
| Antigravity, original mode, approval | PreToolUse, 502 ms | Ran |
| Antigravity, original mode, native fallback | PreToolUse, no decision | Ran; native policy already permitted the command |
| Antigravity, accept-edits, strict, approval | PreToolUse, 504 ms | Native permission denied |
| Antigravity, accept-edits, strict, native fallback | PreToolUse, no decision | Native permission denied |
| Antigravity, accept-edits, request-review, approval | PreToolUse, 503 ms | Ran |
| Antigravity, accept-edits, request-review, native fallback | PreToolUse, no decision | Native permission denied |
| Codex, read-only sandbox, on-request, untrusted fixture | PermissionRequest lifecycle reported; fixture hook skipped | Escalation rejected in headless mode |
| Codex, same policy, reviewed and trusted fixture hook, approval | PermissionRequest, 505 ms | Ran; output file verified |
| Codex, same policy, trusted fixture hook disabled | PermissionRequest lifecycle reported; fixture hook disabled | Escalation rejected; no output file created |

All three CLIs have a verified difference between a fixture
approval and native fallback under an applicable prompting policy. Antigravity's
strict mode remained authoritative in the test. See [Antigravity permissions](https://antigravity.google/docs/permissions/).
Distinct session IDs were observed across repeated Claude Code and Antigravity
launches. A pair of concurrent Claude Code sessions in the same fixture
workspace used different per-invocation settings. Native fallback denied one
command while the other session's 504 ms hook approval allowed its command. The measured times are fixture hook decision latency, excluding
provider and model startup latency.

Codex's CLI requires project trust and review of the individual hook. The
user authorized scoped trust, and the fixture hook was reviewed and trusted
through the official interactive hook browser. The trusted hook resolved a
headless approval request, and the expected output file was verified. The
fixture hook was subsequently disabled through the hook browser, and the same
command was rejected with no output file created. Only fixture-specific trust
and enablement bookkeeping changed outside this repository.

## Status

Documentation and version checks complete for all three CLIs. Initial macOS
approval and fallback probes passed for all three CLIs.
The Antigravity concurrent-session pair could not reach the tools because the
provider returned HTTP 429 (third-party model usage limit).

Concurrent sessions for Codex and Antigravity,
cancellation, request correlation, managed-account coverage and target Linux
testing remain open.


## Artemis integrated bridge probes

The first integrated test ran Claude Code with two explicitly registered,
non-persistent fixture sessions and a fixture-specific manual permission
rule. The Simple-profile service was started in an ignored repository runtime
directory. Its provider bridge returned a real approval in whitelist mode
with a 500 ms delay; the command printed the fixture marker. The same
harmless command in the Native-mode session was denied by Claude Code's
headless native permission flow. Both decisions were recorded in SQLite.
The service was switched off and stopped, and the temporary capability
files were deleted.

The three provider bridge formats also passed synthetic end-to-end tests
against the actual Simple service. Actual integrated Codex and Antigravity
CLI probes are still pending.
