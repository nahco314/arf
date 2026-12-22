use arf::config::{self, Config, Options};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

const USAGE: &str = "\
usage: arf format [--check] [--edition E] [--style-edition E] [--config KEY=VALUE,...] <PATH>...
       arf format [options] -

Formats Rust files in place. Directories are searched for `*.rs` files.
`-` reads standard input and writes to standard output.

exit status: 0 success, 1 `--check` found unformatted files, 2 error";

/// 深い入れ子でもあふれない大きさ。実際に触れた分しか使われない。
const STACK: usize = 1 << 30;

struct Args {
    check: bool,
    options: Options,
    paths: Vec<PathBuf>,
    stdin: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args_os().skip(1).peekable();
    match it.next().as_deref().and_then(|s| s.to_str()) {
        Some("format") => {}
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}");
            std::process::exit(0);
        }
        Some("--version" | "-V") => {
            println!("arf {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        _ => return Err(USAGE.into()),
    }
    let mut a = Args {
        check: false,
        options: Options::default(),
        paths: Vec::new(),
        stdin: false,
    };
    let mut only_paths = false;
    while let Some(arg) = it.next() {
        let s = arg.to_str().unwrap_or("");
        if only_paths || !s.starts_with('-') {
            a.paths.push(arg.into());
            continue;
        }
        let (flag, inline) = match s.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (s, None),
        };
        let mut value = || match &inline {
            Some(v) => Ok(v.clone()),
            None => it
                .next()
                .and_then(|v| v.into_string().ok())
                .ok_or(format!("`{flag}` needs a value")),
        };
        match flag {
            "-" => a.stdin = true,
            "--" => only_paths = true,
            "--check" if inline.is_none() => a.check = true,
            "--edition" => {
                a.options.set("edition", &value()?)?;
            }
            "--style-edition" => {
                a.options.set("style_edition", &value()?)?;
            }
            "--config" => {
                for kv in value()?.split(',').filter(|s| !s.is_empty()) {
                    let (k, v) = kv
                        .split_once('=')
                        .ok_or(format!("expected KEY=VALUE, found `{kv}`"))?;
                    if !a.options.set(k.trim(), v.trim())? {
                        return Err(format!("unknown option `{k}`"));
                    }
                }
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            _ => return Err(format!("unknown argument `{s}`\n{USAGE}")),
        }
    }
    if a.stdin && !a.paths.is_empty() {
        return Err("`-` cannot be combined with other paths".into());
    }
    if !a.stdin && a.paths.is_empty() {
        return Err(USAGE.into());
    }
    Ok(a)
}

/// 設定ファイルの探索をディレクトリごとに覚える。
struct Configs<'a> {
    cli: &'a Options,
    dirs: HashMap<PathBuf, Result<Dir, ()>>,
    files: HashMap<PathBuf, Result<Rc<config::File>, ()>>,
}

/// あるディレクトリのファイルに使う設定。
#[derive(Clone)]
struct Dir {
    /// 絶対パス。
    path: PathBuf,
    config: Config,
    /// 設定ファイルと、それがあるディレクトリ。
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

impl Configs<'_> {
    fn get(&mut self, dir: &Path) -> Result<Dir, ()> {
        if let Some(c) = self.dirs.get(dir) {
            return c.clone();
        }
        let d = self.load(dir);
        self.dirs.insert(dir.into(), d.clone());
        d
    }
    fn load(&mut self, dir: &Path) -> Result<Dir, ()> {
        let path = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.into());
        let mut options = Options::default();
        let mut file = None;
        if let Some(f) = config::find(&path) {
            let base = f.parent().unwrap_or(&path).to_path_buf();
            let read = |f: &PathBuf| {
                let r = std::fs::read_to_string(f).map_err(|e| e.to_string());
                match r.and_then(|t| config::parse_file(&t)) {
                    Ok(c) => {
                        for w in &c.warnings {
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
        // `cargo fmt` は Cargo.toml の edition を引数で渡すので、設定ファイルより優先される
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

fn collect(path: &Path, out: &mut Vec<(u64, PathBuf)>) -> std::io::Result<()> {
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

/// 整形結果。誤りは `パス:行:桁: 説明` の形にして返す。
fn format_bytes(name: &str, bytes: &[u8], config: &Config) -> Result<String, String> {
    let at = |offset: usize, msg: &str| {
        let head = &bytes[..offset.min(bytes.len())];
        let line = head.iter().filter(|&&b| b == b'\n').count() + 1;
        let start = head.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        let col = String::from_utf8_lossy(&head[start..]).chars().count() + 1;
        format!("{name}:{line}:{col}: {msg}")
    };
    let src = std::str::from_utf8(bytes).map_err(|e| at(e.valid_up_to(), "invalid UTF-8"))?;
    let bom = if src.starts_with('\u{feff}') { 3 } else { 0 };
    arf::format(&src[bom..], config).map_err(|e| at(e.offset as usize + bom, &e.msg))
}

/// 終了コードを返す。
fn run_file(path: &Path, config: &Config, check: bool) -> u8 {
    let name = path.display().to_string();
    let fail = |msg: String| {
        eprintln!("{msg}");
        2
    };
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return fail(format!("{name}: {e}")),
    };
    let out = match format_bytes(&name, &bytes, config) {
        Ok(o) => o,
        Err(e) => return fail(e),
    };
    if out.as_bytes() == bytes {
        return 0;
    }
    if check {
        println!("{name}");
        return 1;
    }
    match write_atomically(path, out.as_bytes()) {
        Ok(()) => 0,
        Err(e) => fail(format!("{name}: {e}")),
    }
}

/// 途中で止まっても元の内容が残るように、隣に書いてから置き換える。
fn write_atomically(path: &Path, data: &[u8]) -> std::io::Result<()> {
    // シンボリックリンクはリンク先を書き換える。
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
        // 置き換えられないディレクトリでは直接書く。
        return std::fs::write(&path, data);
    }
    r
}

fn run() -> u8 {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let mut configs = Configs {
        cli: &args.options,
        dirs: HashMap::new(),
        files: HashMap::new(),
    };
    if args.stdin {
        let Ok(Dir { config, .. }) = configs.get(Path::new(".")) else {
            return 2;
        };
        let mut bytes = Vec::new();
        if let Err(e) = std::io::stdin().read_to_end(&mut bytes) {
            eprintln!("<stdin>: {e}");
            return 2;
        }
        return match format_bytes("<stdin>", &bytes, &config) {
            Ok(out) if args.check => (out.as_bytes() != bytes) as u8,
            Ok(out) => match std::io::stdout().write_all(out.as_bytes()) {
                Ok(()) => 0,
                Err(_) => 2,
            },
            Err(e) => {
                eprintln!("{e}");
                2
            }
        };
    }

    let mut code = 0;
    let mut files = Vec::new();
    for p in &args.paths {
        match std::fs::metadata(p) {
            Ok(m) if m.is_dir() => {
                if let Err(e) = collect(p, &mut files) {
                    eprintln!("{}: {e}", p.display());
                    code = 2;
                }
            }
            Ok(m) => files.push((m.len(), p.clone())),
            Err(e) => {
                eprintln!("{}: {e}", p.display());
                code = 2;
            }
        }
    }
    // 大きいものから配ると、最後に 1 つだけ残って待つことが減る。
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    files.dedup_by(|a, b| a.1 == b.1);
    let mut jobs = Vec::with_capacity(files.len());
    for (_, p) in files {
        let dir = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        match configs.get(dir) {
            Ok(d) if d.ignores(p.file_name().unwrap_or_default()) => {}
            Ok(d) => jobs.push((p, d.config)),
            Err(()) => code = 2,
        }
    }

    let code = AtomicU8::new(code);
    let next = AtomicUsize::new(0);
    let work = || {
        while let Some((p, c)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
            code.fetch_max(run_file(p, c, args.check), Ordering::Relaxed);
        }
    };
    let n = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(jobs.len());
    std::thread::scope(|s| {
        for _ in 1..n {
            let _ = std::thread::Builder::new()
                .stack_size(STACK)
                .spawn_scoped(s, work);
        }
        work();
    });
    code.into_inner()
}

fn main() -> ExitCode {
    let t = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(run)
        .expect("failed to start a thread");
    // 予期しない内部エラーでも、入力は書き換えられていない。
    ExitCode::from(t.join().unwrap_or(2))
}
