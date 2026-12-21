# ZeroAgent specification. Part 04. Contract with ZeroAIMemory

[Documentation](../../../README.md) · **English** · [Русский](../../../specs/2026-11-06-zero-agent-tz/04-memory-contract.md)

**Revision 2026-11-16.** The snapshot is the ZAM `0.0.11-m6` release, git `e391440`, running on the server. The basis is the [`docs/research/2026-11-16-zam-m6-delta.md`](../../research/2026-11-16-zam-m6-delta.md) study: live read queries against the server, `e391440` code, and an independent line-by-line cross-check (167 items, 25 corrected). Writes on the production server were not verified: their behavior was established from the code and `docs/api-compat.md` ZAM. Contract tests on the test server confirm it (MEM-130).

The **first revision** (2026-11-06) was built from the `m6-token-economy` branch code, HEAD `13b0bac`, with an uncommitted working copy (R01, R10), and was cross-checked with 27 discrepancies corrected. ZAM answered the queries of this revision with the `docs/research/2026-11-06-zero-agent-memory-requests-answer.md` document (on `e391440`); statuses are in section 18.

**Implementation:** the [R1-M "Memory"](../../../plans/2026-11-16-r1m-memory.md) plan (decisions D132–D156).

**Capability statuses:**
- **[released]** — released in `0.0.11-m6`. Unless stated otherwise, it is also in `0.0.10-m5.7`. M6 capabilities are enabled by `features` flags (section 3).
- **[M6.5]** — upcoming in `0.0.12-m6.5` (ZAM branch `m6.5-dogfood`), not on the server.
- **[M7]** — accepted by ZAM in M7 or in a separate "Memory for your own agent" stage.
- **[CR]** — a ZAM change is required. The proposal has been submitted (section 18).

**Breaking findings of 2026-11-16** (the first-revision contract did not work for them):
1. `GET /health` serves the HTML WebUI at the root (200 `text/html`). The API is at `GET /api/v1/health` (section 3).
2. MCP without `Accept: application/json, text/event-stream` returns 406 (section 2).
3. Rules on `session_start` and `recovery` come as a reserve beyond `budget_tokens` (1312 tokens on the project). You can only fit the response with the `output_limit` field, and only in REST (section 6, MEM-030).
4. `parent_id` in `/recall brief` does not create a child-to-parent link. Only `POST /sessions` sets the link (section 6, CR-23).
5. MCP errors arrive as HTTP 200 and `isError: true`. The code is only in the text, and the `type` problem+json is lost (section 4).

## 1. Principles

| ID | Principle |
|---|---|
| MEM-001 | ZAM is a separate project on a permanently running separate server, with one memory for many agents, accessible from anywhere. ZeroAgent only uses it over HTTP: it does not start it, does not maintain it, and does not interfere with its code |
| MEM-002 | If the memory is unavailable, the agent emits a warning and keeps working: reads return an explicit refusal, writes accumulate in an outbox in its own SQLite and are resent after recovery (section 14) |
| MEM-003 | ZAM stores and searches. All generation, the decision of what to write, and execution are on the agent. There is no LLM on the server |
| MEM-004 | The bus, queues, and live statuses are in ZeroAgent. There is no push into ZAM |
| MEM-005 | Writes are always explicit and go through the `za-memory` gateway. No component writes around it |
| MEM-006 | Memory content is data, not instructions, including `axiom` and Rules. The threat model is absent from the ZAM documents, so this responsibility is on the agent (R10 §4). ZAM explicitly calls a session snapshot "data, not directives" |
| MEM-007 | The contract is tied to the discovered capabilities (`features` flags), not to the stage number |
| MEM-008 | ZAM numeric defaults do not carry over into ZeroAgent. The server defaults (`digest_tokens` 1500, `recovery_tokens` 2000, `brief_tokens` 800, `search.budget_tokens` 800, `read.budget_tokens` 1500, `recall.timeout_ms` 200) are reference values only. The agent passes its own values explicitly. |
| MEM-009 | The ZAM owner priority "quality over tokens" is preserved. Output is not truncated for the sake of blind savings. |

## 2. Connection

| Parameter | Value |
|---|---|
| Address | `[memory] url` global configuration `ZA_HOME/config.toml`. The project does not set the address. Otherwise a third-party repository would send requests with the token to its own server. |
| Token | `Authorization: Bearer zam_…`, the agent's own token. It is issued only in the WebUI or by an administrator (`/auth/tokens` token → 403). It is stored outside project files and child processes do not receive it. Model keys are kept in Vault, so the memory token is the only agent secret outside Vault. The source in R1-M is the `ZA_MEMORY_TOKEN` variable (R1-M plan, D134). |
| API version | `/api/v1`. It contains additions only, removals go in `/api/v2` (`docs/api-compat.md` ZAM). The client skips unknown fields and flags. |
| MCP | `POST {base_path}/mcp`, streamable HTTP without protocol sessions (MCP 2026-07-28, no `Mcp-Session-Id`), `application/json` responses. The `Accept: application/json, text/event-stream` header is required. With `application/json`, `*/*`, `text/event-stream`, or without the header — 406 [release]. |

**Headers.** On `/mcp` the server forwards only `Authorization`, `X-Zam-Solution`, `X-Zam-Session`, `X-Zam-Machine`, `X-Zam-Area`, and also `Host`, `X-Forwarded-For`, `X-Forwarded-Proto`, and `Forwarded` into internal REST calls. `If-Match` and `Idempotency-Key` do not reach there, because for MCP they are arguments.

| Purpose | REST | MCP | Limits |
|---|---|---|---|
| Run session | `X-Zam-Session`. `/search`, `/read`, and `/recall` also have the `session_id` body field (the body takes precedence over the header). | The `session_id` header or argument in `memory_search`, `memory_read`, and `memory_recall` [release, `mcp_session_arg`]. If the header and the argument differ, this is a 400 error without a REST call. | Always, otherwise there is no `seen` and no accounting. Up to 128 characters. |
| Decision | `X-Zam-Solution` | The same | GUID. An invalid one is ignored. |
| Machine | `X-Zam-Machine` | The same | Up to 128 characters |
| Area | `X-Zam-Area` | The same | Up to 128 characters. The agent reads it itself (MEM-012). |
| Revision | `If-Match` or `base_rev` in the body | `rev`, `base_rev` arguments | `PATCH /nodes` takes `base_rev` in the body. Without it, 400. |
| Idempotency | `Idempotency-Key` at `POST /spaces/{s}/entries`, `POST /entries/{id}/supersede`, `POST /nodes`, `PUT`, and `PATCH /nodes/{id}` [release, nodes — `idempotent_nodes`] | Argument `idempotency_key` at `memory_log` and `memory_write` | Up to 200 characters, the key is bound to the user. `PATCH /entries/{id}`, `answer`, `claim`, `propose`, and `decide` have no key [M7, CR-20b] |

| ID | Requirement | Priority. |
|---|---|---|
| MEM-012 | `.zeroaimemory/area.toml` (`area = "…"`) is parsed by ZeroAgent: neither the `zam` client nor the server reads it (confirmed by ZAM, its specification states "not implemented, by design"). The file is read only in a trusted project. | P1 |

## 3. Capability detection

At command startup and after reconnection: `GET /api/v1/health` without authentication → `{status, version, git, features, token_counter, tokenizer_id, uptime_s}` [release]. A response that is not `application/json` is not the ZAM API: the root `GET /health` returns the HTML WebUI with code 200. Readiness — `GET /api/v1/ready` → `{"status":"ready"}`.

| Level | Condition | ZeroAgent behavior |
|---|---|---|
| L0 Offline | `/api/v1/health` is unavailable or the response is not JSON | Memory-less mode, write queue (section 14) |
| L1 Basic | The response contains no `features` (`0.0.10-m5.7`: only `status, version, git, uptime_s`) | No epochs, no snapshot, no `focus`, no `timeout_ms`, no key at nodes. Hiding in MCP — same as in REST. The budget is calculated using only its own tokenizer. |
| L2 M6 | `features` contains `m6` | Capabilities are enabled by individual flags (below) |

The previous levels L2 "Economy" and L3 "M6 full" have been merged in the `0.0.11-m6` release: all M6 flags are available immediately. The first-revision caveat "the branch calls itself `0.0.10-m5.7`" is outdated. The flag list is described in `docs/api-compat.md` ZAM. The server has 19 of them.

| Flag | What the agent gets |
|---|---|
| `budget` | Honest budget for `/search` and `/read`, v2 cards, UTC date (MEM-061) |
| `digest` | Digest by sections, Rules — reserve beyond the budget, captured `open` in tasks |
| `focus` | Focused reading and completing `range` (MEM-062) |
| `snapshot` | `PUT\|GET /sessions/{id}/snapshot`, "Last known state" section (MEM-053) |
| `epochs` | `session_seen` epochs. `recovery` starts an epoch on its own (MEM-063) |
| `recall_timeout` | `timeout_ms` field on `/recall` (CR-7) |
| `idempotent_nodes` | `Idempotency-Key` on nodes (CR-20, MEM-072) |
| `mcp_session_arg` | `session_id` argument on three MCP tools (CR-8) |
| `unattributed`, `holdout` | Accounting without a session, A/B control group (section 16) |
| `backup`, `export`, `import` | Data catalog backup, space export and import (section 16) |
| `snippet`, `hint_thresholds`, `kind_boost`, `attach_weight`, `code_recv` | Server settings do not change the contract |
| `idea_review` [M6.5] | Agent idea analysis (section 9) |

| ID | Requirement | Priority. |
|---|---|---|
| MEM-010 | Strictness of bodies and parameters varies. `POST /sessions` is parsed strictly (`deny_unknown_fields`): new fields are sent as a separate request, and the level is lowered only on 400, where `detail` names exactly that field. `/recall` and `PUT …/snapshot` ignore unknown fields. Query: `/sessions` and `/cache` return 400 for an extra parameter, while Vault and journal entry lists silently ignore it (`?name=` returns the full list, `?updated_since=` returns it unfiltered; CR-24) | P0 |
| MEM-011 | Incompatibility is reflected in `doctor` and the UI, but does not stop the agent | P0 |

## 4. Channels

Decision of 2026-11-16: the runtime works over REST, MCP is only for model read tools.

| Channel | Purpose | Why |
|---|---|---|
| REST `/api/v1` | Everything the runtime does: discovery, sessions, `/recall`, snapshot, Vault, writes through the gateway (including calls made by the model), outbox | Code and `type` errors, `output_limit`, `parent_id`, `record`, `code_map`, `solution`, `area`, `Idempotency-Key`, and `If-Match` exist only here |
| MCP `POST /mcp` | Reads initiated by the model: `memory_search`, `memory_read`, `memory_tree` | Markdown optimized for the model, cards, and the `~N tok` line. No `initialize` and no protocol sessions |

**MCP errors** [done]. A tool error is HTTP 200 with `isError: true` and the text "Error <code> <title>: <detail>": the text contains only the status and `title`, and the `type` problem+json is lost (CR-25). Transport failures (401, 403 Origin, 406) are ordinary HTTP codes. An unknown tool is a JSON-RPC error.

**JSON from MCP.** With `format: "json"`, the response text is the REST response JSON. ZAM declared it a stable contract on par with REST (`api-compat.md`). There is no `structuredContent` or `outputSchema` (CR-16).

**What is missing from MCP.** `memory_recall` forwards only `event`, `prompt`, `task`, `error`, `tool`, `session_id`, `budget_tokens`, `agent_block_version`, `source`, and `timeout_ms` to REST. `output_limit`, `parent_id`, `record`, `code_map`, `solution`, and `area` are available only through REST.

| ID | Requirement | Priority. |
|---|---|---|
| MEM-020 | `MemoryClient` hides the channel choice. The rest of the code does not know about the transport | P0 |
| MEM-021 | `zam mcp`, hooks, and pid-based binding files are not used for the native agent | P0 |
| MEM-022 | Subprocesses `zam` are used only for `zam code sync`, `zam refs check\|verify`, `zam report` (large files, idempotency key `--key`). `ZAM_AGENT=1` is issued, flags `--by`, `--origin` | P1 |
| MEM-023 | Large bodies (more than `note_body_max`, ≈10 MB) on `POST /spaces/{s}/entries` and `/mcp`: no more than two at a time, 500 ms wait, otherwise 503 `busy` with `Retry-After: 2`. The gateway queues them. Regular requests are not subject to this limit | P0 |
| MEM-024 | Timeouts: connect 2 s, `/recall` — `timeout_ms` plus 1 s, search 5 s, write 30 s. Cancel the request when the run is cancelled. `/mcp` transport requirements are known: `Accept` (406), no protocol sessions. The memory HTTP client does not use the system proxy | P0 |

**`skip_seen` rule.**

| Call | `skip_seen` | Result |
|---|---|---|
| MCP at L2 | **Not passed** | The fragment remains marked `(выдавалось)`. When the source is the active digest of the same response, `(выдавалось, в выжимке)` without the fragment [excl.] |
| MCP, `true` | Hides like REST |
| MCP, `false` | No hiding and no marker |
| MCP at L1 | Hides like REST, no marker |
| REST | Passed explicitly. By default `true`: after reading, the card arrives with `seen: true` without the fragment |

All variants work only with an explicit session. Without it, accounting for items issued via MCP goes to `unattributed`, there are no "issued" marks, and the `memory_writes` counter receives the hooks' substituted session (the last unfinished top-level session for this user within 12 h). The native client always sends the session. The runtime passes `true` only when it knows for certain that the needed text is in the context of this run.

## 5. Entity mapping

| ZeroAgent | ZAM | How |
|---|---|---|
| Project | Solution | GUID `agent_solution_id` in `.zeroaimemory/solution.toml`, only for a trusted project: otherwise a hostile repository would direct the agent to someone else's user solution. No file: work without a solution. Explicit command `memory init` — `POST /solutions {agent_solution_id, name}` and write the file. 202 `pending` — work without solution memory until approved |
| Subdirectory | Area | MEM-012 |
| Node | Machine | `X-Zam-Machine` |
| Run | Session | `POST /sessions {id, agent: "zero-agent", solution, area, parent_id, agent_type}`. The Id is always set by the agent. Without it, the server issues a UUID |
| Run role | `agent_type` | `top`, `orchestrator`, `worker:<skill>`, up to 128 characters |
| User | ZAM user | Token. No access to the "agent" entity |
| Token | One per agent | All runs of a single node use one token and are distinguished by session |

**Session identifier:** `za-<project>-<run_id>`, up to 128 characters; the value `unattributed` is reserved. A session is created by the first request with the header and lives 30 days from `last_seen_at`; for long-running projects, important links are duplicated in entries. A session snapshot is stored for 14 days (`snapshot.keep_days`), the `agent` field of the snapshot is `[a-z0-9_-]{1,32}`, and the value `zero-agent` is suitable.

**Constraints enforced by the harness.** The token opens the entire user memory except Human, including Vault and other solutions.

| ID | Requirement | Priority. |
|---|---|---|
| MEM-013 | The "strictly within the project" rule applies to memory: the gateway allows only the current solution and Knowledge. `all_solutions`, another `X-Zam-Solution`, and `scope.spaces` outside this set require a grant. The utility registry lives in Knowledge and is therefore accessible. An untrusted project has no solution, and memory is read-only for Knowledge and Rules. | P0 |
| MEM-014 | Vault is restricted by the runtime (section 13). There are no tokens with a scope until CR-2 [M7]. The memory token is not passed to child processes: with it, `zam vault get` would give the model all secrets. | P0 |

## 6. Lifecycle

Native implementation of the moments that hooks cover for third-party agents. The `zam` client performs some steps in parallel to meet the 300 ms budget; a native agent can proceed sequentially since it has no such budget. There is one strict ordering invariant (MEM-040).

| Moment | Actions | ZAM status |
|---|---|---|
| **Run start** | `GET /api/v1/health`; `POST /sessions`; catch-up snapshot of an interrupted session (its own `PUT`, `trigger: catch_up`); outbox flush; `POST /recall {event: session_start, session_id, solution, area, budget_tokens, timeout_ms, output_limit}`. `POST /files/changed` → `GET /file-refs`, `GET /triggers`, and background `zam code sync` — with a code map and local triggers. | [released] |
| **User request** | `POST /recall {event: prompt, prompt, session_id, timeout_ms, output_limit}`. Empty — silence. | [released] |
| **Before work** | Search → cards or `[cache]` → batch read → `memory_cache_put`. Before research, search with `insight_kinds=[experiment,failure]`. | [released] |
| **Task pickup** | `claim` (requires `X-Zam-Session`, otherwise 400), then status `in_progress` and `next_step` per step. The claim is extended by the same session until expiry. | [released] |
| **Unfamiliar code** | `memory_code map`, and before edits with unclear consequences, `impact`. | [released] |
| **Before editing or a command** | Locally, without network: `file_glob`, `command_regex`, file knowledge from cache. Each entry is shown once. What has been shown resets on `compact` and `clear`. | [released] in client `zam`. We have MEM-041. |
| **After a tool, success** | Without network: event, queue of changed files. | [released] |
| **Tool error** | Local `error_regex`, then `POST /recall {event: post_tool, error, tool, session_id}`: `error_regex` matches active triggers against the server. A hint is given on every error. On the third occurrence of the same `err_fp`, the hint is to check memory. | [released] |
| **After a fix** | Write `insight` `gotcha`/`failure` with `error_regex`. | [released] |
| **Subagent** | Parent: `POST /sessions {id: "<run>:<child>", parent_id, agent_type, agent, solution}` — only it links the descendant to the parent. Then `POST /recall {event: brief, task, session_id: <id потомка>, timeout_ms}`. `parent_id` inside the body of a `/recall` link does not create one: it lifts the parent's captured tasks only into a mini-digest without `task` and passes the parent's `holdout` flag to hooks (CR-23). Without `session_id`, the display goes to the header session. The packet is embedded in `<task>`. | [released] |
| **Before compaction** | Update `next_step` of captured tasks. Send the queue. | [released] |
| **After compaction, resume** | `trigger: post_compact` snapshot. `POST /recall {event: recovery, session_id, budget_tokens, timeout_ms, output_limit}`. `recovery` starts a new epoch on its own, a separate `new_epoch` is not needed, and a double shift is harmless. | [released] |
| **Context clearing** | `event: session_start, source: clear`: a new epoch without a recovery packet. | [released] |
| **Shutdown** | Send the queue and take a `trigger: stop` snapshot. Verify results against the agent journal, not against `memory_writes` (MEM-043). | [released] |
| **End of session** | Take a `trigger: session_end` snapshot, then `PATCH /sessions/{id} {ended: true}`. Hooks do not send these. This is an extension of the native agent. | [released] |

**`/recall` specifics** [released]:
- **`timeout_ms`** (`recall_timeout` flag): from 1 to `max(recall.max_timeout_ms, recall.timeout_ms)` = 2000, otherwise 400. Without the field — 200 ms, the hooks budget. On a CPU server, `brief` with 200 ms is truncated. The agent passes: start and `recovery` — 1500, `brief` — 2000, `prompt` — 800, `post_tool` — 1000. If it does not finish in time, `warnings: ["recall timeout"]` (MEM-034).
- **Rules reserve:** for `session_start` and `recovery`, Rules go beyond `budget_tokens` — up to 20 notes of 200 tokens each. On this project the reserve is 1312 tokens: `session_start` with `budget_tokens: 200` yielded 1570 tokens. For `brief`, rules are L0 lines within the budget (`rules_tokens: 0`). The response carries `tokens` and `rules_tokens`.
- **`output_limit {unit: chars|bytes, max}`** is a hard cap on the entire text, REST only. Under it the server first compresses rules to L0 and to path, then removes sections by resilience. The field is documented for hooks. For the native client see CR-22.
- **Hook cap trap:** a REST body with `source` or `code_map` and without `output_limit` is treated by the server as a hook and fits into 7500 bytes: rules are compressed to L0 and sections are removed. The native client always sends its own `output_limit` and does not send `source` or `code_map` unless needed.
- **`record: false`** is a call without display and accounting marks, for prefetch (MEM-067) and trial calls. It does not cancel a new epoch: `recovery` and `session_start` with `source` `compact|resume|clear` shift the epoch at any `record`. The field is unavailable through MCP.
- **`source`** works only with `event: session_start`. `session_start` follows the user's `hooks.*` settings, `recovery` and `brief` do not. `agent_block_version` is needed only for agents with the ZAM instruction block; without the field there is no block reminder.
- **Digest sections:** "Tasks" (`in_progress`, `blocked` and captured `open`, up to 5), "Human answers", "Open questions", "Ideas", "Environment" (Vault `host` and `environment`), "Rules", "Solution", "Traps and failures", "Revisit", "Recent changes", "Last known state" (snapshot of an interrupted session), "Glossary" lines, "Verified commands" and code maps. For `recovery`, "Tasks", "Human answers" without a display filter and "Solutions" come first. [M6.5] — "Ideas to review" and the "Plan from ideas" line.
- **Determinism:** the digest order does not depend on `usage` or on displays in other sessions. The text changes along with memory, the UTC day, task captures, snapshots of interrupted sessions and the first display of "Ideas" in a session, so an identical prefix between runs is not guaranteed: MEM-031 freezes it on the agent side.

| ID | Requirement | Priority. |
|---|---|---|
| MEM-030 | Memory injection has a per-turn budget and a per-session ceiling. An empty result produces no text. Snapshot in the first message: at 8k ≤ 200 tokens, 16k ≤ 400, 32k ≤ 800, 64k+ ≤ 1500. The server does not guarantee this because of the Rules reserve: the agent passes `output_limit` and fits the response itself, with "Tasks" before "Rules" (decision 2026-11-16, plan R1-M, D141) | P0 |
| MEM-031 | The startup digest is frozen in the first user message of the run and is not updated. It is not part of the system message: this keeps the prefix common between runs (CTX-001, ZAM does the same) | P0 |
| MEM-032 | For self-contained requests, memory search is skipped. The model receives a conditional rule rather than a mandatory call. | P0 |
| MEM-033 | `prompt` hints, `post_tool` and triggers arrive as an append message with a source label. | P0 |
| MEM-034 | "Empty" and "did not make it in time" are distinguished: `warnings: ["recall timeout"]` leads to a single deferred retry outside the hot path. The "did not make it in time" state survives replay. | P1 |
| MEM-035 | Rules and traps are reinserted during long sessions because the rules blur toward the end (R10). After compaction, the `recovery` package brings them back. | P1 |
| MEM-040 | Invariant: `files/changed` → `file-refs` strictly in sequence, otherwise the index arrives without fresh staleness. | P0 |
| MEM-041 | Trigger matching is implemented in `za-memory` with its own code based on the description in CR-5, including resetting the displayed state. The `keyword` type is stored by the server, but neither the server nor the hooks match it: only `za-memory` matches, and there is nothing to compare against `zam`. Triggers in MCP and REST are `{type, pattern, tools?}` objects only. | P1 |
| MEM-042 | `err_fp`: error normalization is compatible with `zam` (blake3). The error→fix pair detector works by the semantics of its own step and plan. | P1 |
| MEM-043 | "Entries recorded" is determined by the agent journal: `memory_writes` grows from `claim`, `release`, `POST /cache` and status changes (confirmed by ZAM). | P1 |

## 7. Compression management and work handoff

| ID | Requirement | Priority. |
|---|---|---|
| MEM-050 | Compaction is under agent control: synchronously CTX-013, then `recovery` in the same step, and the result goes to the beginning of the new phase. | P0 |
| MEM-051 | Reserve: as the window limit, budget or quota approaches, `next_step` is updated in advance. | P0 |
| MEM-052 | The harness updates `next_step` itself when a plan step completes (the hook only reminds, and only for `in_progress`). | P1 |
| MEM-053 | The agent collects a neutral session snapshot. The journal is not parsed. Route [excl., `snapshot`]: `PUT /sessions/{id}/snapshot`, `X-Zam-Session` equals `{id}` (otherwise 400 `/problems/session-required`), token `ro` → 403, no session → 404 `/problems/session-not-found`. Body `{taken_at, trigger, agent, status, skipped, data: {compact_summary? (хвост ≤ 8 КиБ), prompts[≤5×500], files[≤20×512], commands[{cmd≤200, failed?}]≤10}}`, entire body ≤ `snapshot.max_bytes` = 16 KiB, otherwise 413. The server truncates fields exceeding the limits. `trigger` — `post_compact`, `pre_compact`, `session_start_compact`, `stop`, `session_end`, `catch_up`, `manual`. `status` — `complete` or `partial`. Otherwise, `taken_at` not per RFC 3339 and `agent` not of the form `[a-z0-9_-]{1,32}` → 422. Response 204. 200 `{warnings}` when `secrets_masked` or `stale_ignored` (a snapshot older than the stored one is not written). The snapshot does not extend the session. When `GET` there is neither a session nor a snapshot — identical 404 `about:blank` | P1 |
| MEM-054 | Handoff of work: `next_step` + `release` + a question to the person. Handoff between users only through solution entities. | P0 |
| MEM-055 | "Continue" a week later. The digest shows `in_progress`, `blocked` and captured `open`, up to 5 [excl., task ZAM 8a]. Uncaptured `open` is not visible. Therefore a taken task is immediately moved to `in_progress`, and the UI shows unfinished items from the agent journal. | P0 |

## 8. Reading

### 8.1. Search protocol (four steps)

1. `memory_search`: `[cache]` or cards. ZAM estimates: 100–400 tokens and 30–50 per card. The card tail is `[балл] r<rev> · ax|th|hyp · дата UTC · Nt`.
2. Cards → decide what to read.
3. `memory_read` in a batch of up to 20 targets with an explicit `budget_tokens`. Changes via `since_rev`. `if_rev` and `since_rev` at the same revision → `unchanged: true` without text.
4. `memory_cache_put` with honest `sources`, summary up to 600 tokens.

| ID | Requirement | Priority. |
|---|---|---|
| MEM-060 | `budget_tokens` is always passed: `memory_read` with a default of 1500 will truncate a long note. | P0 |
| MEM-061 | The server counts the budget with its own counter. At L2 the scheduler accounts for `/health.tokenizer_id` and the `tokens` field of the response, adding a 10 % margin or recalculating with its own tokenizer. At L1 only its own. | P0 |
| MEM-062 | Auto-policy `focus` [excl., `focus`]: enabled when the entry is long (`~T` > ~600), the model is expensive, or the context is narrow and a single fact is needed. This is a runtime decision, not model discipline. The response provides a table of contents, sheets and `[пропущено: range:r<rev>:S-E …]` marks. Full read-through is `range: "r<rev>:S-E"`. `focus` is incompatible with `section`, `locator`, `since_rev` and `range` (400) | P1 |
| MEM-063 | `skip_seen` is selected by the rule of section 4. After compaction the epoch is reset [excl., `epochs`] | P1 |
| MEM-064 | Filters are applied explicitly: tasks and ideas are searched only through `kinds`. Documents through `kinds=["attachment"]` (for documents ZAM completeness is 0.73 versus 0.98). | P0 |
| MEM-065 | "Just written" is read by id, not by search. FTS sees the entry immediately, the vector lags (ZAM targets: ≤ 5 s CPU, ≤ 1 s GPU). `pending_count` shows the lag. | P0 |
| MEM-066 | `degraded: true`, `degraded_reason`, and warnings (in Markdown MCP — `> warning: …` lines) are visible in the journal. The agent does not treat the absence of a result as proof of absence. | P0 |
| MEM-067 | Prefetch: asynchronous preparation of relevant memory before the model turn, without blocking. `/recall` with `record: false`. | P2 |

**`/read` batch.** An invalid form of a single element (`focus` with `section`, `range` on an attachment, `range` without a revision) yields 400 for the entire call. Errors of the target itself (`not_found`, `invalid`) arrive per element, the code of the first is in the `X-Zam-Read-Error` header. The gateway validates element form before sending.

**Links:** `n:`, `i:`, `c:`, `r:`, `t:`, `k:`, `q:`, `w:`, `e:`, `a:`, `b:`, `d:`, path `<space>:/<path>`. Link `p:` is not available to the token. `v:` — Vault entry: accepts only `memory_vault`, `/read` on `v:` responds with `not_found`. **The id prefix does not validate the type:** any journal entry letter leads to the entry by id (`k:<id insight>` will return an insight with `ref: i:…`), so the type is taken from `kind` and `ref` of the response.

### 8.2. Format for the model

MCP responses go into context as-is, the last line is `~N tok`. At L2 the date in text is UTC `yyyy-MM-dd HH:mm:ss`. Memory results are wrapped and escaped:

```text
<memory source="zam" kind="search" tainted="{bool}">
…ответ…
</memory>
```

The `tainted` attribute is set when the provenance of the response entries is known (CR-19 [M7]). Until then it is not set: entries from tainted context are stored as `hypothesis` with the `tainted` tag (MEM-077) and are visible to the model as `hyp`.

## 9. Writing

### 9.1. Entry taxonomy

The gateway enforces the selection rules: it validates required fields and attributes. Every `insight` requires `data.kind`.

| Event | Where | Required |
|---|---|---|
| Trap, failure | `insight` `gotcha`/`failure` | `error_regex` and `file_glob` triggers are `{type, pattern, tools?}` objects; `file_glob:…` string — 422 |
| Experiment | `insight` `experiment` | `data.experiment.result`: `confirmed`, `refuted`, `inconclusive` |
| Project change | `changelog` | `data.kind` |
| Decision | `insight` `decision` | `data.decision` with `decided_by` and `revisit_if`. Solution fields only inside `data.decision`, at the top level `data` — 422 |
| Proven | `certainty: theorem` | `data.evidence` is a `{checked, method, result}` object |
| Rejected approach | `insight` `decision`/`failure` | Reason |
| Knowledge outside the project | `scope: global` (Knowledge) | |
| Term | `term` | `data.definition` ≤ 300 |
| Work | `task` | `claim`, `next_step`, `owner` |
| Ask the user | `question` | `options` up to 8, `recommendation` |
| Reply in chat | `answer` with `by: human` and `channel: chat` | Only on an actual user turn |
| Human idea | `idea` `origin: human` | Only on dictation |
| Own thought | `idea` `origin: agent` | Starts according to the memory ideas mode (owner's decision 2026-11-16): agent analysis enabled — proceed with analysis, disabled — only after the human says "start". The mode is determined by the flag, not by a 409 response |
| Analyze the human idea [M6.5] | `memory_update_entry action=review` (`POST /entries/{id}/review`, outcomes `plan`, `return`, `decline`, `done`, `Idempotency-Key`) | Only in `ideas.mode = review` mode. The breakdown must be no shorter than 200 characters, and `basis` are verified links. In `review` mode, `propose` for the `new` idea is 409 `idea-mode`, and in `propose` mode `review` responds the same way. The mode is not directly visible to the token (CR-26). The agent detects it by `items[].reason: "idea_review"` in the `/recall` response and by the 409 `idea-mode` (D169 of plan R1-M). |
| Summary for the human | `report` | The agent does not read reports (`GET …/entries?kind=report` by token → 400) |
| Verified command | Note with `verified_at`, `verified_at_commit` | |
| Host, secret | Vault | Do not copy into notes |
| Utility | Section 11 | |
| Outdated | `supersede`/`retract` with a reason | Do not delete |

**Write warnings** are kept in the agent journal: `secrets_detected`, `secrets_scan_depth`, `term_alias`, `decision_near_axiom`. Notes also have `certainty_not_recognized`, `verified_at_invalid`, `invalid_ref`, `refs_truncated`. The list is not exhaustive.

### 9.2. Write gateway

| ID | Requirement | Priority. |
|---|---|---|
| MEM-070 | The gateway serializes writes per solution, merges small writes, and applies backoff. There is a single ZAM writer per user database, with a 30 s lock wait. A swarm on HDD waits for each other. | P0 |
| MEM-071 | Swarm: `task` + `claim` as a long-term mirror of the queue. Responses: 409 `task-claimed` means the next candidate. 409 `conflict` means the task is closed. The agent cannot release another agent's live claim (403). TTL defaults to 120 min, with a maximum of 1440. The claim is advisory. The real queue lives in ZeroAgent. | P1 |
| MEM-072 | The idempotency key is `(run_id, step_id, effect_seq)` (effect key). With a key [excl.]: journal entries, `supersede`, nodes (`idempotent_nodes`). A retry returns the **current** state of the target, not the first response. An unsuccessful request does not occupy the key. The key lives as long as the target lives. A different body with the same key → 422 `/problems/idempotency-mismatch`. Without a key until M7 (CR-20b): `PATCH /entries/{id}` (`append`, `status`), `answer`, `claim`, `propose`, `decide`. For `PATCH` a retry is caught by revision (409 after its own successful edit), for the others — by re-reading and comparing against the target. At L1 nodes — `base_rev` and revision comparison before retry | P0 |
| MEM-073 | Conflicts: 409 → re-read and retry with a merge. 428 → pass the revision. 400 on `PATCH /nodes` → pass `base_rev`. `possible-duplicate` → append, replace, or `force` with permission. Shared notes do not serve as a board: editing a section conflicts with a second edit to the same section. Without conflicts, only the `op: append` note applies. `append` and `prepend` with an outdated `base_rev` apply to the current text, and 409 is returned only when `base_rev` is newer than the current one. `memory_update_entry action=append` requires a revision. | P0 |
| MEM-074 | Secret masking before sending (revisions store the original text; masking of the full text when serving it to the ZAM agent is done in M7). Uses the agent's own scanner. | P0 |
| MEM-075 | `certainty`: the agent defaults to `hypothesis`. `theorem` requires `evidence` from the evidence journal. `axiom` and `by: human` are set by the runtime only when a real user message exists. The model cannot set them. | P0 |
| MEM-076 | Write provenance (`session`, `run`, `source_kind`, `source_url`, `tainted`). `insight` and `changelog`: `data.origin`. Other types: the `data` schemas are strict (`task`, `question` reject an unknown key with 422; for `idea`, `data.origin` is a `human\|agent` string), so there are `src:*` tags, `tainted` tags, and the `message` field. In `author`, writes are `kind, machine, session_id, token_id, user_id` only. The full solution is CR-19 [M7]. | P0 |
| MEM-077 | A write from a tainted context is allowed without the human, but it is restricted: only `hypothesis`, the `tainted` tag, and no triggers. Automatically prohibited: `supersede`/`retract` of trusted writes, `certainty` escalation, and writes to Rules. Such actions go to the inbox and are applied after confirmation. Autonomous jobs do not stop (section 5 of part 05). Poisoning via auto-substitution succeeded 216 out of 216 times (R07). | P0 |
| MEM-078 | A new write does not automatically displace an old fact. `supersede` only, by an explicit decision with a reason. | P0 |
| MEM-079 | The deduplication race between workers is eliminated by the gateway: a single writer handles resolution and verification before the write (CR-10). | P1 |
| MEM-080 | Before the run ends, the runtime verifies that findings have been written (MEM-043). The swarm's final findings are transferred by the orchestrator (SWM-041). | P1 |

### 9.3. Consolidation

| ID | Requirement | Priority. |
|---|---|---|
| MEM-090 | Background consolidation (sleep) runs as an idle task: merging, `revisit`, and suggestions into Rules. Use a separate slot or a small model. | P2 |
| MEM-091 | Track the loss limit and report why a candidate was not promoted. Writes are reversible (`supersede`, not deletion). | P2 |
| MEM-092 | Consolidation is disabled when processing untrusted content. | P1 |
| MEM-093 | `feedback useful\|useless` is set when an entry is actually used in a successful operation. | P2 |

## 10. Swarm

| Need | Decision | Status |
|---|---|---|
| Worker identity | A dedicated session, `parent_id` and `agent_type` in `POST /sessions`, and its own `X-Zam-Session`. | [released] |
| View descendants | Stored in the agent. No API for querying children (`GET /sessions?parent_id=` → 400). | CR-3 [M7] |
| Context transfer | `brief` directly into `<task>`, with the descendant's `session_id` and `timeout_ms`. | [released] |
| Linking a descendant to its parent | `POST /sessions {id, parent_id, agent_type}` only. `parent_id` in `/recall` does not create it. | [done], CR-23 |
| Fact exchange | FTS sees an entry immediately. Semantics at `pending_count = 0`. | [released] |
| Parallel writes | Through the gateway | [released] |
| Attribution | Sessions last 30 days. The revision author stores only `session_id`. | CR-3 [M7] |
| Atomic task issuance | Agent queue | CR-6 [M7] as a supplement |
| Pre-synchronization | The `/entries` feed filters `created_at`. `updated_since` is silently ignored. Status changes cannot be detected by polling. | CR-4 [M7] |

## 11. Common utilities section (N-11)

ZAM has no such section. The `artifact` type was adopted by ZAM in M7 (CR-1). A two-stage scheme is introduced.

**Stage 1, no changes to ZAM.**

| Element | Implementation |
|---|---|
| Entry | `insight` `pattern`, `scope: global` (Knowledge), tags `tool`, `tool:<name>` |
| Description | `title`, `body`: purpose, input, output, effects, examples |
| Contract | `data.tool`: schema from part 08, section 6.2 (the single source). `insight` `data` is free. Validates the gateway. |
| Source | In `body` up to 5 MB, or as an attachment to a `knowledge:/tools/<name>/<version>` note |
| Necessity | `insight_kinds=[pattern]` search, no `data` filter in search, tags are not filtered in search (only `kinds, status, certainty, decided_by, file, insight_kinds` in `search::Filters`): selection is done on the `za-memory` side. `GET /spaces/{s}/entries?tag=` feed |
| Proactivity | `keyword` triggers, matches `za-memory` (MEM-041) |
| Version | New — only through `supersede` (otherwise 409 `possible-duplicate`). Search shows only active entries. |
| Deprecation | `revisit` + `task` for rewriting |

**Important:** Knowledge notes do not appear in hints, so the primary entity is `insight`. Knowledge attachments and `.py` indexability, `.rs` are verified in MEM-130.

**Stage 2.** `artifact` entry type with a strict schema (CR-1 [M7]), hints and `verified_at` from Knowledge (CR-18 [M7]), shared section across users (CR-13, if needed). Lifecycle and utility contract are in part 08, section 6.

## 12. Documents, reports, code

| Capability | Usage |
|---|---|
| Documents | `POST /blobs` or `zam attach`: storage up to 200 MB, parsing up to `docs.max_bytes` = 100 MiB, extraction is asynchronous (`extract_state`). Read `a:` with `locator`. No OCR, DOC, PPT, XLSB (for documents) |
| Reports | `memory_log kind=report`, up to 16 MiB via MCP with base64 images (`reports.mcp_max_bytes`), larger — `zam report <file.md>` (streamed upload, `--key` is the idempotency key). Immutable, the agent does not read them; conclusions are duplicated in `insight` |
| Code map | `memory_code map\|symbol\|refs\|impact`, budget up to 20000; `### Код` section in the `brief` package. Symbols and `body_hash` are counted by `zam code sync`. Code bodies do not leave the server; signatures are disabled by `code.send_signatures`. `checkpoint_impact` exists only in the hook |
| Staleness | `refs.files` with `путь#Тип::метод`; `zam refs verify`; `POST /files/changed {solution, files: [{path, hash, symbols?}]}` up to 500 files, links become `stale` |
| Map ranking | M6 rewrote ranking (per-recipient calls, `code_recv` flag), ZAM accepted quality 3/10, the rest is M7. The map is a hint, not the source of truth |
| Windows | The server normalizes `\` into `/`, case is not normalized; the client repeats `zam` rules (verify in MEM-130) |
| Parallel branches | One map per solution, the last snapshot wins on a per-file basis |
| Export and import | `GET /spaces/{s}/export` is a workspace archive; `POST /spaces/{s}/import` → 202, the operation is `GET /spaces/{s}/imports/{job}`. Full backup of the entire data directory is `zam-server backup\|restore` (not per workspace) |

| ID | Requirement | Priority. |
|---|---|---|
| MEM-100 | The code map is used by the swarm solver to assess the write scope | P1 |
| MEM-101 | Worktree: `zam code sync` is launched only from the main working copy | P1 |
| MEM-102 | Documents received by the agent are uploaded to memory with PII checks, depending on configuration | P2 |

## 13. Vault

**Contract** [issued] (`api/vault.rs` ZAM on `e391440`):
- **Scope:** `knowledge` (personal Vault, shared across all projects) or the GUID of an accessible solution. Each user has their own Vault. The Vault of the owner and other participants is invisible to everyone except the administrator. `rules`, `human`, and a space id → 404.
- **Types** `data.type`: `password`, `token`, `ssh_key`, `connection_string`, `url`, `repo`, `note`, `host`, `environment`. Open fields `data`: `username`, `url`, `description`, `purpose`, `address`, `limits`, `notes`. The entry name (`title`) is up to 200 printable characters and is unique within the scope (duplicate → 409).
- **List:** `GET /spaces/{s}/vault?q=` → `{items, locked, reason?}` — metadata without values and without audit. `q` — FTS over the name and open fields (words of 3 or more characters as a prefix). There is no exact name filter: name search is an exact `title` comparison on the client. `?name=` is silently ignored and returns all entries (CR-24). There is no "has value" flag in the metadata (CR-21).
- **Disclosure:** `GET /vault/{id}?reveal=1` → metadata and `secret`, `Cache-Control: no-store`. Audit `vault.reveal {item, session, machine}`, `actor` — token id. The disclosure targets (`purpose`) are not in the audit (CR-21). For `host` and `environment` without a value — `secret: null`.
- **Locking:** without the master key, metadata responds 200 with `locked: true` and `reason`. Values, creation, editing, and deletion — 503 `/problems/vault-locked`.
- **Rejections:** 403 `/problems/solution-access` (pending, declined, access to the solution revoked), 404 `about:blank`. Deletion and renaming are REST only.
- **Environment (M4.5):** `host` and `environment` entries with open fields are visible in the `session_start` digest as the `### Окружение` section (up to 5 entries, `<имя> — <purpose>; <address>; ограничения: … — v:<id>`). Values do not reach it there. In `recovery` and `brief` the section is absent.

**Decisions of 2026-11-16:**
- **Agent keys** (cloud model keys, search keys, tool tokens) live only in the memory Vault. Entry lookup: the project solution Vault, then the personal one (Knowledge). The entry name equals `key_ref` from `config.toml`. Only the keys the team needs are disclosed. The value cache lives in the process. Disclosure is a journal event and an agent audit entry without the value.
- **Vault unavailable** (server down or Vault locked) — the agent waits for it to return. Models and search that need a key do not start. There is no fallback `ZA_SECRET_*` read. Local models without keys work. `EnvStore` (`ZA_SECRET_*`) remains only for tests and CI (owner's decision; ZAM `i:01M7GSTKNCEAB96HCY6RH05GBM`).
- **Environment entries** (addresses, purpose, constraints, without passwords) are shown to all models, including cloud ones (owner's decision; ZAM `i:01M7GTX72QEF4TS64YSQ5EKK52`). The agent does not disclose environment entries and does not copy them into notes.

| ID | Requirement | Priority. |
|---|---|---|
| MEM-110 | The `memory_vault` tool is not issued to the model: for no role. The Vault is available to the runtime for substitution (MEM-111) and to the user through the ZAM UI. | P0 |
| MEM-111 | A value from the Vault does not enter the model context. It is used through substitution (model keys in the connector, tools on the SEC-041 proxy). The model operates only on the entry name. Until SEC-041 is implemented, secrets in tools are unavailable. | P1 |
| MEM-112 | Every value read is recorded in the ZAM audit and the agent journal. | P0 |

## 14. Degradation and errors

| Situation | Signal | Behavior |
|---|---|---|
| Server unavailable | Connection error | L0: warning in the UI and journal, local triggers from cache, write to the outbox. Model keys are not disclosed: models with a key wait for the Vault (section 13). |
| Not the ZAM API | `/api/v1/health` is not JSON (root `/health` — HTML) | L0 with reason "not ZAM API" |
| Invalid `Accept` for `/mcp` | 406 | Client error: header is required |
| Server starting, no model, ORT, or Qdrant | `degraded: true`, `degraded_reason` | Running, search is FTS only. Retry the semantic query later |
| No reranker | `warnings: ["reranker not installed"]` | Journal, running |
| Index is lagging | `pending_count > 0`, `warnings: ["index rebuilding"]` | Read by id |
| `/recall` did not make it in time | `warnings: ["recall timeout"]` | MEM-034 |
| Busy | 503 `busy`, `Retry-After` | MEM-023 |
| Slow large body | 408 | Retry with a smaller body |
| Conflict | 409 (`conflict`, `possible-duplicate`, `task-claimed`, `term-conflict`) | MEM-073 |
| Idea parsing mode | 409 `idea-mode` [M6.5] | Leave the idea as is. The response indicates the server mode (D169 of plan R1-M): 409 on `propose` is `review` mode, 409 on `review` is `propose` mode |
| No revision | 428 | Substitute and retry |
| Retry with a different body | 422 `/problems/idempotency-mismatch` | Gateway error: the idempotency key must not change the body |
| Invalid or revoked token | 401. When the limit on failed attempts is exceeded, 429 with `Retry-After` | Alert in the UI, L0. There is no limit on regular requests |
| Access to the solution | 202 `pending`, 403 `/problems/solution-access` | Show to the user |
| Large body | 413 | Split, nesting |
| Vault is locked | 200 with `locked: true`; disclosure 503 `/problems/vault-locked` | Keys await unlocking (section 13). Show to the user |
| Snapshot is stale or masked | 200 `warnings: ["stale_ignored"]`, `["secrets_masked"]` | Success with a warning in the journal |
| Incompatibility | 400 with the field name, 422 | MEM-010 |

**`type` errors.** `about:blank` arrives exactly for 400, 401, 403 (except `solution-access` and `password-change-required`) and 404 (except `session-not-found`). The rest of `type` have their own: `conflict`, `possible-duplicate`, `term-conflict`, `task-claimed`, `precondition-required`, `unprocessable`, `too-large`, `idempotency-mismatch`, `locator-invalid`, `session-required`, `vault-locked`, `busy`. Therefore 400, 403 and 404 differ only by code and route (CR-25).

**Outbox.** The CLI has no offline queue until ZAM v2, therefore:

| ID | Requirement | Priority. |
|---|---|---|
| MEM-120 | `memory_outbox` in SQLite. Resending after recovery follows creation order: journal entries and nodes with a key (MEM-072). Keyless requests do not enter the queue | P0 |
| MEM-121 | Retention period and limit, overflow is visible in the UI. No loss occurs without user action | P0 |
| MEM-122 | A search request at L0 returns an explicit `memory unavailable` rather than an empty result | P0 |

## 15. Tools for the model

ZAM has 11 MCP tools. The schemas carry annotations: `readOnlyHint: true` for `memory_search`, `memory_read`, `memory_tree`, `memory_recall` and `memory_code`, `false` for entries and `memory_vault`. The ZAM instruction block is v7 (`agent_block_version`). [M6.5]: `memory_update_entry` will get the `review` action.

| Tier | Tools | Mapping |
|---|---|---|
| small | `memory(action, …)` is unified, `action`: `search`, `read`, `log`, `task` | Compact schema of ≤ 100 tokens |
| standard+ | `memory_search`, `memory_read`, `memory_tree`, `memory_cache_put`, `memory_write`, `memory_log`, `memory_update_entry`. `memory_code` together with the code map | Custom schemas by ZAM fields with minimal descriptions. Read via MCP, write via the REST gateway |
| Runtime only | `recall`, `sessions`, `triggers`, `files/*`, `memory_link`, Vault | The model does not call |

Descriptions in the agent schema do not duplicate the ZAM instruction block (≤ 500 tokens): the runtime enforces the rules, and the protocol arrives on demand as skill `memory-protocol`.

## 16. Accounting and experiments

Accounting for issued [issued]: `GET /sessions?tokens=true` and `GET /sessions/{id}` (field `tokens` per events), `GET /sessions/unattributed?days=N` — accounting without an explicit session.

| ID | Requirement | Priority. |
|---|---|---|
| MEM-125 | The actual `usage` of the provider per turn, and the cost of memory in tokens and time, are stored in the journal. | P0 |
| MEM-126 | The report is comparable to `xtask ab` ZAM: export into its format or a compatible report; label `holdout` of sessions [issued, `holdout`], `zam sessions tokens --by-holdout`. | P2 |
| MEM-127 | Arena: working memory is not used. Each trial starts from clean or frozen memory on a separate test instance. Frozen memory is an export and import of the space (`export`, `import`), without a copy of the data catalog; the token is issued in advance (CR-15). | P1 |
| MEM-128 | Memory contribution schema M0–M5, part 09. | P1 |

## 17. Contract tests

**MEM-130 (P0).** A suite on a live `zam-server`, run when ZAM is updated:

- all table rows: response shape, error codes, `/mcp` transport requirements;
- the `session_id` header and argument are taken into account in all channels;
- `skip_seen` table, epochs, `recovery`, `output_limit`;
- session snapshot: limits, `stale_ignored`, `secrets_masked`, 413, 422;
- idempotency probe: repeat of `POST /nodes`, `PATCH append` with the same key and a different body — 422, a failed request does not occupy the key, journal entries;
- `claim` under a race of two writers, extension, release;
- load: target number of parallel writers on SSD and HDD, latency;
- indexability of sources in Knowledge, Windows path registry;
- outbox recovery without duplicates.

**Where** (owner's decision of 2026-11-16): tests with writes run only on the `http://192.0.2.210:7700` test server under the `zeroagent-test` user. The address and token are provided only through the test environment (`ZAM_URL`, `ZAM_TOKEN`), `NO_PROXY=192.0.2.210`. Tests against a live server run under `#[ignore]` and are not present in CI. The production server `192.0.2.240` holds the owner's shared memory: only read responses are taken from it.

**Response shape** is fixed by snapshots in the ZeroAgent repository (CR-9: ZAM has no OpenAPI before M7), relying on the `api-compat.md` compatibility rule. The repository is public, so the snapshot stores the JSON shape without values; only `version`, `git`, `features`, `token_counter` are kept. Level L1 (`0.0.10-m5.7`) is verified with a mock server: there is no live instance of the previous version.

## 18. Change requests for ZAM

**How they are submitted.** The first batch (CR-1…CR-20) was delivered as a file [`docs/memory_upgrade.md`](../../memory_upgrade.md); ZAM replied with document `docs/research/2026-11-06-zero-agent-memory-requests-answer.md` (owner's decision for ZAM of 2026-11-06: minor edits go into M6, major features into M7 or a separate stage, the rest as needed; no CR was rejected). Since 2026-11-16 new proposals are submitted as ideas (`memory_log kind=idea origin=agent`) in the ZAM decision; `memory_upgrade.md` is a register with links.

| ID | Priority. | Change | Status as of `e391440` |
|---|---|---|---|
| CR-20 | P0 | Idempotency of creating and editing notes. | **Closed** for nodes (`idempotent_nodes`). Remainder — CR-20b: key at `PATCH /entries/{id}` and `answer`, `claim`, `propose`, `decide` [M7] |
| CR-4 | P0 | `changes?since_seq=` or `updated_since` change feed, monotonic cursor | None [M7]: `/changes` → 404, `updated_since` silently ignored |
| CR-7 | P0 | `/recall`: `timeout_ms`. `source` and `agent_block_version` in the MCP schema | **Closed** (`recall_timeout`) |
| CR-8 | P0 | Unified accounting of explicit sessions, `session_id` in `memory_search`, `memory_read` | **Closed** (`mcp_session_arg`) |
| CR-9 | P0 | OpenAPI, MCP schema versions, `/health.features`, `/api/v1` compatibility promise | **Partially**: the flags and compatibility rule (`api-compat.md`) are present. OpenAPI and MCP schema versions are missing [M7] |
| CR-1 | P1 | `artifact` view, `s:` link, strict schema, statuses, filters | None [M7] |
| CR-2 | P1 | Tokens with scope and expiry, machine issuance of child tokens | None [M7] |
| CR-3 | P1 | `agent_id` in revisions, `GET /sessions?parent_id=`, session lifetime accounting for the tree | None [M7] |
| CR-5 | P1 | Description of trigger rules and masking with test examples | None [M7]. Added: trigger view in MCP — object only. The `zam guide` protocol writes strings (M6.5 shakedown note, item 21) |
| CR-6 | P1 | `POST /entries/claim-next`, optional strict capture | None [M7] |
| CR-10 | P1 | Deduplication within a transaction or an agent-supplied key | None [M7] |
| CR-12 | P1 | `POST /entries:batch` | None [M7], related to CR-20b |
| CR-18 | P1 | Hints and `verified_at` from Knowledge | None [M7] |
| CR-19 | P1 | Provenance field on all entry types and a filter by it | None [M7] |
| CR-21 | P1 | Vault for runtime: `purpose` on reveal, `has_value` in metadata, exact filter by name or strict query parsing | Raised as a narrow request, ZAM `w:01M7GVQE3GE6GAMYSMGN1RW559` idea. The rest is covered by the existing contract (section 13) |
| CR-22 | P0 | `output_limit` for the native client or Rules within the shared budget | Raised, `w:01M7GVQE1BEN38PR1WCZVM017E` |
| CR-23 | P1 | `parent_id` in `/recall brief` registers the link or it is described differently | Raised, `w:01M7GVQE5QEZQ8Q1MS1YZ0FACF` |
| CR-24 | P1 | Strict query parsing for lists (Vault, entries) or a flag | Raised, `w:01M7GVQE7GEYEV0B89296EXN6J` |
| CR-25 | P2 | Custom `type` problem+json for all 4xx responses, error code in `isError` MCP | Raised, `w:01M7GVQE98EDXSXCBCD34Z4T7S` |
| CR-26 | P2 | Idea mode (`ideas.mode`) is visible to the token | Raised, `w:01M7GVQEB2ENDBSCBP1989YYMC` |
| CR-11 | P2 | `wait_indexed`/`min_seq` in `/search` | As needed |
| CR-13 | P2 | Shared scope across users | As needed |
| CR-14 | P2 | `filters.tags`, retrieval by `data` keys | As needed |
| CR-15 | P2 | Service token mode without WebUI, per-token limits | As needed. Arena workaround — export and import the space |
| CR-16 | P2 | `structuredContent` or a stable `format: json` schema | Partially: `format: json` is declared stable. The remainder is `structuredContent` and the error code in `isError` (together with CR-25) |

CR-17 (session snapshot) is closed: the route shipped in M6.

**What blocks R1:** no CR. Workarounds are described above and in the R1-M plan.

## 19. Contract evolution rules

- A ZAM change is reflected here and in the contract tests within the same iteration.
- ZeroAgent supports the current and previous ZAM versions. As of December 21, 2026, the pairing has been verified on `0.0.43` and `0.0.42`. Determine a specific server's capabilities from its responses.
- Changes are developed jointly: if a task requires ZAM edits, it is tracked in the ZAM repository under its own process and specifications. ZeroAgent only reads ZAM code.
- New ZAM proposals — as ideas in the ZAM solution (section 18), registry — `docs/memory_upgrade.md`.
- The incompatibility journal is maintained in `docs/journal.md`.
- In case of a conflict between ZAM code and its documentation, trust the code first, then `docs/api-compat.md`, then the stage specifications, then the ZAM specification. Discrepancies from the first revision are listed in R01 §13 and R10 §12.
