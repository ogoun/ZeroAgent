# ADR 0002. GPU metrics via a `nvidia-smi` process rather than NVML

[Documentation](../../README.md) · **English** · [Русский](../../adr/0002-gpu-metrics-via-nvidia-smi.md)

- Status: accepted (R1-A, 2026-11-09). Source: solution of plan D6, `docs/plans/2026-11-09-r1a-models.md`.
- Requirements: RES-010, MDL-012, Review Focus 4 of plan R1-A, and the workspace constraint `unsafe_code = "forbid"`.

## Context

Admission of requests to local models takes VRAM into account (D10, D30), and `resources` and `doctor` report the GPU. The main machine is an RTX 3090 under Windows (WDDM), and CI runs on machines without a GPU. The metrics source must work in our code without `unsafe`, without heavy dependencies, and degrade gracefully without NVIDIA: a GPU from another vendor, no driver, or `nvidia-smi` returning `[N/A]`.

## Decision

- Each measurement is a separate `nvidia-smi --query-gpu=index,name,uuid,utilization.gpu,memory.total,memory.used,memory.free,temperature.gpu --format=csv,noheader,nounits` process with a 5 s timeout, `kill_on_drop`. On Windows, use `CREATE_NO_WINDOW`.
- Start the process with a cleared environment (`ZA_SECRET_*` keys are not inherited) and a temporary directory `ZA_HOME/work/tmp/monitor` (D33).
- Poll every 2 s while the GPU is available. If there is no `nvidia-smi`, an error, or a timeout, apply `GpuStatus::Unavailable { reason }` and retry after 60 s. The `[N/A]` fields are `None`.
- The path to the executable is configurable: `[resources] nvidia_smi`.
- An unavailable GPU does not block admission permanently. `doctor` reports it as `warn`.

## Alternatives

- **NVML via `libloading`.** `Library::new` is `unsafe fn`, which `unsafe_code = "forbid"` forbids.
- **`nvml-wrapper`.** A safe API, but it pulls in `libloading` and the `wrapcenum-derive → darling → syn` proc-macro chain, which conflicts with the minimal-dependency requirement (N-13).
- **`sysinfo` only.** It does not provide NVIDIA VRAM.
- **WMI / DXGI on Windows.** These would require `unsafe` or COM wrappers, plus a separate path for Linux.

## Consequences

- Starting a process every 2 s is negligible overhead. The GPU measurement runs as a separate monitor task and does not block CPU, RAM, or volumes.
- AMD and Intel remain "unavailable" for now (P2, later as a separate source behind the same `GpuStatus`).
- Live check on an RTX 3090 (2026-11-09): `zero-agent resources` and `doctor` report `NVIDIA GeForce RTX 3090: всего 24576 МиБ`. With a nonexistent `nvidia_smi`, the result is `warn` and exit code 0.
