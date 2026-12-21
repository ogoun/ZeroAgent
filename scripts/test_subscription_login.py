"""Exercise browser login without opening a browser or using a real account."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
EXT = ".exe" if os.name == "nt" else ""
BINARY = Path(os.environ.get("BFG_TEST_BIN", TARGET / "debug" / ("bfg" + EXT))).resolve()

# The child sees only this helper in PATH. Assertions never print environment values.
CLIENT = r'''
use std::{env, fs, path::PathBuf};
fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    assert!(args == ["login", "-c", "cli_auth_credentials_store=\"file\""]);
    let p = PathBuf::from(env::var_os("CODEX_HOME").unwrap());
    let expected = PathBuf::from(env::var_os("USERPROFILE").unwrap()).join("agent").join("chatgpt");
    assert!(p == expected && p == env::current_dir().unwrap());
    assert!(env::var("HTTPS_PROXY").unwrap() == "http://127.0.0.1:8142");
    assert!(env::var("HTTP_PROXY").unwrap() == "http://127.0.0.1:8137");
    assert!(env::var("NO_PROXY").unwrap() == "localhost,127.0.0.1,::1");
    for key in ["OPENAI_API_KEY", "ZA_MEMORY_TOKEN", "ZAM_TOKEN", "ALL_PROXY"] {
        assert!(env::var_os(key).is_none());
    }
    let marker = ["preview", "login"].join(".");
    println!("{marker}");
    eprintln!("{marker}");
    let data = r#"{"auth_mode":"chatgpt","tokens":{"access_token":"MARK","account_id":"MARK"}}"#;
    fs::write(p.join("auth.json"), data.replace("MARK", &marker)).unwrap();
}
'''


class SubscriptionLogin(unittest.TestCase):
    @unittest.skipUnless(shutil.which("rustc"), "rustc needed for the stand-in client")
    def test_browser_profile_and_network(self):
        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=target, prefix="login-check-") as work:
            root = Path(work)
            settings = root / ".codex"
            settings.mkdir()
            (settings / ".env").write_text(
                "HTTP_PROXY=http://127.0.0.1:8137\nHTTPS_PROXY=http://127.0.0.1:8142\n"
                "NO_PROXY=localhost\n", encoding="utf8")
            stub = root / ("codex" + EXT)
            build_env = dict(os.environ, TMPDIR=work, TEMP=work, TMP=work)
            subprocess.run(["rustc", "--edition=2021", "-o", str(stub), "-"],
                           input=CLIENT.encode(), check=True, env=build_env, timeout=60, cwd=work)
            environment = dict(PATH=work, USERPROFILE=work, HOME=work, LOCALAPPDATA=work,
                               ZA_HOME=str(root / "agent"), TEMP=work, TMP=work,
                               ALL_PROXY="http://127.0.0.1:1", CODEX_HOME=str(settings),
                               ZA_MEMORY_TOKEN=work, ZAM_TOKEN=work, OPENAI_API_KEY=work)
            if os.name == "nt":
                environment["SystemRoot"] = os.environ["SystemRoot"]
            result = subprocess.run([BINARY, "models", "login"], cwd=root, env=environment,
                                    stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0)
            self.assertTrue((root / "agent" / "chatgpt" / "auth.json").is_file())
            self.assertFalse((settings / "auth.json").exists())
            self.assertNotIn(b".".join([b"preview", b"login"]), result.stdout + result.stderr)
