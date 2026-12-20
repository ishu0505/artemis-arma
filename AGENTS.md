# Artemis Arma

Standalone, local user-controlled approval service for supported AI agent sessions. This repository currently contains research and a proposed design only.

## Read first

| Path | What |
|---|---|
| `README.md` | Goal, intended user experience and project status |
| `PLAN.agentk.md` | Draft design, documented client capabilities, acceptance checks, uncertainties and planned PRs |
| `TODO.agentk.md` | Ordered work items |

## First session

Read the three files, then discuss the design and unresolved choices with the owner. Ask about the desired session controls, UI, client compatibility, implementation architecture and installation strategy. Record the agreed design in a plain-language decision document before implementation. Keep PRs small and independently reviewable. Do not start code, install services or change live provider configuration merely because the draft names a proposed approach.

Use official provider approval interfaces and document which requests they support. User-visible controls must be tied to exact sessions; concurrent sessions and worktrees must have isolated settings. Verify the behavior of off, cancellation, stale sessions and service failure before live approvals are enabled. Do not store raw prompts, credentials or full tool transcripts in the session registry.
