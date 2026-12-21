# ZeroAgent

**English** · [Русский](README.ru.md) · [Documentation](docs/README.md)

ZeroAgent is a coding agent for the terminal and browser. Run **`bfg`** in a project to ask questions about the code, make edits, run tests and review the results. A model with tool calling is required. A local model works without a ZeroAIMemory account.

[Start](#start) · [Models](#connect-a-model) · [Memory](#connect-zeroaimemory) · [Permissions](#permissions) · [Web search](#web-search) · [Automation](#automation-and-nodes) · [Usage](#measure-usage) · [Troubleshooting](#troubleshooting)

## Start

Download the [Windows or Linux x86-64 archive](https://github.com/ogoun/ZeroAgent/releases/latest) and check the [signature](docs/en/release.md). Both builds include the Operator as `bfg operator`. For a Windows agent and a Debian VM, follow the [Debian connection guide](docs/en/debian-operator.md).

If `bfg` is already on your PATH, open a terminal in your project and run one of these commands.

| Command | Use it to |
| --- | --- |
| `bfg` | Start an interactive session in this folder |
| `bfg ui` | Open the local browser interface using the link and code printed in the terminal |
| `bfg ui --port 8765` | Reuse the same browser origin across launches |
| `bfg models` | List configured models and their availability |
| `bfg doctor` | Check installation, models and resources |
| `bfg --help` | Browse commands. Append `--help` to a subcommand for details |

Try “Read the README, find the command for testing one module and show me the source.” When the agent lists project instructions, review them before you trust the folder. You can decline and work without those instructions. Changing the trusted files requires a new decision.

### Install from source

Install the Rust toolchain required by this repository. From the repository root, install the executable and put `$HOME/.local/bin` on PATH.

```sh
cargo install --locked --path crates/zero-agent --bin bfg --root "$HOME/.local"
```

The browser files ship inside the binary. When changing the web source, run `npm ci` and `npm run build` in `web/` before building Rust. Node.js is only needed to build or test the interface.

### Language and theme

The browser opens in English and follows your system theme. Select **EN** or **РУ** on the sign-in page or in the sidebar. Choose English or Russian and **System**, **Light** or **Dark**. Preview a theme immediately, press Escape to cancel, or select **Apply** to save. Save your work before changing language because the page reloads. Preferences are stored in the browser for the current origin, including its port. The terminal prompts and `bfg --help` default to English. Set `ZA_LANG=ru` for Russian, for example `$env:ZA_LANG='ru'` in PowerShell. Approval prompts use `[y/N]` in both languages.

### Chat on a phone

Open **☰** for project tools. Tap the project name to browse files. Use the arrow to send. On touch devices Enter adds a line, and Ctrl+Enter or ⌘+Enter sends the message. When the agent asks for confirmation, review the action and use the buttons. Typing a reason for declining disables approval.

`bfg ui` listens on the host's loopback interface. To connect from a phone through an existing SSH connection, start `bfg ui --port 8765` on the host. In the phone's SSH client, forward local `127.0.0.1:8765` to `127.0.0.1:8765` on the host. Keep the port and address unchanged. Open the complete one-time link from the terminal in the phone browser and enter the eight-digit code within five minutes. Keep the tunnel open while you work.

## Connect a model

Open `config.toml` in the agent data directory. Set `ZA_HOME` to choose this directory. The defaults are `%LOCALAPPDATA%\zero-agent` on Windows and `$XDG_DATA_HOME/zero-agent` or `~/.local/share/zero-agent` on Linux and macOS. Save configuration as UTF-8. Add endpoint entries to one configuration, keeping each ID unique.

When setting up a new profile, choose an SSD for `ZA_HOME` if available. The agent writes to its journal after each action. The project itself can stay on a hard drive. Changing `ZA_HOME` opens a separate profile with its own settings, trusted folders and history.

### Local models

For a running llama.cpp server on the same machine, start with this profile.

```toml
[models]
default = "local"

[[models.endpoints]]
id = "local"
backend = "llama_cpp"
base_url = "http://127.0.0.1:8080"
max_parallel = 1
```

Check the endpoint with `bfg models` and `bfg ask --model local "Reply with one word"`. If the server is already running, reuse it. Adapt the URL to its listening address. Other local options include Ollama and OpenAI-compatible servers.

```toml
[[models.endpoints]]
id = "ollama-local"
backend = "ollama"
model = "qwen3:8b"

[[models.endpoints]]
id = "compatible"
backend = "openai_compatible"
base_url = "http://127.0.0.1:8000/v1"
model = "my-model"
```

Select a profile with `/model` or `/model local` in the session. Use a local endpoint for `models.default`. An explicit `models.roles.top` takes priority over that default. Switching models clears dialogue carryover between tasks.

### Subscription and API providers

For a ChatGPT subscription through the ZAM proxy, add a profile using a model available to your account. The example uses the local profile name `astra`.

```toml
[[models.endpoints]]
id = "astra"
backend = "codex_subscription"
model = "gpt-6.3-astra"
max_parallel = 1
```

Run `bfg models login`, complete browser sign-in, then run `bfg models probe astra`. Select `/model astra` in the session. [Provider setup and network routing](docs/en/models-mcp.md) describes the proxy and reauthentication. Cloud models receive the submitted context, including tool results. Review what the project may share before selecting one. Routing requests through a proxy and granting access to project memory are separate choices.

For API access, store the provider key in the ZeroAIMemory Vault. Use its entry name as `key_ref`, unlock the Vault and grant the agent token read access. In trusted projects the agent checks the solution Vault first, then the personal Vault. Keep raw keys out of project files and chat.

```toml
[[models.endpoints]]
id = "cloud"
backend = "openai_responses"
model = "your-model-id"
key_ref = "openai"
```

### Ask a second model for advice

The advisor is off by default. Configure a second profile in `[[models.endpoints]]`. In **Settings → Edit → Models → Advisor**, select its ID and click **Apply**. Choose **No** to disable it. The setting applies to all projects in this UI profile. To set the default in `ZA_HOME/config.toml`, use the ID of an existing endpoint, for example `reviewer`.

```toml
[advisor]
enabled = true
endpoint = "reviewer"
```

Start a new task in a trusted project with the full tool set (`--tier full`). The primary agent can call `ask_advisor` when the selected profile differs from its own. Planning and read-only modes exclude this tool. Subagents keep their model.

Even in `auto`, review the destination and the entire question before confirming with `y`. The advisor receives just that question, up to 2,048 UTF-8 bytes. Check it for private information. The conversation, project files and tools are never attached automatically. A reply is limited to 1,024 output tokens. Your provider may charge for each approved request. Declining with **No (N)** sends nothing.

### Optional local skill selection

On the small tier (`--tier small`), bfg can ask a second local llama.cpp server to pick a short skill card when keyword matching finds no clear choice. The feature is off by default. To enable it, first configure a separate, keyless `llama_cpp` profile at `http://127.0.0.1:PORT` without a proxy. Use its ID in `ZA_HOME/config.toml`.

```toml
[skill_router]
enabled = true
endpoint = "local-helper"
```

Enabling this permits automatic local classification. The second model sees the initial task and a numbered list of skill names and short descriptions. It can return one number. Only the matching card can be added to the main user message. The model cannot activate a skill or use tools. Each extra call takes time and tokens. Completed calls appear as `model.usage` with `kind=skill_router`.

This applies only to a new trusted top-level task. Explicit `/name` selections and direct matches take precedence. Attachments, prior conversation, explicit run limits, planning and read-only modes skip classification. If the classifier is unavailable, returns invalid output, or takes longer than three seconds, work continues without its suggestion. [Compare selection with and without the extra call](docs/en/arena.md#skill-card-selection).

## Connect ZeroAIMemory

[ZeroAIMemory](https://github.com/ogoun/ZeroAIMemory) stores project knowledge and work history across sessions. A **solution** identifies the project on the server. An existing solution can be shared across working copies.

1. Run `bfg ui` in the project folder. Open **Project → Connect ZeroAgentMemory**.
2. If prompted, select **Connect server**. Enter the server root URL without `/api/v1`. Use HTTPS for a remote server. Issue a dedicated agent token in ZeroAIMemory and paste it into the masked field. Keep it out of chat. The connection test checks the address and token.
3. Keep the existing link, select a solution, or choose **Create here using the folder name**. For a new link, bfg writes `.zeroaimemory/solution.toml` in this folder. It leaves project files in place.
4. Choose hints, read-only access or full access. Check the folder before granting trust. Confirm the link and access when prompted. A saved server alone leaves project access off.
5. Check `/memory status` for the server, binding, permissions and active mode. Ask the agent to find an existing decision, then inspect the activity for that run.

**Already have project history?** Select **Connect and migrate data → Prepare migration**. This requests full access. You can copy ZeroAIMemory’s original assignment for another client. **Insert into bfg draft** uses a separate version for the built-in tools. Review the draft, then send it to start the work. Connecting alone leaves the history untouched.

In the main Git worktree you can select **Update code map before migration**. This optional step uses `zam` from your PATH. Check the destination and confirm sending paths, names, references, hashes and permitted signatures. Files missing from this working copy will be removed from the server map. On return, review the assignment. Updating the map leaves the draft unsent.

The draft asks the agent to check for duplicates, link facts to the files it reads and report omissions. It excludes internal files under `.zeroaimemory` and `.git` as sources. Those links let memory flag outdated facts when files change. If the server supports `reject_secrets`, bfg enables scanning when it creates or updates notes. This server check does not cover log entries.

For the unedited draft, five consecutive successful searches after a confirmed write trigger the final report. Reading another file or writing a new entry restarts the check. Follow-up instructions and unfinished plans take precedence. Review the report for remaining work.

**Import from another agent.** With full access, open **Project → ZeroAgentMemory settings → Import from another agent**. Choose a UTF-8 file up to 1 MiB. For example, select `MEMORY.md`, `CLAUDE.md`, an editor rule in `.mdc` format, a text file or a JSON settings file. Review the title and text, remove sensitive details and keep up to 32 KiB and 2048 lines. Confirm the selection and click **Save note**.

For JSON, the browser extracts supported language, output style, thinking mode, indentation, formatting and line ending preferences. Other fields, including environment variables, permissions and hooks, are excluded. The reviewed excerpt becomes a searchable project note tagged `agent-import` and `tainted`. It does not change bfg settings or permissions. The server must support `reject_secrets`. Repeating a save with the same title and text checks the stored copy. Editing the text creates a separate note.

`bfg reflect` skips notes tagged `tainted` without sending them to its model. You can still search and read them. On ZeroAIMemory 0.0.42 and 0.0.43, leave local processing and local drafts with agent review disabled for these notes. Those modes send the text to the server’s model before `bfg` can check the tag.

With full access, open **Project → ZeroAgentMemory settings → Save the latest reply as a report** after the agent responds. Review the title and Markdown, remove any sensitive data and confirm. Only the approved text goes to the owner's reports. No linked files are attached. A saved report is immutable. If the connection drops, retry with the same title and text to avoid duplicates.

Use **Project → ZeroAgentMemory settings** to change access or manage the code map. Access must be confirmed again after restarting. **Disconnect this project** persists across restarts of `bfg ui` and keeps the server solution, link file and other projects intact.

| In a session | In a scripted run | Access |
| --- | --- | --- |
| `/memory off` | Omit memory flags | Disable memory for new tasks |
| `/memory` | `--recall` | Receive relevant hints |
| `/memory read` | `--memory-read` | Also search and read entries |
| `/memory full` | `--memory` | Also write and save snapshots in a trusted project, subject to server permissions |

For terminal setup, supply `ZA_MEMORY_TOKEN` through the launching environment. Use `/memory setup` to configure the server for the first time, or set the following in `ZA_HOME/config.toml`.

```toml
[memory]
enabled = true
url = "http://127.0.0.1:7700"
```

An example project binding follows. Replace the sample ID with the server's solution ID in **`.zeroaimemory/solution.toml`**, separate from the agent configuration.

```toml
agent_solution_id = "00000000-0000-0000-0000-000000000001"
```

A machine name is optional. To override the host name sent with requests, use this variant of the memory section and uncomment `machine`.

```toml
[memory]
url = "http://127.0.0.1:7700"
# machine = "workstation"
enabled = true
```

Inspect recorded activity with `bfg memory activity --project . --json`. Review failed writes with `bfg memory outbox --project . list` before retrying them with `bfg memory outbox --project . retry`. Full mode can send prompts, file paths, hashes, summaries, tool information and session snapshots to the memory server. The model may see retrieved material. Choose the least access that covers the task.

Open **Memory history** or run `/memory activity` to check a tool failure. The reason next to **Declined** can indicate invalid arguments, a missing attachment search, a connection issue or an access problem. Missing and inaccessible references share a single message. Later successful retries have their own rows. In JSON, the optional `refusal` field contains a code. Older events may have no code.

## Permissions

The default `ask` mode asks before edits and commands. At **`[y/N]`**, enter `y` or `yes` to approve. Enter, `n` and `no` decline. The prompt uses the same keys in both languages.

- Use `/mode auto` to allow routine edits and commands in a trusted folder. Destructive or unrecognized commands, requests outside granted access and explicit `ask` rules still need approval. Use `/mode ask` to return.
- Use `/rule` at an edit prompt to authorize further edits of that one previously read file in a trusted project. Check the path before confirming. The permission ends at a manual pause, the end of the task or exit.
- Use `/pause` to leave a decision pending, then `/resume` to choose a task in the same folder. Use `/history` to reopen a compatible completed conversation and `/new` to start a separate one.
- Use `bfg trust --project . --revoke` to revoke project trust. Inspect the audit trail with `bfg audit --project . --verify`.

The local **Pause** button and the first Ctrl+C during generation save the request in the project journal before interrupting the main task. If the process exits, run `bfg` in the same folder and use `/resume` to apply the pending pause. The default SQLite `NORMAL` setting survives a process crash. A power loss or operating system crash can discard recent journal entries. Cancellation, worker controls and remote commands still require `FULL` synchronization.

Use policy rules for restrictions that should persist across sessions. Adapt any example paths to your machine before granting access.

```toml
[policy]
allow_bypass = false

[[policy.rules]]
action = "deny"
command = "git push*"

[[policy.rules]]
action = "allow"
command = "cargo test"

[[policy.rules]]
action = "ask"
tool = "edit"
path = "migrations/**"

[[policy.rules]]
action = "deny"
domain = "*.example.com"

[[policy.grants]]
path = "D:/datasets"
mode = "ro"
reason = "datasets"
```

## Images and other attachments

To inspect one open application, use the [optional desktop helper](desktop/README.md) on Windows or Linux X11. Review the PNG and the list of controls before dropping both files into the message box. Each snapshot requires a separate confirmation.

In `bfg ui`, use the paperclip, drop files onto the message field, or paste a screenshot. Check the thumbnails and remove individual files before sending. You can mix up to four files. Sending a picture without a caption asks for a description.

- For a short question such as “What is shown in the attached image?”, the agent can answer from the uploaded pixels with tools disabled. This shortcut recognizes a limited set of English and Russian phrases. To explicitly disable tool calls in a project task, end your request with the separate sentence “No tools.” To compare a picture with a project file, include its path in the question.
- For a file already in the project, ask “What’s shown in `screenshots/error.png`?” For paths with spaces, quote the full path relative to the project root, as in “What order number is shown in `Order screenshots/Order details.png`?” The agent uses `read` with the usual project file permissions. General chat can see uploaded files but cannot open project paths.
- Choose a local vision model. For llama.cpp, load the matching projector with `--mmproj` and check for `modalities.vision` in `/props`. PNG, JPEG and WebP are supported. Images together can use up to 8 MiB and 16,777,216 pixels, with at most 8192 pixels per side. Cloud routes block binary inputs.
- In the model picker or Settings, choose **Check llama.cpp** to see whether image input is enabled, disabled or unknown. The same information is available in `bfg doctor` for `LLAMA_URL`.
- When llama.cpp reports `modalities.vision=false`, bfg stops an image upload before sending the message to the model. In a project, `read` can still return file size and type. After switching models, attach the picture again. If the server omits this field, bfg keeps image input available for local models.
- Each UTF-8 or CSV source can be up to 1 MiB. Use the preview to select lines or records. The combined text limit is 8 KiB.

Image bytes are available only during the current task. Attach them again after a restart. The project journal can contain file names, text excerpts and the model’s reply. Mask sensitive material before sending. Automatic ZeroAIMemory recall uses the task text. Uploads are not imported into memory. For documents already indexed there, the agent can search project attachments and read recognized text by page. Check critical numbers against the original.

On Windows with a local OCR language installed, ZeroAgent can cross-check an isolated number in an opaque image. Only matching readings of 3 to 12 digits at two scales accompany the original image as a hint. If the task contains one image and the reply consists of 3 to 12 digits that disagree with OCR, the UI shows a separate warning. The model's reply stays intact. The project records the mismatch without copying the OCR value into the alert. Either reading can be wrong, so check important values against the original.

For a scan already indexed by ZeroAIMemory with OCR enabled, try “Find the scan containing ‘dispatch’ in this project's attachments. Read page 1 and tell me the shipment number.” If a search misses a word, try another distinctive word from the scan or give the document ID `d:…` and page number. PaddleOCR can confuse similar letters in different alphabets.

Memory returns the page text. To check colors, diagram labels or layout, attach the original image or give its project path. You can use both sources in a single request. For example, “Find the scan containing ‘dispatch’ in memory and read the shipment number on page 1. Open ‘Scans/Invoice.png’ and tell me the color of the stamp.”

## Work with a project

Open **Files** in the browser to navigate directories, preview supported text and media, and inspect metadata. **Checkpoints** lists saved states separately from the conversation. Check the target carefully before restoring a checkpoint. Close panels with Escape. Review the progress and tool calls when a task asks for input or fails.

To preview a page in the conversation, ask for a complete HTML document in a single `html` code block with no surrounding text. The preview opens after the closing fence. Use **Source** to see the code or **Save SVG view** for a static copy of the top of the cleaned page at the current preview size. Open **Preview HTML** to compare versions or save the cleaned HTML. The preview removes scripts, styles and external resources. It does not open server links from messages.

```sh
bfg run --project . --mode read-only "Find the component that handles file uploads"
bfg run --project . --mode ask "Fix the failing parser test and rerun it"
bfg run --project . --team "Where is the timeout set? | Which tests cover cancellation?"
bfg run --project . --review --pair "Review how the parser handles empty input"
bfg progress --project .
bfg checkpoints list --project .
```

For project-specific instructions, list skills with `/skills` and run one with a task, e.g. `/skill review Check cancellation`. Review external skills and MCP tools before allowing them to run. [Model and MCP configuration](docs/en/models-mcp.md) covers the provider-specific setup.

```toml
[skills]
enabled = true
dirs = ["D:/skills"]
max_entries = 1000
```

### Web search

DuckDuckGo works without a separate search service. To keep URL fetching but turn off search, select `off` as the provider. Configure rate, port and response size limits for your environment.

```toml
[web]
enabled = true
robots = true
max_bytes = 5242880
requests_per_minute = 60
ports = [80, 443, 8080, 8443]

[web.search]
provider = "duckduckgo"
# provider = "off"
```

If you run your own SearXNG service, replace the search subsection with the following and point the URL at that service.

```toml
[web.search]
provider = "searxng"
url = "http://127.0.0.1:8888"
```

## Automation and nodes

Use `bfg daemon` to keep a session available. Supply `--project` for each project and `--headless` to run without the browser. Review the time zone, project permissions and next occurrences before enabling automation.

```sh
bfg schedule add --cron "0 9 * * 1-5" --timezone Europe/Moscow --dry-run "Review changes"
bfg schedule watch
```

To connect a host you administer, enable the Operator listener in settings and create an invitation for a named node. A single-use invitation expires in ten minutes. Transfer it securely outside the project. On the node, pipe the invitation to `bfg operator join --agent HOST:PORT`, then run `bfg operator run --once` to test connectivity. Keep `bfg operator run` running to accept work. Use the node name in tasks. Keep credentials and invitation contents out of prompts. Revoke a node with `bfg operator revoke NAME` on the agent.

## Measure usage

Use a run ID from the journal to inspect calls and cost. When comparing modes, hold the model, starting files, cache settings and acceptance tests constant. Count all requests, including retries, tool results and subagents. A shorter prompt only lowers total usage if extra calls do not offset it.

```sh
bfg cost
bfg cost --project . --run RUN --memory --json
bfg stats --project . --run RUN --json
bfg inspect --project . --run RUN --turn 1
bfg journal export --project . --run RUN
```

Configure actual provider prices for cost limits. The values below are examples. This complete model section replaces the minimal one above. It assigns local workers and sets resource margins.

```toml
[models]
default = "local"

[[models.endpoints]]
id = "local"
backend = "llama_cpp"
base_url = "http://127.0.0.1:8080"
max_parallel = 2

[[models.endpoints]]
id = "claude"
backend = "anthropic"
model = "your-model-id"
key_ref = "anthropic"
daily_budget_usd = 5.0
price = { input_per_mtok = 3.0, output_per_mtok = 15.0 }

[models.roles]
worker = "local"

[resources]
vram_reserve_mib = 1024
disk_margin_mib = 5120
nvidia_smi = "nvidia-smi"
```

Run budgets can limit tokens, compute time, cost, steps and elapsed time.

```toml
[budgets.run]
tokens = 200000
gpu_ms = 600000
usd = 2.0
steps = 50
duration_ms = 1800000
```

### Context

Adjust context pressure thresholds separately from run budgets. To try bounded carryover from earlier turns, add `dialogue_history = true` to this section. This opt-in setting keeps the most recent exchange intact. For earlier replies of at least 2 KiB with lines up to 4096 bytes, the model gets the beginning, the end and a reference. A unique identifier such as `AB78`, a numbered label such as `Item 129` or a clear line number such as `the twenty-first line` can add one matching line up to 512 bytes. A final instruction such as “Only that line” can refer back to the same selection. For a short range such as `lines 12–15` or two neighbors such as `rows 12 and 13`, the model can receive up to five consecutive lines within the same 512-byte limit. It can ask for more with `read_table`. Lines start at 1 and include blank lines. Retrieval, retained dialogue and the model's own context length affect usage independently.

```toml
[context]
tier = "standard"
compact_at = 0.75
prune_at = 0.65
spill_share = 0.15
```

## Troubleshooting

| Symptom | First check |
| --- | --- |
| No working model | Check `bfg doctor` and `bfg models`, the configured URL and the server's tool support. |
| Server check passes but memory is off | Inspect `/memory status`, project trust, the solution binding and the selected project access mode. |
| An edit still asks in auto mode | Read the proposed operation and inspect the policy, scope and trust state. |
| The browser requests a new code | Reopen the link printed by the active `bfg ui` instance and enter its code. |
| A tool fails | Look up the run with `bfg progress` and inspect the failed turn before retrying. |

Back up the agent data directory, including `projects/<project_id>/journal.db`, before migrating machines. Follow the [specification](docs/en/specs/2026-11-06-zero-agent-tz/README.md), [roadmap](docs/en/plans/2026-11-06-roadmap.md), [design decisions](docs/adr/) and [changelog](CHANGELOG.md) for project status and technical details.

[MIT license](LICENSE)
