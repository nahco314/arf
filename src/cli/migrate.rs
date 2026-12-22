//! `arf migrate`: replaces rustfmt with arf in the files around the code.
//!
//! Only commands that are certain to mean the same are rewritten. Every other mention of rustfmt
//! is listed for the user.

use super::format::{self, Configs};
use super::json::{self, Node, Value};
use super::{cargo, parse_cargo, parse_format};
use arf::config::{self, Options};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const RELEASES: &str = "https://github.com/nahco314/arf/releases";

/// Formats standard input. rust-analyzer runs it in the directory of the file.
const EDITOR_COMMAND: &str = r#"["arf", "format", "-"]"#;

pub fn run(write: bool) -> Result<u8, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let root = cwd
        .ancestors()
        .find(|d| d.join(".git").exists())
        .unwrap_or(&cwd);
    let mut code = 0;
    let mut manual = Vec::new();
    let mut mentions = Vec::new();
    let (mut edited, mut editor, mut local) = (0, false, false);

    count_changes()?;
    for path in project_files(root) {
        let full = root.join(&path);
        // Skips links, and files that are not text.
        let is_file = std::fs::symlink_metadata(&full).is_ok_and(|m| m.is_file());
        let Some(text) = Some(&full)
            .filter(|_| is_file)
            .and_then(|f| std::fs::read_to_string(f).ok())
        else {
            continue;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if matches!(&*name, "rustfmt.toml" | ".rustfmt.toml") {
            check_options(&path, &text);
            continue;
        }
        let mut found = scan(&path, &text);
        editor |= found.editor;
        manual.extend(
            found
                .manual
                .drain(..)
                .map(|(l, why)| (path.clone(), l, why)),
        );
        if !found.mentions.is_empty() {
            mentions.push((path.clone(), found.mentions));
        }
        if found.edits.is_empty() {
            continue;
        }
        println!("\n{}", path.display());
        found.edits.sort_by_key(|e| e.range.start);
        print_edits(&text, &found.edits);
        if write
            && let Err(e) = format::write_atomically(&full, apply(&text, &found.edits).as_bytes())
        {
            eprintln!("error: {}: {e}", path.display());
            code = 2;
            continue;
        }
        edited += 1;
        local |= !path.starts_with(".github") && !found.editor;
    }

    if !manual.is_empty() {
        println!("\nTo change by hand:");
        for (path, line, why) in manual {
            println!("  {}:{line}: {why}", path.display());
        }
    }
    if !mentions.is_empty() {
        println!("\nOther mentions of rustfmt, left as they are:");
        for (path, lines) in mentions {
            let lines: Vec<_> = lines.iter().map(|l| l.to_string()).collect();
            println!("  {}:{}", path.display(), lines.join(","));
        }
    }
    println!("\nNext:");
    match (edited, write) {
        (0, _) => println!("  There is nothing to replace automatically."),
        (_, false) => println!("  Run `arf migrate --write` to make the changes above."),
        (_, true) => println!("  Made the changes above. Review them before you commit."),
    }
    if local {
        println!(
            "  Everyone who runs these commands needs arf, and so does CI:\n    {}",
            install_command()
        );
    }
    if !editor {
        println!(
            "  In editors with rust-analyzer, set `rust-analyzer.rustfmt.overrideCommand` to\n    \
             {EDITOR_COMMAND}"
        );
    }
    println!("  Run `cargo arf --all` to format the code, best in a commit of its own.");
    Ok(code)
}

fn install_command() -> String {
    let v = env!("CARGO_PKG_VERSION");
    format!("curl -fsSL {RELEASES}/download/v{v}/install.sh | ARF_VERSION={v} sh")
}

/// Says how much code arf would format differently.
fn count_changes() -> Result<(), String> {
    let groups = match cargo::files(None, true, &[]) {
        Ok(f) => f.into_iter().map(|(e, f)| (Some(e), f)).collect(),
        Err(e) => {
            println!("{e}\nLooking at every `*.rs` file below the current directory instead.\n");
            vec![(None, format::expand(&[PathBuf::from(".")]).0)]
        }
    };
    let mut configs = Configs::new(Options::default());
    configs.quiet = true;
    let (jobs, _) = configs.jobs(groups);
    let total = jobs.len();
    let [files, lines, changed, failed] = [const { AtomicUsize::new(0) }; 4];
    format::parallel(jobs, |job| {
        match format::read(job) {
            Ok((old, new)) => {
                let old = String::from_utf8_lossy(&old);
                lines.fetch_add(old.lines().count(), Relaxed);
                if old != new {
                    files.fetch_add(1, Relaxed);
                    changed.fetch_add(changed_lines(&old, &new), Relaxed);
                }
            }
            Err(e) => {
                eprintln!("{e}");
                failed.fetch_add(1, Relaxed);
            }
        }
        0
    });
    println!(
        "arf would change {} of {total} files, about {} of {} lines.",
        files.into_inner(),
        changed.into_inner(),
        lines.into_inner()
    );
    match failed.into_inner() {
        0 => {}
        n => println!("{n} files have errors, shown above."),
    }
    Ok(())
}

/// The number of lines that are only in one of the texts. Ignores the order, to stay linear.
fn changed_lines(old: &str, new: &str) -> usize {
    let mut count: HashMap<&str, isize> = HashMap::new();
    old.split('\n')
        .for_each(|l| *count.entry(l).or_default() -= 1);
    new.split('\n')
        .for_each(|l| *count.entry(l).or_default() += 1);
    let removed: isize = count.values().filter(|&&n| n < 0).sum();
    let added: isize = count.values().filter(|&&n| n > 0).sum();
    added.max(-removed) as usize
}

fn check_options(path: &Path, text: &str) {
    let warnings = match config::parse_file(text) {
        Ok(f) => f.warnings,
        Err(e) => vec![format!("arf cannot read this file: {e}")],
    };
    if !warnings.is_empty() {
        println!("\n{}", path.display());
        warnings.iter().for_each(|w| println!("  {w}"));
    }
}

/// The files of the repository, relative to its root, and the git hooks of this clone.
fn project_files(root: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Command::new("git")
        .args(["ls-files", "-coz", "--exclude-standard"])
        .current_dir(root)
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split_terminator('\0')
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    files.retain(|f| {
        !f.iter().any(|c| {
            ["target", "node_modules", "vendor", "third_party"]
                .iter()
                .any(|d| c == *d)
        })
    });
    let hooks = std::fs::read_dir(root.join(".git/hooks"));
    files.extend(
        hooks
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| Path::new(".git/hooks").join(e.file_name()))
            .filter(|p| p.extension().is_none()),
    );
    files.sort();
    files.dedup();
    files
}

struct Edit {
    range: Range<usize>,
    text: String,
}

/// What was found in a file. Line numbers start at 1.
#[derive(Default)]
struct Found {
    edits: Vec<Edit>,
    manual: Vec<(usize, String)>,
    mentions: Vec<usize>,
    /// The file configures an editor to use arf.
    editor: bool,
}

fn apply(text: &str, edits: &[Edit]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for e in edits {
        out.push_str(&text[at..e.range.start]);
        out.push_str(&e.text);
        at = e.range.end;
    }
    out + &text[at..]
}

/// Prints the lines around each edit before and after it. No two edits are on the same line.
fn print_edits(text: &str, edits: &[Edit]) {
    for e in edits {
        let Range { start, end } = e.range;
        let line = text[..start].matches('\n').count() + 1;
        if e.range.is_empty() && e.text.starts_with(['\r', '\n']) {
            println!("  {}: + {}", line + 1, e.text.trim());
            continue;
        }
        let start = text[..start].rfind('\n').map_or(0, |i| i + 1);
        // An edit that adds whole lines has no old version.
        let end = match e.text.ends_with('\n') {
            true => end,
            false => end + text[end..].find('\n').unwrap_or(text.len() - end),
        };
        for l in text[start..end].lines() {
            println!("  {line}: - {}", l.trim());
        }
        let new = [
            &text[start..e.range.start],
            &e.text,
            &text[e.range.end..end],
        ]
        .concat();
        for l in new.lines() {
            println!("  {line}: + {}", l.trim());
        }
    }
}

enum Kind {
    /// GitHub Actions, where a step has to install arf.
    Workflow,
    /// `run:` or `entry:` in the configuration of a tool that manages git hooks.
    Hooks,
    /// Recipes of make and just.
    Recipes,
    Shell,
    /// `.cargo/config.toml`
    Aliases,
    Other,
}

fn kind(path: &Path, text: &str) -> Kind {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let shebang = text.lines().next().filter(|l| l.starts_with("#!"));
    match (&*name, ext) {
        (_, "yml" | "yaml") if path.starts_with(".github/workflows") => Kind::Workflow,
        (
            ".pre-commit-config.yaml"
            | ".pre-commit-hooks.yaml"
            | "lefthook.yml"
            | ".lefthook.yml"
            | "lefthook.yaml"
            | ".lefthook.yaml",
            _,
        ) => Kind::Hooks,
        ("Makefile" | "makefile" | "GNUmakefile" | "justfile" | "Justfile" | ".justfile", _)
        | (_, "mk" | "just") => Kind::Recipes,
        ("config.toml" | "config", _) if path.parent().is_some_and(|p| p.ends_with(".cargo")) => {
            Kind::Aliases
        }
        (_, "sh" | "bash") => Kind::Shell,
        _ if path.starts_with(".husky") || shebang.is_some_and(|l| l.ends_with("sh")) => {
            Kind::Shell
        }
        _ => Kind::Other,
    }
}

fn scan(path: &Path, text: &str) -> Found {
    let mut found = Found::default();
    if path.ends_with(".vscode/settings.json") {
        vscode(text, &mut found);
        return found;
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name == ".git-blame-ignore-revs" || name.to_lowercase().starts_with("changelog") {
        return found;
    }
    let kind = kind(path, text);
    let rust = path.extension().is_some_and(|e| e == "rs");
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut start = 0;
    let mut in_aliases = false;
    // The jobs that install arf, by the line of `steps:`.
    let mut installed = BTreeMap::new();
    for (i, full) in lines.iter().enumerate() {
        let line = full.trim_end();
        if line.starts_with('[') {
            in_aliases = line == "[alias]";
        }
        let command = match kind {
            Kind::Workflow | Kind::Hooks => yaml_command(&lines, i),
            Kind::Recipes => (indent(line) > 0).then(|| {
                let at = line.len() - line.trim_start().trim_start_matches(['@', '-', '+']).len();
                (at..line.len(), i)
            }),
            Kind::Shell => Some((0..line.len(), i)),
            Kind::Aliases if in_aliases => {
                match alias(line) {
                    Ok(Some(r)) => found.edits.push(Edit {
                        range: start + r.start..start + r.end,
                        text: "arf".into(),
                    }),
                    Ok(None) => {}
                    Err(why) => found.manual.push((i + 1, why)),
                }
                None
            }
            _ => None,
        };
        let entry = after_dash(line).starts_with("entry:");
        let result = command.map(|(range, step)| {
            let edits = shell(&line[range.clone()], entry)?;
            if edits.is_empty() {
                return Ok(false);
            }
            if entry {
                pre_commit(&lines, i, edits[0].text == "arf")?;
            }
            if matches!(kind, Kind::Workflow) {
                let (steps, before) = job(&lines, step)?;
                let known = lines[steps..before].iter().any(|l| l.contains(RELEASES));
                if !known && installed.insert(steps, ()).is_none() {
                    let pad = " ".repeat(indent(lines[before]));
                    let eol = if full.ends_with("\r\n") { "\r\n" } else { "\n" };
                    let run = install_command();
                    let at = lines[..before].iter().map(|l| l.len()).sum();
                    found.edits.push(Edit {
                        range: at..at,
                        text: format!("{pad}- name: Install arf{eol}{pad}  run: {run}{eol}"),
                    });
                }
            }
            // One edit for the line, so that it is shown once.
            found.edits.push(Edit {
                text: apply(&line[range.clone()], &edits),
                range: start + range.start..start + range.end,
            });
            Ok(true)
        });
        match result {
            Some(Ok(true)) => {}
            Some(Err(why)) => found.manual.push((i + 1, why)),
            _ if is_mention(line, rust) => found.mentions.push(i + 1),
            _ => {}
        }
        start += full.len();
    }
    found
}

fn is_mention(line: &str, rust: bool) -> bool {
    if rust {
        // Only code that runs it.
        return [
            "\"rustfmt\"",
            "arg(\"fmt\")",
            "args([\"fmt\"",
            "\"cargo fmt",
        ]
        .iter()
        .any(|s| line.contains(s));
    }
    let named = line.match_indices("rustfmt").any(|(i, s)| {
        let rest = &line[i + s.len()..];
        !["::", "_skip", ".toml"].iter().any(|n| rest.starts_with(n))
    });
    let mut words = line.split_whitespace().peekable();
    let mut called = false;
    while let Some(w) = words.next() {
        if w.ends_with("cargo") || w.ends_with("CARGO)") {
            words.next_if(|w| w.starts_with('+'));
            called |= words.peek().is_some_and(|w| w.starts_with("fmt"));
        }
    }
    // `command: fmt` is for actions-rs/cargo.
    named || called || line.contains("pre-commit-rust") || line.trim() == "command: fmt"
}

/// The line without its indentation and the `- ` of a YAML list.
fn after_dash(line: &str) -> &str {
    line.trim_start().trim_start_matches("- ")
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// The shell command in line `i` of a YAML file, and the line of its `run:` or `entry:`.
fn yaml_command(lines: &[&str], i: usize) -> Option<(Range<usize>, usize)> {
    let value = |line: &str| {
        let item = after_dash(line);
        let v = item.strip_prefix("run:").or(item.strip_prefix("entry:"))?;
        v.starts_with(' ').then(|| v.trim().to_string())
    };
    let line = lines[i].trim_end();
    if let Some(v) = value(line) {
        let start = line.len() - v.len();
        return match v.chars().next()? {
            '|' | '>' | '&' | '*' => None,
            // Only if the quotes contain nothing but the command.
            q @ ('"' | '\'') => {
                let plain = v.len() > 1 && v.ends_with(q) && v.matches(q).count() == 2;
                (plain && !v.contains('\\')).then_some((start + 1..line.len() - 1, i))
            }
            // A command can continue on the next line.
            _ => {
                let next = lines.get(i + 1).map_or("", |l| l.trim_end());
                let column = line.len() - after_dash(line).len();
                (next.is_empty() || indent(next) <= column).then_some((start..line.len(), i))
            }
        };
    }
    let mut depth = indent(line);
    for j in (0..i).rev() {
        let l = lines[j].trim_end();
        if l.is_empty() || indent(l) >= depth {
            continue;
        }
        if let Some(v) = value(l) {
            return v.starts_with('|').then_some((indent(line)..line.len(), j));
        }
        depth = indent(l);
    }
    None
}

/// Checks what pre-commit adds to the command in line `i`.
fn pre_commit(lines: &[&str], i: usize, cargo: bool) -> Result<(), String> {
    let column = |l: &str| l.len() - after_dash(l).len();
    let own = column(lines[i]);
    let inside = |l: &&&str| l.trim().is_empty() || indent(l) >= own;
    let first = lines[..=i]
        .iter()
        .rposition(|l| l.trim_start().starts_with("- ") && column(l) == own)
        .unwrap_or(0);
    let rest = lines[first + 1..].iter().take_while(inside);
    let hook: Vec<&str> = [&lines[first]]
        .into_iter()
        .chain(rest)
        .map(|l| after_dash(l))
        .collect();
    let no_names = hook
        .iter()
        .any(|l| l.split_whitespace().eq(["pass_filenames:", "false"]));
    match () {
        _ if hook.iter().any(|l| l.starts_with("args:")) => {
            Err("`args` is not checked; replace rustfmt with arf in `entry`".into())
        }
        _ if cargo && !no_names => {
            Err("`cargo arf` does not take file names; use it with `pass_filenames: false`".into())
        }
        _ if !cargo && no_names => Err("`arf format` needs file names".into()),
        _ => Ok(()),
    }
}

/// Where to install arf for the step with `run:` in line `run`: the line of `steps:`, and the line
/// to insert a step before.
fn job(lines: &[&str], run: usize) -> Result<(usize, usize), String> {
    let why = "install arf in this job, then replace rustfmt";
    let key = |l: &str| l.len() - after_dash(l).len();
    let column = key(lines[run]);
    let is_step = |l: &str| l.trim_start().starts_with("- ") && key(l) == column;
    let up = |from: usize| (0..=from).rev().filter(|&j| !lines[j].trim().is_empty());
    let mut step = up(run)
        .take_while(|&j| key(lines[j]) >= column)
        .find(|&j| is_step(lines[j]))
        .ok_or(why)?;
    let steps = up(step)
        .find(|&j| lines[j].trim_end().ends_with("steps:") && indent(lines[j]) < column)
        .ok_or(why)?;
    let job = indent(lines[steps]);
    let runs_on = up(steps)
        .take_while(|&j| indent(lines[j]) >= job)
        .find(|&j| indent(lines[j]) == job && lines[j].trim().starts_with("runs-on:"))
        .ok_or(why)?;
    let known = ["ubuntu", "macos"]
        .iter()
        .any(|s| lines[runs_on].contains(s));
    if !known || lines[runs_on].contains("${{") {
        return Err(why.into());
    }
    // Keep the comments above the step attached to it.
    while lines[step - 1].trim_start().starts_with('#') {
        step -= 1;
    }
    Ok((steps, step))
}

/// The edits that replace `cargo fmt` and `rustfmt` in one line of shell. The error says why a
/// command cannot be replaced. `entry` is a hook that is given the file names.
fn shell(line: &str, entry: bool) -> Result<Vec<Edit>, String> {
    let mut edits = Vec::new();
    for words in commands(line) {
        let text = |i: usize| words.get(i).map_or("", |r| &line[r.clone()]);
        let args = |from: usize| arguments(line, words.get(from..).unwrap_or(&[]));
        // What can come before the name of a command.
        let first = (0..words.len())
            .find(|&i| {
                let w = text(i);
                let keyword = [
                    "if", "!", "then", "do", "else", "elif", "while", "{", "exec", "time", "env",
                ];
                let assignment = w
                    .split_once('=')
                    .is_some_and(|(n, _)| n.chars().all(|c| c == '_' || c.is_alphanumeric()));
                !keyword.contains(&w) && !assignment
            })
            .unwrap_or(0);

        let toolchain = text(first + 1).starts_with('+') as usize;
        let sub = first + 1 + toolchain;
        if matches!(text(first), "cargo" | "$(CARGO)" | "${CARGO}" | "$CARGO") && text(sub) == "fmt"
        {
            let args = args(sub + 1);
            parse_cargo(args).map_err(|e| format!("cannot replace `cargo fmt`: {e}"))?;
            edits.push(Edit {
                range: words[first + 1].start..words[sub].end,
                text: "arf".into(),
            });
            continue;
        }

        let xargs = text(first) == "xargs";
        let Some(at) = (first..words.len())
            .find(|&i| text(i) == "rustfmt" && (i == first || xargs || text(i - 1) == "-exec"))
        else {
            continue;
        };
        let toolchain = text(at + 1).starts_with('+') as usize;
        let mut args = args(at + 1 + toolchain);
        if text(first) == "find" {
            args.truncate(
                args.iter()
                    .position(|a| a == "+" || a == "\\;")
                    .unwrap_or(0),
            );
        }
        // rustfmt follows `mod` and arf does not, so a single file means something else.
        if !xargs && !entry {
            let mut a =
                parse_format(args.clone()).map_err(|e| format!("cannot replace `rustfmt`: {e}"))?;
            a.paths.retain(|p| {
                let p = p.to_string_lossy();
                !["$", "*", "`", "{"].iter().any(|s| p.contains(s))
            });
            if a.stdin || a.help || !a.paths.is_empty() {
                return Err("`arf format` does not follow `mod`; use `cargo arf`".into());
            }
        } else {
            args.push("x.rs".into());
            parse_format(args).map_err(|e| format!("cannot replace `rustfmt`: {e}"))?;
        }
        edits.push(Edit {
            range: words[at].start..words[at + toolchain].end,
            text: "arf format".into(),
        });
    }
    Ok(edits)
}

/// The arguments without quotes and redirections.
fn arguments(line: &str, words: &[Range<usize>]) -> Vec<OsString> {
    let mut out = Vec::new();
    let mut words = words.iter().map(|r| &line[r.clone()]);
    while let Some(w) = words.next() {
        let quoted = w.starts_with(['"', '\'']);
        if !quoted && w.ends_with(['<', '>']) {
            words.next();
        } else if quoted || !w.contains(['<', '>']) {
            out.push(w.replace(['"', '\''], "").into());
        }
    }
    out
}

/// Splits a line of shell into simple commands and their words.
fn commands(line: &str) -> Vec<Vec<Range<usize>>> {
    let b = line.as_bytes();
    let mut out = vec![Vec::new()];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' => i += 1,
            b'#' => break,
            b';' | b'&' | b'|' | b'(' | b')' => {
                out.push(Vec::new());
                i += 1;
            }
            _ => {
                let end = word_end(b, i);
                out.last_mut().expect("never empty").push(i..end);
                i = end;
            }
        }
    }
    out
}

fn word_end(b: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < b.len() {
        match b[i] {
            b'&' if i > start && b[i - 1] == b'>' => {}
            b' ' | b'\t' | b';' | b'&' | b'|' | b'(' | b')' => break,
            b'\\' => i += 1,
            q @ (b'"' | b'\'' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += 1 + (b[i] == b'\\' && q != b'\'') as usize;
                }
            }
            // `$(...)`, `${...}` and the `{{...}}` of just and GitHub Actions
            c @ (b'$' | b'{') => {
                let close = match b.get(i + 1) {
                    Some(b'(') if c == b'$' => b')',
                    Some(b'{') => b'}',
                    _ => {
                        i += 1;
                        continue;
                    }
                };
                let open = b[i + 1];
                let mut depth = (c == open) as usize;
                i += 1;
                while i < b.len() {
                    depth += (b[i] == open) as usize;
                    depth -= (b[i] == close) as usize;
                    if depth == 0 {
                        break;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    i.min(b.len())
}

/// Where `fmt` is in an alias like `f = "fmt --all"` or `f = ["fmt", "--all"]`.
fn alias(line: &str) -> Result<Option<Range<usize>>, String> {
    let Some((name, value)) = line.split_once('=') else {
        return Ok(None);
    };
    let Some(node) = json::parse_prefix(value) else {
        return Ok(None);
    };
    let words: Vec<String> = match &node.value {
        Value::String(s) => s.split_whitespace().map(String::from).collect(),
        _ => {
            let items = node.items().iter();
            items.filter_map(|n| n.str().map(String::from)).collect()
        }
    };
    if words.first().is_none_or(|w| w != "fmt") {
        return Ok(None);
    }
    parse_cargo(words[1..].iter().map(OsString::from).collect())
        .map_err(|e| format!("cannot replace `fmt`: {e}"))?;
    let at = name.len() + 1 + value.find("fmt").unwrap_or(0);
    Ok(Some(at..at + 3))
}

/// Makes rust-analyzer format with arf.
fn vscode(text: &str, found: &mut Found) {
    let line = |at: usize| text[..at].matches('\n').count() + 1;
    const KEY: &str = "rust-analyzer.rustfmt.overrideCommand";
    let Some(Node {
        value: Value::Object(fields),
        start,
        ..
    }) = json::parse(text)
    else {
        found
            .manual
            .push((1, format!("set `{KEY}` to {EDITOR_COMMAND}")));
        return;
    };
    let field = |key: &str| fields.iter().find(|(_, k, _)| k == key).map(|(.., v)| v);
    if let Some(v) = field("rust-analyzer.rustfmt.extraArgs").filter(|v| !v.items().is_empty()) {
        found.manual.push((
            line(v.start),
            "`rust-analyzer.rustfmt.extraArgs` has no effect on arf".into(),
        ));
    }
    let edit = match field(KEY) {
        Some(v) => {
            let program = v.items().first().and_then(Node::str).unwrap_or("rustfmt");
            let program = program.rsplit(['/', '\\']).next().unwrap_or_default();
            if program == "arf" {
                found.editor = true;
                return;
            }
            if program != "rustfmt" {
                let why = format!("`{KEY}` runs `{program}`; {EDITOR_COMMAND} would run arf");
                found.manual.push((line(v.start), why));
                return;
            }
            Edit {
                range: v.start..v.end,
                text: EDITOR_COMMAND.into(),
            }
        }
        // At the start, to leave commas and comments alone.
        None => {
            let open = start + 1;
            let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let new = format!("\"{KEY}\": {EDITOR_COMMAND}");
            let first = fields.first().map_or(open, |(at, ..)| *at);
            let before = &text[text[..first].rfind('\n').map_or(0, |i| i + 1)..first];
            let (at, text) = match () {
                _ if fields.is_empty() && text[open..].starts_with(eol) => {
                    (open, format!("{eol}  {new}"))
                }
                _ if fields.is_empty() => (open, format!("{eol}  {new}{eol}")),
                _ if before.trim().is_empty() => (open, format!("{eol}{before}{new},")),
                _ => (first, format!("{new}, ")),
            };
            Edit {
                range: at..at,
                text,
            }
        }
    };
    found.edits.push(edit);
    found.editor = true;
}
