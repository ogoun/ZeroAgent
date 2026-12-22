# Run the Operator on Debian 12 or 13 for x86-64

[Русский](../debian-operator.md) · [Guide](../../README.md)

The Operator is built into `bfg`. This check runs without a model, memory service, relay or root access on the VM. Use an invitation for a Windows controller and Debian node. The SSH installer copies the controller's own executable and requires a matching OS and architecture.

1. On Debian download the [Linux x86-64 archive](https://github.com/ogoun/ZeroAgent/releases/download/v0.0.1/ZeroAgent-0.0.1-linux-x86_64.tar.gz). Verify its checksum and [the unpacked package signature](release.md) before running it. Run the following in the download directory. Confirm that the first command reports `x86_64`. Back up any existing `~/.local/bin/bfg` before replacing it.

```bash
uname -m
tar -xzf ZeroAgent-0.0.1-linux-x86_64.tar.gz
install -Dm755 ZeroAgent-0.0.1-linux-x86_64/bfg "$HOME/.local/bin/bfg"
"$HOME/.local/bin/bfg" --version
```

2. On the controller start `bfg ui`, open **Settings → Nodes** and enable the listener on an interface IP reachable from the VM, for example on port 7744. Use the controller IP. Inside a VM, 127.0.0.1 points to the VM itself. Restrict inbound access to this port to the VM address. Debian needs outbound TCP. Keep the controller running.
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

5. Refresh **Nodes**, open **Tasks** for the node and confirm a one-time port check. Refresh after 15–30 seconds. The list describes listeners inside the guest OS. Grant a trusted project access separately to use the node from chat. Version 0.0.1 supports port checks on Debian. For [groups, local Bash recipes and security updates](../../README.md#group-tasks-and-local-commands), build the current source for both the controller and worker.

After restarting the controller, enable the listener again at the same address. If registration was interrupted, try `operator run --once` before pairing again. To disconnect the node, stop its worker, revoke it on the controller and run `"$HOME/.local/bin/bfg" operator forget debian-vm` on Debian.
