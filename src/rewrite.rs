//! Options that rewrite the source before it is formatted.
//!
//! The formatter proper checks that every input token is printed exactly once, so options that add
//! or
//! remove tokens are applied here first. The new source is read again and compared before it is
//! used.

use crate::config::{Config, Edition, Granularity, GroupImports};
use crate::fmt::is_skipped;
use crate::lexer::{self, BLANK, CommentKind, Error, NL, T, Tokens};
use crate::tree::{Id, N, Tree};
use std::ops::Range;

pub fn wanted(cfg: &Config) -> bool {
    cfg.group_imports != GroupImports::Preserve
        || cfg.imports_granularity != Granularity::Preserve
        || cfg.use_field_init_shorthand
        || cfg.format_code_in_doc_comments
}

/// The rewritten source, or `None` if nothing changed.
pub fn rewrite(src: &str, t: &Tokens, tree: &Tree, cfg: &Config) -> Result<Option<String>, Error> {
    let old = Source::new(src, t, tree);
    let mut edits = Vec::new();
    for &id in &old.nodes {
        match tree.kind(id) {
            N::File | N::ItemList | N::Block => old.uses(id, cfg, &mut edits),
            N::StructField if cfg.use_field_init_shorthand => {
                if let Some(value) = old.shorthand(id) {
                    let end = t.list[value as usize].end as usize;
                    edits.push((t.list[value as usize - 2].end as usize..end, String::new()));
                }
            }
            _ => {}
        }
    }
    if cfg.format_code_in_doc_comments {
        old.docs(cfg, &mut edits);
    }
    if edits.is_empty() {
        return Ok(None);
    }
    edits.sort_by_key(|e| e.0.start);
    let mut out = String::with_capacity(src.len());
    let mut at = 0;
    for (r, text) in edits {
        out.push_str(&src[at..r.start]);
        out.push_str(&text);
        at = r.end;
    }
    out.push_str(&src[at..]);

    let changed = |at: u32| Error {
        offset: at,
        msg: "internal error: the rewritten source differs; the file is left unchanged".into(),
    };
    let mut again = crate::Formatter::default();
    again.read(&out, cfg).map_err(|_| changed(0))?;
    let new = Source::new(&out, &again.tokens, &again.tree);
    if old.meaning(cfg) != new.meaning(cfg) {
        return Err(changed(0));
    }
    Ok(Some(out))
}

struct Source<'a> {
    src: &'a str,
    t: &'a Tokens,
    tree: &'a Tree,
    /// Nodes that may be rewritten. Leaves out macros and anything under `rustfmt::skip`.
    nodes: Vec<Id>,
    /// Token ranges to leave alone, ascending and disjoint.
    fixed: Vec<Range<u32>>,
}

/// One of several `use` items in a row.
struct Use {
    /// Its range in the source, with the comments that move along.
    text: Range<usize>,
    /// Do not merge it with others.
    fixed: bool,
    vis: String,
    paths: Vec<Vec<String>>,
}

impl<'a> Source<'a> {
    fn new(src: &'a str, t: &'a Tokens, tree: &'a Tree) -> Source<'a> {
        let (mut nodes, mut fixed) = (Vec::new(), Vec::new());
        let mut id = 0;
        while (id as usize) < tree.nodes.len() {
            let n = tree.get(id);
            let skipped = is_skipped(src, t, tree, id);
            if skipped || matches!(n.kind, N::MacroCall | N::MacroRules | N::MacroDef) {
                // Comments before a macro are outside of it
                fixed.push(n.lo + !skipped as u32..n.hi);
                id += n.size;
            } else {
                nodes.push(id);
                id += 1;
            }
        }
        Source {
            src,
            t,
            tree,
            nodes,
            fixed,
        }
    }
    fn text(&self, i: u32) -> &'a str {
        self.t.text(self.src, i)
    }
    fn has_comment(&self, r: Range<u32>) -> bool {
        r.into_iter().any(|i| !self.t.comments_before(i).is_empty())
    }
    /// Indentation of the line at `at`.
    fn indent(&self, at: usize) -> &'a str {
        let line = &self.src[self.src[..at].rfind('\n').map_or(0, |i| i + 1)..at];
        &line[..line.len() - line.trim_start().len()]
    }

    /// What to compare: the names `use` brings in, the other tokens, and the comments that are not
    /// doc comments.
    fn meaning(&self, cfg: &Config) -> (Vec<String>, Vec<&'a str>, Vec<&'a str>) {
        let mut names = Vec::new();
        let mut skip = vec![false; self.t.len()];
        let mut scope = 0;
        for &id in &self.nodes {
            match self.tree.kind(id) {
                N::File | N::ItemList | N::Block => {
                    scope += 1;
                    for u in self.tree.children(id) {
                        if self.tree.kind(u) != N::Use || is_skipped(self.src, self.t, self.tree, u)
                        {
                            continue;
                        }
                        let n = self.tree.get(u);
                        skip[n.lo as usize..n.hi as usize].fill(true);
                        let tree = self.tree.child(u, N::UseTree).unwrap();
                        let head: Vec<_> = (n.lo..self.tree.get(tree).lo)
                            .map(|i| self.text(i))
                            .collect();
                        for p in self.paths(tree).unwrap_or_default() {
                            names.push(format!("{scope} {} {}", head.join(" "), p.join(" ")));
                        }
                    }
                }
                N::StructField if cfg.use_field_init_shorthand => {
                    if let Some(value) = self.shorthand(id) {
                        skip[value as usize - 1..=value as usize].fill(true);
                    }
                }
                _ => {}
            }
        }
        names.sort();
        names.dedup();
        let tokens = (0..self.t.len() as u32)
            .filter(|&i| !skip[i as usize])
            .map(|i| self.text(i));
        let doc = |k| matches!(k, CommentKind::OuterDoc | CommentKind::InnerDoc);
        let mut comments: Vec<_> = (self.t.comments.iter())
            .filter(|c| !doc(c.kind))
            .map(|c| &self.src[c.start as usize..c.end as usize])
            .collect();
        comments.sort();
        (names, tokens.collect(), comments)
    }

    // ---- Struct initializers ----
    /// For `a: a`, the token of the value.
    fn shorthand(&self, id: Id) -> Option<u32> {
        let v = self.tree.children(id).last()?;
        let (n, f) = (self.tree.get(v), self.tree.get(id));
        let i = n.lo;
        (n.kind == N::PathExpr
            && n.hi == i + 1
            && n.hi == f.hi
            && i >= f.lo + 2
            && matches!(self.t.list[i as usize].kind, T::Ident | T::RawIdent)
            && self.t.list[i as usize - 1].kind == T::Colon
            && self.text(i) == self.text(i - 2)
            && !self.has_comment(i - 1..i + 1))
            .then_some(i)
    }

    // ---- use ----
    fn uses(&self, parent: Id, cfg: &Config, edits: &mut Vec<(Range<usize>, String)>) {
        if cfg.group_imports == GroupImports::Preserve
            && cfg.imports_granularity == Granularity::Preserve
        {
            return;
        }
        let mut run = Vec::new();
        let mut next = 0;
        for id in self.tree.children(parent) {
            let n = self.tree.get(id);
            let is_use = n.kind == N::Use && !is_skipped(self.src, self.t, self.tree, id);
            if !is_use || n.lo != next || self.splits(n.lo, cfg) {
                self.finish(&mut run, cfg, edits);
            }
            if is_use {
                run.push(self.use_item(id, run.is_empty()));
                next = n.hi;
            }
        }
        self.finish(&mut run, cfg, edits);
    }
    /// The comments before token `i`, without those that belong to the previous line.
    fn own(&self, i: u32) -> Range<usize> {
        let r = self.t.comments_before(i);
        let tail = (r.clone())
            .take_while(|&c| self.t.comments[c].flags & NL == 0)
            .count();
        r.start + tail..r.end
    }
    /// Is the `use` starting at token `i` separate from the previous ones?
    fn splits(&self, i: u32, cfg: &Config) -> bool {
        let own = self.own(i);
        let c = &self.t.comments;
        let blank = self.t.list[i as usize].flags & BLANK != 0;
        if cfg.group_imports == GroupImports::Preserve {
            let above = !own.is_empty() && c[own.start].flags & BLANK != 0;
            return blank
                || above
                || own
                    .into_iter()
                    .any(|c| self.t.comments[c].kind != CommentKind::OuterDoc);
        }
        // A comment with a blank line after it is a heading for all the `use` items that follow
        !own.is_empty()
            && (blank
                || c[own.start + 1..own.end]
                    .iter()
                    .any(|c| c.flags & BLANK != 0))
    }
    fn use_item(&self, id: Id, first: bool) -> Use {
        let n = self.tree.get(id);
        let tree = self.tree.child(id, N::UseTree).unwrap();
        let mut own = self.own(n.lo);
        if first {
            // The first comment stays, as it may be a heading for the file or the list
            while own.start < own.end && self.t.comments[own.start].kind != CommentKind::OuterDoc {
                own.start += 1;
            }
        }
        let after = self.t.comments_before(n.hi);
        let tail = after.start..self.own(n.hi).start;
        let start = match own.is_empty() {
            true => self.t.list[n.lo as usize].start,
            false => self.t.comments[own.start].start,
        };
        let end = match tail.is_empty() {
            true => self.t.list[n.hi as usize - 1].end,
            false => self.t.comments[tail.end - 1].end,
        };
        let paths = self.paths(tree);
        let attr = self.tree.child(id, N::Attr).is_some();
        Use {
            text: start as usize..end as usize,
            fixed: attr
                || paths.is_none()
                || !own.is_empty()
                || !tail.is_empty()
                || self.has_comment(n.lo + 1..n.hi),
            vis: (self.tree.child(id, N::Vis)).map_or(String::new(), |v| {
                let v = self.tree.get(v);
                let r = self.t.list[v.lo as usize].start..self.t.list[v.hi as usize - 1].end;
                format!("{} ", &self.src[r.start as usize..r.end as usize])
            }),
            paths: paths.unwrap_or_default(),
        }
    }
    /// Expands a `use` tree to paths without braces, or `None` if it cannot be expanded.
    fn paths(&self, tree: Id) -> Option<Vec<Vec<String>>> {
        let mut out = Vec::new();
        self.collect(tree, &mut Vec::new(), "", &mut out)
            .then_some(out)
    }
    fn collect(
        &self,
        tree: Id,
        prefix: &mut Vec<String>,
        mut global: &'static str,
        out: &mut Vec<Vec<String>>,
    ) -> bool {
        let n = self.tree.get(tree);
        let group = self.tree.child(tree, N::UseGroup);
        let end = group.map_or(n.hi, |g| self.tree.get(g).lo);
        let depth = prefix.len();
        let mut i = n.lo;
        if self.t.list[i as usize].kind == T::Colon {
            global = "::";
            // `a::{::b}` parses, but expanding it gives a meaningless path
            if depth > 0 {
                return false;
            }
        }
        while i < end {
            match self.t.list[i as usize].kind {
                T::Colon => {}
                T::As => {
                    let last = prefix.last_mut().unwrap();
                    *last = format!("{last} as {}", self.text(i + 1));
                    i += 1;
                }
                _ => prefix.push(format!("{}{}", std::mem::take(&mut global), self.text(i))),
            }
            i += 1;
        }
        let ok = match group {
            None => {
                out.push(prefix.clone());
                true
            }
            Some(g) => {
                let mut items = self.tree.children(g).peekable();
                items.peek().is_some() && items.all(|x| self.collect(x, prefix, global, out))
            }
        };
        prefix.truncate(depth);
        ok
    }

    /// Groups and merges a run of `use` items and writes them back.
    fn finish(&self, run: &mut Vec<Use>, cfg: &Config, edits: &mut Vec<(Range<usize>, String)>) {
        let (Some(first), Some(last)) = (run.first(), run.last()) else {
            return;
        };
        let whole = first.text.start..last.text.end;
        let mut groups: [Vec<Item>; 3] = Default::default();
        for u in run.drain(..) {
            let original = || Item::Text(self.src[u.text.clone()].to_string());
            if u.fixed || cfg.imports_granularity == Granularity::Preserve {
                let mut g = u.paths.iter().map(|p| group(p, cfg));
                let one = g.next().unwrap_or(1);
                let g = if g.all(|x| x == one) { one } else { 1 };
                groups[g].push(original());
                continue;
            }
            for p in u.paths {
                add(&mut groups[group(&p, cfg)], &u.vis, p, cfg);
            }
        }
        let newline = format!("\n{}", self.indent(whole.start));
        let groups: Vec<String> = (groups.iter())
            .filter(|g| !g.is_empty())
            .map(|g| g.iter().map(Item::text).collect::<Vec<_>>().join(&newline))
            .collect();
        let out = groups.join(&format!("\n{newline}"));
        if out != self.src[whole.clone()] {
            edits.push((whole, out));
        }
    }

    // ---- Code in doc comments ----
    fn docs(&self, cfg: &Config, edits: &mut Vec<(Range<usize>, String)>) {
        let c = &self.t.comments;
        let mut i = 0;
        while i < c.len() {
            let start = i;
            i += 1;
            let line = |c: &lexer::Comment| {
                !c.block && matches!(c.kind, CommentKind::OuterDoc | CommentKind::InnerDoc)
            };
            if !line(&c[start]) {
                continue;
            }
            while i < c.len()
                && line(&c[i])
                && c[i].kind == c[start].kind
                && c[i].before == c[start].before
                && c[i].flags & (NL | BLANK) == NL
            {
                i += 1;
            }
            let at = self.fixed.partition_point(|r| r.end <= c[start].before);
            if !(self.fixed.get(at)).is_some_and(|r| r.contains(&c[start].before)) {
                self.doc(start..i, cfg, edits);
            }
        }
    }
    /// A run of `///` or `//!`.
    fn doc(&self, run: Range<usize>, cfg: &Config, edits: &mut Vec<(Range<usize>, String)>) {
        let comments = &self.t.comments[run];
        let range = |c: &lexer::Comment| c.start as usize..c.end as usize;
        let mark = &self.src[range(&comments[0])][..3];
        let indent = self.indent(range(&comments[0]).start);
        let line = |c| self.src[range(c)][3..].trim_end();
        let mut i = 0;
        while i < comments.len() {
            let open = line(&comments[i]);
            i += 1;
            let fence = open.trim_start();
            let space = &open[..open.len() - fence.len()];
            let Some(ch) = fence.chars().next().filter(|c| matches!(c, '`' | '~')) else {
                continue;
            };
            let info = fence.trim_start_matches(ch);
            let count = fence.len() - info.len();
            if count < 3 || info.contains('`') {
                continue;
            }
            let start = i;
            let closes = |l: &str| {
                let l = l.trim();
                l.len() >= count && l.chars().all(|c| c == ch)
            };
            while i < comments.len() && !closes(line(&comments[i])) {
                i += 1;
            }
            let body = &comments[start..i];
            i += 1;
            // Leave unclosed ones alone
            if i > comments.len() || body.is_empty() {
                continue;
            }
            let Some(edition) = rust_block(info, cfg.edition) else {
                continue;
            };
            let code: Option<Vec<&str>> = (body.iter())
                .map(|c| match line(c) {
                    l if l.trim().is_empty() => Some(""),
                    // Keep trailing whitespace in strings
                    _ => self.src[range(c)][3..]
                        .trim_end_matches('\r')
                        .strip_prefix(space),
                })
                .collect();
            let level = if cfg.hard_tabs { 1 } else { cfg.tab_spaces };
            let used = indent
                .chars()
                .map(|c| if c == '\t' { cfg.tab_spaces } else { 1 })
                .sum::<u32>()
                + 3
                + space.len() as u32;
            let inner = Config {
                edition,
                max_width: cfg.max_width.saturating_sub(used) + cfg.tab_spaces,
                ..cfg.clone()
            };
            let unit = if cfg.hard_tabs { "\t" } else { " " }.repeat(level as usize);
            let Some(new) = code.and_then(|c| format_code(&c, &unit, &inner)) else {
                continue;
            };
            let new: Vec<_> = (new.iter())
                .map(|l| match l.is_empty() {
                    true => mark.to_string(),
                    false => format!("{mark}{space}{l}"),
                })
                .collect();
            let new = new.join(&format!("\n{indent}"));
            let r = range(&body[0]).start..range(&body[body.len() - 1]).end;
            if new != self.src[r.clone()].replace('\r', "") {
                edits.push((r, new));
            }
        }
    }
}

/// The groups of `StdExternalCrate`: 0 standard, 1 external, 2 this crate.
fn group(path: &[String], cfg: &Config) -> usize {
    if cfg.group_imports != GroupImports::StdExternalCrate {
        return 0;
    }
    let first = path[0].split(' ').next().unwrap();
    match first.trim_start_matches("::") {
        "std" | "core" | "alloc" => 0,
        "crate" | "self" | "super" => 2,
        _ => 1,
    }
}

/// A `use` to be written back.
enum Item {
    Text(String),
    /// Visibility, common prefix, and the rest.
    Tree(String, Vec<String>, Node),
}

/// A tree that joins common prefixes.
#[derive(Default)]
struct Node {
    ends: Vec<String>,
    kids: Vec<(String, Node)>,
}

fn add(items: &mut Vec<Item>, vis: &str, mut path: Vec<String>, cfg: &Config) {
    let shared = match cfg.imports_granularity {
        Granularity::One => 0,
        Granularity::Crate => 1,
        Granularity::Module => (path.len() - 1).max(1),
        Granularity::Item | Granularity::Preserve => path.len(),
    };
    // `use a;` cannot be merged with `use a::b;`, as `a::{self}` only imports the type namespace
    let shared = match path.len() {
        1 if shared > 0 => 1,
        n if shared == n => n - 1,
        _ => shared,
    };
    let rest = path.split_off(shared);
    let single = rest.is_empty() || cfg.imports_granularity == Granularity::Item;
    let found = items.iter_mut().find_map(|i| match i {
        Item::Tree(v, p, n) if *v == vis && *p == path && n.is_empty() == rest.is_empty() => {
            Some(n)
        }
        _ => None,
    });
    match found {
        Some(n) if !single => n.insert(rest),
        // Two of the same
        Some(n) if n.ends == rest => {}
        _ => {
            let mut n = Node::default();
            if !rest.is_empty() {
                n.insert(rest);
            }
            items.push(Item::Tree(vis.to_string(), path, n));
        }
    }
}

impl Node {
    fn is_empty(&self) -> bool {
        self.ends.is_empty() && self.kids.is_empty()
    }
    fn insert(&mut self, path: Vec<String>) {
        let mut n = self;
        let last = path.len() - 1;
        for (i, s) in path.into_iter().enumerate() {
            if i == last {
                if !n.ends.contains(&s) {
                    n.ends.push(s);
                }
                return;
            }
            let at = n.kids.iter().position(|k| k.0 == s).unwrap_or_else(|| {
                n.kids.push((s, Node::default()));
                n.kids.len() - 1
            });
            n = &mut n.kids[at].1;
        }
    }
    fn text(&self) -> String {
        let kids = self.kids.iter().map(|(s, n)| format!("{s}::{}", n.text()));
        let all: Vec<_> = self.ends.iter().cloned().chain(kids).collect();
        match &all[..] {
            [one] if one != "self" && !one.starts_with("self as ") => one.clone(),
            _ => format!("{{{}}}", all.join(", ")),
        }
    }
}

impl Item {
    fn text(&self) -> String {
        match self {
            Item::Text(s) => s.clone(),
            Item::Tree(vis, path, rest) => {
                let mut path = path.clone();
                if !rest.is_empty() {
                    path.push(rest.text());
                }
                format!("{vis}use {};", path.join("::"))
            }
        }
    }
}

/// The edition of a code block that rustdoc runs as Rust.
fn rust_block(info: &str, default: Edition) -> Option<Edition> {
    let mut edition = default;
    for w in info.split([',', ' ', '\t']).filter(|w| !w.is_empty()) {
        match w {
            "rust" | "no_run" | "should_panic" => {}
            "edition2015" => edition = Edition::E2015,
            "edition2018" => edition = Edition::E2018,
            "edition2021" => edition = Edition::E2021,
            "edition2024" => edition = Edition::E2024,
            _ => return None,
        }
    }
    Some(edition)
}

/// Marks hidden lines (starting with `# `), which are comments while the code is formatted.
const HIDDEN: &str = "//#arf#";

/// Formats the text as statements, or `None` if that fails.
fn format_code(code: &[&str], unit: &str, cfg: &Config) -> Option<Vec<String>> {
    let mut lines = Vec::with_capacity(code.len());
    let mut hidden = 0;
    for l in code {
        let s = l.trim_start();
        if s.starts_with("##") || s.starts_with(HIDDEN) {
            return None;
        }
        if s == "#" || s.starts_with("# ") {
            hidden += 1;
            lines.push(format!("{HIDDEN}{l}"));
        } else {
            lines.push(l.to_string());
        }
    }
    // Indent the code, put it into a function, format, and undo that. Lines inside strings stay in
    // place.
    let text = lines.join("\n");
    let fixed = lines_in_strings(&text)?;
    let mut src = String::from("fn main() {\n");
    for (i, l) in lines.iter().enumerate() {
        if !fixed.contains(&i) && !l.is_empty() {
            src.push_str(unit);
        }
        src.push_str(l);
        src.push('\n');
    }
    src.push_str("}\n");
    let out = crate::format(&src, cfg).ok()?;
    let body = out.strip_prefix("fn main() {\n")?.strip_suffix("}\n")?;
    let fixed = lines_in_strings(body)?;
    let mut new = Vec::new();
    for (i, l) in body.lines().enumerate() {
        if fixed.contains(&i) || l.is_empty() {
            new.push(l.to_string());
        } else if let Some(original) = l.trim_start().strip_prefix(HIDDEN) {
            hidden -= 1;
            new.push(original.to_string());
        } else {
            new.push(l.strip_prefix(unit)?.to_string());
        }
    }
    (hidden == 0 && !new.is_empty()).then_some(new)
}

/// Lines that start inside a string.
fn lines_in_strings(text: &str) -> Option<std::collections::HashSet<usize>> {
    let t = lexer::lex(text).ok()?;
    let mut out = std::collections::HashSet::new();
    let (mut line, mut at) = (0, 0);
    for i in 0..t.len() {
        let (a, b) = (t.list[i].start as usize, t.list[i].end as usize);
        if !matches!(t.list[i].kind, T::Str | T::RawStr) || !text[a..b].contains('\n') {
            continue;
        }
        line += text[at..a].matches('\n').count();
        let n = text[a..b].matches('\n').count();
        out.extend(line + 1..=line + n);
        line += n;
        at = b;
    }
    Some(out)
}
