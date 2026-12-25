"""OPS-018. Only disposable signing identities under the ignored build directory."""
from contextlib import contextmanager
import hashlib
import http.server
import json
import os
import shutil
import ssl
import sys
from pathlib import Path
import subprocess
import tempfile
import threading
import tomllib
import unittest
from unittest.mock import patch

import release_bundle as bundle

ROOT = Path(__file__).resolve().parents[1]
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]


@contextmanager
def temporary_release():
    root = ROOT / ".tmp"
    root.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root) as work:
        yield Path(work)


def identity(base, name):
    key = base / name
    subprocess.run([bundle.openssh(), "-q", "-t", "ed25519", "-f", key, "-N", ""],
                   stdin=subprocess.DEVNULL, check=True, timeout=15)
    pub = key.with_suffix(".pub").read_text("ascii").split()
    trusted = base / (name + ".allowed")
    trusted.write_text('zeroagent namespaces="zeroagent-release" ' + " ".join(pub[:2]) + "\n",
                       encoding="ascii", newline="\n")
    return key, trusted


def sign(key, folder, namespace="zeroagent-release"):
    subprocess.run([bundle.openssh(), "-Y", "sign", "-q", "-f", key, "-n", namespace,
                    folder / "release.json"], check=True, stdin=subprocess.DEVNULL, timeout=15)


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        self.base = self.enterContext(temporary_release())
        self.src = self.base / "build"
        self.src.mkdir()
        self.out = self.base / "package"
        self.dest = self.base / "versions" / VERSION
        self.dest.parent.mkdir()
        self.names = ("bfg", "zero-agent-relay") if os.name != "nt" else ("bfg.exe", "zero-agent-relay.exe")
        for name in self.names:
            (self.src / name).write_bytes(b"fixture\n" + name.encode())
        self.key, self.trust = identity(self.base, "publisher")
        bundle.prepare(self.src, self.out, VERSION)

    def rejected(self, trust=None, version=VERSION):
        with self.assertRaises((ValueError, OSError)):
            bundle.verify(self.out, version, trust or self.trust, self.dest)
        self.assertFalse(self.dest.exists())

    def test_exact_bytes_only_and_existing_installation_untouched(self):
        sign(self.key, self.out)
        manifest = bundle.verify(self.out, VERSION, self.trust)
        self.assertFalse(self.dest.exists())
        self.assertEqual(json.loads((self.out / "release.json").read_bytes()), manifest)
        bundle.verify(self.out, VERSION, self.trust, self.dest)
        for name in self.names:
            data = (self.src / name).read_bytes()
            self.assertEqual((self.dest / name).read_bytes(), data)
            self.assertEqual(manifest["files"][name]["sha256"], hashlib.sha256(data).hexdigest())
            if os.name != "nt":
                self.assertTrue(os.access(self.dest / name, os.X_OK))
        self.assertEqual(set(p.name for p in self.dest.iterdir()),
                         {*self.names, bundle.MANIFEST, bundle.SIGNATURE})
        bundle.verify(self.dest, VERSION, self.trust)
        (self.dest / self.names[0]).write_bytes(b"keep")
        with self.assertRaises((ValueError, OSError)):
            bundle.verify(self.out, VERSION, self.trust, self.dest)
        self.assertEqual((self.dest / self.names[0]).read_bytes(), b"keep")

    def test_missing_signature_wrong_key_version_and_scope(self):
        self.rejected()
        sign(self.key, self.out)
        _, other = identity(self.base, "other")
        self.rejected(other)
        self.rejected(version="0.0.1")
        sig = self.out / "release.json.sig"
        sig.write_bytes(b"invalid")
        self.rejected()
        sig.unlink()
        sign(self.key, self.out, "other-purpose")
        self.rejected()

    def test_paired_release_preserves_signed_updates_and_rejects_mixed_packages(self):
        target = bundle.platform_id()
        if target not in bundle.COMPANION:
            self.skipTest("paired packages target x86-64")
        other = bundle.COMPANION[target]
        peer = self.base / "peer"
        peer.mkdir()
        exe = ".exe" if other.startswith("windows") else ""
        for name in ("bfg", "zero-agent-relay"):
            (peer / (name + exe)).write_bytes(name.encode())
        _, doc = bundle.collect(peer, VERSION, target=other)
        (peer / bundle.MANIFEST).write_bytes(bundle.encode(doc))
        sign(self.key, peer)
        sign(self.key, self.out)
        paired = self.base / "paired"
        platforms = {target: self.out, other: peer}
        bundle.pair(platforms["linux-x86_64"], platforms["windows-x86_64"], VERSION, self.trust, paired)
        import gzip
        feed = self.base / "feed.gz"
        bundle.feed(paired / "linux-x86_64", VERSION, self.trust, feed)
        with gzip.open(feed, "rb") as stream:
            self.assertEqual(stream.read(4), b"BFG1")
            for platform, program in (("linux-x86_64", "bfg"), ("windows-x86_64", "bfg.exe")):
                for header in (bundle.MANIFEST, bundle.SIGNATURE):
                    size = int.from_bytes(stream.read(2), "big")
                    self.assertEqual(stream.read(size), (platforms[platform] / header).read_bytes())
                payload = (platforms[platform] / program).read_bytes()
                self.assertEqual(stream.read(len(payload)), payload)
            self.assertEqual(stream.read(), b"")
        import tarfile
        import zipfile
        prefix = f"ZeroAgent-{VERSION}"
        public = self.base / "public"
        hashes = bundle.assets(paired / "linux-x86_64", VERSION, self.trust, public)
        self.assertEqual(len(hashes), 5)
        self.assertEqual(set(p.name for p in public.iterdir()), {*hashes, "SHA256SUMS"})
        self.assertEqual((public / (prefix + "-update.gz")).read_bytes(), feed.read_bytes())
        self.assertEqual((public / "SHA256SUMS").read_text("ascii"), "".join(
            hashlib.sha256((public / name).read_bytes()).hexdigest() + "  " + name + "\n"
            for name in sorted(hashes)))
        with self.assertRaises(FileExistsError):
            bundle.assets(paired / "linux-x86_64", VERSION, self.trust, public)
        for platform, ext in (("linux-x86_64", ".tar.gz"), ("windows-x86_64", ".zip")):
            root = f"{prefix}-{platform}"
            base = paired / platform
            expected = {root + "/" + p.relative_to(base).as_posix(): p.read_bytes()
                        for p in base.rglob("*") if p.is_file()}
            if ext == ".zip":
                with zipfile.ZipFile(public / (root + ext)) as z:
                    self.assertEqual({n: z.read(n) for n in z.namelist()}, expected)
            else:
                with tarfile.open(public / (root + ext)) as z:
                    self.assertEqual({i.name: z.extractfile(i).read() for i in z}, expected)
                    self.assertEqual(z.getmember(root + "/bfg").mode, 0o755)
        with self.assertRaises(ValueError):
            bundle.feed(platforms["linux-x86_64"], VERSION, self.trust, self.base / "bad.gz")
        bundle.verify(paired / target, VERSION, self.trust, self.dest)
        bundle.verify(self.dest, VERSION, self.trust)
        sub = self.dest / bundle.UPDATES / other
        self.assertEqual((sub / bundle.SIGNATURE).read_bytes(), (peer / bundle.SIGNATURE).read_bytes())
        for name in [bundle.SIGNATURE, "bfg" + exe, bundle.MANIFEST]:
            path = sub / name
            data = path.read_bytes()
            path.write_bytes(data + b"x")
            with self.assertRaises(ValueError):
                bundle.verify(self.dest, VERSION, self.trust)
            path.write_bytes(data)
        (sub / bundle.SIGNATURE).unlink()
        doc["version"] = "0.0.1"
        (sub / bundle.MANIFEST).write_bytes(bundle.encode(doc))
        sign(self.key, sub)
        with self.assertRaises(ValueError):
            bundle.verify(self.dest, VERSION, self.trust)

    def test_build_hard_links_are_copied_but_replaced_download_is_not_staged(self):
        os.link(self.src / self.names[0], self.base / "cargo-alias")
        folder = self.base / "from-cargo"
        bundle.prepare(self.src, folder, VERSION)
        sign(self.key, folder)
        run = subprocess.run
        def verify_then_replace(*args, **kwargs):
            result = run(*args, **kwargs)
            (folder / self.names[0]).write_bytes(b"modified during verification")
            return result
        with patch.object(bundle.subprocess, "run", side_effect=verify_then_replace):
            bundle.verify(folder, VERSION, self.trust, self.dest)
        self.assertEqual((self.dest / self.names[0]).read_bytes(), (self.src / self.names[0]).read_bytes())

    def test_old_signature_cannot_cover_regenerated_manifest(self):
        sign(self.key, self.out)
        (self.out / self.names[1]).write_bytes(b"replacement")
        _, doc = bundle.collect(self.out, VERSION)
        (self.out / "release.json").write_bytes(bundle.encode(doc))
        self.rejected()

    def test_manifest_binaries_extra_files_and_links(self):
        sign(self.key, self.out)
        for name in [*self.names, "release.json"]:
            path = self.out / name
            original = path.read_bytes()
            path.write_bytes(original + b" ")
            self.rejected()
            path.write_bytes(original)
        executable = self.out / self.names[0]
        alias = self.base / "alias"
        os.link(executable, alias)
        self.rejected()
        alias.unlink()
        (self.out / "extra.dll").write_bytes(b"extra")
        self.rejected()

    def test_signed_manifest_must_match_local_platform_and_schema(self):
        path = self.out / "release.json"
        doc = json.loads(path.read_bytes())
        doc["platform"] = "elsewhere"
        path.write_bytes(bundle.encode(doc))
        sign(self.key, self.out)
        self.rejected()
        (self.out / "release.json.sig").unlink()
        doc["platform"] = bundle.platform_id()
        doc["files"]["../file"] = doc["files"][self.names[0]]
        path.write_bytes(bundle.encode(doc))
        sign(self.key, self.out)
        self.rejected()
        self.assertFalse((self.base / "file").exists())

    def test_refuse_trust_from_package_even_when_signed(self):
        sign(self.key, self.out)
        self.rejected(self.out / "release.json")
        with self.assertRaises(ValueError):
            bundle.prepare(self.src, self.dest, "../folder")
        self.assertFalse(self.dest.exists())

    def test_refuse_untrusted_addresses_before_request(self):
        with patch.object(bundle.http.client, "HTTPSConnection") as connector:
            for url in ["http://localhost", "https://u@localhost", "https://host/path?secret",
                        "file:///tmp", "https://host/#x", "https://host\\path", "https://host/a/../b"]:
                with self.assertRaises(ValueError):
                    bundle.fetch(url, VERSION, self.trust, self.dest)
            connector.assert_not_called()
        self.assertFalse(self.dest.exists())

    @unittest.skipUnless(shutil.which("openssl"), "requires OpenSSL for disposable localhost certificate")
    def test_local_https_accepts_exact_package_and_rejects_redirects_size_and_damage(self):
        cert, key = self.base / "test.crt", self.base / "test.pem"
        config = self.base / "test.cnf"
        config.write_text("[req]\nprompt=no\ndistinguished_name=subject\nx509_extensions=ext\n"
                          "[subject]\nCN=localhost\n[ext]\nsubjectAltName=IP:127.0.0.1\n"
                          "basicConstraints=critical,CA:TRUE\nsubjectKeyIdentifier=hash\n"
                          "keyUsage=critical,digitalSignature,keyCertSign\n", encoding="ascii")
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
                        "-nodes", "-days", "1", "-config", config, "-keyout", key, "-out", cert],
                       check=True, timeout=15)
        sign(self.key, self.out)
        served = {"/release/" + p.name: p.read_bytes() for p in self.out.iterdir()}
        events = []
        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                events.append(self.path)
                if self.path.startswith("/redirect/"):
                    self.send_response(302)
                    self.send_header("Location", "/release/release.json")
                    self.end_headers()
                    return
                data = served.get(self.path, b"x")
                self.send_response(200)
                self.send_header("Content-Length", str(len(data) if self.path in served else 2**31))
                self.end_headers()
                self.wfile.write(data)

        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as srv:
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(cert, key)
            srv.socket = context.wrap_socket(srv.socket, server_side=True)
            worker = threading.Thread(target=srv.serve_forever)
            worker.start()
            try:
                root = "https://127.0.0.1:" + str(srv.server_port)
                with self.assertRaises(ssl.SSLError):
                    bundle.fetch(root + "/release", VERSION, self.trust, self.dest)
                with patch.dict(os.environ, SSL_CERT_FILE=str(cert)):
                    for path in ["/redirect", "/huge"]:
                        events.clear()
                        with self.assertRaises(ValueError):
                            bundle.fetch(root + path, VERSION, self.trust, self.dest)
                        self.assertEqual(len(events), 1)
                        self.assertFalse(self.dest.exists())
                    events.clear()
                    bundle.fetch(root + "/release/", VERSION, self.trust, self.dest)
                    self.assertCountEqual(events, served.keys())
                    bundle.verify(self.dest, VERSION, self.trust)
                    served["/release/" + self.names[0]] += b"modified"
                    damaged = self.base / "damaged"
                    with self.assertRaises(ValueError):
                        bundle.fetch(root + "/release", VERSION, self.trust, damaged)
                    self.assertFalse(damaged.exists())
            finally:
                srv.shutdown()
                worker.join()

    def install(self):
        self.active = self.base / "bin" / self.names[0]
        self.active.parent.mkdir()
        self.active.write_bytes(b"old")
        self.project = self.base / "project"
        self.profile = self.base / "profile"
        self.profile.mkdir()
        self.project.mkdir()
        self.args = (self.out, VERSION, self.trust, self.active, self.profile, [self.project])
        self.staged = self.active.parent / "versions" / VERSION

    def test_bad_signature_or_busy_journal_stops_before_switch(self):
        self.install()
        with patch.object(bundle, "snapshot", side_effect=ValueError("busy")) as snap:
            with self.assertRaises(ValueError):
                bundle.update(*self.args)
            snap.assert_not_called()
            sign(self.key, self.out)
            with self.assertRaises(ValueError):
                bundle.update(*self.args)
            snap.assert_called_once()
        self.assertEqual(self.active.read_bytes(), b"old")
        self.assertFalse(self.staged.exists())

    def test_switch_rolls_back_after_health_failure(self):
        self.install()
        sign(self.key, self.out)
        candidate = (self.out / self.names[0]).read_bytes()
        def fail(exe, *_):
            self.assertEqual(exe, self.active)
            self.assertEqual(exe.read_bytes(), candidate)
            self.assertEqual((self.staged / self.names[1]).read_bytes(), (self.out / self.names[1]).read_bytes())
            raise ValueError("unhealthy")
        with patch.object(bundle, "snapshot", return_value=(5, "test")), patch.object(bundle, "health", side_effect=fail):
            with self.assertRaisesRegex(ValueError, "unhealthy"):
                bundle.update(*self.args)
        self.assertEqual(self.active.read_bytes(), b"old")
        self.assertEqual((self.staged / "previous" / self.names[0]).read_bytes(), b"old")

    def test_another_writer_is_preserved(self):
        self.install()
        sign(self.key, self.out)
        def race(*_):
            self.active.write_bytes(b"other")
            return (5, "test")
        with patch.object(bundle, "snapshot", side_effect=race), patch.object(bundle, "health") as check:
            with self.assertRaises(ValueError):
                bundle.update(*self.args)
            check.assert_not_called()
        self.assertEqual(self.active.read_bytes(), b"other")

    def test_lock_excludes_a_second_switch_and_is_released_after_failure(self):
        self.install()
        sign(self.key, self.out)
        with bundle.exclusive(self.active.parent):
            with self.assertRaises(FileExistsError):
                bundle.update(*self.args)
        with patch.object(bundle, "snapshot", side_effect=ValueError("busy")):
            with self.assertRaises(ValueError):
                bundle.update(*self.args)
        with bundle.exclusive(self.active.parent):
            self.assertFalse(self.staged.exists())

    def test_journal_requires_supported_schema_or_empty_profile(self):
        self.install()
        data = {"journal": {"status": "ok"}, "schema": {"current": None, "pending": [], "supported": 5}}
        with patch.object(bundle, "run_agent", return_value=json.dumps(data)) as cmd:
            self.assertEqual(bundle.snapshot(self.active, self.profile, self.project), (None, None))
            cmd.assert_called_once()
        for changes in [{"current": 6}, {"current": 4, "pending": [5]}, {"current": 0}]:
            with patch.object(bundle, "run_agent", return_value=json.dumps(dict(data, schema=data["schema"] | changes))):
                with self.assertRaises(ValueError):
                    bundle.snapshot(self.active, self.profile, self.project)

    def test_real_rollback_after_signed_version_mismatch(self):
        path, old = os.environ.get("BFG_TEST_RELEASE_DIR"), os.environ.get("BFG_TEST_PRIOR_AGENT")
        if not path or not old:
            self.skipTest("set BFG_TEST_RELEASE_DIR and BFG_TEST_PRIOR_AGENT to run both binaries")
        self.install()
        shutil.copy2(old, self.active)
        prior_version = bundle.run_agent(self.active, self.profile, "--version")
        folder = self.base / "mismatch"
        mismatch = "99.99.99"
        bundle.prepare(Path(path), folder, mismatch)
        sign(self.key, folder)
        with self.assertRaisesRegex(ValueError, "executable version mismatch"):
            bundle.update(folder, mismatch, self.trust, self.active, self.profile, [self.project])
        self.assertEqual(self.active.read_bytes(), Path(old).read_bytes())
        self.assertEqual(bundle.run_agent(self.active, self.profile, "--version"), prior_version)
        self.assertIsNone(bundle.schema(self.active, self.profile, self.project))
        print("Verified return to the previous executable after the post-switch version check")

    def test_real_cli_update_with_journal_and_restore(self):
        path, old = os.environ.get("BFG_TEST_RELEASE_DIR"), os.environ.get("BFG_TEST_PRIOR_AGENT")
        if not path or not old:
            self.skipTest("set BFG_TEST_RELEASE_DIR and BFG_TEST_PRIOR_AGENT for a disposable update")
        self.install()
        shutil.copy2(old, self.active)
        env = dict(os.environ, ZA_HOME=str(self.profile))
        for key in ["ZA_MEMORY_TOKEN", "ZAM_TOKEN"]:
            env.pop(key, None)
        def cli(*command, profile=self.profile):
            return subprocess.run([self.active, *command, "--project", self.project], env=dict(env, ZA_HOME=str(profile)),
                                  input=b"y\n", stdout=subprocess.PIPE, cwd=self.base, timeout=30, check=True).stdout
        cli("trust")
        self.assertFalse(cli("backup", "--list").strip())
        folder = self.base / "real"
        bundle.prepare(Path(path), folder, VERSION)
        sign(self.key, folder)
        command = [sys.executable, "-I", "-B", bundle.__file__, "update", folder, "--version", VERSION,
                   "--trusted-signers", self.trust, "--current", self.active, "--profile", self.profile,
                   "--project", self.project]
        result = subprocess.run(command, cwd=self.base, env=env, stdout=subprocess.PIPE, timeout=60, check=True)
        receipt = json.loads(result.stdout)
        self.assertEqual(self.active.read_bytes(), (folder / self.names[0]).read_bytes())
        self.assertEqual((self.staged / "previous" / self.names[0]).read_bytes(), Path(old).read_bytes())
        [name] = cli("backup", "--list").decode().splitlines()
        self.assertEqual(receipt["backups"], [name])
        copied = self.base / "restored"
        cli("backup", "--restore", name, "--into", copied)
        report = json.loads(cli("doctor", "--journal", "--json", profile=copied))
        self.assertEqual(report["journal"]["status"], "ok")
        self.assertEqual(report["schema"]["current"], receipt["schemas"][0])
        print("Verified switch and backup restore", receipt["version"], receipt["schemas"])

    def test_real_binaries_when_provided(self):
        path = os.environ.get("BFG_TEST_RELEASE_DIR")
        if not path:
            self.skipTest("set BFG_TEST_RELEASE_DIR to validate both release binaries")
        folder = self.base / "release"
        bundle.prepare(Path(path), folder, VERSION)
        sign(self.key, folder)
        doc = bundle.verify(folder, VERSION, self.trust, self.dest)
        for name in self.names:
            original = (Path(path) / name).read_bytes()
            self.assertEqual((self.dest / name).read_bytes(), original)
        print("Ephemeral signature and staging verified", json.dumps(doc, sort_keys=True))


if __name__ == "__main__":
    unittest.main()
