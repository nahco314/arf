//! The linear intermediate representation (Doc) and its printer.
//!
//! Every Doc gets attributes that do not depend on the column when it is created. The printer
//! walks only the chosen layout, once, without lookahead or backtracking. See docs/design.md, 3.5.

use crate::config::Config;
use crate::fmt::Fmt;
use crate::lexer::{CommentKind, T, TALL, Tokens};

/// Number of a Doc. Children always have smaller numbers than their parent.
pub type D = u32;

pub const INF: u32 = 1 << 28;

#[inline]
fn cap(n: u32) -> u32 {
    if n >= INF { INF } else { n }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Nl {
    /// Nothing when flat.
    Soft,
    /// A space when flat.
    Line,
    Hard,
    /// A blank line.
    Empty,
    /// A line break unless already at the start of a line.
    Fresh,
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Nil,
    /// One space if text follows. Several in a row count as one.
    Space,
    /// `lo..hi`, single-line and copied from the source in one piece.
    Toks {
        lo: u32,
        hi: u32,
    },
    /// Like `Toks`, but `lazy` stands for other shapes, which are only built if this one does not
    /// fit.
    Plain {
        lo: u32,
        hi: u32,
        lazy: u32,
    },
    /// A string literal that spans lines.
    Tall(u32),
    /// Index into `STRS`.
    Str(u8),
    Comment(u32),
    /// Spaces that align trailing comments.
    Pad(u32),
    /// The source as it is, as a range of tokens. With `shift`, only the indentation is adjusted.
    Raw {
        lo: u32,
        hi: u32,
        shift: bool,
    },
    Nl(Nl),
    Concat {
        at: u32,
        n: u32,
    },
    /// `kids[at]` is the opening, `kids[at + 1]` the closing, then come `n` items.
    /// Everything on one line, with `, ` in between.
    Row {
        at: u32,
        n: u32,
    },
    /// The same kids with one item per line.
    Column {
        at: u32,
        n: u32,
        trailing: bool,
    },
    Indent(D),
    /// Items packed onto lines, separated by `, ` or by `| `, which may also start a line.
    Fill {
        at: u32,
        n: u32,
        bar: bool,
    },
    /// `one` if it fits, otherwise `vert`.
    Either {
        one: D,
        vert: D,
    },
    /// `one` if it fits, otherwise what the rule says. `exp` is the most likely broken shape.
    Choice {
        one: D,
        rule: u32,
        exp: D,
    },
    Flat(D),
    Force(D),
    /// Remembers the line where a header starts, for `Brace`.
    Mark(u32),
    /// ` {`, on the next line if the header spans lines and its last line is more than closing
    /// brackets.
    Brace(u32),
    /// Goes on after `Mark` on a new line, without indentation if the current line has only closing
    /// brackets.
    Tail(u32, D),
    /// A continuation: on the same line if that line is short, otherwise indented on the next line.
    Orphan(D),
    /// The `}` of an empty block, on the next line if there was a line break since `Mark` or it
    /// does not fit.
    Shut(u32),
    /// `else {`, on a new line unless the current line has only closing brackets.
    Else(u32, u32),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Attr {
    /// Width on one line, or INF if that is impossible.
    pub flat: u32,
    /// Width of the first line when broken.
    pub head: u32,
    /// Width up to the first forced line break, with everything before it flat.
    pub open: u32,
    /// Number of lines when only the outermost level is broken. Saturates.
    pub lines: u16,
    pub can_break: bool,
}

/// A chain with the arguments of the last call opened.
#[derive(Clone, Copy, Debug)]
pub struct Hugged {
    pub doc: D,
    /// Width before the last call.
    pub before: u32,
    /// Width of the first line of the last call.
    pub head: u32,
    /// Whether it is better not to open it because the first line exceeds the limit for one line.
    pub long: bool,
    pub lines: u16,
    /// If putting the arguments one per line is shorter: the width of the name with `(`, and of the
    /// longest argument.
    pub open: (u32, u32),
}

/// How to choose a shape when one line is too narrow. Every rule takes O(1) by looking at
/// attributes only.
#[derive(Clone, Copy, Debug)]
pub enum Rule {
    /// Open only the last item of a list, or put one item per line.
    List {
        hug: Option<(D, u32)>,
        /// For a single argument that is a chain and gets short on its own line: (lines, flat
        /// width).
        chain: Option<(u16, u32)>,
        /// For a single argument that takes two lines here but one on the next line: its width.
        next: u32,
        special: Option<(D, u32, u32)>,
        rest: D,
        vert: D,
    },
    Chain {
        /// The broken shape for each number of segments kept with the root, indexed by the free
        /// columns (0..=8).
        vert: [D; 9],
        /// Set where all segments stay with the root.
        all: u16,
        all_doc: D,
        hug: Option<Hugged>,
        last_flat: u32,
        root_flat: u32,
    },
    /// `root`: use the next line if the root fits on one line there.
    Assign {
        lhs: D,
        rhs: D,
        same: D,
        next: D,
        root: bool,
    },
    Guard {
        one: D,
        two: D,
        /// The `Mark` where the pattern starts.
        start: u32,
    },
    /// What follows the `=>` of an arm. `guard` is the `Mark` where the pattern ends.
    Arm {
        one: D,
        wrap: D,
        guard: Option<u32>,
        body: D,
        extend: bool,
        whole: bool,
        semi: u32,
    },
    /// `name: type = value`
    Typed {
        decl: u32,
        prefix: u32,
        ty: D,
        value: u32,
        same: D,
        out: D,
        open: D,
        whole: u32,
    },
    /// `one` if its width fits, not counting what follows.
    Fits { one: D, width: u32, vert: D },
    /// `next` if it fits on one line there.
    Below { one: D, next: D },
    /// `one` if its first line fits.
    Head { one: D, head: u32, vert: D },
}

/// Memory of an `Ir`, kept from one file to the next.
#[derive(Default)]
pub struct Buffers {
    kind: Vec<Kind>,
    attr: Vec<Attr>,
    kids: Vec<D>,
    rules: Vec<Rule>,
    stack: Vec<D>,
}

pub struct Ir<'a> {
    src: &'a str,
    t: &'a Tokens,
    /// Whether the source is all ASCII, so that widths are lengths.
    ascii: bool,
    pub kind: Vec<Kind>,
    pub attr: Vec<Attr>,
    kids: Vec<D>,
    rules: Vec<Rule>,
    /// The stack on which a Concat is built.
    stack: Vec<D>,
    /// The leaf on top of the stack (or below a `SPACE`) that `push_tok` may still extend.
    span: D,
    tab: u32,
    marks: u32,
}

const STRS: [&str; 6] = [",", ";", "{", "}", "|", "{}"];

pub const NIL: D = 0;
pub const SPACE: D = 1;
pub const SOFT: D = 2;
pub const LINE: D = 3;
pub const HARD: D = 4;
pub const EMPTY: D = 5;
pub const COMMA: D = 6;
pub const SEMI: D = 7;
pub const LBRACE: D = 8;
pub const RBRACE: D = 9;
pub const BAR: D = 10;
/// A line break unless already at the start of a line.
pub const FRESH: D = 11;
/// `{}`
pub const BRACES: D = 12;

pub fn width_of(s: &str) -> u32 {
    if s.is_ascii() {
        s.len() as u32
    } else {
        s.chars().map(char_width).sum()
    }
}

/// The compiler turns this into a comparison of many bytes at once.
fn newlines(s: &str) -> usize {
    s.bytes().filter(|&c| c == b'\n').count()
}

/// Counts East Asian wide characters as 2 columns and combining marks as 0.
fn char_width(c: char) -> u32 {
    match c as u32 {
        0..=0x2ff => 1,
        0x300..=0x36f | 0x200b..=0x200f | 0x20d0..=0x20ff | 0xfe00..=0xfe0f => 0,
        0x1100..=0x115f
        | 0x2e80..=0x303e
        | 0x3041..=0xa4cf
        | 0xac00..=0xd7a3
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe6f
        | 0xff00..=0xff60
        | 0xffe0..=0xffe6
        | 0x1f300..=0x1f64f
        | 0x1f680..=0x1f6ff
        | 0x1f900..=0x1f9ff
        | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

impl<'a> Ir<'a> {
    pub fn into_buffers(self) -> Buffers {
        Buffers {
            kind: self.kind,
            attr: self.attr,
            kids: self.kids,
            rules: self.rules,
            stack: self.stack,
        }
    }
    pub fn new(src: &'a str, t: &'a Tokens, config: &Config, buf: Buffers) -> Ir<'a> {
        let Buffers {
            mut kind,
            mut attr,
            mut kids,
            mut rules,
            mut stack,
        } = buf;
        kind.clear();
        attr.clear();
        kids.clear();
        rules.clear();
        stack.clear();
        // Typical sizes, measured on real code.
        kind.reserve(t.len() * 2 + 16);
        attr.reserve(t.len() * 2 + 16);
        kids.reserve(t.len() * 3);
        let mut ir = Ir {
            src,
            t,
            ascii: t.ascii,
            kind,
            attr,
            kids,
            rules,
            stack,
            span: NIL,
            tab: config.tab_spaces,
            marks: 0,
        };
        ir.leaf(Kind::Nil, 0);
        ir.leaf(Kind::Space, 1);
        for nl in [Nl::Soft, Nl::Line, Nl::Hard, Nl::Empty] {
            let flat = match nl {
                Nl::Soft => 0,
                Nl::Line => 1,
                _ => INF,
            };
            let lines = if nl == Nl::Empty { 3 } else { 2 };
            ir.add(
                Kind::Nl(nl),
                Attr {
                    flat,
                    lines,
                    can_break: true,
                    ..Attr::default()
                },
            );
        }
        for i in 0..5 {
            ir.leaf(Kind::Str(i), 1);
        }
        ir.add(
            Kind::Nl(Nl::Fresh),
            Attr {
                flat: INF,
                lines: 2,
                can_break: true,
                ..Attr::default()
            },
        );
        ir.leaf(Kind::Str(5), 2);
        ir
    }

    pub fn add(&mut self, kind: Kind, attr: Attr) -> D {
        self.kind.push(kind);
        self.attr.push(attr);
        self.kind.len() as u32 - 1
    }
    fn leaf(&mut self, kind: Kind, w: u32) -> D {
        self.add(
            kind,
            Attr {
                flat: w,
                head: w,
                open: w,
                lines: 1,
                ..Attr::default()
            },
        )
    }
    pub fn pad(&mut self, n: u32) -> D {
        self.leaf(Kind::Pad(n), n)
    }
    fn text(&mut self, kind: Kind, s: &str) -> D {
        let nls = newlines(s);
        if nls == 0 {
            let w = self.width(s);
            return self.leaf(kind, w);
        }
        let first = width_of(s.lines().next().unwrap_or(""));
        let lines = nls + !s.ends_with('\n') as usize;
        self.add(
            kind,
            Attr {
                flat: INF,
                head: first,
                open: first,
                lines: lines.min(u16::MAX as usize) as u16,
                can_break: true,
            },
        )
    }
    /// Just the token, ignoring comments.
    pub fn tok(&mut self, i: u32) -> D {
        let s = self.t.text(self.src, i);
        if self.t.list[i as usize].flags & TALL != 0 {
            return self.text(Kind::Tall(i), s);
        }
        let w = self.width(s);
        self.leaf(Kind::Toks { lo: i, hi: i + 1 }, w)
    }
    #[inline]
    fn width(&self, s: &str) -> u32 {
        if self.ascii {
            s.len() as u32
        } else {
            width_of(s)
        }
    }
    pub fn plain(&mut self, lo: u32, hi: u32, lazy: u32) -> D {
        let w = self.width(self.slice(lo, hi));
        self.leaf(Kind::Plain { lo, hi, lazy }, w)
    }
    /// Tokens without gaps in between, none of them a string.
    pub fn joined(&mut self, lo: u32, hi: u32) -> D {
        let w = self.width(self.slice(lo, hi));
        self.leaf(Kind::Toks { lo, hi }, w)
    }
    /// Pushes token `i`. Continues the previous span if the source already has the right
    /// spacing in between, so that runs like `pub fn name` become one leaf.
    pub fn push_tok(&mut self, i: u32) {
        if self.span != NIL
            && let Kind::Toks { hi, .. } = &mut self.kind[self.span as usize]
            && *hi == i
            && self.t.list[i as usize].kind != T::Str
            && self.t.list[i as usize].kind != T::RawStr
        {
            let (end, start) = (
                self.t.list[i as usize - 1].end,
                self.t.list[i as usize].start,
            );
            let spaced = self.stack[self.stack.len() - 1] == SPACE;
            let same = match spaced {
                true => start == end + 1 && self.src.as_bytes()[end as usize] == b' ',
                false => start == end,
            };
            if same {
                *hi = i + 1;
                if spaced {
                    self.stack.pop();
                }
                let w = spaced as u32 + self.width(self.t.text(self.src, i));
                let a = &mut self.attr[self.span as usize];
                for x in [&mut a.flat, &mut a.head, &mut a.open] {
                    *x += w;
                }
                return;
            }
        }
        let d = self.tok(i);
        self.stack.push(d);
        self.span = if self.flat(d) < INF { d } else { NIL };
    }
    pub fn comment(&mut self, i: u32) -> D {
        let c = self.t.comments[i as usize];
        if c.block {
            let s = &self.src[c.start as usize..c.end as usize];
            return self.text(Kind::Comment(i), s);
        }
        // A line comment always ends its line. Its width does not affect how the code is broken.
        self.add(
            Kind::Comment(i),
            Attr {
                flat: INF,
                lines: 1,
                ..Attr::default()
            },
        )
    }
    pub fn raw(&mut self, lo: u32, hi: u32, shift: bool) -> D {
        let s = self.slice(lo, hi);
        self.text(Kind::Raw { lo, hi, shift }, s)
    }

    pub fn mark(&mut self) -> usize {
        self.span = NIL;
        self.stack.len()
    }
    #[inline]
    pub fn push(&mut self, d: D) {
        if d != NIL {
            // Keep the span alive across one space.
            if d != SPACE || self.stack.last() != Some(&self.span) {
                self.span = NIL;
            }
            self.stack.push(d);
        }
    }
    pub fn pushed(&self, m: usize) -> &[D] {
        &self.stack[m..]
    }
    pub fn replace(&mut self, at: usize, d: D) {
        self.span = NIL;
        self.stack[at] = d;
    }
    pub fn pop(&mut self) -> Option<D> {
        self.span = NIL;
        self.stack.pop()
    }
    /// Concatenates what was pushed since `m`.
    pub fn cat(&mut self, m: usize) -> D {
        self.span = NIL;
        match self.stack.len() - m {
            0 => return NIL,
            1 => return self.stack.pop().unwrap(),
            _ => {}
        }
        let at = self.kids.len() as u32;
        let n = (self.stack.len() - m) as u32;
        let mut a = Joined::default();
        for &d in &self.stack[m..] {
            a.add(self.kind[d as usize], &self.attr[d as usize]);
        }
        self.kids.extend_from_slice(&self.stack[m..]);
        self.stack.truncate(m);
        self.add(Kind::Concat { at, n }, a.attr)
    }
    /// `open` items… `close`, on one line and with one item per line. Both share the items.
    pub fn list(&mut self, open: D, docs: &[D], close: D, trailing: bool) -> (D, D) {
        let at = self.list_kids(open, docs, close);
        let n = docs.len() as u32;
        (self.add_row(at, n), self.add_column(at, n, trailing))
    }
    pub fn row(&mut self, open: D, docs: &[D], close: D) -> D {
        let at = self.list_kids(open, docs, close);
        self.add_row(at, docs.len() as u32)
    }
    pub fn column(&mut self, open: D, docs: &[D], close: D, trailing: bool) -> D {
        let at = self.list_kids(open, docs, close);
        self.add_column(at, docs.len() as u32, trailing)
    }
    fn list_kids(&mut self, open: D, docs: &[D], close: D) -> u32 {
        self.span = NIL;
        let at = self.kids.len() as u32;
        self.kids.push(open);
        self.kids.push(close);
        self.kids.extend_from_slice(docs);
        at
    }
    fn add_row(&mut self, at: u32, n: u32) -> D {
        let mut a = Joined::default();
        let one = |a: &mut Joined, d: D| a.add(self.kind[d as usize], &self.attr[d as usize]);
        let kids = &self.kids[at as usize..(at + 2 + n) as usize];
        one(&mut a, kids[0]);
        for (i, &d) in kids[2..].iter().enumerate() {
            if i > 0 {
                a.width(2);
            }
            one(&mut a, d);
        }
        one(&mut a, kids[1]);
        self.add(Kind::Row { at, n }, a.attr)
    }
    fn add_column(&mut self, at: u32, n: u32, trailing: bool) -> D {
        let one = |a: &mut Joined, d: D| a.add(self.kind[d as usize], &self.attr[d as usize]);
        let kids = &self.kids[at as usize..(at + 2 + n) as usize];
        let mut b = Joined::default();
        for (i, &d) in kids[2..].iter().enumerate() {
            one(&mut b, HARD);
            one(&mut b, d);
            if trailing || i + 1 < n as usize {
                b.width(1);
            }
        }
        let mut a = Joined::default();
        one(&mut a, kids[0]);
        a.add(Kind::Nil, &b.attr);
        one(&mut a, HARD);
        one(&mut a, kids[1]);
        self.add(Kind::Column { at, n, trailing }, a.attr)
    }
    pub fn seq(&mut self, ds: &[D]) -> D {
        let m = self.mark();
        for &d in ds {
            self.push(d);
        }
        self.cat(m)
    }
    pub fn indent(&mut self, d: D) -> D {
        if d == NIL {
            return NIL;
        }
        self.add(Kind::Indent(d), self.attr[d as usize])
    }
    pub fn fill(&mut self, ds: &[D], bar: bool) -> D {
        let sep = if bar { 3 } else { 2 };
        let at = self.kids.len() as u32;
        self.kids.extend_from_slice(ds);
        let flat = ds
            .iter()
            .fold(0, |s, &d| cap(s + self.attr[d as usize].flat + sep))
            .saturating_sub(sep);
        let f = self.attr[ds[0] as usize];
        self.add(
            Kind::Fill {
                at,
                n: ds.len() as u32,
                bar,
            },
            Attr {
                flat: cap(flat),
                head: f.head,
                open: f.open,
                lines: 1,
                can_break: ds.len() > 1,
            },
        )
    }
    /// `one`, or what `rule` picks if it does not fit. `exp` stands for the broken shape.
    pub fn choice(&mut self, one: D, rule: Rule, exp: D, flat: u32) -> D {
        let mut a = self.attr[exp as usize];
        a.flat = cap(flat);
        self.rules.push(rule);
        let rule = self.rules.len() as u32 - 1;
        self.add(Kind::Choice { one, rule, exp }, a)
    }
    /// `one`, or `vert` if its width `flat` does not fit.
    pub fn choice_of(&mut self, one: D, vert: D, flat: u32) -> D {
        let mut a = self.attr[vert as usize];
        a.flat = cap(flat);
        self.add(Kind::Either { one, vert }, a)
    }
    /// `one` if it fits, otherwise `vert`.
    pub fn either(&mut self, one: D, vert: D) -> D {
        let flat = self.flat(one);
        self.choice_of(one, vert, flat)
    }
    pub fn either_capped(&mut self, one: D, vert: D, ok: bool) -> D {
        let flat = if ok { self.flat(one) } else { INF };
        self.choice_of(one, vert, flat)
    }
    pub fn flatten(&mut self, d: D) -> D {
        let x = self.attr[d as usize];
        let fits = x.flat < INF;
        let a = if fits {
            Attr {
                flat: x.flat,
                head: x.flat,
                open: x.flat,
                lines: 1,
                ..Attr::default()
            }
        } else {
            x
        };
        self.add(Kind::Flat(d), a)
    }
    pub fn force(&mut self, d: D) -> D {
        let mut a = self.attr[d as usize];
        if a.can_break {
            if a.flat < INF {
                a.open = a.head;
            }
            a.flat = INF;
        }
        self.add(Kind::Force(d), a)
    }
    pub fn new_mark(&mut self) -> (D, u32) {
        self.marks += 1;
        (self.leaf(Kind::Mark(self.marks - 1), 0), self.marks - 1)
    }
    pub fn brace(&mut self, mark: u32) -> D {
        self.own_line(Kind::Brace(mark), 2)
    }
    pub fn shut(&mut self, mark: u32) -> D {
        self.own_line(Kind::Shut(mark), 1)
    }
    pub fn else_(&mut self, mark: u32, tok: u32) -> D {
        self.own_line(Kind::Else(mark, tok), 7)
    }
    /// A leaf that moves to the next line if it cannot follow. A possible line break for what comes
    /// before.
    fn own_line(&mut self, kind: Kind, w: u32) -> D {
        let d = self.leaf(kind, w);
        let a = &mut self.attr[d as usize];
        a.head = 0;
        a.can_break = true;
        d
    }
    pub fn orphan(&mut self, d: D) -> D {
        let x = self.seq(&[HARD, d]);
        let x = self.indent(x);
        let a = self.attr[x as usize];
        self.add(Kind::Orphan(d), a)
    }
    pub fn tail(&mut self, mark: u32, d: D) -> D {
        let x = self.indent(d);
        let a = self.attr[x as usize];
        self.add(Kind::Tail(mark, d), a)
    }
    /// The shape without the one-line variant.
    pub fn broken(&self, d: D) -> D {
        match self.kind[d as usize] {
            Kind::Either { vert, .. } => vert,
            _ => d,
        }
    }
    pub fn set_head(&mut self, d: D, w: u32) {
        self.attr[d as usize].head = w;
    }
    /// Width on one line of what was pushed since `mark`.
    pub fn open_width(&self, m: usize) -> u32 {
        self.stack[m..]
            .iter()
            .fold(0, |s, &d| cap(s + self.flat(d)))
    }
    pub fn set_flat(&mut self, d: D, w: u32) {
        self.attr[d as usize].flat = w;
    }
    pub fn no_flat(&mut self, d: D) {
        self.attr[d as usize].flat = INF;
    }
    pub fn set_lines(&mut self, d: D, lines: u16) {
        self.attr[d as usize].lines = lines;
    }
    #[inline]
    pub fn flat(&self, d: D) -> u32 {
        self.attr[d as usize].flat
    }
    #[inline]
    pub fn a(&self, d: D) -> Attr {
        self.attr[d as usize]
    }
    /// The longest line when everything is broken.
    pub fn wmin(&self, d: D) -> u32 {
        let s = self.shape(d);
        s.first.max(s.rest)
    }
    /// Only needed in one place, so it is not an attribute.
    fn shape(&self, d: D) -> Shape {
        let word = |w| Shape {
            first: w,
            last: w,
            ..Shape::default()
        };
        let newline = Shape {
            multi: true,
            ..Shape::default()
        };
        let all = |ds: &[D]| {
            ds.iter()
                .fold(Shape::default(), |s, &d| s.join(self.shape(d)))
        };
        let text = |s: &str| {
            s.split('\n')
                .map(|l| word(width_of(l.trim_end_matches('\r'))))
                .reduce(|a, b| a.join(newline).join(b))
                .unwrap_or_default()
        };
        match self.kind[d as usize] {
            Kind::Nl(_) => newline,
            Kind::Tall(i) => text(self.t.text(self.src, i)),
            Kind::Raw { lo, hi, .. } => text(self.slice(lo, hi)),
            Kind::Comment(i) => {
                let c = self.t.comments[i as usize];
                text(self.src[c.start as usize..c.end as usize].trim_end())
            }
            Kind::Concat { at, n } => all(&self.kids[at as usize..(at + n) as usize]),
            Kind::Row { at, n } => {
                let kids = &self.kids[at as usize..(at + 2 + n) as usize];
                let mut s = self.shape(kids[0]);
                for (i, &d) in kids[2..].iter().enumerate() {
                    s = s.join(word(if i > 0 { 2 } else { 0 })).join(self.shape(d));
                }
                s.join(self.shape(kids[1]))
            }
            Kind::Column { at, n, trailing } => {
                let kids = &self.kids[at as usize..(at + 2 + n) as usize];
                let mut s = Shape::default();
                for (i, &d) in kids[2..].iter().enumerate() {
                    let comma = trailing || i + 1 < n as usize;
                    s = s.join(newline).join(self.shape(d)).join(word(comma as u32));
                }
                let s = self.shape(kids[0]).join(s.indent(self.tab));
                s.join(newline).join(self.shape(kids[1]))
            }
            Kind::Indent(x) | Kind::Tail(_, x) => self.shape(x).indent(self.tab),
            Kind::Orphan(x) => newline.join(self.shape(x)).indent(self.tab),
            Kind::Fill { at, n, .. } => {
                let kids = &self.kids[at as usize..(at + n) as usize];
                let w = kids.iter().map(|&d| self.flat(d)).max().unwrap_or(0);
                Shape {
                    first: w,
                    rest: w,
                    last: w,
                    multi: n > 1,
                }
            }
            Kind::Either { vert: x, .. } | Kind::Choice { exp: x, .. } | Kind::Force(x) => {
                self.shape(x)
            }
            Kind::Flat(x) if self.flat(x) >= INF => self.shape(x),
            _ => word(self.flat(d)),
        }
    }
    fn slice(&self, lo: u32, hi: u32) -> &'a str {
        &self.src
            [self.t.list[lo as usize].start as usize..self.t.list[hi as usize - 1].end as usize]
    }
}

/// Widths when everything is broken: the first line, the longest of the others, the last line.
#[derive(Clone, Copy, Default)]
struct Shape {
    first: u32,
    rest: u32,
    last: u32,
    multi: bool,
}

impl Shape {
    fn join(mut self, x: Shape) -> Shape {
        let line = cap(self.last + x.first);
        if self.multi {
            self.rest = self.rest.max(line);
        } else {
            self.first = line;
        }
        if x.multi {
            self.rest = self.rest.max(x.rest).max(x.last);
            self.last = x.last;
            self.multi = true;
        } else {
            self.last = line;
        }
        self
    }
    fn indent(mut self, tab: u32) -> Shape {
        if self.multi {
            self.rest += tab;
            self.last += tab;
        }
        self
    }
}

/// The attributes of docs put one after another.
struct Joined {
    attr: Attr,
    open_done: bool,
}

impl Default for Joined {
    fn default() -> Joined {
        Joined {
            attr: Attr {
                lines: 1,
                ..Attr::default()
            },
            open_done: false,
        }
    }
}

impl Joined {
    #[inline(always)]
    fn add(&mut self, kind: Kind, x: &Attr) {
        let a = &mut self.attr;
        let tall = x.flat >= INF;
        if !self.open_done {
            a.open += if tall { x.open } else { x.flat };
            self.open_done = tall;
        }
        if !a.can_break {
            a.head = cap(a.head + x.head);
            a.can_break = x.can_break;
        }
        if let Kind::Nl(nl) = kind {
            a.lines = a.lines.saturating_add(if nl == Nl::Empty { 2 } else { 1 });
        } else if tall {
            a.lines = a.lines.saturating_add(x.lines - 1);
        }
        a.flat = cap(a.flat + x.flat);
    }
    /// Something `w` wide that cannot break.
    #[inline(always)]
    fn width(&mut self, w: u32) {
        let a = &mut self.attr;
        if !self.open_done {
            a.open += w;
        }
        if !a.can_break {
            a.head = cap(a.head + w);
        }
        a.flat = cap(a.flat + w);
    }
}

struct Frame {
    d: D,
    flat: bool,
    force: bool,
    ind: u32,
    tail: u32,
}

/// Pushes the children of a doc from the last to the first, and keeps the width up to the
/// first possible line break after each.
struct Later<'a> {
    ir: &'a Ir<'a>,
    flat: bool,
    /// Whether the last child that can break still has to be found.
    force: bool,
    ind: u32,
    tail: u32,
}

impl<'a> Later<'a> {
    fn new(ir: &'a Ir<'a>, flat: bool, force: bool, ind: u32, tail: u32) -> Later<'a> {
        Later {
            ir,
            flat,
            force,
            ind,
            tail,
        }
    }
    #[inline(always)]
    fn push(&mut self, st: &mut Vec<Frame>, d: D) {
        let mut f = Frame {
            d,
            flat: self.flat,
            force: false,
            ind: self.ind,
            tail: self.tail,
        };
        // Nothing asks for the tail in flat mode.
        if !self.flat || self.force {
            let a = &self.ir.attr[d as usize];
            if a.can_break {
                f.force = self.force;
                self.force = false;
                self.tail = a.head;
            } else {
                self.tail += a.head;
            }
        }
        st.push(f);
    }
}

#[derive(Default)]
pub struct Printed {
    pub text: String,
    /// The printed tokens (`u32::MAX` for added text).
    pub toks: Vec<u32>,
    pub comments: Vec<u32>,
}

struct Printer {
    /// Bytes, because short words are copied with a fixed length and then cut.
    out: Vec<u8>,
    /// Start of the current line.
    line_start: usize,
    lines: u32,
    /// The current column. At the start of a line, the width of the indentation.
    col: u32,
    at_start: bool,
    space: bool,
    toks: Vec<u32>,
    comments: Vec<u32>,
    tab: u32,
    hard_tabs: bool,
}

impl Printer {
    fn lead(&mut self) {
        if self.at_start {
            self.at_start = false;
            let n = self.col as usize;
            self.pad(n);
        } else if self.space {
            self.out.push(b' ');
            self.col += 1;
        }
        self.space = false;
    }
    fn pad(&mut self, mut n: usize) {
        if self.hard_tabs && self.tab > 0 {
            for _ in 0..n / self.tab as usize {
                self.out.push(b'\t');
            }
            n %= self.tab as usize;
        }
        const S: [u8; 32] = [b' '; 32];
        while n > 0 {
            let k = n.min(S.len());
            let end = self.out.len() + k;
            self.out.extend_from_slice(&S);
            self.out.truncate(end);
            n -= k;
        }
    }
    /// `src[lo..hi]`, which is `w` wide.
    #[inline]
    fn copy(&mut self, src: &str, lo: u32, hi: u32, w: u32) {
        const N: usize = 16;
        self.lead();
        let (lo, hi) = (lo as usize, hi as usize);
        let src = src.as_bytes();
        if hi - lo <= N
            && let Some(x) = src[lo..].first_chunk::<N>()
        {
            let n = self.out.len() + hi - lo;
            self.out.extend_from_slice(x);
            self.out.truncate(n);
        } else {
            self.out.extend_from_slice(&src[lo..hi]);
        }
        self.col += w;
    }
    fn put(&mut self, s: &str, w: u32) {
        self.lead();
        self.out.extend_from_slice(s.as_bytes());
        self.col += w;
    }
    fn newline(&mut self, ind: u32) {
        // No trailing whitespace
        self.out.push(b'\n');
        self.line_start = self.out.len();
        self.lines += 1;
        self.col = ind;
        self.at_start = true;
        self.space = false;
    }
    fn cur(&self) -> u32 {
        self.col + (self.space && !self.at_start) as u32
    }
    /// Text that may span lines, such as a string, and the column after it.
    fn put_multi(&mut self, s: &str) {
        self.lead();
        self.out.extend_from_slice(s.as_bytes());
        match s.rfind('\n') {
            Some(i) => {
                self.lines += newlines(s) as u32;
                self.line_start = self.out.len() - (s.len() - i - 1);
                self.col = width_of(&s[i + 1..]);
            }
            None => self.col += width_of(s),
        }
    }
    /// Does the current line have only closing brackets after the indentation?
    fn closes_only(&self, ind: u32) -> bool {
        let line = &self.out[self.line_start..];
        let t = line.trim_ascii_start();
        t.iter()
            .all(|c| matches!(c, b')' | b']' | b'}' | b'?' | b'>' | b' '))
            && self.col.saturating_sub(t.len() as u32) <= ind
    }
    /// Adjusts the indentation of the later lines of a block comment or of copied source.
    fn reindent(
        &mut self,
        s: &str,
        ind: u32,
        base: usize,
        strings: &[(usize, usize)],
        stars: bool,
    ) {
        self.lead();
        let mut it = s.split('\n');
        let first = it.next().unwrap_or("").trim_end();
        self.out.extend_from_slice(first.as_bytes());
        self.col += width_of(first);
        // Leave lines alone that start inside a string
        let mut pos = base + s.find('\n').map_or(s.len(), |i| i + 1);
        let mut si = 0;
        let mut lines: Vec<(&str, bool, Option<u32>)> = Vec::new();
        let mut min = u32::MAX;
        for l in it {
            while si < strings.len() && strings[si].1 <= pos {
                si += 1;
            }
            let end = pos + l.len();
            // A line whose start is inside a string
            let starts_in = strings.get(si).is_some_and(|r| r.0 < pos && pos < r.1);
            let blank = l.trim().is_empty();
            let w = (!blank).then(|| {
                l.bytes()
                    .take_while(|c| matches!(c, b' ' | b'\t'))
                    .map(|c| if c == b'\t' { self.tab } else { 1 })
                    .sum()
            });
            if !starts_in && let Some(w) = w {
                min = min.min(w);
            }
            lines.push((l, starts_in, w));
            pos = end + 1;
        }
        if min == u32::MAX {
            min = 0;
        }
        // If every line starts with `*`, align them with the `*` of `/*`
        let stars = stars && lines.iter().all(|l| l.0.trim_start().starts_with('*'));
        for (l, keep, w) in lines {
            self.newline(0);
            self.at_start = false;
            if keep {
                self.out
                    .extend_from_slice(l.strip_suffix('\r').unwrap_or(l).as_bytes());
                self.col = width_of(l);
                continue;
            }
            let Some(w) = w else { continue };
            let t = l.trim();
            let n = if stars {
                ind + (w > 0 || ind > 0) as u32
            } else {
                ind + w - min
            };
            self.pad(n as usize);
            self.out.extend_from_slice(t.as_bytes());
            self.col = n + width_of(t);
        }
    }
}

pub fn print(f: &mut Fmt, root: D, config: &Config, out: &mut Printed) {
    let width = config.max_width;
    let mut p = Printer {
        out: std::mem::take(&mut out.text).into_bytes(),
        line_start: 0,
        lines: 0,
        col: 0,
        at_start: true,
        space: false,
        toks: std::mem::take(&mut out.toks),
        comments: std::mem::take(&mut out.comments),
        tab: config.tab_spaces,
        hard_tabs: config.hard_tabs,
    };
    p.out.clear();
    p.toks.clear();
    p.comments.clear();
    p.out.reserve(f.ir.src.len() + f.ir.src.len() / 8 + 64);
    p.toks.reserve(f.ir.t.len() + f.ir.t.len() / 8);
    let mut marks = vec![0u32; f.ir.marks as usize];
    let mut st = vec![Frame {
        d: root,
        flat: false,
        force: false,
        ind: 0,
        tail: 0,
    }];
    while let Some(Frame {
        d,
        flat,
        force,
        ind,
        tail,
    }) = st.pop()
    {
        let ir = &f.ir;
        let a = &ir.attr[d as usize];
        match ir.kind[d as usize] {
            Kind::Nil => {}
            Kind::Space => p.space = true,
            Kind::Plain { lazy, .. } if !flat && p.cur() + a.head + tail > width => {
                let d = f.expand(lazy);
                marks.resize(f.ir.marks as usize, 0);
                st.push(Frame {
                    d,
                    flat,
                    force,
                    ind,
                    tail,
                });
            }
            Kind::Toks { lo, hi } | Kind::Plain { lo, hi, .. } => {
                p.toks.extend(lo..hi);
                p.copy(
                    ir.src,
                    ir.t.list[lo as usize].start,
                    ir.t.list[hi as usize - 1].end,
                    a.head,
                )
            }
            Kind::Tall(i) => {
                p.toks.push(i);
                p.put_multi(ir.t.text(ir.src, i))
            }
            Kind::Str(s) => {
                let s = STRS[s as usize];
                p.toks.push(u32::MAX);
                p.put(s, s.len() as u32);
            }
            Kind::Pad(n) => {
                if n > 0 {
                    p.lead();
                    p.pad(n as usize);
                    p.col += n;
                }
            }
            Kind::Comment(i) => {
                p.comments.push(i);
                let c = ir.t.comments[i as usize];
                let s = trim_comment(&ir.src[c.start as usize..c.end as usize], c.kind);
                if c.block && a.lines > 1 {
                    let at = if p.at_start { p.col } else { ind };
                    p.reindent(s, at, c.start as usize, &[], true);
                } else {
                    p.put(s, width_of(s));
                }
            }
            Kind::Raw { lo, hi, shift } => {
                p.toks.extend(lo..hi);
                let (s, e) = (
                    ir.t.list[lo as usize].start as usize,
                    ir.t.list[hi as usize - 1].end as usize,
                );
                for i in lo..hi {
                    if i > lo {
                        p.comments.extend(ir.t.comments_before(i).map(|c| c as u32));
                    }
                }
                let text = &ir.src[s..e];
                if shift && a.lines > 1 {
                    let strings: Vec<_> = (lo..hi)
                        .filter(|&i| matches!(ir.t.list[i as usize].kind, T::Str | T::RawStr))
                        .map(|i| {
                            (
                                ir.t.list[i as usize].start as usize,
                                ir.t.list[i as usize].end as usize,
                            )
                        })
                        .collect();
                    p.reindent(text, ind, s, &strings, false);
                } else {
                    p.put_multi(text);
                }
            }
            Kind::Nl(nl) => {
                if flat && a.flat < INF {
                    if nl == Nl::Line {
                        p.space = true;
                    }
                } else if nl != Nl::Fresh || !p.at_start {
                    p.newline(ind);
                    if nl == Nl::Empty {
                        p.newline(ind);
                    }
                }
            }
            Kind::Concat { at, n } => {
                let kids = &ir.kids[at as usize..(at + n) as usize];
                let mut later = Later::new(ir, flat, force, ind, tail);
                for &d in kids.iter().rev() {
                    later.push(&mut st, d);
                }
            }
            Kind::Row { at, n } => {
                let kids = &ir.kids[at as usize..(at + 2 + n) as usize];
                let mut later = Later::new(ir, flat, force, ind, tail);
                later.push(&mut st, kids[1]);
                for (i, &d) in kids[2..].iter().enumerate().rev() {
                    later.push(&mut st, d);
                    if i > 0 {
                        later.push(&mut st, SPACE);
                        later.push(&mut st, COMMA);
                    }
                }
                later.push(&mut st, kids[0]);
            }
            Kind::Column { at, n, trailing } => {
                let kids = &ir.kids[at as usize..(at + 2 + n) as usize];
                let f = |d, ind, tail| Frame {
                    d,
                    flat,
                    force: false,
                    ind,
                    tail,
                };
                st.push(f(kids[1], ind, tail));
                st.push(f(HARD, ind, 0));
                let deep = ind + p.tab;
                for (i, &d) in kids[2..].iter().enumerate().rev() {
                    let comma = trailing || i + 1 < n as usize;
                    if comma {
                        st.push(f(COMMA, deep, 0));
                    }
                    st.push(f(d, deep, comma as u32));
                    st.push(f(HARD, deep, 0));
                }
                st.push(f(kids[0], ind, 0));
            }
            Kind::Indent(x) => st.push(Frame {
                d: x,
                flat,
                force,
                ind: ind + p.tab,
                tail,
            }),
            Kind::Flat(x) => st.push(Frame {
                d: x,
                flat: true,
                force: false,
                ind,
                tail,
            }),
            Kind::Force(x) => st.push(Frame {
                d: x,
                flat,
                force: !flat,
                ind,
                tail,
            }),
            Kind::Either { one, vert } => {
                let one_line = flat || (!force && p.cur() + a.flat + tail <= width);
                st.push(Frame {
                    d: if one_line { one } else { vert },
                    flat: one_line,
                    force: false,
                    ind,
                    tail,
                });
            }
            Kind::Choice { one, rule, .. } => {
                let col = p.cur();
                if flat || (!force && col + a.flat + tail <= width) {
                    st.push(Frame {
                        d: one,
                        flat: true,
                        force: false,
                        ind,
                        tail,
                    });
                } else {
                    let (d, force) =
                        ir.choose(&ir.rules[rule as usize], col, ind, tail, width, |m| {
                            p.lines > marks[m as usize] && !p.closes_only(ind)
                        });
                    st.push(Frame {
                        d,
                        flat: false,
                        force,
                        ind,
                        tail,
                    });
                }
            }
            Kind::Fill { at, n, bar } => {
                let all_flat = flat || p.cur() + a.flat + tail <= width;
                let mut c = p.cur();
                let base = st.len();
                let sep = if bar { 3 } else { 2 };
                let f = |d, flat| Frame {
                    d,
                    flat,
                    force: false,
                    ind,
                    tail: 0,
                };
                for (k, i) in (at..at + n).enumerate() {
                    let x = ir.kids[i as usize];
                    let w = ir.attr[x as usize].flat;
                    if k > 0 {
                        if !bar {
                            st.push(f(COMMA, true));
                        }
                        // The last item is followed by something like `,`
                        if all_flat || c + sep + w + if bar { 5 } else { 1 } < width {
                            st.push(f(SPACE, true));
                            c += sep;
                        } else {
                            st.push(f(HARD, false));
                            c = ind + sep - 2;
                        }
                        if bar {
                            st.push(f(BAR, true));
                            st.push(f(SPACE, true));
                        }
                    }
                    c = cap(c + w);
                    st.push(Frame {
                        d: x,
                        flat: all_flat,
                        force: false,
                        ind,
                        tail: 1,
                    });
                }
                st[base..].reverse();
            }
            Kind::Tail(m, x) => {
                let flush = p.lines > marks[m as usize] && p.closes_only(ind);
                st.push(Frame {
                    d: x,
                    flat,
                    force,
                    ind: ind + if flush { 0 } else { p.tab },
                    tail,
                });
            }
            Kind::Orphan(x) => {
                if p.cur() <= ind + p.tab {
                    st.push(Frame {
                        d: x,
                        flat,
                        force,
                        ind,
                        tail,
                    });
                    p.space = true;
                } else {
                    p.newline(ind + p.tab);
                    st.push(Frame {
                        d: x,
                        flat,
                        force,
                        ind: ind + p.tab,
                        tail,
                    });
                }
            }
            Kind::Mark(m) => marks[m as usize] = p.lines,
            Kind::Brace(m) => {
                if !p.at_start
                    && (p.cur() + 2 > width || (p.lines > marks[m as usize] && !p.closes_only(ind)))
                {
                    p.newline(ind);
                }
                p.space = true;
                p.toks.push(u32::MAX);
                p.put("{", 1);
            }
            Kind::Shut(m) => {
                if p.lines > marks[m as usize] || p.cur() + 1 + tail > width {
                    p.newline(ind);
                }
                p.toks.push(u32::MAX);
                p.put("}", 1);
            }
            Kind::Else(m, i) => {
                if p.at_start {
                } else if p.cur() + 7 > width
                    || (p.lines > marks[m as usize]
                        && (p.out.ends_with(b"?") || !p.closes_only(ind)))
                {
                    p.newline(ind);
                }
                p.space = true;
                p.toks.push(i);
                p.put("else", 4);
                p.space = true;
                p.toks.push(u32::MAX);
                p.put("{", 1);
            }
        }
    }
    *out = Printed {
        text: String::from_utf8(p.out).expect("only whole words are copied"),
        toks: p.toks,
        comments: p.comments,
    };
}

/// Removes trailing whitespace, except the two or more spaces that mean a line break in doc
/// comments.
pub(crate) fn trim_comment(s: &str, k: CommentKind) -> &str {
    if matches!(k, CommentKind::OuterDoc | CommentKind::InnerDoc) && s.ends_with("  ") {
        s
    } else {
        s.trim_end()
    }
}

impl Ir<'_> {
    /// Picks a shape; there always is one. The second value tells whether the outermost level must
    /// break.
    fn choose(
        &self,
        rule: &Rule,
        col: u32,
        ind: u32,
        tail: u32,
        w: u32,
        moved: impl Fn(u32) -> bool,
    ) -> (D, bool) {
        let tab = self.tab;
        let d = match *rule {
            Rule::List {
                hug,
                chain,
                next,
                special,
                rest,
                vert,
            } => {
                if let Some((h, hw)) = hug
                    && col + 1 + hw <= w
                {
                    if let Some((lines, f)) = chain
                        && lines < 5
                        && f < INF
                        && ind + tab + f < w
                    {
                        return (vert, false);
                    }
                    if ind + tab + next < w {
                        return (vert, false);
                    }
                    return (h, false);
                }
                if let Some((s, a, b)) = special
                    && ind + tab + a <= w
                    && ind + tab + b <= w
                {
                    return (s, false);
                }
                rest
            }
            Rule::Chain {
                vert,
                all,
                all_doc,
                hug,
                last_flat,
                root_flat,
            } => {
                let room = tab.saturating_sub(col.saturating_sub(ind)).min(8) as usize;
                if all & (1 << room) != 0 {
                    return (all_doc, false);
                }
                let v = vert[room];
                if let Some(Hugged {
                    doc,
                    before,
                    head,
                    open,
                    ..
                }) = hug
                    && col + before + head > w
                    && cap(ind + tab + last_flat + tail) > w
                    && col + before + open.0 <= w
                    && ind + tab + open.1 <= w
                {
                    return (doc, false);
                }
                if let Some(Hugged {
                    doc: h,
                    before,
                    head,
                    lines,
                    long: false,
                    ..
                }) = hug
                    && col + before + head <= w
                {
                    if before > root_flat && last_flat < INF && col + before + last_flat + tail <= w
                    {
                        return (v, false);
                    }
                    let own_line = last_flat < INF && ind + tab + last_flat + tail <= w;
                    if lines >= 5 || !own_line {
                        return (h, false);
                    }
                }
                v
            }
            Rule::Assign {
                lhs,
                rhs,
                same,
                next,
                root,
            } => {
                let l = self.flat(lhs);
                let r = self.a(rhs);
                let c = col + l + 1;
                if c <= w {
                    if (r.flat < INF && c + r.flat + tail > w && ind + tab + r.flat + tail <= w)
                        || (c + r.head > w && r.head < c)
                        || ((root || r.flat >= INF) && c + r.open > w && ind + tab + r.open <= w)
                    {
                        return (next, false);
                    }
                }
                same
            }
            Rule::Guard { one, two, start } => {
                let fits = col + self.flat(one) + tail <= w;
                if !moved(start) && (fits || col <= ind + tab) {
                    one
                } else {
                    two
                }
            }
            Rule::Arm {
                one,
                wrap,
                guard,
                body,
                extend,
                whole,
                semi,
            } => {
                let b = self.a(body);
                let c = col + 1;
                if guard.is_some_and(moved) {
                    // Do not go on after a line that has only the guard
                    wrap
                } else if b.flat < INF && c + b.flat < w {
                    one
                } else if b.flat < INF && ind + tab + b.flat + semi <= w {
                    wrap
                } else if extend && c + if whole { b.open } else { b.head } <= w {
                    one
                } else {
                    wrap
                }
            }
            Rule::Typed {
                decl,
                prefix,
                ty,
                value,
                same,
                out,
                open,
                whole,
            } => {
                let t = self.a(ty);
                if col + decl <= w {
                    same
                } else if !t.can_break
                    || cap(ind + tab + t.flat + 3 + value + tail) <= w
                    || ind + tab + whole <= w
                    || col + prefix + t.head > w
                    || ind + whole > w
                {
                    out
                } else {
                    open
                }
            }
            Rule::Fits { one, width, vert } => {
                if col + width <= w {
                    one
                } else {
                    vert
                }
            }
            Rule::Below { one, next } => {
                if ind + tab + self.flat(one) + tail <= w {
                    next
                } else {
                    one
                }
            }
            Rule::Head { one, head, vert } => {
                if col + head <= w {
                    one
                } else {
                    vert
                }
            }
        };
        (d, false)
    }
}
const _: () = assert!(size_of::<Attr>() == 16 && size_of::<Kind>() == 16);
