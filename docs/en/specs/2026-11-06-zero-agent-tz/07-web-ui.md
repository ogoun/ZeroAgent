# ZeroAgent specification. Part 07. Web UI

[Documentation](../../../README.md) · **English** · [Русский](../../../specs/2026-11-06-zero-agent-tz/07-web-ui.md)

The UI is the only primary interface: ZeroAgent serves a web page from which all work is done and other agents are connected.

## 1. Stack

| Primary | Choice | Fallback |
|---|---|---|
| Framework | Svelte 5 + Vite 8, consistent with ZAM | React + Vite |
| Components | `bits-ui` | — |
| Feed | `virtua` or `@tanstack/svelte-virtual`, chosen based on the prototype | Custom virtualization |
| Editor | CodeMirror 6 | Monaco, lazy-loaded |
| Diff | `@codemirror/merge` | `diff2html` |
| Terminal | `@xterm/xterm` 6 | — |
| Graph | `@xyflow/svelte`, mermaid | Mermaid only |
| Live browser | CDP screencast | noVNC (MPL) for Xvfb/VM |
| Rendering | dompurify, katex, pdfjs-dist | — |
| Transport | SSE + POST; WS for the terminal | A single WS with multiplexing |
| E2E | Playwright | — |

HTTP/1.1 connection limit (~6 connections): one SSE per tab with project multiplexing, and `BroadcastChannel` when multiple tabs are open.

## 2. High-level requirements

| ID | Requirement | Priority. |
|---|---|---|
| UI-001 | The SPA is embedded in the binary | P0 |
| UI-002 | The event stream resumes via `Last-Event-ID` without loss | P0 |
| UI-003 | Adaptive layout: workstation, laptop, phone. There is no separate app | P1 |
| UI-004 | The interface is available in Russian and English | P1 |
| UI-005 | Light and dark themes | P1 |
| UI-006 | Show the actual state, not the intent (control ack) | P0 |
| UI-007 | Security requirements SEC-080…089 | P0 |
| UI-008 | Bundle size control in CI (`size-limit`) | P1 |
| UI-009 | Hotkeys and command palette | P2 |
| UI-010 | Read-only mode from cache when the connection is lost; draft queue | P2 |

## 3. Structure

```text
┌──────┬──────────────────────────────────┬──────────────────┐
│Узлы  │ Лента: чат и действия            │ Панель контекста │
│Проект│ ─────────────────────────────    │ план / diff /    │
│Inbox │ сообщения, вызовы, одобрения     │ файлы / терминал │
│Run   │                                  │ браузер / дерево │
│Задан.│ [ввод, режим, модель, бюджет]    │ агентов/инспектор│
└──────┴──────────────────────────────────┴──────────────────┘
```

## 4. Screens

| Screen | Features | ID | Priority. |
|---|---|---|---|
| **Home** | Top level: on the left, the project list with statuses (runs, input required, paused, node), "General chat", "+ New project", and shared sections. In the center, the general chat (CAP-085). On the right, a summary across all projects: what is waiting for the user, what is running, upcoming tasks, nodes | UI-047 | P0 |
| **Chat** | Stream, collapsible thinking, expandable tool calls, errors; message queue, steering; attachments; slash commands and skills; modes, model selection | UI-020 | P0 |
| **Approvals** | Action card: what, why, risk, preview, "once", "create rule", "reject with reason" | UI-021 | P0 |
| **Questions** | `ask_user` with options; available from a phone | UI-022 | P0 |
| **Agent tree** | Run hierarchy: role, status, model, progress, tokens, context fill, cost estimate (for local models — GPU time), current tool, idle. If an agent is not reporting, progress is shown as gray context fill. Pause, resume, cancel, correct at any level, including the top-level agent | UI-023 | P0 |
| **Swarm** | Forecast versus actual, work queue, bus, blackboard, conflicts, work priority; "switch to a single stream" button | UI-024 | P1 |
| **Plan** | Phases, statuses, approval, versions, and linkage to evidence. | UI-025 | P0 |
| **Diff** | Run changes, checkpoints, rollback, and file- and section-level acceptance. | UI-026 | P0 |
| **Files** | Project tree, viewing, editing, search, and git status. Highlight what the agent is reading and modifying right now. Provide a separate "Outside project" node for references beyond the directory. Mark instruction files (`AGENTS.md`, skills). `файл:строка` links in agent responses open the relevant location. | UI-027 | P0 |
| **Terminal** | Sessions, agent output, and manual input. | UI-028 | P1 |
| **Browser** | Live screen, snapshots, journal, control takeover, and user login confirmation. | UI-029 | P1 |
| **Context inspector** | Exact request bytes, breakdown by blocks, cache share, what will be compressed, and prefix diff. | UI-030 | P0 |
| **Run timeline** | Event journal, filters, search, fork from step, and replay. | UI-031 | P1 |
| **Inbox** | Needs input, Errors, Completed, and Running across all projects and nodes. | UI-032 | P1 |
| **Artifacts** | Documents, reports, sites, diagrams, preview in an isolated iframe, versions, and export. | UI-033 | P1 |
| **Important to know** | Block above the final response (QLT-014): cost, risks, irreversible actions, unverified items, and what is needed from the user. | UI-048 | P1 |
| **Edit replay** | Step-by-step review of edits for a turn or entire run: file, tool, line count, and short diff. Navigate with "back" and "forward." Works for text as well. Recording only observes and does not delay edits. | UI-049 | P1 |
| **Consequence preview** | Dangerous command card (SEC-039): what will be deleted or lost, scope, and "Continue" / "Cancel." | UI-050 | P0 |
| **Evidence** | Claims, commands, screenshots, video, and verifier verdict. | UI-034 | P1 |
| **Tasks** | List, calendar, history, run, dry run, gap diagnostics | UI-035 | P1 |
| **Memory** | ZAM status, compatibility level, outbox, what is shown to the agent and what is written, links in the ZAM WebUI | UI-036 | P0 |
| **Models** | Connections, probe, profile, context, speed, VRAM, load | UI-037 | P0 |
| **Utility registry** | Search, contract, versions, status, run, replacement | UI-038 | P1 |
| **Skills and MCP** | Inventory, trust levels, permissions, updates, diff | UI-039 | P1 |
| **Security** | Grants, rules, effective policy, network journal, audit | UI-040 | P0 |
| **Networking** | Peers, presence, project-level access, connection, rotation | UI-041 | P1 |
| **Resources** | CPU, GPU, RAM, VRAM, and disk load (space, I/O, agent-occupied by category) per node. Model queues, who is waiting and why. Suggestions to use other nodes. | UI-046 | P0 |
| **Consumption** | Tokens, GPU time, cost per run, skill, MCP, and model | UI-042 | P1 |
| **Arena** | Runs, comparison, CI diff, Pareto, diverging trajectories | UI-043 | P1 |
| **Settings** | All configuration sections with the source of each value | UI-044 | P0 |
| **Project** | Trust, ZAM decision, rules, instructions | UI-045 | P0 |

## 5. Display principles

- The feed shows the result first. Details are collapsed.
- An agent action entry contains the command, exit code, output size, and a link to the spill.
- Agent output is rendered as untrusted. Links are confirmed and there is no active content.
- A foreign node is visually marked at all times.
- Agent statuses are not duplicated with LLM summaries. Everything is built from events.
- Notifications: browser, optionally PWA push. Configurable for "input needed" and "completed".

## 6. Acceptance criteria

| ID | Criterion |
|---|---|
| AC-UI-1 | A feed of 100,000 events scrolls without dropped frames on the reference station. |
| AC-UI-2 | Connection drops and recovery neither lose nor duplicate events. |
| AC-UI-3 | Every control action is available from the UI and shows an ack. |
| AC-UI-4 | Scenarios S1–S10 are executed only through the UI in Playwright. |
| AC-UI-5 | The page renders correctly at 390 px width. |
