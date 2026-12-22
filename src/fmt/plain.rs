//! A shortcut for code that is formatted already.
//!
//! In most files, most lines stay as they are. When it is certain that a piece of code keeps its
//! text if it fits on the line, the source is taken as one leaf instead of building every shape
//! the piece could have. If the printer finds that it does not fit, it asks `expand` for the
//! shapes.
//!
//! A leaf has no place to break, unlike what it stands for. So it may only be used where nothing
//! looks at the first line of the broken shape: on a line of its own, or after fixed text.

use super::*;

/// What a leaf stands for.
#[derive(Clone, Copy)]
pub(super) struct Lazy {
    id: Id,
    /// The first token after the attributes.
    lo: u32,
    role: Role,
    in_macro: bool,
    arm_end: u32,
}

#[derive(Clone, Copy)]
pub(super) enum Role {
    /// A statement, and whether it is the last one.
    Stmt(bool),
    Expr,
    Arm,
    /// The declaration of a field.
    Field,
    /// A field of a struct literal.
    Init,
    /// `let pattern: type =`
    LetHead,
    /// `pattern in expression`
    ForHead,
    /// A function up to its body.
    FnHead,
    /// `impl` and the like, through the `{`.
    Header,
    Attr,
}

impl Fmt<'_> {
    /// The shapes of a leaf that does not fit.
    pub fn expand(&mut self, lazy: u32) -> D {
        let z = self.lazy[lazy as usize];
        self.in_macro = z.in_macro;
        self.arm_end = z.arm_end;
        match z.role {
            Role::Stmt(last) => self.statement_shapes(z.id, z.lo, last),
            Role::Expr => self.expr_new(z.id, false),
            Role::Arm => self.arm_shapes(z.id, false),
            Role::Field => self.field_shapes(z.id, z.lo),
            Role::Init => self.init_shapes(z.id, z.lo),
            Role::LetHead => self.let_head(z.id, z.lo),
            Role::ForHead => self.for_head(z.id),
            Role::FnHead => self.fn_head(z.id, z.lo),
            Role::Header => self.header_shapes(z.id, z.lo),
            Role::Attr => self.attr(z.id),
        }
    }
    fn leaf(&mut self, id: Id, lo: u32, hi: u32, role: Role) -> D {
        self.lazy.push(Lazy {
            id,
            lo,
            role,
            in_macro: self.in_macro,
            arm_end: self.arm_end,
        });
        self.ir.plain(lo, hi, self.lazy.len() as u32 - 1)
    }

    // ---- The places where a leaf may stand ----
    pub(super) fn plain_statement(&mut self, id: Id, lo: u32, last: bool) -> Option<D> {
        let hi = self.hi(id);
        let ok = self.short(lo, hi)
            && match self.k(id) {
                N::ExprStmt => {
                    let e = self.rest(id).next().unwrap();
                    let end = self.hi(e);
                    if end < hi {
                        end == hi - 1
                            && self.joint(end - 1)
                            && (self.is_plain(e) || self.plain_jump(e))
                    } else {
                        self.is_plain(e)
                    }
                }
                N::Let => {
                    let at = self.plain_let(id, lo);
                    at.is_some_and(|at| match self.tk(at) {
                        T::Semi => self.joint(at - 1),
                        T::Eq => {
                            let v = self.rest(id).find(|&c| self.lo(c) == at + 1);
                            self.space(at)
                                && v.is_some_and(|v| {
                                    self.hi(v) == hi - 1
                                        && self.tk(hi - 1) == T::Semi
                                        && self.joint(hi - 2)
                                        && self.is_plain(v)
                                })
                        }
                        _ => false,
                    })
                }
                N::Fn => {
                    // Without a body, or with an empty one
                    let end = match self.tk(hi - 1) {
                        T::Semi if self.joint(hi - 2) => hi - 1,
                        T::RBrace if self.tk(hi - 2) == T::LBrace => {
                            if !self.joint(hi - 2) || !self.space(hi - 3) {
                                return None;
                            }
                            hi - 2
                        }
                        _ => return None,
                    };
                    self.plain_type(lo, end)
                }
                N::Use => {
                    let t = self.child(id, N::UseTree).unwrap();
                    self.child(t, N::UseGroup).is_none() && self.words(lo, hi - 1)
                }
                _ => false,
            };
        ok.then(|| self.leaf(id, lo, hi, Role::Stmt(last)))
    }
    /// An expression on one line, where its shapes do not matter.
    pub(super) fn plain_expr(&mut self, id: Id) -> Option<D> {
        let (lo, hi) = (self.lo(id), self.hi(id));
        if self.memo[id as usize] != 0 {
            return Some(self.memo[id as usize]);
        }
        let ok = self.short(lo, hi)
            && !self.has_pending(lo)
            && match self.k(id) {
                N::LetCond => {
                    let mut k = self.tree.children(id);
                    let (p, v) = (k.next().unwrap(), k.next().unwrap());
                    let at = self.hi(p);
                    self.space(lo)
                        && self.space(at - 1)
                        && self.space(at)
                        && self.plain_pat(self.lo(p), at)
                        && self.is_plain(v)
                }
                _ => self.is_plain(id),
            };
        ok.then(|| {
            let d = self.leaf(id, lo, hi, Role::Expr);
            self.memo[id as usize] = d;
            d
        })
    }
    pub(super) fn plain_arm(&mut self, id: Id, lo: u32) -> Option<D> {
        let mut hi = self.hi(id);
        if !self.short(lo, hi) {
            return None;
        }
        let (p, mut body, next) = {
            let mut k = self.rest(id);
            (k.next()?, k.next()?, k.next())
        };
        let mut at = self.hi(p);
        let guard = self.k(body) == N::Guard;
        if guard {
            let c = self.inner(body);
            if !self.space(at - 1) || !self.space(at) || !self.is_plain(c) {
                return None;
            }
            at = self.hi(body);
            body = next?;
        }
        if !self.space(at - 1) || !self.joint(at) || !self.space(at + 1) {
            return None;
        }
        let empty = self.plain_block(body).is_some() && self.hi(body) == self.lo(body) + 2;
        let ok = if empty {
            self.joint(hi - 2)
        } else {
            hi += 1;
            self.tk(hi - 1) == T::Comma
                && self.joint(hi - 2)
                && (self.is_plain(body) || self.plain_jump(body))
        };
        if !ok || !self.plain_pat(self.lo(p), self.hi(p)) {
            return None;
        }
        let d = self.leaf(id, lo, hi, Role::Arm);
        // `match` counts the lines that its arms may take.
        let lines = 1 + guard as u16 + if empty || self.in_macro { 0 } else { 2 };
        if lines > 1 {
            self.ir.no_flat(d);
            self.ir.set_lines(d, lines);
        }
        Some(d)
    }
    pub(super) fn plain_field(&mut self, id: Id, lo: u32) -> Option<D> {
        let hi = self.hi(id);
        (self.short(lo, hi) && !self.has_pending(lo) && self.plain_type(lo, hi))
            .then(|| self.leaf(id, lo, hi, Role::Field))
    }
    pub(super) fn plain_init(&mut self, id: Id, lo: u32, value: Id) -> Option<D> {
        let hi = self.hi(id);
        let ok = self.short(lo, hi)
            && !self.has_pending(lo)
            && self.lo(value) == lo + 2
            && self.joint(lo)
            && self.space(lo + 1)
            && self.is_plain(value);
        ok.then(|| self.leaf(id, lo, hi, Role::Init))
    }
    pub(super) fn plain_let_head(&mut self, id: Id, lo: u32) -> Option<D> {
        let at = self.plain_let(id, lo)?;
        (self.tk(at) == T::Eq && self.short(lo, at + 1))
            .then(|| self.leaf(id, lo, at + 1, Role::LetHead))
    }
    pub(super) fn plain_for_head(&mut self, id: Id) -> Option<D> {
        let mut k = self.tree.children(id);
        let (p, v, body) = (k.next()?, k.next()?, k.next()?);
        let (lo, at, hi) = (self.lo(p), self.hi(p), self.hi(v));
        let ok = self.short(lo, hi)
            && !self.has_pending(lo)
            && !self.has_pending(self.lo(body))
            && self.space(at - 1)
            && self.space(at)
            && self.plain_pat(lo, at)
            && self.is_plain(v);
        ok.then(|| self.leaf(id, lo, hi, Role::ForHead))
    }
    pub(super) fn plain_fn_head(&mut self, id: Id, lo: u32, body: Id) -> Option<D> {
        let hi = self.lo(body);
        (self.short(lo, hi) && self.plain_type(lo, hi)).then(|| self.leaf(id, lo, hi, Role::FnHead))
    }
    pub(super) fn plain_header(&mut self, id: Id, lo: u32, list: Id) -> Option<D> {
        let hi = self.lo(list);
        (self.short(lo, hi) && self.space(hi - 1) && self.plain_type(lo, hi))
            .then(|| self.leaf(id, lo, hi + 1, Role::Header))
    }
    /// An attribute on its own line.
    pub(super) fn attr_line(&mut self, id: Id) -> D {
        let (lo, hi) = (self.lo(id), self.hi(id));
        let cap = match self.tk(lo + 2) {
            T::Ident if self.text(lo + 2) == "derive" => INF,
            _ => self.cfg.cap(70),
        };
        let ok = self.width(lo, hi) <= cap.min(self.cfg.max_width)
            && !self.has_pending(lo)
            && (lo..hi).all(|i| {
                let k = self.tk(i);
                is_ident(k)
                    || matches!(
                        k,
                        T::Hash
                            | T::Bang
                            | T::LBrack
                            | T::RBrack
                            | T::LParen
                            | T::RParen
                            | T::Comma
                            | T::Colon
                            | T::Eq
                            | T::Int
                    )
                    || k == T::Str && !self.spans_lines(i)
            })
            && self.spaced(lo, hi);
        if ok {
            self.leaf(id, lo, hi, Role::Attr)
        } else {
            self.attr(id)
        }
    }

    // ---- Spacing ----
    /// Width in bytes, which is never less than the number of columns.
    fn width(&self, lo: u32, hi: u32) -> u32 {
        self.t.list[hi as usize - 1].end - self.t.list[lo as usize].start
    }
    /// Can it fit on a line at all? This also bounds the work of looking closer.
    fn short(&self, lo: u32, hi: u32) -> bool {
        self.width(lo, hi) <= self.cfg.max_width
    }
    fn commented(&self, i: u32) -> bool {
        self.t.list[i as usize].flags & COMMENT != 0
    }
    /// Is it a string literal that spans lines?
    fn spans_lines(&self, i: u32) -> bool {
        self.t.list[i as usize].flags & TALL != 0
    }
    /// Is there one space after the token?
    fn space(&self, i: u32) -> bool {
        let end = self.t.list[i as usize].end;
        self.t.list[i as usize + 1].start == end + 1 && self.src.as_bytes()[end as usize] == b' '
    }
    fn all_joint(&self, lo: u32, hi: u32) -> bool {
        (lo..hi).all(|i| self.joint(i))
    }
    /// Is the spacing the default, with nothing in it that would be dropped?
    fn spaced(&self, lo: u32, hi: u32) -> bool {
        (lo + 1..hi).all(|i| {
            let dropped = matches!(self.tk(i), T::RParen | T::RBrack | T::RBrace | T::Gt)
                && matches!(self.tk(i - 1), T::Comma | T::Plus);
            !dropped
                && if self.joint(i - 1) {
                    !self.gap(i - 1, i)
                } else {
                    self.space(i - 1) && self.gap(i - 1, i)
                }
        })
    }
    /// The children after the attributes.
    fn rest(&self, id: Id) -> impl Iterator<Item = Id> {
        self.tree.children(id).skip_while(|&c| self.k(c) == N::Attr)
    }

    // ---- Is this certain to keep its text if it fits on the line? ----
    /// Words separated by one space, and paths without generic arguments.
    fn words(&self, lo: u32, hi: u32) -> bool {
        (lo..hi).all(|i| {
            let k = self.tk(i);
            is_ident(k)
                || matches!(
                    k,
                    T::Colon | T::Star | T::Use | T::Pub | T::As | T::LParen | T::RParen
                )
        }) && self.spaced(lo, hi)
            && self.joint(hi - 1)
    }
    /// A type, a path, or a declaration made of them.
    fn plain_type(&self, lo: u32, hi: u32) -> bool {
        (lo..hi).all(|i| {
            use T::*;
            let k = self.tk(i);
            let next = if i + 1 < hi { self.tk(i + 1) } else { Eof };
            match k {
                Comma | Lt | Gt | Amp | RParen | LBrack | RBrack | Semi | Lifetime | Mut
                | Const | Dyn | Plus | Minus | T::Eq | Question | Star | Int | As | T::Fn
                | Unsafe | Extern | Async | T::Trait | T::Mod | T::Static => true,
                // Restrictions like `impl(crate)`
                Pub | T::Impl => next != LParen || k == Pub && self.tk(i + 2) != In,
                Colon => {
                    !matches!(next, Comma | Gt | RParen | T::Eq | Semi | Eof)
                        && !self.is_triple_colon(i, hi)
                }
                // The space after a binder does not follow the usual rules
                T::For => next != Lt,
                Bang => !matches!(next, LParen | LBrack | LBrace),
                LParen => {
                    let close = self.t.list[i as usize].pair;
                    // The parameters of a function have no limit.
                    let params = i > lo
                        && self.joint(i - 1)
                        && (is_ident(self.tk(i - 1)) || self.tk(i - 1) == Gt);
                    params || close == i + 1 || self.width(i + 1, close) <= self.cfg.cap(60)
                }
                Str => !self.spans_lines(i),
                _ => is_ident(k),
            }
        }) && self.spaced(lo, hi)
    }
    /// `a:::b`, where the gap between `:` and `::` is missing.
    fn is_triple_colon(&self, i: u32, hi: u32) -> bool {
        i + 2 < hi && self.tk(i + 1) == T::Colon && self.tk(i + 2) == T::Colon
    }
    fn plain_pat(&self, lo: u32, hi: u32) -> bool {
        if hi == lo + 1 && is_ident(self.tk(lo)) {
            return true;
        }
        (lo..hi).all(|i| {
            use T::*;
            let k = self.tk(i);
            match k {
                Colon => !self.is_triple_colon(i, hi),
                Comma | LParen | RParen | LBrack | RBrack | RBrace | Amp | Mut | Ref | Dot
                | Minus | At | Int | Char | True | False | T::Eq => true,
                // A leading `|` is dropped, and the default spacing is wrong after `0..`.
                Pipe => {
                    i > lo
                        && !matches!(
                            self.tk(i - 1),
                            LParen | LBrack | LBrace | Comma | Colon | Amp | At | Pipe | Dot
                        )
                }
                LBrace => {
                    let close = self.t.list[i as usize].pair;
                    close > i + 1 && self.width(i + 1, close) <= self.cfg.cap(18)
                }
                Str | RawStr => !self.spans_lines(i),
                _ => is_ident(k),
            }
        }) && self.spaced(lo, hi)
    }
    /// `let pattern: type`. Returns the token after it, which follows without a gap or is a `=`
    /// after one space.
    fn plain_let(&self, id: Id, lo: u32) -> Option<u32> {
        let mut k = self.rest(id);
        let p = k.next()?;
        if self.lo(p) != lo + 1 || !self.space(lo) || !self.plain_pat(lo + 1, self.hi(p)) {
            return None;
        }
        let mut at = self.hi(p);
        if self.tk(at) == T::Colon {
            let ty = k.next()?;
            if !self.joint(at - 1) || !self.space(at) || !self.plain_type(at + 1, self.hi(ty)) {
                return None;
            }
            at = self.hi(ty);
        }
        (self.tk(at) != T::Eq || self.space(at - 1)).then_some(at)
    }
    /// `return`, `break` or `continue` with what follows. Not part of `is_plain`, because a `;` may
    /// be added.
    fn plain_jump(&self, id: Id) -> bool {
        let (lo, hi) = (self.lo(id), self.hi(id));
        if !matches!(self.k(id), N::Return | N::Break | N::Continue) {
            return false;
        }
        match self.tree.children(id).next() {
            Some(x) => {
                self.lo(x) == lo + 1 && self.gap(lo, lo + 1) && self.space(lo) && self.is_plain(x)
            }
            None => hi == lo + 1 || hi == lo + 2 && self.space(lo),
        }
    }
    fn is_plain(&self, id: Id) -> bool {
        use N::*;
        let (lo, hi) = (self.lo(id), self.hi(id));
        match self.k(id) {
            Lit => {
                !matches!(self.tk(lo), T::Str | T::RawStr | T::Float)
                    || !self.spans_lines(lo) && !self.text(lo).ends_with('.')
            }
            PathExpr => hi == lo + 1 || self.plain_type(lo, hi),
            Underscore => true,
            Paren => {
                let x = self.inner(id);
                self.k(x) != Paren && self.joint(lo) && self.joint(hi - 2) && self.is_plain(x)
            }
            Unary => self.joint(lo) && self.is_plain(self.inner(id)),
            RefExpr => {
                let x = self.inner(id);
                let at = self.lo(x);
                self.joint(lo)
                    && (at == lo + 1
                        || at == lo + 2 && self.tk(lo + 1) == T::Mut && self.space(lo + 1))
                    && self.is_plain(x)
            }
            Binary | N::Assign => {
                let mut k = self.tree.children(id);
                let (Some(l), Some(r)) = (k.next(), k.next()) else {
                    return false;
                };
                let (a, b) = (self.hi(l), self.lo(r));
                self.space(a - 1)
                    && self.all_joint(a, b - 1)
                    && self.space(b - 1)
                    && self.is_plain(l)
                    && self.is_plain(r)
            }
            Range => {
                let mut dots = (lo, hi);
                for x in self.tree.children(id) {
                    if self.lo(x) == lo {
                        dots.0 = self.hi(x);
                    } else {
                        dots.1 = self.lo(x);
                    }
                    if !self.is_plain(x) {
                        return false;
                    }
                }
                let (a, b) = dots;
                self.all_joint(a, b - 1)
                    && (a == lo || self.joint(a - 1))
                    && (b == hi || self.joint(b - 1) && !self.gap(b - 1, b))
            }
            Cast => {
                let mut k = self.tree.children(id);
                let (Some(x), Some(t)) = (k.next(), k.next()) else {
                    return false;
                };
                let a = self.hi(x);
                self.space(a - 1)
                    && self.space(a)
                    && self.plain_type(self.lo(t), hi)
                    && self.is_plain(x)
            }
            Index => {
                let mut k = self.tree.children(id);
                let (Some(x), Some(i)) = (k.next(), k.next()) else {
                    return false;
                };
                let a = self.hi(x);
                self.all_joint(a - 1, a + 1)
                    && self.joint(hi - 2)
                    && self.is_plain(x)
                    && self.is_plain(i)
            }
            Try => {
                let x = self.inner(id);
                // rustfmt counts the `?` of a chain twice.
                self.k(x) != Try
                    && self.joint(hi - 2)
                    && (!self.is_long_chain(x) || self.width(lo, hi) < self.cfg.cap(60))
                    && self.is_plain(x)
            }
            FieldExpr | N::Await => {
                let x = self.inner(id);
                let a = self.hi(x);
                hi == a + 2
                    && self.joint(a - 1)
                    && self.joint(a)
                    && self.fits_chain(id)
                    && self.is_plain(x)
            }
            MethodCall => {
                let x = self.inner(id);
                let a = self.hi(x);
                let Some(args) = self.child(id, Args) else {
                    return false;
                };
                let b = self.lo(args);
                self.all_joint(a - 1, a + 1)
                    && (b == a + 2 || self.plain_type(a + 1, b))
                    && self.joint(b - 1)
                    && self.fits_chain(id)
                    && self.is_plain(x)
                    && self.plain_list(args)
            }
            Call => {
                let mut k = self.tree.children(id);
                let (Some(f), Some(args)) = (k.next(), k.next()) else {
                    return false;
                };
                self.joint(self.hi(f) - 1) && self.is_plain(f) && self.plain_list(args)
            }
            Tuple | Array | Repeat => self.plain_list(id),
            StructLit => {
                let mut k = self.tree.children(id);
                let (Some(p), Some(body)) = (k.next(), k.next()) else {
                    return false;
                };
                let open = self.lo(body);
                self.space(open - 1)
                    && self.space(open)
                    && self.space(hi - 2)
                    && self.width(open + 1, hi - 1) <= self.cfg.cap(18)
                    && self.plain_type(self.lo(p), open)
                    && self.plain_items(body, |f, x| {
                        let lo = f.lo(x);
                        f.k(x) == StructField
                            && match f.tree.children(x).next() {
                                None => true,
                                Some(v) => {
                                    f.lo(v) == lo + 2
                                        && f.joint(lo)
                                        && f.space(lo + 1)
                                        && f.is_plain(v)
                                }
                            }
                    })
            }
            Closure => {
                let mut k = self.tree.children(id);
                let (Some(ps), Some(body)) = (k.next(), k.next()) else {
                    return false;
                };
                let at = self.lo(ps);
                self.k(ps) == ClosureParams
                    && (at == lo || at == lo + 1 && self.space(lo))
                    && self.joint(at)
                    && self.joint(self.hi(ps) - 2)
                    && self.space(self.hi(ps) - 1)
                    && self.is_plain(body)
                    && self.plain_items(ps, |f, x| f.plain_type(f.lo(x), f.hi(x)))
            }
            MacroCall => {
                let mut k = self.tree.children(id);
                let (Some(p), Some(args)) = (k.next(), k.next()) else {
                    return false;
                };
                let at = self.lo(args);
                matches!(self.tk(at), T::LParen | T::LBrack)
                    && self.all_joint(lo, self.hi(p))
                    && self.joint(self.hi(p))
                    && if self.k(args) == MacroArgs {
                        self.plain_list(args)
                    } else {
                        // It stays as it is in any case.
                        let (a, b) = (
                            self.t.list[at as usize].start,
                            self.t.list[hi as usize - 1].end,
                        );
                        (hi > at + 2 || self.joint(at))
                            && !self.src[a as usize..b as usize].contains('\n')
                            && !(at + 1..hi).any(|i| self.commented(i))
                    }
            }
            _ => false,
        }
    }
    /// Is it a chain of more than one segment?
    fn is_long_chain(&self, id: Id) -> bool {
        let link = |id| matches!(self.k(id), N::MethodCall | N::FieldExpr | N::Await);
        link(id) && {
            let mut x = self.inner(id);
            while self.k(x) == N::Try {
                x = self.inner(x);
            }
            link(x)
        }
    }
    fn fits_chain(&self, id: Id) -> bool {
        let cap = self.cfg.cap(60);
        self.width(self.lo(id), self.hi(id)) <= cap || !self.is_long_chain(id)
    }
    /// A bracketed list of expressions within its limit for one line.
    fn plain_list(&self, id: Id) -> bool {
        let (lo, hi) = (self.lo(id), self.hi(id));
        if hi == lo + 2 {
            return self.joint(lo);
        }
        self.joint(lo)
            && self.joint(hi - 2)
            && (self.width(lo + 1, hi - 1) <= self.cfg.cap(60) || {
                let mut k = self.tree.children(id);
                self.k(id) == N::Repeat
                    || k.next().is_some_and(|x| !self.is_nested_call(x)) && k.next().is_none()
            })
            && self.plain_items(id, Self::is_plain)
    }
    /// Is there `, ` between the items, or `; ` for an array with a length, and nothing after the
    /// last?
    fn plain_items(&self, id: Id, f: impl Fn(&Self, Id) -> bool) -> bool {
        let mut at = self.lo(id);
        for (i, x) in self.tree.children(id).enumerate() {
            if self.k(x) == N::MacroRepeat {
                continue;
            }
            let ok = self.lo(x) == at + 1
                && (i == 0
                    || matches!(self.tk(at), T::Comma | T::Semi)
                        && self.joint(at - 1)
                        && self.space(at));
            if !ok || !f(self, x) {
                return false;
            }
            at = self.hi(x);
        }
        at == self.hi(id) - 1
    }
}
