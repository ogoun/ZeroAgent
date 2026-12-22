# Run the Operator on Debian 12 or 13 for x86-64

[Русский](../debian-operator.md) · [Guide](../../README.md)

The Operator is built into `bfg`. This check runs without a model, memory service, relay or root access on the VM. In a Windows build with the Linux binary included, open **Settings → Nodes → Install via SSH**. Enter the node IP, username and password or key. Verify the host key and confirm installation. The installer enables the current user's `zeroagent-operator.service` and lingering, then verifies that the node checks in after SSH closes. Run `~/ZeroAgent-Operator/bfg operator autostart status` on the node. With `enabled`, the Operator starts before anyone signs in after a reboot. That completes the connection test. Only for the optional port report, run `~/ZeroAgent-Operator/bfg operator stop`, then `~/ZeroAgent-Operator/bfg operator run --allow-listeners` and skip to step 5. [SSH instructions](../../README.md#install-the-operator).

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

4. After registration remove both copies of the invitation. As the same user, check connectivity once, then allow reporting of listening TCP ports. Press Ctrl+C to stop the worker.

```bash
"$HOME/.local/bin/bfg" operator run --once
"$HOME/.local/bin/bfg" operator run --allow-listeners
```

5. Refresh **Nodes**, open **Tasks** for the node and confirm a one-time port check. Refresh after 15–30 seconds. The list describes listeners inside the guest OS. In a current build, try “Show available actions on node debian-vm” in a new chat message from any folder. Check the name before approving. Groups and schedules in chat require a trusted project with access to the node. Version 0.0.1 supports port checks on Debian. For [groups, local Bash recipes and security updates](../../README.md#group-tasks-and-local-commands), build the current source for both the controller and worker.

A running Operator reconnects when the controller returns at the same address. For a manual installation of a current build, run `bfg operator autostart enable` once on the node. With version 0.0.1, start `operator run` after each reboot. If registration was interrupted, try `operator run --once` before pairing again. To disconnect the node, stop its worker, revoke it on the controller and run `"$HOME/.local/bin/bfg" operator forget debian-vm` on Debian.
