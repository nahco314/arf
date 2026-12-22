//! The files `cargo fmt` would format: the targets of the selected packages, followed through
//! their `mod` declarations.

use super::json::{self, Node};
use arf::config::{Edition, Options};
use arf::lexer::{self, T, Tokens};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Lists the files, grouped by the edition of the target they belong to. Without `all` and
/// `packages`, selects the current package, or every package in the root of a workspace.
pub fn files(
    manifest: Option<&Path>,
    all: bool,
    packages: &[String],
) -> Result<BTreeMap<Edition, Vec<(u64, PathBuf)>>, String> {
    let mut targets = Vec::new();
    if all {
        every_target(manifest, &mut HashSet::new(), &mut targets)?;
    } else {
        let meta = metadata(manifest)?;
        let selected = match packages {
            [] => current(&meta, manifest)?,
            names => names
                .iter()
                .map(|n| {
                    let all = meta.get_items("packages").iter();
                    all.into_iter()
                        .find(|p| p.get_str("name") == Some(n))
                        .ok_or(format!("package `{n}` is not a member of the workspace"))
                })
                .collect::<Result<_, _>>()?,
        };
        selected.iter().for_each(|p| add_targets(p, &mut targets));
    }
    let mut walk = Walk {
        cwd: std::env::current_dir()
            .and_then(std::fs::canonicalize)
            .unwrap_or_default(),
        ..Walk::default()
    };
    for (path, edition) in targets {
        walk.target(path, edition);
    }
    Ok(walk.files)
}

fn metadata(manifest: Option<&Path>) -> Result<Node, String> {
    // Cargo sets this for its subcommands.
    let mut cmd = Command::new(std::env::var_os("CARGO").unwrap_or("cargo".into()));
    cmd.args(["metadata", "--no-deps", "--format-version", "1"]);
    if let Some(m) = manifest {
        cmd.arg("--manifest-path").arg(m);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("could not run `cargo metadata`: {e}"))?;
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr);
        return Err(e.trim().trim_start_matches("error: ").to_string());
    }
    String::from_utf8(out.stdout)
        .ok()
        .and_then(|s| json::parse(&s))
        .ok_or("could not read the output of `cargo metadata`".into())
}

fn canonical(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    std::fs::canonicalize(path).unwrap_or_else(|_| path.into())
}

fn current<'a>(meta: &'a Node, manifest: Option<&Path>) -> Result<Vec<&'a Node>, String> {
    let packages = meta.get_items("packages");
    if packages.len() == 1 {
        return Ok(packages.iter().collect());
    }
    let manifest = match manifest {
        Some(m) => Some(canonical(m)),
        None => {
            let cwd = canonical(".");
            if canonical(meta.get_str("workspace_root").unwrap_or_default()) == cwd {
                return Ok(packages.iter().collect());
            }
            cwd.ancestors()
                .map(|d| d.join("Cargo.toml"))
                .find(|m| m.is_file())
        }
    };
    packages
        .iter()
        .find(|p| p.get_str("manifest_path").map(canonical) == manifest)
        .map(|p| vec![p])
        .ok_or("this is not a package; use `--all` or `-p PACKAGE`".into())
}

fn add_targets(package: &Node, out: &mut Vec<(PathBuf, Edition)>) {
    for t in package.get_items("targets") {
        let mut o = Options::default();
        let _ = o.set("edition", t.get_str("edition").unwrap_or_default());
        if let Some(path) = t.get_str("src_path") {
            out.push((path.into(), o.resolve().edition));
        }
    }
}

/// The targets of the workspace, and of the workspaces of its local dependencies.
fn every_target(
    manifest: Option<&Path>,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<(PathBuf, Edition)>,
) -> Result<(), String> {
    let meta = metadata(manifest)?;
    let packages = meta.get_items("packages");
    for p in packages {
        if seen.insert(canonical(p.get_str("manifest_path").unwrap_or_default())) {
            add_targets(p, out);
        }
    }
    for dep in packages.iter().flat_map(|p| p.get_items("dependencies")) {
        let Some(path) = dep.get_str("path") else {
            continue;
        };
        let manifest = canonical(Path::new(path).join("Cargo.toml"));
        if manifest.is_file() && !seen.contains(&manifest) {
            every_target(Some(&manifest), seen, out)?;
        }
    }
    Ok(())
}

/// Where the modules declared at some point of a file are looked for.
#[derive(Clone)]
struct Dir {
    path: PathBuf,
    /// `foo` in `foo.rs`, whose modules are in `foo/`. `None` in `mod.rs` and in crate roots.
    relative: Option<String>,
    /// The modules of a crate root are followed even if the root itself is skipped.
    root: bool,
}

#[derive(Default)]
struct Walk {
    cwd: PathBuf,
    files: BTreeMap<Edition, Vec<(u64, PathBuf)>>,
    listed: HashSet<PathBuf>,
    /// The same file can be a crate root and a module, which look elsewhere for their modules.
    seen: HashSet<(PathBuf, Option<String>)>,
    todo: Vec<(PathBuf, Option<String>)>,
}

impl Walk {
    fn target(&mut self, root: PathBuf, edition: Edition) {
        self.todo.push((root.clone(), None));
        while let Some((path, relative)) = self.todo.pop() {
            let real = canonical(&path);
            if self.seen.insert((real.clone(), relative.clone())) {
                let dir = Dir {
                    path: path.parent().unwrap_or(Path::new("")).into(),
                    relative,
                    root: path == root,
                };
                self.file(&path, real, &dir, edition);
            }
        }
    }
    fn file(&mut self, path: &Path, real: PathBuf, dir: &Dir, edition: Edition) {
        // Formatting reports files that cannot be read or have syntax errors.
        let text = std::fs::read(path).unwrap_or_default();
        let src = std::str::from_utf8(&text).unwrap_or_default();
        let src = src.trim_start_matches('\u{feff}');
        if src.contains("mod")
            && let Ok(tokens) = lexer::lex(src)
        {
            self.items(src, &tokens, 0..tokens.len() as u32 - 1, dir);
        }
        if self.listed.insert(real.clone()) {
            let shown = super::relative(&real, &self.cwd);
            let group = self.files.entry(edition).or_default();
            group.push((text.len() as u64, shown));
        }
    }
    /// Looks for `mod` among the items in the range, without entering functions and the like.
    fn items(&mut self, src: &str, t: &Tokens, range: std::ops::Range<u32>, dir: &Dir) {
        let kind = |i: u32| t.list[i as usize].kind;
        let close = |i: u32| t.list[i as usize].pair;
        let mut attrs = Attrs::default();
        let mut i = range.start;
        while i < range.end {
            match kind(i) {
                T::Hash if kind(i + 1) == T::LBrack => {
                    attrs.read(src, t, i + 2..close(i + 1));
                    i = close(i + 1);
                }
                // `#![rustfmt::skip]`
                T::Hash if kind(i + 1) == T::Bang && kind(i + 2) == T::LBrack => {
                    let mut inner = Attrs::default();
                    inner.read(src, t, i + 3..close(i + 2));
                    if inner.skip && !dir.root {
                        return;
                    }
                    i = close(i + 2);
                }
                T::Mod if matches!(kind(i + 1), T::Ident | T::RawIdent) => {
                    let name = t.text(src, i + 1).trim_start_matches("r#");
                    let attrs = std::mem::take(&mut attrs);
                    i += 2;
                    if kind(i) == T::LBrace {
                        if !attrs.skip {
                            let dir = inline_dir(dir, name, attrs.path);
                            self.items(src, t, i + 1..close(i), &dir);
                        }
                        i = close(i);
                    } else if !attrs.skip {
                        self.declared(name, attrs, dir);
                    }
                }
                T::LBrace if i >= range.start + 2 && kind(i - 1) == T::Bang => {
                    if matches!(t.text(src, i - 2), "cfg_if" | "cfg_select") {
                        self.branches(src, t, i + 1..close(i), dir);
                    }
                    attrs = Attrs::default();
                    i = close(i);
                }
                T::LParen | T::LBrack => i = close(i),
                T::LBrace => {
                    attrs = Attrs::default();
                    i = close(i);
                }
                T::Semi => attrs = Attrs::default(),
                _ => {}
            }
            i += 1;
        }
    }
    /// The branches of `cfg_if!` and `cfg_select!`.
    fn branches(&mut self, src: &str, t: &Tokens, range: std::ops::Range<u32>, dir: &Dir) {
        let mut i = range.start;
        while i < range.end {
            let close = t.list[i as usize].pair;
            match t.list[i as usize].kind {
                T::LBrace => {
                    self.items(src, t, i + 1..close, dir);
                    i = close;
                }
                T::LParen | T::LBrack => i = close,
                _ => {}
            }
            i += 1;
        }
    }
    /// `mod name;`. The file may be missing, if it is generated or for another platform.
    fn declared(&mut self, name: &str, attrs: Attrs, dir: &Dir) {
        if let Some(p) = attrs.path {
            self.add(dir.path.join(p), None);
            return;
        }
        for p in attrs.conditional_paths {
            self.add(dir.path.join(p), None);
        }
        // Like rustfmt, `foo.rs` also finds modules that are next to it.
        for base in [dir.relative.as_deref().unwrap_or_default(), ""] {
            let base = dir.path.join(base);
            if self.add(base.join(format!("{name}.rs")), Some(name.into()))
                || self.add(base.join(name).join("mod.rs"), None)
            {
                return;
            }
        }
    }
    fn add(&mut self, path: PathBuf, relative: Option<String>) -> bool {
        let found = path.is_file();
        if found {
            self.todo.push((path, relative));
        }
        found
    }
}

/// Where the modules in `mod name { ... }` are looked for.
fn inline_dir(dir: &Dir, name: &str, path: Option<String>) -> Dir {
    let mut base = dir.path.clone();
    match path {
        Some(p) => base.push(p),
        None => {
            base.extend(&dir.relative);
            // Like rustfmt, `mod bar { mod baz; }` in `foo.rs` also finds `foo/baz.rs`.
            if dir.relative.is_none() || !base.exists() || base.join(name).exists() {
                base.push(name);
            }
        }
    }
    Dir {
        path: base,
        relative: None,
        root: false,
    }
}

/// The attributes of an item that matter for finding modules.
#[derive(Default)]
struct Attrs {
    path: Option<String>,
    /// From `#[cfg_attr(..., path = "...")]`.
    conditional_paths: Vec<String>,
    skip: bool,
}

impl Attrs {
    /// Reads the attribute in the range, without its brackets.
    fn read(&mut self, src: &str, t: &Tokens, range: std::ops::Range<u32>) {
        if let Some(p) = self.meta(src, t, range) {
            self.path.get_or_insert(p);
        }
    }
    /// Returns the value of `path = "..."`.
    fn meta(&mut self, src: &str, t: &Tokens, range: std::ops::Range<u32>) -> Option<String> {
        let (start, end) = (range.start, range.end);
        let kind = |i: u32| t.list[i as usize].kind;
        let text = |i: u32| if i < end { t.text(src, i) } else { "" };
        match text(start) {
            "rustfmt_skip" => self.skip = true,
            "rustfmt" if text(start + 3) == "skip" => self.skip = true,
            "path" if text(start + 1) == "=" && matches!(kind(start + 2), T::Str | T::RawStr) => {
                let raw = kind(start + 2) == T::RawStr;
                let s = text(start + 2).trim_matches(['r', '#']).trim_matches('"');
                return Some(if raw {
                    s.into()
                } else {
                    s.replace("\\\\", "\\")
                });
            }
            "cfg_attr" if text(start + 1) == "(" => {
                let close = t.list[start as usize + 1].pair;
                let mut from = None;
                let mut i = start + 2;
                while i <= close {
                    if i == close || kind(i) == T::Comma {
                        // The first part is the condition.
                        if let Some(from) = from {
                            let p = self.meta(src, t, from..i);
                            self.conditional_paths.extend(p);
                        }
                        from = Some(i + 1);
                    } else if matches!(kind(i), T::LParen | T::LBrack | T::LBrace) {
                        i = t.list[i as usize].pair;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        None
    }
}
