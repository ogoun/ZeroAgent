"""Exercise the SSH payloads using real file operations and simulated service managers."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
INSTALL = ROOT / "crates/za-operator/src/install"
WINDOWS = sys.platform == "win32"

WIN_STUB = r"""
function Get-ScheduledTask($TaskPath,$TaskName) { @{Actions=@(@{Execute=$exe;WorkingDirectory=$folder;Arguments='relay serve-ui --config relay.json'});State=$env:RESULT} }
function Stop-ScheduledTask($InputObject) {}
function Start-ScheduledTask($InputObject) { Add-Content -LiteralPath 'starts' -Value 'started' }
function Start-Sleep($Seconds) {}
"""
LINUX_STUB = r"""
HOME=$PWD
id() { echo 1001; }
sleep() { :; }
systemctl() {
  case "$2" in
    show) echo "$HOME/.config/systemd/user/zeroagent-relay.service";;
    restart) echo started >> "$HOME/starts";;
    is-active) test "$RESULT" = Running;;
    *) exit 99;;
  esac
}
"""


class RelayUpdate(unittest.TestCase):
    def run_update(self, home, state):
        folder = home / "ZeroAgent-Relay"
        folder.mkdir()
        (folder / "relay.json").write_bytes(b"{}")
        if WINDOWS:
            program = "bfg.exe"
            candidate = folder / "bfg.next.exe"
            shutil.copyfile(sys.executable, candidate)
            source = (INSTALL / "relay-update.ps1").read_text(encoding="utf-8")
            script = WIN_STUB + source.replace("$HOME", "$PWD") + "\nexit 1\n"
            shell = ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", "-"]
        else:
            program = "bfg"
            candidate = folder / "bfg.next"
            candidate.write_bytes(b"#!/bin/sh\nexit 0\n")
            candidate.chmod(0o700)
            unit = home / ".config/systemd/user/zeroagent-relay.service"
            unit.parent.mkdir(parents=True)
            unit.write_text(f"ExecStart={folder}/bfg relay serve-ui --config {folder}/relay.json\n")
            script = LINUX_STUB + (INSTALL / "relay-update.sh").read_text(encoding="utf-8")
            shell = ["sh", "-s"]
        payload = candidate.read_bytes()
        installed = folder / program
        installed.write_bytes(b"prior")
        if state == "Missing":
            candidate.unlink()
        env = dict(os.environ, RESULT=state)
        if WINDOWS:
            env.update(PYTHONHOME=sys.base_prefix, PATH=f"{sys.base_prefix};{env['PATH']}")
        result = subprocess.run(shell, input=script.encode(), cwd=home, env=env, timeout=30)
        self.assertEqual(result.returncode == 0, state == "Running")
        self.assertEqual(installed.read_bytes(), payload if state == "Running" else b"prior")
        self.assertEqual((folder / "relay.json").read_bytes(), b"{}")
        self.assertFalse(list(folder.glob("bfg.previous*")))
        starts = home / "starts"
        count = len(starts.read_bytes().splitlines()) if starts.exists() else 0
        self.assertEqual(count, {"Missing": 0, "Running": 1, "Stopped": 2}[state])

    def test_service_update(self):
        scratch = ROOT / ".tmp"
        scratch.mkdir(exist_ok=True)
        for state in ("Running", "Stopped", "Missing"):
            with self.subTest(state=state), tempfile.TemporaryDirectory(dir=scratch) as home:
                self.run_update(Path(home), state)


if __name__ == "__main__":
    unittest.main()
