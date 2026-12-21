"""Content-addressed recovery for trusted synthetic arena runs. No network or model server."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import tempfile

import arena
import arena_bundle as bundle
import arena_restore as archive
import arena_portable
from arena_metrics import require
from arena_pair import SIDES


def object_path(store, sha):
    require(isinstance(sha, str) and re.fullmatch("[0-9a-f]{64}", sha))
    root = store.resolve(strict=True)
    require(root.is_dir())
    obj = root/sha
    require(not obj.is_symlink() and obj.resolve() == obj)
    return obj


def checked_copy(source, dest, sha):
    """Stream into a private file, then publish by exclusive link, never replace."""
    require(source.is_file())
    h = hashlib.sha256()
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        staged = Path(tmp)/"data"
        with source.open("rb") as src, staged.open("xb") as dst:
            while chunk := src.read(4 << 20):
                h.update(chunk)
                dst.write(chunk)
        require(h.hexdigest() == sha)
        dest.hardlink_to(staged)


def put(store, sha, source):
    dest = object_path(store, sha)
    if dest.exists():
        require(dest.is_file() and arena.sha(dest) == sha)
        return 0
    checked_copy(source, dest, sha)
    return dest.stat().st_size


def entries(cfg):
    """Only constrained, non-overlapping labels can become export paths."""
    require(set(cfg["agents"]) == set(SIDES))
    for side in SIDES:
        yield f"agents/{side}/bfg.exe", cfg["agents"][side]
    scripts = cfg["scripts"]
    require(set(scripts) == set(arena.tools()))
    for name in sorted(scripts):
        yield "scripts/"+name+".py", scripts[name]
    runtime = cfg["runtime"]
    require(runtime and len(runtime) == len({name.casefold() for name in runtime}))
    for name, sha in runtime.items():
        require(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_. -]{0,159}", name)
                and not name.endswith((" ", "."))
                and not re.fullmatch(r"(?i:con|prn|aux|nul|com\d|lpt\d)", name.split(".")[0].rstrip()))
        yield "runtime/"+name, sha


def save(store, path, key, agents, artifacts):
    require(set(agents) == set(SIDES))
    store.mkdir(exist_ok=True, parents=True)
    object_path(store, key)
    bundle.verify(path, key)
    with bundle.unpack(path, key) as (_, proof):
        cfg = proof["config"]
        sources = {f"agents/{side}/bfg.exe": agents[side] for side in SIDES}
        sources.update({"scripts/"+s+".py": Path(__file__).with_name(s+".py") for s in arena.tools()})
        sources.update({"runtime/"+p.name: p for p in artifacts})
        files = dict(entries(cfg))
        require(files.keys() == sources.keys() and len(artifacts) == len(cfg["runtime"]))
        added = 0
        used = set()
        for name, sha in files.items():
            src = sources[name]
            if sha in used or object_path(store, sha).exists():
                require(src.is_file() and arena.sha(src) == sha)
            if sha not in used:
                added += put(store, sha, src)
                used.add(sha)
        # A partial save is never discoverable by its recovery key.
        added += put(store, key, path)
        return dict(recovery=key, key=proof["key"], pairs=proof["pairs"],
                    objects=len(used | {key}), added_bytes=added)


def recover(store, key, *, output=None, replay=False):
    path = object_path(store, key)
    require(path.is_file())
    with bundle.unpack(path, key) as (source, proof):
        cfg = proof["config"]
        files = dict(entries(cfg))
        verified = set()
        for sha in files.values():
            if sha not in verified:
                obj = object_path(store, sha)
                require(obj.is_file() and arena.sha(obj) == sha)
                verified.add(sha)
        if output is not None:
            output.mkdir()
            for name, sha in files.items():
                dest = output/name
                dest.parent.mkdir(parents=True, exist_ok=True)
                checked_copy(object_path(store, sha), dest, sha)
            checked_copy(path, output/"experiment.bundle.json", key)
            arena.write(output/"config.json", cfg)
        # An old snapshot may be exported for inspection after the suite has changed.
        # Never import Python from the store or automatically execute its profiles.
        match = cfg["scripts"] == arena.tools()
        result = dict(recovery=key, key=proof["key"], pairs=proof["pairs"],
                      objects=len(verified | {key}), scripts_match=match,
                      exported=output is not None, environment=archive_environment(cfg))
        if not match:
            require(output is not None and not replay)
            return result
        score = archive.restore(proof["key"], proof, source)
        result["verification"] = score
        if replay:
            with tempfile.TemporaryDirectory(dir=arena.ROOT) as temp:
                agents = {}
                for side in SIDES:
                    sha = cfg["agents"][side]
                    agent = Path(temp)/side/"bfg.exe"
                    agent.parent.mkdir()
                    checked_copy(object_path(store, sha), agent, sha)
                    agent.chmod(0o700)
                    agents[side] = agent
                played = arena_portable.portable(proof, agents, source=source)
                require(all(score[k] == played[k] for k in ("scores", "verified", "passed", "pairs")))
                result["replay"] = played
        return result


def archive_environment(cfg):
    import platform
    from datetime import datetime, timezone
    return {k: v == cfg[k] for k, v in dict(os=platform.platform(), cpu=platform.machine(),
            python=platform.python_version(), utc_day=datetime.now(timezone.utc).date().isoformat()).items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--store", type=Path, default=arena.ROOT/"objects")
    sub = parser.add_subparsers(dest="action", required=True)
    add = sub.add_parser("save", help="copy all dependencies into a private store")
    add.add_argument("--bundle", type=Path, required=True)
    add.add_argument("--sha256", required=True, help="trusted bundle SHA-256")
    for side in SIDES:
        add.add_argument("--"+side, type=Path, required=True)
    add.add_argument("--artifact", type=Path, action="append", required=True)
    get = sub.add_parser("recover", help="check the snapshot by its full trusted recovery key")
    get.add_argument("key")
    get.add_argument("--out", type=Path, help="export exact inputs into a new folder for inspection")
    get.add_argument("--replay", action="store_true", help="explicitly run both trusted agents on the saved tape")
    args = parser.parse_args()
    if args.action == "save":
        result = save(args.store, args.bundle, args.sha256,
                      {side: getattr(args, side) for side in SIDES}, args.artifact)
    else:
        result = recover(args.store, args.key, output=args.out, replay=args.replay)
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
