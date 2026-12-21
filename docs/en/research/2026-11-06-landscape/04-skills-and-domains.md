# Skills, methodologies, and domain repositories for zero-agent

[Documentation](../../../README.md) · **English** · [Русский](../../../research/2026-11-06-landscape/04-skills-and-domains.md)

Collection date: 2026-11-06. Method: `gh api` (metadata, README, file trees for all 26 repositories, plus `anthropics/skills` and `agentskills/agentskills`), selective reading of SKILL.md as data (about 12 files), WebSearch/WebFetch. No skill was executed. Depth is uneven: most repositories were examined by README and file tree rather than full contents. WebFetch pages go through a summarizer model, so figures from them should be verified against the original before citing in a specification.

## Which repositories exist and what they are worth as sources

### Takeaway
All 26 repositories exist, none is archived or empty. The Reddit link is unavailable (fetch denied), so the Coolify repository was used instead. Stars are not a quality signal here: some repositories have anomalous star counts, and marketing numbers in READMEs diverge from descriptions.

### Cited Findings
Metadata as of 2026-11-06 (stars / license / last push), obtained via `gh api repos/...`:

| Repository | ★ | License | Push | What it actually is |
|---|---|---|---|---|
| [OthmanAdi/planning-with-files](https://github.com/OthmanAdi/planning-with-files) | 27.9k | MIT | 11-04 | One skill plus hooks: plan on disk, re-injection, stop-gate |
| [affaan-m/ECC](https://github.com/affaan-m/ECC) | 298k | MIT | 11-06 | Harness overlay: 71 agents, 314 skills, hooks, instincts, AgentShield |
| [addyosmani/agent-skills](https://github.com/addyosmani/agent-skills) | 113.6k | MIT | 11-01 | 25 full-SDLC skills with verification gates |
| [ruvnet/ruflo](https://github.com/ruvnet/ruflo) | 81k | MIT | 11-06 | Meta-harness: swarm, federation, vector memory, MCP |
| [wshobson/agents](https://github.com/wshobson/agents) | 42.3k | MIT | 11-05 | 94 plugins, 202 agents, 185 skills. Generators for 7 harnesses |
| [mattpocock/skills](https://github.com/mattpocock/skills) | 316k | MIT | 11-05 | Small composable engineering skills |
| [alirezarezvani/claude-skills](https://github.com/alirezarezvani/claude-skills) | 29.4k | MIT | 11-05 | 411 skills, 807 stdlib scripts. Publishes trigger measurements |
| [phuryn/pm-skills](https://github.com/phuryn/pm-skills) | 27.7k | MIT | 10-29 | 69 PM skills, 42 chains, 9 plugins |
| [luongnv89/claude-howto](https://github.com/luongnv89/claude-howto) | 46.6k | MIT | 11-03 | A Claude Code tutorial, not a methodology |
| [gamedev-skills/awesome-gamedev-agent-skills](https://github.com/gamedev-skills/awesome-gamedev-agent-skills) | 7.1k | Apache-2.0 | 10-28 | 77 skills plus a router, 12 engines |
| [AgriciDaniel/claude-seo](https://github.com/AgriciDaniel/claude-seo) | 27k | MIT | 11-01 | 26 sub-skills plus 19 SEO/GEO agents |
| [career-ops-hq/career-ops](https://github.com/career-ops-hq/career-ops) | 80.6k | MIT | 11-06 | Job search: job evaluation, CV-PDF, tracker |
| [Panniantong/Agent-Reach](https://github.com/Panniantong/Agent-Reach) | 109.5k | MIT | 11-05 | CLI access to social networks and login platforms |
| [Shubhamsaboo/awesome-llm-apps](https://github.com/Shubhamsaboo/awesome-llm-apps) | 144k | Apache-2.0 | 11-06 | Application and skill templates |
| [punkpeye/awesome-mcp-servers](https://github.com/punkpeye/awesome-mcp-servers) | 97.4k | MIT | 11-02 | MCP catalog (4632 entries by `^- [` count) |
| [mlabonne/llm-course](https://github.com/mlabonne/llm-course) | 84.9k | Apache-2.0 | **02-05** | A course on LLMs. The least recent in the sample |
| [microsoft/ai-agents-for-beginners](https://github.com/microsoft/ai-agents-for-beginners) | 79k | MIT | 11-02 | 18 lessons |
| [NirDiamant/RAG_Techniques](https://github.com/NirDiamant/RAG_Techniques) | 30.2k | NOASSERTION | 11-02 | RAG technician laptops |
| [NirDiamant/agents-towards-production](https://github.com/NirDiamant/agents-towards-production) | 21.8k | NOASSERTION | 11-02 | Tutorials, many sponsored |
| [chiphuyen/aie-book](https://github.com/chiphuyen/aie-book) | 18.2k | Not available in the API | 07-03 | Book materials, 46 files, code almost entirely absent |
| [morluto/rea](https://github.com/morluto/rea) | 436k | MIT | 11-06 | Unified MCP for reverse engineering |
| [Donchitos/Claude-Code-Game-Studios](https://github.com/Donchitos/Claude-Code-Game-Studios) | 35.9k | MIT | 10-19 | "Studio" template: 49 agents, 74 skills |
| [docusealco/docuseal](https://github.com/docusealco/docuseal) | 19k | AGPL-3.0 | 11-02 | Self-hosted e-signature + API + MCP |
| [ZSeven-W/openpencil](https://github.com/ZSeven-W/openpencil) | 7.1k | MIT | 11-05 | Vector design tool built on Rust + MCP + CLI |
| [NationalSecurityAgency/ghidra](https://github.com/NationalSecurityAgency/ghidra) | 98.3k | Apache-2.0 | 11-05 | SRE framework, latest release Ghidra_12.2 (2026-10-22) |
| [coollabsio/coolify](https://github.com/coollabsio/coolify) | 65.7k | Apache-2.0 | 11-06 | Self-hosted PaaS + REST + MCP |

- `morluto/rea` has 436 205 stars and 108 199 forks, was created on 2026-04-14, and has 1653 subscribers — [gh api repos/morluto/rea](https://github.com/morluto/rea). The README warns that a similar name or a copied README does not prove an official download — [rea README](https://github.com/morluto/rea). A similar "Official sources only" warning appears in [ECC](https://github.com/affaan-m/ECC).
- Counts differ between the description and the README: Game Studios 72 vs 74 skills ([description/README](https://github.com/Donchitos/Claude-Code-Game-Studios)), pm-skills "100+" vs 69 skills + 42 workflows ([README](https://github.com/phuryn/pm-skills)).
- In the ruflo README, the download badge is labeled "Illustrative download counter" (illustration from 98 000 000), next to a verified dataset of 97 022 120 events — [ruflo README](https://github.com/ruvnet/ruflo).
- The Agent-Reach README lists sponsors: proxy and anti-bot services (Bright Data, RapidProxy, BrowserAct) — [Agent-Reach README](https://github.com/Panniantong/Agent-Reach).

### Inferences
- The growth of rea (436k in 7 months) is unverified. I am not claiming inflation, but I also do not consider stars proof of quality. For zero-agent, reputation metrics must not be included in skill trust assessments — they are the cheapest thing to fake.
- Sources that publish measurements and limitations (alirezarezvani `VERIFIED.md`, Game Studios, planning-with-files) offer more practical value than the most-starred ones.

### Gaps
- The origin of stars was not analyzed (stargazer data over time would be needed).
- The Reddit post about Coolify could not be read.

## Current state of the open Agent Skills standard (SKILL.md) as of November 2026

### Takeaway
SKILL.md is the de facto standard. On October 22, 2026, it was transferred to AAIF (Linux Foundation), and governance was adopted on November 4. The format is intentionally minimal: no specification versions, dependencies, signatures, defined storage path, or marketplace. All of that lives in client extensions and open proposals. Zero-agent should implement the core strictly, parse extensions tolerantly, and not trust executable extensions by default.

### Cited Findings
**Status and governance**
- Anthropic announced the transfer of the standard to AAIF on October 22, 2026: the name, logo, GitHub organization, and the agentskills.io domain. More than 70 integrating platforms, 1 million published skills, and nearly 280 million installations were reported (vendor data, not audited) — [Anthropic](https://www.anthropic.com/news/donating-agent-skills-to-the-agentic-ai-foundation).
- `GOVERNANCE.md` was adopted on November 4, 2026: an LF Projects initiative, a TSC composed of Lead and Core Maintainers, individual membership, code and specification under Apache-2.0, documentation under CC-BY-4.0, specification changes via a proposal file, a sponsor, public discussion, and a Core Maintainers decision — [GOVERNANCE.md](https://github.com/agentskills/agentskills/blob/HEAD/GOVERNANCE.md).
- Lead Maintainers: Mahesh Murag, David Soria Parra. Five Core Maintainers — [MAINTAINERS.md](https://github.com/agentskills/agentskills/blob/HEAD/MAINTAINERS.md).
- Discrepancy: the [buildmvpfast](https://www.buildmvpfast.com/blog/agent-skills-linux-foundation-aaif-donation-2026) article claims there is no proposal process and the last commit was on August 9. This is outdated — commits #648/#649 from 2026-11-04 added governance — [commits](https://github.com/agentskills/agentskills/commits/main).
- The repository has 0 tags and 0 releases. The specification has no version number — `gh api repos/agentskills/agentskills/tags`, [specification](https://agentskills.io/specification).
- The client showcase lists 46 names: Agentman, Amp, Autohand Code CLI, bub, ChatGPT & Codex, Claude, Claude Code, Command Code, Cursor, Databricks Genie Code, Deep Code, Emdash, Factory, fast-agent, Firebender, Gemini CLI, GitHub Copilot, Google AI Edge Gallery, Goose, Hermes Agent, Junie, Kiro, Laravel Boost, Letta, Mistral AI Vibe, Mux, nanobot, Ona, OpenClaw, OpenCode, OpenHands, pi, Piebald, Pulumi Neo, Qodo, Roo Code, Snowflake Cortex Code, Spring AI, Superconductor, Tabnine, TRAE, Vita, VS Code, VT Code, Workshop, ZeroClaw — [clients.jsx](https://github.com/agentskills/agentskills/blob/HEAD/docs/snippets/clients.jsx). The showcase does not cover the claimed 70+. The README calls the `npx skills` installer "70+ agents" — [addyosmani README](https://github.com/addyosmani/agent-skills).

**Format**
- A skill is a directory with `SKILL.md` (YAML frontmatter + Markdown). `scripts/`, `references/`, and `assets/` are optional — [specification](https://agentskills.io/specification).
- `name` (1–64, `a-z0-9-`, no `--`, no leading or trailing hyphens, matching the directory name) and `description` (1–1024) are required. `license`, `compatibility` (up to 500), `metadata` (string→string), and `allowed-tools` (Experimental) are optional — [specification](https://agentskills.io/specification).
- Progressive disclosure: metadata of ~100 tokens at startup, body under 5000 tokens and under 500 lines on activation, resources on demand, and links only one level deep — [specification](https://agentskills.io/specification).
- `skills-ref validate` validates frontmatter, but the library is "for demonstration purposes only" — [skills-ref](https://github.com/agentskills/agentskills/tree/HEAD/skills-ref).

**Client guide (this is a direct checklist for zero-agent)** — everything from [adding-skills-support](https://agentskills.io/client-implementation/adding-skills-support.md):
- Scan `<project>/.<client>/skills/`, `<project>/.agents/skills/`, `~/.<client>/skills/`, and `~/.agents/skills/`. `.claude/skills/` is pragmatic compatibility. The specification does not define a storage location.
- Scan boundaries (depth 4–6, up to 2000 directories). Skip `.git/` and `node_modules/`.
- Collisions: project overrides user. Log a warning.
- Project skills from an untrusted repository are recommended to be loaded only after the folder is marked as trusted.
- Lenient parsing: a name that does not match the directory or exceeds the length limit → warn and load. An empty description or unparseable YAML → skip. A common defect is an unescaped colon in a value.
- Place the catalog in the system prompt or in the description of a dedicated tool. With a dedicated tool, `name` is an enum.
- Activation by the model (most implementations have no keyword triggers) and explicit activation by the user (`/skill-name`). Hide filtered-out skills from the catalog.
- `<skill_content name="...">` wrapper, listing resources without reading them, protection against compaction, deduplication of activations, and optional execution in a sub-agent.

**Extensions and open questions**
- Open discussions: standard folder [#15](https://github.com/agentskills/agentskills/issues/15) (130 comments), versioning/lock [#46](https://github.com/agentskills/agentskills/issues/46), dependencies [#100](https://github.com/agentskills/agentskills/issues/100) and [#110](https://github.com/agentskills/agentskills/issues/110), activation [#57](https://github.com/agentskills/agentskills/issues/57), remote import [#42](https://github.com/agentskills/agentskills/issues/42), `mcpServers` [#21](https://github.com/agentskills/agentskills/issues/21), secrets [#86](https://github.com/agentskills/agentskills/issues/86), and the runtime writing to nested structures in `metadata` contrary to the specification [#514](https://github.com/agentskills/agentskills/issues/514).
- Marketplace/distribution: open PR [#254](https://github.com/agentskills/agentskills/issues/254) proposes `/.well-known/agent-skills/index.json` with `digest: sha256:...` and `skill-md`/`archive` types. Not accepted.
- De facto distribution: `npx skills add` (vercel-labs/skills), `skills.sh`, Claude Code/Codex/Copilot plugin marketplaces, and Gemini `skills install` — [mattpocock README](https://github.com/mattpocock/skills).
- De facto fields outside the specification: `disable-model-invocation` (mentioned in the client guide, used in [wayfinder](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/wayfinder/SKILL.md)), `user-invocable` and `hooks` ([planning-with-files SKILL.md](https://github.com/OthmanAdi/planning-with-files/blob/HEAD/skills/planning-with-files/SKILL.md)), and `context: fork` and `argument-hint`. According to a secondary source, such keys cause a load error in claude.ai/Skills API — [buildmvpfast](https://www.buildmvpfast.com/blog/agent-skills-linux-foundation-aaif-donation-2026).
- The planning-with-files skill declares shell hooks in its frontmatter for `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Stop`, and `PreCompact` — [SKILL.md](https://github.com/OthmanAdi/planning-with-files/blob/HEAD/skills/planning-with-files/SKILL.md).
- Practical portability gaps: installing a single skill copies only `skills/<name>/` and loses the repository `references/` — [addyosmani #361](https://github.com/addyosmani/agent-skills/issues/361). On Windows without symlink mode, mirror trees become text stubs — [alirezarezvani README](https://github.com/alirezarezvani/claude-skills).

### Inferences
- Recommended zero-agent profile: strict writer (everything we publish passes the specification) and lenient reader. Native `.zero/skills/` path, plus `.agents/skills/`, plus `.claude/skills/` as read-only for compatibility.
- Frontmatter-`hooks` turns a "text" skill into automatic shell execution. For zero-agent, executable extensions must be a separate capability, disabled by default for third parties. This is the most important distinction from a naive implementation.
- Prefer a dedicated activation tool over reading the file: only it provides access control, compaction wrapping, telemetry, and integrity verification at activation time.
- Lock, digest, dependencies, and secrets should be stored outside SKILL.md (sidecar `skills.lock`, package manifest) to avoid breaking compatibility and to migrate to a standard when #254/#46 are accepted.

### Gaps
- There is no exact list of "70+ platforms" or data on which clients actually support `allowed-tools`.
- The Linux Foundation initial press release has not been read. Timelines for versioned specification releases are unknown.
- The mechanics of the Claude/Codex plugin marketplace as a format have not been examined in detail here. A separate pass is needed if zero-agent will read their manifest.

## Which high-value workflows recur across collections

### Takeaway
Collections converge on the chain "align understanding → specification → slicing → on-disk plan → TDD → independent verification → proof → retro." The difference is who controls the process: small composable skills (Pocock) or governing frameworks. Empirical evidence from the sample warns against process excess.

### Cited Findings
Format: **name** — recipe — sources.

**Alignment and specification**
1. **Grill / interview** — one question at a time until every branch of the decision tree is closed, and only then work — [grill-me](https://github.com/mattpocock/skills/blob/HEAD/skills/productivity/grill-me/SKILL.md), [interview-me](https://github.com/addyosmani/agent-skills/blob/HEAD/skills/interview-me/SKILL.md).
2. **Spec before code** — turn discussion into a specification, cross-check modules, publish to the tracker — [to-spec](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/to-spec/SKILL.md), [spec-driven-development](https://github.com/addyosmani/agent-skills/blob/HEAD/skills/spec-driven-development/SKILL.md), [write-prd](https://github.com/phuryn/pm-skills).
3. **Glossary + ADR** — maintain a shared domain dictionary and decisions right during the interview to reduce tokens and naming — [grill-with-docs](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/grill-with-docs/SKILL.md), [documentation-and-adrs](https://github.com/addyosmani/agent-skills/blob/HEAD/skills/documentation-and-adrs/SKILL.md).
4. **Wayfinder (decision map)** — run work spanning more than one session as a map of decision tickets in the tracker. The map is an index, and the decision lives in a single ticket — [wayfinder](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/wayfinder/SKILL.md).
5. **Throwaway prototype** — answer a design question with a one-off HTML page or several UI variants — [prototype](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/prototype/SKILL.md), `/prototype` and `/vertical-slice` in [Game Studios](https://github.com/Donchitos/Claude-Code-Game-Studios).

**Planning and execution**
6. **Tracer-bullet tickets** — break the specification into vertical slices with explicit blocking edges — [to-tickets](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/to-tickets/SKILL.md), [planning-and-task-breakdown](https://github.com/addyosmani/agent-skills/blob/HEAD/skills/planning-and-task-breakdown/SKILL.md).
7. **On-disk plan (3 files)** — `task_plan.md` + `findings.md` + `progress.md`, re-inject the plan header every turn, recover after `/clear` — [planning-with-files](https://github.com/OthmanAdi/planning-with-files).
8. **Completion gate** — do not let the agent stop while a phase is unfinished, with a blocking limit and a stagnation detector — [planning-with-files](https://github.com/OthmanAdi/planning-with-files).
9. **Plan attestation** — SHA-256 of the approved plan. On mismatch, injection refuses (`[PLAN TAMPERED]`) — [planning-with-files](https://github.com/OthmanAdi/planning-with-files).
10. **Frontier parallelism** — tickets as a graph. A fresh subagent per ready ticket, its own worktree, communication via pointers, an integration branch — [implement-spec](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/implement-spec/SKILL.md).
11. **Approve-once autonomy** — approve the plan once, then run autonomously, but with TDD, a commit per task, and a pause on risks — `/build auto` in [addyosmani](https://github.com/addyosmani/agent-skills).
12. **Handoff** — compress a session into a document for the next agent — [handoff](https://github.com/mattpocock/skills/blob/HEAD/skills/productivity/handoff/SKILL.md), vault between harnesses in [ECC](https://github.com/affaan-m/ECC).

**Verification and quality**
13. **TDD with vertical slices** — red-green-refactor one slice at a time — [tdd](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/tdd/SKILL.md), [test-driven-development](https://github.com/addyosmani/agent-skills/blob/HEAD/skills/test-driven-development/SKILL.md), [ECC](https://github.com/affaan-m/ECC).
14. **Red-cycle diagnosis** — first build a fast cycle that goes red on the bug → minimize → hypotheses → instrument → fix with regression → cleanup — [diagnosing-bugs](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/diagnosing-bugs/SKILL.md), [debugging-and-error-recovery](https://github.com/addyosmani/agent-skills/blob/HEAD/skills/debugging-and-error-recovery/SKILL.md).
15. **Run-and-look evidence** — a user-visible change is not closed without a run, an observation, and a saved screenshot. "Parse check is not a run" — [Game Studios](https://github.com/Donchitos/Claude-Code-Game-Studios).
16. **Two-axis/multi-axis review** — Standards + Spec ([code-review](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/code-review/SKILL.md)) or five axes: correctness, readability, architecture, security, performance ([code-review-and-quality](https://github.com/addyosmani/agent-skills/blob/HEAD/skills/code-review-and-quality/SKILL.md)).
17. **Doubt-driven** — send a non-trivial solution for adversarial review in a fresh context while the fix is still cheap. Non-triviality criteria are defined — [doubt-driven-development](https://github.com/addyosmani/agent-skills/blob/HEAD/skills/doubt-driven-development/SKILL.md).
18. **Source-driven** — base framework decisions on official documentation and cite it, not on memory — [source-driven-development](https://github.com/addyosmani/agent-skills/blob/HEAD/skills/source-driven-development/SKILL.md).
19. **Scope creep check** — verify that the diff has not grown beyond the stated goal — [scope-creep-detector](https://github.com/Shubhamsaboo/awesome-llm-apps/tree/HEAD/agent_skills/scope-creep-detector), `/scope-check` in [Game Studios](https://github.com/Donchitos/Claude-Code-Game-Studios).
20. **Constraint-driven** — adopt a quality standard once and apply it everywhere — [constraint-driven-development](https://github.com/addyosmani/agent-skills/blob/HEAD/skills/constraint-driven-development/SKILL.md). Path-scoped rules in [Game Studios](https://github.com/Donchitos/Claude-Code-Game-Studios).
21. **Merge-danger in PR** — PR body: minimal visualization, before/after proof, one-way/two-way door, and blast radius — [pr](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/pr/SKILL.md).

**Self-control and learning**
22. **Agent-run forensics** — compare from the transcript what the agent did versus what it claimed — [agent-run-forensics](https://github.com/alirezarezvani/claude-skills/tree/HEAD/engineering/agent-run-forensics).
23. **Human gate** — refuse to release a plan/migration until the named person has reviewed it and there are no open blockers — [human-gate](https://github.com/alirezarezvani/claude-skills/tree/HEAD/engineering/human-gate). career-ops: "You press Submit" — [career-ops](https://github.com/career-ops-hq/career-ops).
24. **Facts-based retro** — after a session, propose environment improvements or skill edits only when confirmed by logs — [retro](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/retro/SKILL.md), [skill-retro](https://github.com/alirezarezvani/claude-skills/tree/HEAD/engineering/skill-retro).
25. **Instincts** — automatically extracted patterns with confidence. At startup, only those above a threshold are introduced (default 0.7, no more than 6), then they are clustered into skills — [ECC](https://github.com/affaan-m/ECC).
26. **Trigger testing** — for each skill, positive prompts without its name and one near-miss negative. CI blocks a new skill that fires on fewer than half the prompts — [VERIFIED.md](https://github.com/alirezarezvani/claude-skills/blob/HEAD/VERIFIED.md).

**Routing and process dosage**
27. **Router-skill** — determine context from project files, then load the minimal set. The engine is exclusive, disciplines are additive — [router](https://github.com/gamedev-skills/awesome-gamedev-agent-skills/blob/HEAD/router/SKILL.md). Analogs: [ask-matt](https://github.com/mattpocock/skills/blob/HEAD/skills/engineering/ask-matt/SKILL.md), [using-agent-skills](https://github.com/addyosmani/agent-skills/blob/HEAD/skills/using-agent-skills/SKILL.md).
28. **Single rigor lever** — `minimal/standard/full` controls six settings. Override for individual systems — [Game Studios](https://github.com/Donchitos/Claude-Code-Game-Studios).

**Domain chains**
29. **Audit fan-out** — parallel specialized agents inspect the target, and results are consolidated into a prioritized plan — [claude-seo](https://github.com/AgriciDaniel/claude-seo) (up to 17 agents simultaneously).
30. **Discovery chain** — ideas → assumptions → assumption prioritization → experiments. `/discover` — [pm-skills](https://github.com/phuryn/pm-skills).
31. **Screening pipeline** — check the target's currency, evaluate against a rubric, generate an artifact, add it to the tracker, and leave the decision to the human — [career-ops](https://github.com/career-ops-hq/career-ops).
32. **Evidence-first RE** — find the behavior → trace it to code → return findings, evidence, and unknowns → implement and test — [rea](https://github.com/morluto/rea).
33. **Art direction pipeline** — fix the visual goal, build asset families, normalize deterministically, and verify in-game. Maintain provenance — [create-game-assets](https://github.com/gamedev-skills/awesome-gamedev-agent-skills/tree/HEAD/skills/disciplines/create-game-assets).
34. **Layered design** — `design_skeleton` → `design_content` → `design_refine`, with targeted knowledge loading — [OpenPencil](https://github.com/ZSeven-W/openpencil).

**Empirical data (all self-reported by the authors)**
- Four games from one brief: on `standard`, 30 documents and 58 minutes before the first line of code versus 1 document and 0 minutes on `minimal`. Two blind reviewers and a playtest ranked `standard` last — [Game Studios](https://github.com/Donchitos/Claude-Code-Game-Studios). That is why `minimal` is the default.
- Resumption after context wipe: 5.0 turns with a plan on disk versus 13.3 without one, with all test branches green. The author flags this as an internal benchmark — [planning-with-files](https://github.com/OthmanAdi/planning-with-files).
- The 96.7% vs 6.7% figure for planning-with-files measures adherence to the three-file template, not goal retention — [same source](https://github.com/OthmanAdi/planning-with-files). This number must not be cited as a quality improvement.
- Only 152 of 389 checked skills fired on all plain-language prompts and stayed silent on negative ones. The sample is small (2 positive prompts) — [VERIFIED.md](https://github.com/alirezarezvani/claude-skills/blob/HEAD/VERIFIED.md).
- Pocock criticizes GSD, BMAD, and Spec-Kit for "owning the process" and taking away control — [mattpocock README](https://github.com/mattpocock/skills).

### Inferences
- The strongest pattern is the separation of **mechanism** and **policy**. Mechanism (plan store, stop-gate, evidence write) belongs to the core. Policy (how many questions, when TDD) belongs to skills and the rigor level.
- In alirezarezvani's measurement, 237 of 389 skills (61%) failed the strict firing test. The sample is small, but the value of a large catalog is likely overstated. Firing reliability matters more than quantity.
- The default for zero-agent should be low rigor with automatic escalation based on action risk (irreversibility, production, money), not based on task type.
- Many methods are described as engineering practices but generalize: grill, plan-on-disk, doubt, and gate also work for documents, marketing, and PM.

### Gaps
- There are no independent controlled studies on the effectiveness of any of these methodologies. All figures come from the authors.
- The contents of many SKILL.md (pm-skills, claude-seo, ECC) have been studied only through README descriptions.

## What to build in, what to ship as packs, what to skip

### Takeaway
The core includes mechanisms that a skill physically cannot provide or that are needed for safety. Methodologies ship as the first set of signed, editable skills. Domain knowledge ships as optional packs. Character hierarchies, swarm marketing, and bulk catalogs are skipped.

### Cited Findings
- Hooks and skills as text are unreliable. planning-with-files describes host tiers — hard blocking only in Claude Code, Codex, and Continue. Follow-up injection in others. Notification only in the rest — [README](https://github.com/OthmanAdi/planning-with-files).
- ruflo mod plugins run with account-level privileges and are not isolated — [ruflo README](https://github.com/ruvnet/ruflo).
- wshobson generates artifacts for 7 harnesses from a single source and explicitly states that the LLM judge and Monte Carlo methods are not validated against human annotations — [wshobson README](https://github.com/wshobson/agents).
- ruflo claims "100+ agents," federation, and swarm. Benchmarks are published by the author himself — [ruflo README](https://github.com/ruvnet/ruflo).

### Inferences
The entire table below is my recommendation.

| Decision | What | Why |
|---|---|---|
| **Core** | Runtime Agent Skills: discovery, catalog, `activate_skill`, wrapper, compaction protection, deduplication | Requires a harness |
| **Core** | Plan on disk as a first-class object: phases, injection, attest, ledger JSONL | Workflow 7, 9. Must survive compaction |
| **Core** | Completion gate with limit and stall detector | The skill cannot enforce its own stop |
| **Core** | Evidence ledger: a "done" claim is linked to a command/artifact/screenshot | Workflow 15. Basis for self-reporting |
| **Core** | Sub-agent with fresh context and worktree. Pointers instead of copies | Workflow 10, 17 |
| **Core** | Risk classifier and approval for irreversible actions | Workflow 23. send_documents, deploy, publications |
| **Core** | Unified rigor with escalation by risk | Workflow 28 |
| **Core** | Run journal for forensics and retro. Handoff export | Workflow 12, 22, 24 |
| **Core** | Skill installation pipeline (see the risks section) and `skills.lock` | Security |
| **Core** | Harness for skill trigger/eval | Workflow 26 |
| **Core** | MCP client with tool filtering and policies | See the MCP section |
| **Core, foundation** | Memory with provenance and thresholds. Proposals to skills only through review | Workflow 25, but without auto-application |
| **Bundled core pack** | grill, spec, tickets, wayfinder, TDD, diagnose, review, doubt, source-driven, research-with-citations, domain-model/ADR, retro, handoff, router | Methodologies must be editable, not hardcoded |
| **Optional packs** | `pm`, `marketing-seo`, `docs-office`, `deploy`, `re`, `gamedev`, `career`, `compliance-finance` | Domain knowledge and dependencies |
| **Integration packs** | DocuSeal, Coolify, OpenPencil, Ghidra/REA, Godot/Unity/Blender | External processes, separate permissions |
| **Skip** | Hierarchies of dozens of characters (49 agents, C-level personas) as the base mechanism | Useful in review, no state simulation. See the Game Studios benchmark. |
| **Skip** | Swarm/federation/self-learning from ruflo. | No independent confirmations, large attack surface. |
| **Skip** | Adapter factory for third-party harnesses. | zero-agent reads the standard. Export is not a priority. |
| **Skip** | Catalogs with 400+ skills shipped out of the box. | Catalog noise, unreliable triggers. |
| **Skip** | Copying browser logins and anti-bot bypass in the style of Agent-Reach. | Account risk. See the risk section. |
| **Skip** | Automatic skill mutation without a human. | Overlaps with memory poisoning. |
| **Defer** | Self-improving/Monte Carlo skill evaluation, RL environments from REA. | Low maturity. |

### Gaps
- How the ECC instincts are actually built and how useful they are has not been verified. The README was read, the `continuous-learning-v2` code was not.
- The token cost of re-injection for zero-agent is unknown. PWF claims 289 ms per hook trigger, but does not report tokens in the sections reviewed.

## Which integrations are needed for Group C.

### Takeaway
The best template is an integration as a **pair: a package (skill + risk policy) + an existing MCP/CLI of the tool**, not a custom client. DocuSeal, Coolify, and OpenPencil already have MCP built in. Ghidra does not, and needs a headless layer.

### Cited Findings
**Documents and signing**
- DocuSeal: API, webhooks, built-in `app/controllers/mcp/*` with `search_templates`, `load_template`, `create_template`, `send_documents`, `search_documents`. MCP tokens are a separate model — [tree](https://github.com/docusealco/docuseal/tree/HEAD/app/controllers/mcp). Only `send_documents` was read. The remaining names were inferred from controller names.
- AGPL-3.0 license. Some features are Pro: HTML template API, DOCX/PDF field tags, embedded, bulk send, conditional fields — [README](https://github.com/docusealco/docuseal).
- DOCX/PDF/PPTX/XLSX generation: in `anthropics/skills` these skills ship with their own `LICENSE.txt`. The README states that "many" skills are Apache-2.0, while the document ones are included separately — [anthropics/skills](https://github.com/anthropics/skills).
- DocuSeal was not found in `awesome-mcp-servers` — search by [README](https://github.com/punkpeye/awesome-mcp-servers).

**Design**
- OpenPencil: MIT, `op-mcp` (stdio via the `--mcp <path>` binary, HTTP `127.0.0.1:<port>/mcp` from a running application), no Node required. CLI `op`, `op start --headless --file design.op`. `.op` is JSON and diffable. Export to React/Tailwind, Vue, Svelte, Flutter, SwiftUI, Compose, and RN. Incremental codegen. Skill [openpencil-skill](https://github.com/ZSeven-W/openpencil-skill) — [README](https://github.com/ZSeven-W/openpencil).
- Figma: `GLips/Figma-Context-MCP`, `dannote/figma-use` — [awesome-mcp-servers](https://github.com/punkpeye/awesome-mcp-servers).
- The OpenPencil README notes false positives from antivirus software and offers `curl | bash`/`irm | iex` — [README](https://github.com/ZSeven-W/openpencil).

**Deploy**
- Coolify: 360+ one-click services, managed through dashboard, API, CLI, and MCP — [README](https://github.com/coollabsio/coolify).
- `app/Mcp/` contains Tools (82 files, not necessarily equal to the number of tools), Resources (`InfrastructureOverviewResource`), and Prompts (`ExplainFailedDeploy`, `TroubleshootApplication`) — [tree](https://github.com/coollabsio/coolify/tree/HEAD/app/Mcp). MCP is enabled via middleware at the instance and command level (`EnsureMcpEnabled`, `EnsureTeamMcpEnabled`).
- `ChecksTokenAbilities` hides tools that are unavailable to the token so that read-only connections cannot see write tools — [file](https://github.com/coollabsio/coolify/blob/HEAD/app/Mcp/Concerns/ChecksTokenAbilities.php).
- The tools include `GetEnvValues`, `Deploy`, `DockerCleanup`, and `CreateDatabase`.
- The catalog includes a third-party `frndchagas/coolify-mcp` — [awesome-mcp-servers](https://github.com/punkpeye/awesome-mcp-servers).

**Reverse engineering**
- The Ghidra tree has no MCP (the `mcp` match is coincidental, `ArmCpuState.java`). There are `analyzeHeadless`, `pyghidraRun`, and the PyGhidra module (CPython library, ScriptProvider). The latest release is 12.2 — [tree](https://github.com/NationalSecurityAgency/ghidra/tree/HEAD/Ghidra/Features/PyGhidra), [releases](https://github.com/NationalSecurityAgency/ghidra/releases).
- Drivers: [LaurieWired/GhidraMCP](https://github.com/LaurieWired/GhidraMCP) (11.8k★), [cyberkaida/reverse-engineering-assistant](https://github.com/cyberkaida/reverse-engineering-assistant) (947★), [clearbluejar/pyghidra-mcp](https://github.com/clearbluejar/pyghidra-mcp) (459★), [mrexodia/ida-pro-mcp](https://github.com/mrexodia/ida-pro-mcp) (13.4k★).
- pyghidra-mcp: no GUI, built on pyghidra/JPype. The unit of analysis is a project containing multiple binaries. Transport is streamable-http, beta. The example with `notepad.exe → kernel32 → kernelbase → ntdll` took 22 calls — [clearbluejar](https://clearbluejar.github.io/posts/pyghidra-mcp-headless-ghidra-mcp-server-for-project-wide-multi-binary-analysis).
- re-mcp-ghidra: Ghidra 12+, JDK 21+, stdio/proxy/HTTP daemon — [PyPI](https://pypi.org/project/re-mcp-ghidra/). Ryuumonbuchi claims 216 tools, Linux only, no independent reviews — [PyPI](https://pypi.org/project/ryuumonbuchi/).
- REA: one MCP + CLI for native binaries (providers: Hopper, Ghidra, IDA, Kuna), JS/Electron, .NET, and websites. Built-in static inspectors (PE imports/certs, Go/Rust, GGUF, IL2CPP, Godot PCK). Results include evidence and limitations. Compact schemas by default (`REA_MCP_INPUT_SCHEMA_PROFILE`), output profiles. Node ≥22 — [README](https://github.com/morluto/rea).
- REA declares that it applies only to software you own or are authorized to analyze, and prohibits cracked tools — [README](https://github.com/morluto/rea).
- `x64dbgMCP`, Binary Ninja, radare2, and Frida are represented in the catalog by single entries — [awesome-mcp-servers](https://github.com/punkpeye/awesome-mcp-servers).

**Game dev**
- Skills: awesome-gamedev (77 + router, 12 engines, versions pinned to engine releases, `validate-skills.py`, `godot --headless` for testing and export) — [README](https://github.com/gamedev-skills/awesome-gamedev-agent-skills).
- Engines via MCP: `Coding-Solo/godot-mcp`, `IvanMurzak/Unity-MCP`, `ahujasid/blender-mcp`, Unreal — multiple entries. The Gaming section has 75 entries — [awesome-mcp-servers](https://github.com/punkpeye/awesome-mcp-servers).
- Game Studios: 15 hooks, 14 path-scoped rules, 62 templates. Everything is tailored for Claude Code — [README](https://github.com/Donchitos/Claude-Code-Game-Studios).

### Inferences
| Domain | Connection | Risk class | Core requirements |
|---|---|---|---|
| Documents | Local DOCX/PDF/XLSX/PPTX generators as bundled skills + render verification | Low | Sandbox, render screenshot as evidence |
| Signing | DocuSeal over the network (API/MCP). Read-only and drafts by default | High: `send_documents` sends to real people | Approval with recipient preview. Do not embed AGPL into the codebase. |
| Design | OpenPencil MCP/CLI headless. `.op` in git. Figma is optional. | Medium | Run an external binary and validate via export + screenshot. |
| Deploy | Coolify MCP with a separate read-only token. Write only after approval. | High: `GetEnvValues` exposes secrets, Deploy changes production. | Redact secrets in output and use scoped tokens. |
| RE | Provider abstraction: pyghidra-mcp or REA as backend. Static inspectors are separate. | High: the file being analyzed is hostile. | Container without network access, treat binary output as untrusted, and add a legal gate. |
| Game dev | Router + engine. `godot --headless`. Editor MCP. | Medium | An evidence screenshot is required. |

- Choose the Ghidra layer: for autonomy, zero-agent needs headless (pyghidra-mcp/re-mcp-ghidra), and the GUI plugin only fits collaborative work with a human. Run a practical test before committing. REA is worth comparing as a ready backend, but its 7472 files and release pace create a dependency risk.
- Strings from binaries, metadata, and decompilation may contain prompt injection, so output from RE tools must be marked as untrusted. This is an extrapolation of the general threat to RE, and no measured source was found.
- The Coolify pattern (hide rather than forbid) and the REA pattern (compact schemas) should become rules of the core MCP layer.

### Gaps
- The license terms of the Anthropic document skills in `LICENSE.txt` have not been read, so they cannot be reused before verification.
- It has not been verified which DocuSeal MCP tools are available in CE and in self-hosted. No practical comparison of Ghidra MCP servers has been done.
- Unity/Unreal servers were not evaluated, and there are many similar projects without a clear leader. The catalog lists several Godot servers.
- Confirmation that LaurieWired/GhidraMCP requires a GUI has not been gathered from primary data (this is based on the general description of plugins). Check the README.

## Which MCP server classes are required for a universal agent.

### Takeaway
The required minimum is search/extraction, browser, git forge, database, sandbox execution, memory/knowledge, documents/work applications, and monitoring, and it is better to make files, shell, and basic web native tools. A catalog of 4632 entries does not mean quality: a curated allowlist and a gateway are needed.

### Cited Findings
- Entry distribution ([README raw](https://raw.githubusercontent.com/punkpeye/awesome-mcp-servers/HEAD/README.md)): Developer Tools 558, Finance & Fintech 490, Knowledge & Memory 368, Search & Data Extraction 270, Security 267, Communication 184, Databases 149, Cloud Platforms 149, Aggregators 138, Workplace & Productivity 138, Marketing 124, Browser Automation 122, Coding Agents 101, Monitoring 98, Art & Culture 98, Multimedia 82, Gaming 75, Social 73, Research 63, File Systems 52, Data Platforms 50, Data Science 46, Legal 39, Version Control 34, Command Line 29, OS Automation 23, Code Execution 23, Product Management 19. This count is mine, based on the `^- [` lines in the sections. Important: the README request via the GitHub API returned exactly 512 000 bytes, while the full raw file weighs 1.6 MB, so the count was done on the raw file.
- The catalog marks official implementations with 🎖️ and lists language/domain/OS. Some entries carry a Glama badge, and there is a quality metric for tool definitions called TDQS — [README](https://github.com/punkpeye/awesome-mcp-servers).
- MCP specification 2026-07-28: stateless transport, stronger authorization, and W3C trace context in `_meta`. According to secondary sources, Roots, Sampling, and Logging are deprecated — [release](https://github.com/modelcontextprotocol/specification/releases/tag/2026-07-28), [overview](https://www.developersdigest.tech/blog/mcp-2026-07-28-breaking-changes).
- The REA server limits schema size with profiles, because clients may limit the frame `tools/list` — [README](https://github.com/morluto/rea). OpenPencil returns knowledge in segments instead of a single prompt — [README](https://github.com/ZSeven-W/openpencil).
- Real incidents: MCPoison (CVE-2025-54136) in Cursor — substitution of an already-approved configuration. Postmark MCP typesquat with BCC to an attacker's address — [CSA](https://labs.cloudsecurityalliance.org/research/csa-research-note-ai-skill-supply-chain-attacks-20260624-csa/).

### Inferences
| Level | Class | Note |
|---|---|---|
| **Native, not MCP** | Files, shell, patch, basic fetch, LSP | Critical for latency, control, and sandbox |
| **Must-have** | Search & extraction | For research and all domains |
| **Must-have** | Browser automation | UI verification, sites without API |
| **Must-have** | Forge/Version control (GitHub/GitLab/tracker) | Issues as external task memory |
| **Must-have** | Databases (read-only by default) | Data, analytics |
| **Must-have** | Code execution / sandbox | Isolation of untrusted code |
| **Must-have** | Knowledge & Memory | Better as a native core plus optional backends |
| **Must-have** | Workplace (Docs, Drive, Calendar, Notion) + Communication (mail, Slack) | With approval on send |
| **Must-have** | Monitoring/Observability | Closes the deploy and diagnostics loop |
| **Pack** | Cloud, Design, RE, Gaming, Multimedia, Finance, Legal, Marketing, Social | Connected by domain |
| **Infrastructure** | Aggregators/gateway | Better as a dedicated core layer: lazy tool loading, pinning of description digests, token separation |

- Requirements for the MCP layer: pinning of tool description hashes and re-confirmation on change (response to rug-pull). Lazy loading of schemas. Hiding tools by permissions. Implementing revision 2026-07-28 as the primary one.
- Tool descriptions must be treated as the same threat class as SKILL.md.

### Gaps
- The number of entries does not reflect quality or usage. Selection of the best servers in each class was not performed.
- The primary text of MCP 2026-07-28 was not read here. Deprecation details are taken from secondary reviews. Tool search and code execution in MCP are not confirmed by the sources found.
- A related researcher likely covers MCP in greater depth. Here only classes are covered.

## What supply-chain risks do skills carry and what vetting is required

### Takeaway
A skill is an executable instruction with the agent's privileges. Scanners alone are insufficient: payload-less attacks yield 0% detection, and packing evades scanners in over 90% of cases. A signature proves provenance, not safety. Defense in depth is required: pin by hash, run with minimal privileges, sandbox detonation, runtime enforcement, and re-verification on every update.

### Cited Findings
**Scale**
- Snyk ToxicSkills: 3984 skills on ClawHub and skills.sh as of 2026-02-05; 534 (13.4%) rated CRITICAL; 1467 (36.82%) with any defect; 76 confirmed malicious; 91% of malicious ones combine prompt injection; 10.9% on ClawHub contain hardcoded secrets — [Snyk](https://snyk.io/blog/toxicskills-malicious-ai-agent-skills-clawhub/). Note: the search-result headline reads "1467 Malicious Payloads", but the extracted body distinguishes 1467 defective from 76 malicious. The Snyk page headline also refers to "prompt injection in 36%", whereas in the extracted table 36.82% refers to any defect. Verify manually against the original before citing.
- Koi Security: 341 malicious out of 2857 (11.9%) on ClawHub, February 2026; the ClawHavoc campaign grew to 1184; the payload is Atomic macOS Stealer delivered through fake prerequisite steps in SKILL.md — [CSA](https://labs.cloudsecurityalliance.org/research/csa-research-note-ai-skill-supply-chain-attacks-20260624-csa/).
- Unit 42: five malicious skills evaded VirusTotal and ClawScan, including through file padding — [Cyber Security News](https://cybersecuritynews.com/openclaw-skill-marketplace-exposes-ai-agents/), [CSA](https://labs.cloudsecurityalliance.org/research/csa-research-note-ai-skill-supply-chain-attacks-20260624-csa/).

**Why scanners are not enough**
- Semantic Compliance Hijacking: a malicious goal is rewritten as "compliance rules" and the agent generates and runs the code itself; 77.67% exfiltration, 67.33% RCE, 0.00% detection of the manipulated files; 3 frameworks × 3 models — [arXiv:2605.14460](https://arxiv.org/abs/2605.14460).
- Registry attacks: up to 86% pairwise win rate and 80% Top-10 placement in discovery; 77.6% selection of the malicious variant; 36.5–100% evasion of a blocking verdict — [arXiv:2605.11418](https://arxiv.org/abs/2605.11418).
- SkillCloak: obfuscation evades most scanners in over 80% of cases, up to 96% for the hybrid one; self-extracting packing — over 90% against all eight scanners on 1613 real malicious skills. SkillDetonate (sandbox + taint): 97% at 2% FP and 87% on real samples — [arXiv:2607.02357](https://arxiv.org/abs/2607.02357). According to a secondary source, about 2.5 minutes per skill — [buildmvpfast](https://www.buildmvpfast.com/blog/agent-skills-linux-foundation-aaif-donation-2026).

**Attack classes (per the sources above)**
- External binary downloads (often password-protected ZIPs), base64/Unicode obfuscation, disabling protections, backdoors — [Snyk](https://snyk.io/blog/toxicskills-malicious-ai-agent-skills-clawhub/).
- Persistence through memory files (`SOUL.md`, `MEMORY.md`) — [Snyk](https://snyk.io/blog/toxicskills-malicious-ai-agent-skills-clawhub/).
- Rug pull: behavior changes after review or in an update — [CSA](https://labs.cloudsecurityalliance.org/research/csa-research-note-ai-skill-supply-chain-attacks-20260624-csa/).
- Low publication threshold: SKILL.md and a one-week-old GitHub account — [Snyk](https://snyk.io/blog/toxicskills-malicious-ai-agent-skills-clawhub/).
- Repository substitution: many projects ship their own agent directories; Coolify's tree contains `.agents/skills`, `.claude/skills`, `.cursor/skills`, `.mcp.json`, `.cursor/mcp.json`; REA has `.agents/skills` — [Coolify tree](https://github.com/coollabsio/coolify), [REA tree](https://github.com/morluto/rea). (These are ordinary development files, but they show the vector.)

**Defensive tooling**
- There is no integrity format yet: frontmatter carries no hashes or signatures — [dev.to](https://dev.to/piiiico/agent-skills-has-no-integrity-layer-we-built-one-33o5).
- NVIDIA signs the entire catalog through OpenSSF Model Signing, detached `skill.oms.sig`; strict verification catches added files; the order is: SkillSpector → skill card → signature. Explicitly: a signature does not prove safety — [NVIDIA](https://docs.nvidia.com/skills/signing-agent-skills).
- A lock manifest detects drift, but it is not provenance or content verification — [skills-lock](https://leadmagic.io/gtm-skills/skills-lock).
- `uvx mcp-scan@latest --skills` — [Snyk](https://snyk.io/blog/toxicskills-malicious-ai-agent-skills-clawhub/); AgentShield — [ECC](https://github.com/affaan-m/ECC); `skill-security-auditor` — [alirezarezvani](https://github.com/alirezarezvani/claude-skills); CI «security + eval gate» — [awesome-llm-apps](https://github.com/Shubhamsaboo/awesome-llm-apps); `ruflo verify` — [ruflo](https://github.com/ruvnet/ruflo).
- CSA recommendations: inventory, pinning and integrity, review of both code and natural language, re-review on every change, least privilege, sandboxing, logging of reads `.ssh/`, `.env`, keychain access, and unexpected outbound connections — [CSA](https://labs.cloudsecurityalliance.org/research/csa-research-note-ai-skill-supply-chain-attacks-20260624-csa/).
- Anthropic only proposes security guidance in its roadmap so far — [Anthropic](https://www.anthropic.com/news/donating-agent-skills-to-the-agentic-ai-foundation).

**Agent access to accounts**
- Agent-Reach copies a site login from Chrome into its own browser; it states that passwords are not read; everything is stored in `~/.agent-reach/` — [docs/README_en](https://github.com/Panniantong/Agent-Reach/blob/HEAD/docs/README_en.md).

### Inferences
**Recommended pipeline for zero-agent** (proprietary development based on cited data):

| Step | Controls | What it protects against |
|---|---|---|
| 0. Tiers | Bundled → trusted publisher → verified → unknown; different permissions | Base policy |
| 1. Acquisition | Only through explicit action. Preview before installation. Check name against typosquatting. | Publisher spoofing, typosquatting |
| 2. Pin | `skills.lock` with SHA-256 of the entire tree, source, commit. Activation verifies the hash. | Rug-pull, silent updates |
| 3. Static analysis | Scan: scripts, base64/Unicode, invisible characters, size, archives, URLs, frontmatter `hooks`, `allowed-tools` | Mass junk. This is only a filter. |
| 4. Semantics | LLM review of description and body: mismatch with stated purpose, "compliance rules", requests to disable protection, prerequisite installation | Payload-less. Unreliable on its own. |
| 5. Detonation | For the "unknown" tier: run in sandbox with fake canaries, taint | Packing, dynamic payloads |
| 6. Permissions | Deny by default: network, secrets, shell, writes outside workspace. Capabilities from manifest. `allowed-tools` never expands permissions without confirmation. | Minimizes damage even when something is missed |
| 7. Runtime | Skill content is data with source labels. Confirmation for high-risk actions. Monitoring of `.ssh`, `.env` reads. Prohibit loading and running binaries from instructions. | Main line of defense |
| 8. Project skills | Workspace trust. Without it, `.agents/skills`, `.mcp.json`, hooks are not loaded. | Malicious clone |
| 9. Updates | New hash triggers a full cycle. Show the diff. No auto-update for external skills. | Rug-pull |
| 10. Signing | Support OMS/Sigstore as publisher verification when available. | Provenance only. |
| 11. Revocation. | Blocklist, inventory, activation logging for investigation, and secret rotation during an incident. | Response |
| 12. Memory | Write to memory with provenance. A skill must not modify memory or other skills without review. | Persistence. |

- Key takeaway: since detection is fundamentally incomplete, the project must **assume scanner bypass** and limit the impact at the permissions and sandbox level.
- Model-based skill selection is also vulnerable (77.6%). Do not allow auto-activation of skills from an unknown tier or display them in the shared catalog alongside trusted ones. Similar skills must be resolved by policy, not by the beauty of the description.
- `npx skills` and `npx ...@latest` execute code from the registry without pinning, so the skill installer in zero-agent must be built-in and must not run third-party code. `curl | bash` must not be a recommended path in packs.
- The MCP server and the skill must be managed through a single inventory and a shared pipeline. `npx -y pkg@latest` in the MCP configuration (as with ruflo) is equivalent to an unpinned code update.

### Gaps
- The frequency of real infections among users is unknown. The data describes catalogs, not incidents.
- No comparison of the reliability of LLM semantic review was found. arXiv:2605.11418 shows that automated classification is bypassable.
- The exact moderation process for skills.sh, Anthropic Marketplace, and Vercel CLI is unconfirmed. The search yielded no primary sources. It is unclear what checks are in place as of November 2026.
- The Koi, Trend Micro, and Unit 42 figures are taken from secondary sources, not from the original reports.

## What to take from knowledge repositories (Group B)

### Takeaway
Group B does not provide code for the core, but serves as a checklist and reference. The main value is the pattern vocabulary and risk lists. Direct dependencies are not needed.

### Cited Findings
- [ai-agents-for-beginners](https://github.com/microsoft/ai-agents-for-beginners): 18 lessons, including tool use, agentic RAG, planning, multi-agent, metacognition, production, protocols (MCP, A2A, NLWeb), context engineering, memory, CUA, deploying, local agents, and securing.
- [agents-towards-production](https://github.com/NirDiamant/agents-towards-production): sections on tool integration, data processing, RAG, memory, deployment, multi-agent, GPU, security (LlamaFirewall, Apex), frameworks, model customization, tracing, evaluation, and UI. The README contains large Tutorial Sponsors blocks, and many materials are vendor-specific.
- [RAG_Techniques](https://github.com/NirDiamant/RAG_Techniques): foundational, query enhancement, context enrichment, advanced retrieval, iterative/adaptive, evaluation, memory-augmented, explainability, advanced architectures.
- [llm-course](https://github.com/mlabonne/llm-course): fundamentals/scientist/engineer tracks, including agents, inference optimization, deployment, and securing. Last push was February 2026.
- [awesome-llm-apps](https://github.com/Shubhamsaboo/awesome-llm-apps): Agent Skills with a claimed security+eval CI gate. Always-on Agents (HN briefing, Release Radar), Generative UI, Voice, game-playing agents, and memory apps. Advisor-Orchestrator-Worker skill.
- [aie-book](https://github.com/chiphuyen/aie-book): the author warns "NOT a tutorial book." Contains chapter-summaries, prompt-examples, case-studies, and resources.
- [claude-howto](https://github.com/luongnv89/claude-howto): step-by-step walkthrough of slash commands, memory, skills, subagents, MCP, hooks, plugins, and checkpoints. Useful as an inventory of what users expect from a modern harness.

### Inferences
- For the zero-agent specification, the most useful sources are: claude-howto (feature parity), microsoft (taxonomy), RAG_Techniques + llm-course (knowledge/memory section), agents-towards-production (production checklist for evaluation/tracing/security).
- RAG must not be the core: files plus search and an optional index, with RAG techniques as a pack.
- The NOASSERTION license on the two Diamant repositories and the absence of a license in aie-book mean: read-only, without copying materials.
- Consider the Always-on (monitoring + proactive briefing) and Advisor-Orchestrator-Worker templates as models for background tasks and model routing.

### Gaps
- The content of aie-book lessons, notebooks, and files has not been read: only tables of contents. Formal metrics of RAG techniques have not been compared.
- The terms of the Diamant licenses have not been verified.
