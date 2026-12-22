//! 設定。`rustfmt.toml` と `--config` から読む。

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Edition {
    E2015,
    E2018,
    E2021,
    E2024,
    E2027,
}

impl Edition {
    pub fn parse(s: &str) -> Option<Edition> {
        Some(match s {
            "2015" => Edition::E2015,
            "2018" => Edition::E2018,
            "2021" => Edition::E2021,
            "2024" => Edition::E2024,
            "2027" => Edition::E2027,
            _ => return None,
        })
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Options {
    pub max_width: Option<u32>,
    pub tab_spaces: Option<u32>,
    pub hard_tabs: Option<bool>,
    pub edition: Option<Edition>,
    pub style_edition: Option<Edition>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Config {
    pub max_width: u32,
    pub tab_spaces: u32,
    pub hard_tabs: bool,
    pub edition: Edition,
    pub style_edition: Edition,
}

impl Default for Config {
    fn default() -> Config {
        Options::default().resolve()
    }
}

impl Config {
    /// 1 行に置く短い並びの上限。`max_width` が 100 を超えると、その比で広がる。
    pub fn cap(&self, n: u32) -> u32 {
        if self.max_width <= 100 {
            return n;
        }
        let tenths = (self.max_width + 5) / 10;
        (n * tenths + 5) / 10
    }
}

impl Options {
    /// `Ok(false)` は未知の項目。
    pub fn set(&mut self, key: &str, value: &str) -> Result<bool, String> {
        let bad = || format!("invalid value for `{key}`: {value}");
        let num = || {
            value
                .parse::<u32>()
                .ok()
                .filter(|&n| n <= 100_000)
                .ok_or_else(bad)
        };
        match key {
            "max_width" => self.max_width = Some(num()?),
            "tab_spaces" => self.tab_spaces = Some(num()?),
            "hard_tabs" => self.hard_tabs = Some(value.parse().map_err(|_| bad())?),
            "edition" => self.edition = Some(Edition::parse(value).ok_or_else(bad)?),
            "style_edition" => self.style_edition = Some(Edition::parse(value).ok_or_else(bad)?),
            _ => return Ok(false),
        }
        Ok(true)
    }
    /// `self` を優先して重ねる。
    pub fn or(&self, base: &Options) -> Options {
        Options {
            max_width: self.max_width.or(base.max_width),
            tab_spaces: self.tab_spaces.or(base.tab_spaces),
            hard_tabs: self.hard_tabs.or(base.hard_tabs),
            edition: self.edition.or(base.edition),
            style_edition: self.style_edition.or(base.style_edition),
        }
    }
    pub fn resolve(&self) -> Config {
        let edition = self.edition.unwrap_or(Edition::E2024);
        Config {
            max_width: self.max_width.unwrap_or(100),
            tab_spaces: self.tab_spaces.unwrap_or(4),
            hard_tabs: self.hard_tabs.unwrap_or(false),
            edition,
            style_edition: self.style_edition.unwrap_or(edition),
        }
    }
}

/// `dir` から親へたどって最初の設定ファイルを探す。
pub fn find(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .flat_map(|d| [d.join("rustfmt.toml"), d.join(".rustfmt.toml")])
        .find(|p| p.is_file())
}

/// `rustfmt.toml` は最上位の `key = value` だけなので、TOML の全体は読まない。
/// 2 番目の返り値は警告。
pub fn parse_file(text: &str) -> Result<(Options, Vec<String>), String> {
    let mut o = Options::default();
    let mut warnings = Vec::new();
    // 値が複数行の配列のとき、閉じるまで読み飛ばす。
    let mut depth = 0i32;
    for (i, line) in text.lines().enumerate() {
        let line = strip_comment(line).trim();
        let brackets = |s: &str| s.matches('[').count() as i32 - s.matches(']').count() as i32;
        if depth > 0 {
            depth += brackets(line);
            continue;
        }
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("line {}: expected `key = value`", i + 1));
        };
        let k = k.trim().trim_matches('"');
        let v = v.trim();
        depth += brackets(v);
        let v = v.trim_matches(|c| c == '"' || c == '\'');
        if !o.set(k, v).map_err(|e| format!("line {}: {e}", i + 1))? {
            warnings.push(format!("unsupported option `{k}` is ignored"));
        }
    }
    Ok((o, warnings))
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
        let (o, w) = parse_file(
            "# c\nmax_width = 80 # x\nedition = \"2021\"\nignore = [\n 'a',\n]\nhard_tabs=true\n",
        )
        .unwrap();
        assert_eq!(
            (o.max_width, o.edition, o.hard_tabs),
            (Some(80), Some(Edition::E2021), Some(true))
        );
        assert_eq!(w.len(), 1);
        assert!(parse_file("max_width = x").is_err());
    }
}
