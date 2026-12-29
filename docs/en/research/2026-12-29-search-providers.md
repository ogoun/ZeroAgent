# How agents search the web when DuckDuckGo is unavailable

29 December 2026 · [Русский](../../research/2026-12-29-search-providers.md) · [First ZeroAgent measurement](2026-12-29-native-search.md) · [Per-query data](../../research/2026-12-29-search-providers.tsv)

**Only one provider covers the general web in the current setup.** In [native mode](../adr/0008-native-search.md), GitHub searches repositories and Crossref searches publications. When DuckDuckGo fails, either of these specialist sources may miss a package release page or a manual. We need to improve coverage before we can evaluate ranking. This study leaves the search configuration and query recipients unchanged.

## How other projects handle search

| System | Approach |
|---|---|
| [Open WebUI](https://docs.openwebui.com/features/web-search/) and [DDGS](https://github.com/deedy5/ddgs) | Open WebUI calls DDGS under the setting `duckduckgo`. The library supports Bing, Brave, DuckDuckGo, Google, Grokipedia, Mojeek, Startpage, Yahoo, Yandex and Wikipedia. The active set depends on configuration. [DDGS](https://github.com/deedy5/ddgs/blob/main/ddgs/ddgs.py) selects candidates, accounts for priority, runs concurrent requests and tracks providers that have already returned results. |
| [Vane, formerly Perplexica](https://github.com/ItzCrazyKns/Vane) | Bundles SearXNG or connects to an existing instance. Upstream availability depends on the configuration and the server's outbound address. |
| [SearXNG](https://docs.searxng.org/dev/engines/online/duckduckgo.html) | Supports HTML and Lite. The [shared processor](https://github.com/searxng/searxng/blob/master/searx/search/processors/abstract.py) can temporarily suspend an engine. Engines may override the [default suspension periods](https://docs.searxng.org/admin/settings/settings_search.html). For example, the [DDG adapter](https://github.com/searxng/searxng/blob/master/searx/engines/duckduckgo.py) explicitly sets the period to zero for some CAPTCHA responses. |
| [DuckDuckGo MCP Server](https://github.com/nickclyde/duckduckgo-mcp-server#search-backend) | Limits the request rate. In automatic mode an optional component can try a second HTTP client after a 202 or 403. If the block persists, the tool reports it. Both clients depend on the same search service. |
| [OpenCode](https://opencode.ai/docs/websearch) | Supports Exa, Firecrawl, Parallel, Tavily, TinyFish and additional account options. Random selection can switch providers after a failure. A rate-limited provider waits for `Retry-After` or 60 seconds. Exhausted quota and provider errors trigger a 15-minute wait. Explicit provider selection prevents failover. |
| [GPT Researcher](https://docs.gptr.dev/docs/gpt-researcher/search-engines) | Defaults to Tavily and supports sequential searches across several providers, including arXiv, OpenAlex and Semantic Scholar. |
| [OpenClaw](https://docs.openclaw.ai/tools/web) | Can delegate search to the model provider or use services including Brave, Exa, Perplexity, Tavily and SearXNG. Explicit selection and available credentials affect routing. |
| [Codex](https://developers.openai.com/codex/config-basic) and [Gemini CLI](https://geminicli.com/docs/tools/web-search/) | Codex supports a prebuilt OpenAI results index and live search. Local chats normally use the cache, with live search available by default in full-access configurations. Gemini CLI uses Google Search. |

HTTP 202 in our [first measurement](2026-12-29-native-search.md) meant that the parser received no normal results page. The status alone cannot identify the cause, quota or duration. The collector skipped the next 36 DDG requests. The [runtime](../../../crates/za-web/src/search/native.rs) suspends an engine within one process for one minute after 202, 403, 429, 503 or a CAPTCHA.

## Which services add coverage

- [DuckDuckGo](https://duckduckgo.com/duckduckgo-help-pages/results/sources) says Bing supplies much of its conventional links and images. DDGS puts [DuckDuckGo](https://github.com/deedy5/ddgs/blob/main/ddgs/engines/duckduckgo.py), [Yahoo](https://github.com/deedy5/ddgs/blob/main/ddgs/engines/yahoo.py) and [Bing](https://github.com/deedy5/ddgs/blob/main/ddgs/engines/bing.py) in the same provider group. Multiple endpoints can improve availability. Repeated links from that group provide little additional evidence for ranking.
- [Brave](https://brave.com/search/api/), [Mojeek](https://docs.mojeek.com/), [Exa](https://exa.ai/mcp) and [Parallel](https://parallel.ai/learn/web-search-api) report operating their own indexes. [Tavily](https://help.tavily.com/articles/4262628172-data-sources-crawling-technical-behavior) also uses third-party indexes as a fallback. This review could not establish the full set of upstream sources for general [Firecrawl](https://docs.firecrawl.dev/features/search) searches.
- [Yandex Search API](https://yandex.cloud/ru/services/search-api) merits a separate Russian-language evaluation. The search type affects the corpus and ranking. Budget for [setup](https://yandex.cloud/ru/docs/search-api/quickstart) and [usage](https://yandex.cloud/ru/docs/search-api/pricing). [SerpApi](https://serpapi.com/yandex-search-api) offers intermediary access to Yandex results.
- Older integration lists include [Bing Search APIs](https://learn.microsoft.com/en-us/lifecycle/announcements/bing-search-api-retirement), retired in August 2025. [Google Custom Search JSON API](https://developers.google.com/custom-search/v1/overview) is closed to new customers.

## Direct tests without credentials

The tests ran outside `bfg` on one network connection with no accounts or paid calls. Only public queries from the [test set](../../../crates/zero-agent/tests/skills/search.tsv) were sent. The initial check used the Russian query about Python exception handling. [Exa MCP](https://exa.ai/mcp) reported a quota error inside a successful protocol response. [Parallel MCP](https://parallel.ai/mcp) and [Tavily Search](https://docs.tavily.com/documentation/keyless) returned HTTP 429. We stopped at each limit. [Firecrawl MCP](https://docs.firecrawl.dev/quickstarts/windsurf) found the Python documentation at its agent endpoint `https://mcp.firecrawl.dev/v2/mcp`. An earlier check of a different route, `/v2/mcp-search`, returned 401.

We selected the first RU/EN pair in each of four categories. The initial check was outside this sample. We called Firecrawl's `firecrawl_search` with `query` and `limit=5`, and [Mwmbl](https://developer.mwmbl.org/) with `GET /api/v2/search/?q=…`. We took up to five results in provider order, waiting 2 and 1.5 seconds between calls to each service respectively. Timings include response parsing and exclude MCP session setup and pauses.

| Provider | Nonempty result sets | Expected URL in top five RU | EN | Median |
|---|---:|---:|---:|---:|
| Firecrawl MCP | 8/8 | 3/4 | 4/4 | 1,654 ms |
| Mwmbl API v2 | 6/8 | 0/4 | 2/4 | 412.5 ms |

Every match ranked first. In the [TSV](../../research/2026-12-29-search-providers.tsv), zero in a position column means that no expected URL appeared in the first five results. Query IDs and [matching rules](../../../crates/zero-agent/tests/skills/evaluation.rs) follow the first study. The host must match the specified domain or a subdomain, and the path must start with the listed prefix.

Neither service returned `kernel.org` in the first five results for the Russian query about the stable Linux kernel. In English, Firecrawl found `www.kernel.org` and Mwmbl scored a hit for `lore.kernel.org`. A mailing list archive may lack the current release information. URL matches alone cannot establish freshness, accuracy or an advantage over DDG. [Firecrawl](https://docs.firecrawl.dev/rate-limits) limits free usage per IP daily. [Mwmbl](https://developer.mwmbl.org/terms/) allows 1,000 anonymous requests per month at one per second. Review content usage terms before storing results.

## Next checks for ZeroAgent

1. Track endpoint availability separately from result provenance. When [merging lists](../../../crates/za-web/src/search/native/fusion.rs), count one contribution per URL per known index family. Keep all provider labels. Verify the claim against the document.
2. Test Firecrawl as an explicitly allowed backup for general web search. Compare Yandex Search API and Brave on Russian queries when credentials are available. Preserve the authorized recipient list across task resumes.
3. Distinguish empty results, CAPTCHA, temporary throttling, quota exhaustion and errors inside successful MCP responses. Respect `Retry-After`, share suspension times across instances using the same profile and combine concurrent identical requests within the same project access scope.
4. Start package searches with registries and scholarly searches with specialist catalogs. Index verified project documents with URLs, retrieval dates, access scope and freshness checks for version queries. Keep web provenance and untrusted status in ZeroAIMemory.
5. Repeat with new paired topics on different days. Measure availability, primary source retrieval, citation support for the requested fact, freshness, latency and request count separately. Compare quality on paired successes and report failures separately.
