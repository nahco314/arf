//! Statements, items and attributes.

use super::*;

impl Fmt<'_> {
    // ---- Attributes ----
    pub(super) fn has_attr(&self, id: Id) -> bool {
        self.tree
            .children(id)
            .next()
            .is_some_and(|c| self.k(c) == N::Attr)
    }
    /// Puts each attribute on its own line and builds the rest with `f`, whose third argument is
    /// the first token after them.
    pub(super) fn with_attrs(&mut self, id: Id, f: impl FnOnce(&mut Self, Id, u32) -> D) -> D {
        if !self.has_attr(id) {
            return f(self, id, self.lo(id));
        }
        let m = self.ir.mark();
        let mut next = self.lo(id);
        let mut any = false;
        let attrs: Few<Id> = self
            .tree
            .children(id)
            .take_while(|&c| self.k(c) == N::Attr)
            .collect();
        let mut i = 0;
        while i < attrs.len() {
            let a = attrs[i];
            if any {
                self.between(self.lo(a));
            }
            any = true;
            // Merge `#[derive(…)]` attributes in a row
            let mut j = i + 1;
            while j < attrs.len()
                && self.is_derive(attrs[j - 1])
                && self.is_derive(attrs[j])
                && self.t.list[self.lo(attrs[j]) as usize].flags & (BLANK | COMMENT) == 0
            {
                j += 1;
            }
            let d = if j > i + 1 {
                self.derives(&attrs[i..j])
            } else {
                self.attr_line(a)
            };
            self.ir.push(d);
            next = self.hi(attrs[j - 1]);
            i = j;
        }
        self.between(next);
        let d = f(self, id, next);
        self.ir.push(d);
        self.ir.cat(m)
    }
    fn is_derive(&self, a: Id) -> bool {
        let (lo, hi) = (self.lo(a), self.hi(a));
        self.text(lo + 2) == "derive"
            && self.is_meta(lo + 2, hi - 1)
            && !self.comments_in(lo + 1, hi)
    }
    fn derives(&mut self, attrs: &[Id]) -> D {
        let items: Vec<(u32, u32)> = attrs
            .iter()
            .flat_map(|&a| self.meta_items(self.lo(a) + 3))
            .collect();
        let (lo, hi) = (self.lo(attrs[0]), self.hi(attrs[attrs.len() - 1]));
        let (path, o) = (self.toks(lo, lo + 3), self.tok(lo + 3));
        let l = self.meta_list(path, o, &items, hi - 1, true);
        let c = self.tok(hi - 1);
        self.ir.seq(&[l, c])
    }
    /// Comments and line break after an attribute. Blank lines are removed.
    fn between(&mut self, i: u32) {
        let mut first = false;
        self.leading(i, &mut first, false, true);
    }
    pub(super) fn attr(&mut self, id: Id) -> D {
        let n = self.tree.get(id);
        let body = if self.k(id) == N::InnerAttr {
            n.lo + 3
        } else {
            n.lo + 2
        };
        if !self.is_meta(body, n.hi - 1) {
            let d = self.toks(n.lo, body);
            // If an attribute is not understood and spans lines, it stays as it is
            let multi = (body + 1..n.hi).any(|i| self.t.list[i as usize].flags & NL != 0);
            let b = if multi {
                self.raw(body, n.hi, false)
            } else {
                self.toks(body, n.hi)
            };
            return self.ir.seq(&[d, b]);
        }
        let o = self.toks(n.lo, body);
        let b = self.meta(body, n.hi - 1);
        let c = self.tok(n.hi - 1);
        self.ir.seq(&[o, b, c])
    }
    /// Is this `path`, `path = value`, `path(list)` or a literal?
    fn is_meta(&self, lo: u32, hi: u32) -> bool {
        if lo >= hi {
            return false;
        }
        if is_lit(self.tk(lo)) {
            return hi == lo + 1;
        }
        let mut i = lo;
        if self.is_2(i, T::Colon, T::Colon) {
            i += 2;
        }
        loop {
            if i >= hi || !(is_ident(self.tk(i)) || self.tk(i) as u8 >= T::As as u8) {
                return false;
            }
            i += 1;
            if i < hi && self.is_2(i, T::Colon, T::Colon) {
                i += 2;
            } else {
                break;
            }
        }
        if i == hi {
            return true;
        }
        match self.tk(i) {
            T::Eq => i + 2 == hi && is_lit(self.tk(i + 1)),
            T::LParen if self.t.list[i as usize].pair == hi - 1 => {
                self.meta_items(i).iter().all(|&(a, b)| self.is_meta(a, b))
            }
            _ => false,
        }
    }
    fn meta_items(&self, open: u32) -> Vec<(u32, u32)> {
        let close = self.t.list[open as usize].pair;
        let mut v = Vec::new();
        let (mut i, mut a) = (open + 1, open + 1);
        while i < close {
            match self.tk(i) {
                T::Comma => {
                    v.push((a, i));
                    a = i + 1;
                }
                T::LParen | T::LBrack | T::LBrace => i = self.t.list[i as usize].pair,
                _ => {}
            }
            i += 1;
        }
        if a < close {
            v.push((a, close));
        }
        v
    }
    fn meta(&mut self, lo: u32, hi: u32) -> D {
        let mut i = lo;
        while i < hi && self.tk(i) != T::LParen {
            i += 1;
        }
        if i == hi {
            return self.toks(lo, hi);
        }
        let path = self.toks(lo, i);
        let items = self.meta_items(i);
        let o = self.tok(i);
        self.meta_list(path, o, &items, hi, self.text(lo) == "derive")
    }
    /// From `path(` to the `)` before `hi`.
    fn meta_list(&mut self, path: D, o: D, items: &[(u32, u32)], hi: u32, derive: bool) -> D {
        let bad = |f: &Self, i: u32| {
            f.pending(i)
                .any(|c| f.is_line_comment(c) || f.t.comments[c].flags & NL != 0)
        };
        if items.iter().any(|&(a, b)| bad(self, a) || bad(self, b)) || bad(self, hi - 1) {
            let m = self.ir.mark();
            let mut first = true;
            for &(a, b) in items {
                self.leading(a, &mut first, false, true);
                let d = self.meta(a, b);
                self.ir.push(d);
                if b < hi - 1 {
                    self.ir.push(COMMA);
                }
                if self.tk(b) == T::Comma {
                    self.leading(b, &mut first, false, false);
                }
            }
            self.leading(hi - 1, &mut first, false, false);
            let b = self.ir.cat(m);
            let c = self.tok(hi - 1);
            let l = self.block_of(o, b, c);
            return self.ir.seq(&[path, l]);
        }
        let docs: Few<D> = items
            .iter()
            .map(|&(a, b)| {
                let d = self.meta(a, b);
                self.with_after(d, b)
            })
            .collect();
        let c = self.tok(hi - 1);
        let one = self.ir.row(o, &docs, c);
        if docs.is_empty() {
            return self.ir.seq(&[path, one]);
        }
        let sum = self.ir.flat(one).saturating_sub(2);
        let trailing = derive || self.has_trailing_comma(hi - 1);
        let vert = self.ir.column(o, &docs, c, trailing);
        let l = if docs.len() == 1 && self.ir.a(docs[0]).can_break {
            // If there is only one, open its contents
            let h = self.ir.force(docs[0]);
            let hug = self.ir.seq(&[o, h, c]);
            let head = self.ir.a(hug).head;
            let flat = self.ir.flat(one);
            self.ir.choice(
                one,
                Rule::Head {
                    one: hug,
                    head,
                    vert,
                },
                hug,
                flat,
            )
        } else {
            self.ir.either_capped(
                one,
                vert,
                derive || sum <= self.cfg.cap(70) || docs.len() == 1,
            )
        };
        self.ir.seq(&[path, l])
    }
    pub(super) fn is_skipped(&self, id: Id) -> bool {
        is_skipped(self.src, self.t, self.tree, id)
    }

    // ---- Sequences of statements and items ----
    pub(super) fn file(&mut self) -> D {
        let m = self.ir.mark();
        self.statements(0, self.t.len() as u32 - 1);
        self.ir.cat(m)
    }
    pub(super) fn statements(&mut self, parent: Id, close: u32) {
        let items = self.kids(parent);
        let mut first = true;
        let m = self.ir.mark();
        let mut sorted = 0;
        for (i, &s) in items.iter().enumerate() {
            if i < sorted {
                continue;
            }
            if let Some(order) = self.sort_run(&items[i..]) {
                sorted = i + order.len();
                self.sorted_run(&items[i..sorted], &order, &mut first);
                continue;
            }
            let lo = self.lo(s);
            if self.k(s) == N::Empty {
                // Drop redundant `;`
                self.leading(lo, &mut first, true, false);
                continue;
            }
            self.leading(lo, &mut first, true, true);
            let last = items[i + 1..].iter().all(|&x| self.k(x) == N::Empty);
            let skipped = self.is_skipped(s)
                || self
                    .child(s, N::ItemList)
                    .is_some_and(|l| self.is_skipped(l));
            let d = if self.k(s) == N::InnerAttr {
                self.attr_line(s)
            } else if skipped {
                self.raw(lo, self.hi(s), false)
            } else {
                self.statement(s, last)
            };
            self.ir.push(d);
        }
        self.leading(close, &mut first, true, false);
        // Start and end of the file
        if parent == 0 {
            if self.ir.mark() > m {
                self.ir.replace(m, NIL);
                self.ir.push(HARD);
            }
        }
    }
    /// Sorted declarations. Trailing comments and doc comments move along.
    fn sorted_run(&mut self, items: &[Id], order: &[usize], first: &mut bool) {
        let lo = self.lo(items[0]);
        self.reordered.push((lo, self.hi(items[items.len() - 1])));
        // Comments that do not belong to the first declaration stay in place
        let r = self.pending(lo);
        let doc = r
            .clone()
            .rev()
            .take_while(|&c| self.t.comments[c].kind == CommentKind::OuterDoc)
            .count();
        let mut flags = self.t.list[lo as usize].flags;
        for c in r.start..r.end - doc {
            let x = self.t.comments[c];
            self.ir.push(if x.flags & NL == 0 && !*first {
                SPACE
            } else if x.flags & BLANK != 0 && !*first {
                EMPTY
            } else {
                HARD
            });
            let c = self.take(c);
            self.ir.push(c);
            *first = false;
        }
        if doc > 0 {
            flags = self.t.comments[r.end - doc].flags;
        }
        let mut docs = Vec::with_capacity(items.len());
        for &x in items {
            let m = self.ir.mark();
            for c in self.pending(self.lo(x)) {
                let c = self.take(c);
                self.ir.push(c);
                self.ir.push(HARD);
            }
            let d = self.statement(x, false);
            self.ir.push(d);
            for c in self.pending(self.hi(x)) {
                if self.t.comments[c].flags & NL != 0 {
                    break;
                }
                self.ir.push(SPACE);
                let c = self.take(c);
                self.ir.push(c);
            }
            docs.push(self.ir.cat(m));
        }
        for (i, &x) in order.iter().enumerate() {
            self.ir.push(if i == 0 && !*first && flags & BLANK != 0 {
                EMPTY
            } else {
                HARD
            });
            self.ir.push(docs[x]);
        }
        *first = false;
    }
    fn statement(&mut self, id: Id, last: bool) -> D {
        self.with_attrs(id, |f, id, lo| f.statement_body(id, lo, last))
    }
    fn statement_body(&mut self, id: Id, lo: u32, last: bool) -> D {
        self.plain_statement(id, lo, last)
            .unwrap_or_else(|| self.statement_shapes(id, lo, last))
    }
    pub(super) fn statement_shapes(&mut self, id: Id, lo: u32, last: bool) -> D {
        use N::*;
        match self.k(id) {
            // `pub const {}`
            ExprStmt if self.k(self.parts(id)[0]) == Vis => self.range(id, lo, self.hi(id)),
            ExprStmt => {
                let e = self.parts(id)[0];
                let semi = self.tk(self.hi(id) - 1) == T::Semi && self.hi(e) < self.hi(id);
                let stmt = !(last && !semi && self.style(Edition::E2024))
                    || (self.k(e) == BlockExpr && self.has_attr(id));
                self.line = e;
                let d = self.expr_in(e, stmt);
                if semi {
                    let s = self.tok(self.hi(id) - 1);
                    self.ir.seq(&[d, s])
                } else if last
                    && !self.in_macro
                    && self.hi(id) != self.arm_end
                    && matches!(self.k(self.strip(e)), Return | Break | Continue)
                {
                    self.ir.seq(&[d, SEMI])
                } else {
                    d
                }
            }
            Let => self.let_stmt(id, lo),
            _ => self.item(id, lo),
        }
    }
    /// `let pattern: type =`
    pub(super) fn let_head(&mut self, id: Id, lo: u32) -> D {
        let k = self.parts(id);
        let kw = self.toks(lo, self.lo(k[0]));
        let p = self.pat(k[0]);
        let mut lhs = self.ir.seq(&[kw, SPACE, p]);
        let mut at = self.hi(k[0]);
        if self.tk(at) == T::Colon {
            let c = self.tok(at);
            let t = self.node(k[1]);
            lhs = self.ir.seq(&[lhs, c, SPACE, t]);
            at = self.hi(k[1]);
        }
        if self.tk(at) != T::Eq {
            return lhs;
        }
        let eq = self.tok(at);
        self.ir.seq(&[lhs, SPACE, eq])
    }
    fn let_stmt(&mut self, id: Id, lo: u32) -> D {
        let k = self.parts(id);
        let end = self.hi(id) - 1;
        let i = if self.tk(self.hi(k[0])) == T::Colon {
            2
        } else {
            1
        };
        let lhs = self
            .plain_let_head(id, lo)
            .unwrap_or_else(|| self.let_head(id, lo));
        let semi = if self.tk(end) == T::Semi {
            self.tok(end)
        } else {
            NIL
        };
        let Some(&value) = k.get(i) else {
            return self.ir.seq(&[lhs, semi]);
        };
        let a = self.assign(lhs, value);
        let Some(&els) = k.get(i + 1) else {
            return self.ir.seq(&[a, semi]);
        };
        // let-else
        let block = self.inner(els);
        let (mark, mid) = self.ir.new_mark();
        let pre = self.pre(self.lo(els), false);
        let pre2 = self.pre(self.lo(block), true);
        let br = self.ir.else_(mid, self.lo(els));
        let v = self.expr(value);
        let simple = self
            .simple_block(block)
            .filter(|_| pre == NIL && pre2 == NIL);
        let body = self.block_body(block);
        let long = self.ir.seq(&[mark, a, SPACE, pre, br, pre2, body]);
        let long = self.ir.seq(&[long, semi]);
        self.ir.no_flat(long);
        let Some(x) = simple else { return long };
        let x = self.flat_expr(x);
        let kw = self.ir.tok(self.lo(els));
        let one = self.ir.seq(&[
            lhs, SPACE, v, SPACE, pre, kw, SPACE, LBRACE, SPACE, x, SPACE, RBRACE, semi,
        ]);
        let ok = self.ir.flat(one) <= self.cfg.cap(50);
        self.ir.either_capped(one, long, ok)
    }

    // ---- item ----
    pub(super) fn item(&mut self, id: Id, lo: u32) -> D {
        use N::*;
        match self.k(id) {
            Fn => self.function(id, lo),
            Struct | Union => self.struct_item(id, lo),
            Enum => self.enum_item(id, lo),
            Trait | Impl | Mod | ExternBlock => self.container(id, lo),
            Const | Static => self.const_item(id, lo),
            TypeAlias | TraitAlias => self.type_alias(id, lo),
            Use => self.use_item(id, lo),
            MacroRules => match self.macro_rules(id, lo) {
                Some(d) => d,
                None => self.raw(lo, self.hi(id), true),
            },
            MacroDef => self.raw(lo, self.hi(id), true),
            TokenTree => self.raw(lo, self.hi(id), true),
            _ => self.range(id, lo, self.hi(id)),
        }
    }
    pub(super) fn vis(&mut self, id: Id) -> D {
        self.toks(self.lo(id), self.hi(id))
    }
    /// The header up to the name, `lo..hi`
    fn head(&mut self, id: Id, lo: u32, hi: u32) -> D {
        self.range(id, lo, hi)
    }
    fn where_comments(&mut self, id: Id) -> D {
        self.child(id, N::Where)
            .map_or(NIL, |w| self.own(self.lo(w)))
    }
    fn where_(&mut self, id: Id, trailing: bool) -> Option<D> {
        let w = self.child(id, N::Where)?;
        let preds = self.kids(w);
        if preds.is_empty() {
            return None;
        }
        // Comments before `where` continue the header. The caller puts the line break or space
        // before it.
        let kw = self.ir.tok(self.lo(w));
        let m = self.ir.mark();
        let close = self.hi(w);
        // Comments after the clause belong to the token that follows
        let mut first = true;
        for (i, &p) in preds.iter().enumerate() {
            self.leading(self.lo(p), &mut first, !self.style(Edition::E2024), true);
            let d = self.with_attrs(p, |f, p, lo| f.predicate(p, lo));
            self.ir.push(d);
            if trailing || i + 1 < preds.len() {
                self.ir.push(COMMA);
            }
            let c = self.hi(p);
            if c < close && self.tk(c) == T::Comma {
                self.leading(c, &mut first, false, false);
            }
        }
        // Trailing comment of the last predicate
        if self.t.list[close as usize].flags & NL != 0 || self.has_own(close) {
            for c in self.pending(close) {
                if self.t.comments[c].flags & NL != 0 {
                    break;
                }
                self.ir.push(SPACE);
                let c = self.take(c);
                self.ir.push(c);
            }
        }
        let b = self.ir.cat(m);
        let b = self.ir.indent(b);
        Some(self.ir.seq(&[kw, b]))
    }
    fn predicate(&mut self, id: Id, lo: u32) -> D {
        let k = self.parts(id);
        let last = *k.last().unwrap();
        if self.k(last) != N::Bounds {
            return self.range(id, lo, self.hi(id));
        }
        let h = self.range(id, lo, self.lo(last));
        if self.lo(last) == self.hi(last) {
            return h;
        }
        let b = self.bounds(last);
        self.ir.seq(&[h, SPACE, b])
    }

    fn function(&mut self, id: Id, lo: u32) -> D {
        let Some(b) = self.child(id, N::Block) else {
            let head = self.fn_head(id, lo);
            let s = self.tok(self.hi(id) - 1);
            return self.ir.seq(&[head, s]);
        };
        // Comments before the `{` of the body
        let empty = self.tree.children(b).next().is_none() && !self.has_pending(self.hi(b) - 1);
        let plain = if empty {
            None
        } else {
            self.plain_fn_head(id, lo, b)
        };
        let head = plain.unwrap_or_else(|| self.fn_head(id, lo));
        let pre = self.pre(self.lo(b), false);
        let clause = self
            .child(id, N::Where)
            .is_some_and(|w| self.tree.children(w).next().is_some());
        let sep = if clause { HARD } else { SPACE };
        if self.is_skipped(b) {
            let d = self.raw(self.lo(b), self.hi(b), false);
            return self.ir.seq(&[head, sep, pre, d]);
        }
        let mut bd = self.block_body(b);
        if bd != RBRACE {
            return self.ir.seq(&[head, sep, pre, LBRACE, bd]);
        }
        let (mark, mid) = self.ir.new_mark();
        bd = self.ir.shut(mid);
        self.ir.seq(&[mark, head, sep, pre, LBRACE, bd])
    }
    /// Everything before the body or the `;`.
    pub(super) fn fn_head(&mut self, id: Id, lo: u32) -> D {
        let params = self.child(id, N::Params).unwrap();
        let g = self.child(id, N::GenericParams);
        let name_end = g.map_or(self.lo(params), |g| self.lo(g));
        let h = self.head(id, lo, name_end);
        let g = g.map_or(NIL, |g| self.node(g));
        let body = self.child(id, N::Block);
        let ret = self.child(id, N::Ret);
        let n = self.tree.get(params);
        let items = self.kids(params);
        let close = n.hi - 1;
        let comments = self.list_comments(&items, close);
        let attrs = items.iter().any(|&p| {
            self.tree
                .children(p)
                .filter(|&c| self.k(c) == N::Attr)
                .count()
                > 1
        });
        let trailing = !self.is_variadic(&items);
        let o = self.tok(n.lo);
        let mut one = None;
        let full_sig;
        if comments || attrs {
            let v = Vert {
                sep: COMMA,
                trailing,
                blanks: !self.style(Edition::E2024),
                align: true,
            };
            let m = self.ir.mark();
            self.vertical(&items, close, v, Self::param);
            let b = self.ir.cat(m);
            let c = self.tok(close);
            full_sig = self.block_of(o, b, c);
        } else {
            let docs = self.list_docs(&items, close, |f, p| f.param(p));
            let c = self.tok(close);
            let l = self.ir.row(o, &docs, c);
            one = Some(l);
            full_sig = if docs.is_empty() {
                l
            } else {
                self.ir.column(o, &docs, c, trailing)
            };
        }
        let mut r = NIL;
        if let Some(ret) = ret {
            let d = self.node(ret);
            r = self.ir.seq(&[SPACE, d]);
        }
        let wc = self.where_comments(id);
        let r = self.ir.seq(&[r, wc]);
        let w = self.where_(id, body.is_some());
        // Not `has_pending`, because this may run after the body.
        let empty = body.is_some_and(|b| {
            self.tree.children(b).next().is_none()
                && self.t.list[self.hi(b) as usize - 1].flags & COMMENT == 0
        });
        let w_own = w.map_or(NIL, |w| self.ir.seq(&[HARD, w]));
        let w_same = match w {
            Some(w) if ret.is_none() && !items.is_empty() && wc == NIL => self.ir.seq(&[SPACE, w]),
            _ => w_own,
        };
        let full = if items.is_empty() && one.is_some() && r != NIL {
            // Without parameters, put the return type on the next line
            let (br, d) = (HARD, self.ir.seq(&[r]));
            let c = self.ir.tok(close);
            if self.style(Edition::E2024) {
                self.ir.seq(&[h, g, full_sig, br, d, w_same])
            } else {
                self.ir.seq(&[h, g, o, br, c, d, w_same])
            }
        } else {
            self.ir.seq(&[h, g, full_sig, r, w_same])
        };
        match one {
            None => full,
            Some(l) => {
                let short = self.ir.seq(&[h, g, l, r, w_own]);
                let width = self
                    .ir
                    .flat(h)
                    .saturating_add(self.ir.flat(g))
                    .saturating_add(self.ir.flat(l))
                    .saturating_add(self.ir.flat(r));
                let extra = if w.is_some() {
                    0
                } else if body.is_none() {
                    1
                } else if empty {
                    3
                } else {
                    2
                };
                let exp = if w.is_some() { INF } else { width };
                self.ir.choice(
                    short,
                    Rule::Fits {
                        one: short,
                        width: width.saturating_add(extra),
                        vert: full,
                    },
                    full,
                    exp,
                )
            }
        }
    }

    /// `trait`, `impl`, `mod` and `extern`: a header and items.
    fn container(&mut self, id: Id, lo: u32) -> D {
        let Some(list) = self.child(id, N::ItemList) else {
            // `mod a;`
            return self.range(id, lo, self.hi(id));
        };
        if self.child(id, N::Where).is_none()
            && let Some(h) = self.plain_header(id, lo, list)
        {
            let b = self.block_body(list);
            return self.ir.seq(&[h, b]);
        }
        let wh = self.child(id, N::Where);
        let is_impl = self.k(id) == N::Impl;
        let head = self.container_head(id, lo, list);
        let empty =
            self.tree.children(list).next().is_none() && !self.has_pending(self.hi(list) - 1);
        let commented = wh.is_some_and(|w| self.comments_in(self.lo(w), self.lo(list) + 1));
        let wc = self.where_comments(id);
        let head = self.ir.seq(&[head, wc]);
        let w = self.where_(id, true);
        if let Some(w) = w {
            let own = self.ir.seq(&[HARD, w]);
            if empty && is_impl {
                let pre = self.pre(self.lo(list), false);
                let vert = self.ir.seq(&[head, own, HARD, pre, LBRACE, HARD, RBRACE]);
                let preds = self.kids(wh.unwrap());
                if commented || preds.len() != 1 || self.has_attr(preds[0]) {
                    return vert;
                }
                let kw = self.ir.tok(self.lo(wh.unwrap()));
                let p = self.predicate(preds[0], self.lo(preds[0]));
                let e = BRACES;
                let one = self.ir.seq(&[head, SPACE, kw, SPACE, p, SPACE, e]);
                return self.ir.either(one, vert);
            }
            let pre = self.pre(self.lo(list), false);
            let b = if empty {
                self.ir.seq(&[HARD, RBRACE])
            } else {
                self.block_body(list)
            };
            let b = if empty && self.k(id) == N::Trait {
                RBRACE
            } else {
                b
            };
            return self.ir.seq(&[head, own, HARD, pre, LBRACE, b]);
        }
        let h = self.open_header(head, list);
        let b = self.block_body(list);
        self.ir.seq(&[h, b])
    }
    /// The header before `where` and `{`.
    fn container_head(&mut self, id: Id, lo: u32, list: Id) -> D {
        let end = self.child(id, N::Where).unwrap_or(list);
        let end = self.lo(end);
        match self.child(id, N::Bounds) {
            Some(b) if self.k(id) == N::Trait => {
                let h = self.head(id, lo, self.lo(b));
                let b = self.bounds(b);
                self.ir.seq(&[h, SPACE, b])
            }
            _ if self.k(id) == N::Impl => self.impl_head(id, lo, end),
            _ => self.head(id, lo, end),
        }
    }
    /// Adds the `{`.
    fn open_header(&mut self, head: D, list: Id) -> D {
        let pre = self.pre(self.lo(list), false);
        let same = self.ir.seq(&[head, SPACE, pre, LBRACE]);
        if !self.ir.a(head).can_break {
            return same;
        }
        let next = self.ir.seq(&[head, HARD, pre, LBRACE]);
        let flat = self.ir.flat(same);
        self.ir.choice_of(same, next, flat)
    }
    /// A header without `where`, through the `{`.
    pub(super) fn header_shapes(&mut self, id: Id, lo: u32) -> D {
        let list = self.child(id, N::ItemList).unwrap();
        let head = self.container_head(id, lo, list);
        self.open_header(head, list)
    }
    fn impl_head(&mut self, id: Id, lo: u32, end: u32) -> D {
        let at = self.tree.elements(id).find_map(|e| match e {
            El::Tok(i) if self.tk(i) == T::For => Some(i),
            _ => None,
        });
        let Some(at) = at else {
            return self.head(id, lo, end);
        };
        // Keep the generics, the trait and `for Type` on the same line as far as they fit
        let t = self.range(id, at, end);
        let t = self.or_next(t);
        let g = self.child(id, N::GenericParams).map_or(at, |g| self.hi(g));
        if g >= at || self.has_pending(g) {
            let h = self.head(id, lo, at);
            return self.ir.seq(&[h, t]);
        }
        let h = self.head(id, lo, g);
        let r = self.range(id, g, at);
        let r = self.or_next(r);
        self.ir.seq(&[h, r, t])
    }
    /// On the next line if it does not fit on this one.
    fn or_next(&mut self, d: D) -> D {
        let one = self.ir.seq(&[SPACE, d]);
        let v = self.ir.seq(&[HARD, d]);
        let v = self.ir.indent(v);
        let flat = self.ir.flat(one);
        self.ir.choice(
            one,
            Rule::Fits {
                one,
                width: flat,
                vert: v,
            },
            v,
            flat,
        )
    }

    fn struct_item(&mut self, id: Id, lo: u32) -> D {
        let g = self.child(id, N::GenericParams);
        let wh = self.child(id, N::Where);
        let fields = self.child(id, N::Fields);
        let tuple = self.child(id, N::TupleFields);
        let body_at = fields.or(tuple).map_or(self.hi(id) - 1, |f| self.lo(f));
        let name_end = g.map_or(wh.map_or(body_at, |w| self.lo(w).min(body_at)), |g| {
            self.lo(g)
        });
        let h = self.head(id, lo, name_end);
        let g = g.map_or(NIL, |g| self.node(g));
        let head = self.ir.seq(&[h, g]);
        if let Some(t) = tuple {
            let f = self.tuple_fields(t);
            let wc = self.where_comments(id);
            let w = self
                .where_(id, false)
                .map_or(NIL, |w| self.ir.seq(&[wc, HARD, w]));
            let s = self.tok(self.hi(id) - 1);
            return self.ir.seq(&[head, f, w, s]);
        }
        let wc = self.where_comments(id);
        let head = self.ir.seq(&[head, wc]);
        let w = self.where_(id, fields.is_some());
        let own = w.map_or(NIL, |w| self.ir.seq(&[HARD, w]));
        let Some(f) = fields else {
            let s = self.tok(self.hi(id) - 1);
            return self.ir.seq(&[head, own, s]);
        };
        let pre = self.pre(self.lo(f), false);
        let sep = if w.is_some() { HARD } else { SPACE };
        let b = self.fields(f);
        self.ir.seq(&[head, own, sep, pre, LBRACE, b])
    }
    /// Named fields, from after the `{`.
    fn fields(&mut self, id: Id) -> D {
        let items = self.kids(id);
        let m = self.ir.mark();
        self.vertical(
            &items,
            self.hi(id) - 1,
            Vert {
                sep: COMMA,
                trailing: true,
                blanks: true,
                align: true,
            },
            Self::field,
        );
        let b = self.ir.cat(m);
        if b == NIL {
            return RBRACE;
        }
        let b = self.ir.indent(b);
        self.ir.seq(&[b, HARD, RBRACE])
    }
    fn field(&mut self, id: Id) -> D {
        self.with_attrs(id, |f, id, lo| {
            f.plain_field(id, lo)
                .unwrap_or_else(|| f.field_shapes(id, lo))
        })
    }
    pub(super) fn field_shapes(&mut self, id: Id, lo: u32) -> D {
        let k = self.parts(id);
        let ty = *k.iter().find(|&&c| self.k(c) != N::Vis).unwrap();
        if self.tk(self.hi(ty)) == T::Eq && self.hi(ty) < self.hi(id) {
            return self.range(id, lo, self.hi(id));
        }
        let name = self.head(id, lo, self.lo(ty));
        self.assign(name, ty)
    }
    fn tuple_fields(&mut self, id: Id) -> D {
        let n = self.tree.get(id);
        let items = self.kids(id);
        let doc = |f: &Self, i: u32| f.pending(i).any(|c| is_doc(f.t.comments[c].kind));
        let vertical = self.list_comments(&items, n.hi - 1)
            || items.iter().any(|&x| {
                doc(self, self.lo(x))
                    || self
                        .tree
                        .children(x)
                        .filter(|&c| self.k(c) == N::Attr)
                        .count()
                        > 1
            });
        if vertical {
            let v = Vert {
                sep: COMMA,
                trailing: true,
                blanks: true,
                align: true,
            };
            let o = self.tok(n.lo);
            let m = self.ir.mark();
            self.vertical(&items, n.hi - 1, v, Self::with_inline_attr);
            let b = self.ir.cat(m);
            let c = self.tok(n.hi - 1);
            return self.block_of(o, b, c);
        }
        self.simple_list(
            n.lo,
            &items,
            n.hi - 1,
            true,
            self.cfg.cap(60),
            Self::with_inline_attr,
        )
    }
    fn enum_item(&mut self, id: Id, lo: u32) -> D {
        let g = self.child(id, N::GenericParams);
        let wh = self.child(id, N::Where);
        let vs = self.child(id, N::Variants).unwrap();
        let name_end = g.or(wh).map_or(self.lo(vs), |x| self.lo(x));
        let h = self.head(id, lo, name_end);
        let g = g.map_or(NIL, |g| self.node(g));
        let wc = self.where_comments(id);
        let g = self.ir.seq(&[g, wc]);
        let w = self.where_(id, true);
        let own = w.map_or(NIL, |w| self.ir.seq(&[HARD, w]));
        let pre = self.pre(self.lo(vs), false);
        let sep = if w.is_some() { HARD } else { SPACE };
        let items = self.kids(vs);
        let close = self.hi(vs) - 1;
        // If some variants span lines and others do not, break all the struct-like ones
        let tall: Vec<bool> = items.iter().map(|&v| self.is_tall_variant(v)).collect();
        let mixed = tall.iter().any(|&x| x) && !tall.iter().all(|&x| x);
        let m = self.ir.mark();
        self.vertical(
            &items,
            close,
            Vert {
                sep: COMMA,
                trailing: true,
                blanks: true,
                align: true,
            },
            |f, v| f.variant(v, mixed),
        );
        let b = self.ir.cat(m);
        let b = if b == NIL {
            RBRACE
        } else {
            let b = self.ir.indent(b);
            self.ir.seq(&[b, HARD, RBRACE])
        };
        self.ir.seq(&[h, g, own, sep, pre, LBRACE, b])
    }
    /// Does this variant not fit on one line?
    fn is_tall_variant(&self, id: Id) -> bool {
        let lo = self.lo(id);
        if self.has_attr(id)
            || self.pending(lo).any(|c| is_doc(self.t.comments[c].kind))
            || self.comments_inside(id)
        {
            return true;
        }
        let Some(f) = self.child(id, N::Fields).or(self.child(id, N::TupleFields)) else {
            return false;
        };
        if self.tree.children(f).any(|x| self.has_attr(x)) {
            return self.k(f) == N::Fields;
        }
        // Estimate of the width on one line
        let mut w = 0;
        for i in self.lo(f) + 1..self.hi(f) - 1 {
            if i > self.lo(f) + 1 && self.gap(i - 1, i) {
                w += 1;
            }
            w += width_of(self.text(i));
        }
        if self.has_trailing_comma(self.hi(f) - 1) {
            w -= 1;
        }
        self.k(f) == N::Fields && w > self.cfg.cap(35)
            || self.k(f) == N::TupleFields
                && w > self.cfg.cap(60)
                && self.tree.children(f).count() > 1
    }
    fn variant(&mut self, id: Id, tall: bool) -> D {
        self.with_attrs(id, |f, id, lo| {
            let Some(fs) = f.child(id, N::Fields) else {
                if let Some(t) = f.child(id, N::TupleFields) {
                    let h = f.head(id, lo, f.lo(t));
                    let d = f.tuple_fields(t);
                    let rest = f.range(id, f.hi(t), f.hi(id));
                    let sp = if rest == NIL { NIL } else { SPACE };
                    return f.ir.seq(&[h, d, sp, rest]);
                }
                return f.range(id, lo, f.hi(id));
            };
            let h = f.head(id, lo, f.lo(fs));
            let rest = f.range(id, f.hi(fs), f.hi(id));
            let rest = if rest == NIL {
                NIL
            } else {
                f.ir.seq(&[SPACE, rest])
            };
            let pre = f.pre(f.lo(fs), true);
            let items = f.kids(fs);
            let close = f.hi(fs) - 1;
            if items.is_empty() && !f.has_pending(close) {
                let e = BRACES;
                return f.ir.seq(&[h, SPACE, pre, e, rest]);
            }
            let head = f.ir.seq(&[h, SPACE, pre, LBRACE]);
            if tall || f.list_comments(&items, close) || items.iter().any(|&x| f.has_attr(x)) {
                let b = f.fields(fs);
                return f.ir.seq(&[head, b, rest]);
            }
            let docs = f.list_docs(&items, close, |f, x| f.field(x));
            let sum = docs.iter().fold(0, |s, &d| s + f.ir.flat(d))
                + 2 * (docs.len() as u32).saturating_sub(1);
            let o = f.ir.seq(&[head, SPACE]);
            let c = f.tok(close);
            let c = f.ir.seq(&[SPACE, c]);
            let one = f.ir.row(o, &docs, c);
            let mut i = 0;
            let m = f.ir.mark();
            f.vertical(
                &items,
                close,
                Vert {
                    sep: COMMA,
                    trailing: true,
                    blanks: true,
                    align: true,
                },
                |_, _| {
                    i += 1;
                    docs[i - 1]
                },
            );
            let b = f.ir.cat(m);
            let v = f.block_of(head, b, RBRACE);
            let d = f.ir.either_capped(one, v, sum <= f.cfg.cap(35));
            f.ir.seq(&[d, rest])
        })
    }

    fn const_item(&mut self, id: Id, lo: u32) -> D {
        let k: Few<Id> = self
            .parts(id)
            .iter()
            .copied()
            .filter(|&c| self.k(c) != N::Vis)
            .collect();
        let semi = self.tok(self.hi(id) - 1);
        if self.child(id, N::GenericParams).is_some()
            || self.child(id, N::Where).is_some()
            || k.is_empty()
            || matches!(self.k(k[0]), N::Block | N::BlockExpr)
                && self.tk(self.lo(k[0]) - 1) != T::Eq
        {
            return self.range(id, lo, self.hi(id));
        }
        let typed = self.tk(self.lo(k[0]) - 1) == T::Colon;
        if !typed {
            let l = self.head(id, lo, self.lo(k[0]));
            let d = self.assign(l, k[0]);
            return self.ir.seq(&[d, semi]);
        }
        let p = self.head(id, lo, self.lo(k[0]));
        let ty = self.node(k[0]);
        let Some(&v) = k.get(1) else {
            return self.ir.seq(&[p, SPACE, ty, semi]);
        };
        let comment = self.has_pending(self.lo(v));
        let eq = self.tok(self.hi(k[0]));
        let l = self.ir.seq(&[p, SPACE, ty, SPACE, eq]);
        // `whole` below matters if this is about as wide as a line.
        let exact = self.exact || self.ir.flat(l) > self.cfg.max_width / 2;
        let old = std::mem::replace(&mut self.exact, exact);
        let same = self.assign(l, v);
        self.exact = old;
        if comment {
            return self.ir.seq(&[same, semi]);
        }
        let v = self.expr(v);
        let out = self.ir.seq(&[HARD, ty, SPACE, eq, SPACE, v]);
        let out = self.ir.indent(out);
        let out = self.ir.seq(&[p, out]);
        let whole = self.ir.seq(&[ty, SPACE, eq, SPACE, v]);
        let whole = self.ir.wmin(whole);
        let ft = self.ir.force(ty);
        let open = self.ir.seq(&[p, SPACE, ft, SPACE, eq, SPACE, v]);
        let one = self.ir.seq(&[l, SPACE, v]);
        let rule = Rule::Typed {
            decl: self.ir.flat(l),
            prefix: self.ir.flat(p) + 1,
            ty,
            value: self.ir.flat(v),
            same,
            out,
            open,
            whole,
        };
        let flat = self.ir.flat(one);
        let d = self.ir.choice(one, rule, same, flat);
        self.ir.seq(&[d, semi])
    }
    fn type_alias(&mut self, id: Id, lo: u32) -> D {
        let k = self.parts(id);
        let end = self.hi(id) - 1;
        // Position of the `=`
        let eq = self.tree.elements(id).find_map(|e| match e {
            El::Tok(i) if self.tk(i) == T::Eq => Some(i),
            _ => None,
        });
        if let Some(w) = self.child(id, N::Where) {
            // A clause can come before the `=` or after the type
            let before = eq.is_some_and(|e| self.lo(w) < e);
            let head = self.range(id, lo, self.lo(w));
            let wc = self.where_comments(id);
            let Some(wd) = self.where_(id, before) else {
                return self.range(id, lo, end + 1);
            };
            let rest = if before {
                self.range(id, eq.unwrap(), end)
            } else {
                NIL
            };
            let br = if before { HARD } else { NIL };
            let semi = self.tok(end);
            return self.ir.seq(&[head, wc, HARD, wd, br, rest, semi]);
        }
        if eq.is_none() {
            return self.range(id, lo, end + 1);
        }
        let l = self.range(id, lo, eq.unwrap() + 1);
        let v = *k.last().unwrap();
        let d = self.assign(l, v);
        let semi = self.tok(end);
        self.ir.seq(&[d, semi])
    }

    // ---- use ----
    fn use_item(&mut self, id: Id, lo: u32) -> D {
        let t = self.child(id, N::UseTree).unwrap();
        let h = self.head(id, lo, self.lo(t));
        let d = self.use_tree(t);
        let semi = self.tok(self.hi(id) - 1);
        self.ir.seq(&[h, SPACE, d, semi])
    }
    /// A list with comments, which move with the items.
    fn commented_uses(&mut self, open: D, items: &[Id], order: &[usize], close: u32) -> D {
        let mut docs = Vec::with_capacity(items.len());
        for (n, &x) in items.iter().enumerate() {
            let m = self.ir.mark();
            let lo = self.lo(x);
            for c in self.pending(lo) {
                let c = self.take(c);
                self.ir.push(c);
                self.ir.push(HARD);
            }
            if self.ir.mark() > m && self.own_sep(lo) == SPACE {
                let last = self.ir.mark() - 1;
                self.ir.replace(last, SPACE);
            }
            let d = self.use_tree(x);
            self.ir.push(d);
            let d = self.ir.cat(m);
            let m = self.ir.mark();
            let next = items.get(n + 1).map_or(close, |&x| self.lo(x));
            for i in self.hi(x)..=next {
                for c in self.pending(i) {
                    let own = self.t.comments[c].flags & NL != 0;
                    // A block comment on the line of the next item belongs to that item
                    if i == next && (own || next != close && self.own_sep(i) == SPACE) {
                        break;
                    }
                    self.ir.push(if own { HARD } else { SPACE });
                    let c = self.take(c);
                    self.ir.push(c);
                }
            }
            docs.push((d, self.ir.cat(m)));
        }
        let m = self.ir.mark();
        let mut run = Vec::new();
        for &i in order {
            let (d, after) = docs[i];
            for d in [HARD, d, COMMA] {
                self.ir.push(d);
            }
            let w = self.ir.flat(d);
            if after != NIL && w < INF {
                run.push((self.ir.mark(), w));
                let p = self.ir.pad(0);
                self.ir.push(p);
            } else {
                self.align(&mut run);
            }
            self.ir.push(after);
        }
        self.align(&mut run);
        let mut first = false;
        self.leading(close, &mut first, false, false);
        let b = self.ir.cat(m);
        self.block_of(open, b, RBRACE)
    }
    fn use_tree(&mut self, id: Id) -> D {
        let Some(g) = self.child(id, N::UseGroup) else {
            return self.generic(id);
        };
        let head = self.toks(self.lo(id), self.lo(g));
        let n = self.tree.get(g);
        let items = self.kids(g);
        let close = n.hi - 1;
        let o = self.tok(n.lo);
        let o = self.ir.seq(&[head, o]);
        if items.is_empty() && !self.has_pending(close) {
            return self.ir.seq(&[o, RBRACE]);
        }
        if self.is_sole(g, &items) {
            // `{a}` becomes `a`
            self.reordered.push((n.lo, n.hi));
            let d = self.use_tree(items[0]);
            return self.ir.seq(&[head, d]);
        }
        let order = self.sort_uses(&items);
        self.reordered.push((n.lo, n.hi));
        if self.list_comments(&items, close) {
            return self.commented_uses(o, &items, &order, close);
        }
        let docs = self.list_docs(&items, close, Self::use_tree);
        let docs: Few<D> = order.iter().map(|&i| docs[i]).collect();
        let items: Few<Id> = order.iter().map(|&i| items[i]).collect();
        let nested = items
            .iter()
            .any(|&x| matches!(self.use_key(x).last(), Some(order::Seg::List(_))));
        let one = self.ir.row(o, &docs, RBRACE);
        if nested {
            // Items with braces or `::` go on separate lines
            let m = self.ir.mark();
            let mut i = 0;
            let long = |f: &Self, x: Id| (f.lo(x)..f.hi(x)).any(|i| f.tk(i) == T::Colon);
            while i < items.len() {
                let mut j = i + 1;
                if !long(self, items[i]) {
                    while j < items.len() && !long(self, items[j]) {
                        j += 1;
                    }
                }
                let d = if j == i + 1 {
                    docs[i]
                } else {
                    self.ir.fill(&docs[i..j], false)
                };
                for d in [HARD, d, COMMA] {
                    self.ir.push(d);
                }
                i = j;
            }
            let b = self.ir.cat(m);
            let v = self.block_of(o, b, RBRACE);
            self.ir.no_flat(v);
            return v;
        }
        let f = self.ir.fill(&docs, false);
        let b = self.ir.seq(&[HARD, f, COMMA]);
        let v = self.block_of(o, b, RBRACE);
        // rustfmt counts the `;` twice
        let flat = self.ir.flat(one) + 2;
        self.ir.choice_of(one, v, flat)
    }
}
