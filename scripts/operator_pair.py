"""Two separate bfg processes, loopback only. No real account or saved invitation."""

import argparse
import contextlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor


def check(binary: Path) -> None:
    root = Path(__file__).resolve().parents[1] / "target"
    root.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root, prefix="operator-") as work:
        shared = {k: v for k, v in os.environ.items() if not k.startswith("ZA_")}
        shared.update(TEMP=work, TMP=work, TMPDIR=work)
        prefix = [str(binary.resolve()), "operator"]
        secret = b""

        def env(role):
            return {**shared, "ZA_HOME": str(Path(work) / role)}

        def run(role, *args, data=b"", success=True):
            result = subprocess.run(
                [*prefix, *args], input=data, capture_output=True,
                timeout=30, cwd=work, env=env(role), check=False,
            )
            if (result.returncode == 0) != success:
                raise RuntimeError(f"Unexpected result for {role} {args[0]} ({result.returncode})")
            if secret and (secret in result.stdout or secret in result.stderr):
                raise RuntimeError("Credential leaked")
            return result.stdout

        @contextlib.contextmanager
        def server(bind="127.0.0.1:0"):
            with subprocess.Popen(
                [*prefix, "serve", "--listen", bind],
                cwd=work, env=env("hub"), stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            ) as child, ThreadPoolExecutor(1) as pool:
                try:
                    line = pool.submit(child.stdout.readline).result(timeout=15)
                    yield "127.0.0.1:" + str(int(line.split()[-1]))
                finally:
                    if child.poll() is None:
                        child.terminate()
                    child.wait(timeout=10)

        secret = run("hub", "invite", "lab").strip()
        assert secret.startswith(b"bfg1.")
        run("hub", "invite", "LAB", success=False)
        with server() as addr:
            run("worker", "join", "--agent", addr, data=secret)
            assert run("worker", "updates", "status").strip().endswith(b": enabled")
            run("worker", "updates", "disable")
            assert run("worker", "updates", "status").strip().endswith(b": disabled")
            run("worker", "updates", "enable")
            assert run("worker", "updates", "status").strip().endswith(b": enabled")
            run("other", "join", "--agent", addr, data=secret, success=False)
            run("worker", "join", "--agent", addr, data=secret, success=False)
            run("worker", "run", "--once")
            assert run("hub", "list").startswith(b"lab ")
        run("worker", "run", "--once", success=False)
        with server(addr) as again:
            assert again == addr
            run("worker", "run", "--once")
            assert run("hub", "list").startswith(b"lab ")
            run("hub", "revoke", "lab")
            run("worker", "run", "--once", success=False)
            assert not run("hub", "list").strip()
        run("worker", "forget", "wrong", success=False)
        run("worker", "forget", "lab")
        run("worker", "run", "--once", success=False)
        for file in Path(work).rglob("*.bin"):
            raw = file.read_bytes()
            assert secret not in raw
            if os.name == "nt":
                assert b'"key"' not in raw
            else:
                assert not file.stat().st_mode & 0o077
        print(json.dumps({"pair": True, "reconnect": True, "restart": True, "ticket_replay": False,
                          "revoked_access": False, "profile_removed": True}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    check(parser.parse_args().binary)
