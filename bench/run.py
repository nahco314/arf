#!/usr/bin/env python3
"""arf と rustfmt の実行時間とピークメモリを測る。説明は docs/testing.md。

  bench/run.py --arf ./arf                両方を交互に測って比べる
  bench/run.py --only rustfmt             基準だけ測る
  bench/run.py --arf ./arf startup huge   種目を選ぶ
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


# --- 入力 --------------------------------------------------------------------------

def analyzer_files():
    """単独で整形できる rust-analyzer のファイル（rustfmt は `mod x;` の先を読みに行くため除く）。"""
    c = next(c for c in corpus.CORPORA if c["name"] == "rust-analyzer")
    if not corpus.fetched(c):
        sys.exit("先に tests/corpus.py を実行してください")
    for f in corpus.files(c):
        src = f.read_text()
        try:
            toks = [t.text for t in rustlex.tokenize(src) if t.kind != "comment"]
        except ValueError:  # 構文エラーのテスト用ファイル
            continue
        if not any(a == "mod" and c == ";" for a, c in zip(toks, toks[2:])):
            yield src


def nest(open_, core, close, depth):
    return open_ * depth + core + close * depth


def generate(rustfmt):
    """全種目の入力を bench/.cache に作る。中身は毎回同じになる。"""
    fmt = lambda s: common.run_rustfmt(rustfmt, s, {"edition": EDITION})  # noqa: E731
    good = []
    for src in analyzer_files():
        r, messy = fmt(src), rustlex.squash(src)
        # 整形結果が安定していて、崩しても受理されるものだけを使う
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


# 種目: (説明, 回数, --check か)
WORKLOADS = {
    "startup": ("`fn main() { return; }` だけの 1 ファイル。起動コスト", 30, False),
    "typical": ("約 500 行の実在ファイル 1 つ", 20, False),
    "huge": ("約 10 万行の 1 ファイル", 3, False),
    "many_check": ("整形済みの多数のファイルを --check", 3, True),
    "many_write": ("改行を崩した多数のファイルを書き換え", 3, False),
    "nested_blocks": ("if を 20 段", 5, False),
    "nested_calls": ("関数呼び出しを 12 段", 5, False),
    "nested_closures": ("クロージャ付きメソッドを 10 段", 5, False),
    "nested_generics": ("型引数を 24 段", 5, False),
    "nested_matches": ("match を 10 段", 5, False),
    "deep_blocks": ("if を 500 段。スタックの耐性", 5, False),
    "deep_calls": ("関数呼び出しを 500 段。スタックの耐性", 5, False),
    "long_binary": ("5,000 項の足し算", 5, False),
    "long_chain": ("2,000 個のメソッドチェーン", 5, False),
    "long_array": ("5 万要素の配列", 5, False),
}


# --- 計測 --------------------------------------------------------------------------

def measure(cmd, cwd, timeout):
    """(秒, ピークメモリのバイト数, 終了コード)。時間切れなら秒は None。"""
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
        for tool, path in tools.items():  # 交互に測り、マシンの負荷の変動を均す
            r = results[tool]
            if r["error"]:
                continue
            shutil.rmtree(work, ignore_errors=True)
            shutil.copytree(DATA / name, work)
            seconds, rss, code = measure(command(tool, path, name, check), work, timeout)
            if seconds is None:
                r["error"] = f"{timeout} 秒で打ち切り"
            # rustfmt の出力と違うファイルがあれば 1 になる。仕事の量は変わらない
            elif code and not (check and code == 1):
                r["error"] = f"終了コード {code}"
            else:
                r["times"].append(seconds)
                r["rss"] = max(r["rss"], rss)
                r["output_lines"] = sum(f.read_bytes().count(b"\n") for f in work.glob("*.rs"))
    shutil.rmtree(work, ignore_errors=True)
    return results


def ms(r):
    return r["error"] or f"{statistics.median(r['times']) * 1000:.1f} ms (最小 {min(r['times']) * 1000:.1f})"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("workloads", nargs="*", metavar="種目", help=" ".join(WORKLOADS))
    ap.add_argument("--arf", help="対象のバイナリ（省略時は環境変数 ARF、PATH の arf の順）")
    ap.add_argument("--only", choices=["arf", "rustfmt"])
    ap.add_argument("--timeout", type=float, default=30)
    ap.add_argument("--scale", type=float, default=1, help="繰り返し回数の倍率")
    ap.add_argument("--save", metavar="FILE", help="結果を JSON で保存する")
    args = ap.parse_args()
    names = args.workloads or list(WORKLOADS)
    if bad := set(names) - WORKLOADS.keys():
        ap.error(f"不明な種目: {bad}")

    rustfmt = common.find_rustfmt()
    if not rustfmt:
        sys.exit(f"基準の rustfmt（Rust {common.RUST_VERSION}）が要ります")
    if not (DATA / "ready").exists() or (DATA / "ready").read_text() != stamp():
        print("入力を生成しています…", file=sys.stderr)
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
        print(f"{name}: {WORKLOADS[name][0]}（{len(files)} ファイル、{n:,} 行、"
              f"{sum(f.stat().st_size for f in files) / 1024:,.0f} KiB）")
        results = bench(tools, name, args.timeout, args.scale)
        for tool, r in results.items():
            print(f"  {tool:8} {ms(r):34} ピーク {r['rss'] / 2**20:.1f} MiB、出力 {r['output_lines']:,} 行")
        if len(results) == 2 and not any(r["error"] for r in results.values()):
            a, b = (statistics.median(results[t]["times"]) for t in ("arf", "rustfmt"))
            print(f"  arf は rustfmt の {b / a:.2f} 倍の速さ")
        out["workloads"][name] = {"files": len(files), "lines": n, **results}
    if args.save:
        Path(args.save).write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    main()
