# Command line

```
arf format [options] <PATH>...     format files and directories in place
arf format [options] -             format standard input to standard output
arf migrate [--write]              move a project from rustfmt to arf
cargo arf [options]                format packages, like `cargo fmt`
arf help [COMMAND]                 show the options
```

`tests/cli/contract.py` checks every point below.

## Formatting options

Accepted by `arf format` and `cargo arf`.

| Option | Meaning |
|---|---|
| `--check` | Do not write. Print the path of every file that needs formatting, one per line. For standard input, print nothing |
| `--edition EDITION` | Edition of the code. Default: the nearest `Cargo.toml`, then the configuration file, then 2024. For `cargo arf`, the edition of the target |
| `--style-edition EDITION` | Edition of the style. Default: the configuration file, then the edition |
| `--config KEY=VALUE,...` | Override options of `rustfmt.toml`, except `ignore`. Unknown options are errors |
| `-q`, `--quiet` | Do not print the summary line on standard error |

Exit status: `0` success, `1` `--check` found unformatted files, `2` error (syntax, input or output, usage). `2` wins over `1`. `arf` without arguments prints its help to standard error and exits with `2`.

## `arf format`

| Topic | Rule |
|---|---|
| Files | Rewritten in place, with nothing on standard output and a one-line summary (file counts and elapsed time) on standard error. A formatted file is not touched, not even its modification time. Permissions are kept |
| Directories | `*.rs` files are formatted recursively, except in `target` and in anything that starts with `.` |
| `mod foo;` | Not followed, unlike rustfmt. Only the given files are formatted |
| `-` | Reads standard input, writes standard output. Cannot be combined with paths |
| `--stdin-filepath PATH` | Reads standard input as if it were `PATH`: its directory decides the configuration and the edition, an ignored file is printed unchanged, and errors name it. The file does not have to exist. `-` can be left out |
| Syntax errors | The input stays as it is. Standard error gets `path:line:column: message`, with `<stdin>` for standard input. Standard output is empty. The other files are still formatted |
| Invalid UTF-8 | Like a syntax error |
| Line endings | A file with CRLF keeps CRLF. A byte order mark is removed |

## Configuration files

The first `rustfmt.toml` or `.rustfmt.toml` in the directory of the file or its parents. Names, values and defaults are those of rustfmt. The command line wins.

- `ignore` can only be set here. Matching files are skipped silently, even if given directly.
- An option that arf does not support is ignored with a warning, unless it is set to what arf does anyway (the default of rustfmt).

## `cargo arf`

Formats what `cargo fmt` formats: every target of the selected packages, and the modules they declare. Other `*.rs` files in a package, such as test fixtures, are not touched.

| Option | Meaning |
|---|---|
| (none) | The current package. In the root of a workspace, every package of the workspace |
| `-p`, `--package PACKAGE...` | The given packages of the workspace |
| `--all` | Every package of the workspace, and the local packages they depend on, even outside of it |
| `--manifest-path PATH` | The package of this `Cargo.toml` |
| `-v`, `--verbose` | List the files on standard error |
| `-q`, `--quiet` | Do not print the summary line on standard error |
| `--` | Ignored, so that `cargo fmt -- --check` translates directly |

- Modules are found as in rustfmt: `#[path]`, `#[cfg_attr(..., path)]`, nested inline modules, `mod.rs`, and declarations in `cfg_if!` and `cfg_select!`. `#[rustfmt::skip]` on a module skips its files.
- A missing module file is not an error, unlike in rustfmt. It may be generated, or belong to another platform.
- It also works in a subdirectory of a package, where `cargo fmt` fails.
- The configuration file is looked up for each file, not for each target.

## `arf migrate`

Prints how it would move the repository from rustfmt to arf. `--write` applies the changes. Rust files and `rustfmt.toml` are never changed.

It reports how many files and lines arf would format differently (added or removed lines, whichever is more) and which options in `rustfmt.toml` arf does not support, and it replaces `cargo fmt` and `rustfmt` in:

| Where | Notes |
|---|---|
| `.github/workflows` | Adds a step that installs this version of arf to each job, if it runs on Ubuntu or macOS. Other jobs are left to you |
| `Makefile`, `*.mk`, `justfile`, `*.just` | In recipes |
| `*.sh`, shell scripts, `.husky`, `.git/hooks` | |
| pre-commit and lefthook | `entry:` and `run:` |
| `.cargo/config.toml` | Aliases of `fmt` |
| `.vscode/settings.json` | Sets `rust-analyzer.rustfmt.overrideCommand`, only if the file exists |

A command is only replaced if arf accepts all of its arguments. Everything else is listed with its line: what has to be changed by hand and why, and every other mention of rustfmt. Only the command itself changes; comments, layout and line endings stay. Files ignored by git, and `vendor`, `third_party`, `node_modules` and `target`, are not searched.

## Editors

Any editor that formats through standard input can run `arf format --stdin-filepath <path of the file>`.

rust-analyzer starts the command in the directory of the file, so this is enough to find the configuration and the edition:

```json
"rust-analyzer.rustfmt.overrideCommand": ["arf", "format", "-"]
```

## Installing

```bash
curl -fsSL https://github.com/nahco314/arf/releases/latest/download/install.sh | sh     # macOS, Linux
irm https://github.com/nahco314/arf/releases/latest/download/install.ps1 | iex          # Windows
```

Both install `arf` and `cargo-arf` after checking them against `SHA256SUMS`, and are controlled by environment variables:

| Variable | Default |
|---|---|
| `ARF_VERSION` | The latest release |
| `ARF_INSTALL_DIR` | `$CARGO_HOME/bin` (`~/.cargo/bin`) if it exists, or `~/.local/bin` |
| `ARF_DOWNLOAD_BASE` | `https://github.com/nahco314/arf/releases` |

With a pipe, set them for the shell: `curl ... | ARF_VERSION=0.1.0 sh`.

## Releasing

Set `version` in `Cargo.toml` (and `Cargo.lock`), and push a tag `v<version>`. `.github/workflows/release.yml` builds the binaries, installs one of them with `install.sh`, and publishes the release. Started by hand from the Actions page, it does the same without publishing.
