# Artemis Arma

Standalone, local user-controlled approval service for supported AI agent sessions. This repository contains the research, agreed design and an initial Rust simulation of the approval service.

## Read first

| Path | What |
|---|---|
| `README.md` | Goal, intended user experience and project status |
| `PLAN.agentk.md` | Draft design, documented client capabilities, acceptance checks, uncertainties and planned PRs |
| `TODO.agentk.md` | Ordered work items |
| `docs/service-core.agentk.md` | Current implementation, commands and limits |
| `src/` | Rust service core and simulation controller |
| `tests/` | State-machine and persistence integration tests |

## First session

Read the three files, then discuss the design and unresolved choices with the owner. Ask about the desired session controls, UI, client compatibility, implementation architecture and installation strategy. Record the agreed design in a plain-language decision document before implementation. Keep PRs small and independently reviewable. Do not start code, install services or change live provider configuration merely because the draft names a proposed approach.

Use official provider approval interfaces and document which requests they support. User-visible controls must be tied to exact sessions; concurrent sessions and worktrees must have isolated settings. Verify the behavior of off, cancellation, stale sessions and service failure before live approvals are enabled. Do not store raw prompts, credentials or full tool transcripts in the session registry.

## Agent kit

Priorities: user control, session isolation, provider compatibility.

| Path | What |
|---|---|
| `DECISIONS.agentk.md` | Agreed project decisions and reasons |
| `KIT.agentk.md` | Agent kit commands and setup |

Before working in a folder, read the AGENTS.md maps on its path.
Start every reply with the agent-kit version, repo, level and maps read.
End every reply with the maps, skills and tools used. Use the hook's
wording when available.

## Code style

- Follow `.agents/kit/coding-standard.agentk.md` before planning or changing code.

## Tasks

- Open a task file using `sh .agents/kit/task.sh new <name>` for work that
  spans sessions or units, needs plan approval, or is an investigation.
- Update its Found, Decisions, Done and Next after each step.
- Save future tasks in `TODO.agentk.md` with the todo skill.

## Check

```sh
sh .agents/kit/check.sh
cargo test
```

## Docs

- Keep maps short. Write agreed project decisions with the lineage skill.
- Preserve existing planning documents and update them only with owner approval.
- Run the wrap-up skill at the end of every task and before a pull request.
- Repo skills are in `.agents/skills/`.
