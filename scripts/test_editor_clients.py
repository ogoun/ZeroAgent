"""Independent clients. Run with mcp==1.30.0 and agent-client-protocol==1.1.0."""
import asyncio
import importlib.util
from pathlib import Path
import unittest

from arena_tape import serve
from project_rpc import BIN, ProjectRpc
from test_acp import EditorModel


class Clients(ProjectRpc):
    @unittest.skipUnless(importlib.util.find_spec("mcp"), "optional mcp client")
    def test_mcp_sdk(self):
        from mcp import ClientSession, StdioServerParameters
        from mcp.client.stdio import stdio_client

        async def run():
            spec = StdioServerParameters(command=BIN, cwd=str(self.root), env=self.env,
                                         args=["mcp", "serve", "--project", str(self.project),
                                               "--file", self.file.name])
            async with stdio_client(spec) as (read, write):
                async with ClientSession(read, write) as api:
                    info = await api.initialize()
                    self.assertEqual(info.serverInfo.name, "ZeroAgent")
                    self.assertEqual([t.name for t in (await api.list_tools()).tools],
                                     ["project_checks", "project_read"])
                    resources = (await api.list_resources()).resources
                    target, = [r for r in resources if r.name == self.file.name]
                    expected = self.file.read_text("utf-8")
                    self.assertEqual((await api.read_resource(target.uri)).contents[0].text, expected)
                    result = await api.call_tool("project_read", {"path": self.file.name})
                    self.assertFalse(result.isError)
                    self.assertEqual(result.content[0].text, expected)
                    self.assertIn("pytest", (await api.call_tool("project_checks", {})).content[0].text)
        self.trust()
        asyncio.run(asyncio.wait_for(run(), 25))

    @unittest.skipUnless(importlib.util.find_spec("acp"), "optional ACP client")
    def test_acp_sdk(self):
        from acp import Client, spawn_agent_process
        from acp.schema import TextContentBlock

        messages = []

        class Editor(Client):
            async def session_update(self, session_id, update, **kwargs):
                messages.append((session_id, update.content.text))

        async def run():
            cwd = str(self.project)
            async with spawn_agent_process(Editor(), BIN, "acp", "--project", cwd,
                                           cwd=self.root, env=self.env) as (api, _):
                self.assertEqual((await api.initialize(protocol_version=1)).protocol_version, 1)
                sid = (await api.new_session(cwd=cwd, mcp_servers=[])).session_id
                question = TextContentBlock(text="Прочитай read me.md")
                result = await api.prompt(session_id=sid, prompt=[question])
                self.assertEqual(result.stop_reason, "end_turn")
                self.assertEqual(messages, [(sid, "Ответ Lime-615")])

        self.trust()
        self.file.write_bytes(b"Lime-615\n")
        model = EditorModel()
        with serve(model) as url:
            (Path(self.env["ZA_HOME"])/"config.toml").write_text(
                '[models]\ndefault="local"\n[[models.endpoints]]\nid="local"\nbackend="llama_cpp"\n'
                f'base_url="{url}"\nmax_parallel=1\n', encoding="utf-8")
            asyncio.run(asyncio.wait_for(run(), 25))
            self.assertTrue(model.observed)
            self.assertEqual(model.calls, 2)


if __name__ == "__main__":
    unittest.main()
