# ZeroAgent specification. Part 08. Application capabilities

[Documentation](../../../README.md) · **English** · [Русский](../../../specs/2026-11-06-zero-agent-tz/08-capabilities.md)

The base integration pattern is a **pack (skill + risk policy) + an existing tool MCP/CLI**, not a custom client (R04).

## 1. Search and research

| ID | Requirement | Priority. |
|---|---|---|
| CAP-001 | `web_search` through pluggable providers: SearXNG, search engine APIs, MCP. Runs in the network gateway (SEC-047). Configuration of a single provider is required. | P0 |
| CAP-002 | `web_fetch` in the network gateway (SEC-047): HTML→Markdown (`htmd`), PDF, trimming, extraction, result is tainted. `robots.txt` is accounted for by configuration. | P0 |
| CAP-003 | Quick answer mode: 1 agent, 3–10 calls, links. | P0 |
| CAP-004 | Deep research: decomposition into sub-questions, orchestrator fan-out, notes to disk as reading progresses, synthesis. | P1 |
| CAP-005 | Claim verification: every key claim is tied to a source, the URL is opened before quoting, unverified items are marked, source conflicts are shown. | P1 |
| CAP-006 | Report with citations in Markdown, DOCX, PDF, HTML. | P1 |
| CAP-007 | Stop condition: new sources add no facts, budget. | P1 |
| CAP-008 | Topic monitor: assignment, comparison with the previous report, only new items, comparative table of decisions. | P1 |
| CAP-009 | Wide research: one worker per item, slot-based limit. | P2 |
| CAP-010 | Sources: arXiv, GitHub, Hugging Face, Reddit via API or archive. If access fails, the agent honestly reports what it received. | P2 |
| CAP-011 | Found material is stored in ZAM with `source_url`, tainted, `hypothesis`. | P1 |

## 2. Browser and computer

| ID | Requirement | Priority. |
|---|---|---|
| CAP-020 | Trait `BrowserDriver`: `snapshot`, `click(ref)`, `type`, `navigate`, `screenshot`, `screencast`. | P1 |
| CAP-021 | Stage 1: Playwright MCP as a sidecar, accessibility tree snapshot. Node is a managed dependency. | P1 |
| CAP-022 | Stage 2: native CDP (`chromiumoxide` or a custom client), switch when benchmarks reach parity. | P2 |
| CAP-023 | A separate `--user-data-dir` per project in `.zero-agent/work/browser/`. Entering a real profile only on an explicit user action. Sessions are not copied. | P1 |
| CAP-024 | The browser runs with a separate profile, downloads go only to the project, pages are tainted. | P1 |
| CAP-025 | Live view: CDP screencast with frame acknowledgment as backpressure. | P1 |
| CAP-026 | Console and network logs, screenshots as evidence, session video. | P1 |
| CAP-027 | Logins and credentials on sites: the user enters them directly in the browser panel, the model never sees the values. | P1 |
| CAP-028 | Browser schemas are loaded lazily: Playwright MCP takes up 13.7k tokens. | P1 |
| CAP-029 | Use `browser-use` as a Python tool in a uv environment for tasks where its logic matters | P2 |
| CAP-032 | Result preview: if the agent starts a local web server or creates an HTML artifact, the browser tab opens it automatically, with a screenshot as proof | P1 |
| CAP-030 | Desktop: a separate helper in the user session, UIA snapshot + screenshot. Separate permission, confirmation. Linux: X11 or a virtual display | P2 |
| CAP-031 | Per-application permissions, a list of forbidden applications | P2 |

## 3. Development

| ID | Requirement | Priority. |
|---|---|---|
| CAP-040 | Search for project commands (tests, build, lint), write verified commands to ZAM | P0 |
| CAP-041 | Git: reading, branches, commits on request. Destructive commands are forbidden on others' work | P0 |
| CAP-042 | Forge: GitHub/GitLab via `gh` or MCP, PRs, issues, CI, comments | P1 |
| CAP-043 | CI autofix with an attempt limit | P2 |
| CAP-044 | Code review and security review: skills, multi-axis review on a clean context | P1 |
| CAP-045 | LSP: definitions, references, diagnostics. Reduces file reading | P2 |
| CAP-046 | Codebase wiki on top of the ZAM code map | P2 |
| CAP-047 | New project: spec → tickets → implementation in vertical slices → verification | P1 |
| CAP-048 | Worktree parallelism (part 03) | P1 |

## 4. Documents and artifacts

| ID | Requirement | Priority. |
|---|---|---|
| CAP-060 | Generate DOCX, PDF, XLSX, PPTX with skills. Verify with rendering and a screenshot | P1 |
| CAP-061 | Interactive artifacts: HTML and diagrams in an isolated iframe, versions, export | P1 |
| CAP-062 | Sites and applications: build, preview, deploy via package | P2 |
| CAP-063 | Reading documents: PDF, DOCX, XLSX, images. If needed, via ZAM extraction | P1 |
| CAP-064 | OCR and speech recognition with local tools | P3 |
| CAP-065 | Voice input with local STT | P2 |
| CAP-066 | Document signing: DocuSeal over the network, read-only and drafts by default. `send_documents` only with confirmation and recipient preview. AGPL is not embedded | P2 |
| CAP-067 | Images: generation via an external backend, including ComfyUI | P3 |
| CAP-068 | The license of document skills is checked before using others' work | P1 |

## 5. Tasks

A single **task** object serves schedules, heartbeat, webhooks, and watchers. OpenClaw's experience shows that a separate heartbeat later has to be merged with tasks.

```text
Job { id, project, kind, trigger, prompt|skill|script, model_profile, permissions,
      budget, timezone, catchup(latest|all|skip), not_after, jitter,
      concurrency(skip|queue), notify, state, last_run, next_run }
```

| ID | Requirement | Priority. |
|---|---|---|
| SCH-001 | Triggers: cron, one-time, interval | P0 |
| SCH-002 | Per-task time zone. DST pitfalls are covered by tests. | P0 |
| SCH-003 | Catch-up: `latest` (default, 7-day window), `all`, `skip`. A run receives `scheduled_at` and `actual_at`. | P0 |
| SCH-004 | Run history, miss diagnostics, dry run. | P0 |
| SCH-005 | Minimal privileges. Goal, privileges, and autonomy mandate (SEC-038) are frozen at creation. Changing them requires confirmation (SEC-037). | P0 |
| SCH-006 | Budget per run and per period. On exhaustion, pause and notify. | P0 |
| SCH-007 | Events: webhook, file watcher, git, email, completion of another task. | P1 |
| SCH-008 | Prospective intentions: "do it when X happens", cooldown, trigger budget, deadline. | P2 |
| SCH-009 | Result channels: UI, file, ZAM `report`, email, messengers with pairing and allowlist. | P1 base, P2 channels. |
| SCH-010 | The agent creates tasks on its own only with confirmation. | P0 |
| SCH-011 | Sleep and machine shutdown: catch-up after startup. Wake-up is not required. | P0 |
| SCH-012 | Deterministic mode: a script without an LLM when the task does not require one. | P1 |
| SCH-013 | The "daily topic monitor" template (CAP-008) ships ready to use. | P1 |

## 6. Utility registry (N-09…N-11)

### 6.1. Creation rules

| ID | Requirement | Priority. |
|---|---|---|
| REG-001 | Search the registry first. Add a new utility only when no suitable one exists. | P0 |
| REG-002 | Python is for tooling scripts. Each one lives in its own `uv` environment: PEP 723, `uv lock --script`, `exclude-newer`. Global installation and `pip install` into the system Python are prohibited. | P0 |
| REG-003 | Rust is for resource-intensive and multithreaded utilities. Criteria: CPU-bound work, parallelism, large volumes, distribution as a binary. | P1 |
| REG-004 | Aim for pure functions wherever possible: input to output with no hidden state. Effects are isolated and declared. | P0 |
| REG-005 | A provably working pipeline: a utility is published only with tests or examples that the runtime has executed. The result is recorded as `evidence`. | P0 |
| REG-006 | Installing dependencies is a separate phase. Versions are pinned by a lock file. | P0 |
| REG-007 | Cache `uv`, `cargo` inside the project or the utilities directory, not in the system. | P0 |
| REG-008 | The contract is validated before and after a run. Declared effects are cross-checked against the journal. | P0 |

### 6.2. Contract

```json
{
  "name": "pdf-tables",
  "version": "1.2.0",
  "summary": "Извлекает таблицы из PDF в CSV",
  "language": "python",
  "language_version": ">=3.12,<3.14",
  "entrypoint": "main.py",
  "input_schema": {},
  "output_schema": {},
  "effects": ["fs.read:input", "fs.write:output"],
  "network": false,
  "deps_lock": "sha256:...",
  "platforms": ["windows-x64", "linux-x64"],
  "tests": "tests/",
  "sha256": "...",
  "verified_at": "2026-11-06",
  "status": "active",
  "supersedes": null,
  "eol": {"language": "2029-10", "os": null, "protocols": []}
}
```

### 6.3. Lifecycle

```text
draft → verified → published (active) → revisit → superseded | deprecated
```

| ID | Requirement | Priority. |
|---|---|---|
| REG-010 | Storage: ZeroAIMemory, shared section, stage 1 schema from part 04, section 11. | P1 |
| REG-011 | Materialization: `.zero-agent/work/tools/<name>@<version>/`, `sha256` verification, environment build from lock. | P1 |
| REG-012 | Search: `tool_registry_search` by purpose, language, platform. Displays the contract. | P1 |
| REG-013 | Reuse from another project: materialize into the current project and run there. | P1 |
| REG-014 | Versions: a new one is published through `supersede`. The old one remains for reproducibility. | P1 |
| REG-015 | Obsolescence audit: a periodic task checks language and OS EOL, dependency vulnerabilities, protocol specifications, changed APIs, and test failures. | P1 |
| REG-016 | Rewriting: based on audit results, `revisit` + `task`. Allowed upon obsolescence, OS or language end-of-support, or functional obsolescence (N-11). The contract is preserved or receives a major version. | P1 |
| REG-017 | Input from other sources (external repositories) goes through the supply chain pipeline. | P1 |
| REG-018 | Usage and success counters. Unused entries are archived without deletion. | P2 |

## 7. Domains and integrations

| Domain | Connection | Risk | Core requirements | Priority. |
|---|---|---|---|---|
| Deploy | Coolify MCP, a separate read-only token. Writes require approval. | High: `GetEnvValues`, Deploy | Secrets redaction, narrowly scoped tokens | P2 |
| Reverse engineering | Provider: pyghidra-mcp, re-mcp-ghidra, or REA. Make a practical choice by comparison. | High: the file is hostile. | Container without network, tainted output, runtime configuration | P2 |
| Games | Router + engine. Engine MCP: Unity — official (according to third-party sources, from July 2026 via Unity CLI in `unity mcp` mode, verify during implementation) or open-source alternatives. Godot `--headless`, Blender MCP | Medium | Screenshot proof, run in the editor | P2 |
| Design | OpenPencil MCP/CLI headless. Figma optional | Medium | External binary, export + screenshot | P3 |
| PM, marketing, SEO | Skill packs. Postiz for social networks | Medium: publishing | Publication confirmation | P3 |
| Email, messengers | MCP, pairing, allowlist | High: incoming is untrusted | Sending with confirmation | P2 |
| Calendar, disk, notes | MCP | Medium | Sending with confirmation | P2 |
| Databases | MCP, read-only by default | Medium | Write on approval | P1 |
| Monitoring | MCP | Low | Closes the deployment loop | P2 |
| Finance, legal | Packs | High | No automatic actions | P3 |

**Deliberately excluded from the core:** phone calls, own wallet and payments, screen activity memory, Model Council, Office plugins, x402. All of these are P3 or out of scope: risk or low value for standalone deployment.

## 8. Channels and usability

| ID | Requirement | Priority. |
|---|---|---|
| CAP-080 | CLI client: `run`, `resume`, `status`, `doctor` | P0 |
| CAP-081 | ACP for editors (MCP-012) | P1 |
| CAP-082 | Import memory and settings from other agents via ZAM | P3 |
| CAP-083 | Task templates and saved prompts | P2 |
| CAP-085 | Shared conversation outside a project: general questions and project-specific questions through `@имя`. The agent sees the list of projects, their status, the utility registry, and shared memory (Knowledge), but does not modify project files | P0 |
| CAP-086 | Create a project from a conversation: the agent prepares a draft (name, directory, base, solution in ZeroAIMemory, tasks, node), and the user confirms. A directory outside existing projects is created only after confirmation | P0 |
| CAP-084 | `AGENTS.md` serves as the primary project instructions file. `CLAUDE.md` is read as a fallback. Import instructions after trust is established | P0 |
