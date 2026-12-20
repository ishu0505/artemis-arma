---
name: pod-add
description: Mount sibling git repositories into the current workspace or repo session without git worktrees, symlinks, or file copies (zero-copy, Claude additionalDirectories / --add-dir style), drop mounted repos without deleting code, or launch an agent/IDE with the pod pre-mounted. Run it ONLY when the user names it ("pod-add", "pod-drop", "pod-open", "/pod-add", "$pod-add"); never offer or start it from another skill. Arguments - <repo-path>... [--as <alias>], drop <repo>, list, or open <claude|codex|agy|cursor>.
---

# Pod-add: zero-copy repo mounting (`pod-add`, `pod-drop`, `pod-open`)

Connect 2 or more repositories (such as `frontend`, `backend`, `ai-backend`,
and `infra`) while keeping every repository **once** in its original folder on
disk—no `git worktree`, no branch lockouts, no copied folders, and zero drift
when two workspaces share the same repo.

**Only on request.** Run this skill only when the user names `pod-add`,
`pod-drop`, or `pod-open`. Never commit or edit tracked team files.

## 1. Run `pod.sh`

`workspace.sh init` installs `pod-add` at the workspace root (`.agents/skills/pod-add/`),
and `install.sh` installs it in each kit repo. Find `pod.sh` at
`.agents/skills/pod-add/pod.sh` (or in an older workspace before upgrading,
`.agent-workspace/kit/workspace.sh`):

- **Mount one or more repos** (`pod-add ../frontend ../ai-backend`):
  ```bash
  sh .agents/skills/pod-add/pod.sh add <path>... [--as <alias>]
  ```
- **Detach a repo without touching its files** (`pod-drop frontend`):
  ```bash
  sh .agents/skills/pod-add/pod.sh drop <alias-or-path>
  ```
- **List the pod's repos and their maps** (`pod-add list`):
  ```bash
  sh .agents/skills/pod-add/pod.sh list
  ```
- **Launch an agent or IDE with `--add-dir` / multi-root workspace pre-wired**
  (`pod-open codex`):
  ```bash
  sh .agents/skills/pod-add/pod.sh open --dry-run <claude|codex|agy|cursor>
  ```
  Show the command (or run `open` without `--dry-run` when the user asks to
  open Cursor / VS Code).

## 2. What `pod.sh` wires automatically

1. **Inside a multi-repo workspace** (`.agent-workspace/workspace.conf` exists):
   - Writes `<alias>=<path>` into `REPOS` in `.agent-workspace/workspace.conf`.
   - Updates the repo table in `WORKSPACE.agentk.md` with each repo's alias,
     path, kit status, and `Read first` map.
   - Syncs `permissions.additionalDirectories` in `.claude/settings.local.json`
     and updates `<workspace>.code-workspace` for Cursor / VS Code / Antigravity IDE.
2. **Inside a standalone single repo** (no `.agent-workspace/`):
   - Records `<alias>=<path>` in `$(git rev-parse --git-common-dir)/agent-kit/pod-repos`
     (inside `.git/`, so it never dirties `git status` or team repos).
   - Syncs `permissions.additionalDirectories` in `.claude/settings.local.json`
     (local-only, excluded in `beside` team repos).
   - Makes the pod automatically discoverable when the user later runs
     `orca-pod` (`orca-pod` reads `pod-repos` and `REPOS`).

## 3. Load context and propose contracts

After `add`:

1. Read each newly mounted repo's `Read first` file printed by `pod.sh` (its
   `AGENTS.agentk.md` in a `beside` team repo, else `AGENTS.md` or
   `README.md`). Never write kit files inside a mounted repo unless the user
   asks to install the kit there.
2. **In a workspace**, scan the entry points of the mounted repos for concrete
   contracts between them (OpenAPI/GraphQL/proto schemas, HTTP routes, SSE
   streams, queues, shared env vars). Propose any new contract as a line in
   `WORKSPACE.agentk.md` ("Contracts between repos") and in `LINKS` of
   `.agent-workspace/workspace.conf`; write only what the user approves.
3. **In a standalone repo**, if the user mounted 2+ sibling repos and plans
   ongoing cross-repo work, mention in one line that they can also create a
   dedicated lightweight pointer workspace folder (`agent-kit workspace` in an
   empty folder such as `../workspaces/<name>/`) whenever they want separate
   overlapping workspace profiles.

## 4. Report

Print a compact table of the active pod (`Repo`, `Path`, `Read first`), note
that `.claude/settings.local.json` was updated, and—if the current CLI is
Codex or `agy` and has not mounted the external path in this running process—
give the exact `/add-dir <path>` or `pod-open <agent>` command for next launch.
