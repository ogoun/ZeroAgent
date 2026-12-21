# ZeroAIMemory: software contract for zero-agent (verification against code)

[Documentation](../../../README.md) · **English** · [Русский](../../../research/2026-11-06-landscape/01-zeroaimemory-contract.md)

**Snapshot.** Repository `C:\projects\ZeroAIMemory`, branch `m6-token-economy`, HEAD `13b0bac`, 2026-11-06. Only `crates/zam-server/tests/mcp.rs`, `xtask/src/eval/sessions.rs`, the plan and the M6 specification are uncommitted. The executable server and client code matches HEAD. Version `0.0.10-m5.7` (`Cargo.toml`), although the code already contains part of M6.

**Scope of notes.** Per the coordinator's clarification, this covers only the interface verified against code: MCP, REST, CLI, hooks, configuration, schema, migrations. The full documentation review is in `10-zeroaimemory-docs.md`. Documents here are needed only for cross-checking, and discrepancies are collected in section 13.

**Method.** Nothing was built or run, the code was only read. Behavior is therefore established from reading the code and tests, not from execution. Conclusions drawn from reading are placed in "Findings", unverified items in "Gaps".

**Path abbreviations:**

| Abbreviation | Path |
|---|---|
| `tools.rs` | `crates/zam-server/src/mcp/tools.rs` |
| `mcp/mod.rs` | `crates/zam-server/src/mcp/mod.rs` |
| `api/X.rs` | `crates/zam-server/src/api/X.rs` |
| `search/mod.rs` | `crates/zam-server/src/api/search/mod.rs` |
| `store/X.rs` | `crates/zam-store/src/X.rs` |
| `cli/main.rs`, `cli/mcp.rs` | `crates/zam-cli/src/main.rs`, `crates/zam-cli/src/cmd/mcp.rs` |
| `hook/X.rs` | `crates/zam-cli/src/cmd/hook/X.rs` |
| `guide` | `crates/zam-server/src/agent_setup/guide.ru.md` |

---

## 1. MCP: tools, transport, session

### Takeaway
MCP provides 11 tools and nothing more: resources and prompts are not declared, there are no notifications. It is a thin adapter over REST. For zero-agent the key point is that an explicit session can be set via the `X-Zam-Session` header on each HTTP request to `/mcp`, and `zam mcp` is not required for this.

### Cited Findings

**Transport and capabilities**
- Streamable HTTP on `POST {base_path}/mcp`, without MCP sessions: `with_legacy_session_mode(false)`, `NeverSessionManager`. Responses are `application/json`, SSE keep-alive is disabled — `mcp/mod.rs:115-125`.
- SSE is possible only if the handler sends notifications before the response, and there are none — `mcp/mod.rs:3-6`.
- Capabilities are tools only: `ServerCapabilities::builder().enable_tools()` — `mcp/mod.rs:211`. **There are no resources or prompts.**
- `serverInfo`: `zeroaimemory`, package version, title `ZeroAIMemory`; `instructions` is the string `INSTRUCTIONS` — `mcp/mod.rs:99-106,212-216`.
- SDK: `rmcp =3.5.1` (`Cargo.toml`). Tests initialize with `protocolVersion: "2025-06-18"` — `tests/mcp.rs:126`.
- Authentication: `Authorization: Bearer` is required, otherwise 401 problem+json before `rmcp`. The WebUI cookie does not apply — `mcp/mod.rs:11-14,187-200`.
- `Origin`, if present, must match `Host`, otherwise 403. A request without `Origin` passes. `Host` is not checked — `mcp/mod.rs:22-28,140-159`.
- Body limit: `entries_json_max` = note limit + base64 of `reports.mcp_max_bytes` + margin — `api/mod.rs:91-96`. Large bodies are rate-limited: no more than two at a time, otherwise 503 `busy` — `mcp/mod.rs:7-10`.
- Cancellation: `notifications/cancelled` or a connection drop stops the subsequent internal requests — `mcp/mod.rs:356-358,444-446`.

**End-to-end response rules**
- The response is Markdown; `format: "json"` provides the REST JSON response in the text without `structuredContent`. The last line is always `~N tok`, including for errors — `tools.rs:4-6,510-526`.
- A service error is a `isError: true` result with text and a hint. An unknown tool is JSON-RPC `invalid_params`. Invalid arguments are `isError: true` "Argument error: …" — `tools.rs:7-11,529-547`; `mcp/mod.rs:241-246`.
- Hints: 409 provides the current revision, candidates and a diff of up to 4000 characters; 428 states which revision to pass; 429 provides `Retry-After` — `tools.rs:27,567-616`.
- The `readOnlyHint` annotation is set on `search, read, tree, recall, code` — `tools.rs:152-157`.
- Default namespace: the solution from `X-Zam-Solution`, otherwise `knowledge` — `tools.rs:692-696`.
- Integers are accepted both as numbers and as digit strings — `tools.rs:657-665`.

**Tools** (schemas `tools.rs:159-392`). Required fields are shown in bold.

| Tool | Parameters | REST | Markdown response |
|---|---|---|---|
| `memory_search` | **`query`** (up to 512), `mode` brief/chunks/notes, `scope{solution, include_knowledge, include_rules, all_solutions, path_prefix, area}`, `filters{kinds, status, certainty, insight_kinds, decided_by, file}`, `top_k` 1..100, `budget_tokens`, `expand` none/section/neighbors/graph, `rerank` off/on, `skip_seen`, `format` | `POST /search` | Cards. If empty — "Nothing found." |
| `memory_read` | **`items[1..20]{`**`id`**`, tier L0/L1/L2, section, max_tokens, if_rev, since_rev, locator}`**, `budget_tokens`, `format` | `POST /read` | Text. Error inside an item |
| `memory_cache_put` | **`query`**, **`summary`**, **`sources[{id, rev?, section?}]`**, `promote{as note/insight, path?, kind?}`, `scope`, `filters`, `format` | `POST /cache` | One `Выжимка c_… · Nt · ист. N · state [→ promoted]` line |
| `memory_tree` | `space`, `path`, `depth` 1..5, `format` | `GET /spaces/{s}/tree` | `n:<id> путь rev · L0` list |
| `memory_write` | **`path`** `[<space>:/]<path>`, `content` or `ops[{op, section?, content}]`, `base_rev`, `message`, `l0`, `format` | `POST /nodes`, `PUT`, `PATCH /nodes/{id}` | `Записано n:… rev…` and `> warning:` |
| `memory_log` | **`kind`** changelog/insight/release/term/task/idea/question/report, **`title`**, `body`, `data`, `images[{name, data}]`, `tags`, `certainty`, `triggers[]`, `links[]`, `refs{files}`, `scope` solution/global, `space`, `force`, `message`, `idempotency_key`, `format` | `POST /spaces/{s}/entries` | `Записано <ref> …`. The report has only a URL |
| `memory_update_entry` | **`id`**, **`action`** supersede/retract/revisit/certify/append/feedback/status/claim/release/answer/propose/decide, `rev` and action fields (`status, next_step, blocked_by, ttl_min, agent, option, text, channel, by, decision, horizon, space, title, body, data, tags, triggers, links, refs, certainty, reason, value, message`) | `/entries/{id}/…` routes | One line |
| `memory_link` | `src`, `type`, `dst` or `remove: <edge_id>`, `format` | `POST /edges`, `DELETE /edges/{id}` | String |
| `memory_recall` | **`event`** session_start/prompt/post_tool/recovery/brief, `prompt`, `task`, `error`, `tool`, `session_id`, `budget_tokens`, `format` | `POST /recall` | `text` or "No hints." |
| `memory_vault` | **`action`** get/set/list, `name`, `id`, `value`, `type`, `purpose`, `address`, `limits`, `notes`, `scope` global/solution/GUID, `format` | `/spaces/{s}/vault`, `/vault/{id}` | Metadata. `get` reveals the value with an audit trail |
| `memory_code` | **`action`** map/symbol/refs/impact, `query`, `path`, `focus{paths, idents, text}`, `budget_tokens` up to 20000, `files[{path, symbols?[{qual, body_hash}]}]`, `format` | `/code/map`, `/code/symbols`, `/code/impact` | Map or card. Missing symbol is not an error |

**Hidden fields: passed through but not declared in the schema**
- `memory_search`: `include_history` — `tools.rs:792-806`.
- `memory_cache_put`: `include_history` — `tools.rs:863-874`.
- `memory_log`: `area`, `status`, `supersedes_id` — `tools.rs:1118-1134`.
- `memory_update_entry`: `area`, `scope` in `supersede` — `tools.rs:1203-1218`.
- `memory_recall`: `agent_block_version`, `source` — `tools.rs:1432-1445`.

**Not available via MCP: exists in REST but the tool does not pass it through**
- `no_cache`, `session_id` and `brief_min_rel` search — `tools.rs:792-806`; the test confirms that "MCP has no `no_cache`" — `tests/mcp.rs`.
- `solution`, `area`, `parent_id`, `record`, `code_map` at `/recall` — `tools.rs:1432-1445`.
- `session_id` at `/read` — `tools.rs:824`.
- `echo` at `/cache`.

**Session binding**
- `X-Zam-Session` sources at `zam mcp`, in order: `ZAM_SESSION_ID` for the entire lifetime of the process; then the `.zeroaimemory/cache/agent-<pid>.json` file via the ancestor chain, searched no more than once per second — `cli/mcp.rs:6-14,40,60-97`.
- The `CLAUDE_CODE_SESSION_ID` proxy deliberately does not read — `cli/mcp.rs:10-12`.
- The binding file is written by the `session-start` hook: `{session_id, agent_pid, started_at}` across ancestors up to the agent process, no deeper than 4. The reader accepts the file only if `agent_pid` is present in its chain and the file is no older than 12 h — `hook/binding.rs:1-20,29`.
- Agent process names are hardcoded in `procs::AGENT_PROC_NAMES`; the specification names `claude`, `codex`, `node` — `hook/binding.rs:5-7`. **For another agent, file-based binding will not work without a code change** (see conclusions).
- The `X-Zam-Session` header over HTTP — an explicit session: `explicit = rest.header(SESSION_HEADER).is_some()` — `mcp/mod.rs:257`.
- Without it the server substitutes an implicit session: the most recent unfinished one under `IMPLICIT_SESSION_HOURS = 12` h, taking `X-Zam-Machine` and `X-Zam-Solution` into account — `mcp/mod.rs:77,258-265,321-346`. It is valid only for the entry counter: an implicit session does not write `session_seen` and does not mark what was issued — `mcp/mod.rs:35-42`.
- The `session_id` field in the arguments exists only for `memory_recall`; `search` and `read` do not have it.
- Accounting: one per tool call, `mcp` event. With an explicit session it goes to `session_tokens`, otherwise to `tokens_unattributed` by UTC day — `mcp/mod.rs:285-315`.

**`zam mcp` proxy**
- Reads stdin line by line, each message is a separate `POST /mcp`, the response is a line in stdout; it expands SSE — `cli/mcp.rs:3-5,15-16`.
- Limits: stdin line 4 MiB (`-32600`), response body 64 MiB, 16 requests in parallel, `initialize` goes first — `cli/mcp.rs:112-117,360-376`.
- Transport errors — JSON-RPC `-32000`, parsing — `-32700` — `cli/mcp.rs:19-23,119`.
- `Timeouts::Mcp` timeouts: DNS and connect 2 s each, request send 30 s, body 30 min, waiting for the response 10 min (`MCP_RECV_RESPONSE`), reading the body 5 min — `crates/zam-cli/src/client.rs:88-127`.
- The server has no per-request limit of its own — `client.rs:101-105`.

### Inferences
- zero-agent can work as an MCP client directly over HTTP: Bearer, `X-Zam-Session`, `X-Zam-Solution`, `X-Zam-Machine`, `X-Zam-Area` on every call. The binding file, hooks and `zam mcp` are not needed for it.
- `memory_recall` with `session_id` in the arguments but without the header diverges in accounting. `/recall` counts the session as explicit (`api/sessions.rs:127-128`), while `account()` looks only at the header (`mcp/mod.rs:257,301`). This means the tokens will go to `unattributed`. A conclusion drawn from reading the code, not confirmed by a test. zero-agent must always send the header.
- MCP and REST behavior differs by `(seen)` intentionally: for MCP the fragment remains with the `(выдавалось)` marker, for direct REST `skip_seen` defaults to `true` and the fragment is hidden — `search/mod.rs` header, `via_mcp`.
- The `memory_read` schema does not contain `focus` (M6 §6). The field will go to `items` and REST will return 400 because of `deny_unknown_fields`, since `items` is passed through in full — `tools.rs:824`, `api/read.rs:120-132`.

### Gaps
- Which MCP protocol versions `rmcp 3.5.1` negotiates cannot be determined from the server code; the test contains only a `2025-06-18` request.
- The exact `AGENT_PROC_NAMES` composition is read not from `procs.rs` but from comments.

---

## 2. REST API

### Takeaway
The only `/api/v1` version without a coordination mechanism. Errors use RFC 9457. There is no SSE, WebSocket, or long-poll. There is a single batch operation — `POST /read` for up to 20 targets. Cursor-based pagination is available only for journal entries and the code map file table; all other lists use `limit`.

### Cited Findings

**General**
- Authorization: `Authorization: Bearer zam_…` or `zam_session` cookie with CSRF `x-csrf-token` — `auth/mod.rs`.
- Request headers:

| Title | Purpose |
|---|---|
| `X-Zam-Solution` | solution; an invalid GUID is ignored |
| `X-Zam-Session` | session id, up to 128 printable characters |
| `X-Zam-Machine` | machine, same rules |
| `X-Zam-Area` | scope, same rules |
| `X-Zam-User` | selection by an administrator; otherwise 403 |
| `If-Match: <rev>` | accepts `3`, `"3"`, `W/"3"` — `api/nodes/write.rs:180-189` |
| `Idempotency-Key` | journal entry creation only; a repeat returns 200, a mismatch returns 422 |

  Source: `attrib.rs:25-33,97-115`, `api/entries.rs:3-7`.
- gzip and br compression via `CompressionLayer`, except for blobs — `app.rs:333-375`.
- There is no CORS layer (grep is empty). There is no `/metrics` (grep is empty).
- Limit: 5 failed token attempts per 60 s per IP — `auth/rate.rs:8,10`. I found no limit for regular requests.

**Problem codes** (`error.rs`):

| HTTP | `type` |
|---|---|
| 400 | `about:blank`, `/problems/by-required` |
| 401 | `about:blank` |
| 403 | `about:blank`, `solution-access`, `password-change-required`, `idea-human-decision`, `idea-human-owned` |
| 404 | `about:blank`, `/problems/code-symbol-not-found` |
| 408 | `/problems/timeout` |
| 409 | `conflict`, `possible-duplicate`, `term-conflict`, `task-claimed`, `already-answered`, `report-immutable`, `idea-agent-origin`, `already-decided`, `already-adopted` |
| 413 | `too-large` |
| 422 | `unprocessable`, `reason-required`, `option-required`, `locator-invalid`, `certainty`, `idempotency-mismatch`, `cache-cross-db`, `cache-forbidden-source`, `cache-source-not-found`, `cache-source-inactive` |
| 428 | `precondition-required` |
| 429 | limit from `Retry-After` |
| 503 | `busy` with `Retry-After` and `vault-locked` |

**Routes** (`api/mod.rs:121-187` — memory write layer; `197-356` — service routes). All mutating routes in the first group with `X-Zam-Session` increment `memory_writes` — `api/sessions.rs:448-473`.

| Group | Routes | Contract |
|---|---|---|
| Service routes | `GET /health`, `GET /ready` (without authentication) | `{status, version, git, features, token_counter, tokenizer_id, uptime_s}`; currently `features = ["m6","budget","snippet"]` — `api/health.rs:14-26` |
| Auth | `POST /auth/login`, `logout`, `GET /auth/me`, `POST /auth/password`, `GET/POST /auth/tokens`, `DELETE /auth/tokens/{id}`, `GET/PATCH /auth/settings` | own tokens and settings: WebUI session only, 403 for tokens — `auth/user.rs:220-226`, `api/user_settings.rs` |
| Workspaces | `GET /spaces`, `GET /spaces/{space}/tree?path=&depth=1..5` | Token without Human |
| Solutions | `GET/POST /solutions`, `GET/PATCH /solutions/{guid}`, `GET /solutions/{guid}/access`, `POST …/access/{user}/approve\|reject\|revoke` | 201 created, 200 owner or participant, 202 `{state: pending}`, 403 denied |
| Nodes | `POST /nodes {space, path, kind note\|folder, content?, l0?, message?}`, `GET/PUT/PATCH/DELETE /nodes/{id}`, `GET /nodes/by-path?space=&path=`, `GET /nodes/{id}/outline`, `POST …/move\|restore\|revert`, `GET …/revisions[/{rev}]`, `GET …/diff`, `GET …/backlinks\|links`, `GET /trash` | Read: `format=json\|md\|html`, `tier=L0\|L1\|L2`, `section`, `rev` — `api/nodes/read.rs`; `PUT` without `If-Match` — 428; `PATCH {base_rev, ops, message?}` → 200/409/413/422 |
| Journals | `GET/POST /spaces/{s}/entries`, `GET/PATCH/DELETE /entries/{id}`, `POST /entries/{id}/restore\|answer\|claim\|release\|propose\|decide\|adopt\|supersede\|retract\|feedback`, `GET …/revisions\|backlinks\|links` | `?kind,status,certainty,area,tag,data_kind,decided_by,since,until,cursor,limit` feed (up to 200) → `{items, next_cursor}`; `PATCH`, `DELETE` require `If-Match` |
| Dictionary | `GET /spaces/{s}/glossary[?term=]` | `{version, items}` or card |
| Vault | `GET/POST /spaces/{s}/vault`, `GET/PATCH/DELETE /vault/{id}`, `GET …/revisions` | `?reveal=1` reveals, audit |
| Graph | `GET /graph?node=\|entry=&depth=1..3&types=`, `GET /graph?file=`, `POST /edges`, `DELETE /edges/{id}` | Up to 500 nodes and 2000 edges — `store/graph.rs:55-64`; only `explicit` are deleted |
| Attachments | `POST /blobs`, `DELETE /nodes/{id}/attachments/{sha}/{name}`, `GET /blobs/{sha}/{name}` (Range), `GET /previews/{sha}`, `GET /nodes/{id}/attachments` | 201 `{sha256, link, mime, size}` |
| Search | `POST /search`, `POST /read`, `POST /recall` | Sections 3, 4 |
| Cache | `POST /cache`, `GET /cache`, `GET/DELETE /cache/{id}`, `POST /cache/{id}/promote` | `POST` response without `summary`, with `echo: true` — full form |
| Hooks and files | `GET /triggers?solution=` (ETag), `GET /file-refs` (ETag), `POST /files/changed`, `POST /files/verified` | Up to 500 files; 304 by `If-None-Match` |
| Code map | `POST /code/sync`, `GET/PUT /code/files`, `GET /code/status\|map`, `GET /code/symbols[/{id}]`, `POST /code/impact`, `DELETE /code` | Weak ETag at `status` and `map` without `focus`; character ids are unstable, address — `путь#qual` — `api/code.rs` header |
| Sessions | `GET/POST /sessions`, `GET /sessions/unattributed?days=`, `GET/PATCH /sessions/{id}` | Section 7 |
| Connection | `GET /agent-setup`, `GET /agent-guide?lang=`, `GET /downloads/zam/{platform}` (without authentication) | Instruction block and protocol |
| Index | `GET /index/status[?only=rechunk]` | any authenticated user. The token sees its own user — `api/index.rs:3-12` |
| Admin | `/admin/users…`, `/admin/tokens/{id}`, `/admin/audit`, `/admin/settings`, `/admin/reindex`, `/admin/agent-setup/preview` | admin cookie only |
| Rendering | `POST /render`, `GET /render/highlight.css` | for WebUI |
| Report | `GET /entries/{id}/attachments/{sha}/{name}` | WebUI sessions only |

**Pagination:** `/entries` cursor `<ts>|<id>`, order `DESC` — `store/entries/read.rs:99`. `/code/files` is paginated. The rest are `limit` only.

**Streams:** `event-stream`, `Sse`, and WebSocket were not found in `api/`. `st.index.notify()` calls are internal worker wake-ups, not client notifications.

### Inferences
- For zero-agent, REST is more complete than MCP for management: solution and session registration, `parent_id`, `PATCH /sessions/{id}`, `no_cache`, `session_id`, `brief_min_rel`.
- A Rust client can keep a typed REST adapter and leave MCP only for the tools exposed to the LLM.

### Gaps
- There is no separate OpenAPI schema. The JSON shape is defined by the handlers.
- Full responses for all routes are not listed individually. Contract tests will be needed for the contract.

---

## 3. Search

### Takeaway
Hybrid FTS5 and Qdrant via weighted RRF with a token budget. The service degrades to FTS with `degraded: true` instead of failing. The server calculates the budget with its own counter and includes the entire Markdown response along with `~N tok`.

### Cited Findings
- `SearchReq` body: `query` (up to 512), `scope`, `filters`, `include_history`, `mode`, `top_k` (10, 1..=100), `budget_tokens`, `brief_min_rel`, `format` (json is the default for REST), `expand`, `rerank`, `skip_seen`, `session_id`, `no_cache` — `search/mod.rs:702-731`. `deny_unknown_fields` is absent.
- `scope`: `solution, include_knowledge, include_rules, all_solutions, path_prefix, spaces, include_human, area` — `search/targets.rs:43-54`.
- `filters`: `kinds, status, certainty, decided_by, file, insight_kinds` — `search/mod.rs:309-325`. **There is no tag filtering in search**: there are no mentions of `tags` in `search/mod.rs` and `store/search.rs`. Tags are included only in the chunk's contextual prefix — `store/nodes/chunks.rs:498-520`.
- `KINDS`: `note, insight, changelog, release, term, task, question, folder, attachment, idea` — `search/mod.rs`. Tasks and ideas are searched only by explicit `kinds`. Open questions too — see the `search/mod.rs` header.
- Channels: vector (dense + sparse + summaries), bm25, trigram, alias, and optionally folder. Formula: `вес / (rrf_k + место)`, recency decay, boosts for type, domain, and certainty — see the `search/mod.rs`, `deploy/config.example.toml:147-192` header.
- Rerank: `rerank=on`, the first `ml.rerank_top` (20). Without a model — `warnings: ["reranker not installed"]`. On failure — `["reranker failed"]`, not 500.
- Step 0 — summary cache: up to two `kind: "cache"` items first. Queries with `scope.spaces` or `all_solutions` skip step 0 — `search/cache_step.rs:1-12`.
- Card line: `[.82] r7 · th · superseded · 2026-10-10 14:03:22 · 340t` — `card_tail`, `search/mod.rs:1746-1767`, `3549-3580` test. This is the v2 format and it is **already implemented**.
- Annotations: `(seen)` (REST and CLI, without fragment), `(выдавалось)` (MCP, with fragment), `(выдавалось, в выжимке)` (MCP, target — the source of the active summary for this response, in JSON `in_cache: true`) — `search/mod.rs` call `mark_cache_sources`, `tests/mcp.rs` (uncommitted tests).
- Honest budget: `reserve` accounts for summaries, the tail, and the `~N tok` line. `fits_budget` check. The first card is always returned — `search/mod.rs` around `pack_items`.
- The `brief_min_rel` cutoff applies to brief and notes, default 0 — `deploy/config.example.toml:203-206`.
- Token counter: `count_tokens`, type and id are returned by `/health`. Without a model — `estimate-v6` estimate — `store/nodes/chunks.rs:340-365`.
- The JSON response contains `items, degraded, warnings, expanded, timings{…, total_ms}` and `pending_count` — `search/mod.rs:2813-2830`, header. Degradation causes: `no_runtime, no_model, gpu_model_on_cpu, qdrant_down, broken, qdrant_locked, model_mismatch, embed_failed, search_failed` — `index_state.rs:51-59`.
- Date: `agent_ts` → `yyyy-MM-dd HH:mm:ss` UTC in the text — `crates/zam-core/src/time.rs`. In JSON — RFC 3339. The date in the `[cache]` line — only `yyyy-MM-dd` — `search/cache_step.rs:156`.

**`seen` and epochs**
- `session_seen`: PK `(session_id, owner_id, target_kind, target_id, part, epoch)` — migration 0025.
- An issued item is one where all chunks or the whole target (`part=''`) are marked in the same revision. Only an explicit session and the current epoch are taken into account — `search/mod.rs` header.
- Epochs are advanced by: `session_start` with `source` compact/resume/clear, `event: recovery`, `POST /sessions {id, new_epoch: true}` — `api/recall.rs:106-113,309`, `api/sessions.rs:12-18`.
- A `POST /read` retry returns the full text with a `уже выдавалось в этой сессии` mark and `seen: true` — `api/read.rs:57-65,1059`.

**`/read`**
- Before `read.max_items` (20), the default budget is 1500. An item that does not fit is truncated with `…ещё N токенов`, and subsequent ones are treated as `(budget)` — `api/read.rs:38-43`.
- An item error is stored in the item (`not_found, forbidden, solution_access, invalid`), the response is 200, the `X-Zam-Read-Error` — `api/read.rs:44-47,66-68` header.
- Links: `n:`, `i:|c:|r:|t:|k:|q:|w:|e:`, `a:<chunk>`, `b:<sha256>`, `d:<id>`, path `<space>:/<path>`. `p:` token does not exist.

### Inferences
- For zero-agent: the `budget_tokens` budget — is the upper bound of the response, but `~N tok` and sizes are measured by the server counter, not by the LLM tokenizer. The context planner needs a margin or `/health.tokenizer_id`.
- A long note with the default of 1500 will be truncated by `memory_read`. zero-agent must pass the budget explicitly.
- Entries are not indexed by tags for filtering. Classification by tags is only possible through `GET /spaces/{s}/entries?tag=`, and only for journal entries.

### Gaps
- The exact JSON of the `items` item across all types is not documented. See `search/mod.rs` near `Item` and `md_body`.
- The counter without a model is an estimate. Its error margin has not been verified in these notes.

---

## 4. `/recall`: hints and packages

### Takeaway
`POST /recall` is the point through which the native agent replaces hooks. It is agent-agnostic: zero-agent can call it itself at its own lifecycle points.

### Cited Findings
- `RecallReq` body: `event, source, session_id, solution, area, prompt, error, tool, budget_tokens, agent_block_version, record, task, parent_id, code_map`. Unknown fields are ignored — `api/recall.rs:318-345`, header line 141.
- Response: `{text, items[{id, kind, title, certainty, reason, age_days?}], tokens, timings, warnings, hooks?}` — `api/recall.rs:7-8`.

| `event` | Contents | Budget | Retries |
|---|---|---|---|
| `session_start` | Block reminder, access requests, tasks, human responses, open questions, ideas, environment, Rules, L1 solution hints, pitfalls, revisit, changelog, glossary, verified commands, code map line | `digest_tokens` 1500 | Not filtered |
| `session_start` with `source` compact/resume, or `recovery` | Tasks, unfiltered answers, solutions within 7 days, then a digest for the remainder. | `recovery_tokens` 2000 | A new era. |
| `prompt` | Up to 2 terms, insight and Rules search with a score ≥ 0.6 up to 3, ideas up to `ideas.prompt_max`. | `digest_tokens` | Once per session. |
| `post_tool` | `error_regex`, then FTS, up to 3. | Same. | Displayed on every error. |
| `brief` | L0 rules, axiom/theorem solutions, terms, pitfalls, files, code. Without `task` — a mini-digest. | `brief_tokens` 800 | Not truncated. |

  Source: `api/recall.rs:25-140,203-220,283-303`, `deploy/config.example.toml:239-252`.
- The `recall.timeout_ms` collection deadline is 200 ms. On timeout, the collected data is returned along with `warnings: ["recall timeout"]` — `api/recall.rs:97-102`.
- `budget_tokens` values: 1..=200000 — `api/recall.rs:143`.
- `hooks.*` hint settings do not disable `recovery` and `brief` — `api/recall.rs:245-256`.
- Hint format: `ZeroAIMemory: <title> [<kind>·<cert>] i:<id>` — `api/recall.rs:11-13`.

### Inferences
- `recall.timeout_ms` = 200 ms is set for hooks. On HDD the digest may be incomplete, and zero-agent may wait longer at startup. A per-request timeout parameter is needed (CR-7).

### Gaps
- Section contents with `ideas.proactive` disabled and with different `source` values have not been verified beyond the module header.

---

## 5. CLI

### Takeaway
`zam` is a synchronous client without tokio, with an exit code contract. For zero-agent it is useful as an installer, a code map synchronizer, and a report transport. REST covers the rest.

### Cited Findings
- Exit codes: 0 success, 1 configuration, 2 server unavailable, 3 token, 4 conflict, 5 not found, 6 invalid input — `cli/main.rs:3-4`.
- Commands have common flags `--url`, `--token`, `--json` — `crates/zam-cli/src/cmd/mod.rs` `Common`.
- Resolution: flags → `ZAM_URL`/`ZAM_TOKEN` → block in `CLAUDE.md`/`AGENTS.md` upward from cwd → `~/.zeroaimemory/config.toml` — `crates/zam-cli/src/locate.rs:1`.

| Command | Subcommands and key flags. |
|---|---|
| `status` | Connection check. |
| `tree`, `read`, `write`, `history`, `search`, `attach`, `report` | `read --tier --section --rev --batch --max-tokens --budget --if-rev --since-rev --locator`; `write --file -m --base-rev --l0 --ref`; `search --all --mode --top-k --rerank`; `report --title --tag --area --ref --key --solution` |
| `log` | `changelog`, `term`, `insight` |
| `insight` | `list, show, supersede, retract, revisit, certify, feedback, append` |
| `task` | `list, show, new, status, claim, release` |
| `question` | `list, ask, answer` |
| `idea` | `list, new, propose, accept, defer, decline` |
| `glossary`, `release`, `cache`, `vault`, `solution access\|rename`, `link`, `links` | `release add\|compare`; `cache put\|list\|show\|rm`; `vault list\|get\|set` |
| `init` | `--name --id --url --token --agent claude\|codex\|both --no-hooks --no-mcp -y --lang` |
| `guide`, `mcp`, `hook`, `triggers sync`, `refs check\|verify` | Agent service commands. |
| `code` | `sync [--full --background --prune]`, `status`, `map [--focus --task --tokens]`, `sym`, `refs`, `impact [--since]` |

Source: `cli/main.rs:28-306`, `crates/zam-cli/src/cmd/code/mod.rs:31-88`.

**`zam-server`** (`crates/zam-server/src/main.rs:17-69`): `serve`, `hash-password`, `migrate`, `reindex [--user --space --full]`, `qdrant fetch|status|reset`, `models fetch|status`, `cuda fetch`, `service install|uninstall|start|stop|status`. Hidden: `doc-worker`, `service run`.

**Not present in the code:** `zam sessions`, `zam session snapshot`, `zam export`, `zam import`, `zam-server backup`, `restore`, `doctor` (verified against `Cmd` and the `cmd/` list).

### Inferences
- Tree-sitter code parsing exists only in the client (feature `parse`). If zero-agent needs a code map, it is easier for it to call `zam code sync` or to connect `zam-code` with `parse`.
- `--by` and `--origin` are required when `zam` is running under the agent. The agent detector inspects `CLAUDECODE`, `ZAM_AGENT`, and Codex variables — `hook/mod.rs:486-489`. zero-agent must set `ZAM_AGENT=1`.

### Gaps
- Full textual command output was not verified. Treat only `--json` and exit codes as the contract.

---

## 6. Hooks

### Takeaway
Six hook commands and two formatters: Claude Code and Codex. Always exit code 0, fail-open. Hooks are adapters to third-party agents. The native zero-agent does not need them, but their behavior defines what it must do on its own.

### Cited Findings

| Command | Events | Budget | What it does | Output |
|---|---|---|---|---|
| `session-start` | `SessionStart` | 300 ms | `POST /sessions`, `/recall`, `GET /triggers`, `/file-refs`, queues, MCP binding, background map synchronization | `additionalContext` |
| `prompt` | `UserPromptSubmit` | 250 ms | `/recall(prompt)`, length journal, queues | context or silence |
| `pre-tool` | `PreToolUse` | 50 ms, no network | `file_glob` triggers, `command_regex`, file awareness, edit marker, subagent queue | context |
| `post-tool` | `PostToolUse`, `PostToolUseFailure` | 250 ms on error, 50 ms on success | `/recall(post_tool)`, journal, hashes queued for changed files, error loop | context |
| `checkpoint` | `Stop`, `PreCompact` | 100 ms | a reminder to write up the results. On `PreCompact`, a new epoch and journal | `Stop`: `{"decision":"block","reason":…}`. `PreCompact`: empty |
| `subagent-start` | `SubagentStart` | 300 ms | session `<session>:<agent_id>`, `/recall(brief)` | subagent context |

Source: `hook/mod.rs:79-123`, `hook/*.rs` headers.

- Input: a single JSON on stdin up to 1 MB. When truncated, fields are partially recovered. Fields: `hook_event_name, session_id, cwd, tool_name, tool_input, tool_response, source, prompt, agent_id, agent_type, trigger, stop_hook_active, error` — `hook/input.rs:1-13,95-120`.
- Output: `{"hookSpecificOutput":{"hookEventName":…,"additionalContext":…}}`. Claude's limit is 9000 characters, Codex's is 7500 bytes — `hook/output.rs:1-16,52-64`.
- `SessionEnd`, `PostCompact`, `SubagentStop` are **not** present in `Kind::accepts` — `hook/mod.rs:113-122`.
- The server generates the settings in `.claude/settings.json` and `.codex/hooks.json` — `agent_setup/mod.rs:234-263`.
- `.mcp.json` is now stdio: `{"type":"stdio","command":"zam","args":["mcp"]}` — `agent_setup/mod.rs:271-277`.
- Local `.zeroaimemory/cache/` files: `session.json`, `agent-<pid>.json`, `shown-*`, `events-*.jsonl`, `changed-*.jsonl`, `tokens-*.jsonl`, `spawn-*.json`, `triggers.json`, `file-refs.json`, `hooks.json` — `hook/*.rs` headers.
- The session journal stores metadata only: prompt length, `exe`, path — `hook/journal.rs:1-14`.
- Ten `hooks.*` hint flags — `hook/mod.rs:140-157`, `api/user_settings.rs` `HOOK_KINDS`.

### Inferences
Mandatory native agent actions instead of hooks:

| Moment | Call |
|---|---|
| Start | `POST /sessions`, `POST /recall {session_start}`, `GET /triggers` |
| User request | `/recall {prompt}` |
| Before an edit or command | Local trigger reconciliation against the cache |
| Tool error | `/recall {post_tool}` |
| File edit | `POST /files/changed` |
| Context compaction | `POST /sessions {new_epoch}`, then `/recall {recovery}` |
| Subagent | `POST /sessions {parent_id}`, `/recall {brief}` |
| End | `PATCH /sessions/{id} {ended: true}` |

Trigger matching is implemented only in the `zam` client, so it will have to be duplicated or moved into a crate (CR-5).

### Gaps
- Cursor, Gemini, and other formats are absent from the code: `Agent` is `Claude` only, `Codex` — `hook/mod.rs:63-66`.

---

## 7. Domain model

### Takeaway
Two core entities: the **node** (a note or a folder with revisions) and the **journal entry** (`entries` of eight kinds). Vault, graph, digest cache, sessions, attachments, and the code map live separately.

### Cited Findings

**Spaces:** `Rules, Human, Knowledge, Solution` — `store/user_db.rs:151-156`.

**Node**
- Revisions are append-only; author, token, session, machine, message, `user_id` — migrations 0002, 0003, 0007.
- The frontmatter recognizes only `tags, description, l0, index, certainty, evidence, relations, refs, verified_at, verified_at_commit`; the rest resides in `raw` — `crates/zam-markdown/src/frontmatter.rs:1-8`.
- `memory_write.ops` operations: `replace_section, append_to_section, insert_after_heading, append, prepend` — `tools.rs:242-243`.
- The note has no status and no supersession: `supersede` is absent in `store/nodes` and `api/nodes` (grep returns empty). Only revisions, rollback, and trash exist.

**Journal entries** (`store/entries/mod.rs`):

| Type | Reference | Statuses | `certainty` | Special |
|---|---|---|---|---|
| `changelog` | `c:` | none | none | `data.kind`: feat, fix, refactor, docs, research, ops, other; only in the solution |
| `release` | `r:` | none | none | `data.version, date, git_tag?, commits?` |
| `insight` | `i:` | active, revisit, superseded, retracted | yes | `data.kind`: gotcha, failure, discovery, decision, experiment, pattern; triggers, `data.decision`, `data.evidence` |
| `term` | `t:` | active, superseded, retracted | yes | `data.definition` ≤ 300, `aliases, not_to_confuse, code`; 409 `term-conflict` |
| `task` | `k:` | open, in_progress, blocked, done, dropped | none | `next_step, blocked_by, owner, links, estimate_min`; server: `claimed_by, started_at, done_at` |
| `question` | `q:` | open, answered, obsolete | none | `options` up to 8, `recommendation`; the response creates an insight `decision` |
| `idea` | `w:` | new, proposed, accepted, deferred, declined, done | none | `origin` human/agent, `priority`, `horizon`, `links` |
| `report` | `p:` | none | none | Immutable, not visible to the token |

Source: `store/entries/mod.rs` `allowed_statuses`, `ref_letter`, `has_certainty`; `api/entries.rs:71-73`; `api/insights.rs:81`.

- Entry: `id, space_id, kind, title (≤500), body, data, tags (до 50), area, status, certainty, supersedes_id, superseded_by_id, retract_reason, rev, author{kind, user_id, token_id, session_id, machine}, index_state, created_at, updated_at, deleted_at` — `store/entries/mod.rs` `Entry`.
- Supersession: `POST /entries/{id}/supersede` → 201 `{entry, superseded}`, the old entry remains `superseded`, nothing is deleted — `api/insights.rs` header.
- `certainty`: an agent entry without a value receives `hypothesis`; `theorem` of the agent requires `data.evidence{checked, method, result}`, otherwise 422; `axiom` the server does not forbid it, the rule resides in the instructions — `crates/zam-server/src/certainty.rs:1-15`.
- `by: human` on response provides `axiom`, `by: agent` — `hypothesis`; the field is required — `api/questions.rs` header.
- Triggers: `file_glob, command_regex, error_regex, keyword`, up to 32 per entry — `store/entries/triggers.rs`.
- Edges: `links_to, relates_to, depends_on, part_of, caused_by, fixes, supersedes, derived_from, mentions, contradicts` — `store/graph.rs:73-86`. Cross-base links — 422.

**Sessions.** `POST /sessions {id?, agent?, solution?, area?, parent_id?, agent_type?, tokens?, new_epoch?}` with `deny_unknown_fields` → 201 — `api/sessions.rs:181-193`. Retention period is 30 days from `last_seen_at`; `usage` indefinitely — `crates/zam-server/src/maintenance.rs:24`, header. The id `unattributed` is reserved — `store/sessions.rs:191`.

**Code map.** The client sends metadata: `POST /code/sync` → `need`, then `PUT /code/files`, up to 500 files at a time. Ranks are computed lazily; `warnings: ["rank pending"]`. The memory reference `путь#qual` becomes stale by the symbol body: `symbol_changed`, `symbol_removed` — `api/code.rs` header, `api/files.rs` header.

**Documents.** An attachment is parsed in `doc-worker`; a fragment `a:<chunk>` has `locator` `page:N|slide:N|para:N|sheet:Лист!A1:F40`. **Reports.** MCP up to 16 MiB, CLI multipart up to 200 MiB, the agent does not read them.

**What to call and when** — summary above in the table of section 6 and the `guide` protocol: search → batch read → `memory_cache_put`; `task` with `claim` and `next_step`; `question` for human decisions; `insight` for discoveries; `changelog` for changes.

### Inferences
- For artifacts with a lifecycle, a journal write is richer than a note: a write has a status and supersession, while a note has only revisions.

### Gaps
- Idea transitions are not spelled out in detail. The table is `check_idea_transition` in `store/ideas.rs`.

---

## 8. Identity, tenants, permissions

### Takeaway
The isolation boundary is the **user** (a separate SQLite database). A token belongs to a user and has only `rw` or `ro`. There is no "agent" entity in the access model: all agents with tokens of the same user see the same thing.

### Cited Findings
- Token: `zam_` + 40 base62 characters, stored in the database as sha256 — `crates/zam-core/src/token.rs`. `tokens` table: `id, user_id, name, prefix, secret_hash, access ('rw','ro'), created_at, last_used_at, last_ip, revoked_at` — `migrations/system/0001_init.sql:10-21`. **There is no expiration and no binding to a solution.**
- Token issuance: only from a WebUI session or an administrator. A token cannot issue a token — `auth/user.rs:220-226`, `api/admin.rs:298`.
- Principals: `Token`, `Admin`, `User`. Any token writes as `agent`, a WebUI session as `human` — `auth/mod.rs`, `attrib.rs:3-6`.
- Policy: Human gets 404 by token. Write by `ro` gets 403. Rules by token only when `rules.agent_write` — `api/scope.rs:21-31`. Access decisions are not cached. Revocation takes effect from the next request — `api/scope.rs:36-37`.
- Solution: GUID in `solution.toml`. The first registrant becomes the owner. Memory resides in the owner's database. A participant sees only the solution space, `rw` or `ro` — `api/solutions.rs:1-25`.
- Vault is always personal, even in a shared solution — `api/vault.rs` header.
- Knowledge is the user's personal space. Another user's Knowledge is never mixed in — `api/recall.rs:92-96`.

### Inferences
- There is no model for "agent A must not see X of agent B." Within a single user, visibility is shared.
- If zero-agent runs untrusted subagents, the only isolation currently available is a separate user or a `ro` token (CR-2).

### Gaps
- Limits on the number of users and solutions have not been tested.

---

## 9. Configuration, deployment, embedding

### Takeaway
Memory is designed as a standalone service. Formally `zam_server` is a library with `build()` and `run()`, but this is not a stable API: version `0.0.x`, the database and index pull in ONNX, Qdrant, and background workers. An HTTP boundary is recommended for zero-agent.

### Cited Findings
- Layers: defaults → TOML → `ZAM_<SECTION>__<KEY>` → arguments — `deploy/config.example.toml:2`.
- Sections: `server, admin, log, qdrant, ml, index, search, insights, read, cache, recall, limits, vault, docs, reports, code, ideas` — `deploy/config.example.toml`.
- Ports: server `0.0.0.0:7700`, Qdrant `127.0.0.1:6333/6334` — same place, lines 10, 47-48. No TLS. `base_path`, `trusted_proxies`.
- Data directory `./data`. `system.db`, `users/<id>.db`, `blobs/`, `models/`, `qdrant/`, `previews/`, `logs/`, `master.key`. A lock file prevents a second instance.
- SQLite in WAL, `synchronous=NORMAL`, one writer per database, 4 readers — `store/db.rs:34,279-295`.
- Toolchain: `channel 1.99.1`, `rust-version 1.92`, edition 2024, targets `x86_64-unknown-linux-gnu`, `-musl` — `rust-toolchain.toml`, `Cargo.toml`.
- ML: `ort =2.0.0-rc.14` with `load-dynamic`, ONNX Runtime 1.31.0. GPU build `gpu_cuda13` (CUDA 13, cuDNN 9) — `deploy/onnxruntime-gpu.toml`.
- Models: `bge-m3-int8` 568 MB (CPU), `bge-m3-fp16` 1.13 GB (GPU), rerankers `bge-reranker-v2-m3` 1.14 GB (Apache-2.0) and `jina-reranker-v2` 280 MB (CC-BY-NC) — `deploy/models.toml`.
- Qdrant 1.19.2 as a managed child process. `managed`, `external`, `edge` (prototype, not connected) — `deploy/qdrant.toml`, `config.example.toml:37-40`.
- pdfium chromium/8100 loaded dynamically. Without it, PDFs are not indexed — `deploy/pdfium.toml`.
- Service: systemd or Windows SCM via `zam-server service` — `crates/zam-server/src/main.rs:73-114`.
- Without ORT or the model, the server starts in FTS-only mode.

**Library**

| Crate | Purpose | Suitability for linking |
|---|---|---|
| `zam-core` | `Id`, `TargetRef`, `SolutionGuid`, tokens, time, snapshot | Lightweight, a reasonable candidate |
| `zam-code` | Protocol types, rank. `parse` feature — tree-sitter | Candidate |
| `zam-markdown` | Parsing, sections, chunker, `mask_text` | Candidate |
| `zam-search` | Pure merge and hint functions | Candidate, but internal API |
| `zam-store` | SQLite, migrations | Only if you give up the server: two processes on one database are forbidden by the lock |
| `zam-ml`, `zam-index` | ONNX and Qdrant | Heavy |
| `zam-server` | `build(cfg, env_password) -> (Router, AppState, BootReport)`, `run`, `run_with` — `app.rs:214-219`, `lib.rs:216,222` | Possible, but requires the entire stack |

- `publish` is not specified in the manifests. Dependencies between crates are `path` only. `0.0.10-m5.7` version, README: the API and data format may change before 1.0.
- `zam-server` at `zam-cli` is a dev-dependency, and the client itself does not depend on the server — `crates/zam-cli/Cargo.toml:43-44`.

### Inferences
- Recommended approach: zero-agent talks to an external `zam-server` over HTTP. From the crates, connect at most `zam-core` and `zam-code`, pinning the commit.
- Embedding `zam_server::build` in the agent process would tie the agent to ONNX, Qdrant, and a strictly pinned toolchain.

### Gaps
- The minimum supported Rust version for an external consumer at `rust-version = 1.92` and toolchain 1.99.1 has not been verified: dependencies may require a newer one.

---

## 10. M6 status and what will change

### Takeaway
M6 is about a third done: tasks up to and including 7a. The contract will still change, especially the session snapshot, focused read, and export. Do not rely on anything unfinished.

### Cited Findings

**Already in the code**
- MCP binding, `explicit`, `via_mcp`, `tokens_unattributed` — `api/sessions.rs:86-105`, `mcp/mod.rs`.
- Cards v2, honest budget, `POST /cache` without `summary`, UTC date.
- Epochs, "already issued", `reread_calls`, `in_cache`.
- `0025` schema: `seen_epoch, holdout, reread_calls, tokens_unattributed, session_snapshots, recv_count`.
- `zam_core::snapshot`, `store/snapshots.rs`, `store::set_holdout` — **lower layer only**.

**Not yet in the code (verified with grep)**

| What | Check | Primary |
|---|---|---|
| `focus` in `/read` | missing in `ReadItem`, `deny_unknown_fields` → 400 | 7b |
| Rules reserve, `recall.digest_entries`, `digest_code_map_tokens` | missing in `config.rs` | 8a |
| `zam sessions`, `rules_heavy` | no command | 8b |
| `kind_boost_mode`, `w_attach` | missing in `config.rs` | 10, 11 |
| `holdout` in `POST /sessions` | missing in `NewSession` → 400 | 12 |
| `PUT\|GET /sessions/{id}/snapshot` | missing in `api/mod.rs` | 17c |
| `SessionEnd`, `PostCompact` in hooks | missing in `accepts` | 17b |
| `zam session snapshot` | no command | 17b |
| `backup`, `restore`, `/export`, `/import` | no commands or routes | 18 |
| v7 block | `AGENT_BLOCK_VERSION = 6` — `crates/zam-core/src/lib.rs:21` | 13a |

Task order and plan going forward: `docs/plans/2026-11-04-m6-token-economy.md:271-316`. Journal: tasks 7b and beyond are empty — `…-log.md:2536-2582`.

**Planned contract changes** (`docs/specs/2026-11-04-m6-token-economy.md`, cross-checked against the code above): new version `0.0.11-m6`, `.mcp.json` is already stdio, fields `holdout`, new keys `read.focus_*`, `recall.snapshot_*`, `snapshot.*`, `backup.*`, `import.*`. Budget defaults will define grids and may change: digest {800, 1000, 1500}, restore {1200, 1500, 2000}, `brief` {500, 800}.

**M7 and later:** `doctor`, `rollback --to`, blob garbage collector, WebUI backup; v2 — agent entry confirmation mode, CLI offline queue.

### Inferences
- The zero-agent contract should be pinned to the `/health.features` check and the version, not to assumptions about the build. The `features` key was added for exactly this purpose.

### Gaps
- There are no deadlines for the remaining tasks.

---

## 11. Shared scope and script library (customer question 1)

### Takeaway
**Shared scope exists only within a user: Knowledge.** It works across projects and agents belonging to that user. There is no global scope between users. Scripts can already be stored, but the model does not provide a strict contract, a language version, or a way to select the "current version". A journal entry fits best rather than a note, and it requires a new `artifact` type (CR-1).

### Cited Findings
- Knowledge is surfaced in search and digest automatically: `include_knowledge` defaults to `true` — `search/mod.rs` header, `search/targets.rs:4-5`.
- `scope=global` in `memory_log` writes an insight into the requesting user's Knowledge — `api/insights.rs` header, `target_scope`, lines 645-673.
- Tasks, questions, ideas, and attachments also live in Knowledge. `changelog` and `release` are only within the solution — `api/entries.rs:29`.
- Another user's Knowledge is not visible to anyone, and a solution participant sees only the solution space — `api/scope.rs:12-16`, `api/recall.rs:92-96`.
- Rules are also personal. The agent writes them only on `rules.agent_write`.

**How to map the script onto existing entities**

| Requirement | Note (`node`) | `insight` `pattern` entry | Attachment |
|---|---|---|---|
| Description | `l0`, `description` | `title`, `body` | Only through a note |
| Necessity | Search by text and path | Search, triggers, hints | Fragments in search |
| Strict contract (input, output) | Text only. Frontmatter keys outside the list go into `raw` without validation or filtering. | `data` is accepted, but no view schema is defined | none |
| Language version | Same. | Same. | none |
| History | Revisions, diff, rollback | `entry_revisions` revisions, `since_rev` diff | By sha256 |
| Deprecation | **No status and no replacement** | `supersede`, `retract`, `revisit` | none |
| Source body | Up to 5 MB | Up to 5 MB in `body`. Chunks are indexed. | up to 200 MB |
| Filter in search | `file`, `path_prefix` | `insight_kinds=[pattern]`, `status` | `kinds=[attachment]` |
| Hint at the moment of action | none | **triggers** `file_glob`, `command_regex`, `error_regex`, `keyword` | none |
| Secrets | are masked during indexing, the originals remain in the revision — see docs | Same. | Same. |

Source: `store/entries/triggers.rs`, `frontmatter.rs:1-8`, `api/insights.rs`, `store/nodes`, `deploy/config.example.toml:256-258`.

- `insight` validates `data.kind` and `data.decision`. Arbitrary `data` fields are not described by the schema. A query for a specific `data` key exists in the API only as `data_kind` — `store/entries/mod.rs` `EntryFilter`.
- File references support obsolescence: `refs.files` with a hash gives `stale`, a symbol gives `symbol_changed`. But this is a reference to a **solution** file, and the path relative to its root is the `api/files.rs` header. For Knowledge it does not address a versioned shared artifact.
- Only solutions have a code map. Knowledge returns 422 — `api/code.rs` header.

### Inferences
- **Now, without memory changes:** `insight` kind `pattern` with `scope=global`, a `script` tag, a body with a description and contract, source in `body` or as a note attachment, obsolescence via `supersede`. The contract is validated by zero-agent itself.
- Supersession produces a `supersedes_id`/`superseded_by_id` chain, and search by default shows only active statuses. This is an almost ready-made "current version" mechanism.
- Run and sandbox are not the concern of memory. Memory stores the definition, zero-agent executes it. This is consistent with the fact that there is no generation or execution on the server.
- Deduplication of an insight on similar scripts may return 409 `possible-duplicate`, so a new version must go through `supersede`.

### Gaps
- How the `dedup_threshold` threshold behaves on code has not been measured.
- Sharing scripts between users: a shared solution library is possible (a separate GUID with members). The mechanism exists, but as a "global" scope it is unverified and will not appear in search without `X-Zam-Solution` or `all_solutions`.

---

## 12. Shared swarm memory (customer question 2)

### Takeaway
Parallel read and write are safe: one writer to the database plus optimistic revisions. FTS sees a write immediately after confirmation, the vector channel lags. Subagent identity exists only at the session level. **There is no bus, the assumption is confirmed: the bus lives in zero-agent.** The closest substitute for a queue is tasks with `claim`, but without "take next" and without notifications.

### Cited Findings

**Identity and relationships**
- `sessions`: `id, token_id, solution_guid, area, machine, agent, parent_id, agent_type, started_at, last_seen_at, ended_at, memory_writes, seen_epoch, holdout` — migrations 0013, 0017, 0025. `store/sessions.rs:69-90`.
- `parent_id` without a foreign key: the parent may not have existed — migration 0017. The `sessions_parent` index exists, **there is no API for selecting children**: `GET /sessions?solution=&limit=`, `deny_unknown_fields` — `api/sessions.rs:377-382`.
- `parent_id` is used only in `brief`: the parent's tasks come first — `api/recall.rs:136,338`.
- The revision author stores `session_id, token_id, machine, user_id` — migrations 0002, 0007. The `agent_id` columns do not exist: the type and parent are restored via `sessions`, and sessions are deleted after 30 days.
- The hook sets the subagent id `<session>:<agent_id>`, long — `sub-<32 hex>` — `hook/subagent_start.rs`.

**Write**
- One writer thread per database, IMMEDIATE transactions, 4 readers; lock wait 30 s — `store/db.rs:1-18,34-36`. Writes are serialized per database, and the shared solution has a single database — the owner.
- A node write is a single transaction: revision, node, chunks, FTS, outbox job — `store/nodes/write.rs:1-3`.

**Conflicts**

| Operation | Protection | Conflict |
|---|---|---|
| Create note | Path is unique | 409 `Conflict` (busy) |
| `PUT /nodes/{id}` | `If-Match` is required | 428 without it; 409 with a diff |
| `PATCH /nodes/{id}` | `base_rev`; compare bytes of the affected section | An edit to a **different** section succeeds with a stale `base_rev`; to its own section — 409 `SectionChanged`; `append` and `prepend` are always applied |
| `PATCH`, `DELETE /entries/{id}` | `If-Match` is required | 428, 409 with `rev` |
| `supersede`, `retract` | `If-Match` is optional | 409 when present |
| `memory_update_entry` `append` | Via `PATCH`, `rev` is required | 428, 409 |
| Create entry | `Idempotency-Key` within the author's bounds | 200 on retry, 422 on mismatch |
| New insight | Deduplication | 409 `possible-duplicate`, `force` |
| Question | Title | 409 `possible-duplicate` |
| Term | Name and alias | 409 `term-conflict` |
| Task `claim` | Writer transaction | 409 `task-claimed` with `claimed_by` |

Sources: `store/nodes/revise.rs:21-39,96-101`, `api/nodes/write.rs:199-260`, `api/entries.rs:3-11`, `store/tasks.rs:332-368`.

- `claim` advisory: `api/entries.rs` capture does not check (grep `claim` is empty), another agent can edit the task — also `guide:53`. An expired capture is taken over. The same session extends it. A closed task cannot be captured — `store/tasks.rs:357-368`.
- Capture does not create a revision — `store/tasks.rs` header, so `rev` does not change here.
- Releasing another agent's capture — only a human — `api/tasks.rs`.
- A digest is replaced only by the same author and the same session — `api/cache.rs` header. Digests from other sessions are returned on `cache.cross_session = true`.

**Read-your-writes**

| Channel | When it is visible |
|---|---|
| `GET /nodes/{id}`, `/entries/{id}`, `/read` | Immediately after the write response (WAL, readers see committed data) |
| FTS in `/search` | Immediately: FTS in the same transaction. Queued notes are searched with full `w_fts` — `config.example.toml:153-157` |
| vector | After the worker: `notify()` wakes it, then inference and `upsert` with `wait=true` — `zam-index/src/worker.rs` |
| Graph edges, triggers | In the write transaction |
| Cosine deduplication | Only after vector indexing. The header is immediate. |
| `GET /triggers`, `/file-refs` at the hooks | Client cache, updated on `session-start` |

- Lag indicator: `pending_count` in the search response. A value of 0 guarantees that committed entries are visible to the vector channel — `search/mod.rs:2412-2415`.
- "Write to vector index" latency measurement: CPU 1.98 s, GPU 0.46 s for 10k notes, HDD — README §"Performance". This is documentation and was not re-measured in this work.
- The task targets a single goal: a new revision replaces the active one, and the "dirty" one goes back to the queue — `store/jobs.rs:1-16`. This means that with frequent edits the vector lag grows, but the queue does not bloat.

**Session and `seen` in the swarm**
- A separate session for a subagent gives a separate `session_seen`. On a shared connection `zam mcp` the subagent runs with the parent's session, so `seen` does not hide the fragment — `api/sessions.rs:94-96`, `tests/mcp.rs:3140`.
- `memory_writes` and token accounting go into the header session.

**Bus or queue**
- There are no notifications: no SSE, WebSocket, long-poll, or subscriptions (section 2).
- In the `since` feed, **`created_at`** is filtered, not `updated_at` — `store/entries/mod.rs` `EntryFilter`, `read.rs:41`. Polling cannot reveal a status change on an existing entry.
- The `DESC` feed is `read.rs:99`, and there is no FIFO retrieval.
- `claim` has no "take next" operation: list, then attempt, and on 409 try the next candidate.
- `index_jobs` is an internal server queue and is not exposed externally.
- Questions and `next_step` are asynchronous communication, but they arrive only in the digest.

### Inferences
- **Assumption confirmed.** The bus, task broadcast, and live swarm statuses live in zero-agent. Memory stores what must outlive the swarm: decisions, pitfalls, tasks, and summaries.
- Schema: give each subagent an explicit `POST /sessions {id, parent_id, agent_type, agent, solution}` session and its own `X-Zam-Session`, a `/recall {brief, task, parent_id}` package, tasks via `claim`, and the result in `insight`/`changelog`.
- A shared note is a poor fit for a swarm as a working board: one update per section, and the rest get 409. It is better to write separate journal entries or use different sections. `append` does not conflict.
- Deduplication race: the check in the handler happens before the write transaction (`api/insights.rs` `dedup`). Two subagents can write similar insights in parallel, especially while the vector is not yet indexed. This is a conclusion from reading the code and has not been verified by test.
- Writes are serialized at the database, so throughput is limited by a single writer and the disk. A swarm on an HDD will wait on each other, with a wait limit of 30 s. The numeric limit was not measured.
- If all subagents need immediate mutual exchange of facts, an FTS query with `kinds` sees them right away. Semantic search is reliable only at `pending_count = 0`.
- For a subagent to read "what I just wrote," use the id from the write response rather than search.

### Gaps
- No load measurement of parallel writes and `claim` was found, and none was performed.
- WAL checkpoint behavior under a swarm: the code contains a warning about seconds on an HDD (`store/db.rs:14-17`), and there are no figures for such a load.

---

## 13. Discrepancies between the code and the stated intent

| # | Stated | Code | Consequence |
|---|---|---|---|
| 1 | README: M6 is "planned" | part of M6 is implemented, `/health.features` contains `m6` | README lags behind |
| 2 | README: instruction block v2 at `zam init` | `AGENT_BLOCK_VERSION = 6` — `zam-core/src/lib.rs:21` | Obsolete. |
| 3 | README, `deploy/README-install.md`, `guide:9`: MCP over HTTP with `ZAM_TOKEN` in `.mcp.json`. | Fragment — stdio `zam mcp` — `agent_setup/mod.rs:271-277`. | HTTP works, but without a session for third-party agents. It works fully for zero-agent with the header. |
| 4 | `cli/main.rs:284`: `hook` — five types. | `Kind` — six, `subagent-start` exists. | Comment is outdated. |
| 5 | `api/recall.rs:51`: `hooks` from nine keys. | `HOOK_KINDS` — ten. | Header is outdated. |
| 6 | `mcp/mod.rs:13`: "limit, revocation, expiry" of a token. | There is no expiry column. | "Expiry" does not exist. |
| 7 | `tools.rs:15`, `guide:17`: link prefixes. | `w:` works, but is missing from the lists. | Documentation is incomplete. |
| 8 | `memory_update_entry` description: `rev` except `feedback, claim, release, answer`. | `propose`, `decide` also without `rev` (the schema is correct). | Description is incomplete. |
| 9 | Specification M6 §8a: `trigger` column. | `trigger_kind` — migration 0025. | Intentional, the specification has not been updated. |
| 10 | Specification §7.1: `mcp/mod.rs:266` and others. | Rows have shifted. | Links only. |
| 11 | Specification §12: `GET /metrics` in the target API. | There is no route. The specification itself states that the stage is not assigned. | Do not count on it. |
| 12 | `guide:53`: capture is recommended. | Matches the code. | No discrepancy. Important for the swarm. |
| 13 | `config.example.toml:90`: `ml.unload_after` | Not implemented. WARN. | Do not count on it. |
| 14 | `memory_search` schema: filter by file and type. | No `tags`. | Tags cannot be filtered. |
| 15 | `read.rs` header: `i\|c\|r\|t\|k\|q` links. | `w:` is accepted via `entry_ref`. | Incomplete. |

---

## 14. Change requests.

Priority: **P0** is required for the first zero-agent release, **P1** for the swarm and library, **P2** is desirable.

| ID | Priority. | Change | Rationale. |
|---|---|---|---|
| CR-1 | P1 | New `artifact` entry type, `s:` link: `data{artifact_type: script\|utility\|prompt, language, language_version, entrypoint, input_schema, output_schema, deps, version}` with strict validation. Statuses active/deprecated/superseded. Body or attachment. Search filters `artifact_type`, `language`. | The customer wants a strict contract, a language version, and supersession. `insight` provides only a free-form `data`. |
| CR-2 | P1 | Scoped tokens: binding to a solution and spaces, expiration, optional `agent_id`. | Currently only `rw`/`ro` per user, with no expiration. A narrow token cannot be issued to a sub-agent. This also closes the gap where tokens are issued only through the WebUI: machine-based issuance of child tokens is needed. |
| CR-3 | P1 | First-class sub-agent identity: `agent_id`, `agent_type` in revisions, and `author`. `GET /sessions?parent_id=`. `GET /sessions/{id}/children`. Session lifetime accounting for the tree. | The link exists now, but it cannot be selected, and after 30 days the author type is lost. |
| CR-4 | P0 | Change feed: `GET /spaces/{s}/changes?since_seq=` or `updated_since` in `/entries`, monotonic cursor, event types. | `since` watches `created_at`, but a status change cannot be observed through polling. The bus stays inside the agent, yet the agent needs to resynchronize after a disconnect. |
| CR-5 | P1 | Extract trigger matching and masking into a separate crate (`zam-triggers`, planned `zam-secrets`). | Otherwise the native agent duplicates the `pre-tool` logic. |
| CR-6 | P1 | `POST /entries/claim-next {space, filter, ttl_min}`: atomically take the next open task, with an optional strict claim mode. | Otherwise the swarm iterates the list with 409. This is not a bus, but safe work dispatch. |
| CR-7 | P0 | Agent parameters in `/recall`: `timeout_ms` per request, an explicit `agent: zero-agent` without hook formatters, and `source` and `session_id` in the declared MCP schema. | The 200 ms values are set for hooks, and hidden fields make the contract implicit. |
| CR-8 | P0 | Unified accounting of an explicit session: `session_id` in `memory_search`, `memory_read`, and align `account()` with the request body. | Currently `memory_recall` with the field goes to `unattributed`. |
| CR-9 | P0 | Contract description: OpenAPI and the version of the MCP schemas, `/health.features` as the official capability list, and a compatibility promise for at least `/api/v1`. | Until 1.0 everything may change, and the agent needs to check compatibility at startup. |
| CR-10 | P1 | `insight` journal: uniqueness of near-duplicate entries within a transaction, or a deduplication key set by the agent, and `dedup` after indexing. | Parallel subagents bypass the check. |
| CR-11 | P2 | `wait_indexed` / `min_seq` parameter in `/search`: wait for your own entry to be indexed, with a bounded timeout. | Semantic read-your-writes is currently available only through `pending_count` polling. |
| CR-12 | P1 | Batch write: `POST /entries:batch` and `POST /files/changed` with a shared session. | The swarm writes many short facts, and each write is a separate transaction and HTTP call. |
| CR-13 | P2 | A global scope shared between users: a `shared` namespace or a system-level solution with roles. | The script library cannot be shared between users without a workaround. |
| CR-14 | P2 | `filters.tags` filter and selection by `data` keys. | Tags are not filtered in search. |
| CR-15 | P2 | A service mode without WebUI dependencies for tokens, plus per-token limit configuration. | For automated swarm deployment. |
| CR-16 | P2 | A `structuredContent` field in MCP, or a stable JSON response schema for `format: json`. | The text is not a contract at this point. |
| CR-17 | P1 | Complete the session snapshot with a neutral entry accessible to the native agent: `PUT /sessions/{id}/snapshot` without journal adapters. | The table and types exist, but there are no routes. zero-agent knows its own state and does not need to parse the journal. |

### Inferences
- P0 does not block the start: you can begin with searches and writes via MCP with headers. CR-4, CR-7, CR-8, and CR-9 remove contract fragility.
- There is no need to add a bus to memory. CR-4 and CR-6 provide deferred synchronization and atomic task delivery without turning memory into a broker.

### Gaps
- The scope of changes per CR has not been estimated: this is the ZeroAIMemory owner's decision, and none of them have been approved.
