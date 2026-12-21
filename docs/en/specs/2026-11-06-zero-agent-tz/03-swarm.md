# ZeroAgent specification. Part 03. Hierarchy, swarm, bus, control

[Documentation](../../../README.md) · **English** · [Русский](../../../specs/2026-11-06-zero-agent-tz/03-swarm.md)

Covers N-01…N-08, N-17…N-22. The selection rules are built on R07 data. The numbers are starting values and are validated on the arena.

## 1. Hierarchy

```text
Пользователь
    │ команды control, сообщения
Top (главный агент) — диалог, цели, выделяет оркестраторов на задачи
    │ assign_orchestrator(goal, done_when, budget)
    ├─ Orchestrator A → single: сам ведёт работу в один поток
    └─ Orchestrator B → swarm: воркеры W1…Wn
                            │ шина, очередь, blackboard
                            └─ память ZeroAIMemory
```

| ID | Requirement | Priority. |
|---|---|---|
| SWM-001 | Three levels: top, orchestrator, worker. A worker does not spawn subagents. Top solves simple tasks itself and does not create an orchestrator for minor tasks. | P0 |
| SWM-002 | Depth ≤ 3. Limits: number of active runs per tree, per node, per project. | P0 |
| SWM-003 | The total tree budget is deducted top-down. A descendant cannot receive more than the parent's remaining balance. The kill switch stops the entire tree. | P0 |
| SWM-004 | Each run: its own ZAM session, its own context, its own journal, shared `root_id`. | P0 |
| SWM-005 | A subagent receives only the role, `<task>`, and a minimal handoff. The parent's full history is not transferred. Transfer follows the contract: goal, format, boundaries, references. | P0 |
| SWM-006 | A descendant's permissions are no broader than the parent's. Approval is not transferred to the subagent. | P0 |
| SWM-007 | The advantage of three levels over two is not proven (R07). Depth is configurable. The arena compares the variants. | P1 |
| SWM-008 | The number of task transfers is controlled. More than 4 transfers of a single task triggers a `swarm.handoff_warning` event. | P2 |

## 2. Solver: swarm or single stream

The orchestrator model proposes decomposition via `set_plan`: subtasks, dependencies, files, effort estimate. The runtime calculates the benefit deterministically and can refuse the swarm. The forecast is written by the runtime, not the model. By default, **single stream** is selected (N-02).

### 2.1. Algorithm

| Step | Check | Result |
|---|---|---|
| 1 | Work class: read-only (search, reading, review, independent hypotheses) or write. | Read-only proceeds at step 2. Write defaults to single stream. |
| 2 | Dependency graph: critical path close to the sum of tasks. | Single stream (the −70 % case at Google). |
| 3 | Write set: files and symbols from the git graph, import graph, tree-sitter, and the ZAM code map. Granularity is a region, not a file. | Overlap leads to serialization. |
| 4 | Benefit estimate | Formula below |
| 5 | Model strength: with a strong single model the swarm margin is smaller. With a weak local model, writes in a swarm are more dangerous. | Threshold adjustment |
| 6 | Resources: inference slots, VRAM | A single GPU may yield no speedup. A swarm is justified by context isolation or remote slots. |

```text
выигрыш = T_serial − (критический_путь + T_coord + p_conflict · T_merge)
цена    ≈ N · (токены_контекста + токены_задачи)
```

Starting prior values: `p_conflict` 20–40 % per pair when the region overlaps, token multiplier up to 15×, fan-out scale: facts 1 agent, comparisons 2–4, complex overview 10+, write workers 3–5.

| ID | Requirement | Priority. |
|---|---|---|
| SWM-010 | The solver runs before the run, decomposes from `set_plan`, and writes the forecast with input data to `swarm_forecasts`. Only the user can cancel a swarm (SWM-015). | P0 |
| SWM-011 | Prohibit parallel writes to an overlapping region. | P0 |
| SWM-012 | The declared write region is a hypothesis. An on-the-fly correction mechanism is mandatory, otherwise the failure of dynamic admission repeats (46 of 90 runs were blocked). | P1 |
| SWM-013 | Compare the actual against the forecast during operation. If the swarm falls behind, cancel it and continue in a single thread. | P0 |
| SWM-014 | After completion, record the actual and refine the prior values from the journal. | P1 |
| SWM-015 | The user can force-set `single` or `swarm`. The calculation is still recorded. | P1 |
| SWM-016 | Show the cost estimate before a large swarm run. The confirmation threshold is configurable. | P1 |

### 2.2. Typical templates

| Template | When | Mechanics |
|---|---|---|
| Map-reduce read | Search, material processing | Fan-out. Workers write the result externally and pass a reference. Reduce in the orchestrator. |
| Wide research | Hundreds of homogeneous elements | One worker per element, pool by slots |
| Planner–executor | Large code | The planner does not code, the executor does not plan. Tasks with region ownership. |
| Writer–reviewer | Quality | Writes are single-threaded, review on clean context |
| Advisor | Weak model | Consultation without handing over control |
| Adversarial hypotheses | Complex bug | Parallel checks are read-only |

## 3. Bus

The bus is a stream of messages about the work in progress (N-03): read an article, formed a work plan, sent it to the bus, the work entered the queue.

| ID | Requirement | Priority. |
|---|---|---|
| SWM-020 | The bus lives in ZeroAgent on SQLite, not in memory | P0 |
| SWM-021 | Message types: `work_item.created`, `finding`, `change_notice`, `question`, `artifact`, `status`. Addressed messages and topics, no broadcast to everyone | P0 |
| SWM-022 | Bus messages are data, marked tainted by origin. The bus carries no control commands. A work proposal from the bus, including from a tainted source, lands in `draft`, and the orchestrator converts it into `ready` via `work_approve` (scenario N-03) | P0 |
| SWM-023 | At-least-once delivery with idempotency, reading at the step boundary, waking the waiting `wait_events` | P0 |
| SWM-024 | A `change_notice` message is automatically broadcast to the affected executors after a task completes (eliminated 82 % of interference, R07) | P1 |
| SWM-025 | Limits: message size, rate. Large data is passed by reference | P0 |
| SWM-026 | Through a relay, the bus works with a single owner node of the queue | P2 |

### 3.1. Work queue

```text
draft → ready → claimed → running → done
                  │          ├→ failed → ready (retry ≤ N)
                  │          └→ blocked
                  └→ expired (аренда истекла) → ready
```

| ID | Requirement | Priority. |
|---|---|---|
| SWM-030 | Assignment is managed by the runtime, not the model: the scheduler matches `ready` items to slots, captures them atomically (`UPDATE … WHERE state='ready' AND version=?`), and starts a worker with that item. `spawn_worker` creates an item and assigns it immediately | P0 |
| SWM-031 | Lease with heartbeat and epoch: an evicted executor cannot complete the task | P0 |
| SWM-032 | `deps` dependencies block the transition to `ready` | P0 |
| SWM-033 | `write_scope` is checked at capture time against the set of active areas | P1 |
| SWM-034 | Work from the bus is prioritized by the orchestrator, and people can change the priority from the UI | P1 |
| SWM-035 | Idempotent creation: one source does not produce duplicates | P0 |
| SWM-036 | Mirror in ZAM: tasks that must survive the swarm are duplicated as `task` with `claim` (MEM-071) | P1 |

### 3.2. Shared swarm memory

N-01 and N-04 distinguish between memory and the bus:

| Layer | Store | Contents | Lifetime |
|---|---|---|---|
| Bus | Agent SQLite | Progress messages | Swarm lifetime |
| Blackboard | Agent SQLite | Current facts, contracts, and swarm decisions. Each entry has a source and an expiration date | Swarm lifetime |
| Memory | ZeroAIMemory | Decisions, pitfalls, summaries, digests, utilities | Permanent |

| ID | Requirement | Priority. |
|---|---|---|
| SWM-040 | A significant worker decision must always be written to the blackboard (agents mistakenly assume state is shared) | P1 |
| SWM-041 | The orchestrator transfers the swarm's final decisions and conclusions to ZAM | P0 |
| SWM-042 | A worker writes to ZAM only operational data through the gateway, attributed to its own session: `next_step`, pitfalls in place, digests `memory_cache_put` | P0 |
| SWM-043 | ZAM digests (`memory_cache_put`) are shared: the first worker pays for reading, subsequent workers receive `[cache]` | P1 |

## 4. Progress

N-05, N-06: both subagents and the top-level agent are required to report.

| ID | Requirement | Priority. |
|---|---|---|
| SWM-050 | `agent.heartbeat` from the runtime without model involvement: tokens, cost, current tool, time without activity. Free and works regardless of model behavior | P0 |
| SWM-051 | `report_progress(done, next, blocked)` from the model. Combined with the working call in a single turn where possible | P0 |
| SWM-052 | If the model stays silent for K steps, the runtime adds a short reminder | P0 |
| SWM-053 | Progress is built from events without an LLM. There are no background LLM summaries on a timer (they consumed ~16% of spend in Claude Code, R07). LLM summaries are generated only on request | P0 |
| SWM-054 | The parent sees the aggregate of its descendants. The orchestrator enables swarm efficiency tracking (forecast vs. actual) | P0 |
| SWM-056 | Only the owner of a plan can change its progress. A worker reports only on its own steps and cannot rename, complete, or reset someone else's plan | P0 |
| SWM-055 | The `next_step` of a ZAM task is updated automatically upon completion of a plan step (MEM-052) | P1 |

## 5. Management: pause, resume, cancel, correct

The control plane is separated from the bus. A command is a request to the runtime — it fires instantly and works even when the model is hung.

```text
UI / родитель (control_child) / пир с правом control
        │  POST /runs/{id}/control {command_id, action, mode, note, expected_generation}
        ▼
Control Router: авторизация (пользователь или предок по дереву; пир — право control проекта)
        ▼
SQLite: control_commands (pending) → журнал → уведомление
        ▼
Реестр run → AgentHandle { cancel: CancellationToken, state: watch, inbox: mpsc }
        ▼
Цикл: select! { llm_stream, tool_future, state.changed(), cancel.cancelled() }
        ├─ control.ack → журнал → SSE → UI, родитель
        └─ на границе шага → <control> user-сообщение (correct, resume)
```

| Command | The model is streaming. | A tool is running. | Idle. | What the model sees. |
|---|---|---|---|---|
| `pause` | Read to the boundary. At `mode=now`, interrupt the stream. | Finish with a timeout, do not start new steps. | `paused` | Nothing. |
| `resume` | — | — | `<state>` from the journal, the cycle continues. | `<state>` |
| `cancel` | Stream break. | Process tree teardown. | `cancelled` | Nothing. The parent receives an event with partial artifacts. |
| `correct mode=queue` | Read to the end. | Wait. | Next turn. | `<control>` at the step boundary. |
| `correct mode=interrupt` | Break. | Cancel or wait for a safe point. | Immediately. | `<control>` right away. |

| ID | Requirement | Priority. |
|---|---|---|
| SWM-060 | The runtime executes `pause` and `cancel` without the model. A hung local model does not interfere. | P0 |
| SWM-061 | Cascade: pause and cancel propagate to descendants, cancellation via `child_token()`. | P0 |
| SWM-062 | The same applies to the top-level agent. The source is the user only. Commands are accepted even when input is blocked by policy. | P0 |
| SWM-063 | A command is recorded before it is applied. After a restart, `pending` commands are re-applied, and `running` commands without a lease move to `paused`. Auto-resume is configurable. | P0 |
| SWM-064 | `command_id` is unique, `generation` grows; a stale command is rejected. `cancel > pause > correct > resume` takes priority; `cancelled` is terminal | P0 |
| SWM-065 | `control.ack` with status `applied`, `rejected`, `pending_safe_point`. The UI shows the real state | P0 |
| SWM-066 | Only ancestors in the tree and the user can manage a node; workers do not manage their neighbors | P0 |
| SWM-067 | Text from tools, the bus, the web, and peers is never elevated to a management role | P0 |
| SWM-068 | Cancellation with compensation: release the lease, drop the ZAM capture, and keep or roll back the worktree depending on the setting | P0 |
| SWM-069 | Pausing on a local model: release the `action=save` slot before freeing it, and `restore` on resume. Decide based on measurements | P1 |
| SWM-070 | A cancelled stream is not written to history. With `resume`, history is rebuilt byte for byte (`/apply-template` check) | P0 |
| SWM-071 | Out of process and via relay: the command travels in the `control` stream, and `control` and `command_id` verify the right on the target. If contact with the parent is lost longer than the timeout, the worker finishes the current step and pauses (dead-man) | P1 |
| SWM-072 | Freezing a running tool (cgroup freezer, Job Object) is investigated separately. By default, pausing is graceful | P3 |

**Required tests:** commands at every phase (stream, tool, idle); `kill -9` between write and apply; a hung model; a command via relay during a disconnect; a `<control>` spoof line in tool output.

## 6. Parallel writes

| ID | Requirement | Priority. |
|---|---|---|
| SWM-080 | Give each writing worker its own git worktree inside `.zero-agent/work/worktrees/` | P1 |
| SWM-081 | For projects without git, serialize writes instead of using worktrees | P1 |
| SWM-082 | Merge queue: run integration tests after every merge | P1 |
| SWM-083 | Use a neutral agent to resolve conflicts. Auto-merging failing tests is forbidden | P2 |
| SWM-084 | The scheduler splits megafiles and assigns region owners to avoid contention over files | P2 |
| SWM-085 | Model roles: use a strong model for decomposition, review, and conflicts, and a cheap one for execution | P2 |
| SWM-086 | Churn protection: monitor the number of commits and repeated edits to the same section | P2 |

## 7. Model queue and node resources

Covers N-17…N-21. The model and the hardware are a shared resource across all levels: the top agent, orchestrators, the swarm, tasks, the arena, and service calls (compactor, router) never call the model directly. They enqueue a request and wait for the response.

```text
top ─┐                         ┌─► пул «локальные»: llama.cpp, vLLM на этом узле
orch ┼─► очередь запросов ─────┤      параллелизм = слоты, ограничены ресурсами
work ┤   приоритет, ожидание   ├─► пул «облако»: OpenRouter, Anthropic, OpenAI
jobs ┤                         │      параллелизм = лимит провайдера и бюджет
arena┘                         └─► пул «пиры»: модели и слоты других узлов (relay)
                 ▲
       монитор ресурсов: CPU, GPU, RAM, VRAM, диски → допуск или пауза
```

### 7.1. Queue

| ID | Requirement | Priority. |
|---|---|---|
| RES-001 | A single request queue per model endpoint on the node. All runs and service calls enqueue a request and wait for the response. There are no direct calls to the model that bypass the queue | P0 |
| RES-002 | The parallelism of a local endpoint is the number of requests served concurrently. It is determined by resources: server slots (`/props` probe), free VRAM, and KV cache per slot at the current context. Never higher than the number of server slots | P0 |
| RES-003 | Priorities: interactive user request > top agent > orchestrator > worker > tasks > arena (ARN-017). Aging prevents starvation. Cancelling a run removes its requests from the queue | P0 |
| RES-004 | Separate pools and limits for local and cloud models. The cloud pool is bounded by the number of parallel requests per provider, its 429 responses with `Retry-After`, and the budget. The local pool is bounded by slots and resources. The pools do not block each other. | P0 |
| RES-005 | Bind a run to a llama.cpp slot (MDL-011). The queue tries to hand the request to the same slot so as not to lose the prefix cache. | P1 |
| RES-006 | Queue position and wait time are visible in the UI and heartbeat. Queue waiting is not treated as a hang. The stall detectors and dead-man account for it. | P0 |
| RES-007 | Long waiting does not turn a run into `failed`. It stays in the queue or moves to `paused` with reason `queue`. | P0 |
| RES-008 | Queue metrics: length, p50/p95 wait, slot utilization, cache hit ratio per slot. | P1 |

### 7.2. Resource control

| ID | Requirement | Priority. |
|---|---|---|
| RES-010 | Node resource monitor: CPU load, RAM, GPU load and memory (VRAM), persistent storage — HDD, SSD, and other volumes. Poll once per second, without an LLM. | P0 |
| RES-016 | Persistent storage: free space and I/O load per volume where the agent keeps data — projects, `ZA_HOME` (journals, blobs), models, `uv` and `cargo` caches, worktree, spill, browser profiles. Account for agent usage by category. | P0 |
| RES-017 | Operations with a large write (model download, cloning, build, unpacking, output flush, worktree) declare their volume in advance. If there is not enough space with a safety margin, the requester waits and the user gets a notification offering to clear the agent caches. | P0 |
| RES-018 | Low free space on the journal volume: the journal and the memory outbox are always written. New background operations stop so as not to lose confirmed events (Review Focus of plan R0). | P0 |
| RES-019 | Forecast volume fill by growth rate and warn in advance. Clean up only agent caches and only with confirmation. The agent does not delete project data. | P1 |
| RES-011 | Resource request: starting a model, worker, browser, heavy process, or utility declares expected consumption by profile. The estimate is refined from past runs. | P1 |
| RES-012 | Threshold-based admission: if free resources are below the set margin, subsequent requesters are paused with a waiting-for-resource status and resume automatically once resources are freed. Already running ones continue. | P0 |
| RES-013 | Reserve for the user: interactive work is not paused because of background jobs or the arena. | P0 |
| RES-014 | Critical shortage (for example, RAM below the emergency threshold): notify the user and pause background runs from the lowest priority up, so as not to drive the node into OOM. | P1 |
| RES-015 | The swarm solver accounts for slots and resources: no more workers than can actually be served. Otherwise they only wait in the queue (SWM-010, step 6). | P0 |

### 7.3. Resources of other nodes

| ID | Requirement | Priority. |
|---|---|---|
| RES-020 | Network nodes publish their model set, free slots, and resources via relay. Presence is kept up to date. | P1 |
| RES-021 | When local resources are short or the queue is large, the orchestrator offers the user to use hardware from other nodes: running workers on them (RLY-061) or using their models (RLY-064). The offer shows an estimated time gain. | P1 |
| RES-022 | Distribution across several hosts happens after the user consents or under a project policy of "allowed automatically". The distributor accounts for model availability, slots, network latency, and data access. | P1 |
| RES-023 | Work without shared writes distributes best: search, reading, and processing materials. Work with code on another node runs on a separate branch and merges through the merge queue (SWM-082). | P1 |
| RES-024 | A remote request joins the executing node's queue with a priority lower than that node's own user. | P1 |

## 8. Plan re-evaluation

Covers N-22.

| ID | Requirement | Priority. |
|---|---|---|
| SWM-090 | On any change, the entire plan is revised, not just the next step. A change is a user or parent edit (`correct`), a new user message, a task failure or block, a divergence between fact and the swarm's forecast, external file changes, or changes in resources or available nodes. | P0 |
| SWM-091 | The deterministic part is handled by the runtime without a model: recalculation of dependencies, resources, the swarm forecast, and statuses. The substantive part is handled by a single call to the plan owner's model (the top-level agent or orchestrator). | P0 |
| SWM-092 | Result: a new plan version with a diff. Unnecessary elements are cancelled, affected workers receive `change_notice`, and if needed the mode switches between `single` and `swarm`. | P0 |
| SWM-093 | Reassessments are merged: multiple changes in a short time window produce a single reassessment. The frequency is limited by the budget. | P1 |
| SWM-094 | The plan diff and the reason for the reassessment are visible in the UI. | P1 |

## 9. Acceptance criteria for this part.

| ID | Criterion |
|---|---|
| AC-SWM-1 | The forecast and actual result are recorded for every run. On the arena set, the solver is no worse than always-single-thread in cost per success. |
| AC-SWM-2 | Scenario S6: 200 articles, a work queue, a report. Pause and edit mid-process without losing work. |
| AC-SWM-3 | All tests in section 5 pass on Windows and Linux. The relay test is included in acceptance R3. |
| AC-SWM-4 | Parallel writes to overlapping areas never occur across a set of 100 runs (acceptance R3, together with worktree and merge queue). |
| AC-SWM-5 | "Swarm on a single GPU" experiment: time, tokens, and quality are measured (fills the R07 research gap). |
| AC-SWM-6 | No model request bypasses the queue. When VRAM is exhausted, new requesters wait and active ones do not crash. |
| AC-SWM-7 | A user edit during swarm execution produces a new version of the entire plan with a diff. Cancelled elements are not executed. |
