# Using the agent kit in this repo

This repo uses [agent_dev_kit](https://github.com/ishu0505/agent_dev_kit). It gives coding agents short
maps (`AGENTS.md`), keeps the reasons behind project decisions
(`DECISIONS.agentk.md`), and checks that the docs stay true.

Active kit settings live in `.agents/agent-kit.conf`. When a kit setup
choice has a lasting reason, record it here under `## Setup decisions`.

Every Markdown file the kit writes ends in `.agentk.md`, except `AGENTS.md`,
`CLAUDE.md` and `GEMINI.md`, which agents need by those exact names. The kit
never edits your other Markdown files, such as `README.md`: it reads them,
and tells you when one no longer matches the code.

| Situation | Do this |
|---|---|
| Fresh clone, once | `git config core.hooksPath .githooks` |
| Quick check (seconds, no AI) | `sh .agents/kit/check.sh` |
| End of a task, or before a PR | ask the agent: `wrap-up` |
| You wrote code by hand | `catch-up`: the agent explains it, proposes docs and docstrings, you approve |
| Explain a branch or PR, with a quiz | `explain-diff` (`explain-diff --post` adds it to the PR) |
| The same in plain words, quiz from easy to hard | `explain-d-ez` (`--post` adds it to the PR) |
| The same as a live Before/After diff simulator | `explain-d-in` |
| Check the docs after a pull of other people's work | `docs-sync` with scope `pulled` |
| Are code and docs in sync? | `docs-sync check` |
| Make the docs match the code | `docs-sync fix` |
| Update the README and other docs people wrote | `repo-md-sync` (only when you ask): lists them, you pick the files, you approve each file's edits; it never commits |
| Learn the system | `learning-docs` (writes `learning_docs/`; pushed only in share mode `all` or `learning`) |
| Simulate the repo's flows & failure branches | `orca` (only when you ask; writes `learning_docs/orca/index.html` with moving packets, fact bubbles, and 🦡 Honey Badger chaos switches); `orca sync` updates it; `wrap-up` and `docs-sync` ask when stale |
| Mount sibling repos zero-copy (no worktrees) | `pod-add <path>...` (`pod-drop <repo>`, `pod-open <claude\|codex\|agy\|cursor>`) |
| Draw a contract diagram & exact data shapes | `contract-map` (only when you ask): lightweight Mermaid diagram + typed payload shapes + provider/consumer mismatch check (one repo or across workspace/pod repos) |
| Have the agent restate your goals & problem before coding | `organize-braindump` (only when you ask): mirrors back your goals and problem in the agent's own words so you catch wrong assumptions early |
| Simulate flows across multiple repos end to end | `orca-pod` (only when you ask): multi-repo swimlanes + cross-repo contract mismatch checker |
| How does the system scale? | `arch-emulator`: a read-only review with gaps and fixes, in `learning_docs/architecture/` |
| Make sure I truly understand a PR, feature, bug, file, learning doc or concept | `force-learn` (only when you ask): incremental teaching + quizzes, running checklist in `.agents/work/` |
| Same, explaining in my own words (no MCQs) | `force-learn-deep` (only when you ask): free-recall mastery check, pinpoints gaps and links learning docs |
| Try to break a branch or PR before merge | `interrogate` (only when you ask): adversarial diff review, reports only proven bugs |
| What else could this change break? | `blast-radius` (only when you ask): maps direct & hidden dependents and proves safety by running code |
| Formally verify races, retries, state machines or invariants | `formal-verify` (only when you ask): TLA+, SMT/code verifiers, or Lean 4 (`create`, `maintain`, `statechart`) |
| Stop agents from repeating the same mistake | `correct` (only when you ask): pushes the fix up to architecture, types, lint/CI, or tests instead of more doc text |
| Design data shapes & module boundaries before coding | `architect` (only when you ask): sketches two competing designs and recommends the simplest shape with minimum caller load |
| Refactor safely without changing behavior | `refactor` (only when you ask): pins behavior first, asks before deleting dead code, follows the coding standard, and proves equivalence |
| Tidy agent and doc files | `agent-kit cleanup` |
| Record a project decision or experiment result | `lineage` |
| Propose an update to an existing portfolio entry | `portfolio-update` (opt in with local Git settings `agentkit.portfolioRepo` and `agentkit.portfolioProject`) |
| Which docs may be stale? | `sh .agents/kit/stale.sh` (read only) |
| A commit that needs no docs | put `[no-docs]` in its message |
| Add a service, package or experiment | `scaffold` |
| A long task (more than one session, more than one part, or a plan to approve) | the agent opens a task file: `sh .agents/kit/task.sh new <name>`; it lives in `.agents/work/` and is never committed |
| See open tasks | `sh .agents/kit/task.sh list` (the session start also names them) |
| Save an idea or follow-up for later | say "add to todo: ..."; the `todo` skill writes it to `TODO.agentk.md` with a category (task, bug, chore, experiment) and refs to files or folders |
| What is in the todo list? | say "what's in todo", or `sh .agents/kit/todo.sh list [category\|open\|doing]` (the session start counts them) |
| Work on a todo, or finish one | say "start T-007" (the agent reads its refs as context) or "T-007 is done" (the item is deleted) |
| Find folders agents should skip, or old copies that look like live code | `sh .agents/kit/candidates.sh [folder]` (read only); confirmed rows go in a map's "Do not read unless asked" and "Lookalikes" sections |
| How should agents write code here? | `.agents/kit/coding-standard.agentk.md`: loaded at every Claude, Codex and Antigravity session start; your map's `## Code style` wins on conflict. Turn it off with `CODING_STANDARD="off"` in `.agents/agent-kit.conf` |
| Is the kit in use, and what did the agent use? | every reply starts with `agent-kit <version> · level: <repo\|workspace> · map: ...` and ends with `agent-kit used: maps ... · skills ... · tools ...`; `SESSION_BANNER="first"` in `.agents/agent-kit.conf` keeps only the first reply's line, `"off"` stops it |
| A reply with no `agent-kit` line (Cursor, or hooks that did not run) | type `/use-adkit` (Codex: `$use-adkit`) before or inside the prompt: the agent reads the maps and says the line |
| Which agents use the kit here? | `sh .agents/kit/sessions.sh report` (each agent's wiring and last session); for a folder of repos: `agent-kit doctor` |
| Edited a skill (copy mode) | `sh .agents/kit/sync-skills.sh` |
| Newer kit version | in the kit folder `git pull`, then ask the agent: `agent-kit upgrade` |

Two tasks that change the same code: give each its own branch, in its own
git worktree (`git worktree add ../<repo>-<task> -b <branch>`), so their
changes and task files do not mix.

On Windows, run the shell commands in Git Bash. How to call a skill: Claude Code and agy `/docs-sync check`; Codex `$docs-sync check`. Cursor,
Antigravity and other agents that load `.agents/skills`: name the skill.
Any agent: "Read `.agents/skills/docs-sync/SKILL.md` and run it in check
mode."

## Setup decisions

- Personal repository. Track the agent kit and learning docs in Git.
- Keep the existing planning docs and project instructions.
- Defer implementation decisions and learning lessons until design review.
