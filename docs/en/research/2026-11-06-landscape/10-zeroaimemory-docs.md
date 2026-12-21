# ZeroAIMemory: the authors' intent (digest for the zero-agent specification)

[Documentation](../../../README.md) · **English** · [Русский](../../../research/2026-11-06-landscape/10-zeroaimemory-docs.md)

Exact signatures are not repeated here, they are in `01-zeroaimemory-contract.md`. This records how the authors expect the agent to behave. The `C:\projects\ZeroAIMemory` repository was read-only, branch `m6-token-economy`, working copy as of 2026-11-06.

**Source labels** (paths from the repository root):
- **Specification** — `docs/specs/2026-10-17-zeroaimemory-tz.md`. The header says **v1.23**, not v1.3 as in the assignment. Only the M6 specification is newer, which after acceptance will become specification v1.24.
- **M6** — `docs/specs/2026-11-04-m6-token-economy.md`, revision 4.6 plus an uncommitted edit from 2026-11-06.
- **M6-log**, **M6-plan** — `docs/plans/2026-11-04-m6-token-economy{-log,}.md`.
- **M4.5** — `docs/specs/2026-10-28-m4.5-working-memory.md`.
- **guide** — `crates/zam-server/src/agent_setup/guide.ru.md`, the protocol the agent receives through `zam guide`. It is code, but in essence the main document on agent behavior.
- **gaps** — `docs/research/2026-10-27-memory-gaps-agent-view.md`.
- **events** — `docs/research/2026-10-28-agent-hook-events.md`.
- **contract** — `docs/research/2026-10-26-agent-hooks-contract.md`.
- **review** — `docs/research/2026-10-28-similar-projects-review.md`.
- **baton** — `docs/research/2026-11-04-baton-review.md`.
- **ideas** — `docs/research/2026-11-02-ideas-journal-proposal.md`.
- **R-M6** — `docs/research/2026-11-04-m6-token-economy.md`.
- **install** — `deploy/README-install.md`.
- **journal** — `docs/journal.md`.

**Status labels:**
- **[released]** — released, `v0.0.10-m5.7`.
- **[branch]** — implemented on the M6 branch, not released.
- **[planned]** — not implemented.

M6 status: in M6-log, the substantive sections are tasks 1a1, 1c, 1a2, 2, 1b, 3, 4, 5, 6, 7a (lines 23–2535). Sections 7b and beyond are empty (lines 2536–2582). The M6-plan checkboxes are not indicative: `[x]` — 0, `[ ]` — 135. The latest commit on the branch is `13b0bac` (review fixes for 7a). The working copy contains an uncommitted step 4 of task 7a.

## 1. Lifecycle moments and the agent's order of actions

### Takeaway
Memory expects nine moments: start, request, before action, after action, error, subagent launch, stop, compaction, end of session. Each moment exists both as a hook and as an explicit call: "everything hooks do is available through MCP calls." This means zero-agent can implement them natively, but part of the hook logic lives in the `zam` client rather than on the server, and it will have to be adopted or called.

### Cited Findings

**Principle.**
- The core (REST, MCP, CLI) is the same for all, agent events are thin adapters. Where there is no event, the same function goes through MCP and an instruction "with a lower trigger guarantee" — gaps §4 "Agent-independence principle", specification §10.4.
- Why proactivity is needed: "The agent doesn't know what it doesn't remember." A reminder works "at the moment of action," not at the beginning — specification §10.1, gaps §5.
- Key moments: session start, every request, before acting on a file or command, after an error — specification §10.1.
- Anti-goal: a hook over 300 ms per event or noise in the context is a failure — specification §2.3.

**Order by moment.** Budgets are taken from specification §10.3 (L1062+) and apply to hooks.

| Moment | What must happen, in order | Status | Source |
|---|---|---|---|
| Start (`startup`) | 1) `POST /sessions` (id, agent, solution). 2) On interruption of the previous session, a catch-up snapshot **before** `/recall`. 3) Sending the queue of changed files `/files/changed` **before** `GET /file-refs`. 4) `/recall(session_start)` with `agent_block_version`. 5) `GET /triggers` with `If-None-Match`. 6) Background `zam code sync`. 7) Session binding file for MCP. Three requests run in parallel within a single 300 ms budget | [released], except 2 and 7 | Specification §10.3, §10.7, M6 §7.1, §8a |
| Digest contents | Notifications (deprecated block, access requests), `### Задачи` (up to 5), "Last known state" [plan], `### Ответы человека`, open questions, `### Идеи` (first run only), Rules L1, glossary, verified commands, code map line, pitfalls, revisit, changelog, environment | [released] | Specification §7.8–7.10, §10.3 (L1126), §10.7. M6 §8 |
| User request | Send the file queue. `/recall(prompt)`: 0–3 insights or Rules when the score is ≥ 0.6, up to 2 terms, up to 1 idea. If empty — stay silent | [released] | Specification §7.7, §10.3, §10.7 |
| Before a task | `memory_search` → `[cache]` or cards → `memory_read` in a batch → `memory_cache_put`. Before research, search with `insight_kinds=[experiment,failure]` | [released] | Guide "Search" (pp. 12–21). Specification §9.3, §7.5 |
| Taking a task | `claim` before starting work, then `status` with `next_step` "after each notable step" | [released] | Guide "Tasks" (pp. 48–57) |
| Unfamiliar code | Start with `memory_code map`. Before an edit with unclear consequences, use `impact`. Do not read entire files just for orientation | [released] | Guide "Code map" (pp. 104–115) |
| Before `Write/Edit/Bash` | **Without network**: `file_glob`, `command_regex`, file knowledge from cache. One entry — one display per session | [released] | Specification §10.3, §10.7 |
| After a successful tool call | Without network: event journal, file knowledge on read, hash into the changed-files queue | [released] | Specification §10.7 |
| After an error | Local `error_regex`, then `/recall(post_tool)`. The hint repeats on **every** error. The same `err_fp` a third time — a hint to check memory | [released] | Specification §10.3, §10.7. Guide p. 136 |
| After the fix | Write `gotcha`/`failure` with `error_regex`. Without this, a reminder will arrive at `Stop` | [released] | Specification §10.7, guide "Write" |
| Run subagent | Parent: `memory_recall {event: "brief", task}`, embed the package into the task and add the line "call brief first" | [released] | Guide p. 123, specification §10.7 |
| Stop (`Stop`) | One `decision: block` per session, only if there were edits and `memory_writes == 0`, or there is a captured task with edits ("update next_step"), or an error → fix pair without insight. Queue submission, background sync, [plan] snapshot. M6 adds a `checkpoint_impact` that is disabled by default | [released] | Specification §10.3, §7.8, §10.7, M6 §8a, §12 |
| Before compaction | `POST /sessions {new_epoch: true}` [branch], queue submission, snapshot of requests, files and commands [plan]. No reminder | See labels | M6 §7.2, §8a, install "Known limitations" |
| After compaction, `resume` | `/recall` with `source: compact\|resume` or `event: recovery`. New era of `seen`. Package up to 2000 tokens: tasks, human answers without display filtering, solutions from the last 7 days, session journal summary, then digest. Continue with `next_step`. Displayed `pre-tool` is reset at `compact\|clear` | [released] | Specification §10.7, §10.3, guide pp. 117–122 |
| End of session | `PATCH /sessions/{id} {ended: true}` and snapshot | [plan] | M6 §8a |
| Handoff | `next_step` and `release` on the task, ask the human if needed. The next session sees the task in the digest, backup is the [plan] snapshot | [released] / see §5 | Guide pp. 48–57, M6 §8a |

**Logic that lives in the client, not on the server.** This is important for the native client.
- Caches `triggers.json`, `file-refs.json`, `shown-<session>.json`. Journal `events-<session>.jsonl`. Queue `changed-<session>.jsonl`. Local token accounting `tokens-<session>.jsonl` — specification §10.3, §10.7, §10.8.
- `err_fp` (blake3 of the normalized error), detector of error → fix pairs and loops — specification §10.7.
- The code map extractor (tree-sitter) runs **only in the `zam` client**. It computes the symbols and `body_hash` — specification §7.12, §10.7.
- The snapshot is parsed in the `zam` adapters. The server knows only the neutral format — M6 §8a.
- Hook triggering is reproducible from outside: "hooks are a `zam hook <событие>` binary: event JSON on stdin, stdout as `additionalContext`". This is how eval works — M6 §3.1.

### Inferences
- zero-agent has three paths: (a) call `zam hook …` as a subprocess, feeding it JSON in the Claude Code format. (b) rewrite the client logic. (c) mixed: native REST for the server, `zam code sync` and `zam refs check` as subprocesses. Path (c) looks the cheapest: the `body_hash` and `err_fp` alignment with `zam` would not have to be maintained by hand. The decision belongs to the specification author.
- The order "file queue → file-refs → recall" matters: otherwise the index arrives without fresh staleness data. In the native startup this should be fixed as an invariant.
- `next_step` is the main handoff artifact. Automatic `next_step` updates by the harness at each completed plan step would deliver what a hook only reminds you to do.

### Gaps
- The full section order of the digest is assembled from several places in the specification: line L1090, where it is described, was truncated when read. Cross-check against `arrange()` in `api/recall.rs` (`01-zeroaimemory-contract.md` zone).

## 2. Rules of good use: what to write, where and when to look

### Takeaway
Writes are always explicit and are performed by the agent. The server contains no LLM. Each type of knowledge has its own journal with its own permissions. The main rules: search before working, write immediately after a conclusion, replace rather than delete, and distinguish the user's words from the agent's conclusions.

### Cited Findings

**Write or search.**
- Automatic memory extraction from dialogs is not a v1 goal. Writes are always explicit, through tools — specification §2.2. An LLM observer was deliberately rejected as a noise source — review §5.
- The server searches and stores, the agent makes the summary (G9) — specification §2.1, §9.5.
- Search runs in four steps, each next one only if the previous one was insufficient: cache (~100–400 tokens), cards (~30–50 tokens each), targeted read, saving a summary of up to 600 tokens — specification §9.3.
- Before a new search on the same topic, check the cache first — specification §9.3.
- `sources` of the summary — only what it is actually based on. Invalidation is automatic — guide p. 19. The cache works across sessions and is shared per solution. A third-party summary is marked with its author — specification §9.3, §9.4, §21 item 6.
- A semantic cache hit means cosine ≥ 0.92 — specification §9.4.

**Map of write types.**

| What happened | Where | Rule | Source |
|---|---|---|---|
| Trap, failure | `insight` `gotcha`/`failure` with triggers | Triggers provide proactive display. Without them, an entry is found only by search. | Specification §7.5, §14.2 |
| Experiment | `insight` `experiment` with `result`, `revisit_if` | Checked before investigation. | Specification §7.5. |
| Project change | `changelog` (feat, fix, refactor…) | Only appended to. These are not note revisions. | Specification §7.3. |
| Decision | `insight` `decision` with `data.decision` (ADR). | `decided_by: human\|agent`, `revisit_if` | Guide, pages 90–93. |
| Rejected approach | `insight` `decision` or `failure`. | "Context compression loses these details first." [Plan: the rule will go into the guide.] | M6 §13 |
| Knowledge not about the project. | `scope: global` → Knowledge | CRLF scenario. | Specification §1.1, §7.1. |
| Project concept. | `term` | Write the canonical name. An alias gives `warnings`. | Specification §7.7. |
| Work | `task` | `claim`, `status`, `next_step`. In search, only via explicit `kinds: [task]`. | Specification §7.8. |
| Ask the user | `question` | Accumulate, do not trigger. A duplicate returns 409 with the response in `candidates`. | Specification §7.9. |
| A person's reply in the chat. | `answer` with `by: human` and `channel: chat` | Gives `decision` with `axiom`. `by: agent` is `hypothesis`. Do not attribute your own choice to the person. | Guide, pages 62–66. |
| The person's intent. | `idea` `origin: human` | Only on dictation | §2 "Ideas" below. |
| An original thought for the future. | `idea` `origin: agent` | Not proposed until the person accepts it | Specification §7.13 |
| Summary for the human | `report` | The agent does not read reports. Conclusions for itself go separately into `insight` | Specification §7.11. Guide p. 46 |
| Verified command | Note with `verified_at`, `verified_at_commit` | The digest shows up to 3 | Specification §7.10 |
| Host, stand, secret | Vault | Do not copy into notes | Guide pp. 127–131 |
| Outdated | `supersede` or `retract` with a reason | Do not delete or silently edit | Specification §7.5. |

**Entry lifecycle and trust.**
- `status` (`active`, `revisit`, `superseded`, `retracted`) is the lifecycle. `certainty` is the trust level. These are different fields — specification §3, §7.5.
- `hypothesis` is the agent's default. `theorem` requires `evidence {checked, method, result}`. A change of `certainty` by the agent requires `reason` — specification §7.5.
- `axiom` only on the user's direct instruction. The server does **not check** this. The "on the agent's conscience" rule — specification §7.5. Install "Known limitations".
- If you disagree with an axiom, write `hypothesis` or `theorem` with a `contradicts` link and tell the user — guide pp. 92–94.
- Deduplication on write: cosine ≥ 0.90 or the same normalized title returns 409 with candidates. Options: append, replace, `force` — specification §7.5.
- 409 and 428 mean "reread and retry" — guide "Write". Specification §11.3.
- Assign `l0` to every note — guide p. 25.
- Usefulness score: `feedback useful|useless`. Noisy entries are visible in WebUI — specification §10.5.

**Working and long-term memory.**
- Memory "stores knowledge, but not 'where I left off'" — that is why M4.5 appeared — gaps §2.1. Tasks, questions, and the session journal hold work state. Insights and notes hold knowledge.
- The session journal holds metadata only, no text — specification §10.7. Exception M6 — a snapshot on the server — M6 §8a [planned].
- Journals are tied to a solution, not to a session. The session is an attribute of the entry — specification §7.2.

**Ideas.**
- An idea is something a person wants but has not started: no plan, `next_step`, and capture — specification §7.13.
- The agent offers **one** idea via `propose`. The server asks the question "start / postpone / decline." "Do not start without an answer of 'start'" — guide pp. 75–77.
- `accept` creates `task` with a `derived_from` link in a single transaction. Task `done` closes the idea — specification §7.8.
- A token does not rewrite a person's idea: only `append` — specification §7.13.
- The `### Идеи` section — up to 3, first start only, decision only. General ideas in Knowledge — when linked to a task `in_progress` of a session or on request — specification §10.3, ideas §6. One idea — one display per session, and this persists across new epochs — M6 §7.2.

**Documents.**
- Upload: `zam attach <путь-заметки> <файл>` or `POST /blobs`. An attachment is linked to a note. Limit 200 MB — specification §6.5, §12, §13.2.
- Extraction is asynchronous. An attachment has `extract_state` — specification §13.2.
- Reading: `a:` fragment, `b:` by sha256, `d:` attachment, `locator` (`page:12`, `slide:3`, `sheet:…`, `para:40`), without `locator` — table of contents — specification §9.3.
- Search with `filters.kinds = ["attachment"]` when a specific document is needed: recall@5 0.73 in general results versus 0.98 among attachments — install "Known limitations."
- No OCR. DOC, PPT, XLSB are not parsed — install.

**Code map.**
- Deterministic character index. Characters do not enter memory search, hints, or cache — specification §7.12.
- Knowledge binding: `refs.files` to a file or `путь#Тип::метод`. A symbolic link becomes stale only when the character body changes — guide p. 112.
- Stale: verified — `zam refs verify`, incorrect — `supersede` — guide p. 100.
- Code bodies do not leave the server. Signatures are sent and can be disabled via `code.send_signatures` — guide p. 115.
- One map per solution. "Last snapshot wins" on a per-file basis — specification §7.12.
- **Weak ranking:** the criterion of ≥ 6/10 key types in the center is not met, actual 1/10 — README (M5.6), journal 2026-11-03. Fix is planned — M6 §12a [plan].

### Inferences
- All rules except structural checks (`evidence`, `reason`, `by` is mandatory) rely on model discipline. The harness sees the user's actual actions, so it can set or verify `by: human` and the permission for `axiom` on its own. This is a direct reinforcement compared to the instruction block.
- Hints for a query are taken only from insight and Rules: Knowledge notes and solutions are not included in them (specification §10.3, L1091). Knowledge that should surface on its own must be formatted as an insight with a trigger.

### Gaps
- `guide.ru.md` has no section on attachments. The agent's behavior with documents is derived from the specification and install.
- `pattern` exists in the `kind` schema for insight (specification §7.5, L525) but is not mentioned in the guide. The authors' intent for this type is not described.

## 3. Token-saving model (M6)

### Takeaway
Owner's principle: **quality matters more than tokens**. The −30 % target on the first call will most likely not be met, and that is acceptable: the estimate is −9…−19 %, up to −35…45 % with an explicit `focus`. Most of the M6 benefit comes on its own, but `focus`, an explicit session and adherence to the four steps depend on the agent.

### Cited Findings

**Principle and target.**
- "Quality matters more than tokens." If 30 % is not reached, output is not truncated — the fact is recorded instead. M6 §0.
- The agent-view baseline is ≈ 3000 tokens per scenario: `brief` ≈ 1083, `read` ≈ 1878, `cache put` ≈ 52. The historical 3725 included a REST echo that the agent does not see — R-M6 §5, M6 §3.3.
- Expectation: R ≈ 0.81–0.91. With the recommended `focus`, the estimate is up to −35…45 % (an estimate, not a measurement) — R-M6 §5.
- M4 measurement: the protocol on the first call costs more than the naive path, 120.6 %. Reading all of L2 is expensive, not the search — review §4.

**What changes in output.**

| Mechanism | Summary | Status | Source |
|---|---|---|---|
| Cards v2 | Full id, `[.82] r7 · th · дата · 340t` tail. Relative age removed from Markdown, `age_days` remains in JSON | [branch] | M6 §4.1 |
| Honest budget | The entire line is counted, response ≤ `budget_tokens`. The first card is always returned | [branch] | M6 §4.2 |
| `brief_min_rel` | Cutoff by share of the best score, the value will be determined by the grid | Key exists, selection [plan] | M6 §4.2, §3.5 |
| Date | `yyyy-MM-dd HH:mm:ss` UTC in text, RFC 3339 in JSON | [branch] | M6 §4.4 |
| `POST /cache` without echo | `echo: true` returns the previous form | [branch] | M6 §5 |
| `seen` epochs | Grow with `compact\|resume\|clear`, `recovery`, `PreCompact` and an explicit `new_epoch`. Previous marks are not counted as issued. Exception — ideas | [branch] | M6 §7.2 |
| "Already issued" | A repeated read returns the **full text** with a marker (~11 tokens). No abbreviation: the owner's solution | [branch] | M6 §7.3, §15 item 7 |
| MCP card `(выдавалось)` | The fragment remains: this is subagent protection on a shared connection. Hiding applies only to `skip_seen: true` | [branch] | M6 §7.1 |
| The digest source is in the same response | Without a fragment, `(выдавалось, в выжимке)`, when the digest is active and the target and revision match exactly | uncommitted, 2026-11-06 | M6 §7.1 |
| `focus` | Only explicitly: `memory_read {items: [{id, focus}]}`. Table of contents, best sheets, `[пропущено…]` | [plan, 7b] | M6 §6 |
| Rules reserve | Rules beyond `digest_tokens` are not displaced, L1 ≤ 200 | [plan, 8a] | M6 §8 |
| Digest indexes | `c:<id> «заголовок» · Nt` | [plan, 8a] | M6 §8 |
| Determinism | Two runs on an unchanged base on the same UTC day produce a byte-for-byte identical text | [plan, 8a] | M6 §8 |
| Accounting | `search`, `read`, `mcp` events in `session_tokens`. `unattributed` for implicit sessions | part [branch], report [plan, 8b] | M6 §7.1, §8 |

**What the agent must do.**
- Maintain an **explicit session**: in an implicit session there are no marks or timestamps, accounting goes to `unattributed` — M6 §7.1.
- Call `focus` when the model is expensive, the write is long (`~T` > about 600), and only one fact is needed. Otherwise use L2 — M6 §6.
- Read in batches, do not re-read, check `~N tok` — specification §9.3.
- Read changes through `since_rev` rather than in full — specification §9.3.
- Preserve the digest: a repeat via cache costs 100–400 tokens — specification §9.3.
- Keep the budget explicit: `budget_tokens` applies to search, reading, and the code map.

**How it is measured.**
- **What counts:** the text the agent actually received, tokenizer bge-m3. Completeness is measured by nuggets, verbatim fragments from the source — M6 §2, §3.2.
- **TC-1:** ≥ 45 scenarios (a set of 48) via MCP against B4. **TC-2:** ≥ 12 hook and MCP sessions against B5.6 — M6 §3.1; `eval/README.md`.
- **Simulated agent:** no LLM, an oracle for source selection, reading to the end via truncation markers — M6 §3.4.
- **Statistics:** `R = Σ M6 / Σ база`, paired bootstrap 10 000. Non-inferiority of Δ completeness ≥ −0.02, net losses `L ≤ 1`. Dev ⅔ and holdout ⅓ split by hash of id. The selection rule is recorded before the run — M6 §3.5.
- **Acceptance:** an upper bound of R < 1.00 is mandatory, R ≤ 0.70 is the target. Mandatory digest lines — 1.0 — M6 §17 items 1–2.
- **Live A/B:** `cargo xtask ab` reads the `usage` fields of Claude Code transcripts. Arms: memory/off, map/nomap, impact. The owner runs ≥ 10 tasks × 2 × 2 after finalization. It does not block acceptance [plan, 12] — M6 §12, §15 item 17.
- **Control group:** `hooks.holdout` (0…0.5, default 0): "silent" sessions with an empty `/recall`. A subagent inherits the label [plan, 12] — M6 §12.
- **Hints:** `hint_recall`, `hint_precision`, `silence_rate` on `hints.toml` ≥ 120 cases — M6 §9.
- The final defaults will be chosen by grids: `search.budget_tokens` {400, 600, 800}, `recall.digest_tokens` {800, 1000, 1500}, `recall.recovery_tokens` {1200, 1500, 2000}, `recall.brief_tokens` {500, 800}. Calibration on a real task happens after M7 — M6 §3.5, §8, §0.

**Provider cache.**
- The block and the MCP descriptions sit in the stable prefix. The digest is the first message after it. Every token issued stays in the history until compaction. "The main lever is the size of each issuance, not the order" — R-M6 §2.5.

### Inferences
- The numeric defaults of M6 must not be hard-coded into the zero-agent specification. They are determined on the holdout. Take them from the server configuration or pass your own `budget_tokens`.
- Zero-agent itself knows the model price and the actual `usage` per turn, so it can automate the `focus` rule and measure savings more honestly than a bge-m3 estimate. But `xtask ab` only understands Claude Code transcripts. To take part in the same A/B, it needs compatible output or its own report.
- Put the deterministic digest where it does not break the cacheable prefix. The authors themselves consider the gain small (R-M6 §2.5: the TTL is shorter than the interval between sessions).

### Gaps
- There are no actual R values or final M6 defaults yet. Acceptance has not been performed.

## 4. Multi-agent model: identity, projects, shared and personal memory, conflicts, trust

### Takeaway
The unit of identity is a **user with a token**, not an agent. Agents differ only by attribution: session, machine, agent type. Conflicts are resolved with optimistic locks and explicit links, not with automation.

### Cited Findings

**Identity.**
- A person is a WebUI session. Any token is an agent (`author_kind = agent`). There are no tokens with person rights — specification §11.4.
- A token opens the entire memory of the user except Human, including the Vault, and the approved shared solutions — specification §11.4.
- A token has a `rw` or `ro` mode. The effective right is the intersection of the token mode and the participant mode — specification §11.6.
- Attribution: `X-Zam-Session`, `X-Zam-Machine`, `X-Zam-Area`. A revision stores `user_id`, the token, the session, the machine — specification §11.3, §11.6, G6.
- Subagent session: `<session>:<agent_id>`, `parent_id`, `agent_type` — specification §6.3; M4.5 §9.4.

**Project.**
- A solution is identified by a GUID `agent_solution_id` in `.zeroaimemory/solution.toml`. The file is committed. All clones with the GUID share memory — specification §11.1.
- The subdirectory declares the `.zeroaimemory/area.toml` scope. Search runs across the entire solution with scope boosting. `scope.area` restricts strictly — Specification §11.2.
- The first registrant becomes the owner. A foreign GUID creates an access request, response 202 `pending`, entry 403 — Specification §11.1, §11.6.

**Shared and personal.**

| Space | Agent | Index | For a shared solution participant |
|---|---|---|---|
| Rules | reads. Writes — only `rules.agent_write` (disabled) | yes | not visible |
| Human | **no access** | FTS only for WebUI | not visible |
| Knowledge | reads and writes | yes | not visible, only own entries are injected |
| Solution | reads and writes | yes | visible, `rw` or `ro` |
| Vault | personal, disclosure in audit | not in vectors | each participant has their own, bound to GUID |

Source: Specification §7.1, §11.6.

- The shared solution digest cache is shared. Participant sessions and `session_seen` are stored in their own database, `usage` — in the owner's database — Specification §11.6.
- Access revocation takes effect from the next request. The role is read on every request — Specification §11.6.
- No links between databases are made. There is no shared Vault — Specification §11.6.

**Conflicts.**
- Notes: `If-Match`, on conflict 409 with a diff. `PATCH` by sections passes if the section has not changed since `base_rev` — Specification §11.3.
- Journals: `If-Match` is required for `PATCH`, `DELETE` (otherwise 428). New entries are only appended and do not conflict — Specification §11.3.
- Writes are idempotent with `Idempotency-Key` — Specification §11.3.
- Semantic conflicts: `decision_near_axiom` (cosine ≥ 0.80), `contradicts`, `term-conflict`, `possible-duplicate` — Specification §7.5, §7.7, §7.9.
- `contradicts` affects ordering: a write must not rank above an active more reliable one — specification §8.5.

**Trust.**
- `axiom > theorem > hypothesis` provides a boost, `filters.certainty` and `decided_by` filter — specification §7.5.
- Axioms from a foreign archive are downgraded to `theorem` on import, `axioms=keep` — by explicit designation [plan] — M6 §15.

### Inferences
- If zero-agent needs a separate agent "passport" (role, version, model), the server will not provide one: all agents are equal for a single user. Distinguishing them requires the session, `agent_type`, the `agent` field at `claim`, and possibly separate tokens for the same user.
- A swarm of different roles on a single token has access to the entire Vault. There are no scoped tokens in the documentation, so Vault restriction is a harness concern (for example, a `memory_vault` prohibition in the role profile).

### Gaps
- The documentation contains no threat model for "malicious memory write": how to treat text from memory as data rather than as instructions. There is only advice to write hints as facts (events §1). This remains up to the agent.

## 5. Handing off work between sessions and agents (baton, snapshot)

### Takeaway
The primary mechanism is state maintained during the course of work (`task`, `next_step`, `claim`). The session snapshot from M6 is merely a fallback in case of sudden death. A native agent barely needs this fallback in its original form: it can write state itself before dying.

### Cited Findings
- Conclusion of the baton analysis: almost everything already exists in a stricter form, "state is maintained during the course of work, not reconstructed after the fact." The new part is the agent's session journal as a free source of facts — baton §2.
- Why a snapshot: when the limit is reached or the window is closed, `next_step` may not have been updated — M6 §8a.
- What is captured (allowlist): compression summary, human requests, changed files, commands. Not captured: agent responses, tool output, files, project rules, `isSidechain` subagent entries — M6 §8a.
- Storage: on the server, `session_snapshots` table, ≤ 16 KiB, 14 days, enabled by default, with secret masking — M6 §8a, §15.
- Access: only the session owner can see the snapshot; a participant in a shared solution gets 404 — M6 §8a. This means snapshot transfer is possible only between sessions of the same user.
- Display: "Last known state," up to 400 tokens. In `recovery` without a summary. The `startup/clear` digest pulls a snapshot from another session up to 2 days old — M6 §8a.
- The snapshot is not shown if the session is alive (`last_seen_at` younger than 10 min, no `ended_at`) or if work was continued by another session — M6 §8a.
- The snapshot does not contain `brief` for a subagent — M6 §8a.
- Not adopted from baton: public paste services, file overwriting, background update checks, copying project rules — M6 §2.
- `zam session snapshot --transcript <file>` — for agents without hooks [plan] — M6 §8a.

### Inferences
- A native agent has no need to parse its own journal: it can immediately assemble a neutral snapshot and send `PUT /sessions/{id}/snapshot`, and update `next_step` based on the actual remaining token count before approaching the limit. The body format and the explicit session requirement — M6 §8a.
- Transfer between different users goes only through shared solution entities: `task`, `decision`, `changelog`.

### Gaps
- The format of the compression summary and requests for a "foreign" agent is not described: the core is neutral, but the fields are defined only by the Claude and Codex analysis.

## 6. Swarm: many subagents on one memory (additional customer question)

### Takeaway
The words "swarm," "bus," "broker," pub/sub, webhook and similar terms never appear in the documentation (checked with a word-boundary regular expression across `docs/specs`, `docs/research`, journal, README, install, guide, `eval/README.md`. The single match is the name of the `TeammateIdle` event in the Claude Code event list, events §1). The authors' model is **one main agent with occasional subagents**, not a swarm. The basic primitives exist (task claiming, revisions, `brief` package), but there is no push, message addressing, or stated writer limit.

### Cited Findings

**What exists for subagents.**
- Reason: subagents start with an empty context and did not receive a digest; everything was relayed manually — gaps §5.
- `brief`: L0 rules, `axiom`/`theorem` decisions, terms, pitfalls, files, `### Код`, budget up to 800 tokens, repeats are not filtered out, "a subagent has its own context" — specification §10.7. Without `task` — a mini-digest with the parent's tasks — specification §10.7.
- `brief` does not contain ideas or a snapshot — M6 §8, §8a.

**Subagent identity: a known weak point.**
- "Subagent MCP calls arrive with the parent's session: the agent does not tell the MCP server who is calling." Accounting goes to the parent's session, "this is an acceptable inaccuracy" — M6 §7.1.
- Subagent writes via MCP go to an implicit session; attribution "is not guaranteed and is not required at this stage" — M4.5 §9.4, §14.
- "The package for a subagent is selected by subagent type — when subagents of the same type are launched in parallel, it may end up going to a neighbor in the same session" — install "Known limitations"; mechanics — M4.5 §9.4.
- Parallel agents on the same repository are distinguished by the pid of the binding file — M6 §7.1.

**Coordination.**
- Lock: 409 `task-claimed` with `claimed_by`, TTL 1–1440 min, default 120; an expired lock can be removed by anyone; a live lock belonging to another — only by a human; "The lock is advisory, it does not prohibit editing" — specification §7.8; guide p. 53.
- The purpose of the lock is so that a second agent sees that work is already in progress and does not duplicate it — gaps §5 item 4.
- The lock does not create a revision and does not require `If-Match` — specification §7.8. Atomicity guarantee when two `claim` race is not explicitly described in the documents; a single writer actor implies it (verify in code).
- `claimed_by` status contains `{session, agent, until}` — specification §7.8.
- Working copy isolation is not a memory feature: "parallel agents in one working copy interfere with each other (shared git), I separated them sequentially by hand" — gaps §5.
- The code map is one per solution: parallel branches overwrite each other file by file, the header shows the share of other snapshots — specification §7.12.

**Position on the bus and queues.**
- There are no messages between agents: regular expressions "message queue", "between agents", "A2A" yield no meaningful matches. Everything goes only through polling (pull) and shared entries.
- Hints arrive at the moment of a request, digest, or hook. "There are no background tasks" is stated about ideas — install "Known limitations".
- Staleness that arises within a session is seen by the hook only at the next `session-start` — specification §10.7. Search and `/read` mark it immediately — install.
- A human's response arrives as a digest section, that is, at the next start or recovery — specification §7.9.
- Client offline queue — v2 — specification §2.2, §19.

**Limits of parallel writers.**
- There is **no** numerical limit on the number of simultaneous agents or writers in the documents.
- One writer actor per SQLite file. `journal_mode=WAL`. `busy_timeout` 5 s, writer 30 s — specification §5.2, §6.3 (L461).
- There is one database per user, so all agents of a single user contend for a single writer (derived from specification §6.1, §6.3).
- For a shared solution, writes go to the owner's database — specification §11.6.
- Large bodies: 2 permissions `BIG_BODY_PERMITS` on `entries` and `/mcp`. If not received within 500 ms, return 503 `busy`, `Retry-After: 2` — specification §7.11.
- Scale: up to 20 users, 1 million chunks, 50 GB of attachments — specification §17.
- Rate limiting is described only for WebUI sign-in and invalid tokens (specification §11.5). I found no limits for writes or token-based search. Vault disclosure is intentionally unlimited (specification §16.1, L1661).
- Indexing yields to query embedding, with 2 threads reserved on CPU — specification §8.1 (L748). Indexing runs at 690–770 tokens/s on CPU — specification §17.
- Hooks stay silent when the budget is exceeded. On an HDD under load this is expected behavior — see "Known limitations" in install. Parallel load has already broken timing tests and `hooks::prompt_flushes_changed_queue` — journal M4.5, M5.6, M5.7.
- Cost risk: "injection into subagents multiplies spend by their number" — review §5.

### Inferences
- For a swarm, zero-agent can use `task` + `claim` with result 409 as a work queue: create tasks, each subagent picks a free one, extends `ttl_min`, writes `next_step`, and performs `release`. This is a workaround, not a scenario declared by the authors, and there are no load guarantees. The harness builds the bus and event delivery itself and uses memory as a fact store.
- A native swarm eliminates three weak points: each subagent gets its own HTTP connection and its own `X-Zam-Session` with `parent_id`. The assignment is passed directly in `brief`, without guessing by type. `skip_seen` can be applied deliberately, because the harness knows what is in the subagent's context.
- To avoid contending for a single writer, batch the swarm's writes and avoid frequent small updates. Without a load measurement this is a hypothesis. The zero-agent specification should include its own test for the target number of writers.
- Digests are shared across solutions, so the swarm saves: the first subagent pays for the read, and subsequent ones get `[cache]`. For this, each must call `memory_cache_put`.

### Gaps
- There is no data on write throughput or behavior under dozens of parallel clients.
- Scoped tokens and the "agent" entity are neither described nor promised.

## 7. Shared cross-project scripts and utilities section (additional customer question)

### Takeaway
Such a section **does not exist and is not planned**. A search for "shared scripts", "script library", "utility", `shebang` across the documents returned 0 matches, `runbook` returned one (gaps §2.6, about commands, not scripts). There is no contract, language version, or concept of "rewriting outdated" scripts in the model. However, a similar mechanism can be assembled on the zero-agent side from existing parts.

### Cited Findings

**Closest existing parts.**
- **Verified commands** — notes with `verified_at`, `verified_at_commit`. A "Commands" folder stub is intentionally not created. The digest shows up to 3 notes **only from the solution space**, not from Knowledge — specification §7.10. Owner decision 2026-10-28.
- **Knowledge** — "the user's global knowledge, shared across all projects: insights with `scope=global`, techniques, environment specifics" — specification §7.1.
- Knowledge is not visible to participants of shared solutions — specification §7.1.
- **Attachments** to a note: files up to 200 MB, addressed by sha256, `_attachments/…` — specification §6.5.
- **Staleness:** `refs` links track files only for a known solution. Knowledge has no `X-Zam-Solution` — "the link is reference-only, staleness is not tracked" — specification §7.10.
- A **code map** exists only for solutions. Knowledge — 422 — specification §7.12.
- **Age:** `age_days` is counted from `max(updated_at, verified_at)` — specification §7.10.
- **Supersession:** `supersede` and `retract` exist for journals, while notes have revisions. `revisit` means "revisit when new ideas emerge" — specification §7.5.
- **Triggers:** `file_glob`, `command_regex`, `error_regex`, `keyword`. Only insight has them — specification §7.5.
- **Query hints** are drawn only from insight and Rules. Knowledge notes are not included — specification §10.3 (L1091).
- **Export** by path prefix `paths=`, zip import [planned] — M6 §12b.5.
- Proximity candidate: insight type `pattern` in the schema (specification §7.5), without a described intent.
- The OpenViking analogue has a `skills` section, but the ZeroAIMemory authors did not adopt the idea — `docs/research/2026-10-17-01-analogs-agent-memory.md`.

### Inferences
Possible schema on the zero-agent side (proposal only, not present in memory):
- Script: a `knowledge:/scripts/<name>.md` note with a body or attachment.
- Contract: note sections (input, output, side effects, language version) plus `verified_at`, `certainty: theorem` with `evidence`.
- Proactivity: paired insight `pattern`, `scope: global`, with a `keyword` or `file_glob` trigger and a link to the note, because the note itself will not appear in hints.
- Detection: `memory_search` with a path filter or tag.
- Deprecation: the harness checks `age_days` and the runtime version itself. On mismatch, it sets `revisit` and creates a `task` for rewriting. A new version becomes the `supersede` of the paired insight.
- It is more logical to ask the authors for hints from Knowledge and for a `verified_at` digest from Knowledge. Both limitations appear configurable, but require memory changes.

### Gaps
- Whether arbitrary frontmatter fields of a note are preserved is not fully described. Verify in the contract.
- Whether `.py` or `.ps1` type attachments are indexed as text needs to be checked against the M5 format list (text is mentioned in specification §19, extensions were not cross-checked).

## 8. Promised future, contract changes, what remains with the agent

### Takeaway
The nearest contract change is M6 `0.0.11`: stdio connection for sessions, epochs, snapshot, `focus`, v7 block. M7 and v2 follow M6. Some memory responsibilities will never be closed: LLM, push, execution, git.

### Cited Findings

**M6 contract changes.**
- MCP binding to a session. `.mcp.json` Claude Code becomes a stdio `zam mcp` because HTTP sessions do not have one. The old HTTP fragment still works, but implicitly [branch] — M6 §7.1, §13.
- New `PUT|GET /sessions/{id}/snapshot`, `GET /sessions/unattributed`, `new_epoch` fields, `holdout` [snapshot and `holdout` — planned] — M6 §7, §8a, §12.
- `zam-server backup|restore`, `zam export|import`, `GET|POST /spaces/{space}/export|import` [planned] — M6 §12b, §13.
- `SessionEnd`, `PostCompact` hooks [planned] — M6 §13.
- `0025` migration, rollback via `bak-v24` [branch] — M6 §13.
- Hint strings: `… [вид·cert] i:<id>` [branch] — M6 §4.3.
- Block v7 ≤ 500 tokens, composition rule: "the block contains only what is needed in every session" [plan] — M6 §13.
- MCP descriptions are at the 300-character limit, so explanations go into `description` of schema fields. The count differs: M6 §13 — `memory_log` 293/300, specification §13.1 (M5.7) — 299/300.
- `POST /sessions` on the old server — `deny_unknown_fields`. Send new fields as a separate request and tolerate 400 — M6 §13. The server version is discovered by eval through `GET /health` — M6 §3.3.

**Outdated.**
- MCP over HTTP without a session for accounting — M6 §13.
- `(seen)` as fragment hiding in MCP — M6 §7.1.
- Relative age in Markdown — M6 §4.1.
- `human` tokens are deprecated — specification §11.4. The `id` key is read for compatibility — specification §11.1.

**Known unstable areas.**
- Agent journal formats are undocumented and change — baton §4. M6 §8a.
- Codex: `SubagentStart` recipient, MCP in `PostToolUse`, process chain, and `transcript_path` are unconfirmed on a live agent — specification §10.4. M6-log: "Clarify with the owner."
- `PreCompact` on auto-compaction in Claude Code may not trigger — events §1. M6 §8a.
- Code map ranking (1/10) — README. The symbol id is unstable between synchronizations. The stable address is `путь#qual` — specification §7.12.
- Budget defaults and boosts are not approved — M6 §3.5.
- The Windows service is not verified in SCM. GPU on Linux is not manually verified — install.

**After M6.**

| Stage | What | Source |
|---|---|---|
| M7 | Editing in WebUI, journals, graph, administration, `doctor`, `rollback --to`, blob garbage collector, backup page and import in WebUI, parsing sandbox, Rules candidates, date normalization in FTS, memory hygiene | Specification §19. M6 §2, §15. M6-log "Hand off to M7." Gaps §3 |
| After M7 | Calibration on a large real task. OCR (ask the owner about the engine). Entry timeline, trigrams, and FTS typos for `post_tool`, eval only. Provence-like pruning — candidate | M6 §0, §2; R-M6 §7 |
| v2 | "Confirm agent writes" mode (`proposed`), CLI offline queue, ColBERT, visual PPTX, revision delta | Specification §19, §10.6 |
| Not planned | Cursor, Gemini, Copilot adapters: MCP and the block are enough | Specification §10.4 |

**Explicitly outside memory, that is, on the agent.**
- All generation and summarization: there is no LLM on the server — specification §2.2.
- Deciding what to write: no auto-extraction — specification §2.2.
- Real-time collaborative editing (CRDT) — specification §2.2.
- TLS, internet, OAuth — external proxy — specification §2.2.
- Client offline mode — specification §2.2.
- OCR, transcription — specification §2.2.
- Git access: "the server does not access git", the client passes commits — specification §7.4.
- Absolute dates in entry text: no normalization, only an instruction rule — gaps §2.10.
- Tool output compression, output substitution, read prohibition: deliberately not adopted — review §5.
- Deadline estimation by `duration_min` — protocol rule — specification §7.8.
- Separating parallel working copies — gaps §5.

### Inferences
- The zero-agent specifications should target the M6 contract and keep a compatibility mode with `0.0.10` until M6 is released: `snapshot` and `focus` do not yet exist in working code.
- `GET /health` is enough for the server version. Capability detection is better off not being built on the stage number.

### Gaps
- The release dates for M6 and M7 are not specified.

## 9. Gaps the authors found themselves: what is closed

### Takeaway
Almost all critical items from the agent analysis (gaps) are closed. Still open are hygiene, Rules candidates, subagent entry attribution, and staleness within a session.

### Cited Findings

| Gaps item | Status | Where it is closed or why it is open |
|---|---|---|
| §1 Glossary | Closed | Specification §7.7. |
| §2.1 Handoff | Closed, `task` form instead of `worklog` | Specification §7.8. |
| §2.2 Two-sided questions | Closed | Specification §7.9. |
| §2.3 ADR | Closed | Specification §7.5. |
| §2.4 Files and staleness | closed. Symbols — M5.6 | Specification §7.10 |
| §2.4 Staleness within a session in the hook | **open**: visible from the next run | Specification §10.7 |
| §2.5 Environment | closed, in Vault | Specification §7.6. Guide p. 127 |
| §2.6 Verified commands | closed, without a folder template | Specification §7.10 |
| §2.7 Candidates for Rules | **open**, M7 (was M6) | M6 §15 item 20 |
| §2.8 Hygiene, `zam review` | **open**, M7. Not specified in the specification | gaps §3; M4.5 §14 |
| §2.9 Document import | partial: attachments M5. No project `zam import` with `refs`. Zip import — M6 [plan] | Specification §19. M6 §12b.5 |
| §2.10 Age in output | done in M4.5, Markdown age removed in M6 | Specification §7.10. M6 §4.1 |
| §5 item 1 Recovery | Closed | Specification §10.7 |
| §5 items 2–3 Package, subagents | closed. Entry attribution **open** | Specification §10.7, M4.5 §14 |
| §5 item 4 Capture | Closed, advisory | Specification §7.8. |
| §5 item 5 `since_rev` | Closed | Specification §9.3 |
| §5 item 6 Task duration | Closed | Specification §7.8. |
| Review items 1, 2, 3, 5 | Closed in M4.5 | gaps §4 |
| Review item 4 Outcome-based benefit | M6, testbed [plan] | M6 §12 |
| MCP session | Closed on the branch | M6 §7.1, M6-log task 3 |
| `session_seen` after compact | Closed on the branch | M6 §7.2, M6-log task 7a |
| Session death | [plan] | M6 §8a |

### Inferences
- "Closed" here means the mechanism has been released, not that the agent uses it. A live A/B test has not been run yet (M6 §12, M6-log "Clarify with owner" item 4), so the benefit is confirmed only by simulation and acceptance tests so far.

### Gaps
- There is no live data on the benefit of memory at task completion.

## 10. Deployment and resources affecting the agent

### Takeaway
The server is a separate long-running service on the LAN, shared by all. The agent must work without it. Everything is fail-open, and degraded mode down to FTS is the normal operating mode. There is no offline write.

### Cited Findings
- **Form:** `zam-server` listens on `0.0.0.0:7700`, Qdrant is a child process on `127.0.0.1:6333/6334`. No Docker. Windows service mode and systemd — Specification §4.3, §16.2. README "Requirements".
- One instance per data directory, lock file — install "Ports and data".
- **Platforms:** Windows x64 and Linux x64 (glibc 2.35+). arm64 and macOS are not supported — README.
- **CPU resources:** RSS ≈ 1.4 GiB with bge-m3-int8, model ~0.6 GB. Reranker adds +0.6–0.9 GiB. Qdrant ~340 MiB per 10k notes. `ml.unload_after` is not implemented, the model is always in memory — README, install.
- **GPU:** NVIDIA CUDA only (driver R580+), libraries ~1.9–2.2 GB. Without CUDA it runs on CPU. `ml.device = auto` — README. Specification §8.4.
- **Startup:** normally ~2 s until vectors are ready, target ≤ 5 s. After a hard stop during a write, 5–14 s on GPU and 14–19 s on CPU. Search falls back to FTS during that time. `degraded: true` — Specification §17. Install.
- **Latency (p95, targets):** `recall` with network ≤ 250 ms CPU, ≤ 150 ms GPU. Search ≤ 120/50 ms. Cache hit ≤ 30 ms plus embedding. `zam` cold ≤ 20 ms — Specification §17.
- **Write visibility:** FTS synchronously ≤ 30 ms, vector ≤ 5 s CPU, ≤ 1 s GPU with an empty queue. Anti-goal: "just-written data cannot be found, and the agent does not know why." `pending_count` and `warnings: ["index rebuilding"]` exist — Specification §17, §2.3. Install.
- **Without models** the server starts in FTS-only mode — install, "Models."
- **Server unavailable:** hooks stay silent, exit code 0. Local cache-based trigger hints still work. `checkpoint` without a reminder — Specification §10.3.
- **Network:** HTTP without TLS. External access goes through a proxy — Specification §11.5.
- **Token:** not stored in project files. `~/.zeroaimemory/config.toml` or `ZAM_TOKEN` — Specification §14.1. Install.
- `ZAM_MACHINE` is required for correct machine attribution in MCP — install, "Known limitations."
- Data directory path on Windows ≤ 190 characters — install.
- Qdrant Edge was rejected, but the architecture with an external process remains: `p95` shows a 1.60× gain where ≥ 2× is needed, RSS is 2.16× higher, and there are WAL defects — `docs/adr/0001-qdrant-edge.md`.
- Back up the data directory with the server stopped, up to M6. `master.key` is stored separately — install.

### Inferences
- Zero-agent must not start the memory store itself as part of its session, because it is a shared service. It needs a `/health` check, degradation handling, and a local write queue, since there is no offline CLI queue until v2 (exception — snapshot at M6).
- Account for the delay between a write and vector visibility. Immediately after a write, search only by FTS keywords or read by id.

### Gaps
- SLA and behavior during a server update while the agent is running are described only as a migration and rollback sequence.

## 11. What a native harness can do better than hooks

### Takeaway
Almost all caveats in the documents stem from the fact that the hook lives outside the agent. A native client removes the limits on timing, text insertion point, sub-agent identity, compaction, and accounting. It does not remove server-side limits or the need to maintain `zam` client logic.

### Cited findings and conclusions for zero-agent

| Hook limitation (source) | What a native client can do (conclusion) |
|---|---|
| Hard budgets of 50–300 ms, silence on overrun (Specification §10.3. Install) | Async prefetch, importance-based waiting, retry, distinguishing "empty" from "did not make it in time." Server-side `recall.timeout_ms = 200` remains |
| Text up to 9000 characters, ~2500 tokens for Codex (Specification §10.3) | Own budgets within the API range |
| Inject only as text alongside the result. Write in factual statements, otherwise use prompt injection protection (events §1) | A structured context slot with its own trust level |
| `PreCompact` is unreliable and without injection, `PostCompact` without injection (events §1, §5) | Controlled compaction: synchronously update the task, snapshot, `new_epoch`, then `recovery` in the same step |
| The digest is taken from the journal, the format is undocumented (M6 §8a, baton §4) | A separate digest in a neutral snapshot, without file parsing |
| The session is inferred via pid and the binding file, 12 h (M6 §7.1) | An explicit `X-Zam-Session` in every request |
| A subagent is indistinguishable on the shared MCP. `seen` cannot hide it (M6 §7.1) | A separate connection and session for the subagent, `parent_id`, accounting per each |
| The `brief` package is retrieved by type, a race condition is possible (install, M4.5 §9.4) | The task is passed directly in the call |
| Session death is caught by a safeguard (baton §3) | Know the remaining window and the limit, write `next_step` in advance |
| No exit code in `tool_response` Bash for Claude (contract) | Direct access to the exit code and output, exact error → fix pairs |
| The pair detector looks only at `exe` (specification §10.7) | Semantics of its own step and plan |
| `axiom` and `by: human` are the agent's responsibility (specification §7.5) | Verification against the user's actual progress |
| Prefix stability is out of control (R-M6 §2.5) | Deliberate placement of the digest in the cacheable part |
| Account only for what the memory has issued, estimate by `ApproxCounter` (specification §10.8) | The provider's actual `usage` per turn, memory cost in money |
| Pre-action hints only locally and by masks (spec §10.3) | The same caches plus plan parsing before execution |
| `focus` depends on model discipline (M6 §6) | Automatic policy based on model cost and `~T` |
| Rules degrade toward the end of a session (gaps §5) | Re-injection of Rules and traps at the right moment |
| The Windows path registry does not normalize the server (spec §7.10) | Client obligation: repeat the `zam` rules |

**What nativeness does not remove.**
- Symbols and `body_hash` are counted by the `zam` client (spec §7.12).
- Writes go through a single writer actor (spec §6.3).
- No push.
- Reports with files larger than 16 MiB will not pass through MCP. `zam report` or multipart is required — guide p. 44.

### Gaps
- The authors do not describe anywhere the scenario of "an agent built around memory from the start": the table above is a conclusion drawn from their caveats, not their recommendation.

## 12. Contradictions between documents

### Takeaway
Almost all discrepancies are outdated passages that M6 should carry over into spec v1.24. In case of conflict, trust M6 first, then the spec, then the research.

### Cited Findings

| Topic | Outdated | Newer | What is in effect |
|---|---|---|---|
| Spec version | Task: v1.3 | Spec header: 1.23 dated 2026-11-04 | 1.23 |
| MCP transport | Spec §13.1, guide p. 9: HTTP is primary | M6 §7.1, §13: stdio `zam mcp` for Claude Code | M6, guide — update task 13a |
| Implicit session | Specification §13.1 R13: the latest one is substituted | M6 §7.1: allowed, but without `seen` and without accounting | M6 |
| `(seen)` in the card | Specification §9.3: without a fragment | M6 §7.1: in MCP with a fragment. 2026-11-06 — exception for the digest source | M6, working copy |
| M6 header | "revision 4.6 (2026-11-05)" | The body contains the 2026-11-06 solution | Working copy |
| Metadata, not content | Specification §10.7. Review §5 | M6 §8a: snapshot — an explicit exception | M6 [plan] |
| Backup, export | Specification §16.2, §19. README. Install: M7 | M6 §12b: in M6 | M6 [plan] |
| M6 contents | README: "budgets and format, `promote`". Specification §19 narrowly | M6 §1: much broader. `promote` is already in M4 (specification §19, journal M4) | M6 |
| Criterion −30 % | Specification §19: goal | M6 §0, §17: non-attainment is acceptable | M6 |
| Candidates for Rules | gaps §3, M4.5 §14: M6 | M6 §15 item 20: M7 | M7 |
| Import axioms | Specification §7.5: "as is" | M6 §15: downgrade to `theorem` | M6 [plan] |
| `checkpoint` to `PreCompact` | Specification §10.2–10.3: reminder on both | Specification §10.3, clarification. install: `Stop` only | `Stop` only |
| Session variable | Specification §10.3: `ZAM_SESSION` | M6 §7.1: `ZAM_SESSION_ID` for `zam mcp` | Both: in code, `ZAM_SESSION` reads `zam` commands (`cmd/hook/mod.rs`), `ZAM_SESSION_ID` reads `zam mcp` (`cmd/mcp.rs`) |
| `CLAUDE_CODE_SESSION_ID` | events §1: not confirmed | M6 §7.1: `zam mcp` does not read, `zam` commands read via fallback path | M6 |
| Subagent without `SessionStart` | gaps §5: no digest | events §1: `SubagentStart` with injection | events |
| Idea reference | ideas §3: `d:` | Specification §7.13: `w:` | `w:` |
| Baton §4 | "decision rests with the owner" | Baton header, M6 §15: A | A |

### Inferences
- `guide.ru.md` on the branch already shows the tail of the v2 card, but still describes the HTTP transport: the file is updated in parts by task and does not become a single slice until task 13a.

### Gaps
- Reading coverage: the research on hooks, gaps, baton, ideas, and guide was read in full. The specification — sections 1–3, 7, 9.3, 10, 11, 13.1, 14, 17, 19, 21 and selected portions of the rest. M6 — sections 0–12 and 13–15, 17; §12a, §12b and §16 only selectively. The M5, M5.5, M5.6, M5.7, M4.5 specifications were reviewed via search: their content has already been carried into the specification, so they were read through the specification. `eval/README.md`, ADR, review, R-M6 — selected sections. Plan journals — tail and headings. Solutions from the stage journals (except M6) may contain details not captured here.
