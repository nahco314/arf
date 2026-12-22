//! The command line. `arf` and `cargo-arf` are both built from this module.

// Each binary leaves the entry point of the other one unused.
#![allow(dead_code)]

mod cargo;
mod format;
mod json;
mod migrate;

use arf::config::Options;
use format::{Configs, Job, Outcome};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const HELP: &str = concat!(
    "arf ",
    env!("CARGO_PKG_VERSION"),
    ", a fast Rust formatter

usage: arf <command> [options]

commands:
  format    Format files, directories or standard input
  migrate   Move a project from rustfmt to arf
  help      Show the help of a command

`cargo arf` formats whole packages, like `cargo fmt`.
Run `arf help <command>` for the options of a command."
);

const FORMAT_HELP: &str = "\
Format Rust files in place

usage: arf format [options] <PATH>...
       arf format [options] -

Directories are searched for `*.rs` files, except `target` and hidden ones.
`-` reads standard input and writes to standard output.
`mod` declarations are not followed; use `cargo arf` to format a package.

options:
  --check                   Do not write; list the files that need formatting
  --stdin-filepath PATH     Read standard input as if it were the file PATH, to
                            choose the configuration, the edition and `ignore`
  --edition EDITION         Edition of the code (default: from Cargo.toml)
  --style-edition EDITION   Edition of the style (default: the same as --edition)
  --config KEY=VALUE,...    Override options of rustfmt.toml
  -q, --quiet               Do not print the summary
  -h, --help                Show this help

exit status: 0 success, 1 `--check` found unformatted files, 2 error";

const CARGO_HELP: &str = "\
Format the packages of a workspace, like `cargo fmt`

usage: cargo arf [options] [-- <formatting options>]

Formats the targets of the current package and the modules they declare. In the
root of a workspace, formats every package of the workspace.

options:
  --check                   Do not write; list the files that need formatting
  --all                     Format every package of the workspace, and the local
                            packages they depend on
  -p, --package PACKAGE...  Format the given packages
  --manifest-path PATH      Path to Cargo.toml
  -v, --verbose             List the files on standard error
  -q, --quiet               Do not print the summary
  -V, --version             Show the version
  -h, --help                Show this help

formatting options, before or after `--`:
  --edition EDITION         Edition of the code (default: that of each target)
  --style-edition EDITION   Edition of the style (default: the same as --edition)
  --config KEY=VALUE,...    Override options of rustfmt.toml

exit status: 0 success, 1 `--check` found unformatted files, 2 error";

const MIGRATE_HELP: &str = "\
Move a project from rustfmt to arf

usage: arf migrate [--write]

Looks through the repository for uses of `cargo fmt` and `rustfmt` in GitHub
workflows, makefiles, justfiles, shell scripts, git hooks, pre-commit and
lefthook configurations, cargo aliases and VS Code settings. Prints how it
would replace them, what has to be changed by hand, which options of
rustfmt.toml arf does not support, and how much code arf would format
differently. No Rust file is changed, and rustfmt.toml stays: arf reads it.

options:
  --write      Apply the changes instead of only printing them
  -h, --help   Show this help

exit status: 0 success, 2 error";

/// Large enough for deeply nested code. Only the part that is touched is ever used.
const STACK: usize = 1 << 30;

type Entry = fn(Vec<OsString>) -> Result<u8, String>;

pub fn main(entry: Entry) -> ExitCode {
    let t = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            entry(std::env::args_os().skip(1).collect()).unwrap_or_else(|e| {
                eprintln!("error: {e}");
                2
            })
        })
        .expect("failed to start a thread");
    // Even after an unexpected internal error, the input has not been overwritten.
    ExitCode::from(t.join().unwrap_or(2))
}

pub fn arf(mut args: Vec<OsString>) -> Result<u8, String> {
    if args.is_empty() {
        eprintln!("{HELP}");
        return Ok(2);
    }
    let rest = args.split_off(1);
    match args[0].to_str() {
        Some("format") => {
            let a = parse_format(rest)?;
            if a.help {
                return show(FORMAT_HELP);
            }
            if a.stdin {
                return Ok(format::stdin(a.options, a.check, a.stdin_path.as_deref()));
            }
            let start = Instant::now();
            let (files, errors) = format::expand(&a.paths);
            let mut configs = Configs::new(a.options);
            Ok(format_all(
                &mut configs,
                vec![(None, files)],
                a.check,
                false,
                a.quiet,
                errors,
                start,
            ))
        }
        Some("migrate") => match rest.first().and_then(|s| s.to_str()) {
            _ if rest.len() > 1 => Err("`arf migrate` only takes `--write`".into()),
            None if rest.is_empty() => migrate::run(false),
            Some("--write") => migrate::run(true),
            Some("--help" | "-h") => show(MIGRATE_HELP),
            _ => Err(format!(
                "unknown argument `{}`, see `arf help migrate`",
                rest[0].display()
            )),
        },
        Some("help") => match rest.first().and_then(|s| s.to_str()) {
            None => show(HELP),
            Some("format") => show(FORMAT_HELP),
            Some("migrate") => show(MIGRATE_HELP),
            Some(c) => Err(format!("unknown command `{c}`, see `arf help`")),
        },
        Some("--help" | "-h") => show(HELP),
        Some("--version" | "-V") => show(concat!("arf ", env!("CARGO_PKG_VERSION"))),
        _ => Err(format!(
            "unknown command `{}`, see `arf help`",
            args[0].display()
        )),
    }
}

pub fn cargo_arf(mut args: Vec<OsString>) -> Result<u8, String> {
    // Cargo passes the name of the subcommand first.
    if args.first().is_some_and(|a| a == "arf") {
        args.remove(0);
    }
    let a = parse_cargo(args)?;
    if a.help {
        return show(CARGO_HELP);
    }
    if a.version {
        return show(concat!("cargo-arf ", env!("CARGO_PKG_VERSION")));
    }
    let start = Instant::now();
    let files = cargo::files(a.manifest.as_deref(), a.all, &a.packages)?;
    let files = files.into_iter().map(|(e, f)| (Some(e), f)).collect();
    let mut configs = Configs::new(a.options);
    Ok(format_all(
        &mut configs,
        files,
        a.check,
        a.verbose,
        a.quiet,
        0,
        start,
    ))
}

fn show(text: &str) -> Result<u8, String> {
    println!("{text}");
    Ok(0)
}

fn format_all(
    configs: &mut Configs,
    files: Vec<format::Group>,
    check: bool,
    verbose: bool,
    quiet: bool,
    initial_errors: usize,
    start: Instant,
) -> u8 {
    let (jobs, config_errors) = configs.jobs(files);
    let changed = AtomicUsize::new(0);
    let unchanged = AtomicUsize::new(0);
    let errors = AtomicUsize::new(initial_errors + config_errors);
    let one = |job: &Job| {
        if verbose {
            eprintln!("formatting {}", job.path.display());
        }
        let outcome = format::file(job, check);
        match outcome {
            Outcome::Changed => changed.fetch_add(1, Ordering::Relaxed),
            Outcome::Unchanged => unchanged.fetch_add(1, Ordering::Relaxed),
            Outcome::Error => errors.fetch_add(1, Ordering::Relaxed),
        };
        outcome.code(check)
    };
    let mut code = format::parallel(jobs, one);
    let errors = errors.into_inner();
    if errors > 0 {
        code = code.max(2);
    }
    if !quiet {
        eprintln!(
            "{}",
            format_summary(
                check,
                changed.into_inner(),
                unchanged.into_inner(),
                errors,
                start.elapsed(),
            )
        );
    }
    code
}

fn format_summary(
    check: bool,
    changed: usize,
    unchanged: usize,
    errors: usize,
    elapsed: Duration,
) -> String {
    let time = fmt_duration(elapsed);
    let total = changed + unchanged;
    let err_part = match errors {
        0 => String::new(),
        1 => "1 error".into(),
        n => format!("{} errors", fmt_count(n)),
    };
    if check {
        let mut notes = Vec::new();
        if changed == 1 {
            notes.push("1 needs formatting".into());
        } else if changed > 1 {
            notes.push(format!("{} need formatting", fmt_count(changed)));
        }
        if !err_part.is_empty() {
            notes.push(err_part);
        }
        if notes.is_empty() {
            format!("Checked {} in {time}", fmt_files(total))
        } else {
            format!(
                "Checked {} in {time} ({})",
                fmt_files(total),
                notes.join(", ")
            )
        }
    } else if changed > 0 {
        let mut notes = Vec::new();
        if unchanged > 0 {
            notes.push(format!("{} unchanged", fmt_count(unchanged)));
        }
        if !err_part.is_empty() {
            notes.push(err_part);
        }
        if notes.is_empty() {
            format!("Formatted {} in {time}", fmt_files(changed))
        } else {
            format!(
                "Formatted {} ({}) in {time}",
                fmt_files(changed),
                notes.join(", ")
            )
        }
    } else if errors > 0 {
        if unchanged > 0 {
            format!("{} unchanged ({err_part}) in {time}", fmt_files(unchanged))
        } else {
            format!("0 files formatted ({err_part}) in {time}")
        }
    } else {
        format!("{} unchanged in {time}", fmt_files(unchanged))
    }
}

fn fmt_files(n: usize) -> String {
    if n == 1 {
        "1 file".into()
    } else {
        format!("{} files", fmt_count(n))
    }
}

fn fmt_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        let rem = s.len() - i;
        if i > 0 && rem % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn fmt_duration(d: Duration) -> String {
    let micros = d.as_micros();
    if micros < 100 {
        "<0.1 ms".into()
    } else if micros < 1_000 {
        format!("{:.1} ms", micros as f64 / 1_000.0)
    } else if micros < 1_000_000 {
        format!("{} ms", d.as_millis())
    } else {
        format!("{:.2} s", d.as_secs_f64())
    }
}

/// The arguments, with `--flag=value` split into its two parts.
struct Words {
    rest: std::vec::IntoIter<OsString>,
    inline: Option<String>,
}

impl Words {
    fn new(args: Vec<OsString>) -> Words {
        Words {
            rest: args.into_iter(),
            inline: None,
        }
    }
    /// The name of the flag if the argument is one.
    fn flag(&mut self, arg: &OsString) -> Option<String> {
        let s = arg.to_str().filter(|s| s.starts_with('-'))?;
        let (name, value) = match s.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (s, None),
        };
        self.inline = value;
        Some(name.to_string())
    }
    fn value(&mut self, flag: &str) -> Result<String, String> {
        self.inline
            .take()
            .or_else(|| self.rest.next()?.into_string().ok())
            .ok_or(format!("`{flag}` needs a value"))
    }
    /// The flags that choose how to format. `false` if it is another flag.
    fn style(&mut self, flag: &str, options: &mut Options) -> Result<bool, String> {
        match flag {
            "--edition" => {
                options.set("edition", &self.value(flag)?)?;
            }
            "--style-edition" => {
                options.set("style_edition", &self.value(flag)?)?;
            }
            "--config" => {
                for kv in self.value(flag)?.split(',').filter(|s| !s.is_empty()) {
                    let (k, v) = kv
                        .split_once('=')
                        .ok_or(format!("expected KEY=VALUE, found `{kv}`"))?;
                    if !options.set(k.trim(), v.trim())? {
                        return Err(format!("unknown option `{k}`"));
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    /// The error for a flag that was not used, or was given a value it does not take.
    fn unknown(&self, flag: &str, help: &str) -> String {
        match &self.inline {
            Some(v) => format!("unknown argument `{flag}={v}`, see `{help}`"),
            None => format!("unknown argument `{flag}`, see `{help}`"),
        }
    }
}

#[derive(Default)]
struct FormatArgs {
    check: bool,
    quiet: bool,
    options: Options,
    paths: Vec<PathBuf>,
    stdin: bool,
    stdin_path: Option<PathBuf>,
    help: bool,
}

fn parse_format(args: Vec<OsString>) -> Result<FormatArgs, String> {
    let mut a = FormatArgs::default();
    let mut words = Words::new(args);
    let mut only_paths = false;
    while let Some(arg) = words.rest.next() {
        let flag = if only_paths { None } else { words.flag(&arg) };
        let Some(flag) = flag else {
            a.paths.push(arg.into());
            continue;
        };
        match flag.as_str() {
            "-" => a.stdin = true,
            "--" => only_paths = true,
            "--check" if words.inline.is_none() => a.check = true,
            "-q" | "--quiet" if words.inline.is_none() => a.quiet = true,
            "--help" | "-h" => a.help = true,
            "--stdin-filepath" => {
                a.stdin = true;
                a.stdin_path = Some(words.value(&flag)?.into());
            }
            _ if words.style(&flag, &mut a.options)? => {}
            _ => return Err(words.unknown(&flag, "arf help format")),
        }
    }
    if a.help {
        return Ok(a);
    }
    if a.stdin && !a.paths.is_empty() {
        return Err("standard input cannot be combined with other paths".into());
    }
    if !a.stdin && a.paths.is_empty() {
        return Err("no files given, see `arf help format`".into());
    }
    Ok(a)
}

#[derive(Default)]
struct CargoArgs {
    check: bool,
    quiet: bool,
    options: Options,
    all: bool,
    packages: Vec<String>,
    manifest: Option<PathBuf>,
    verbose: bool,
    version: bool,
    help: bool,
}

fn parse_cargo(args: Vec<OsString>) -> Result<CargoArgs, String> {
    let mut a = CargoArgs::default();
    let mut words = Words::new(args);
    // `-p a b` names two packages.
    let mut in_packages = false;
    while let Some(arg) = words.rest.next() {
        let Some(flag) = words.flag(&arg) else {
            match arg.into_string() {
                Ok(p) if in_packages => a.packages.push(p),
                Ok(p) => return Err(format!("unexpected argument `{p}`, see `cargo arf --help`")),
                Err(p) => return Err(format!("unexpected argument `{}`", p.display())),
            }
            continue;
        };
        in_packages = false;
        match flag.as_str() {
            "-p" | "--package" => {
                a.packages.push(words.value(&flag)?);
                in_packages = true;
            }
            "--manifest-path" => a.manifest = Some(words.value(&flag)?.into()),
            _ if words.style(&flag, &mut a.options)? => {}
            _ if words.inline.is_some() => return Err(words.unknown(&flag, "cargo arf --help")),
            "--" => {}
            "--check" => a.check = true,
            "--all" => a.all = true,
            "-v" | "--verbose" => a.verbose = true,
            "-q" | "--quiet" => a.quiet = true,
            "-V" | "--version" => a.version = true,
            "-h" | "--help" => a.help = true,
            _ => return Err(words.unknown(&flag, "cargo arf --help")),
        }
    }
    Ok(a)
}

/// `path` as seen from the current directory, if it is below it.
fn relative(path: &Path, base: &Path) -> PathBuf {
    path.strip_prefix(base).unwrap_or(path).to_path_buf()
}
