# Tests and benchmarks

So that they depend on neither the implementation language nor the internal structure, all tests call the `arf` command from outside. They need Python 3.11 or later and a reference rustfmt.

```bash
rustup toolchain install 1.100.1 --profile minimal -c rustfmt   # reference rustfmt (leaves the default unchanged)
tests/corpus.py                                                 # fetch the external corpora (tests/.cache, about 70 MB)

tests/run.py --arf ./arf                 # all divisions
tests/run.py --arf ./arf better cli      # selected divisions
tests/run.py --arf ./arf --no-corpus     # in-repository cases only; needs neither rustfmt nor the corpora
tests/run.py --arf ./arf --filter long_string --show 20
tests/run.py oracle                      # check the expectations against the reference rustfmt (no arf needed)
tests/selfcheck.py                       # check that the suite does not let a broken implementation pass
bench/run.py --arf ./arf                 # benchmarks
```

The binary under test is taken from `--arf`, the `ARF` environment variable, or `arf` on `PATH`, in that order. The `RUSTFMT` environment variable overrides the reference rustfmt, but a different version is an error.

## CLI contract

The behavior of the command line (files, directories, stdin, exit codes, config discovery) is specified in [cli.md](cli.md). `tests/cli/contract.py` checks it item by item.

## Divisions

| Division | What it checks | Fails on |
|---|---|---|
| `cli` | the [CLI contract](cli.md) | any violation |
| `safety` | formatting does not change the content, and the result is stable | any violation |
| `better` | cases where rustfmt's result is not the best one give the expected result | any mismatch |
| `parity` | how close the output is to rustfmt's | line match rate below the minimum |

### safety

For all of the real code, the same code with its line breaks removed, and rustfmt's own tests, it checks that:

- syntactically valid input is accepted
- the token sequence and the comments are preserved. Changes made by rustfmt's rules are allowed: adding or removing commas, semicolons and brackets, reordering `use` / `mod`, merging `derive`
- formatting the output again does not change it

The check uses the small lexer in `tests/lib/rustlex.py`. It ignores added and removed commas and brackets, so safety cannot detect a change that only breaks those (such as dropping the parentheses in `(a + b) * c`).

### better

`tests/better/<name>/` contains:

- `input.rs`, `expected.rs` (what arf should print) and `rustfmt.rs` (what the reference rustfmt actually prints)
- `case.toml`: `principle` (which principle applies), `reason`, config and source
- `[witness]` in `case.toml` (optional): evidence for the expectation. It is a set of replacements that removes what trips rustfmt up. rustfmt applied to the replaced input must give the replaced expectation. This shows, for example, that "rustfmt produces the same shape if the long string is shortened", so the expectation is not a matter of taste

The principles are listed in `tests/better/principles.toml`. **No expected output may differ from rustfmt for a reason that is not listed there.**

1. `keep-content`: never delete a comment or a token, and never move one so that its meaning changes
2. `never-give-up`: always format valid code. If one part cannot be formatted, format everything around it, independently of the input's whitespace
3. `fit-width`: if a layout fits within the width, never choose one that overflows
4. `comments-stay-inline`: adding an inline comment does not move the line breaks
5. `outside-in`: break from the outermost syntax inwards; if the outer level is enough, leave the inner one closed

The same expected output is required not only from `input.rs` but also from the input with perturbed whitespace, from the expected output itself, and from rustfmt's output (if it lost no content).

### parity

arf does not reproduce every greedy decision of rustfmt. This division measures how close it is and keeps track of the differences.

The **main metric** is the line match rate when the input is real code formatted by the reference rustfmt. It answers: "how much diff does a project that uses rustfmt get when it switches to arf?" As a **secondary metric**, it also reports the match rate when both format the input with its line breaks removed.

The line match rate is computed as follows:

- compare rustfmt's and arf's output line by line (Python's `difflib`), splitting them into matching lines and runs of differences (hunks)
- only lines that are not blank are counted
- hunk size = max(lines on the rustfmt side, lines on the arf side). A difference in blank lines only counts as 1 line
- **match rate = matching lines ÷ (matching lines + sum of hunk sizes)**. The overall value is computed from the line totals, not as the average of per-file rates
- if arf fails on a file, all of its lines count as mismatched

The minimum to pass is `min_line_match` in `tests/parity/targets.toml` (the initial goal was 99%). `--min-match` overrides it temporarily. The **raw value** is compared: registering differences does not make it easier to pass.

**Classifying differences.** Diff hunks are classified in `tests/parity/deviations.toml`.

```toml
[[deviation]]
kind = "intended"            # intended (deliberate difference) or fix (difference to remove)
principle = "outside-in"     # required for intended
reason = "fits if the type moves to the next line"
rustfmt_re = 'const \w+: \w+<\n.*\n> = \w+;'   # rustfmt side of the hunk; rustfmt for a literal string
arf_re = 'const \w+:\n    \w+<\w+> = \w+;'     # arf side of the hunk; arf for a literal string
# file = "ripgrep/crates/…"  # omit to apply to every file
```

A hunk is matched as a whole after removing its common indentation. The report shows the raw match rate next to the "classified" value, which treats intended differences as matches. Differences where rustfmt gave up are classified as intended automatically. Unclassified differences and ones to fix are grouped by shape and written to `tests/.cache/parity-diffs.txt`, most frequent first.

**Small cases** (`tests/parity/*.in.rs` and rustfmt's own tests) detect regressions; a mismatch is not a failure. `--update-baseline` records the matching ones in `baseline.txt`; from then on, one that stops matching is reported as a regression.

### Finding where rustfmt gave up

rustfmt silently prints the input as is for parts it cannot format. To keep that out of the expectations, the input is formatted a second time with extra spaces added, without touching line breaks or comments. If rustfmt really formatted, the result is the same; lines that change are places where it gave up. No spaces are added inside macros, attributes or `#[rustfmt::skip]` regions, where leaving the text alone is correct.

### Consistency between divisions

`tests/run.py oracle` checks that:

- `parity/*.out.rs` and `better/*/rustfmt.rs` equal what the reference rustfmt prints now
- each expectation in better differs from rustfmt, is valid syntax, preserves the content, respects the width and is backed by its `[witness]`. Only cases with `overflow = true` may exceed the width
- parity and better do not expect different results for an item with the same config and token sequence (registered differences excepted)
- every registered difference has a reason and a principle

The last check only compares identical code. It cannot prevent a rule from better from showing up as a parity difference in other code; the classification of differences handles that.

To move to a newer reference rustfmt, change the version in `tests/lib/common.py` and `tests/corpus.toml`, look at the failures of `tests/run.py oracle`, then update the records with `--bless`.

## Corpora

rustfmt's own tests, ripgrep, serde, regex and tokio (plus rust-analyzer for benchmarks). The commits pinned in `tests/corpus.toml` are fetched; they are not part of this repository. rustfmt tests that use settings outside the contract are excluded.

## Benchmarks

`bench/run.py` alternates between arf and rustfmt and reports the median and minimum wall time and the peak memory.

| Workload | What it measures |
|---|---|
| `startup` | one file with only `fn main() { return; }`: startup cost |
| `typical` | one real file of about 500 lines, like format-on-save |
| `huge` | one file of about 100,000 lines: raw throughput |
| `many_check`, `many_write` | many files: parallelism and I/O |
| `nested_*` | nesting at depths rustfmt can still format: no exponential slowdown |
| `deep_*` | 500 levels of nesting: no stack overflow |
| `long_*` | long expressions: no quadratic work |

When comparing speed, compare the number of output lines too. rustfmt sometimes returns input it cannot handle without formatting it; then the line count is far smaller and the time shorter. rustfmt processes many files in one process on one thread. Use `--save FILE` to keep the results. `bench/baseline-rustfmt.json` records a run of rustfmt alone, including the machine load at the time. Do not compare numbers measured while other work was running.
