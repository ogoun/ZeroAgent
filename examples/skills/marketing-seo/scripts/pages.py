"""Inspect a local page export without opening any URLs."""
import argparse
import csv
from collections import defaultdict
import io
import json
import re
import sys
import unicodedata


def inspect(text, action, field=None):
    rows = csv.reader(io.StringIO(text, newline=""), strict=True)
    if next(rows, []) != ["id", "title", "description", "canonical"]:
        raise ValueError
    seen, missing, targets = set(), [], {}
    groups = defaultdict(list)
    for page, title, description, target in rows:
        if len(seen) >= 5000 or page in seen:
            raise ValueError
        for key in [page, target] if target else [page]:
            if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,47}", key):
                raise ValueError
        seen.add(page)
        if target:
            targets[page] = target
        text = title if field == "title" else description
        key = " ".join(unicodedata.normalize("NFC", text).casefold().split())
        if key:
            groups[key].append(page)
        else:
            missing.append(page)
    if not seen:
        raise ValueError
    if action == "canonical":
        return {p: t for p, t in targets.items() if t not in seen}
    if action == "missing":
        return missing
    return [pages for pages in groups.values() if len(pages) > 1]


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("canonical")
    for action in ("missing", "duplicates"):
        sub.add_parser(action, allow_abbrev=False).add_argument(
            "--field", choices=("title", "description"), required=True)
    args = parser.parse_args()
    try:
        raw = sys.stdin.buffer.read(1_048_577)
        if len(raw) > 1_048_576 or b"\0" in raw:
            raise ValueError
        print(json.dumps(inspect(raw.decode("utf-8-sig"), args.action, args.field if args.action != "canonical" else None)))
    except (ValueError, csv.Error):
        parser.exit(2, "Expected CSV id,title,description,canonical with 1..5000 unique page IDs (1 MiB max).\n")


if __name__ == "__main__":
    main()
