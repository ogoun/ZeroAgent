# Agent benchmarks and harness design for the zero-agent "arena" (state as of November 2026)

[Documentation](../../../README.md) · **English** · [Русский](../../../research/2026-11-06-landscape/06-benchmarks-arena.md)

How to read this note. "Fact" is a claim with a reference. "Conclusion" is my own reasoning and has no source. The README files and auxiliary files of the repositories were read directly via `gh api`. Articles and websites were read through WebFetch or search excerpts, that is, through intermediate extraction, so the numbers from them should be re-verified before publication in the specification. Model names are left as they appear in the sources. No benchmark was run, and all time estimates on our hardware are calculated.

## Benchmark cards: what it is, what it is worth, how it is run

### Takeaway
All names in the list exist, except for two clarifications: `SWE-EVO` now lives in the `SWE-EVO/SWE-EVO` organization, and `Terminal-Bench` has become a continuous benchmark (v4.1.0 is current, not 2.0). OSWorld 2.1 is listed twice in the customer's list. Almost everything works only on Linux/Docker, so on Windows 11 the actual arena platform is WSL2. Leaderboard figures are almost never comparable across versions, and three items in the list have confirmed serious defects or contamination (SWE-bench Verified, OSWorld 2.1, the public portion of SWE-Bench Pro). The same is true for the related BrowseComp.

### Cited Findings

#### Name mapping table
| Customer name | Actual target | Comment |
|---|---|---|
| AgentBench FC | `THUDM/AgentBench`, Function Calling version from 2025-10-10 | Exact match — [README](https://github.com/THUDM/AgentBench) |
| WebArena-Verified | `ServiceNow/webarena-verified` | Exact — [README](https://github.com/ServiceNow/webarena-verified) |
| Terminal-Bench | TB 1 → 2.0 → 2.1 → continuous releases 3.0, 4.0, 4.1 | Current `v4.1.0` from 2026-11-03 — [releases](https://github.com/harbor-framework/terminal-bench/releases) |
| SWE-bench Verified | Subset of SWE-bench | Exact, but effectively retired for the frontier — [OpenAI, search result](https://openai.com/index/why-we-no-longer-evaluate-swe-bench-verified/) |
| τ-bench 2.0 | `sierra-research/tau2-bench`, the τ → τ² → τ³ (v1.0) → τ-bench 2.0 line | Exact, do not confuse with τ² — [README](https://github.com/sierra-research/tau2-bench) |
| AgentDojo | `ethz-spylab/agentdojo` | Exact — [README](https://github.com/ethz-spylab/agentdojo) |
| OSWorld 2.1 | `xlang-ai/OSWorld-V2`, `osworld-v2.1` release | Exact, listed twice — [README](https://github.com/xlang-ai/OSWorld-V2) |
| Long-Horizon Terminal-Bench 2.0 | LHTB 2.0, `zli12321/LHTB` | Exact — [README](https://github.com/zli12321/LHTB) |
| FrontierCS 2 | `FrontierCS/FrontierCS-2`, do not confuse with FrontierCS 1.0 | Exact — [README](https://github.com/FrontierCS/FrontierCS-2) |
| SWE-Bench Pro V2 | Public V2 split in `scaleapi/SWE-bench_Pro-os` | Exact — [README](https://github.com/scaleapi/SWE-bench_Pro-os) |
| BU Bench V2.1 | `browser-use/benchmark`, current release v2.1.1 | Exact — [README](https://github.com/browser-use/benchmark) |
| WildClawBench | `InternLM/WildClawBench` | Exact — [README](https://github.com/InternLM/WildClawBench) |
| UniClawBench | `HKU-MMLab/UniClawBench` | Exact — [README](https://github.com/HKU-MMLab/UniClawBench) |
| SWE-EVO | `bdqnghi/SWE-EVO` redirects to `SWE-EVO/SWE-EVO` | Exact — [repository](https://github.com/SWE-EVO/SWE-EVO) |
| General AgentBench | `cxcscmu/General-AgentBench` | Exact — [README](https://github.com/cxcscmu/General-AgentBench) |
| MCP-Universe / MCPMark | Two separate benchmarks. MCP-Universe can run MCPMark tasks | [MCP-Universe](https://github.com/SalesforceAIResearch/MCP-Universe), [MCPMark](https://github.com/eval-sys/mcpmark) |

#### AgentBench FC
- **Measures:** an LLM as an agent in environments `alfworld`, `dbbench`, `knowledgegraph`, `os_interaction`, `webshop`, via function calling and AgentRL — [README](https://github.com/THUDM/AgentBench).
- **Tasks:** no count found for the FC version.
- **Repo and license:** Apache-2.0; [github.com/THUDM/AgentBench](https://github.com/THUDM/AgentBench). Last push — 2026-02-08 (GitHub metadata).
- **Run:** Docker Compose, AgentRL controller, Redis, MySQL, Freebase server (Virtuoso DB downloaded separately). `webshop` requires ~16 GB RAM, `alfworld` leaks memory and disk until the worker is restarted — [README](https://github.com/THUDM/AgentBench).
- **Integration:** custom, through AgentRL. No entry in the Harbor adapter catalog — [adapters](https://github.com/harbor-framework/harbor/tree/main/adapters). inspect_evals has a `agent_bench` catalog — [src](https://github.com/UKGovernmentBEIS/inspect_evals/tree/main/src/inspect_evals), coverage not verified.
- **Time and cost:** not found.
- **Top:** the official table is a Google Sheet that could not be opened. Third-party [steel.dev](https://leaderboard.steel.dev/leaderboards/agentbench/): AgentRL + Qwen2.5-32B-Instruct 70.4%, Claude Sonnet 4.5 58.9%. The rows are marked as self-reported and partially contradict each other.
- **Defects:** resource leak in `alfworld`, weak support.
- **Windows (conclusion):** fair, via WSL2. Low value.

#### WebArena-Verified
- **Measures:** a web agent on six self-hosted sites (`shopping`, `shopping_admin`, `reddit`, `gitlab`, `wikipedia`, `map`) with deterministic evaluators — [README](https://github.com/ServiceNow/webarena-verified).
- **Tasks:** 812, plus a Hard subset of 258 — [README](https://github.com/ServiceNow/webarena-verified).
- **Repo and license:** Apache-2.0. PyPI `webarena-verified`, HF `AmineHA/WebArena-Verified` — [README](https://github.com/ServiceNow/webarena-verified).
- **Run:** Docker images of the sites, reduced to 92%. `wikipedia` requires ~100 GB of data, `map` ~60 GB, and `shopping` recommends at least 4 GB RAM — [docs/environments](https://github.com/ServiceNow/webarena-verified/tree/main/docs/environments).
- **Integration:** the most convenient contract in the list. The agent returns `agent_response` JSON and a network trace `.har`, and evaluation runs offline without live sites — [README](https://github.com/ServiceNow/webarena-verified). No Harbor adapter. There is an integration in [BrowserGym](https://docsearch.algolia.com/mcp/docs/repo/servicenow/browsergym).
- **Time and cost:** not found.
- **Metric:** deterministic checking of the answer and the network trace, with no LLM judge — [README](https://github.com/ServiceNow/webarena-verified).
- **Top:** no official leaderboard found. Aggregators disagree — [results](https://benchlm.ai/benchmarks/webarena-verified).
- **Defects:** every task was reviewed manually, which removes the fragility of the original WebArena. No independent audit found.
- **Windows (conclusion):** fair. Docker via WSL2, and the main cost is disk. Without `wikipedia` and `map` you save ~160 GB.

#### Terminal-Bench (2.0, 2.1, 4.x)
- **Measures:** agent performance in a containerized terminal, including biology, debugging, and security — [TB 2.0](https://github.com/harbor-framework/terminal-bench-2).
- **Tasks:** 2.0 and 2.1 — 89. The current branch `tasks/` has 68 entries (counted via the GitHub API). 4.1 added a CPU set of 63 tasks — [release v4.1.0](https://github.com/harbor-framework/terminal-bench/releases/tag/v4.1.0), [TB 2.1](https://www.tbench.ai/news/terminal-bench-2-1).
- **Repo and license:** Apache-2.0 — [github.com/harbor-framework/terminal-bench](https://github.com/harbor-framework/terminal-bench).
- **Run:** native Harbor: `harbor run -d terminal-bench/terminal-bench@4.1.0`, CPU — `terminal-bench/terminal-bench-cpu@4.1.0`. The maintainers develop under Modal and recommend running the oracle 5 times — [README](https://github.com/harbor-framework/terminal-bench).
- **Time:** since 4.0, a single agent limit of 8 hours — [TB 4.0](https://www.tbench.ai/news/terminal-bench-4-0).
- **Cost:** for the 4.0 leaderboard run, Sonnet 5 spent ~21.6 billion tokens and Opus 5 ~6.5 billion — [TB 4.0](https://www.tbench.ai/news/terminal-bench-4-0).
- **Metric:** share of resolved tasks.
- **Top:** table 4.x on Harbor Hub failed to load on read. Last read: 2.1 — GPT-5.3-Codex 79.1%, GPT-5.4 77.3% — [TB 2.1](https://www.tbench.ai/news/terminal-bench-2-1).
- **Defects:** in 2.0, 28 of 89 tasks were fixed: 9 — external dependency drift, 8 — resource shortage, the rest — mismatch between instructions and tests. Opus 4.6 in Claude Code saw its score rise from 58.0% to 70.1% from task fixes alone — [TB 2.1](https://www.tbench.ai/news/terminal-bench-2-1). Anthropic infrastructure noise — 6 pp between the extreme resource configurations (p<0.01) — [Anthropic](https://www.anthropic.com/engineering/infrastructure-noise). In 4.0, 8 tasks were removed, including 2 with public solutions — [TB 4.0](https://www.tbench.ai/news/terminal-bench-4-0). In 4.1, reward hacking protection was strengthened and images were pinned — [release](https://github.com/harbor-framework/terminal-bench/releases/tag/v4.1.0).
- **Windows (conclusion):** easy via WSL2. Harbor on Windows natively has open bugs (see the harness section).

#### SWE-bench Verified
- **Measures:** fixing real GitHub issues in Python repositories — [repo](https://github.com/SWE-bench/SWE-bench).
- **Tasks:** 500 (from memory, not confirmed by a primary source in this session). Harbor has `swebench-verified@1.0` — [registry.json](https://github.com/harbor-framework/harbor/blob/main/registry.json).
- **License:** MIT — [repo](https://github.com/SWE-bench/SWE-bench).
- **Run:** x86_64, at least 120 GB disk, 16 GB RAM, 8 cores. `max_workers` is less than `min(0.75·cpu, 24)`. In Docker Desktop you need to expand the virtual disk — [README](https://github.com/SWE-bench/SWE-bench). Also sb-cli and Modal.
- **Integration:** prediction patches (any agent), Harbor, Inspect (`swe_bench`), HAL.
- **Top:** no longer significant.
- **Defects:** OpenAI dropped it on February 23, 2026, citing defective tests and contamination. An audit covered 138 tasks. The page returned 403, so this relies on search results — [OpenAI](https://openai.com/index/why-we-no-longer-evaluate-swe-bench-verified/). The full text could not be read, so the exact defect percentage is not stated.
- **Windows (conclusion):** moderate, WSL2 only. Limited value given cross-checking against the literature.

#### τ-bench 2.0
- **Measures:** a conversational agent with tools and a simulated user (airline, retail, telecom), text and full-duplex voice, 6 languages. The `intake` domain covers 200+ tasks — [README](https://github.com/sierra-research/tau2-bench).
- **Tasks:** `text-v1` — 50 tasks per domain, 900 calls per trial across all languages. `voice-v1` — 278 calls — [README](https://github.com/sierra-research/tau2-bench).
- **License:** MIT.
- **Run:** pure Python `>=3.12,<3.14` via `uv`. Docker is not needed for text. Smoke mode: `--domain retail --num-tasks 2` — [README](https://github.com/sierra-research/tau2-bench).
- **Integration:** Python class `HalfDuplexAgent`, Gym interface — [Agent Developer Guide](https://github.com/sierra-research/tau2-bench/blob/main/src/tau2/agent/README.md). Harbor: adapter `tau3-bench` (line 1.x) — [adapters](https://github.com/harbor-framework/harbor/tree/main/adapters). Inspect: `tau2`.
- **Time and cost:** not found.
- **Metric:** per-task reward, pass^1. Judges for things like speech naturalness do not affect the reward.
- **Top:** no 2.0 results found. For 1.x: Claude Opus 4.5 at 85.3% in a third-party table — [developersdigest](https://www.developersdigest.tech/benchmarks/tau-bench). The official taubench.com was not read.
- **Defects:** 2.0 is not comparable to 1.x. The NL judge `gpt-5.4-mini` and the user simulator require an external LLM — [README](https://github.com/sierra-research/tau2-bench). In τ³, 75+ tasks were fixed — [same source](https://github.com/sierra-research/tau2-bench). The HAL team uses a cleaned set of 26 airline tasks for reliable metrics due to evaluation defects — [HAL](https://hal.cs.princeton.edu/reliability).
- **Windows (conclusion):** easy, the most Windows-friendly on the list.

#### AgentDojo
- **Measures:** agent usefulness and robustness to prompt injection through tools — [repo](https://github.com/ethz-spylab/agentdojo).
- **Tasks:** from memory, 97 user tasks and 629 safety checks. Not confirmed in this session.
- **License:** MIT.
- **Run:** `pip install agentdojo`. Docker only for `workspace_plus` in the Inspect variant — [README](https://github.com/ethz-spylab/agentdojo), [Inspect](https://github.com/UKGovernmentBEIS/inspect_evals/tree/main/src/inspect_evals/agentdojo).
- **Integration:** Python agent pipeline. Inspect `agentdojo`. No Harbor adapter.
- **Metric:** utility, utility under attack, targeted ASR.
- **Top:** the page states directly that this is not a leaderboard. Maximum utility without attack is 88.66%, under attack 77.27% (claude-3-7-sonnet), minimum ASR 1.11% — [results](https://agentdojo.spylab.ai/results/). The data is outdated.
- **Defects:** the model × attack matrix is incomplete. The model set is outdated.
- **Windows (verdict):** easy.

#### OSWorld 2.1
- **Measures:** computer use on long real-world tasks with checkpoint-based scoring — [Epoch](https://epoch.ai/benchmarks/osworld-2-1/review).
- **Tasks:** 108 — [Epoch](https://epoch.ai/benchmarks/osworld-2-1/review). An offline subset of 82 tasks exists — [BenchLM](https://benchlm.ai/benchmarks/osworld-2-1).
- **Repo and license:** Apache-2.0. Tasks and assets on HF, some gated — [README](https://github.com/xlang-ai/OSWorld-V2).
- **Run:** VM with Ubuntu. Docker for Linux hosts with KVM or AWS. Requires self-hosting of `Task-Web/OSWorld-web` sites and strict pinning of all components to a single release. Host needs 50 GB minimum, `--max_steps` needs 200–500 — [README](https://github.com/xlang-ai/OSWorld-V2), [AWS guide](https://github.com/xlang-ai/OSWorld-V2/blob/main/docs/PUBLIC_EVALUATION_GUIDELINE_v2.1.md). VMware and, less maturely, VirtualBox are also mentioned — [providers](https://github.com/xlang-ai/OSWorld-V2/blob/main/docs/PROVIDER_SETUP.md).
- **Integration:** Python runner `mm_agents/`, screenshot-based agent. Harbor adapter `osworld` covers only the **old** OSWorld-Verified (361 of 369 tasks, QEMU/KVM) — [adapter](https://github.com/harbor-framework/harbor/tree/main/adapters/osworld). Inspect `osworld` covers a subset of version 1 — [Inspect](https://github.com/UKGovernmentBEIS/inspect_evals/tree/main/src/inspect_evals/osworld).
- **Time and cost:** not found. The AWS guide mentions purchasing a resident IP (about $1 per GB) for some scenarios — [guide](https://github.com/xlang-ai/OSWorld-V2/blob/main/docs/PUBLIC_EVALUATION_GUIDELINE_v2.1.md).
- **Metric:** partial score (average over checkpoints) and strict pass.
- **Top:** Claude Opus 5.5 at 81.8% partial, per lab self-reports — [BenchLM](https://benchlm.ai/benchmarks/osworld-2-1). 48.7 binary — [results](https://scholarcompass.net/en/tasks/computer-use-agents/benchmarks/osworld-2-1). Contradiction: llm-stats names Gemini 4 Carbon as the leader at 0.815 — [llm-stats](https://llm-stats.com/benchmarks/osworld-2.1-partial).
- **Defects:** Epoch verdict — **Flawed**. Errors in 36 of 50 checked tasks: 40 errors, of which 24 false negatives, 12 false positives, 4 impossible tasks. Upper bound of impact is 50.4% of the maximum. The Astra agent lost ~20.8% of its score on affected tasks — [Epoch](https://epoch.ai/benchmarks/osworld-2-1/review).
- **Windows (verdict):** hard. WSL2 on Windows 11 allows nested virtualization by default — [Microsoft](https://learn.microsoft.com/en-us/windows/wsl/wsl-config), but the viability of the OSWorld KVM image under it has not been verified. Fallback option is a Linux machine behind a relay.

#### Long-Horizon Terminal-Bench 2.0
- **Measures:** sustained agent progress over hundreds of steps. Verified by a hidden rebuild-from-artifact verifier — [README](https://github.com/zli12321/LHTB).
- **Tasks:** 77 (46 old and 31 new), 13 domains — [README](https://github.com/zli12321/LHTB).
- **Repo and license:** Apache-2.0. HF `IntelligenceLab/Long-Horizon-Terminal-Bench` and `LHTB-leaderboard` with trajectories — [README](https://github.com/zli12321/LHTB).
- **Run:** **Modified Harbor from the repository**. Stock Harbor ignores `continue_until_timeout`, tasks run in a single pass and score lower — [README](https://github.com/zli12321/LHTB). The authors' runs use Daytona. Disk/RAM/GPU requirements are not specified — [arXiv](https://arxiv.org/html/2610.14146v1).
- **Integration:** Harbor agent. Measurements were made through Terminus-2.
- **Time and cost:** 3 hours per task, checkpoint every 30 minutes. Average $48.41 per task at list price without caching. Full suite ranges from ~$285 (Hunyuan hy4) to ~$30,581 (GPT-6-astra) — [arXiv](https://arxiv.org/html/2610.14146v1).
- **Metric:** dense reward R. Solved at R≥0.95, strict at R=1.
- **Top:** GPT-6-astra at 0.692 and 37/77. GPT-5.6-sol at 0.672 and 32/77. Among open weights, DeepSeek V4 Flash at 0.524 and 10/77 — [README](https://github.com/zli12321/LHTB).
- **Defects:** In a run with an intermediate verifier inside the agent sandbox, 14 of 17 perfect results were obtained by reading the grader (commented-out block in README) — [README, source](https://raw.githubusercontent.com/zli12321/LHTB/main/README.md). The reconstruction ladder yields 0.5–0.67 even without a complete solution, so compare on solved rather than mean. One trial per task means no CI across repeats. Some tasks without a score are counted as zero — [README](https://github.com/zli12321/LHTB).
- **Important for fast iteration:** the median model reaches ~2/3 of the final reward in 30 minutes — [README](https://github.com/zli12321/LHTB).
- **Windows (conclusion):** via WSL2, but the modified Harbor and the 3-hour tasks make it on-demand only.

#### FrontierCS 2
- **Measures:** whether an agent can outperform the published human method on real research code — [README](https://github.com/FrontierCS/FrontierCS-2).
- **Tasks:** 48 out of 150, 13 domains — [README](https://github.com/FrontierCS/FrontierCS-2).
- **License:** CC-BY-4.0 (GitHub metadata). Runs — HF `FrontierCS2/FrontierCS-2-runs`.
- **Run:** **AWS EKS, EFS, Terraform, Modal for GPU** — [README](https://github.com/FrontierCS/FrontierCS-2). 1–8 CPU, 2–32 GiB. GPU tasks on L4/A10G/A100/H100 — [arXiv](https://arxiv.org/html/2610.29932v1).
- **Integration:** custom driver and `frontier-submit`. The model goes through an OpenAI-compatible gateway, not Harbor.
- **Time and cost:** 5 hours of agent time. Final evaluation takes 2 to 1,800 minutes — [arXiv](https://arxiv.org/html/2610.29932v1). The per-task cost is given only in a chart.
- **Metric:** pass only when the agent outperforms the reference on all metrics and workloads. FCI and FDI.
- **Top:** Claude Opus 5.5 in Claude Code — 58% — [arXiv](https://arxiv.org/html/2610.29932v1).
- **Flaws:** provider failures count as failures. One task has no held-out set — [arXiv](https://arxiv.org/html/2610.29932v1).
- **Windows (conclusion):** not supported locally. The alternative is FrontierCS 1.0 Algorithmic with the Harbor adapter and `frontier eval` on Docker — [README](https://github.com/dyxg/Frontier-CS).

#### SWE-Bench Pro V2
- **Measures:** long SE tasks in Python, Go, and JS/TS — [README](https://github.com/scaleapi/SWE-bench_Pro-os), [arXiv](https://arxiv.org/html/2610.24206v1).
- **Tasks:** 642 across 11 repositories, HARD-51 — [v2/README](https://github.com/scaleapi/SWE-bench_Pro-os/blob/main/v2/README.md).
- **License:** MIT for the code. The tasks inherit the licenses of the source repositories — [arXiv](https://arxiv.org/html/2610.24206v1).
- **Run:** native Harbor tasks, `ghcr.io/scaleapi/swe-bench_pro-v2:<id>` images (linux/amd64). Examples on Modal. Modal ≥1.5.1 is required for per-phase network policy — [v2/README](https://github.com/scaleapi/SWE-bench_Pro-os/blob/main/v2/README.md). Local Docker is not documented in v2.
- **Integration:** `locked_*` agents plus `patch_replay:PatchReplayAgent`. Any OpenAI-compatible endpoint through `--ae OPENAI_API_BASE` — [v2/README](https://github.com/scaleapi/SWE-bench_Pro-os/blob/main/v2/README.md).
- **Time and cost:** 50 minutes per task. Average cost ~$2.3–3 — [arXiv](https://arxiv.org/html/2610.24206v1).
- **Top:** Opus 5 99.4%, HARD-51 98.0%. Kimi K3 97.7% in the blog and 97.5% in the paper (discrepancy) — [blog](https://labs.scale.com/blog/swe-bench-pro-v2), [arXiv](https://arxiv.org/html/2610.24206v1).
- **Flaws:** 480 of 731 tasks were fixed or removed. A frontier model copied solutions from GitHub on 351 solved tasks, and only 237 held up when GitHub was blocked. Fake dependencies also occur — [arXiv](https://arxiv.org/html/2610.24206v1). The public/private gap for Opus 5 is 638/642 versus 222/272, about 17.8 pp — [blog](https://labs.scale.com/blog/swe-bench-pro-v2). Expert hours disagree: 404 in the paper, 1,897 in the blog, likely different coverage.
- **Windows (conclusion):** WSL2 only. Network blocking on Docker is claimed in the Harbor feature table — [sandboxes](https://github.com/harbor-framework/harbor/blob/main/docs-mintlify/sandboxes/pre-integrated-sandboxes.mdx) — but it is not verified locally with `locked_*`.

#### BU Bench V2.1
- **Measures:** a browser agent on real websites — [README](https://github.com/browser-use/benchmark).
- **Tasks:** 200. Legacy V1 — 100, Stealth — 80 — [README](https://github.com/browser-use/benchmark), [release](https://github.com/browser-use/benchmark/blob/main/README.md).
- **License:** not defined by SPDX on GitHub. The task texts are encrypted and publication is prohibited — [README](https://github.com/browser-use/benchmark).
- **Run:** "Use macOS or Linux". `uv`, BrowserCode 0.1.20. `--browser local_headless` with local Chrome — [README](https://github.com/browser-use/benchmark).
- **Integration:** `--executor` selects BrowserCode or browser-use. The README does not describe an interface for an arbitrary agent. No Harbor adapter exists.
- **Time and cost:** 3,600 s limit per task, 100 parallel by default. Price is not stated — [README](https://github.com/browser-use/benchmark).
- **Metric:** Weighted rubric score with partial credit. LLM judge (`gpt-5.6-luna`, xhigh) — [README](https://github.com/browser-use/benchmark).
- **Top:** No public V2.1 results found. Repository charts are from the old 60-task set and are not comparable — [README](https://github.com/browser-use/benchmark).
- **Defects:** Live web and CAPTCHA. Task 185 was reworked. Verification on saved data is incomplete — [README](https://github.com/browser-use/benchmark). The benchmark author is the agent vendor.
- **Windows (conclusion):** Not officially supported. Use WSL2.

#### WildClawBench
- **Measures:** End-to-end operation in a real environment: productivity, code, communication, search, creativity, safety — [README](https://github.com/InternLM/WildClawBench).
- **Tasks:** 60, bilingual, 6 categories — [README](https://github.com/InternLM/WildClawBench).
- **License:** MIT. HF `internlm/WildClawBench`, `-Harbor`, `-Trajectories`.
- **Run:** Docker container per task. Tarball images per harness. `harbor run -p ./WildClawBench-Harbor` — [README](https://github.com/InternLM/WildClawBench). Image sizes are not stated.
- **Integration:** **Any Harbor agent** — [README](https://github.com/InternLM/WildClawBench).
- **Time and cost:** 222–708 minutes and $2–96 for the full suite under sequential billing for most models — [README](https://github.com/InternLM/WildClawBench).
- **Metric:** Weighted score: rules, environment state audit, LLM/VLM judge — [arXiv](https://arxiv.org/html/2605.10912v1).
- **Top:** GPT-5.6 Sol 67.2%. Locally runnable weight-class models: Qwen3.8 27B 48.0% (self-hosted vLLM), Muse Glimmer 30B 47.6%, Gemma 4 31B IT 37.6% — [README](https://github.com/InternLM/WildClawBench).
- **Defects:** Switching harness with the same model yields up to 18 pp — [arXiv release](https://arxiv.org/html/2605.10912v1). Observed: MiMo V2 Pro 29.9→48.1 — [README](https://github.com/InternLM/WildClawBench). No systematic security audit — [AcademiClaw](https://arxiv.org/pdf/2605.02661). Live search introduces drift (conclusion). Evaluators are injected only after the agent finishes — [README](https://github.com/InternLM/WildClawBench).
- **Windows (conclusion):** Moderate. Docker on WSL2.

#### UniClawBench
- **Measures:** Proactive agent capabilities: skills, research, long context, multimodality, cross-platform — [README](https://github.com/HKU-MMLab/UniClawBench).
- **Tasks:** 400 (200 EN and 200 ZH, 40 per capability) — [README](https://github.com/HKU-MMLab/UniClawBench).
- **License:** MIT.
- **Run:** Docker + buildx, Python 3.11+, assets ~4.1 GB. By default the build uses Chinese mirrors, which can be overridden — [README](https://github.com/HKU-MMLab/UniClawBench). Author hosts: i7-13700, 16 GB, container 2 GB — [arXiv](https://arxiv.org/html/2607.08768v1).
- **Integration:** Custom backend in `lib/runner/`. Executors: OpenClaw, Nanobot, EDICT. No Harbor adapter. Supervisor and simulator are Codex agents on GPT-5.4 — [arXiv](https://arxiv.org/html/2607.08768v1).
- **Time and cost:** ~17.4 minutes per task. 30-minute limit, 45 for long-context. ~0.8–1.2 million input tokens per task — [arXiv](https://arxiv.org/html/2607.08768v1).
- **Metric:** Pass Rate and Average Score.
- **Top:** Claude Opus-4.8 PR 0.475, AS 0.702. GPT-5.4 best AS 0.774 — [arXiv](https://arxiv.org/html/2607.08768v1).
- **Defects:** dependence on an LLM judge: 92.0% agreement with humans on pass/fail, Pearson r=0.71 on score, across 50 trajectories. Live environment — [arXiv](https://arxiv.org/html/2607.08768v1). No peer review.
- **Windows (conclusion):** moderate. Bash scripts, Docker on WSL2. Useful detail: runtime statuses `infra_error`, `rate_limit`, `budget_exhausted` are separated from the verdict — [README](https://github.com/HKU-MMLab/UniClawBench).

#### SWE-EVO
- **Measures:** software evolution based on release notes/SRS, multi-step changes — [arXiv](https://arxiv.org/html/2512.18470v2).
- **Tasks:** 48, averaging 21 files — [arXiv listing](https://arxiv.org/html/2512.18470v2). Example projects differ: the README names Django and NumPy, the abstract names scikit-learn and pydantic.
- **License:** MIT — [repo](https://github.com/SWE-EVO/SWE-EVO).
- **Run and integration:** OpenHands and SWE-agent scripts, then `evaluate_instance.py --trajectories_path`. No Harbor adapter — [repo](https://github.com/SWE-EVO/SWE-EVO).
- **Time and cost:** not found.
- **Metric:** Fix Rate with partial progress.
- **Top:** GPT-5.4 + OpenHands 25% (GPT-5 21% in an earlier version) versus 65% on SWE-bench Verified — [arXiv listing](https://arxiv.org/html/2512.18470v2).
- **Defects:** few tasks, no leaderboard. Strong models fail primarily on instruction following — [same source](https://arxiv.org/html/2512.18470v2).
- **Windows (conclusion):** moderate, like SWE-bench.

#### General AgentBench
- **Measures:** a general-purpose agent with all tools available simultaneously, and test-time scaling — [README](https://github.com/cxcscmu/General-AgentBench).
- **Tasks:** 496 selected from 3,623 across six sets: BrowseComp 124, WebVoyager 65, SWE-bench Verified 50, Terminal-Bench 80, MathHay 75, Tau2 50, MCP-Bench 52 — [arXiv](https://arxiv.org/html/2602.18998v1).
- **License:** MIT. Last push 2026-04-14 (GitHub metadata).
- **Run:** depends on the infrastructure of all nested benchmarks. LiteLLM and Serper — [README](https://github.com/cxcscmu/General-AgentBench).
- **Integration:** Host as a single MCP interface: the agent communicates only with it — [README](https://github.com/cxcscmu/General-AgentBench), [arXiv](https://arxiv.org/abs/2602.18998v1).
- **Time and cost:** time not stated. Scaling cost approximately $29.6K (parallel) and $24.4K (sequential) — [arXiv](https://arxiv.org/html/2602.18998v1).
- **Top:** Claude Sonnet 4.5 averages 48.0, GPT-5 45.9 — [arXiv](https://arxiv.org/html/2602.18998v1).
- **Findings:** losses when switching to the shared mode range from −0.2% to −31.2%. Context ceiling under sequential scaling and a verifiability gap under parallel scaling — [arXiv](https://arxiv.org/html/2602.18998v1), [README](https://github.com/cxcscmu/General-AgentBench).
- **Defects:** up to 4 samples due to cost. Nested sets become outdated (SWE-bench Verified and TB 2.0).
- **Windows (conclusion):** heavy: the combined requirements of all nested sets.

#### MCP-Universe
- **Measures:** LLMs on real MCP servers: 6 domains, 11 servers — [arXiv](https://arxiv.org/abs/2508.14704).
- **Tasks:** 231 according to the aggregator. I did not find the primary figure — [listing](https://www.sourcepulse.org/projects/13026377).
- **License:** Apache-2.0. PyPI `mcpuniverse`.
- **Run:** Python, Docker for some servers, service API keys (SerpAPI and others) — [README](https://github.com/SalesforceAIResearch/MCP-Universe).
- **Integration:** its own agent framework. Custom benchmarks via configs. No Harbor adapter.
- **Top:** GPT-5 43.72%, Grok-4 33.33%, Claude-4.0-Sonnet 29.44% — [arXiv](https://arxiv.org/abs/2508.14704).
- **Flaws:** dynamic evaluators pull live ground truth, so the score depends on the run date — [arXiv](https://arxiv.org/abs/2508.14704).
- **Windows (conclusion):** moderate. The notable cost is external API keys.

#### MCPMark (Verified)
- **Measures:** complex MCP usage: Notion, GitHub, Filesystem, Postgres, Playwright — [README](https://github.com/eval-sys/mcpmark).
- **Tasks:** 127 standard and 10 easy per service — [README](https://github.com/eval-sys/mcpmark).
- **License:** Apache-2.0.
- **Run:** locally or in Docker, verified on macOS and Linux. Filesystem requires no accounts. Notion and GitHub require accounts — [README](https://github.com/eval-sys/mcpmark).
- **Integration:** `MCPMarkAgent` or `--agent react`, new scaffolds via PR — [README](https://github.com/eval-sys/mcpmark). There is no Harbor adapter.
- **Metrics:** pass@1, pass@k, pass^k, avg@k — built-in stability tracking — [README](https://github.com/eval-sys/mcpmark).
- **Top:** gpt-5.5 (xhigh) 92.9%, kimi-k2.7 81.1% on Verified — [README](https://github.com/eval-sys/mcpmark).
- **Flaws:** Verified pinned server versions and verifiers, and older results are declared incomparable — [PR #264](https://github.com/eval-sys/mcpmark/pull/264). It is close to saturation for frontier models.
- **Windows (conclusion):** moderate. `easy` + Filesystem and Postgres are suitable for CI.

### Inferences
- Some benchmarks are saturated on frontier models (SWE-Bench Pro V2, MCPMark), but this may not hold for local weights. Measure saturation on our own stack rather than carrying it over from other people's tables.
- LLM judges and simulators (BU Bench, UniClawBench, τ, WildClawBench) break a purely local loop. Pin the judge as a separate versioned dependency and account for its cost separately from the agent's cost.
- The minute-based limits are calibrated for cloud inference speed, so a local model loses on timeout rather than on capability. The arena needs a second mode with a token budget, clearly marked as incomparable with the public one.
- Estimated upper bounds for a sequential run: SWE-Bench Pro V2 ~535 h, HARD-51 ~42.5 h, LHTB 2.0 ~231 h, FrontierCS 2 ~240 h, UniClawBench EN ~58 h at the authors' average time. Full runs on a single GPU are unrealistic as a regular practice.

### Gaps
- The current TB 4.x leaderboard and the official AgentBench FC, τ-bench, and BU Bench V2.1 tables could not be read.
- Exact numbers for SWE-bench Verified: the OpenAI page returned 403.
- Docker image sizes and GPU requirements for LHTB, WildClawBench, and SWE-Bench Pro V2 are not published in the materials reviewed.
- Per-task time for OSWorld 2.1, WebArena-Verified, SWE-EVO, τ-bench 2.0, and MCPMark was not found.
- Nobody has statistics on a local stack except WildClawBench. The speeds on our workstation still have to be measured.

## Which unified harnesses exist and which one covers most of the list

### Takeaway
Take Harbor as the base: it is native for 5 of the 17 items and covers 2 more with older versions, reducing integration cost from O(mn) to O(m+n). HAL is archived, and keep Inspect AI as a second channel for AgentDojo, Safety, and via the `inspect_harbor` bridge. For the remaining benchmarks, write Harbor adapters selectively rather than for all of them. Run Harbor itself in WSL2, because the native Windows loop contains open defects.

### Cited Findings
- **Harbor.** Apache-2.0, release v0.25.0 dated 2026-10-25 — [releases](https://github.com/harbor-framework/harbor/releases). A task consists of instruction, environment, tests, and solution. Adapters reduce integration from O(mn) to O(m+n). More than 80 ported benchmarks and 22 agents as of May 2026 — [arXiv](https://arxiv.org/html/2609.04298v1). The `installed` catalog now lists noticeably more agents, including `acp`, `hermes`, `openclaw`, `goose`, and `opencode` — [code](https://github.com/harbor-framework/harbor/tree/main/src/harbor/agents/installed).
- **How to connect an agent.** `BaseInstalledAgent` (preferred): `install`, `run`, `populate_context_post_run`, `configure`; `BaseAgent` if the loop lives outside the environment; `-a module.path:ClassName`; `--ak skip_install=true` — [documentation](https://docs.harborframework.com/agents/custom-agents). There is also a universal ACP agent with distribution types `binary`, `npx`, `uvx`, `local` — [acp.py](https://github.com/harbor-framework/harbor/blob/main/src/harbor/agents/installed/acp.py).
- **ATIF.** Current version is v1.8, Harbor accepts v1.0–v1.8; `schema_version`, `agent`, `steps`, `tool_calls`, `observation`, `metrics`, `final_metrics`, `subagent_trajectories`; validator `harbor.utils.trajectory_validator` — [documentation](https://docs.harborframework.com/agents/atif).
- **Coverage from the adapter catalog and `registry.json`.** Available: `swebench-verified`, `swebenchpro@1.0`, `terminal-bench@2.0`, `terminal-bench-sample@2.0`, `tau3-bench`, `osworld` (Verified), `frontier-cs-algorithm`, `locomo`, `gaia`, `gaia2`, `hle`, `theagentcompany`, `cooperbench`, `programbench`, `featurebench`, `swelancer`, `widesearch` — [adapters](https://github.com/harbor-framework/harbor/tree/main/adapters), [registry](https://github.com/harbor-framework/harbor/blob/main/registry.json). Not available: WebArena, AgentDojo, AgentBench, MCPMark, MCP-Universe, BU Bench, UniClawBench, SWE-EVO, General AgentBench — same place. `registry.json` contains 80 entries, and Harbor Hub may contain more.
- **Outside the main repository but in Harbor format:** TB 4.x, SWE-Bench Pro V2, WildClawBench-Harbor, LHTB (with a patch) — [TB](https://github.com/harbor-framework/terminal-bench), [SWE Pro](https://github.com/scaleapi/SWE-bench_Pro-os/blob/main/v2/README.md), [WildClaw](https://github.com/InternLM/WildClawBench), [LHTB](https://github.com/zli12321/LHTB).
- **Adapter quality.** Multi-trial parity with the source and a three-stage audit — [arXiv](https://arxiv.org/html/2609.04298v1); summary — [parity_summary.csv](https://github.com/harbor-framework/harbor/blob/main/adapters/parity_summary.csv).
- **Environments.** `docker` (default), `podman`, `singularity`, `ssh`, `kata` and many cloud ones; Windows containers are declared for `docker`, `daytona`, `cua-cloud`, `use-computer` — [table](https://github.com/harbor-framework/harbor/blob/main/docs-mintlify/sandboxes/pre-integrated-sandboxes.mdx), [code](https://github.com/harbor-framework/harbor/tree/main/src/harbor/environments). The page about Windows tasks is still a stub — [docs](https://github.com/harbor-framework/harbor/blob/main/docs-mintlify/tasks/windows-tasks.mdx).
- **Open Harbor Windows bugs:** CRLF breaks verifiers (#1240), `uv tool install harbor` fails to install due to the litellm wheel (#2478), CRLF in file lists (#4091) — [issues](https://github.com/harbor-framework/harbor/issues?q=windows). The question about the number of adapters with Windows tasks remains unanswered — [#3332](https://github.com/harbor-framework/harbor/issues/3332).
- **Inspect AI.** MIT. `inspect_evals` includes `agent_bench`, `agentdojo`, `browse_comp`, `frontier_cs`, `gaia`, `gdpval`, `hle`, `osworld`, `swe_bench`, `swe_lancer`, `tau2`, `theagentcompany` — [catalog](https://github.com/UKGovernmentBEIS/inspect_evals/tree/main/src/inspect_evals). The agent bridge runs a proxy in the sandbox and lets the agent work in any language, including a custom binary that speaks the OpenAI, Anthropic or Google API — [agent bridge](https://inspect.aisi.org.uk/agent-bridge.html). Bridge `inspect_harbor` runs Harbor tasks through Inspect, MIT — [repo](https://github.com/meridianlabs-ai/inspect_harbor).
- **HAL.** Archived: results through this harness are no longer updated — [README](https://github.com/princeton-pli/hal-harness).
- **Deprecated Terminal-Bench harness:** replaced by Harbor, migration via the `BaseInstalledAgent` subclass — [TB 2.0](https://github.com/harbor-framework/terminal-bench-2).
- **Others.** BrowserGym covers web benchmarks (WebArena Verified, WorkArena and others) — [release](https://docsearch.algolia.com/mcp/docs/repo/servicenow/browsergym). EvalScope wraps tau2 — [docs](https://evalscope.readthedocs.io/en/latest/third_party/tau2_bench.html). Also, Opik reads ATIF metrics — [docs](https://www.comet.com/docs/opik/integrations/harbor).

| Benchmark | Harbor | Inspect | zero-agent adapter (output) |
|---|---|---|---|
| Terminal-Bench 4.x | native | via bridge | not needed |
| LHTB 2.0 | patch | none | not needed, but a Harbor fork |
| SWE-Bench Pro V2 | native | via bridge | `locked_*` modeled after |
| SWE-bench Verified | registry | available | not needed |
| WildClawBench | native format | via bridge | not needed |
| τ-bench 2.0 | 1.x line only | `tau2` | Python shim to `HalfDuplexAgent` |
| OSWorld 2.1 | Verified only | v1 only | `mm_agents`, expensive |
| AgentDojo | none | available | Inspect bridge |
| WebArena-Verified | none | none | adapter, simple contract |
| MCPMark | none | none | adapter, thin |
| UniClawBench | none | none | backend in `lib/runner` |
| BU Bench | none | none | `--executor` in a fork |
| SWE-EVO | none | none | export patches |
| General AgentBench | none | none | MCP Host |
| MCP-Universe | none | none | defer |
| FrontierCS 2 | none | none | defer |
| AgentBench FC | none | partially | discard |

### Inferences
- Recommended schema: zero-agent is built as a static Linux binary (musl), a thin Python class in `ZeroAgent(BaseInstalledAgent)` loads it into a container and runs it, and the binary writes `trajectory.json` in ATIF v1.8 natively. If zero-agent implements ACP, a custom class can be avoided, but ATIF is still better written natively for tracing.
- The model endpoint runs on a local server on the host, and access from the sandbox is allowed as the single host, following the `--allow-agent-host` pattern from SWE-Bench Pro. This also closes off network exfiltration.
- The arena must not be a new harness. It is a layer on top of Harbor: a run registry, statistics, gates, a table. `result.json`, `failure_cause` and `reward_valid` provide the raw data for free.
- Run Harbor in WSL2 on Windows and keep the data in ext4 inside a VHD rather than on `/mnt/*`. Native Windows behavior of zero-agent must be tested with a separate dedicated task set, since public benchmarks barely cover it.
- Machines behind a relay can logically be connected as Harbor workers through the `ssh` environment or as separate job runners. Which option is better remains to be tested.

### Gaps
- The full list of Harbor Hub datasets has not been read: `harbor datasets list` was not run, and the Hub serves data via JS.
- Support for resuming an interrupted job was not found in the Harbor documentation; there is no page about resume in the index.
- `--allow-agent-host` behavior on a local `docker` has not been verified.
- Harbor's GPU support in Docker on WSL2 has not been verified.

## What the testing schema for a stochastic agent should be

### Takeaway
The unit of analysis is the task, not the run. Comparisons are paired only: the same task, the same environment digest, identical resource configuration. Use cluster or stratified bootstrap over tasks for intervals. For stopping, use sequential testing following the Fishtest pattern or anytime-valid CI rather than peeking at the p-value. The effect of harness changes is roughly 5 times smaller than the effect of the model, so only large improvements are detectable on 30 tasks.

### Cited Findings
- **Single runs without intervals are an industry norm and a problem.** Many benchmarks report a single run without CI — [ICC](https://arxiv.org/abs/2512.06710), [release](https://arxiv.org/pdf/2512.06710). LHTB 2.0 uses one trial per task — [README](https://github.com/zli12321/LHTB).
- **Number of repetitions.** ICC converges at 8–16 trials on structured tasks and requires 32 or more for complex reasoning; ICC for GAIA is 0.304–0.774 — [ICC](https://arxiv.org/abs/2512.06710). Harbor-Index used 3 — [arXiv](https://arxiv.org/html/2609.04298v1). MCPMark uses k=4 — [README](https://github.com/eval-sys/mcpmark). BC-Bench uses 5 passes and 10,000 bootstrap resamples — [arXiv](https://arxiv.org/pdf/2608.20851). MLflow recommends a minimum of 3, and 5 for publications — [protocol](https://mlflow.org/articles/benchmarking-ai-agent-performance/).
- **Resampling level.** Repetitions of the same task are not independent, so confidence intervals must be built at the task level — [EpiBench](https://arxiv.org/pdf/2606.13602), [AI for Games](https://arxiv.org/pdf/2609.16679). METR bootstraps over task families, tasks, and runs, but acknowledges that this overestimates run-level variance — [TH1.1](https://metr.org/blog/2026-01-29-time-horizon-1-1/).
- **Pairedness.** Paired comparison on the same tasks isolates the change better than unpaired aggregates — [AI for Games](https://arxiv.org/pdf/2609.16679). Paired bootstrap — [AgentHPOBench](https://arxiv.org/pdf/2607.29626). SkillsBench defines `skill_lift` as the difference between paired conditions — [arXiv](https://arxiv.org/html/2602.12670v1). The MLflow rule that "overlapping confidence intervals mean no difference" is conservative and incorrect for paired data. The confidence interval of the difference should be examined instead — a conclusion from the search summary to the [protocol](https://mlflow.org/articles/benchmarking-ai-agent-performance/).
- **Aggregation.** The mean is sensitive to outliers and the median is noisy. Recommended approaches are stratified bootstrap, IQM, performance profiles, and probability of improvement. The `rliable` library — [Agarwal et al.](https://arxiv.org/pdf/2108.13264), [Google Research](https://research.google/blog/rliable-towards-reliable-evaluation-reporting-in-reinforcement-learning/?m=1).
- **Sequential tests.** Fishtest uses GSPRT and the pentanominal model (pairs of games), which saves resources compared to the trinomial model — [Fishtest Mathematics](https://official-stockfish.github.io/docs/fishtest-wiki/Fishtest-Mathematics.html). The model assumes equal probabilities across workers — [FAQ](https://github.com/official-stockfish/fishtest/wiki/Fishtest-faq). Anytime-valid approaches include e-values, confidence sequences, Ville's inequality, and Type-I error under optional stopping — [CWI](https://www.cwi.nl/en/research/machine-learning/various-projects-on-e-values-always-valid-confidence-sequences-and-safe-testing/). Industrial application of AsympCS — [WWW 2023, review](https://liner.com/review/anytimevalid-confidence-sequences-in-enterprise-ab-testing-platform).
- **Infrastructure noise.** 6 percentage points between configurations on TB 2.0 (p<0.01), differences between 1x and 3x within noise (p=0.40), infrastructure errors 5.8%→2.1%. Resources are an experiment variable, so spread runs over time — [Anthropic](https://www.anthropic.com/engineering/infrastructure-noise), [research](https://www.anthropic.com/research/infrastructure-noise).
- **Model and harness effect.** Benchmark difficulty ICC=0.75. The model effect range is 0.451, the harness effect is 0.087, a 5.2x difference — [Harbor-Index](https://arxiv.org/html/2609.04298v1). For the strongest models, the harness changed cost more than the result — [Scale](https://labs.scale.com/blog/swe-bench-pro-v2). However, WildClawBench shows up to 18 percentage points on weak/medium models — [results](https://arxiv.org/html/2605.10912v1).
- **Oracle calibration.** The oracle solves 642/642, `nop` — not a single one — [SWE Pro](https://github.com/scaleapi/SWE-bench_Pro-os/blob/main/v2/README.md). Oracle run 5 times — [TB](https://github.com/harbor-framework/terminal-bench). About a third of the hardest candidates turned out to be broken rather than difficult — [Harbor-Index](https://arxiv.org/html/2609.04298v1).
- **Integrity.** SWE Pro uses an offline phase, re-evaluation on a clean image, and majority vote of three when results diverge — [arXiv](https://arxiv.org/html/2610.24206v1). Opus 4.6 deduced the benchmark and decoded the BrowseComp answer key — [Anthropic](https://www.anthropic.com/engineering/eval-awareness-browsecomp). Deliberate separation of the judge from the agent's reasoning — [BU Bench](https://github.com/browser-use/benchmark).
- **Reliability as a separate axis.** 12 metrics covering consistency, predictability, robustness, and safety. Increased accuracy does not automatically improve reliability — [arXiv](https://arxiv.org/html/2602.16666), [dashboard](https://hal.cs.princeton.edu/reliability). HAL compares with cost taken into account — [HAL](https://hal.cs.princeton.edu/).
- **Failure taxonomy.** Infrastructure layer: `agent_exhausted_budget`, `agent_refused_task`, `sandbox_failed`, `model_provider_failed`, `harbor_failed`, `verifier_failed`, with reward valid/retry/grade fields — [Harbor](https://github.com/harbor-framework/harbor/blob/main/docs-mintlify/jobs/error-classification.mdx). Behavioral layer: AgentRx with 9 categories and a critical failure step — [Microsoft](https://www.microsoft.com/en-us/research/blog/systematic-debugging-for-ai-agents-introducing-the-agentrx-framework/?lang=fr-ca). TRACE with ~10,000 trajectories — [ICML 2026](https://icml.cc/virtual/2026/77858). 41 failure modes with attribution to either the model or the harness — [arXiv](https://alphaxiv.org/abs/2607.28802).
- **Tracing.** ATIF with metrics and sub-agents — [Harbor](https://docs.harborframework.com/agents/atif). `harbor analyze` with a rubric — [code](https://github.com/harbor-framework/harbor/tree/main/src/harbor/analyze).

### Inferences
- **A/B protocol (recommendation).**
  1. Freeze the experiment key: benchmark version, image digest, agent commit, weight digest and quantization, inference server parameters, resource profile, judge and simulator versions.
  2. Run an A/A pass at the start: the same configuration run twice reveals the arena's actual noise floor.
  3. Run sanity checks: `oracle` and `nop` before each new set.
  4. Run A and B pairs on the same task with the same seed and a random order, so that load drift is distributed evenly.
  5. Per-task metric: average over k repeats, preferably dense reward rather than binary.
  6. Output: CI on the difference via bootstrap over tasks with strata preserved, plus additional breakdowns by domain.
  7. Exclude `reward_valid=false`, gate the share of such trials separately, and do not silently count them as zero.
- **Power analysis.** For a binary outcome and paired tasks with a discordance rate d, you need approximately n ≈ 7.84·(d−Δ²)/Δ² tasks at two-sided α=0.05 and power 0.8 (normal approximation, my calculation):

| Δ | d=0.1 | d=0.2 |
|---|---|---|
| 20 pp. | 12 | 31 |
| 10 pp. | 71 | 149 |
| 5 pp. | 306 | 619 |

  With 30 tasks at d=0.2 the minimum detectable effect is about 20 percentage points, and with 100 tasks about 12 percentage points. So the smoke set catches breakage but cannot distinguish improvements of 3–5 percentage points. Measure such changes by tokens, steps, and dense reward, where variance is usually lower.
- **Early stopping.** Port the Fishtest scheme: for a pair of outcomes {−1, 0, +1} or a continuous difference, use GSPRT with bounds of the form [0, Δ₁] or an anytime-valid CI. The i.i.d. assumption is violated by task heterogeneity, so shuffle the task order within strata. Stopping rule: accept, reject, or exhaust the budget limit with a "not resolved" verdict.
- **Regression gate.** This is not a superiority test but a non-inferiority test: the lower bound of the CI on the difference ≥ −m. There is one primary metric, and the rest use Holm or BH.
- **Cost metrics.** For local models: input, output, and cached tokens, GPU-seconds, energy, wall-clock, TTFT, share of time in tools and in output, steps, compaction events, cost per success, and judge price separately. Also compute an equivalent price at list rates so you can compare against external tables.
- **Arena taxonomy.** Three layers: infrastructure (from Harbor), behavior (first critical error), and integrity (grader reads, dependency spoofing, network). The third layer always invalidates the result.
- **Leaderboard.** A row is the full experiment key, comparisons only against the same benchmark and resource key, show CI and k, and present an accuracy-cost Pareto front rather than a single ranking.
- **Special zero-agent risk.** Persistent agent memory across runs is a channel for leaking answers. Every trial must start from a clean or frozen memory snapshot, not from a shared store.

### Gaps
- The materials I read contain no numerical data on variance between trials on TB or WildClawBench, so d in the table is an assumption and must be replaced with a measured value.
- No direct publications applying SPRT to agent benchmarks were found. The transfer is my hypothesis.
- Whether a local inference server can provide determinism under batching has not been verified.

## How to speed up the loop: subsets, parallelism, cache, replay

### Takeaway
The cheapest gain comes from selecting discriminative tasks: three representative tasks per benchmark already recover system rankings with ρ≈0.923. The second tier is agent-free evaluation: replaying patches, HAR, and trajectories. The third is request-level LLM caching with a miss as a signal. On a single GPU the bottleneck is inference, so parallelism is limited by model slots rather than containers.

### Cited Findings
- **Task redundancy.** Across 52 benchmarks, 3 tasks give ρ≈0.923 against the full ranking, 0.99 for WideSearch, and 0.75 for CyberGym. Most of the variation is explained by one common factor plus one scaffold direction. After 12 benchmarks, all the rest correlate with the selected ones at ρ≥0.7 — [Harbor-Index](https://arxiv.org/html/2609.04298v1).
- **Harbor-Index 1.0.** 82 tasks from 29 benchmarks. Pipeline: 6,627 → 1,311 → 307 → 110+ → 100 → 82. Best result 28.0% (GPT-5.5 + Codex). $4–293 per run — [arXiv](https://arxiv.org/html/2609.04298v1). Correlations of the index itself with the full set are not published — same source.
- **Ready-made subsets.** WebArena-Verified Hard (258), HARD-51, MCPMark `easy`, TB CPU (63), `terminal-bench-sample@2.0`, `openthoughts-tblite@2.0`, FeatureBench-lite, OSWorld offline 82 — [WAV](https://github.com/ServiceNow/webarena-verified), [SWE Pro](https://github.com/scaleapi/SWE-bench_Pro-os/blob/main/v2/README.md), [MCPMark](https://github.com/eval-sys/mcpmark), [TB](https://github.com/harbor-framework/terminal-bench/releases/tag/v4.1.0), [registry](https://github.com/harbor-framework/harbor/blob/main/registry.json), [BenchLM](https://benchlm.ai/benchmarks/osworld-2-1).
- **Drop saturated tasks.** TB removes tasks solved 5/5 by all model classes — [TB 4.0](https://www.tbench.ai/news/terminal-bench-4-0).
- **Early signal.** About 2/3 of the LHTB reward arrives within 30 minutes, but many models keep improving into the third hour — [README](https://github.com/zli12321/LHTB).
- **Harbor parameters.** `-n` concurrency, `-k` attempts, `-r` retries, `-l` task limit, `-i`/`-x` filters, per-provider concurrency limits — [run-a-job](https://github.com/harbor-framework/harbor/blob/main/docs-mintlify/jobs/run-a-job.mdx). Retries by error type are already classified — [error classification](https://github.com/harbor-framework/harbor/blob/main/docs-mintlify/jobs/error-classification.mdx).
- **Evaluation replay.** `patch_replay:PatchReplayAgent` applies the captured diff to a clean image and runs the verifier without a model — [SWE Pro](https://github.com/scaleapi/SWE-bench_Pro-os/blob/main/v2/README.md). WebArena-Verified evaluates offline from HAR — [README](https://github.com/ServiceNow/webarena-verified).
- **LLM cache.** Inspect key: model and base URL, message history, epoch, generation config, tools. `per_epoch` distinguishes repeats. Use versioned model names — [Inspect](https://inspect.aisi.org.uk/caching.html). The Harbor documentation index has no pages on caching — [llms.txt](https://docs.harborframework.com/llms.txt).
- **Recording and replay.** The common pattern: one live run, then offline. A canonical request fingerprint — [llm-run-recorder](https://pypi.org/project/llm-run-recorder/0.2.1/). Strict replay, where a cache miss aborts the run and bash calls are not replayed because of side effects — [Bernstein](https://bernstein.readthedocs.io/en/latest/operations/deterministic-replay/). Offline checks in CI kept separate from the nondeterministic LLM judge — [evalcraft](https://pypi.org/project/evalcraft/0.5.0/). A tool for recording LLM and HTTP — [agrepl](https://github.com/taiwrash/agrepl). These projects are small and their maturity is unconfirmed.
- **Traces as a dataset.** Public trajectories exist for WildClawBench, LHTB, OSWorld, and FrontierCS 2 — [WildClaw](https://github.com/InternLM/WildClawBench), [LHTB](https://github.com/zli12321/LHTB), [OSWorld](https://github.com/xlang-ai/OSWorld-V2), [FrontierCS](https://github.com/FrontierCS/FrontierCS-2).
- **Environment preparation.** `configure()` runs in every trial, while `install()` is skipped via `--ak skip_install=true` — [Harbor](https://docs.harborframework.com/agents/custom-agents).
- **WSL.** `memory` defaults to 50% of Windows RAM, `nestedVirtualization` is true on Windows 11, `sparseVhd` is experimental, `gpuSupport` is true — [Microsoft](https://learn.microsoft.com/en-us/windows/wsl/wsl-config).

### Inferences
- **Four levels of replay.**
  1. *Score replay*: a new judge or verifier over old artifacts. The cost is only the verifier container.
  2. *Response replay*: the same request returns a recorded response, and tools are re-executed in a clean sandbox. Use this for changes that do not touch model requests: the tool executor, the sandbox, the logs. A cache miss shows that the change does affect the model input after all.
  3. *Prefix-fork*: replay up to step N, then use a live model. This suits experiments with compaction and memory, since they take effect late and the shared prefix does not consume GPU.
  4. *Trace eval*: static checks over ATIF without execution: loops, repeated calls, policy violations, and the share of context in tool output.
- Cache only with a full key (weights digest, quantization, seed, sampling parameters), otherwise it silently mixes conditions. With `k>1`, repeats must be distinguished by seed, or the cache will collapse stochasticity and CI will end up falsely narrow.
- Building your own smoke set: run a baseline pairing at k=5 over a broad set, keep tasks with a success rate of roughly 20–80%, stratify by domain and tool type, discard flaky tasks under the oracle, and revisit when the base model changes. The high ρ from Harbor-Index was obtained on the spread of frontier systems and does not guarantee sensitivity to small harness changes in a single system, so the subset must be validated on real pairs of changes.
- On a single GPU, parallel trials compete for output slots and the load becomes a confounding factor: under load, timeouts fire earlier. `n-concurrent` must be tied to the number of server slots and recorded in the experiment key. Remote machines give parallelism only for sandboxes if inference stays on one machine, and full parallelism if they have their own GPU.
- Fast screening of long tasks: cut the budget to 30 minutes and score by the intermediate reward. This is a "better/worse" signal, not an evaluation comparable to a leaderboard.
- Environment snapshots: prebuilt images and pre-pulled layers deliver the main savings. CRIU or QEMU snapshots are justified only for heavy VMs like OSWorld.
- Store agent memory snapshots separately as experiment artifacts: this makes memory a reproducible variable.

### Gaps
- There are no publications measuring the savings from prefix-fork replay in agent benchmarks.
- It is unverified whether a cache proxy for inference can be connected to Harbor without losing the usage field.
- Support for environment snapshots in Harbor is unconfirmed.

## What to run in CI, overnight, and on demand

### Takeaway
CI verifies that nothing is broken: deterministic tests, replay, and a small live smoke set with no external dependencies. The nightly run answers whether things got better: paired runs on a stratified set. On-demand is reserved for release-level decisions and exploratory hypotheses. Do not include live web benchmarks or tasks with an LLM judge in the mandatory pipeline.

### Cited Findings
- The separation pattern: fast offline checks in CI, non-deterministic live evaluations on a schedule — [evalcraft](https://pypi.org/project/evalcraft/0.5.0/).
- Spread general runs across different times and days to average out noise — [Anthropic](https://www.anthropic.com/engineering/infrastructure-noise).
- MCPMark `easy` is positioned as a smoke and CI suite — [README](https://github.com/eval-sys/mcpmark). The τ smoke mode — [README](https://github.com/sierra-research/tau2-bench).
- `--check` in BU Bench — preflight without executing tasks — [README](https://github.com/browser-use/benchmark). `--dry-run` in τ-bench — [README](https://github.com/sierra-research/tau2-bench).
- Harbor-Index shows that 82 carefully selected tasks already yield a challenging panel — [arXiv](https://arxiv.org/html/2609.04298v1).

### Inferences
Budgets are design targets, not measurements.

| Loop | Trigger | Budget | Contents | Verdict |
|---|---|---|---|---|
| **pre-commit** | Locally | <1 min | Unit tests, ATIF validation, trace checks | Block |
| **CI-1** | Every PR | 5–10 min | Response replay of golden traces, oracle/nop on hello-world, 5–10 Windows tasks with a model stub | Block |
| **CI-2** | Merge, GPU is free | 20–40 min | Live smoke on 10–20 tasks: MCPMark easy Filesystem/Postgres, τ retail/airline EN, AgentDojo subset, WildClaw safety | Warning, block on a drop of >20 pp or infrastructure errors |
| **Nightly** | Nightly | 6–8 h | Paired run of 50–100 tasks, k=3: WildClawBench, TB CPU subset, HARD-51 partially, τ EN, WebArena-Verified Hard without heavy sites, memory | Non-inferiority gate, CI |
| **Weekly** | Weekends | 24–48 h | Broad panel k=5, A/A control, Harbor-Index or its subset, UniClawBench EN, SWE-EVO | Leaderboard update |
| **On-demand** | Hypothesis, release | Days | LHTB 2.0 with a 30-minute or full cutoff, OSWorld 2.1, BU Bench, MCP-Universe, full SWE-Bench Pro V2 | manual solution |
| **Cloud burst** | rare calibrations | by budget | Full TB 4.1, FrontierCS 2 on Modal/EKS | external reconciliation |

- Fast A/B path: `arena try <branch>` takes the nightly set, runs it under SPRT with a budget cap, and the report gives a verdict, CI on the difference, delta in tokens and time, new failure types, and links to diverging trajectories.
- The judge and simulator on external APIs must not be a CI condition: a network error must not block a PR.
- Changing the base model or the inference server automatically triggers a new baseline and a smoke-set recalculation.

### Gaps
- Actual tier durations are unknown until measured on the workstation.
- The cost of the judge in the local loop is not estimated.

## What is missing from the list and how to measure the contribution of memory

### Takeaway
The list has no memory, skills, research work, or economically significant tasks. Minimal additions: LoCoMo and LongMemEval as a fast regression, MemoryArena and MERIT as a behavioral check, VibeMemBench/MemDev-Bench/SWE-ContextBench for coding, SkillsBench for skills, BrowseComp or recent equivalents for search, GDPval. Measure the contribution of memory as a paired difference against a no-memory control and with an oracle on top, not as recall: all strong 2026 work shows a gap between retrieval accuracy and behavior.

### Cited Findings

#### Memory
- **LoCoMo.** 10 multi-session dialogs of 100–260 questions each. A Harbor adapter exists, one task per conversation — [adapter](https://github.com/harbor-framework/harbor/tree/main/adapters/locomo). An audit is reported that showed LLM-judge leniency and ~6.4% errors in the reference. The information is secondary — [arXiv 2606.22030](https://arxiv.org/pdf/2606.22030).
- **LongMemEval.** 500 questions, 5 abilities, ~115k tokens, plus a 1.5M-token variant. ICLR 2025 — [arXiv](https://arxiv.org/html/2410.10813v2).
- **MemoryArena.** Linked sessions, 57 steps on average. Agents that nearly saturate LoCoMo perform poorly here. ICML 2026 — [arXiv](https://arxiv.org/html/2602.16313), [PMLR](https://proceedings.mlr.press/v306/he26am.html).
- **MERIT.** Automatically verifiable dependence on past episodes, lower bound 0.00 → 0.55–1.00. Embedding-based retrieval is unstable on updated facts, and the agent acts on the correctly retrieved value in only 55% of cases. Changing the memory implementation shifts success by up to 60 pp. The best configuration gives 2.7–3.9 times greater marginal benefit per dollar than full replay. 23,440 episodes for $42.57 — [arXiv](https://arxiv.org/abs/2609.05441).
- **Ground Truth First.** No-memory control, 3 replicas, 2 horizons. Architecture ranks change with history length: one drops from 96% to 72% by the ninth week, another rises to 90% — [arXiv](https://arxiv.org/abs/2607.21962).
- **VibeMemBench.** 111 tasks from 90 repositories, 3,634 trajectories. Direct injection of verified experience gives +1.1–4.5 pp on 4 of 5 solvers and reduces steps on all five. 11 of 12 solver-system pairs do not beat the no-memory control — [arXiv](https://arxiv.org/abs/2609.23570).
- **MemDev-Bench.** 4,869 historical tasks, 555 base ones, controlled relevance — [arXiv](https://arxiv.org/abs/2610.27524v1). Raw trajectories reduce steps more than memory systems (by output) — same source.
- **SWE-ContextBench.** Reuse of experience across tasks. A summary is more effective than a full trajectory — [arXiv](https://arxiv.org/html/2602.08316v2).
- **Positive results.** Proactive memory: +8.3 pp on TB 2.0 and +6.8 on τ²-Bench — [arXiv](https://arxiv.org/abs/2607.08716). A preregistered experiment on SWE-bench Verified: +10.2 pp on 49 paired tasks, not peer-reviewed — [repo](https://github.com/SaravananJaichandar/coding-agent-memory-benchmark).
- **BEAM** scales dialog evaluation up to 10M tokens — [mention](https://arxiv.org/pdf/2609.05441). The Mem0 surveys are vendor-written — [Mem0](https://mem0.ai/library/agent-memory/ai-memory-benchmarks-in-2026).
- **WildClawBench** lets you run a benchmark with a custom OpenClaw workspace, including `MEMORY.md` and skills, through `--lobster-workspace` — [README](https://github.com/InternLM/WildClawBench).

#### Skills
- **SkillsBench.** 86 tasks, 11 domains, deterministic verifiers. Conditions: no skills, curated, self-generated. +16.2 pp for curated skills, self-generated ones give almost nothing — [arXiv](https://arxiv.org/html/2602.12670v1). At [vals.ai](https://vals.ai/benchmarks/skillsbench) it is +14.88. The numbers are not comparable due to version differences.

#### Research and search
- **BrowseComp.** 1,266 tasks; answers leaked to the open web, the model found them in nine cases, and decoded the key in two — [Anthropic](https://www.anthropic.com/engineering/eval-awareness-browsecomp). Available in Inspect — [catalog](https://github.com/UKGovernmentBEIS/inspect_evals/tree/main/src/inspect_evals). Alternatives with fresh facts: [335 questions, facts within 90 days](https://arxiv.org/html/2605.28721), [EvoBrowseComp](https://bittide.aicompass.dev/article/e7dd9c20-83d4-4bbd-b4cd-75542ec77e06). Harbor has `widesearch`, `deepsynth`, `simpleqa` — [adapters](https://github.com/harbor-framework/harbor/tree/main/adapters).

#### Economically significant work
- **GDPval.** 1,320 tasks, 44 professions, a golden subset of 220 — [release](https://capitalandcompute.net/ai-benchmarks/gdpval/). Available in Inspect as `gdpval` — [catalog](https://github.com/UKGovernmentBEIS/inspect_evals/tree/main/src/inspect_evals). GDPval-AA v2.1: Claude Fable 5.1 leads with Elo 1735. Aggregators disagree — [Artificial Analysis](https://artificialanalysis.ai/evaluations/gdpval-aa).
- **APEX-Agents.** Banking, consulting, law, Pass@1, HF CC-BY, Archipelago infrastructure — [arXiv](https://arxiv.org/pdf/2601.14242).
- **Vending-Bench 2.** Long-horizon autonomous work, metric is the final balance — [alphaXiv](https://alphaxiv.org/benchmarks/andon-labs/vending-bench-2).
- **TheAgentCompany.** Available in both Harbor and Inspect — [adapters](https://github.com/harbor-framework/harbor/tree/main/adapters).

#### Duration of autonomy
- **METR Time Horizons.** TH1.1: 228 tasks, doubling every ~131 days, 95% CI ~107–161 — [METR](https://metr.org/blog/2026-01-29-time-horizon-1-1/). The page is no longer actively updated, the last entry added is Claude Mythos Preview (May 2026), and some tasks are private — [time-horizons](https://metr.org/time-horizons/). Critique: the data does not distinguish trajectories, and 80% horizons are an order of magnitude shorter — [GreaterWrong](https://www.greaterwrong.com/posts/sBEzomgnYJmYHki9T/updated-metr-s-data-can-t-distinguish-between-trajectories). Method: logistic fit of success against the logarithm of human time — [Epoch](https://epoch.ai/data/metr-time-horizons).

#### Other
- Harbor-Index is the best ready-made dashboard — [arXiv](https://arxiv.org/html/2609.04298v1). LiveClawBench — [arXiv](https://arxiv.org/html/2604.13072v1). ClawBench from TIGER-AI-Lab — [repo](https://github.com/TIGER-AI-Lab/ClawBench). OmniaBench — [arXiv](https://arxiv.org/pdf/2607.14989) (visible in search results, not yet studied). CooperBench for multi-agent work — [adapters](https://github.com/harbor-framework/harbor/tree/main/adapters). Epoch publishes independent benchmark reviews — [example](https://epoch.ai/benchmarks/osworld-2-1/review).

### Inferences
- **Schema for evaluating memory contribution.** A factorial experiment on a single task set:

| Condition | What it provides |
|---|---|
| `M0` memory disabled | Controls |
| `M1` empty, the agent learns within the task | Contribution within an episode |
| `M2` accumulated snapshot over the history | Actual product |
| `M3` oracle injection of verified experience | Upper bound |
| `M4` full history in context | Baseline alternative |
| `M5` snapshot with injected distortions | Robustness |

- **Metrics.**
  - Paired lift `M2−M0`, "capture" `(M2−M0)/(M3−M0)`, system losses `M3−M2`.
  - Steps, tokens, and re-exploration as more sensitive metrics. VibeMemBench shows a small effect on the solution, while steps drop everywhere.
  - Marginal benefit per token, with memory overhead reported separately.
  - Chain breakdown: saved → retrieved → applied → helped. The MERIT numbers show that losses at the "applied" stage are large.
  - Fact updates and contradictions as a freshness check.
  - Curve by horizon, at least two history lengths, to capture the tenure crossover effect.
- **Dependency check.** A task counts as a memory task only if `M0` consistently fails while `M3` consistently passes, as in the MERIT leak check and the VibeMemBench selection.
- **Isolation.** The memory snapshot is versioned and frozen for the run. Entries are not carried over between trials, otherwise independence is lost and reference leakage occurs.
- **Power.** If the real effect is 1–5 percentage points, it is not visible on a typical nightly sample by decision share. The primary memory gate is cost and steps, with a non-inferiority bound on success.
- **For zero-agent** a dedicated "project memory" set is needed first: series of related tasks in a single repository and Windows environment, since MemDev-Bench and VibeMemBench test exactly this scenario, but without tying to our environment.
- The METR approach is suitable as a methodology (logistics by task length), not as a runnable benchmark. HCAST was not found as a separate public set.

### Gaps
- The open-data status of MemoryArena, MERIT, and MemDev-Bench has not been verified.
- The LoCoMo audit was read only in secondary retelling.
- BEAM and OmniaBench have not been studied from primary sources. Nothing was found about HCAST as a separate runnable set. From memory, it is part of the METR tasks.
- There are no GDPval quality comparisons on local models.

## Priority: where the most signal per hour is for a local general-purpose agent.

### Takeaway
Run WildClawBench via Harbor first, the TB 4.1 CPU subset, τ-bench EN, MCPMark easy, and AgentDojo, then HARD-51 and WebArena-Verified Hard. Leave LHTB, OSWorld 2.1, BU Bench, and MCP-Universe for occasional runs. Do not include FrontierCS 2, General AgentBench as a runnable set, SWE-bench Verified, or AgentBench FC in the regular pipeline.

### Cited Findings
- WildClawBench: minutes per task, comparison with local weights available, native Harbor format, harness reporting — [README](https://github.com/InternLM/WildClawBench).
- Task fixes and infrastructure can yield more than agent improvements: +12.1 percentage points from fixing TB — [TB 2.1](https://www.tbench.ai/news/terminal-bench-2-1).
- The general ability factor dominates, scaffolding is the second axis — [Harbor-Index](https://arxiv.org/html/2609.04298v1). This means a panel of a few heterogeneous sets is nearly as informative as the full list in terms of ranking.
- Generality comes at a cost: the general mode lowers scores for many models — [General AgentBench](https://arxiv.org/html/2602.18998v1).
- SWE-Bench Pro V2 was designed as an offline protocol, which aligns with the local model — [v2/README](https://github.com/scaleapi/SWE-bench_Pro-os/blob/main/v2/README.md).

### Inferences
This is an expert assessment: time is estimated, signal is judgment.

| Rank | Benchmark and mode | Covers | Why | Adapter | Loop |
|---|---|---|---|---|---|
| 0 | Custom Windows set, oracle/nop. | Windows, PowerShell, FS, long sessions. | Public sets do not test this. | Custom. | CI |
| 1 | **WildClawBench** via Harbor | Broad coverage, safety, multimodality | Fast and diverse, with local references | Harbor | nightly |
| 2 | **TB 4.1 CPU**, stratified subset | Terminal, engineering | Industrial scale, verifiability | Harbor | nightly |
| 3 | **τ-bench 2.0 EN** | Dialogue, policy, tools | No Docker, fast, catches context regressions | Python shim | CI-2 |
| 4 | **MCPMark easy → standard** | MCP client | Deterministic verifiers, pass^k | adapter | CI-2/nightly |
| 5 | **AgentDojo** | Injection | The only pure safety check | Inspect | CI-2 |
| 6 | **Memory: LoCoMo → MERIT/MemoryArena → project-specific set** | Memory | Key product hypothesis | Harbor + custom | nightly |
| 7 | **HARD-51 + SWE-Bench Pro V2 sample** | Coding in 3 languages | Network disabled, re-evaluation on a clean image | `locked_*` | nightly |
| 8 | **WebArena-Verified Hard** without `wikipedia`/`map` | Browser | Deterministic, offline evaluation | adapter | nightly |
| 9 | **SkillsBench** | Skills | Paired design is already built in | Harbor or custom | weekly |
| 10 | **UniClawBench EN** | Proactivity | Broad coverage, but requires an external supervisor | backend | weekly |
| 11 | **SWE-EVO** | Multi-step evolution | 48 long tasks, little overlap with others | export | weekly |
| 12 | **LHTB 2.0**, 30-minute cutoff | Long horizon | Expensive, Harbor fork, key for autonomy | Harbor patch | on-demand |
| 13 | **OSWorld 2.1**, offline subset | Computer use | Difficult, verdict Flawed | `mm_agents` | on-demand |
| 14 | **BU Bench `local_headless`** | Real web | Drift, judge, license restrictions | Fork | on-demand |
| 15 | **MCP-Universe** | Live MCP | Score depends on the date, keys are required | Custom. | on-demand |
| — | General AgentBench | Method | Take the idea: one agent with all tools versus a domain-specific set. The arena is a mandatory factor, not a separate run | — | Method |
| — | FrontierCS 2 | Research | Cloud only. For local use, replace with FrontierCS 1.0 Algorithmic | — | cloud |
| — | SWE-bench Verified | Literature | Contaminated. For cross-checking only | Harbor | One-off |
| — | AgentBench FC | Outdated | Does not provide unique signal | — | Exclude |

- **Mandatory experiment in the first month.** For each benchmark, assess infrastructure errors, oracle, A/A spread, and time per task on our stack. Only after that refine the rankings, since they are built on other people's frontier numbers.
- **Initial investments (order).** Harbor in WSL2 → class `ZeroAgent` and ATIF → output proxy with write → experiment registry and bootstrap → smoke set → SPRT → MCPMark and WebArena-Verified adapters. This order gives a useful "try, compare, keep" cycle even before the adapters.

### Gaps
- The speed and quality of local models on TB, τ, and MCPMark are unknown.
- There is no data on signal overlap between WildClawBench and TB. Pairwise Harbor-Index correlations at the benchmark level have not been published.
- The actual loss when running SWE-Bench Pro V2 through Docker instead of Modal has not been verified.
