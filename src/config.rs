//! 設定。`rustfmt.toml` と `--config`、`Cargo.toml` の edition から読む。

use std::path::{Path, PathBuf};

/// 設定の値。大文字と小文字は区別しない（rustfmt と同じ）。
trait Value: Sized {
    fn parse(s: &str) -> Option<Self>;
}
impl Value for bool {
    fn parse(s: &str) -> Option<bool> {
        s.parse().ok()
    }
}
impl Value for u32 {
    fn parse(s: &str) -> Option<u32> {
        s.parse().ok().filter(|&n| n <= 100_000)
    }
}

macro_rules! values {
    ($(#[$m:meta])* $name:ident { $($v:ident = $s:literal),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
        pub enum $name { $($v),* }
        impl Value for $name {
            fn parse(s: &str) -> Option<$name> {
                [$(($s, $name::$v)),*]
                    .into_iter()
                    .find(|(t, _)| t.eq_ignore_ascii_case(s))
                    .map(|(_, v)| v)
            }
        }
    };
}
values!(Edition {
    E2015 = "2015",
    E2018 = "2018",
    E2021 = "2021",
    E2024 = "2024",
    E2027 = "2027",
});
values!(
    /// 短いものを 1 行に置く基準。
    Heuristics {
        Default = "Default",
        Max = "Max",
        Off = "Off",
    }
);
values!(NewlineStyle {
    Auto = "Auto",
    Native = "Native",
    Unix = "Unix",
    Windows = "Windows",
});
values!(
    /// `use` を空行で区切る分け方。
    GroupImports {
        Preserve = "Preserve",
        StdExternalCrate = "StdExternalCrate",
        One = "One",
    }
);
values!(
    /// `use` をまとめる単位。
    Granularity {
        Preserve = "Preserve",
        Crate = "Crate",
        Module = "Module",
        Item = "Item",
        One = "One",
    }
);

macro_rules! options {
    ($($key:ident: $ty:ty = $default:expr),* $(,)?) => {
        /// 指定された設定。
        #[derive(Clone, PartialEq, Eq, Debug, Default)]
        pub struct Options { $(pub $key: Option<$ty>,)* pub style_edition: Option<Edition> }

        #[derive(Clone, PartialEq, Eq, Debug)]
        pub struct Config { $(pub $key: $ty,)* pub style_edition: Edition }

        impl Options {
            /// `Ok(false)` は未知の項目。
            pub fn set(&mut self, key: &str, value: &str) -> Result<bool, String> {
                let bad = || format!("invalid value for `{key}`: {value}");
                match key {
                    $(stringify!($key) => self.$key = Some(Value::parse(value).ok_or_else(bad)?),)*
                    "style_edition" => {
                        self.style_edition = Some(Value::parse(value).ok_or_else(bad)?)
                    }
                    _ => return Ok(false),
                }
                Ok(true)
            }
            /// `self` を優先して重ねる。
            pub fn or(&self, base: &Options) -> Options {
                Options {
                    $($key: self.$key.or(base.$key),)*
                    style_edition: self.style_edition.or(base.style_edition),
                }
            }
            pub fn resolve(&self) -> Config {
                Config {
                    $($key: self.$key.unwrap_or($default),)*
                    style_edition: self.style_edition.or(self.edition).unwrap_or(Edition::E2024),
                }
            }
        }
    };
}
options! {
    max_width: u32 = 100,
    tab_spaces: u32 = 4,
    hard_tabs: bool = false,
    edition: Edition = Edition::E2024,
    use_small_heuristics: Heuristics = Heuristics::Default,
    newline_style: NewlineStyle = NewlineStyle::Auto,
    group_imports: GroupImports = GroupImports::Preserve,
    imports_granularity: Granularity = Granularity::Preserve,
    use_field_init_shorthand: bool = false,
    format_code_in_doc_comments: bool = false,
}

impl Default for Config {
    fn default() -> Config {
        Options::default().resolve()
    }
}

impl Config {
    /// 1 行に置く短い並びの上限。`max_width` が 100 を超えると、その比で広がる。
    pub fn cap(&self, n: u32) -> u32 {
        match self.use_small_heuristics {
            Heuristics::Max => return self.max_width,
            // rustfmt の Off は、構造体と `if` を必ず開き、呼び出し・チェーン・配列は幅だけで決める
            Heuristics::Off => return if n < 60 { 0 } else { self.max_width },
            Heuristics::Default => {}
        }
        if self.max_width <= 100 {
            return n;
        }
        let tenths = (self.max_width + 5) / 10;
        (n * tenths + 5) / 10
    }
}

/// `dir` から親へたどって最初の設定ファイルを探す。
pub fn find(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .flat_map(|d| [d.join("rustfmt.toml"), d.join(".rustfmt.toml")])
        .find(|p| p.is_file())
}

/// 設定ファイルの中身。
#[derive(Default)]
pub struct File {
    pub options: Options,
    pub ignore: Ignore,
    pub warnings: Vec<String>,
}

/// 書いてあっても arf の動作と同じなので、警告しない設定。
const SAME: [(&str, &str); 8] = [
    ("reorder_imports", "true"),
    ("reorder_modules", "true"),
    ("merge_derives", "true"),
    ("remove_nested_parens", "true"),
    ("force_explicit_abi", "true"),
    ("match_block_trailing_comma", "false"),
    ("use_try_shorthand", "false"),
    ("unstable_features", "true"),
];

/// `rustfmt.toml` は最上位の `key = value` だけなので、TOML の全体は読まない。
pub fn parse_file(text: &str) -> Result<File, String> {
    let mut file = File::default();
    let mut lines = text.lines().enumerate();
    while let Some((i, line)) = lines.next() {
        let line = strip_comment(line).trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("line {}: expected `key = value`", i + 1));
        };
        let k = k.trim().trim_matches('"');
        // 配列は閉じるまで読む
        let mut v = v.trim().to_string();
        while v.starts_with('[') && !v.ends_with(']') {
            let Some((_, l)) = lines.next() else {
                return Err(format!("line {}: unclosed array", i + 1));
            };
            v.push_str(strip_comment(l).trim());
        }
        if k == "ignore" {
            file.ignore = Ignore::new(&strings(&v));
            continue;
        }
        let v = v.trim_matches(|c| c == '"' || c == '\'');
        let known = file
            .options
            .set(k, v)
            .map_err(|e| format!("line {}: {e}", i + 1))?;
        if !known && !SAME.contains(&(k, v)) {
            file.warnings
                .push(format!("unsupported option `{k}` is ignored"));
        }
    }
    Ok(file)
}

/// 配列の中の文字列。
fn strings(v: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = v;
    while let Some(i) = rest.find(['"', '\'']) {
        let (quote, body) = rest[i..].split_at(1);
        let Some(n) = body.find(quote) else { break };
        out.push(&body[..n]);
        rest = &body[n + 1..];
    }
    out
}

/// 整形しないファイル。書き方は `.gitignore` と同じで、`*` `?` `**` と先頭の `!` が使える。
#[derive(Default)]
pub struct Ignore(Vec<Pattern>);

struct Pattern {
    negated: bool,
    dir_only: bool,
    parts: Vec<String>,
}

impl Ignore {
    fn new(patterns: &[&str]) -> Ignore {
        let pattern = |p: &&str| {
            let (negated, p) = match p.strip_prefix('!') {
                Some(p) => (true, p),
                None => (false, *p),
            };
            let (dir_only, p) = match p.strip_suffix('/') {
                Some(p) => (true, p),
                None => (false, p),
            };
            // `/` を含まないものは、どの深さにも当てはまる
            let p = match p.contains('/') {
                true => p.trim_start_matches('/').to_string(),
                false => format!("**/{p}"),
            };
            Pattern {
                negated,
                dir_only,
                parts: p.split('/').map(String::from).collect(),
            }
        };
        Ignore(patterns.iter().map(pattern).collect())
    }
    /// `path` は設定ファイルのあるディレクトリから見たもの。
    pub fn matches(&self, path: &Path) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let path: Vec<_> = path.iter().map(|c| c.to_string_lossy()).collect();
        // 除外したディレクトリの中は、`!` でも戻らない
        (1..=path.len()).any(|n| {
            self.0
                .iter()
                .rev()
                .find(|p| (n < path.len() || !p.dir_only) && match_path(&p.parts, &path[..n]))
                .is_some_and(|p| !p.negated)
        })
    }
}

fn match_path<S: AsRef<str>>(pattern: &[String], path: &[S]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        // 末尾の `**` は、ディレクトリそのものには当てはまらない
        Some((p, [])) if p == "**" => !path.is_empty(),
        Some((p, rest)) if p == "**" => (0..=path.len()).any(|i| match_path(rest, &path[i..])),
        Some((p, rest)) => path.split_first().is_some_and(|(s, path)| {
            match_name(p.as_bytes(), s.as_ref().as_bytes()) && match_path(rest, path)
        }),
    }
}
fn match_name(p: &[u8], s: &[u8]) -> bool {
    match p.split_first() {
        None => s.is_empty(),
        Some((b'*', p)) => (0..=s.len()).any(|i| match_name(p, &s[i..])),
        Some((c, p)) => s
            .split_first()
            .is_some_and(|(d, s)| (c == d || *c == b'?') && match_name(p, s)),
    }
}

/// `dir` のファイルが属するパッケージの edition。
pub fn cargo_edition(dir: &Path) -> Option<Edition> {
    let mut manifests = dir
        .ancestors()
        .filter_map(|d| std::fs::read_to_string(d.join("Cargo.toml")).ok());
    let own = manifests.next()?;
    let value = match manifest_edition(&own, "package") {
        // `[package]` があって edition がなければ 2015（cargo と同じ）
        None => return own.contains("[package]").then_some(Edition::E2015),
        Some(v) if v == "workspace" => std::iter::once(own)
            .chain(manifests)
            .find_map(|m| manifest_edition(&m, "workspace.package"))?,
        Some(v) => v,
    };
    Edition::parse(&value)
}

/// 表 `section` の `edition`。ワークスペースに従うときは `"workspace"`。
fn manifest_edition(text: &str, section: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines() {
        let line = strip_comment(line).trim();
        if let Some(name) = line.strip_prefix('[') {
            inside = name.strip_suffix(']').is_some_and(|n| n.trim() == section);
        } else if inside && let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "edition" if v.contains("workspace") => return Some("workspace".into()),
                "edition" => return Some(v.trim().trim_matches(['"', '\'']).into()),
                "edition.workspace" => return Some("workspace".into()),
                _ => {}
            }
        }
    }
    None
}

fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, '#') => return &line[..i],
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if q == c => quote = None,
            _ => {}
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file() {
        let f = parse_file(
            "# c\nmax_width = 80 # x\nedition = \"2021\"\nignore = [\n 'a', # b\n]\nhard_tabs=true\n\
             wrap_comments = true\nreorder_imports = true\ngroup_imports = \"stdexternalcrate\"",
        )
        .unwrap_or_default();
        let o = f.options;
        assert_eq!(
            (o.max_width, o.edition, o.hard_tabs, o.group_imports),
            (
                Some(80),
                Some(Edition::E2021),
                Some(true),
                Some(GroupImports::StdExternalCrate)
            )
        );
        assert!(f.ignore.matches(Path::new("x/a")));
        assert_eq!(
            f.warnings,
            ["unsupported option `wrap_comments` is ignored"]
        );
        assert!(parse_file("max_width = x").is_err());
    }
    #[test]
    fn ignore() {
        let m = |patterns: &[&str], path: &str| Ignore::new(patterns).matches(Path::new(path));
        assert!(m(&["vendor"], "a/vendor/b.rs"));
        assert!(m(&["/vendor"], "vendor/b.rs") && !m(&["/vendor"], "a/vendor/b.rs"));
        assert!(m(&["a/b.rs"], "a/b.rs") && !m(&["a/b.rs"], "x/a/b.rs"));
        assert!(m(&["*_gen.rs"], "a/x_gen.rs") && !m(&["*_gen.rs"], "a/x.rs"));
        assert!(m(&["a/**/c.rs"], "a/c.rs") && m(&["a/**/c.rs"], "a/b/b/c.rs"));
        assert!(m(&["a/**"], "a/b.rs") && !m(&["b.rs/"], "a/b.rs"));
        assert!(!m(&["*.rs", "!keep.rs"], "a/keep.rs"));
    }
    #[test]
    fn manifest() {
        let e = |t, s| manifest_edition(t, s);
        let t = "[package]\nname = \"x\"\nedition = \"2021\" # c\n[dependencies]\n";
        assert_eq!(e(t, "package").as_deref(), Some("2021"));
        assert_eq!(
            e("[package]\nedition.workspace = true", "package").as_deref(),
            Some("workspace")
        );
        assert_eq!(
            e("[workspace.package]\nedition='2018'", "workspace.package").as_deref(),
            Some("2018")
        );
        assert_eq!(e("[package]\n[lib]\nedition = \"2018\"", "package"), None);
    }
}
