# Verifying ZeroAgent on Linux from a Windows host

[Documentation](../README.md) · **English** · [Русский](../linux-guest.md)

For a regular Linux machine, `cargo test --locked -p za-store -p za-agent -p zero-agent -p zero-agent-relay` is sufficient. The approach described here is useful on Windows without a WSL distribution. It launches nine selected Linux programs in an isolated virtual machine. The journal and working directories are stored in the guest's RAM. They disappear after the machine is shut down.

## Build

In the repository root, open a separate PowerShell window. You need rustc from the project toolchain with the `x86_64-unknown-linux-musl` target, Python 3.12, and Zig 0.15.2. Specify the full path to your Zig. For a separate copy, it is enough to install the `ziglang==0.15.2` wheel into a virtual environment under `target`. All commands below use the same build directory. Its spelling matters, because Cargo writes paths into the test programs.

```powershell
$z = Join-Path $PWD 'target/linux-check-guest'
New-Item -ItemType Directory -Force -Path "$z/tmp" | Out-Null
$env:TEMP = "$z/tmp"
$env:TMP = $env:TEMP
$env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath("$z/cargo")
$env:CARGO_INCREMENTAL = "0"
$env:CARGO_PROFILE_DEV_DEBUG = "0"
$env:CARGO_PROFILE_TEST_DEBUG = "0"
$env:ZA_ZIG = (Get-Command zig.exe).Source
$env:ZIG_GLOBAL_CACHE_DIR = "$z/zigcache"
$env:ZIG_LOCAL_CACHE_DIR = "$z/ziglocal"
$env:CC_x86_64_unknown_linux_musl = "$z/zigcc.exe"
$env:AR_x86_64_unknown_linux_musl = "$z/zigar.exe"
$env:CFLAGS_x86_64_unknown_linux_musl = "-fno-sanitize=undefined"
$env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER = "$(rustc --print sysroot)/lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe"
rustc --edition 2024 scripts/zigcc.rs -o "$z/zigcc.exe"
Copy-Item -LiteralPath "$z/zigcc.exe" -Destination "$z/zigar.exe"
$target = "x86_64-unknown-linux-musl"
cargo build --target $target --locked -p zero-agent --bin bfg
cargo test --no-run --target $target --locked -p za-store -p za-agent -p zero-agent -p zero-agent-relay
```

The [wrapper](../../scripts/zigcc.rs) translates the target name for Zig. In this diagnostic build, the C libraries are compiled without UBSan, since the final link is performed by rust-lld. The sanitizers require a separate configuration.

## Run

Prepare [QEMU for Windows](https://qemu.weilnetz.de/w64/) and [Alpine virt x86_64](https://dl-cdn.alpinelinux.org/alpine/v3.22/releases/x86_64/). Compare the SHA-512 of the QEMU installer and the SHA-256 of the ISO against the checksum files on the vendors' sites. The [measurements](../research/2026-12-19-linux-guest.json) used qemu-w64-setup-20261218.exe and alpine-virt-3.22.8-x86_64.iso. The 7-Zip and bsdtar example extracts only the needed files into the verification directory. Place both archives in `$z` in advance.

```powershell
$seven = (Get-Command 7z.exe).Source
& $seven x "$z/qemu-w64-setup-20261218.exe" "-o$z/qemu" 'qemu-system-x86_64.exe' '*.dll' 'share/*.bin' 'share/*.rom'
& $seven x "$z/alpine-virt-3.22.8-x86_64.iso" "-o$z/alpine" 'boot/vmlinuz-virt' 'boot/initramfs-virt'
& $seven x "$z/alpine/boot/initramfs-virt" "-o$z/alpine"
bsdtar -xf "$z/alpine/initramfs-virt~" -C "$z/alpine" bin/busybox lib/ld-musl-x86_64.so.1
python -B -X utf8 scripts/linux_guest.py --qemu "$z/qemu/qemu-system-x86_64.exe" --alpine "$z/alpine" --target-dir "$env:CARGO_TARGET_DIR"
```

The [script](../../scripts/linux_guest.py) builds an initramfs with the executables and the reference data from the repository. There is no network adapter, no shared directories, and no host disks. For the relay test, loopback is available inside the guest. The name from `CARGO_BIN_EXE_bfg` contains Windows backslashes. In the guest, `exec /bin/bfg "$@"` is placed at this path so that the interface sees a regular application name.

Success requires the `GUEST_EXIT 0` string and the result of each program. For a quick repeat, you can specify `--suites crash r0_acceptance trace`. When there are several builds of the same program in the directory, the script refuses to pick a file at random. Specify the exact name from the `cargo test --no-run` output, for example `--suites journal --binary journal-f1d2eaada350a5e8`. Each ambiguous program needs its own `--binary`. Time under emulation cannot be used to estimate latencies on physical hardware. The check covers process termination, without emulating a disk power loss.

## Operator recovery

To check for lost acknowledgment when a report is delivered, run a separate program in the same environment.

```powershell
cargo test --target $target --locked -p zero-agent --test operator_guest --no-run
python -B -X utf8 scripts/linux_guest.py --qemu "$z/qemu/qemu-system-x86_64.exe" --alpine "$z/alpine" --target-dir "$env:CARGO_TARGET_DIR" --suites operator_guest
```

The controller accepts a report about listening TCP ports and closes the connection before sending the acknowledgment. The node's next process delivers the stored result. The test verifies the entire history, checks for denial when permission is absent, and checks revocation of the binding. For Windows, run `cargo test --locked -p zero-agent --test operator_guest` without specifying a target.

## Cutting off the response through the relay

For a separate test with TLS, also build the relay itself. The `relay_control` program launches two child processes, creates a temporary certificate, and uses a Vault mock. No user credentials are required.

```powershell
cargo build --target $target --locked -p zero-agent-relay
python -B -X utf8 scripts/linux_guest.py --qemu "$z/qemu/qemu-system-x86_64.exe" --alpine "$z/alpine" --target-dir "$env:CARGO_TARGET_DIR" --suites relay_control
```

For a native run, specify the absolute path to the local relay executable in `BFG_TEST_RELAY` and run `cargo test --locked -p zero-agent --test relay_control -- --ignored`.
