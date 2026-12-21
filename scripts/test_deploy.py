"""Static site, operator consent and a local-only Coolify MCP fixture."""
import asyncio
import hashlib
import importlib.util
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT/"examples/skills/deploy/scripts"
OPS = runpy.run_path(str(TOOLS/"coolify.py"))
SAMPLE = {"label":"Проект", "title":"Спутник", "intro":"Памятка",
          "sections":[{"heading":"Как открыть?","text":"Откройте каталог."}]}
HOST = "coolify.invalid"


class Site(unittest.TestCase):
    def setUp(self):
        (ROOT/"target").mkdir(exist_ok=True)
        folder = tempfile.TemporaryDirectory(dir=ROOT/"target")
        self.addCleanup(folder.cleanup)
        self.work = Path(folder.name)
        self.brief = self.work/"brief.json"
        self.brief.write_text(json.dumps(SAMPLE), encoding="utf-8")

    def invoke(self, *args, fail=False, script="site.py", stdin=""):
        result = subprocess.run([sys.executable,"-I","-B","-X","utf8",TOOLS/script,*args],
            cwd=self.work, timeout=15, input=stdin.encode(),capture_output=True)
        self.assertEqual(result.returncode, 2 if fail else 0, result.stderr)
        if not fail:
            return json.loads(result.stdout)

    def test_build_verify_stage(self):
        args = ["--source","brief.json"]
        meta = self.invoke("build",*args,"--out","preview")
        raw = (self.work/meta["page"]).read_bytes()
        self.assertEqual(meta["sha256"],hashlib.sha256(raw).hexdigest())
        self.assertEqual(meta,self.invoke("verify",*args,"--site","preview"))
        stage = ["stage",*args,"--site","preview","--out","release","--sha256"]
        self.invoke(*stage,"0"*64,fail=True)
        self.assertFalse((self.work/"release").exists())
        self.invoke(*stage,meta["sha256"])
        self.assertEqual((self.work/"release/index.html").read_bytes(),raw)
        self.invoke(*stage,meta["sha256"],fail=True)
        self.invoke("build",*args,"--out","preview",fail=True)
        self.assertEqual((self.work/"release/index.html").read_bytes(),raw)

    def test_reject_modified_page_extra_files_and_sources_outside_root(self):
        self.invoke("build","--source","brief.json","--out","../public",fail=True)
        self.invoke("build","--source","brief.json","--out","CON",fail=True)
        self.invoke("build","--source","../brief.json","--out","dist",fail=True)
        meta = self.invoke("build","--source","brief.json","--out","preview")
        page = self.work/meta["page"]
        args = ["stage","--source","brief.json","--site","preview","--out","release","--sha256",meta["sha256"]]
        extra = self.work/"preview/other.txt"
        extra.write_text("extra",encoding="ascii")
        self.invoke(*args,fail=True)
        extra.unlink()
        page.write_text("changed",encoding="ascii")
        self.invoke(*args,fail=True)
        self.assertFalse((self.work/"release").exists())

    def test_source_has_only_expected_fields_and_visible_text(self):
        for raw in ['{"title":"duplicate",'+json.dumps(SAMPLE)[1:],
                    json.dumps({**SAMPLE,"script":"bad"}), json.dumps({**SAMPLE,"intro":"a\u202eb"})]:
            self.brief.write_text(raw,encoding="utf-8")
            self.invoke("build","--source","brief.json","--out","out",fail=True)
        self.assertFalse((self.work/"out").exists())

    def test_remote_requires_terminal(self):
        self.invoke("deploy","example1",script="coolify.py",stdin="y\ny\n",fail=True)


def tool(name,field="uuid"):
    return SimpleNamespace(name=name,inputSchema={"type":"object","properties":{field:{"type":"string"}}})


class Catalog:
    def __init__(self,*tools):
        self.tools = tools
        self.calls = []

    async def list_tools(self,cursor=None):
        return SimpleNamespace(tools=self.tools,nextCursor=None)

    async def call_tool(self,name,params):
        self.calls.append((name,params))
        return SimpleNamespace(isError=False,structuredContent={"data":{
            "status":"queued","deployment_uuid":"ref1","logs":"do not echo"}},content=[])


class Operator(unittest.IsolatedAsyncioTestCase):
    async def test_cancel_and_reject_broad_credentials(self):
        execute = OPS["perform"]
        for answer in ["", "no", "да", "yes", "y\nn"]:
            stub = Catalog(tool("deploy"))
            result = await execute(stub,HOST,"deploy","unit1",lambda _:answer)
            self.assertEqual(result,dict(cancelled=True))
            self.assertEqual(stub.calls,[])
        for bad in (Catalog(tool("deploy"),tool("get_logs")),Catalog(tool("deploy"),tool("get_env_values")),
                    Catalog(tool("deploy","tag")),Catalog(tool("deploy"),tool("deploy"))):
            with self.assertRaises((ValueError, KeyError)):
                await execute(bad,HOST,"deploy","unit1",lambda _:"y")
            self.assertFalse(bad.calls)
        wide = Catalog(tool("get_deployment"),tool("deploy"))
        with self.assertRaises(ValueError):
            await execute(wide,HOST,"get_deployment","unit1",lambda _:"y")
        self.assertFalse(wide.calls)

    async def test_single_target_and_constrained_result(self):
        execute = OPS["perform"]
        stub = Catalog(tool("deploy"))
        for bad in ("user@host.invalid","host.invalid:8080","host.invalid/x"):
            with self.assertRaises(ValueError):
                await execute(stub,bad,"deploy","unit1",lambda _:"y")
        for bad in ("two targets","unit1,unit2","x\n","-all"):
            with self.assertRaises(ValueError):
                await execute(stub,HOST,"deploy",bad,lambda _:"y")
        def confirm(question):
            self.assertEqual(question,"coolify.invalid / deploy / application unit1 [y/N] ")
            return "Y"
        self.assertEqual(await execute(stub,HOST,"deploy","unit1",confirm),
                         dict(tainted=True,operation="deploy",status="queued",deployment_uuid="ref1"))
        self.assertEqual(stub.calls,[("deploy",{"uuid":"unit1"})])

    @unittest.skipUnless(importlib.util.find_spec("mcp"), "optional MCP SDK")
    async def test_real_mcp_protocol_read(self):
        from mcp.server.fastmcp import FastMCP
        from mcp.shared.memory import create_connected_server_and_client_session
        server = FastMCP("fixture")
        history = []

        @server.tool()
        def get_deployment(deployment_uuid:str) -> dict:
            history.append(deployment_uuid)
            return {"status":"finished","message":"not part of the report"}

        async with create_connected_server_and_client_session(server) as session:
            result = await OPS["perform"](session,HOST,"get_deployment","ref1",lambda _:"y")
        self.assertEqual(result,dict(tainted=True,operation="get_deployment",status="finished"))
        self.assertEqual(history,["ref1"])

    @unittest.skipUnless(importlib.util.find_spec("mcp"), "optional MCP SDK")
    async def test_streamable_client_no_real_network(self):
        import httpx
        calls = []
        client = httpx.AsyncClient
        async def handler(request):
            self.assertEqual(request.url.host,HOST)
            self.assertEqual(request.url.path,"/mcp")
            if request.method!="POST":
                return httpx.Response(405)
            body = json.loads(request.content)
            method = body["method"]
            if method=="notifications/initialized":
                return httpx.Response(202)
            if method=="initialize":
                result = {"protocolVersion":body["params"]["protocolVersion"],
                          "capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}}
            elif method=="tools/list":
                result = {"tools":[vars(tool("deploy"))]}
            else:
                self.assertEqual(method,"tools/call")
                calls.append(body["params"]["arguments"])
                result = {"content":[{"type":"text","text":json.dumps({"data":{"status":"queued"}})}]}
            return httpx.Response(200,json={"jsonrpc":"2.0","id":body["id"],"result":result})

        def factory(**kwargs):
            self.assertFalse(kwargs["trust_env"])
            self.assertFalse(kwargs["follow_redirects"])
            return client(transport=httpx.MockTransport(handler),**kwargs)
        with patch.object(httpx,"AsyncClient",factory),patch("builtins.input",return_value="y"):
            result = await asyncio.wait_for(OPS["remote"](HOST,"deploy","unit1","test"+"-only"),10)
        self.assertEqual(calls,[{"uuid":"unit1"}])
        self.assertEqual(result["status"],"queued")


if __name__=="__main__":
    unittest.main()
