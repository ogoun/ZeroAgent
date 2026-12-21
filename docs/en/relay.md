# Connecting computers via relay

[Documentation](../README.md) · **English** · [Русский](../relay.md)

Each agent opens an outbound WSS connection to the server. An inbound port is required only on the server. Running a regular `bfg` does not connect a computer to the relay. Participants choose their own names. The shared key grants access to the network to everyone who holds it, so a name does not authenticate identity. The server terminates TLS and can see the data being transferred. Use a trusted server.

## Server

Build the server from the ZeroAgent root with the `cargo build --locked --release -p zero-agent-relay` command. The `zero-agent-relay token` command outputs a random token and its hash. Run it in a private terminal without logging the output. Transfer only the `token` value into the ZeroAIMemory Vault under the name `relay-main`. Insert only `current_sha256` into the server file `server.toml`.

```toml
listen = "127.0.0.1:443"
certificate = "chain.pem"
private_key = "private.pem"
current_sha256 = "<hash from token command>"
max_connections = 128
```

By default it listens on the local machine only. To allow access from the network, specify the server's interface address. Paths are resolved relative to the directory of the configuration file. The PEM file with the chain must start with the server certificate. Restrict other users' access to the private key file and to the configuration entry.

```sh
zero-agent-relay check --config server.toml
zero-agent-relay serve --config server.toml
```

The check reads the settings and verifies the certificate and key pair. The server does not start without TLS. Participants connect over TLS 1.3. The list is also available via an authorized GET request to `/v1/peers` with the `Authorization: Bearer …` header. Five failed attempts from a single IP block access until the end of the 30-second window.

## Agent

1. [Connect the memory](../../README.ru.md#подключение-zeroaimemory) and verify that the account has access to the Vault entry. Each agent reads the Vault directly.
2. Create `relay.toml` in the `ZA_HOME` data directory, next to the user `config.toml`. The name must be unique on each computer. Allowed characters: 1–48 Latin letters, digits, hyphen, and underscore.

```toml
address = "wss://relay.example.org"
name = "laptop"
key_ref = "relay-main"
# certificate = "relay.pem"
```

3. The default port is 443. The address must not include a path, token, or parameters. For a publicly trusted certificate, the built-in trust roots are used. For a self-signed certificate, specify `certificate` and place a single server public certificate in PEM, obtained over a trusted channel, in the file. Even if the certificate matches exactly, its validity period and server name are still checked.
4. On one computer run `bfg relay connect`, on the other run `bfg relay list`. The second command connects under a temporary name, lists the other participants, and exits. Ctrl+C disconnects the persistent connection. If the connection is lost, the agent retries with increasing delays up to 64 seconds and random jitter. If the certificate or key is rejected, fix the settings and run the command again.

## Projects and access control

On the receiving computer, confirm trust for the folder via `bfg trust --project DIR`. Add it to the user `relay.toml` and run `bfg relay connect`. If a task is already running, start the next task session with the existing `relay.toml` so that it can process commands through its own journal.

```toml
[projects.demo]
path = 'C:\work\demo'
verbs = ["view", "control"]
hidden = false
```

On Linux, use an absolute path, for example `/home/me/demo`. Only the listed folders are published. If you omit `verbs`, all supported operations are opened for that folder. An explicitly empty list closes all operations. `hidden = true` hides the project and revokes access. Permission and trust changes are checked on the next request. Anyone holding the shared key can pick any free name, including the name of a participant who has disconnected.

On the other computer, using its own name and without a parallel connection under the same name, run the required command.

```sh
bfg relay projects laptop
bfg relay events laptop demo --after 42 --follow
bfg relay control laptop demo RUN_UUID pause --generation 1
bfg relay guard laptop demo RUN_UUID --generation 1
bfg relay fetch laptop demo data.bin --output received.bin
```

* To download, add `"files.read"` to the project's `verbs` list. Specify the relative path to the source file from the project root and the path to the new file from the recipient's current folder. Use `/` in both paths. The folders must exist. Hidden paths, secret files, agent instructions, and paths outside the project boundaries are prohibited.
* `fetch` accepts up to 64 MiB in 1 MiB chunks. Rerun the same command after an interruption. The intermediate file stays in `ZA_HOME/transfers`. The receiving side verifies the BLAKE3 of each chunk and of the whole file, then creates the new file. If the final checksum does not match, the partial copy is zeroed out. The command does not overwrite an existing file.
* `view` shows project aliases and event headers in JSONL with the `seq`, `run`, and `kind` fields. Without `--follow`, the command reads through to the current end. On a rerun, pass the last `seq` received to `--after`. With `--follow`, the program resumes from that number on its own after an interruption.
* `control` grants `pause` and `cancel` to the active main task. Specify its UUID and the current status generation. The receipt confirms that the task was queued. The grant becomes visible in the `control.applied` event. After an ambiguous response, rerun the same command with the `--command-id UUID` from stderr. The UUIDv7 identifier is valid for 24 hours. The journal owner writes the receipt and the request in a single transaction.
* `guard` requires `control`. Once confirmed, the command sends a signal every three seconds. If the connection drops or you close the command, the task is paused 12 seconds after the last signal. To work without this condition, do not run `guard`.

## Sending a file

On the receiving computer, create a `incoming` folder in the project root, add `"files.write"` to the `verbs` list, and wait for the journal to be released by the active task. Then run `bfg relay connect`. On the sending computer, run the command from the folder containing the source data

```sh
bfg relay push laptop demo reports/result.txt --output result.txt
```

The file appears under the name `incoming/result.txt`. Pass only the file name to `--output`. The agent checks both paths under the same rules it uses for downloads. An existing file is left unchanged. To publish a verified copy, the target file system must support hard links. Treat received files as untrusted.

Save the printed `command_id`. If the transfer is interrupted, rerun the command with `--command-id UUID` within 24 hours. The source, project, name, and content must match. If the file has already been delivered, you get a receipt about the earlier send. A retry does not restore a file that was deleted or modified by the receiver.

The limit is 64 MiB. The receiving agent checks each chunk of up to 1 MiB against permissions and BLAKE3. The intermediate file stays in `ZA_HOME/transfers`. If the overall checksum does not match, the agent zeroes out the partial copy. After a successful transfer, it deletes it.

## Nodes in the browser

Open `bfg ui`, enter the one-time code, and click **Nodes** in the header. This button opens a separate outbound connection through the local agent. Choose a name and a project. Available projects require the `view` permission. The **Refresh nodes** button reconnects and shows new names. An inactive connection is closed after 90 seconds. The **Disconnect** button closes the network panel. Stop a separately launched `bfg relay connect` in its own terminal.

To access Vault, the panel uses the connection from **Settings → Memory**. You can connect in a browser that is already open. When the connection is changed or removed, the panel drops the connection, including in other tabs of that session. The relay address, node name, and `key_ref` are taken from `ZA_HOME/relay.toml`.

* **Refresh events** requests up to 64 new headers. The window keeps the latest 256.
* **Read file** accepts a relative path with `/` and shows UTF-8 text of up to 1 MiB. For large and binary files, use `bfg relay fetch`. The page only calls the local API. HTML and JavaScript content is displayed as text.
* **Ask node** sends a separate question to the local model on the selected computer. The model gets no tools, no history of other questions, and no AGENTS.md instructions. Each answer applies to a single request.
* For file operations, select **Project read task**, enter the assignment, and click **Assign read**. For example, "Find the build command in the README and report the line." `view`, `run`, `files.read`, and `worker_model` are required. The node can read files and search by name and content. This task has no access to writes or command execution. The limit is 24,576 tokens. The panel shows the task progress and the response. The **Check node model** button verifies the permissions of the selected mode. After a rejection, you can repeat the request with the same identifier as long as you have not changed the text, mode, node, or project, and have not closed the panel.

### Project terminal

In the **Nodes** section, select a project and click **Project terminal**. Selecting a project requires the `view` permission; add `terminal` for the console. This is a view-only console. Running programs or operating system commands in it is not available.

| Command | What it does |
|---|---|
| `help`, `pwd` | Shows commands or the path from the project root. |
| `ls`, `cd docs`, `cd ..`, `cd /` | Shows directory contents or changes directory. `files.read` is required. |
| `cat readme.txt` | Reads UTF-8 text up to 4096 bytes. `files.read` is required. |
| `events 42` | Shows up to 32 event headers after number 42. If the number is omitted, it starts from the first event. `view` is required. |
| `clear`, `exit` | Clears the output in the browser or closes the console. |

After 90 seconds of inactivity, reopen the console. Permission changes on the target take effect from the next command. The page connects only to the local agent via a one-time ticket.

## Assignments and the receiving node model

On the receiving computer's settings, specify `worker_model` with the identifier from `config.toml`. Supported: llama.cpp, vLLM, and an OpenAI-compatible server on a numeric loopback address without a key and without the ZAM proxy. For example, for a local model `local`, modify the existing project section in `relay.toml`.

```toml
[projects.demo]
path = 'C:\work\demo'
worker_model = "local"
verbs = ["view", "chat", "run", "files.read"]
# optional. Network users with access to the model can see this name.
resource_label = "office"
```

### Availability check

Specify in `resource_label` a public name from 1 to 48 characters. Latin letters, digits, hyphens, and underscores are allowed. Publishing is disabled by default. To stop it, delete the line. Information already sent will remain with recipients.

In the "ZeroAgent Nodes" panel, select a node and project and click "Check node model". The panel requires `view` and `chat` permissions. Pressing it again refreshes the readings.

Under "Resources" you can compare checks from the last minute. The tab stores one result for each of the five most recent nodes. The hint requires an available executor and a positive number of free slots. A new connection and sending an assignment clear the list. A repeated check replaces the previous entry for that node; on failure the entry disappears. Refreshing the data requires a new request via "ZeroAgent Nodes".

Two requests are available in the terminal.

```powershell
bfg relay resources laptop demo --chat
bfg relay resources laptop demo
```

The first checks access for a question with the `chat` permission, the second for an assignment with the `run` and `files.read` permissions. The screen shows a snapshot of the state. It does not reserve an executor. The `worker_free` field shows whether the node process can accept an assignment at the time of the check. The `slots.free` field shows the number of free slots of the model itself. When the executor is busy or the server did not report data, the `slots` field may be `null`. At zero free slots, all model slots are occupied.

For llama.cpp on a numeric loopback address without an additional path, the agent reads `/slots`. The context size is limited by the connection setting and the smallest known slot window. For other servers, only the configured value is available, if it is set. The response does not include the model path, the internal connection identifier, the server address, or the text of other requests. The check does not send a message to the model.

For questions on the page, `view`, `chat`, and `worker_model` are sufficient. For a task involving reading, `run`, `files.read`, and `worker_model` are required. Any holder of the shared network key can invoke the permitted operations. List only the necessary permissions. Send the task from a different computer.

```sh
bfg relay task laptop demo "Найди в README команду сборки" --done-when "Названа команда" --budget 8192
```

A single task runs on the target at a time. Only read tools and search by content and file names are available, depending on the model context. Further delegation, web search, additional permission requests, MCP, and memory are disabled in the task. The agent verifies trust and directory binding before the run. The limit is 6 steps and 180 seconds, with a budget of 512 to 32,768 tokens. JSONL receipts are returned with the status and a final response of up to 4096 bytes. The `truncated` field indicates whether the response was truncated. In the CLI receipt, the `peer` and `project` fields indicate the response source. The `tainted: true` marker means the data came from another node. This also applies to responses from models of a trusted project.

Save the displayed `command_id`. Within 24 hours, you can repeat the same command with `--command-id UUID` from the same node. A repeat returns the state; changing parameters under the old number is rejected. If the status poll is interrupted for 12 seconds, the running task will be paused. For a new run, execute the command without the old number.

## Token replacement

Generate a new pair. Next to `current_sha256`, record the new hash as `next_sha256`. Verify the copy with the `check` command, then replace the working file entirely. During the overlap period, both keys are active. Update the entries in Vault on all computers and verify new connections. Move the new hash to `current_sha256` and delete `next_sha256`. No restart is required. The replacement cuts off the old key at the next sign-in. To immediately terminate old sessions, they must be disconnected.
