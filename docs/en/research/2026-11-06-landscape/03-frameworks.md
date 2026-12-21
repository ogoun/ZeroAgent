# Agent frameworks: architectural primitives for zero-agent (snapshot 2026-11-06)

[Documentation](../../../README.md) · **English** · [Русский](../../../research/2026-11-06-landscape/03-frameworks.md)

Method: primary sources (README, docs, and repository sources via `gh api` at HEAD, official protocol sites), secondary sources only where explicitly marked. Code from repositories was not run. Stars and dates retrieved via GitHub API on 2026-11-06.

Task link verification status: all 12 links exist, including discussion 7066. Clarifications: `microsoft/autogen` is marked as archived in the README, although the GitHub flag is `archived=false` — see question 4. LlamaIndex orchestration actually lives in a separate repository `run-llama/llama-agents` (redirect from `run-llama/workflows-py`). Non-existent addresses verified by probes: `rig-rs/rig`, `ag-ui-protocol/rust-sdk`, `a2aproject/a2a-rust`, `langgraph-rs/langgraph` (404). Rust implementations of the protocols were found under different addresses (question 3).

## Question 1. What each does best, what to copy and what to skip

### Takeaway
The market has converged on a single shape: agent loop + graph on top of it + pause as a structured terminal result + a single event stream with `seq`. Best ideas: `Capability` and `Deferred` tools in Pydantic AI, supersteps and checkpoint conformance tests in LangGraph, `graph_signature_hash` in MAF, the three-tier guardrails separation in OpenAI, the host call boundary in Chidori. Do not copy group chats, role-based commands, or a DSL as the core: AutoGen already went down that path and moved to a graph.

### Cited Findings

#### Project status

| Project | Stars | Release | Positioning and status |
|---|---|---|---|
| langgraph | 44.6k | sdk 0.4.14, 2026-11-06 | "Build resilient agents" |
| pydantic-ai | 21.1k | v2.66.0, 2026-11-04 | agents, realtime, plus a separate Harness 0.x |
| openai-agents-python | 30.5k | v0.24.0, 2026-10-15 | still 0.x; sandbox agents added |
| adk-python | 22.1k | v2.13.0, 2026-10-23 | ADK 2.0: Workflow runtime appeared |
| crewAI | 60.6k | 1.15.36, 2026-11-06 | Crews + Flows |
| mastra | 29.4k | core 1.82.0, 2026-11-04 | TS, partially `ee/`-licensed |
| agent-framework (MAF) | 14.6k | python-1.24.0, 2026-10-30 | python-1.0.0 dated 2026-04-02 |
| autogen | 61.7k | python-v0.7.5, 2025-09-30 | archived per README |
| llama_index | 52.8k | v0.14.25, 2026-09-21 | focus shifted to document parsing |
| agno | 43.1k | v3.1.12, 2026-10-29 | "self-driving agent platform" |
| dify | 160.5k | 1.19.0, 2026-11-04 | platform, engine extracted into `graphon` |
| rig | 9.1k | v0.46.0, 2026-10-31 | library + coding agent on Bevy |

Table source: GitHub API (`repos/*`, `releases/latest`). Mastra license with catalogs `ee/` — [LICENSE.md](https://github.com/mastra-ai/mastra/blob/HEAD/LICENSE.md). MAF 1.0 date is from the tag commit [python-1.0.0](https://github.com/microsoft/agent-framework/releases/tag/python-1.0.0).

#### Comparison by dimensions

**Execution graph and state machine**
- LangGraph: Pregel-style supersteps and typed channels (`last_value`, `binop`, `topic`, `delta`, and others) — [channels catalog](https://github.com/langchain-ai/langgraph/tree/HEAD/libs/langgraph/langgraph/channels). There are also `Send` and `Command` — [types.py](https://github.com/langchain-ai/langgraph/blob/HEAD/libs/langgraph/langgraph/types.py).
- MAF: Runner is described directly as "run a workflow in Pregel supersteps", with `max_iterations=100` — [_runner.py](https://github.com/microsoft/agent-framework/blob/HEAD/python/packages/core/agent_framework/_workflows/_runner.py). The sequential, parallel, and Magentic patterns are built on top of the workflow API — [discussion 7066](https://github.com/microsoft/autogen/discussions/7066). There is also a functional API with `@step` — [samples](https://github.com/microsoft/agent-framework/blob/HEAD/python/samples/03-workflows/README.md).
- ADK 2.0: `Workflow` graph with agent and task nodes — [README](https://github.com/google/adk-python/blob/HEAD/README.md).
- LlamaIndex Agent Workflows: event-driven model, steps consume and emit events — [llama-agents](https://github.com/run-llama/llama-agents).
- Dify: another `Engine`, event-driven execution, DSL import. Extracted into [graphon](https://github.com/langgenius/graphon) (Python, Apache-2.0, 86 stars) and pinned in the dependencies of [api/pyproject.toml](https://github.com/langgenius/dify/blob/HEAD/api/pyproject.toml).
- OpenAI Agents SDK: a runner loop without a graph, orchestration via handoffs and `Agent.as_tool` — [README](https://github.com/openai/openai-agents-python/blob/HEAD/README.md).
- Pydantic: an agent loop plus a separate `pydantic-graph` with builder, parallel, joins, decisions — [docs/graph](https://github.com/pydantic/pydantic-ai/tree/HEAD/docs/graph/builder).

**Durable execution, checkpoint, resume** — covered in detail in question 2.

**Human-in-the-loop**
- LangGraph: `interrupt(value)` is implemented via an exception. On resume the node restarts from the beginning, and values are matched strictly by index. There is a `response_schema` with response validation alongside `langgraph>=1.2.12`, and static `interrupt_before/after` are intended for debugging — [Interrupts](https://docs.langchain.com/oss/python/langgraph/interrupts).
- Pydantic AI: `ApprovalRequired`, `CallDeferred`, `DeferredToolRequests`, `DeferredToolResults`, `ToolDenied`. Two flows: finish the run with the requests, or handle them with a handler. The two compose. Argument validation repeats on resume — [deferred-tools](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/deferred-tools.md).
- OpenAI: `needs_approval` (bool or async predicate), `RunResult.interruptions`, `RunState` with `approve`/`reject`, serialization across processes. Interrupts in nested `as_tool` bubble up to the outer run. The predicate is fail-closed on malformed arguments — [human_in_the_loop](https://github.com/openai/openai-agents-python/blob/HEAD/docs/human_in_the_loop.md). There is also a warning there: sticky decisions for shell and file-edit are bound to the tool type and name, not to the agent.
- ADK: `rerun_on_resume=True` for orchestrating nodes (partial responses trigger the allowed branches) and `False` for leaf nodes (wait for all) — [architecture-checkpoint-resume](https://github.com/google/adk-python/blob/HEAD/.agents/skills/adk-architecture/references/architecture-checkpoint-resume.md).
- Mastra: `suspend()` within a step, `resumeData`, `resumeSchema` schema on zod — [suspend-and-resume](https://github.com/mastra-ai/mastra/blob/HEAD/docs/src/content/en/docs/workflows/suspend-and-resume.mdx).
- LlamaIndex: a pair of `InputRequiredEvent`/`HumanResponseEvent` events — [human_in_the_loop](https://github.com/run-llama/llama-agents/blob/HEAD/docs/src/content/docs/llamaagents/workflows/human_in_the_loop.md).
- Dify: pauses as a database entity with reason tables — [migrations and `workflow_pause_service.py`](https://github.com/langgenius/dify/tree/HEAD/api/services).

**Tool definition and validation, structured output**
- Pydantic AI: three output modes (Tool, Native, Prompted), output functions, output validators with partial-output support, token-truncation handling, structured-output streaming — [output.md](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/output.md).
- OpenAI: `is_enabled`, `input_type`, and `input_filter` on handoff. A handoff is a model tool — [handoffs](https://github.com/openai/openai-agents-python/blob/HEAD/docs/handoffs.md).
- Vercel AI SDK 7: `toolSearch()` with `deferLoading` does not load tools into the first prompt, and matches become callable on the next step — [secondary review](https://www.developersdigest.tech/blog/vercel-ai-sdk-whats-new-2026).
- MCP `Tool Annotations as Risk Vocabulary` — [MCP blog](https://blog.modelcontextprotocol.io/posts/2026-03-16-tool-annotations/).

**Handoffs and multi-agent**
- OpenAI: handoff with `input_filter` and `nest_handoff_history`, plus an agent as a tool — [handoffs](https://github.com/openai/openai-agents-python/blob/HEAD/docs/handoffs.md).
- MAF: sequential, concurrent, handoff, and group collaboration as patterns layered over workflow — [README](https://github.com/microsoft/agent-framework/blob/HEAD/README.md).
- CrewAI: Crews (role-based model) and Flows. Flow gained `conversation.py` and `human_feedback.py` — [lib/crewai/src/crewai/flow](https://github.com/crewAIInc/crewAI/tree/HEAD/lib/crewai/src/crewai/flow).

**Guardrails**
- OpenAI: input guardrails only on the first agent, output only on the final one, tool guardrails on every call. Parallel mode is the default, so a tripwire can fire after the agent has already spent tokens and run tools — [guardrails](https://github.com/openai/openai-agents-python/blob/HEAD/docs/guardrails.md).
- Pydantic AI Harness: a guard returns one of five outcomes (allow, block, redact, retry, require approval), implemented as three capabilities on hooks — [harness/guardrails](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/harness/guardrails.md).
- Mastra: input and output processors, including Unicode normalization and an injection detector — [guardrails](https://github.com/mastra-ai/mastra/blob/HEAD/docs/src/content/en/docs/agents/guardrails.mdx).
- MAF ADR-0024 (status: proposed): FIDES, deterministic injection defense through information-flow control and labels rather than heuristics — [ADR](https://github.com/microsoft/agent-framework/blob/HEAD/docs/decisions/0024-prompt-injection-defense.md).

**Tracing and observability**
- OpenAI: custom hierarchy `task_span`, `turn_span`, `agent_span`, `generation_span`, `function_span` — [tracing](https://github.com/openai/openai-agents-python/blob/HEAD/docs/tracing.md).
- MAF and rig: OpenTelemetry out of the box. rig claims GenAI semantic conventions — [MAF README](https://github.com/microsoft/agent-framework/blob/HEAD/README.md), [rig README](https://github.com/0xPlaygrounds/rig/blob/HEAD/README.md).
- OTel GenAI conventions, including agent spans, are still in Development status on HEAD. The repository has no published releases — [gen-ai-agent-spans.md](https://github.com/open-telemetry/semantic-conventions-genai/blob/HEAD/docs/gen-ai/gen-ai-agent-spans.md). Posts about stabilization have been refuted — [DEV](https://dev.to/azena-ai/opentelemetrys-genai-semantic-conventions-are-not-stable-yet-heres-what-actually-shipped-in-2026-3mke).

**Evals**
- Mastra: scorers, datasets, experiments, gates and verdicts, multi-turn, CI, Vitest — [docs/evals](https://github.com/mastra-ai/mastra/tree/HEAD/docs/src/content/en/docs/evals).
- Pydantic Evals: core concepts and online evaluation — [docs/evals](https://github.com/pydantic/pydantic-ai/tree/HEAD/docs/evals).
- ADK: `adk eval` by `evalset.json` with a criteria config — [README](https://github.com/google/adk-python/blob/HEAD/README.md).
- rig-cassette: effect logs, HTTP cassettes, agent golden files, scruber — [README](https://github.com/0xPlaygrounds/rig/blob/HEAD/crates/rig-cassette/README.md).
- Chidori: a checkpoint is committed as a test fixture, replay without LLM calls — [README](https://github.com/ThousandBirdsInc/chidori/blob/HEAD/README.md).

**Memory**
- Pydantic AI has the clearest separation: conversation storage, `ConversationStore`, `StepPersistence`, cross-session `Memory`, durable engine — five distinct concerns. "Conversation memory is the message history itself" — [persistence.md](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/persistence.md).
- Mastra Observational Memory: background Observer and Reflector maintain a dense observation journal that replaces raw history — [observational-memory](https://github.com/mastra-ai/mastra/blob/HEAD/docs/src/content/en/docs/memory/observational-memory.mdx). Also working memory, semantic recall, memory processors — [docs/memory](https://github.com/mastra-ai/mastra/tree/HEAD/docs/src/content/en/docs/memory).
- LangGraph: separation of checkpointer (per thread) and store (across threads) — [Persistence](https://docs.langchain.com/oss/python/langgraph/durable-execution).
- MAF: ADR on context compaction strategy — [ADR-0019](https://github.com/microsoft/agent-framework/blob/HEAD/docs/decisions/0019-python-context-compaction-strategy.md).

**Typed dependency injection**
- Pydantic AI: `deps` of arbitrary type, accessible from instructions, tools, and output validators via `RunContext` — [dependencies](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/dependencies.md).
- OpenAI: `RunContextWrapper` — [context](https://github.com/openai/openai-agents-python/blob/HEAD/docs/context.md).
- CrewAI (negative example): closures, bound methods, and callable guardrails are not restored from a checkpoint. The checkpoint is treated as data, and callback paths are imported only via `CREWAI_DESERIALIZE_CALLBACKS=1` — [checkpointing](https://github.com/crewAIInc/crewAI/blob/HEAD/docs/edge/en/concepts/checkpointing.mdx).

**Extensibility**
- Pydantic AI: `Capability` combines tools, hooks, instructions, model settings, and model selection. This is the "primary extension point" for memory, guardrails, cost tracking, and approvals — [capabilities](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/capabilities/overview.md).
- rig: typed hooks with action enumerations (`RunStartAction`, `ModelTurnAction`, `OutcomeAction`) — [hook.rs](https://github.com/0xPlaygrounds/rig/blob/HEAD/crates/rig-agent/src/agent/hook.rs).

#### Rust ecosystem

| Project | Stars, freshness | What it is | Value |
|---|---|---|---|
| [rig](https://github.com/0xPlaygrounds/rig) | 9.1k, v0.46 | 20+ providers, 10+ vector databases, agents, streaming, typed hooks. Plus a coding agent on Bevy with a `rig-ecs` core (agents, turns, and calls as entities) | Cassettes, hooks, provider layer |
| [adk-rust](https://github.com/zavora-ai/adk-rust) | 743, push 2026-11-01 | ~48 crates: graph, checkpoints, A2A, ACP, AWP, harness, payments | the most complete one by `adk-graph` requests |
| [Chidori](https://github.com/ThousandBirdsInc/chidori) | 1.4k, Apache-2.0 | a single Rust binary, embedded JS engine, all effects via host call | the reference implementation of the "effects boundary" idea |
| [graph-flow](https://github.com/a-agmon/rs-graph-llm) | 386, MIT | `Task`, `NextAction`, `Context`, `Session`, `PostgresSessionStorage` | the simplest working API |
| [swiftide](https://github.com/bosun-ai/swiftide) | 802 | agent harness, typed task graphs, pauses and resumption, RAG | typed graphs |
| [AutoAgents](https://github.com/liquidos-ai/AutoAgents) | 778, v0.4.0 | ReAct executors, derive macros for tools, WASM tool sandbox, guardrails, OTel | WASM sandbox |
| [goose](https://github.com/aaif-goose/goose) | 56.3k | a Rust product, part of AAIF, uses ACP | not a framework, but a mature reference |
| [codex](https://github.com/openai/codex) | 133k | a Rust agent, `app-server` with the thread/item protocol, approval replay on client reconnect — [README](https://github.com/openai/codex/blob/HEAD/codex-rs/app-server/README.md) | a reference for the local agent ↔ UI protocol |

Details of adk-graph (self-described, not independently confirmed): `Sync/Async/Exit` modes, a node with a declared `NonIdempotent` forces previous checkpoints to be written first, at-least-once with an explicit caveat, `RetentionPolicy`, fork with lineage, `with_governed_node` with at-most-once, a single conformance suite for backends — [adk-graph/README](https://github.com/zavora-ai/adk-rust/blob/HEAD/adk-graph/README.md). The API license is NOASSERTION, `releases/latest` gives v2.3.0 (2026-10-09), while the README shows 3.0.0, and there is one main author (863 commits versus 50 for the next one).

Also found but not analyzed: `zeroclaw-labs/zeroclaw` (33k), `moltis-org/moltis` (2.9k), `ldclabs/anda`, `mofa-org/mofa`, `floneum/kalosm`, `Abraxas-365/langchain-rust`.

A performance benchmark from the AutoAgents authors (Rust under 1.1 GB versus over 4.7 GB for Python) — [DEV](https://dev.to/saivishwak/benchmarking-ai-agent-frameworks-in-2026-autoagents-rust-vs-langchain-langgraph-llamaindex-338f), the source is interested and it is a single run.

### Inferences

| Source | Copy | Skip |
|---|---|---|
| LangGraph | superstep as the atomicity boundary, per-task pending writes, `response_schema` at interruptions, a checkpoint conformance suite, `sync` mode | a full set of channels, positional resume matching, `interrupt` via an exception with node restart |
| Pydantic AI | `Capability`, `Deferred*`, three output modes, `deps`, a "which task — which mechanism" table, `UIAdapter` | adapters to nine engines, core/harness separation as external complexity |
| OpenAI Agents | three levels of guardrails, handoff as a tool, `input_filter`, a fail-closed predicate | Parallel guardrails by default for agents with side effects, sticky approval without scope |
| ADK | `rerun_on_resume`, `run_id` reuse on resume, honest documentation of its own limitations | The journal as the single resume path with O(history) cost and no snapshots |
| CrewAI | Event-driven checkpoint writes, fork with lineage, `StreamFrame` | A role metaphor as the core, best-effort checkpoint writes, object restoration from a file |
| Mastra | Time travel with refusal on definition change, separation of resumable streams and durable runs, Observational Memory, evals with gates | |
| MAF | `graph_signature_hash`, `WorkflowCheckpoint` fields, ADR practice, FIDES as a direction | Foundry tooling, two language implementations |
| LlamaIndex | The event model as an idea, `Context.to_dict()` | RAG abstractions in the core |
| Agno | `checkpoint="tool-batch"`, `continue_from` tied to the safe tool-call boundary, auto-fork of completed runs | Company OS |
| Dify | Pause as a DB entity with a reason, human-input forms | A platform and DSL in the core |
| rig | Cassettes, action hooks | ECS/Bevy as the core for a regular agent (a strong bet; no benefit shown for an agent with a web UI) |
| Chidori | All effects through a single gateway, replay at no cost | A built-in JS engine |

Cross-cutting findings:
- The convergent pause shape: LangGraph (`Command(resume=map по id)`), Pydantic AI (`DeferredToolResults`), OpenAI (`RunState`), ADK (`FunctionResponse`), AG-UI (terminal `RunFinished` with `outcome=interrupt` and a new run with answers) and MCP MRTR (`input_required` and retry with `inputResponses`) all do the same thing. A pause is a terminal result with a list of requests, and resuming is a new call with answers by ID. This is the leading candidate for a primitive.
- The convergent stream shape: LangGraph's `ProtocolEvent`, CrewAI's `StreamFrame` and `seq`-like envelopes everywhere carry a monotonic sequence number and a context binding.
- For local models with small context (the [ZeroAgentTask.txt](../../../../ZeroAgentTask.txt) requirement), `toolSearch`-like lazy loading, Prompted/grammar mode and compaction in the spirit of Observational Memory are especially important.

### Gaps
- DI in LangGraph (`Runtime`/`context_schema`), LlamaIndex, Agno, ADK and MAF was not verified against primary sources.
- I did not verify rig's actual `Tool` API: `crates/rig-core/src/tool/mod.rs` does not contain the trait in the expected form and was probably moved.
- The adk-rust and Chidori claims were not verified by running them or by independent reports, and production use of all Rust frameworks is unconfirmed.
- The internal guardrails logic of Agno and CrewAI, as well as the memory layer of CrewAI and Agno, have not been analyzed.

## Question 2. State of the art in durable execution for agents

### Takeaway
Two schools have emerged: snapshot with cursor (LangGraph, MAF, OpenAI `RunState`) and effects journal with replay (Temporal, Restate, DBOS, Chidori, ADK events), and they are converging through delta checkpoints. The question of tool idempotency is not solved automatically anywhere: the standard guarantee is at-least-once per step, and responsibility lies with the tool author. The newest frontier is formal verification of fork and restore safety.

### Cited Findings

#### Checkpoint granularity

| System | Write unit | Cursor | What happens on resume |
|---|---|---|---|
| LangGraph | `StateSnapshot` at the superstep | `next`, parent chain, pending writes | Restart the interrupted node from the beginning |
| MAF | `WorkflowCheckpoint` at the superstep boundary | `iteration_count`, `previous_checkpoint_id` | Restore messages, state, fan-in buffers, pending requests |
| OpenAI | Serialized `RunState` | Inside state, correlated by tool-call id | Apply decisions and continue |
| Pydantic AI, core | Message history + deferred results | Implicitly in the transcript | New run from history |
| Pydantic `StepPersistence` | Snapshot at the boundary of a completed tool-call | Snapshot | Continue or fork |
| Agno | `runs` — terminal states only. `tool-batch` — after each batch of tools (K+1 entries) | Message index | `/continue` |
| CrewAI | By events `on_events`, default `task_completed`, possibly `llm_call_completed` | lineage ID | Skip completed tasks |
| ADK | Session event journal | Event scanning | Fast-forward completed, restart interrupted |
| Temporal, Restate, DBOS | activity, `ctx.run`, step | Journal | Replay up to the first incomplete step |
| Chidori | Each host call | Call journal | Replay journal up to the pause, then live execution |

Sources: ADK comparison table — [architecture-workflow-resumability](https://github.com/google/adk-python/blob/HEAD/.agents/skills/adk-architecture/references/architecture-workflow-resumability.md); [_checkpoint.py](https://github.com/microsoft/agent-framework/blob/HEAD/python/packages/core/agent_framework/_workflows/_checkpoint.py); [persistence.md Pydantic](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/persistence.md); [Agno checkpointing](https://github.com/agno-agi/agno/blob/HEAD/cookbook/02_agents/18_checkpointing/README.md); [CrewAI checkpointing](https://github.com/crewAIInc/crewAI/blob/HEAD/docs/edge/en/concepts/checkpointing.mdx); [Restate durable agents](https://docs.restate.dev/ai/patterns/durable-agents); [DBOS in Pydantic AI](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/durable_execution/dbos.md); [Chidori](https://github.com/ThousandBirdsInc/chidori/blob/HEAD/README.md).

#### Modes and details
- LangGraph `Durability = Literal["sync","async","exit"]`: write before the next step, in parallel with the next step, only on exit — [types.py](https://github.com/langchain-ai/langgraph/blob/HEAD/libs/langgraph/langgraph/types.py).
- `DeltaChannel` (beta) stores only a sentinel in the checkpoint blob and restores the value by replaying ancestor entries through a reducer. The reducer must be deterministic and invariant to batch partitioning — [delta.py](https://github.com/langchain-ai/langgraph/blob/HEAD/libs/langgraph/langgraph/channels/delta.py). This is a hybrid of snapshot and journal.
- Delta checkpoints are also declared in adk-rust — [README](https://github.com/zavora-ai/adk-rust/blob/HEAD/README.md).
- `langgraph-checkpoint-conformance` validates the backend contract: blob round-trip, metadata, namespace isolation — [README](https://github.com/langchain-ai/langgraph/blob/HEAD/libs/checkpoint-conformance/README.md).
- MAF: checkpoint is bound to the definition through `graph_signature_hash` and can be restored by another instance. It contains only committed state — [_checkpoint.py](https://github.com/microsoft/agent-framework/blob/HEAD/python/packages/core/agent_framework/_workflows/_checkpoint.py). Durable Task and Azure Functions are in a [separate repository](https://github.com/microsoft/agent-framework/blob/HEAD/docs/features/durable-agents/README.md).
- Pydantic AI states the key distinction: "Durability is not storage." The engine journals model requests and wrapped tool calls, replays completed ones on restart, and repeats the in-progress one. Engine persistence and fork are not required — [overview](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/durable_execution/overview.md). Nine engines, plus a builder with tiers `CallableOperationBackend` and `RegisteredOperationBackend` — [backends](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/durable_execution/backends.md). A second engine on an agent triggers `UserError`.
- Mastra: resumable streams "do not make a run durable" — if the process crashes, the run stops — [resumable-streams](https://github.com/mastra-ai/mastra/blob/HEAD/docs/src/content/en/docs/agents/resumable-streams.mdx). `createDurableAgent` is in beta, the agent loop runs inside a workflow, events go through PubSub — [durable-agents](https://github.com/mastra-ai/mastra/blob/HEAD/docs/src/content/en/docs/harness/durable-agents.mdx).
- LlamaIndex: state is defined at the step boundary, `Context.to_dict()`/`from_dict()`, there is a `llama-agents-dbos` package — [durable_workflows](https://github.com/run-llama/llama-agents/blob/HEAD/docs/src/content/docs/llamaagents/workflows/durable_workflows.md).
- CrewAI: automatic checkpoint write is best-effort. Errors are logged, the run continues — [checkpointing](https://github.com/crewAIInc/crewAI/blob/HEAD/docs/edge/en/concepts/checkpointing.mdx).
- Temporal: LLM calls and tools as Activities in recipes. Large payloads are moved out of Event History via Claim Check. Approval via Signals. Recipes exist for OpenAI Agents SDK, Google ADK, Vercel AI SDK, and Strands — [AI Cookbook](https://docs.temporal.io/ai-cookbook), [durable-agent-with-tools](https://docs.temporal.io/ai-cookbook/durable-agent-with-tools).
- Rust access to engines is available: [temporalio/sdk-rust](https://github.com/temporalio/sdk-rust) (v1.1.2), [restatedev/sdk-rust](https://github.com/restatedev/sdk-rust) (94 stars).
- Vercel `WorkflowAgent` and durable `generate()` — [secondary overview](https://www.developersdigest.tech/blog/vercel-ai-sdk-whats-new-2026), the primary source was not verified.

#### Time travel and fork
- Mastra `timeTravel()` restarts from any step. If the definition has changed, it fails with a clear error before execution, and the snapshot is left untouched — [time-travel](https://github.com/mastra-ai/mastra/blob/HEAD/docs/src/content/en/docs/workflows/time-travel.mdx).
- Agno: `continue_from` (`end`, `last_user`, index K). Completed runs are forked automatically, and the boundary is tied to a tool-call-safe index so that no call is left without a result — [time_travel](https://github.com/agno-agi/agno/blob/HEAD/cookbook/02_agents/20_time_travel/README.md).
- MAF claims time-travel in workflows — [README](https://github.com/microsoft/agent-framework/blob/HEAD/README.md). CrewAI: fork under a new lineage — [checkpointing](https://github.com/crewAIInc/crewAI/blob/HEAD/docs/edge/en/concepts/checkpointing.mdx).

#### Idempotency and research
- LangGraph: place non-idempotent operations after an interrupt or in a separate node. Even there, a retry after a partial failure is possible, so external writes must be idempotent or deduplicated — [Interrupts](https://docs.langchain.com/oss/python/langgraph/interrupts).
- ADK: resume is best-effort and at-least-once. "A pause restarts the unit from the beginning, which shifts the idempotency contract onto the node author" — [architecture-workflow-resumability](https://github.com/google/adk-python/blob/HEAD/.agents/skills/adk-architecture/references/architecture-workflow-resumability.md).
- Restate claims "executed exactly once" for tool side effects — [durable agents](https://docs.restate.dev/ai/patterns/durable-agents). A step with a stored result makes generating a stable idempotency key trivial — [What is Durable Execution](https://restate.dev/what-is-durable-execution).
- "When Can Agents Safely Checkpoint, Fork, Restore, and Merge?" (arXiv 2608.22928, August 2026): editing execution cannot revoke an issued authorization or an already sent request. The agent is treated as untrusted. The algorithm precisely determines edit safety and produces all safe continuations or a verifiable proof of their absence. It covers checkpoint and six forms of fork/restore/merge, with mechanization in Lean — [arXiv](https://arxiv.org/abs/2608.22928). Only the abstract was read.
- AgentRewind (arXiv 2608.14380): checkpoints that combine the agent context and the managed environment. Rollback is an action of the agent itself, with "rewind memory" — [arXiv](https://arxiv.org/abs/2608.14380). The figures 87.8% versus 78.0% are taken only from a search snippet — [PDF](https://arxiv.org/pdf/2608.14380). A follow-up and a critique of relying on agent initiative — [arXiv 2609.18304](https://arxiv.org/pdf/2609.18304).

Contradiction: ADK claims that no mainstream framework recovers via replay of the entire history — [source](https://github.com/google/adk-python/blob/HEAD/.agents/skills/adk-architecture/references/architecture-workflow-resumability.md). This is true for the four listed, but Pydantic AI on engines and Chidori recover precisely via journal replay, and `DeltaChannel` uses partial replay. In addition, ADK acknowledges that `Workflow` writes a checkpoint but does not read it (`TODO: resume from checkpoint event`).

### Inferences
- For an embedded local agent on SQLite, the best approach is an effects journal as the source of truth and snapshots as a read optimization. The journal gives replay, UI streaming, tracing, and evals for free, while a snapshot caps the cost of resume, which ADK lacks.
- An external engine (Temporal, Restate) is not needed, since it conflicts with the single-binary-on-SQLite requirement. Do not build an abstraction over engines, as in Pydantic AI. The only engine is your own journal.
- With local WAL-SQLite, the cost of a synchronous write is low, so three durability modes are redundant. A synchronous write with group commit is sufficient. Benchmarks are needed at the implementation stage.
- The "exactly once" claim is correct only for the observable journal. If the process dies between the external effect and the result write, the step runs again. An honest model: journal the intent before execution and the receipt after. On recovery, an "intent without a receipt" for `NonIdempotent` is not an automatic retry, but an escalation to a human or a reconciliation.
- Derive the idempotency key from `(run_id, step_id, effect_seq)`, not from model data, and journal it so that it survives a retry.
- Rolling back context without rolling back the environment is unsafe. For an agent working in a project directory, the checkpoint should reference a working tree snapshot (a hidden git-ref), as AgentRewind proposes.
- A fork should inherit the journal up to the branch point and mark external effects as already performed. The full solver from arXiv 2608.22928 is overkill right now, but the model "authorization and sent request are irreversible" is worth baking into the journal schema.

### Gaps
- The main LangGraph documentation on durable execution was not retrieved: URL `oss/python/langgraph/durable-execution` returned a persistence overview; modes were taken from source code. Full `async` behavior on failure was not verified.
- The Temporal page does not cover determinism or Continue-As-New in the reviewed section; Event History limits were not verified.
- Workflow definition versioning during journal replay (Temporal patching and equivalents) was not studied; only `graph_signature_hash` and the Mastra rejection were checked.
- No independent benchmarks of checkpoint overhead were found.
- Secondary reviews (zylos.ai, frenchydigital, and others) were not used as facts.

## Question 3. Which standard agent-UI event stream won

### Takeaway
There is no single winner; the market has stratified by surface. AG-UI became the neutral standard for web frontends across different frameworks, Vercel UI Message Stream dominates the React/Next stack, ACP (Zed/JetBrains) won in editors, and A2A and MCP cover agent-to-agent and agent-to-tool. For zero-agent: a custom internal event bus, AG-UI as the primary external format for web UI, adapters modeled after `UIAdapter`.

### Cited Findings
- AG-UI: 17k stars, `@ag-ui/core` 1.0.4, MIT — [repository](https://github.com/ag-ui-protocol/ag-ui), [package.json](https://github.com/ag-ui-protocol/ag-ui/blob/HEAD/sdks/typescript/packages/core/package.json). Events: Lifecycle (`RunStarted`, `RunFinished` with `outcome`, `RunError`, `Step*`), Text, Tool Calls with argument deltas and `ToolCallResult`, State (`StateSnapshot`, `StateDelta` based on RFC 6902 JSON Patch, `MessagesSnapshot`), Activity, Reasoning (including encrypted values), Subagents, `Raw`, `Custom` — [events](https://docs.ag-ui.com/concepts/events).
- AG-UI interrupts: terminal model, a run ends with an interrupt outcome, the client starts a new run with answers to each interrupt — [interrupts](https://github.com/ag-ui-protocol/ag-ui/blob/HEAD/docs/concepts/interrupts.mdx).
- Claimed support: LangGraph, CrewAI, MAF, Google ADK, Mastra, Pydantic AI, Agno, Claude Agent SDK, Cloudflare Agents, Oracle Agent Spec, A2A — [README](https://github.com/ag-ui-protocol/ag-ui/blob/HEAD/README.md). File tree verification: native code with `ag-ui` in paths exists in MAF (328 paths), Agno (54), and Pydantic AI; the trees of LangGraph, CrewAI, Mastra, ADK, OpenAI, and Dify have no such paths, their integrations live externally (counted by file names, 2026-11-06). OpenAI Agents SDK was "in progress" in June — [Thesys](https://www.openui.com/blog/state-of-generative-ui-report); the source is interested, Thesys promotes OpenUI.
- MAF formalized the AG-UI choice as a separate ADR — [ADR-0010](https://github.com/microsoft/agent-framework/blob/HEAD/docs/decisions/0010-ag-ui-support.md).
- AG-UI Rust SDK: community only, crates `ag-ui-core` and `ag-ui-client`, client API still in progress — [README](https://github.com/ag-ui-protocol/ag-ui/blob/HEAD/sdks/community/rust/crates/ag-ui-client/README.md).
- Vercel: SSE-based UI Message Stream protocol, `x-vercel-ai-ui-message-stream: v1` header, parts text/reasoning/tool-input/source/file/data/custom — [stream protocol](https://github.com/vercel/ai/blob/HEAD/content/docs/04-ai-sdk-ui/50-stream-protocol.mdx). AI SDK 7 was released 2026-06-25; `WebSocketChatTransport`, `steer()`, `queue()` were added — [secondary review](https://www.developersdigest.tech/blog/vercel-ai-sdk-whats-new-2026). Over 16 million downloads per week, AG-UI connects only through an external translation layer — [review from search snippet](https://vercel.com/kb/guide/vercel-ai-sdk-vs-tanstack-ai), page was not opened.
- Pydantic AI natively supports both protocols through the abstract `UIAdapter` — [ui/overview](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/ui/overview.md). Mastra maintains `client-sdks/ai-sdk` — [tree](https://github.com/mastra-ai/mastra/tree/HEAD/client-sdks/ai-sdk).
- Thoughtworks placed AG-UI at "Trial" in April 2026 and questioned the need for a separate layer — [secondary retelling](https://www.kamrancode.com/blog/ag-ui-explained-what-it-is-and-how-it-differs-from-mcp); the original source was not opened.
- Proprietary protocols: LangGraph `ProtocolEvent` with `seq`, `method`, `namespace` on the `langchain-protocol` wire format, `stream_events(version="v3")` — [stream/_types.py](https://github.com/langchain-ai/langgraph/blob/HEAD/libs/langgraph/langgraph/stream/_types.py), [Interrupts](https://docs.langchain.com/oss/python/langgraph/interrupts). CrewAI `StreamFrame` with `id`, `seq`, `type` — [contract](https://github.com/crewAIInc/crewAI/blob/HEAD/docs/edge/en/learn/streaming-runtime-contract.mdx). Codex `app-server` — [README](https://github.com/openai/codex/blob/HEAD/codex-rs/app-server/README.md).

Three different "ACP":
- Agent Client Protocol (Zed): editor ↔ coding agent, stable protocol version 1, schema v1.29.1, native Rust crate — [repository](https://github.com/agentclientprotocol/agent-client-protocol). ACP Registry has been built into JetBrains IDE and Zed since January 2026 — [gihyo](https://gihyo.jp/article/2026/01/acp-registry); Junie, Claude Agent, and Codex are available through it in JetBrains — [JetBrains](https://blog.jetbrains.com/ja/blog/2026/02/19/acp-agent-client-protocol-jetbrains-ide/).
- IBM Agent Communication Protocol: archived, "ACP is now part of A2A under the Linux Foundation" — [i-am-bee/acp](https://github.com/i-am-bee/acp).
- Agentic Commerce Protocol: not about UI; implemented in adk-rust — [README](https://github.com/zavora-ai/adk-rust/blob/HEAD/README.md).

Adjacent standards:
- MCP 2026-07-28: stateless core, `initialize` and `Mcp-Session-Id` removed; MRTR replaces server-side `elicitation/create`, `sampling/createMessage`, `roots/list`; Tasks, MCP Apps, and EMA became extensions; Roots, Sampling, Logging, and HTTP+SSE are deprecated with a 12-month window; Tier 1 is TypeScript, Python, Go, C#, and Rust at the time of release "supports the new spec in beta" — [specification](https://blog.modelcontextprotocol.io/posts/2026-07-28/). `rmcp` v3.9.0 from 2026-11-05 — [rust-sdk](https://github.com/modelcontextprotocol/rust-sdk).
- A2A: v1.0 — the first stable specification — [LF](https://www.linuxfoundation.org/press/a2a-protocol-surpasses-150-organizations-lands-in-major-cloud-platforms-and-sees-enterprise-production-use-in-first-year); v1.0.1 dated 2026-05-28 — [releases](https://github.com/a2aproject/A2A/releases); accepted into AAIF as Growth Stage alongside MCP, goose, AGENTS.md — [A2A blog](https://a2a-protocol.org/latest/blog/2026/08/27/a-new-chapter-for-a2a-joining-the-agentic-ai-foundation/). The official Rust SDK `a2a-rs` (crate `a2a-lf`) — [repository](https://github.com/a2aproject/a2a-rs).
- Built-in agent UI: MCP Apps and A2UI — [Thesys](https://www.openui.com/blog/state-of-generative-ui-report), an interested source.

Matrix across repository trees (path count, presence indicator, not quality): A2A — CrewAI 200, MAF 152, ADK 134, Mastra 44, Agno 41; zero in LangGraph, OpenAI, and Dify. MCP — present everywhere except the LangGraph tree (0).

### Inferences
- A sound zero-agent architecture: a typed internal `AgentEvent` is written to the journal, and adapters project it into AG-UI for web UI, Vercel stream (optional), ACP for editors, and A2A for external agents.
- AG-UI fits best as the primary external format: its interruption semantics align with the recommended pause model, and `StateDelta` and `MessagesSnapshot` provide reconnection. However, there is no official server-side Rust SDK, so wire types must be written in-house or `ag-ui-core` adopted after evaluation.
- The delivery-versus-execution gap described by Mastra matters: with a journal backed by `seq`, stream resumption reduces to reading `events WHERE seq > last_seen`. This yields durable and resumable streams through a single mechanism.
- `zero-agent-relay` logically should be built on A2A semantics (agent card, tasks) rather than inventing a proprietary protocol. This is a design recommendation. A2A compatibility with relay access to projects needs to be verified.
- The zero-agent MCP client should support MRTR from the start and should not be designed around a long-lived session. Sampling should not be included.

### Gaps
- No reliable independent statistics exist for AG-UI's share compared to Vercel: support figures are self-reported, and no comparable usage metrics were found.
- The exact date of A2A v1.0 varies across secondary sources (release in March, LF press release on April 9). The primary v1.0.0 tag was not verified.
- Compliance of crate `rmcp` 3.9 with the final specification dated 2026-07-28 was not verified.

## Question 4. What does autogen discussion 7066 say and what follows from it

### Takeaway
The discussion is confirmed: on 2025-10-02 Microsoft announced the merger of AutoGen and Semantic Kernel into Microsoft Agent Framework with a new graph-based workflow API. The promised critical-fix maintenance did not hold: as of October 2026 the README calls the project archived and without security fixes. Conclusion: group chat is not the foundation. The foundation is the graph and the journal, and patterns are a library built on top of them.

### Cited Findings
- Discussion 7066 "AutoGen Update", authored by ekzhu (Eric Zhu), category Announcements, 2025-10-02, 9 votes, 4 top-level comments — [discussion](https://github.com/microsoft/autogen/discussions/7066).
- Content: over two years — 98 releases, 3776 commits, 2488 closed issues, 50.4k stars, 559 contributors. AutoGen and Semantic Kernel merge into MAF. The single-agent interface is "nearly identical" to AutoGen with added conversation flow control, middleware, and hosted tools. The main change is the new graph-oriented workflow API, on top of which sequential, parallel, Magentic, and other patterns are built — [discussion](https://github.com/microsoft/autogen/discussions/7066).
- Promise: "AutoGen will still be maintained... critical bug fixes and security patches", but without significant new features — [discussion](https://github.com/microsoft/autogen/discussions/7066).
- Comments: a question about a community fork from operation-hp went unanswered. Expressions of gratitude. An irrelevant "whitepaper" and a low-content post (noise) — [discussion](https://github.com/microsoft/autogen/discussions/7066).
- Current state: README reads "Project archived and no longer maintained... not providing bug fixes, security fixes, new features, or support". The change was made by a commit dated 2026-10-16 (#8366). The previous maintenance banner dates from 2026-04-06 (#7521) — [README](https://github.com/microsoft/autogen/blob/HEAD/README.md), [history](https://github.com/microsoft/autogen/commits/HEAD/README.md). The latest release is python-v0.7.5 from 2025-09-30.
- Discrepancy: the GitHub API shows `archived=false`, last push 2026-10-28 (checked 2026-11-06), meaning archival is declared in the README but GitHub archiving has not been enabled.
- MAF has evolved: 1.0 in April 2026, 53+ ADRs, including FIDES, CodeAct, skills, hosting — [docs/decisions](https://github.com/microsoft/agent-framework/tree/HEAD/docs/decisions).

### Inferences
- The thesis that "orchestration patterns are not primitive" is confirmed. The best-known chat-oriented framework has moved to a Pregel-like graph. LangGraph, ADK 2.0, MAF, and Mastra arrived at the same point.
- Betting on someone else's framework is risky. In a year, a support commitment was reduced to archive status. This confirms the decision not to depend on them, but to depend on protocols (MCP, A2A) rather than SDKs.
- The AutoGen interface announcement adds conversation flow control, middleware, and hosted tools. This means these parts are better built in from the start rather than added after the orchestration core.
- AutoGen compatibility is not needed for zero-agent.

### Gaps
- The fate of the community fork from this discussion has not been traced. AG2 is mentioned in the [Thesys overview](https://www.openui.com/blog/state-of-generative-ui-report), but its connection to AutoGen was not verified here.
- The full [migration guide](https://aka.ms/autogen-to-af) and blog announcement were not read.

## Question 5. Recommendation: minimal set of primitives for the Rust core

### Takeaway
Eight primitives around a single SQLite journal are recommended: `Effect`, `Journal`, `Node/Graph`, `Interrupt`, `Tool`, `Capability`, `Model`, `AgentEvent`. The typed `Deps` goes through generics. The agent loop, handoff, sub-agent, memory, guardrails, and evals are code built on top of the primitives, not parts of the core. The entire section is an engineering recommendation based on the facts above, not a verified solution.

### Cited Findings
Key pillars of the recommendation:
- Effect boundary — [Chidori](https://github.com/ThousandBirdsInc/chidori/blob/HEAD/README.md), journal — [Restate](https://docs.restate.dev/ai/patterns/durable-agents), [ADK](https://github.com/google/adk-python/blob/HEAD/.agents/skills/adk-architecture/references/architecture-workflow-resumability.md).
- Snapshot as the source of resume — [ADK Direction](https://github.com/google/adk-python/blob/HEAD/.agents/skills/adk-architecture/references/architecture-workflow-resumability.md).
- `NonIdempotent` declaration — [adk-graph](https://github.com/zavora-ai/adk-rust/blob/HEAD/adk-graph/README.md).
- Pause model — [AG-UI](https://github.com/ag-ui-protocol/ag-ui/blob/HEAD/docs/concepts/interrupts.mdx), [MCP MRTR](https://blog.modelcontextprotocol.io/posts/2026-07-28/), [Pydantic Deferred](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/deferred-tools.md).
- Capability — [Pydantic](https://github.com/pydantic/pydantic-ai/blob/HEAD/docs/capabilities/overview.md). Action hooks — [rig](https://github.com/0xPlaygrounds/rig/blob/HEAD/crates/rig-agent/src/agent/hook.rs).
- Checkpoint compatibility with the definition — [MAF](https://github.com/microsoft/agent-framework/blob/HEAD/python/packages/core/agent_framework/_workflows/_checkpoint.py).
- Protocol crates: [rmcp](https://github.com/modelcontextprotocol/rust-sdk), [a2a-rs](https://github.com/a2aproject/a2a-rs), [agent-client-protocol](https://github.com/agentclientprotocol/rust-sdk).

### Inferences

#### Set of primitives (core only)

```rust
// 1. Effect is the single gateway for nondeterministic inputs (LLMs, tools, time, randomness, network).
//    Replay returns the recorded result.
async fn effect<T: Serialize + DeserializeOwned>(&self, e: EffectSpec) -> Result<T>;

enum EffectClass { Pure, ReadOnly, Idempotent, NonIdempotent }

// 2. Journal is the append-only source of truth. The UI, traces and evaluations are projections.
struct JournalEntry { run_id, seq: u64, ns: Vec<String>, parent_seq, ts, kind: EntryKind, payload }

// 3. Node and Graph implement an explicit state machine in place of Pregel channels.
#[async_trait]
trait Node<S, D> { async fn run(&self, cx: &Ctx<D>, s: &S) -> Result<Transition<S>>; }

enum Transition<S> {
    Goto(NodeId, Patch<S>),
    Fan(Vec<(NodeId, Patch<S>)>, JoinId),
    Suspend(Vec<Interrupt>, Patch<S>),
    Done(Patch<S>),
}

// 4. Interrupt ends a run. Resume starts a new invocation with answers keyed by ID.
struct Interrupt { id: InterruptId, kind: Kind, payload: Value, response_schema: Schema, expires: Option<Ts> }
enum Kind { Approval, Input, ExternalResult, Timer, UnknownOutcome }

// 5. Tool derives its schema from the type, uses serde and JSON Schema for validation and requires an effect class.
trait Tool<D> {
    type Args: DeserializeOwned + JsonSchema;
    type Output: Serialize;
    const EFFECT: EffectClass;
    fn approval(&self, cx: &Ctx<D>, a: &Self::Args) -> ApprovalRule; // fail-closed
    async fn call(&self, cx: &Ctx<D>, a: Self::Args) -> Result<Self::Output, ToolError>;
}

// 6. Capability combines tools, hooks, instructions and settings. It manages memory, guardrails, compaction
//    and budget tracking.
trait Capability<D> {
    fn tools(&self) -> Vec<DynTool<D>>;
    fn instructions(&self, cx: &Ctx<D>) -> Option<String>;
    async fn on_hook(&self, cx: &Ctx<D>, h: Hook<'_>) -> Action;
}
enum Action { Allow, Block(Reason), Rewrite(Value), Retry(Hint), RequireApproval }

// 7. Model normalizes the stream and specifies the output mode explicitly.
trait Model { async fn stream(&self, r: ModelRequest) -> BoxStream<ModelEvent>; fn caps(&self) -> ModelCaps; }
enum OutputMode { Tool, Native, Prompted, Grammar } // Grammar для локальных моделей

// 8. AgentEvent is an internal bus with AG-UI, ACP, A2A and Vercel adapters.
trait EventAdapter { type Wire; fn project(&mut self, e: &JournalEntry) -> Vec<Self::Wire>; }

// Deps is a generic parameter. It is rebuilt on resume and never serialized.
struct Agent<D, O> { /* model, capabilities, output: PhantomData<O> */ }
```

#### SQLite schema (minimum)

- `runs(id, parent_run, fork_seq, graph_hash, status, ...)`: a fork is a new row with `parent_run` and `fork_seq`.
- `journal(run_id, seq, ns, kind, payload, PRIMARY KEY(run_id, seq))`.
- `effects(run_id, effect_key UNIQUE, class, intent_seq, receipt_seq, blob_ref)`.
- `snapshots(run_id, seq, state)`: a read optimization that can be deleted and rebuilt.
- `interrupts(id, run_id, kind, status, response)`.
- `blobs(hash, data)`: large payloads are kept outside the journal, analogous to Claim Check.

#### Semantics

1. Guarantee: at-least-once per step. Completed calls are not re-executed during replay but are taken from the journal. Exactly-once cannot be promised.
2. Effect protocol: write intent → execute → write receipt. An intent without a receipt during recovery: `Pure`, `ReadOnly`, `Idempotent` are repeated, and `NonIdempotent` produces `Interrupt(UnknownOutcome)`.
3. Writes are synchronous (WAL with group commit). Do not introduce `async/exit` modes until measurements show the need.
4. Resume: load the snapshot, replay the journal tail, run the unfinished node. The node restarts from the beginning, but its completed effects are served from the journal, which eliminates the main pain point of LangGraph with pre-`interrupt` code.
5. The interruption ID is derived deterministically from `(run, node, effect_seq)`. There is no positional matching.
6. `graph_hash` check on resume: a mismatch is an explicit refusal unless there is explicit permission.
7. Fork inherits the journal up to `fork_seq`, the boundary is bound to a tool-call-safe point, external effects are marked as completed, and the working tree is restored from the snapshot.
8. A checkpoint is data: no code paths or callbacks in the journal.
9. Build a conformance suite for the `Store` trait from day one, even with a single backend.

#### What is built on top of the core

| Feature | Implementation |
|---|---|
| Agent loop | built-in `Graph` from `model` nodes and `tools` |
| Handoff | a tool that returns `Transition::Goto`, with a history filter |
| Sub-agent | `Agent` as `Tool` or as a nested `Node` with its own `ns` |
| Parallel research | `Transition::Fan` and join with a reducer |
| Guardrails | `Capability` at three levels: input, tool, output. For `NonIdempotent`, blocking. |
| Memory | `Capability` over ZeroAIMemory. The journal is not the same as memory. |
| Compaction | `Capability` in the spirit of Observational Memory, especially for small contexts. |
| Periodic tasks | durable timer as `Interrupt(Timer)` plus a scheduler |
| Tracing | project the journal into OTel with `gen_ai.*` attributes behind a feature flag. The conventions are still Development, so isolate the mapping. |
| Evals and arena | cassettes and journal replay, benchmarks as a runner over `Agent` |
| Protocols | Separate crate adapters. |

#### What not to do.

- Pregel channels in all their variety: one state type with `Patch` and a join reducer covers the need.
- GroupChat, roles, and "commands" as primitives.
- YAML/DSL and a visual editor in the core.
- An abstraction over Temporal, DBOS, and other engines.
- Three durability modes at the start.
- Parallel guardrails by default.
- Static `interrupt_before/after` as a HITL mechanism.
- A separate "Memory" class for dialogue history.
- A custom tracing schema as the only one.
- ECS core.
- `Sampling` calls from MCP servers (deprecated).

#### Implementation order and dependencies.

1. `Journal`, `Store` on SQLite, `Effect`, conformance tests.
2. `Model` (start with the OpenAI-compatible protocol and local models), `Tool`, built-in loop.
3. `Interrupt` and resume, then `Capability`.
4. `AgentEvent` and the AG-UI adapter, then the web UI.
5. `Graph`, fork, working tree snapshots.
6. MCP client on `rmcp`, relay on A2A semantics, ACP.

By dependencies: take protocol crates (`rmcp`, `a2a-lf`, `agent-client-protocol`) rather than frameworks. Consider `rig-core` only as an optional provider layer behind its own trace `Model`: it stays at 0.x and the project has shifted toward a coding agent on Bevy.

### Gaps
- `effect()` ergonomics in Rust: generics plus serializability plus `async_trait`, macros are possible. A prototype is needed. `Tool<D>` type erasure down to `DynTool<D>` will require a separate decision.
- There is no performance data on the SQLite journal under parallel research load. A measurement is needed before dropping the `async` mode.
- The working tree snapshot format for large projects (hidden git-ref vs. CoW) has not been investigated.
- The accuracy of Prompted/Grammar on local models has not been evaluated. This pertains to adjacent research on local models.
- How to use ZeroAIMemory through `Capability` depends on the project's API, which was not examined here.
