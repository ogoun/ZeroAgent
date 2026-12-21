# ADR 0004. Crate `za-agent`: the agent loop over the `za-core` primitives

[Documentation](../../README.md) · **English** · [Русский](../../adr/0004-agent-crate.md)

- Status: accepted (R1-B1, 2026-11-09). Source: plan D1 decision, `docs/plans/2026-11-09-r1b1-loop.md`.
- Requirements: part 01 of the specification, 4.1 (core primitives) and the crate table, ARC-011 (`za-core` size threshold), part 02 (CORE-101…113, PRM-001…012), deviation from the crate table of part 01.

## Context

The crate table of part 01 places in `za-core` both the primitives (effect journal, graph, interrupts, tools, capability, bus) and the code built on top of them: the agent loop, budgets, run control. The same section 4.1 calls the loop, compaction, budgets, and guardrails "code over the primitives, not primitives." Ratchet ARC-011 keeps `za-core` under 5000 lines (`xtask/core-size-limit.txt`), and the entire R1-B loop (prompts, history, request assembly, model turn, tool package, driver, budgets, input, resume, then context and the plan B2 detectors) would exceed the threshold already in the first tasks.

## Decision

The new crate `crates/za-agent` holds the code over the primitives:

- application prompts A, blocks `<env>`, `<task>`, `<control>`, escaping of untrusted text, PRM-002 limits (task 7),
- the `MemoryPort` memory port and the `NoMemory` L0 mode (task 7, memory implementation is a separate plan),
- dialogue history, request assembly, model turn, tool package, loop driver, budgets, input, and resume (tasks 8–15), context and detectors (plan B2),
- **control plane** — `RunControl`, `Signals`, `submit_input` (tasks 12, 14). The crate table of part 01 assigns run control to `za-core`, here it is in `za-agent`, because the pause, cancel, and input signals are part of the loop driver, not of the journal primitive.

`za-core` receives only the part 01 primitives: graph, interrupts, tool and registry, capability, event bus, effect slots.

Dependency direction (checked by `cargo xtask policy`, unit tests `xtask/src/policy.rs`):

- `za-agent` depends only on `za-protocol`, `za-store`, `za-core`, `za-llm`, `za-res` from the workspace crates, `zero-agent`, `za-memory`, and the rest are violations.
- `za-agent` and `za-core` pull in `za-llm` with `default-features = false` and an empty feature set (`features` from `cargo metadata`: `http`, `gateway`, `probe` — violation), no HTTP and no `Gateway`, the model only through `ModelPort` (RES-001). Beyond the declaration, the final `za-llm` feature set is checked in the `-p za-agent` build and `-p za-core` (`cargo tree -p … -e normal --target all`), enabling it through its own `[features]` or transitively is also a violation. `resolve` from `cargo metadata` does not work for this, because it combines the features of the entire workspace. A direct `za-agent` dependency on `reqwest` is a violation.
- The lower layers (`za-protocol`, `za-store`, `za-core`, `za-llm`, `za-res`) do not depend on `za-agent` in any form, including dev, only the `zero-agent` binary depends on `za-agent`.
- `za-core` does not depend directly on `za-res` and `reqwest`.

CI builds the crate separately (`cargo check -p za-agent --locked`), when the `za-llm` features are combined with `--workspace`, using the type behind `http`/`gateway` in `za-agent` would go unnoticed (M3 class, R1-A).

## Alternatives

- **Everything in `za-core`, as in the part 01 table.** The ARC-011 threshold would have to be raised in the very first task, and the core would mix primitives with loop policy.
- **Several crates (`za-prompt`, `za-loop`, `za-control`).** The parts of the loop are tightly coupled (the snapshot holds history, budget, and pause exit), and a boundary between them would produce public APIs with no second consumer.

## Consequences

- `za-core` stays under the 5000-line threshold, the threshold is not raised.
- The deviation from the part 01 crate table (including the control plane) is recorded in `docs/journal.md` and here, the specification edit comes with R1-D.
- ZeroAIMemory is connected later through `MemoryPort`, and when the memory crate is connected to `za-agent`, the list of allowed dependencies in `xtask/src/policy.rs` is extended together with this ADR.
