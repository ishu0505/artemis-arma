---
name: ws-goals
description: Track multi-repo goals in a workspace (GOALS.agentk.md at the workspace root) that fan out to per-repo TODO.agentk.md items in dependency order, with compact stage contracts and numbered handoff packets (.agent-workspace/goals/) for token-efficient cross-repo work. Use when the user asks for a workspace goal, a multi-repo todo or feature spanning several repos, "what workspace goals are open", "start G-001", "next stage of G-001", or "G-001 is done". Single-repo todos stay in that repo's todo skill. Arguments - add, list [open|doing|ready], start <id>, stage-done <id> <repo>, done <id>.
---

# Workspace Goals (`ws-goals`)

A workspace goal (`G-NNN`) coordinates work that spans **two or more repos**.
Single-repo todos do not belong here — route them straight to that repo's
`todo` skill (`TODO.agentk.md`).

`sh .agent-workspace/kit/ws-goals.sh` owns goal IDs, links, live child status,
working folders and deletion. Never duplicate child repo todo statuses by hand:
`ws-goals.sh list` and `show` read live status directly from each repo's
`TODO.agentk.md` (missing ID = `done`).

## Token Discipline (Layered Loading)

Never load every repo in the workspace into one context window:

- **Layer 1 (Index):** `WORKSPACE.agentk.md` + `GOALS.agentk.md` — routing and
  open goals only.
- **Layer 2 (Goal contract):** `.agent-workspace/goals/G-NNN-<slug>/GOAL.agentk.md`
  (~30–40 lines: outcome, shared contract, ordered stages).
- **Layer 3 (Repo map):** ONLY the active stage repo's `Read first` map.
- **Layer 4 (Handoff):** ONLY the previous stage's `<NN>_<alias>.handoff.md`
  (~15–30 lines: exact endpoints, schemas, env vars, commit/PR, gotchas).

## Add

1. Read `Task routing`, `System flow` and `Contracts between repos` in
   `WORKSPACE.agentk.md` (do not read repo code yet).
2. Propose the repo list in **provider-before-consumer order** (e.g.
   `01_api` -> `02_web` -> `03_infra`), with a one-line scope per repo and the
   shared contract line. Ask the user to confirm.
3. After the user says yes:
   - Run `sh .agent-workspace/kit/ws-goals.sh add "<title>"` -> gets `G-NNN`.
   - For each **kit** repo in order:
     - Run `(cd <path> && sh .agents/kit/todo.sh add <category> "<repo task>")`
       -> gets `T-NNN`.
     - Set `From: ws:<G-NNN> (<workspace-name>)` on that repo's `T-NNN`.
     - Run `sh .agent-workspace/kit/ws-goals.sh link <G-NNN> <alias>#<T-NNN>`.
   - For each **declined / non-kit** repo (never write inside it):
     - Run `sh .agent-workspace/kit/ws-goals.sh link <G-NNN> <alias> --inline "<short step>"`.
   - Fill `Contract:` in `GOALS.agentk.md` in one concise line.
4. Report in one short table: `G-NNN`, order, and each linked `<alias>#<T-NNN>`
   (or inline step).

## List

Run `sh .agent-workspace/kit/ws-goals.sh list` (or with `open`, `doing`, or
`ready`). Show a compact table: ID, status, progress (`done/total`), next repo
step, title. Do not read repo code or handoff files just to list goals.

## Start / Next Stage

1. Run `sh .agent-workspace/kit/ws-goals.sh show <G-NNN>` to see live child
   status and the next incomplete stage.
2. If not started yet, run `sh .agent-workspace/kit/ws-goals.sh start <G-NNN>`
   and fill `.agent-workspace/goals/G-NNN-<slug>/GOAL.agentk.md` (~30–40 lines:
   Outcome, Contract, ordered Stages).
3. Load **only** `GOAL.agentk.md`, the previous stage's `*.handoff.md` (if any),
   and the active repo's `Read first` map.
4. For a kit repo, mark its child todo active:
   `(cd <path> && sh .agents/kit/todo.sh set <T-NNN> doing)`. If that single
   repo's work spans sessions, open a repo task file (`task.sh new`) with
   `Todo: <T-NNN>` and `Goal: ws:<G-NNN>`.

## Stage Done (Human Review Gate)

When one repo's stage finishes:

1. Run that repo's checks (`sh .agent-workspace/kit/workspace.sh check <alias>`).
2. Create the numbered handoff packet:
   `sh .agent-workspace/kit/ws-goals.sh handoff <G-NNN> <NN>_<alias>`
   and fill it in (~15–30 lines: what changed, exact contract for the next
   stage, commit/PR, gotchas).
3. Close the child item:
   - Kit repo: `(cd <path> && sh .agents/kit/todo.sh done <T-NNN>)`
   - Declined / non-kit repo:
     `sh .agent-workspace/kit/ws-goals.sh check-inline <G-NNN> <alias>`
4. Offer `wrap-up` for that repo if the user is ready to open/update its PR.
5. **Pause for review:** show the handoff path and the next stage, and ask
   before moving into the next repo.

## Done

1. Check `sh .agent-workspace/kit/ws-goals.sh show <G-NNN>`.
2. Run `sh .agent-workspace/kit/ws-goals.sh done <G-NNN>` (blocks if any child
   is still open unless `--force` is passed after the user's yes).
3. Offer only the applicable Tier-2 follow-ups (never run them silently):
   - `wrap-up` for any touched repo not yet wrapped up.
   - `lineage` in a repo where a lasting architecture or contract decision was made.
   - `orca-pod sync` **only if** `.agent-workspace/orca/index.html` already
     exists and is stale.

## Skill Trigger Rules

- **Auto-run (mechanical, after user approval):** `ws-goals.sh`, `todo.sh`
  (`add`/`set`/`done`), `workspace.sh check <touched>`.
- **Offered only (ask yes/no):** `wrap-up`, `docs-sync`, `lineage`,
  `learning-docs`, `catch-up`, `portfolio-update`, `orca sync` / `orca-pod sync`
  (only when already built and stale).
- **Strictly trigger-only (never auto-run or offer from `ws-goals`):**
  `architect`, `blast-radius`, `interrogate`, `formal-verify`, `refactor`,
  `correct`, `arch-emulator`, `contract-map`, `organize-braindump`, `orca`
  (fresh build), `orca-pod` (fresh build), `orca-dig`, `force-learn`,
  `force-learn-deep`, `explain-d-ez`, `explain-d-in`, `repo-md-sync`,
  `pod-add`, `scaffold`, `use-adkit`.
