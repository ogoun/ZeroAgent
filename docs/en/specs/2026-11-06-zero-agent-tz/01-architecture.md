# ZeroAgent specification. Part 01. Architecture and operations

[Documentation](../../../README.md) · **English** · [Русский](../../../specs/2026-11-06-zero-agent-tz/01-architecture.md)

## 1. Component overview

```text
                    браузер пользователя (SPA, Svelte 5)
                          │ HTTPS/HTTP loopback: SSE, POST, WS (терминал)
┌─────────────────────────▼──────────────────────────────────────────────┐
│ ZeroAgent (daemon)                                                     │
│  ┌──────────┐ ┌────────────┐ ┌───────────┐ ┌──────────┐ ┌───────────┐  │
│  │ za-server│ │ control    │ │ scheduler │ │ za-peer  │ │ za-arena  │  │
│  │ API, UI  │ │ router     │ │ jobs      │ │ сеть     │ │ экспорт   │  │
│  └────┬─────┘ └─────┬──────┘ └─────┬─────┘ └────┬─────┘ └─────┬─────┘  │
│       └─────────────┴──────┬───────┴────────────┴─────────────┘        │
│  ┌─────────────────────────▼───────────────────────────────────────┐   │
│  │ za-core: runs, журнал, эффекты, граф, capability, шина          │   │
│  └──┬──────────┬──────────┬───────────┬─────────┬─────────┬────────┘   │
│  za-llm    za-tools   za-memory    za-mcp   za-skills  za-browser      │
│     │          │          │           │                                │
│     │     za-jail (запуск процессов)                                   │
│     │          │          │           │                                │
└─────┼──────────┼──────────┼───────────┼────────────────────────────────┘
      │          │          │           │
 рантайм LLM  дочерние   zam-server    MCP-серверы
 llama.cpp,   процессы   (внешний      (процессы)
 vLLM, облако            сервис) ──── Qdrant

                                         ▲
 другие ZeroAgent ◄──WSS, токен──► zero-agent-relay
```

**Principle.** The agent cycle has no direct file or network access: everything goes through `Tool` and `Effect`, so everything is captured in the journal. Secrets remain in the daemon.

## 2. Processes and binaries

| Binary | Role | Where it runs |
|---|---|---|
| `bfg` | ZeroAgent, daemon, and command-line client (`bfg run`, `bfg doctor`) | Windows service, systemd unit, or a regular process |
| `zero-agent-relay` | Agent communication service | Any machine with a public address |
| `za-desktop-helper` | Desktop control | User session (only when enabled, P2) |

Requirements:

| ID | Requirement | Priority. |
|---|---|---|
| ARC-001 | A single self-contained `bfg` binary with a built-in UI (`memory-serve`, as in ZAM). Fallback option: `rust-embed` | P0 |
| ARC-002 | Platforms: Windows x64, Linux x64. Static `x86_64-unknown-linux-musl` build for installation into arena containers | P0 |
| ARC-003 | No Node, Python, or Docker in the core runtime. Optional dependencies (Node for Playwright MCP, uv) are installed under management and can be disabled | P0 |
| ARC-004 | Run modes: background service and explicit launch from the terminal. Core behavior is identical | P0 |
| ARC-005 | Multiple projects in a single daemon, each with its own runs and ZAM solution | P0 |
| ARC-006 | A daemon crash and restart do not lose a single confirmed event | P0 |

## 3. Workspace structure

Workspace modeled on `codex-rs`: protocol separate from the core, process launch under a separate trace.

| Crate | Responsibility | Depends on |
|---|---|---|
| `za-protocol` | Event types, commands, and APIs are versioned separately. | — |
| `za-store` | SQLite: writer, readers, migrations, conformance suite. | `za-protocol` |
| `za-core` | Run, journal, effects, graph, interrupts, capability, bus, control plane. | `za-store`, `za-llm` (trait) |
| `za-llm` | Providers, profiles, normalization, tokens. | `za-protocol` |
| `za-tools` | Native tools. | `za-jail` |
| `za-jail` | `Runner` trait: process spawning, tree, limits. Implementation without isolation, SEC-100 extension point. | — |
| `za-shellparse` | Bash and PowerShell parsing for rules and UX. | — |
| `za-memory` | ZeroAIMemory client and gateway, HTTP only. | `za-protocol` |
| `za-mcp` | MCP client and server, inventory, pins. | `rmcp` |
| `za-skills` | Discovery, activation, lock, installation. | — |
| `za-browser` | `BrowserDriver` trait, sidecar, CDP. | `za-mcp` |
| `za-sched` | Jobs, leasing, calendar. | `za-store` |
| `za-peer` | `PeerTransport` transport, project-scoped access, streams. | `za-protocol` |
| `za-server` | HTTP API, SSE, WS, built-in UI, AG-UI adapters. | `za-core` |
| `za-adapters` | ACP, A2A, ATIF, OTLP | `za-protocol` |
| `za-arena` | Run registry, statistics, replay. | `za-protocol` |

**ARC-010 (P0).** The dependency direction is enforced in CI. `za-core` does not depend on `za-server`, `za-peer`, or `za-browser`.

**ARC-011 (P0).** Size ratchet: CI compares `za-core` line counts against a recorded threshold. Any threshold increase is logged in the changelog with a reason.

### Stack

| Area | Choice | Fallback | Risk |
|---|---|---|---|
| Runtime, HTTP | `tokio`, `axum 0.8`, `tower-http` | — | axum 0.x |
| SQLite | `rusqlite` bundled, writer thread | `sqlx` | No request validation at compile time |
| Migrations | As in ZAM, `rusqlite_migration` as fallback | — | — |
| LLM client | Custom thin `za-llm` on `reqwest` | `genai` | Support for custom code |
| MCP | `rmcp` with version pinning | Custom thin client: stateless core is simpler than the old one | Rust SDK in beta as of revision 2026-07-28 |
| PTY | `portable-pty` | `process-wrap` without PTY | Rare releases |
| Git | Read `gix`, write with system `git` | `git2` | gix 0.x |
| Diff, patch | `similar`, `diffy` | — | — |
| Parsing | `tree-sitter`, bash, powershell | — | Pinning as in ZAM |
| Search in files | `grep-searcher`, `ignore` | — | — |
| Cron | `croner` | `cron` | DST not verified |
| Schemas | `schemars`, `jsonschema` | — | — |
| Logs | `tracing`, OTLP behind a feature flag | — | GenAI conventions in Development status |
| TLS | `rustls`, `rcgen` | — | — |
| Time | `jiff`, as in ZAM | — | — |
| Hashes | `blake3` | — | — |

**ARC-012 (P0).** Dependencies are minimal (N-13). Regular libraries from crates.io and npm with pinned versions are allowed, including protocol (`rmcp`, `agent-client-protocol`) and system (`mxc-sdk`) ones. Prohibited: copying code from other agents and harnesses, connecting them as a submodule, `git =` or `path =`, and depending on agent frameworks. ZeroAIMemory code is not included in the build. CI checks `Cargo.lock`, licenses, and known vulnerabilities (`cargo deny`, `cargo audit`). A new dependency is added only with a recorded reason.

## 4. Execution model

### 4.1. Core primitives

The core has eight primitives (R03). Everything else is built on top of them.

| Primitive | Purpose |
|---|---|
| `Effect` | The single gateway to nondeterminism. A replay returns the recorded result. |
| `Journal` | An append-only log, the source of truth. |
| `Node`/`Graph` | An explicit state machine with `Goto`, `Fan`, `Suspend`, `Done` transitions. |
| `Interrupt` | Terminal step result: approval, input, external result, timer, unknown outcome. |
| `Tool` | A schema consisting of a type, a mandatory effect class, and an approval rule. |
| `Capability` | Toolset, hooks, instructions, settings. |
| `Model` | A normalized stream with an explicit output mode. |
| `AgentEvent` | An internal bus with adapters. |

These exist above them as code, not as primitives: the agent loop, handoff, subagents, swarm, guardrails, memory, compaction, budgets, and jobs.

**Do not do:** full Pregel channels, GroupChat and roles as primitives, a DSL in the core, an abstraction over external engines, or durability modes `async/exit` without measurement.

### 4.2. Reliability semantics

| ID | Requirement | Priority. |
|---|---|---|
| CORE-001 | At-least-once guarantee per step. An exactly-once promise is prohibited. | P0 |
| CORE-002 | Effect protocol: write intent → execute → write receipt. | P0 |
| CORE-003 | On recovery, an intent without a receipt: `Pure`, `ReadOnly`, `Idempotent` classes are repeated, and `NonIdempotent` generates `Interrupt(UnknownOutcome)`. | P0 |
| CORE-004 | The idempotency key is derived from `(run_id, step_id, effect_seq)` and journaled. | P0 |
| CORE-005 | Writes are synchronous, with WAL and group commit. By default `synchronous=NORMAL`: it survives a process crash, but may lose the last transactions on a power loss. Intents for `NonIdempotent` effects are written with `FULL` so that an irreversible action is not blindly repeated. A `NonIdempotent` receipt is written with `NORMAL`: after a power loss, an executed action may end up without a receipt and produce a false `unknown_outcome` — this is safe, a human resolves it. Measurement on the target station: FULL 31–33 ms for a single write. | P0 |
| CORE-006 | Resume: snapshot + tail replay + run of the unfinished node. Completed effects of the node are served from the journal. | P0 |
| CORE-007 | The interruption ID is derived deterministically, and the mapping is not positional. | P0 |
| CORE-008 | `graph_hash` is verified on resume. A mismatch produces an explicit refusal without explicit authorization. | P1 |
| CORE-009 | The fork inherits the journal up to `fork_seq`. The boundary is placed at a point that is safe for call–result pairs, external effects are marked as completed, and the working tree is restored from a snapshot. | P1 |
| CORE-010 | Rolling back context without rolling back the environment is prohibited: the checkpoint references a working tree snapshot. | P1 |
| CORE-011 | Authorization and a sent external request are irreversible, and rollback does not undo them. The model sees this in `<state>`. | P1 |
| CORE-012 | The checkpoint contains data only, with no paths to code and no callbacks. | P0 |

### 4.3. Run states

```text
queued → running ⇄ paused → done | partial | blocked | failed | cancelled
             │  ↘ pausing ↗       ▲
             │  ↘ cancelling ─────┘
             └─ blocked_on_budget (выход через correct или resume)
```

A provider failure, a rate limit, and a resource shortage move the run to `paused` with a reason, not to `failed`.

Additionally, cancellation is allowed from any non-terminal status (`queued`, `running`, `pausing`, `paused`, `blocked_on_budget` → `cancelling`; `queued` → `cancelled` directly). From `pausing`, `running` (the continuation arrived before the pause took effect), `paused`, and `failed` are allowed. The runtime can move `running` directly to `paused` if it places the pause itself at a safe point (waiting for a user decision, a provider failure). The reason is written to the `run.status` event. The transition through `pausing` remains for a pause by command, which waits for a step boundary. The transition table is `za-protocol::RunStatus::can_transition`.

## 5. Data

### 5.1. Location

| What | Where | Write with native tools |
|---|---|---|
| Global database, secrets, agent configuration, journals | `ZA_HOME` (`%LOCALAPPDATA%\zero-agent`, `~/.local/share/zero-agent`) | No |
| Project journal and blobs | `ZA_HOME/projects/<project_id>/` | No |
| Project configuration | `<project>/.zero-agent/config.toml`, `skills/`, `AGENTS.md` | Read-only |
| Working data | `<project>/.zero-agent/work/` (spill, tools, browser, worktrees) | Read and write. Under `.gitignore`. |
| Identity of the ZAM solution | `<project>/.zeroaimemory/solution.toml` | Read-only |

**ARC-020 (P0).** The journal is stored outside the project directory so that it does not end up in git and does not get in the way. This does not protect against shell commands.

**ARC-021 (P0).** No agent temporary file is created in the system `%TEMP%` and `/tmp`. Child processes are given `TMP`, `TEMP`, and `TMPDIR` inside `.zero-agent/work/tmp/<run>/`.

### 5.2. SQLite schema (minimum)

Global database `agent.db`: `projects`, `peers`, `peer_acl`, `jobs`, `job_runs`, `grants`, `secrets_meta`, `models`, `model_profiles`, `mcp_servers`, `skills_inventory`, `arena_runs`.

Project database `journal.db`:

```sql
runs(id, project_id, parent_id, root_id, role, status, graph_hash,
     fork_of, fork_seq, zam_session, worktree, budget_json, model_profile,
     created_at, updated_at, generation);

events(seq INTEGER PRIMARY KEY, id BLOB /*UUIDv7*/, run_id, parent_seq, ts,
       actor, kind, schema_v, payload JSON, blob_ref, tainted INT);

effects(run_id, effect_key, class, intent_seq, receipt_seq, blob_ref,
        PRIMARY KEY(run_id, effect_key));

interrupts(id, run_id, kind, status, payload, response, expires_at);
control_commands(command_id PRIMARY KEY, run_id, action, mode, note,
                 issued_by, generation, state, created_at, applied_at);
snapshots(run_id, seq, state);
blobs(hash PRIMARY KEY, size, path_or_data, mime);

plans(run_id, version, sha256, body, attested_by, attested_at);
evidence(id, run_id, claim, kind, ref, verdict, created_at);
checkpoints(id, run_id, seq, git_ref, created_at);

work_items(id, swarm_id, parent, state, deps, write_scope, payload,
           lease_owner, lease_epoch, lease_expires, version, budget,
           idempotency_key, created_at, updated_at);
bus_messages(id, swarm_id, topic, from_run, to_run, kind, payload, tainted, created_at);
blackboard(id, swarm_id, key, value, source_run, expires_at);
swarm_forecasts(swarm_id, mode, reason, expected_gain, actual_gain, inputs_json);

memory_outbox(id, kind, payload, idempotency_key, state, attempts, next_at);
usage(run_id, model, input, cached, output, reasoning, gpu_ms, cost_eq, ts);
audit(seq, prev_hash, hash, actor, action, target, ts);
```

Requirements:

| ID | Requirement | Priority. |
|---|---|---|
| ARC-030 | One writer thread per file, a command queue, and a pool of readers. | P0 |
| ARC-031 | SQLite ≥ 3.51.3, verified in CI and in `doctor` (fixes the WAL-reset bug). | P0 |
| ARC-032 | Large payloads in `blobs` are stored by BLAKE3, with a reference kept in the journal. | P0 |
| ARC-033 | FTS5 over text events. Verify availability in the bundled build with a test. | P1 |
| ARC-034 | `Store` conformance tests from day one. | P0 |
| ARC-035 | WAL checkpoints with file growth control during long-running readers. | P0 |
| ARC-036 | `seq` serves as the cursor for `Last-Event-ID` and for replication through a relay. | P0 |
| ARC-037 | The journal retention period is configurable, and blobs are cleaned up by reference. By default, no automatic deletion. | P1 |
| ARC-038 | Vectors are not stored in ZeroAgent. Semantic search is delegated to ZAM. | P0 |

## 6. Protocols

### 6.1. Events

`AgentEvent` is written to the journal. The UI, CLI, relay, and arena read a single stream with resumption via `seq`.

Required event families: `run.*` (created, status), `turn.*`, `model.request`, `model.delta`, `model.usage`, `tool.started`, `tool.delta`, `tool.finished`, `interrupt.*`, `control.*`, `progress.report`, `agent.heartbeat`, `plan.updated`, `file.changed`, `checkpoint.created`, `memory.*`, `bus.*`, `swarm.*`, `budget.*`, `evidence.*`.

The schema is versioned by the `schema_v` field. Adapters project the journal:

| Adapter | Direction | Priority. |
|---|---|---|
| Internal JSON + SSE | Web UI | P0 |
| ATIF v1.8 | Arena, traces | P1 |
| AG-UI | External frontends. SSE and interruption semantics are compatible. | P2 |
| ACP (Agent Client Protocol) | Editors, Harbor, using third-party harnesses as workers | P1 |
| A2A | External agents | P2 |
| OTLP with `gen_ai.*` attributes | External observability | P2 |

### 6.2. HTTP API (version `/api/v1`)

| Group | Routes |
|---|---|
| Projects | `GET/POST /projects`, `GET/PATCH/DELETE /projects/{id}`, `POST /projects/{id}/trust` |
| Runs | `POST /projects/{id}/runs`, `GET /runs/{id}`, `GET /runs/{id}/tree`, `POST /runs/{id}/messages` |
| Events | `GET /events?project=&after_seq=` (SSE), `GET /runs/{id}/events` |
| Management | `POST /runs/{id}/control {command_id, action, mode, note, expected_generation}` |
| Interrupts | `GET /interrupts`, `POST /interrupts/{id}` |
| Files | `GET /projects/{id}/files`, `GET /files/content`, `GET /runs/{id}/diff`, `POST /checkpoints/{id}/restore` |
| Terminal | `WS /terminals/{id}` |
| Tasks | `GET/POST /jobs`, `PATCH/DELETE /jobs/{id}`, `POST /jobs/{id}/run`, `GET /jobs/{id}/history` |
| Models | `GET/POST /models`, `POST /models/{id}/probe` |
| MCP, skills, utilities | `GET/POST /mcp`, `GET/POST /skills`, `GET /tools-registry` |
| Peers | `GET/POST /peers`, `GET /peers/{id}/projects`, `PATCH /peers/{id}/acl` |
| Memory | `GET /memory/status`, `GET /memory/outbox`, read proxy for UI |
| Arena | `GET/POST /arena/runs`, `GET /arena/compare` |
| Service | `GET /health`, `GET /ready`, `GET /metrics` |

Errors follow RFC 9457. All mutating requests accept `Idempotency-Key`. OpenAPI is published, and the version is verified by contract tests.

## 7. Configuration

**ARC-040 (P0).** Layers: built-in defaults → global TOML → project `.zero-agent/config.toml` → `ZA_<SECTION>__<KEY>` variables → arguments. Schema is the same as ZAM.

**ARC-041 (P0).** Project configuration cannot relax the global security policy and is not read until the project is trusted (SEC-030).

**ARC-042 (P1).** `bfg config explain` shows the final value and source of each key.

Main sections: `server`, `models`, `context`, `tools`, `network`, `memory`, `swarm`, `budgets`, `skills`, `mcp`, `relay`, `scheduler`, `ui`, `arena`, `telemetry`.

**ARC-043 (P0).** Outbound telemetry is disabled and absent by default.

## 8. Observability

| ID | Requirement | Priority. |
|---|---|---|
| OPS-001 | `tracing` with levels and JSON logs | P0 |
| OPS-002 | Metrics: tokens, cached tokens and cache ratio, time to first token, throughput, steps, errors by class, call repairs, compactions, cost per run | P0 |
| OPS-003 | Inspector of sent bytes: the exact request to the model for each turn, with the context broken down by layer | P0 |
| OPS-004 | Diff of rendered prefixes on `cached_tokens` failure | P1 |
| OPS-005 | Cost attribution by skill, subagent, MCP server, and memory | P1 |
| OPS-006 | OTLP export behind a flag | P2 |
| OPS-007 | `GET /metrics` in Prometheus format | P2 |

## 9. Long-running operation and maintenance

| ID | Requirement | Priority. |
|---|---|---|
| OPS-010 | Windows service via `windows-service`, systemd unit with `Type=notify` and watchdog. R2 stage: without it there is no survival across a reboot (G6, SCH-011) | P0 |
| OPS-011 | Ping the watchdog only from the loop that checks the scheduler and the SQLite writer | P1 |
| OPS-012 | `jobs` with lease and epoch. An expired lease is released. `tool.started` without `tool.finished` on recovery yields `unknown` status | P0 |
| OPS-013 | Tool process tree: Job Object without breakaway, process group, or cgroup. Killing the daemon terminates its descendants | P0 |
| OPS-014 | `bfg doctor`: versions, ports, GPU, models, ZAM, SQLite, permissions, migrations, with safe fixes | P0 |
| OPS-015 | Versioned migrations. Take a backup before migrating. The schema stays forward-compatible for one version | P0 |
| OPS-016 | Update: download → verify signature → back up the database → `versions/<ver>/` → switch over → health check → confirm or roll back | P2 |
| OPS-017 | The binary name contains no `update`, `setup`, or `install`. Embed the manifest (UAC heuristic) | P1 |
| OPS-018 | Sign releases. Installation must not require `curl \| bash` | P1 |
| OPS-019 | Backup and restore: `bfg backup`, database snapshot via SQLite Online Backup | P1 |
| OPS-020 | Shutdown mode: wait for a safe point, move the run to `paused`, and resume after startup according to the setting | P0 |
| OPS-021 | Keep the project changelog, the work journal, and the documentation up to date from the first commit | P0 |

## 10. Non-functional requirements

Design goals, refined by measurement on the target station.

| ID | Parameter | Purpose |
|---|---|---|
| NFR-01 | Daemon startup until the API is ready | ≤ 2 s |
| NFR-02 | Harness overhead per turn, excluding the model and the tool | ≤ 50 ms p95 |
| NFR-03 | Time from `pause` to application outside the tool | ≤ 200 ms |
| NFR-04 | Stream cancellation and process tree | ≤ 2 s |
| NFR-05 | First message in the UI after the event | ≤ 100 ms |
| NFR-06 | Share of cached prefix on turns without compaction | ≥ 90 % |
| NFR-07 | 1 million journal events without UI read degradation | p95 ≤ 100 ms per page |
| NFR-08 | Loss of confirmed events on `kill -9` | 0 |
| NFR-09 | RSS daemon without a browser | ≤ 200 MB |
| NFR-10 | Active runs in parallel per node | ≥ 50 (limited by model slots, not by the core) |
| NFR-11 | Binary size | ≤ 80 MB |
