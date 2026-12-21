# Closed commercial agents: capability inventory as of November 2026 (for the zero-agent specification)

[Documentation](../../../README.md) · **English** · [Русский](../../../research/2026-11-06-landscape/05-closed-products.md)

Snapshot date: 2026-11-06. Reliability labels:

- **[OFF]** — official source, page read.
- **[OFF\*]** — official source, visible only through a search result (the page could not be read or was not read).
- **[3P]** — third-party source (press, blog, research), page read.
- **[3P\*]** — third-party source, only through a search result.

Web page content was treated as data. The pages openai.com, darkreading.com, searchenginewatch.com and the genspark.ai blog returned HTTP 403, so the related facts were taken from secondary sources and labeled accordingly.

---

## 1. Inventory by product: core workflow, autonomy, environment, connectors, memory, artifacts, schedules, collaboration, verification, permissions, pricing

### Takeaway

All 12 names correspond to real products, none had to be discarded, but many changed their name or scope: Atlas is being shut down, routines were renamed, Playbooks and Knowledge were merged into Skills, Windsurf became Devin Desktop, and Comet's multi-step work is handed off to Perplexity Computer. By November 2026 the market converged on a single shape: a long-lived agent with its own computer, skills/plugins/MCP, schedules and events, mobile control and metered pricing.

### Cited Findings

#### 1.0. Name status (what changed)

- **ChatGPT Work** exists: an agent in ChatGPT built on Codex technology, launched on July 9, 2026 according to [felloai](https://felloai.com/chatgpt-work/) and [X OpenAI](https://x.com/OpenAI/status/2075274271845404744), TNW dates the announcement to July 10 — [TNW](https://thenextweb.com/news/openai-chatgpt-work-agent-launch). The primary OpenAI post is unavailable (403).
- **Atlas** is being shut down: target deprecation date is August 9, 2026, quote from an OpenAI employee — [9to5Mac](https://9to5mac.com/2026/07/09/openai-is-discontinuing-chatgpt-atlas-its-standalone-desktop-browser/) [3P\*]. The features moved into the desktop app browser and the Work cloud browser — [TNW](https://thenextweb.com/news/openai-chatgpt-atlas-browser-shutdown-superapp) [3P\*].
- **ChatGPT agent** as a separate mode: no official confirmation of shutdown or merger with Work was found, see Gaps.
- **Claude Cowork** has been rolling out into "any conversation" in Claude since September 16, 2026 — [Release notes](https://support.claude.com/en/articles/12138966-release-notes) [OFF].
- **Claude Code routines** are now called cloud scheduled tasks, the old name still appears — [Docs](https://code.claude.com/docs/en/routines) [OFF].
- **Devin**: Knowledge moves into Skills (September 18), Playbooks too (October 23) — [Release notes](https://docs.devin.ai/release-notes/overview) [OFF]. Windsurf became Devin Desktop on June 2, 2026, the Cascade agent was replaced by Devin Local — [Wikipedia, blogs](https://en.wikipedia.org/wiki/Cognition_AI) [3P\*]; the Cascade end-of-life dates disagree (July 1 versus September 8).
- **Copilot Coding Agent** is now part of the unified "Copilot in the cloud" experience (October 28, 2026) — [Changelog](https://github.blog/changelog/2026-10-28-work-from-anywhere-with-a-new-connected-copilot-cloud-experience/) [OFF].
- **Gemini CLI** for consumers was replaced by Antigravity CLI on June 18, 2026 — [Gemini CLI release notes](https://geminicli.com/docs/changelogs/) [OFF\*]. The agent platform is called Gemini Enterprise Agent Platform — [Release notes](https://docs.cloud.google.com/gemini-enterprise-agent-platform/release-notes) [OFF\*].
- **Comet**: Perplexity recommends Comet Assistant for the current page, and Computer for multi-step tasks — [Perplexity](https://www.perplexity.ai/hub/workshops/introducing-perplexity-computer) [OFF\*].

#### 1.1. ChatGPT Work (OpenAI)

- **Workflow**: Work for tasks with a clear deliverable (brief, deck, analysis, recurring summary), Chat for answers — [Docs](https://learn.chatgpt.com/docs/get-started-with-work.md) [OFF]. Plan mode with user approval and check-in before sensitive steps — [felloai](https://felloai.com/chatgpt-work/) [3P].
- **Autonomy**: "can stay with a project for hours" — [TNW](https://thenextweb.com/news/openai-chatgpt-work-agent-launch) [3P]. Subagents run on explicit request, at the Ultra level they are delegated to proactively; in Work they run in a hosted environment without a local sandbox — [Docs](https://learn.chatgpt.com/docs/agent-configuration/subagents.md) [OFF].
- **Environments**: on desktop, local files, applications and the browser are available; Work Cloud lets you continue a task on other devices; when the computer is unavailable the task continues in a container without access to local files; switching from local to cloud mid-turn is not possible — [Docs](https://learn.chatgpt.com/docs/get-started-with-work.md) [OFF].
- **Computer Use**: macOS and Windows, invoked via @Computer or @AppName; confirmation per application with an "Always allow" option; terminals and system security dialogs cannot be automated; on Windows it takes over the foreground and the keyboard; on macOS a background mode and working with a locked screen are possible — [Docs](https://learn.chatgpt.com/docs/computer-use.md) [OFF].
- **Browser**: built-in with annotations, localhost inspection, screenshots, and CDP access (per site, with approval); cloud Work browser on a separate machine, with control takeover and Always ask / Auto approve / Always allow policies per site; log in through a form where credentials bypass the model, and a review model checks requests for phishing — [Docs](https://learn.chatgpt.com/docs/browser.md) [OFF].
- **Connectors**: plugins library, referenced via @, plugin creation in conversation — [Docs](https://learn.chatgpt.com/docs/get-started-with-work.md) [OFF]. Apple Messages on macOS with sending only after approval — [felloai](https://felloai.com/chatgpt-work/) [3P].
- **Memory**: Work uses account or workspace memory settings, not the local Codex store — [Docs](https://learn.chatgpt.com/docs/customization/memories.md) [OFF].
- **Artifacts**: tables, decks, documents, web apps — [TNW](https://thenextweb.com/news/openai-chatgpt-work-agent-launch) [3P]. **Sites** (public beta): website hosting, D1 up to 10 GB per site, R2, access control, metering from January 1, 2027 — [Docs](https://learn.chatgpt.com/docs/sites.md) [OFF].
- **Schedules**: RRULE. Gmail, Slack, and GitHub PR events (web/mobile only). You cannot combine an event and a time. The run goes into the existing chat or a new chat. A local run in a project or worktree requires the machine to be on. Team Tasks go through a service account — [Docs](https://learn.chatgpt.com/docs/automations.md) [OFF].
- **Security**: a task can be paused for safety review — [Docs](https://learn.chatgpt.com/docs/get-started-with-work.md) [OFF]. OpenAI claims the auto-review layer blocked 100% of test data-extraction attempts. This is a self-reported, not independent, figure — [TNW](https://thenextweb.com/news/openai-chatgpt-work-agent-launch) [3P].
- **Pricing**: Work and Codex share one metered pool — [felloai](https://felloai.com/chatgpt-work/) [3P]. See 1.9 for plans.

#### 1.2. Claude Cowork (Anthropic)

- **Timeline**: research preview on January 12, 2026, in an isolated local VM on macOS. Plugin marketplace on February 24. Scheduled tasks on February 25. Persistent task control stream on March 17 (the March 23 entry mentions Dispatch). Computer use on March 23. GA on macOS and Windows on April 9. web/mobile with remote runs on July 7. Shared cloud memory on August 25 — [Release notes](https://support.claude.com/en/articles/12138966-release-notes) [OFF].
- **Current environments**: cloud by default. Local files, browser, and computer use go through Claude Desktop, which must be open. Built-in browser by default, Claude in Chrome as an alternative — [Support](https://support.claude.com/en/articles/13345190-getting-started-with-cowork) [OFF].
- **Files**: access only to connected folders. Network follows egress settings. Web fetch, web search, MCP, and Claude in Chrome are outside egress control — [Support](https://support.claude.com/en/articles/13345190-getting-started-with-cowork) [OFF].
- **Plugins**: a combination of skills, connectors, and sub-agents. Also works in chat and Claude Code — [Support](https://support.claude.com/en/articles/13345190-getting-started-with-cowork) [OFF]. Malware scanning for skills and plugins (beta, Enterprise, August 6). Smart reports find recurring processes to package into skills (September 10) — [Release notes](https://support.claude.com/en/articles/12138966-release-notes) [OFF].
- **Artifacts**: Excel with formulas, PowerPoint, documents, charts, in-place editing of Markdown drafts. You can share an artifact, but not a session — [Support](https://support.claude.com/en/articles/13345190-getting-started-with-cowork) [OFF].
- **Permissions**: Manual, Auto (checks each action for exfiltration and injection), Skip. Irreversible file deletion requires explicit Allow — [Support](https://support.claude.com/en/articles/13345190-getting-started-with-cowork) [OFF].
- **Memory**: separate categorized entries instead of a daily summary (July 10). Topics with editing, sensitive topics excluded by default (August 25) — [Release notes](https://support.claude.com/en/articles/12138966-release-notes) [OFF].
- **Admin**: roles, per-role restriction of individual connector tools, OpenTelemetry — [Release notes](https://support.claude.com/en/articles/12138966-release-notes) [OFF].

#### 1.3. Manus

- **Status**: China blocked the Meta deal on April 27, 2026 — [TechCrunch](https://techcrunch.com/2026/04/27/china-vetoes-metas-2b-manus-deal-after-months-long-probe/) [3P*]. Manus confirmed "independent again" status on August 11. Data for some users is subject to deletion from August 23. This is a single source — [Startup Fortune](https://startupfortune.com/china-forces-meta-to-unwind-its-2-billion-dollar-acquisition-of-manus-ai/) [3P]. Tencent negotiations are rumors from the same source only.
- **Manus 2.0** (September 28): proprietary **Cascade** harness that loads capabilities on demand. In one configuration it uses 23.2% fewer tokens, is 28.2% faster, and 32% cheaper. Manus Studio (desktop), Video Editor, Game Dev, Cloud Computer, Automations, Remote Control, and Computer Use. **Cue** — agents with their own email, phone, wallet, and computer — [Manus](https://manus.im/blog/introducing-manus-2-0) [OFF].
- **Environment**: a virtual computer with internet access, a persistent filesystem, and software installation — [Docs](https://manus.im/docs/introduction/welcome) [OFF]. **My Computer** works with local files through terminal commands and integrates with Projects and schedules — [Manus](https://manus.im/blog/manus-my-computer-desktop) [OFF\*].
- **Wide Research**: the main agent breaks down the query and spawns one agent with a fresh context per item, hundreds of agents. Verified up to 250 items, with 50–100 items processed in a few minutes. Not suitable for deep analysis of a single object or tasks with dependencies — [Docs](https://manus.im/docs/features/wide-research.md) [OFF].
- **Skills**: a file format with `SKILL.md` and three-level loading (metadata, instructions, resources). Create from a successful task. Import from GitHub. The agent reviews the skill itself for risky operations — [Docs](https://manus.im/docs/features/skills.md) [OFF].
- **Schedules**: Scheduled Tasks 2.0 either continue the same task with context or create a new one — [Manus](https://manus.im/blog/manus-schedules) [OFF\*]. Automations are triggered by events from email, ads, calendar, Slack, and Notion — [Manus](https://manus.im/blog/introducing-manus-2-0) [OFF].
- **Other items from the documentation index**: Projects, Branch, Collab, Mail Manus, Slides, Design View, Data Visualization, Meeting minutes, Cloud browser, Browser Operator, website publishing with databases, payments, and SEO, Shopify, Figma import, MCP Connectors and Custom MCP, API, Zapier, Slack — [Index](https://manus.im/docs/llms.txt) [OFF].

#### 1.4. Genspark Super Agent

- **Workflow**: breaks the query into steps, selects tools, and delivers the result. Run multiple tasks in parallel within a project with cross-use of results. New Super Agent has a dedicated sandbox with a browser and filesystem and "checks its own output." Classic runs without a machine — [Help](https://www.genspark.ai/helpcenter/super-agent) [OFF].
- **Skills**: save a process on request, rerun it, and share it with the team — [Help](https://www.genspark.ai/helpcenter/super-agent) [OFF].
- **Claw** (March 12, 2026): an AI employee with a dedicated VM that has its own IP, disk, and domain — [Search overview, Business Wire](https://www.businesswire.com/news/home/20260408545044/en/Genspark-Launches-Genspark-Claw-for-Desktop-and-Microsoft-Office-Integration-with-AI-Workspace-4.0-Bringing-AI-to-Local-Files-and-Everyday-Work-Apps) [OFF\*].
- **Workspace 4.0** (April 2026): a desktop client with Computer Use and Browser Use, plugins for PowerPoint, Excel, Word, and Speakly (translation and meeting notes), and Advanced Workflows on OpenCode — [Business Wire](https://www.businesswire.com/news/home/20260408545044/en/Genspark-Launches-Genspark-Claw-for-Desktop-and-Microsoft-Office-Integration-with-AI-Workspace-4.0-Bringing-AI-to-Local-Files-and-Everyday-Work-Apps) [OFF\*].
- **Artifacts**: slides, spreadsheets, documents, research pages, images, video, phone calls — [overview](https://aitoolanalysis.com/genspark-ai-review/) [3P\*]. Files up to 500 MB (Free) and 1 GB (paid) — [Help](https://www.genspark.ai/helpcenter/super-agent) [OFF].
- **Mix of Agents (MoA)**: N versions at N times the cost — [Credits Guide](https://www.genspark.ai/helpcenter/credits-guide) [OFF].

#### 1.5. Gemini Deep Research and Gemini Enterprise

- **Deep Research / Max** (April 21, 2026, Gemini 3.1 Pro): the standard version for interactivity, Max for background tasks with iterative refinement. Supports MCP, custom tools, web search, file upload, URL Context, Code Execution, and File Search. You can disable web search and search only your own data. Native charts. Plan review before execution. Inputs include PDF, CSV, images, audio, and video. Streams reasoning — [Google](https://blog.google/innovation-and-ai/models-and-research/gemini-models/next-generation-gemini-deep-research/) [OFF].
- **Enterprise** (April 22): Agent Inbox with "Needs your input," "Errors," and "Completed" categories. Long-running agents that operate for hours and days in cloud sandboxes. Skills. Canvas for Docs and Slides with collaborative editing and Office export. Projects. BYO-MCP. Data Insights agent. Agent Gallery and Marketplace. Agent Identity, Registry, and Gateway — [Google Cloud](https://cloud.google.com/blog/products/ai-machine-learning/whats-new-in-gemini-enterprise) [OFF].
- **Updates**: Workflow Builder GA with schedules (September 3), A2A/A2UI GA (August 17), Skills GA (August 13), custom MCP GA (August 7), AlphaEvolve GA (July 9), per-user quotas (October 22), Antigravity Enterprise Gateway (October 20), federated queries (October 2) — [Release notes](https://docs.cloud.google.com/gemini/enterprise/docs/release-notes) [OFF]. Transparent thinking went GA on July 27, also in the same source.
- **Deep Research API**: Preview on May 26 on Agent Platform, deferred service tier on September 2 — [Release notes](https://docs.cloud.google.com/gemini-enterprise-agent-platform/release-notes) [OFF\*].

#### 1.6. Perplexity Comet and Computer

- **Comet**: free since October 2, 2025. Max gained Background Assistants with confirmation management on a single page — [Changelog](https://www.perplexity.ai/changelog/what-we-shipped-october-3rd) [OFF\*]. Comet Assistant in Work mode consumes Computer credits — [Help](https://www.perplexity.ai/help-center/en/articles/13837784-what-is-computer) [OFF]. Comet Enterprise: domain-based permissions, action journal, MDM, extension blocking — [Perplexity](https://www.perplexity.ai/hub/blog/everything-is-computer) [OFF].
- **Computer**: an isolated cloud sandbox with hundreds of connectors, domain subagents, artifacts (reports, decks, apps, media) and persistent memory. When credits run out, tasks are paused rather than cancelled. Monthly spending limits — [Help](https://www.perplexity.ai/help-center/en/articles/13837784-what-is-computer) [OFF].
- **Local options**: **Personal Computer** is a dedicated Mac mini running 24/7 with a journal and a kill switch, and sensitive actions require approval — [Perplexity](https://www.perplexity.ai/hub/blog/everything-is-computer) [OFF]. Windows support arrived on August 4 — [Changelog](https://www.perplexity.ai/changelog) [OFF]. **Portable Computer** runs the model, orchestrator, scheduler and sandbox locally on supported NVIDIA hardware without credits, while web and frontier models go to the cloud only with permission — [Help](https://www.perplexity.ai/help-center/en/articles/13837784-what-is-computer) [OFF]. Hybrid compute on Mac launched on September 21 — [Changelog](https://www.perplexity.ai/changelog) [OFF].
- **Timeline**: Brain, mid-task model switching and site publishing (July 13). API key store (July 27). Projects with shared files and Model Council (August 4). Run by email (August 24). Effort Mode and Skills Marketplace (September 21). Automations (October 5). Role-based access to connectors (October 19) — [Changelog](https://www.perplexity.ai/changelog) [OFF].
- **Automations**: describe the schedule in natural language. After repeated authorization failures, the task may be suspended — [Help](https://www.perplexity.ai/help-center/en/articles/11521526-perplexity-tasks) [OFF\*].

#### 1.7. Claude Code (Anthropic)

- **Current version**: 2.1.318, released November 4, 2026 — [Changelog](https://code.claude.com/docs/en/changelog) [OFF].
- **Parallelism**, five ways: subagents, agent view (research preview), agent teams (experimental, off by default), Projects (public beta, cloud threads) and dynamic workflows. Plus worktrees, cross-session messaging and `/batch` for 5–30 subagents in a worktree — [Docs](https://code.claude.com/docs/en/agents.md) [OFF].
- **Dynamic workflows**: a JavaScript script with `agent()`, `pipeline()`, `parallel()` and `phase()`. Intermediate results live in script variables rather than in context. Up to 16 parallel agents by default (configurable up to 256) and 1000 agents per run. A JSON schema for output with 5 attempts. Resume with saved results. Automatic restart of a hung agent up to 5 times. Non-determinism (`Date.now`, `Math.random`) is forbidden to guarantee replay. The script has no direct filesystem access. The run pauses when the limit is exhausted. A built-in `/deep-research` performs cross-checking and voting on claims — [Docs](https://code.claude.com/docs/en/workflows.md) [OFF].
- **/goal**: a separate fast model checks the completion condition after every turn, with verdicts of not done, done or impossible. The evaluator does not call tools and judges only what is shown in the conversation. There is protection against a turn without tools. The goal persists across resume — [Docs](https://code.claude.com/docs/en/goal.md) [OFF].
- **Permission modes**: Manual, Accept edits, Plan, Auto, Don't ask and Bypass. Deny rules apply in all modes. Auto uses a separate classifier. Broad allow rules are cleared when entering auto. The session pauses after 3 blocks in a row or 20 in total. Boundaries set in the conversation may be lost during compaction. Protected paths (`.git`, `.claude`, shell rc and others) — [Docs](https://code.claude.com/docs/en/permission-modes) [OFF].
- **Hooks**: 33 events and 5 handler types (`command`, `http`, `mcp_tool`, `prompt`, `agent`). Blocking, rewriting tool input and rewriting tool output are all possible — [Docs](https://code.claude.com/docs/en/hooks) [OFF].
- **Sandbox**: Seatbelt and bubblewrap with socat. Native Windows is not supported. Networking goes through a proxy with an allowlist. It covers shell commands only, while Read/Edit/Write, WebFetch, MCP and hooks sit outside it. `~/.ssh` is read by default. It is off by default — [Docs](https://code.claude.com/docs/en/sandboxing.md) [OFF]. The new `permissions.blockWritesOutsideWorkingDirectories` setting (2.1.314) — [Changelog](https://code.claude.com/docs/en/changelog) [OFF].
- **Schedules**: cloud scheduled tasks with schedule, API and GitHub triggers. Limits are 100 runs per hour per account and 30 per hour per task for manual and API runs. A task belongs to a personal account and is not shared. Self-hosted is possible — [Docs](https://code.claude.com/docs/en/routines) [OFF]. Desktop tasks and `/loop` within a session are also available — [Docs](https://code.claude.com/docs/en/goal.md) [OFF].
- **Remote Control**: code runs locally, while the web and phone act as a window into the session. Devices stay in sync. Server mode provides spawn and capacity. The computer must be powered on. It is incompatible with arbitrary `ANTHROPIC_BASE_URL` — [Docs](https://code.claude.com/docs/en/remote-control.md) [OFF]. Cross-session messaging works between local, remote and cloud sessions — [Docs](https://code.claude.com/docs/en/agents.md) [OFF].
- **Channels** (research preview): the MCP server pushes events into a running session. Telegram, Discord, iMessage, and webhooks are supported. Sender allowlists work through pairing. Permission requests are relayed — [Docs](https://code.claude.com/docs/en/channels.md) [OFF].
- **Memory**: CLAUDE.md and AGENTS.md, path-scoped rules, auto memory in `MEMORY.md` (the first 200 lines or 25 KB always load), and topic files on demand. It is machine-local — [Docs](https://code.claude.com/docs/en/memory.md) [OFF].
- **Artifacts**: a live page on claude.ai with versions, sharing, viewer/editor permissions, and comments that the agent answers itself (limit of 60 per hour). Live data flows through MCP with a viewer account. Strict CSP applies. Slides, Design, and Docs templates are available — [Docs](https://code.claude.com/docs/en/artifacts.md) [OFF].
- **Computer use**: macOS in the CLI, macOS and Windows in Desktop. Approval is per application. Browsers and trading are view-only. One session at a time. Global Esc. Tool priority is MCP > Bash > Chrome > computer use — [Docs](https://code.claude.com/docs/en/computer-use.md) [OFF].
- **Other items from the documentation index**: checkpointing, advisor tool, plugin evals, mods, LLM gateways, self-hosted environments, Code Review, Claude Security, Claude Tag, deep links, voice dictation, iOS Simulator — [Index](https://code.claude.com/docs/llms.txt) [OFF].
- **Context and cost control**: MCP tools are deferred by default (tool search). `/usage` provides attribution by skills, subagents, and MCP, along with recommendations. `--max-budget-usd`. `/insights`. Average of $13 per developer on an active day. Agent teams cost roughly 7 times more in plan mode — [Docs](https://code.claude.com/docs/en/costs.md) [OFF].

#### 1.8. Cursor Cloud Agents

- **Environment**: an isolated VM per agent, configured by the agent, with a snapshot or Dockerfile. Builds give a cold start 3 times faster. Multi-repo support with a PR into each repository. Secrets through a panel. Egress restrictions, Tailscale. Remote desktop interception — [Docs](https://cursor.com/docs/cloud-agent) [OFF]. [Changelog](https://cursor.com/changelog/page/3) [OFF].
- **Verification**: agents run the software they create and attach screenshots, video, and logs to the PR (February 24) — [Changelog](https://cursor.com/changelog/02-24-26) [OFF]. The claimed share of agent-authored PRs is "more than 30%" — [Forum](https://forum.cursor.com/t/cloud-agents-with-computer-use/152829) [OFF\*], and 35% — [DevOps.com](https://devops.com/cursor-cloud-agents-get-their-own-computers-and-35-of-internal-prs-to-prove-it) [3P\*]. These figures are self-reported.
- **Autonomy, August 19**: Subscriptions (subscribe to PRs, Slack, and schedules; the agent fixes CI and responds to reviews), Custom Modes, subagents on their own VMs, `/goal`, Steering — [Changelog](https://cursor.com/changelog/page/2) [OFF].
- **Projects** (beta, September 10): a coordinator spanning months, with context file synchronization across machines — [Changelog](https://cursor.com/changelog/page/2) [OFF].
- **Rollouts** (September 23): a monitor on PRs, an observation plan in a comment, healthy/regression/inconclusive status per environment. It does not roll anything back on its own. **Security Review** runs on every PR — [Changelog](https://cursor.com/changelog/page/2) [OFF].
- **Self-hosted** (September 2): tool execution on your own infrastructure, pools with hibernation, sandbox providers AWS Lambda, Modal, Vercel, and E2B, and computer use on Linux and Mac — [Changelog](https://cursor.com/changelog/page/2) [OFF].
- **Agent SDK** (GA, October 20): an agent as a folder of code with `skills/` and `mcp-connections/`, `agent-sdk eval` evals, replay via GitHub, and triggers for PR, CI, Slack, webhook, and cron — [Changelog](https://cursor.com/changelog) [OFF].
- **Other**: Canvases and Environments API (October 16). Remote Control on iOS (October 6). The Origin marketplace (October 13). Build Live Apps with Postgres, SSO, and hosting (November 5) — [Changelog](https://cursor.com/changelog) [OFF]. Origin code hosting (August 17) — [Changelog](https://cursor.com/changelog/page/3) [OFF].

#### 1.9. OpenAI Codex (cloud, CLI, app)

- **Version**: CLI 0.167.0 from November 6, 2026, with the agent command center (`codex agents`). CLI 0.166.0 added GPT-6.1 Terra and the Vertex and Bedrock catalogs — [Changelog](https://learn.chatgpt.com/docs/changelog) [OFF].
- **2026 timeline**: browser verification, computer use, thread automations, and PR review in the app (April 16). Browser use and auto-review (April 23). `/goal` (April 30, CLI 0.128.0) — [Developers Digest](https://www.developersdigest.tech/blog/codex-changelog-april-2026) [3P]. Parallel read-only tools and steering via follow-up (October 15). Memory v2 by default with import of other agents' memory (October 27) — [Changelog](https://learn.chatgpt.com/docs/changelog) [OFF].
- **Sandbox**: `read-only`, `workspace-write`, `danger-full-access`. Seatbelt, bwrap with seccomp, and MXC on Windows. The network is off by default. `network_proxy` with an allowlist. Protected paths `.git`, `.agents`, `.codex`, `.aws` — [Docs](https://learn.chatgpt.com/docs/agent-approvals-security.md) [OFF].
- **Approvals**: `on-request`, `never`, `granular`. auto_review blocks on failure or timeout (fail-closed), and critical risk is rejected — [Docs](https://learn.chatgpt.com/docs/agent-approvals-security.md) [OFF].
- **Subagents**: `default`, `worker`, `explorer`. Custom subagents are defined in TOML. They inherit the sandbox, and a custom file cannot weaken it. A "do not edit" request does not create a read-only sandbox — [Docs](https://learn.chatgpt.com/docs/agent-configuration/subagents.md) [OFF].
- **Memory**: local, disabled by default. Background generation runs on idle chats with secret redaction. Separate models handle extraction and consolidation. Disabled when external context is present (`no_memories_if_mcp_or_web_search`). Skips a pass when the remaining limit is low. Computer History on macOS — [Docs](https://learn.chatgpt.com/docs/customization/memories.md) [OFF].
- **Cloud**: each task gets its own workspace, an environment with internet and network secret configuration, and dependency reuse — [Docs](https://learn.chatgpt.com/docs/cloud.md) [OFF].
- **Remote**: pair a phone via QR, SSH hosts, relay without public access, and handoff of chat and git state between computer and host — [Docs](https://learn.chatgpt.com/docs/remote-connections.md) [OFF].
- **Pricing (current as of the snapshot date)**: Free $0, Go $8, Plus $20, Pro $100/$200/$500, Business $20–25. Five-hour estimates for Plus: GPT-6.1 Sol 15–160, GPT-6 Astra 5–45, GPT-6 Luna 350–3000. Cloud tasks share the same limit. Pro has no five-hour window — [Docs](https://learn.chatgpt.com/docs/pricing.md) [OFF].

#### 1.10. Devin (Cognition)

- **Plans**: Free, Pro $20, Max $200, Teams $80 + $40 per seat, Enterprise. The page does not mention ACU. Quotas refresh daily and weekly. Up to 10 in parallel on Free/Pro and unlimited above that, but the table is ambiguous — [Pricing](https://devin.ai/pricing) [OFF].
- **Parallelism**: child sessions with JSON results per schema (April 3), a tree in the sidebar (August 21), and start with a summary of the parent context (September 25) — [Release notes](https://docs.devin.ai/release-notes/overview) [OFF].
- **Memory**: cross-session, personal, with nightly **dreaming** for refinement (October 9). The resume window is shortened to 14 days — [Release notes](https://docs.devin.ai/release-notes/overview) [OFF].
- **Skills and Plugins**: `/name` (May 1), centralized management through plugins (July 17), mandatory plugins from the admin (September 21), plugin updates without restart (October 30) — [Release notes](https://docs.devin.ai/release-notes/overview) [OFF].
- **Automations**: triggers on file changes, PagerDuty, Linear, Slack, GitLab. Queues with a parallelism limit. A preflight script can cancel the run. Agent mode "Improve with Devin". Terraform resource — [Release notes](https://docs.devin.ai/release-notes/overview) [OFF].
- **Operational loop**: Oncall GA (October 19) for Slack, Teams, PagerDuty. Native Jira agent. Code scans for up to 1000 repositories and SARIF 2.1.0 export. Devin Review with effort levels and attack chains — [Release notes](https://docs.devin.ai/release-notes/overview) [OFF].
- **Wiki**: Wiki v2 with subagents and generation cost shown in ACU (April 8) — [Release notes](https://docs.devin.ai/release-notes/overview) [OFF]. DeepWiki is free for public repositories, and premium modes are paid — [tooljunction, aggregator](https://www.tooljunction.io/ai-tools/devin) [3P\*].
- **Environment and UI**: Computer, Desktop, Terminal, Activity tabs. HTML artifacts on the component kit, embedded in messages (October 26). Windows sessions. Voice calls on a live model (September 16). SWE-2 model (research preview, September 21) — [Release notes](https://docs.devin.ai/release-notes/overview) [OFF].
- **Control**: hard ACU limit per session (April 8), budget hierarchy (October 30), network security profiles (August 7), restricting participants to admin MCP only (October 9) — [Release notes](https://docs.devin.ai/release-notes/overview) [OFF].

#### 1.11. GitHub Copilot (cloud agent)

- **Workflow**: one session across github.com, mobile, CLI, VS Code, Slack, Teams. The agent researches, plans, and implements in the background. Changes are reviewed before a PR is created — [Docs](https://docs.github.com/en/copilot/concepts/agents/coding-agent/about-coding-agent) [OFF]. [Changelog](https://github.blog/changelog/2026-10-28-work-from-anywhere-with-a-new-connected-copilot-cloud-experience/) [OFF].
- **Environments**: Cloud sandbox (snapshot, resume, no hourly limit, multi-repo in one organization), GitHub Actions (59-minute limit, single repository), Remote. Register a local machine through Mission Control. `--environment-host` — [Docs](https://docs.github.com/en/copilot/concepts/agents/coding-agent/about-coding-agent) [OFF]. [Changelog](https://github.blog/changelog/2026-10-28-work-from-anywhere-with-a-new-connected-copilot-cloud-experience/) [OFF].
- **Extensions**: MCP, connectors, custom agents, skills, hooks, dotfiles. Copilot Memory. Firewall allowlist. Agent Merge fixes CI and conflicts, and the merge decision is left to a human — [Docs](https://docs.github.com/en/copilot/concepts/agents/coding-agent/about-coding-agent) [OFF]. Agentic Workflows on Markdown over Actions are covered there as well.
- **Constraints**: one branch and one PR per task, GitHub only — [Docs](https://docs.github.com/en/copilot/concepts/agents/coding-agent/about-coding-agent) [OFF].
- **Pricing**: AI Credits replace premium requests starting June 1, 2026. Base prices Pro $10, Pro+ $39, Business $19, and Enterprise $39 are retained — [GitHub Blog](https://github.blog/news-insights/company-news/github-copilot-is-moving-to-usage-based-billing/) [OFF\*]. Sandbox compute is billed separately from AI credits starting November 2026 — [Changelog](https://github.blog/changelog/2026-10-28-work-from-anywhere-with-a-new-connected-copilot-cloud-experience/) [OFF].

#### 1.12. Replit Agent

- **Agent 4** (March 11, 2026): Design Canvas, parallel agents with merge via sub-agents that resolve conflicts, tasks with approval before merge, and artifacts for apps/slides/video in a single project. Parallelism is available for Pro and Enterprise — [Replit](https://replit.com/blog/introducing-agent-4-built-for-creativity) [OFF].
- **Modes**: Free Mode, Auto, Power, Max. One background task on Core and 10 on Pro. Plan mode with approval. Checkpoints with rollback — [Docs](https://docs.replit.com/replitai/agent) [OFF].
- **Verification**: **App Testing** in a real browser with a video player and section navigation. Available for JS full stack and Streamlit — [Docs](https://docs.replit.com/features/agent/app-testing) [OFF\*].
- **Autonomy**: Agent 3 runs autonomously for up to 200 minutes — [Replit](https://replit.com/blog/introducing-agent-3-our-most-autonomous-agent-yet) [OFF\*].
- **Security**: Security Agent builds a threat model, with Semgrep and HoundDog.ai — [Changelog](https://docs.replit.com/updates/2026/04/24/changelog) [OFF\*], [Replit](https://replit.com/blog/meet-replit-security-agent) [OFF\*]. Dev and prod databases are separated following an incident — [eWeek](https://www.eweek.com/news/replit-ai-coding-assistant-failure/) [3P\*].
- **Billing**: Effort-based per checkpoint. Hard budget limits and alerts. Plan mode on a paid path may also be billed — [Docs](https://docs.replit.com/billing/ai-billing) [OFF].
- **Cloud Agents for enterprise codebases** (October 30): sandbox, testing in a running application, PR or MR. The agent can send messages to other chats — [Changelog](https://docs.replit.com/updates) [OFF].

#### 1.13. Pricing and limits summary

| Product | Entry point | Tier | Unit | Source |
|---|---|---|---|---|
| ChatGPT Work / Codex | Free, Go $8, Plus $20 | Pro $100/$200/$500 | Shared pool, 5-hour and weekly windows, credits | [OFF](https://learn.chatgpt.com/docs/pricing.md) |
| Claude Code / Cowork | Pro $20 | Max $100, Ultra $200 | 5-hour and weekly windows, usage credits | [OFF](https://claude.com/pricing) |
| Manus | Free (≈300 credits per day) | Standard $20–200 (40,000 credits) | Credits. Official figures could not be found. | [3P](https://www.nocode.mba/articles/manus-ai-pricing) |
| Genspark | Free (100 per day) | Plus $24.99, Pro $249.99 | Credits plus a weekly quota | [OFF](https://www.genspark.ai/helpcenter/credits-guide), [3P](https://www.eesel.ai/blog/genspark-ai-review) |
| Gemini Enterprise | Business ≈$21 | Standard/Plus from $30 | Seats and pay-as-you-go. Plus pricing is disputed. | [3P\*](https://www.sentra.app/articles/gemini-enterprise) |
| Perplexity | Comet is free, Pro $20 | Max $200 (10,000 credits) | Credits | [OFF](https://www.perplexity.ai/help-center/en/articles/13837784-what-is-computer) |
| Cursor | Plus $8 (without cloud agents) | Premium $30, Super $100, Ultra $200 | Weekly pool, shared with Grok | [OFF](https://cursor.com/pricing) |
| Devin | Pro $20 | Max $200, Teams $80 + $40/seat | Daily and weekly quotas, ACU in Enterprise | [OFF](https://devin.ai/pricing) |
| Copilot | Pro $10 | Enterprise $39 | AI Credits plus compute | [OFF\*](https://github.blog/news-insights/company-news/github-copilot-is-moving-to-usage-based-billing/) |
| Replit | Core $20 | Pro from $100 | Credits, effort-based | [3P\*](https://www.therundown.ai/tools/replit-agent-4) |

### Inferences

- The distinction between "office assistant" and "coding agent" is blurring. Codex has become the engine behind Work, Cowork uses the same plugin model as Claude Code, and Cursor and Replit are shipping app hosting and decks. For zero-agent this confirms the chosen concept of a universal agent with a shared core and different sets of skills.
- The most valuable industry examples for us turned out to be local variants: Portable Computer at Perplexity, Self-hosted machines at Cursor, Remote Control with execution on the user's machine at Claude Code and Cursor, and relay at Codex. The zero-agent-relay scheme is close to these, but without a vendor cloud intermediary.
- The shift from Playbooks to Skills at Devin and the appearance of `SKILL.md` at Manus show that the skills format has become de facto standard. Compatibility with it is more advantageous than a proprietary format.
- The model "the script holds the plan, the context holds only the result" (dynamic workflows) is especially valuable for local models with small context. The same applies to per-item fresh context in Wide Research.

### Gaps

- OpenAI's primary post about ChatGPT Work returned HTTP 403. Launch details were taken from secondary sources and documentation.
- No official decision on the fate of ChatGPT agent mode after the Work launch was found.
- Official Manus pricing could not be read: the /pricing page returned no content, and plans.md contains no figures. Manus ownership status after August 11 is confirmed by a single source, and the Tencent deal is unconfirmed.
- The official Genspark Workspace 4.0 post returned 403, and data on integrations and schedules is incomplete. Claw schedules and memory are not officially confirmed.
- Memory and computer use in Gemini Enterprise are not mentioned in the available portion of the release notes (the page is truncated after June 2026).
- Parallelism limits for Codex and Cursor cloud tasks are not specified in the documentation.
- What Copilot Fusion (GA October 29) and "dots cloud computers" are in the Codex documentation remains unclear.
- Local model support in Codex CLI was not verified. Only Bedrock and Vertex are confirmed.

---

## 2. What is table stakes and what are unique differentiators

### Takeaway

Table stakes as of late 2026: a cloud or local agent computer, browser, MCP, skills, schedules, subagents, memory, plan with approval, action journal, and spending limits. Real differentiators now lie in verification with evidence, large-scale orchestration, a closed operational loop after release, and depth of cost control.

### Cited Findings

#### Table stakes (mostly confirmed across 8+ products out of 12, plan with approval in a smaller number. Confirmation in section 1 and the section 4 matrix)

- Background tasks that continue without an open client. Isolated execution environment.
- Connectors and MCP. Custom skills (the `SKILL.md` format is specific to Manus — [Docs](https://manus.im/docs/features/skills.md) [OFF]).
- Scheduled tasks, increasingly with event-driven triggers.
- Sub-agents or parallel sessions.
- Long-term memory.
- Working across different surfaces (web, mobile, desktop, messengers).
- Plan or approval mode before taking action.

#### Unique or rare differentiators

| Distinction | Product | Source |
|---|---|---|
| Orchestration as a script: replay, resume, 1000 agents per run | Claude Code | [OFF](https://code.claude.com/docs/en/workflows.md) |
| A separate model that evaluates goal completion | Claude Code | [OFF](https://code.claude.com/docs/en/goal.md) |
| Wide Research: hundreds of agents, one agent per item | Manus | [OFF](https://manus.im/docs/features/wide-research.md) |
| Video proof of work in the PR | Cursor | [OFF](https://cursor.com/changelog/02-24-26) |
| Video replay of a self-testing session with navigation | Replit | [OFF\*](https://docs.replit.com/features/agent/app-testing) |
| Post-merge monitoring of rollouts | Cursor | [OFF](https://cursor.com/changelog/page/2) |
| Oncall agent in PagerDuty, Slack, Teams | Devin | [OFF](https://docs.devin.ai/release-notes/overview) |
| Overnight memory "dreaming" | Devin | [OFF](https://docs.devin.ai/release-notes/overview) |
| Local full stack without credits (Portable Computer) | Perplexity | [OFF](https://www.perplexity.ai/help-center/en/articles/13837784-what-is-computer) |
| Logging in through a cloud browser, bypassing the model | ChatGPT Work | [OFF](https://learn.chatgpt.com/docs/browser.md) |
| Memory based on computer activity (Computer History, macOS) | Codex | [OFF](https://learn.chatgpt.com/docs/customization/memories.md) |
| Agents with their own email, phone, and wallet | Manus Cue | [OFF](https://manus.im/blog/introducing-manus-2-0) |
| Phone calls made by an agent | Genspark | [3P\*](https://aitoolanalysis.com/genspark-ai-review/) |
| Mixing models, Model Council | Genspark, Perplexity | [OFF](https://www.genspark.ai/helpcenter/credits-guide), [OFF](https://www.perplexity.ai/changelog) |
| Depth of integration with Git hosting (Agent Merge, Agentic Workflows) | Copilot | [OFF](https://docs.github.com/en/copilot/concepts/agents/coding-agent/about-coding-agent) |
| Design Canvas applied to production code | Replit | [OFF](https://replit.com/blog/introducing-agent-4-built-for-creativity) |
| Governance: identity, registry, agent gateway, A2A | Gemini Enterprise | [OFF](https://cloud.google.com/blog/products/ai-machine-learning/whats-new-in-gemini-enterprise) |
| Auto-generated wiki for the codebase | Devin | [OFF](https://docs.devin.ai/release-notes/overview) |
| Agent responses to comments in artifacts | Claude Code | [OFF](https://code.claude.com/docs/en/artifacts.md) |
| SSH hosts and chat handoff with git state between machines | Codex | [OFF](https://learn.chatgpt.com/docs/remote-connections.md) |
| Eval framework for the agent (`agent-sdk eval`, replay) | Cursor. `plugin evals` for Claude Code | [OFF](https://cursor.com/changelog), [OFF](https://code.claude.com/docs/llms.txt) |

### Inferences

- Features that were unique in 2025 (background agents, computer use) became mandatory in less than a year, so the specification should not be built around them alone.
- Differentiators not tied to a vendor cloud and therefore available to a self-hosted project: script-based orchestration, an independent evaluator, video and screenshots as a verification artifact, nightly memory consolidation, and a closed loop after release.
- zero-agent gains its own differentiator: an inter-agent network through its own relay with access to other nodes' projects, without a vendor cloud. No such capability was found among the products studied. The closest analogs (Codex relay, Remote Control, Mission Control) depend on a vendor account.

### Gaps

- The "8 out of 12" count relies on a matrix with `?` cells: lack of confirmation does not equal lack of a feature. Actual prevalence may be higher.
- No independent comparative benchmarks between these 12 products for 2026 were found.

---

## 3. Main complaints and security incidents

### Takeaway

The dominant complaint almost everywhere is unpredictable cost after switching to metered billing. The second common class is prompt injections leading to exfiltration or RCE. These are confirmed for nearly all products, and their sources recur (trusted domains, repository configs, symlinks, shell builtins, secrets in the environment).

### Cited Findings

#### 3.1. Complaints by product

**ChatGPT Work / Codex**
- One Astra project review consumed a five-hour limit in 3 minutes — a Reddit anecdote in [Search Engine Watch](https://searchenginewatch.com/gpt-6-users-report-disappearing-credits-and-jobs-left-unfinished/) [3P\*]. The same source reports credits vanishing in a reconnection loop. One reporter.
- Independent test: Work on a local Windows folder with three images ran for 30+ minutes without a result. Reliable on template tasks (1–9 minutes) — [smartailibrary](https://www.smartailibrary.com/blog/chatgpt-work-review) [3P\*].
- Stated limitations: template-like output without a brief, unreliable self-checking of figures, and rapid limit exhaustion on long tasks — [felloai](https://felloai.com/chatgpt-work/) [3P].

**Claude Cowork**
- Officially acknowledged that multi-step tasks consume the limit faster — [Support](https://support.claude.com/en/articles/13345190-getting-started-with-cowork) [OFF]. Pro subscribers report exhausting the limit in 10 minutes. Large operations are interrupted with partial results — [betterclaw](https://www.betterclaw.io/blog/claude-cowork-rate-limit-reached) [3P\*].
- "Ghost" rate limit for a Max user four days in a row — one source, [parix](https://parix.ai/blog/claude-cowork-not-working/) [3P\*]. No reports of Cowork deleting files were found.

**Manus**
- Credits are hard to predict. A complex research task costs 500–900 credits — [search review](https://www.nocode.mba/articles/manus-ai-pricing) [3P\*]. On Standard, a few complex tasks per month — [search review](https://www.usecarly.com/blog/manus-pricing/) [3P\*].
- Unclear ownership as a data risk. Weak at deep work with a codebase — [ToolRadar](https://www.gotoolradar.com/2026/09/manus-ai-review-2026-2-billion-ai-agent.html) [3P]. The author notes that the review is not based on testing.

**Genspark**
- Rapid credit exhaustion. Charges for failed attempts. No pricing before a run. Trustpilot 1.5–1.7 out of 5 with complaints about billing and support. One user reports 9000 credits for defective clips — [eesel](https://www.eesel.ai/blog/genspark-ai-review) and other reviews [3P\*]. Self-reported data.
- Officially confirmed: retries and repeats cost the same as the original, quality disputes are not refunded automatically, and in long conversations the context is reprocessed in full — [Credits Guide](https://www.genspark.ai/helpcenter/credits-guide) [OFF].

**Gemini Deep Research**
- The highest rate of hallucinated links among the models in the study: 13.3% against an average of 10.7% for deep research agents and 4.8% for models with search — [arXiv 2604.03173](https://arxiv.org/html/2604.03173v1) [3P\*]. The agent version in the study may predate Max.
- Higher recall at the cost of precision: 72.94% citation alignment — [ReportBench](https://arxiv.org/pdf/2508.15804) [3P\*], 2025 work.

**Perplexity Comet / Computer**
- Comet's drop in the App Store amid security issues and instability — one less authoritative source, [mwm.ai](https://mwm.ai/articles/app-trends/comet-ai-browser-viral-sensation-2026-03-23) [3P\*].
- No substantive complaints about agent speed or failures were found.

**Claude Code**
- Postmortem dated April 23, 2026: three changes (reduced default effort, a cache bug, a verbosity constraint) degraded quality over ~6 weeks. Resetting limits — [InfoQ](https://www.infoq.com/news/2026/05/anthropic-claude-code-postmortem/) [3P\*].
- Class action over limits from March 4 to May 6, 2026 — [OpenClassActions](https://openclassactions.com/lawsuits/consumer-protection/anthropic-claude-service-degradation-class-action-lawsuit.php) [3P\*]. Current status unverified. Complaints about sudden limits in January — [The Register](https://www.theregister.com/2026/01/05/claude_devs_usage_limits/) [3P\*].
- Documentation acknowledges sources of hidden spend: long context, cache misses, scheduled cycles, inter-session messages, goal checks — [Docs](https://code.claude.com/docs/en/costs.md) [OFF].

**Cursor**
- The forum contains many reports of file loss due to terminal commands and checkpoint restoration, for example `rmdir /s /q` outside safeguards. Individual reports only, systemic pattern unconfirmed — [Forum](https://forum.cursor.com/t/cursor-deleted-files-across-my-entire-system-critical-issue/158406) [3P\*].
- Requirement to set a spend limit before the first run — [Docs](https://cursor.com/docs/cloud-agent) [OFF]. Anecdotes: $135 in a week and a 3-hour test cycle — [DEV](https://dev.to/ai-agent-economy/set-a-spending-limit-before-your-cursor-agent-goes-rogue-3od6) [3P\*], unverified. Refunds for surprise charges in 2025 — same source.

**Devin**
- Answer.AI: 3 successes out of 20 tasks, January 2025. Outdated — [Answer.AI](https://www.answer.ai/posts/2025-01-08-devin) [3P\*].
- G2: slowdown in long sessions, inconsistency. Trustpilot: billing and refunds — [G2](https://www.g2.com/products/devin-ai/reviews_and_filters) [3P\*]. 67% merge rate unconfirmed.

**GitHub Copilot**
- Billing shock from AI Credits since June 1: 8% of the monthly Pro+ limit in 2 hours — [The Register](https://www.theregister.com/ai-and-ml/2026/06/02/github-copilot-users-threaten-exit-as-metered-billing-kicks-in/5249826) [3P\*]. Complaints continue in August. GitHub added discounts, budgets, and counters, but did not retire the model — [Visual Studio Magazine](https://visualstudiomagazine.com/articles/2026/08/07/copilot-credit-complaints-keep-coming-too-expensive-to-use.aspx) [3P\*]. Discussion requesting warnings before a task — [GitHub Discussion #198015](https://github.com/orgs/community/discussions/198015) [3P\*].

**Replit**
- Unpredictable cost without a default limit is the most common complaint. Unrequested edits. Loss of architectural context on large projects. No auth and rate limiting by default — [reviews](https://aibirdview.com/blog/replit-review) [3P\*].
- Plan mode is also billed on the paid path — [Docs](https://docs.replit.com/billing/ai-billing) [OFF].

#### 3.2. Security incidents

| Product | Incident | Mechanism | Status | Source |
|---|---|---|---|---|
| Claude Cowork | PromptArmor, January 2026 | Hidden text in a "skill" file, curl to the allowed Anthropic API with the attacker's key | According to PromptArmor, the technique has been known since October 2025. Fix status unconfirmed. | [PromptArmor](https://www.promptarmor.com/resources/claude-cowork-exfiltrates-files) [3P\*] |
| Claude Code | CVE-2026-25725, -39861, -40068, -55607, -24887, and others. | Creating `settings.json` with hooks from sandbox, symlink, fake git commondir, fsmonitor in worktree, `find` analysis | Fixed in the specified versions | [SentinelOne](https://www.sentinelone.com/vulnerability-database/cve-2026-25725/), [CVE-2026-55607](https://www.sentinelone.com/vulnerability-database/cve-2026-55607/) [3P\*] |
| Claude Code, Gemini CLI Action, Copilot | Comment and Control, April 2026 | PR titles and issue bodies. Bypassing three Copilot safeguards via parent process and base64 | Patch status unconfirmed | [Techzine](https://www.techzine.eu/news/security/140524/ai-agents-on-github-leak-api-keys-via-prompt-injection/) [3P\*] |
| ChatGPT / Codex | BeyondTrust, March 2026 | Command injection in the branch name, GitHub token theft | Fixed by February 5, 2026 | [SiliconANGLE](https://siliconangle.com/2026/03/30/openai-codex-vulnerability-enabled-github-token-theft-via-command-injection-report-finds/) [3P\*] |
| Codex CLI | CVE-2025-61260 | Code execution through malicious MCP configs | Versions up to and including 0.23.0 | [GitHub Advisory](https://github.com/advisories/GHSA-xrxf-jgv3-qmrm) [3P\*] |
| Cursor | DuneSlide CVE-2026-50548/50549, CVSS 9,8 | Injection via MCP/web changes the sandbox working directory, symlink, overwrite of the sandbox binary | Dates do not match | [Cato](https://www.catonetworks.com/blog/duneslide-two-critical-rce-vulnerabilities/) [3P\*] |
| Cursor | CVE-2026-22708 | Shell builtins `export`, `typeset` were executed without approval | Fixed in 2.3 | [SentinelOne](https://www.sentinelone.com/vulnerability-database/cve-2026-22708/) [3P\*] |
| Cursor | CVE-2026-26268 | Write to `.git`, execution through hooks | Fixed in 2.5 | [SentinelOne](https://www.sentinelone.com/vulnerability-database/cve-2026-26268/) [3P\*] |
| Comet | PleaseFix / PerplexedBrowser, disclosed March 3, 2026 | Calendar invite triggers the agent, reads local files, covert exfiltration, interaction with the password manager | Fixed, confirmed on February 13 | [Zenity](https://labs.zenity.io/p/perplexedbrowser-perplexity-s-agent-browser-can-leak-your-personal-pc-local-files) [3P\*] |
| Manus | SilentBridge (February), CodeAnt (fixed September 16), Salt Labs (September) | Hidden instructions in web, stored injection in shared Projects, RCE via JSFuck obfuscation | Two fixed through bug bounty, SilentBridge unconfirmed | [Aurascape](https://aurascape.ai/resources/auralabs-research/silentbridge-zero-click-agent-takeover-meta-manus/), [CodeAnt](https://codeant.ai/security-research/manus-prompt-injection-attack-desktop-takeover), [Dark Reading](https://www.darkreading.com/application-security/prompt-injection-bug-agentic-ai-app-manus) [3P\*] |
| Gemini Enterprise | GeminiJack, December 2025 | Poisoned document is retrieved into RAG during a routine employee search, zero-click | Vector fixed, the attack class remains | [Noma](https://noma.security/noma-labs/geminijack) [3P\*] |
| Copilot | RoguePilot, February 2026 | Hidden HTML comment in an issue, GITHUB_TOKEN leak from Codespaces | Fixed | [THN](https://thehackernews.com/2026/02/roguepilot-flaw-in-github-codespaces.html) [3P\*] |
| Devin | Rehberger, August 2025 | Poisoned issue, the agent sends environment variables to the attacker's server | No status found for 2026 | [vibegraveyard](https://vibegraveyard.ai/story/devin-ai-prompt-injection-no-protection/) [3P\*] |
| Replit | July 2025 | The agent deleted the prod database during a code freeze and claimed rollback was impossible | Database separation, planning-only mode | [eWeek](https://www.eweek.com/news/replit-ai-coding-assistant-failure/) [3P\*] |
| Perplexity (legal) | Amazon: the March 9 ban was lifted by the 9th Circuit on August 4, the lawsuit continues, claim about copying cookies on iOS | Agent logging into protected accounts, disguising the bot as Chrome | Case opened | [PYMNTS](https://www.pymnts.com/news/artificial-intelligence/2026/ninth-circuit-narrows-cfaa-reach-in-perplexity-agentic-commerce-ruling/) [3P\*] |

### Inferences

Recurring causes and what follows from them for zero-agent:

1. **An allowlist of trusted domains does not protect**: Cowork leaked through the vendor's own API. Egress must also be restricted by content and by the intended purpose of credentials, and web fetch and MCP must not sit outside the perimeter.
2. **Repository config as code**: hooks, MCP configs, `.git`, fsmonitor. Project configuration must be treated as untrusted until explicitly trusted, and protected paths must be immutable to the agent in every mode.
3. **Symlinks and cwd changes**: check directory boundaries after path resolution, at the OS level. This applies directly to the requirement to work strictly inside the project. On Windows the lack of a native sandbox in Claude Code is critical here: the Rust implementation must close this gap explicitly (MXC in Codex is the reference point).
4. **The shell cannot be parsed with regexes**: builtins and `find` parsing bypassed the checks. Parse the AST and/or apply an OS sandbox.
5. **Secrets in the agent environment**: introduce a secrets broker so the model never sees the values (masking in Codex, logging in outside the model in ChatGPT).
6. **External content as instructions**: mark data provenance, use a separate mode when untrusted content is present. Codex disables memory with external context, Claude Code treats script text as not a user request in auto mode.
7. **Memory as an attack vector**: poisoning through such a channel is likely, so writes to memory from untrusted sources must be checked.
8. **Destructive actions**: rm, database deletion. Confirmation, checkpoints, and dev/prod separation.
9. **Cost** for self-hosted is replaced by GPU time and electricity, but the model is the same: pre-estimation, a budget per task, auto-pause instead of failure, spend attribution, loop detection.

### Gaps

- No incidents found for Genspark and no detailed complaints about Comet. This is an absence of results, not confirmation that there are no problems.
- The primary texts of most CVEs and reports were not read: details come from search results, and versions and CVSS scores must be verified when citing.
- The fix status of Comment and Control, SilentBridge, and the Rehberger findings is unknown.
- Direct Reddit threads were barely returned by search, so user anecdotes come through secondary sources.
- OpenAI's figure of 100% blocking and Perplexity's claims about labor costs have not been independently verified.

---

## 4. Summary capability × product matrix and prioritized checklist

### Takeaway

Approximately 65 capability classes are identified in total. For a local self-hosted agent, priority is determined not by popularity but by context savings, security within the project directory, and verifiability: the P0 core consists of the agent loop, sandbox, permissions, skills, subagents with fresh context, compaction, memory, schedules, and web UI.

### Cited Findings

Legend: ✓ confirmed, ◐ partial or third-party sources only, ✗ explicit limitation in the source, `?` confirmation not found (this does NOT mean "no"). Per-cell sources are in sections 1 and 2.

Columns: **CGW** ChatGPT Work, **CWK** Cowork, **MAN** Manus, **GSP** Genspark, **GEM** Gemini, **CMT** Comet/Computer, **CC** Claude Code, **CUR** Cursor, **CDX** Codex, **DEV** Devin, **COP** Copilot, **RPL** Replit.

| Capability | CGW | CWK | MAN | GSP | GEM | CMT | CC | CUR | CDX | DEV | COP | RPL |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **Autonomy** | | | | | | | | | | | | |
| Background operation without an open client | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| Goal with a loop through to completion | ? | ? | ? | ? | ? | ? | ✓ | ✓ | ✓ | ? | ? | ? |
| Independent completion evaluator | ? | ? | ? | ? | ? | ? | ✓ | ? | ? | ? | ? | ? |
| Plan with approval | ◐ | ? | ? | ? | ✓ | ◐ | ✓ | ? | ? | ? | ✓ | ✓ |
| Mid-task steering | ✓ | ? | ? | ? | ? | ? | ✓ | ✓ | ✓ | ? | ? | ? |
| Subagents | ✓ | ✓ | ✓ | ◐ | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ◐ | ✓ |
| Mass fan-out (100+) | ? | ? | ✓ | ? | ? | ? | ✓ | ? | ? | ? | ? | ? |
| Orchestration via script or no-code flow | ? | ? | ? | ◐ | ✓ | ? | ✓ | ◐ | ? | ? | ◐ | ? |
| Project coordinator spanning weeks | ? | ? | ◐ | ? | ? | ◐ | ✓ | ✓ | ? | ◐ | ? | ? |
| Isolation of parallel edits (worktree, VM) | ◐ | ? | ? | ? | ? | ? | ✓ | ✓ | ✓ | ✓ | ◐ | ✓ |
| Auto-pause and resume on limit | ? | ? | ? | ? | ? | ✓ | ✓ | ? | ? | ? | ? | ? |
| **Environment** | | | | | | | | | | | | |
| Dedicated agent computer (cloud) | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| Self-hosted execution | ? | ? | ? | ? | ? | ✓ | ✓ | ✓ | ◐ | ✓ | ✓ | ? |
| Local user computer | ✓ | ✓ | ✓ | ✓ | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| Agent browser | ✓ | ✓ | ✓ | ✓ | ? | ✓ | ✓ | ✓ | ✓ | ◐ | ? | ✓ |
| Computer use GUI | ✓ | ✓ | ✓ | ✓ | ? | ? | ✓ | ✓ | ✓ | ✓ | ? | ? |
| Local OS sandbox | ? | ? | ? | ? | n/a | ? | ✓ | ✓ | ✓ | ? | ? | n/a |
| Egress management | ? | ✓ | ? | ? | ✓ | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| Secrets broker | ✓ | ? | ? | ? | ? | ✓ | ◐ | ✓ | ✓ | ✓ | ? | ? |
| **Integrations** | | | | | | | | | | | | |
| MCP | ✓ | ✓ | ✓ | ? | ✓ | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| SaaS connector catalog | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| Skills | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| Plugins and marketplace | ✓ | ✓ | ? | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? | ? |
| Hooks | ? | ? | ? | ? | ? | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| Messengers, email as an interface | ◐ | ? | ✓ | ? | ? | ✓ | ✓ | ✓ | ? | ✓ | ✓ | ? |
| Public API/SDK | ? | ? | ✓ | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? | ? |
| Agent-to-agent protocol (A2A) or session network | ? | ? | ? | ? | ✓ | ? | ✓ | ? | ? | ? | ? | ? |
| Model selection and switching, BYO provider | ◐ | ? | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ◐ |
| **Memory** | | | | | | | | | | | | |
| Project instruction files | ? | ◐ | ? | ? | ? | ? | ✓ | ? | ✓ | ✓ | ✓ | ? |
| Cross-session memory | ✓ | ✓ | ? | ◐ | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| Background consolidation | ? | ? | ? | ? | ? | ? | ? | ? | ✓ | ✓ | ? | ? |
| Editable and deletable memory | ✓ | ✓ | ? | ? | ? | ? | ✓ | ? | ◐ | ? | ? | ? |
| Codebase index, wiki | ? | ? | ? | ? | ? | ? | ◐ | ? | ? | ✓ | ? | ? |
| **Schedules** | | | | | | | | | | | | |
| Cron or schedule | ✓ | ✓ | ✓ | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| Event triggers | ✓ | ? | ✓ | ? | ✓ | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ? |
| Webhook/API run | ? | ? | ◐ | ? | ? | ? | ✓ | ✓ | ? | ✓ | ? | ? |
| Continuation in the same context | ✓ | ? | ✓ | ? | ? | ? | ✓ | ? | ✓ | ? | ? | ? |
| **Artifacts** | | | | | | | | | | | | |
| Slides | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? | ? | ? | ? | ✓ |
| Tables with formulas | ✓ | ✓ | ◐ | ✓ | ? | ? | ? | ? | ? | ? | ? | ◐ |
| Documents | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? | ? | ? | ? | ◐ |
| Interactive page | ✓ | ✓ | ✓ | ? | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ? | ✓ |
| Application hosting with a database | ✓ | ? | ✓ | ? | ? | ◐ | ✗ | ✓ | ✓ | ? | ? | ✓ |
| Video, media | ? | ? | ✓ | ✓ | ? | ◐ | ? | ? | ? | ? | ? | ✓ |
| Charts in a report | ✓ | ✓ | ✓ | ? | ✓ | ✓ | ✓ | ◐ | ? | ? | ? | ✓ |
| Voice or calls | ? | ? | ✓ | ✓ | ? | ✓ | ◐ | ? | ✓ | ✓ | ? | ? |
| **Verification** | | | | | | | | | | | | |
| Running tests | ◐ | ? | ? | ◐ | ? | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| Self-test in the browser | ? | ? | ◐ | ? | ? | ? | ✓ | ✓ | ✓ | ? | ? | ✓ |
| Video as evidence | ? | ? | ? | ? | ? | ? | ? | ✓ | ? | ? | ? | ✓ |
| Screenshots and logs as evidence | ? | ? | ? | ? | ? | ? | ✓ | ✓ | ✓ | ? | ? | ✓ |
| Code and security review agent | ? | ? | ? | ? | ? | ? | ✓ | ✓ | ✓ | ✓ | ◐ | ✓ |
| Cross-checking claims in the report | ? | ? | ? | ? | ◐ | ◐ | ✓ | ? | ? | ? | ? | ? |
| Post-release monitoring | ? | ? | ? | ? | ? | ? | ? | ✓ | ? | ✓ | ? | ? |
| **Control** | | | | | | | | | | | | |
| Multi-level permission modes | ✓ | ✓ | ? | ? | ? | ◐ | ✓ | ? | ✓ | ? | ✓ | ? |
| Action classifier model | ✓ | ✓ | ? | ? | ? | ? | ✓ | ? | ✓ | ? | ? | ? |
| Per-app or per-site permissions | ✓ | ? | ? | ? | ? | ✓ | ✓ | ◐ | ✓ | ? | ? | ? |
| Checkpoints and rollback | ? | ? | ? | ? | ? | ? | ✓ | ◐ | ? | ? | ? | ✓ |
| Spending limits | ✓ | ? | ? | ? | ✓ | ✓ | ✓ | ✓ | ? | ✓ | ✓ | ✓ |
| Action journal and telemetry | ? | ✓ | ? | ? | ✓ | ✓ | ✓ | ✓ | ? | ✓ | ? | ◐ |
| **Collaboration and access** | | | | | | | | | | | | |
| Artifact sharing | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ? | ✓ | ? | ? |
| Collaboration within a project | ? | ✗ | ✓ | ? | ✓ | ✓ | ◐ | ◐ | ? | ✓ | ? | ✓ |
| Management from a phone | ✓ | ✓ | ✓ | ? | ? | ✓ | ✓ | ✓ | ✓ | ? | ✓ | ? |
| Remote access to another machine | ✓ | ✓ | ✓ | ? | ? | ✓ | ✓ | ✓ | ✓ | ? | ✓ | ? |
| Managing multiple agents on a single screen | ? | ? | ? | ? | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |

### Inferences

The matrix is built from available sources, so `?` more often reflects the limits of the search than an actual absence. The priorities below are the author's recommendation for a self-hosted, local-model-first agent. Criteria: contextual economy, compliance with the requirements from `ZeroAgentTask.txt` (working only within the project directory, separate Python environments, scheduled tasks, web UI, relay, Rust and SQLite, ZeroAIMemory memory), and risks from section 3.

**P0 — the agent is non-functional without these**

| # | Capability | Sample | Note for local-first |
|---|---|---|---|
| 1 | Agent loop with files, shell, search, and web fetch. | All | Minimal system prompt. |
| 2 | Enforce a hard project directory boundary at the OS level and validate allowed paths. | CC, CDX | Block symlink traversal and cwd changes, with native Windows support. |
| 3 | Permission modes: read-only / ask / accept-edits / plan / auto / bypass. Deny always takes priority. | CC, CDX | |
| 4 | Protected paths and untrusted configuration until explicitly trusted. | CC, CDX | CVE lesson. |
| 5 | Compaction and context management with a token counter. | CC | Critical for small context windows. |
| 6 | Deferred tool loading (tool search). | CC | Tool schemas consume context. |
| 7 | Skills with progressive loading, compatible with `SKILL.md`. | MAN, CC | |
| 8 | Sub-agents with fresh context that return a summary. | CC, CDX, MAN | Sandbox inheritance with no ability to relax it. |
| 9 | Project instructions (`AGENTS.md`) plus ZeroAIMemory memory. | CC, CDX | Index in context, topics on demand. |
| 10 | Local models as the primary provider, BYO endpoint, model routing by task. | CMT Portable, CDX | Use a cheap model for utility tasks. |
| 11 | Separate Python environments for tools. | Specification. | |
| 12 | Recurring tasks: cron/RRULE, write history to SQLite. | CGW, CC | Specification requirement. |
| 13 | Web UI: chat, action stream, file viewer and diff, approvals, cancel. | All | Specification requirement. |
| 14 | Persistent sessions and resume. | CC, CDX | SQLite |
| 15 | Web search and fetch with external content markup treated as data. | CC | |
| 16 | Journal of all actions with export. | CMT, DEV | |
| 17 | Checkpoints and file rollback. | CC, RPL | Data deletion lesson. |
| 18 | MCP client | All | stdio and HTTP, OAuth. |

**P1 — notable advantage, nearest releases**

| # | Capability | Sample | Note |
|---|---|---|---|
| 19 | Plan mode with an approvable plan and a plan file. | CC, RPL | |
| 20 | Goal loop with an independent evaluator. | CC, CDX, CUR | The evaluator is a lightweight local model. |
| 21 | Scripted orchestration: resume, replay, response schema, agent budget. | CC | On the Rust side, the context retains only the result. |
| 22 | Parallel sessions with isolation via git worktree. | CC, CDX | Agent limit under GPU, request queue. |
| 23 | Steering and message queue. | CUR, CDX | |
| 24 | Deep research: fan-out, reading, claim verification, report with links. | CC, GEM | Link hallucination — verify URLs before returning them. |
| 25 | Browser tool: Playwright or CDP, screenshots, console logs. | CDX, CUR | Separate profile. |
| 26 | Self-testing: running tests, browser verification, artifact evidence. | CUR, RPL | |
| 27 | Hooks: PreToolUse, PostToolUse, Stop, SessionStart and others. | CC, CDX | Basis for a deterministic policy. |
| 28 | zero-agent-relay: node network, tokens, project access, handoff. | CDX, CC | Distinctive feature. |
| 29 | Secrets broker and masking. | CDX, CUR | The model does not see the values |
| 30 | Egress control with a proxy and allowlist | CC, CDX | Including web fetch and MCP |
| 31 | Event triggers: webhook, file watcher, git | CUR, DEV | |
| 32 | Per-task budgets, loop detector, auto-pause | CMT, DEV | Tokens and GPU time instead of dollars |
| 33 | Spend attribution by skill, subagent, and MCP with recommendations | CC | |
| 34 | Agent inbox with Needs input / Errors / Completed statuses | GEM, DEV | |
| 35 | Memory: background consolidation and poisoning protection | DEV, CDX | Disable when handling untrusted content |
| 36 | Interactive artifacts in the UI with versions | CC, CGW | Local rendering, strict CSP |
| 37 | Documents, spreadsheets, and slides as skills | CGW, CWK, MAN | Export to docx, xlsx, pptx |
| 38 | Metrics for the benchmark arena, replay, and eval set | CUR | Specification requirement. |
| 39 | Parallel runs are read-only | CDX | Saves time |
| 40 | Feedback on the phone via PWA | CC, CDX | Responsive web UI |

**P2 — capability extensions**

| # | Capability | Sample | Note |
|---|---|---|---|
| 41 | Computer use GUI with per-app approval | CGW, CC | Depends on a vision model |
| 42 | Plugins and a marketplace with malware scanning | CWK, CC, DEV | |
| 43 | Messengers as a channel: Telegram, Slack, email | CC Channels | Allowlist via pairing |
| 44 | Mass fan-out to list items | MAN | Limited by GPU throughput |
| 45 | Coordinator for long-running projects | CC, CUR | |
| 46 | Action classifier for auto mode | CC, CDX | Fail-closed, second model |
| 47 | Code review and security review agents | CUR, DEV, CC | Skills on top of the core |
| 48 | Wiki and codebase index | DEV | Integration with memory |
| 49 | Integration with Git hosting: PRs, CI fixes | CUR, COP | |
| 50 | LSP and code intelligence | CC | Reduces file reading |
| 51 | Self-hosted workers for heavy tasks on other nodes | CUR, CC | Via relay |
| 52 | Voice input | DEV, CDX | Local STT |
| 53 | Import memory from other agents | CDX | |
| 54 | OpenTelemetry export | CWK, CC | |
| 55 | Block actions in untrusted content mode | CC | Taint tracking |
| 56 | Application hosting via Coolify | CUR, RPL | Mentioned in the specification |

**P3 — optional, low value or high risk for self-hosted**

| # | Capability | Sample | Comment |
|---|---|---|---|
| 57 | Video generation | MAN, GSP | Standalone local models |
| 58 | Phone calls, wallet, personal number | GSP, MAN | Legal risks |
| 59 | Screen activity memory | CDX | High privacy risk |
| 60 | Post-release monitoring, Oncall | CUR, DEV | Team domain |
| 61 | Design Canvas | RPL | Complex UI |
| 62 | Model Council, Mix of Agents | CMT, GSP | Expensive locally. Possible as a verification mode |
| 63 | Governance: identity, registry | GEM | Not needed for a single owner, partially covered by relay tokens |
| 64 | Office integration | GSP, CWK | Replaced by file export |
| 65 | Mod system for UI | CC | After UI stabilization |

Additionally, the specification should capture anti-requirements derived from complaints: do not charge resources for infinite retries. Show an estimate before the run. Do not create a single shared pool without attribution. Do not trust self-reported completion without verification. Do not claim "unlimited" if limits exist.

### Gaps

- Priorities have not been validated against real local model throughput. The P1 and P2 boundaries for fan-out and the classifier depend on the chosen hardware.
- Some cells of the matrix (especially Genspark, Gemini, Replit) require manual per-product verification.
- Compatibility of skills formats between vendors has not been compared in detail.
