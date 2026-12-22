#!/usr/bin/env python3
"""Measure the run time and peak memory of arf and rustfmt. See docs/testing.md.

  bench/run.py --arf ./arf                measure both, alternating, and compare
  bench/run.py --only rustfmt             measure the reference only
  bench/run.py --arf ./arf startup huge   selected workloads
"""
import argparse
import json
import os
import platform
import random
import shutil
import signal
import statistics
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "tests"))
import corpus  # noqa: E402
from lib import common, rustlex  # noqa: E402

DATA = HERE / ".cache"
EDITION = "2024"


# --- inputs ------------------------------------------------------------------------

def analyzer_files():
    """rust-analyzer files that can be formatted alone (rustfmt follows `mod x;`, so those files are excluded)."""
    c = next(c for c in corpus.CORPORA if c["name"] == "rust-analyzer")
    if not corpus.fetched(c):
        sys.exit("run tests/corpus.py first")
    for f in corpus.files(c):
        src = f.read_text()
        try:
            toks = [t.text for t in rustlex.tokenize(src) if t.kind != "comment"]
        except ValueError:  # test files with syntax errors
            continue
        if not any(a == "mod" and c == ";" for a, c in zip(toks, toks[2:])):
            yield src


def nest(open_, core, close, depth):
    return open_ * depth + core + close * depth


def generate(rustfmt):
    """Create the inputs of all workloads in bench/.cache. The contents are the same every time."""
    fmt = lambda s: common.run_rustfmt(rustfmt, s, {"edition": EDITION})  # noqa: E731
    good = []
    for src in analyzer_files():
        r, messy = fmt(src), rustlex.squash(src)
        # use only files whose formatted result is stable and that are accepted with line breaks removed
        if r.code == 0 and fmt(r.out).out == r.out and fmt(messy).code == 0:
            good.append((src, r.out, messy))
    good.sort(key=lambda x: len(x[0]))
    typical = min(good, key=lambda x: abs(x[0].count("\n") - 500))
    rng = random.Random(0)
    rng.shuffle(good)
    huge, size = [], 0
    for i, (src, _, _) in enumerate(good):
        part = f"mod m{i} {{\n{src}\n}}\n"
        if fmt(part).code == 0:
            huge.append(part)
            size += part.count("\n")
        if size >= 100_000:
            break
    fn = lambda body: f"fn main() {{\n{body}\n}}\n"  # noqa: E731
    single = {
        "startup": "fn  main( ) { return; }\n",
        "typical": typical[0],
        "huge": "".join(huge),
        "nested_blocks": fn(nest("if a { ", "b();", " }", 20)),
        "nested_calls": fn(nest("function(argument, ", "x", ")", 12) + ";"),
        "nested_closures": fn(nest("a.map(|x| { let y = 1; ", "x", " })", 10) + ";"),
        "nested_generics": "type T = " + nest("Vec<Option<", "u8", ">>", 12) + ";\n",
        "nested_matches": fn(nest("match x { A => 1, B => ", "2", " }", 10)),
        "deep_blocks": fn(nest("if a { ", "b();", " }", 500)),
        "deep_calls": fn(nest("f(", "x", ")", 500) + ";"),
        "long_binary": fn("let x = " + " + ".join(f"value_{i}" for i in range(5000)) + ";"),
        "long_chain": fn("x" + "".join(f".method_{i}(a, {i})" for i in range(2000)) + ";"),
        "long_array": "const A: &[u32] = &[" + ", ".join(str(i * 7919) for i in range(50_000)) + "];\n",
    }
    for name, src in single.items():
        d = DATA / name
        d.mkdir(parents=True)
        (d / "main.rs").write_text(src)
    for name, k in (("many_check", 1), ("many_write", 2)):
        d = DATA / name
        d.mkdir(parents=True)
        for i, texts in enumerate(good):
            (d / f"f{i:04}.rs").write_text(texts[k])
    (DATA / "ready").write_text(stamp())


def stamp():
    return json.dumps([Path(__file__).read_text(), (HERE.parent / "tests/corpus.toml").read_text()])


# workload: (description, runs, use --check)
WORKLOADS = {
    "startup": ("one file with only `fn main() { return; }`: startup cost", 30, False),
    "typical": ("one real file of about 500 lines", 20, False),
    "huge": ("one file of about 100,000 lines", 3, False),
    "many_check": ("--check on many formatted files", 3, True),
    "many_write": ("rewrite many files with line breaks removed", 3, False),
    "nested_blocks": ("if, 20 levels deep", 5, False),
    "nested_calls": ("function calls, 12 levels deep", 5, False),
    "nested_closures": ("methods with closures, 10 levels deep", 5, False),
    "nested_generics": ("generic arguments, 24 levels deep", 5, False),
    "nested_matches": ("match, 10 levels deep", 5, False),
    "deep_blocks": ("if, 500 levels deep: stack safety", 5, False),
    "deep_calls": ("function calls, 500 levels deep: stack safety", 5, False),
    "long_binary": ("addition with 5,000 terms", 5, False),
    "long_chain": ("method chain of 2,000 calls", 5, False),
    "long_array": ("array of 50,000 elements", 5, False),
}


# --- measurement ------------------------------------------------------------------------

def measure(cmd, cwd, timeout):
    """(seconds, peak memory in bytes, exit code). Seconds is None on timeout."""
    null = os.open(os.devnull, os.O_RDWR)
    start = time.perf_counter()
    pid = os.fork()
    if pid == 0:
        os.chdir(cwd)
        for fd in (0, 1, 2):
            os.dup2(null, fd)
        try:
            os.execv(cmd[0], cmd)
        finally:
            os._exit(127)
    late = []
    timer = threading.Timer(timeout, lambda: (late.append(1), os.kill(pid, signal.SIGKILL)))
    timer.start()
    _, status, usage = os.wait4(pid, 0)
    elapsed = time.perf_counter() - start
    timer.cancel()
    os.close(null)
    rss = usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
    return (None if late else elapsed), rss, os.waitstatus_to_exitcode(status)


def command(tool, path, name, check):
    if tool == "arf":
        return [*path, "format", *(["--check"] if check else []), "--edition", EDITION, "."]
    names = sorted(f.name for f in (DATA / name).glob("*.rs"))
    return [path[0], *(["--check"] if check else []), "--edition", EDITION, *names]


def bench(tools, name, timeout, scale):
    _, runs, check = WORKLOADS[name]
    runs = max(1, round(runs * scale))
    results = {t: {"times": [], "rss": 0, "output_lines": 0, "error": None} for t in tools}
    work = DATA / "work"
    for _ in range(runs):
        for tool, path in tools.items():  # alternate to even out changes in machine load
            r = results[tool]
            if r["error"]:
                continue
            shutil.rmtree(work, ignore_errors=True)
            shutil.copytree(DATA / name, work)
            seconds, rss, code = measure(command(tool, path, name, check), work, timeout)
            if seconds is None:
                r["error"] = f"timed out after {timeout} s"
            # 1 if a file differs from rustfmt's output; the amount of work is the same
            elif code and not (check and code == 1):
                r["error"] = f"exit code {code}"
            else:
                r["times"].append(seconds)
                r["rss"] = max(r["rss"], rss)
                r["output_lines"] = sum(f.read_bytes().count(b"\n") for f in work.glob("*.rs"))
    shutil.rmtree(work, ignore_errors=True)
    return results


def ms(r):
    return r["error"] or f"{statistics.median(r['times']) * 1000:.1f} ms (min {min(r['times']) * 1000:.1f})"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("workloads", nargs="*", metavar="WORKLOAD", help=" ".join(WORKLOADS))
    ap.add_argument("--arf", help="binary under test (default: $ARF, then arf from PATH)")
    ap.add_argument("--only", choices=["arf", "rustfmt"])
    ap.add_argument("--timeout", type=float, default=30)
    ap.add_argument("--scale", type=float, default=1, help="multiplier for the number of runs")
    ap.add_argument("--save", metavar="FILE", help="save the results as JSON")
    args = ap.parse_args()
    names = args.workloads or list(WORKLOADS)
    if bad := set(names) - WORKLOADS.keys():
        ap.error(f"unknown workload: {bad}")

    rustfmt = common.find_rustfmt()
    if not rustfmt:
        sys.exit(f"the reference rustfmt (Rust {common.RUST_VERSION}) is required")
    if not (DATA / "ready").exists() or (DATA / "ready").read_text() != stamp():
        print("generating inputs…", file=sys.stderr)
        shutil.rmtree(DATA, ignore_errors=True)
        generate(rustfmt)
    tools = {}
    if args.only != "rustfmt":
        tools["arf"] = common.resolve_arf(args.arf)
    if args.only != "arf":
        tools["rustfmt"] = [rustfmt]

    out = {"machine": f"{platform.platform()} / {os.cpu_count()} CPU", "rustfmt": common.RUSTFMT_VERSION,
           "load_at_start": os.getloadavg()[0], "workloads": {}}
    for name in names:
        files = list((DATA / name).glob("*.rs"))
        n = sum(f.read_bytes().count(b"\n") for f in files)
        print(f"{name}: {WORKLOADS[name][0]} ({len(files)} files, {n:,} lines, "
              f"{sum(f.stat().st_size for f in files) / 1024:,.0f} KiB)")
        results = bench(tools, name, args.timeout, args.scale)
        for tool, r in results.items():
            print(f"  {tool:8} {ms(r):34} peak {r['rss'] / 2**20:.1f} MiB, output {r['output_lines']:,} lines")
        if len(results) == 2 and not any(r["error"] for r in results.values()):
            a, b = (statistics.median(results[t]["times"]) for t in ("arf", "rustfmt"))
            print(f"  arf is {b / a:.2f}x as fast as rustfmt")
        out["workloads"][name] = {"files": len(files), "lines": n, **results}
    if args.save:
        Path(args.save).write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    main()
