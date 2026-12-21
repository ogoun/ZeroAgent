"""MCPMark easy/filesystem on local copies. Only bfg may decide which calls to make."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from arena_mcp import Model, ROOT, check, digest, isolated, profile, run_trial
from mcpmark_fs import Adapter, BASE, CASES, CATALOG, LOCK, PINS, RANGE, SERVER, populate, prepare, session, verify


def write_profile(maximum):
    check(type(maximum) is int and 400 <= maximum <= 4096, "write budget must be 400 to 4096")
    if maximum == 400:
        return CATALOG, {}, 300
    content = maximum - 160
    limits = dict(write_file=maximum, append_file=maximum)
    tools = [dict(t, description=t["description"].replace("300 bytes", f"{content} bytes"))
             if t["name"] in limits else t for t in CATALOG]
    return tools, limits, content


def run_case(agent, bridge, node, model, name, maximum=400, *, ranges=False, search_summary=False):
    tools, limits, content = write_profile(maximum)
    if ranges:
        tools = [*tools, RANGE]
    description = CASES / name / "description.md"
    check(digest(description) == LOCK["tasks"][name]["description"], "prompt changed")
    guide = ("To copy portions verbatim, obtain each with read_text_range (start at 0, count in "
             "characters) instead of counting in your head. Use read_text_file for whole files. "
             if ranges else "")
    prompt = ("The test directory is on the MCP filesystem only. Use mcp_ tools and relative paths, "
              f"with . as root. The local project is empty and separate. Limit each write to {content} bytes, "
              "then use append_file for the rest. Do not execute code. "
              "Use search_files with a **/ glob for a complete recursive result including direct "
              "children. No per-directory checks are needed after a recursive search. "
              f"{guide}Budget: 32 tool calls. Stop when the requested output has been written.\n\n"
              +description.read_text(encoding="utf8"))
    with tempfile.TemporaryDirectory(dir=BASE) as folder:
        root = Path(folder).resolve()/"fixture"
        root.mkdir()
        populate(root, name.split("/")[0])
        before = verify(root, name)
        check(before != "pass", "unmodified fixture passed")
        with session(node, root) as request:
            adapter = Adapter(root, request, ranges=ranges, search_summary=search_summary)
            _, record = run_trial(agent, bridge, tools, adapter, model, prompt, steps=32, limits=limits)
        after = verify(root, name)
        check({"mcp_"+t["name"] for t in tools} <= model.names, "incomplete tool catalog at model")
        return dict(task=name, before=before, after=after, server_errors=adapter.errors,
                    denied=adapter.denied, **record)


def score(rows):
    check(sorted(r["task"] for r in rows) == sorted(LOCK["tasks"]), "missing or duplicate samples")
    check(all(r["before"] in ("missing_directory", "fail") and r["after"] in ("missing_directory", "pass", "fail")
              for r in rows), "invalid checker result")
    return dict(total=len(rows), passed=sum(r["after"] == "pass" for r in rows),
                finished_and_passed=sum(r["after"] == "pass" and r["exit_code"] == 0 for r in rows),
                denied=sum(r["denied"] for r in rows), blocked=sum(r["blocked"] for r in rows),
                errors=sum(r["server_errors"] for r in rows), calls=sum(len(r["calls"]) for r in rows),
                tokens={k: sum(r["usage"][k] for r in rows) for k in ("input", "output", "cached")})


def metadata(agent, bridge, node, port, maximum=400, *, ranges=False, reuse_prefix=False, search_summary=False):
    _, limits, _ = write_profile(maximum)
    version = subprocess.check_output([node, "--version"], env=isolated(BASE), timeout=10).decode().strip()
    check(int(version[1:].split(".")[0]) >= 24, "Node 24 or newer required")
    return dict(schema="bfg.mcpmark.fs.v5", engine="llama.cpp", commit=LOCK["commit"], manifest=digest(PINS),
                search_summary=search_summary,
                read_text_range=ranges, reuse_prefix_after_first_generation=reuse_prefix,
                profile=profile(port), bfg=digest(agent), bridge=digest(bridge), node=version,
                node_sha256=digest(node), server=LOCK["server"], entry=digest(SERVER), argument_limits=limits,
                scripts={s: digest(ROOT/"scripts"/s) for s in
                         ["arena_mcp.py", "arena_mcpmark.py", "mcpmark_fs.py", "arena_tape.py"]})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prepare", action="store_true", help="download only the pinned public evaluation inputs")
    parser.add_argument("--agent", type=Path)
    parser.add_argument("--bridge", type=Path)
    parser.add_argument("--node", type=Path)
    parser.add_argument("--port", type=int)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--read-text-range", action="store_true", help="expose a character slice of an MCP text read")
    parser.add_argument("--search-summary", action="store_true", help="include match count in search results")
    parser.add_argument("--reuse-prefix", action="store_true", help="enable llama.cpp prefix reuse within a task")
    parser.add_argument("--write-argument-bytes", type=int, default=400,
                        help="include JSON overhead. Applies only to write_file and append_file")
    args = parser.parse_args()
    if args.prepare:
        prepare(download=True)
        return
    if not (args.out and args.node and args.agent and args.bridge and args.port):
        parser.error("provide --prepare or all five runtime arguments")
    check(not args.out.exists(), "choose a new report")
    prepare()
    agent, bridge, node = [f.resolve(strict=True) for f in (args.agent, args.bridge, args.node)]
    report = dict(metadata(agent, bridge, node, args.port, args.write_argument_bytes,
                           ranges=args.read_text_range, reuse_prefix=args.reuse_prefix,
                           search_summary=args.search_summary), rows=[])
    for name in LOCK["tasks"]:
        model = Model(port=args.port, reuse_prefix=args.reuse_prefix)
        row = run_case(agent, bridge, node, model, name, args.write_argument_bytes,
                       ranges=args.read_text_range, search_summary=args.search_summary)
        report["rows"].append(row)
        print(name, row["exit_code"], row["after"], len(row["calls"]), flush=True)
        if len(report["rows"]) < len(LOCK["tasks"]):
            with args.out.with_suffix(f".{len(report['rows'])}.partial").open("x", encoding="utf8") as f:
                json.dump(report, f)
    check(report["profile"] == profile(args.port), "engine profile changed")
    report["totals"] = score(report["rows"])
    with args.out.open("x", encoding="utf8") as f:
        json.dump(report, f, ensure_ascii=False, indent=2)
        f.write("\n")
    print(json.dumps(report["totals"]))


if __name__ == "__main__":
    main()
