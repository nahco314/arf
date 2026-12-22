<img src="assets/icon.svg" width="64" height="64" alt="">

# arf

A fast Rust formatter in rustfmt's style that does not give up on hard code.

[Try it in your browser](https://arf-demo-0da87827.nahco3-ta.workers.dev) (the formatter runs locally, as wasm)

## Why arf

- **Fast.** `--check` on 1,091 files (500,000 lines) takes 38 ms; rustfmt takes 1.7 s. Deep nesting does not slow it down.
- **Never gives up.** A long string literal or a comment in an odd place makes rustfmt leave whole statements unformatted. arf formats everything around it.
- **Never corrupts.** Before writing a file, arf checks that every token and comment is still there. On a syntax error it changes nothing.
- **Standalone.** No rustc internals and no dependencies. It builds with stable Rust and runs in wasm.
- **Close to rustfmt.** On 350,000 lines of real code formatted by rustfmt (ripgrep, serde, regex, tokio), 99.90% of lines match.

## Install

Linux and macOS:

```bash
curl -fsSL https://github.com/nahco314/arf/releases/latest/download/install.sh | sh
```

Windows:

```powershell
powershell -c "irm https://github.com/nahco314/arf/releases/latest/download/install.ps1 | iex"
```

From source (Rust 1.95 or later):

```bash
cargo install --git https://github.com/nahco314/arf
```

## Quick start

```bash
arf format src/              # rewrite in place
arf format --check src/      # list files that need formatting (exit code 1 if any)
arf format - < in.rs         # stdin to stdout
arf format --edition 2021 --config max_width=120 src/
```

Directories are searched for `*.rs` files. `arf format` formats only what you pass and does not follow `mod foo;`. Exit codes are 0 for success, 1 when `--check` finds unformatted files and 2 for errors. See the [CLI reference](docs/cli.md).

## cargo arf

`cargo arf` is the counterpart of `cargo fmt`.

```bash
cargo arf                  # format the current package
cargo arf --all            # format the whole workspace
cargo arf -p my-crate      # format one package
cargo arf --check          # for CI
```

## Migrating from rustfmt

arf reads your `rustfmt.toml`, so most projects need no configuration changes.

```bash
arf migrate            # print the migration plan
arf migrate --write    # apply it
```

Expect a small one-time diff (see [differences from rustfmt](#differences-from-rustfmt)). Settings that arf does not support are ignored with a warning.

## Editor setup

Every editor that can pipe a buffer through a command can use `arf format -`, or `arf format --stdin-filepath <path>` if it does not start the command in the directory of the file.

**VS Code and other rust-analyzer clients** (`settings.json`):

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
    "Rust": { "formatter": { "external": { "command": "arf", "arguments": ["format", "--stdin-filepath", "{buffer_path}"] } } }
  }
}
```

With `-`, the edition and `rustfmt.toml` are looked up from the working directory, and `ignore` does not apply. `--stdin-filepath` uses the path instead.

## Configuration

arf reads `rustfmt.toml` / `.rustfmt.toml`, and `--config` sets the same options (except `ignore`). Names and values are rustfmt's. Options marked ★ are nightly-only in rustfmt.

| Option | Default | Description |
|---|---|---|
| `max_width`, `tab_spaces`, `hard_tabs` | 100, 4, false | Line width and indentation |
| `use_small_heuristics` | `Default` | When short expressions stay on one line. `Max`: whenever they fit the width. `Off`: always break struct literals and `if` |
| `newline_style` | `Auto` | Line endings: `Unix`, `Windows`, `Native` |
| `ignore` ★ | none | Files not to format, in `.gitignore` syntax (`*` `?` `**` `!`) |
| `group_imports` ★ | `Preserve` | `StdExternalCrate` separates `use` declarations into std, external and own crate. `One` puts them in one group |
| `imports_granularity` ★ | `Preserve` | How `use` declarations are merged: `Crate`, `Module`, `Item`, `One` |
| `use_field_init_shorthand` | false | Turn `S { a: a }` into `S { a }` |
| `format_code_in_doc_comments` ★ | false | Also format code in doc comments |
| `edition`, `style_edition` | see below | Syntax and style version |

The edition comes from `--edition`, then `Cargo.toml` (including workspace inheritance), then `rustfmt.toml`, and defaults to 2024.

## Differences from rustfmt

rustfmt 1.100.1 fixes none of the whitespace in this code:

```rust
fn build() -> Command {
    Command::new("arf").about("A formatter that keeps going even when a single string literal is much longer than the line width").arg(Arg::new("check")   .long("check"))
}
```

arf prints:

```rust
fn build() -> Command {
    Command::new("arf")
        .about(
            "A formatter that keeps going even when a single string literal is much longer than the line width",
        )
        .arg(Arg::new("check").long("check"))
}
```

arf also keeps comments that rustfmt deletes, and in some places chooses a layout that fits where rustfmt's overflows. Each deliberate difference has a test case in [tests/better](tests/better); [the design document, 3.8](docs/design.md#38-match-rate-with-rustfmt-and-remaining-differences), summarizes them.

Limitations:

- The output is not identical to rustfmt's. arf approximates some of rustfmt's greedy decisions, such as which level of nested calls to open.
- Only the options in the table above are supported.
- Some code is kept as written: `macro` 2.0 definitions, and macro arguments that do not parse as Rust.
- Rules specific to style edition 2027 are not implemented.

## Benchmarks

Medians from `bench/run.py` on an Apple M4.

| Workload | arf | rustfmt | Ratio |
|---|---|---|---|
| one file with only `fn main() { return; }` | 3.6 ms | 20.9 ms | 6x |
| one file of about 500 lines | 3.8 ms | 22.0 ms | 6x |
| one file of about 100,000 lines | 52 ms | 486 ms | 9x |
| `--check` on 1,091 files (500,000 lines) | 38 ms | 1,722 ms | 46x |
| chain of 2,000 method calls | 4.8 ms | 332 ms | 69x |
| function calls nested 500 deep | 4.5 ms | stopped after 30 s | |

rustfmt runs on one thread; arf works on files in parallel.

## How it works

A hand-written parser builds a flat syntax tree. The tree becomes a Prettier-style document in which every node knows its widths, computed once, bottom-up. The printer uses them to choose a layout without lookahead or backtracking, so formatting takes linear time and has no way to fail. Before anything is written, the output is checked against the tokens and comments of the input. Details are in [docs/design.md](docs/design.md).

## Development

```bash
cargo build --release
tests/run.py --arf target/release/arf --no-corpus   # quick check
demo/build.sh && node demo/check.mjs                # wasm build
```

The full test suite needs a reference rustfmt and external code; see [docs/testing.md](docs/testing.md).

- [docs/cli.md](docs/cli.md): command-line reference
- [docs/design.md](docs/design.md): parser and formatting algorithm
- [docs/testing.md](docs/testing.md): tests and benchmarks
- [docs/language.md](docs/language.md): survey of implementation languages

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option. Unless you state otherwise, any contribution you submit for inclusion is dual licensed as above, without additional terms.
