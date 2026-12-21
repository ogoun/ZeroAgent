"""Index the user's own experience by explicit requirement IDs."""
import argparse
import json
import re
import sys


def unique_fields(pairs):
    data = dict(pairs)
    if len(data) != len(pairs):
        raise ValueError
    return data


def load():
    raw = sys.stdin.buffer.read(1_048_577)
    if len(raw) > 1_048_576:
        raise ValueError
    return json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique_fields)


def identifier(value):
    if not isinstance(value, str) or not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.+-]{0,47}", value):
        raise ValueError
    return value


def skills(values):
    if not isinstance(values, list) or len(values) > 256:
        raise ValueError
    if len({identifier(v) for v in values}) != len(values):
        raise ValueError
    return values


def index(data):
    if not isinstance(data, dict) or set(data) != {"required", "optional", "projects"}:
        raise ValueError
    wanted = skills(data["required"]) + skills(data["optional"])
    if not wanted or len(set(wanted)) != len(wanted):
        raise ValueError
    projects = data["projects"]
    if not isinstance(projects, list) or len(projects) > 512:
        raise ValueError
    by_skill = {key: [] for key in wanted}
    seen = set()
    links = 0
    for project in projects:
        if not isinstance(project, dict) or set(project) != {"id", "skills"}:
            raise ValueError
        key = identifier(project["id"])
        if key in seen:
            raise ValueError
        seen.add(key)
        for skill in skills(project["skills"]):
            links += 1
            if links > 4096:
                raise ValueError
            if skill in by_skill:
                by_skill[skill].append(key)
    return by_skill


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("coverage")
    sub.add_parser("gaps", allow_abbrev=False).add_argument(
        "--level", choices=("required", "optional"), required=True)
    sub.add_parser("examples", allow_abbrev=False).add_argument("--skill", required=True)
    args = parser.parse_args()
    try:
        data = load()
        matches = index(data)
        if args.action == "examples":
            result = matches[args.skill]
        elif args.action == "gaps":
            result = [s for s in data[args.level] if not matches[s]]
        else:
            result = matches
        print(json.dumps(result))
    except (ValueError, RecursionError, KeyError):
        parser.exit(2, "Check required, optional, projects and unique IDs. Use one listed skill and up to 1 MiB.\n")


if __name__ == "__main__":
    main()
