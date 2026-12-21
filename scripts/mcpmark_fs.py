"""Pinned filesystem cases. The public dataset and upstream code stay under target/."""
from contextlib import contextmanager
import json
from pathlib import Path
import queue
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import zipfile

from arena_mcp import ROOT, check, digest, encode, isolated, tool

PINS = Path(__file__).with_name("mcpmark_filesystem.json")
LOCK = json.loads(PINS.read_text(encoding="utf8"))
BASE = ROOT / "target" / "arena121"
CASES = BASE / "mcpmark" / "tasks" / "filesystem" / "easy"
DATA = BASE / "datasets"
SERVER = BASE / "npm" / "node_modules" / "@modelcontextprotocol" / "server-filesystem" / "dist" / "index.js"
SOURCE = "https://raw.githubusercontent.com/eval-sys/mcpmark/" + LOCK["commit"] + "/tasks/filesystem/easy/"
LIST = "list_directory_with_sizes"
RANGE = tool("read_text_range", ["path", "start", "count"],
             "Read an exact range of text, zero-based start and character count as decimal strings. "
             "Prefer for copying portions of files without changing text.")
CATALOG = [
    tool(LIST, ["path"], "List names and sizes. Use . for the root and relative paths throughout."),
    tool("search_files", ["path", "pattern"], "Recursive glob under path. Use e.g. **/*.txt or **/*John*."),
    tool("read_text_file", ["path"], "Read a text file from the test directory."),
    tool("read_multiple_files", ["paths"], "Read text files. Separate relative paths with | in a single string."),
    tool("get_file_info", ["path"], "Inspect a file or directory in the test directory."),
    tool("create_directory", ["path"], "Create a relative directory under the test root."),
    tool("write_file", ["path", "content"], "Write a new .txt file. Max 300 bytes per call. Continue with append_file."),
    tool("append_file", ["path", "content"], "Append verbatim to a .txt output file, up to 300 bytes per call."),
    tool("move_file", ["source", "destination"], "Rename a .jpg file in the test root."),
]


def inputs():
    for name, pin in LOCK["datasets"].items():
        yield DATA/(name+".zip"), "https://storage.mcpmark.ai/filesystem/"+name+".zip", pin, 32 << 20
    for name, pins in LOCK["tasks"].items():
        for key, file in [("description", "description.md"), ("verify", "verify.py")]:
            yield CASES/name/file, SOURCE+name+"/"+file, pins[key], 1 << 20


def prepare(download=False):
    for path, url, sha, limit in inputs():
        if download and not path.exists():
            path.parent.mkdir(parents=True, exist_ok=True)
            with tempfile.TemporaryDirectory(dir=BASE) as folder:
                part = Path(folder) / "download"
                subprocess.run(["curl", "--disable", "--fail", "--silent", "--show-error", "--max-filesize",
                                str(limit), "--proto", "=https", "--max-time", "120", "-L", "-o", part, url],
                               check=True, timeout=130)
                check(digest(part) == sha, f"upstream changed: {path.name}")
                part.replace(path)
        check(path.is_file() and path.stat().st_size <= limit and digest(path) == sha, f"invalid input: {path}")
    if not download:
        check(SERVER.is_file() and digest(SERVER) == LOCK["entry"], "unexpected filesystem server")


def local(root, name):
    """No device paths, alternate streams, symlinks, parent components or reserved aliases."""
    if name == ".":
        return root
    for part in name.split("/"):
        check(re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_. -]{0,156}", part)
              and not part.endswith((".", " "))
              and not re.fullmatch(r"(?i)(?:aux|con|prn|nul|com\d|lpt\d)(?:\..*)?", part),
              "invalid relative path")
    path = root / name
    check(path.resolve().is_relative_to(root) and all(
        not p.is_symlink() and not p.is_junction() for p in (path, *path.parents) if p.is_relative_to(root)),
        "path outside fixture")
    return path


def populate(root, dataset):
    check(dataset in LOCK["datasets"], "unknown dataset")
    source = DATA / (dataset+".zip")
    check(digest(source) == LOCK["datasets"][dataset], "dataset changed")
    with zipfile.ZipFile(source) as archive:
        total = 0
        for record in archive.infolist():
            if not record.filename.startswith(dataset+"/") or record.is_dir():
                continue
            name = record.filename[len(dataset)+1:]
            if name.split("/")[-1] == ".DS_Store":
                continue
            total += record.file_size
            check(stat.S_ISREG(record.external_attr >> 16) and total <= 40 << 20, "bad archive entry")
            path = local(root, name)
            path.parent.mkdir(exist_ok=True, parents=True)
            with path.open("xb") as target, archive.open(record) as src:
                shutil.copyfileobj(src, target)
    check(total > 0, "empty fixture")


def verify(root, name):
    program = CASES / name / "verify.py"
    check(digest(program) == LOCK["tasks"][name]["verify"], "verifier changed")
    env = isolated(root.parent)
    env["FILESYSTEM_TEST_DIR"] = str(root)
    result = subprocess.run([sys.executable, "-I", "-B", "-X", "utf8", program], cwd=root.parent,
                            env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
    dirs = {"file_context/file_splitting": "split", "legal_document/file_reorganize": "legal_files/final_version"}
    if (name in dirs and result.returncode == 1 and not (root/dirs[name]).is_dir()
            and any(k in result.stderr for k in (b"FileNotFoundError:", b"NotADirectoryError:"))):
        return "missing_directory"
    check(result.returncode in (0, 1) and not result.stderr, f"upstream verifier error: {name}")
    return "pass" if result.returncode == 0 else "fail"


@contextmanager
def session(node, root):
    """A fresh local server supporting stateless MCP requests for exactly one case."""
    check(digest(SERVER) == LOCK["entry"], "server entry changed")
    env = isolated(root.parent)
    with subprocess.Popen([node, SERVER, root], cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as child:
        replies = queue.Queue(maxsize=32)

        def read():
            while line := child.stdout.readline(2 << 20):
                replies.put_nowait(line)

        listener = threading.Thread(target=read, daemon=True)
        listener.start()
        serial = 0

        def request(method, **params):
            nonlocal serial
            serial += 1
            params["_meta"] = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
                               "io.modelcontextprotocol/clientCapabilities": {},
                               "io.modelcontextprotocol/clientInfo": {"name": "bfg-arena", "version": "1"}}
            child.stdin.write(encode(dict(jsonrpc="2.0", id=serial, method=method, params=params))+b"\n")
            child.stdin.flush()
            reply = json.loads(replies.get(timeout=12 if serial == 1 else 4))
            check(reply["id"] == serial and "result" in reply and reply["jsonrpc"] == "2.0", "server protocol")
            return reply["result"]

        try:
            available = {t["name"] for t in request("tools/list")["tools"]}
            check({t["name"] for t in CATALOG} <= available, "missing filesystem capabilities")
            yield request
        finally:
            child.stdin.close()
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
            listener.join(timeout=2)


class Adapter:
    def __init__(self, root, request, *, ranges=False, search_summary=False):
        self.root, self.request = root, request
        self.ranges = ranges
        self.search_summary = search_summary
        self.originals = {p.resolve() for p in root.rglob("*") if p.is_file()}
        self.denied, self.errors = 0, 0

    def translate(self, name, args):
        def path(value):
            return local(self.root, value)

        check(any(t["name"] == name and set(t["inputSchema"]["properties"]) == set(args)
                  for t in CATALOG), "unknown tool or arguments")
        if name == "read_multiple_files":
            paths = [path(v.strip()) for v in args["paths"].split("|")]
            check(1 <= len(paths) <= 24 and all(p.suffix == ".txt" for p in paths), "text files only")
            return dict(paths=[str(p) for p in paths])
        if name == "move_file":
            a, b = path(args["source"]), path(args["destination"])
            check(a.parent == b.parent == self.root and a.suffix == b.suffix == ".jpg"
                  and a.is_file() and not b.exists(), "only new jpg names in root")
            return dict(source=str(a), destination=str(b))
        p = path(args["path"])
        if name == "search_files":
            pattern = args["pattern"]
            check(re.fullmatch(r"(?:\*\*/)?[A-Za-z0-9_.* -]{1,90}", pattern) and ".." not in pattern
                  and pattern.count("*") <= 5, "invalid glob")
        if name in ("write_file", "append_file"):
            check(p.suffix == ".txt" and p.resolve() not in self.originals, "output txt files only")
        if name == "read_text_file":
            check(p.suffix == ".txt", "text files only")
        return {**args, "path": str(p)}

    def __call__(self, name, args):
        bounds = None
        try:
            if self.ranges and name == RANGE["name"]:
                check(set(args) == {"path", "start", "count"} and all(
                    isinstance(args[k], str) and re.fullmatch(r"[0-9]{1,6}", args[k])
                    for k in ("start", "count")), "expected decimal offsets")
                start, count = int(args["start"]), int(args["count"])
                check(0 < count <= 95000, "invalid count")
                bounds = slice(start, start+count)
                name, args = "read_text_file", {"path": args["path"]}
            actual = self.translate(name, args)
        except (ValueError, OSError):
            self.denied += 1
            return "Outside task scope. Only relative fixture paths and supported operations are allowed."
        result = self.request("tools/call", name=name, arguments=actual)
        self.errors += int(bool(result.get("isError")))
        text = "\n".join(c["text"] for c in result["content"] if c.get("type") == "text")
        # A Windows server prints absolute paths with backslashes, whereas
        # local() accepts only canonical relative names. Never rewrite file contents.
        if name == "search_files":
            prefix = self.root.as_posix() + "/"
            raw = text.replace("\\", "/").splitlines()
            text = "\n".join(line.removeprefix(prefix) for line in raw)
            if self.search_summary and not result.get("isError"):
                if raw and all(line.startswith(prefix) for line in raw):
                    text = ("1 match\n" if len(raw) == 1 else f"{len(raw)} matches\n") + text
                elif not raw or text.startswith("No matches found"):
                    text = "0 matches\n" + text
        elif name == "read_multiple_files":
            for path in actual["paths"]:
                rel = Path(path).relative_to(self.root).as_posix()
                text = text.replace(path + ":\n", rel + ":\n")
        text = text.replace(str(self.root), ".").replace(self.root.as_posix(), ".")
        if bounds is not None and not result.get("isError"):
            return text[bounds]
        return text[:95000]
