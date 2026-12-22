//! Sorting of `use`, `mod` and `extern crate`.

use super::*;
use crate::config::GroupImports;
use std::borrow::Cow;
use std::cmp::Ordering;

pub(super) enum Seg<'a> {
    /// `self`, `super` and `crate`, in this order.
    Key(u8, Option<&'a str>),
    Ident(Cow<'a, str>, Option<&'a str>),
    Glob,
    List(Vec<Vec<Seg<'a>>>),
}

#[derive(PartialEq)]
enum Chunk<'a> {
    Underscore,
    Str(&'a str),
    Num(&'a str),
}

fn chunk(s: &str) -> Option<(Chunk<'_>, &str)> {
    let c = *s.as_bytes().first()?;
    if c == b'_' {
        return Some((Chunk::Underscore, &s[1..]));
    }
    let digit = c.is_ascii_digit();
    let n = s
        .bytes()
        .position(|c| c == b'_' || c.is_ascii_digit() != digit)
        .unwrap_or(s.len());
    Some((
        if digit {
            Chunk::Num(&s[..n])
        } else {
            Chunk::Str(&s[..n])
        },
        &s[n..],
    ))
}

/// The version sort of the style guide.
fn version_cmp(mut a: &str, mut b: &str) -> Ordering {
    use Chunk::*;
    let mut zeros = Ordering::Equal;
    loop {
        let (x, y) = match (chunk(a), chunk(b)) {
            (None, None) => return zeros,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some((x, ra)), Some((y, rb))) => {
                (a, b) = (ra, rb);
                (x, y)
            }
        };
        let o = match (x, y) {
            (Underscore, Underscore) => Ordering::Equal,
            (Underscore, _) => Ordering::Less,
            (_, Underscore) => Ordering::Greater,
            (Num(x), Num(y)) => {
                let (s, t) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                if zeros == Ordering::Equal {
                    zeros = (y.len() - t.len()).cmp(&(x.len() - s.len()));
                }
                s.len().cmp(&t.len()).then(s.cmp(t))
            }
            (Str(x) | Num(x), Str(y) | Num(y)) => x.cmp(y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
}

fn bare(s: &str) -> &str {
    s.trim_start_matches("r#")
}

/// `new`: the order since 2024.
fn seg_cmp(a: &Seg, b: &Seg, new: bool, alias: bool) -> Ordering {
    use Seg::*;
    let name = |a: &str, b: &str| {
        if new {
            version_cmp(bare(a), bare(b))
        } else {
            a.cmp(b)
        }
    };
    let aliases = |a: &Option<&str>, b: &Option<&str>| match (a, b) {
        _ if !alias => Ordering::Equal,
        (Some(a), Some(b)) => name(a, b),
        _ => a.cmp(b),
    };
    match (a, b) {
        (Key(a, x), Key(b, y)) => a.cmp(b).then_with(|| aliases(x, y)),
        (Key(..), _) => Ordering::Less,
        (_, Key(..)) => Ordering::Greater,
        (Ident(a, x), Ident(b, y)) => {
            // Until 2021, snake_case < CamelCase < UPPER_SNAKE_CASE
            let class = |s: &str| {
                let upper = s
                    .chars()
                    .all(|c| c.is_uppercase() || c == '_' || c.is_numeric());
                (upper, s.starts_with(char::is_uppercase))
            };
            let o = if new {
                Ordering::Equal
            } else {
                class(a).cmp(&class(b))
            };
            o.then_with(|| name(a, b)).then_with(|| aliases(x, y))
        }
        (Ident(..), _) => Ordering::Less,
        (_, Ident(..)) => Ordering::Greater,
        (Glob, Glob) => Ordering::Equal,
        (Glob, _) => Ordering::Less,
        (_, Glob) => Ordering::Greater,
        (List(a), List(b)) => {
            for (a, b) in a.iter().zip(b) {
                let o = path_cmp(a, b, new);
                if o != Ordering::Equal {
                    return o;
                }
            }
            a.len().cmp(&b.len())
        }
    }
}
fn path_cmp(a: &[Seg], b: &[Seg], new: bool) -> Ordering {
    for (a, b) in a.iter().zip(b) {
        let o = seg_cmp(a, b, new, true);
        // If only the aliases differ, the shorter path goes first
        if o != Ordering::Equal && seg_cmp(a, b, new, false) != Ordering::Equal {
            return o;
        }
    }
    a.len().cmp(&b.len())
}

impl<'a> Fmt<'a> {
    /// What to compare for a `use` tree. `{a}` is unwrapped, and lists are sorted already.
    pub(super) fn use_key(&self, id: Id) -> Vec<Seg<'a>> {
        let mut v = Vec::new();
        let (mut i, hi) = (self.lo(id), self.hi(id));
        let group = self.child(id, N::UseGroup);
        let end = group.map_or(hi, |g| self.lo(g));
        let mut global = false;
        while i < end {
            let alias = |f: &Self| (i + 2 < end && f.tk(i + 1) == T::As).then(|| f.text(i + 2));
            let a = alias(self);
            match self.tk(i) {
                T::Colon => {
                    global |= i == self.lo(id);
                    i += 1;
                    continue;
                }
                T::SelfLower => v.push(Seg::Key(0, a)),
                T::Super => v.push(Seg::Key(1, a)),
                T::Crate => v.push(Seg::Key(2, a)),
                T::Star => v.push(Seg::Glob),
                _ => {
                    let g = std::mem::take(&mut global) && self.cfg.edition >= Edition::E2018;
                    let name = self.text(i);
                    let name = if g {
                        Cow::Owned(format!("::{name}"))
                    } else {
                        Cow::Borrowed(name)
                    };
                    v.push(Seg::Ident(name, a));
                }
            }
            i += if a.is_some() { 3 } else { 1 };
        }
        if let Some(g) = group {
            let items = self.kids(g);
            if self.is_sole(g, &items) {
                v.extend(self.use_key(items[0]));
            } else {
                let mut l: Vec<_> = items.iter().map(|&x| self.use_key(x)).collect();
                l.sort_by(|a, b| path_cmp(a, b, self.style(Edition::E2024)));
                v.push(Seg::List(l));
            }
        } else if v.len() > 1 && matches!(v[v.len() - 1], Seg::Key(0, None)) {
            // `a::self` is the same as `a`
            v.pop();
        }
        v
    }
    /// Is this a list of one item whose braces can go?
    pub(super) fn is_sole(&self, group: Id, items: &[Id]) -> bool {
        items.len() == 1
            && self.tk(self.lo(items[0])) != T::SelfLower
            // `a::{::b}`
            && !(self.tk(self.lo(items[0])) == T::Colon && self.tk(self.lo(group) - 1) == T::Colon)
            && !self.comments_in(self.lo(group), self.hi(group))
    }
    pub(super) fn sort_uses(&self, items: &[Id]) -> Vec<usize> {
        let keys: Vec<_> = items.iter().map(|&x| self.use_key(x)).collect();
        let mut v: Vec<usize> = (0..items.len()).collect();
        v.sort_by(|&a, &b| path_cmp(&keys[a], &keys[b], self.style(Edition::E2024)));
        v
    }

    /// The kind of a declaration that may be sorted.
    fn sortable(&self, id: Id) -> Option<N> {
        let k = self.k(id);
        let ok = matches!(k, N::Use | N::ExternCrate)
            || k == N::Mod && self.child(id, N::ItemList).is_none();
        let attr = |c: Id| {
            self.k(c) == N::Attr && (self.lo(c)..self.hi(c)).any(|i| self.text(i) == "macro_use")
        };
        (ok && !self.is_skipped(id) && !self.tree.children(id).any(attr)).then_some(k)
    }
    /// The new order of the declarations from `items[i]` on that are sorted together, or None if
    /// they are in order.
    pub(super) fn sort_run(&self, items: &[Id]) -> Option<Vec<usize>> {
        let k = self.sortable(items[0])?;
        let mut n = 1;
        while n < items.len() && self.sortable(items[n]) == Some(k) {
            let lo = self.lo(items[n]);
            // On the line of the previous one or the next line. Only doc comments may be in
            // between, but
            // when `use` items are grouped, the comments right before them move along.
            let regroup = k == N::Use && self.cfg.group_imports != GroupImports::Preserve;
            let close = self.t.list[lo as usize].flags & BLANK == 0
                && self.t.comments_before(lo).all(|c| {
                    let c = &self.t.comments[c];
                    c.flags & BLANK == 0
                        && (c.flags & NL == 0 || c.kind == CommentKind::OuterDoc || regroup)
                });
            if !close {
                break;
            }
            n += 1;
        }
        if n == 1 {
            return None;
        }
        let items = &items[..n];
        let v = if k == N::Use {
            let trees: Few<Id> = items
                .iter()
                .map(|&x| self.child(x, N::UseTree).unwrap())
                .collect();
            self.sort_uses(&trees)
        } else {
            // The name is the last token. `extern crate a as b` compares a, then b.
            let key = |x: Id| {
                let at = self.hi(x) - 2;
                let named = self.tk(at - 1) == T::As;
                let first = if named { at - 2 } else { at };
                (bare(self.text(first)), named.then(|| bare(self.text(at))))
            };
            let mut v: Vec<usize> = (0..n).collect();
            v.sort_by_key(|&i| key(items[i]));
            v
        };
        (!v.is_sorted()).then_some(v)
    }
}
