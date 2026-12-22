<div align="center">

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
  <img src="assets/logo-light.svg" width="190" alt="arf.">
</picture>

<br><br>

**The Rust formatter that never gives up.**

`rustfmt`'s style in O(n) time — 48× faster, zero dependencies, and your comments survive.

[**Try in Browser (WASM)**](https://arf-demo-0da87827.nahco3-ta.workers.dev) · [Install](#install) · [Switch from rustfmt](#switch-from-rustfmt) · [Benchmarks](#benchmarks) · [Design](docs/design.md)

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/bench-dark.svg">
  <img src="assets/bench-light.svg" width="720" alt="Bar chart: arf takes 38 ms (48× faster), rustfmt takes 1,819 ms">
</picture>

<sub><code>--check</code> on 1,091 files (500,000 lines, rust-analyzer) on Apple M4. <code>arf</code> runs in parallel; <code>rustfmt</code> runs single-threaded. <a href="#benchmarks">All benchmarks →</a></sub>

<br><br>

| **38 ms** | **99.90%** | **O(n)** | **0** |
| :---: | :---: | :---: | :---: |
| 500k LOC checked (48× faster) | `rustfmt` line parity | guaranteed linear time | dependencies & `unsafe` |

</div>

---

## Where `rustfmt` fails, `arf` finishes

`rustfmt` silently drops comments, turns valid code into compile errors, or bails out on entire statements when a single string overflows. `arf` formats everything around it — and verifies the result before touching disk.

**Input:**

```rust
fn wait(
    timeout: // in seconds
        u32,
    retries : u32,
) {
}
```

<table>
<tr>
<th width="50%" align="left">rustfmt — swallows the type into the comment (won't compile)</th>
<th width="50%" align="left">arf — fixes spacing, preserves valid code</th>
</tr>
<tr>
<td valign="top">

```rust
fn wait(timeout: // in seconds u32, retries: u32
) {
}
```

</td>
<td valign="top">

```rust
fn wait(
    timeout: // in seconds
        u32,
    retries: u32,
) {
}
```

</td>
</tr>
</table>

<details>
<summary><b>More examples: deleted comments &amp; giving up on long strings</b></summary>

#### 1. `rustfmt` silently deletes inline comments

<table>
<tr>
<th width="50%" align="left">Input &amp; arf output</th>
<th width="50%" align="left">rustfmt output (comments gone)</th>
</tr>
<tr>
<td valign="top">

```rust
pub struct Retry {
    pub delay: /* milliseconds */ u64,
    pub limit: /* 0 = forever */ u32,
}
```

</td>
<td valign="top">

```rust
pub struct Retry {
    pub delay: u64,
    pub limit: u32,
}
```

</td>
</tr>
</table>

#### 2. `rustfmt` gives up on the whole statement when a string is too long

**Input &amp; `rustfmt` output (untouched):**

```rust
fn build() -> Command {
    Command::new("arf").about("A formatter that keeps going even when a single string literal is much longer than the line width").arg(Arg::new("check")   .long("check"))
}
```

**`arf` output:**

```rust
fn build() -> Command {
    Command::new("arf")
        .about(
            "A formatter that keeps going even when a single string literal is much longer than the line width",
        )
        .arg(Arg::new("check").long("check"))
}
```

</details>

Every deliberate divergence from `rustfmt` is backed by explicit principles and test cases in [`tests/better`](tests/better).

## Why arf

- **Fast, with no performance cliffs.** 500,000 lines in **38 ms**. Layout runs in linear time with zero backtracking, so deeply nested code never triggers exponential slowdowns.
- **Verified before every write.** Before writing any changed file, `arf` checks in memory that every input token and comment is intact and re-lexes identically. On a syntax error, nothing is touched.
- **Drop-in `rustfmt` compatibility — plus nightly options on stable.** Reads your existing `rustfmt.toml` and matches **99.90%** of lines across `ripgrep`, `serde`, `regex`, and `tokio`. Supports `group_imports`, `imports_granularity`, `ignore`, and `format_code_in_doc_comments` without needing a nightly toolchain.
- **Standalone by design.** Zero dependencies, zero `unsafe`, and no `rustc` internals. Compiles on stable Rust to a single binary or WebAssembly.

## Install

```bash
# macOS & Linux
curl -fsSL https://github.com/nahco314/arf/releases/latest/download/install.sh | sh

# Windows (PowerShell)
powershell -c "irm https://github.com/nahco314/arf/releases/latest/download/install.ps1 | iex"

# From source (Rust 1.95+)
cargo install --git https://github.com/nahco314/arf
```

## Usage

Use `cargo arf` anywhere you used `cargo fmt`:

```bash
cargo arf                  # format the current package (or workspace at root)
cargo arf --all            # format the entire workspace
cargo arf -p my-crate      # format a specific package
cargo arf --check          # check formatting in CI (exit 1 on diff)
```

Or format files, directories, and stdin directly with `arf format`:

```bash
arf format src/            # rewrite *.rs files in place
arf format --check src/    # list files that need formatting
arf format - < in.rs       # stdin → stdout
```

`arf format` touches only the paths you pass and does not follow `mod foo;` declarations. See the [CLI reference](docs/cli.md) for all flags and exit codes.

## Switch from rustfmt

```bash
arf migrate            # preview migration plan & diff size
arf migrate --write    # apply changes
```

`arf migrate` updates `cargo fmt` / `rustfmt` references across `.github/workflows`, `Makefile` / `justfile`, shell scripts, git hooks (`.husky`, `.git/hooks`, `pre-commit`, `lefthook`), `.cargo/config.toml`, and `.vscode/settings.json` — while telling you upfront how many lines `arf` would format differently and what still needs manual review.

## Benchmarks

Medians from `bench/run.py` on an Apple M4 (10 cores, plain `cargo build --release`):

| Workload | `arf` | `rustfmt` | Speedup |
| :--- | ---: | ---: | ---: |
| Single trivial file (`fn main() { return; }`) | **3.6 ms** | 20.9 ms | **6×** |
| Single file (~500 lines) | **3.8 ms** | 22.0 ms | **6×** |
| Single file (~100,000 lines) | **47 ms** | 446 ms | **9×** |
| `--check` on 1,091 files (500,000 lines) | **38 ms** | 1,819 ms | **48×** |
| Rewriting 1,091 files (500,000 lines) | **98 ms** | 2,064 ms | **21×** |
| Chain of 2,000 method calls | **4.8 ms** | 332 ms | **69×** |
| Function calls nested 500 deep | **4.5 ms** | stopped after 30 s | **>6,600×** |

<sub>`rustfmt` runs on one thread; `arf` parallelizes across files via `std::thread::scope`. On nested chained closures (`foo.bar(aa).baz(|v| ...)`), `rustfmt` takes 5.3 s at depth 10 and >60 s at depth 12; `arf` formats depth 800 in 20.8 ms.</sub>

## Editor setup & Configuration

Most projects need zero config changes — `arf` automatically reads `rustfmt.toml` / `.rustfmt.toml` and detects the edition from `Cargo.toml`.

<details>
<summary><b>Editor setup (VS Code, Neovim, Helix, Zed)</b></summary>

Any editor that pipes buffers through a formatter can call `arf format -`, or `arf format --stdin-filepath <path>` when the working directory is not the file's directory.

**VS Code / rust-analyzer** (`settings.json`):

```json
{
  "rust-analyzer.rustfmt.overrideCommand": ["arf", "format", "-"]
}
```

**Neovim** ([conform.nvim](https://github.com/stevearc/conform.nvim)):

```lua
require("conform").setup({
  formatters = {
    arf = {
      command = "arf",
      args = { "format", "--stdin-filepath", "$FILENAME" },
    },
  },
  formatters_by_ft = { rust = { "arf" } },
})
```

**Helix** (`languages.toml`):

```toml
[[language]]
name = "rust"
formatter = { command = "arf", args = ["format", "-"] }
```

**Zed** (`settings.json`):

```json
{
  "languages": {
    "Rust": {
      "formatter": {
        "external": {
          "command": "arf",
          "arguments": ["format", "--stdin-filepath", "{buffer_path}"]
        }
      }
    }
  }
}
```

</details>

<details>
<summary><b>Supported <code>rustfmt.toml</code> options (★ = nightly-only in rustfmt, works on stable in arf)</b></summary>

Options can also be passed via `--config KEY=VALUE` (except `ignore`). Unsupported options are ignored with a warning.

| Option | Default | Description |
| :--- | :--- | :--- |
| `max_width`, `tab_spaces`, `hard_tabs` | `100`, `4`, `false` | Line width and indentation |
| `use_small_heuristics` | `Default` | Single-line heuristics (`Default`, `Max`, `Off`) |
| `newline_style` | `Auto` | Line endings (`Auto`, `Unix`, `Windows`, `Native`) |
| `use_field_init_shorthand` | `false` | Rewrite `S { a: a }` as `S { a }` |
| `edition`, `style_edition` | auto (`2024`) | Syntax edition and formatting style edition |
| `ignore` ★ | none | Paths to skip, using `.gitignore` syntax (`*`, `?`, `**`, `!`) |
| `group_imports` ★ | `Preserve` | Group `use` items (`StdExternalCrate`, `One`, `Preserve`) |
| `imports_granularity` ★ | `Preserve` | Merge `use` trees (`Crate`, `Module`, `Item`, `One`, `Preserve`) |
| `format_code_in_doc_comments` ★ | `false` | Format Rust code blocks inside doc comments |

Edition resolution order: `--edition` → `Cargo.toml` (including workspace inheritance) → `rustfmt.toml` → `2024`.

</details>

## Under the hood

```text
source ──▶ lexer ──▶ flat syntax tree ──▶ IR (bottom-up widths) ──▶ linear printer ──▶ token verifier ──▶ file
```

- **Flat data, zero per-node allocations.** Tokens (16 bytes each), comments, and syntax nodes live in contiguous 32-bit indexed arrays; buffers are reused across files per thread.
- **No backtracking, no `fits` scans.** Each Prettier-style IR node precomputes its static widths once, bottom-up. Every layout decision is O(1) and has no failure state.
- **Lazy formatting for already-clean code.** One-line constructs that are already formatted stay as `Plain` leaves and only expand if they overflow.

Read the full architecture and algorithm write-up in [`docs/design.md`](docs/design.md).

## Limitations

- Output is **99.90%** identical to `rustfmt`, not 100%: `arf` uses column-independent attributes instead of greedy backtracking (see [remaining differences](docs/design.md#38-match-rate-with-rustfmt-and-remaining-differences)).
- Only the `rustfmt.toml` options listed above are supported.
- `macro` 2.0 definitions and macro invocations whose arguments do not parse as Rust are preserved verbatim.
- Style edition 2027-specific rules are not yet implemented.

## Development & Docs

```bash
cargo build --release
tests/run.py --arf target/release/arf --no-corpus   # quick test suite
demo/build.sh && node demo/check.mjs                # wasm build & check
```

- [CLI reference](docs/cli.md) · [Design & algorithm](docs/design.md) · [Testing & benchmarks](docs/testing.md) · [Language survey](docs/language.md)

## License

Dual-licensed under [Apache License 2.0](LICENSE-APACHE) or [MIT License](LICENSE-MIT), at your option.
