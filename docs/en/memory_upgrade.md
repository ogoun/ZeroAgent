# Proposals for improving ZeroAIMemory from the zero-agent project

[Documentation](../README.md) · **English** · [Русский](../memory_upgrade.md)

**To:** ZeroAIMemory (ZAM) development. **From:** zero-agent project, `C:\projects\ZeroAgent`. **First revision:** 2026-11-06, branch `m6-token-economy`, HEAD `13b0bac` plus an uncommitted working copy. Delivered as a file. **Revision of 2026-11-16:** release cut `0.0.11-m6` (git `e391440`), which is running on the server. Statuses are based on the ZAM response `docs/research/2026-11-06-zero-agent-memory-requests-answer.md` (on `e391440`) and on the research [`docs/research/2026-11-16-zam-m6-delta.md`](research/2026-11-16-zam-m6-delta.md) (section 3 and "Verification").

## How proposals are submitted

- **The first batch** CR-1…CR-20 was delivered as this file to the ZAM development session. ZAM responded on 2026-11-06 (the ZAM owner's decision, response "A"): minor fixes go into M6 (`0.0.11-m6`), major features into M7 or a separate "Memory for your own agent" phase, and the rest as needed. No CR was rejected.
- **As of 2026-11-16, new proposals are submitted as ideas in the ZAM solution**, not as a file (owner's decision of 2026-11-16; ZAM note `правила/тестовый-стенд-памяти`, section "Notes on ZeroAIMemory"). Method: `memory_log {kind: "idea", origin: "agent", title, body, space: "01a1e091-140f-71b5-8d16-adde35981f25"}`. The owner sees the idea in the "From agent" tab and puts it into work.
- **This file is a registry:** number, status, and a link to the idea. Editing the file does not submit a proposal.

**Submitted ideas (2026-11-16):**

| CR | ZAM idea | Title |
|---|---|---|
| CR-21 | `w:01M7GVQE3GE6GAMYSMGN1RW559` | Vault for the agent runtime — `purpose` at reveal, `has_value` in metadata, exact filter by name |
| CR-22 | `w:01M7GVQE1BEN38PR1WCZVM017E` | Include Rules in the `/recall` budget or document `output_limit` for the native client |
| CR-23 | `w:01M7GVQE5QEZQ8Q1MS1YZ0FACF` | `parent_id` in `/recall brief` should link a descendant session to its parent or be documented differently |
| CR-24 | `w:01M7GVQE7GEYEV0B89296EXN6J` | Strict query parsing for lists (Vault, journal entries): unknown parameter — 400, not the full list |
| CR-25 | `w:01M7GVQE98EDXSXCBCD34Z4T7S` | A dedicated `type` problem+json for all 4xx responses and an error code in `isError` MCP |
| CR-26 | `w:01M7GVQEB2ENDBSCBP1989YYMC` | The ideas mode (`ideas.mode`) is visible to a token with read permission — in `/health`, `/recall`, or `/auth/settings` |

## Context

zero-agent is a custom agent in Rust that works with ZAM natively as an HTTP client: no hooks, no `zam mcp`, with an explicit `X-Zam-Session` session for each agent and subagent. The runtime goes through REST, and the model reads memory through MCP. It will have a swarm of subagents that read and write to memory concurrently, plus a registry of reusable utilities in a shared section. The agent keeps cloud model and search API keys in the memory Vault.

**How this was obtained.** The first revision came from reading ZAM code and documentation; the server was not run. The 2026-11-16 revision used live read-only requests to the `0.0.11-m6` server and reading `e391440` code, with independent cross-checking. Nothing was written to memory during verification: writes are tested only on a test server. Code lines are cited against cut `e391440` and may shift.

**Status.** These are proposals. The decision, scope, and order are up to you. The first zero-agent release is not blocked by any item: each one has a workaround.

**Constraint on the zero-agent side.** No third-party code is pulled into the zero-agent repository, so it will not use ZAM's shared crates. Hence the form of CR-5: a description and test examples, not a crate.

**Numbering** of CRs matches `docs/specs/2026-11-06-zero-agent-tz/04-memory-contract.md` (section 18); numbers run with gaps.

## Summary

Statuses: **closed**, **partially**, **M7** (accepted by ZAM into M7 or a separate phase), **as needed**, **submitted** (as an idea, no response yet).

| ID | Priority. | What | Status as of `e391440` |
|---|---|---|---|
| CR-20 | P0 | Note idempotency | **Closed** (`idempotent_nodes` flag); remainder is CR-20b |
| CR-7 | P0 | `/recall` parameters for the native agent | **Closed** (`recall_timeout` flag) |
| CR-8 | P0 | Unified explicit session tracking | **Closed** (`mcp_session_arg` flag) |
| CR-9 | P0 | Contract description and compatibility | **Partial**: OpenAPI and MCP schema version remain (M7) |
| CR-4 | P0 | Changelog | M7 |
| CR-22 | P0 | `/recall` response limit for the native client | **Submitted** |
| CR-1 | P1 | `artifact` entry type | M7 |
| CR-18 | P1 | Hints and commands from Knowledge | M7 |
| CR-19 | P1 | Entry provenance | M7 |
| CR-2 | P1 | Tokens with scope | M7 |
| CR-3 | P1 | Subagent identity | M7 |
| CR-5 | P1 | Trigger and masking description | M7 |
| CR-6 | P1 | Atomic task dispatch | M7 |
| CR-10 | P1 | Deduplication under race conditions | M7 |
| CR-12 | P1 | Batch write | M7, related to CR-20b |
| CR-20b | P1 | Idempotency key for journal entry edits and actions | M7 (in the ZAM plan) |
| CR-21 | P1 | Vault for the agent runtime (narrow) | **Submitted** |
| CR-23 | P1 | `parent_id` in `/recall brief` | **Submitted** |
| CR-24 | P1 | Strict query parsing for lists | **Submitted** |
| CR-11 | P2 | Wait for indexing in search | As needed |
| CR-13 | P2 | Shared scope across users | As needed |
| CR-14 | P2 | Filter by tags and `data` | As needed |
| CR-15 | P2 | Service token issuance | As needed |
| CR-16 | P2 | Structured MCP responses | **Partial**: `structuredContent` and error code in `isError` remain |
| CR-25 | P2 | Custom `type` for all 4xx | **Submitted** |
| CR-26 | P2 | Ideation mode visible to the token | **Submitted** |

## Closed in M6

### CR-20. Idempotency of note creation and editing — closed

Closed by task 19 of M6 (commit `52ea190`): `Idempotency-Key` for `POST /nodes`, `PUT`, and `PATCH /nodes/{id}`, the `idempotency_key` argument on `memory_write` and `memory_log`, the `idempotent_nodes` flag, and the route table in `docs/api-compat.md`. A ZAM correction to our description: a retry returns the **current** state of the target, not the first response (the same applies to journal entries since M3). zero-agent accounts for this: a retry counts as success, and the revision is re-read. Remaining: CR-20b.

### CR-7. `/recall` parameters for the native agent — closed

Closed by task 19 of M6: the `timeout_ms` field from 1 to `max(recall.max_timeout_ms, recall.timeout_ms)` (2000), otherwise 400; `source`, `agent_block_version`, and `timeout_ms` declared in the `memory_recall` schema; the `recall_timeout` flag. The "deferred retry on `recall timeout`" workaround in zero-agent remains only as a safety net.

### CR-8. Unified accounting of explicit sessions — closed

Closed by task 19 of M6: the `session_id` argument on `memory_search`, `memory_read`, `memory_recall`; header and argument differing — 400; the `mcp_session_arg` flag. A ZAM correction: the REST `/search` and `/read` endpoints already accepted the `session_id` body field earlier; MCP simply did not forward it; the bug was worse than described — accounting and markers diverged. zero-agent sends the header and the argument together.

## P0

### CR-9. Contract documentation and compatibility — partial

**Done in M6:** `/health.features` — the official way to discover capabilities, a flag for the feature; the `/api/v1` compatibility rule in `docs/api-compat.md` (`/api/v1` allows additions only, removals in `/api/v2`); the `boot::health_features_documented` test.

**Remaining** (M7 per the ZAM plan): OpenAPI for `/api/v1` (`/api/v1/openapi.json` → 404) and versioning of the MCP tool schemas.

**Workaround.** zero-agent keeps its own snapshots of response shapes and contract tests.

### CR-4. Change feed — M7

**Problem.** `since` in `GET /spaces/{s}/entries` filters `created_at`, not `updated_at` (`zam-store/src/entries/mod.rs:411` on `e391440`). The `updated_since` parameter is silently ignored: `ListQuery` has no such field, and the response is 200 as if no filter were applied. `/spaces/{s}/changes` and `/changes` → 404. A status change or `next_step` on an existing entry cannot be seen by polling. There are no push channels. After a connection loss, the agent cannot resynchronize.

**Proposal.** `GET /spaces/{s}/changes?since_seq=&limit=` with a monotonic cursor and an event type (`created`, `updated`, `status`, `superseded`, `deleted`). Minimal variant: a `updated_since` parameter in `/entries` with ascending sort.

**Done when** a task status change is visible to the next poll, and the cursor skips no entries under concurrent writes.

**Workaround.** Re-read the entries of interest by id.

**Not requested:** turning memory into a bus. The bus lives in zero-agent.

### CR-22. `/recall` response limit for the native client — submitted

A ZAM idea, `w:01M7GVQE1BEN38PR1WCZVM017E`.

**Problem.** For `session_start` and `recovery`, Rules are packed as a reserve beyond `budget_tokens` (up to 20 notes of 200 tokens each, `api/recall.rs:4417`). On the ZeroAgent solution the reserve is 1312 tokens: `session_start` with `budget_tokens: 200` yielded 1570 tokens. The zero-agent MEM-030 requirement (no more than 200 tokens of memory in an 8k window) is therefore not met. Only the `output_limit {unit, max}` field helps fit the response. It is documented for hooks, exists only in REST (MCP does not forward it, `memory_recall`, `mcp/tools.rs:1486-1500`), and under the limit the packing may drop tasks before rules. A REST body with `source` or `code_map` and no field silently gets the hook limit of 7500 bytes (`HOOK_OUTPUT_LIMIT`, `api/recall.rs:417-432`).

**Proposal.** Document `output_limit` for the native client as part of the contract (including the order in which packing drops sections), or provide a parameter that includes Rules in the shared budget.

**Done when** the client receives a response no longer than the specified budget, and `in_progress` tasks are dropped last.

**Workaround.** zero-agent always sends `output_limit` and packs the response by sections itself, with "Tasks" before "Rules".

## P1

### CR-1. `artifact` entry type — M7

**Problem.** The customer needs a shared section for scripts and utilities: a full description, a clear contract, a language version, and the ability to replace outdated ones. No such section exists. The closest is `insight` `pattern` with `scope: global`, but the `data` schema is free-form and unchecked, and notes have no status or replacement. On `e391440` the `artifact` type and `s:` links are missing: `filters.kinds` knows 10 types.

**Proposal.** A new type of `artifact` entry, link `s:`:

```json
{
  "artifact_type": "script | utility | prompt",
  "name": "pdf-tables",
  "version": "1.2.0",
  "language": "python",
  "language_version": ">=3.12,<3.14",
  "entrypoint": "main.py",
  "input_schema": {},
  "output_schema": {},
  "effects": ["fs.read:input"],
  "network": false,
  "deps_lock": "sha256:…",
  "platforms": ["windows-x64", "linux-x64"],
  "sha256": "…",
  "verified_at": "2026-11-06",
  "eol": {"language": "2029-10"}
}
```

`active`, `revisit`, `deprecated`, `superseded` statuses. Strict schema validation. Body or attachment with the source. Search filters `artifact_type`, `language`, `name`. Lives in Knowledge and persists across solutions. Source code indexed as text.

**Done when** the utility can be published, found by purpose, replaced with a new version via `supersede`, and search returns only the active one.

**Workaround.** `insight` `pattern`, `scope: global`, contract in `data.tool`, validation on the agent side.

### CR-18. Hints and verified commands from Knowledge — M7

**Problem.** The hint for a request takes only insight and Rules: Knowledge notes are not included (ZAM specification §10.3). "Verified commands" in the digest come only from the solution, not from Knowledge (ZAM specification §7.10). A utility from a shared section will not surface on its own.

**Proposal.** A setting that includes `verified_at` notes and `artifact` Knowledge entries in the digest and hints, with a limit.

**Done when** a utility from Knowledge is shown in another solution on a trigger or request.

**Workaround.** A paired `insight` with a trigger.

### CR-19. Entry provenance — M7

**Problem.** Memory is a well-known attack vector: in public messages, auto-replacing a note with a new entry allowed a poisoned README to substitute a fact in 216 out of 216 attempts (secondary source). Hermes has CVE-2026-10223 of the same class. In ZAM, an entry stores the author but not the data source: in `author` on `e391440` there is only `kind, machine, session_id, token_id, user_id`. `data` is strict on `task`, `question`, `term` (an unknown key returns 422), while on `idea` the `data.origin` field is a `human|agent` string. There is no single place for this. This item serves as input for the ZAM threat model: its specification does not exist yet.

**Proposal.** A top-level field on all entries and nodes:

```json
"provenance": {"source_kind": "user|tool|web|file|peer|agent",
               "source_url": "…", "tainted": true, "run": "…"}
```

Search filter `filters.tainted`. Boosts do not raise tainted entries above trusted ones. An entry with `tainted: true` cannot automatically replace `axiom` or `theorem`.

**Done when** an entry's provenance is visible in the card, and `supersede` rejects a trusted entry as tainted or requires confirmation.

**Workaround.** `src:*` tags, `tainted`, `message` field, rules on the agent side.

### CR-2. Tokens with scope — M7

**Problem.** A token belongs to a user and has only `rw` or `ro`. There is no expiration and no binding to a solution. It opens the entire user memory except Human, including Vault and other solutions. A token cannot issue a token; only WebUI or an administrator can (on `e391440` with a `GET /auth/tokens` token → 403).

**Proposal.** Token fields: `solutions[]`, `spaces[]`, `expires_at`, optional `agent_id`. A route for issuing a child token with permissions no broader than the parent's.

**Done when** a sub-agent token cannot see Vault or other solutions.

**Workaround.** Restrictions on the agent side: the Vault tool is not granted, the gateway filters solutions, the token is not passed to child processes.

### CR-3. Sub-agent identity — M7

**Problem.** The `parent_id` link exists and the index exists, but there is no API for fetching children: on `e391440` `GET /sessions?parent_id=` → 400 `unknown field parent_id, expected one of solution, limit, tokens`. The revision author stores `session_id`, and sessions are deleted after 30 days, so the author type is lost; `agent_type` is absent from `author`.

**Proposal.** `GET /sessions?parent_id=` or `GET /sessions/{id}/children`. `agent_id` and `agent_type` in revisions and `author`. Retention period accounting for the tree.

**Done when** a year later the entry shows which sub-agent type created it.

**Workaround.** The agent keeps the tree on its own side.

### CR-5. Trigger descriptions and masking with test examples — M7

**Problem.** Trigger matching, `err_fp`, and symbols live only in the `zam` client. The native agent duplicates this logic in its own code and must match it. The `keyword` type is stored and returned, but neither the server nor the hooks match it. There are no test examples for `e391440`; the protocol introduced rules for masking flags in snapshot commands. **Added 2026-11-16:** triggers in MCP are accepted only as `{type, pattern, tools?}` objects, a `file_glob:…` string returns 422, while the `zam guide` protocol writes them as strings (M6.5 soak note, item 21).

**Proposal.** A document with exact rules for `file_glob`, `command_regex`, `error_regex`, `keyword`, `err_fp` normalization, and secret masking, plus a file of input–output test examples. Decide the fate of `keyword`: match it or remove it. Align the trigger format between the protocol and the MCP schema.

**Done when** an external client passes the test examples.

**Workaround.** Contract tests verify against `zam` behavior; the server matches `error_regex` in `post_tool`.

### CR-6. Atomic task issuance — M7

**Problem.** `claim` is advisory, and there is no "take next": list, attempt, on 409 take the next candidate. There is no `claim-next` route to `e391440`. The guarantee against a race between two `claim` is not described in the documentation.

**Proposal.** `POST /entries/claim-next {space, filter, ttl_min}` returns the claimed task or 204. Optional strict claim: a third-party edit of the task returns 409.

**Done when** N parallel clients receive different tasks without 409.

**Workaround.** The working queue lives in the agent's SQLite; ZAM stores a long-term mirror.

### CR-10. Deduplication under race conditions — M7

**Problem.** The check in `api/insights.rs` runs before the write transaction, and the cosine part works only after vector indexing. From reading the code, two workers can write similar `insight` in parallel. Not confirmed by a test.

**Proposal.** A deduplication key set by the client (`dedup_key`), with uniqueness enforced in the transaction. Or a header check inside the write transaction.

**Done when** a parallel write with the same key creates one entry and returns 409 for the second.

**Workaround.** The agent gateway serializes writes to the solution.

### CR-12. Batch write — M7, related to CR-20b

**Problem.** The swarm writes many short facts; each write is a separate HTTP request and transaction. There is a single writer to the database, with a 30 s lock wait. A batch `files/changed` already exists (up to 500 files), but there is no batch for journal entries (no `entries:batch` to `e391440`).

**Proposal.** `POST /spaces/{s}/entries:batch` up to N entries in a single transaction, with a result per entry and idempotency per item.

**Done when** writing 100 entries as a batch takes noticeably less time than 100 requests.

**Workaround.** The agent gateway merges entries and rate-limits.

### CR-20b. Idempotency key for journal entry edits and actions — M7

Remainder of CR-20; for ZAM it is already in the M7 plan (ZAM response, "Remaining" section). `Idempotency-Key` for `PATCH /entries/{id}` (including `append` and status changes) and for `POST /entries/{id}/answer|claim|propose|decide`. Together with CR-12.

**Workaround.** zero-agent catches a repeat by revision: a 409 after its own successful edit means success after re-reading; for actions — re-read and compare against the target.

### CR-21. Vault for the agent runtime — submitted as a narrow request

ZAM idea `w:01M7GVQE3GE6GAMYSMGN1RW559`. The first formulation (2026-11-10, zero-agent plan R1-C1, D90) never reached ZAM: it is not in ZAM's copy of the requests.

**What the existing contract already covers** (verified against `api/vault.rs` in `e391440`; zero-agent accepts it as the contract):
- search by name — `GET /spaces/{s}/vault?q=` (FTS over name and open fields) and exact comparison of `title` on the client; scope order — solution first, then Knowledge, as with `vault_locate` in MCP;
- disclosure — `GET /vault/{id}?reveal=1`, audit `vault.reveal {item, session, machine}`, `actor` — token id;
- denials differ: 503 for `/problems/vault-locked` (the list still returns 200 with `locked: true`), 403 for `/problems/solution-access`, 404;
- the name is unique within a scope (a duplicate returns 409).

**What is not covered — the narrow request:**
1. Add a `purpose` field to the reveal response so the audit log shows why the runtime revealed the value.
2. Add a `has_value` flag in the metadata to distinguish an entry containing a secret from an environment entry without a value, without revealing the secret.
3. Enforce a strict `?title=` filter or strict query parsing that returns 400 for unknown parameters: currently `?name=` is silently ignored and returns **all** entries (see CR-24).

**Zero-agent owner decisions 2026-11-16** (for ZAM awareness): agent keys are stored only in Vault (project decision, then personal), the entry name equals `key_ref`; when Vault is unavailable the agent waits — there is no alternative key source; environment entries are visible to all models.

**Workaround.** Retrieve the full metadata list for the scope and compare `title` on the client side; reveal only the required keys and cache them in-process.

### CR-23. `parent_id` in `/recall brief` — submitted

A ZAM idea, `w:01M7GVQE5QEZQ8Q1MS1YZ0FACF`.

**Problem.** After `brief` with `parent_id`, the descendant session has `parent_id: null`: touching the session from `/recall` always uses `parent_id: None` (`attrib.rs:75-100`), and the link writes only `POST /sessions` (`api/sessions.rs:297-308`). With `task` the field has no effect on the packet (`api/recall.rs:2515-2535`), and MCP `memory_recall` does not forward it.

**Proposal.** `parent_id` in `/recall brief` registers the descendant link to the parent, or it is documented as "only for tasks captured by the parent in the mini-digest and the `holdout` flag."

**Workaround.** The parent performs `POST /sessions {id, parent_id, agent_type}` first, then `brief`.

### CR-24. Strict query parsing for list endpoints — submitted

A ZAM idea, `w:01M7GVQE7GEYEV0B89296EXN6J`.

**Problem.** `?name=` on `GET /spaces/{s}/vault` and `?updated_since=` on `GET /spaces/{s}/entries` are silently ignored: the client receives the full list instead of a filtered result and may mistake it for the filtered output. `/sessions` and `/cache` already return 400 for unexpected parameters.

**Proposal.** Enforce strict query parsing on Vault and journal entry list endpoints (400 with the parameter name), or add a flag in `features` that enables strict parsing.

**Workaround.** The client sends only documented parameters and filters on its own.

## P2

### CR-11. Indexing wait in search — as needed

**Problem.** FTS sees an entry immediately, but the vector index lags. Semantic read-your-writes currently relies only on `pending_count` polling. `/search` does not know about `wait_indexed`.

**Proposal.** Add a `wait_indexed_ms` or `min_seq` parameter to `/search`.

**Workaround.** Read your own entry by id.

### CR-13. Shared scope between users — as needed

**Problem.** Knowledge is personal; a participant in a shared solution cannot see it. Utilities cannot be shared between users.

**Proposal.** A `shared` namespace or a system-level solution with roles.

**Workaround.** Not needed currently: all agents belong to a single owner.

### CR-14. Filter by tags and `data` — as needed

**Problem.** Tags are not available in search: `search::Filters` on `e391440` supports only `kinds, status, certainty, decided_by, file, insight_kinds`; tags exist only in the chunk's context prefix. Only `data_kind` is available via `data`.

**Proposal.** Add `filters.tags` with selection by `data` keys.

**Workaround.** Use the `GET /spaces/{s}/entries?tag=` feed and filter on the client side.

### CR-15. Service token issuance — as needed

**Problem.** Tokens can only be issued through the WebUI or by an administrator. Automated deployments and benchmarks where each run starts from a memory snapshot are blocked by this.

**Proposal.** Add a `zam-server token issue` command on the server and per-token limit configuration.

**Workaround (updated 2026-11-16).** For the arena — export and import the namespace (`GET /spaces/{s}/export`, `POST /spaces/{s}/import`) on a test instance with a pre-issued token; copying the data directory is no longer required.

### CR-16. Structured MCP responses — partially

**Done:** a stable contract exists in `docs/api-compat.md` — both for REST and for `format: "json"` MCP (`content[0].text` holds the REST response JSON).

**Remaining:** the `structuredContent` field (and `outputSchema`) and a machine-readable error code in the `isError` response (together with CR-25).

**Workaround.** The agent uses REST for parsing errors.

### CR-25. A dedicated `type` for all 4xx — submitted

A ZAM idea, `w:01M7GVQE98EDXSXCBCD34Z4T7S`.

**Problem.** `api-compat.md` requires distinguishing errors by `type`, but `about:blank` arrives only for 400, 401, 403 (except `solution-access` and `password-change-required`) and 404 (except `session-not-found`) (`error.rs:179-194`). For example, 400 "focus incompatible…" and 404 for a snapshot are indistinguishable from other 400 and 404 responses. In MCP, an error is HTTP 200 with `isError: true`, and the code exists only in the text "Error <code> <title>: <detail>"; `type` is lost.

**Proposal.** A dedicated `type` problem+json for all 4xx and an error code (`status`, `type`) in the `isError` MCP response.

**Workaround.** Distinguish by code and route; use REST for machine processing.

### CR-26. Idea mode visible to the token — submitted

A ZAM idea, `w:01M7GVQEB2ENDBSCBP1989YYMC`.

**Problem.** In M6.5, idea mode `ideas.mode` (`review` or `propose`) is a user setting; token `GET /auth/settings` → 403. The zero-agent owner decided (2026-11-16): the agent parses ideas only if parsing is enabled. There is nowhere for the agent to directly query the mode.

**Proposal** (clarified 2026-11-17 per `0.0.12-m6.5`, rev2 idea). A `ideas: {mode}` field in the `POST /recall {event: "session_start"}` response alongside `hooks`, including for `record: false`. The server already reads the mode on every such request (`api/recall.rs:5045-5049@v0.0.12-m6.5`).

**Workaround** (D169 of the R1-M plan). The mode is determined by server indicators:
- `items[].reason: "idea_review"` in the `/recall` response (`api-compat.md`) — `review` mode;
- 409 `idea-mode` on `propose` — `review` mode, on `review` — `propose` mode;
- no indicators — awaiting "start".

Agent-originated ideas, including the CRs themselves, do not enter the ZAM parsing queue. Their progression depends on the owner in WebUI.

## Appendix. Observations from code review (2026-11-06)

Closed by the ZAM response, except for two lines marked "in effect".

| Observation | Status as of `e391440` |
|---|---|
| `memory_read` with the new `focus` field returns 400 until task 7b is done | Closed by task 7b, verified with a live call |
| `brief` without `session_id` marks the display in the parent session and disables its hints | Hook fixed: the subagent gets its own session. In REST the rule is unchanged: without `session_id` the display goes to the header session |
| `memory_writes` also grows from `claim`, `release`, `POST /cache`, and status changes | Confirmed by ZAM, **in effect** (MEM-043 zero-agent) |
| The digest shows only `in_progress` and `blocked`; a claimed task in `open` is not visible | Closed by task 8a: claimed `open` entries are now displayed |
| `.zeroaimemory/area.toml` is described in the ZAM specification but not read | Confirmed by ZAM, **in effect**: the ZAM specification states "not implemented, concept" (MEM-012 zero-agent) |
| README is outdated, comments are stale | Forwarded to 13c; comment `mcp/mod.rs` corrected |
| The `memory_update_entry` description is incomplete | Fixed |
| The `w:` prefix is not listed in the link lists | Fixed |
| There is no route for the session snapshot | Closed by task 17c: `PUT\|GET /sessions/{id}/snapshot` |

## What is useful to learn in the response

1. The order of CR M7 and the release date of `0.0.12-m6.5`.
2. Responses to the submitted ideas CR-21…CR-26.
3. Which of the described behaviors are incorrect.
