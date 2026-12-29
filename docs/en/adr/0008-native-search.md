# ADR 0008. Built-in metasearch

Accepted on 29 December 2026 for the first stage of the [search plan](../research/2026-12-18-search.md). Extends [ADR 0006](0006-web-skills-extract.md). See the [roadmap](../plans/2026-11-06-roadmap.md#search-after-a-full-zeroagent-run) for outstanding acceptance criteria.

## Query recipients

Only the global `ZA_HOME/config.toml` can select `[web.search] provider = "native"`. It cannot be combined with `url`. Existing profiles keep their original recipients. With `searxng`, the configured server is the sole recipient. Selecting `off` preserves direct URL fetching. Setting `[web] enabled = false` disables both tools.

In `native` mode `web_search` sends the same public query concurrently to the three recipients below. Their order is fixed in the [implementation](../../../crates/za-web/src/search/native.rs), the tool description and the `policy.loaded.search_hosts` audit field. Domain rules consider all three hosts before execution. A resumed task cannot silently switch to this new tool description.

| Recipient | Purpose | Per-process pause after response |
|---|---|---|
| `lite.duckduckgo.com` | Web pages | 2 s |
| [`api.github.com`](https://docs.github.com/en/rest/search/search#search-repositories) | Public repositories | 6.1 s |
| [`api.crossref.org`](https://www.crossref.org/documentation/retrieve-metadata/rest-api/access-and-authentication/) | Publications | 1.1 s |

All requests use the public gateway and its port, rate, size, address and `robots.txt` settings. Provider redirects are rejected. Only the dedicated SearXNG client can use the configured private endpoint. The shared deadline is 20 seconds or the remaining tool budget, whichever is shorter. A CAPTCHA or HTTP 202, 403, 429 or 503 extends the pause to one minute. Busy and unavailable sources are identified separately. There are no retries within a call. Failure of all sources yields a tool error.

Other processes sharing an IP address can exhaust the same quota. General coverage depends on DuckDuckGo. `General web unavailable` means only specialist indexes remain. MediaWiki API paths failed the gateway's `robots.txt` check. Integration is deferred.

## Result selection

The Rust implementation draws on concepts in the `search_analize.md` map. `meta` and `grouping` informed fusion and domain diversity. `rank`, `relevance` and `lingboost` informed scoring by exact spelling, inflected forms, proximity and term importance. SearXNG informed source isolation and partial results. The native provider runs without those codebases, a separate server or a model.

1. Keep the first URL for each candidate. Drop `utm_*`, `gclid` and `fbclid` for comparison only. Preserve versions, other parameters and fragments. Each source votes once per URL.
2. [Rank fusion](../../../crates/za-web/src/search/native/fusion.rs) sums `60000 / (60 + position)` using integer division. The local score adds up to 500 points. Defer the third and subsequent links per host until the end of the list.
3. [Local scoring](../../../crates/za-web/src/rank/terms.rs) uses rarity within the candidate set and proximity of distinct terms. Count the best match per term, weighting exact spelling, `ё/е` equivalence and Russian inflection at 4, 3 and 2. Snowball stems must have at least four letters. Preserve alphanumeric identifiers. The same scoring selects passages on long pages for `web_fetch`.
4. Specialist results require evidence in the title or description. A mixed Russian query must match at least one Latin term, and an explicit dotted version must match exactly. This can exclude a relevant paper with sparse metadata.
5. Counts refer to pre-merge candidates. Labels identify discovery sources. Open the page before relying on a claim. Results carry the untrusted web content label.

The [evaluation protocol](../research/2026-12-29-native-search.md) separates availability, ranking and quote verification.
