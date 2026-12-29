# How to check a model before assigning work

29 December 2026 · [Русский](../../research/2026-12-29-model-connectors.md) · Engineering review for ZeroAgent and ZeroAIMemory

**A model in the catalog can still fail an agent task.** A server may load it with a short context window, lose a tool call ID or return prose where the caller needs structured data. Check the active window and the entire tool call cycle first. Adding provider names to a menu alone cannot resolve these issues.

## Scope

We checked the complete trees of five repositories and selected 190 files covering model connections, dispatch, memory, testing and documentation. Links below point to pinned commits. For HexStrike we examined only the public interface described in its README. This was a static review of selected areas. No external code was executed, ported or added as a dependency. We also tested our own client against an Ollama simulator.

| Project | License at review | Files in tree | Selected |
| --- | --- | ---: | ---: |
| [oritera/Cairn](https://github.com/oritera/Cairn/blob/8e7e0ea67552383851dfcabfba0c4e9c8d007878/cairn/src/cairn/dispatcher/workers/base.py#L18) | AGPL-3.0 | 101 | 19 |
| [Sycun/CyberStrikeAI](https://github.com/Sycun/CyberStrikeAI/blob/bef7cad355517b051801bfc70f8c0ed67b7ac7c2/internal/modelmeta/context.go#L126) | Apache-2.0 | 1,954 | 29 |
| [0x4m4/hexstrike-ai](https://github.com/0x4m4/hexstrike-ai/blob/d689933ff579d839c676c82b231f8e98326c5f04/README.md#L494) | MIT | 14 | 1 |
| [vxcontrol/pentagi](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/openaicompat/openaicompat.go#L21) | MIT | 1,785 | 74 |
| [BaaRai/ARTEX](https://github.com/BaaRai/ARTEX/blob/80e73dab1ab3dfe7ca3b6fc9d2d9f9592e768091/llmpolicy/policy.go#L96) | AGPL-3.0 | 2,888 | 67 |

We compared the published versions available before the experiment. ZeroAgent 0.0.17 has [11 backend types](https://github.com/ogoun/ZeroAgent/blob/v0.0.17/crates/za-llm/src/caps.rs#L178) and [three wire formats](https://github.com/ogoun/ZeroAgent/blob/v0.0.17/crates/za-llm/src/caps.rs#L11), [llama.cpp probing](https://github.com/ogoun/ZeroAgent/blob/v0.0.17/crates/za-llm/src/probe.rs#L422), [a queue](https://github.com/ogoun/ZeroAgent/blob/v0.0.17/crates/za-llm/src/gateway.rs#L16), [Retry-After handling and circuit breaking](https://github.com/ogoun/ZeroAgent/blob/v0.0.17/crates/za-llm/src/resilience.rs#L23). ZeroAIMemory 0.0.45 supports [Chat Completions and Anthropic Messages](https://github.com/ogoun/ZeroAIMemory/blob/v0.0.45/crates/zam-server/src/works/model.rs#L669), [llama.cpp slot detection](https://github.com/ogoun/ZeroAIMemory/blob/v0.0.45/crates/zam-server/src/works/props.rs#L1) and [slot reservation for preprocessing](https://github.com/ogoun/ZeroAIMemory/blob/v0.0.45/crates/zam-server/src/preprocess/client.rs#L222). The two products serve different purposes. They can share test cases and definitions of the fields.

## Findings by project

### Cairn — manage workers independently of the conversation

The [driver](https://github.com/oritera/Cairn/blob/8e7e0ea67552383851dfcabfba0c4e9c8d007878/cairn/src/cairn/dispatcher/workers/base.py#L18) separates preparation, readiness, execution and extraction of the session identifier and result. [Startup checks](https://github.com/oritera/Cairn/blob/8e7e0ea67552383851dfcabfba0c4e9c8d007878/cairn/src/cairn/dispatcher/runtime/startup_healthcheck.py#L25) use bounded concurrency. A [heartbeat lease](https://github.com/oritera/Cairn/blob/8e7e0ea67552383851dfcabfba0c4e9c8d007878/cairn/src/cairn/dispatcher/runtime/heartbeat.py#L23) tracks a worker. [Fact references](https://github.com/oritera/Cairn/blob/8e7e0ea67552383851dfcabfba0c4e9c8d007878/cairn/src/cairn/server/services.py#L79) are checked within their project.

**Application.** For external CLIs, bind workers to projects and tasks separately from HTTP profiles. Show distinct states for process availability, model readiness and verified tools. Failure of an optional helper should leave the main model available. Check ownership and revision on reconnect and log a reason code without raw stderr.

### CyberStrikeAI — fit the work to the local server

The [Ollama probe](https://github.com/Sycun/CyberStrikeAI/blob/bef7cad355517b051801bfc70f8c0ed67b7ac7c2/internal/modelmeta/context.go#L126) distinguishes the loaded window from model parameters and maximum capacity. For [llama.cpp](https://github.com/Sycun/CyberStrikeAI/blob/bef7cad355517b051801bfc70f8c0ed67b7ac7c2/internal/modelmeta/context.go#L244) the meaning of the per-slot window matters. Dividing a per-slot value by the number of slots again would understate the budget. The [economy profile](https://github.com/Sycun/CyberStrikeAI/blob/bef7cad355517b051801bfc70f8c0ed67b7ac7c2/internal/config/context_profile.go#L162) reduces visible tools and result size. The project handles [forced tool choice with reasoning](https://github.com/Sycun/CyberStrikeAI/blob/bef7cad355517b051801bfc70f8c0ed67b7ac7c2/internal/openai/reasoning_tool_choice_compat.go#L13), [headers on redirects](https://github.com/Sycun/CyberStrikeAI/blob/bef7cad355517b051801bfc70f8c0ed67b7ac7c2/internal/openai/header_redirect.go#L15) and [authoritative text snapshots during streaming](https://github.com/Sycun/CyberStrikeAI/blob/bef7cad355517b051801bfc70f8c0ed67b7ac7c2/internal/openai/sse_progress.go#L3) separately.

**Application.** Recheck the window when the loaded model changes. Keep the goal, constraints, confirmed decisions, current step and links to source results under a tight budget. Fetch infrequent tool schemas on demand and keep them discoverable. Change reasoning options only for a tested combination of server and model. When reconnecting, replace streamed text with a newer complete snapshot, avoiding duplicate fragments.

### HexStrike — show readiness per tool

The [service description](https://github.com/0x4m4/hexstrike-ai/blob/d689933ff579d839c676c82b231f8e98326c5f04/README.md#L494) lists availability checks, an LRU cache and progress reporting. This gives us ideas for displaying tool status. We found no basis for treating this as a ready-made model provider.

**Application.** Show available capabilities, last check and reason for failure in the agents view. Cache only safe reads with a short lifetime. Scope the cache to project, user, node, permission revision and tool version. Invalidate entries when access changes. A cached result cannot establish that an action took place.

### PentAGI — test a profile in its assigned role

The [shared adapter](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/openaicompat/openaicompat.go#L21) accepts provider-specific settings, including tool call ID format. Examples include [DeepSeek](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/deepseek/deepseek.go#L70), [GLM](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/glm/glm.go#L70), [Kimi](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/kimi/kimi.go#L70), [MiniMax](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/minimax/minimax.go#L70) and [Qwen](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/qwen/qwen.go#L70). There are dedicated implementations for [Gemini](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/gemini/gemini.go#L1) and [Bedrock](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/bedrock/bedrock.go#L1). [Ollama](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/ollama/ollama.go#L103) prefers declared capabilities over name hints. [Role checks](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/tester/capability.go#L9) use the actual request settings. [Budget calculation](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/provider/limits.go#L45) includes tool schemas and room for the answer. [Provider failover](https://github.com/vxcontrol/pentagi/blob/bfe9bf15a5748c71d265cad6c1ef8eab293ce98b/backend/pkg/providers/provider/failover.go#L25) accounts for cancellation and deadlines.

**Application.** Start by describing small differences among providers using existing protocols. Test the output limit field, reasoning settings, argument format, result ID and structured response. A new protocol or authentication method needs its own adapter. When saving a profile, show capabilities as declared, verified or unknown. Make generation tests explicit so that opening settings cannot spend paid tokens.

### ARTEX — recover from an interruption

[Option selection](https://github.com/BaaRai/ARTEX/blob/80e73dab1ab3dfe7ca3b6fc9d2d9f9592e768091/llmpolicy/policy.go#L96) accounts for the address and path boundaries. [Profile backoff](https://github.com/BaaRai/ARTEX/blob/80e73dab1ab3dfe7ca3b6fc9d2d9f9592e768091/llmpool/health.go#L18), [stream failover before meaningful output](https://github.com/BaaRai/ARTEX/blob/80e73dab1ab3dfe7ca3b6fc9d2d9f9592e768091/llmpool/pool.go#L86) and [separate header and inter-chunk timeouts](https://github.com/BaaRai/ARTEX/blob/80e73dab1ab3dfe7ca3b6fc9d2d9f9592e768091/agent/llm_timeout.go#L63) help describe failures accurately. [Telemetry](https://github.com/BaaRai/ARTEX/blob/80e73dab1ab3dfe7ca3b6fc9d2d9f9592e768091/llmrec/context_telemetry.go#L33) records the sizes of request sections without their contents. An [automatic checkpoint](https://github.com/BaaRai/ARTEX/blob/80e73dab1ab3dfe7ca3b6fc9d2d9f9592e768091/agent/auto_checkpoint.go#L38) preserves unfinished intent even without a model reply. [Compaction](https://github.com/BaaRai/ARTEX/blob/80e73dab1ab3dfe7ca3b6fc9d2d9f9592e768091/agent/compaction.go#L516) rechecks inputs before replacing old entries.

**Application.** ZeroAgent already has a [session snapshot](https://github.com/ogoun/ZeroAgent/blob/v0.0.17/crates/za-memory/src/snapshot.rs#L13) and [freshness checks](https://github.com/ogoun/ZeroAgent/blob/v0.0.17/crates/za-memory/src/snapshot.rs#L137). ZeroAIMemory has [tasks with ownership and next steps](https://github.com/ogoun/ZeroAIMemory/blob/v0.0.45/crates/zam-store/src/tasks.rs#L3). Test them together under interruption. If the model could not record an outcome, preserve the reason, recent action IDs, confirmed results and next step in the same task. Reconcile an unknown result with the worker before taking further action. Never automatically replay a side effect. Rebuild summaries only from matching source revisions.

## Ollama experiment

The original [Ollama profile](https://github.com/ogoun/ZeroAgent/blob/v0.0.17/crates/za-llm/src/probe.rs#L218) used a [catalog check](https://github.com/ogoun/ZeroAgent/blob/v0.0.17/crates/za-llm/src/probe.rs#L693) that could confuse the theoretical maximum with the loaded window. We ran a local HTTP simulator with two models. The first entry in `GET /v1/models` was unrelated. [GET /api/ps](https://docs.ollama.com/api/ps) reported 8,192 tokens for the selected `fixture:8b`. Each `bfg models probe example --json` invocation used a fresh profile. We checked `facts.context_tokens`, its source and the list of requests.

| Catalog | User limit | 0.0.17 | Separate change after the 0.0.18 candidate |
| ---: | ---: | ---: | ---: |
| unknown | none | 8,192 estimated | 8,192 reported |
| 65,536 | none | 65,536 | 8,192 |
| 65,536 | 4,096 | 4,096 | 4,096 |
| 8,192 | 65,536 | 65,536 | 8,192 |

Two of the four original estimates exceeded the loaded window. The experimental version produced all four expected values. It issued two GET requests only. The additional check requires a direct, keyless local connection at `/v1` without a proxy and an exact catalog match. It accepts a unique loaded entry. A 750 ms timeout, unknown window or ambiguity preserves the previous estimate. This change **is outside 0.0.18**. The test measures neither response quality nor inference speed or token savings.

## Local Muse Glimmer 1.5 checks

We ran ZeroAgent 0.0.18 on Windows with Muse Glimmer 1.5 30B through llama.cpp. The server provided one slot with a 131,072-token context. Each experiment used isolated profiles.

- **Web.** Asked to find the official documentation for `git status` online, the model chose the search tool and found [the Git manual](https://git-scm.com/docs/git-status). A paraphrase about `--short` did not pass verbatim quote verification. An explicit request for a quotation produced one verified passage out of one in 16.8 seconds including search and generation.
- **Memory.** Two projects on an isolated ZeroAIMemory 0.0.45 server had records with identical titles and different random codes. The model returned only the intended project's code for two phrasings. In a separate test, `--memory --mode ask` created a completed task. From a different folder and a fresh profile linked to the same project, `--memory-read --mode read-only` retrieved the exact code without creating a second task. Attempting to write the initial task in read-only mode left no record. The next process could not recall that fact.
- **General chat.** In 0.0.18, `/chat` omitted the host description. The model could not name the agent even after a follow-up. In a separate build with a short built-in guide, the same model identified ZeroAgent, the build version, features and general chat limits in both the terminal and browser. This change came after 0.0.18.

These are small, scenario-specific checks. Reliability and token savings require a series of comparable tasks.

## How to evaluate further changes

1. **Model contract.** Request one harmless tool in a controlled task, match its ID, return the result and validate the final structure. Repeat with a broken stream, unknown capability, timeout and cancellation. Require exactly one execution on success, a correct answer or a specific reason for unavailability.
2. **Shared memory.** Interrupt two independent tasks in the same project at different stages. Repeat after changing models, reconnecting and updating a fact concurrently. Check restoration of each step, repeated questions with known answers, duplicate actions and cross-task interference. Add a second project with similar names to check isolation.
3. **Quality and cost.** Use held-out Russian and English tasks to compare the baseline, tool schema selection and selection with memory. Pin the model, template, window, server, versions and budgets. Run cold and warm trials separately. Track correct results and calls, retries, time to result and measured input, cached and output tokens across all workers. Report the share of missing measurements. Compare costs on matched successful tasks and report failure rates separately.
