# ZeroAgent specification. Part 10. Stages, acceptance, risks, tracing

[Documentation](../../../README.md) · **English** · [Русский](../../../specs/2026-11-06-zero-agent-tz/10-roadmap.md)

## 1. Stages

There are no calendar estimates: deadlines and assignees are not defined. The order is determined by dependencies. Each stage ends with a working product that can be verified with scenarios.

| Stage | Contents | Result |
|---|---|---|
| **R0 Foundation** | Toolchain, workspace, CI, `za-protocol`, `za-store`, journal, effects, conformance tests, llama.cpp probe, ZAM contract test spike | Recording and replaying an artificial run on Windows and Linux |
| **R1 Local agent** | Loop, context, model connectors (llama.cpp, vLLM, OpenRouter, Anthropic, OpenAI), normalization, native tools, modes, checkpoints, L1/L2 memory with lifecycle, outbox, minimal UI (chat, approvals, diff, files, inspector, memory, models, settings), simple cron tasks, `doctor`, `AGENTS.md`, core pack, UI for questions, plan, security, and project | Scenarios S1, S4, S10 on the target stack |
| **R2 Autonomy and swarm** | Service, autonomy mandate, full control plane, top–orchestrator–worker, resolver, bus, queue, plan, stop-gate, proofs, skills with lock, MCP, web research, browser (Playwright), goal with verifier, task events, stage 1 utility registry, tree budgets | Scenarios S2, S5, S6, S8, S9 |
| **R1a Arena minimum** | In parallel with R1: prefix hash, trace checks, golden traces, Harbor in WSL2, ATIF, smoke set | First measurements on the target stack |
| **R2.5 Arena** | Proxy with recording, registry, statistics, replay, SPRT, nightly, baseline sets, memory factors | S11, model and settings selection based on data |
| **R3 Network** | Relay with token and TLS, streams, project-based access, peer UI, delegation, files, terminal, ACP server, worktree, and merge queue | S3, S7 |
| **R4 Breadth** | Packs, documents, computer use, updates, advisor, router, prospective intents, memory consolidation, self-improvement, messengers, OTLP | S12 |

**ZAM dependencies.** Stages are not blocked by CR. The M6 ZAM release moves the agent to L3. Before R2, it is advisable to align CR-4, CR-7, CR-8, CR-9, CR-20. Before the stage 2 registry, align CR-1, CR-18. Before large-scale swarm, align CR-3, CR-6, CR-10, CR-12.

**R0 prerequisites:** install the Rust toolchain and a WSL2 distribution, Docker inside WSL2, llama.cpp, an accessible memory server, and download the target model.

## 2. Stage acceptance criteria

| Stage | Criterion |
|---|---|
| R0 | `kill -9` never loses confirmed events at any point. Replay produces a byte-identical prefix. |
| R1 | NFR-01…09 within target limits. Cache hit ratio ≥ 90 %. S1, S4, S10 passed. AC-SEC-2,5. AC-UI-2,3,5. Prompt limit enforced in CI. ZAM contract tests green on L1 and L2. |
| R2 | AC-SWM-1,2,3,5,6,7. AC-UI-1,4. AC-ARN-1…4 for R2.5. AgentDojo measured. MCPMark easy passed. Memory contribution measured. |
| R3 | AC-RLY-1…7; AC-SWM-3 (relay), AC-SWM-4 |
| R4 | Acceptance by packs. AC-SEC-6 before the public release. |

## 3. Development rules

| ID | Rule |
|---|---|
| DEV-1 | Start with a verifiable test or criterion, then write the code. For agent features, create an arena task as soon as R1a is available. |
| DEV-2 | From R2.5 onward, compare every change to prompts, tools, and context pairwise. Before that, rely on golden traces and smoke tests. |
| DEV-3 | Keep the work journal for `docs/journal.md` and `CHANGELOG.md`, decisions in `docs/adr/`, specifications in `docs/specs/`, and research in `docs/research/` from the very first commit. |
| DEV-4 | Store temporary files only inside the project, in `.tmp/` under `.gitignore`. |
| DEV-5 | Check dependencies by license (`cargo about`, as in ZAM). Do not embed AGPL. Borrow ideas, not code. Do not copy implementations from other agents (N-13). |
| DEV-6 | The core is protected by a size ratchet. Validate new features first as a capability or pack. |
| DEV-7 | Stay consistent with ZAM: logging, configuration, database style, and UI stack. |
| DEV-8 | Develop using ZeroAIMemory as a real contract test ("eat your own dog food"). The customer planned it this way. |

## 4. Risks

| Risk | Probability | Impact | Mitigation |
|---|---|---|---|
| Scope exceeds capacity: the specification describes dozens of features. | High | High | Enforce a strict P0 boundary in R1, keep a small core, and use packs instead of features. |
| A local model on 24 GB cannot handle complex work. | Medium | High | Arena, model switching, cloud advisor, context isolation |
| The ZAM contract changes before 1.0 | High | Medium | Compatibility levels, contract tests |
| A single GPU cannot handle the swarm and tasks simultaneously | High | Medium | Queue and admission by resources (RES), other nodes of the network |
| Without OS isolation, a model or injection can harm files and other machines on the network | Medium | High | Accepted risk: journal, confirmations, checkpoints. Measure AgentDojo and violation rate. SEC-100 |
| Rust MCP SDK is in beta | Medium | Low | Pin the version, build a custom thin client |
| Growing complexity undermines maintainability | Medium | High | Ratchet, DEV-6 |
| Harbor on WSL2 with GPU is unverified | Medium | Medium | Verify early. Run the model on the host, containers in WSL2 |
| The swarm benefit on a single GPU will not be confirmed | High | Low | Single thread by default (N-02), context isolation, remote slots |
| Shared relay token leak when operating over the internet | Medium | High | TLS, 256-bit token, token rotation, notifications. Accepted risk, RLY-090 |
| Model templates break `<control>` and schemas | Medium | Medium | Conformance suite MDL-019 |
| Shorter prompts than the validated vendor ones will reduce quality on weak models | Medium | Medium | ARN-060. The budget allows adding it |

## 5. Traceability of customer requirements

| Requirement | Where it is addressed |
|---|---|
| Review projects and products | R02–R05, R07 |
| Custom system prompt covering work only | PRM-001…012, appendix A |
| Specification with all features | Parts 00–10 |
| Maximum use of ZeroAIMemory | Part 04 |
| ZeroAgent, `zero-agent-relay`, token | Part 06 |
| Working with web pages, connecting to other agents | Parts 06, 07 |
| 1. Python in a separate environment | REG-002, REG-006 |
| 2. Strictly within the project directory | SEC-001…006, prompt rule |
| 3. Universality and efficiency | G1, G3, part 08 |
| 4. Periodic tasks | SCH-001…013, CAP-008 |
| 5. UI as a web application | Part 07 |
| Rust, SQLite | D-01 |
| N-12 Connectors for llama.cpp, vLLM, OpenRouter, Anthropic, OpenAI | D-24, section 3.1 of part 02, MDL-020…023 |
| N-13 Minimum dependencies, no code from other agents in the repository | D-28, ARC-012 |
| N-17…N-21 Queue to models, limits, resources, other nodes | RES-001…024 |
| N-22 Reassessment of the entire plan | SWM-090…094 |
| Benchmarks and arena | Part 09. Exceptions to the regular loop are agreed with the customer |
| N-01 Swarm, orchestrator, memory, bus | Part 03 |
| N-02 Swarm performance evaluation | SWM-010…016 |
| N-03 Bus | SWM-020…036 |
| N-04 ZAM memory | SWM-040…043, part 04; temporary exchange on the blackboard, summaries in ZAM (agreed with the customer) |
| N-05 Reporting and management | SWM-050…071 |
| N-06 The same for the top-level agent | Management SWM-062, UI-023; reporting `report_progress` in A.1, SWM-050…052 |
| N-07 Prompt limit | PRM-001…002, appendix A |
| N-08 Hierarchy | SWM-001…008 |
| N-09 Python, pure functions, proven pipelines | REG-002…005 |
| N-10 Rust for heavy utilities | REG-003 |
| N-11 Utilities in ZAM with a contract | REG-010…018, MEM section 11 |

## 6. What is covered beyond the specification

From the research, items the customer did not list:

- Effects journal, intent–receipt, `unknown` status.
- Mandatory TLS to the relay, project-scoped access to targets, prohibition of peer HTML in the local origin.
- Untrusted content labels, Rule of Two, memory poisoning protection.
- Trust in the project before parsing configurations.
- Supply chain for skills and MCP, description pins.
- Byte inspector and prefix hash in CI.
- Normalize invocations, create a model–runtime pairing profile, and run a capability probe.
- Maintain an evidence journal, freeze the acceptance criteria, and engage an independent verifier.
- Manage GPU allocation between the LLM and ZAM.
- Implement an outbox and memory degradation handling.
- Define a unified task object, catch-up processing, and prospective intents.
- Measure memory contribution via factorial analysis, replay, SPRT, and non-inferiority testing.
- Apply a ratchet to the core size.
