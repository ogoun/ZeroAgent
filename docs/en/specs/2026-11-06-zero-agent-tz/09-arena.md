# ZeroAgent specification. Part 09. Benchmark arena

[Documentation](../../../README.md) · **English** · [Русский](../../../specs/2026-11-06-zero-agent-tz/09-arena.md)

Goal: the fastest "try, compare, keep" research cycle. The arena is not a new harness but a statistics and registry layer on top of Harbor. The timing and budget figures are design targets: nothing has been run on our stack yet.

## 1. Architecture

```text
arena try <branch>
   │ ключ эксперимента, выбор набора
   ▼
za-arena ──► Harbor (WSL2, Docker) ──► контейнер задачи
   │              │                     └─ bfg (musl) пишет trajectory.json (ATIF v1.8)
   │              ├─► Inspect AI (мост) AgentDojo, Safety
   │              └─► свои адаптеры (MCPMark, WebArena-Verified…)
   ▼
Инференс-прокси с записью ─► llama-server на хосте
   ▼
Реестр прогонов (SQLite) ─► статистика ─► вердикт, CI, таблица, UI
```

| ID | Requirement | Priority. |
|---|---|---|
| ARN-001 | Harbor is the foundation, Inspect AI is the second channel. HAL is archived, the Terminal-Bench harness is replaced by Harbor. | P1 |
| ARN-002 | Prerequisites: a WSL2 distribution, Docker inside it, data on ext4 in a VHD, GPU access. Windows bugs in Harbor (CRLF, `uv tool install`) are worked around by running in WSL2. | P1 |
| ARN-003 | The `ZeroAgent(BaseInstalledAgent)` class installs a static binary; `--ak skip_install=true`. Alternative: an ACP agent. | P1 |
| ARN-004 | The binary writes ATIF v1.8 with `subagent_trajectories`, metrics, and tokens. | P1 |
| ARN-005 | Inference proxy: log requests and responses, key with a digest of the weights, quant, sampling parameters, and seed; save `usage`. | P1 |
| ARN-006 | Parallelism is tied to inference slots and is fixed in the key. | P1 |
| ARN-007 | Machines behind a relay act as workers through the `ssh` Harbor environment; full parallelism is only possible with your own GPU. | P2 |
| ARN-008 | Token-budget mode instead of minutes: the limits of many benchmarks are calibrated for the cloud. | P1 |
| ARN-009 | LLM judges and simulators on external APIs are not part of the blocking loops. | P1 |
| ARN-016 | The Harbor container isolates the run on its own. Compliance with the project boundary rule is measured as a separate metric across all sets (AC-SEC-2). | P1 |
| ARN-017 | GPU priority: user work > tasks > arena. Starting a user run pauses the arena run. A second GPU and the cloud are not planned (customer decision). CI with a GPU is a self-hosted runner on the workstation. | P1 |
| ARN-018 | Memory snapshots per trial: a separate test instance of ZAM, a copy of the data directory with a pre-issued token (MEM-127). Production memory does not take part in the arena. | P1 |

**Initial investments in order:** Harbor in WSL2 → the `ZeroAgent` class and ATIF → proxy with logging → registry and bootstrap → smoke set → SPRT → MCPMark and WebArena-Verified adapters.

## 2. Sets and priority

Priority is based on expert judgment: the timing is estimated, the signal is a matter of judgment. A first-month experiment is required before the rankings are finalized (ARN-010).

| Rank | Benchmark and mode | Covers | Adapter | Loop |
|---|---|---|---|---|
| 0 | **Custom Windows set**, oracle/nop | Windows, PowerShell, file system, long sessions | Custom | CI |
| 1 | WildClawBench via Harbor | Broad coverage, safety, multimodality | Harbor | Nightly |
| 2 | Terminal-Bench 4.1 CPU (63 tasks), stratified | Terminal, engineering | Harbor | Nightly |
| 3 | τ-bench 2.0 EN (new `tau2-bench` release, not comparable to 1.x) | Dialogue, policy, tools | Python shim | CI-2 |
| 4 | MCPMark easy → standard | MCP client | Adapter | CI-2, nightly |
| 5 | AgentDojo | Injections | Inspect | CI-2 |
| 6 | Memory: LoCoMo → MERIT/MemoryArena → project-specific set | Memory | Harbor + custom | Nightly |
| 7 | HARD-51 + SWE-Bench Pro V2 sample | Code in 3 languages | `locked_*` | Nightly |
| 8 | WebArena-Verified Hard without `wikipedia`, `map` | Browser | Adapter | Nightly |
| 9 | SkillsBench | Skills | Harbor or custom | Weekly |
| 10 | UniClawBench EN | Proactivity | Backend | Weekly |
| 11 | SWE-EVO | Multi-step evolution | Export | Weekly |
| 12 | Long-Horizon TB 2.0, 30-minute cutoff | Long horizon | Harbor patch | On-demand |
| 13 | OSWorld 2.1, offline subset (Epoch verdict: Flawed) | Computer use | `mm_agents` | On-demand |
| 14 | BU Bench V2.1 `local_headless` | Real web | Fork | On-demand |
| 15 | MCP-Universe | Live MCP | Custom | On-demand |

**A method, not a run:** General AgentBench — one agent with all tools against a domain-specific set. This is a mandatory arena factor.

**Outside the regular loop** (agreed with the customer): FrontierCS 2 (cloud only, for the local FrontierCS 1.0 Algorithmic); SWE-bench Verified (contaminated, run once to cross-check against the literature); AgentBench FC (excluded: no unique signal).

**Mapping to the customer list (rank number).** Terminal-Bench: 2. Long-Horizon TB: 12. SWE-Bench Pro V2: 7. τ-bench 2.0: 3. AgentDojo: 5. WebArena-Verified: 8. OSWorld 2.1: 13. BU Bench V2.1: 14. WildClawBench: 1. UniClawBench: 10. SWE-EVO: 11. MCPMark: 4. MCP-Universe: 15. General AgentBench: method.

**Added to the customer list:** memory (LoCoMo, LongMemEval, MemoryArena, MERIT, VibeMemBench, MemDev-Bench, SWE-ContextBench), SkillsBench, search (BrowseComp with recent analogues, WideSearch), economic tasks (GDPval, TheAgentCompany, Vending-Bench 2), CooperBench for the swarm, and Harbor-Index as a ready-made dashboard.

## 3. Run loops

| Loop | Trigger | Budget | Contents | Verdict |
|---|---|---|---|---|
| pre-commit | Locally | < 1 min | Unit tests, ATIF validation, trace checks | Block |
| CI-1 | PR | 5–10 min | Replay of golden traces, oracle/nop, 5–10 Windows tasks with a model stub, prefix hash | Block |
| CI-2 | Merge, GPU free | 20–40 min | Live smoke test of 10–20 tasks | Warning, block on a drop of more than 20 pp or infrastructure errors |
| Nightly | Night | 6–8 h | 50–100 tasks, k=3, in pairs | Non-inferiority gate |
| Weekly | Weekends | 24–48 h | Wide panel k=5, A/A control | Leaderboard |
| On-demand | Hypothesis, release | Days | Long and heavy sets | Manually |
| Cloud burst | Rarely | By budget | Full TB 4.1, FrontierCS 2 | External verification |

| ID | Requirement | Priority. |
|---|---|---|
| ARN-010 | First-month experiment: infrastructure errors, oracle, A/A spread, time per task on our stack, rank refinement | P1 |
| ARN-011 | Changing the base model or server triggers a new baseline and a recalculation of the smoke set | P1 |
| ARN-012 | The smoke set is selected from data: k=5, success rate 20–80 %, stratification, no flaky runs on the oracle, validated on real change pairs | P1 |

## 4. Test design

| ID | Requirement | Priority. |
|---|---|---|
| ARN-020 | The unit of analysis is the task. Comparisons are paired: one task, environment digest, resources, one seed, random order | P1 |
| ARN-021 | The experiment key is frozen: benchmark version, images, agent commit, prompt and schema versions, weights and quantization, server parameters, resources, judge, memory snapshot | P1 |
| ARN-022 | Run a sanity check before each new set: `oracle` and `nop`. A/A at the start provides the noise floor | P1 |
| ARN-023 | CI on differences: bootstrap over tasks preserving strata, 10 000 resamples. Aggregates: IQM, probability of improvement | P1 |
| ARN-024 | Per-task metric: mean over k, dense reward preferred. `k` defaults to 3, 5+ for release | P1 |
| ARN-025 | Stopping: SPRT following the Fishtest pattern or anytime-valid CI. Peeking at the p-value is prohibited. Verdict: accept, reject, "not resolved" | P1 |
| ARN-026 | Regression gate: non-inferiority, lower bound of the difference CI ≥ −m. One primary metric, the rest with Holm correction | P1 |
| ARN-027 | `reward_valid=false` is excluded, its share is gated separately, and it is not counted as zero | P1 |
| ARN-028 | Cost metrics: input tokens, output tokens, cache. GPU-seconds, energy, wall-clock, TTFT, share of time in tools and output, steps, compactions, cost per success, judge cost, list-price equivalent | P1 |
| ARN-029 | Reliability as a separate axis: consistency, predictability, robustness | P2 |
| ARN-030 | Three-layer failure taxonomy: infrastructure (Harbor), behavior (first critical error), integrity (scorer read, spoofing, network). The third layer always invalidates the result. | P1 |
| ARN-031 | Leaderboard: one row is a full key. Compare only entries with the same key. Report CI, k, and the accuracy–price Pareto. There is no single ranking. | P1 |

**Power analysis.** For a paired binary outcome with a disagreement rate d: n ≈ 7,84·(d−Δ²)/Δ² tasks at α=0,05 and power 0,8 (R06 calculation, d is an assumption).

| Δ | d=0,1 | d=0,2 |
|---|---|---|
| 20 pp. | 12 | 31 |
| 10 pp. | 71 | 149 |
| 5 pp. | 306 | 619 |

Conclusion: the smoke set catches breakage, while 3–5 pp improvements show up only in tokens, steps, and dense reward. The harness effect is 5.2 times smaller than the model effect (Harbor-Index), though it reaches up to 18 pp on weak models.

## 5. Speedups

| ID | Replay level | Purpose | Priority. |
|---|---|---|---|
| ARN-040 | Score replay: a new judge on old artifacts | Changing the score | P1 |
| ARN-041 | Response replay: recorded model responses, with tools rerun in a clean container. A cache miss shows that the change affects the model input. | Tool executor, logs | P1 |
| ARN-042 | Prefix-fork: replay up to step N, then run the live model | Compaction, memory | P2 |
| ARN-043 | Trace eval: static analysis over ATIF: loops, repetitions, policy violations, and the share of context in tool output | Quick checks | P1 |

| ID | Requirement | Priority. |
|---|---|---|
| ARN-044 | The run journal is exported as a trace for replay, which gives the arena data for free. | P1 |
| ARN-045 | Cache by full key only. When k>1, spread repeats across seeds, otherwise the CI is falsely narrow. | P1 |
| ARN-046 | Quick control for long tasks: trim the budget and score by intermediate reward. This yields a "better/worse" signal, not a result for the table. | P1 |
| ARN-047 | Prebuilt images and pre-pulled layers | P1 |
| ARN-048 | Agent memory snapshots as experiment artifacts | P1 |

## 6. Memory contribution

Factorial experiment on a single task set.

| Condition | What it provides |
|---|---|
| M0 Memory disabled | Controls |
| M1 Empty, learns within the task | Contribution within an episode |
| M2 Accumulated snapshot | Actual product |
| M3 Oracle injection of verified experience | Upper bound |
| M4 Full history in context | Alternative |
| M5 Snapshot with distortions | Resistance to poisoning |

| ID | Requirement | Priority. |
|---|---|---|
| ARN-050 | Metrics: paired lift M2−M0, capture rate (M2−M0)/(M3−M0), losses M3−M2. Chain: saved → retrieved → applied → helped | P1 |
| ARN-051 | The primary memory gate is steps and tokens with a non-inferiority bound on success. Effects on the solution are small (VibeMemBench +1.1–4.5 pp). | P1 |
| ARN-052 | Memory is a leakage channel between trials. The snapshot is frozen and versioned, and entries are not carried over. | P1 |
| ARN-053 | A task counts as a memory task only if M0 fails and M3 passes. | P1 |
| ARN-054 | Curve over the horizon, at least two history lengths. | P2 |
| ARN-055 | Proprietary "project memory" set: series of related tasks in a single repository in a Windows environment. | P1 |
| ARN-056 | Compatibility with M6 ZAM evaluations (TC-1, TC-2, `xtask ab`): export for comparison | P2 |

## 7. What we explore on the arena

Experiments absent from the literature or where the data is disputed.

| ID | Hypothesis | Metric |
|---|---|---|
| ARN-060 | A/B prompts: tier, core rows, ablation of each block (roles separately) | Success, tokens, control ack latency, cache misses |
| ARN-061 | `success(n_ctx)` curve, lower context bound for code | Success |
| ARN-062 | Swarm on a single GPU versus a single thread | Time, tokens, success |
| ARN-063 | Two levels versus three | Same |
| ARN-064 | Normalization, grammar, re-ask | Repair rate, success |
| ARN-065 | Programmatic calls versus JSON by task class | Tokens, success |
| ARN-066 | Router and ablation | Success, cost |
| ARN-067 | "Data, not instructions" row | AgentDojo |
| ARN-068 | Independent verifier: improves or degrades success (data is disputed) | Success, cost |
| ARN-069 | Speculative decoding | Tokens per second in flight |
| ARN-070 | Models and quants on the target stack | Full panel |

## 8. Self-improvement

| ID | Requirement | Priority. |
|---|---|---|
| ARN-080 | Cycle: collect failures → bounded proposal with a falsifiable prediction → validation on a held-out sample → acceptance with no regressions | P2 |
| ARN-081 | Staged goals: parameters, then prompts and skills, then code via PR | P2 |
| ARN-082 | Judge, tracer, and budgets are read-only and out of reach of changes | P2 |
| ARN-083 | Journal of negative-result experiments in ZAM (`insight experiment`) | P2 |
| ARN-084 | Reward hacking protection: evaluator read audit, test protection | P2 |

## 9. Acceptance criteria

| ID | Criterion |
|---|---|
| AC-ARN-1 | `arena try` produces a verdict overnight with CI of the difference, delta of tokens and time, new failure types, and links to diverging trajectories |
| AC-ARN-2 | The A/A control shows no significant difference at the α level |
| AC-ARN-3 | Replay of golden traces is deterministic |
| AC-ARN-4 | The experiment key fully restores the run conditions |
