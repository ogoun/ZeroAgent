"""Offline spelling probe for the 2026-12-25 comparison. Python 3.10+ and Git."""

from collections import Counter, defaultdict
from functools import lru_cache
import hashlib
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
REVISION = "a4539bdca309f8daa18858417cd07d36fc21e714"


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def corpus():
    paths = (
        git(
            "ls-tree",
            "-r",
            "-z",
            "--name-only",
            REVISION,
            "--",
            "README.md",
            "README.ru.md",
            "docs",
        )
        .decode()
        .split("\0")
    )
    paths = [p for p in paths if p.endswith(".md")]
    counts = Counter()
    digest = hashlib.sha256()
    for path in sorted(paths):
        body = git("show", REVISION + ":" + path)
        digest.update(path.encode() + b"\0" + hashlib.sha256(body).digest())
        counts.update(
            set(
                re.findall(
                    r"\b(?:[a-z]{4,20}|[а-яё]{4,20})\b",
                    body.decode("utf-8-sig").lower(),
                )
            )
        )
    print("documents", len(paths), "sha256", digest.hexdigest())
    return counts


def similarity(a, b):
    # Bit-parallel LCS length, normalized by the sum of word lengths.
    masks = {}
    for i, char in enumerate(a):
        masks[char] = masks.get(char, 0) | (1 << i)
    state = 0
    for char in b:
        x = masks.get(char, 0) | state
        state = x & ~(x - ((state << 1) | 1))
    return 2 * state.bit_count() / (len(a) + len(b))


def one_edit(a, b):
    if len(a) > len(b):
        a, b = b, a
    if len(b) - len(a) > 1:
        return False
    i = next((i for i in range(len(a)) if a[i] != b[i]), len(a))
    if len(a) < len(b):
        return a[i:] == b[i + 1 :]
    if i == len(a):
        return False
    if a[i + 1 :] == b[i + 1 :]:
        return True
    return a[i : i + 2] == b[i : i + 2][::-1] and a[i + 2 :] == b[i + 2 :]


def mutations(word):
    seed = int(hashlib.sha256(word.encode()).hexdigest()[:8], 16)
    swaps = [i for i in range(len(word) - 1) if word[i] != word[i + 1]]
    if swaps:
        i = swaps[seed % len(swaps)]
        yield word[:i] + word[i : i + 2][::-1] + word[i + 2 :]
    if len(word) > 4:
        i = seed % len(word)
        yield word[:i] + word[i + 1 :]


def probe(counts, language):
    vocabulary = {
        w: n for w, n in counts.items() if w.isascii() == (language == "Latin")
    }
    common = {w for w, n in vocabulary.items() if n >= 2}
    index = defaultdict(list)
    for word in sorted(common):
        for size in (1, 2):
            index[word[:size]].append(word)

    @lru_cache(maxsize=None)
    def suggest(query):
        if query in common:
            return None, None
        first = None
        neighbors = set()
        for prefix in dict.fromkeys([query[:2], query[:2][::-1], query[:1]]):
            candidates = []
            for word in index[prefix]:
                if abs(len(query) - len(word)) > 2:
                    continue
                if one_edit(query, word):
                    neighbors.add(word)
                if first is None:
                    score = similarity(query, word)
                    if score >= 0.82:
                        candidates.append((-score, word))
            if first is None and candidates:
                top = sorted(candidates)[:8]
                first = min(
                    top, key=lambda x: (x[0], -min(vocabulary[x[1]], 64), x[1])
                )[1]
        unique = next(iter(neighbors)) if len(neighbors) == 1 else None
        return first, unique

    positives = [
        (q, w) for w in sorted(common) for q in mutations(w) if q not in vocabulary
    ]
    negatives = sorted(set(vocabulary) - common)
    print(
        language,
        "common",
        len(common),
        "mutations",
        len(positives),
        "held out",
        len(negatives),
    )
    for k, method in enumerate(["LCS", "unique-edit"]):
        answers = [(suggest(q)[k], w) for q, w in positives]
        right = sum(a == w for a, w in answers)
        wrong = sum(a is not None and a != w for a, w in answers)
        offered = sum(suggest(q)[k] is not None for q in negatives)
        print(
            method,
            "right",
            right,
            "wrong",
            wrong,
            "abstain",
            len(answers) - right - wrong,
            "offered on held out",
            offered,
        )


if __name__ == "__main__":
    data = corpus()
    for lang in ("Cyrillic", "Latin"):
        probe(data, lang)
