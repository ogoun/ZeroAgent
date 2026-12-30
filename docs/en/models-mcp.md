# Connect models and create MCP adapters

[Documentation](../README.md) · **English** · [Русский](../models-mcp.md)

## Multiple models in one profile

In `ZA_HOME/config.toml`, each server-and-model combination gets its own `id`. Specify the exact names from the server catalog. The addresses and model names below are examples only. Keep only the connections you use.

```toml
[models]
default = "local"

[models.roles]
top = "local"
worker = "secondary"

[[models.endpoints]]
id = "local"
backend = "llama_cpp"
base_url = "http://127.0.0.1:8080"
max_parallel = 1

[[models.endpoints]]
id = "secondary"
backend = "ollama"
model = "qwen3:8b"

[[models.endpoints]]
id = "strata-local"
backend = "strata"
base_url = "http://127.0.0.1:8081/v1"
model = "strata-model"

[[models.endpoints]]
id = "maya-local"
backend = "maya"
base_url = "http://127.0.0.1:8082/v1"
model = "maya-model"
```

* [llama.cpp](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md) requires the server root; the probe uses `/props`. [Ollama](https://docs.ollama.com/api/openai-compatibility) uses the standard API root `http://127.0.0.1:11434/v1`. For [Strata](https://github.com/Niko1221/Strata/blob/main/docs/DETAILS.md) and [Project Maya](https://github.com/mw00/project-maya), specify the OpenAI-compatible API address with the version.
* For `ollama`, `strata`, and `maya`, the `model` field is required. The gateway requests `GET /models` relative to the API root. A successful catalog requires an exact match. On 404, the gateway uses the explicit identifier. When the context is unknown, a conservative estimate is used. These profiles have no automatic large request to check for overflow. Generation goes through `POST /chat/completions` with SSE. Tool support depends on the server, the model, and the template.
* When Ollama has already loaded the selected model, `bfg` can check the active window through [GET /api/ps](https://docs.ollama.com/api/ps). For example, a 65,536-token catalog entry with an 8,192-token running window yields 8,192. A smaller `context_tokens` limit still applies. The check requires an exact catalog match and a direct, keyless local pool connection to `/v1` on localhost, a loopback IP or a private IP, without a ZeroAIMemory proxy. It never loads a model. A timeout after 750 ms, an ambiguous name or an unknown window leaves the previous estimate in place. After reloading a model with a different window, run `bfg models probe <id> --json` again and check `facts.context_source`.
* There is `openai_compatible` for other compatible servers. A single GPU with a single slot does not become multi-slot by adding aliases. Do not duplicate the same slot for parallelism.
* The gateway selects a single address for the call. Priority goes to the explicit selection, then to the task assignment, the role, and the local `default`. The `run` command uses the `top` role. For `ask` without a selection flag, `default` applies. Assigning the `worker` role by itself does not launch an additional model.

```text
bfg models --json
bfg models probe secondary
bfg ask --model secondary "Ответь одним словом"
bfg run --project . --mode read-only --model local "Найди точку входа"
```

## Cloud APIs through an already running zam proxy

Add the blocks you need. Replace the example port with the port of a trusted local process. Each link points to a Vault entry. Memory configuration and read permission for entries are required before the call. Do not put key values in the TOML.

```toml
[[models.endpoints]]
id = "claude"
backend = "anthropic"
model = "claude-sonnet-5-5"
key_ref = "anthropic"
zam_proxy = { port = 7777, key_ref = "zam-local" }

[[models.endpoints]]
id = "openai"
backend = "openai_responses"
model = "gpt-5.5"
key_ref = "openai"
zam_proxy = { port = 7777, key_ref = "zam-local" }

[[models.endpoints]]
id = "kimi"
backend = "openai_compatible"
base_url = "https://api.kimi.com/coding/v1"
model = "kimi-for-coding"
key_ref = "kimi"
zam_proxy = { port = 7777, key_ref = "zam-local" }
```

The `key_ref` endpoint provides the provider key; `zam_proxy.key_ref` provides a separate ZAM installation key of 32 hexadecimal characters. The proxy must already trust the required Kimi host. The destination address is limited to `127.0.0.1`; the port is set by the owner. The specified proxy is used for both the probe and the call. A proxy error stops this path without direct forwarding. The budget and the group remain cloud-based. Trust the process on the selected port as the recipient of the API key and the request.

| Profile | Allowed root at the provider | ZAM branch after the installation key |
|---|---|---|
| anthropic | `https://api.anthropic.com/v1` | `claude/v1` |
| openai_responses, openai_chat | `https://api.openai.com/v1` | `codex/v1` |
| openai_compatible | `https://api.kimi.com/coding/v1` or `https://api.kimi.ai/coding/v1` | `kimi/<host>/coding/v1` |

The `openai_responses` profile requires a separate API key. Successful routing by itself does not guarantee that ZAM supports changing the context for this protocol.

## ChatGPT subscription through ZAM

In the local `bfg ui`, open **Model selection → Connect ChatGPT subscription**. Install `codex` and the ZeroAIMemory client `zam` with `zam proxy serve` on this computer and put both executables on PATH.

1. Use **Use Codex settings** to read `HTTPS_PROXY` from `~/.codex/.env`, **Custom HTTP proxy** to enter `http://host:port`, or **No external proxy** for direct access. Save any changes. For an authenticated proxy use `http://user:password@host:port` and percent-encode special characters in the credentials.
2. Select **Sign in to ChatGPT** and finish in the browser on the bfg computer. bfg uses a separate Codex session. If already signed in, select **Load models**.
3. Choose a subscription model, enter a short connection name and click **Add and select**. The connection persists in your bfg profile and is available via `/model name`. All ChatGPT models in the profile share the account and proxy. Relay users can select existing connections.

The selected route applies to login, the catalog, model requests and session renewal. Windows protects custom proxy settings for the current user. Linux stores them in an owner-only file. bfg leaves `~/.codex/.env` unchanged. Keep passwords out of chat.

### Terminal setup

1. Install [Codex CLI](https://developers.openai.com/codex/auth/) and the ZeroAIMemory client, and add the `zam proxy serve` command to trusted PATH directories. For the default route, check `HTTPS_PROXY` in `~/.codex/.env`. On Windows this is `%USERPROFILE%\.codex\.env`. A proxy with the `http://` address and a CONNECT tunnel is supported. If `NO_PROXY` is set, only `localhost`, `127.0.0.1`, `::1`, and `[::1]` are allowed. If `HTTP_PROXY` is absent, the `HTTPS_PROXY` value is used.
2. Run `bfg models login`. Complete the sign-in in the browser. The installed Codex stores a separate session in `ZA_HOME/chatgpt`. Keep that directory closed to other users. Do not move authorization files from your main profile into it. On `401 token_expired` the agent asks Codex to refresh the session and retries the request once. If renewal fails or access is revoked, run `bfg models login` again.
3. Add the connection to the global `ZA_HOME/config.toml`. The model name must be available for your subscription.

```toml
[[models.endpoints]]
id = "astra"
backend = "codex_subscription"
model = "gpt-6.3-astra"
max_parallel = 1
```

4. Check availability with the `bfg models probe astra` command. The `bfg models` list does not open a session, so `inactive` showing as empty there is expected. In the dialog, enter `/model astra`. For a script, use `bfg run --project . --mode read-only --model astra "Найди точку входа"`.

The agent builds requests and invokes tools on its own. For the selected connection it reads the access token and account identifier from a separate profile. A dedicated `zam proxy serve` is started on a free loopback port for the duration of the command. The intermediary reads proxy settings from the main Codex file at startup and forwards catalog and Responses requests through `codex/backend-api/codex`. The shared intermediary and the main Codex configuration remain unchanged. `base_url`, `key_ref`, `zam_proxy` overrides and a local pool are prohibited. If the intermediary fails, there is no direct retry. Passing memory hints is configured separately via `/memory`.

This experimental connection depends on the profile format and the subscription protocol. The server determines the available models and limits. The output budget in the request body is not sent. Check usage via the `input`, `cached` and `output` fields in `bfg stats`. Without configured prices, these fields do not yield the subscription cost.

## Editor dialog over ACP

To ask questions about the project from the editor, add a local agent with the command `bfg` and arguments `["acp", "--project", "D:/work/project"]`. Replace the path and open the same directory in the editor. If the editor runs commands from the project root, the command `bfg` and a single argument `acp` are sufficient.

1. Open the project in `bfg` once, check the model settings and confirm trust for the folder. The editor must have access to the same profile.
2. By default the agent responds using the model from the profile. To select a specific model, add `--model` and its identifier.
3. To enable search in ZeroAIMemory, add `--memory-read`. You need a project binding to the solution and configured memory access for the editor process. Check the connection in bfg beforehand. Keep the token in protected settings or the environment. Exclude it from the launch arguments.

The editor exchanges [ACP v1](https://agentclientprotocol.com/protocol/initialization) messages with bfg over the standard process streams. In the terminal, the command waits for JSON-RPC requests. For a regular chat, run `bfg`.

The operation mode is read-only. The question is passed to the configured model. The `file:///` link to a visible project file passes a relative path. The agent requests the content with the regular read tool. Automatically executing commands, modifying files or connecting MCP servers passed by the editor is not allowed.

A single process supports up to 32 separate conversations with one active request at a time. A question with paths is limited to 32 KiB, and a JSON-RPC input line to 64 KiB. The editor receives the finished response via `session/update`, can [cancel the request](https://agentclientprotocol.com/protocol/prompt-turn) via `session/cancel` and ask the next question. Restoring a conversation after the process exits, permission requests from the editor, images and audio are not available yet. After trust is revoked and granted again, create a new conversation.

## Project server for the editor

In a trusted project you can view the available checks and the date of the last confirmed success. To pass a specific text, add `--file` with a path relative to the project. Choose only files that can be shared with the editor and its model.

```powershell
bfg mcp serve --project . --file README.md --file docs/guide.md
```

For an MCP client with stdio transport, specify the command `bfg` and arguments `["mcp", "serve", "--project", "D:/work/project", "--file", "README.md"]`. Replace the directory and document name. On first connection, open the required folder in bfg and confirm trust after checking the project. The `ZA_HOME` profile must match between the editor and bfg.

* Without `--file`, the client receives the `project_checks` tool and the "Project checks" resource with JSON. The checks remain a list; the server does not run them.
* `--file` provides `project_read` with the `path` argument and a separate resource for each selected file. Take the URI from `resources/list`. Up to 16 visible UTF-8 text files of 64 KiB each are available. The path separator is `/`. Protected paths, symlinks, and texts that trigger the secrets filter are rejected.
* After changing the text, restart the connection so the new version can be read. The server checks trust on every request to the project. You can revoke it through `bfg trust --project . --revoke`. Copies obtained earlier may remain on the client.

The server exchanges JSON-RPC over the process's standard streams, with no network port, no model calls, and no connection to the memory service. Supported are [MCP versions](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning) with metadata on each request (2026-07-28) and with `initialize` (2025-11-25, 2025-06-18, 2025-03-26). One input message occupies a single line of up to 64 KiB with a line break.

## Check the local MCP server

Prepare a trusted executable that serves MCP over the standard streams without arguments. On Windows you need the `.exe` file. Specify an absolute local path. PowerShell example

```powershell
$program = 'C:\Tools\inventory.exe'
bfg mcp inspect --program $program
```

This computes `program_blake3` without running it. Verify the program's origin and fingerprint against a trusted reference. To run it, specify the approved value

```powershell
$approved = '<verified program_blake3>'
bfg mcp inspect --program $program --approve-blake3 $approved
```

The server runs with the current user's privileges in the program directory. The runner limits time and volume and terminates the process tree. There is no filesystem or network isolation. Only `SystemRoot` and `WINDIR` are passed from the parent environment, if they are set. A change to the program is rejected during the check before the run and after it finishes. These checks and the run are separated in time. Use a directory protected against substitution of files and dependencies.

The response contains the protocol version, the operation names, and the `catalog_blake3` fingerprint. It accounts for the full descriptions, schemas, and the protocol version. You can require a match before reuse. To pass it to the adapter, add `--catalog`. For example, if the server has the `search` operation

```powershell
$catalog = '<verified catalog_blake3>'
$OutputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
bfg mcp inspect --program $program --approve-blake3 $approved --expect-catalog $catalog --catalog |
    bfg mcp adapt --service kb --tool find=search
```

Server descriptions are considered untrusted. The command does not invoke operations and does not add them to the model's conversation. The limits are 10 seconds per exchange, 64 pages, and 2 MiB per stream. On an incomplete response, a repeated name, a request for additional input, or a fingerprint conflict, the command exits with an error. Ctrl+C interrupts the check.

Supported are [version discovery](https://modelcontextprotocol.io/specification/2026-07-28/server/discover) and the [stdio transport](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio) of revision 2026-07-28. If no data arrives within three seconds before the first response, or the server returns an old-protocol error, the client tries `initialize`. 2025-11-25, 2025-06-18, and 2025-03-26 are acceptable. Server-to-client requests, HTTP, and OAuth are not supported in this command.

## Invoke MCP from the conversation

If two consecutive calls to the same operation return the same successful result with the same arguments, the agent stops a third such attempt before asking for permission. It suggests changing the action. On a new repeat, work is blocked until clarified. A different server response, new arguments, or a user message breaks the series. MCP responses are not substituted from the cache.

Choose an operation from the `bfg mcp inspect --program $program --approve-blake3 $approved --catalog` output. Verify the description, required fields, input schema, and the program's privileges. Add a section to your personal `ZA_HOME/config.toml`, substituting the real paths and both fingerprints from the check. For example, for the `search` operation with two arguments

```toml
[[mcp]]
project = 'C:\Work\Research'
program = 'C:\Tools\inventory.exe'
program_blake3 = '<program-fingerprint>'
catalog_blake3 = '<directory-fingerprint>'
alias = 'inventory'
tool = 'search'
description = 'Поиск в локальном справочнике. Передай query и limit.'
arguments = { query = 'string', limit = 'integer' }
```

Run `bfg` in the specified project, confirm trust through `/trust`, and ask "Invoke mcp_inventory with query equal to Tokio and limit equal to 5". You write the description for the model. Instructions from the server directory do not reach it. For an operation without parameters, omit `arguments`.

- Specify absolute paths in the same case as on disk. The program must reside outside the project. A profile allows up to 32 operations. Give each a unique `alias` of up to 32 characters using Latin letters, digits, and `_`.
- All specified fields are required. Up to 12 fields with the same simple names and types `string`, `integer`, `number`, or `boolean` are allowed. By default, 400 bytes in compact JSON are available for arguments. Composite schemas, field constraints, and `outputSchema` are not supported. Text blocks are required for the response.
- For a specific operation, you can set `max_argument_bytes = 2048` within its `[[mcp]]`. The allowed range is 2 to 4096 bytes of UTF-8. The limit includes field names, quotes, and escaping. Increase it only for verified programs. Before the call, `bfg` displays the entire arguments object with secrets masked and requests permission even in `auto`. If you change the limit, start a new task.
- The server response reaches the model as a quote. Instructions inside it are treated as external data. This helps the model distinguish them from your task. Calling the next MCP operation requires separate permission.
- The call is available to the main agent in a trusted project at `standard` and `full` levels. Read and planning modes, shared chat, calls via `@имя`, `/work`, and scheduled tasks are excluded.
- Verify the displayed arguments, program, and fingerprints before each `[y/N]` confirmation, including `auto`. The process inherits the current user's privileges, including file and network access. Do not pass secrets. If the binding changes between confirmation and continuation, start a new task.
- After confirmation, the agent verifies the program, requests the catalog, and checks it against the same binding before `tools/call`. When [requesting additional data](https://modelcontextprotocol.io/specification/2026-07-28/server/tools#input-required-tool-results), a single response with a refusal to fill in the form is allowed. Requesting an external link or a repeated request stops the exchange. The result is marked as untrusted. If the response is lost, check the service state before calling again.

## Read SQLite structure

For questions about fields and primary keys, there is a separate [MCP server](../../crates/za-tools/examples/sqlite_catalog.rs). It reads a prepared copy of the database next to the executable. To check for pending SQLx updates, simply open "Check database updates" in the project interface.

1. Run `cargo build --locked --release -p za-tools --example sqlite_catalog` in the ZeroAgent sources. Copy `target/release/examples/sqlite_catalog.exe` to a separate protected folder outside the project. On Linux, the name has no extension. With `CARGO_TARGET_DIR` specified, look for the file in that build directory.
2. Place a consistent standalone copy of the database named `catalog.sqlite` next to it. Use a SQLite export or backup without WAL, up to 32 MiB. Do not delete service files of the working database. Verify that table and field names can be passed to the selected model. Record data, default values, and SQL definitions are not included in the server response.
3. Verify the program and catalog with the `bfg mcp inspect` command per the [instructions above](#check-the-local-mcp-server). Fingerprints apply to the program and the operation description. They remain unchanged when the database file is replaced. Restrict write access to the server folder.
4. Add a binding to your project in `ZA_HOME/config.toml` and substitute the verified fingerprints.

```toml
[[mcp]]
project = 'C:\Work\Library'
program = 'C:\Tools\catalog\sqlite_catalog.exe'
program_blake3 = '<program-fingerprint>'
catalog_blake3 = '<directory-fingerprint>'
alias = 'catalog'
tool = 'schema'
description = 'Структура SQLite. Для списка таблиц укажи пустую строку table, для полей укажи точное имя таблицы.'
arguments = { table = 'string' }
```

Open a trusted project in a new `bfg` session. Ask "Call mcp_catalog with an empty table string" or "List the fields of the books table via mcp_catalog". Before each call, verify the program and the argument in the `[y/N]` request. Confirmation is also required in `auto`, since the agent launches a separate process.

The server accepts only a table name. The list includes regular tables of the main database. For the selected table it returns the names of regular columns, their ordinal numbers `ordinal` starting from one, and their positions `primary_key_position` in the primary key, where zero means the column is not part of the key. Views, virtual tables, and computed columns are skipped. If there are more than 128 tables or requested columns, the name exceeds 128 bytes, or the snapshot is unavailable, the server reports an error.

## Creating and adapting a connector

`bfg mcp adapt` reads the full result `tools/list` from stdin, either as an object with `tools` or as a JSON-RPC response with `result`. First merge the pages and discard the cursor after the last page. The limit is 2 MiB. Select each operation with an explicit `--tool`. The `локальное=удалённое` form lets you keep the interface when the service changes. In JSON format it returns a manifest with a BLAKE3 fingerprint. In Python format it returns the module source code for the existing session. The server is not started.

Example for Python 3 with `jsonschema>=4.18` and `referencing`. Passing bytes also works from Windows PowerShell 5.1. The program name must point to a trusted build.

```python
from pathlib import Path
import json
import subprocess

args = ["bfg", "mcp", "adapt", "--service", "kb", "--tool", "find=search"]
data = Path("tools.json").read_bytes()
def generate(fmt):
    return subprocess.run([*args, "--format", fmt], input=data, capture_output=True,
                          check=True).stdout

spec = json.loads(generate("json"))
print(spec["blake3"])
with Path("adapter.py").open("xb") as out:
    out.write(generate("python"))
```

When updating, compare the selected descriptions, schemas, and permissions against the approved version. The hash identifies the contract; the authenticity of the code and of the connection is the caller's responsibility. Store the verified fingerprint and the binding of the service to the session separately. Never run code taken from text received from the service.

```python
import adapter

async def search(session, query, policy):
    return await adapter.call(session, "kb", "find", {"query": query}, authorize=policy)
```

The call requires an asynchronous `policy(service, remote_name, arguments, fingerprint)`. Only an explicit result `True` authorizes the operation. The session provides `await list_tools(cursor=...)` and `await call_tool(name, arguments=...)`. Result dictionaries and models with `model_dump` are supported. Before the call, the adapter checks the current operation description, including schemas and annotations. There is a limit of 64 pages, protection against cursor loops, argument validation, and a structured response for JSON Schema 2020-12 without network loading of references. Errors, an unfinished request, and a contract change stop the work. The adapter does not retry the call after losing the response. For mutating operations, configure a transport without automatic retries and verify the actual result.

The result content remains untrusted. Isolate execution and set resource limits for unverified schemas. Checking the description does not protect against a change in the server's behavior when the server keeps the same description. Managing the transport, input, protocol version negotiation, and additional input remains with the client.

### Access from a run

To connect the [mcp-adapt skill](../../examples/skills/mcp-adapt/SKILL.md), run `bfg skills install mcp-adapt` from the project. Check the installed files and confirm trust via `/trust`. After that, the `/mcp-adapt` command is available at the start of a task. Command and write permissions remain governed by the regular project policy. Check the plan produced by the model against the allowed arguments. Do not pass response text directly to the shell.

```text
bfg skills list --project .
bfg run --project . --mode read-only "/mcp-adapt Спланируй адаптер kb для search с локальным именем find"
```
