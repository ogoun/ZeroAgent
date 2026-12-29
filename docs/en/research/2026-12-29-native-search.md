# First measurement of built-in metasearch

29 December 2026. [Decision and limitations](../adr/0008-native-search.md) · [query set](../../../crates/zero-agent/tests/skills/search.tsv) · [per-query results](../../research/2026-12-29-native-search.tsv).

**We have yet to demonstrate an advantage over DuckDuckGo.** We fixed 20 pairs of Russian and English questions. On the first three queries both approaches ranked an expected address first. DuckDuckGo returned HTTP 202 on the fourth. The collector suspended it for the rest of the run. The remaining 37 cases lack a working general search baseline.

| Measure | Result |
|---|---|
| DuckDuckGo responses | 3 successful, 1 refusal, 36 skipped |
| GitHub responses | 40 successful, 22 empty, including all 20 Russian queries |
| Crossref responses | 40 successful, 199 candidates |
| Requests including `robots.txt` | 87 total, 5 to DuckDuckGo, 41 each to GitHub and Crossref |
| Response time | p50 5.713 s, p95 11.431 s |
| No links after local filtering | 5 out of 40, all in Russian |
| Expected URL prefix in the first five results | 3 out of 3 with general search available, 0 out of 37 otherwise |

## Method

The set contains five topics each on documentation, package versions, general facts and recent releases. We selected domains and path prefixes for each topic in advance. The measure can miss useful alternatives and destinations behind DOI redirects. A URL match alone cannot establish answer accuracy.

We requested up to five links per source. Offline replay compares the original DuckDuckGo ordering, local ranking of just those candidates and fusion of all lists on the same captured results. In the table `id` starts at zero and the Russian query comes first in each pair. A zero in `*_position` indicates no matching address among the first five. `*_count` gives the number of links shown up to five and `*_raw` gives candidate counts or reasons for missing data. `ms` measures the slowest parallel call including parsing and excludes pauses between queries. Collection took 496.06 s including pauses.

This is a development set. After inspecting results we tightened the filter for publications and repositories on mixed-language queries. Only three of the 40 rows support a paired comparison with DuckDuckGo. Independent topics, measurements on other days and another general source are needed. A project-scoped local index of previously read pages with freshness checks deserves separate evaluation.

A [separate provider study](2026-12-29-search-providers.md) checked access to five services without API keys and compared two of them on eight queries from this set.

## Memory verification

In a separate [browser scenario](../../../web/memory-integration.spec.js) two `bfg` profiles used the same isolated ZeroAIMemory 0.0.45 solution on CPU. The first profile used `web_fetch` to locate [Setting Parameters](https://www.postgresql.org/docs/current/runtime-config.html) and [ZeroDivisionError](https://docs.python.org/ru/3/tutorial/errors.html) at two discovered URLs. After both checks, `memory_log` recorded the fragments and addresses with `source_kind=web` and `tainted=true`. The second profile recovered both URLs and fragments through `memory_search` and `memory_read`. The run took 9 s. The test scripted the model's calls. Autonomous source selection, semantics and freshness on reuse still require evaluation.

## Reproduction

Run in PowerShell from the repository root. The first invocation sends only fixed public queries to the three recipients. The second uses local data. Archive any existing `.tmp/native-search` sample first to prevent overwriting it. Git contains numerical results only, excluding third-party page text.

```powershell
$env:BFG_SEARCH_EVAL = "collect"
cargo test --locked -p zero-agent --features test-hooks --test skills evaluation::collect_native_search -- --ignored --nocapture
$env:BFG_SEARCH_EVAL = "replay"
cargo test --locked -p zero-agent --features test-hooks --test skills evaluation::replay_native_search -- --ignored --nocapture
Remove-Item Env:BFG_SEARCH_EVAL
```

For the memory check, set `BFG_TEST_BIN` and `BFG_TEST_ZAM_SERVER` to absolute binary paths, set `BFG_SEARCH_EVAL=verify` and run `node node_modules/@playwright/test/cli.js test memory-integration.spec.js --grep "reuse fetched search" --workers=1` inside `web`. Install the UI dependencies and Chromium first. The test reads two public documentation URLs and creates its own solution and credentials.
