#!/usr/bin/env python3
"""Check the suite itself: pose rustfmt as arf and verify that each deliberately broken variant is detected."""
import os
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from lib import common  # noqa: E402

# mutant -> divisions that must fail. The empty mutant is unmodified rustfmt.
EXPECT = {
    "": {"better"},
    "drop_comment": {"better", "safety", "parity"},
    "drop_token": {"better", "safety"},
    "unstable": {"better", "safety", "cli", "parity"},
    "give_up": {"better", "cli"},
    "off_by_one": {"better"},
    "ignore_style_edition": {"better", "cli"},
    "clobber": {"better", "cli"},
    "exit_zero": {"better", "cli"},
    "always_write": {"better", "cli"},
}
CORPUS = "ripgrep/crates/searcher"  # small enough to run quickly


def main():
    env = {**os.environ, "RUSTFMT": common.find_rustfmt() or sys.exit("the reference rustfmt is required")}
    bad = 0
    for mutant, expected in EXPECT.items():
        failed = set()
        for division, extra in (("cli", []), ("better", []), ("safety", ["--filter", CORPUS]),
                                ("parity", ["--filter", CORPUS, "--min-match", "100", "--enforce-filtered"])):
            p = subprocess.run([sys.executable, common.TESTS / "run.py", "--arf",
                                common.TESTS / "adapters" / "rustfmt_as_arf.py", division, "--show", "0", *extra],
                               env={**env, "ARF_MUTANT": mutant}, capture_output=True, text=True)
            if p.returncode not in (0, 1) or p.stderr:
                sys.exit(p.stdout + p.stderr)
            if p.returncode:
                failed.add(division)
        ok = expected <= failed if mutant else expected == failed
        bad += not ok
        print(f"{'ok  ' if ok else 'FAIL'} {mutant or '(unmodified rustfmt)':24} failed divisions: {' '.join(sorted(failed))}")
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main())
