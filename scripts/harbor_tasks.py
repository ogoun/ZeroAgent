"""Materialize the 50 synthetic read cases for the Harbor Docker runner."""
import argparse
from pathlib import Path
import re

from harbor_cases import fixtures


IMAGE = "debian@sha256:353279db7fe205451ab3aaf24621c31ce51c344b72fc8a1e9e8003dc03833747"
CONFIG = """schema_version = "1.4"
[agent]
timeout_sec = 240.0
[verifier]
timeout_sec = 30.0
[environment]
cpus = 1
memory_mb = 256
"""


def generate(root):
    root.mkdir(exist_ok=False, parents=True)
    for task, (name, content, prompt, answer) in fixtures().items():
        if (not all(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", s) for s in (name, task))
                or not re.fullmatch(r"[0-9]{5}", answer) or answer not in content):
            raise ValueError("unexpected fixture")
        path = root / task
        env, tests = path / "environment", path / "tests"
        env.mkdir(parents=True)
        tests.mkdir()
        (path / "task.toml").write_bytes(CONFIG.encode())
        (path / "instruction.md").write_bytes(prompt.encode())
        (env / name).write_bytes(content.encode())
        docker = f"FROM {IMAGE}\nWORKDIR /workspace\nCOPY {name} ./\n"
        (env / "Dockerfile").write_bytes(docker.encode())
        # Harbor copies tests into the fresh container only after the agent has finished.
        script = f"""#!/bin/bash
set -eu
set -- /installed-agent/trial-*/answer
test "$#" -eq 1
test -f "$1"
score=0
if [ "$(cat "$1")" = "{answer}" ]; then score=1; fi
echo "$score" > /logs/verifier/reward.txt
"""
        (tests / "test.sh").write_bytes(script.encode())
        (tests / "test.sh").chmod(0o755)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    generate(parser.parse_args().out)
