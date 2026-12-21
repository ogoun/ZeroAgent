# Additional customer requirements (notes dated 05.11.2026)

[Documentation](../../../README.md) · **English** · [Русский](../../../research/2026-11-06-landscape/00-customer-notes.md)

Delivered by the customer on 2026-11-06 during work on the specification. The text is reproduced close to the original, numbering added for references from the specification. Source task: `ZeroAgentTask.txt`.

| ID | Time | Requirement |
|---|---|---|
| N-01 | 18:02 | An agent swarm, a swarm orchestrator, shared swarm memory, and a shared data exchange bus for the swarm. |
| N-02 | 18:05 | The orchestrator must evaluate swarm efficiency. If parallel work does not deliver efficiency, it is better to use a single agent. Parallelize only when confident. For example, searching for and processing materials from the internet is convenient to distribute, while work on code where the parts are the same or affect each other may cost more in parallel than in a single stream. |
| N-03 | 18:06 | The bus carries messages about work in progress. For example, after reading an article online, an agent can turn it into a work plan and post the plan to the bus for queuing. The original Russian wording appears to contain a typo that changes “to the bus” to “in width”. |
| N-04 | 18:06 | The memory is persistent, for writing/reading data, and uses ZeroAIMemory. |
| N-05 | 18:08 | Swarm subagents must report on work progress. They can be paused, cancelled, resumed, and adjusted. |
| N-06 | 18:08 | The same applies to the top-level agent itself. |
| N-07 | 18:09 | The system prompt for the top-level agent must be no more than 3000 tokens. For subagents, only a minimal summary, apart from the task itself. |
| N-08 | 18:12 | Hierarchy: the main agent delegates tasks to orchestrators, which decide whether to create a swarm or resolve in a single stream. |
| N-09 | 18:13 | Tooling scripts in Python, but make maximum use of pure functions and proven pipelines. |
| N-10 | 18:14 | Use Rust for resource-intensive or multithreaded utilities. |
| N-11 | 18:16 | Record scripts and utilities in ZeroAIMemory in a shared section with a full description and a clear contract so they can be reused. Specify the language version. Rewrite them when they become outdated, when OS or language support ends, or when they become functionally obsolete (for example, a utility uses a protocol whose special format has changed). |
| N-12 | 06.11 | Connectors are needed for llama.cpp, vLLM, OpenRouter, and also for Anthropic and OpenAI models. |
| N-13 | 06.11 | Keep dependencies minimal. Standard libraries for development are allowed, including those proposed in the specification. Do not use code from other agents by embedding their repositories inside our repository and creating dependencies where a vulnerability or bug could penetrate or a licensing issue could arise. |
| N-14 | 06.11 | Relay: for now, only a shared token. After the project is verified, the approach changes if needed. Work will take place not only on the local network but also externally. |
| N-15 | 06.11 | Implement isolation via the system prompt. A separate mechanism is not needed right away. Such a mechanism would not allow reading outside the directory, which is also incorrect. |
| N-16 | 06.11 | The memory is a separate project on a permanently running server, one for many agents, accessible from anywhere. The agent only uses it and does not interfere with the project. If the memory is unavailable, the agent issues a warning and accumulates data for writing in an outbox, for example in the same SQLite. |
| N-17 | 07.11 | For local models, the agent uses a single request queue. Processing parallelism depends on available resources. |
| N-18 | 07.11 | The agent, orchestrators, and the swarm all enqueue requests and wait for a response. |
| N-19 | 07.11 | A separate fork for local and cloud models based on the number of parallel requests. |
| N-20 | 07.11 | Hardware access control: CPU, GPU, RAM, PAM (persistent memory, that is, hard drives, SSDs, and so on). Also monitor VRAM. If a resource is running out, pause the next requesters. |
| N-21 | 07.11 | If multiple agents are connected via relay, offer to use the hardware resources of other agents and parallelize across different hosts. |
| N-22 | 07.11 | Re-evaluate the entire work plan when changes are made. |
