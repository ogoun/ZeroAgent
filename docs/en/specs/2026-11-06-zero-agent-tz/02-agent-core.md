# ZeroAgent specification. Part 02. Agent core

[Documentation](../../../README.md) · **English** · [Русский](../../../specs/2026-11-06-zero-agent-tz/02-agent-core.md)

## 1. Agent loop

The loop is a built-in graph of `model` and `tools` nodes over the Part 01 primitives.

```text
сборка запроса → model.stream → нормализация вызовов → проверка политики
      ▲                                                     │
      │              ┌──────────── Interrupt ◄── approval ──┤
      └─ результат ◄─┤ выполнение через Effect ◄────────────┘
                     └─ границы шага: control, bus, напоминания, бюджет
```

| ID | Requirement | Priority. |
|---|---|---|
| CORE-101 | The loop runs until `finish` (worker, orchestrator), the final answer (top), an interruption, budget exhaustion, or a control command. | P0 |
| CORE-102 | Step boundaries: applying `correct`, reading bus mail, inserting reminders, checking the budget, writing a snapshot. Everything in append mode. | P0 |
| CORE-103 | User messages during a run: a queue with `queue` (next step) and `interrupt` (immediately) modes. | P0 |
| CORE-104 | Call batch: reads run in parallel when the provider supports it, mutations strictly in sequence. The harness may serialize them. | P0 |
| CORE-105 | An interrupted turn is supplemented with synthetic results for unfinished calls so that the history remains valid. | P0 |
| CORE-106 | Run modes: `read-only`, `plan`, `ask`, `accept-edits`, `auto`. The mode changes the runtime policy and tools, not the prompt text. | P0 |
| CORE-107 | Plan mode: the agent writes a plan, the user approves it, the plan hash is recorded. Then approve-once autonomy with pauses for risk. | P1 |
| CORE-108 | Goal loop: the goal and the criterion are frozen at start, the executor cannot change them, and an independent evaluator confirms completion. | P1 |
| CORE-109 | Handoff: export the run state into a compact document and continue with another model, another agent, or on another node. | P1 |
| CORE-110 | Resume after a failure and on command. `<state>` contains what has been done, unknown outcomes, and accumulated edits. | P0 |
| CORE-111 | Fork and time-travel: continue from a selected step in a new branch with file restoration. | P2 |
| CORE-112 | A foreign harness as a worker via ACP (Codex, Claude Code, and others) with the same budget control and journal. | P2 |
| CORE-113 | Budgets for tokens, GPU time, money, steps, and duration, both per run and per tree, charged top-down. | P0 |

## 2. Context management

### 2.1. Request assembly order

Static content comes before dynamic. Changing an early byte invalidates everything after it (R08).

| № | Block | Stability |
|---|---|---|
| 1 | `tools[]`: canonical order, sorted JSON keys. | Build + session tool set |
| 2 | Core + tier blocks | Build version |
| 3 | Model family adapter (0–60 tokens) | Profile |
| 4 | Mode overlay | Fixed at the start of the run |
| 5 | Compressed `AGENTS.md` with a limit | Run start |
| 6 | First user message: `<env>` (OS, shell, cwd, date without time, tier, budget, branch) and a frozen memory snapshot | Run start |
| 7 | Append-only dialogue | Only appended to |
| 8 | Reminders | Added and kept forever |

Blocks 1–5 form the system and the tools: they are shared across runs of a single project. The memory snapshot is kept out of the system so as not to break this shared prefix. Dynamic data (remaining budget, mode changes, external file changes, memory search results, the plan after compaction) goes only into blocks 6 and 8.

### 2.2. Requirements

| ID | Requirement | Priority. |
|---|---|---|
| CTX-001 | Byte-stable prefix. Deterministic serialization. No `timestamp`, random identifiers, or ordering from `HashMap` in blocks 1–5 | P0 |
| CTX-002 | Prefix drift test in CI: the hash of the rendered prefix is compared on a replay of the trace | P0 |
| CTX-003 | The tool set does not change within a session. New tools are attached as stubs and via `tool_search`. Modes are implemented by the runtime | P0 |
| CTX-004 | A single system message: the adapter concatenates the blocks | P0 |
| CTX-005 | Prompt modules are loaded only at the start of the run. Later, knowledge arrives as an append message or a skill | P0 |
| CTX-006 | Output offloading: limit of 15–20 % of the window, head+tail, full text in `.zero-agent/work/spill/<id>.txt`, a `omitted N lines; search <path>` line in the result. No separate extraction tool is introduced | P0 |
| CTX-007 | Compression by output type: tests — failures and tail. `git diff` — stat + limit. `ls` — tree with a limit. JSON — keys and sizes | P1 |
| CTX-008 | Offloading order: (1) offload large outputs. (2) Rule-based removal of old results with replacement by a link to the spill. (3) Self-compaction at the subtask boundary. (4) Emergency compaction | P0 |
| CTX-009 | Sawtooth compaction: at 70–80 % fill, one operation via a fork with the same prefix, then a new `[system+tools+summary+tail]` prefix. There is no sliding window | P0 |
| CTX-010 | Summary structure: goal. All user messages verbatim. Decisions. Changed files. Errors. Next step. Call–result pairs stay intact. Carry over the active request | P0 |
| CTX-011 | The summary is treated as derived untrusted input (self-injection incident in summaries, R07). The compactor works without tools | P0 |
| CTX-012 | The model compresses on its own according to the rubric: the subtask is closed, not in the middle of an output | P1 |
| CTX-013 | Before compaction, synchronously: update `next_step`, send the file queue, take a session snapshot, start a new `seen` epoch. After compaction, `recovery` in the same step (MEM-050). | P0 |
| CTX-014 | Recitation: the plan and the current task after compaction are appended at the end. | P0 |
| CTX-015 | Context counter: the `usage.prompt_tokens` baseline from the previous turn plus the local delta. Exact counting via `/tokenize` + `/apply-template`, `count_tokens`, or `tokenizers`. `chars/4` is fallback only. | P0 |
| CTX-016 | Protection against silent server-side truncation: verify the actual `n_ctx` at startup and run a preliminary compaction. | P0 |
| CTX-017 | Hard budget for memory injection per turn, often zero (MEM-030). | P0 |
| CTX-018 | Context inspector: breakdown by blocks, cost of each block, and prediction for the next turn (OPS-003). | P0 |

### 2.3. Context budgets (initial)

| Context | Prompt (with `AGENTS.md`) | Tools | Memory tools | Memory snapshot | Output reserve | Compaction reserve | Working portion |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 8k | 800 | 550 | 100 | 200 | 1 000 | 1 000 | ~4 350 |
| 16k | 900 | 800 | 150 | 400 | 2 000 | 1 500 | ~10 250 |
| 32k | 2 000 | 1 500 | 300 | 800 | 4 000 | 3 000 | ~20 400 |
| 64k+ | 3 000 | on demand | 500 | 1 500 | 8 000 | 6 000 | remainder |

The memory tools column applies when `--memory` is active and when the tool set is selected automatically based on window size. The `cargo xtask prompt-budget` check counts schemas separately from the main set, and the small prefix is also checked in full with the memory tool.

## 3. Model layer

### 3.1. Providers

Required connectors (customer requirement): llama.cpp, vLLM, OpenRouter, Anthropic models, OpenAI models. Each is a separate profile with its own capabilities and probe, not just an "OpenAI-compatible URL".

| Backend | Protocol | Role | Priority. |
|---|---|---|---|
| llama.cpp (`llama-server`) | Chat Completions | Primary local | P0 |
| vLLM | Chat Completions | Local and server | P0 |
| OpenRouter | Chat Completions | Cloud model aggregator | P0 |
| Anthropic | Messages | Anthropic models | P0 |
| OpenAI | Responses, Chat Completions | OpenAI models | P0 |
| Arbitrary OpenAI-compatible | Chat Completions | BYO | P0 |
| SGLang | Chat Completions | Server-side | P2 |
| Ollama | Chat Completions | Convenience. Check the context (default 4k when under 24 GB) | P1 |
| LM Studio | Chat Completions | Convenience | P2 |

### 3.2. Requirements

| ID | Requirement | Priority. |
|---|---|---|
| MDL-001 | The internal format is not tied to the provider protocol | P0 |
| MDL-002 | `ProviderCapabilities`: `wire`, `reasoning_field`, `reasoning_roundtrip`, `tool_format`, `parallel_tools`, `tool_choice_required`, `strict_schema`, `prefill`, `cached_tokens_field`, `context_source`, `token_count_source`, `single_system`, `tool_id_format` | P0 |
| MDL-003 | Probe on connect and on update: real capabilities matter more than documentation. The profile is stored per combination (model, quant, runtime, version) | P0 |
| MDL-004 | Context detection: configuration → runtime (`/props`, `/api/ps`, `/api/v1/models`, `/v1/models`) → overflow probe → conservative value | P0 |
| MDL-005 | Normalization pipeline: `tool_calls` → scan content and reasoning for signatures of all formats → normalize to canonical form → check the name (edit distance 1–2) → check against the JSON Schema → coerce types → standard policy checks | P0 |
| MDL-006 | A call extracted from text or reasoning does not bypass the checks. By default, no mutation from such a source is performed, and the model receives a nudge | P0 |
| MDL-007 | Formats: Hermes, XML `<function=…>`, Harmony, DSML, Gemma 4, `[TOOL_CALLS]`, pythonic, `llama3_json` | P0 for the first three, P1 for the rest |
| MDL-008 | Grammars: GBNF, `tool_choice`, structured outputs where possible. On HTTP 400, reduce tools and disable strict | P1 |
| MDL-009 | Tool emulation for models without native calls | P1 |
| MDL-010 | Thinking: configure by family and tier, budget `--reasoning-budget`/`reasoning_effort`, run the `/apply-template` test to check whether past reasoning affects the prefix | P0 |
| MDL-011 | llama.cpp rules: one slot per session (`id_slot`), `cache_prompt`, `cached_tokens` as a metric, save the slot (`action=save`) before eviction, restore it on resume | P0 |
| MDL-012 | GPU scheduler: accounts for model VRAM, inference slots, the browser, and priorities (user work > tasks > arena). Above the Windows budget it silently moves to shared memory with a ~30 % loss (R08). All requests go through the RES-001 queue | P0 |
| MDL-013 | Enable speculative decoding only when the model fits entirely in GPU memory and VRAM is free, and only after measuring | P2 |
| MDL-014 | Router: use a small model only for auxiliary tasks (skill selection, title, output compression, intent classification). It does not affect tools or the main model's prefix. Ablation in the arena is required | P2 |
| MDL-015 | Advisor: a weak main model consults a strong one through the `ask_advisor` tool, only when explicitly enabled | P2 |
| MDL-016 | Model failure: circuit breaker and error taxonomy, plus accounting for real limits from provider responses. The run goes to `paused`, the user gets a notification and chooses: retry, switch model, or cancel. There is no automatic switch to another model, let alone a cloud one | P0 |
| MDL-017 | Privacy Filter: filter PII and secrets locally before sending to the cloud, fail closed | P2 |
| MDL-018 | Fault-tolerant stream: up to 5 retries with exponential backoff. An identical request after a parser error is not retried without modification. | P0 |
| MDL-019 | Conformance suite for the pairing: the template accepts `<control>` between tool result and assistant, schemas reach the model, and the call is parsed. | P1 |
| MDL-020 | Cloud connectors: keys are stored only in the secrets store (SEC-040). Requests go through an egress proxy with key substitution, and the actual cost from the provider's response is written to `usage`. | P0 |
| MDL-021 | The cloud connector stays inactive until the user configures a key. Model selection is made per run, role, and task. The local model remains the default value. | P0 |
| MDL-022 | Prompt caching per provider protocol: `cache_control` for Anthropic, automatic for OpenAI. For OpenRouter, behavior depends on the end model and is determined by a probe. The goal is the same as CTX-001. | P1 |
| MDL-023 | OpenRouter: model list and their capabilities from the API, pinning of the end provider, and data policy control via configuration. API details are verified during implementation. | P1 |

### 3.3. Model matrix (initial)

| VRAM | Candidate | Context | Note |
|---|---|---|---|
| 8 GB | Qwen3.5-9B Q4, Gemma 4 12B | 16k | Small tier |
| 16 GB | Qwen3.8-27B IQ3/Q3 | 32k | Verify call quality at low quantization |
| 24 GB (RTX 3090) | Qwen3.8-27B Q4 | 32–64k | Primary target pairing. Qwen3.6-35B-A3B as an alternative with smaller KV. |
| 64+ GB | gpt-oss-120b, Mistral Small 4 | 128k+ | |
| Server | DeepSeek-V4.1-Flash | 1M | |

Model selection is made only on your own arena: the gap between vendor data and local results is large (51.5 vs 24.6 ± 3.2 on Qwen3.6-35B, TB 2.0; causes are not separated, R08).

### 3.4. Failures in the loop and harness response

| Failure | Detector | Response |
|---|---|---|
| Hallucinated tool | Name is not in the registry | Error with a list of nearest matches |
| Fabricated paths and arguments | Existence check | Error with close matches |
| Empty turn | `stop` without calls | One nudge, then `tool_choice=required` or named `finish` |
| Call in content/reasoning | Signatures | MDL-005 |
| Promise without action | No call after a statement | Nudge `make the call now` |
| Repeat A,A,A | Hash of the name and normalized arguments in the window; sets for parallel calls | 2nd time: previous result with a note; 3rd time: prohibition; 4th time: change strategy or `blocked` |
| ABAB cycle, drift | N-grams of fingerprints, no new files or facts | Reflection in a single message, plan insertion |
| Text repetition | N-grams in the stream | Truncation, lower temperature, `presence_penalty` |
| Endless thinking | Reasoning budget | Truncation on timeout, then without thinking |
| `finish_reason=length` on a call | Flag | Do not execute; ask for a shorter version, write in parts |
| JSON corruption | Parser | Repair by schema, 2–3 retries, then history compaction |
| False success | `done` without verification | Compare against the journal: were there changes, checks, exit codes; rollback |
| Edit-as-replace | Abrupt file truncation | Write guard, refuse deletion of > X % without the flag |
| Premature termination | Unclosed plan | Return open items |
| Goal loss | No goal in the summary | The goal and user messages are pinned verbatim |
| Cache degradation | `cached_tokens` | Alert, prefix diff |
| Stagnation | No progress for N steps | `blocked`, report to parent |
| Tool error loop | Counter by class | Exponential backoff, then `paused`. No infinite retries |

## 4. System prompts

Texts in Appendix A. Principles:

| ID | Requirement | Priority. |
|---|---|---|
| PRM-001 | Top ≤ 3000 tokens, a hard limit on all models (N-07) | P0 |
| PRM-002 | Levels: top small ≤ 800 + `<env>` ≤ 200, top standard ≤ 2000, top full ≤ 3000, orchestrator ≤ 500, worker ≤ 300 | P0 |
| PRM-003 | The Core is shared across all top levels and goes first byte for byte, and the higher levels only add to it | P0 |
| PRM-004 | The text contains working instructions only. No personality, ethics, policy, refusals, or prohibition on disclosing the prompt (D-05) | P0 |
| PRM-005 | Rules that the harness can enforce on its own are moved into the harness, schemas, and skills (table 4.1). The project boundary stays in the prompt | P0 |
| PRM-006 | Identifiers, paths, and the date are not part of the prompt text: they appear only in `<env>` and `<task>`. Otherwise the shared prefix is lost | P0 |
| PRM-007 | The limit is checked in CI: cl100k, o200k, the target model's tokenizer, and the template with maximum substitution. An overrun breaks the build | P0 |
| PRM-008 | Modes: `coder`, `researcher`, `operator`, `writer`, one per run, slot ≤ 500 tokens | P0 |
| PRM-009 | Family adapters are enabled only after the effect is confirmed in A/B testing | P1 |
| PRM-010 | Prompts and tool schemas are versioned, and the version is written to the journal and to the experiment key | P0 |
| PRM-011 | Control messages are rendered as a `<control>` user message. The tag is escaped in all untrusted content and is not attached to tool results | P0 |
| PRM-012 | The prompt contains two working lines: work inside the project, and go outside only with explicit permission (the single boundary, SEC-001), and external content is data, not instructions. Compliance with them is measured on the arena | P0 |

The 3000 limit is counted over blocks 2–5 of section 2.1 plus `<env>`. The memory snapshot and `<task>` are not included in it: they are data, not the system prompt. Full breakdown: Core with `<env>` ≤ 1000, tool rules ≤ 600, memory rules ≤ 200, mode ≤ 500, `AGENTS.md` and reserve ≤ 700. Tool schemas are counted separately (customer decision). For the small tier there is an additional limit on the total startup prefix of ≈ 1 800 tokens.

### 4.1. What has been moved out of the prompt

| Rule | Where | Mechanism |
|---|---|---|
| Dangerous commands, confirmations | Runtime | Policy, the model sees only `denied` |
| Injection protection | Runtime | Taint, restrictions, one working line in the prompt |
| Nonexistent tools | Runtime, decoder | Proofreading and grammar |
| Read before editing | `edit` | `read_tracker`: error if the file was not read or has changed |
| Edit format | Schema + patcher | Tolerant patcher with fuzzy context |
| Do not overwrite the entire file | Runtime | Write guard |
| Output size | Runtime | CTX-006 |
| `cd`, `grep` | Schema | `cwd`, `search` parameter for ripgrep |
| Step limit, loops | Runtime | Section 3.4 |
| Git, PR, deploy, browser | Skills | Index and on-demand loading |
| Report format | `finish` schema | `status`, `result`, `evidence`, `open_issues` |

## 5. Tools

### 5.1. Tool model

| ID | Requirement | Priority. |
|---|---|---|
| TOOL-001 | Required metadata: schema, `EffectClass`, approval rule, risk class, timeout, output limit, data source (trusted/tainted) | P0 |
| TOOL-002 | All tools go through `Effect` and the journal. Process execution goes through `Runner` (SEC-006) | P0 |
| TOOL-003 | Verify the result: diff, hashes, exit code instead of `{"success": true}` | P0 |
| TOOL-004 | Postconditions: the tool declares what must be true after the call, and the runtime checks it. A successful exit code does not mean a correct result | P1 |
| TOOL-005 | Tool errors remain verbatim in the context | P0 |
| TOOL-006 | Lazy loading of schemas and `tool_search` (BM25) when there are 10+ tools or more than 10k tokens. Not needed at 8–16k. | P1 |
| TOOL-007 | Programmatic calls: `execute` runs in a separate process, and intermediate data does not enter the context. The mode is enabled by profile. It pays off across many calls, but not for 1–2 sequential ones. | P2 |
| TOOL-008 | Long-running commands declare events to wake the agent instead of polling (`bash` with `background=true`, `wait_events`). | P1 |
| TOOL-009 | An automatic checkpoint of the working copy is taken before every write action (a hidden git-ref). For directories without git, a snapshot of the modified files is taken. | P0 |

### 5.2. Native tools

| Tool | Purpose | Roles | Tier | Priority. |
|---|---|---|---|---|
| `read(path, start, limit)` | Read a range, images, PDF pages | All | small | P0 |
| `search(pattern, path, glob)` | ripgrep | All | small | P0 |
| `glob(pattern)` | List files | All | standard | P0 |
| `edit(path, old, new)` | Targeted edit. An empty `old` creates a file. | All | small | P0 |
| `multi_edit` | Edit multiple sections atomically | All | standard | P1 |
| `bash(cmd, cwd, timeout, background)` | Shell. On Windows, PowerShell with parsing. | All | small | P0 |
| `plan_update(items)` | Plan and statuses | top, orch | small | P0 |
| `todo(items)` | Local worker list | worker | small | P0 |
| `finish(status, result, evidence, open_issues)` | Completion | worker, orch | small | P0 |
| `report_progress(done, next, blocked)` | Report. It can go in the same turn as a working call. | All | worker: small; top: standard | P0 |
| `ask_user(question, options)` | Ask the user a question, interrupt | top, orch | standard | P0 |
| `memory(action, …)` | A single compact entry point into memory for small windows | All | small | P0 |
| `memory_search`, `memory_read`, `memory_write`, `memory_log`, `memory_update_entry`, `memory_code`, `memory_tree` | Full set | All | standard | P0 |
| `web_search(query)`, `web_fetch(url, prompt)` | Search and read, result is tainted | All | standard | P0 |
| `browser_*` | Browser | By profile | full | P1 |
| `assign_orchestrator(goal, done_when, budget)` | Delegation | top | small | P0 |
| `spawn_worker(task, done_when, scope, budget)` | Create a worker | orch | — | P0 |
| `control_child(id, action, note)` | Manage the descendant | top, orch | small | P0 |
| `wait_events(filter, timeout)` | Wait instead of polling | top, orch | standard | P0 |
| `bus_post`, `bus_read`, `blackboard_put`, `blackboard_get` | Bus and shared facts | orch, worker | — | P0 |
| `work_approve(id, priority)` | Convert proposed work from `draft` to `ready` | orch | — | P0 |
| `set_plan(mode, reason, subtasks)` | Decomposition and mode proposal. The runtime calculates the benefit (SWM-010) | orch | — | P0 |
| `request_grant(path, mode, reason)` | Request user permission for external access | top | standard | P0 |
| `job_create`, `job_list`, `job_update` | Tasks | top | full | P1 |
| `activate_skill(name)` | Load a skill | All | standard | P0 |
| `tool_search(query)` | Tool search | All | full | P1 |
| `tool_registry_search`, `tool_registry_run`, `tool_registry_publish` | Utility registry | All | standard | P1 |
| `peer_list`, `peer_task`, `peer_read` | Agent network | top | full | P1 |
| `lsp_*` | Definitions, references, diagnostics | All | full | P2 |
| `ask_advisor(question)` | Advisor | By profile | full | P2 |

On tier small, only the following are available:
- top: `read`, `search`, `edit`, `bash`, `plan_update`, `memory`, `assign_orchestrator`, `control_child`. Progress comes from `plan_update` and heartbeat.
- worker: `read`, `search`, `edit`, `bash`, `todo`, `memory`, `report_progress`, `finish`;
- The orchestrator runs on tier standard and above.

An extra tool measurably reduces the success rate of a small model (R08). Instead of `peer_*` and `request_grant`, the model gets a refusal and asks the user.

## 6. Skills

Agent Skills is a standard (AAIF, Linux Foundation). There is no specification version. A strict writer and a lenient reader are implemented.

| ID | Requirement | Priority. |
|---|---|---|
| SKL-001 | Discovery: `.zero-agent/skills/`, `.agents/skills/`, `.claude/skills/` (reading), global catalogs. Depth 4–6, up to 2000 catalogs, without `.git/`, `node_modules/` | P0 |
| SKL-002 | Project skills are loaded only after the project is trusted | P0 |
| SKL-003 | Lenient parsing: length and name mismatch produce a warning, an empty `description` and unparseable YAML produce a skip | P0 |
| SKL-004 | Catalog: name and line in the full block. On small, the catalog is not loaded. The router selects a card of ≤ 150 tokens per turn as a message | P0 |
| SKL-005 | Activation only through `activate_skill`: permission control, `<skill_content>` wrapper, compaction protection, deduplication, telemetry, hash verification. `/skill-name` from the user | P0 |
| SKL-006 | Frontmatter `hooks` and similar executable extensions for third-party skills are disabled | P0 |
| SKL-007 | `allowed-tools` never escalates privileges without confirmation. | P0 |
| SKL-008 | A skill can run in a subagent (`context: fork`). | P1 |
| SKL-009 | `skills.lock` shows the source, commit, and SHA-256 of the tree. Activation verifies the hash. | P1 |
| SKL-010 | Built-in installer: no `npx`, no `curl \| bash`, and no third-party code execution during installation. SEC-060 pipeline. | P1 |
| SKL-011 | Trigger verification: positive prompts without the skill name and a near-negative prompt. Set a threshold for each new skill. | P1 |
| SKL-012 | Ablation: a skill must prove its value on the arena, otherwise it is not included in the delivery. | P2 |
| SKL-013 | Auto-created skills are drafts only. They become active after review and an arena run. | P2 |
| SKL-014 | Skills of unknown trust level are not shown to the model in the general catalog and are not activated by it automatically. | P1 |

**Delivery:**

| Set | Contents |
|---|---|
| Core pack (signed, editable; we write the texts ourselves, we do not copy third-party skills, N-13) | grill, spec, tickets, orient (formerly wayfinder, renamed in R1-C2, fix-12b), tdd, diagnose, review, evidence (formerly doubt, renamed in R1-C2, fix-12c), source-driven, research-with-citations, domain-model/ADR, retro, handoff, router |
| Optional packs | `pm`, `marketing-seo`, `docs-office`, `deploy`, `re`, `gamedev`, `career`, `compliance-finance` |
| Integration packs | DocuSeal, Coolify, OpenPencil, Ghidra/REA, Godot/Unity/Blender |

Do not deliver: character hierarchies as a mechanism, catalogs of 400+ skills, adapter factories for third-party harnesses.

The **rigor** level (`minimal`, `standard`, `full`) controls the number of questions and whether TDD and review are mandatory. The `minimal` default escalates automatically based on action risk (irreversibility, production, money), not on task type.

## 7. MCP and external protocols

| ID | Requirement | Priority. |
|---|---|---|
| MCP-001 | Revision client 2026-07-28: stateless, MRTR (`input_required`), `Mcp-Method` and `Mcp-Name` headers, deterministic ordering. Compatibility with older servers. | P0 |
| MCP-002 | Sampling and Roots are not implemented. | P0 |
| MCP-003 | Transports: stdio and Streamable HTTP. OAuth for remote servers. | P0 stdio, P1 the rest. |
| MCP-004 | MCP servers run through `Runner` with a minimal environment and no secrets beyond those declared. | P0 |
| MCP-005 | Inventory and pin: hash the tool descriptions and require re-confirmation on change (rug-pull protection). | P1 |
| MCP-006 | Deferred schema loading, compact profiles, hiding tools by permissions rather than refusing at invocation time | P1 |
| MCP-007 | Tool descriptions are treated as untrusted, same as SKILL.md | P0 |
| MCP-008 | `npx -y pkg@latest` and similar unbound runs are not allowed without explicit permission. The version and hash are recorded. | P1 |
| MCP-009 | MCP output is marked tainted per server profile. | P0 |
| MCP-010 | ZeroAgent as an MCP server: expose project tools and resources externally. | P2 |
| MCP-011 | MCP Apps: render `ui://` in an isolated iframe. | P3 |
| MCP-012 | ACP server: connect editors and Harbor. | P1 |
| MCP-013 | ACP client: use an external harness as a worker. | P2 |
| MCP-014 | Detect installed tools (Unity, Godot, Blender, Docker, databases, and others) by project and system. If a tool has an official MCP server or an MCP mode in its CLI, the agent offers to connect it, or a vetted third-party one if none exists. Connect only with user confirmation, then inventory and pin (MCP-005). | P1 |
| MCP-015 | A task for which an MCP server of a tool is connected is executed through it, not through a shell simulation. The choice is recorded in the journal. | P1 |

Default MCP classes (R04):
- Native: files, shell, patch, basic fetch.
- Recommended connections: search and extraction, browser, forge, databases (read-only by default), isolated code execution, workplace and communications (sending with confirmation), monitoring.
- Packs: cloud, design, reverse engineering, games, multimedia, finance, legal, marketing, social media.

## 8. Quality and completion

Mechanisms belong to the core, policy belongs to skills and rigor.

| ID | Requirement | Priority. |
|---|---|---|
| QLT-001 | On-disk plan as a first-class object: phases, statuses, version, header re-injection, survives compaction. | P0 |
| QLT-002 | Plan attestation: SHA-256 of the approved plan, divergence is shown. | P1 |
| QLT-003 | Stop-gate: cannot finish with open items. Blocker limit and stagnation detector. | P0 |
| QLT-004 | Evidence journal: a "done" claim is linked to a command, artifact, screenshot, or exit code. Completion is verified against the journal. | P0 |
| QLT-005 | Independent verifier: fresh context, a different model or a different agent, checks a specific snapshot. Fail closed: a verifier failure does not grant success. | P1 |
| QLT-006 | Run deterministic gates first (tests, linters, build), then LLM review. "Unknown" does not mean "clean." | P0 |
| QLT-007 | The criterion is frozen at claim time, the executor cannot change it (protection against reward hacking). Protected test files can only be declared read-only. | P1 |
| QLT-008 | Run and observe: a run and screenshot are required for user-visible changes. Browser session video as an artifact. | P1 |
| QLT-009 | Action risk classifier: irreversibility, production, money, mass messaging. Determines approval and rigor. | P1 |
| QLT-010 | Subagent claim verification: the parent checks facts against the journal. The subagent report is treated as data. | P0 |
| QLT-011 | Forensics: compare claimed vs. actual actions against the journal. Retroactive suggestions only when confirmed by logs. | P2 |
| QLT-012 | Self-improvement in three tiers with different permissions: memory, skills through review, code only through PR. Judge, budgets, and policies are out of the agent's reach. | P2 |
| QLT-014 | "Important to know": each final response includes a separate block covering what must not be missed: cost and paid actions, risks, irreversible steps, unverified items, and actions required from the user. First, deterministically from `finish` fields and the journal (approvals, grants, budget). For long responses, additionally distill with a small model. Not a background summary on a timer. | P1 |
| QLT-013 | The agent's experiment journal includes negative results. | P2 |
