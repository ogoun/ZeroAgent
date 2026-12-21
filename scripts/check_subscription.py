"""Check bfg and the installed ZAM forwarder against a refusing loopback HTTP proxy."""
import argparse
import json
import os
from pathlib import Path
import secrets
import socketserver
import subprocess
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[1]


def require(test, message):
    if not test:
        raise AssertionError(message)


def check_windows_job(bfg, root, profile, environment, connected):
    """Keep CONNECT pending, terminate this test's bfg, wait for the private ZAM process."""
    import ctypes
    from ctypes import wintypes

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    kernel.OpenProcess.restype = wintypes.HANDLE
    kernel.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    kernel.WaitForSingleObject.restype = wintypes.DWORD
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    with subprocess.Popen([bfg, "models", "probe", "astra"], cwd=root, env=environment,
                          stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL) as proc:
        handle = None
        try:
            require(connected.wait(15), "missing proxy connection")
            run, = profile.glob("zam-*/.zeroaimemory/proxy/run.json")
            pid = json.loads(run.read_text(encoding="utf8"))["serve_pid"]
            handle = kernel.OpenProcess(0x00100000, False, pid)  # SYNCHRONIZE only
            require(handle and kernel.WaitForSingleObject(handle, 0) == 258, "ZAM not running")
            require(proc.poll() is None, "bfg exited before the crash check")
            proc.kill()
            proc.wait(timeout=5)
            require(kernel.WaitForSingleObject(handle, 5000) == 0, "orphan ZAM process")
        finally:
            if handle:
                kernel.CloseHandle(handle)
            if proc.poll() is None:
                proc.kill()


def verify(bfg):
    access = ".".join(secrets.token_hex(16) for _ in range(3))
    account = secrets.token_hex(12)
    requests = []
    hold = threading.Event()
    connected = threading.Event()
    release = threading.Event()

    class Deny(socketserver.StreamRequestHandler):
        def handle(self):
            self.connection.settimeout(4)
            first = self.rfile.readline(4096)
            requests.append(first.split()[:2])
            if hold.is_set():
                connected.set()
                release.wait(25)
                return
            self.wfile.write(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")

    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target, prefix="proxy-check-") as work:
        root = Path(work)
        codex = root / ".codex"
        codex.mkdir()
        za = root / "agent"
        profile = za / "chatgpt"
        profile.mkdir(parents=True)
        config = ('[models]\n[[models.endpoints]]\nid="astra"\n'
                  'backend="codex_subscription"\nmodel="gpt-6.3-astra"\n')
        (za / "config.toml").write_text(config, encoding="utf8")
        auth = json.dumps(dict(auth_mode="chatgpt", tokens=dict(access_token=access, account_id=account)))
        (profile / "auth.json").write_text(auth, encoding="utf8")
        environment = {k: v for k, v in os.environ.items()
                       if not k.upper().startswith(("ZA_", "ZAM_", "CODEX_", "OPENAI_"))}
        environment.update(USERPROFILE=work, HOME=work, TEMP=work, TMP=work, ZA_HOME=str(za),
                           HTTPS_PROXY="http://127.0.0.1:1", NO_PROXY="*")

        def attempt():
            result = subprocess.run([bfg, "models", "probe", "astra"], cwd=root, env=environment,
                                    stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
            require(result.returncode == 1, "expected refusal")
            require(not list(profile.glob("zam-*")), "orphan proxy directory")
            for secret in (access, account):
                require(secret.encode() not in result.stdout + result.stderr, "credential in output")
            return result.stdout + result.stderr

        require(b"HTTPS_PROXY" in attempt(), "missing profile accepted")
        network = codex / ".env"
        network.write_text("HTTPS_PROXY=http://127.0.0.1:1\nNO_PROXY=*\n", encoding="utf8")
        require(b"HTTPS_PROXY" in attempt(), "bypass accepted")
        with socketserver.ThreadingTCPServer(("127.0.0.1", 0), Deny) as sink:
            network.write_text(f"HTTPS_PROXY=http://127.0.0.1:{sink.server_address[1]}\n"
                               "NO_PROXY=localhost,127.0.0.1\n", encoding="utf8")
            thread = threading.Thread(target=sink.serve_forever)
            thread.start()
            try:
                attempt()
                refused = len(requests)
                if os.name == "nt":
                    hold.set()
                    check_windows_job(bfg, root, profile, environment, connected)
            finally:
                release.set()
                sink.shutdown()
                thread.join()
        require(refused and all(r == [b"CONNECT", b"chatgpt.com:443"] for r in requests),
                "the private forwarder did not use the proxy selected by the Codex file")
        require((profile / "auth.json").read_text(encoding="utf8") == auth, "profile modified")
        return {"missing_rejected": True, "bypass_rejected": True,
                "refused_connects": refused, "cleaned_up": True,
                "windows_job_stopped": True if os.name == "nt" else None}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bfg", type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(verify(args.bfg.resolve(strict=True))))
