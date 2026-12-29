# Откуда агенты получают веб-выдачу и что делать при отказе DuckDuckGo

29 декабря 2026 года · [English](../en/research/2026-12-29-search-providers.md) · [Первый замер ZeroAgent](2026-12-29-native-search.md) · [Измерения по запросам](2026-12-29-search-providers.tsv)

**Основная уязвимость текущей схемы — один источник общего веб-поиска.** В [режиме native](../adr/0008-native-search.md) GitHub ищет репозитории, Crossref ищет публикации. Если DuckDuckGo недоступен, ни один из этих источников не обязан находить справку о версии пакета или страницу документации. Сначала нужно расширить охват, затем сравнивать качество ранжирования. Настройки и получатели запросов в этом исследовании не менялись.

## Как решают задачу другие проекты

| Система | Как устроен поиск |
|---|---|
| [Open WebUI](https://docs.openwebui.com/features/web-search/) и [DDGS](https://github.com/deedy5/ddgs) | В Open WebUI настройка `duckduckgo` обозначает DDGS. Библиотека умеет искать через Bing, Brave, DuckDuckGo, Google, Grokipedia, Mojeek, Startpage, Yahoo, Яндекс и Wikipedia. Фактический набор зависит от конфигурации. [Код DDGS](https://github.com/deedy5/ddgs/blob/main/ddgs/ddgs.py) выбирает кандидатов, учитывает приоритет, запускает запросы параллельно и помечает поставщиков, уже вернувших результаты. |
| [Vane, ранее Perplexica](https://github.com/ItzCrazyKns/Vane) | Поставляется вместе с SearXNG или подключается к своему экземпляру. Доступность внешних систем зависит от конфигурации и исходящего адреса сервера. |
| [SearXNG](https://docs.searxng.org/dev/engines/online/duckduckgo.html) | Поддерживает HTML и Lite. [Общий обработчик](https://github.com/searxng/searxng/blob/master/searx/search/processors/abstract.py) умеет временно исключать источник. [Настройки паузы](https://docs.searxng.org/admin/settings/settings_search.html) допускают исключения. Например, [адаптер DDG](https://github.com/searxng/searxng/blob/master/searx/engines/duckduckgo.py) для некоторых CAPTCHA явно передаёт нулевую паузу. |
| [DuckDuckGo MCP Server](https://github.com/nickclyde/duckduckgo-mcp-server#search-backend) | Ограничивает частоту запросов. При HTTP 202 или 403 в автоматическом режиме может попробовать другой HTTP-клиент, если установлен дополнительный компонент. При повторном отказе сообщает о блокировке. Это остаётся один поставщик. |
| [OpenCode](https://opencode.ai/docs/websearch) | Exa, Firecrawl, Parallel, Tavily, TinyFish и дополнительные варианты при подключённом аккаунте. При случайном выборе и отказе переключается на другой сервис. Для ограничения частоты учитывает `Retry-After` или ждёт 60 секунд до повторного использования источника. Для исчерпанной квоты и ошибки сервиса пауза 15 минут. Явно выбранный сервис не заменяет. |
| [GPT Researcher](https://docs.gptr.dev/docs/gpt-researcher/search-engines) | По умолчанию использует Tavily. Можно последовательно подключать несколько источников, включая arXiv, OpenAlex и Semantic Scholar. |
| [OpenClaw](https://docs.openclaw.ai/tools/web) | Поддерживает поиск на стороне поставщика модели и отдельные службы, в том числе Brave, Exa, Perplexity, Tavily и SearXNG. Доступность ключа и явный выбор влияют на маршрут. |
| [Codex](https://developers.openai.com/codex/config-basic) и [Gemini CLI](https://geminicli.com/docs/tools/web-search/) | У Codex есть индекс ранее собранных результатов OpenAI и режим живого поиска. По умолчанию для локального диалога используется кэш, при полном доступе возможен живой поиск. Gemini CLI вызывает Google Search. |

HTTP 202 в нашем [первом замере](2026-12-29-native-search.md) означает, что парсер не получил обычную выдачу. По одному статусу нельзя установить причину, точную квоту или срок ограничения. Тогда сборщик сам пропустил 36 последующих запросов к DDG. В [рабочем коде](../../crates/za-web/src/search/native.rs) после 202, 403, 429, 503 и CAPTCHA действует минутная пауза в пределах процесса.

## Какие источники действительно добавляют покрытие

- [DuckDuckGo](https://duckduckgo.com/duckduckgo-help-pages/results/sources) сообщает, что значительную часть обычных ссылок и изображений получает от Bing. DDGS присваивает [DuckDuckGo](https://github.com/deedy5/ddgs/blob/main/ddgs/engines/duckduckgo.py), [Yahoo](https://github.com/deedy5/ddgs/blob/main/ddgs/engines/yahoo.py) и [Bing](https://github.com/deedy5/ddgs/blob/main/ddgs/engines/bing.py) одну группу. Разные адреса могут повысить доступность, но совпадение ссылок внутри группы даёт мало оснований повышать оценку.
- [Brave](https://brave.com/search/api/), [Mojeek](https://docs.mojeek.com/), [Exa](https://exa.ai/mcp) и [Parallel](https://parallel.ai/learn/web-search-api) заявляют собственные индексы. [Tavily](https://help.tavily.com/articles/4262628172-data-sources-crawling-technical-behavior) также использует внешние индексы в качестве резерва. Полный состав источников обычной выдачи [Firecrawl](https://docs.firecrawl.dev/features/search) здесь не установлен.
- Для русского языка стоит отдельно оценить [Yandex Search API](https://yandex.cloud/ru/services/search-api). Тип поиска влияет на базу и ранжирование. Нужны [подключение](https://yandex.cloud/ru/docs/search-api/quickstart) и [учёт расходов](https://yandex.cloud/ru/docs/search-api/pricing). [SerpApi](https://serpapi.com/yandex-search-api) даёт доступ к выдаче Яндекса через посредника.
- В старых списках интеграций встречаются [Bing Search APIs](https://learn.microsoft.com/en-us/lifecycle/announcements/bing-search-api-retirement), закрытые в августе 2025 года. [Google Custom Search JSON API](https://developers.google.com/custom-search/v1/overview) закрыт для новых клиентов.

## Прямая проверка без ключей

С одного сетевого подключения, вне `bfg`, без аккаунтов и платных вызовов. Отправлялись только открытые строки из [набора запросов](../../crates/zero-agent/tests/skills/search.tsv). На этапе проверки доступа использовался русский запрос о документации Python по обработке исключений. [Exa MCP](https://exa.ai/mcp) вернул ошибку лимита внутри успешного ответа протокола. При проверке [Parallel MCP](https://parallel.ai/mcp) и [Tavily Search](https://docs.tavily.com/documentation/keyless) получили HTTP 429. Повторов после ограничения не было. [Firecrawl MCP](https://docs.firecrawl.dev/quickstarts/windsurf) выдал ссылку на документацию Python. Для него использовался адрес для агентов `https://mcp.firecrawl.dev/v2/mcp`. Первоначальная проверка другого маршрута `/v2/mcp-search` вернула 401.

Взяли первую пару RU/EN каждой из четырёх категорий, пропустив калибровочный запрос. Для Firecrawl вызывали `firecrawl_search` с `query` и `limit=5`. Для [Mwmbl](https://developer.mwmbl.org/) — `GET /api/v2/search/?q=…`. Оставляли до пяти результатов в исходном порядке. Между вызовами одной службы выдерживали 2 и 1,5 секунды соответственно. Замеряли время запроса с чтением и разбором ответа без открытия сеанса MCP и пауз.

| Источник | Непустые ответы | Нужный адрес в первой пятёрке RU | EN | Медиана |
|---|---:|---:|---:|---:|
| Firecrawl MCP | 8/8 | 3/4 | 4/4 | 1 654 мс |
| Mwmbl API v2 | 6/8 | 0/4 | 2/4 | 412,5 мс |

Все совпадения были на первом месте. В [TSV](2026-12-29-search-providers.tsv) ноль в поле позиции означает, что среди первых пяти ссылок нет нужного адреса. Идентификаторы и [правило совпадения](../../crates/zero-agent/tests/skills/evaluation.rs) те же, что в первом замере. Подходит указанный домен или поддомен с заданным началом пути.

На русском запросе о стабильном ядре Linux ни одна служба не вернула `kernel.org` в пятёрке. На английском Firecrawl нашёл `www.kernel.org`, Mwmbl получил балл за `lore.kernel.org`. Архив рассылок может не содержать ответа о текущем релизе. Соответствие адресу не доказывает актуальность, правильность ответа или превосходство над DDG. Для [Firecrawl](https://docs.firecrawl.dev/rate-limits) бесплатная квота ограничена по IP в сутки. Для [Mwmbl](https://developer.mwmbl.org/terms/) анонимный лимит составляет 1 000 запросов в месяц и один в секунду. Для сохранения выдачи нужно отдельно учитывать условия использования материалов.

## Что проверить в ZeroAgent следующим

1. Разделить доступность адреса и происхождение результатов. В [слиянии списков](../../crates/za-web/src/search/native/fusion.rs) давать совпавшей ссылке один вклад от известной группы индексов. Сохранять названия всех поставщиков. Проверять утверждение по документу.
2. Для общего поиска проверить Firecrawl как отдельный разрешённый резерв. Для русского языка отдельно сравнить Yandex Search API и Brave при наличии ключей. Согласованный набор получателей должен сохраняться и при продолжении задачи.
3. Различать пустой ответ, CAPTCHA, временное ограничение, исчерпание квоты и ошибку внутри успешного ответа MCP. Учитывать `Retry-After`, делить время ожидания между экземплярами одного профиля и объединять одинаковые одновременные запросы с учётом прав проекта.
4. Для пакетов начинать с реестров, для публикаций с профильных каталогов. Подключить индекс проверенных документов проекта с URL, датой чтения, правами доступа и контрольной проверкой свежести для версий. Сохранять в ZeroAIMemory происхождение фрагментов и статус недоверенного веб-содержимого.
5. Сравнить на новых парных темах в разные дни. Раздельно измерять доступность, наличие первоисточника, подтверждение конкретного ответа цитатой, свежесть, задержку и расход запросов. Сравнивать только те запросы, где оба варианта работали, и отдельно публиковать долю отказов.
