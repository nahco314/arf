#!/usr/bin/env python3
"""Thin adapter that fits rustfmt to arf's CLI contract (docs/cli.md). Used to check the suite itself.

RUSTFMT      path of the rustfmt to use (default: rustfmt from PATH)
ARF_MUTANT   how to break it on purpose. tests/selfcheck.py verifies that each breakage is detected
"""
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

RUSTFMT = os.environ.get("RUSTFMT", "rustfmt")
MUTANT = os.environ.get("ARF_MUTANT", "")
KEYS = {"max_width", "tab_spaces", "hard_tabs", "edition", "style_edition"}


def fail(msg):
    print(msg, file=sys.stderr)
    sys.exit(2)


def file_config(start):
    for d in [start, *start.parents]:
        for name in ("rustfmt.toml", ".rustfmt.toml"):
            if (d / name).is_file():
                cfg = tomllib.loads((d / name).read_text())
                for k in cfg.keys() - KEYS:
                    print(f"warning: {d / name}: unsupported key `{k}` ignored", file=sys.stderr)
                return {k: v for k, v in cfg.items() if k in KEYS}
    return {}


def fmt(src, cfg, label):
    cfg = {"edition": "2024", **cfg}
    cfg.setdefault("style_edition", cfg["edition"])
    if MUTANT == "off_by_one":
        cfg["max_width"] = int(cfg.get("max_width", 100)) - 1
    if MUTANT == "ignore_style_edition":
        cfg["style_edition"] = "2015"
    args = [RUSTFMT, "--config-path", "/dev/null", "--edition", str(cfg.pop("edition")),
            "--style-edition", str(cfg.pop("style_edition"))]
    if cfg:
        args += ["--config", ",".join(f"{k}={str(v).lower()}" for k, v in cfg.items())]
    p = subprocess.run(args, input=src, capture_output=True)
    if p.returncode:
        m = re.search(rb"--> <stdin>:(\d+):(\d+)", p.stderr)
        pos = f"{int(m[1])}:{int(m[2])}" if m else "1:1"
        print(f"{label}:{pos}: {p.stderr.decode(errors='replace').splitlines()[0]}", file=sys.stderr)
        return None
    out = p.stdout
    if b"\r\n" in src and b"\r\n" not in out:
        out = out.replace(b"\n", b"\r\n")
    if MUTANT == "drop_comment":
        out = re.sub(rb"(?m)^\s*//[^/!\n].*\n", b"", out, count=1)
    if MUTANT == "drop_token":
        out = out.replace(b"mut ", b"", 1)
    if MUTANT == "unstable" and not src.endswith(b"\n\n"):
        out += b"\n"
    if MUTANT == "give_up":
        out = src
    return out


def main(argv):
    if not argv or argv.pop(0) != "format":
        fail("usage: arf format [--check] [--edition E] [--style-edition E] [--config K=V,...] <PATH>...|-")
    check, cli, paths = False, {}, []
    while argv:
        a = argv.pop(0)
        if a == "--check":
            check = True
        elif a in ("--edition", "--style-edition", "--config") and argv:
            v = argv.pop(0)
            pairs = [kv.partition("=")[::2] for kv in v.split(",")] if a == "--config" else [(a[2:].replace("-", "_"), v)]
            for k, x in pairs:
                if k not in KEYS or not x:
                    fail(f"unknown config `{k}`")
                cli[k] = x
        elif a != "-" and a.startswith("-"):
            fail(f"unknown option {a}")
        else:
            paths.append(a)
    if not paths or "-" in paths and len(paths) > 1:
        fail("usage: give one or more paths, or - alone")

    if paths == ["-"]:
        src = sys.stdin.buffer.read()
        out = fmt(src, {**file_config(Path.cwd()), **cli}, "<stdin>")
        if out is None:
            return 2
        if check:
            return int(out != src)
        sys.stdout.buffer.write(out)
        return 0

    files, error, dirty = [], False, False
    for p in map(Path, paths):
        if p.is_dir():
            for d, dirs, names in os.walk(p):
                dirs[:] = sorted(x for x in dirs if x != "target" and not x.startswith("."))
                files += [Path(d, n) for n in sorted(names) if n.endswith(".rs") and not n.startswith(".")]
        else:
            files.append(p)
    for f in files:
        try:
            src = f.read_bytes()
            src.decode()
        except (OSError, UnicodeDecodeError) as e:
            print(f"{f}: {e}", file=sys.stderr)
            error = True
            continue
        out = fmt(src, {**file_config(f.resolve().parent), **cli}, f)
        if out is None:
            error = True
            if MUTANT == "clobber":
                f.write_bytes(b"")
        elif out != src or MUTANT == "always_write":
            dirty = True
            if check:
                print(f)
            else:
                f.write_bytes(out)
    return 2 if error else int(check and dirty)


if __name__ == "__main__":
    code = main(sys.argv[1:])
    sys.exit(0 if MUTANT == "exit_zero" else code)
