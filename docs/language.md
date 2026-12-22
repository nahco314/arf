# Implementation language of arf

Surveyed on 2026-12-22. "Measured" means run and checked on this machine (Apple M4, 10 cores); "reported" means stated on an official site or repository.

## Decision (2026-12-22)

**arf is written in Rust.** The survey below recommended MoonBit, but the recommendation was not adopted.

- MoonBit, Zig, Odin and Roc, as measured, had no overall advantage clearly beyond Rust. What tipped the balance toward MoonBit was the interest of trying a new language with AI.
- Thread parallelism and control over memory layout are available as is.
- It is the language the users write, so installing and contributing are easy, and arf can format its own code.
- Tests can compare results against existing Rust parsers and lexers.

Policy:

- Build with stable Rust only. Do not use `rustc_private`.
- Keep dependencies of the core to a minimum.
- Check the wasm build in CI from the start.

What follows is the survey as written before the decision.

## Recommendation at the time of the survey

**MoonBit is recommended, with Zig second.**

Reasons for MoonBit:

- Lexing speed was on par with Rust (measured, table below).
- It has pattern matching that can express value ranges and arrays directly, with exhaustiveness checking, which makes ASTs easy to handle. It is also memory safe.
- Both native and wasm come out of the same source, and both ran correctly (measured).
- A 1.0 release candidate came out on 2026-11-26, with the announcement that only bug fixes follow until the final release (reported). The risk of losing time to breaking changes is smaller than for other young languages.
- It explicitly targets development by AI agents. Type checking returned in 0.15 s (measured). It best serves the purpose of gauging the AI development experience.

## Measurements

The task was to lex Rust source (nested block comments, raw strings, raw identifiers, telling lifetimes from character literals) and to build a tree from matching brackets and fold it. The input was 880 real files from the cargo registry concatenated: 8.0 MB, about 1.21 million tokens.

**All implementations in the table agreed on the number of tokens, the count per kind, a hash of every token's position and kind, and a hash of the tree.** They were only compared with each other, not with rustc's lexer.

| Language (version) | Lexing | Tree building | Fastest run including startup | Peak memory | Binary |
|---|---|---|---|---|---|
| Rust 1.100.1 (baseline) | 10.7 ms (748 MB/s) | 16.3 ms | 2.1 ms | 76 MB | 438 KB |
| **MoonBit 1.0.0-rc2** | 10.9 ms (737 MB/s) | 18.4 ms | 2.6 ms | 68 MB | 564 KB |
| MoonBit (first version without value types) | 16.7 ms (479 MB/s) | 18.9 ms | 2.7 ms | 68 MB | 564 KB |
| Zig 0.17.1 ReleaseSafe | 11.0 ms (729 MB/s) | 11.0 ms | 2.3 ms | 120 MB | 534 KB |
| Zig 0.17.1 ReleaseFast | 12.9 ms (623 MB/s) | 8.1 ms | 2.3 ms | 119 MB | 405 KB |
| Odin dev-2026-12 | 12.6 ms (635 MB/s) | 14.4 ms | 2.1 ms | 130 MB | 310 KB |
| Roc 0.1.0 | 10.5 ms (765 MB/s) | 37.8 ms | 2.5 ms | 105 MB | 3.0 MB |

- Minimum of 60 runs (12 rounds of 5). Implementations were run alternately. Other work was running at the same time (load average 16–20), so differences of around 10% mean nothing.
- Zig and Odin use arenas; Rust, MoonBit and Roc use each language's ordinary allocation. The memory differences include this.
- The startup column includes process creation time.

### Builds and wasm

| Language | Optimized build | Type check | wasm |
|---|---|---|---|
| Rust | 2.2 s | not measured | not tried |
| MoonBit | 2.0 s | 0.15 s | works, 205 KB, 434 MB/s (bundled `moonrun`) |
| Zig | 4.5 s (debug 1.3 s) | 0.2 s | works, 1.2 MB, 406 MB/s (Node's WASI) |
| Odin | 7.8 s (2.7 s of CPU time) | 0.05 s | failed for lack of `wasm-ld`; not installed and retried |
| Roc | 29 s the first time (including fetching dependencies; 4 s of CPU time) | 0.16 s | not tried, because the platform used, `basic-cli`, does not support it |

MoonBit's optimized build took about 2 s twice, but 12–36 s on other runs while the load was high (2–5 s of CPU time).

### Parallelism

MoonBit has no way yet to compute on multiple threads; it is listed as work for after 1.0. Instead, running itself as several child processes was tried. Eight concurrent processes of a 48 ms job took 72 ms, ten took 94 ms. Formatting multiple files can be parallelized this way. Parallelism within one file is not possible.

### Snags while writing

- **MoonBit**: comparing with byte strings needs `b'A'`, which caused many type errors at first. The messages showed the fix, so they were fixed in one go. Changing tuple return values to `#valtype` structs made lexing 1.5 times faster. **Getting speed requires thinking about value types.**
- **Zig**: passed on the first try, and cross-compilation to Windows and Linux (x86_64, arm64) succeeded too.
- **Odin**: passed on the first try.
- **Roc**: only a few mistakes, such as names of non-standard APIs, and the errors were easy to read. But development builds are about 200 times slower than optimized ones, and a build with `--specialize=no` did not finish the 8 MB input within a minute and was stopped (cause not investigated).
- **Deep nesting**: with 100,000 levels of brackets, Rust, Zig, Odin and MoonBit all ran out of stack and crashed. 10,000 levels passed in every language. In any language, the parser needs a depth limit or an explicit stack.

## Comparison of candidates

| | MoonBit | Zig | Odin | Roc |
|---|---|---|---|---|
| Status | 1.0.0-rc2 (2026-12-07), final planned 2027-02-18 | 0.17.1 (2026-11-02), pre-1.0 | monthly dev builds | 0.1.0 (2026-11-30) |
| Memory | automatic, value types | manual, arenas | manual, arenas | automatic; the platform can choose the allocation |
| Memory safety | yes | partial (ReleaseSafe checks) | partial | yes (but see the bug below) |
| Sum types and exhaustiveness | yes, powerful patterns | yes | yes, simple patterns | yes, powerful patterns |
| Parallel computation | processes only | threads | threads | standard support is future work |
| Targeting other OSes | assumes building on each OS | one machine builds for all | not checked | many OSes supported, not checked |
| Bundled tools | build, test, format, LSP, proofs (experimental) | build, test, format, fuzz | build, test | build, test, format, LSP (experimental) |

### Why Zig is second

Zig is the best in overall speed, arenas, threads and cross-compilation. MoonBit was recommended for these reasons:

- Zig is not memory safe, so failures are more troublesome in code written in bulk by AI.
- 0.16 changed I/O, and 0.17 changed builtin names and the build system. More changes are expected. The official release notes say the ZLS language server does not work as of 0.17.0.
- It is already installed in the user's environment and is not new enough for the purpose of trying an interesting recent language.

### Candidates passed over

- **Roc 0.1.0**: among the fastest at lexing, with an attractive design. But it was just released, and there is an open bug where an optimized build reads freed values and **returns wrong output with exit code 0** ([#14093](https://github.com/roc-lang/roc/issues/14093)). That is fatal for a tool that rewrites code. A strong candidate in half a year.
- **Odin**: fast and straightforward, but weak pattern matching and no reason to prefer it over Zig for AST processing.
- **Mojo 1.3.0**: has reached 1.0, but mainly targets AI and GPU computation.
- **Blood**: a very interesting systems language without `unsafe`, but neither the compiler source nor the compiler was public at the time of the survey.
- **zerolang** (Vercel Labs): a tool in which AI writes machine code in hex directly. Great as an experiment, but cannot produce macOS or Windows executables.
- **Bend 2.0**: interesting for its proofs, but the project recommends Linux and macOS.
- **Wado**: wasm only; no native executables.
- **OxCaml**: a strong option that adds allocation control to OCaml, but it is positioned as Jane Street's testing ground and is less interesting as a new language.
- **Promise, Cinch, Astra**: just released or one-person projects, too early to build on.
- **C3, Nim, Swift, Lisette and others**: nothing decisive; not examined in detail.

## MoonBit's biggest risk and the way out

**The biggest risk is having no control over memory allocation and parallelism.** With neither arenas nor threads, the speed ceiling depends on the compiler and runtime library.

Mitigations:

- Do not allocate many small AST nodes; put them in flat arrays referenced by integer indices. Make tokens and nodes value types.
- Parallelize multiple files by process.

Other risks:

- Internal compiler errors are still being reported. It is an rc, so pin the version.
- The installer supports macOS (Apple Silicon) and Linux (x86_64, arm64), with a separate script for Windows (x86_64). Behavior on Windows and Linux and distribution for Intel Macs were not checked.
- Development is centered on one company, and some parts, such as the formatter, are not public. The compiler has its own SSPL-like license, but the parts embedded in generated output may be distributed under MIT, and the standard library is Apache-2.0.

Ways out if stuck:

1. The native build goes through C source (measured). C functions can also be called, so just the slow parts can be replaced with C or Zig.
2. MoonBit code can be built into a static library (reported). The CLI and parallelism can be written in another language, keeping only the core.
3. The tests are written at the CLI level and do not depend on the implementation language. In the worst case, port to Zig or Rust and keep the tests.

To give up early if needed, the proposed criterion is: **switch to Zig if the parser prototype is at least twice as slow as the Rust version on one thread and a flat AST does not close the gap.**

## Sources

- MoonBit: [1.0 RC announcement](https://www.moonbitlang.com/blog/moonbit-1-0-rc), [updates](https://www.moonbitlang.com/updates/), [compiler](https://github.com/moonbitlang/moonbit-compiler), [bug tracker](https://github.com/moonbitlang/moonbit-docs/issues)
- Zig: [downloads](https://ziglang.org/download/), [0.17.0 release notes](https://ziglang.org/download/0.17.0/release-notes.html), [0.16.0 release notes](https://ziglang.org/download/0.16.0/release-notes.html)
- Roc: [0.1.0 announcement](https://rtfeldman.com/roc-0.1.0), [repository](https://github.com/roc-lang/roc)
- Odin: [releases](https://github.com/odin-lang/Odin/releases)
- Others: [Mojo](https://mojolang.org/releases/), [Blood](https://github.com/anomalyco/blood), [zerolang](https://github.com/vercel-labs/zerolang), [Bend](https://github.com/bendlang/bend), [Wado](https://github.com/wado-lang/wado), [OxCaml](https://oxcaml.org/), [Promise](https://promise-lang.org/), [Cinch](https://www.iankduncan.com/engineering/2026-11-24-introducing-cinch), [Astra](https://astra-lang.org/)
