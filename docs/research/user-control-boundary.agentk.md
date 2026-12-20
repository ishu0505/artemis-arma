# User-control and local IPC research

Date: 2026-12-20

## Security boundary required for live approvals

The adapter can submit a request for its authenticated session, query its
own limited status, send a heartbeat, and cancel its own request. It must
have no authority to enable automation, change rules, issue capabilities,
or obtain another session's data.

The production control mechanism must also authenticate the human who
enables automation or expands its authority. A private Unix socket and
session capability authenticate possession of a credential, rather than
human intent. They are useful for protocol-level role separation. They
cannot by themselves protect a user-level process, its binary or state
against another fully unrestricted process of the same OS user.

## Platform research

| Platform | Candidate human-presence mechanism | Candidate protected authority |
|---|---|---|
| macOS | LocalAuthentication for Touch ID or password. A keychain item can require user presence. | Investigate a signed, OS-protected helper using Service Management or a protected signing key. |
| Omarchy, Fedora, Ubuntu | polkit authentication agent for a dedicated application action, with fresh authorization. | Investigate a minimal service under a separate OS identity; a system-installed action may require administrator approval. |

Apple's [LocalAuthentication policy](https://developer.apple.com/documentation/LocalAuthentication/LAPolicy/deviceOwnerAuthentication)
and [keychain user-presence control](https://developer.apple.com/documentation/security/secaccesscontrolcreateflags/userpresence)
can request human authentication. Their use does not automatically make an
arbitrary same-user daemon tamper-proof. [Service Management](https://developer.apple.com/documentation/servicemanagement/smappservice)
provides the macOS helper registration surface.

The [polkit application guide](https://freedesktop.org/software/polkit/docs/latest/polkit-apps.html)
describes authorization through a system authority and installed actions.
A protected mechanism must validate the authorization for the specific
operation before applying it. An authentication agent may be absent during
a terminal-only login. Custom policy installation is outside the current
repository-only work scope.

The Linux [Unix socket documentation](https://man7.org/linux/man-pages/man7/unix.7.html)
explains filesystem permissions and peer credentials. Other-user access
can be limited with a private containing directory. A same-user process
can still be an authorized Unix peer. The production design must address
server identity and protected policy state as well as adapter identity.

## Deployment decision

There are two materially different deployment models.

- Protected authority: verify fresh user authorization for enabling or
  broadening grants and keep the decision authority and policy state outside
  an unrestricted agent's write access. Installation may need an administrator
  action, especially on Linux.
- User-level trust model: keep the service under the user's account, separate
  the controller and adapter channels, and rely on OS/provider sandboxing and
  user control of the controller. This has a narrower security guarantee
  against processes that can act as the same unrestricted user.

The owner chose the user-level Simple profile for the initial implementation
and requested a per-machine installation option for Protected when supported.
The narrower trust model is accepted for Simple. Protected remains planned and
requires separate platform validation. No system agents, policy files,
authentication helpers or privileged services have been installed.

## Implemented simulation boundary

The Rust simulator exposes a private Unix-domain socket under the repository's
ignored runtime directory. Controller-issued random capabilities bind to a
live session generation and are never stored in SQLite. The adapter interface
does not implement policy changes. Token rotation, revocation, stale or closed
sessions, restart, cancellation and disconnect invalidate pending decisions.
Responses use simulation-specific labels and no provider approval protocol.

This verifies the interface restriction under the selected Simple trust model. Stronger same-user isolation remains
a planned Protected feature. The protocol and tests are described in
[the service guide](../service-core.agentk.md).
