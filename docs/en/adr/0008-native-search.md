# ADR 0008. Built-in metasearch

Accepted on 29 December 2026 for the first stage of the [search plan](../research/2026-12-18-search.md). Extends [ADR 0006](0006-web-skills-extract.md). See the [roadmap](../plans/2026-11-06-roadmap.md#search-after-a-full-zeroagent-run) for outstanding acceptance criteria.

## Query recipients

Starting with 0.0.18, new tasks default to `native` when `[web.search]` is absent, including in existing profiles. Use the global `ZA_HOME/config.toml` to select `duckduckgo` for a single public provider. Explicit settings take precedence. An incomplete SearXNG section never selects a public fallback. The `native` provider cannot be combined with `url`. With `searxng`, the configured server is the sole recipient. Selecting `off` preserves direct URL fetching. Setting `[web] enabled = false` disables both tools.

Ordinary `native` searches send the same public query concurrently to the first three recipients below. The [implementation](../../../crates/za-web/src/search/native.rs) supplies the tool description, recipient list for policy checks and the `policy.loaded.search_hosts` audit field. The latter lists configured hosts. The request log records actual calls. A resumed task cannot silently add recipients or start indexing pages.

| Recipient | Purpose | Minimum pause per profile |
|---|---|---|
| `lite.duckduckgo.com` | Web pages | 2 s |
| [`api.github.com`](https://docs.github.com/en/rest/search/search#search-repositories) | Public repositories | 6.1 s |
| [`api.crossref.org`](https://www.crossref.org/documentation/retrieve-metadata/rest-api/access-and-authentication/) | Publications | 1.1 s |
| [`api.firecrawl.dev`](https://docs.firecrawl.dev/features/search) | Default general web fallback | 2 s |
| `crates.io`, [`registry.npmjs.org`](https://github.com/npm/registry/blob/main/docs/REGISTRY-API.md) | Explicit package queries only | 1.1 s each |

Use `papers:` or `github:` to address one source. With `registries = true`, `crates:` and `npm:` do the same for packages. A disabled prefix returns an error locally. bfg defaults to `fallback = "firecrawl"`. Use `fallback = "off"` to disable it. When enabled, DuckDuckGo gets half the shared time budget. If it fails, is cooling down or returns no usable links, the gateway can POST the query and count to the fixed Firecrawl search endpoint. Keyless access can run out. The underlying index may overlap with DuckDuckGo.

The public gateway enforces port, rate, size, address and `robots.txt` settings. It rejects provider redirects. Only the dedicated SearXNG client can use the configured private endpoint. The shared deadline is 20 seconds or the remaining tool budget, whichever is shorter. Concurrent identical queries on one tool instance can share a request. No source is retried in that call.

Instances sharing `ZA_HOME` coordinate via one locked deadline file per provider under `search/`. A CAPTCHA or HTTP 202, 403, 429 or 503 extends the pause to at least a minute. HTTP 402 sets a one-hour minimum. A longer [Retry-After](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Retry-After) in seconds or HTTP date is honored up to 24 hours. Separate profiles may still share an IP quota. Partial answers identify unavailable sources. `General web unavailable` means no live general results were obtained. General chat shares these deadlines with projects in the same profile. A short wait before sending may fit the remaining time budget. A failed request is never replayed in the same call.

## Project index and cleanup

Set `project_index = true` only if you want to retain excerpts on disk. In a trusted project, `web_fetch` can store a successful, readable, untruncated HTTPS response with no query string, using the default HTTPS port. The gateway skips responses with cookies, authentication challenges, `X-Robots-Tag`, or private, no-store or no-cache directives. URLs and public page text can still contain sensitive information.

The SQLite database under `ZA_HOME/projects/<project-id>/web-index/` stores the URL, read time, title, up to 16 KiB of returned text and up to 512 distinct search terms per page in plain form. Each project and trust or policy scope has its own file. It holds up to 256 pages. Searches skip entries older than 30 days. The next write removes expired entries in that file. Disabling the option does not erase old files. To clear all scopes for that project, stop its bfg instances and remove only its `web-index` directory.

A `local:` search uses only that index. Ordinary search can include it if live general search yields no links. Results show the read date and remain untrusted. Fetch the page again for current claims. This index is separate from project knowledge saved in ZeroAIMemory.

## Result selection

The Rust implementation draws on concepts in the `search_analize.md` map. `meta` and `grouping` informed fusion and domain diversity. `rank`, `relevance` and `lingboost` informed scoring by exact spelling, inflected forms, proximity and term importance. SearXNG informed source isolation and partial results. The native provider runs without those codebases, a separate server or a model.

1. Keep the first URL for each candidate. Drop `utm_*`, `gclid` and `fbclid` for comparison only. Preserve versions, other parameters and fragments. Each source family votes once per URL. A local copy adds no extra vote for a live result.
2. [Rank fusion](../../../crates/za-web/src/search/native/fusion.rs) sums `60000 / (60 + position)` using integer division. The local score adds up to 500 points. Defer the third and subsequent links per host until the end of the list.
3. [Local scoring](../../../crates/za-web/src/rank/terms.rs) uses rarity within the candidate set and proximity of distinct terms. Count the best match per term, weighting exact spelling, `ё/е` equivalence and Russian inflection at 4, 3 and 2. Snowball stems must have at least four letters. Preserve alphanumeric identifiers. The same scoring selects passages on long pages for `web_fetch`.
4. Specialist results require evidence in the title or description. A mixed Russian query must match at least one Latin term, and an explicit dotted version must match exactly. This can exclude a relevant paper with sparse metadata.
5. Counts refer to pre-merge candidates. Labels identify discovery sources. Open the page before relying on a claim. Results carry the untrusted web content label.

The [evaluation protocol](../research/2026-12-29-native-search.md) separates availability, ranking and quote verification.
