# Claude Code mods: what to adopt in zero-agent

[Documentation](../../README.md) · **English** · [Русский](../../research/2026-11-08-claude-code-mods.md)

Date: 2026-11-08. The source of the list is the customer. README files of the repositories were reviewed (saved in `.tmp/mods/`): Blast Radius and Replay Theater from `anthropics/claude-code-playground`, Savvy Progress from `JohnnyVizz/claude-kit`, Filetree from `data-goblin/claude-code-filetree`, Terminal Browser from `zenbu-labs/terminal-browser` (README beginning only). You Should Know is built into Claude Code and is known from the customer's description. The mod code was not read or run. Ideas are borrowed, not code (N-13).

| Mod | What it does | In the specification | What to adopt |
|---|---|---|---|
| Blast Radius | Intercepts a dangerous shell command, performs a dry run to calculate what it will affect, and waits for a decision | Confirmation of irreversible actions (SEC-036), checkpoints in the project (TOOL-009) — without previewing consequences | Preview of consequences for dangerous commands (SEC-039). Without OS isolation, this is the main line of defense against accidental deletion, especially outside the project where there is no checkpoint |
| Savvy Progress | Progress bar and subagent panel: steps, model, context, cost estimate | Agent tree, heartbeat, report_progress | Plan progress is changed only by its owner, a worker — only its own steps (SWM-056). Context fill level and cost of each agent in the tree (UI-023) |
| You Should Know | A second agent proofreads a long response and extracts the key points separately | `finish` schema with `open_issues`, `evidence` | "Good to know" block on every final response: first deterministically from structure, LLM summary only for long responses (QLT-014, UI-048) |
| Filetree | File tree, highlighting of what the agent reads and modifies, `файл:строка` links | File screen (UI-027) | Activity highlighting in the tree, a separate "outside project" node, clickable `файл:строка` links, marking of instruction files (UI-027) |
| Replay Theater | Step-by-step review of edits from the last turn, including text | Run diff, timeline (UI-026, UI-031) | Step-by-step replay of turn edits and run with diff of each step (UI-049) |
| Terminal Browser | Browser next to the chat | Browser panel with a live screen (UI-029, CAP-025) | Automatic result preview: a local server or HTML artifact opens in a browser tab (CAP-032) |

## Details worth porting

**Blast Radius:**
- Measured by command class: `rm -r/-f` — file list, count, size; `git reset --hard` — uncommitted changes; `git checkout -- .`, `git restore .` — unstaged; `git clean` — output of `git clean -n` with the same flags; `git push --force` — commits on the remote branch that are not in HEAD; migrations — list of pending ones using the tool's own facilities.
- Takes into account `cd`, `pushd`, `git -C`, and the `( … )` subshells.
- Paths are passed as arguments rather than through the shell, so names like `-delete` are not interpreted as options.
- The default focus is on "Cancel." An error during measurement means a refusal. Concurrent delays are queued, and buttons always apply to the command currently displayed.
- The model receives the refusal with a reason and can proceed differently.

**Savvy Progress:** a worker that does not report progress is shown as gray context fill. The cost is an estimate based on the pricing table, not an actual bill.

**Replay Theater:** recording only observes and never blocks an edit. Long edits are limited to a short diff with one line of context.

## General summary

All six modes are an interface layered on top of agent events. In zero-agent, the event journal is already the source of truth (D-08), so these features build on it without new mechanisms. Only one thing is genuinely new: previewing the consequences of dangerous commands.
