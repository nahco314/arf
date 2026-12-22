//! Builds Docs from the syntax tree. Each node gets its Doc once, and candidates share it by
//! number.

mod expr;
mod few;
mod item;
mod macros;
mod order;
mod pat;
mod plain;
mod ty;

use crate::config::{Config, Edition};
use crate::ir::*;
use crate::lexer::{BLANK, COMMENT, CommentKind, JOINT, NL, T, TALL, Tokens};
use crate::tree::{El, Id, N, Tree};
use few::Few;

pub struct Fmt<'a> {
    pub ir: Ir<'a>,
    src: &'a str,
    t: &'a Tokens,
    tree: &'a Tree,
    cfg: &'a Config,
    /// Comments that have become a Doc.
    taken: Vec<bool>,
    /// Finished expressions. 0 means not yet.
    memo: Vec<D>,
    /// Inside macro arguments, where no token may be added or removed.
    in_macro: bool,
    /// Chains that can open just their last segment when passed as the only argument.
    hugs: Vec<(D, Hug)>,
    /// Closures whose parameters do not fit on one line.
    wide_params: Vec<Id>,
    /// The token that closes the current `macro_rules!` arm.
    arm_end: u32,
    /// Closures whose body may be wrapped in braces: as they are, and wrapped.
    closures: Vec<(D, D)>,
    /// Token ranges that may be reordered.
    pub reordered: Vec<(u32, u32)>,
    /// What the `Plain` leaves stand for.
    lazy: Vec<plain::Lazy>,
    /// The expression that starts at the start of a line, as a statement.
    line: Id,
    /// No leaves for fields and arguments, because the widths of their shapes are needed.
    exact: bool,
}

#[derive(Clone, Copy)]
struct Hug {
    doc: D,
    lines: u16,
    last_flat: u32,
}

/// How to print a list with one item per line.
#[derive(Clone, Copy)]
struct Vert {
    sep: D,
    /// Is there a separator after the last item too?
    trailing: bool,
    blanks: bool,
    align: bool,
}

/// Memory that is kept from one file to the next.
#[derive(Default)]
pub struct Scratch {
    ir: Buffers,
    taken: Vec<bool>,
    memo: Vec<D>,
    lazy: Vec<plain::Lazy>,
    pub printed: Printed,
    pub reordered: Vec<(u32, u32)>,
}

/// Formats into `buf.printed`. `false` if the whole file is skipped.
pub fn build(src: &str, t: &Tokens, tree: &Tree, cfg: &Config, buf: &mut Scratch) -> bool {
    if is_skipped(src, t, tree, 0) {
        return false;
    }
    let mut taken = std::mem::take(&mut buf.taken);
    taken.clear();
    taken.resize(t.comments.len(), false);
    let mut memo = std::mem::take(&mut buf.memo);
    memo.clear();
    memo.resize(tree.nodes.len(), 0);
    let mut reordered = std::mem::take(&mut buf.reordered);
    reordered.clear();
    let mut lazy = std::mem::take(&mut buf.lazy);
    lazy.clear();
    let mut f = Fmt {
        ir: Ir::new(src, t, cfg, std::mem::take(&mut buf.ir)),
        src,
        t,
        tree,
        cfg,
        taken,
        memo,
        in_macro: false,
        hugs: Vec::new(),
        wide_params: Vec::new(),
        closures: Vec::new(),
        arm_end: 0,
        reordered,
        lazy,
        line: 0,
        exact: false,
    };
    let root = f.file();
    print(&mut f, root, cfg, &mut buf.printed);
    buf.ir = f.ir.into_buffers();
    buf.taken = f.taken;
    buf.memo = f.memo;
    buf.reordered = f.reordered;
    buf.lazy = f.lazy;
    true
}

/// Is `rustfmt::skip` on it?
pub(crate) fn is_skipped(src: &str, t: &Tokens, tree: &Tree, id: Id) -> bool {
    tree.children(id)
        .take_while(|&c| matches!(tree.kind(c), N::Attr | N::InnerAttr))
        .any(|c| {
            let n = tree.get(c);
            (n.lo..n.hi).any(|i| {
                t.text(src, i) == "rustfmt_skip"
                    || t.text(src, i) == "rustfmt" && i + 3 < n.hi && t.text(src, i + 3) == "skip"
            })
        })
}

fn is_ident(k: T) -> bool {
    matches!(
        k,
        T::Ident
            | T::RawIdent
            | T::MacroVar
            | T::SelfLower
            | T::SelfUpper
            | T::Super
            | T::Crate
            | T::Underscore
            | T::Await
    )
}
fn is_lit(k: T) -> bool {
    matches!(
        k,
        T::Int | T::Float | T::Str | T::RawStr | T::Char | T::True | T::False
    )
}

impl<'a> Fmt<'a> {
    // ---- Tree and tokens ----
    #[inline]
    fn k(&self, id: Id) -> N {
        self.tree.kind(id)
    }
    #[inline]
    fn lo(&self, id: Id) -> u32 {
        self.tree.get(id).lo
    }
    #[inline]
    fn hi(&self, id: Id) -> u32 {
        self.tree.get(id).hi
    }
    #[inline]
    fn tk(&self, i: u32) -> T {
        self.t.list[i as usize].kind
    }
    fn text(&self, i: u32) -> &'a str {
        self.t.text(self.src, i)
    }
    fn child(&self, id: Id, k: N) -> Option<Id> {
        self.tree.child(id, k)
    }
    fn kids(&self, id: Id) -> Few<Id> {
        self.tree.children(id).collect()
    }
    /// The children without attributes.
    fn parts(&self, id: Id) -> Few<Id> {
        self.tree
            .children(id)
            .filter(|&c| !matches!(self.k(c), N::Attr | N::InnerAttr))
            .collect()
    }
    fn joint(&self, i: u32) -> bool {
        self.t.list[i as usize].flags & JOINT != 0
    }
    fn is_2(&self, i: u32, a: T, b: T) -> bool {
        self.tk(i) == a && self.joint(i) && self.tk(i + 1) == b
    }
    fn style(&self, e: Edition) -> bool {
        self.cfg.style_edition >= e
    }

    // ---- Comments ----
    /// The comments right before `i` that were not printed yet.
    fn pending(&self, i: u32) -> std::ops::Range<usize> {
        if self.t.list[i as usize].flags & COMMENT == 0 {
            return 0..0;
        }
        let mut r = self.t.comments_before(i);
        while r.start < r.end && self.taken[r.start] {
            r.start += 1;
        }
        r
    }
    fn has_pending(&self, i: u32) -> bool {
        !self.pending(i).is_empty()
    }
    fn take(&mut self, c: usize) -> D {
        self.taken[c] = true;
        self.ir.comment(c as u32)
    }
    fn is_line_comment(&self, c: usize) -> bool {
        !self.t.comments[c].block
    }
    fn is_tall(&self, c: usize) -> bool {
        let c = &self.t.comments[c];
        self.src[c.start as usize..c.end as usize].contains('\n')
    }
    /// Is there a comment in this token range that was not printed yet?
    fn comments_in(&self, lo: u32, hi: u32) -> bool {
        let c = &self.t.comments;
        let a = c.partition_point(|c| c.before < lo);
        let b = c.partition_point(|c| c.before < hi);
        (a..b).any(|i| !self.taken[i])
    }
    /// Is there a comment inside, not counting the ones right before `lo`?
    fn comments_inside(&self, id: Id) -> bool {
        self.comments_in(self.lo(id) + 1, self.hi(id))
    }

    /// A comment in a gap that no rule knows. It stays there. Includes the space after it.
    fn pre(&mut self, i: u32, deeper: bool) -> D {
        let r = self.pending(i);
        if r.is_empty() {
            return NIL;
        }
        let nl = if deeper { self.ir.indent(FRESH) } else { FRESH };
        let m = self.ir.mark();
        let opener = i > 0
            && matches!(
                self.tk(i - 1),
                T::LParen | T::LBrack | T::Lt | T::Bang | T::Dollar | T::Tilde
            );
        let mut line = false;
        for c in r {
            let f = self.t.comments[c].flags;
            // Block comments of one line stay inline
            if line || f & NL != 0 && (self.is_line_comment(c) || self.is_tall(c)) {
                self.ir.push(nl);
            } else if !(opener && self.ir.mark() == m) {
                self.ir.push(SPACE);
            }
            let d = self.take(c);
            self.ir.push(d);
            line = self.is_line_comment(c);
        }
        if line {
            // Do not indent a closing bracket
            let closer = matches!(self.tk(i), T::RParen | T::RBrack | T::RBrace | T::Gt);
            self.ir.push(if closer { FRESH } else { nl });
        } else if !matches!(
            self.tk(i),
            T::Comma | T::Semi | T::Colon | T::RParen | T::RBrack | T::Gt | T::Dot | T::Question
        ) || self.is_2(i, T::Dot, T::Dot)
        {
            self.ir.push(SPACE);
        }
        self.ir.cat(m)
    }
    fn tok(&mut self, i: u32) -> D {
        let t = self.ir.tok(i);
        if self.t.list[i as usize].flags & COMMENT == 0 {
            return t;
        }
        let p = self.pre(i, true);
        self.ir.seq(&[p, t])
    }
    fn push_tok(&mut self, i: u32) {
        if self.t.list[i as usize].flags & COMMENT != 0 {
            let p = self.pre(i, true);
            self.ir.push(p);
        }
        self.ir.push_tok(i);
    }

    // ---- Default spacing ----
    /// Is there a space between two neighbouring tokens?
    fn gap(&self, a: u32, b: u32) -> bool {
        use T::*;
        let (ka, kb) = (self.tk(a), self.tk(b));
        let ja = b == a + 1 && self.joint(a);
        // The end of `->` or `=>`
        let arrow =
            ka == Gt && a > 0 && matches!(self.tk(a - 1), Minus | T::Eq) && self.joint(a - 1);
        let path_end =
            |i: u32| ka == Colon && i > 0 && self.tk(i - 1) == Colon && self.joint(i - 1);
        match (ka, kb) {
            (_, Comma | Semi | RParen | RBrack) => false,
            (Hash, _) => a > 0 && self.text(a - 1) == "builtin",
            (LParen | LBrack | Dollar | Tilde, _) => false,
            (Colon, Colon) if ja && !path_end(a) => false,
            (Colon, _) => !path_end(a),
            (Lt, _) => false,
            (Minus | T::Eq, Gt) if ja => false,
            (_, Gt) => false,
            _ if arrow => true,
            (
                T::Eq | Plus | Minus | Star | Slash | Percent | Caret | Amp | Pipe | Bang | Dot,
                T::Eq,
            ) if ja => false,
            // After `..=`
            (T::Eq, _) if a > 0 && self.is_2(a - 1, Dot, T::Eq) => false,
            (_, Colon) => {
                b + 1 < self.t.len() as u32
                    && self.is_2(b, Colon, Colon)
                    && !(is_ident(ka)
                        || matches!(
                            ka,
                            Gt | Amp | LBrace | Bang | RParen | RBrace | Question | Star
                        ))
            }
            (Gt, LParen | Dot | LBrack | Question) => false,
            (Gt, _) => true,
            (_, Lt) => {
                matches!(
                    ka,
                    T::Eq
                        | Comma
                        | As
                        | Dyn
                        | Plus
                        | Pipe
                        | Return
                        | In
                        | Mut
                        | Const
                        | Lifetime
                        | Semi
                        | Where
                        | For
                        | RBrace
                        | At
                ) && !(ka == For)
            }
            (Minus, _) => false,
            (Bang, LBrace) => true,
            (Bang, _) => false,
            (_, Bang) => !(is_ident(ka) || matches!(ka, Amp | Star)),
            (Question, _) => false,
            (_, Question) => matches!(ka, Plus | Dyn | Impl | T::Eq | Comma),
            (Amp | Star, _) => false,
            (Dot, Dot) => !ja,
            (Dot, RBrace | If) => true,
            (Dot, _) => false,
            // `1. ..2.` and `x.0 .0`
            (T::Float, Dot) if self.text(a).ends_with('.') => true,
            (Int, Dot)
                if !self.joint(a) && a > 0 && self.tk(a - 1) == Dot && self.tk(b + 1) == Int =>
            {
                !self.style(Edition::E2024)
            }
            (_, Dot) => matches!(ka, Comma | LBrace | Pipe | T::Eq | At | In | Dot),
            (Pub | Fn | Unsafe, LParen) => false,
            // `mut(crate)` and `impl(in a::b)`
            (Mut | Impl, LParen) => {
                ka == Mut && a > 0 && self.tk(a - 1) == Amp
                    || !matches!(self.tk(b + 1), Crate | SelfLower | Super | In)
            }
            (_, LParen) => !(is_ident(ka) || ka == RParen),
            (_, LBrack) => !(is_ident(ka) || is_lit(ka) || matches!(ka, RParen | RBrack)),
            _ => true,
        }
    }
    /// Prints the node in source order with the default spacing.
    fn generic(&mut self, id: Id) -> D {
        let n = self.tree.get(id);
        if n.hi == n.lo + 1 {
            return self.tok(n.lo);
        }
        if self.is_path(id) {
            let p = self.pre(n.lo, true);
            let d = self.ir.joined(n.lo, n.hi);
            return self.ir.seq(&[p, d]);
        }
        self.range(id, n.lo, n.hi)
    }
    /// Is it a path without gaps and generic arguments?
    fn is_path(&self, id: Id) -> bool {
        let n = self.tree.get(id);
        matches!(n.kind, N::Path | N::PathType | N::PathPat)
            && (n.lo..n.hi).all(|i| {
                (is_ident(self.tk(i)) || self.tk(i) == T::Colon) && (i + 1 == n.hi || self.joint(i))
            })
    }
    /// The child nodes and tokens that are in `lo..hi`.
    fn range(&mut self, id: Id, lo: u32, hi: u32) -> D {
        let m = self.ir.mark();
        let mut prev = None;
        let mut after_vis = false;
        let tree = self.tree;
        for e in tree.elements(id) {
            let (a, b) = match e {
                El::Tok(i) => (i, i + 1),
                El::Node(c) => (self.lo(c), self.hi(c)),
            };
            if a < lo || b > hi || a == b {
                continue;
            }
            if let Some(p) = prev
                && (self.gap(p, a) || after_vis)
            {
                self.ir.push(SPACE);
            }
            match e {
                El::Tok(i) => self.push_tok(i),
                El::Node(c) => {
                    let d = self.node(c);
                    self.ir.push(d);
                }
            }
            prev = Some(b - 1);
            after_vis = matches!(e, El::Node(c) if matches!(self.k(c), N::Vis | N::ForBinder));
        }
        self.ir.cat(m)
    }
    /// Prints just the tokens with the default spacing, without looking at the tree.
    fn toks(&mut self, lo: u32, hi: u32) -> D {
        let m = self.ir.mark();
        for i in lo..hi {
            if i > lo && self.gap(i - 1, i) {
                self.ir.push(SPACE);
            }
            self.push_tok(i);
        }
        self.ir.cat(m)
    }
    fn raw(&mut self, lo: u32, hi: u32, shift: bool) -> D {
        // The comments before it are printed separately.
        let p = self.pre(lo, true);
        let r = if self.t.comments.is_empty() {
            0..0
        } else {
            let c = &self.t.comments;
            c.partition_point(|c| c.before <= lo)..c.partition_point(|c| c.before < hi)
        };
        for c in r {
            self.taken[c] = true;
        }
        let d = self.ir.raw(lo, hi, shift);
        self.ir.seq(&[p, d])
    }

    fn node(&mut self, id: Id) -> D {
        use N::*;
        match self.k(id) {
            PathType | RefType | PtrType | ArrayType | SliceType | NeverType | InferType
            | ParenType | ImplType | DynType | BareBounds | Bounds | TupleType | FnPtrType
            | GenericArgs | ParenArgs | Path | Segment | Bound | ForBinder | AssocArg | QSelf
            | Ret | Params | GenericParams | GenericParam | Param | SelfParam => self.ty(id),
            IdentPat | WildPat | RestPat | RefPat | TuplePat | ParenPat | SlicePat | PathPat
            | TupleStructPat | StructPat | PatField | RangePat | LitPat | OrPat | BoxPat
            | ConstPat => self.pat(id),
            Attr | InnerAttr => self.attr(id),
            TokenTree => self.raw(self.lo(id), self.hi(id), true),
            Vis => self.vis(id),
            Fn | Struct | Union | Enum | Trait | TraitAlias | Impl | Mod | Use | ExternCrate
            | ExternBlock | Const | Static | TypeAlias | MacroRules | MacroDef => {
                self.with_attrs(id, |f, id, lo| f.item(id, lo))
            }
            _ => self.expr(id),
        }
    }

    // ---- Lists ----
    /// Is there a comment between items that needs one item per line?
    fn list_comments(&self, items: &[Id], close: u32) -> bool {
        // At the end of a line, even a block comment belongs to the previous item
        let bad = |i: u32| {
            self.has_own(i)
                || self.has_pending(i)
                    && self.tk(i) != T::Comma
                    && self.t.list[i as usize].flags & NL != 0
        };
        items.iter().any(|&x| {
            let n = self.tree.get(x);
            bad(n.lo) || (self.tk(n.hi) == T::Comma && bad(n.hi))
        }) || bad(close)
    }
    /// Is there a comment before that needs its own line?
    fn has_own(&self, i: u32) -> bool {
        self.pending(i)
            .any(|c| self.is_line_comment(c) || self.t.comments[c].flags & NL != 0)
    }
    /// The comments before, keeping their line breaks.
    fn own(&mut self, i: u32) -> D {
        let m = self.ir.mark();
        for c in self.pending(i) {
            self.ir.push(if self.t.comments[c].flags & NL != 0 {
                HARD
            } else {
                SPACE
            });
            let c = self.take(c);
            self.ir.push(c);
        }
        self.ir.cat(m)
    }
    /// The line break or space after `own`.
    fn own_sep(&self, i: u32) -> D {
        let r = self.t.comments_before(i);
        if !r.is_empty()
            && self.t.comments[r.end - 1].block
            && self.t.list[i as usize].flags & NL == 0
        {
            SPACE
        } else {
            HARD
        }
    }
    /// The items of a list that no comment breaks. Comments after the trailing comma go to the last
    /// item.
    fn list_docs(
        &mut self,
        items: &[Id],
        close: u32,
        mut f: impl FnMut(&mut Self, Id) -> D,
    ) -> Few<D> {
        let mut docs = Few::default();
        for (i, &x) in items.iter().enumerate() {
            let d = f(self, x);
            let mut d = self.with_after(d, self.hi(x));
            if i + 1 == items.len() {
                d = self.with_after(d, close);
            }
            docs.push(d);
        }
        docs
    }
    /// Attaches the inline comments after an item to it.
    fn with_after(&mut self, d: D, next: u32) -> D {
        if !self.has_pending(next)
            || !matches!(
                self.tk(next),
                T::Comma | T::RParen | T::RBrack | T::RBrace | T::Gt
            )
        {
            return d;
        }
        let m = self.ir.mark();
        self.ir.push(d);
        for c in self.pending(next) {
            self.ir.push(SPACE);
            let c = self.take(c);
            self.ir.push(c);
        }
        self.ir.cat(m)
    }

    /// Pushes the comments before `i`, and then the line break before an item.
    /// If `item` is false, pushes only the comments.
    fn leading(&mut self, i: u32, first: &mut bool, blanks: bool, item: bool) {
        let nl = |f: u8, first: bool| {
            if f & BLANK != 0 && !first && blanks {
                EMPTY
            } else {
                HARD
            }
        };
        let r = self.pending(i);
        let last = r.end;
        let mut glued = false;
        for c in r {
            let x = self.t.comments[c];
            let own = x.flags & NL != 0 || *first;
            // A block comment with an item after it on the same line
            let inline =
                item && c + 1 == last && x.block && self.t.list[i as usize].flags & NL == 0;
            if own {
                self.ir.push(nl(x.flags, *first));
            } else if inline {
                self.ir.push(nl(0, *first));
            } else {
                self.ir.push(SPACE);
            }
            let d = self.take(c);
            self.ir.push(d);
            if inline {
                self.ir.push(SPACE);
                glued = true;
            }
            *first = false;
        }
        if item {
            if !glued {
                self.ir.push(nl(self.t.list[i as usize].flags, *first));
            }
            *first = false;
        }
    }

    /// Pushes items one per line. Each starts with a line break.
    fn vertical(
        &mut self,
        items: &[Id],
        close: u32,
        v: Vert,
        mut f: impl FnMut(&mut Self, Id) -> D,
    ) {
        let mut first = true;
        // A run of trailing comments: (where to put spaces, width of the item)
        let mut run: Vec<(usize, u32)> = Vec::new();
        let mut width = INF;
        for (n, &x) in items.iter().enumerate() {
            self.trailing(self.lo(x), first, v, &mut run, width);
            let blank = self.t.list[self.lo(x) as usize].flags & BLANK != 0;
            if self.has_pending(self.lo(x)) || blank && v.blanks {
                self.align(&mut run);
            }
            self.leading(self.lo(x), &mut first, v.blanks, true);
            let mut d = f(self, x);
            let next = self.hi(x);
            if !self.has_own(next)
                && (self.tk(next) == T::Comma || self.t.list[next as usize].flags & NL == 0)
            {
                d = self.with_after(d, next);
            }
            self.ir.push(d);
            let base = matches!(self.k(x), N::StructBase | N::RestPat)
                && !(self.k(x) == N::RestPat
                    && v.trailing
                    && close > 0
                    && self.tk(close) != T::RBrace);
            let last = n + 1 == items.len();
            if !base && (!last || v.trailing) {
                self.ir.push(v.sep);
                width = self.ir.flat(d).saturating_add(1);
            } else {
                width = self.ir.flat(d);
            }
            let next = self.hi(x);
            if self.tk(next) == T::Comma && next != close {
                self.trailing(next, false, v, &mut run, width);
                self.leading(next, &mut first, v.blanks, false);
            }
        }
        self.trailing(close, first, v, &mut run, width);
        self.leading(close, &mut first, v.blanks, false);
        self.align(&mut run);
    }
    /// Pushes the comments at the end of the previous item's line.
    fn trailing(&mut self, i: u32, first: bool, v: Vert, run: &mut Vec<(usize, u32)>, width: u32) {
        if first {
            return;
        }
        let mut any = false;
        for c in self.pending(i) {
            let x = self.t.comments[c];
            if x.flags & NL != 0
                || (x.block
                    && self.t.list[i as usize].flags & NL == 0
                    && !matches!(self.tk(i), T::Comma | T::RParen | T::RBrace | T::RBrack))
            {
                break;
            }
            if v.align && !any && width < INF {
                run.push((self.ir.mark(), width));
                let p = self.ir.pad(0);
                self.ir.push(p);
            }
            any = true;
            self.ir.push(SPACE);
            let d = self.take(c);
            self.ir.push(d);
        }
        if !any && self.tk(i) != T::Comma {
            self.align(run);
        }
    }
    fn align(&mut self, run: &mut Vec<(usize, u32)>) {
        let max = run.iter().map(|r| r.1).max().unwrap_or(0);
        for (at, w) in run.drain(..) {
            if w < max {
                let p = self.ir.pad(max - w);
                self.ir.replace(at, p);
            }
        }
    }

    /// `open`, indented `body`, line break, `close`
    fn block_of(&mut self, open: D, body: D, close: D) -> D {
        let b = self.ir.indent(body);
        self.ir.seq(&[open, b, HARD, close])
    }
    /// Pushes items separated by `, `.
    fn commas(&mut self, docs: &[D]) {
        for (i, &d) in docs.iter().enumerate() {
            if i > 0 {
                self.ir.push(COMMA);
                self.ir.push(SPACE);
            }
            self.ir.push(d);
        }
    }
    /// One line or one item per line. With comments, always one item per line.
    fn simple_list(
        &mut self,
        open: u32,
        items: &[Id],
        close: u32,
        trailing: bool,
        cap: u32,
        f: impl FnMut(&mut Self, Id) -> D,
    ) -> D {
        let o = self.tok(open);
        if items.is_empty() && !self.has_pending(close) {
            let c = self.tok(close);
            return self.ir.seq(&[o, c]);
        }
        if self.list_comments(items, close) {
            let v = Vert {
                sep: COMMA,
                trailing,
                blanks: false,
                align: true,
            };
            let m = self.ir.mark();
            self.vertical(items, close, v, f);
            let b = self.ir.cat(m);
            let c = self.tok(close);
            return self.block_of(o, b, c);
        }
        let docs = self.list_docs(items, close, f);
        let c = self.tok(close);
        let (one, v) = self.ir.list(o, &docs, c, trailing);
        let sum = docs.iter().fold(0, |s, &d| s + self.ir.flat(d))
            + 2 * docs.len().saturating_sub(1) as u32;
        self.ir.either_capped(one, v, sum <= cap || docs.len() == 1)
    }
    /// Does the list end with a comma?
    fn has_trailing_comma(&self, close: u32) -> bool {
        self.tk(close - 1) == T::Comma
    }
}

fn is_doc(k: CommentKind) -> bool {
    matches!(k, CommentKind::OuterDoc | CommentKind::InnerDoc)
}
