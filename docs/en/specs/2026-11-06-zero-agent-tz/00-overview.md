# ZeroAgent specification. Part 00. Overview, goals, scope, solutions

[Documentation](../../../README.md) · **English** · [Русский](../../../specs/2026-11-06-zero-agent-tz/00-overview.md)

| Field | Value |
|---|---|
| Version | 0.3 (key solutions approved, verified by the implementer, memory contract reconciled with the code) |
| Date | 2026-11-06 |
| Status | Ready to draft the implementation plan |
| Source requirements | `ZeroAgentTask.txt`, notes N-01…N-22 (`docs/research/2026-11-06-landscape/00-customer-notes.md`) |
| Research | `docs/research/2026-11-06-landscape/` (references of the form R01…R10) |

## 1. How to read the specification

| Part | Contents |
|---|---|
| 00 | Goals, scope, scenarios, solutions |
| 01 | Architecture, processes, crates, data, protocols, operations |
| 02 | Agent core: loop, context, models, prompts, tools, skills, MCP, quality |
| 03 | Hierarchy, swarm, bus, progress and control |
| 04 | Contract with ZeroAIMemory |
| 05 | Security and threat model |
| 06 | zero-agent-relay |
| 07 | Web UI |
| 08 | Application capabilities: research, browser, documents, tasks, utility registry, domains |
| 09 | Benchmark arena |
| 10 | Phases, acceptance, risks, requirements traceability |
| A | Appendix: system prompt drafts |

**Requirement identifiers:** `AAA-NNN`, where `AAA` denotes the area: `ARC`, `CORE`, `CTX`, `MDL`, `PRM`, `TOOL`, `SKL`, `MCP`, `QLT`, `SWM`, `MEM`, `SEC`, `RLY`, `UI`, `CAP`, `SCH`, `REG`, `ARN`, `OPS`.

**Priorities:**
- **P0:** mandatory feature.
- **P1:** notable advantage.
- **P2:** capability extension.
- **P3:** optional, on request.

Priority indicates importance, and the implementation stage is defined by the table in section 1 of part 10. For example, P0 of part 03 is implemented in R2.

Verbs: "must" means mandatory. "Should" means mandatory unless a documented reason exists. "May" is at the implementer's discretion.

**Evidence base.** Numbers from research are taken from notes R01…R10, where they are accompanied by references. A significant portion of the figures comes from secondary sources or author self-reports. Numerical configuration values in this specification are starting hypotheses that are refined on the arena unless explicitly stated otherwise.

## 2. Purpose

**ZeroAgent** is a self-hosted universal agent written in Rust with a focus on local models. It ranges from internet search and large-scale research to building major projects, is managed from a web application, runs periodic tasks, orchestrates swarms of subagents, natively uses ZeroAIMemory long-term memory, and communicates with other agents through **zero-agent-relay**.

**Why this is needed.** Analysis of 60+ projects and 12 closed products revealed an open niche. No project examined combines Rust, a web interface, native long-term memory, and a proprietary relay without a vendor cloud (R02, R05). Meanwhile, all closed products suffer from unpredictable costs and self-reported completion, and a local self-hosted agent can address both problems architecturally.

**Differentiators:**

| # | Distinction | How it is ensured |
|---|---|---|
| 1 | Memory as infrastructure, not as a plugin | Contract of part 04, explicit sessions, managed compaction, entry provenance verification |
| 2 | Context economics for local models with an 8–64k window | Byte-stable prefix, output offloading, prompt budget levels, call normalization |
| 4 | Managed swarm with benefit calculation before the run | Deterministic solver, pause/cancel/correction at any level |
| 5 | Proprietary agent network without a vendor cloud | Relay with token and TLS, access to other nodes' projects from the agent page |
| 6 | Built-in research arena | Journal as a trace, replay, pairwise comparisons, gates |
| 3 | Provable completion | Evidence journal, independent verifier, criterion frozen at startup |

## 3. Goals, non-goals, anti-goals

### 3.1. Goals

| ID | Purpose | Measure of success |
|---|---|---|
| G1 | Generality | A single agent handles tasks across the following classes: search, research with a report, code, terminal operations, browser, documents, scheduling. |
| G2 | First class for local models | Full cycle on Qwen3.8-27B (or an equivalent) on an RTX 3090 24 GB with a 32–64k context. |
| G3 | Efficiency regardless of task | Cost-per-success metrics no worse than the reference stack on the arena. No background LLM calls without clear benefit. |
| G4 | Maximum use of ZeroAIMemory | All nine lifecycle stages are covered natively. The contribution of memory is measured using the M0–M5 scheme. |
| G5 | Working within the project | The agent operates inside the project directory and reaches outside only with explicit permission. The rule is in the prompt. Exits are visible in the journal. The violation rate is measured. |
| G6 | Autonomy on long tasks | Runs for hours, surviving process failures and machine restarts. |
| G7 | Agent network | Other agents and their projects are accessible from any agent page within the project access settings. |
| G8 | Fast research cycle | A single command yields a verdict on a change with a confidence interval. |

### 3.2. Non-goals

- Multi-user SaaS, billing, organizational roles.
- A custom ML model with training and inference inside the binary (working with external runtimes).
- Implementation of search, indexing, and knowledge storage: this is the responsibility of ZeroAIMemory.
- A visual graph builder and DSL in the core.
- Compatibility with the AutoGen, LangGraph, and similar framework APIs.
- Copying user browser sessions and bypassing anti-bot systems (R04).
- Automatic mutation of skills and the core without verification (R04, R07).
- macOS in the initial releases. The architecture does not prohibit this.

### 3.3. Anti-goals (failure, even if it formally works)

- The agent claims success without verifiable evidence.
- The swarm consumes more resources than a single thread, and nobody knows about it.
- A nightly run spends resources on endless error retries (incidents at $4 700 and $6 531, R07).
- Memory silently replaces a fact with an entry from an untrusted source.
- A runtime edit breaks the prefix cache, and every turn of the local model triggers a full recalculation.
- The core grows like the Hermes and OpenClaw queues, and a single developer cannot maintain it.

## 4. Users and scenarios

**Primary user:** a single owner, a professional developer and researcher, a Windows 11 workstation, several machines. All agents on the network belong to the owner. Multi-user collaboration is not required.

| ID | Scenarios | Key parts |
|---|---|---|
| S1 | A quick question with internet search and links | 02, 08 |
| S2 | A large research task: hundreds of sources, a report, claim verification | 03, 08 |
| S3 | A new project from scratch: specification, plan, code, tests, deployment | 02, 03, 08 |
| S4 | Editing existing code with project memory taken into account | 02, 04 |
| S5 | A daily task: "study what is new on topic X, compare solutions, send a report" | 08 |
| S6 | A swarm: read 200 articles, create a work plan, queue tasks | 03 |
| S7 | Connect from agent A's page to a project on agent B and work there | 06, 07 |
| S8 | Create a utility, save it to the shared section, and reuse it in another project | 08, 04 |
| S9 | Pause an agent, adjust its course, and resume without losing work | 03, 07 |
| S10 | Return to work after a week: "continue", without retelling the context | 04 |
| S11 | Verify the hypothesis that the agent improves on the arena and make a decision. | 09 |
| S12 | Reverse-engineer your own binary, game, design, documents. | 08 |

## 5. Architectural decisions made

The client’s decisions are marked **[C]** and the specification author’s decisions **[A]**. Decisions marked [A] are open to discussion during review.

| ID | Decision | Rationale |
|---|---|---|
| D-01 [C] | Rust language, SQLite for persistence. | Assignment. |
| D-02 [C] | Two products: ZeroAgent and `zero-agent-relay`, working through the agent web page. | Assignment. |
| D-03 [C] | Hierarchy: main agent → orchestrators → swarm or single stream. | N-08 |
| D-04 [C] | System prompt of the top-level agent ≤ 3000 tokens, tool descriptions counted separately. A subagent receives a minimal digest plus the task. | N-07 |
| D-05 [C] | Include only what is relevant to the work in the prompt. | Assignment. |
| D-06 [C] | Tools in Python in separate environments, resource-intensive and multithreaded work in Rust. | Assignment, N-09, N-10. |
| D-07 [C] | Utilities are stored in ZeroAIMemory in a shared section alongside the contract and language version. | N-11 |
| D-29 [C] | All levels access models through a single queue, node resources are monitored, and requesters wait when resources are insufficient. The entire plan is revised when changes occur. | N-17…N-22 |
| D-24 [C] | Connectors to llama.cpp, vLLM, OpenRouter, and Anthropic and OpenAI models. On a local model failure, pause and notify. Cloud only at the user's choice. | N-12 |
| D-28 [C] | Minimal dependencies. Rust and npm libraries are allowed. Code from other agents and their repositories does not enter our repository. We study ideas and write the implementation ourselves. | N-13 |
| D-08 [A] | Effects journal on SQLite as the single source of truth. The UI, traces, resume, and arena are projections of it. | R03, R02 |
| D-09 [A] | Daemon with thin clients. The web UI, CLI, and relay read a single event stream. | R02 |
| D-10 [A] | Budgets, journal, confirmations, and untrusted content labels live in the runtime. The project boundary lives in the prompt (D-11). | R07, R08 |
| D-11 [C] | There is no OS isolation at the initial stages. The project boundary is a system prompt rule. The extension point is preserved, with hardening after project validation. | N-15, accepted risk in part 05. |
| D-12 [A] | The control plane is separated from the bus. Pause and cancel are executed by the runtime without model involvement. | R09 §7 |
| D-13 [C] | ZeroAIMemory is a separate project on a permanently running server, with one memory for all agents. The agent only uses it over HTTP. When unavailable, it warns and accumulates entries in the agent's SQLite. | N-16 |
| D-14 [C] | The bus, queues, and swarm working board live in ZeroAgent. ZeroAIMemory carries over what must outlive the swarm. | R01 |
| D-15 [C] | Relay: one shared token and TLS, works on the internet as well. Hardening is deferred until project validation, transport behind a trace. | N-14 |
| D-16 [A] | The arena is based on Harbor in WSL2 plus a custom statistics and registry layer. | R06 |
| D-17 [A] | Writes are single-threaded by default; parallel writes only for non-overlapping regions | R07 |
| D-18 [A] | Mechanisms in the core, methodologies in editable skills, domains in packs | R04 |
| D-19 [A] | Prompts in English, responses to the user in the user's language | Measurement: the Russian version costs 36–91 % more tokens, R09 §7 |
| D-20 [A] | UI on Svelte 5 + Vite, consistent with ZeroAIMemory | R09 |
| D-21 [A] | Native files, shell, search, patch; everything else through MCP or packs | R04 |
| D-22 [A] | Internal event type is custom; external adapters are AG-UI, ACP, A2A, ATIF | R03 |
| D-23 [A] | Small core: size ratchet in CI, functions moved out into capability and packs | R02 |
| D-25 [A] | Autonomous mode: a task receives its mandate at creation; anything outside the mandate is deferred to the inbox while work continues | Specification check: otherwise overnight tasks stall |
| D-26 [A] | Web access goes through a separate network gateway daemon; this is the single point for journaling and rate limits | Specification check: research requires domains that are not known in advance |
| D-27 [A] | Swarm solver: the model proposes a decomposition, the runtime evaluates the benefit and can refuse | Without decomposition there are no inputs to the formula, but the model should not write its own forecast |

## 6. Feature catalog

Consolidated list of all functionality. Details are in the referenced sections.

| Group | Features | Part |
|---|---|---|
| **Agent loop** | Model–tool loop, plan/auto modes, message queue, steering, goal loop with a judge, handoff, resume, fork, time-travel | 02 |
| **Context** | Stable prefix, output offloading, rule-based eviction, self-compaction, intent protection, inspector for sent bytes, budgets | 02 |
| **Models** | Required connectors for llama.cpp, vLLM, OpenRouter, Anthropic, OpenAI. Also SGLang, Ollama, LM Studio. Profiles and capability probing. Normalization and repair of calls. Grammars. Router. Failover. Advisor | 02 |
| **Tools** | read, search, edit, write, bash, PowerShell, todo, plan, finish, ask, memory, web, browser, jobs, grant request, progress report. Deferred schemas. Programmatic calls | 02 |
| **Skills** | Agent Skills, catalog, activation, core pack, domain packs, lock, trigger check | 02 |
| **MCP** | Revision client 2026-07-28, gateway, description ping, permission-based hiding. Agent tool export. ACP server | 02 |
| **Quality** | Plan on disk, stop-gate, evidence journal, independent verifier, rigor levels, file checkpoints, loop detector | 02 |
| **Hierarchy and swarm** | Lead agent, orchestrators, single/swarm solver, workers, bus, work queue with leases, blackboard, worktree, merge queue, tree budget | 03 |
| **Queue and resources** | Unified queue to models, pools of local and cloud models, control of CPU, GPU, RAM, VRAM, and disks, requester pause, use of hardware on other nodes | 03 |
| **Progress and control** | Reports, heartbeat, pause, resume, cancel, correct, cascade, dead-man, inbox | 03 |
| **Memory** | The full ZeroAIMemory lifecycle, write gateway, offline queue, entry taxonomy, import, consolidation, poisoning protection | 04 |
| **Security** | Project boundary rules and journal, secrets, project trust, permission modes, taint, supply chain, audit | 05 |
| **Networking** | Relay, presence, streams, UI proxying, files, terminals, remote delegation, handoff, arena workers | 06 |
| **Web UI** | Chat, agent tree, plan, diff, files, terminal, live browser, artifacts, inbox, context inspector, settings, peers, arena | 07 |
| **Research** | Web search, deep research, claim verification, citations, topic monitor | 08 |
| **Browser and computer** | Playwright MCP, CDP, accessibility snapshot, screencast, desktop control | 08 |
| **Documents** | DOCX, PDF, XLSX, PPTX, slides, sites, artifacts, signing via DocuSeal | 08 |
| **Tasks** | Cron, one-time, events, webhooks, file watchers, prospective intents, catch-up, notification channels | 08 |
| **Utility registry** | Python in uv, Rust utilities, contract, versions, search, reuse, staleness audit | 08 |
| **Domains** | Deployment, reverse engineering, games, design, PM, SEO, email and messengers | 08 |
| **Arena** | Run registry, pairwise comparisons, SPRT, replay, memory factors, gates, leaderboard, self-improvement | 09 |
| **Operations** | Service, doctor, migrations, updates, backup, logs, metrics, OTLP | 01 |

## 7. Glossary

| Term | Value |
|---|---|
| Agent (node) | A running ZeroAgent (`bfg`) instance on a machine |
| Run | A single executing agent loop: top agent, orchestrator, or worker |
| Run tree | The top run and all its descendants |
| Top agent | Run with direct dialogue with the user (`role=top`) |
| Orchestrator | Run that owns the goal and selects one stream or a swarm |
| Worker | Run with a single bounded task |
| Journal | Append-only table of run events and effects |
| Effect | Any nondeterministic action: model call, tool, time, network |
| Control plane | Command channel to the runtime: pause, resume, cancel, correct |
| Bus | Channel of working messages and queue items between runs |
| Work item | Unit of work in the queue with a lease |
| Blackboard | Shared facts and contracts of the current swarm |
| Project | A directory on disk registered in the agent |
| Solution | A project from the ZeroAIMemory point of view, identified by GUID |
| Grant | Explicit permission for access outside the project |
| Spill | Offload large tool output to disk with a reference in the context |
| Tainted | Data label from an untrusted source |
| Pack | Set of skills and integrations |
| ZAM | ZeroAIMemory |

## 8. Key environment constraints

Verified on the workstation on 2026-11-06:

| Parameter | Value | Consequence |
|---|---|---|
| OS | Windows 11 Pro for Workstations, build 26300.9711 | Also suitable for future MXC isolation (minimum 26300.9550) |
| CPU, RAM | Ryzen 9 5900X, 128 GB | Sufficient for parallel processes and ZAM CPU mode |
| GPU | RTX 3090, 24 GB | Qwen3.8-27B Q4 (16.5–17.6 GB + KV ~4.45 GB at 64k) fits with little headroom |
| WSL | Distributions are not installed | Installation required for the arena (ARN-002) |
| Rust | `cargo` and `rustc` not found in PATH, `~/.cargo/bin` is empty | Toolchain installation required. ZAM uses `1.99.1` |
| Docker | Not found in PATH | Required inside WSL2 for Harbor |
| uv | 0.9.22 | Present, the Python environment requirement is satisfiable |
| Ollama | Directory is in PATH, command not found | The default backend is llama.cpp |
| ZAM | A separate server. The `m6-token-economy`, `0.0.10-m5.7`, M6 branches account for roughly 30 % | The part 04 contract has a compatibility mode |

## 9. Default decisions

The client agreed to the key decisions on 2026-11-06. Section 5 marks them with [C]. The client may revise the remaining defaults at any time.

| Topic | Default decision | What changes with a different answer |
|---|---|---|
| Messengers (Telegram, Slack, email) | Priority P2 | An early priority adds work on trusting inbound messages |
| Access from a phone | Responsive UI, sign-in via VPN | Relay forwarding (RLY-045) |
| macOS | Not supported | An additional build and test platform |
| Timelines and assignees | Phases without calendar estimates | The implementation plan will account for resources once they are named |
| License | MIT, AGPL is not embedded | The set of permitted libraries |
| The machine fleet | Windows and Linux x64 | Services and installation |
| Web search | Configurable provider: API with key or SearXNG address (CAP-001) | Built-in default provider |
| Research constraints (`robots.txt`, prohibition on bypassing anti-bot systems, note about permitted analysis in reverse) | Runtime settings, not in the prompt | Composition of packs and browser |
