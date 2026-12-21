# ZeroAgent specification

[Documentation](../../../README.md) · **English** · [Русский](../../../specs/2026-11-06-zero-agent-tz/README.md)

Technical specification for the development of the universal self-hosted ZeroAgent and the `zero-agent-relay` service.

Start ZeroAgent with `bfg` (`bfg.exe` on Windows). The Cargo package name and the agent identifier in ZeroAIMemory sessions are `zero-agent`.

**Status:** version 0.3 dated 2026-11-06, ready for implementation planning.

| Part | File |
|---|---|
| 00. Overview, goals, decisions, feature catalog | [00-overview.md](00-overview.md) |
| 01. Architecture, data, protocols, operations | [01-architecture.md](01-architecture.md) |
| 02. Core: loop, context, models, prompts, tools, skills, MCP, quality | [02-agent-core.md](02-agent-core.md) |
| 03. Hierarchy, swarm, bus, management | [03-swarm.md](03-swarm.md) |
| 04. Contract with ZeroAIMemory | [04-memory-contract.md](04-memory-contract.md) |
| 05. Security and threat model | [05-security.md](05-security.md) |
| 06. zero-agent-relay | [06-relay.md](06-relay.md) |
| 07. Web UI | [07-web-ui.md](07-web-ui.md) |
| 08. Application capabilities, tasks, utility registry | [08-capabilities.md](08-capabilities.md) |
| 09. Benchmark arena | [09-arena.md](09-arena.md) |
| 10. Phases, acceptance, risks, traceability | [10-roadmap.md](10-roadmap.md) |
| A. System prompt drafts | [appendix-a-prompts.md](appendix-a-prompts.md) |

## Basis

- Original task: [`ZeroAgentTask.txt`](../../../../ZeroAgentTask.txt).
- Customer notes N-01…N-22: [`00-customer-notes.md`](../../research/2026-11-06-landscape/00-customer-notes.md).
- Research R01…R10: catalog [`docs/research/2026-11-06-landscape/`](../../../research/2026-11-06-landscape/).

| Label | Note |
|---|---|
| R01 | [ZeroAIMemory contract by code](../../research/2026-11-06-landscape/01-zeroaimemory-contract.md) |
| R02 | [Open harnesses](../../research/2026-11-06-landscape/02-open-source-harnesses.md) |
| R03 | [Frameworks](../../research/2026-11-06-landscape/03-frameworks.md) |
| R04 | [Skills and domains](../../research/2026-11-06-landscape/04-skills-and-domains.md) |
| R05 | [Closed products](../../research/2026-11-06-landscape/05-closed-products.md) |
| R06 | [Benchmarks and arena](../../research/2026-11-06-landscape/06-benchmarks-arena.md) |
| R07 | [Community and industry state](../../research/2026-11-06-landscape/07-community-and-sota.md) |
| R08 | [Prompts and local models](../../research/2026-11-06-landscape/08-prompt-and-local-models.md) |
| R09 | [Rust, sandbox, relay, UI](../../research/2026-11-06-landscape/09-rust-sandbox-relay-ui.md) |
| R10 | [ZeroAIMemory concept per documentation](../../research/2026-11-06-landscape/10-zeroaimemory-docs.md) |
