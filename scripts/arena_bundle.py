"""Freeze a synthetic Windows arena run and replay it without the original folder."""
import argparse
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import re
import tempfile

import arena
import arena_portable
import arena_restore as archive
from arena_metrics import require, unique
from arena_pair import SIDES
from arena_tape import digest, encode
import windows_arena as suite

FORMAT = "bfg.arena.bundle.v1"
MAX_BYTES = 128 << 20


def inventory(folder, proof):
    key, cfg = proof["key"], proof["config"]
    require(isinstance(key, str) and re.fullmatch("[0-9a-f]{64}", key) and key == digest(cfg))
    require(isinstance(folder, str) and re.fullmatch(key[:12] + "-[a-z0-9_]{8}", folder))
    require(cfg["suite"] == "windows-read-v2" and sorted(cfg["strata"]) == sorted(suite.CASES))
    require(type(cfg["k"]) is int and 1 <= cfg["k"] <= 100)
    yield from ("config.json", "report.json", "controls.json", "proof.json")
    for i in range(len(suite.CASES)*cfg["k"]):
        yield f"{i:04d}.json"
        for side in SIDES:
            for name in ("trajectory", "tape"):
                yield f"{i:04d}-{side}/{name}.json"


def pack(folder, destination):
    root = arena.ROOT.resolve(strict=True)
    require(folder.resolve(strict=True) == folder.absolute() and folder.parent.resolve() == root)
    folder = folder.resolve(strict=True)
    proof = archive.read(folder, "proof.json")
    restored = archive.restore(proof["key"], proof, root)
    require(folder.resolve() == archive.snapshot(proof["key"], root, proof["pairs"]))
    files = {name: archive.read(folder.resolve(), name) for name in inventory(folder.name, proof)}
    payload = encode(dict(schema=FORMAT, folder=folder.name, files=files))
    require(len(payload) <= MAX_BYTES)
    key = hashlib.sha256(payload).hexdigest()
    with destination.open("xb") as f:
        f.write(payload)
    return dict(bundle=key, key=proof["key"], pairs=proof["pairs"], files=len(files),
                size=len(payload), verified=restored["verified"], scores=restored["scores"])


def decode(payload, key):
    require(len(payload) <= MAX_BYTES and hashlib.sha256(payload).hexdigest() == key)
    data = json.loads(payload, object_pairs_hook=unique)
    require(set(data) == {"schema", "folder", "files"} and data["schema"] == FORMAT)
    files = data["files"]
    require(isinstance(files, dict) and "proof.json" in files)
    names = list(inventory(data["folder"], files["proof.json"]))
    require(set(files) == set(names) and files["report.json"]["folder"] == data["folder"])
    return data["folder"], files, names


@contextmanager
def unpack(path, key):
    with path.open("rb") as stream:
        folder, files, names = decode(stream.read(MAX_BYTES+1), key)
    arena.ROOT.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(prefix="restore-", dir=arena.ROOT) as tmp:
        source = Path(tmp).resolve()
        dest = source / folder
        dest.mkdir()
        # Paths come only from the fixed inventory, never from a trajectory or a user prompt.
        for name in names:
            target = dest / name
            target.parent.mkdir(exist_ok=True)
            arena.write(target, files[name])
        proof = archive.local_proof(dest, source)
        require(digest(proof) == digest(files["proof.json"]))
        yield source, proof


def verify(path, key, *, agents=None, artifacts=None, replay=False):
    require(not (replay or artifacts) or agents)
    with unpack(path, key) as (source, proof):
        result = archive.restore(proof["key"], proof, source)
        if agents:
            require(set(agents) == set(SIDES))
            require(all(arena.sha(agents[s]) == proof["config"]["agents"][s] for s in SIDES))
        if artifacts:
            verified = archive.verify_files(proof["config"], agents, artifacts)
            result["files"] = verified
        if replay:
            played = arena_portable.portable(proof, agents, source=source)
            require(all(result[name] == played[name] for name in ("scores", "verified", "passed", "pairs")))
            result["replay"] = played
        result.update(bundle=key, verifier=arena.sha(Path(__file__)))
        return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--pack", type=Path, help="directory with verified proof.json")
    source.add_argument("--bundle", type=Path, help="offline arena JSON, no executables")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--sha256", help="bundle hash from a trusted source")
    parser.add_argument("--replay", action="store_true", help="run both explicitly supplied binaries")
    parser.add_argument("--artifact", type=Path, action="append", default=[])
    for side in SIDES:
        parser.add_argument("--"+side, type=Path)
    args = parser.parse_args()
    binaries = {s: getattr(args, s).resolve(strict=True) for s in SIDES if getattr(args, s)}
    if args.pack:
        if not args.out or args.sha256 or args.replay or binaries or args.artifact:
            parser.error("use --pack with only --out")
        result = pack(args.pack, args.out)
    else:
        if not args.sha256 or args.out or (binaries or args.replay or args.artifact) and len(binaries) != 2:
            parser.error("provide --bundle and --sha256, plus both binaries for execution or artifact checks")
        result = verify(args.bundle, args.sha256, agents=binaries, artifacts=args.artifact, replay=args.replay)
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
