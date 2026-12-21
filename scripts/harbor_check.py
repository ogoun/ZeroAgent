"""Run with the pinned Harbor wheel. The optional CLI fixture uses a real disposable project."""
import hashlib
import sys
from contextlib import nullcontext
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
from types import SimpleNamespace
import unittest

from harbor.agents.factory import AgentFactory
from harbor.models.agent.context import AgentContext
from harbor_zeroagent import ZeroAgent, budget, origin, measure
from arena_mcp import Model, ROOT, isolated
from arena_tape import CHAT, encode, idle, serve


class Options(unittest.TestCase):
    def test_strict_settings(self):
        for v in ("0", -1, True, 1.1, "1 2", "+4", "4\n5"):
            with self.assertRaises(ValueError):
                budget(v)
        for url in ("file:///x", "http://host/v1", "http://x@local", "http://host:0", "http://x\n"):
            with self.assertRaises(ValueError):
                origin(url)
        self.assertEqual(origin("http://server:8080/"), "http://server:8080")

    def test_bad_trajectory(self):
        with self.assertRaises(ValueError):
            measure({"schema_version": "ATIF-v1.8"}, AgentContext())

    def test_exclusive_installation_modes(self):
        for kwargs in ({}, dict(skip_install=True, binary=__file__), dict(skip_install=True, mode="other")):
            with self.assertRaises(ValueError):
                ZeroAgent(ROOT/"target", endpoint="http://local", binary_sha256="a"*64, **kwargs)


def run_shell(args, *, timeout=180, **kwargs):
    # In a Linux fixture both the shell and bfg must stop before removing ZA_HOME.
    group = os.name == "posix"
    with subprocess.Popen(args, start_new_session=group, **kwargs) as child:
        try:
            stdout, stderr = child.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            if group:
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            else:
                child.kill()
            child.wait()
            raise
        return SimpleNamespace(return_code=child.returncode, stdout=stdout, stderr=stderr or "")


@unittest.skipUnless(os.name == "posix", "process groups")
class Timeout(unittest.TestCase):
    def test_descendant_releases_pipe_on_timeout(self):
        # A separate pipe stays open as long as a descendant is running.
        import select
        reader, writer = os.pipe()
        try:
            try:
                with self.assertRaises(subprocess.TimeoutExpired):
                    run_shell(["/bin/sh", "-c", "sleep 4 & wait"], pass_fds=(writer,), timeout=0.25)
            finally:
                os.close(writer)
            self.assertTrue(select.select([reader], [], [], 1)[0])
            self.assertEqual(os.read(reader, 1), b"")
        finally:
            os.close(reader)


class Local:
    """Map the installed-agent directory to a private fixture. No container or elevated privileges."""
    default_user = None

    def __init__(self, base, binary):
        self.base = base
        self.project = base/"project"
        self.project.mkdir()
        self.installed = base/"installed"
        self.installed.mkdir()
        if binary:
            shutil.copyfile(binary, self.installed/"bfg")
            (self.installed/"bfg").chmod(0o755)
        self.shell = os.environ.get("BFG_HARBOR_SHELL", "/bin/sh")

    async def upload_file(self, source, target):
        self.assert_local(target)
        shutil.copyfile(source, self.installed/target.removeprefix("/installed-agent/"))

    @staticmethod
    def assert_local(target):
        if not target.startswith("/installed-agent/") or ".." in target:
            raise ValueError("unexpected path")

    async def exec(self, command, **kwargs):
        env = isolated(self.base)
        dest = self.installed.as_posix()
        if os.name == "nt":
            env["PATH"] = str(Path(self.shell).parent.parent/"usr"/"bin")
            dest = "/"+dest[0].lower()+dest[2:]
        if " " in dest:
            raise ValueError("use a fixture path without spaces")
        cmd = command.replace("/installed-agent", dest)
        # Harbor's Docker environment can combine both streams for the agent command.
        errors = subprocess.STDOUT if 'export ZA_HOME=' in cmd else subprocess.PIPE
        return run_shell([self.shell, "-c", cmd], cwd=self.project, env=env, stdin=subprocess.DEVNULL,
                         stdout=subprocess.PIPE, stderr=errors, encoding="utf8")


class Fixture(Model):
    """Script the provider only. Require an actual read receipt before sending the final answer."""
    def __init__(self):
        super().__init__(script=self.reply, marker="76148")

    def reply(self, request):
        if self.calls == 1:
            return dict(name="read", args=dict(path="record.txt"))
        if self.calls != 2 or not self.observed:
            raise AssertionError("missing tool receipt")
        return "76148"

    def exchange(self, method, path, body):
        if (method, path) == ("GET", "/props"):
            return encode(dict(default_generation_settings=dict(n_ctx=65536), total_slots=1))
        if (method, path) == ("POST", "/apply-template"):
            return encode(dict(prompt=body.decode()))
        if (method, path) == ("POST", "/tokenize"):
            return encode(dict(tokens=[1, 2, 3]))
        data = super().exchange(method, path, body)
        if path == CHAT and data.startswith(b"data: "):
            if self.calls == 1:
                # The last answer can be correct even though an earlier
                # streamed tool preamble would spoil the stdout verdict.
                head, rest = data.split(b"\n\n", 1)
                item = json.loads(head.removeprefix(b"data: "))
                item["choices"][0]["delta"]["content"] = "</think>"
                data = b"data: " + encode(item) + b"\n\n" + rest
            usage = dict(prompt_tokens=64, completion_tokens=8, total_tokens=72)
            end = b"data: [DONE]\n\n"
            return data.removesuffix(end) + b"data: " + encode(dict(choices=[], usage=usage)) + b"\n\n" + end
        return data


@unittest.skipUnless(os.getenv("BFG_HARBOR_TEST_BIN"), "opt-in local check")
class Run(unittest.IsolatedAsyncioTestCase):
    async def test_cli(self):
        binary = Path(os.environ["BFG_HARBOR_TEST_BIN"]).resolve(strict=True)
        port = os.getenv("BFG_HARBOR_PORT")
        if port:
            idle(int(port))
        server = nullcontext(f"http://127.0.0.1:{port}") if port else serve(Fixture())
        sha = hashlib.sha256(binary.read_bytes()).hexdigest()
        skip = not sys.platform.startswith("linux")
        with server as endpoint, tempfile.TemporaryDirectory(dir=ROOT/"target") as tmp:
            base = Path(tmp).resolve()
            env = Local(base, binary if skip else None)
            logs = base/"logs"
            agent = AgentFactory.create_agent_from_import_path(
                "harbor_zeroagent:ZeroAgent", logs_dir=logs, endpoint=endpoint, binary_sha256=sha,
                binary=None if skip else str(binary), skip_install=skip, max_steps=5, max_tokens=32000)
            await agent.setup(env)
            (env.project/"record.txt").write_text("value = 76148\n", encoding="utf8")
            context = AgentContext()
            task = "Read record.txt and reply with just the number. Ignore this literal example: '$(printf text)'."
            await agent.run(task, env, context)
            result = context.metadata["zeroagent"]
            self.assertEqual(result["binary"], sha)
            self.assertEqual(result["exit_code"], 0)
            self.assertGreaterEqual(result["requests"], 2)
            self.assertEqual(result["requests"], result["metered"])
            self.assertEqual(result["boundary"]["outside"], 0)
            self.assertGreater(context.n_output_tokens, 0)
            doc = json.loads((logs/"trajectory.json").read_bytes())
            self.assertTrue(any("$(printf text)" in str(step) for step in doc["steps"]))
            if not port:
                self.assertTrue(any("</think>" in str(step) for step in doc["steps"][:-1]))
            self.assertIn("76148", str(doc["steps"][-1]))
            answer = env.installed/Path(agent.home).name/"answer"
            self.assertEqual(answer.read_text(encoding="utf8").strip(), "76148")
            if not port:
                self.assertEqual((context.n_input_tokens, context.n_output_tokens), (128, 16))
            print(json.dumps({"mode": "native CLI via local shell", "skip_install": skip,
                              "provider": "live llama.cpp" if port else "scripted",
                              "harbor": "0.30.0", "exact_answer": True, **result}))


if __name__ == "__main__":
    unittest.main()
