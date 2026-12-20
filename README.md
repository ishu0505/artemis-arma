# Artemis Arma

A proposed standalone local approval manager for AI agents. It is intended to let a user work on personal documents, notes and code across multiple Claude Code, Codex and Antigravity sessions without repeatedly responding to eligible approval prompts.

The user selects a session, names it, enables automatic approval and sets a delay such as 5 ms, 500 ms, 2 s or 5 s. Requests handled by supported provider approval interfaces can then be resolved after that delay. The service would expose individual session controls and an overall emergency off switch. Provider-specific restrictions, human-only prompts and unsupported interfaces remain subject to each client's normal flow.

## What it should do

- Run independently as a user-level local background service, proposed in Rust.
- Manage multiple simultaneous terminal and desktop sessions. Track their names, agents, identities, folders, activity, enabled state, delay, pending requests and last-seen status.
- Offer an external status/control interface and, where practical, a visible approval countdown with cancellation.
- Integrate through documented approval APIs and small provider adapters; support an optional agent-kit integration after the service works independently.

## Start here

| File | Purpose |
|---|---|
| [PLAN.agentk.md](PLAN.agentk.md) | Research, proposed architecture, acceptance criteria, unanswered questions and small PR sequence |
| [TODO.agentk.md](TODO.agentk.md) | Planning and implementation backlog |
| [AGENTS.md](AGENTS.md) | Instructions for the next agent and the human-review checkpoint |

**Status:** design-only repository. Start a conversation with the owner about the plan before writing implementation code. The technology choices, UI, supported account behavior and control boundary all need review. No runtime service, agent hooks or permissions have been installed.

Origin: agent-kit T-021, developed as a separate project under `~/Projects/pers_random/artemis-arma/`.
