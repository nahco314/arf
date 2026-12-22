//! Safety check of the output. Runs before anything is written, on every file.

use crate::ir::{Printed, trim_comment};
use crate::lexer::{Error, T, Tokens};

#[cold]
fn fail<X>(at: u32, msg: &str) -> Result<X, Error> {
    Err(Error {
        offset: at,
        msg: format!("internal error: {msg}; the file is left unchanged"),
    })
}

/// Punctuation that the rules may add or drop.
fn optional(k: T) -> bool {
    matches!(
        k,
        T::Comma
            | T::Semi
            | T::LParen
            | T::RParen
            | T::LBrace
            | T::RBrace
            | T::Pipe
            | T::Colon
            | T::Lt
            | T::Gt
    )
}
fn optional_byte(c: u8) -> bool {
    matches!(
        c,
        b',' | b';' | b'(' | b')' | b'{' | b'}' | b'|' | b':' | b'<' | b'>'
    )
}

/// Is `i` part of the `)] #[derive(` between two merged derives?
fn joins_derives(src: &str, t: &Tokens, i: u32) -> bool {
    const JOIN: [&str; 6] = [")", "]", "#", "[", "derive", "("];
    (0..6).any(|k| {
        i >= k
            && i - k + 6 <= t.len() as u32
            && (0..6).all(|n| t.text(src, i - k + n) == JOIN[n as usize])
    })
}

pub fn check(src: &str, t: &Tokens, p: &Printed, reordered: &[(u32, u32)]) -> Result<(), Error> {
    // 1. Every input token and comment was printed exactly once.
    let mut seen = vec![false; t.len()];
    let mut prev = 0;
    for &i in &p.toks {
        if i == u32::MAX {
            continue;
        }
        if std::mem::replace(&mut seen[i as usize], true) {
            return fail(t.list[i as usize].start, "a token was duplicated");
        }
        if i < prev && !reordered.iter().any(|&(a, b)| a <= i && prev < b) {
            return fail(t.list[i as usize].start, "tokens were reordered");
        }
        prev = i;
    }
    for (i, _) in seen[..t.len() - 1].iter().enumerate().filter(|s| !s.1) {
        // A `where` without predicates is dropped.
        let empty_where =
            t.list[i].kind == T::Where && matches!(t.list[i + 1].kind, T::LBrace | T::Semi | T::Eq);
        if !optional(t.list[i].kind) && !empty_where && !joins_derives(src, t, i as u32) {
            return fail(t.list[i].start, "a token was lost");
        }
    }
    let mut seen = vec![false; t.comments.len()];
    for &c in &p.comments {
        if std::mem::replace(&mut seen[c as usize], true) {
            return fail(t.comments[c as usize].start, "a comment was duplicated");
        }
    }
    if let Some(c) = seen.iter().position(|s| !s) {
        return fail(t.comments[c].start, "a comment was lost");
    }
    // 2. The output reads back as exactly those tokens and comments.
    reads_back(src, t, p)
}

/// Lexes the output, guided by the tokens it should consist of. A lexer always takes the longest
/// token, so at each position it is enough to compare the text and to check that what
/// follows cannot extend it.
fn reads_back(src: &str, t: &Tokens, p: &Printed) -> Result<(), Error> {
    let out = p.text.as_bytes();
    let mut comments = p.comments.iter();
    let mut pos = 0;
    let mut k = 0;
    // Where the output is like the input: the range in the input, and the distance.
    let mut same = (0..0, 0);
    while let Some(&i) = p.toks.get(k) {
        k += 1;
        if i == u32::MAX {
            // Added punctuation. It is skipped below, where nothing else is allowed.
            continue;
        }
        let want = t.text(src, i).as_bytes();
        let end = pos;
        let len = loop {
            let c = out.get(pos).copied().unwrap_or(0);
            if c == b' ' || c == b'\n' {
                pos += 1;
            } else if c == b'/' && matches!(out.get(pos + 1), Some(b'/' | b'*')) {
                pos = comment(src, t, out, pos, comments.next())?;
            } else if c == want[0]
                && let Some(n) = prefix(&out[pos..], want)
            {
                break n;
            } else if optional_byte(c) || matches!(c, b'\t' | b'\r') {
                pos += 1;
            } else {
                return fail(
                    t.list[i as usize].start,
                    "the output differs from the input",
                );
            }
        };
        // Operators such as `+=` stay together.
        if pos != end && i > 0 && t.is_glued(i - 1) {
            return fail(t.list[i as usize].start, "an operator was split");
        }
        // Usually the output goes on like the input. The same bytes, read from the start of the same
        // token, are the same tokens and comments.
        let at = t.list[i as usize].start as usize;
        let shift = at.wrapping_sub(pos);
        if !same.0.contains(&at) || same.1 != shift {
            let n = common(&out[pos..], &src.as_bytes()[at..]);
            same = (at..at + n, shift);
        }
        let (mut last, mut next) = (i as usize, k);
        for j in i as usize + 1..t.len() {
            // `merges` looks at two more bytes.
            if t.list[j].end as usize + 2 > same.0.end {
                break;
            }
            while p.toks.get(next) == Some(&u32::MAX) {
                next += 1;
            }
            if p.toks.get(next) == Some(&(j as u32)) {
                next += 1;
                (last, k) = (j, next);
            } else if !optional(t.list[j].kind) {
                break;
            }
        }
        if last > i as usize {
            let mut passed = t.comments.partition_point(|c| c.before <= i);
            while t
                .comments
                .get(passed)
                .is_some_and(|c| c.before as usize <= last)
            {
                if comments.next() != Some(&(passed as u32)) {
                    return fail(t.comments[passed].start, "a comment was swallowed");
                }
                passed += 1;
            }
            pos += t.list[last].end as usize - at;
            continue;
        }
        pos += len;
        if let Some(&next) = out.get(pos)
            && !matches!(next, b' ' | b'\n' | b',' | b';' | b'(' | b')')
            && merges(src, t, i, next, out.get(pos + 1).copied().unwrap_or(0))
        {
            return fail(t.list[i as usize].start, "two tokens were merged");
        }
    }
    while let Some(&c) = out.get(pos) {
        if c == b'/' && matches!(out.get(pos + 1), Some(b'/' | b'*')) {
            pos = comment(src, t, out, pos, comments.next())?;
        } else if optional_byte(c) || c.is_ascii_whitespace() {
            pos += 1;
        } else {
            return fail(0, "the output has extra tokens");
        }
    }
    match comments.next() {
        Some(&c) => fail(t.comments[c as usize].start, "a comment was swallowed"),
        None => Ok(()),
    }
}

/// Length of the common start.
fn common(a: &[u8], b: &[u8]) -> usize {
    const N: usize = 32;
    let (x, y) = (a.chunks_exact(N), b.chunks_exact(N));
    let n = N * x.zip(y).take_while(|(x, y)| x == y).count();
    n + a[n..]
        .iter()
        .zip(&b[n..])
        .take_while(|(x, y)| x == y)
        .count()
}

/// Length of `want` at the start of `out`. Text moved within a CRLF file may lose `\r`.
#[inline]
fn prefix(out: &[u8], want: &[u8]) -> Option<usize> {
    if out.starts_with(want) {
        return Some(want.len());
    }
    if !want.contains(&b'\r') {
        return None;
    }
    same_except(out, want, |c| c == b'\r')
}
/// Compares `want` with the start of `out`, ignoring some bytes. Returns the length in `out`.
fn same_except(out: &[u8], want: &[u8], ignore: impl Fn(u8) -> bool) -> Option<usize> {
    let mut n = 0;
    for &c in want.iter().filter(|&&c| !ignore(c)) {
        while ignore(*out.get(n)?) {
            n += 1;
        }
        if out[n] != c {
            return None;
        }
        n += 1;
    }
    Some(n)
}

/// Would a lexer read token `i` differently when it is followed by `next` and `after`?
fn merges(src: &str, t: &Tokens, i: u32, next: u8, after: u8) -> bool {
    let i = i as usize;
    let text = t.text(src, i as u32).as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    // Followed by the same byte in the input.
    let same = src.as_bytes().get(t.list[i].end as usize) == Some(&next);
    match t.list[i].kind {
        T::Int if next == b'.' => {
            // `1.` is a float, but not in `x.1.y`.
            let field = i > 0 && t.list[i - 1].kind == T::Dot;
            !field && after != b'.' && (after.is_ascii_digit() || !word(after))
        }
        T::Float if next == b'.' => text.ends_with(b"."),
        T::Lifetime => word(next) || next == b'\'' || next == b'#' && !same,
        T::Ident if matches!(next, b'"' | b'\'' | b'#') => {
            matches!(text, b"r" | b"b" | b"c" | b"br" | b"cr") && !same
        }
        T::Dollar | T::Str | T::RawStr | T::Char => word(next),
        // Two operators must not become one.
        T::Colon => next == b':' && !same,
        T::Minus | T::Eq if next == b'>' => !same,
        T::Dot if next == b'.' => !same,
        _ => word(next) && word(text[text.len() - 1]),
    }
}

/// Reads comment `c` at `pos` and returns the position after it.
fn comment(src: &str, t: &Tokens, out: &[u8], pos: usize, c: Option<&u32>) -> Result<usize, Error> {
    let Some(&c) = c else {
        return fail(0, "the output has an extra comment");
    };
    let c = &t.comments[c as usize];
    let want = trim_comment(&src[c.start as usize..c.end as usize], c.kind).as_bytes();
    let rest = &out[pos..];
    let len = if rest.starts_with(want) {
        Some(want.len())
    } else if c.block {
        // Lines were reindented.
        same_except(rest, want, |c| c.is_ascii_whitespace())
    } else {
        None
    };
    let Some(len) = len else {
        return fail(c.start, "a comment changed");
    };
    let line = rest[len..].iter().take_while(|&&c| c != b'\n');
    if !c.block && line.into_iter().any(|c| !c.is_ascii_whitespace()) {
        return fail(c.start, "a line comment swallowed a token");
    }
    Ok(pos + len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    /// Pretends that `out` was printed for `src` with its tokens and comments in order.
    fn ok(src: &str, out: &str) -> bool {
        let t = lex(src).unwrap();
        let p = Printed {
            text: out.into(),
            toks: (0..t.len() as u32 - 1).collect(),
            comments: (0..t.comments.len() as u32).collect(),
        };
        check(src, &t, &p, &[]).is_ok()
    }

    #[test]
    fn accepts() {
        for (a, b) in [
            ("f(a,b)", "f(\n    a,\n    b,\n)"),
            ("a+=1 ; // x \n b", "a += 1; // x\nb"),
            ("x.0 .0", "x.0.0"),
            ("1..2", "1..2"),
            ("a /* b\n c */ d", "a /* b\n        c */ d"),
            ("\"a\r\nb\"", "\"a\nb\""),
            ("'a 'b' r\"x\" 1.0", "'a 'b' r\"x\" 1.0"),
            ("$ x : $y", "$ x: $y"),
        ] {
            assert!(ok(a, b), "{a:?} {b:?}");
        }
    }
    #[test]
    fn rejects() {
        for (a, b) in [
            ("a b", "ab"),
            ("a b", "a c"),
            ("a b", "a"),
            ("a", "a b"),
            ("a += 1", "a + = 1"),
            ("a / / b", "a // b"),
            ("a / * b", "a /* b"),
            ("1 .f", "1f"),
            ("1 . 2", "1.2"),
            ("1. ..2", "1...2"),
            ("r \"a\"", "r\"a\""),
            ("'a 'b", "'a'b"),
            ("$ x", "$x"),
            ("a::{::b}", "a::::b"),
            ("a // x\nb", "a // x b"),
            ("a // x\nb", "a // y\nb"),
            ("a // x\nb", "a\nb"),
            ("\"a\" b", "\"a\"b"),
            ("a /* b */ c", "a /* x */ c"),
        ] {
            assert!(!ok(a, b), "{a:?} {b:?}");
        }
    }
}
