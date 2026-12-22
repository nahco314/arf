//! The lexer. Whitespace is folded into `flags` instead of becoming tokens, and comments go to a
//! separate list.

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
#[rustfmt::skip]
pub enum T {
    Eof, Ident, RawIdent, MacroVar, Lifetime, Int, Float, Str, RawStr, Char,
    // Punctuation is one character each. JOINT tells whether it touches the next token.
    LParen, RParen, LBrace, RBrace, LBrack, RBrack,
    Semi, Comma, Dot, Colon, Eq, Bang, Lt, Gt, Minus, Plus, Star, Slash, Percent,
    Caret, Amp, Pipe, At, Hash, Question, Dollar, Tilde, Backslash, Underscore,
    // Keywords
    As, Break, Const, Continue, Crate, Else, Enum, Extern, False, Fn, For, If, Impl, In,
    Let, Loop, Match, Mod, Move, Mut, Pub, Ref, Return, SelfLower, SelfUpper, Static,
    Struct, Super, Trait, True, Type, Unsafe, Use, Where, While, Async, Await, Dyn,
}

/// There is a line break before.
pub const NL: u8 = 1;
/// There is a blank line before (after the last comment, if there are comments).
pub const BLANK: u8 = 2;
/// There is a comment before.
pub const COMMENT: u8 = 4;
/// The next token follows without a gap.
pub const JOINT: u8 = 8;
/// A string literal that spans lines.
pub const TALL: u8 = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CommentKind {
    Line,
    Block,
    /// `///` and `/** */`
    OuterDoc,
    /// `//!` and `/*! */`
    InnerDoc,
}

#[derive(Clone, Copy, Debug)]
pub struct Comment {
    pub start: u32,
    pub end: u32,
    /// The token right after the comment.
    pub before: u32,
    pub kind: CommentKind,
    pub block: bool,
    /// `NL` and `BLANK` mean the same as for tokens.
    pub flags: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub offset: u32,
    pub msg: String,
}

#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub start: u32,
    pub end: u32,
    /// The matching bracket, or 0 for anything else.
    pub pair: u32,
    pub kind: T,
    pub flags: u8,
}

#[derive(Default)]
pub struct Tokens {
    pub list: Vec<Token>,
    pub comments: Vec<Comment>,
    /// End of the `#!` line or the frontmatter.
    pub prologue: u32,
    /// Is the whole source ASCII?
    pub ascii: bool,
    /// Is there a carriage return anywhere in the source?
    pub has_cr: bool,
    /// Is there a `<-` that is not in a comment or a string?
    pub has_larrow: bool,
}

impl Tokens {
    fn clear(&mut self) {
        self.list.clear();
        self.comments.clear();
        self.prologue = 0;
        self.has_larrow = false;
    }
    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.len() <= 1
    }
    pub fn text<'a>(&self, src: &'a str, i: u32) -> &'a str {
        let t = &self.list[i as usize];
        &src[t.start as usize..t.end as usize]
    }
    /// In 2015, `async` and `await` are identifiers.
    pub fn demote_async(&mut self) {
        use T::*;
        for i in 0..self.list.len() - 1 {
            let next = self.list[i + 1].kind;
            if self.list[i].kind == Await
                || self.list[i].kind == Async
                    && !matches!(next, Fn | Unsafe | Extern | LBrace | Move | Pipe)
            {
                self.list[i].kind = Ident;
            }
        }
    }
    /// Do `i` and the next token form one operator that must not be split?
    /// Leaves out `&&`, `||` and `>=`, which may be split in some places.
    pub fn is_glued(&self, i: u32) -> bool {
        use T::*;
        let i = i as usize;
        self.list[i].flags & JOINT != 0
            && match (self.list[i].kind, self.list[i + 1].kind) {
                (
                    Eq | Plus | Minus | Star | Slash | Percent | Caret | Amp | Pipe | Bang
                    | Lt | Dot,
                    Eq,
                ) => true,
                (Eq | Minus, Gt) | (Dot, Dot) => true,
                (Colon, Colon) => {
                    self.list[i + 1].flags & JOINT == 0 || self.list[i + 2].kind != Colon
                }
                _ => false,
            }
    }
    pub fn is_larrow(&self, i: u32) -> bool {
        let i = i as usize;
        self.list[i].kind == T::Lt
            && self.list[i].flags & JOINT != 0
            && self.list[i + 1].kind == T::Minus
    }
    /// The comments right before token `i`.
    pub fn comments_before(&self, i: u32) -> std::ops::Range<usize> {
        if self.list[i as usize].flags & COMMENT == 0 {
            return 0..0;
        }
        let lo = self.comments.partition_point(|c| c.before < i);
        let len = self.comments[lo..]
            .iter()
            .take_while(|c| c.before == i)
            .count();
        lo..lo + len
    }
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}
fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric() || (!c.is_ascii() && is_other_continue(c))
}
/// Loosely accepts XID_Continue characters that `is_alphanumeric` lacks, such as combining marks.
fn is_other_continue(c: char) -> bool {
    !c.is_whitespace()
        && !c.is_control()
        && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}')
}

const ID: u8 = 1;
const DIGIT: u8 = 2;
static CLASS: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let c = i as u8;
        if c.is_ascii_alphabetic() || c == b'_' {
            t[i] = ID;
        } else if c.is_ascii_digit() {
            t[i] = ID | DIGIT;
        }
        i += 1;
    }
    t
};

#[rustfmt::skip]
const KEYWORDS: [(&[u8], T); 38] = [
    (b"as", T::As),
    (b"break", T::Break),
    (b"const", T::Const),
    (b"continue", T::Continue),
    (b"crate", T::Crate),
    (b"else", T::Else),
    (b"enum", T::Enum),
    (b"extern", T::Extern),
    (b"false", T::False),
    (b"fn", T::Fn),
    (b"for", T::For),
    (b"if", T::If),
    (b"impl", T::Impl),
    (b"in", T::In),
    (b"let", T::Let),
    (b"loop", T::Loop),
    (b"match", T::Match),
    (b"mod", T::Mod),
    (b"move", T::Move),
    (b"mut", T::Mut),
    (b"pub", T::Pub),
    (b"ref", T::Ref),
    (b"return", T::Return),
    (b"self", T::SelfLower),
    (b"Self", T::SelfUpper),
    (b"static", T::Static),
    (b"struct", T::Struct),
    (b"super", T::Super),
    (b"trait", T::Trait),
    (b"true", T::True),
    (b"type", T::Type),
    (b"unsafe", T::Unsafe),
    (b"use", T::Use),
    (b"where", T::Where),
    (b"while", T::While),
    (b"async", T::Async),
    (b"await", T::Await),
    (b"dyn", T::Dyn),
];
/// Finds a perfect place in `KEYWORD_AT` for every keyword.
const KEYWORD_HASH: u64 = 0x1622bd795fec898f;
static KEYWORD_AT: [(u64, T); 128] = {
    let mut t = [(0, T::Ident); 128];
    let mut i = 0;
    while i < KEYWORDS.len() {
        let (s, kind) = KEYWORDS[i];
        let mut word = 0;
        let mut k = 0;
        while k < s.len() {
            word |= (s[k] as u64) << (8 * k);
            k += 1;
        }
        let at = (word.wrapping_mul(KEYWORD_HASH) >> 57) as usize;
        assert!(t[at].0 == 0);
        t[at] = (word, kind);
        i += 1;
    }
    t
};
/// The kind of the word `b[lo..hi]`.
#[inline]
fn keyword(b: &[u8], lo: usize, hi: usize) -> T {
    let n = hi - lo;
    if n > 8 {
        return T::Ident;
    }
    if n == 1 {
        return if b[lo] == b'_' {
            T::Underscore
        } else {
            T::Ident
        };
    }
    let word = match b[lo..].first_chunk::<8>() {
        Some(x) => u64::from_le_bytes(*x) & (u64::MAX >> (64 - 8 * n)),
        None => b[lo..hi].iter().rev().fold(0, |w, &c| w << 8 | c as u64),
    };
    let (key, kind) = KEYWORD_AT[(word.wrapping_mul(KEYWORD_HASH) >> 57) as usize];
    if key == word { kind } else { T::Ident }
}

/// The tokens that are always a single character.
static PUNCTUATION: [T; 128] = {
    let mut t = [T::Eof; 128];
    let list = [
        (b';', T::Semi),
        (b',', T::Comma),
        (b'.', T::Dot),
        (b':', T::Colon),
        (b'=', T::Eq),
        (b'!', T::Bang),
        (b'<', T::Lt),
        (b'>', T::Gt),
        (b'-', T::Minus),
        (b'+', T::Plus),
        (b'*', T::Star),
        (b'/', T::Slash),
        (b'%', T::Percent),
        (b'^', T::Caret),
        (b'&', T::Amp),
        (b'|', T::Pipe),
        (b'@', T::At),
        (b'#', T::Hash),
        (b'?', T::Question),
        (b'~', T::Tilde),
        (b'\\', T::Backslash),
    ];
    let mut i = 0;
    while i < list.len() {
        t[list[i].0 as usize] = list[i].1;
        i += 1;
    }
    t
};

struct Lexer<'a> {
    src: &'a str,
    b: &'a [u8],
    pos: usize,
    out: &'a mut Tokens,
    open: Vec<u32>,
}

type R<X> = Result<X, Error>;

fn err<X>(offset: usize, msg: impl Into<String>) -> R<X> {
    Err(Error {
        offset: offset as u32,
        msg: msg.into(),
    })
}

pub fn lex(src: &str) -> R<Tokens> {
    let mut t = Tokens::default();
    lex_into(src, &mut t)?;
    Ok(t)
}
/// Like `lex`, reusing the memory of `out`.
pub fn lex_into(src: &str, out: &mut Tokens) -> R<()> {
    out.clear();
    if src.len() > u32::MAX as usize / 2 {
        return err(0, "file is too large");
    }
    let mut lx = Lexer {
        src,
        b: src.as_bytes(),
        pos: 0,
        out,
        open: Vec::new(),
    };
    lx.out.list.reserve(src.len() / 4 + 16);
    let any = lx.b.chunks(64).fold((0, false), |(all, cr), x| {
        let (a, c) = x
            .iter()
            .fold((0, false), |(a, c), &b| (a | b, c | (b == b'\r')));
        (all | a, cr | c)
    });
    lx.out.ascii = any.0 < 0x80;
    lx.out.has_cr = any.1;
    lx.prologue()?;
    lx.run()
}

impl<'a> Lexer<'a> {
    #[inline]
    fn at(&self, i: usize) -> u8 {
        self.b.get(i).copied().unwrap_or(0)
    }
    fn line_end(&self, from: usize) -> usize {
        let mut at = from;
        // The compiler turns this into a comparison of 16 bytes at once.
        while let Some(x) = self.b.get(at..at + 16)
            && !x.iter().fold(false, |y, &c| y | (c == b'\n'))
        {
            at += 16;
        }
        self.b[at..]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(self.b.len(), |n| at + n)
    }

    /// Skips the `#!` line and the frontmatter.
    fn prologue(&mut self) -> R<()> {
        if self.b.starts_with(b"#!") {
            // `#![attr]` is an attribute, even with spaces or comments in between.
            let mut rest = self.src[2..].trim_start();
            while rest.starts_with("//") {
                rest = rest.split_once('\n').map_or("", |(_, r)| r).trim_start();
            }
            if !rest.starts_with('[') && !rest.starts_with("/*") {
                self.pos = self.line_end(0);
            }
        }
        let mut p = self.pos;
        while self.at(p).is_ascii_whitespace() {
            p += 1;
        }
        if self.b[p..].starts_with(b"---") && (p == 0 || self.at(p - 1) == b'\n') {
            let dashes = self.b[p..].iter().take_while(|&&c| c == b'-').count();
            let fence = &self.src[p..p + dashes];
            let mut q = self.line_end(p);
            loop {
                if q >= self.b.len() {
                    return err(p, "unclosed frontmatter");
                }
                let e = self.line_end(q + 1);
                if self.src[q + 1..e].trim_end() == fence {
                    self.pos = e;
                    break;
                }
                q = e;
            }
        }
        self.out.prologue = self.pos as u32;
        Ok(())
    }

    #[inline]
    fn push(&mut self, kind: T, flags: u8, start: usize) {
        self.out.list.push(Token {
            start: start as u32,
            end: self.pos as u32,
            pair: 0,
            kind,
            flags,
        });
    }

    fn run(&mut self) -> R<()> {
        loop {
            // Usually there is one space or nothing.
            let mut flags = 0;
            if self.at(self.pos) == b' ' {
                self.pos += 1;
            } else if let Some(t) = self.out.list.last_mut() {
                t.flags |= JOINT;
            }
            let c = self.at(self.pos);
            if c <= b' ' || c == b'/' || c >= 0x80 {
                let gap = self.pos;
                flags = self.gap()?;
                if gap != self.pos
                    && let Some(t) = self.out.list.last_mut()
                {
                    t.flags &= !JOINT;
                }
                if self.pos >= self.b.len() {
                    self.push(T::Eof, flags, self.pos);
                    if let Some(&o) = self.open.last() {
                        return err(
                            self.out.list[o as usize].start as usize,
                            "unclosed delimiter",
                        );
                    }
                    return Ok(());
                }
            }
            self.token(flags)?;
        }
    }
    /// Skips whitespace and comments. Returns the flags of the token after them.
    fn gap(&mut self) -> R<u8> {
        let mut flags = 0u8;
        let mut nls = 0u32;
        loop {
            match self.at(self.pos) {
                b'\n' => {
                    nls += 1;
                    self.pos += 1;
                    while self.b[self.pos..].starts_with(b"    ") {
                        self.pos += 4;
                    }
                }
                b' ' | b'\t' | b'\r' | 0x0b | 0x0c => self.pos += 1,
                b'/' if matches!(self.at(self.pos + 1), b'/' | b'*') => {
                    let mut cf = 0;
                    if nls > 0 || self.pos == 0 {
                        cf |= NL;
                    }
                    if nls > 1 {
                        cf |= BLANK;
                    }
                    nls = 0;
                    self.comment(cf)?;
                    flags |= COMMENT;
                }
                0xc2 | 0xe2 => {
                    // U+0085, U+200E, U+200F, U+2028, U+2029
                    let c = self.src[self.pos..].chars().next().unwrap();
                    if matches!(
                        c,
                        '\u{85}' | '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}'
                    ) {
                        self.pos += c.len_utf8();
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        if nls > 0 {
            flags |= NL;
        }
        if nls > 1 {
            flags |= BLANK;
        }
        Ok(flags)
    }

    fn comment(&mut self, flags: u8) -> R<()> {
        let start = self.pos;
        let block = self.at(start + 1) == b'*';
        let kind;
        if block {
            let mut depth = 1;
            let mut p = start + 2;
            while depth > 0 {
                if p >= self.b.len() {
                    return err(start, "unterminated block comment");
                }
                match (self.b[p], self.at(p + 1)) {
                    (b'*', b'/') => {
                        depth -= 1;
                        p += 2;
                    }
                    (b'/', b'*') => {
                        depth += 1;
                        p += 2;
                    }
                    _ => p += 1,
                }
            }
            self.pos = p;
            kind = match (self.at(start + 2), self.at(start + 3)) {
                (b'!', _) => CommentKind::InnerDoc,
                (b'*', n) if n != b'*' && p - start > 4 => CommentKind::OuterDoc,
                _ => CommentKind::Block,
            };
        } else {
            self.pos = self.line_end(start);
            if self.pos < self.b.len() && self.b[self.pos - 1] == b'\r' {
                self.pos -= 1;
            }
            kind = match (self.at(start + 2), self.at(start + 3)) {
                (b'!', _) => CommentKind::InnerDoc,
                (b'/', n) if n != b'/' => CommentKind::OuterDoc,
                _ => CommentKind::Line,
            };
        }
        self.out.comments.push(Comment {
            start: start as u32,
            end: self.pos as u32,
            before: self.out.list.len() as u32,
            kind,
            block,
            flags,
        });
        Ok(())
    }

    #[inline]
    fn eat_ident(&mut self) {
        loop {
            let n = self.b[self.pos..]
                .iter()
                .take_while(|&&c| CLASS[c as usize] & ID != 0)
                .count();
            self.pos += n;
            if self.at(self.pos) >= 0x80 {
                let ch = self.src[self.pos..].chars().next().unwrap();
                if !is_ident_continue(ch) {
                    break;
                }
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn token(&mut self, flags: u8) -> R<()> {
        let s = self.pos;
        let c = self.b[s];
        let kind = match c {
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => return self.ident(flags),
            b'0'..=b'9' => {
                let k = self.number();
                let n = self.out.list.len();
                // The `0.` of `x.0. await` is not a float
                let field = k == T::Float
                    && self.b[self.pos - 1] == b'.'
                    && n > 1
                    && self.out.list[n - 1].kind == T::Dot
                    && self.out.list[n - 2].kind != T::Dot;
                if field {
                    self.pos -= 1;
                    T::Int
                } else {
                    k
                }
            }
            b'"' => {
                self.string(s, b'"')?;
                return self.push_string(T::Str, flags, s);
            }
            b'\'' => self.quote()?,
            b'$' => {
                self.pos += 1;
                let n = self.at(self.pos);
                if CLASS[n as usize] & (ID | DIGIT) == ID || n >= 0x80 {
                    self.eat_ident();
                    T::MacroVar
                } else {
                    T::Dollar
                }
            }
            b'(' | b'[' | b'{' => {
                self.pos += 1;
                self.open.push(self.out.list.len() as u32);
                match c {
                    b'(' => T::LParen,
                    b'[' => T::LBrack,
                    _ => T::LBrace,
                }
            }
            b')' | b']' | b'}' => {
                self.pos += 1;
                let (open, kind) = match c {
                    b')' => (T::LParen, T::RParen),
                    b']' => (T::LBrack, T::RBrack),
                    _ => (T::LBrace, T::RBrace),
                };
                let Some(o) = self.open.pop() else {
                    return err(s, format!("unexpected closing delimiter `{}`", c as char));
                };
                if self.out.list[o as usize].kind != open {
                    return err(s, format!("mismatched closing delimiter `{}`", c as char));
                }
                let me = self.out.list.len() as u32;
                self.push(kind, flags, s);
                self.out.list[me as usize].pair = o;
                self.out.list[o as usize].pair = me;
                return Ok(());
            }
            _ if c >= 0x80 => return self.ident(flags),
            _ => {
                self.pos += 1;
                let kind = PUNCTUATION[c as usize];
                if kind == T::Eof {
                    return err(s, format!("unknown start of token: {:?}", c as char));
                }
                if kind == T::Minus
                    && let Some(t) = self.out.list.last()
                {
                    self.out.has_larrow |= t.kind == T::Lt && t.flags & JOINT != 0;
                }
                kind
            }
        };
        self.push(kind, flags, s);
        Ok(())
    }

    fn push_string(&mut self, kind: T, mut flags: u8, start: usize) -> R<()> {
        if self.b[start..self.pos].contains(&b'\n') {
            flags |= TALL;
        }
        self.push(kind, flags, start);
        Ok(())
    }
    fn ident(&mut self, flags: u8) -> R<()> {
        let s = self.pos;
        if self.b[s] >= 0x80 {
            let ch = self.src[s..].chars().next().unwrap();
            // Reject invalid identifiers such as emoji, like rustc.
            if !is_ident_start(ch) {
                return err(s, format!("unknown start of token: {ch:?}"));
            }
        }
        self.eat_ident();
        let end = self.pos;
        let next = self.at(self.pos);
        let mut kind = None;
        if matches!(next, b'"' | b'\'' | b'#') {
            kind = match (&self.b[s..end], next) {
                (b"r" | b"br" | b"cr", b'"' | b'#') => self.raw(s)?,
                (b"b" | b"c", b'"') => {
                    self.string(self.pos, b'"')?;
                    Some(T::Str)
                }
                (b"b", b'\'') => {
                    self.string(self.pos, b'\'')?;
                    Some(T::Char)
                }
                _ => None,
            };
            if matches!(kind, Some(T::Str | T::RawStr | T::Char)) {
                self.suffix();
            }
            if let Some(k @ (T::Str | T::RawStr)) = kind {
                return self.push_string(k, flags, s);
            }
        }
        let kind = kind.unwrap_or_else(|| keyword(self.b, s, end));
        self.push(kind, flags, s);
        Ok(())
    }

    /// After an `r`: a raw string or a raw identifier, or None if it is neither.
    fn raw(&mut self, s: usize) -> R<Option<T>> {
        let hashes = self.b[self.pos..]
            .iter()
            .take_while(|&&c| c == b'#')
            .count();
        let q = self.pos + hashes;
        if self.at(q) != b'"' {
            if hashes == 1 && self.pos - s == 1 {
                let ch = self.src[q..].chars().next().unwrap_or(' ');
                if is_ident_start(ch) {
                    self.pos = q;
                    self.eat_ident();
                    return Ok(Some(T::RawIdent));
                }
            }
            return Ok(None);
        }
        let mut p = q + 1;
        loop {
            match self.b[p..].iter().position(|&c| c == b'"') {
                None => return err(s, "unterminated raw string"),
                Some(n) => {
                    p += n + 1;
                    if self.b[p..]
                        .iter()
                        .take(hashes)
                        .filter(|&&c| c == b'#')
                        .count()
                        == hashes
                    {
                        self.pos = p + hashes;
                        return Ok(Some(T::RawStr));
                    }
                }
            }
        }
    }

    fn suffix(&mut self) {
        if CLASS[self.at(self.pos) as usize] & (ID | DIGIT) == ID {
            self.eat_ident();
        }
    }

    /// `open` is the position of the opening quote.
    fn string(&mut self, open: usize, quote: u8) -> R<()> {
        let mut p = open + 1;
        loop {
            match self.at(p) {
                b'\\' => p += 2,
                c if c == quote && p < self.b.len() => {
                    self.pos = p + 1;
                    self.suffix();
                    return Ok(());
                }
                _ if p >= self.b.len() => break,
                _ => p += 1,
            }
        }
        err(
            open,
            if quote == b'"' {
                "unterminated string"
            } else {
                "unterminated character literal"
            },
        )
    }

    /// A character literal or a lifetime.
    fn quote(&mut self) -> R<T> {
        let s = self.pos;
        let mut it = self.src[s + 1..].chars();
        let c1 = it.next().unwrap_or('\0');
        let c2 = it.next().unwrap_or('\0');
        if c1 != '\\' && c2 != '\'' && (is_ident_start(c1) || c1.is_ascii_digit()) {
            self.pos = s + 1;
            self.eat_ident();
            // `'r#name`
            if &self.b[s + 1..self.pos] == b"r"
                && self.at(self.pos) == b'#'
                && (CLASS[self.at(self.pos + 1) as usize] & ID != 0
                    || self.at(self.pos + 1) >= 0x80)
            {
                self.pos += 1;
                self.eat_ident();
            }
            if self.at(self.pos) != b'\'' {
                return Ok(T::Lifetime);
            }
            // A character literal with combining marks
            self.pos += 1;
            return Ok(T::Char);
        }
        if c1 == '\'' {
            return err(s, "empty character literal");
        }
        self.string(s, b'\'')?;
        Ok(T::Char)
    }

    fn digits(&mut self) {
        while CLASS[self.at(self.pos) as usize] & DIGIT != 0 || self.at(self.pos) == b'_' {
            self.pos += 1;
        }
    }

    fn number(&mut self) -> T {
        let s = self.pos;
        if self.b[s] == b'0' && matches!(self.at(s + 1), b'x' | b'o' | b'b') {
            self.eat_ident();
            return T::Int;
        }
        self.digits();
        let mut kind = T::Int;
        if self.at(self.pos) == b'.' {
            let n = self.at(self.pos + 1);
            // `1..2` and `1.foo()` start with an integer. `1.` is a float.
            if n != b'.' && (CLASS[n as usize] & (ID | DIGIT)) != ID && n < 0x80 {
                kind = T::Float;
                self.pos += 1;
                self.digits();
            }
        }
        if matches!(self.at(self.pos), b'e' | b'E') {
            let mut p = self.pos + 1;
            if matches!(self.at(p), b'+' | b'-') {
                p += 1;
            }
            while self.at(p) == b'_' {
                p += 1;
            }
            if self.at(p).is_ascii_digit() {
                kind = T::Float;
                self.pos = p;
                self.digits();
            }
        }
        self.eat_ident();
        kind
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use T::*;

    fn kinds(s: &str) -> Vec<T> {
        let mut k: Vec<_> = lex(s).unwrap().list.iter().map(|t| t.kind).collect();
        assert_eq!(k.pop(), Some(Eof));
        k
    }

    #[test]
    fn quotes() {
        assert_eq!(
            kinds(r"'a 'a' '\'' b'\\' '_ '1' ' '"),
            [Lifetime, Char, Char, Char, Lifetime, Char, Char]
        );
        assert_eq!(kinds("'r#abc"), [Lifetime]);
    }
    #[test]
    fn raws() {
        assert_eq!(
            kinds(r###"r"a" r#"a"b"# br##"x"#"## r#fn c"a" b"\"""###),
            [RawStr, RawStr, RawStr, RawIdent, Str, Str]
        );
    }
    #[test]
    fn numbers() {
        assert_eq!(
            kinds("1.0 1. 1..2 1.a 0x1f 1e-3f64 1u8"),
            [
                Float, Float, Int, Dot, Dot, Int, Int, Dot, Ident, Int, Float, Int
            ]
        );
    }
    #[test]
    fn comments() {
        let t = lex("a /* /* */ */ b // c\n\n/// d\nc /**/").unwrap();
        let k: Vec<_> = t.list.iter().map(|t| t.kind).collect();
        assert_eq!(k, [Ident, Ident, Ident, Eof]);
        let k: Vec<_> = t.comments.iter().map(|c| (c.kind, c.before)).collect();
        use CommentKind::*;
        assert_eq!(k, [(Block, 1), (Line, 2), (OuterDoc, 2), (Block, 3)]);
    }
    #[test]
    fn errors() {
        for s in ["(", ")", "(]", "\"", "/*", "r#\"", "'"] {
            assert!(lex(s).is_err(), "{s}");
        }
    }
}
