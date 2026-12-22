#!/usr/bin/env python3
"""CLI-level tests for arf. See docs/testing.md for the specification and usage.

  tests/run.py --arf ./arf                  all divisions
  tests/run.py --arf ./arf better cli       selected divisions
  tests/run.py --arf ./arf --no-corpus      in-repository cases only (no rustfmt needed, no match rate)
  tests/run.py oracle [--bless]             check the expectations against the reference rustfmt (no arf needed)
"""
import argparse
import os
import re
import sys
import textwrap
import time
import tomllib
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from lib import common, rustlex  # noqa: E402
from lib.common import run_arf, run_rustfmt, show_diff  # noqa: E402

DIVISIONS = ["cli", "parity", "safety", "better"]


class Report:
    def __init__(self, verbose):
        self.verbose, self.ok, self.failed, self.stats = verbose, Counter(), defaultdict(list), Counter()

    def add(self, division, name, problem):
        if problem is None:
            self.ok[division] += 1
        else:
            self.failed[division].append(name)
            if len(self.failed[division]) <= self.verbose:
                print(f"FAIL {division}: {name}\n{problem}\n")

    def finish(self, divisions):
        for k, v in sorted(self.stats.items()):
            print(f"  {k}: {v}")
        for d in divisions:
            bad, total = len(self.failed[d]), len(self.failed[d]) + self.ok[d]
            print(f"{d:7} {total - bad}/{total}" + (f"  {bad} failed" if bad else ""))
        return 1 if any(self.failed.values()) else 0


def failure(r):
    return f"exit code {r.code}: {r.err.strip()[:500]}"


# --- parity / safety ------------------------------------------------------------

class Score:
    """Line match rate, defined in docs/testing.md."""

    def __init__(self):
        self.files = self.exact = self.same = self.total = self.intended = 0

    def add(self, other):
        for k, v in vars(other).items():
            setattr(self, k, getattr(self, k) + v)

    def row(self, name):
        pct = lambda n, d: f"{100 * n / d:7.3f}%" if d else "      - "  # noqa: E731
        return (f"  {name:14} {self.files:5} {pct(self.exact, self.files)}  {self.total:7} "
                f"{pct(self.same, self.total)}  {pct(self.same + self.intended, self.total)}")


def lines(chunk):
    return sum(1 for x in chunk if x.strip())


def compare(case, out, devs):
    """(Score, [(kind, reason, rustfmt side, arf side, line number)], entries used)"""
    score, found, used = Score(), [], set()
    want, have = case.expected.splitlines(True), out.splitlines(True)
    score.files, score.exact, score.total = 1, int(out == case.expected), lines(want)
    score.same = score.total
    for i1, i2, j1, j2 in common.hunks(case.expected, out):
        a, b = lines(want[i1:i2]), lines(have[j1:j2])
        size = max(a, b, 1)  # a difference in blank lines only counts as 1 line
        score.same -= a
        score.total += size - a
        ta, tb = "".join(want[i1:i2]), "".join(have[j1:j2])
        i = common.classify(devs, case.name.removesuffix("#messy"), ta, tb)
        if i is not None:
            kind, reason = devs[i]["kind"], devs[i]["reason"]
            used.add(i)
        elif common.excused((i1, i2), case.regions):
            kind, reason = "intended", "rustfmt gave up here (detected automatically)"
        else:
            kind, reason = None, ""
        if kind == "intended":
            score.intended += size
        found.append((kind, reason, ta, tb, i1 + 1))
    return score, found, used


def check_safety(arf, case, out):
    if loss := rustlex.lost_content(case.src, out):
        return loss
    again = run_arf(arf, out, case.cfg)
    if again.code:
        return "the output cannot be formatted again: " + failure(again)
    if again.out != out:
        return "not idempotent\n" + show_diff(out, again.out)
    return None


def check_case(arf, case, devs, divisions):
    """(Score or None, diff hunks, entries used, safety problem)"""
    if "safety" not in divisions and case.kind == "original":
        return None, [], set(), None
    r = run_arf(arf, case.src, case.cfg)
    if r.code:
        r.out, safety = "", failure(r)
    else:
        safety = check_safety(arf, case, r.out) if "safety" in divisions else None
    if "parity" not in divisions or case.kind == "original" or \
            case.status != "ok" and case.kind != "formatted":
        return None, [], set(), safety
    return *compare(case, r.out, devs), safety


def run_corpora(arf, args, report, divisions):
    cases = list(common.committed_cases())
    with ThreadPoolExecutor(args.jobs) as pool:
        if not args.no_corpus:
            rustfmt = common.find_rustfmt()
            if not rustfmt:
                sys.exit(f"Corpus expectations need rustfmt: rustup toolchain install {common.RUST_VERSION} "
                         "--profile minimal -c rustfmt (or use --no-corpus)")
            sources = [s for s in common.corpus_sources(report.stats) if args.filter in s[1]]
            if report.stats["corpora not fetched"]:
                sys.exit("run tests/corpus.py first (or use --no-corpus)")
            for made in pool.map(lambda s: common.corpus_cases(rustfmt, report.stats, s), sources):
                cases += made
        cases = [c for c in cases if args.filter in c.name]
        devs = common.registry(args.deviations)
        results = list(pool.map(lambda c: check_case(arf, c, devs, divisions), cases))
    if "safety" in divisions:
        for case, (_, _, _, problem) in zip(cases, results):
            report.add("safety", f"{case.name} ({case.kind})", problem)
    if "parity" in divisions:
        report_parity(args, report, devs, cases, results)


def report_parity(args, report, devs, cases, results):
    scores, chunks, used, matched, missed = defaultdict(Score), [], set(), set(), set()
    for case, (score, found, u, _) in zip(cases, results):
        if score is None:
            continue
        used |= u
        if case.kind == "small":
            (matched if score.exact else missed).add(case.name)
        else:
            scores[case.kind, case.group].add(score)
            scores[case.kind, "total"].add(score)
        if case.kind == "formatted":
            chunks += [(case.name, *f) for f in found]

    for kind, title in (("formatted", "real code formatted by rustfmt (main metric)"), ("messy", "real code with line breaks removed (reference)")):
        rows = [(g, s) for (k, g), s in scores.items() if k == kind]
        if rows:
            print(f"parity: {title}\n  {'':14} files    exact    lines    match  classified")
            for g, s in sorted(rows, key=lambda x: x[0] == "total"):
                print(s.row(g))
    if chunks:
        counts = Counter(c[1] for c in chunks)
        print("  diff hunks: " + ", ".join(f"{label} {counts[k]}" for k, label in common.KINDS.items()))
        write_diffs(common.CACHE / "parity-diffs.txt", chunks)
        print(f"  list: {common.CACHE / 'parity-diffs.txt'}")
    if used != set(range(len(devs))) and not args.filter and not args.no_corpus:
        print(f"  unused entries: {[i for i in range(len(devs)) if i not in used]}")

    # small cases only detect regressions
    base_path = common.TESTS / "parity" / "baseline.txt"
    base = set(base_path.read_text().splitlines()) if base_path.exists() else set()
    regressed = sorted(base & missed)
    print(f"  small cases: {len(matched)}/{len(matched) + len(missed)} match, "
          + (f"{len(regressed)} that matched before no longer do" if base else "no baseline.txt"))
    for name in regressed[:args.show]:
        print(f"    regression: {name}")
    if args.update_baseline:
        base_path.write_text("".join(f"{n}\n" for n in sorted(matched | base - matched - missed)))

    main = scores.get(("formatted", "total"))
    if main and main.total and (not args.filter or args.enforce_filtered):
        rate, floor = 100 * main.same / main.total, args.min_match
        report.add("parity", "line match rate", None if rate >= floor else f"raw line match rate {rate:.3f}% is below the minimum {floor}%")


def write_diffs(path, chunks):
    """Write unclassified hunks first, grouping similar shapes, most frequent first."""
    shape = lambda c: re.sub(r"\w+", "x", textwrap.dedent(c[3])) + "\0" + re.sub(r"\w+", "x", textwrap.dedent(c[4]))  # noqa: E731
    groups = defaultdict(list)
    for c in chunks:
        groups[c[1], shape(c)].append(c)
    order = {None: 0, "fix": 1, "intended": 2}
    with path.open("w") as f:
        for (kind, _), g in sorted(groups.items(), key=lambda x: (order[x[0][0]], -len(x[1]))):
            name, _, reason, want, have, line = g[0]
            f.write(f"=== {common.KINDS[kind]} ×{len(g)}  {name}:{line}  {reason}\n")
            f.writelines("- " + x + "\n" for x in want.splitlines())
            f.writelines("+ " + x + "\n" for x in have.splitlines())


# --- better ----------------------------------------------------------------------

def check_better(arf, b):
    inputs = {"input": b.src, "expected (idempotence)": b.expected, "perturbed input": rustlex.perturb(b.src)}
    if not rustlex.lost_content(b.src, b.rustfmt):
        inputs["rustfmt output"] = b.rustfmt
    for label, src in inputs.items():
        r = run_arf(arf, src, b.cfg)
        if r.code:
            return f"{label}: {failure(r)}"
        if r.out != b.expected:
            same = " (same output as rustfmt)" if r.out == b.rustfmt else ""
            return f"from {label}{same}\n{show_diff(b.expected, r.out)}"
    return None


def run_better(arf, args, report):
    cases = [b for b in common.better_cases() if args.filter in f"better/{b.name}"]
    with ThreadPoolExecutor(args.jobs) as pool:
        for b, problem in zip(cases, pool.map(lambda b: check_better(arf, b), cases)):
            report.add("better", b.name, problem)


# --- oracle -----------------------------------------------------------------------

def run_oracle(args, report):
    rustfmt = common.find_rustfmt()
    if not rustfmt:
        sys.exit(f"rustfmt {common.RUST_VERSION} is required")
    known = common.principles()
    betters = list(common.better_cases())
    parity = list(common.committed_cases())

    for c in parity:
        committed, c.expected = c.expected, None
        common.consult_oracle(rustfmt, c)
        problem = None
        if c.status != "ok":
            problem = f"rustfmt does not handle it correctly ({c.status}: {c.loss})"
        elif c.regions:
            problem = f"contains lines {c.regions} where rustfmt gave up or is not idempotent"
        elif committed != c.expected:
            if args.bless:
                (common.TESTS / f"{c.name}.out.rs").write_text(c.expected)
            else:
                problem = show_diff(committed or "", c.expected)
        report.add("oracle", c.name, problem)

    accepts = 0
    for b in betters:
        actual = run_rustfmt(rustfmt, b.src, b.cfg)
        stable = run_rustfmt(rustfmt, b.expected, b.cfg)
        width = int(b.cfg.get("max_width", 100))
        over = [ln for ln in b.expected.splitlines() if len(ln) > width]
        problems = []
        if args.bless and not actual.code and b.rustfmt != actual.out:
            (common.TESTS / "better" / b.name / "rustfmt.rs").write_text(actual.out)
            b.rustfmt = actual.out
        if actual.code:
            problems.append("rustfmt does not accept the input: " + actual.err)
        elif b.rustfmt != actual.out:
            problems.append("rustfmt output differs from the recorded one\n" + show_diff(b.rustfmt or "", actual.out))
        if stable.code:
            problems.append("the expected output is not valid syntax: " + stable.err)
        if b.expected == actual.out:
            problems.append("the expected output equals rustfmt's; move this case to parity")
        if b.meta.get("principle") not in known:
            problems.append(f"principle {b.meta.get('principle')!r} is not in principles.toml")
        if not b.meta.get("reason"):
            problems.append("missing reason")
        if loss := rustlex.lost_content(b.src, b.expected):
            problems.append("the expected output changes content: " + loss)
        if over and not b.meta.get("overflow"):
            problems.append(f"the expected output exceeds width {width} (set overflow = true if unavoidable): {over[0]!r}")
        if witness := b.meta.get("witness"):
            # evidence that rustfmt produces the same shape once the cause of giving up is removed
            src, exp = b.src, b.expected
            for old, new in witness.items():
                src, exp = src.replace(old, new), exp.replace(old, new)
            w = run_rustfmt(rustfmt, src, b.cfg)
            if w.out != exp:
                problems.append("the witness does not support the expected output\n" + show_diff(exp, w.out))
        accepts += stable.out == b.expected
        report.add("oracle", f"better/{b.name}", "\n".join(problems) or None)
    print(f"  better expectations left unchanged by rustfmt: {accepts}/{len(betters)}")

    # contradictions between divisions: different expectations for items with the same config and tokens
    want = defaultdict(list)
    for b in betters:
        for key, text in rustlex.items(b.expected):
            want[key].append((b, text))
    cases = parity
    if not args.no_corpus:
        with ThreadPoolExecutor(args.jobs) as pool:
            for made in pool.map(lambda x: common.corpus_cases(rustfmt, report.stats, x),
                                 list(common.corpus_sources(report.stats))):
                cases = cases + made
    devs = common.registry(args.deviations)
    seen = 0
    for c in cases:
        if c.status != "ok" or c.kind == "messy":
            continue
        for key, text in rustlex.items(c.expected):
            seen += 1
            for b, expected in want.get(key, ()):
                if int(b.cfg.get("max_width", 100)) == int(c.cfg.get("max_width", 100)) and text != expected \
                        and common.classify(devs, c.name, text, expected) is None:
                    report.add("oracle", c.name, f"contradicts better/{b.name}\n{show_diff(expected, text)}")
    print(f"  contradiction check: compared {seen} parity items with {len(want)} better items")
    for i, d in enumerate(devs):
        problem = None
        if d.get("kind") not in ("intended", "fix") or not d.get("reason"):
            problem = "kind (intended / fix) and reason are required"
        elif d["kind"] == "intended" and d.get("principle") not in known:
            problem = f"intended needs a principle from principles.toml: {d.get('principle')!r}"
        elif not {"rustfmt", "rustfmt_re", "arf", "arf_re"} & d.keys():
            problem = "a rustfmt or arf condition is required"
        report.add("oracle", f"deviations.toml[{i}]", problem)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("what", nargs="*", help="cli parity safety better (default: all), or oracle")
    ap.add_argument("--arf", help="binary under test (default: $ARF, then arf from PATH)")
    ap.add_argument("--filter", default="", help="only cases whose name contains this string")
    ap.add_argument("--no-corpus", action="store_true")
    ap.add_argument("--jobs", type=int, default=os.cpu_count())
    ap.add_argument("--show", type=int, default=5, metavar="N", help="number of failures to show per division")
    ap.add_argument("--list-failures", metavar="FILE", help="write the names of failed cases to FILE")
    ap.add_argument("--enforce-filtered", action="store_true", help=argparse.SUPPRESS)
    ap.add_argument("--deviations", help=argparse.SUPPRESS)
    ap.add_argument("--min-match", type=float, default=tomllib.loads(
        (common.TESTS / "parity" / "targets.toml").read_text())["min_line_match"],
        metavar="PCT", help="minimum parity to pass (default: parity/targets.toml)")
    ap.add_argument("--update-baseline", action="store_true", help="record the small cases that match now")
    ap.add_argument("--bless", action="store_true", help="oracle: update the records with the reference rustfmt's output")
    args = ap.parse_args()
    what = args.what or DIVISIONS
    if bad := set(what) - {*DIVISIONS, "oracle"}:
        ap.error(f"unknown division: {bad}")
    report, start = Report(args.show), time.time()
    if "oracle" in what:
        run_oracle(args, report)
    if set(what) & set(DIVISIONS):
        arf = common.resolve_arf(args.arf)
        if "cli" in what:
            from cli import contract
            for name, problem in contract.run(arf, args.filter):
                report.add("cli", name, problem)
        if {"parity", "safety"} & set(what):
            run_corpora(arf, args, report, what)
        if "better" in what:
            run_better(arf, args, report)
    code = report.finish(what)
    if args.list_failures:
        Path(args.list_failures).write_text("".join(f"{d}\t{n}\n" for d in what for n in report.failed[d]))
    print(f"{time.time() - start:.1f} s")
    return code


if __name__ == "__main__":
    sys.exit(main())
