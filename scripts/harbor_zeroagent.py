"""Harbor 0.30.0 installed agent for isolated Linux tasks and an existing llama.cpp."""
import hashlib
import json
from pathlib import Path
import re
from shlex import quote
import tempfile
from urllib.parse import urlsplit
import uuid

from harbor.agents.installed.base import BaseInstalledAgent
from harbor.models.trajectories import Trajectory

from arena_metrics import report, unique
from arena_tape import digest

BIN = "/installed-agent/bfg"


def origin(url):
    if not isinstance(url, str) or not re.fullmatch(r"https?://[A-Za-z0-9.\[\]:-]+/?", url):
        raise ValueError("specify only the container-visible HTTP(S) origin of llama.cpp")
    parts = urlsplit(url)
    if not parts.hostname or parts.port == 0:
        raise ValueError("invalid server origin")
    return url.rstrip("/")


def budget(value):
    if not re.fullmatch("[1-9][0-9]{0,8}", str(value)):
        raise ValueError("expected a positive integer budget")
    return int(value)


def measure(doc, context):
    Trajectory.model_validate(doc)
    result = report([doc])
    tokens = result["tokens"]
    if result["requests"] != result["metered"] or result["pending_tool_receipts"]:
        raise ValueError("incomplete ZeroAgent trajectory")
    context.n_input_tokens = tokens["input"]
    context.n_output_tokens = tokens["output"]
    context.n_cache_tokens = tokens["cached"]
    context.metadata = {**(context.metadata or {}), "zeroagent": result, "zeroagent_atif": digest(doc)}


class ZeroAgent(BaseInstalledAgent):
    @staticmethod
    def name():
        return "zeroagent"

    def __init__(self, logs_dir, *, endpoint, binary_sha256, binary=None, mode="read-only",
                 max_steps=32, max_tokens=65536, **kwargs):
        super().__init__(logs_dir=logs_dir, **kwargs)
        self.endpoint = origin(endpoint)
        if mode not in ("read-only", "auto"):
            raise ValueError("choose read-only or explicitly opt into auto for an isolated project")
        if not re.fullmatch("[a-f0-9]{64}", binary_sha256):
            raise ValueError("supply the expected lowercase SHA-256 of bfg")
        if bool(binary) == self._skip_install:
            raise ValueError("choose either a local binary or skip_install=true")
        self.binary = Path(binary).resolve(strict=True) if binary else None
        self.sha = binary_sha256
        self.mode = mode
        self.steps, self.tokens = budget(max_steps), budget(max_tokens)
        self.home = "/installed-agent/trial-" + uuid.uuid4().hex

    def get_version_command(self):
        return BIN + " --version"

    async def install(self, environment):
        with self.binary.open("rb") as stream:
            if stream.read(4) != b"\x7fELF":
                raise ValueError("use a Linux bfg executable")
            stream.seek(0)
            if hashlib.file_digest(stream, "sha256").hexdigest() != self.sha:
                raise ValueError("host binary mismatch")
        await environment.upload_file(self.binary, BIN)
        await self.exec_as_root(environment, "chmod 755 " + BIN)

    async def configure(self, environment):
        await self.exec_as_root(environment, f"printf '%s\\n' '{self.sha}  {BIN}' | sha256sum -c -")
        user = environment.default_user
        chown = f" && chown {quote(str(user))} {self.home}" if user is not None else ""
        await self.exec_as_root(environment, f"umask 077 && mkdir {self.home}" + chown)
        config = ('[models]\ndefault="local"\n[[models.endpoints]]\nid="local"\n'
                  f'backend="llama_cpp"\nmax_parallel=1\nbase_url="{self.endpoint}"\n')
        await self._put(environment, "config.toml", config)

    async def _put(self, environment, name, text):
        with tempfile.TemporaryDirectory(dir=self.logs_dir) as tmp:
            src = Path(tmp)/name
            src.write_bytes(text.encode())
            await self._upload_agent_owned_file(environment, src, f"{self.home}/{name}")

    def command(self):
        # The task stays in a file until the shell passes one quoted positional argument.
        return f"""set -eu
umask 077
export ZA_HOME={self.home}
{BIN} trust --project . >"$ZA_HOME/trust.log" 2>&1
task="$(cat "$ZA_HOME/instruction" && printf .)"
rc=0
# Older comparison binaries only have streaming output. Do not pipe their
# answer through a filter or discard earlier text after seeing the grade.
set --
case "$({BIN} run --help)" in *--final-only*) set -- --final-only ;; esac
{BIN} run "$@" --project . --mode {self.mode} --tier standard --max-steps {self.steps} --max-tokens {self.tokens} -- "${{task%.}}" >"$ZA_HOME/answer" 2>"$ZA_HOME/status" || rc=$?
read -r tag id rest <"$ZA_HOME/status"
[ "$tag" = run ] && [ -z "$rest" ] || exit 70
case "$id" in ''|*[!0-9a-f-]*) exit 70 ;; esac
printf '%s %s\\n' "$rc" "$id"
{BIN} journal export --project . --run "$id" --format atif 2>"$ZA_HOME/export.log"
"""

    async def run(self, instruction, environment, context):
        text = self.render_instruction(instruction)
        if "\0" in text or not text.strip() or len(text.encode()) > 120000:
            raise ValueError("expected a nonempty prompt of at most 120000 UTF-8 bytes")
        await self._put(environment, "instruction", text)
        result = await self.exec_as_agent(environment, self.command())
        header, _, payload = result.stdout.partition("\n")
        # Docker exec can merge stderr and stdout. Never guess where a trajectory starts.
        match = re.fullmatch(r"(0|[1-9][0-9]{0,2}) ([0-9a-f-]{36})", header.rstrip("\r"))
        if not match or int(match[1]) > 255:
            raise ValueError("invalid ZeroAgent trajectory header")
        code, run = match.groups()
        doc = json.loads(payload, object_pairs_hook=unique)
        if str(uuid.UUID(run)) != run or doc["trajectory_id"] != run:
            raise ValueError("unexpected run ID")
        measure(doc, context)
        context.metadata["zeroagent"].update(exit_code=int(code), binary=self.sha)
        with (self.logs_dir/"trajectory.json").open("x", encoding="utf8") as f:
            json.dump(doc, f, ensure_ascii=False, allow_nan=False)
        if code != "0":
            raise RuntimeError(f"bfg stopped with exit code {code}. Inspect the ATIF trajectory.")
