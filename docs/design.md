# arf design: parsing and formatting algorithm

The goal is to produce rustfmt's style with consistent rules that run in linear time. Reproducing every greedy decision of rustfmt is not a goal. arf is written in stable Rust and has no dependencies.

This document describes the implemented design. **[source]** marks claims checked against the sources of rustfmt `79acf68`, Biome `5aa4859`, Ruff `1ce7677`, Oxfmt `ee49547`, rust-analyzer `f7b00e7`, or against a paper. **[prototype]** marks claims checked with a Python prototype before the implementation.

## 1. Summary

| Topic | Approach | Where |
|---|---|---|
| Lexing | Hand-written. Whitespace is dropped; comments are kept in a separate array | `src/lexer.rs` |
| Parsing | Hand-written recursive descent that builds a syntax tree in a flat array | `src/parser.rs` `src/tree.rs` |
| Formatting | Prettier-style IR. Widths and line counts are computed **once, bottom-up**; the printer has no lookahead and walks the chosen layout only once | `src/fmt/` `src/ir.rs` |
| Complexity | None of parsing, IR construction, decisions and printing rebuilds a subtree (3.5) | |
| Never giving up | Neither the IR nor the printer has a notion of failure. If breaking does not make code fit, it is printed overflowing | |
| Doing better than rustfmt | Rules common to all syntax, derived from principles (3.6). No per-case special rules | `tests/better/principles.toml` |
| Safety check | Before a changed file is written, the output is checked against the tokens and comments of the input | `src/verify.rs` |

On 350,000 lines of real code formatted by rustfmt, the line match rate is 99.90% (3.8).

## 2. Parsing

### 2.1 Options

| Option | Decision | Reason |
|---|---|---|
| **Hand-written recursive descent + flat syntax tree** | Chosen | Fast, and context-dependent syntax (`>>`, `a.0.0`, contexts that forbid struct literals) is straightforward to write |
| Use rust-analyzer's parser as is | Rejected (borrow its design and use it as a test reference) | `ra_ap_parser` is published as 0.0.x with no compatibility promise. We want to decide how strict macro arguments are and where to resume after `Verbatim`. rowan trees use reference-counted nodes, too heavy for batch formatting |
| tree-sitter | Rejected | Error recovery is automatic and uncontrollable, and the grammar lags behind rustc. It is also a poor fit for asking "can this macro argument be parsed strictly as an expression?" |
| syn | Rejected | Discards ordinary comments. A syntax error stops everything |
| rustc's parser | Rejected | Unstable internal API, against the independence requirement |

Three things are borrowed from rust-analyzer. [source]

- The parser reads only a sequence of token kinds and emits a flat list of events instead of building a tree directly.
- Left recursion (`a.b.c`) is expressed with `forward_parent`, which inserts a parent afterwards.
- The grammar can be entered at each entry point (expression, type, pattern, item, statement).

The list of syntax constructs follows `rust.ungram` and the Rust Reference.

### 2.2 Data layout

Everything is a flat array referenced by 32-bit indices. There is no per-node allocation.

```
tokens  : start[u32] end[u32] pair[u32] kind[u8] flags[u8]   pair = matching bracket
          flags = preceded by a newline / blank line / comment / joined to the next / string of several lines
comments: start end before_token kind same-line or own-line
nodes   : kind[u8] lo[u32] hi[u32] size[u32]                 preorder
```

- A token takes 16 bytes. Its fields are kept together, because the parser and the formatter usually read several of them at once.
- A node's first child follows it, and the next sibling is `size` further on. The tree can be read front to back without chasing pointers.
- `>>` `&&` `||` and so on are lexed one character at a time and combined using the "joined to the next" flag, so types and expressions can read them differently.
- `$name` is a single identifier token. No substitution and restoration as in rustfmt is needed.
- Display width is the byte length for ASCII and comes from a small table otherwise. rustfmt mixes `len()` (bytes) and display width in different places [source]; arf **uses display width everywhere**.

### 2.3 What is accepted

- The syntax edition and the style edition are separate values. The former affects keyword recognition (such as `async` in 2015), the latter the formatting rules.
- Parsing is **lenient**. Edition violations, unstable features and semantic errors are not reported. The accepted language may be wider than rustc's.
- On a syntax error, **nothing in that file is rewritten**; arf reports the position and exits with code 2. It does not format up to the error, so that broken code never looks formatted.
- `#[rustfmt::skip]` regions and files with `#![rustfmt::skip]` are left as written.
- Nesting is limited to 4,000 levels (500 in wasm). Beyond that it is treated like a syntax error. The CLI gives its threads 1 GiB of stack, but only the touched part is used.

### 2.4 Macros

Invocations follow rustfmt's rules [source: `macros.rs`, `parse/macros/mod.rs`]. The same parser is applied again to the token range of the arguments.

1. For `()` and `[]`, each argument is parsed as an expression, type, pattern, item and so on. If all of them parse, the invocation is formatted like a function call or an array. A trailing comma is kept or left out as in the input.
2. For `{}`, the contents are not formatted; only the indentation is adjusted.
3. If parsing fails, the original text is kept.

For `macro_rules!`, the left side of each arm is kept as written and the body is formatted as a sequence of statements. If any arm cannot be parsed, the whole definition is kept as written. `macro` 2.0 definitions are kept as written.

Inside macros, arf makes no rewrite that could change the meaning (shortening `a: a`, adding or removing trailing commas, removing brackets and so on).

So that reparsing nested macros does not grow exponentially, ranges that failed to parse are remembered and not tried twice.

## 3. Formatting algorithm

### 3.1 Comparison of approaches

| Approach | Complexity and properties | Fit with rustfmt's style |
|---|---|---|
| **Prettier-style IR (Prettier / Biome / Ruff / Oxfmt)** | Near linear if only groups are decided. Choosing among candidates (`best_fitting`) can be quadratic or worse under nesting | Flat/expanded alone cannot express "at most 60 columns", "only the first line has to fit" or "move to the next line". **It can if each node gets static attributes and a choice among a few candidates is added**. Chosen |
| Try with a given width (rustfmt's way) + memoization | Avoids exponential time, but grows faster than linearly with nesting | The most faithful. Rejected (3.9) |
| Πe ("A Pretty Expressive Printer") | O(nW⁴), with a proof of optimality [source] | Minimizes a global cost; rustfmt's local preferences are hard to turn into costs. Not linear either |
| dart format | Search in cost order, cut off at 10,000 attempts [source: `solver.dart`] | Same as above. Quality after the cut-off is unpredictable |

### 3.2 What is taken from prior work, and what is changed

| Mechanism in prior work [source] | arf |
|---|---|
| Biome / Ruff / Oxfmt: a printer with a stack walks a flat array of `FormatElement`s once | Adopted |
| Biome: `Interned` (sharing). Candidates do not rebuild common parts | Adopted and **made mandatory**. Every child is built exactly once; candidates refer to it by index |
| Oxfmt: a group records its width when flattened, and `fits` skips the group (`flat.rs`) | Adopted and taken all the way. Every element gets it at construction rather than on first visit, and the `fits` scan disappears |
| Biome / Ruff: `best_fitting!` measures candidates with `fits` in turn. Biome's own documentation warns that nesting can make it quadratic (`macros.rs`) | Candidate choice is kept, but made **without measuring**, from static attributes only |
| Ruff: `FirstLine` measures only the first line, `AllLines` the whole (noted as expensive) | The first-line width `head` is a static attribute. The whole is approximated by `lines` and `wmin` |
| Oxfmt / Biome: when hugging the last argument, the function body is memoized to avoid quadratic time (`arguments.rs`) | Sharing is mandatory, so no special measure is needed |
| Ruff: `fill` packs elements while measuring them in pairs with the next one | Adopted. Only elements that can be flat are allowed, and their width comes from attributes in O(1) |

### 3.3 IR and static attributes

```
Doc = token | constant string | comment | verbatim range
    | line break (flat: nothing or a space / forced / blank line)
    | Plain(range of tokens)                      // formatted already; its shapes are built only if it does not fit
    | Concat(range of children) | Indent(child) | Fill(range of children)
    | Row(items) | Column(items)                 // a list on one line / one item per line, sharing the items
    | Choice { one-line form, rule }              // the rule picks one candidate when it does not fit
    | Force(child) | Flat(child)                  // always break the outermost level / always flat
    | Mark, Brace, Else, Tail, Orphan, Shut       // placed by looking at the last output line (3.4)
```

Each Doc has the following attributes from the moment it is created. Each is computed from the children's attributes in O(number of children) and **does not depend on the column where the Doc is placed**.

| Attribute | Meaning | Used by |
|---|---|---|
| `flat` | Width on one line. **∞ if it contains a forced break or exceeds its width cap** | All rules |
| `head` | Width of the first line when broken | Overflowing last argument, chains |
| `open` | Width up to the first forced break, with the contents flat (`if cond {`, `f(a, \|x\| {`) | Right side of assignments |
| `lines` | Number of lines when only the outermost level is broken | "5 lines or more" in chains |
| `can_break` | Whether there is anywhere to break | Whether overflow is unavoidable |

The printer pushes the children of a `Concat` from right to left, and on the way adds up the width from just after each child to the next line break. It passes this on as `tail` (the width that must follow on the same line), so forgetting to count `;`, ` {` or `)?` is structurally impossible.

A **width cap** (60 for call arguments, 60 for chains, 18 for struct literals and so on) is expressed as "`flat = ∞` if exceeded". That it cannot go on one line is settled regardless of the column, so it propagates upwards and outer decisions stay O(1). The values are rustfmt's, and grow proportionally when `max_width` exceeds 100.

### 3.4 Printer

```
print(doc, flat?, indent, tail):
  for a Choice that is not flat:
    column + flat + tail ≤ width  → print the one-line form as "flat"
    otherwise                     → print the candidate returned by rule(column, indent, tail, attributes)
  otherwise print the Doc as is, or push its children
```

- There is no lookahead, backtracking, `fits` scan or undoing of output. It uses an explicit stack and does not recurse.
- Rules are written as `enum Rule` and `match`. They read only attributes, never the children's contents, and **always return one candidate**.
- Some elements look at the last output line: `{` and `else` after a multi-line condition, a line of a binary expression that continues after a short head, the body of an arm after a line that holds only the guard. They only ask "was there a line break since `Mark`?" and "is the current line only closing brackets?". Both concern output that is already decided, so linearity is preserved.
- Rules that depend on the layout of what precedes are chosen **at the position where that has been printed**. A `match` arm decides where to put its body at the column reached after printing the pattern and guard.

### 3.5 Conditions for linearity

Keep these when adding rules.

1. **Once per node**: the Doc for a syntax node is built exactly once. Candidates share it by index.
2. **Number and size of candidates**: a `Choice` has a constant number of candidates, and building one costs time proportional to the number of direct children. A child appears at most once within a candidate.
3. **Rules look only at attributes**: a decision is O(1) regardless of the number of children.
4. **Indices always point to smaller ones**: child index < parent index. The IR cannot contain a cycle.

From 1 and 2, the IR size and the attribute computation are O(n). The printer follows only one candidate per `Choice`, so it also visits O(n) Docs. The exception is **the output itself**: a line at depth d has 4d characters of indentation, so for pathological input the output is O(n·d).

What happens when condition 1 is broken was observed in the prototype: building `e` separately for the one-line and the vertical form of `{ e }` made nested input never finish.

Nesting depth and run time (Apple M4, including about 2 ms of startup, minimum of 15 runs). At depth 800 the output is 6–20 MB because of indentation.

| Shape | 100 | 200 | 400 | 800 | Output at 800 |
|---|---|---|---|---|---|
| `foo.bar(aa).baz(\|v\| …)` | 2.5 ms | 3.5 ms | 7.2 ms | 20.8 ms | 17.6 MB |
| closures with blocks | 2.6 ms | 3.3 ms | 5.8 ms | 14.9 ms | 12.5 MB |
| `match` | 2.7 ms | 3.7 ms | 8.3 ms | 25.3 ms | 20.0 MB |
| `foo.bar(…).baz(1)?` | 2.6 ms | 3.1 ms | 4.8 ms | 10.3 ms | 6.4 MB |
| `if`/`else` | 2.5 ms | 2.9 ms | 5.0 ms | 12.9 ms | 6.4 MB |

On the first shape, rustfmt took 5.3 s at depth 10 and more than 60 s at depth 12. [prototype]

### 3.6 Rules, and the principles for doing better than rustfmt

The principles, strongest first, are those of `tests/better/principles.toml`.

1. **keep-content**: never delete a comment or a token, and never move one so that its meaning changes.
2. **never-give-up**: always format valid code.
3. **fit-width**: if a layout fits, never choose one that overflows.
4. **comments-stay-inline**: adding an inline comment does not move the line breaks.
5. **outside-in**: break from the outermost syntax inwards. If breaking the outer level is enough, leave the inner one closed.
6. Otherwise follow rustfmt's preferences.

"Choose a layout that fits" is an approximation based on attributes, not a global optimization.

Each construct has a few candidates. The conditions are checked from the top and the first match wins.

| Construct | Candidates when it does not fit on one line |
|---|---|
| Calls, arrays, tuples, macro arguments | (1) open only the last argument (2) for `format!`-like macros, 3 lines: before the format string, the format string, the rest (3) pack short simple elements (4) one element per line |
| Chains | (1) open only the last element (2) one element per line. If the root is no wider than one indent, join the first element to it |
| Assignment, `let`, fields | (1) fits on one line on the next line → next line (2) `open` does not fit on the same line but does on the next → next line (3) open on the same line |
| Binary operators | (1) if the last operand is a block, open it in place (2) vertical, with the operator at the start of each line. If the head is short, the second operand stays on the same line |
| `match` arms | (1) one line after `=>` (2) one line if wrapped in `{}` (3) open after `=>` (4) wrap in `{}` and open. After a line holding only the guard, always `{}` |
| Indexing | (1) one line if the index moves to the next line after `[` (2) open the contents |
| Closures | if the body is a block, `match`, struct literal and so on, open it in place. Otherwise wrap it in `{}` |

For `name: Type = value` in `const` and `static`, outside-in and fit-width give the following table. Type annotations on `let` behave like rustfmt's.

| Order | Form | Chosen when |
|---|---|---|
| 1 | everything on one line | it fits |
| 2 | `name: Type =` on one line, the value on the next | that line fits (as rustfmt) |
| 3 | type starts on the next line, on one line | it fits |
| 4 | type starts on the next line, opened from the outside in | it fits with everything broken |
| 5 | type opened on the same line | 4 does not fit and this does |

Where a rustfmt rule **adds or removes tokens**, such as removing a block to fit on one line, both forms are built as candidates while constructing the IR. Only the IR construction looks at differences between style editions.

### 3.7 Comments, blank lines, idempotence

- A comment is attached to the next token. Each construct places comments at meaningful positions itself. Comments that nothing claims are always printed by the common routine that prints tokens.
- A line comment is always followed by a line break. An inline block comment is just a string with a width and does not change the line-breaking rules.
- Comment contents are not changed; only their indentation is adjusted.
- Blank lines are read only as "zero or one".
- The input the formatter may read is limited to an **enumerated set of facts**: the token sequence, the comments and their positions (same line or own line), the presence of blank lines and so on. The original line breaks and columns are not used, except in ranges kept verbatim. `format(format(x)) = format(x)` is checked by the safety division.

### 3.8 Match rate with rustfmt, and remaining differences

Values from `tests/run.py parity`. The corpora formatted by the reference rustfmt (the one in 1.100.1) are passed through arf and compared line by line.

| Corpus | Files | Lines | Line match | Identical files |
|---|---|---|---|---|
| ripgrep | 91 | 46,249 | 99.88% | 93.4% |
| serde | 206 | 38,293 | 99.82% | 96.6% |
| regex | 117 | 128,699 | 99.93% | 91.5% |
| tokio | 582 | 137,419 | 99.92% | 96.0% |
| Total | 996 | 350,660 | **99.90%** | 95.4% |

With the original line breaks removed from the input it is still 99.87%: the result depends very little on where the lines were broken. On rust-analyzer (1,091 files, 500,000 lines) it was 99.57%. Most of the rest is where rustfmt gave up on code containing long strings.

**Deliberate differences**

| Case | rustfmt | arf |
|---|---|---|
| Statement with an unbreakable long string or comment | gives up on the whole statement and keeps it as written | formats it |
| Comment in the middle of an expression or type | sometimes deletes it or gives up | always keeps it |
| Long type in a `const` | opens the type on the same line and may overflow | table in 3.6 |
| Condition or `match` scrutinee at the width boundary | forgets to count ` {` or `;` and overflows, or moves only `{` to the next line | counts it |
| Closure whose parameters are broken | indents to align with a column | normal indentation |
| Alignment of trailing comments | aligns only in some lists | aligns in slightly different places |

**Differences from approximation**. In rustfmt, an outer call hands the inner one a budget of "60 columns left" and compares **the number of lines actually produced** within it. arf decides from column-independent attributes only, so the following may not match.

- Which level opens when calls with a single argument are nested 3 or more deep
- The line count in the chain rule "open in place if 5 lines or more"
- Whether `a.b().c(…)` is broken at the arguments or at the chain

### 3.9 Rejected: trying with a given width

Follow the same steps as rustfmt, but return fixed-size measurements instead of strings and memoize them by `(node, remaining width, indent)`. On randomly generated expressions and types it matched rustfmt in 12,871 cases with 0 output mismatches (3 failures in the prototype only), making it the most faithful approach. [prototype] It was rejected for three reasons.

- On nested similar expressions the number of evaluations **grows faster than linearly**: 509 at depth 8, 1,590 at 12, 20,286 at 40. A separate cut-off mechanism would be needed.
- It copies procedures that return "failure", so never giving up would have to be bolted on.
- It copies rustfmt's internal circumstances rule by rule, which conflicts with the goal of consistent rules.

### 3.10 Settings that change tokens

`group_imports`, `imports_granularity`, `use_field_init_shorthand` and `format_code_in_doc_comments` rewrite the source before formatting (`src/rewrite.rs`). The formatter proper verifies that "every input token is printed exactly once", so adding and removing tokens happens outside it. After rewriting, the source is read again to check that the set of names brought in by `use`, the sequence of other tokens and all non-doc comments are unchanged. If none of these settings is used, this stage does not run.

- `use` declarations are expanded into paths, then common prefixes are merged into a tree. `use a::b;` imports more than types, so it does not become `a::b::{self}`.
- A `use` with an attribute or comment is not merged, only grouped. `Item` does not split it either (rustfmt duplicates the attribute and splits).
- A comment followed by a blank line is treated as a heading and not moved across. rustfmt does not distinguish it and moves it.
- Nothing is rewritten inside macro definitions, macro arguments or `rustfmt::skip`.
- Code in doc comments is formatted as a function body. Hidden lines (`# `) are turned into comments while doing so. The width, including indentation and `/// `, is kept within `max_width` (rustfmt does not count the indentation). Blocks that do not parse, and `text`, `ignore` and `compile_fail` blocks, are not touched.

## 4. Three examples

`max_width = 30`. All are determined by the tables in 3.6 alone. The expectations are in `tests/better/const_*`.

### 4.1 `test_simple_1`: form 3

`const a: B<AAAAABBBBBCCCCCDD> =` is 31 columns, so form 2 does not fit. Moving the type to the next line gives 4 + 20 + 5 for ` = 0;` = 29 columns.

```rust
const a:
    B<AAAAABBBBBCCCCCDD> = 0;
```

- `test_simple_0`, one character shorter, fits form 2 in exactly 30 columns, and only the value moves to the next line, as in rustfmt.
- For a longer type such as `B<AAAAABBBBBCCCCCDDDDDDD>`, form 3 is 34 columns and the longest line of form 4 is 31, both too wide. Opening on the same line fits in 27 columns, giving form 5, the same as rustfmt.

### 4.2 `test_simple_4` with one G removed: form 4

rustfmt's `    >::D<CC, DD, EE, FF, GGGG> =` is 32 columns, over the limit. It does not subtract the 2 columns of ` =` only when laying out the type on the next line. [source] After moving the type to the next line, arf decides from left to right.

1. `<A<BBB, CCC, DDD>>::C<BBBB>` and the following `::D<` (`tail`) are 4 + 27 + 4 = 35 columns and do not fit. Open `C<>`.
2. `    >::D<CC, DD, EE, FF, GGGG>` plus the `tail` ` = 0;` does not fit. Open `D<>`.

```rust
const a:
    <A<BBB, CCC, DDD>>::C<
        BBBB,
    >::D<
        CC,
        DD,
        EE,
        FF,
        GGGG,
    > = 0;
```

### 4.3 `test_simple_5`: form 4

rustfmt settles `B<CC, DD, EE>` flat, then fails because `::FFFFFFFFFF` does not fit, and returns the source unchanged. In arf, the decision about `B<…>` includes `::FFFFFFFFFF = 0;` as `tail` from the start. It does not fit on the next line either (4 + 33 columns), so `B<>` is opened.

```rust
const a:
    A::B<
        CC,
        DD,
        EE,
    >::FFFFFFFFFF = 0;
```

## 5. Output safety check

Done in memory whenever the output differs from the input (`src/verify.rs`). If nothing changed, nothing can be broken.

1. The printer records the indices of the tokens and comments it prints. Every input token and comment must appear **exactly once**, in the original order except within ranges that may be reordered (`use` and `mod`).
2. The output must read back as the recorded token sequence. It is not lexed into a second token table: since a lexer always takes the longest token, it is enough to compare each expected token with the text and to check that what follows cannot extend it. Stretches that are the same in the input and the output are compared as a whole. Errors such as a string cut in the middle, `+=` split apart, or a line comment swallowing the code after it are caught here.

The only things that may be dropped or added are `,` `;` `()` `{}` `|` `:` `<>`, empty `where` clauses, and the boundaries of merged `derive`s. On failure nothing is written and arf reports an internal error with exit code 2. The cost is about 10% of the total for a file that changes everywhere, and next to nothing for a file that changes in a few places.

Syntax trees are not compared. That `{}` and `()` are added and removed correctly is verified by comparing with rustfmt in the tests.

## 6. Performance

Apple M4 (10 cores), medians from `bench/run.py`.

| Workload | arf | rustfmt | Ratio |
|---|---|---|---|
| one file with only `fn main() { return; }` | 3.6 ms | 20.9 ms | 6x |
| one file of about 500 lines | 3.8 ms | 22.0 ms | 6x |
| one file of about 100,000 lines | 47 ms | 446 ms | 9x |
| `--check` on 1,091 files (500,000 lines) | 38 ms | 1,819 ms | 48x |
| rewriting 1,091 files | 98 ms | 2,064 ms | 21x |
| chain of 2,000 calls | 4.8 ms | 332 ms | 69x |
| function calls 500 deep | 4.5 ms | stopped after 30 s | |

- Parallelism is per file, handing out large files first. `std::thread::scope` and one `AtomicUsize` are enough.
- Only files that change are written, to a temporary file which then replaces the original.
- The results of searching for config files and `Cargo.toml` are cached per directory.
- No `unsafe` is used. When processing one file, formatting (IR construction and printing) takes a little more than half of the time.
- **Code on one line that is formatted already** becomes a single leaf, `Plain` (`src/fmt/plain.rs`): statements, arguments, arms, fields, heads of functions and blocks. A quick look at the tree and the gaps between tokens decides whether the one-line form is certain to be the source text. Shapes for breaking are not built, on the assumption that the code fits. If the printer reaches a leaf that does not, it has the shapes of that leaf built on the spot and goes on with them. Leaves are used only where nothing around them depends on how they would break, such as at the start of a line.
- Tokens that keep their spacing are joined into one leaf, so runs like `pub fn name` are copied in one piece.
- Each thread keeps its buffers from one file to the next. Together with inline storage for short lists, hardly any memory is allocated per node.
- The released binaries for Linux and macOS are built with a profile recorded while formatting this repository (`.github/workflows/release.yml`), which makes them about 10% faster than a plain `cargo build --release`. The table shows the plain build.

## 7. wasm

- The core is `arf::format(source, config) -> Result<String, Error>`, which touches no files, threads, clock or environment variables.
- `demo/` is a thin wrapper for `wasm32-unknown-unknown`, about 540 KB (180 KB gzipped).
- Parsing and IR construction recurse, so wasm has a lower nesting limit and returns an error before the stack overflows. CI checks this.

## 8. Not supported

- Rules specific to style edition 2027 (treated like 2024)
- `macro` 2.0 definitions
- Settings not in the README table. Fine-grained cosmetic preferences break the consistency of the rules, and those that rewrite comments or strings (such as `wrap_comments`) change the content, so they are not added

## 9. References

- rustfmt: <https://github.com/rust-lang/rustfmt> (`src/overflow.rs` `chains.rs` `pairs.rs` `lists.rs` `expr.rs` `matches.rs` `closures.rs` `items.rs` `macros.rs`)
- Biome: <https://github.com/biomejs/biome/tree/main/crates/biome_formatter>
- Ruff: <https://github.com/astral-sh/ruff/tree/main/crates/ruff_formatter>
- Oxfmt: <https://github.com/oxc-project/oxc/tree/main/crates> (`oxc_formatter_core`, `oxc_formatter`)
- rust-analyzer's parser: <https://github.com/rust-lang/rust-analyzer/tree/master/crates/parser>
- Porncharoenwase, Pombrio, Torlak, "A Pretty Expressive Printer", OOPSLA 2023: <https://arxiv.org/abs/2310.01530>
- The dart_style solver: <https://dart.googlesource.com/dart_style/+/refs/heads/main/lib/src/back_end/solver.dart>
