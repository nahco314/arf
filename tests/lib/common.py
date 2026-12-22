"""Loading cases, running the binary under test and the reference rustfmt, and handling diffs."""
import difflib
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import textwrap
import threading
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

TESTS = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(TESTS))
import corpus  # noqa: E402
from lib import rustlex  # noqa: E402

RUST_VERSION = "1.100.1"
RUSTFMT_VERSION = "rustfmt 1.11.0-stable"
CONFIG_KEYS = {"max_width", "tab_spaces", "hard_tabs", "edition", "style_edition", "use_small_heuristics"}
CACHE = TESTS / ".cache"
TIMEOUT = 10


def find_rustfmt():
    path = os.environ.get("RUSTFMT")
    if not path:
        try:
            path = subprocess.run(["rustup", "which", "--toolchain", RUST_VERSION, "rustfmt"],
                                  capture_output=True, text=True, check=True).stdout.strip()
        except (OSError, subprocess.CalledProcessError):
            return None
    version = subprocess.run([path, "--version"], capture_output=True, text=True).stdout
    if not version.startswith(RUSTFMT_VERSION):
        sys.exit(f"The reference is {RUSTFMT_VERSION}, but {path} is {version.strip()}.")
    return path


@dataclass
class Result:
    code: int
    out: str
    err: str


def _run(cmd, src):
    try:
        p = subprocess.run(cmd, input=src.encode(), capture_output=True, timeout=TIMEOUT, cwd=_neutral_dir())
    except subprocess.TimeoutExpired:
        return Result(-1, "", f"timed out after {TIMEOUT} s")
    return Result(p.returncode, p.stdout.decode(errors="replace"), p.stderr.decode(errors="replace"))


def _neutral_dir():
    d = CACHE / "empty"  # empty directory, so that no rustfmt.toml is picked up
    d.mkdir(parents=True, exist_ok=True)
    if not (d / "rustfmt.toml").exists():
        (d / "rustfmt.toml").touch()
    return d


def _args(cfg):
    cfg = dict(cfg)
    edition = str(cfg.pop("edition", "2024"))
    args = ["--edition", edition, "--style-edition", str(cfg.pop("style_edition", edition))]
    if cfg:
        args += ["--config", ",".join(f"{k}={str(v).lower()}" for k, v in sorted(cfg.items()))]
    return args


def run_arf(arf, src, cfg):
    return _run([*arf, "format", *_args(cfg), "-"], src)


def run_rustfmt(rustfmt, src, cfg):
    return _run([rustfmt, *_args(cfg)], src)


@dataclass
class Case:
    """One parity / safety case. `expected` and friends come from the reference rustfmt or from a committed .out file.

    kind: formatted  real code formatted by rustfmt (main parity metric)
          messy      real code with its line breaks removed (secondary parity metric)
          original   real code as is (safety only)
          small      hand-written cases and rustfmt's own tests (regression detection)
    """
    group: str
    name: str
    kind: str
    src: str
    cfg: dict
    expected: str = None
    regions: list = field(default_factory=list)  # line ranges [lo, hi) where rustfmt gave up or is not idempotent
    status: str = "ok"  # ok | rejected (rustfmt does not accept it) | lossy (rustfmt loses content)
    loss: str = None


def committed_cases():
    for f in sorted((TESTS / "parity").glob("*.in.rs")):
        src = f.read_text()
        name = f.name.removesuffix(".in.rs")
        out = f.with_name(name + ".out.rs")
        cfg, _ = header_config(src)
        yield Case("parity", f"parity/{name}", "small", src, cfg, out.read_text() if out.exists() else None)


def header_config(src):
    """Read `// rustfmt-key: value` lines (usually at the top). Returns (config, keys outside arf's contract)."""
    cfg, other = {}, set()
    for k, v in re.findall(r"^\s*// rustfmt-([a-z_]+): *(.*?)\s*$", src, re.M):
        if k in CONFIG_KEYS:
            cfg[k] = v
        else:
            other.add(k)
    return cfg, other


def corpus_sources(stats):
    """(corpus, name, source, config)"""
    for c in corpus.CORPORA:
        if c.get("bench_only"):
            continue
        if not corpus.fetched(c):
            stats["corpora not fetched"] += 1
            continue
        for f in corpus.files(c):
            try:
                src = f.read_bytes().decode()
                rustlex.squash(src)
            except (UnicodeDecodeError, ValueError, IndexError):
                stats["skipped: cannot be lexed"] += 1
                continue
            if "\r" in src:
                stats["skipped: contains CR (newline handling is covered by the cli division)"] += 1
                continue
            cfg, other = header_config(src) if c["name"] == "rustfmt-tests" else ({}, set())
            if other:
                stats["skipped: uses settings outside the contract"] += 1
                continue
            rel = f.relative_to(corpus.ROOT / c["name"])
            yield c, f"{c['name']}/{rel}", src, {"edition": c["edition"], **cfg}


def corpus_cases(rustfmt, stats, source):
    """Cases made from one file. It queries rustfmt, so call it in parallel."""
    c, name, src, cfg = source
    group, messy = c["name"], rustlex.squash(src)
    if group == "rustfmt-tests":
        texts = {src: "", messy: "#messy"}
        cases = [Case(group, name + suffix, "small", text, cfg) for text, suffix in texts.items()]
    else:
        original = consult_oracle(rustfmt, Case(group, name, "original", src, cfg))
        if original.status == "rejected":
            stats["skipped: rejected by rustfmt"] += 1
            return []
        cases = [Case(group, name, "formatted", original.expected, cfg), Case(group, name + "#messy", "messy", messy, cfg)]
        if src != original.expected:
            cases.append(original)
    kept = [consult_oracle(rustfmt, x) for x in cases]
    stats["skipped: rejected by rustfmt"] += sum(x.status == "rejected" for x in kept)
    return [x for x in kept if x.status != "rejected"]


def consult_oracle(rustfmt, case):
    """Get the expected output from the reference rustfmt and locate where it gave up. The result is cached."""
    algo = hashlib.sha256((TESTS / "lib/rustlex.py").read_bytes()
                          + Path(__file__).read_bytes()).hexdigest()
    key = hashlib.sha256(repr((RUSTFMT_VERSION, algo, sorted(case.cfg.items()), case.src)).encode()).hexdigest()
    path = CACHE / "oracle" / key[:2] / key
    if path.exists():
        data = json.loads(path.read_text())
    else:
        data = _consult(rustfmt, case)
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_suffix(f".{os.getpid()}-{threading.get_ident()}")
        tmp.write_text(json.dumps(data))
        tmp.replace(path)
    case.status, case.expected, case.regions = data["status"], data["expected"], data["regions"]
    case.loss = data["loss"]
    return case


def _consult(rustfmt, case):
    r = run_rustfmt(rustfmt, case.src, case.cfg)
    # on stdin, rustfmt may exit with 1 when it could not format something, but it still prints the output
    if r.code or (case.src.strip() and not r.out):
        return {"status": "rejected", "expected": None, "regions": [], "loss": None}
    expected, regions = r.out, []
    for other in (run_rustfmt(rustfmt, rustlex.perturb(case.src), case.cfg),
                  run_rustfmt(rustfmt, expected, case.cfg)):
        regions += [(a, b) for a, b, _, _ in hunks(expected, other.out)]
    loss = rustlex.lost_content(case.src, expected)
    return {"status": "lossy" if loss else "ok", "expected": expected, "regions": merge(regions), "loss": loss}


def merge(regions, slack=2):
    out = []
    for a, b in sorted(regions):
        if out and a <= out[-1][1] + slack:
            out[-1][1] = max(out[-1][1], b)
        else:
            out.append([a, b])
    return out


def hunks(a, b):
    """Line-based diff hunks [(a_lo, a_hi, b_lo, b_hi)]."""
    if a == b:
        return []
    a, b = a.splitlines(True), b.splitlines(True)
    return [op[1:] for op in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes()
            if op[0] != "equal"]


def excused(hunk, regions):
    lo, hi = hunk[:2]
    return any(a - 1 <= lo and hi <= b + 1 for a, b in regions)


def show_diff(expected, actual, limit=30):
    lines = list(difflib.unified_diff(expected.splitlines(), actual.splitlines(), "expected", "actual", lineterm="", n=2))
    more = [f"… {len(lines) - limit} more lines"] if len(lines) > limit else []
    return "\n".join(lines[:limit] + more)


@dataclass
class Better:
    name: str
    src: str
    expected: str
    rustfmt: str
    cfg: dict
    meta: dict


def better_cases():
    for d in sorted(p for p in (TESTS / "better").iterdir() if p.is_dir()):
        meta = tomllib.loads((d / "case.toml").read_text())
        read = lambda n: (d / n).read_text() if (d / n).exists() else None  # noqa: E731
        yield Better(d.name, read("input.rs"), read("expected.rs"), read("rustfmt.rs"), meta.get("config", {}), meta)


def principles():
    return tomllib.loads((TESTS / "better" / "principles.toml").read_text())


KINDS = {"intended": "intended", "fix": "to fix", None: "unclassified"}


def registry(path=None):
    """Registered differences. The first entry that matches, from the top, is used."""
    path = Path(path) if path else TESTS / "parity" / "deviations.toml"
    return tomllib.loads(path.read_text()).get("deviation", [])


def classify(devs, name, want, have):
    """Index of the entry matching a diff hunk, or None. Indentation depth is ignored."""
    want, have = textwrap.dedent(want).strip("\n"), textwrap.dedent(have).strip("\n")
    for i, d in enumerate(devs):
        if "file" in d and d["file"] != name:
            continue
        if all(d[k].strip("\n") == text for k, text in (("rustfmt", want), ("arf", have)) if k in d) and \
                all(re.fullmatch(d[k], text, re.S) for k, text in (("rustfmt_re", want), ("arf_re", have)) if k in d):
            return i
    return None


def resolve_arf(value):
    value = value or os.environ.get("ARF") or "arf"
    found = shutil.which(value)
    if not found:
        sys.exit(f"binary under test not found: {value} (pass --arf or set ARF)")
    return [str(Path(found).resolve())]
