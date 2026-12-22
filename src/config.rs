//! Options, read from `rustfmt.toml`, `--config` and the edition in `Cargo.toml`.

use std::path::{Path, PathBuf};

/// The value of an option. Case does not matter, as in rustfmt.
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
    /// When to put something short on one line.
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
    /// How to separate `use` items into groups with blank lines.
    GroupImports {
        Preserve = "Preserve",
        StdExternalCrate = "StdExternalCrate",
        One = "One",
    }
);
values!(
    /// How far to merge `use` items.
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
        /// The options that were given.
        #[derive(Clone, PartialEq, Eq, Debug, Default)]
        pub struct Options { $(pub $key: Option<$ty>,)* pub style_edition: Option<Edition> }

        #[derive(Clone, PartialEq, Eq, Debug)]
        pub struct Config { $(pub $key: $ty,)* pub style_edition: Edition }

        impl Options {
            /// `Ok(false)` means that there is no such option.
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
            /// Combines two sets of options. `self` wins.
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
    /// The width limit of a short sequence on one line. Grows with `max_width` above 100.
    pub fn cap(&self, n: u32) -> u32 {
        match self.use_small_heuristics {
            Heuristics::Max => return self.max_width,
            // In rustfmt, Off always breaks structs and `if`; calls, chains and arrays only
            // depend on the line width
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

/// Finds the first configuration file in `dir` or its parents.
pub fn find(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .flat_map(|d| [d.join("rustfmt.toml"), d.join(".rustfmt.toml")])
        .find(|p| p.is_file())
}

/// The contents of a configuration file.
#[derive(Default)]
pub struct File {
    pub options: Options,
    pub ignore: Ignore,
    pub warnings: Vec<String>,
}

/// Settings that already describe what arf does, so they need no warning: the defaults of rustfmt.
const SAME: [(&str, &str); 56] = [
    ("indent_style", "Block"),
    ("wrap_comments", "false"),
    ("doc_comment_code_block_small_heuristics", "Inherit"),
    ("normalize_comments", "false"),
    ("normalize_doc_attributes", "false"),
    ("format_strings", "false"),
    ("format_macro_matchers", "false"),
    ("format_macro_bodies", "true"),
    ("hex_literal_case", "Preserve"),
    ("float_literal_trailing_zero", "Preserve"),
    ("empty_item_single_line", "true"),
    ("struct_lit_single_line", "true"),
    ("fn_single_line", "false"),
    ("where_single_line", "false"),
    ("imports_indent", "Block"),
    ("imports_layout", "Mixed"),
    ("reorder_imports", "true"),
    ("reorder_modules", "true"),
    ("reorder_impl_items", "false"),
    ("type_punctuation_density", "Wide"),
    ("space_before_colon", "false"),
    ("space_after_colon", "true"),
    ("spaces_around_ranges", "false"),
    ("binop_separator", "Front"),
    ("remove_nested_parens", "true"),
    ("combine_control_expr", "true"),
    ("short_array_element_width_threshold", "10"),
    ("overflow_delimited_expr", "false"),
    ("struct_field_align_threshold", "0"),
    ("enum_discrim_align_threshold", "0"),
    ("match_arm_blocks", "true"),
    ("match_arm_leading_pipes", "Never"),
    ("match_arm_indent", "true"),
    ("force_multiline_blocks", "false"),
    ("fn_params_layout", "Tall"),
    ("brace_style", "SameLineWhere"),
    ("control_brace_style", "AlwaysSameLine"),
    ("trailing_semicolon", "true"),
    ("trailing_comma", "Vertical"),
    ("match_block_trailing_comma", "false"),
    ("blank_lines_upper_bound", "1"),
    ("blank_lines_lower_bound", "0"),
    ("inline_attribute_width", "0"),
    ("format_generated_files", "true"),
    ("merge_derives", "true"),
    ("use_try_shorthand", "false"),
    ("force_explicit_abi", "true"),
    ("condense_wildcard_suffixes", "false"),
    ("disable_all_formatting", "false"),
    ("skip_children", "false"),
    ("error_on_line_overflow", "false"),
    ("error_on_unformatted", "false"),
    ("emit_mode", "Files"),
    ("make_backup", "false"),
    ("unstable_features", "true"),
    ("unstable_features", "false"),
];

/// `rustfmt.toml` only has top-level `key = value` pairs, so this does not read all of TOML.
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
        // An array continues until it is closed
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

/// The strings in an array.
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

/// The files not to format, written as in `.gitignore`: `*`, `?`, `**` and a leading `!`.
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
            // A pattern without `/` matches at any depth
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
    /// `path` is relative to the directory of the configuration file.
    pub fn matches(&self, path: &Path) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let path: Vec<_> = path.iter().map(|c| c.to_string_lossy()).collect();
        // `!` does not bring back anything inside an ignored directory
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
        // `**` at the end does not match the directory itself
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

/// The edition of the package that the files in `dir` belong to.
pub fn cargo_edition(dir: &Path) -> Option<Edition> {
    let mut manifests = dir
        .ancestors()
        .filter_map(|d| std::fs::read_to_string(d.join("Cargo.toml")).ok());
    let own = manifests.next()?;
    let value = match manifest_edition(&own, "package") {
        // `[package]` without an edition means 2015, as in cargo
        None => return own.contains("[package]").then_some(Edition::E2015),
        Some(v) if v == "workspace" => std::iter::once(own)
            .chain(manifests)
            .find_map(|m| manifest_edition(&m, "workspace.package"))?,
        Some(v) => v,
    };
    Edition::parse(&value)
}

/// The `edition` in the table `section`, or `"workspace"` if it is inherited.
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
