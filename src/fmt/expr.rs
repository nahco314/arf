//! Expressions.

use super::*;

/// For macros with a format string, the number of arguments before it.
fn format_macro(name: &str) -> Option<usize> {
    Some(match name {
        "eprint" | "eprintln" | "format" | "format_args" | "print" | "println" | "panic"
        | "unreachable" | "debug" | "error" | "info" | "warn" | "trace" => 0,
        "assert" | "debug_assert" | "write" | "writeln" => 1,
        "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => 2,
        _ => return None,
    })
}

/// What decides how to open a list.
struct ArgList<'x> {
    open: D,
    close: D,
    items: &'x [Id],
    docs: Few<D>,
    /// Is there a limit on the width of one line?
    capped: bool,
    /// Width of the callee.
    callee: u32,
    /// Trailing comma. None means only with one item per line.
    comma: Option<bool>,
    macro_name: Option<&'x str>,
    single_tuple: bool,
    /// Are these the arguments of a macro?
    mac: bool,
}

#[derive(Clone, Copy, Default)]
struct Seg {
    doc: D,
    name: D,
    /// The argument list.
    args: Option<D>,
    question: u32,
    /// The comments before the `.`.
    before: D,
}

impl Fmt<'_> {
    pub(super) fn expr(&mut self, id: Id) -> D {
        self.expr_in(id, false)
    }
    /// `stmt`: a statement whose value is unused, so an `if` does not go on one line.
    pub(super) fn expr_in(&mut self, id: Id, stmt: bool) -> D {
        if self.memo[id as usize] != 0 {
            return self.memo[id as usize];
        }
        let d = self.expr_new(id, stmt);
        self.memo[id as usize] = d;
        d
    }
    pub(super) fn expr_new(&mut self, id: Id, stmt: bool) -> D {
        use N::*;
        match self.k(id) {
            Call | MethodCall | FieldExpr | Try | Await => {
                if self.is_chain(id) {
                    self.chain(id)
                } else if self.k(id) == Call {
                    self.call(id)
                } else {
                    self.generic(id)
                }
            }
            Match if self.is_postfix_match(id) => self.chain(id),
            PathExpr => {
                let p = self.inner(id);
                self.path(p)
            }
            Binary => self.binary(id),
            Index => {
                let k = self.kids(id);
                let (open, close) = (self.hi(k[0]), self.hi(id) - 1);
                if self.has_pending(open)
                    || self.has_pending(self.lo(k[1]))
                    || self.has_pending(close)
                {
                    return self.generic(id);
                }
                let v = self.expr(k[0]);
                let i = self.expr(k[1]);
                let (o, c) = (self.tok(open), self.tok(close));
                let one = self.ir.seq(&[o, i, c]);
                let flat = self.ir.flat(one);
                if flat >= INF || !self.ir.a(i).can_break {
                    return self.ir.seq(&[v, one]);
                }
                // Rather than breaking the index, move on to the next line from `[`
                let next = self.ir.seq(&[HARD, one]);
                let next = self.ir.indent(next);
                let i = self.ir.choice(one, Rule::Below { one, next }, one, flat);
                self.ir.seq(&[v, i])
            }
            Assign => {
                let k = self.kids(id);
                let l = self.expr(k[0]);
                let op = self.op(self.hi(k[0]), self.lo(k[1]));
                let l = self.ir.seq(&[l, SPACE, op]);
                self.assign(l, k[1])
            }
            Cast => {
                let k = self.kids(id);
                let v = self.expr(k[0]);
                let a = self.tok(self.hi(k[0]));
                let t = self.node(k[1]);
                let t = if self.ir.a(t).can_break && self.ir.flat(t) < INF {
                    self.ir.flatten(t)
                } else {
                    t
                };
                self.ir.seq(&[v, SPACE, a, SPACE, t])
            }
            Paren => {
                let x = self.inner(id);
                if self.k(x) == Paren
                    && !self.has_pending(self.lo(x))
                    && !self.has_pending(self.hi(x))
                    && !self.in_macro
                {
                    let p = self.pre(self.lo(id), true);
                    let d = self.expr(x);
                    return self.ir.seq(&[p, d]);
                }
                let (open, close) = (self.lo(id), self.hi(id) - 1);
                if self.pending(self.lo(x)).any(|c| self.is_line_comment(c)) {
                    let m = self.ir.mark();
                    self.leading(self.lo(x), &mut true, false, true);
                    let d = self.node(x);
                    self.ir.push(d);
                    let b = self.ir.cat(m);
                    let (o, c) = (self.tok(open), self.tok(close));
                    return self.block_of(o, b, c);
                }
                self.generic(id)
            }
            Tuple => {
                let n = self.tree.get(id);
                let items = self.kids(id);
                self.list_expr(id, n.lo, &items, 0, None, false)
            }
            Array => {
                let n = self.tree.get(id);
                let items = self.kids(id);
                self.list_expr(id, n.lo, &items, 0, None, false)
            }
            StructLit => self.struct_lit(id),
            Closure => self.closure(id),
            Block => self.block(id),
            BlockExpr => self.block_expr(id, stmt),
            If => self.if_expr(id, stmt),
            LetCond => {
                let k = self.kids(id);
                let l = self.range_lhs(id, k[0]);
                self.assign(l, k[1])
            }
            While | For | Loop => self.looped(id),
            Match => self.match_expr(id),
            Return | Break | Yield | Become | Yeet => self.generic(id),
            Range => self.range_expr(id),
            MacroCall => self.macro_call(id),
            ExprStmt if self.has_attr(id) => {
                // An expression with attributes
                self.with_attrs(id, |f, id, _| {
                    let x = f.parts(id)[0];
                    f.expr(x)
                })
            }
            _ => self.generic(id),
        }
    }
    /// The left side of `let pattern =`, including the `=`.
    fn range_lhs(&mut self, id: Id, pat: Id) -> D {
        let p = self.pat(pat);
        let kw = self.toks(self.lo(id), self.lo(pat));
        let eq = self.tok(self.hi(pat));
        self.ir.seq(&[kw, SPACE, p, SPACE, eq])
    }

    // ---- Classification ----
    pub(super) fn inner(&self, id: Id) -> Id {
        self.tree.children(id).next().unwrap()
    }
    pub(super) fn strip(&self, mut id: Id) -> Id {
        loop {
            id = match self.k(id) {
                N::RefExpr | N::Unary | N::Try | N::Cast => self.inner(id),
                _ => return id,
            }
        }
    }
    fn is_postfix_match(&self, id: Id) -> bool {
        self.k(id) == N::Match && self.tk(self.lo(id)) != T::Match
    }
    pub(super) fn is_chain(&self, mut id: Id) -> bool {
        // The space in `10. .f()` must stay
        if self.tk(self.lo(id)) == T::Float && self.text(self.lo(id)).ends_with('.') {
            return false;
        }
        loop {
            match self.k(id) {
                // The same for `1.. .f()`
                N::MethodCall | N::FieldExpr | N::Await => {
                    return self.tk(self.hi(self.inner(id)) - 1) != T::Dot;
                }
                N::Match => return self.is_postfix_match(id),
                N::Try => id = self.inner(id),
                _ => return false,
            }
        }
    }
    /// Simple items that may be packed onto lines.
    fn is_simple(&self, id: Id) -> bool {
        match self.k(id) {
            N::Lit => true,
            N::PathExpr => {
                let p = self.inner(id);
                self.hi(p) - self.lo(p) == 1
            }
            N::RefExpr | N::Unary | N::Try | N::FieldExpr | N::Cast => {
                self.is_simple(self.inner(id))
            }
            N::Index | N::Repeat => self.tree.children(id).all(|c| self.is_simple(c)),
            _ => false,
        }
    }
    fn can_overflow(&self, id: Id, n: usize) -> bool {
        use N::*;
        let s = self.strip(id);
        match self.k(s) {
            Closure | BlockExpr | Block => true,
            Call | MacroCall | Tuple | Array | StructLit | Match | If | For | While | Loop => {
                n == 1
            }
            _ => false,
        }
    }
    /// A single argument that starts with brackets and is exempt from the width limit of one line.
    pub(super) fn is_nested_call(&self, id: Id) -> bool {
        let s = self.strip(id);
        match self.k(s) {
            N::MacroCall => !self.is_opaque_macro(s),
            N::Call => true,
            _ => false,
        }
    }

    /// A macro without arguments, or whose arguments cannot be read as expressions.
    fn is_opaque_macro(&self, id: Id) -> bool {
        self.k(id) == N::MacroCall && {
            let a = self.kids(id)[1];
            self.k(a) == N::TokenTree || self.hi(a) == self.lo(a) + 2
        }
    }

    // ---- Lists ----
    /// With comments, one item per line. Otherwise `arglist` decides.
    fn list_expr(
        &mut self,
        id: Id,
        open: u32,
        items: &[Id],
        callee: u32,
        macro_name: Option<&str>,
        in_macro: bool,
    ) -> D {
        let close = self.t.pair[open as usize];
        let o = self.tok(open);
        if items.is_empty() && !self.list_comments(items, close) {
            let c = self.tok(close);
            return self.ir.seq(&[o, c]);
        }
        let old = self.in_macro;
        self.in_macro |= in_macro;
        let has_comma = self.has_trailing_comma(close);
        let single_tuple = self.k(id) == N::Tuple && items.len() == 1;
        let comma = if single_tuple {
            Some(true)
        } else if self.in_macro {
            Some(has_comma)
        } else {
            None
        };
        let d = if self.list_comments(items, close) || items.iter().any(|&x| self.has_attr(x)) {
            let v = Vert {
                sep: COMMA,
                trailing: comma.unwrap_or(true),
                blanks: false,
                align: true,
            };
            let m = self.ir.mark();
            self.vertical(&items, close, v, Self::item_leaf);
            let b = self.ir.cat(m);
            let c = self.tok(close);
            self.block_of(o, b, c)
        } else {
            // How the last item opens can matter for the whole list.
            let last = match items {
                [.., x] if items.len() == 1 || self.can_overflow(*x, items.len()) => *x,
                _ => 0,
            };
            let docs = self.list_docs(&items, close, |f, x| {
                if x == last {
                    f.node(x)
                } else {
                    f.item_leaf(x)
                }
            });
            let c = self.tok(close);
            self.arglist(ArgList {
                open: o,
                close: c,
                items: &items,
                docs,
                capped: true,
                callee,
                comma,
                macro_name,
                single_tuple,
                mac: self.k(id) == N::MacroArgs,
            })
        };
        self.in_macro = old;
        d
    }
    fn item_leaf(&mut self, x: Id) -> D {
        if !self.exact
            && let Some(d) = self.plain_expr(x)
        {
            return d;
        }
        self.node(x)
    }
    /// An expression of which only the form on one line is used.
    pub(super) fn flat_expr(&mut self, x: Id) -> D {
        self.plain_expr(x).unwrap_or_else(|| self.expr(x))
    }
    fn arglist(&mut self, a: ArgList) -> D {
        let ArgList {
            open,
            close,
            items,
            docs,
            mut capped,
            callee,
            comma,
            macro_name,
            single_tuple,
            mac,
        } = a;
        let n = docs.len();
        let flats: Few<u32> = docs.iter().map(|&d| self.ir.flat(d)).collect();
        if n == 1 && !self.is_nested_call(items[0]) {
            capped = false;
        }
        let sum = flats
            .iter()
            .fold(0u32, |s, &f| s.saturating_add(f))
            .min(INF)
            + 2 * (n as u32 - 1);
        // Items passed to a macro go on separate lines, without adding `,`
        let whole = mac && items.iter().any(|&x| is_item(self.k(x)));
        let trailing = comma.unwrap_or(!whole);
        // The trailing comma on one line
        let keep = comma == Some(true) && (single_tuple || self.in_macro);
        let one_close = if keep {
            self.ir.seq(&[COMMA, close])
        } else {
            close
        };
        let one = self.ir.row(open, &docs, one_close);
        let vert = self.ir.column(open, &docs, close, trailing);
        if whole {
            return vert;
        }

        // The shape that keeps the format string on its own line
        let mut special = None;
        if let Some(k) = macro_name
            .filter(|&n| n != "trace" || self.style(Edition::E2024))
            .and_then(format_macro)
            && n > k
            && items
                .iter()
                .enumerate()
                .all(|(i, &x)| i == k || self.is_simple(x))
        {
            let part = |f: &mut Self, r: &[D]| {
                let m = f.ir.mark();
                f.commas(r);
                f.ir.cat(m)
            };
            let before = part(self, &docs[..k]);
            let after = part(self, &docs[k + 1..]);
            let m = self.ir.mark();
            for (d, last) in [(before, false), (docs[k], after == NIL), (after, true)] {
                if d != NIL {
                    self.ir.push(HARD);
                    self.ir.push(d);
                    if !last || trailing {
                        self.ir.push(COMMA);
                    }
                }
            }
            let b = self.ir.cat(m);
            let d = self.block_of(open, b, close);
            special = Some((d, self.ir.flat(before), self.ir.flat(after)));
        }
        let mut rest = vert;
        if items.iter().all(|&x| self.is_simple(x)) && flats.iter().all(|&f| f <= 10) {
            let f = self.ir.fill(&docs, false);
            let c = if trailing { COMMA } else { NIL };
            let b = self.ir.seq(&[HARD, f, c]);
            rest = self.block_of(open, b, close);
        }

        let last = items[n - 1];
        let ld = docs[n - 1];
        let combine = n == 1 && callee < self.cfg.tab_spaces;
        let hug = self.hugs.last().filter(|h| h.0 == ld).map(|h| h.1);
        let hc = if n == 1 && !combine { hug } else { None };
        let mut over = combine || self.can_overflow(last, n) || hc.is_some();
        if n == 1 && !combine && self.is_chain(self.strip(last)) && hc.is_none() {
            over = false;
        }
        // Until 2021, a chain as the only argument of a macro also opens right after the bracket
        let hc =
            if mac && !self.style(Edition::E2024) && n == 1 && self.is_chain(self.strip(last)) {
                // Except on the next line if it ends with `.await` or takes two lines
                let x = self.strip(last);
                over = self.k(x) == N::MethodCall && self.ir.a(ld).lines != 2;
                None
            } else {
                hc
            };
        if self.k(last) == N::Closure && self.wide_params.contains(&last) {
            over = false;
        }
        if items.iter().filter(|&&x| self.k(x) == N::Closure).count() > 1
            || flats[..n - 1].iter().any(|&f| f >= INF)
        {
            over = false;
        }
        let mut hugged = None;
        if over && self.ir.a(ld).can_break {
            let mut target = hc.map_or(ld, |h| h.doc);
            let before = flats[..n - 1].iter().fold(0, |s, f| s + f + 2);
            let mut head = self.ir.a(target).head;
            // If `|x| match … {` is too long, break after `|x| {`
            if before + head > self.cfg.cap(60)
                && let Some(&(_, blk)) = self.closures.last().filter(|c| c.0 == ld)
            {
                target = blk;
                head = self.ir.a(blk).head;
            }
            if before + head <= self.cfg.cap(60) {
                let m = self.ir.mark();
                self.ir.push(open);
                for &d in &docs[..n - 1] {
                    let d = self.ir.flatten(d);
                    self.ir.push(d);
                    self.ir.push(COMMA);
                    self.ir.push(SPACE);
                }
                let t = if hc.is_none() {
                    self.ir.force(target)
                } else {
                    target
                };
                self.ir.push(t);
                self.ir.push(one_close);
                hugged = Some((self.ir.cat(m), before + head));
            }
        }
        let stripped = self.strip(last);
        let loose = n == 1 && (self.is_chain(stripped) || self.k(stripped) == N::Binary);
        let next = if loose && self.ir.a(ld).lines == 2 {
            flats[0]
        } else {
            INF
        };
        let short_chain = hc.is_some_and(|h| h.lines < 5 && h.last_flat < INF);
        let nohug = hugged.is_none() || short_chain;
        let exp = if nohug { rest } else { hugged.unwrap().0 };
        let rule = Rule::List {
            hug: hugged,
            chain: hc.map(|h| (h.lines, h.last_flat)),
            next,
            special,
            rest,
            vert,
        };
        let flat = if !capped || sum <= self.cfg.cap(60) {
            self.ir.flat(one)
        } else {
            INF
        };
        let d = self.ir.choice(one, rule, exp, flat);
        let lines = if !nohug {
            self.ir.a(ld).lines
        } else if rest == vert {
            self.ir.a(vert).lines
        } else {
            3
        };
        self.ir.set_lines(d, lines);
        d
    }

    fn call(&mut self, id: Id) -> D {
        let k = self.kids(id);
        let f = self.expr(k[0]);
        let a = self.ir.a(f);
        let callee = if a.can_break || a.flat >= INF {
            99
        } else {
            a.flat
        };
        let args = self.args(k[1], callee);
        self.ir.seq(&[f, args])
    }
    fn args(&mut self, id: Id, callee: u32) -> D {
        let items = self.kids(id);
        self.list_expr(id, self.lo(id), &items, callee, None, false)
    }

    // ---- Chains ----
    fn chain(&mut self, id: Id) -> D {
        let mut segs: Few<Seg> = Few::default();
        let mut x = id;
        // Unwrap from the outside. A run of `?` belongs to the segment before it.
        let mut nodes: Few<(Id, u32, u32)> = Few::default();
        loop {
            let top = x;
            while self.k(x) == N::Try {
                x = self.inner(x);
            }
            if !matches!(self.k(x), N::MethodCall | N::FieldExpr | N::Await)
                && !self.is_postfix_match(x)
            {
                x = top;
                break;
            }
            nodes.push((x, self.hi(x), self.hi(top)));
            x = self.inner(x);
        }
        let mut forced = false;
        let mut root_id = x;
        while self.k(root_id) == N::Try {
            root_id = self.inner(root_id);
        }
        let mut root = self.expr(root_id);
        for q in self.hi(root_id)..self.hi(x) {
            let q = self.tok(q);
            root = self.ir.seq(&[root, q]);
        }
        for &(n, end, qend) in nodes.iter().rev() {
            let base = self.inner(n);
            let dot = self.hi(base);
            let mut before = NIL;
            if self.has_pending(dot) {
                forced |= self.has_own(dot);
                before = self.own(dot);
                forced |= self.ir.flat(before) >= INF;
            }
            let args = self.child(n, N::Args);
            let arms = self.child(n, N::Arms);
            let name_end = args.or(arms).map_or(end, |a| self.lo(a));
            let name = {
                let m = self.ir.mark();
                // `x.0 .0`
                if !self.style(Edition::E2024)
                    && self.tk(dot - 1) == T::Int
                    && dot > 1
                    && self.tk(dot - 2) == T::Dot
                    && self.tk(dot + 1) == T::Int
                {
                    self.ir.push(SPACE);
                }
                for e in self.tree.elements(n).skip(1) {
                    match e {
                        El::Tok(i) if i < name_end => self.push_tok(i),
                        El::Node(c) if self.lo(c) < name_end => {
                            let d = self.path(c);
                            self.ir.push(d);
                        }
                        _ => {}
                    }
                }
                self.ir.cat(m)
            };
            let ad = if let Some(a) = args {
                let w = self.ir.flat(name);
                Some(self.args(a, w))
            } else {
                arms.map(|a| {
                    let b = self.arms(a);
                    self.ir.seq(&[SPACE, LBRACE, b])
                })
            };
            let m = self.ir.mark();
            self.ir.push(name);
            self.ir.push(ad.unwrap_or(NIL));
            for q in end..qend {
                self.push_tok(q);
            }
            let doc = self.ir.cat(m);
            segs.push(Seg {
                doc,
                name,
                args: ad,
                question: qend - end,
                before,
            });
        }

        let m = segs.len();
        let docs: Few<D> = segs.iter().map(|s| s.doc).collect();
        // Width from the root up to segment i
        let mut pre = Few::default();
        pre.push(self.ir.flat(root));
        for s in segs.iter() {
            let p = (pre[pre.len() - 1] + self.ir.flat(s.before) + self.ir.flat(s.doc)).min(INF);
            pre.push(p);
        }
        let mk = self.ir.mark();
        self.ir.push(root);
        for s in segs.iter() {
            self.ir.push(s.before);
            self.ir.push(s.doc);
        }
        let one = self.ir.cat(mk);
        // rustfmt counts a trailing `?` twice
        let total = pre[m];
        let q = segs[m - 1].question;
        let flat = if forced || total >= INF || (m > 1 && total + q > self.cfg.cap(60)) {
            INF
        } else {
            total
        };

        let last = docs[m - 1];
        let la = self.ir.a(last);
        let mut hug = None;
        if let Some(ad) = segs[m - 1].args
            && segs.iter().all(|s| s.before == NIL)
            && pre[m - 1] < INF
            && self.ir.a(ad).can_break
        {
            let hw = pre[m - 1] + la.head;
            let limit = self.cfg.cap(60);
            let name = self.ir.flat(segs[m - 1].name) + 1;
            if m == 1 || pre[m - 1] + name <= limit {
                let mk = self.ir.mark();
                let r = self.ir.flatten(root);
                self.ir.push(r);
                for &d in &docs[..m - 1] {
                    let d = self.ir.flatten(d);
                    self.ir.push(d);
                }
                let f = self.ir.force(last);
                self.ir.push(f);
                // One argument per line, for when the first line does not fit even with the last
                // argument opened
                let mut wide = 0;
                let args = self
                    .child(nodes[0].0, N::Args)
                    .map_or(Few::default(), |a| self.kids(a));
                for &x in args.iter() {
                    let x = self.node(x);
                    wide = wide.max(self.ir.flat(x));
                }
                let lines = self.ir.a(ad).lines;
                // Number of lines when opened
                let hugged = match args[..] {
                    [x] => self
                        .child(self.strip(x), N::Args)
                        .map_or(0, |a| self.kids(a).len() + 2),
                    _ => 0,
                };
                let open = if hugged > 2 {
                    (name, wide + 1)
                } else {
                    (INF, INF)
                };
                let long = m > 1 && hw > limit;
                let doc = self.ir.cat(mk);
                if !long || open.0 < INF {
                    hug = Some(Hugged {
                        doc,
                        before: pre[m - 1],
                        head: la.head,
                        long,
                        lines,
                        open,
                    });
                }
            }
        }
        use N::*;
        let blocky = matches!(
            self.k(self.strip(root_id)),
            Call | MacroCall | Array | StructLit | If | Match | BlockExpr | Loop | For | While
        );
        // Keep segments on the line of a short root
        let mut made: Few<(usize, D)> = Few::default();
        let mut vert = [NIL; 9];
        let mut all = 0u16;
        for room in 0..=8usize {
            let mut k = 0;
            while k < m && pre[k] <= room as u32 && segs[k].before == NIL {
                k += 1;
            }
            if k == m {
                all |= 1 << room;
                continue;
            }
            vert[room] = match made.iter().find(|x| x.0 == k) {
                Some(x) => x.1,
                None => {
                    let d = self.chain_vert(root, &segs, k, k > 0 || blocky);
                    made.push((k, d));
                    d
                }
            };
        }
        let all_doc = if all == 0 {
            one
        } else if la.can_break {
            let mk = self.ir.mark();
            self.ir.push(root);
            for &d in &docs[..m - 1] {
                self.ir.push(d);
            }
            let f = self.ir.force(last);
            self.ir.push(f);
            self.ir.cat(mk)
        } else {
            one
        };
        let base_vert = made.first().filter(|x| x.0 == 0).map(|x| x.1);
        let mut exp = base_vert.unwrap_or_else(|| made.first().map_or(one, |x| x.1));
        if let Some(h) = hug
            && !h.long
            && (la.flat >= INF || h.lines >= 5)
        {
            exp = h.doc;
        }
        let rule = Rule::Chain {
            vert,
            all,
            all_doc,
            hug,
            last_flat: la.flat,
            root_flat: pre[0],
        };
        let d = self.ir.choice(one, rule, exp, flat);
        if let Some(h) = hug.filter(|h| !h.long) {
            self.hugs.push((
                d,
                Hug {
                    doc: h.doc,
                    lines: h.lines,
                    last_flat: la.flat,
                },
            ));
        }
        d
    }
    fn chain_vert(&mut self, root: D, segs: &[Seg], k: usize, flush: bool) -> D {
        let m = self.ir.mark();
        let (mark, mid) = self.ir.new_mark();
        self.ir.push(mark);
        self.ir.push(root);
        for s in &segs[..k] {
            self.ir.push(s.doc);
        }
        let r = self.ir.cat(m);
        let m = self.ir.mark();
        for s in &segs[k..] {
            self.ir.push(s.before);
            self.ir.push(HARD);
            self.ir.push(s.doc);
        }
        let b = self.ir.cat(m);
        let b = if flush {
            self.ir.tail(mid, b)
        } else {
            self.ir.indent(b)
        };
        self.ir.seq(&[r, b])
    }

    // ---- Binary operators ----
    /// The operator. No space between adjacent punctuation.
    fn op(&mut self, lo: u32, hi: u32) -> D {
        let m = self.ir.mark();
        for i in lo..hi {
            self.push_tok(i);
        }
        self.ir.cat(m)
    }
    fn op_kinds(&self, l: Id, r: Id) -> &[T] {
        &self.t.kind[self.hi(l) as usize..self.lo(r) as usize]
    }
    fn binary(&mut self, id: Id) -> D {
        let k = self.kids(id);
        let is_let = self.has_let(id);
        let ops: Vec<T> = self.op_kinds(k[0], k[1]).to_vec();
        // Flatten a left-nested run of the same operator
        let mut xs = vec![k[1]];
        let mut x = k[0];
        while self.k(x) == N::Binary {
            let k = self.kids(x);
            if self.op_kinds(k[0], k[1]) != ops {
                break;
            }
            xs.push(k[1]);
            x = k[0];
        }
        xs.push(x);
        xs.reverse();
        let mut force = false;
        if is_let {
            // Conditions with `let` go one per line unless they are short
            let ok = xs.len() == 2
                && self.k(xs[1]) == N::LetCond
                && matches!(self.k(self.strip(xs[0])), N::PathExpr | N::Lit)
                && self.is_simple(self.strip(xs[0]));
            force = !ok;
        }
        let mut before = vec![NIL];
        let mut opd = vec![NIL];
        let first = self.expr(xs[0]);
        let mut docs = vec![first];
        for i in 1..xs.len() {
            let (a, b) = (self.hi(xs[i - 1]), self.lo(xs[i]));
            let mut bd = NIL;
            if self.has_own(a) || self.has_own(b) {
                force = true;
                let (x, y) = (self.own(a), self.own(b));
                bd = self.ir.seq(&[x, y]);
            }
            before.push(bd);
            let o = self.op(a, b);
            opd.push(o);
            let d = self.expr(xs[i]);
            docs.push(d);
        }
        if !force && docs[..xs.len() - 1].iter().all(|&d| self.ir.flat(d) < INF) {
            // If the last operand is a block, open it after the operator
            if self.plain_block(xs[xs.len() - 1]).is_some() {
                let m = self.ir.mark();
                for i in 0..docs.len() - 1 {
                    let x = self.ir.flatten(docs[i]);
                    for d in [x, SPACE, opd[i + 1], SPACE] {
                        self.ir.push(d);
                    }
                }
                self.ir.push(docs[docs.len() - 1]);
                let one = self.ir.cat(m);
                let vert = self.op_list(&docs, &opd, &before, true);
                let head = self.ir.a(one).open;
                let flat = self.ir.flat(one);
                let rule = Rule::Head { one, head, vert };
                return self.ir.choice(one, rule, one, flat);
            }
        }
        self.op_list(&docs, &opd, &before, force)
    }
    fn has_let(&self, mut id: Id) -> bool {
        while self.k(id) == N::Binary {
            let k: Few<Id> = self.tree.children(id).collect();
            if self.k(k[1]) == N::LetCond {
                return true;
            }
            id = k[0];
        }
        self.k(id) == N::LetCond
    }
    fn op_list(&mut self, docs: &[D], ops: &[D], before: &[D], force: bool) -> D {
        let n = docs.len();
        let m = self.ir.mark();
        self.ir.push(docs[0]);
        for i in 1..n {
            for d in [SPACE, ops[i], SPACE, docs[i]] {
                self.ir.push(d);
            }
        }
        let one = self.ir.cat(m);
        let first = self.ir.flat(docs[0]);
        if n == 2
            && first < INF
            && first + self.ir.flat(ops[1]) + 2 <= self.cfg.tab_spaces
            && before[1] == NIL
        {
            return one;
        }
        let m = self.ir.mark();
        self.ir.push(docs[0]);
        for i in 1..n {
            let d = self.ir.seq(&[ops[i], SPACE, docs[i]]);
            let d = if before[i] == NIL {
                self.ir.orphan(d)
            } else {
                let d = self.ir.seq(&[before[i], HARD, d]);
                self.ir.indent(d)
            };
            self.ir.push(d);
        }
        let vert = self.ir.cat(m);
        let flat = if force { INF } else { self.ir.flat(one) };
        self.ir.choice_of(one, vert, flat)
    }

    // ---- Right-hand sides ----
    pub(super) fn assign(&mut self, lhs: D, rhs: Id) -> D {
        // If comments on their own lines come before it, start on the next line.
        let lo = self.lo(rhs);
        if self.has_own(lo) {
            let c = self.own(lo);
            let r = self.node(rhs);
            let b = self.ir.seq(&[c, self.own_sep(lo), r]);
            let b = self.ir.indent(b);
            return self.ir.seq(&[lhs, b]);
        }
        let r = self.node(rhs);
        let mut x = self.strip(rhs);
        let root = self.is_chain(x) && {
            while self.is_chain(x) || self.k(x) == N::Try {
                x = self.inner(x);
            }
            self.k(x) == N::Call
        };
        self.assign_doc(lhs, r, root)
    }
    pub(super) fn assign_doc(&mut self, lhs: D, rhs: D, root: bool) -> D {
        let same = self.ir.seq(&[lhs, SPACE, rhs]);
        let next = self.ir.seq(&[HARD, rhs]);
        let next = self.ir.indent(next);
        let next = self.ir.seq(&[lhs, next]);
        let flat = self.ir.flat(same);
        self.ir.choice(
            same,
            Rule::Assign {
                lhs,
                rhs,
                same,
                next,
                root,
            },
            same,
            flat,
        )
    }
    fn range_expr(&mut self, id: Id) -> D {
        self.generic(id)
    }

    // ---- Structs ----
    fn struct_lit(&mut self, id: Id) -> D {
        let k = self.kids(id);
        let path = self.path(k[0]);
        let body = k[1];
        let fields = self.kids(body);
        let (open, close) = (self.lo(body), self.hi(body) - 1);
        let pre = self.pre(open, true);
        if fields.is_empty() && !self.has_pending(close) {
            let e = BRACES;
            return self.ir.seq(&[path, pre, SPACE, e]);
        }
        let head = self.ir.seq(&[path, pre, SPACE, LBRACE]);
        let base = fields.last().is_some_and(|&f| self.k(f) == N::StructBase);
        let trailing = !base && (!self.in_macro || self.has_trailing_comma(close));
        let v = Vert {
            sep: COMMA,
            trailing,
            blanks: true,
            align: true,
        };
        if self.list_comments(&fields, close) || fields.iter().any(|&f| self.has_attr(f)) {
            let m = self.ir.mark();
            self.vertical(&fields, close, v, Self::struct_field);
            let b = self.ir.cat(m);
            return self.block_of(head, b, RBRACE);
        }
        let docs = self.list_docs(&fields, close, |f, x| f.struct_field(x));
        let sum = docs.iter().fold(0, |s, &d| s + self.ir.flat(d))
            + 2 * (docs.len() as u32).saturating_sub(1);
        let o = self.ir.seq(&[head, SPACE]);
        let c = self.tok(close);
        let c = self.ir.seq(&[SPACE, c]);
        let one = self.ir.row(o, &docs, c);
        let m = self.ir.mark();
        let mut i = 0;
        self.vertical(&fields, close, v, |_, _| {
            i += 1;
            docs[i - 1]
        });
        let b = self.ir.cat(m);
        let vert = self.block_of(head, b, RBRACE);
        self.ir.either_capped(one, vert, sum <= self.cfg.cap(18))
    }
    fn struct_field(&mut self, id: Id) -> D {
        if self.has_attr(id) {
            return self.with_attrs(id, |f, id, lo| f.struct_field_body(id, lo));
        }
        self.struct_field_body(id, self.lo(id))
    }
    fn struct_field_body(&mut self, id: Id, lo: u32) -> D {
        let k = self.parts(id);
        if self.k(id) == N::StructBase || k.is_empty() {
            return self.range(id, lo, self.hi(id));
        }
        if !self.exact
            && let Some(d) = self.plain_init(id, lo, k[0])
        {
            return d;
        }
        self.init_shapes(id, lo)
    }
    pub(super) fn init_shapes(&mut self, id: Id, lo: u32) -> D {
        let k = self.parts(id);
        let name = self.toks(lo, self.lo(k[0]));
        let v = self.expr(k[0]);
        let same = self.ir.seq(&[name, SPACE, v]);
        let next = self.ir.seq(&[HARD, v]);
        let next = self.ir.indent(next);
        let next = self.ir.seq(&[name, next]);
        let head = self.ir.flat(name) + 1 + self.ir.a(v).head;
        let flat = self.ir.flat(same);
        self.ir.choice(
            same,
            Rule::Head {
                one: same,
                head,
                vert: next,
            },
            same,
            flat,
        )
    }

    // ---- Closures and blocks ----
    /// The expression of a plain block that contains nothing else.
    pub(super) fn simple_block(&self, block: Id) -> Option<Id> {
        let mut it = self.tree.children(block);
        let s = it.next()?;
        if it.next().is_some()
            || self.k(s) != N::ExprStmt
            || self.comments_in(self.lo(block) + 1, self.hi(block))
        {
            return None;
        }
        if self.tk(self.hi(s) - 1) == T::Semi || self.has_attr(s) {
            return None;
        }
        let e = self.parts(s)[0];
        if self.k(e) == N::MacroCall && self.tk(self.hi(e) - 1) == T::RBrace {
            return None;
        }
        Some(e)
    }
    /// The contents of a block expression without qualifiers or a label.
    pub(super) fn plain_block(&self, e: Id) -> Option<Id> {
        if self.k(e) != N::BlockExpr {
            return None;
        }
        let b = self.inner(e);
        (self.k(b) == N::Block && self.lo(b) == self.lo(e)).then_some(b)
    }
    fn is_forced_block(&self, e: Id) -> bool {
        match self.k(self.strip(e)) {
            N::If | N::While | N::For => true,
            N::Loop => self.style(Edition::E2024),
            _ => false,
        }
    }
    fn closure(&mut self, id: Id) -> D {
        let k = self.kids(id);
        let body = *k.last().unwrap();
        let ret = k.iter().any(|&c| self.k(c) == N::Ret);
        let ps = *k.iter().find(|&&c| self.k(c) == N::ClosureParams).unwrap();
        let m = self.ir.mark();
        let kw = self.toks(self.lo(id), self.lo(ps));
        if kw != NIL {
            self.ir.push(kw);
            self.ir.push(SPACE);
        }
        let p = self.closure_params(ps);
        if self.ir.flat(p) >= INF {
            self.wide_params.push(id);
        }
        self.ir.push(p);
        if ret {
            self.ir.push(SPACE);
            let r = self.child(id, N::Ret).unwrap();
            let r = self.node(r);
            self.ir.push(r);
        }
        let head = self.ir.cat(m);
        let mut e = body;
        if !ret && !self.in_macro {
            while let Some(b) = self.plain_block(e) {
                match self.simple_block(b) {
                    Some(x) if !self.has_pending(self.lo(b)) => e = x,
                    _ => break,
                }
            }
        }
        if let Some(b) = self.plain_block(e) {
            let pre = self.pre(self.lo(e), true);
            let d = if ret && self.simple_block(b).is_some() {
                self.block_expr(e, false)
            } else {
                self.block(b)
            };
            return self.ir.seq(&[head, SPACE, pre, d]);
        }
        let line = self.has_own(self.lo(e));
        let lead = self.block_lead(e);
        let d = self.expr(e);
        // Until 2021, an `if` in the block does not go on one line, as in statements
        let bd = if self.k(e) == N::If && !self.style(Edition::E2024) {
            self.ir.broken(d)
        } else {
            d
        };
        let b = self.ir.seq(&[lead, HARD, bd]);
        let h = self.ir.seq(&[head, SPACE, LBRACE]);
        let blk = self.block_of(h, b, RBRACE);
        if line {
            return blk;
        }
        let one = self.ir.seq(&[head, SPACE, d]);
        if self.in_macro && self.is_forced_block(e) {
            return one;
        }
        let s = self.strip(e);
        if self.is_forced_block(e) && e != body {
            return blk;
        }
        if self.k(s) == N::Match {
            self.closures.push((one, blk));
        }
        if !self.is_forced_block(e)
            && (matches!(self.k(s), N::Match | N::BlockExpr | N::StructLit | N::Loop)
                || self.is_opaque_macro(s) && self.ir.flat(d) < INF)
        {
            return one;
        }
        self.ir.either(one, blk)
    }
    /// The comments at the start of an added block.
    fn block_lead(&mut self, e: Id) -> D {
        let lo = self.lo(e);
        if !self.has_own(lo) {
            return NIL;
        }
        let m = self.ir.mark();
        for c in self.pending(lo) {
            self.ir.push(HARD);
            let c = self.take(c);
            self.ir.push(c);
        }
        self.ir.cat(m)
    }
    fn closure_params(&mut self, id: Id) -> D {
        let n = self.tree.get(id);
        let items = self.kids(id);
        if self.list_comments(&items, n.hi - 1) {
            return self.simple_list(n.lo, &items, n.hi - 1, true, INF, Self::generic);
        }
        let docs = self.list_docs(&items, n.hi - 1, |f, x| f.generic(x));
        let o = self.tok(n.lo);
        let c = self.tok(n.hi - 1);
        let v = if items.len() > 1 {
            self.ir.column(o, &docs, c, true)
        } else {
            self.ir.row(o, &docs, c)
        };
        let one = self.ir.row(o, &docs, c);
        let flat = self.ir.flat(one);
        if flat >= INF {
            return one;
        }
        let one = self.ir.flatten(one);
        // ` {` follows
        self.ir.choice(
            one,
            Rule::Fits {
                one,
                width: flat + 2,
                vert: v,
            },
            one,
            flat,
        )
    }
    /// `{ statements… }`
    pub(super) fn block(&mut self, id: Id) -> D {
        if self.is_skipped(id) {
            return self.raw(self.lo(id), self.hi(id), false);
        }
        let b = self.block_body(id);
        self.ir.seq(&[LBRACE, b])
    }
    /// From after `{` through `}`.
    pub(super) fn block_body(&mut self, id: Id) -> D {
        let n = self.tree.get(id);
        let old = self.in_macro;
        let m = self.ir.mark();
        self.statements(id, n.hi - 1);
        let b = self.ir.cat(m);
        self.in_macro = old;
        if b == NIL {
            return RBRACE;
        }
        let b = self.ir.indent(b);
        self.ir.seq(&[b, HARD, RBRACE])
    }
    fn block_expr(&mut self, id: Id, stmt: bool) -> D {
        let k = self.kids(id);
        let b = *k.last().unwrap();
        let m = self.ir.mark();
        if self.lo(b) > self.lo(id) {
            let h = self.range(id, self.lo(id), self.lo(b));
            self.ir.push(h);
            self.ir.push(SPACE);
        }
        if self.k(b) != N::Block {
            // A labeled loop and the like
            let x = self.expr(b);
            self.ir.push(x);
            return self.ir.cat(m);
        }
        let p = self.pre(self.lo(b), true);
        self.ir.push(p);
        let head = self.ir.cat(m);
        let labeled = self.k(k[0]) == N::Label;
        let plain = self.lo(b) == self.lo(id);
        let simple = if labeled || (plain && stmt) {
            None
        } else {
            self.simple_block(b)
        };
        let close = self.hi(b) - 1;
        if self.tree.children(b).next().is_none()
            && self.has_pending(close)
            && !self.list_comments(&[], close)
        {
            // `{ /* nothing */ }`
            let c = self.tok(close);
            return self.ir.seq(&[head, LBRACE, c]);
        }
        let v = self.block(b);
        let v = self.ir.seq(&[head, v]);
        let Some(x) = simple else { return v };
        let x = self.flat_expr(x);
        let one = self.ir.seq(&[head, LBRACE, SPACE, x, SPACE, RBRACE]);
        self.ir.either(one, v)
    }

    // ---- Control flow ----
    /// `header {`.
    fn header(&mut self, m: usize, cond: D, block: Id) -> u32 {
        let (mark, id) = self.ir.new_mark();
        debug_assert!(self.ir.mark() >= m);
        self.ir.push(mark);
        self.ir.push(cond);
        let p = self.pre(self.lo(block), false);
        self.ir.push(p);
        let b = self.ir.brace(id);
        self.ir.push(b);
        id
    }
    fn if_expr(&mut self, id: Id, stmt: bool) -> D {
        // Walk the `else if` sequence without recursion
        let m = self.ir.mark();
        let mut x = id;
        let mut one = None;
        let line = self.line == id;
        loop {
            let k = self.kids(x);
            let (cond, then) = (k[0], k[1]);
            let kw = self.tok(self.lo(x));
            self.ir.push(kw);
            self.ir.push(SPACE);
            let c = if line || x != id {
                self.flat_expr(cond)
            } else {
                self.expr(cond)
            };
            let mark = self.header(m, c, then);
            let simple = if x == id
                && !stmt
                && k.len() == 3
                && self.k(k[2]) == N::Block
                && !(self.k(cond) == N::Binary && self.has_let(cond))
            {
                self.simple_block(then).zip(self.simple_block(k[2]))
            } else {
                None
            };
            let mut b = self.block_body(then);
            if b == RBRACE {
                b = if x == id && k.len() == 2 {
                    self.ir.shut(mark)
                } else {
                    self.ir.seq(&[HARD, RBRACE])
                };
            }
            self.ir.push(b);
            let Some(&el) = k.get(2) else { break };
            let e = self.hi(then);
            let own = self.has_own(e);
            if own {
                let c = self.own(e);
                self.ir.push(c);
                self.ir.push(HARD);
            } else {
                self.ir.push(SPACE);
            }
            let ed = self.tok(e);
            self.ir.push(ed);
            self.ir.push(SPACE);
            if self.k(el) == N::If {
                x = el;
                continue;
            }
            let p = self.pre(self.lo(el), false);
            self.ir.push(p);
            self.ir.push(LBRACE);
            let mut b = self.block_body(el);
            if b == RBRACE {
                b = self.ir.seq(&[HARD, RBRACE]);
            }
            self.ir.push(b);
            if let Some((a, b)) = simple
                && !own
            {
                one = Some((kw, c, a, ed, b));
            }
            break;
        }
        let v = self.ir.cat(m);
        self.ir.no_flat(v);
        let Some((kw, c, a, ed, b)) = one else {
            return v;
        };
        let (a, b) = (self.flat_expr(a), self.flat_expr(b));
        let o = self.ir.seq(&[
            kw, SPACE, c, SPACE, LBRACE, SPACE, a, SPACE, RBRACE, SPACE, ed, SPACE, LBRACE, SPACE,
            b, SPACE, RBRACE,
        ]);
        let ok = self.ir.flat(o) <= self.cfg.cap(50);
        self.ir.either_capped(o, v, ok)
    }
    fn looped(&mut self, id: Id) -> D {
        let k = self.kids(id);
        let m = self.ir.mark();
        let block = *k.last().unwrap();
        let head = match self.k(id) {
            N::Loop => {
                self.push_tok(self.lo(id));
                NIL
            }
            N::While => {
                self.push_tok(self.lo(id));
                self.ir.push(SPACE);
                self.header_expr(k[0], block)
            }
            _ => {
                let kw = self.toks(self.lo(id), self.lo(k[0]));
                self.ir.push(kw);
                self.ir.push(SPACE);
                self.plain_for_head(id)
                    .unwrap_or_else(|| self.for_head(id))
            }
        };
        let mark = self.header(m, head, block);
        let h = self.ir.open_width(m);
        let b = self.block_body(block);
        let empty = b == RBRACE;
        let b = if empty { self.ir.shut(mark) } else { b };
        self.ir.push(b);
        let d = self.ir.cat(m);
        if !empty {
            self.ir.no_flat(d);
        }
        if h < INF {
            self.ir.set_head(d, h);
        }
        d
    }
    /// The expression before a block whose header counts as a whole, unless a comment is in between.
    fn header_expr(&mut self, x: Id, block: Id) -> D {
        if self.has_pending(self.lo(block)) {
            self.expr(x)
        } else {
            self.flat_expr(x)
        }
    }
    /// `pattern in expression`
    pub(super) fn for_head(&mut self, id: Id) -> D {
        let k = self.kids(id);
        let p = self.pat(k[0]);
        let i = self.tok(self.hi(k[0]));
        let l = self.ir.seq(&[p, SPACE, i]);
        self.assign(l, k[1])
    }
    fn match_expr(&mut self, id: Id) -> D {
        let k = self.kids(id);
        let m = self.ir.mark();
        self.push_tok(self.lo(id));
        self.ir.push(SPACE);
        let v = self.header_expr(k[0], k[1]);
        self.header(m, v, k[1]);
        let h = self.ir.open_width(m);
        let b = self.arms(k[1]);
        self.ir.push(b);
        let d = self.ir.cat(m);
        self.ir.no_flat(d);
        if h < INF {
            self.ir.set_head(d, h);
        }
        d
    }
    /// From after `{` through `}`.
    fn arms(&mut self, id: Id) -> D {
        let close = self.hi(id) - 1;
        let items = self.kids(id);
        let m = self.ir.mark();
        let mut first = true;
        for (i, &a) in items.iter().enumerate() {
            self.leading(self.lo(a), &mut first, true, true);
            if self.k(a) == N::InnerAttr {
                let d = self.attr(a);
                self.ir.push(d);
                continue;
            }
            let no_comma = self.in_macro && i + 1 == items.len() && self.tk(self.hi(a)) != T::Comma;
            let d = if self.is_skipped(a) {
                let r = self.raw(self.lo(a), self.hi(a), false);
                if self.tk(self.hi(a)) == T::Comma {
                    self.ir.seq(&[r, COMMA])
                } else {
                    r
                }
            } else {
                self.with_attrs(a, |f, a, lo| f.arm(a, lo, no_comma))
            };
            self.ir.push(d);
            if self.tk(self.hi(a)) == T::Comma {
                self.leading(self.hi(a), &mut first, true, false);
            }
        }
        self.leading(close, &mut first, true, false);
        let b = self.ir.cat(m);
        if b == NIL {
            return RBRACE;
        }
        let b = self.ir.indent(b);
        self.ir.seq(&[b, HARD, RBRACE])
    }
    fn arm(&mut self, id: Id, lo: u32, no_comma: bool) -> D {
        self.plain_arm(id, lo)
            .unwrap_or_else(|| self.arm_shapes(id, no_comma))
    }
    pub(super) fn arm_shapes(&mut self, id: Id, no_comma: bool) -> D {
        let k = self.parts(id);
        let mut lhs = self.pat(k[0]);
        let mut i = 1;
        let mut mark = None;
        if let Some(&g) = k.get(1).filter(|&&g| self.k(g) == N::Guard) {
            i = 2;
            let kw = self.tok(self.lo(g));
            let c = self.expr(self.inner(g));
            let g = self.ir.seq(&[kw, SPACE, c]);
            let (md, mid) = self.ir.new_mark();
            mark = Some(mid);
            let one = self.ir.seq(&[SPACE, g]);
            let two = self.ir.seq(&[HARD, g]);
            let two = self.ir.indent(two);
            let (before, start) = self.ir.new_mark();
            let g = self
                .ir
                .choice(one, Rule::Guard { one, two, start }, two, INF);
            // The pattern is followed by ` => {`
            self.ir.set_head(g, 5);
            lhs = self.ir.seq(&[before, lhs, md, g]);
        }
        let Some(&body) = k.get(i) else {
            return self.ir.seq(&[lhs, COMMA]);
        };
        // `=>`
        let at = self.hi(k[i - 1]);
        let arrow = self.toks(at, at + 2);
        let lhs = self.ir.seq(&[lhs, SPACE, arrow]);
        let mut e = body;
        if !self.in_macro {
            while let Some(b) = self.plain_block(e) {
                match self.simple_block(b) {
                    Some(x) if self.k(x) != N::MacroCall && !self.has_pending(self.lo(b)) => e = x,
                    _ => break,
                }
            }
        }
        if let Some(b) = self.plain_block(e) {
            let pre = self.pre(self.lo(e), true);
            let close = self.hi(b) - 1;
            if self.tree.children(b).next().is_none()
                && self.has_pending(close)
                && !self.list_comments(&[], close)
            {
                let c = self.tok(close);
                return self.ir.seq(&[lhs, SPACE, pre, LBRACE, c]);
            }
            let body = self.block_body(b);
            if self.tree.children(b).next().is_none() && body == RBRACE {
                return self.ir.seq(&[lhs, SPACE, pre, LBRACE, RBRACE]);
            }
            let br = if let Some(m) = mark {
                self.ir.brace(m)
            } else {
                self.ir.seq(&[SPACE, LBRACE])
            };
            return self.ir.seq(&[lhs, SPACE, pre, br, body]);
        }
        // Comments before the body of an arm go into the block
        let line = self.has_own(self.lo(e));
        let lead = self.block_lead(e);
        let d = self.expr_in(e, self.k(e) == N::If);
        let labeled = self.k(e) == N::BlockExpr
            && self.k(self.inner(e)) == N::Label
            && self.k(self.kids(e)[1]) == N::Block
            && self.hi(self.inner(e)) == self.lo(self.kids(e)[1]);
        let comma = if no_comma || labeled { NIL } else { COMMA };
        let one = self.ir.seq(&[SPACE, d, comma]);
        if self.in_macro {
            return self.ir.seq(&[lhs, one]);
        }
        let semi = self.style(Edition::E2024)
            && matches!(self.k(self.strip(e)), N::Return | N::Break | N::Continue);
        let sd = if semi { SEMI } else { NIL };
        let br = if let Some(m) = mark {
            self.ir.brace(m)
        } else {
            self.ir.seq(&[SPACE, LBRACE])
        };
        let b = self.ir.seq(&[lead, HARD, d, sd]);
        let b = self.ir.indent(b);
        let wrap = self.ir.seq(&[br, b, HARD, RBRACE]);
        if line {
            return self.ir.seq(&[lhs, wrap]);
        }
        let rule = Rule::Arm {
            one,
            wrap,
            guard: mark,
            body: d,
            extend: self.can_extend(e),
            whole: matches!(self.k(e), N::Match | N::Loop),
            semi: semi as u32,
        };
        let body = self.ir.choice(one, rule, wrap, INF);
        self.ir.set_head(body, 2);
        self.ir.seq(&[lhs, body])
    }
    /// May this expression open right after the `=>` of an arm?
    fn can_extend(&self, id: Id) -> bool {
        use N::*;
        let s = self.strip(id);
        match self.k(s) {
            Index => self.can_extend(self.inner(s)),
            Loop | Match | BlockExpr | Closure | Array | Call | MethodCall | MacroCall
            | StructLit | Tuple => true,
            _ => false,
        }
    }

    // ---- Macros ----
    pub(super) fn macro_call(&mut self, id: Id) -> D {
        let k = self.kids(id);
        let args = k[1];
        let path = self.toks(self.lo(k[0]), self.hi(k[0]));
        let bang = self.tok(self.hi(k[0]));
        let name = self.text(self.hi(k[0]) - 1);
        if self.k(args) == N::TokenTree {
            let at = self.lo(args);
            let head = self.ir.seq(&[path, bang]);
            let end = self.hi(args);
            if self.tk(at) == T::LBrace {
                let d = self.raw(at, end, true);
                return self.ir.seq(&[head, SPACE, d]);
            }
            if end == at + 2 && !self.has_pending(end - 1) {
                let d = self.toks(at, end);
                return self.ir.seq(&[head, d]);
            }
            // If the last line has only closing brackets, adjust the indentation
            let text = &self.src
                [self.t.start[at as usize] as usize..self.t.end[end as usize - 1] as usize];
            let blockish = text
                .lines()
                .last()
                .is_some_and(|l| l.trim().bytes().all(|c| matches!(c, b')' | b']' | b'}')));
            let d = self.raw(at, end, blockish);
            return self.ir.seq(&[head, d]);
        }
        let head = self.ir.seq(&[path, bang]);
        let open = self.lo(args);
        let items: Few<Id> = self
            .tree
            .children(args)
            .filter(|&c| self.k(c) != N::MacroRepeat)
            .collect();
        if self.child(args, N::MacroRepeat).is_some() {
            let old = std::mem::replace(&mut self.in_macro, true);
            let (o, a, s, b, c) = (
                self.tok(open),
                self.node(items[0]),
                self.tok(self.hi(items[0])),
                self.node(items[1]),
                self.tok(self.hi(items[1])),
            );
            self.in_macro = old;
            let one = self.ir.seq(&[head, o, a, s, SPACE, b, c]);
            let v = self.ir.seq(&[HARD, a, s, HARD, b]);
            let v = self.block_of(o, v, c);
            let v = self.ir.seq(&[head, v]);
            return self.ir.either(one, v);
        }
        let vec = name == "vec";
        let w = self.ir.flat(head);
        let l = if vec {
            self.list_expr(args, open, &items, 99, None, false)
        } else {
            self.list_expr(
                args,
                open,
                &items,
                w,
                (self.hi(k[0]) == self.lo(k[0]) + 1).then_some(name),
                true,
            )
        };
        self.ir.seq(&[head, l])
    }
}
fn is_item(k: N) -> bool {
    use N::*;
    matches!(
        k,
        Fn | Struct | Enum | Union | Trait | Impl | Mod | Const | Static | TypeAlias | Use
    )
}
