# Run the Operator on Debian 12 or 13 for x86-64

[Русский](../debian-operator.md) · [Guide](../../README.md)

The Operator is built into `bfg`. This check runs without a model, memory service, relay or root access on the VM. In a Windows build with the Linux binary included, open **Settings → Nodes → Install via SSH**. Enter the node IP, username and password or key. Verify the host key and confirm installation. A fresh installation as `root` creates a system-wide `zeroagent-operator.service` with root privileges, even on images without a `systemd --user` session. The installer sets up a user service with lingering for standard accounts. In both cases it verifies that the node checks in after SSH closes. Run `~/ZeroAgent-Operator/bfg operator autostart status` on the node. With `enabled`, the Operator starts before anyone signs in after a reboot. That completes the connection test. For a port check, skip to step 5. Current builds enable checks at startup. [SSH instructions](../../README.md#install-the-operator).

For manual registration with an invitation, including version 0.0.1, follow all steps below.

1. On Debian download the [Linux x86-64 archive](https://github.com/ogoun/ZeroAgent/releases/download/v0.0.1/ZeroAgent-0.0.1-linux-x86_64.tar.gz). Verify its checksum and [the unpacked package signature](release.md) before running it. Run the following in the download directory. Confirm that the first command reports `x86_64`. Back up any existing `~/.local/bin/bfg` before replacing it.

```bash
uname -m
tar -xzf ZeroAgent-0.0.1-linux-x86_64.tar.gz
install -Dm755 ZeroAgent-0.0.1-linux-x86_64/bfg "$HOME/.local/bin/bfg"
"$HOME/.local/bin/bfg" --version
```

2. On the controller start `bfg ui`, open **Settings → Nodes** and check the listener address. Current builds start listening on `0.0.0.0:7744` automatically. If disabled, enable the listener on the desired interface. When joining, use the actual controller IP reachable from the VM and the selected port. Inside a VM, 127.0.0.1 points to the VM itself. Restrict inbound access to this port to the VM address. Debian needs outbound TCP. Keep the controller running.
3. Create an invitation for `debian-vm` and transfer `bfg.invite` securely outside the project. It expires in ten minutes and works once. In the invitation directory run the following and enter the controller IP and port. The secret comes from the file. Keep it out of chat.

```bash
read -r -p 'Agent IP:port > ' agent
"$HOME/.local/bin/bfg" operator join --agent "$agent" < bfg.invite
```

4. After registration remove both copies of the invitation. The commands below are for the 0.0.1 archive. Run them as the same user. With a current build, run `bfg operator run` or use `bfg operator run --read-only` for checks only. A single check-in with `--once` can execute a queued job. Press Ctrl+C to stop the worker.

```bash
"$HOME/.local/bin/bfg" operator run --once
"$HOME/.local/bin/bfg" operator run --allow-listeners
```

5. In **Nodes**, open **Tasks → Actions without a model**. Choose **Once** and click **Check ports**. Refresh after 15–30 seconds. The list describes listeners inside the guest OS. In a current build, try “Show available actions on node debian-vm” in a new chat message from any folder. Ask “Which nodes run the ssh service?” to check registered nodes without an approval prompt. Group changes and schedules in chat require a trusted project with access to those nodes. Check the operation and targets before approving. Version 0.0.1 supports port checks on Debian. For [groups, local Bash recipes and security updates](../../README.md#group-tasks-and-local-commands), build the current source for both the controller and worker.

A running Operator reconnects when the controller returns at the same address. For a manual installation of a current build, run `bfg operator autostart enable` once on the node. With version 0.0.1, start `operator run` after each reboot. If registration was interrupted, try `operator run --once` before pairing again. To disconnect the node, stop its worker, revoke it on the controller and run `"$HOME/.local/bin/bfg" operator forget debian-vm` on Debian.
