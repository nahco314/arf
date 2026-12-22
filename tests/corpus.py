#!/usr/bin/env python3
"""Fetch the commits in corpus.toml into tests/.cache/corpus/<name>. Does nothing for those already fetched."""
import subprocess
import sys
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE / ".cache" / "corpus"
CORPORA = tomllib.loads((HERE / "corpus.toml").read_text())["corpus"]


def _stamp(c):
    return ROOT / c["name"] / ".git" / "arf-commit"


def fetched(c):
    return _stamp(c).exists() and _stamp(c).read_text() == c["commit"] + repr(c["paths"])


def files(c):
    """.rs files, excluding symlinks, in path order."""
    base = ROOT / c["name"]
    return sorted(p for top in c["paths"] for p in (base / top).rglob("*.rs")
                  if p.is_file() and not p.is_symlink())


def fetch(c):
    dest = ROOT / c["name"]
    dest.mkdir(parents=True, exist_ok=True)

    def git(*args):
        subprocess.run(["git", "-C", str(dest), "-c", "core.hooksPath=/dev/null",
                        "-c", "core.autocrlf=false", *args], check=True)

    git("init", "-q")
    git("sparse-checkout", "set", "--no-cone", *(f"/{p}/" for p in c["paths"]))
    git("fetch", "-q", "--depth", "1", "--filter=blob:none", c["repo"], c["commit"])
    # lazy blob fetching needs an origin
    git("config", "remote.origin.url", c["repo"])
    git("config", "remote.origin.promisor", "true")
    git("config", "remote.origin.partialclonefilter", "blob:none")
    git("checkout", "-q", "--force", "FETCH_HEAD")
    _stamp(c).write_text(c["commit"] + repr(c["paths"]))


if __name__ == "__main__":
    for c in CORPORA:
        if sys.argv[1:] and c["name"] not in sys.argv[1:]:
            continue
        if not fetched(c):
            fetch(c)
        print(f"{c['name']}: {len(files(c))} files @ {c['commit'][:12]}")
