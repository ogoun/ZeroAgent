# ZeroAgent 0.0.11 and ZeroAIMemory integration audit

[Русский](../audit-0.0.11.md) · 27 December 2026

We checked whether a user can recover interrupted work, find it in memory and see the outcome of an Operator command without sending it twice. The checks used [ZeroAgent 0.0.11](https://github.com/ogoun/ZeroAgent/releases/tag/v0.0.11), the published 0.0.45 memory server and the [ZeroAIMemory changes](https://github.com/ogoun/ZeroAIMemory/compare/3ffd902263241d563500c51d54a5e920ec55b5d8...567766838c8229059d709acff119fce2a3b3c672). The agent fixes work with 0.0.45. Faster paging requires the new server code.

## User impact

| Situation | Finding and verification |
| --- | --- |
| Full project memory | In 0.0.10 the agent and model could create two cards for one assignment. The agent now tells the model which card it created and returns the same card if the model logs the same assignment again in that run. Logging a different subtask keeps the parent in sync. Four simultaneous runs of the same assignment received four distinct IDs. |
| Acknowledgement lost after saving | A test proxy replaced the first successful response with HTTP 503. Version 0.0.11 checked the exact revision, project, session, title, status and next step. The entire run issued just two PATCH requests, one to start work and one to finish it. A concurrent user edit survived a conflict. With no time left for verification or a mismatched response, the agent cannot confirm the write. |
| Pause or process shutdown | After the test process was forcibly stopped, the same card reached revision 3 on resume. A plain request to continue can still require choosing a paused run even when there is only one option. Existing duplicate cards remain separate. |
| Contact checks | In 0.0.9 an escaped newline or tab before a Python decorator could look like part of an email address. With synthetic `@torch.no_grad` and `@pytest.fixture` samples, the code survived and a contact in the outbound copy was masked. This fix shipped in 0.0.10. A local fixture simulated the cloud API. |
| Browser sign-in | Guest failures have a separate counter from the owner and paired phone. Checks covered signing in again, phone access, approvals and updating with an unsent draft. |
| Memory records and UI | Fixed a PowerShell command where masking one argument exposed a second argument. If repeated masking fails to stabilize, the whole command is withheld. Suggestion lists now look up records by ID without repeatedly scanning the array. Order and match reasons are preserved. |

Automatic work cards require write access in a trusted project and work that actually starts. Read-only mode, a short answer without actions and explicitly selected tasks have separate rules. A saved step alone cannot establish that a remote command completed.

## Measurements

On Windows, we ran the server and SQLite locally and created synthetic tasks with four concurrent writers in a disposable profile. We compared two debug builds with the same dependencies, paging through independent tasks in batches of 100. Times include HTTP, populating task fields and parsing the response. We enumerated all pages, checked every ID and rejected duplicates or records from another project. These are individual runs with builds in the background. Results will vary on other machines.

| Query | Before, ms | After, ms | Page p95 before → after, ms |
| --- | ---: | ---: | ---: |
| 100 tasks | 15 | 15 | 16 → 15 |
| 1,000 tasks | 205 | 137 | 23 → 15 |
| 5,000 tasks | 2,680 | 662 | 59 → 14 |
| 20,000 tasks | 37,787 | 3,091 | 226 → 19 |
| 20,000 tasks, top level | 36,580 | 5,176 | 198 → 36 |

A verification run on the final code took 2,648 ms to enumerate all 20,000 tasks and 4,349 ms for top-level paging. The table shows the original comparison.

The builds were [aa3f1f33](https://github.com/ogoun/ZeroAIMemory/commit/aa3f1f3366c617c01353e5efb3b33c05a42dad25) and [56776683](https://github.com/ogoun/ZeroAIMemory/commit/567766838c8229059d709acff119fce2a3b3c672). For a single plan with 2,000 linked steps we also checked ordering and counts. SQLite used a reverse index in an intermediate build and step listing took 20 seconds. The query now specifies the index in both directions. Fetching 20 pages of children took 1,620 ms before and 1,779 ms after. Repeating on one database in the order before, after, after, before gave 1,625, 1,815, 1,820 and 1,617 ms. That is about a 12% slowdown for a single plan spanning the entire project. With 5,000 tasks distributed across 500 plans with nine steps each, the full scan took 4,439 ms before and 829 ms after, top-level paging took 470 and 438 ms, and listing the steps of one plan took 82 and 15 ms.

Paging through one kind of entry uses the existing index on project, kind and date. The ID breaks ties. On a separate run against the same database, changing only the SQL reduced elapsed time from 37.28 to 31.12 seconds. Rebuilding the entire task tree on each page accounted for most of the remaining cost. The server now loads connected plans for that page, including links beyond the page boundary. Top-level filtering still examines workspace links. A very large connected plan can approach the cost of the whole graph.

- With 20,000 tasks, startup recall included the active card in all five attempts. Of 12 competing writes on one revision, one succeeded and 11 received HTTP 409.
- With 5,000 records in 0.0.45 we searched for a unique marker. Global search returned both projects. Project search stayed within its scope. Explicit task search and recall of a seeded insight each passed five attempts. This tests scoping and retrieval. Semantic quality requires an independent dataset.
- In a 20-node simulation we checked selection of exactly two nodes and rejection of a mismatched count or ambiguous single target. Three tests covering 5,000 simulated workers took 341 seconds, including 15,000 loopback TLS connections, paged receipts and a late reply with no command resubmission.
- The memory Rust baseline passed 5,955 tests, skipped 73 and failed four. Three runtime loading and CPU fallback checks passed after supplying the missing library to the fixture. The fourth exposed the PowerShell issue. After the fix, 58 masking tests passed. The final build passed 28 storage and 69 API checks. The memory UI build passed 263 checks with one skip. Of 1,442 browser scenarios, 1,439 passed immediately and three passed after fixing the HTTP test environment. We also ran 22 checks on changed pages and 119 dialogue tests.
- [Agent checks](https://github.com/ogoun/ZeroAgent/actions/runs/52055434252) and [packaging](https://github.com/ogoun/ZeroAgent/actions/runs/52055434333) passed for Linux and Windows. The full browser run passed 362 tests immediately and five on rerun, with 47 skipped. The signed build passed 105 tests with four skipped. All six signed package and Operator update checks passed. Updating 0.0.10 to 0.0.11 from GitHub in a disposable Windows profile preserved the draft. The UI version and binary checksum matched.

## Remaining risks

After dependency updates npm reported no known vulnerabilities in either web project. The shared Markdown check matched both the sources and pinned HTML sanitizer. Five withdrawn Rust package versions were replaced in memory and rustix was updated.

The [cargo-audit report](https://github.com/ogoun/ZeroAIMemory/actions/runs/52057352902) still flags [RUSTSEC-2026-0194](https://rustsec.org/advisories/RUSTSEC-2026-0194) and [RUSTSEC-2026-0195](https://rustsec.org/advisories/RUSTSEC-2026-0195) for transitive `quick-xml 0.38.4`, plus 23 warnings. The direct dependency is already 0.42.0. Typst → Hayagriva → Citationberg requires the older version. The PDF export path generates markup and restricts resources. The reviewed path gives users no arbitrary bibliography style input. Resource exhaustion remains a dependency risk to track until that chain is upgraded. The CI audit job is advisory.

We left users’ live servers, packages and data untouched. These tests do not cover a physical GPU, inter-site networks, power failure, full-day load, independent model quality or token savings in real workloads. They cannot guarantee uninterrupted service.

## Reproduction

From the ZeroAgent checkout containing this report, set `BFG_TEST_BIN` and `BFG_TEST_ZAM_SERVER` to absolute installed binary paths. The following commands need Node.js, npm and Chromium. To use an existing Chromium installation, set `BFG_TEST_CHROMIUM` to its path and skip installing the browser. The default tests cover a lost response and duplicate logging, then four concurrent runs of an identical assignment. Set `BFG_TEST_ZAM_SCALE=1` to add three load tests covering 20,000 tasks, one plan with 2,000 steps and 500 plans with nine steps each. Each test uses a disposable project and its own loopback server.

```sh
cd web
npm ci --ignore-scripts
npx playwright install chromium
npm test -- memory-integration.spec.js
cd ..
```

Run the Operator tests from the ZeroAgent root with Rust installed.

```sh
cargo test --locked --release -p zero-agent --lib -- --ignored --test-threads=1 fleet_5000 independent_5000 delayed_console_receipt_is_observed_without_resubmitting
```

From the ZeroAIMemory root, run the storage and API tests.

```sh
cargo test --locked -p zam-store --test entries --test tasks
cargo test --locked -p zam-server --test tasks --test insights --test entries_revision --test session_tasks --test entries_index
```
