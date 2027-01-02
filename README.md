# ZeroAgent

**English** · [Русский](README.ru.md) · [Documentation](docs/README.md)

ZeroAgent is a coding agent for the terminal and browser. Run **`bfg`** in a project to ask questions about the code, make edits, run tests and review the results. A model with tool calling is required. A local model works without a ZeroAIMemory account.

[Guides](#guides) · [Start](#start) · [Models](#connect-a-model) · [Memory](#connect-zeroaimemory) · [Permissions](#permissions) · [Web search](#web-search) · [Automation](#automation-and-nodes) · [Usage](#measure-usage) · [Troubleshooting](#troubleshooting)

## Guides

[Install the agent](#install-the-agent) · [Install the Operator](#install-the-operator) · [Connect to a ZeroAIMemory server](#connect-to-a-zeroaimemory-server)

To work with code you need the agent and a model. Add the Operator for a remote node, or connect memory to keep project knowledge across sessions. Run each installation block on the destination machine. It downloads the package directly from GitHub.

### Install the agent

Copy the entire block for your OS. It downloads [ZeroAgent 0.0.36](https://github.com/ogoun/ZeroAgent/releases/tag/v0.0.36), checks SHA-256, adds `bfg` to your user `PATH` and prints `bfg 0.0.36`. These commands are for a fresh installation under a regular user account. If you already have another version, check `Get-Command bfg` or `command -v bfg` first.

For an additional [signature check](https://github.com/ogoun/ZeroAgent/blob/v0.0.36/docs/en/release.md), omit `bfg --version` from the block and run it after verification.

<details>
<summary><strong>Windows x64 · PowerShell 5.1 or later</strong></summary>

You need `curl.exe`. The command works immediately in this window. Restart the terminal app for other windows to pick up the new path.

```powershell
& {
  $ErrorActionPreference = 'Stop'
  $pkg = 'ZeroAgent-0.0.36-windows-x86_64'
  $url = 'https://github.com/ogoun/ZeroAgent/releases/download/v0.0.36'
  $root = Join-Path $env:LOCALAPPDATA 'Programs'
  $bin = Join-Path $root $pkg
  $zip = Join-Path $env:TEMP "$pkg.zip"
  if (Test-Path -LiteralPath $bin) { throw 'Already installed' }
  curl.exe -fL --retry 2 "$url/$pkg.zip" -o $zip
  if ($LASTEXITCODE -ne 0) { throw 'Download failed' }
  if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne '6ade98b32138ba0db028f50011434ffdcf628576ff6ff5d9b7b2b589f6db79c2') { throw 'SHA256' }
  Expand-Archive -LiteralPath $zip -DestinationPath $root
  $old = [Environment]::GetEnvironmentVariable('Path', 'User')
  if ($bin -notin ($old -split ';')) {
    [Environment]::SetEnvironmentVariable('Path', "$bin;$old", 'User')
  }
  $env:Path = "$bin;$env:Path"
  bfg --version
}
```

</details>

<details>
<summary><strong>Linux x86-64 · Bash, including Debian 12 and 13</strong></summary>

You need `curl`, `tar`, `gzip` and `coreutils`. On minimal Debian or Ubuntu, run `sudo apt-get update && sudo apt-get install -y ca-certificates curl tar gzip coreutils`. This block installs `bfg` in `~/.local/bin` and adds that directory to `~/.bashrc`.

```bash
export PATH="$HOME/.local/bin:$PATH"
(
  set -eu
  pkg=ZeroAgent-0.0.36-linux-x86_64
  url=https://github.com/ogoun/ZeroAgent/releases/download/v0.0.36
  mkdir -p "$HOME/.local/opt"
  cd "$HOME/.local/opt"
  dist="$HOME/.local/bin/versions/0.0.36"
  if [ -e "$HOME/.local/bin/bfg" ] || [ -L "$HOME/.local/bin/bfg" ] || [ -e "$dist" ]; then
    echo 'Already installed' >&2
    exit 1
  fi
  curl -fL --retry 2 "$url/$pkg.tar.gz" -o "$pkg.tar.gz"
  echo "82267ca1fbf839e790713bc8d4defeb435c543daa48c8089699e3b4b5bd50cbc  $pkg.tar.gz" | sha256sum -c -
  mkdir -p "$HOME/.local/bin/versions"
  mkdir -m 755 "$dist"
  tar -xzf "$pkg.tar.gz" --strip-components=1 -C "$dist"
  install -m755 "$dist/bfg" "$HOME/.local/bin/bfg"
  line='export PATH="$HOME/.local/bin:$PATH"'
  touch "$HOME/.bashrc"
  grep -qxF "$line" "$HOME/.bashrc" 2>/dev/null || echo "$line" >> "$HOME/.bashrc"
  bfg --version
)
```

</details>

Keep the installation folder on Windows and `~/.local/bin/versions/0.0.36` on Linux. They contain signed Operator updates for both operating systems.

**First run.** Open a terminal in your project folder. By default the agent uses a running llama.cpp server at `http://127.0.0.1:8080`. Chat requires a model that supports tool calls. You can set up nodes and memory before starting a model.

```sh
bfg ui
```

Leave this terminal open. Follow the link it prints and enter the one-time code. For a terminal session, run `bfg` instead of `bfg ui`. Review the project instructions before trusting the folder. Try asking “Read the README and tell me how to run the tests.”

### Update from the browser

Starting with **0.0.3**, run `bfg ui` and sign in from the computer that started it. When a newer stable release is available, select **↑ Update to** next to **Ready to work**. You can keep working during the download. If a task or approval is pending, the update waits. Select the waiting button to cancel the restart. Send or remove attachments and close remote terminals first.

ZeroAgent verifies both signed Operator packages, keeps the previous executable in `versions/<version>/previous` beside `bfg`, and restarts on the same address. Your project, conversation and text drafts return in the tab. Paused jobs stay paused. If the new UI fails to start, ZeroAgent tries the previous executable. The separate relay updates independently.

The owner’s browser checks GitHub when opened and hourly while visible. The check sends no project, prompts or model credentials. Set `ZA_NO_UPDATE_CHECK=1` before launch to disable it. [Update and recovery details](docs/en/release.md).

<details>
<summary><strong>Upgrade from 0.0.1 or 0.0.2</strong></summary>

Let work finish, close the running agent instances and keep the profile. On Windows run the installation block above. It prepends the new folder to your user PATH. Verify the path with `Get-Command bfg`. For an existing Linux installation in `~/.local/bin`, use this block in place of the first installation. It saves the previous binary in `versions/0.0.36/previous`.

```bash
(
  set -eu
  bin="$HOME/.local/bin"
  test -f "$bin/bfg" && test ! -L "$bin/bfg" || exit 1
  case "$("$bin/bfg" --version)" in
    "bfg 0.0.1"|"bfg 0.0.2") ;;
    *) echo 'Check the installed version' >&2; exit 1 ;;
  esac
  pkg=ZeroAgent-0.0.36-linux-x86_64.tar.gz
  dist="$bin/versions/0.0.36"
  mkdir -p "$bin/versions"
  mkdir -m 755 "$dist"
  curl -fL --retry 2 "https://github.com/ogoun/ZeroAgent/releases/download/v0.0.36/$pkg" -o "$dist/$pkg"
  echo "82267ca1fbf839e790713bc8d4defeb435c543daa48c8089699e3b4b5bd50cbc  $dist/$pkg" | sha256sum -c -
  tar -xzf "$dist/$pkg" --strip-components=1 -C "$dist"
  test "$("$dist/bfg" --version)" = "bfg 0.0.36"
  install -Dm755 "$bin/bfg" "$dist/previous/bfg"
  install -m755 "$dist/bfg" "$dist/next"
  mv -T "$dist/next" "$bin/bfg"
  "$bin/bfg" --version
)
```

</details>

### Install the Operator

**Install via SSH in the current build.** Open **Settings → Nodes → Install via SSH**. On small screens with an existing node, select **Add node** first. Enter the node IP (default port 22), username and password or an Ed25519 OpenSSH key. You can edit the suggested alias. The first step retrieves the host key without sending credentials. Compare it with `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` on Debian or `ssh-keygen -lf "$env:ProgramData\ssh\ssh_host_ed25519_key.pub"` in PowerShell on the node. Choose **Trust and install** within five minutes. The agent remembers the host key for that IP and port and blocks changed keys. It does not store passwords or private keys.

`bfg`, `bfg ui` and `bfg daemon` start the Operator listener on `0.0.0.0:7744` by default. This includes all IPv4 interfaces. The web UI stays local. If the port is busy, check **Settings → Nodes** and choose a free address. Stopping the listener in the UI lasts until restart. Set `ZA_OPERATOR_LISTEN` to `off` or a specific `IP:port` before starting the agent to override the default. The node connects back to the local IP selected by the SSH route. Restrict inbound TCP access to the node in your firewall. The installer needs SSH and SFTP with a shared home directory. It selects a compatible executable, verifies the transfer and registers the node. Windows builds that include the Linux x86-64 binary can install on Debian x86-64. Only a matching managed installation can be replaced.

SSH installation configures startup at boot under the SSH account. On Linux, a new installation as `root` uses a system service with root privileges, even on appliances without a user session. Standard accounts use a systemd user service and need permission to enable lingering. Existing user services keep their original scope. Windows requires permission to create a Task Scheduler boot task. It runs with limited privileges and stores no password. The installer checks the OS registration and waits for the node to check in after SSH closes. Try [a one-time request in chat](#one-node-from-chat). Grant [job permissions](#group-tasks-and-local-commands) on the node. Groups need separate project access.

Run `~/ZeroAgent-Operator/bfg operator autostart status` on Linux or `.\ZeroAgent-Operator\bfg.exe operator autostart status` from your home directory in PowerShell. Look for `enabled`. For details, run `systemctl status zeroagent-operator.service` for the system service or `systemctl --user status zeroagent-operator.service` for a user service. On Windows check the task named `ZeroAgent Operator` followed by the user SID.

Replace `status` with `enable` on a previously registered node with the updated executable, or `disable` to remove boot startup. `operator stop` stops the current process. `operator forget NAME` also removes the startup entry. Linux lingering stays enabled because other user services can rely on it. Extra permissions from a manual session do not carry over to the next boot.

**Manual installation with an invitation**

**On the node**, follow [Install the agent](#install-the-agent) for the node's OS up to and including the version check. The same `bfg` binary contains the Operator. You can skip the UI, model and memory token on the node. For example, with a Windows agent and a Debian node, run only the Linux installation block on Debian.

**On the agent machine**, replace `192.168.1.10` in all examples with the agent's IP address reachable from the node. Allow inbound TCP on port `7744` only from the node's address. If the agent is already listening on this port, skip the next command. Otherwise, start a standalone listener in one terminal and leave it running.

```sh
bfg operator serve --listen 192.168.1.10:7744
```

In `bfg ui`, check the listening address under **Settings → Nodes**. In a second terminal on the agent machine, use the same account to issue an invitation with a unique node name.

```sh
bfg operator invite node-1
```

**On the node**, run the block for your OS and paste the single line of invitation text at the hidden prompt. It works once and expires in ten minutes. Use a secure channel and keep the invitation out of chat and command history.

**Windows · PowerShell**

```powershell
& {
  $ticket = Read-Host 'bfg invite' -AsSecureString
  [Net.NetworkCredential]::new('', $ticket).Password | bfg operator join --agent 192.168.1.10:7744 --autostart
}
```

**Linux · Bash**

```bash
(
  IFS= read -rs -p 'bfg invite > ' ticket
  echo
  printf '%s\n' "$ticket" | bfg operator join --agent 192.168.1.10:7744 --autostart
)
```

On the node, `--autostart` sets up startup at boot and starts the Operator immediately. Linux requires systemd. On Windows the account must be able to create a boot task. Check both settings on the node. Each should report `enabled`.

```sh
bfg operator autostart status
bfg operator updates status
```

**On the agent machine**, run `bfg operator list`. Look for the last response time beside `node-1`. Check the version under **Nodes**. If you started a standalone `operator serve`, use the same address after restarting it. Once connected, the Operator downloads signed updates while idle. For group jobs, grant a trusted project access to the nodes.

To run in the foreground, omit `--autostart` on first registration and run `bfg operator run` on the node. For an existing registration, use `bfg operator autostart enable` to start at boot. To disconnect, stop the worker, run `bfg operator revoke node-1` on the agent machine and `bfg operator forget node-1` on the node.

**External nodes through Relay** (0.0.21 and later)

1. Run `bfg ui` in the folder where you added Relay. Under **Relay**, check that the service is online and supports nodes. For an older SSH installation, choose **Update service** and sign in with the same SSH account. A restart briefly interrupts connections. Settings and registered devices are preserved. For a manually installed service, replace its executable and restart with the same `relay.json`.
2. Open **Nodes → Install via SSH → Connection to agent** and choose the Relay. With Traefik, enter the public origin the node can reach, such as `https://relay.example.org`. Use a valid certificate and forward the whole host, including WebSocket upgrades for `/_bfg/operator`, preserving `Host` and `X-Forwarded-Proto`. Relay accepts `https` and, on this WebSocket route, `wss`. The installer needs SSH and SFTP access to the node.
3. Keep the Operator listener enabled. The external node connects to Relay over outbound HTTPS. Keep port 7744 and the bfg UI private. The agent and Operator verify each other's certificates inside the connection. If the public origin changes, repeat the installation with the new origin.
4. Wait for **Online**. You can close the installer. **Nodes** lists the last 12 attempts until bfg restarts. Check which step failed before retrying. An SSH disconnect after upload can leave the service running. Check the service and registration first. For Relay errors, check the indicated step on the node or reverse proxy (DNS, TCP, TLS or WebSocket).

For an existing installation, use the original SSH account, agent and node name. On Linux, run `systemctl --system show zeroagent-operator.service -p ActiveState -p FragmentPath` for a system service or replace `--system` with `--user` for a user service. Check the service's `ZA_HOME` and executable path against the SSH account's directories. Keep the existing profile and service until you have identified which installation is running. The profile contains private keys.

**Reinstalling.** Use the same node name and SSH account. The installer checks the existing service, the new binary and connectivity. Replacing a registered Operator preserves its identity and settings. If startup fails, the installer attempts to restore the prior binary and profile. If the node is busy, wait for the job to finish. A mismatched owner or service configuration stops the installation. Keep the working directory intact.

#### Update the Operator

Update the agent first. **Settings → Nodes** shows the version and update mode for each node. If the version is missing, replace `bfg` once under the original account and restart the service. On Debian after SSH installation, run `systemctl --user restart zeroagent-operator.service`. Keep the same profile and executable path. No new `join` is needed.

Starting with 0.0.2, signed updates are enabled by default for both SSH and manual installations, regardless of the directory name. A previous opt-out remains in effect. An update replaces the running Operator's `bfg` file, so keep a separate copy if other applications need a fixed version. On 0.0.1, a manual installation outside `ZeroAgent-Operator` may need a one-time opt-in. Run these commands on the node from the directory containing the Operator. On Windows use `.\bfg.exe` in place of `./bfg`.

```sh
./bfg operator updates status
# To opt back in, run ./bfg operator updates enable
# To opt out, run ./bfg operator updates disable
```

Self-update runs during ordinary `operator run` on x86-64 Linux and Windows. One-shot, read-only, explicit permission and custom recipe modes skip replacement. An idle Operator requests an update only when the agent runs a newer version. The agent distributes its own release. Both sides check the publisher signature, OS, version, size and SHA-256. The Operator tests startup, leaves a `bfg.previous-*` backup and restarts with its existing profile. If verification fails it keeps running and retries in a minute.

Keep the **entire signed package** on the agent machine. A paired package includes `release.json`, `release.json.sig` and an `operator-updates/` directory for the other OS. Run the included `bfg` in place or use the [standalone updater](docs/en/release.md), which keeps these files in `versions/<version>/` beside the active command. Start `bfg ui` and check each node's reported version after it reconnects. A green connection indicator alone confirms only connectivity.

For a manual distribution, put the signed release for each target in `ZA_HOME/operator-updates/linux-x86_64/` or `ZA_HOME/operator-updates/windows-x86_64/`. The agent checks that location first, then its installed version and the unpacked package. Nodes need no GitHub access. The update requires a strictly higher version and a valid publisher signature.

#### Protect service maintenance

Update the controller first, then the worker. In **Nodes**, choose a node or select several, open **Maintenance protection** and enable it. Finish pending jobs and cancel recurring changes first. Existing registrations keep their previous policy until you enable protection. It also applies in automatic approval mode. With protection on, only built-in observations and recovery plans are allowed. A worker without plan support stays available for observations. Check `maintenance` (worker support) and `maintenance_required` (controller policy) in inventory.

Before downtime, test a consistent backup and its restore on an isolated copy. For one exact node, the agent submits one `operator_task` with action `command`, the change script and a `maintenance` object. Review the entire plan together.

1. `precheck` checks the baseline, backup and recovery prerequisites without making changes (120 seconds).
2. The worker saves the recovery plan locally before running `command` (900 seconds). The change must exit maintenance mode itself.
3. `verify` checks the target version, service, data and user access (120 seconds).
4. On failure the worker runs `rollback` (300 seconds) and checks `restored` (120 seconds) up to three times. Recovery must be safe to repeat and safe before any change. After a crash the next worker startup checks the baseline first and recovers offline, without replaying the change.

**Continue after a restart.** With both components at 0.0.22 or later, inventory reports `restart_continuation`. For a command that intentionally restarts the machine or the worker, the agent can set `maintenance.resume_after` to `new_boot` or `operator_restart`. The command itself initiates the restart. The worker checks OS startup registration and saves the command, scripts and current identity before execution. The next worker verifies that the requested event occurred. A process restart alone cannot prove a new boot.

The worker retries the read-only target checks while services start. Allow up to eight checks with five minutes of backoff in total. Recovery runs locally if checks fail. Keep the recovery scripts independent of further restarts. Wait for `resume_verified` before the next host. If the controller disconnects, check the original batch when it reconnects. A machine that cannot boot or start the worker needs independent recovery access.

Exit 0 means the target checks passed. Code 70 means the change never started. Code 71 means the previous state was verified. Code 72 requires immediate intervention. The warning persists until a later plan verifies the node. A pending receipt does not establish success. Check the batch before scheduling more work.

Each script runs independently. Use explicit error handling, meaningful nonzero exit codes and a check for maintenance mode being off on both paths. A worker checks exit codes and cannot assess backup contents or script correctness. Keep scripts below the timeouts, including package manager locks. Each script can use up to 4096 bytes and the serialized command up to 12 KiB. Never put secrets in the plan. Verify OS restart settings after upgrades. Older startup registrations may need to be recreated for automatic restart after failure. Manual workers need a restart after a crash. Keep independent monitoring, recovery access and tested backups for host or storage failure.

### Connect to a ZeroAIMemory server

Use the server root URL, such as `http://127.0.0.1:7700` on the same machine or `https://memory.example.org` for a remote server. Omit `/api/v1` when entering the URL in `bfg`. If your server is running, go straight to token creation. Basic memory access works without installing the separate `zam` client.

<details>
<summary><strong>Need a server? Install ZeroAIMemory on Windows or Linux</strong></summary>

Run one block on the server machine. It downloads [ZeroAIMemory 0.0.52 for CPU](https://github.com/ogoun/ZeroAIMemory/releases/tag/v0.0.52), checks SHA-256 and starts the server with full-text search. Set the `admin` password when prompted. Only its hash goes into `config.toml`. The server listens on loopback. For remote access, configure HTTPS through a reverse proxy.

**Windows x64 · PowerShell**

```powershell
& {
  $ErrorActionPreference = 'Stop'
  $pkg = 'zam-server-0.0.52-windows-x64-cpu'
  $url = 'https://github.com/ogoun/ZeroAIMemory/releases/download/v0.0.52'
  $zip = Join-Path $env:TEMP "$pkg.zip"
  $dir = Join-Path $env:LOCALAPPDATA $pkg
  if (Test-Path -LiteralPath $dir) { throw 'Already installed' }
  curl.exe -fL --retry 2 "$url/$pkg.zip" -o $zip
  if ($LASTEXITCODE -ne 0) { throw 'Download failed' }
  if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne '58622d27776cc987af0ecf4a3b0357ce3efc0b130b11a26a429200b8b1e25000') { throw 'SHA256' }
  Expand-Archive -LiteralPath $zip -DestinationPath $env:LOCALAPPDATA
  Set-Location -LiteralPath $dir
  $hash = .\zam-server.exe hash-password
  if ($LASTEXITCODE -ne 0) { throw 'Password setup failed' }
  '[server]', 'bind = "127.0.0.1:7700"', '[admin]', ('password_hash = "' + $hash + '"') |
    Set-Content -Encoding ascii -LiteralPath config.toml
  .\zam-server.exe serve --config config.toml
}
```

**Linux x86-64 · Bash, glibc 2.35 or later**

```bash
(
  set -eu
  umask 077
  pkg=zam-server-0.0.52-linux-x64-cpu
  url=https://github.com/ogoun/ZeroAIMemory/releases/download/v0.0.52
  cd "$HOME"
  if [ -e "$pkg" ]; then
    echo 'Already installed' >&2
    exit 1
  fi
  curl -fL --retry 2 "$url/$pkg.tar.gz" -o "$pkg.tar.gz"
  echo "c490a9b624afe05364b4dab278b4fc8b7a3f04e12eea938be3deeae0aecdfea6  $pkg.tar.gz" | sha256sum -c -
  tar -xzf "$pkg.tar.gz"
  cd "$pkg"
  hash=$(./zam-server hash-password)
  printf '[server]\nbind = "127.0.0.1:7700"\n[admin]\npassword_hash = "%s"\n' "$hash" > config.toml
  ./zam-server serve --config config.toml
)
```

Keep the process running. Open [the local web interface](http://127.0.0.1:7700/), sign in as `admin` and create a personal account under **Administration → Users**. Store the initial administrator token securely. Issue a separate user token for the agent.

After Ctrl+C, restart from the same directory. It contains `config.toml` and your memory in the `data` folder.

**Windows**

```powershell
Set-Location -LiteralPath "$env:LOCALAPPDATA\zam-server-0.0.52-windows-x64-cpu"
.\zam-server.exe serve --config config.toml
```

**Linux**

```bash
cd "$HOME/zam-server-0.0.52-linux-x64-cpu" && ./zam-server serve --config config.toml
```

</details>

**If you have SSH access to the server**, you can open a tunnel from the agent machine. Replace `user@server` with your login and server name. Keep this window open and use `http://127.0.0.1:7700` on the agent machine.

```sh
ssh -N -L 127.0.0.1:7700:127.0.0.1:7700 user@server
```

**1. Issue a token.** Sign in to your ZeroAIMemory account and open **Account → My tokens → Issue token**. Name it `bfg`. Choose `ro` to read an existing project or `rw` to create a solution or write entries. Restrict access to the projects you need if they already exist. Save the token in a password manager. Keep it out of chat and project files.

<details>
<summary><strong>Without a browser · issue a token in the terminal</strong></summary>

This option grants `rw` across all projects your account can access. Run it once in a private terminal with output logging disabled. For a remote server, replace `http://127.0.0.1:7700` with its trusted HTTPS URL, keeping the API path in the command. Enter your login and password. Save the printed token in a password manager.

**Windows · PowerShell**

```powershell
& {
  $ErrorActionPreference = 'Stop'
  $api = 'http://127.0.0.1:7700/api/v1/auth'
  $login = Read-Host 'Login'
  $pw = Read-Host 'Password' -AsSecureString
  $body = @{login=$login; password=[Net.NetworkCredential]::new('', $pw).Password} | ConvertTo-Json
  $opts = @{Method='Post'; ContentType='application/json'; MaximumRedirection=0}
  $session = Invoke-RestMethod "$api/login" @opts -SessionVariable jar -Body ([Text.Encoding]::UTF8.GetBytes($body))
  $opts.WebSession = $jar
  $opts.Headers = @{'x-csrf-token'=$session.csrf}
  try {
    (Invoke-RestMethod "$api/tokens" @opts -Body '{"name":"bfg","access":"rw"}').plaintext
  } finally { Invoke-RestMethod "$api/logout" @opts | Out-Null }
}
```

**Linux · Bash and Python 3**

```bash
python3 -c '
import getpass, http.cookiejar, json, urllib.request as req
api = "http://127.0.0.1:7700/api/v1/auth/"
client = req.build_opener(req.HTTPCookieProcessor(http.cookiejar.CookieJar()))
headers = {"Content-Type": "application/json"}
def post(path, data):
    request = req.Request(api + path, json.dumps(data).encode(), headers)
    return client.open(request, timeout=15).read()
session = post("login", {"login": input("Login > "), "password": getpass.getpass()})
headers["x-csrf-token"] = json.loads(session)["csrf"]
try:
    print(json.loads(post("tokens", {"name":"bfg", "access":"rw"}))["plaintext"])
finally:
    post("logout", {})
'
```

</details>

**2. Connect the current folder.** Choose either the browser or the terminal.

**Already linked?** With the server and token configured, open the existing folder and confirm project trust. bfg checks `.zeroaimemory/solution.toml` against the server. On first use it selects full access for `rw` or read access for `ro`. An explicit choice, including disconnecting, takes precedence. After changes to the token, server or trusted files, verify access again in **Project → ZeroAgentMemory settings**.

**In the browser**, start `bfg ui` in the project folder. Open **Project → Connect ZeroAgentMemory → Connect server**. Fill in the address and token, test the connection and save it. Select the existing solution or **Create here using the folder name**. Review the directory, confirm trust and select **Read only** or **Full access**. Change access later under **Project → ZeroAgentMemory settings**.

**In the terminal**, run one block in the project folder. Enter the token at the hidden prompt. It will be available to this `bfg` process until it exits.

**Windows · PowerShell**

```powershell
& {
  $previous = $env:ZA_MEMORY_TOKEN
  $token = Read-Host 'ZeroAIMemory token' -AsSecureString
  $env:ZA_MEMORY_TOKEN = [Net.NetworkCredential]::new('', $token).Password
  try { bfg } finally { $env:ZA_MEMORY_TOKEN = $previous }
}
```

**Linux · Bash**

```bash
(
  IFS= read -rs -p 'ZeroAIMemory token > ' token
  echo
  ZA_MEMORY_TOKEN="$token" bfg
)
```

Enter each command separately in the `bfg` session. Answer `y` to a `[y/N]` prompt only after reviewing the address, folder and permissions.

| Action | Command in bfg |
| --- | --- |
| Set the address on first connection | `/memory setup`, then the server root URL |
| Review the project instructions and confirm trust | `/trust` |
| Choose **one** binding | Use `/memory init` for a new solution or `/memory bind ID` for an existing one, replacing `ID` with the solution UUID. Skip this step if `.zeroaimemory/solution.toml` already exists |
| Select access for this session | `/memory read` for search and retrieval or `/memory full` for writes and session snapshots |
| Check the result | `/memory status` |

**3. Verify access.** In either interface, `/memory status` should show `token accepted`, `trust true`, the solution ID and an active mode. If you see `off` or `unchecked`, check trust, binding and access mode. The web UI remembers confirmed access for this trusted folder. In the terminal, confirm again when you restart. To test with a model, ask the agent to find a known project note and return its link.

**If the server accepts your token but returns HTTP 404 for your project**, open `/memory setup` in the web UI and select **Check**. For a trusted folder, bfg compares the ID from `.zeroaimemory/solution.toml` with the token’s list of spaces. The dialog shows the account name if the server provides it. Check that the account can access this project. A token with `rw / all` covers the projects available to its account. If the ID is listed but the project request returns 404, check that your proxy routes both requests to the same server. Keep the existing binding.

If this check fails before a task starts, restore access and select **Retry check**. The open dialog keeps your original request. **Without memory** on this warning applies only to the pending task.

**If the connection drops**, bfg retries short-lived failures while checking the server, project and session. If the reply to session creation is lost, bfg looks up the same session ID before continuing. A permission denial stops the check.

**If you see L0**, the task has no online memory reads. In full mode, new journal entries can wait in a local queue. Check `/memory outbox`. After `/memory status` confirms project access, start a new task with `/new` and full access. bfg will try to deliver pending entries after verifying project trust and write access on the original server. `/resume` keeps an offline task offline. Check what already ran before repeating any actions.

## Start

For a Windows agent and Debian node, see [pairing with an invitation file](docs/en/debian-operator.md).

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

The browser opens in English and follows your system theme. Select **EN** or **РУ** on the sign-in page or in the sidebar. Choose English or Russian and **System**, **Light** or **Dark**. Preview a theme immediately, press Escape to cancel, or select **Apply** to save. Save your work before changing language because the page reloads. Allow cookies for `127.0.0.1` to keep these choices across local ZeroAgent projects and launches, even when the port changes. The terminal prompts and `bfg --help` default to English. Set `ZA_LANG=ru` for Russian, for example `$env:ZA_LANG='ru'` in PowerShell. Approval prompts use `[y/N]` in both languages.

### Return to a chat

For the first sign-in, open the terminal link and enter the eight-digit code within five minutes. Keep both private. If you close the tab while the same server is running, open the terminal link or the address from your history in the same browser profile. Your conversation returns without another code. You can keep several tabs open in the paired browser profile. Select a different conversation in each tab to work in parallel. Keep the site's browser data. The sign-in cookie lasts seven days from sign-in or recovery. After restarting the server, use its new link and code. On shared computers, stop the server with Ctrl+C when finished.

### Work in the terminal

Run `bfg` without arguments in an interactive terminal. The line above the draft shows the model, mode and available keys. The transcript stays in the terminal scrollback.

| Action | Keys |
|---|---|
| Send a task or add a line | **Enter** sends. **Alt+Enter** adds a line. You can paste several lines and edit them before sending. |
| Complete a command | Type `/mod` and press **Tab** to cycle through `/mode` and `/model`. **Esc** restores the prefix. |
| Recall a message | Use **↑** and **↓** in an empty draft. **Ctrl+R** searches by text. Press it again for an older match. **Enter** selects the match for editing, **Esc** restores your draft. |
| Answer a prompt marked “Action required” | Press **F2** or **Tab** to focus the answer field. Your draft stays separate. For `[y/N]` enter `y` to allow or press **Enter** to decline. |
| Change an active task when the input hint is visible | **Enter** interrupts generation with your clarification. **Tab** queues it for the next step. **Ctrl+C** requests a pause. Use `/resume` to continue a paused task. |

“Input queued” means the journal received your message. Look for “Input applied” with the same number. If the task ends or pauses first, check the run before sending the same instruction again. Pausing does not undo commands that have already started.

Editor history holds up to 200 distinct consecutive entries in process memory. Switching project or chat clears it. Commands, form answers, lines starting with `@` and messages over 16 KiB are excluded. The task journal and ZeroAIMemory have their own retention settings. For plain line input set `ZA_PLAIN=1`. Redirected streams and `TERM=dumb` also select plain input.

### Ask about ZeroAgent

Enter `/chat` and ask what ZeroAgent can do. The model receives the running version, a brief built-in guide and up to eight previous exchanges (16 KiB total). It can discuss attachments you provide. It has no project tools, project memory or live component status in this mode.

General chat uses the global **Web** settings. When search is enabled, the model can use `web_search` to check recent information and cite links. It can submit up to three queries in one batch per message. Only use public search terms. The model receives the search results for this answer, and the conversation retains the final answer.

Enter `/back` and ask in the project to check a connection, inspect the active model or run a task. Use `/new` in general chat to clear the conversation. The built-in guide remains available.

Changing the general chat model keeps messages on screen and leaves the project model unchanged. Choose whether to share recent messages with the new model. The copy icon on each reply copies the source Markdown.

### Follow a running task in the browser

**Find a task that needs you.** Expand the project and its conversations. The waiting indicator includes a time. Open the conversation to answer. Use **?** by the mode selector to see which permissions apply to this task and how to save a project default. Node and group permissions still apply.

**Keep a draft.** The browser saves text as you type. Use **Ctrl+S** to put a draft aside. After a reload, open the same conversation in the same instance and browser profile. Through Relay, drafts stay in the current tab. Select **Drafts** below the input to turn off storage and clear saved text for this agent. Reattach files yourself. Reloading never submits a draft or an approval.

**Check the model.** If the model fails its check before work starts, use **Check again** or choose a different model. Checking availability leaves the request unsent. Review it before sending again.

**Review memory.** Expand the memory details to see up to 20 records selected automatically for context. Open **Memory history** for links to accessible records. Inclusion in context does not establish that the answer cited a record. Confirmed writes and queued writes appear separately.

Open **Projects → All projects** and select **×** beside a project to remove it from this profile's list. Confirm the folder shown. When a task is running, wait for it to finish first. Files, history, schedules and ZeroAIMemory data stay intact. Use **Add folder** to list it again.

On a phone or tablet, use the same controls locally and through Relay. During a task, the approval mode and plan stay together, with queue and send actions below on narrow screens. If you lose the delivery confirmation for a clarification, keep the same tab open and resend the unchanged text to the same task using the same button. The agent checks the original delivery while the task is active. Editing the message or reloading the page creates a new request. Approvals are never replayed automatically.

Open **Task details** to compare tool calls, errors, questions and retries. While the Operator is still processing a command, the agent can wait for its receipt without submitting the command again. With session summaries enabled in ZeroAIMemory, the handoff can include recent user corrections and versions of locally written files. A local write alone does not confirm deployment on a node.

### Repeat a message in the browser

In the empty message box, press **↑** to recall the last message you sent. Press **↑** again for older messages and **↓** for newer ones. Press **↓** past the latest message to clear the box. Repeating “Continue” takes just **↑** then **Enter**.

Consecutive identical messages appear once. You can edit the recalled text before sending. Arrow keys move the caret in a new or edited draft. Each project and general chat has its own history for the current UI session, including after a page reload. Only the text comes back. Attach files again if needed.

### Keep working toward a goal

In a trusted folder, **Don't ask** grants local command and file access, including **outside the project**, for every task in this conversation. Critical actions, explicit rules and node permissions still apply.

For a node task, choose **Don't ask** before sending or change the mode while it runs. The choice covers one-time operations on the original targets that inherit the task mode. Explicit confirmation settings on nodes or groups take priority. Scheduling future work requires separate permission. An exact node name wins over a matching tag. Say “node tagged lab” to select by tag explicitly.

To retrieve a backup, ask “Download `/var/backups/app.tar` from node lab to `backups/app.tar` in this project.” Use a trusted project, a single node running Operator 0.0.26 or later, a regular file up to 8 MiB and a new destination. The transfer returns a local path, size and SHA-256 digest. The file contents do not enter the model response. Keep sensitive backups out of version control.

- **Before starting**, choose **Don't ask** below the message box or send `/mode unattended` as a separate message.
- **While the task runs in the web UI**, use the same menu below the message box. Choose **Ask** to restore prompts. The change applies from the next batch of commands. Commands already in progress continue. Read-only and Plan tasks keep their restrictions.
- **If a routine permission prompt is already open**, expand **Change mode · Skip routine approvals… → Don't ask in this conversation**. This approves the displayed action too.

The selection stays active for subsequent tasks in this conversation. The web UI remembers it across restarts. Other conversations have separate choices. Revoking folder trust invalidates a saved choice. A statement in ordinary text cannot change permissions.

After an external file read, the task continues. Subsequent step text and the final reply stay in the local journal. With full memory access, the project session gets a closing marker without the external file contents. The marker alone does not establish that an operation succeeded.

For a fleet, give the project access to the intended nodes. In **Nodes**, verify the group, node overrides and **No confirmation** setting before leaving. An individual confirmation rule takes priority. Test a small group first. Ask the agent to check each result, continue independent work if one node fails and list unresolved nodes. Critical actions, explicit rules, changed access, missing information and budgets can still require intervention. The agent can try direct tools when it cannot verify shell syntax. Keep bfg and its model available.

**Select a specific number of nodes.** For example, “Check both nodes tagged lab” targets the two accessible nodes that share this label. With one or three matches, bfg asks you to check the selection before it sends work. The group stays within project permissions. A singular request still requires a unique name or tag.

For independent group commands, explicitly allow partial progress. The model can set `independent: true` on `operator_task`. The controller then queues work on eligible nodes and records busy or offline nodes as skipped. A skipped node stays skipped if it reconnects. Ask for a separate follow-up on those nodes. A missing receipt is an unknown outcome. Never retry a change on that basis. By default a group command is queued for the whole selection or for none of it. This guarantees atomic scheduling only. For changes that require downtime, handle one node at a time with a recovery plan.

Package, service, service path and TCP listener checks already report a result for each selected node. They ignore a redundant `independent: true`. If ZeroAgent reports invalid arguments before dispatch, the agent can correct that call within the original scope. For a job that was already submitted, check its receipt before taking further action.

Start a message in `bfg` or `bfg ui` with `/goal`. Describe the outcome and how to verify it. Use one of these examples per message.

```text
/goal Check the operating system on the node tagged photos and verify the inventory. Make no changes.
/goal Check the installed version of the service on every node in group Staging. Work independently. Skip offline or busy nodes. Report every version, failure and skip. Do not change any node.
/goal Continue
```

The `/goal Continue` example uses the usual resume and ZeroAIMemory task selection when available. Choose the intended task if prompted. To switch an ordinary run to this mode while it is active, send `/goal Continue` as a plan correction.

An intermediate report needs no reply while the plan is moving forward. If a step is blocked, ZeroAgent checks for other authorized work before stopping. A missing Operator receipt still needs verification before a change can be repeated. After a partial goal report, **Continue** in the same conversation keeps the goal and checks the latest task revision. A new run needs its own permissions.

During a run, bfg asks the model to continue past interim reports, finish its plan and check the proposed result. A project can use a local plan without a memory server. If success requires a specific local command, use `/goal cargo test :: Fix the failing tests`. Use `/goal -- TEXT` for a description containing a literal `::`.

Permissions, questions, pauses and budgets still apply. A blocker or repeated attempts to finish without progress stop the run. Check `/evidence` for the plan. For an outstanding Operator command check **Nodes → Tasks** before trying it again. A successful command alone cannot confirm service health. Keep bfg running. Use `/resume` after a pause.

#### Check the result of an unattended task

Use copies of your files or an isolated group of nodes for a first run. Start a new task with **Don't ask**, then send one of the following messages. Adapt the sample names and paths to your project.

| Role | Example message | What to verify |
| --- | --- | --- |
| Analyst | `/goal Sum the amount column in ../rows.csv, write sum.json and reconcile the row count.` | For amounts 138, 109, 81 the total is 328. All three rows are accounted for. |
| Developer | `/goal Fix addition in ../math.cjs. Run node check.cjs before reporting success.` | The test checks that 5 + 2 returns 7 and exits successfully. |
| Designer | `/goal Change the fill of ../button.svg to #2688bc. Keep its size and rounded corners. Render it to check the result.` | Verify dimensions, center color and transparency at the corners. |
| DevOps | `/goal Run echo GROUP_OK once on each Staging node. Work independently. List successes, skips, errors and unknown results separately.` | Disconnect one test node first. Check each node in **Nodes → Tasks**. Reconnecting the skipped node must not start a command. |
| Administrator | `/goal Set workers to 4 in ../workers.json. Validate the JSON and check that all other values are unchanged.` | Compare the parsed objects. Only the requested field should differ. |
| Video editor | `/goal Use FFmpeg to export the first second of ../clip.mp4 as preview.mp4. Check both files with ffprobe.` | For a two-second source, the preview is one second and the source stays two seconds. |

For a large group, compare the number of unique node results with the intended group size. Check unknown outcomes before retrying. If service availability depends on the order of changes, work in stages with a health check and a recovery plan for each stage.

### Chat on a phone

**Which version is on my phone?** Relay shows the UI served by a running bfg process. Run `bfg ui --list` on the computer to see the local URL, PID, launch folder and version of each UI started with 0.0.20 or newer. After an update, check the version under the logo and reload the page on your phone. If an older process still serves that folder, wait for its tasks to finish, enter `/exit` in its main chat, then run `bfg ui` in that folder. Processes started before 0.0.20 do not advertise themselves or hand over the connection automatically.

Open **☰** for project tools. Tap the project name to browse files. Use the arrow to send. On touch devices Enter adds a line, and Ctrl+Enter or ⌘+Enter sends the message. When the agent asks for confirmation, review the action and use the buttons. Typing a reason for declining disables approval.

#### Connect from another device with Relay

Run `bfg ui` in your project and keep it open. On the computer, choose **Relay → Add Relay**. The agent connects out over WSS. Only publish the Relay HTTPS address. Keep the agent’s UI port private.

1. Choose a trusted Relay host. It can read session traffic. Anyone visiting the address can see agent names. Use a short public alias such as `office-pc`. Each agent must be able to reach the Relay host on the service port. The installer uses the server IP and pins a separate certificate for this connection.
2. To install, choose SSH, enter the server IP and port, username and password or Ed25519 key. Verify the SSH host fingerprint before confirming. The installer needs a matching x64 build and permission to configure systemd on Linux or a startup task on Windows. The browser only needs HTTPS.
3. Choose one of the two publishing modes below.

**Via Traefik · HTTP on the private network** is the default. Set the public host and HTTPS certificate in Traefik only. Relay listens on `0.0.0.0:8787`. Restrict this port to the proxy and agents. Route the entire host to Relay over HTTP, preserving `Host` and the `X-Forwarded-Proto` set by Traefik (`https` for pages and `wss` or `https` for the Operator WebSocket). Use a specific host rule. In this example replace `192.0.2.10` with the Relay server’s private IP. When the domain changes, update the route and DNS as needed. The agents stay connected. The browser needs a new sign-in code on the new domain.

```yaml
http:
  routers:
    bfg:
      rule: "Host(`relay.example.org`)"
      entryPoints: [websecure]
      service: bfg
      tls: {}
  services:
    bfg:
      loadBalancer:
        servers:
          - url: http://192.0.2.10:8787
```

**Direct port forwarding · automatic HTTPS** uses `0.0.0.0:8443`. Enter the public domain or public IP to put on the certificate. If using a domain, point DNS at your router. Forward external **TCP 443** directly to the Relay server on **8443** and keep the rule for renewal. Relay requests and renews its certificate with [Let’s Encrypt](https://letsencrypt.org/docs/challenge-types/#tls-alpn-01) under its [subscriber agreement](https://letsencrypt.org/repository/). Check certificate status in **Relay**. Open `https://relay.example.org` using your own domain or IP.

**Sign in.** Open the public address on the other device. Pick the agent, name the device and select **Request code**. Read the eight digits in the local UI or console. In the same browser, enter them and choose **Sign in** within five minutes. Five incorrect attempts invalidate the code. The browser can send messages and approve actions. Only share a code with a device you control.

**Return or revoke access.** Open the Relay address again and select a remembered agent. Each sign-in lasts up to 30 days in that browser. Restarting `bfg ui` in the same folder and profile keeps the connection settings. On the computer, **Relay → Reset session** requires a new code. You can also remove one device, reset all sessions or disconnect this agent without stopping the task. **Uninstall service** on the installing computer stops the Relay for every agent and requires SSH again.

**Add a second agent.** On the first computer, select **Key for another agent**. On the second, select **Relay → Add Relay → Connect existing Relay**, enter a different alias and paste the key. Keep it private. Only legacy keys require a separate URL. Each agent requires its own first sign-in.

**Check the connection.** **Online** means that this agent has connected to Relay. To check the public route through Traefik, open the HTTPS address on the other device. If the card says **Offline**, read the reason below the address. The agent retries automatically. On Linux, check the service with `systemctl status zeroagent-relay.service` and its log with `journalctl -u zeroagent-relay.service -n 20 --no-pager`. For a user installation, add `--user` after each command name and run both commands as the account that installed Relay.

While a task runs, you can review **Settings**, **Nodes** and project memory. **ZeroAIMemory session** opens a verified session in a new tab when a link is available. Under **Resources**, **Connect to nodes · Operator** lists managed hosts. **Models on other agents** lists shared models. **Agents** shows whether the local helper is participating and how many requests and tokens it used. Its usage is already included in the run totals.

### Browser settings

In a project, open **Settings** from the sidebar or the phone menu. Between tasks, with no attachments in the composer, expand a section such as **Web** or **Task limits**. Change the fields directly and select **Apply**. Rows without controls show status or restrictions. Changing other fields preserves your web preference for other projects when the current project disables web access in `.zero-agent/config.toml`.

These preferences apply to new tasks across projects in this UI session. Check **Remember for future runs** to keep them after restarting `bfg ui`. Clear a field or choose **Original** to use the configured value again. **Reset** clears all editable fields. Select **Apply** to confirm or **Cancel** to discard changes.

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

Select a profile with `/model` or `/model local` in the session. Use a local endpoint for `models.default`. An explicit `models.roles.top` takes priority over that default.

When switching profiles, you can share eligible conversation history with the new model. Answer **y** to include it with your next request, or **N** to start fresh. This can send previous messages to a cloud provider. The agent retains the first exchange and up to three recent ones within the model's limit and 8 KiB. It marks shortened history. Check important constraints before making changes. One-time permissions stay with the original task. Operator conversations remain separate from project history.

### Subscription and API providers

In the local `bfg ui`, open **Model selection → Connect ChatGPT subscription**. Install `codex` and the ZeroAIMemory client `zam` with `zam proxy serve` on this computer and put both executables on PATH.

1. Use **Use Codex settings** to read `HTTPS_PROXY` from `~/.codex/.env`, **Custom HTTP proxy** to enter `http://host:port`, or **No external proxy** for direct access. Save any changes. For an authenticated proxy use `http://user:password@host:port` and percent-encode special characters in the credentials.
2. Select **Sign in to ChatGPT** and finish in the browser on the bfg computer. bfg uses a separate Codex session. If already signed in, select **Load models**.
3. Choose a subscription model, enter a short connection name and click **Add and select**. The connection persists in your bfg profile and is available via `/model name`. All ChatGPT models in the profile share the account and proxy. Relay users can select existing connections.

For manual configuration, add a profile using a model available to your account. The example uses the local profile name `astra`.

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

### Restart in the same folder

Select a model in `bfg ui` and confirm memory access once. The UI restores these choices the next time you open that folder. If the saved model profile has changed or disappeared, select a model again. After upgrading from a version that kept choices only until exit, make both choices once in the new UI.

Use `/evidence` or **Plan and checks** to see why work stopped. Use `/evidence <run-id>` to inspect an earlier run without repeating any actions. A recorded runtime decision takes precedence. For a blocker reported by the model, bfg shows the latest explanation, distinct earlier reasons from up to five consecutive reports and the proposed next step. A report that clears the blocker ends the chain. For older journals the model's assessment may be the only available explanation.

The last 100 tool calls are checked for shell commands and Operator requests. Operator entries show the operation, selection, outcome and receipt number when available. They omit the remote script and output. A receipt confirms the recorded result of the call. Verify the actual outcome of the task separately. A partial result leaves the task unfinished. Check the outcome of previous commands before repeating them. For protected maintenance the node must report `maintenance=true`. The protection switch restricts commands. A node with `console=confirm` and no recovery support needs an Operator update and a fresh inventory check.

### Share work with a local model

Start llama.cpp on this computer and connect a local profile such as `local` above. Use `http://127.0.0.1:PORT` or its `/v1` path without an API key or proxy. In a trusted project, select a cloud model such as `astra`. Open **Model selection → Share work** and click **Use as helper** on the local profile. The equivalent chat command is `/split use local`. Sharing starts off and the choice is saved per project. To turn it off, click **Disable helper** or enter `/split off`.

Work sharing is independent of the cloud checks for secrets and attachments. Zero helper calls means the main model delegated no analysis. If a completed shell command contains a detected secret, bfg omits its arguments from the cloud copy. A match in the output hides the output. The exit code is retained when available. The original remains in the local journal. This also applies on `/resume`.

If an older version paused a task during such a calculation, open the same project and select the task with `/resume`. The resume summary now counts shell requests. The count alone cannot tell you which commands succeeded. For remote jobs, check **Nodes → Tasks**.

| What you want | How it works |
|---|---|
| Find failed jobs in a log | Ask “Use the local helper to summarize failures in report.txt with job IDs.” The main model can call `local_analyze` with a question and an optional UTF-8 project file up to 64 KiB. The helper has no tools. The main model gets a short answer. |
| Watch a running script | Ask “Watch build.log locally for the line BUILD_DONE for up to 60 seconds and summarize errors.” bfg checks the last 64 KiB every two seconds for up to 90 seconds. A complete matching line, even an existing one, triggers one local analysis. A timeout leaves the outcome unknown. This check never starts the script or verifies its exit code. |
| Run a recurring check | Start `bfg daemon` in the project. Enter `/schedule add`, choose e.g. `every 3600`, supply a time zone and the task, then review and confirm the schedule. New schedules run on the helper. Use `/schedule` to manage them separately. Disabling sharing leaves existing schedules intact. |
| Investigate two questions in parallel | Enter `/team Where is the timeout set? \| Which tests cover cancellation?` With sufficient budget, the first reader uses the cloud, the second runs locally and the main model combines their findings. Both readers can read and search the project. |

If the helper is unavailable when an ordinary task starts, the main model continues alone. Scheduled checks stay local. The setting does not delegate Operator actions, editing or approvals. Cloud models can see the task, summaries and other tool results, including any files they read directly. Keep sensitive data out of cloud tasks.

After a shared run, compare the input and output counts for each model. Missing measurements are marked separately. The tool description adds input to each main request. Brief tasks can cost more, while summarizing a long file locally can reduce cloud input.

In a [paired log test with Muse Glimmer 1.5](docs/research/2026-12-24-split-ec2db43f.json), the main input grew by 2.6% for 12 lines and fell by 21.1% for 180 lines and 42.5% for 450 lines. The test used a simulated cloud endpoint and the local tokenizer. Provider billing and automatic tool selection remain unmeasured.

### Ask a second model for advice

The advisor is off by default. Configure a second profile in `[[models.endpoints]]`. In **Settings → Models → Advisor**, select its ID and click **Apply**. Choose **No** to disable it. The setting applies to all projects in this UI profile. To set the default in `ZA_HOME/config.toml`, use the ID of an existing endpoint, for example `reviewer`.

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

Use **Project → ZeroAgentMemory settings** to change access or manage the code map. Changing the server, token, project link or trust requires a fresh confirmation. Use `/memory off` to forget your choice. **Disconnect this project** persists across restarts of `bfg ui` and keeps the server solution, link file and other projects intact.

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

### Continue work across restarts

**Task cards in ZeroAIMemory.** With full access in a trusted linked project, bfg creates a task for a new assignment when the first plan, progress report or work action succeeds. The task shows the current step. Pausing and resuming keeps its ID. A successful run with no outstanding steps or unconfirmed Operator jobs closes it. Each independent run has its own card. A chat answer alone creates no task. The agent respects read-only access, disabled checkpoints, private work and explicit task selection. Session snapshots and task cards are separate.

In a trusted project with **Full memory** enabled (`/memory full`), type **Continue** or **Finish it** when you return to the project. A single compatible local pause reopens the original run. If several runs match, choose by goal, date and ID. In the terminal, enter `?1` to see the first candidate in detail. A model or mode change, or an unconfirmed Operator action, requires a choice. Use `/resume` for manual selection and `/history` for completed conversations. Use `/new` before an unrelated request.

If a run stops at an obstacle, use “Finish the plan” in the same conversation. With full memory enabled, bfg checks the last automatic task update against the server and continues on that card if it still matches. This also applies when you repeat the same request or its final instruction verbatim. Each independent conversation keeps its own task, even with identical wording. Use `/new` for a separate assignment. Check outstanding node jobs before retrying a change. The agent can read project entries and one session together within a shared token budget.

A short follow-up stays in chat history without creating a separate task with that title. For work across several tasks, say “Finish all remaining tasks”. The agent receives the full request and can check the project task list. To start a new assignment, name the deliverable, for example “Finish the invoice report”.

Since 0.0.4 the running version appears below the ZeroAgent logo. **Continue** checks saved task revisions against ZeroAIMemory before offering paused runs. The date describes a local run. A later conversation may have finished while the task itself is still in progress. If every pause for the same task and destination is out of date, bfg starts from the verified current step without replaying commands or copying approvals. If an operation has an unknown outcome, check its receipt in **Nodes** first. An explicit `/resume` still checks the exact saved revision.

Open the project in ZeroAIMemory and choose **Work in progress**. Expand a conversation to see its snapshots and, when available, the recorded messages and actions. Open the session in a new tab for details. An open session can also indicate a disconnected client. Checking the journal cannot launch a command.

With session logging and step storage enabled, bfg sends masked messages, plan updates and action summaries. A local queue retries unacknowledged steps within the same connection scope. Private material and raw tool output are excluded from the step transcript. In read-only mode bfg can retrieve older entries without publishing new steps. Ask for details from a past session, or give the agent a reference such as `s:recent` for the index, `s:<session-id>` for a snapshot or `s:<session-id>@0` for the first page of steps. A response can contain a cursor for the next page.

The active request keeps the original goal and recent replies. In Full mode bfg checks up to 32 earlier exchanges for user corrections. The active dialogue history has a separate limit of 8 KiB or less on small models. If a conversation exceeds it, ask for the relevant steps by session reference.

In a trusted project with Full memory, bfg keeps recent searches and records in context when space permits. Before asking for clarification, bfg checks project records and can show the model your earlier answers. Each new message or reply in the question form enables another check. Look for **History before clarification** in `/memory activity`. Keep automatic hints, project search and reading enabled.

The question form is also available in interactive node chats with Full memory. Before a question or a report of a blocker, bfg checks the last 512 delivered messages and form replies in this project's local journal, including after a restart. It matches whole IP addresses, including in tables, and verifies up to four matches in ZeroAIMemory. It reads the current answer from the original session. For older versions the journal can supply the missing question. If the record is unavailable or the facts have changed, the agent may still ask. A previous reply never approves a new action.

When a step is blocked, bfg asks the model to review the remaining steps and continue independent work. Another review is available after a new confirmed operation and an increase in completed steps. An unresolved operation still requires checking its result.

The original local journal is required to resume the exact execution. On another computer, use the shared history to reconstruct progress and verify pending operations with **Nodes → Tasks**. A snapshot alone cannot establish that an operation finished. Earlier approvals do not transfer to new actions.

## Permissions

The default `ask` mode asks before edits and commands. At **`[y/N]`**, enter `y` or `yes` to approve. Enter, `n` and `no` decline. The prompt uses the same keys in both languages.

- Use `/mode auto` to allow routine edits and commands in a trusted folder. Destructive or unrecognized commands, requests outside granted access and explicit `ask` rules still need approval. Use `/mode ask` to return.
- **During a local approval**, open **Skip routine approvals…**. **Auto in this conversation** approves the displayed action and handles routine local actions in this conversation until you change the mode. **Auto for this folder** also remembers the setting for future sessions in this trusted folder. In the terminal, enter `/mode auto` or `/mode auto save` respectively at the approval prompt. **Yes (y)** approves only the displayed action.
- **Before starting a task**, choose **Remember Auto for this folder…** under the message box or enter `/mode auto save` and confirm. To restore prompts for future tasks, use `/mode ask`, then `/mode save`. Manage node and group approvals separately under **Nodes**.
- Use `/rule` at an edit prompt to authorize further edits of that one previously read file in a trusted project. Check the path before confirming. The permission ends at a manual pause, the end of the task or exit.
- Use `/pause` to leave a decision pending, then `/resume` to choose a task in the same folder. Use `/history` to reopen a compatible completed conversation and `/new` to start a separate one.
- **What carries over.** In a trusted project, a shell command that mentions a path outside the folder can still leave your instructions available for the next turn. The model receives a reminder to verify the result in place of the command output and the previous answer. This grants no file permissions. An attachment or a task marked private still cuts off earlier chat history. If you see that notice, repeat any essential constraints and attach the file again if needed.
- **Compare tasks before choosing.** Expand a row in `/resume` or `/history` to see the saved request, time, status, model, step, memory mode and run ID. Paused tasks can also show up to five open plan items. Click **Continue** or **Open conversation** on the matching row. Press **Esc** to close the list. In the terminal, type `?2` to inspect the second entry, `2` to select it or press Enter on an empty line to cancel. Previewing a task makes no model request and runs no commands. Each row shows the last eight characters of the run ID. Copies show both IDs. Expand the row for the full values.
- **Switch models while resuming.** The first button uses the saved model, even if the chat now shows another model. A second button appears when the current model differs and switching is safe between steps. In the terminal, enter `2+` to switch the second task to the selected model. Switching to a cloud endpoint requires confirmation because it receives the saved conversation and tool results.
- **Recover after Cancel.** Use **Pause** or **Esc** during generation to keep the same run. **Cancel** ends that run. If you cancelled while waiting for the model and the journal has a complete snapshot with no unresolved operations, open `/resume` in the same folder and choose **Continue in a copy**. This creates a separate run with the saved conversation. The original stays cancelled. Prior approvals and commands are not replayed. A job already dispatched to an Operator may still be running. Check **Nodes → Tasks** before repeating a change.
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

## Show results in chat and save a report

Open a trusted project in `bfg ui`. In a project conversation, try these messages in order.

1. “Use the numeric columns of data.csv to compute a 2D t-SNE projection. Show me a labeled PNG and a CSV with the point IDs and coordinates. Explain the parameters.”
2. “Save that plot and the coordinates with your explanation in a ZeroAIMemory report.”
3. “Show the first version of the plot again. Save a copy as plots/first.png.”

The project needs the tools for the calculation and an existing destination directory for a copy. The agent can show project files with `show_artifact`, find earlier versions with `list_artifacts` and restore a copy with `restore_artifact`. Open **Active project → Results** (`/results`) to find outputs from other conversations in this project. A card holds a snapshot under `ZA_HOME/results` even if the original changes. **Download** saves it on the device running the browser. **Save to project** creates a file under a new name on the computer running bfg.

- Zoom images, play browser-supported audio and video, or page through a PDF. HTML previews isolate scripts. Other files offer metadata and a download.
- Filter and sort a CSV, TSV, XLSX, JSON or JSONL table, or plot two numeric columns and select a point. The table preview reads files up to 16 MiB and limits displayed rows and columns. To keep a chart in a report, ask the agent to create an image too.
- With web access enabled, `web_media` can display a permitted public file at a direct HTTPS URL. Ask the agent to collect source images in Results and display only the finished collage (`display=false` on the inputs). The web download limit applies (5 MiB by default for images, audio and video). For hosted players, streams and larger media, ask for a source link. General chat can search the web. Use a project conversation for saved results.

Each result can be up to 64 MiB. For a permanent report, connect the project to ZeroAIMemory with full access. Ask the agent to save the selected versions (`publish_artifacts`) and review the request, or choose **Add to report** on a card or a selection in **Results**. Check the text and all attachments before confirming. The report embeds PNG, JPEG, GIF, WebP and SVG images and links to the other attached files. You can select up to 64 files totaling up to 200 MiB, subject to server limits.

## Work with a project

In the browser, choose **Projects → New project**. Enter a name and a parent folder on the computer running bfg. Check the full destination, model and permission mode. You can remember the parent, create a README and connect ZeroAIMemory. Confirm folder trust and memory access when prompted. The project opens in its own conversation.

To download a file, open **Files**, select the file and use the down arrow in the preview. The limit is 64 MiB per file. This also works through Relay. Anyone with a connected browser session can download accessible project files.

To deploy a file you just created, ask for it in the same chat and name the node. In a trusted project, ZeroAgent can check a project-relative path with `project_file` and use `operator_task` with `upload`. The destination needs Operator 0.0.20 or newer with write access and no mandatory recovery plan. A transfer sends one file of up to 8 MiB to a new temporary path on one node. The bytes travel over the authenticated Operator connection. Check the SHA-256 receipt, ask for deployment and verification, then remove the temporary copy. Inspection, deployment commands and previews can still expose file contents to the selected model.

Open **Projects → All projects** in the sidebar and choose a folder. The tree starts collapsed. Starting `bfg` or `bfg ui` in a folder adds it to the current profile. On upgrade, ZeroAgent recovers available folders from local journals with matching project IDs. A project used through Codex or another ZeroAIMemory client may have no local bfg journal. Choose **+ Add folder** and enter its existing local path to include it in this profile. Registration alone grants no trust or memory access.

**Active project → Conversations → + Add conversation** starts a separate task in the same folder. Give it a name. Each tab or device can select a different conversation. Switching leaves other tasks running. The counter shows conversations that need attention. Expand the list to see which task needs an answer. Tasks share files and any connected project memory. Coordinate edits to the same files.

Choose **×** beside an idle conversation to remove it on all devices. Removing the main conversation replaces it with a blank one. Files, run logs and project memory remain. **Clear context** (`/new`) clears the current context. Use **Add conversation** to keep both tasks available.

**General chat** switches to a separate message history. Switch back to return to the project, including your draft, attachment and reading position in this tab. The **Work mode** button at the bottom of the sidebar opens **Learning mode**. Explore the sample screens and field descriptions without running commands or saving changes. Switch back to work to use the controls.

After reopening a project, ZeroAgent restores the last compatible conversation from its local journal. The project, trust, memory access and model settings must still allow reuse. Private turns and restricted node sessions stay separate. Use `/new` to clear the conversation or `/resume` to review interrupted tasks. Drafts are held in the current tab while you switch projects. Use `/projects` for the detailed overview.

Use `/history` to choose a completed conversation. If a paused task has changed in ZeroAIMemory and full memory access is enabled, review its current step in `/resume` and choose **Continue from memory**. This starts a new run at the current step without replaying old commands. To remove a demo from the list, open `/projects` from a different folder and find its number. For `@2`, close the list with Esc, send `/project forget 2` and confirm the path. Collapse and reopen the tree to refresh it. Open conversations stay visible while they run. The files and journal are kept.

Try “Check my Relay connection” or “Show the scheduler and active model for this project”. The agent can inspect its [built-in component guide](docs/en/components.md) and current state. The local owner confirms device removal and session resets.

In a trusted project with web access, try “Check https://example.org/health every 10 minutes until it becomes available”. Check for a saved job number. ZeroAgent checks public HTTP(S) URLs without credentials, query strings or fragments. The first HTTP 2xx response ends the watch. Each check runs without a model. Ask to list, pause, resume or cancel a chat job by number. For scheduled read-only analysis, select a local model or helper. Keep the project open in `bfg` or `bfg ui`, or run `bfg daemon --project .` for unattended checks. Review outcomes in **Schedule** or via `/schedule history`.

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

Web search is on by default for new tasks with the `standard` or `full` toolset (normally at least 32,768 context tokens). Ask “Find the Python itertools documentation on the web and verify the link.” No API key or search server is required. With no `[web.search]` section, public queries go to DuckDuckGo Lite, GitHub and Crossref, with Firecrawl as a fallback for DuckDuckGo. Keep confidential information out of searches. Check actual requests with `/network`.

In `bfg ui`, open **Settings → Web** when the agent is idle. Set **Search** to **Built-in**, **DuckDuckGo** or **Off**. Off keeps direct links available if web access is allowed. Set **Respect robots.txt** separately. Choose **Original** to follow `config.toml` again. Select **Remember for future runs** and click **Apply** to reuse these settings across projects in this UI profile. This leaves `config.toml` and terminal settings intact. A project can still disable web access.

```toml
[web]
enabled = true
robots = true
max_bytes = 5242880
requests_per_minute = 60
ports = [80, 443, 8080, 8443]

[web.search]
provider = "native"
# provider = "duckduckgo"   # DuckDuckGo only
# provider = "off"          # keep web_fetch only
```

To customize search, edit `[web.search]` in the global `ZA_HOME/config.toml` and restart `bfg`. An explicit provider takes precedence. `[web] enabled = false` disables both web tools. A resumed run cannot send queries to newly added providers. Start a new task after changing providers.

```toml
[web.search]
provider = "native"
# Optional overrides
# fallback = "off"
# registries = true
# project_index = true
```

**An ordinary query goes to three public services** — DuckDuckGo Lite for web pages, GitHub for public repositories and Crossref for publications. Use public queries only. Run `bfg doctor` to list all possible recipients without sending a query. To address only one catalog, ask the agent to call `web_search` with `papers: neural networks` or `github: rust async`.

- Native search uses [Firecrawl](https://docs.firecrawl.dev/features/search) by default when DuckDuckGo is unavailable or returns no usable links. Firecrawl receives the public query and enforces quotas. Set `fallback = "off"` to disable it. Explicit DuckDuckGo and SearXNG providers use only the selected service.
- `registries = true` enables `crates: serde` and `npm: express` for direct queries to the corresponding package registry. Ordinary searches skip these registries.
- `project_index = true` enables a local index of pages read with `web_fetch` in a trusted project. Use `local: server configuration` to search it without contacting search providers. Ordinary search checks the index if both primary and backup lack web hits. The index stores URLs, timestamps, titles and opening text on disk in your profile, separately from ZeroAIMemory. Changing the project or access policy isolates old entries. See [limits and cleanup](docs/en/adr/0008-native-search.md).

The agent merges duplicates and accounts for spelling, Russian word forms and proximity. `Partial search` identifies unavailable sources. To verify a claim or a current version, open the link with `web_fetch`. To restore the default, remove the entire `[web.search]` section.

If you run your own SearXNG service, replace the search subsection with the following and point the URL at that service. The agent will only query this server, even when it is unavailable.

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

To connect a host you administer manually, check **Settings → Nodes** for the listening address and create an invitation for a named node. A single-use invitation expires in ten minutes. Transfer it securely outside the project. On the node, pipe the invitation to `bfg operator join --agent HOST:PORT`, then run `bfg operator run --once` to test connectivity. Keep `bfg operator run` running to accept work. Use the node name in tasks. Keep credentials and invitation contents out of prompts. Revoke a node with `bfg operator revoke NAME` on the agent.

**Managing many nodes.** The current source version has no fixed limit on registered nodes. In **Nodes**, search by name, IP address, tag or group and press Enter. Filter by connection, OS, group or mode. Sort by last contact to find stale nodes. Search ignores case and covers the entire registry. Each page shows up to 50 matches. Run `bfg operator list` for the full list. Grant each trusted project access to the nodes it needs. For a single node use its name or a unique tag.

**Address and name.** Each card shows the IP address of the last authenticated connection. After upgrading, wait for the node to connect and click **Refresh**. Behind NAT you may see the gateway address. The agent keeps this registry field out of model requests. Click **Rename**, enter a unique name using 1–48 ASCII letters, digits, hyphens or underscores and click **Save**. Names must be unique regardless of case. The new name applies in Operator and to new requests. The hostname, pairing, tags, group, permissions and schedules stay the same.

**Choosing a node in chat.** In **Nodes**, click **Open chat** on the node card or type “Check disk space on node lab”. The next message can refer to “this node”. If the agent recognizes a node request but needs a destination, choose a suggested node or enter a name or unique tag. The original task stays pending until you choose. Press Esc to cancel in the browser. After reinstalling a node, select its new registration. Node actions use `operator_task`. A direct node chat has no access to the local shell or project files. **No confirmation** applies to the selected node. Use `/new` to return to local work.

**Project memory in node chats.** In a linked project, choose `/memory full` before starting a task to enable reading and writing. With session journaling enabled, ZeroAIMemory saves a masked summary under **Sessions**. It can include your request, the answer and action names with their status. The action list omits command arguments and raw output. The agent can save reusable findings as separate project entries. To request one, ask it to save the conclusion in project memory. `/memory read` and `/memory hints` do not write entries. `/memory off` disables memory. `/resume` keeps the task’s original access. Use `/new` to start with a different mode. Check `/memory activity` and `/memory session` for details.

**Task details in chat.** Expand an `operator_task` entry to see the action, target and filters. For a shell command, the entry shows the script with line breaks preserved and known secrets masked. Check the exit code below the command when available. For group jobs, check each node's result.

**Upgrading the controller from 0.0.1.** Stop older controller processes and back up `ZA_HOME/operator-controller.bin` before using the new build. The first access automatically converts this file to a SQLite registry in place. Keys, project permissions, schedules, reports and unexpired invitations carry over. Existing workers can reconnect without a new invitation. The old controller cannot read the converted file. To revert, stop the new controller and restore the backup. Changes made after the backup, including revocations, must then be reapplied before starting the listener.

### One node from chat

Open **Nodes** or **Settings → Nodes** and click **Open chat** on the node. This inserts the node name at the start of your draft. Describe the task in your own words, review the message and send it. Opening chat alone runs nothing.

You can submit a request for one node or a group as soon as `bfg ui` starts. Operators contact the agent periodically. A gap of 45 seconds does not tell you whether the server is running. For live checks and console commands, bfg shows which Operators it is waiting for. They share a single reconnection window of up to 130 seconds from listener startup or the last contact after an interruption. Cancelling during this wait queues nothing. Inventory and past results are available immediately.

If bfg closes before saving a pause, use `/resume` to find the interrupted task. A saved pause request takes effect first. In that case, select the task again to continue.

When you resume an Operator task or ask a follow-up, bfg checks the latest contacts before the next new model decision. An earlier “offline” result describes that attempt only. Inventory and reports include `online` and `contact_age_s`. After an interruption, the question about whether an action ran concerns its outcome. It leaves permissions unchanged. For console commands queued by this version, bfg matches the interrupted call to the controller history and shows the recorded outcome when available. It never resubmits the command during this check. If the record is missing or expired, verify the result on the node before repeating a change.

If some Operators still have not responded, checks return results for the reachable nodes. A group console command is queued only if all selected Operators are reachable. The activity card shows the age of the last contact at the time of the request. If a previous job is still awaiting a result, check its history in **Nodes** before issuing it again.

In **Nodes**, choose **Sort by → Needs attention first**. Each node shows connectivity separately from task status. An online worker may still have an unknown result. Check the task ID and history before deciding what to do. After a lost response, use the same batch ID to retrieve more results. A repeated delivery of the same recorded action cannot enqueue a second job in this registry. A fresh command has a new ID and may run again.

**Tasks** lists pending jobs, active schedules and recent results. A one-time request creates no schedule. For direct controls, expand **Actions without a model**. Check the interval before confirming a recurring task. The first run starts on the next contact. Cancel future runs from the task list.

For scheduled port checks, the agent compares the last two successful results from the same schedule. One-time checks stay in the history and never trigger change alerts. No manual setup is needed after the first check. The list shows local listening TCP ports. It does not establish whether they are reachable from the internet. Web alerts also cover failed scheduled tasks, remaining updates and required restarts.

**Reboot notices.** Click the warning above the message box to find the update number and time on the node card. With the default Operator settings, the agent checks `/run/reboot-required` on Debian and Ubuntu or the Windows Update reboot flag when the node is idle. It checks again after a command or reconnection and every five minutes while the notice is active. The notice disappears when the OS clears the flag. The browser refreshes alerts every 30 seconds.

If the node is offline or does not allow the check, **Dismiss notification** hides only this update’s notice. It leaves the host and the history in **Tasks** unchanged. A future update can raise a new notice.

In a current source build, open **Settings → Nodes** and check the last response, tags and available actions. From any folder, send a new message in `bfg` or `bfg ui`, for example “Show available actions on node photos.” Send the message without attachments. Read-only and Plan allow inventory and other verified read operations. Use Ask or Auto for changes. You can use the registered name or a unique tag. If more than one node matches, use a unique name. No match or an ambiguous match stops the request before the model runs.

Only the Operator tool for that node is available. Inventory, reports, service status and cached package counts normally require no confirmation. By default, updates, scripts and schedule changes require your approval even in Auto. Check the operation and targets before approving. Declining cancels dispatch. Once approved, a schedule runs on its own. The request grants no project access. Project instructions, local shell tools and SSH discovery are excluded. To disconnect the node itself choose **Revoke**.

Continue in the same chat with “Access granted” or “Check again”. The agent keeps the original goal and recent replies for this node during the session. You can switch between the name and a unique tag for the same node. The agent checks the registration and available actions each time. Moving the tag to another node does not transfer the conversation. **Grant project access** enables group tasks. For a current count from the node’s APT cache, ask for a package check. To change nodes, name the new target. For a local task choose **Clear context** (`/new`).

**Adding nodes during a group conversation.** Give the new nodes project access in **Nodes**, then send “I added the missing nodes. Check again.” The chat shows the new count and keeps your goal and recent replies. A new task uses the current permissions. Earlier approvals never cover additional nodes. If an existing registration, grant or group assignment changes, specify the target again.

**Resuming a group task.** Open `/resume` in the same folder. New actions and follow-up questions use the nodes currently available to the project. If you grant access to more nodes during a pause, “all nodes” includes them. Any filters you specify still apply. Adding a node does not repeat completed work. Actions already submitted or awaiting approval keep their original targets. If an original node has been replaced, lost access or changed settings, continuation stops for review. If an older task cannot verify its original group, check **Nodes → Tasks** before sending a new request.

**Find a service’s data directory.** Ask “Where does Immich store its data on node photos?” When the node lists **Service directories**, the Operator checks systemd and known directory settings on Linux without an approval prompt. `immich` includes components such as `immich-web` and `immich-ml`. Use `immich-web.service` for one exact unit. The report shows existing directories with their setting names. `IMMICH_MEDIA_LOCATION` identifies media storage. `WorkingDirectory` alone does not establish where data is stored. The Operator sends no file contents or full environment. Limited permissions or an inactive service can leave the answer incomplete. This check requires a current build on both sides.

**Find a service across registered nodes.** Ask “Which nodes run the nginx service?” from any folder in a new chat. Use the exact systemd unit or Windows service name. This checks service status only. It cannot identify a Docker container by its name. Offline, pending, failed and unsupported checks leave the answer unknown. For group changes or schedules, use a trusted project with access to the intended nodes. In an ongoing group conversation, the same question keeps the conversation context and stays within the project’s authorized nodes.

### Node and group approvals

1. Open **Nodes**. Click **Ask for confirmation** on a node card to change its mode. For multiple nodes, tick their checkboxes and choose **Node approval mode**. **Select all** includes all matching paired nodes across pages. Clear your selection before switching to an unrelated set.
2. To share a mode, select nodes, choose **Create group**, give it a name and save. Use **Groups → Group settings** to rename or disband a group or change its mode. A node belongs to one group and can have multiple tags. An individual mode takes precedence. Choose **Inherit** to follow the group. Ungrouped nodes then ask by default.
3. Choose **No confirmation → Save** only for nodes where the agent may run commands, change files and set schedules with the Operator account’s permissions. This setting applies to direct requests and every project that has access. A mixed batch still prompts if any target requires confirmation. Project grants, explicit rules and worker restrictions still apply. Manual group tasks keep the review step.

While you type in chat, a new approval request leaves the draft and cursor in place. Enter in the draft or refusal reason does not decide the request. Use the **Yes** or **No** button.

### Group tasks and local commands

Group tasks require the current source build on both sides. Upgrade the controller first and then the workers. The 0.0.1 download predates these features. To build from source run `cargo build --release --locked -p zero-agent --bin bfg`. Keep the existing profiles and pairings.

1. In **Settings → Nodes** select **Tags**, for example `office, web`. The worker reports its OS. Grant your trusted project access to each intended node.
2. Select **Group task** and enter comma-separated names or `*` for all authorized nodes in this project. If you select a group, only its authorized members are included. OS and all tags must match. Linux includes Debian and Ubuntu.
3. Choose **Available actions → Show**. Check the worker version, OS, account privileges and startup flags if an action is missing. Older workers may appear as `unknown`.
4. Choose an action and click **Review nodes**. Review offline and unsupported nodes before confirming. Narrow the filter if a member lacks permission. The controller queues the group in one transaction. Each worker then executes independently. Use the batch number to look up results or cancel future runs.
5. Under **Results**, wait for the outcome on each node. An issued task still needs a result. A failure on one node does not roll back actions on the others.

Try these prompts in a trusted project

- “List available recipes on all nodes tagged office.”
- “Install security updates once on all Debian nodes tagged web.”
- “Run the verify recipe on all project nodes and show the batch number.”

#### Run a command once

**File access on a node.** Local project file grants apply only to the computer running the controller. On each node the Operator uses its own OS account. Ask it to check the effective account, directory owner, access rules and mount options. For a network share, check both the client and the storage server. The **No confirmation** setting changes the approval policy. It does not give the service account extra OS privileges.

With an updated controller and a normal `bfg operator run`, ask “Which services are running on the node tagged photos?” or “Show the installed version of ffmpeg on photos”. A one-time command requires no recipe. The Operator uses its own account and a noninteractive shell (`/bin/sh` on Linux, Windows PowerShell on Windows). Select one OS family per command.

ZeroAgent can verify some reads, including a service listing, without asking. By default, other commands, including pipelines it cannot classify, prompt for approval even in Auto. Review the exact text and targets. The output goes to the model. Keep secrets out of both the command and its output. Declining sends nothing to the worker.

Commands accept up to 4096 UTF-8 bytes and run for up to 15 minutes. Results include the exit code and bounded stdout and stderr. Check `truncated` before assuming a list is complete. A pending result means the worker has yet to reply. Check the batch report in the same run before sending another command. The shared job history records only the exit status.

Use `--read-only` to allow verified checks only. The explicit compatibility flags and `--recipes` disable free-form commands.

#### Define a reusable local recipe

Define exact commands in a local UTF-8 TOML file. The same recipe name can map to different commands on each OS. Linux runs Bash with `-e -o pipefail`. Windows runs noninteractive Windows PowerShell without profiles. Keep this file outside the project in a directory writable only by the administrator or worker account. Keep secrets out of commands.

Example Linux file at `/etc/bfg/recipes.toml`

```toml
[commands]
verify = 'git --version'
```

```bash
bfg operator check-recipes /etc/bfg/recipes.toml
bfg operator run --recipes /etc/bfg/recipes.toml
```

Example Windows file at `C:\ProgramData\bfg\recipes.toml`

```toml
[commands]
verify = 'Get-Command git -ErrorAction Stop'
```

```powershell
bfg operator check-recipes C:\ProgramData\bfg\recipes.toml
bfg operator run --recipes C:\ProgramData\bfg\recipes.toml
```

`check-recipes` validates syntax without running the commands. The worker reloads its catalog on contact. Schedule a new task after changing a recipe. For an application deployment, provision the reviewed installation commands under the same name on the relevant operating systems. Commands run under the worker account, without password prompts, with a 15-minute timeout. Return zero on success and a nonzero exit code on failure. The protocol carries recipe names, version identifiers and exit codes. Commands, chat arguments, stdout and stderr stay out of this channel.

#### Reading Operator results

For a group check, the action card shows how many nodes returned a successful result on the current page. Expand it to see the affected names and reasons. If a Debian or Ubuntu worker reports that the built-in APT check is unsupported, ZeroAgent automatically checks the distribution ID, codename and Python APT modules on that node when its console allows the diagnostic. It also tries `apt list --upgradable` against the local index. This count includes all candidates and may include held packages. It cannot establish which security patches can be installed. If no count is available, the result stays unknown.

**Cloud privacy in 0.0.13.** bfg no longer detects or masks personal data by format. Email addresses, phone numbers, names, document numbers and other personal data in your prompt, earlier turns, memory or tool results can reach your cloud provider. This also applies to a task resumed from an earlier version. Review the data before sending it or use a local model.

The Operator runs commands on the node. A cloud model can receive node names, status, command output and exact service identifiers such as `demo@lab.service`. If either output stream matches a credential or attachment rule, bfg withholds both streams for that node. It flags omissions and keeps safe fields such as the exit code, job reference and other nodes’ results.

The **No confirmation** setting controls approval for commands. Before a cloud request, bfg checks for known credentials and binary attachments, including in history, tool arguments and provider metadata. It may omit a previous assistant answer from the cloud copy. If the final check fails, the request pauses before transmission. The check cannot detect every secret.

The built-in check runs independently of the local helper. It recognises expressions such as `api_key = os.environ.get("SERVICE_KEY", "").strip()` and `password = secrets.token_urlsafe(32)` without evaluating them. When a completed tool's output matches a credential pattern, bfg can withhold that output from the cloud copy and send a notice in its place. The original stays in the local journal. The filter still checks the final request, including your messages. Use `/resume` in the same project after updating to resume a paused task with its saved history.

**If the chat pauses during maintenance**, open **Nodes → Tasks** for each affected node and refresh its status before taking further action. A `privacy` pause blocks the next cloud request. Work already dispatched to the node may continue. A pause does not roll back changes. If the result is unknown, check the service and package state before retrying. Once you know the outcome, use `/resume` in the same project to continue the existing task. If the check still blocks the request, use a local model.

Built-in APT updates run installation and package checks on the node. For custom deployments, arrange recovery on the node before stopping a service. A later model turn may never arrive.

#### Worker permissions and package updates

Update the controller first. Replace `bfg` on each node and restart the Operator with the same profile to enable the new actions. A controller upgrade alone leaves existing workers unchanged.

`bfg operator run` and automatic startup enable built-in actions within the account’s OS permissions. A regular user service cannot install system updates. On Windows, security updates require an elevated administrator account. Use `bfg operator run --read-only` for checks only. The compatibility flags `--allow-listeners` and `--allow-security-updates` select narrower sets of actions. Use a named recipe for recurring scripts.

On Debian and Ubuntu, built-in updates require `python3-apt`. A package check reads the local APT cache without refreshing it. That count can be stale. Installation requires root and follows the node’s approval mode. Choose security patches from the configured distribution security repository or a one-time upgrade of installed packages from trusted APT sources. Both actions refresh indexes, skip held packages and stop if removals, new installations or dependency repair are required. Services may restart during installation. The Operator reports installed and remaining counts and the presence of `/run/reboot-required` without rebooting the node. For application health checks, use a local recipe.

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
