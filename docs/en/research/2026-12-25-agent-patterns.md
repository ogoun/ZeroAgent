# What ZeroAgent and ZeroAIMemory can learn from Orca, T3 Code, Reverse API Engineer and Google DemoLab

25 December 2026 · [Русский](../../research/2026-12-25-agent-patterns.md)

## Changes implemented after the study

- The conversation retains the initial goal, recent exchanges and corrections. Sharing them when switching profiles requires consent. The agent marks shortened history and rechecks access and memory revisions.
- The Operator registry commits the action identifier and queue changes together. Redelivery of that action cannot enqueue another job. A fresh command with identical text is a separate action.
- Node cards separate connectivity from job state. For paged command results and checks, bfg verifies the order of nodes, selection size and offset. A partial page cannot establish success across the group.
- In `/team`, questions that differ only in whitespace use one reader. ZeroAIMemory spelling suggestions use only the current results. The user chooses whether to edit and submit the alternative.

Both projects use their own implementations. Building and running them requires none of the four repositories. Delta-only model handoffs, additional adapters and comparative cost measurements remain research topics.

**Start with continuity.** After a change of model, device or process, the agent needs the user's goal, verified outcomes, remaining uncertainty and the next safe step. A compact record of these facts can reduce both repeated work and context cost. Next, check whether a result really covers the request. Increase parallelism only where measurements support it.

This review compares selected sources from four pinned revisions with ZeroAgent `a4539bd` and the ZeroAIMemory working tree based on `3f708ff6`. The review used 56 files verified against Git trees. No third-party applications ran. The recommendations below include one new offline spelling experiment.

| Source | Strongest fit | What to leave out |
|---|---|---|
| [T3 Code](https://github.com/pingdotgg/t3code/blob/01468ea622e6cc9fd62ce5f07a98666ad3d18ff0/README.md) | Model handoff, connection recovery and a shared conversation across devices | A second event journal and a complete set of third-party CLI integrations |
| [Orca](https://github.com/stablyai/orca/blob/1637125f84fbb2cadff9fb5bab70d71a8cefe0eb/README.md) | Concurrent work, user attention, scheduling and history search | Continuous model polling and a worktree for every question |
| [Reverse API Engineer](https://github.com/kalil0321/reverse-api-engineer/blob/3a4443a404ac90fe197e6cfadc04840a462d7c4c/README.md) | Verifiable results, structural data minimization and adapters for services we control | Traffic collection by default and trusting a client built from one sample |
| [Gemini DemoLab](https://github.com/google-gemini/demolab/blob/19edd061dae1c4d792928177b7b8a16f0de8e7b6/README.md) | Source verification and visual checks | Fixed team sizes, promotional page styling and performance claims from other models |

**Subscriptions and external agents.** [T3 Code](https://github.com/pingdotgg/t3code/blob/01468ea622e6cc9fd62ce5f07a98666ad3d18ff0/README.md#sign-in-to-an-agent) drives agents that are already signed in. In bfg this would be a separate connection type alongside direct model APIs. Each adapter should declare support for continuation, cancellation, approvals, files and usage accounting. Start with one read-only agent. If it omits token counts, report unknown usage. Subscription access alone cannot demonstrate savings.

## 1. Preserve the task when changing workers

[T3 Code](https://github.com/pingdotgg/t3code/blob/01468ea622e6cc9fd62ce5f07a98666ad3d18ff0/apps/server/src/orchestration-v2/ContextHandoffService.ts#L663-L718) can transfer a summary or changes since the recipient last saw the conversation. [History selection](https://github.com/pingdotgg/t3code/blob/01468ea622e6cc9fd62ce5f07a98666ad3d18ff0/packages/provider-core/src/server/handoffBudget.ts#L286-L360) reserves space for omissions. It first tries the latest instruction, latest answer, original instruction, recent operation outcome and latest file change. It restores chronological order after selection. [Delivery](https://github.com/pingdotgg/t3code/blob/01468ea622e6cc9fd62ce5f07a98666ad3d18ff0/apps/server/src/orchestration-v2/ContextHandoffDelivery.ts#L53-L87) accounts for uncertain submission.

[Project dialogue in bfg](../../../crates/zero-agent/src/dialogue.rs) uses run references, up to four recent exchanges, a trust scope and task revisions. [Operator chat](../../../crates/zero-agent/src/dialogue/operator.rs) has its own history. ZeroAIMemory has a recent-work summary and deferred hint acknowledgements in `crates/zam-server/src/api/recall/{handoff,defer_ack}.rs`. The latter covers session hints. A handoff needs to track which facts each recipient can still use.

**Proposed response to “Continue”.**

1. Read the goal, latest instructions and prohibitions, stable IDs of open steps, verified outcomes with references, uncertain results and next safe step from the journal and permitted memory. If multiple goals are equally likely, offer a short choice.
2. Scope each recipient by project, branch of the conversation, permissions, provider instance and context generation. Record acknowledged event ranges, gaps and entry revisions. A single high watermark can skip an earlier gap.
3. Send changes alone only when the recipient demonstrably retains the base. For stateless APIs, after a reset, after compaction with unknown coverage or after uncertain delivery, build a self-contained summary. Model identity and cache hits cannot establish continuity.
4. Reapply transfer policy when moving from local to cloud. Text cannot grant authority. Keep long results in the journal and pass a short finding with a reference to the relevant range. Mark superseded decisions explicitly.
5. If a node accepted an update but its outcome is missing, check the operation ID and service health first. Context recovery alone never triggers an action.

**Test.** Switch A → B → A with interruptions, stale memory revisions, revoked access, an internal gap, a process restart and a stateless API. Check prohibitions, duplicate changes and the actual cost of successful continuation.

## 2. Separate human decisions from connection issues

[Orca](https://github.com/stablyai/orca/blob/1637125f84fbb2cadff9fb5bab70d71a8cefe0eb/src/shared/orchestration/fleet/orchestration-fleet-attention.ts#L35-L88) separates input, approval, stale observations, failures and unverified outcomes. [List ordering](https://github.com/stablyai/orca/blob/1637125f84fbb2cadff9fb5bab70d71a8cefe0eb/src/shared/sidebar-list/sorting/smart-attention.ts#L26-L37) considers the reason and event time. [Schedule recovery](https://github.com/stablyai/orca/blob/1637125f84fbb2cadff9fb5bab70d71a8cefe0eb/src/main/automations/dispatch/automation-restart-catch-up.ts#L9-L84) distinguishes unclaimed work from dispatch already in progress. [T3 Code](https://github.com/pingdotgg/t3code/blob/01468ea622e6cc9fd62ce5f07a98666ad3d18ff0/apps/server/src/orchestration-v2/EffectOutbox.ts#L152-L200) gives control, model turns and housekeeping separate queues and distinguishes work safe to replay after process loss.

The [Operator](../../../crates/za-operator/src/queue.rs) already records a receipt before a side effect and guards against blind retries. The [scheduler](../../../crates/zero-agent/src/schedule/daemon.rs) walks projects sequentially. I recommend three improvements.

- **One status card** in chat, the node list and mobile views. Show last contact, operation state, freshness of service checks and pending decisions independently. For example, “Node online. Job #42 has no confirmed result yet. Checking.” Recompute reboot warnings from fresh evidence. Bind approval to a request and its revision.
- **Independent control.** A slow inference must leave capacity for status checks, cancelling a wait and completing local recovery. Serialize changes on the same resource. Before critical work, check that the node can execute maintenance exit, verification and an appropriate recovery plan itself. Closing the tab must leave this plan running.
- **Device handoff.** Mobile browsers can currently use a tunnel. With [T3](https://github.com/pingdotgg/t3code/blob/01468ea622e6cc9fd62ce5f07a98666ad3d18ff0/docs/user/remote-access.md) and [Orca](https://github.com/stablyai/orca/blob/1637125f84fbb2cadff9fb5bab70d71a8cefe0eb/src/main/runtime/mobile-cloud-relay/pairing/relay-revoke-outbox.ts) as references, add device pairing and revocation, multiple viewers and transfer of control. When two clients answer an approval, the server accepts one decision. Remote access stays opt-in.

**Test.** Disconnect before dispatch and after acceptance, restart, delay inference, redeliver an event and submit opposite answers from two tabs. Require a single effect, consistent explanations across clients and a verifiable outcome. Keep unproven results unknown.

## 3. Check whether work is complete

[Reverse API Engineer](https://github.com/kalil0321/reverse-api-engineer/blob/3a4443a404ac90fe197e6cfadc04840a462d7c4c/src/reverse_api/checks/report.py#L194-L231) checks claimed completeness against counts, the source of the total and evidence of the end of a list. Its [client checker](https://github.com/kalil0321/reverse-api-engineer/blob/3a4443a404ac90fe197e6cfadc04840a462d7c4c/src/reverse_api/checks/client.py#L54-L114) remembers feedback it already gave. Its [isolated mode](https://github.com/kalil0321/reverse-api-engineer/blob/3a4443a404ac90fe197e6cfadc04840a462d7c4c/src/reverse_api/isolation/shaper.py#L184-L225) can describe data structures without original values.

- Generalize [plan checks](../../../crates/za-agent/src/quality.rs) and [per-node results](../../../crates/zero-agent/src/operator/fleet.rs). Compare expected objects with unique result IDs. Twenty replies including two duplicates cover at most eighteen objects. Report changes in group membership separately and reevaluate the targets of the next instruction.
- Distinguish no matches, partial coverage, failed verification and complete coverage. Return an issue code, affected object, evidence and next diagnostic check. Repeat advice only when the evidence changes. A retry limit cannot promote missing evidence to success.
- Prefer a supplied API schema for connected services. Authorized examples can produce draft types and tests for missing fields, nulls, pagination, version changes and errors. In strict mode reduce data locally to its structure and inspect even field names and paths. Keep a verified contract, revision and test reference in memory.

**Test.** Include duplicate results, a missing page, a group change, an error returning an empty list and repeated feedback without progress. Count false success and unnecessary stops separately.

## 4. When to add workers

[Orca](https://github.com/stablyai/orca/blob/1637125f84fbb2cadff9fb5bab70d71a8cefe0eb/README.md#parallel-worktrees) offers separate worktrees for independent changes. [DemoLab](https://github.com/google-gemini/demolab/blob/19edd061dae1c4d792928177b7b8a16f0de8e7b6/skills/deep-research/SKILL.md#L15-L21) suggests dividing questions, collecting results as they arrive, checking primary sources and making a targeted follow-up for significant gaps.

ZeroAgent already has [reviewer selection](../../../crates/za-agent/src/reviewer/plan.rs), [quote verification](../../../crates/za-agent/src/reviewer/quotes.rs), [two sequential workers](../../../crates/za-agent/src/reviewer/work.rs) and [local analysis](../../../crates/zero-agent/src/split/analysis.rs). I would give the coordinator these rules.

1. Check an exit code, count or expected line without a model. During a long wait, wake the coordinator on a state change.
2. Allow parallel reading for distinct sources or independent questions within a shared budget. Each result includes a claim, source range, revision, verification method, conflicts and gaps. During ZeroAIMemory reflection, merge equivalent facts while retaining provenance. Scope conflicting facts by applicable version.
3. An overdue research branch can stop if coverage suffices and gaps are reported. This rule must never interrupt a system change. For independent code edits, use separate worktrees, check the base commit and conflicts, then test the combined result. Worktrees share external databases and servers.
4. Adapt [DemoLab visual checks](https://github.com/google-gemini/demolab/blob/19edd061dae1c4d792928177b7b8a16f0de8e7b6/skills/nano-banana-parallax/scripts/qa_capture.mjs) to capture multiple screen sizes and scroll positions. Cover both languages and themes, incoming approvals during typing, caret position, scrolling through long answers, tables and reconnection. Add keyboard accessibility and text stability checks during streaming.

**Prior measurements.** In [four paired trials with Qwen4](2026-12-17-hydra.md), both configurations succeeded four times. Two workers plus a coordinator used 34.1% more tokens per success after excluding cached input. On a [synthetic log with Muse](../../research/2026-12-24-split-ec2db43f.json), main input changed by +2.6%, −21.1% and −42.5% for 12, 180 and 450 lines. That study used one pair per size, a simulated main model and a local tokenizer. Cloud billing and answer quality remain unmeasured.

## 5. Testing Orca's spelling heuristic

[Orca](https://github.com/stablyai/orca/blob/1637125f84fbb2cadff9fb5bab70d71a8cefe0eb/src/main/ai-vault-search/query/session-search-retrieval.ts#L102-L127) tries the original query first. Its [candidate selection](https://github.com/stablyai/orca/blob/1637125f84fbb2cadff9fb5bab70d71a8cefe0eb/src/main/ai-vault-search/query/session-search-typo-repair.ts#L79-L155) uses frequency, a bounded prefix scan and longest common subsequence (LCS) length. ZeroAIMemory already combines vector search, BM25 and trigrams in `crates/zam-search/src`. Here we tested the narrower problem of suggesting a single replacement for an unfamiliar word.

**Reproduction.** Run `python -B -X utf8 scripts/research_typos.py` from the ZeroAgent root with Python 3.10+ and Git with commit `a4539bd` available. The [script](../../../scripts/research_typos.py) uses 139 Markdown files including both READMEs. Groups are by alphabet. The dictionary contains words of 4–20 letters found in at least two documents. Each word yields a deterministic swap of different neighboring letters and, where length permits, a deletion. Mutations matching any corpus word are excluded. Terms found in only one document are held out for a separate check.

- **LCS** models part of Orca's logic. It tries the first two letters, their reverse and the first letter in order. From the first eligible group it picks the best match with `2 × LCS / (query length + word length) ≥ 0.82` and frequency as a tie-breaker. Length difference is limited to two.
- **Unique edit** combines the same prefixes and offers a suggestion only when exactly one candidate is reachable by a single insertion, deletion, substitution or adjacent swap.

| Alphabet and method | Mutations | Correct | Wrong | Abstained | Suggestions on held-out words |
|---|---:|---:|---:|---:|---:|
| Cyrillic · LCS | 21,035 | 17,008 | 1,782 | 2,245 | 4,657 / 7,957 |
| Cyrillic · unique edit | 21,035 | 17,101 | 98 | 3,836 | 1,740 / 7,957 |
| Latin · LCS | 12,421 | 9,773 | 693 | 1,955 | 724 / 2,104 |
| Latin · unique edit | 12,421 | 10,126 | 90 | 2,205 | 372 / 2,104 |

Correct recovery over all mutations reached 80.05% and 81.38%. Wrong suggestions fell from 7.40% to 0.56%. The second method still suggests a replacement for 21.0% of held-out terms. Some may themselves contain errors. This measures intervention frequency. Error rates on real queries remain unknown.

Single errors favor the unique edit method. The probe does not simulate Orca's full retrieval, user documents, database visibility filters, proper name recognition or multiword queries. Two runs returned identical counts.

**Recommendation.** Keep original results and offer an alternative from documents visible to the user on weak matches. Exclude paths, identifiers, commands, node names and quotations. Compare against current hybrid retrieval on the fraction of queries with a relevant document in the top five, incorrect suggestions and p95 latency. Test that inaccessible projects and Human content cannot contribute suggestions.

## 6. Evaluation order

| Order | Change | Decision criterion |
|---|---|---|
| 1 | Operation state and verified completeness | Disconnect tests show no repeated changes or false successes. Each gap has an explanation |
| 2 | Handoff and continuation | Goals and constraints retained. Quality preserved on held-out tasks. Lower cost per success |
| 3 | Spelling suggestions, phone control and visual checks | Higher recall without disclosure, one decision per request, preserved draft and focus |
| 4 | Adaptive delegation and new adapters | Measured gain in accuracy, cost or time accounting for every worker |

For cost evaluation use paired trials with identical models, versions, permissions and project snapshots. Compare baseline bfg, handoff, local assistance and the combination. Alternate order and report warm and cold cache separately. Divide total cost including failed attempts by successful tasks. Report input by cache status, output, local compute time, actual price when available, p95 latency, errors and uncertainty intervals. Overall savings remain unknown until that comparison.
