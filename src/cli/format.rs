//! Finding the configuration of each file, and formatting many files at once.

use arf::Formatter;
use arf::config::{self, Config, Edition, Options};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

/// Files with their sizes, and the edition to use if it is known.
pub type Group = (Option<Edition>, Vec<(u64, PathBuf)>);

pub struct Job {
    size: u64,
    pub path: PathBuf,
    config: Config,
}

/// Remembers the configuration of each directory.
pub struct Configs {
    cli: Options,
    /// Do not warn about unsupported options.
    pub quiet: bool,
    dirs: HashMap<PathBuf, Result<Dir, ()>>,
    files: HashMap<PathBuf, Result<Rc<config::File>, ()>>,
}

/// The configuration for the files of a directory.
#[derive(Clone)]
struct Dir {
    /// Absolute.
    path: PathBuf,
    config: Config,
    /// The configuration file and the directory it is in.
    file: Option<(PathBuf, Rc<config::File>)>,
}

impl Dir {
    fn ignores(&self, name: &OsStr) -> bool {
        self.file.as_ref().is_some_and(|(base, f)| {
            let path = self.path.join(name);
            path.strip_prefix(base).is_ok_and(|p| f.ignore.matches(p))
        })
    }
}

impl Configs {
    pub fn new(cli: Options) -> Configs {
        Configs {
            cli,
            quiet: false,
            dirs: HashMap::new(),
            files: HashMap::new(),
        }
    }
    /// Pairs the files with their configurations and drops the ignored ones.
    /// Also returns how many files could not be configured.
    pub fn jobs(&mut self, groups: Vec<Group>) -> (Vec<Job>, usize) {
        let mut jobs = Vec::new();
        let mut errors = 0;
        let given = self.cli.edition;
        for (edition, files) in groups {
            self.cli.edition = given.or(edition);
            self.dirs.clear();
            for (size, path) in files {
                match self.get(parent(&path)) {
                    Ok(d) if d.ignores(path.file_name().unwrap_or_default()) => {}
                    Ok(Dir { config, .. }) => jobs.push(Job { size, path, config }),
                    Err(()) => errors += 1,
                }
            }
        }
        self.cli.edition = given;
        (jobs, errors)
    }
    fn get(&mut self, dir: &Path) -> Result<Dir, ()> {
        if let Some(c) = self.dirs.get(dir) {
            return c.clone();
        }
        let d = self.load(dir);
        self.dirs.insert(dir.into(), d.clone());
        d
    }
    fn load(&mut self, dir: &Path) -> Result<Dir, ()> {
        // An editor may ask for a file in a directory that does not exist yet.
        let path = std::fs::canonicalize(dir)
            .or_else(|_| std::path::absolute(dir))
            .unwrap_or_else(|_| dir.into());
        let mut options = Options::default();
        let mut file = None;
        let quiet = self.quiet;
        if let Some(f) = config::find(&path) {
            let base = parent(&f).to_path_buf();
            let read = |f: &PathBuf| {
                let r = std::fs::read_to_string(f).map_err(|e| e.to_string());
                match r.and_then(|t| config::parse_file(&t)) {
                    Ok(c) => {
                        for w in c.warnings.iter().filter(|_| !quiet) {
                            eprintln!("warning: {}: {w}", f.display());
                        }
                        Ok(Rc::new(c))
                    }
                    Err(e) => {
                        eprintln!("error: {}: {e}", f.display());
                        Err(())
                    }
                }
            };
            let c = self.files.entry(f).or_insert_with_key(read).clone()?;
            options = c.options.clone();
            file = Some((base, c));
        }
        // `cargo fmt` passes the edition of Cargo.toml as an argument, so it wins over the file.
        if self.cli.edition.is_none() {
            options.edition = config::cargo_edition(&path).or(options.edition);
        }
        Ok(Dir {
            path,
            config: self.cli.or(&options).resolve(),
            file,
        })
    }
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// The files that the paths stand for, and how many paths failed.
pub fn expand(paths: &[PathBuf]) -> (Vec<(u64, PathBuf)>, usize) {
    let mut errors = 0;
    let mut files = Vec::new();
    for p in paths {
        let r = std::fs::metadata(p).and_then(|m| match m.is_dir() {
            true => collect(p, &mut files),
            false => {
                files.push((m.len(), p.clone()));
                Ok(())
            }
        });
        if let Err(e) = r {
            eprintln!("{}: {e}", p.display());
            errors += 1;
        }
    }
    (files, errors)
}

pub fn collect(path: &Path, out: &mut Vec<(u64, PathBuf)>) -> std::io::Result<()> {
    for e in std::fs::read_dir(path)? {
        let e = e?;
        let name = e.file_name();
        let ty = e.file_type()?;
        if name.as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let p = e.path();
        if ty.is_dir() {
            if name != "target" {
                collect(&p, out)?;
            }
        } else if ty.is_file() && p.extension().is_some_and(|x| x == "rs") {
            out.push((e.metadata().map_or(0, |m| m.len()), p));
        }
    }
    Ok(())
}

/// Runs `f` on every job, on all cores, and returns the largest result.
pub fn parallel(mut jobs: Vec<Job>, f: impl Fn(&Job) -> u8 + Sync) -> u8 {
    // Handing out large files first makes it less likely to wait for a single one at the end.
    jobs.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    jobs.dedup_by(|a, b| a.path == b.path);
    let code = AtomicU8::new(0);
    let next = AtomicUsize::new(0);
    let work = || {
        while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
            code.fetch_max(f(job), Ordering::Relaxed);
        }
    };
    let n = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(jobs.len());
    std::thread::scope(|s| {
        for _ in 1..n {
            let _ = std::thread::Builder::new()
                .stack_size(super::STACK)
                .spawn_scoped(s, work);
        }
        work();
    });
    code.into_inner()
}

/// Formats the contents of a file. Errors have the form `path:line:column: message`.
fn format_bytes<'f>(
    f: &'f mut Formatter,
    name: &str,
    bytes: &[u8],
    config: &Config,
) -> Result<&'f str, String> {
    let at = |offset: usize, msg: &str| {
        let head = &bytes[..offset.min(bytes.len())];
        let line = head.iter().filter(|&&b| b == b'\n').count() + 1;
        let start = head.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        let col = String::from_utf8_lossy(&head[start..]).chars().count() + 1;
        format!("{name}:{line}:{col}: {msg}")
    };
    let src = std::str::from_utf8(bytes).map_err(|e| at(e.valid_up_to(), "invalid UTF-8"))?;
    let bom = if src.starts_with('\u{feff}') { 3 } else { 0 };
    f.format(&src[bom..], config)
        .map_err(|e| at(e.offset as usize + bom, &e.msg))
}

thread_local! {
    /// Memory kept from one file to the next.
    static BUFFERS: RefCell<(Vec<u8>, Formatter)> = RefCell::default();
}

/// Calls `f` with the contents of the file before and after formatting.
pub fn read<R>(job: &Job, f: impl FnOnce(&[u8], &[u8]) -> R) -> Result<R, String> {
    BUFFERS.with_borrow_mut(|(bytes, formatter)| {
        let name = job.path.display().to_string();
        bytes.clear();
        std::fs::File::open(&job.path)
            .and_then(|mut f| f.read_to_end(bytes))
            .map_err(|e| format!("{name}: {e}"))?;
        let out = format_bytes(formatter, &name, bytes, &job.config)?;
        Ok(f(bytes, out.as_bytes()))
    })
}

/// The result of formatting or checking one file.
#[derive(Copy, Clone)]
pub enum Outcome {
    Unchanged,
    Changed,
    Error,
}

impl Outcome {
    pub fn code(self, check: bool) -> u8 {
        match self {
            Outcome::Error => 2,
            Outcome::Changed if check => 1,
            _ => 0,
        }
    }
}

/// Formats a file in place and returns its outcome.
pub fn file(job: &Job, check: bool) -> Outcome {
    let name = job.path.display();
    let r = read(job, |old, new| {
        if new == old {
            return Ok(Outcome::Unchanged);
        }
        if check {
            println!("{name}");
            return Ok(Outcome::Changed);
        }
        match write_atomically(&job.path, new) {
            Ok(()) => Ok(Outcome::Changed),
            Err(e) => Err(format!("{name}: {e}")),
        }
    });
    r.flatten().unwrap_or_else(|e| {
        eprintln!("{e}");
        Outcome::Error
    })
}

/// Formats standard input as if it were the file `path`, and returns the exit status.
pub fn stdin(options: Options, check: bool, path: Option<&Path>) -> u8 {
    let Ok(dir) = Configs::new(options).get(path.map_or(Path::new("."), parent)) else {
        return 2;
    };
    let mut bytes = Vec::new();
    if let Err(e) = std::io::stdin().read_to_end(&mut bytes) {
        eprintln!("<stdin>: {e}");
        return 2;
    }
    let name = path.map_or("<stdin>".into(), |p| p.display().to_string());
    let out = match path.and_then(|p| p.file_name()) {
        Some(f) if dir.ignores(f) => bytes.clone(),
        _ => match format_bytes(&mut Formatter::default(), &name, &bytes, &dir.config) {
            Ok(out) => out.as_bytes().to_vec(),
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        },
    };
    if check {
        return (out != bytes) as u8;
    }
    match std::io::stdout().write_all(&out) {
        Ok(()) => 0,
        Err(_) => 2,
    }
}

/// Writes next to the file and then replaces it, so that an interruption keeps the old contents.
pub fn write_atomically(path: &Path, data: &[u8]) -> std::io::Result<()> {
    // For a symbolic link, rewrite the file it points to.
    let path = std::fs::canonicalize(path)?;
    let meta = std::fs::metadata(&path)?;
    if meta.permissions().readonly() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "file is read-only",
        ));
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".arf-{}", std::process::id()));
    let tmp = path.with_file_name(name);
    let r = std::fs::File::create(&tmp)
        .and_then(|mut f| {
            f.write_all(data)
                .and_then(|_| f.set_permissions(meta.permissions()))
        })
        .and_then(|_| std::fs::rename(&tmp, &path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
        // Write directly if files in this directory cannot be replaced.
        return std::fs::write(&path, data);
    }
    r
}
