# ADR 0001. Crate `za-res` for node resources, queue to models — in `za-llm`

[Documentation](../../README.md) · **English** · [Русский](../../adr/0001-resources-crate-and-model-queue.md)

- Status: accepted (R1-A, 2026-11-09). Source: plan decision D1, `docs/plans/2026-11-09-r1a-models.md`.
- Requirements: RES-001…RES-018, MDL-012, ARC-010, ARC-011.

## Context

R1-A introduces a resource monitor (CPU, RAM, GPU, VRAM, volumes) and a shared queue to all models (RES-001). It is necessary to decide where they live. Resources are needed not only by models: R1-C (build, cloning, large writes RES-017) and R2 (browser, workers) also wait for admission based on RAM and disk. The queue, however, is tied to model endpoints: groups, places by llama.cpp slots (D8), cloud budget (D14), cooldown by `Retry-After`. The core (`za-core`) must see a model only through the `ModelPort` trait and must not grow beyond the 5000-line threshold (ARC-011).

## Decision

- New crate `za-res`: resource snapshots (`ResourceMonitor`, `ResourceSnapshot`), request admission by thresholds (`Admission`, D10, D30), disk space reservation (`DiskReservations`). From crate `za-*` it depends only on `za-protocol`.
- The queue (`queue`), retries and circuit breaker (`resilience`), llama.cpp slots (`slots`) and `Gateway` — in `za-llm` behind the `gateway` feature. The queue receives `Admission` from outside and queries it before granting a place.
- `za-core` connects `za-llm` with `default-features = false`: only the canonical format and `ModelPort`.
- `cargo xtask policy` checks both directions of dependencies.

## Alternatives

- **Everything in `za-llm`.** Simpler for now, but R1-C and R2 would pull in the entire model layer just to check free RAM, and resource admission would become a "model" concept.
- **Queue in `za-res`.** The queue knows endpoints, cloud groups, budgets and `Retry-After` — these are model concepts; `za-res` would have to depend on `za-llm` or duplicate its types.
- **Monitor in `za-core`.** Violates ARC-011 (the core grows) and pulls `sysinfo` into the core.

## Consequences

- Resource consumers in R1-C and R2 take `Admission`/`DiskReservations` without the model layer.
- `za-llm` with the `gateway` feature depends on `za-res`; without features — it does not (pure types for the core). The resource wait state is passed as a string (`WaitState::WaitingResource { kind }`) so that the pure part of `za-llm` does not depend on `za-res`.
- The `zero-agent` binary assembles the monitor, admission and `Gateway` itself (`models::start_gateway`); in R1-B this will move into the daemon.
