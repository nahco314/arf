//! 線形の中間表現（Doc）とプリンタ。
//!
//! すべての Doc は、作られた時点で桁に依存しない属性を持つ。プリンタは選んだ配置だけを
//! 1 回たどり、先読みも巻き戻しもしない。守るべき条件は docs/design.md の 3.5 を参照。

use crate::config::Config;
use crate::lexer::{CommentKind, T, Tokens};

/// Doc の番号。子の番号は必ず親より小さい。
pub type D = u32;

pub const INF: u32 = 1 << 28;

#[inline]
fn cap(n: u32) -> u32 {
    if n >= INF { INF } else { n }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Nl {
    /// 平らなら何も出さない。
    Soft,
    /// 平らなら空白。
    Line,
    Hard,
    /// 空行。
    Empty,
    /// 行頭でなければ改行。
    Fresh,
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Nil,
    /// 次に文字が来れば空白 1 つ。続けて置いても 1 つにまとまる。
    Space,
    /// `lo..hi`, single-line and copied from the source in one piece.
    Toks {
        lo: u32,
        hi: u32,
    },
    /// Like `Toks`, but it was not checked whether there is another shape if this one does not fit.
    Plain {
        lo: u32,
        hi: u32,
    },
    /// A string literal that spans lines.
    Tall(u32),
    /// Index into `STRS`.
    Str(u8),
    Comment(u32),
    /// 行末コメントをそろえる空白。
    Pad(u32),
    /// 原文のまま（トークンの範囲）。`shift` なら字下げだけそろえる。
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
    /// 要素を詰め込む。区切りは `, ` か、行頭にも置ける `| `。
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
    /// `Brace` のために、ヘッダの始まりの行を覚える。
    Mark(u32),
    /// ` {`。ヘッダが複数行で、最後の行が閉じ括弧だけでなければ次の行に置く。
    Brace(u32),
    /// `Mark` の後で改行し、いまの行が閉じ括弧だけなら字下げせずに、そうでなければ字下げして続ける。
    Tail(u32, D),
    /// 続きの行。いまの行が短ければ同じ行に、そうでなければ字下げして次の行に置く。
    Orphan(D),
    /// 空のブロックを閉じる `}`。`Mark` から改行があったか、続けて置けなければ次の行に置く。
    Shut(u32),
    /// `else {`。直前が閉じ括弧だけの行でなければ改行する。
    Else(u32, u32),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Attr {
    /// 1 行にした幅。1 行にできなければ INF。
    pub flat: u32,
    /// 割ったときの先頭行の幅。
    pub head: u32,
    /// 中は平らなまま、最初の強制改行までの幅。
    pub open: u32,
    /// Number of lines when only the outermost level is broken. Saturates.
    pub lines: u16,
    pub can_break: bool,
}

/// 最後の呼び出しの引数を開いたチェーン。
#[derive(Clone, Copy, Debug)]
pub struct Hugged {
    pub doc: D,
    /// 最後の呼び出しの手前までの幅。
    pub before: u32,
    /// 最後の呼び出しの先頭行の幅。
    pub head: u32,
    /// 先頭行が 1 行の上限を超えるので、開かないほうがよいか。
    pub long: bool,
    pub lines: u16,
    /// 引数を縦に置いて短く済むときの、名前と `(`、最も長い引数の幅。
    pub open: (u32, u32),
}

/// 1 行に収まらないときの候補の選び方。どれも属性だけを見て O(1) で決まる。
#[derive(Clone, Copy, Debug)]
pub enum Rule {
    /// 一覧の最後の要素だけを開くか、縦に並べるか。
    List {
        hug: Option<(D, u32)>,
        /// 1 引数がチェーンで、縦に置けば短く済むときの (行数, 平らな幅)。
        chain: Option<(u16, u32)>,
        /// 1 引数が 2 行で次の行なら 1 行になるときの幅。
        next: u32,
        special: Option<(D, u32, u32)>,
        rest: D,
        vert: D,
    },
    Chain {
        /// 根へ寄せる数ごとの縦の形。添字は空いている桁（0..=8）。
        vert: [D; 9],
        /// 全部が根に寄る場合に立つ。
        all: u16,
        all_doc: D,
        hug: Option<Hugged>,
        last_flat: u32,
        root_flat: u32,
    },
    /// `root` は、次の行に置けば根が 1 行に収まるなら置くか。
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
        /// パターンの始まりの `Mark`。
        start: u32,
    },
    /// 腕の `=>` の後ろ。`guard` は、パターンの終わりの `Mark`。
    Arm {
        one: D,
        wrap: D,
        guard: Option<u32>,
        body: D,
        extend: bool,
        whole: bool,
        semi: u32,
    },
    /// `名前: 型 = 値`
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
    /// 1 行の幅が（後続を除いて）収まれば `one`。
    Fits { one: D, width: u32, vert: D },
    /// 次の行なら 1 行に収まれば `next`。
    Below { one: D, next: D },
    /// `one` の先頭行が収まれば `one`。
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
    /// Concat を組み立てるための作業用スタック。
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
/// 行頭でなければ改行する。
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

/// 東アジアの全角などを 2 桁、結合文字を 0 桁と数える。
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
            ascii: src.is_ascii(),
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
        if !s.contains('\n') {
            let w = width_of(s);
            return self.leaf(kind, w);
        }
        let first = width_of(s.lines().next().unwrap_or(""));
        self.add(
            kind,
            Attr {
                flat: INF,
                head: first,
                open: first,
                lines: s.lines().count().min(u16::MAX as usize) as u16,
                can_break: true,
            },
        )
    }
    /// トークンそのもの。コメントは見ない。
    pub fn tok(&mut self, i: u32) -> D {
        let s = self.t.text(self.src, i);
        if matches!(self.t.kind[i as usize], T::Str | T::RawStr) {
            let d = self.text(Kind::Tall(i), s);
            if self.flat(d) < INF {
                self.kind[d as usize] = Kind::Toks { lo: i, hi: i + 1 };
            }
            return d;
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
    pub fn plain(&mut self, lo: u32, hi: u32) -> D {
        let w = self.width(self.slice(lo, hi));
        self.leaf(Kind::Plain { lo, hi }, w)
    }
    /// Pushes token `i`. Continues the previous span if the source already has the right
    /// spacing in between, so that runs like `pub fn name` become one leaf.
    pub fn push_tok(&mut self, i: u32) {
        if self.span != NIL
            && let Kind::Toks { hi, .. } = &mut self.kind[self.span as usize]
            && *hi == i
            && self.t.kind[i as usize] != T::Str
            && self.t.kind[i as usize] != T::RawStr
        {
            let (end, start) = (self.t.end[i as usize - 1], self.t.start[i as usize]);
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
        // 行コメントの後は必ず改行する。幅は折り方の判断に入れない。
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
    /// `m` 以降に積んだものを連結する。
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
    /// `one` が収まらなければ `rule` で選ぶ。`exp` は、割ったときの代表の形。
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
    /// 収まれば `one`、駄目なら `vert`。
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
    /// 前の要素に続けられなければ次の行へ移る葉。前の要素から見ると改行位置。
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
    /// 1 行の形を捨てたもの。
    pub fn broken(&self, d: D) -> D {
        match self.kind[d as usize] {
            Kind::Either { vert, .. } => vert,
            _ => d,
        }
    }
    pub fn set_head(&mut self, d: D, w: u32) {
        self.attr[d as usize].head = w;
    }
    /// `mark` から積んだものを 1 行に置いた幅。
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
        &self.src[self.t.start[lo as usize] as usize..self.t.end[hi as usize - 1] as usize]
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
    /// 出したトークンの番号（足した文字は `u32::MAX`）と、出力での位置。
    pub toks: Vec<u32>,
    pub comments: Vec<u32>,
}

struct Printer {
    /// Bytes, because short words are copied with a fixed length and then cut.
    out: Vec<u8>,
    /// いまの行の始まり。
    line_start: usize,
    lines: u32,
    /// いまの桁。行の先頭なら字下げの幅。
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
        // 行末の空白は残さない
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
    /// 複数行の文字列などを置いた後の桁。
    fn put_multi(&mut self, s: &str) {
        self.lead();
        self.out.extend_from_slice(s.as_bytes());
        match s.rfind('\n') {
            Some(i) => {
                self.lines += s.matches('\n').count() as u32;
                self.line_start = self.out.len() - (s.len() - i - 1);
                self.col = width_of(&s[i + 1..]);
            }
            None => self.col += width_of(s),
        }
    }
    /// いまの行が、字下げの直後の閉じ括弧だけか。
    fn closes_only(&self, ind: u32) -> bool {
        let line = &self.out[self.line_start..];
        let t = line.trim_ascii_start();
        t.iter()
            .all(|c| matches!(c, b')' | b']' | b'}' | b'?' | b'>' | b' '))
            && self.col.saturating_sub(t.len() as u32) <= ind
    }
    /// ブロックコメントと原文の写しで、2 行目以降の字下げをそろえる。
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
        // 行の始まりが文字列の中なら触らない
        let mut pos = base + s.find('\n').map_or(s.len(), |i| i + 1);
        let mut si = 0;
        let mut lines: Vec<(&str, bool, Option<u32>)> = Vec::new();
        let mut min = u32::MAX;
        for l in it {
            while si < strings.len() && strings[si].1 <= pos {
                si += 1;
            }
            let end = pos + l.len();
            // 行頭が文字列の中にある行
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
        // どの行も `*` で始まるコメントは、`/*` の `*` にそろえる
        let stars = stars && lines.iter().all(|l| l.0.trim_start().starts_with('*'));
        for (l, keep, w) in lines {
            self.newline(0);
            self.at_start = false;
            if keep {
                self.out.extend_from_slice(l.strip_suffix('\r').unwrap_or(l).as_bytes());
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

/// Returns `false` if a `Plain` did not fit.
pub fn print(ir: &Ir, root: D, config: &Config, out: &mut Printed) -> bool {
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
    p.out.reserve(ir.src.len() + ir.src.len() / 8 + 64);
    p.toks.reserve(ir.t.len() + ir.t.len() / 8);
    let mut marks = vec![0u32; ir.marks as usize];
    let mut st = vec![Frame {
        d: root,
        flat: false,
        force: false,
        ind: 0,
        tail: 0,
    }];
    let mut fits = true;
    while let Some(Frame {
        d,
        flat,
        force,
        ind,
        tail,
    }) = st.pop()
    {
        let a = &ir.attr[d as usize];
        match ir.kind[d as usize] {
            Kind::Nil => {}
            Kind::Space => p.space = true,
            Kind::Toks { lo, hi } | Kind::Plain { lo, hi } => {
                if matches!(ir.kind[d as usize], Kind::Plain { .. })
                    && !flat
                    && p.cur() + a.flat + tail > width
                {
                    fits = false;
                    break;
                }
                p.toks.extend(lo..hi);
                p.copy(
                    ir.src,
                    ir.t.start[lo as usize],
                    ir.t.end[hi as usize - 1],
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
                    ir.t.start[lo as usize] as usize,
                    ir.t.end[hi as usize - 1] as usize,
                );
                for i in lo..hi {
                    if i > lo {
                        p.comments.extend(ir.t.comments_before(i).map(|c| c as u32));
                    }
                }
                let text = &ir.src[s..e];
                if shift && a.lines > 1 {
                    let strings: Vec<_> = (lo..hi)
                        .filter(|&i| matches!(ir.t.kind[i as usize], T::Str | T::RawStr))
                        .map(|i| {
                            (
                                ir.t.start[i as usize] as usize,
                                ir.t.end[i as usize] as usize,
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
                        // 最後の要素の後ろには `,` などが付く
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
    fits
}

/// 行末の空白を落とす。doc コメントの、改行を表す 2 つ以上の空白は残す。
pub(crate) fn trim_comment(s: &str, k: CommentKind) -> &str {
    if matches!(k, CommentKind::OuterDoc | CommentKind::InnerDoc) && s.ends_with("  ") {
        s
    } else {
        s.trim_end()
    }
}

impl Ir<'_> {
    /// 候補を 1 つ選ぶ。必ず選べる。2 番目は「一番外側を必ず割る」か。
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
                    // ガードだけの行の後ろには続けない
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
