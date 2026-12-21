# ADR 0005. Crates `za-jail`, `za-tools`, `za-secrets`: process runs, tools, secrets

[Documentation](../../README.md) · **English** · [Русский](../../adr/0005-tools-jail-secrets-crates.md)

- Status: accepted (R1-C1, 2026-11-10). Sources: plan decisions D73, D84, D90, `docs/plans/2026-11-10-r1c1-tools.md`. The "dependencies" ruling and customer decision (v) in `.superpowers/sdd/2026-11-10-r1c1-tools/progress.md`.
- Requirements: part 01 of the specification, the crate table and stack. SEC-006 (processes only through `Runner`), OPS-013 (daemon death terminates descendants), SEC-011, NFR-04, ARC-021. SEC-040, SEC-041, SEC-044 (secrets). The `unsafe_code = "forbid"` workspace restriction.

## Context

R1-C1 gives the agent native tools (`read`, `search`, `glob`, `edit`, `multi_edit`, `bash`, `request_grant`) and checkpoints on `git`. Every child process — the `bash` command, the `git` checkpoint, the `nvidia-smi` resource monitor — must:

- die together with the whole tree on timeout, on cancellation (future throw), and on agent death.
- not keep the call alive after the main process exits when a background descendant holds the output channels.
- not receive secrets (`ZA_SECRET_*`) and not write to system temporary directories.
- return limited output, and treat a non-zero exit code as data rather than an error.

There is no OS isolation (customer decision N-15), but an extension point for it (SEC-100) is needed immediately. The crate table in part 01 names `za-tools → za-jail` and `za-jail` without dependencies. It contains no secrets and no PTY. `process-wrap` is named only as a fallback PTY option.

## Decision

**`za-jail`** is the `Runner { run(CommandSpec) -> BoxFuture<Result<Output, RunnerError>> }` trait and the only implementation, `DirectRunner`, without isolation (D84):

- Process tree — `process-wrap =10.0.1`, `process_wrap::tokio::CommandWrap`. On Windows, `JobObject` + `KillOnDrop` (sets `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: closing the Job together with the agent kills the tree) and `CreationFlags(CREATE_NO_WINDOW)`. On Unix, `ProcessGroup::leader()` + `KillOnDrop` and a dedicated group guardian that sends `killpg(SIGKILL)` on a future throw (`ProcessGroupChild` has no `Drop`, and tokio's `kill_on_drop` kills only the leader).
- The main process exit is awaited separately from the Job or group (`wait()` waits for all of them, while a background descendant holds the channels). After it, output EOF is awaited no longer than `KILL_GRACE` = 2 s, then the tree is killed and `background_killed` is set. On timeout the tree is killed immediately, and the remainder is drained no longer than `KILL_GRACE`. At the end of the call the tree is always killed: descendants that closed their output do not survive the call.
- stdout and stderr are read simultaneously in chunks, each up to `CAPTURE_LIMIT` = 16 MiB. The remainder is drained and discarded (`*_truncated`). Decoding: UTF-8. UTF-16 by BOM and UTF-16LE ASCII without BOM (`cmd /u`). On Windows, CP866 if `chcp` of the child process console reports it, otherwise `from_utf8_lossy`. Then `\r\n` → `\n`.
- Environment — the allowed set `child_env`: without `ZA_SECRET*` (case-insensitive on all OSes), `ZA_HOME`, `LLAMA_URL` (may contain credentials), `ZA_JAIL_CALL` of the parent, and `remove_env`, with `GIT_TERMINAL_PROMPT=0` and `GCM_INTERACTIVE=never`. `EnvMode::Clear` — only `PATH`, `SystemRoot`, `WINDIR`, and `env_set`. `TMP`, `TEMP`, `TMPDIR` — on `tmp_dir`. stdin — null.
- Leaving the group on Linux (task 5 review, I2): the agent is a subreaper (`nix::sys::prctl::set_child_subreaper`), and tree processes inherit `ZA_JAIL_CALL=<call-marker>`. Destroying the tree kills the group, the leader's descendants by `ppid` (from `/proc`), and processes adopted by the agent with the marker together with their descendants, in several passes. The agent reaps zombies, but only killed targets of its own call: by number and matching `starttime`, for zombies whose parent is the agent. Children of the process spawned outside `Runner` are left untouched (round 3: interception produced ECHILD at `Command::output`). Tree orphans that exit on their own before the tree is destroyed remain zombies of the agent until it exits. Leaders that tokio awaits are left untouched — spawning and registration run under a single lock.
- The group registry on Linux (task 5 review, C1, I1) lives outside the project: `ZA_HOME/projects/<project_id>/procs`. The agent creates the directory via `za_core::paths::home_dir`. The `{v, run, pgid, leader_pid, leader_starttime, boot_id, marker}` entry is removed at the end of the call and on a future throw. `DirectRunner::reap_leftovers(dir)` reads only regular files of its own format (no following symlinks, `O_NOFOLLOW`) and does not touch others. A signal is sent only when `boot_id` matches. If the leader is alive and its `starttime` matches exactly, the signal goes to the group, the leader's descendants, and processes with the marker. If the leader is dead — only processes with the entry marker and their descendants: the group number may have been reassigned to another group (repeat review, N1). The same applies in `kill_tree` after tokio has reaped the leader. The registry directory and entry must belong to the current user, and the directory must be closed to write access for group and others, otherwise refusal (N4). The write is atomic: a temporary file (`O_EXCL | O_NOFOLLOW`, 0600) and `rename` (N5). On other OSes — 0.
- A non-zero exit code is `Exit::Code`, a timeout is `Exit::Timeout`. `RunnerError` is only for a launch or I/O failure.

**`za-tools`** — native tools and checkpoints on top of `za-protocol`, `za-core`, `za-jail` (tasks 6–9).

**`za-secrets`** — `SecretStore`, `EnvStore` traits, scanner. No `za-*` or external crates (task 10). Customer decision (v): secrets are stored in the ZeroAIMemory memory Vault. The `VaultStore` backend will appear with the memory client under CR-21. The ZeroAIMemory Vault contract does not change. Until then, only `EnvStore` (`ZA_SECRET_*`) works. The OS store (`keyring`, `zbus`, Secret Service) is not used.

**Directions** (`cargo xtask policy` checks, tests in `xtask/src/policy.rs`):

- `za-jail` does not depend on workspace crates in any form.
- `za-res` — from `za-protocol` and `za-jail` (`nvidia-smi` through `DirectRunner` with `EnvMode::Clear` and its own allowlist).
- `za-tools` — from `za-protocol`, `za-core`, `za-jail` (normal dependencies).
- `za-secrets` — without normal dependencies.
- `za-agent` — may depend on `za-secrets`, but not on `za-tools` or `za-jail` in any form. `za-core` — not on any of the three.
- `xtask` may depend on `za-tools` (prompt budget cases, D93).
- `std::process::Command`, `tokio::process::Command`, `Command::new` in `crates/*/src` — only in `crates/za-jail/` (exception list with reasons — `PROCESS_ALLOWED`). Tests in `tests/` are not checked.
- `Cargo.lock` contains no `openssl-sys`, `native-tls`, `libdbus-sys`.

**Dependencies** (versions from the local cargo registry, MIT or Apache-2.0 licenses):

| Crate | Version | Where | Purpose |
|---|---|---|---|
| `process-wrap` | `=10.0.1`, without default features. `tokio1`, `job-object`, `process-group`, `kill-on-drop`, `creation-flags` | `za-jail` | Process tree without `unsafe` in our code |
| `nix` | `=0.31.3`, `signal`, `process`, `fs` | `za-jail`, Unix only | `killpg`, `kill`, `waitpid`, `PR_SET_CHILD_SUBREAPER`, `O_NOFOLLOW` without `unsafe` |
| `windows` | `=0.62.2`, `Win32_System_Threading` | `za-jail`, Windows only | `CREATE_NO_WINDOW` flag type for `CreationFlags`. The crate is already in the tree |
| `sysinfo` | workspace | dev `za-jail` | Check that tree processes are dead |

`Cargo.lock` growth from `za-jail`: 7 external packages — `process-wrap`, `nix`, `futures`, `futures-executor`, `futures-io`, `futures-macro`, `futures-sink`. The remaining dependencies (`windows`, `indexmap`, `tokio`, `libc`, `bitflags`, `cfg-if`) were already in the tree.

## Deviations from part 01

- **`process-wrap` is the primary process tree mechanism**, not a fallback for PTY. PTY (`portable-pty`) is not needed in R1-C1. `bash` runs without a terminal. Major version is 10 (part 01 does not name a version. ZeroAIMemory uses the same `=10.0.1`).
- **A fifth `creation-flags` function** beyond the four in D73. Without it, `JobObject` overwrites process creation flags, and `nvidia-smi` would lose the previous `CREATE_NO_WINDOW` (console window for a daemon without a console). The flag type requires a direct `windows` (already in the tree).
- **`za-tools` depends on `za-core` and `za-protocol` as well**: the tool contract, paths, and command lexer live in `za-core` (D99) and are not duplicated.
- **`za-secrets`** is a new crate that is not in the table. The OS store from the plan was removed by the customer's decision (v).
- **`nix` instead of `libc`** in `za-jail`: `killpg` and `kill` in `libc` are `unsafe`, and `nix` already arrives through `process-wrap`. In `za-core`, `libc` remains for a single `O_NOFOLLOW` constant (D98, task 2).

## Alternatives

- **A dedicated Job Object and group via WinAPI and `libc`.** Requires `unsafe`, which is forbidden in the workspace.
- **`tokio::process` with `kill_on_drop` but without a tree.** Kills only the main process: grandchildren (`npm run dev`, `sleep &`) survive the timeout and the agent (OPS-013).
- **A `wait()` Job or group as an end-of-life signal.** It hangs while a background descendant is alive and holds the channels, hence the separate wait for the main process and `KILL_GRACE`.
- **An OS store (`keyring`) for secrets.** Rejected by the customer: secrets go into the memory Vault.

## Consequences

- The user's provider keys (`*_API_KEY`, `*_TOKEN`) in `EnvMode::Inherit` are passed to child processes: this is the user's environment, while the agent's own keys live only in `ZA_SECRET_*` (D84, SEC-041).
- Any new process run in the product goes through `za_jail::Runner`. The `xtask policy` rule catches bypasses. The SEC-100 isolation will arrive as a new `Runner` implementation without changing consumers.
- Residual risks of OPS-013:
  - On Linux, a process that cleared its environment (the marker) and left the group while its parent is still alive.
  - On other Unix systems (macOS, BSD), only `killpg` applies. Any departure from the group is `setpgid` (including GNU `timeout` without `--foreground`, and shells with job control), and `setsid` moves the process away from tree destruction. Nothing cleans up leftovers after the agent dies there.
  - On Linux, after the leader is reaped and when the leader is dead in `reap_leftovers`, group members without a marker (those that cleared the environment) are not killed. This is the cost of protection against a foreign group with the same number (N1).
  - On Linux, the marker cannot be read for processes with a closed `/proc/<pid>/environ` (`PR_SET_DUMPABLE 0`: `ssh-agent`, `gpg-agent`, and after setuid) or for those that overwrote the `setproctitle` environment (nginx, postgres). Such a process, which left the group and was adopted by the agent, survives the call (second review, N3). Leftovers that left the group are now found after the agent dies by the marker and when the group is empty (N2), except in those same cases.
  - Between the `/proc` snapshot and `kill`, the number of a process that is not a child of the agent can theoretically change. A full pid cycle is required. `pidfd_send_signal` closes this completely (N7).
  - Decoding CP866 and UTF-16 can lengthen the text beyond `capture_limit`. The tail is truncated without the `*_truncated` flag (the flag reflects only the captured bytes). `chcp.com` is launched by name through `PATH`, not by the absolute `%SystemRoot%\System32` path (N6).
  - On Unix, `killpg` at the end of a call to a group that is already empty by number can theoretically hit a new group with the same number (the number is freed only together with all of its processes, and the window is microseconds). On Windows, a process spawned via WMI outside the Job is not killed (research 09).
- The agent's closed directories in `ZA_HOME` (the `procs` group registry, the `edits` edit markers, task 8 review): `za_core::paths::private_home_dir` creates new components with 0700 permissions and removes group and other permissions from its existing last directory. The check is `za_jail::check_registry`. Accepted risks: the window between the path check and the permission change (`set_permissions` works by path, not by an open descriptor), and the permissions of parent directories (`ZA_HOME`, `projects/<id>`) are not narrowed or checked, since a substitution requires write access to the parent.
- If a process outside the Job or group holds the output channels, the tokio runtime on Windows waits for blocking read threads on shutdown. Therefore the tree is always killed, and the tests verify that no processes remain after the call.
