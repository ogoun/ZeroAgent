"""MCP-010. Exercise bfg as a local stdio server with a real disposable trust journal."""
import json
import os
import subprocess
import unittest

from project_rpc import BIN, ProjectRpc

MODERN = {"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}}


class ProjectMcp(ProjectRpc):
    def setUp(self):
        super().setUp()
        self.cmd = [BIN, "mcp", "serve", "--project", self.project]

    def call(self, method, params=None, ident=7):
        line = {"jsonrpc":"2.0", "method":method, "params":params or {}}
        if ident is not None:
            line["id"] = ident
        self.pipe.stdin.write(json.dumps(line).encode() + b"\n")
        self.pipe.stdin.flush()
        if ident is None:
            return
        reply = json.loads(self.replies.get(timeout=10))
        self.assertEqual(reply["id"], ident)
        self.assertEqual(reply["jsonrpc"], "2.0")
        self.assertNotIn("do not disclose", str(reply))
        return reply

    def test_explicit_file_read_command_inventory_and_revocation(self):
        self.trust()
        with self.server("--file", self.file.name):
            self.assertIn("error", self.call("resources/list"))
            init = self.call("initialize", {"protocolVersion":"2025-06-18", "capabilities":{},
                                           "clientInfo":{"name":"editor","version":"1"}}, "abc")["result"]
            self.assertEqual(init["protocolVersion"], "2025-06-18")
            self.call("notifications/initialized", ident=None)
            tools = self.call("tools/list")["result"]["tools"]
            self.assertEqual([x["name"] for x in tools], ["project_checks","project_read"])
            rows = self.call("resources/list")["result"]["resources"]
            self.assertEqual(len(rows), 2)
            self.assertEqual(rows[1]["name"], self.file.name)
            def read(uri):
                return self.call("resources/read", {"uri":uri})
            def tool(name):
                return self.call("tools/call", {"name":"project_read","arguments":{"path":name}})
            self.assertEqual(read(rows[1]["uri"])["result"]["contents"][0]["text"], self.file.read_text("utf-8"))
            checks = self.call("tools/call", {"name":"project_checks","arguments":{}})["result"]["content"][0]["text"]
            self.assertIn("pytest", checks)
            self.assertEqual(checks, read(rows[0]["uri"])["result"]["contents"][0]["text"])
            self.assertEqual(tool(self.file.name)["result"]["content"][0]["text"], self.file.read_text("utf-8"))
            for name in ["private.txt","../private.txt","sub/../read me.md","read me.md:stream","READ ME.MD"]:
                self.assertIn("error", tool(name))
            self.assertIn("error", read(rows[1]["uri"] + "/../private.txt"))
            self.assertIn("error", self.call("tools/call", {"name":"bash","arguments":{}}))
            self.file.write_bytes(b"do not disclose")
            self.assertIn("error", read(rows[1]["uri"]))
            self.assertIn("error", tool(self.file.name))
            self.trust("--revoke")
            self.assertIn("error", self.call("resources/list"))
            self.assertIn("error", self.call("tools/call", {"name":"project_checks"}))

    def test_modern_default_shares_no_file_and_trust_changes_end_access(self):
        self.trust()
        with self.server():
            intro = self.call("server/discover", MODERN)["result"]
            self.assertIn("2026-07-28", intro["supportedVersions"])
            tools = self.call("tools/list", MODERN)["result"]
            self.assertEqual(tools["resultType"], "complete")
            self.assertEqual([t["name"] for t in tools["tools"]], ["project_checks"])
            self.assertEqual(len(self.call("resources/list", MODERN)["result"]["resources"]), 1)
            self.assertIn("error", self.call("tools/call", MODERN | {"name":"project_read","arguments":{"path":self.file.name}}))
            (self.project / "AGENTS.md").write_text("Changed instructions", encoding="utf-8")
            self.assertIn("error", self.call("resources/list", MODERN))

    def test_modern_requests_work_independently_of_discovery(self):
        self.trust()
        with self.server():
            self.assertEqual(self.call("tools/list", MODERN)["result"]["resultType"], "complete")
            for _ in range(2):
                self.assertIn("2026-07-28", self.call("server/discover", MODERN)["result"]["supportedVersions"])
            invalid = {"_meta": {"io.modelcontextprotocol/protocolVersion": "1900-01-01"}}
            err = self.call("tools/list", invalid)["error"]
            self.assertEqual(err["code"], -32022)
            self.assertIn("2026-07-28", err["data"]["supported"])
            self.assertIn("error", self.call("tools/list"))
            self.assertIn("tools", self.call("tools/list", MODERN)["result"])

    def test_file_uri_is_never_reassigned_to_a_different_path(self):
        self.trust()
        def uri(name):
            self.call("server/discover", MODERN)
            rows = self.call("resources/list", MODERN)["result"]["resources"]
            return next(row["uri"] for row in rows if row["name"] == name)
        with self.server("--file", self.file.name):
            saved = uri(self.file.name)
        with self.server("--file", "pyproject.toml", "--file", self.file.name):
            self.assertEqual(saved, uri(self.file.name))
        with self.server("--file", "pyproject.toml"):
            self.assertNotEqual(saved, uri("pyproject.toml"))
            self.assertIn("error", self.call("resources/read", MODERN | {"uri":saved}))

    def test_no_trust_and_unsafe_files_refuse_startup(self):
        def refused(*args):
            result = subprocess.run(self.cmd + list(args), input=b"", capture_output=True, cwd=self.root,
                                    env=self.env, timeout=15)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(result.stdout)
            self.assertNotIn(b"do not disclose", result.stderr)
        refused()
        self.trust()
        hidden = self.project / ".env"
        hidden.write_bytes(b"do not disclose")
        os.link(hidden, self.project / "alias.txt")
        (self.project / "zero.dat").write_bytes(b"abc\0def")
        (self.project / "huge.txt").write_bytes(b"a" * 65537)
        for name in [".env", "alias.txt", "zero.dat", "huge.txt", "../project/read me.md", "unknown.txt"]:
            refused("--file", name)
        refused("--file", self.file.name, "--file", self.file.name)


if __name__ == "__main__":
    unittest.main()
