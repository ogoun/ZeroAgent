# Run the Operator on Debian 12 or 13 for x86-64

[Русский](../debian-operator.md) · [Guide](../../README.md)

The Operator is built into `bfg`. This check runs without a model, memory service, relay or root access on the VM. In a Windows build with the Linux binary included, open **Settings → Nodes → Install via SSH**. Enter the node IP, username and password or key. Verify the host key and confirm installation. A fresh installation as `root` creates a system-wide `zeroagent-operator.service` with root privileges, even on images without a `systemd --user` session. The installer sets up a user service with lingering for standard accounts. In both cases it verifies that the node checks in after SSH closes. Run `~/ZeroAgent-Operator/bfg operator autostart status` on the node. With `enabled`, the Operator starts before anyone signs in after a reboot. That completes the connection test. For a port check, skip to step 5. Current builds enable checks at startup. [SSH instructions](../../README.md#install-the-operator).

For manual registration with an invitation, follow all steps below.

1. On Debian download the [Linux x86-64 archive](https://github.com/ogoun/ZeroAgent/releases/download/v0.0.3/ZeroAgent-0.0.3-linux-x86_64.tar.gz). Verify its checksum and [the unpacked package signature](release.md) before running it. Run the following in the download directory. Confirm that the first command reports `x86_64`. Back up any existing `~/.local/bin/bfg` before replacing it.

```bash
uname -m
echo "34d1ab8adba21cecb4e13886f2a8d047a96d9540f0fe7c08faee84a43ea8d8d2  ZeroAgent-0.0.3-linux-x86_64.tar.gz" | sha256sum -c - &&
tar -xzf ZeroAgent-0.0.3-linux-x86_64.tar.gz &&
install -Dm755 ZeroAgent-0.0.3-linux-x86_64/bfg "$HOME/.local/bin/bfg" &&
"$HOME/.local/bin/bfg" --version
```

2. On the controller start `bfg ui`, open **Settings → Nodes** and check the listener address. Current builds start listening on `0.0.0.0:7744` automatically. If disabled, enable the listener on the desired interface. When joining, use the actual controller IP reachable from the VM and the selected port. Inside a VM, 127.0.0.1 points to the VM itself. Restrict inbound access to this port to the VM address. Debian needs outbound TCP. Keep the controller running.
3. Create an invitation for `debian-vm` and transfer `bfg.invite` securely outside the project. It expires in ten minutes and works once. In the invitation directory run the following and enter the controller IP and port. The secret comes from the file. Keep it out of chat.

```bash
read -r -p 'Agent IP:port > ' agent
"$HOME/.local/bin/bfg" operator join --agent "$agent" --autostart < bfg.invite
```

4. After registration, remove both copies of the invitation. Check startup at boot and automatic updates. Both commands should report `enabled`. If the node lacks systemd, omit `--autostart` when joining and start `bfg operator run` manually.

```bash
"$HOME/.local/bin/bfg" operator autostart status
"$HOME/.local/bin/bfg" operator updates status
```

An Operator update alone does not invalidate task permissions. If a node key, permissions, tags, group or available actions change, the agent rejects calls that depend on the previous settings. Open **Operator → Tasks** to check the results of commands already sent, then name the intended nodes in a new message. Verify the previous outcome before repeating an installation.

On controller versions up to 0.0.5, updating even one Operator can trigger the same warning across the project. Wait for the nodes to reconnect and check their versions, then follow the steps above. You do not need to register them again.

5. In **Nodes**, open **Tasks → Actions without a model**. Choose **Once** and click **Check ports**. Refresh after 15–30 seconds. The list describes listeners inside the guest OS. In a current build, try “Show available actions on node debian-vm” in a new chat message from any folder. Ask “Which nodes run the ssh service?” to check registered nodes without an approval prompt. Group changes and schedules in chat require a trusted project with access to those nodes. Check the operation and targets before approving. [Groups, local Bash recipes and security updates](../../README.md#group-tasks-and-local-commands).

The Operator reconnects when the controller returns at the same address. For an existing registration, use `bfg operator autostart enable` to start at boot. If registration was interrupted, try `operator run --once` before pairing again. To disconnect the node, stop its worker, revoke it on the controller and run `"$HOME/.local/bin/bfg" operator forget debian-vm` on Debian.
