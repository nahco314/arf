//! Patterns.

use super::*;

impl Fmt<'_> {
    pub(super) fn pat(&mut self, id: Id) -> D {
        match self.k(id) {
            N::OrPat => self.or_pat(id),
            N::StructPat => self.struct_pat(id),
            N::TuplePat | N::TupleStructPat => self.tuple_pat(id),
            N::SlicePat => {
                let n = self.tree.get(id);
                let items = self.kids(id);
                self.simple_list(n.lo, &items, n.hi - 1, true, INF, Self::pat)
            }
            N::IdentPat => self.path(id),
            N::PathPat | N::RangePat | N::LitPat | N::ConstPat => {
                let d = self.generic(id);
                if self.ir.a(d).can_break && self.ir.flat(d) < INF {
                    self.ir.flatten(d)
                } else {
                    d
                }
            }
            N::PatField if self.has_attr(id) => {
                self.with_attrs(id, |f, id, lo| f.range(id, lo, f.hi(id)))
            }
            _ => self.generic(id),
        }
    }
    fn or_pat(&mut self, id: Id) -> D {
        // Drop the leading `|`
        let lead = self.pre(self.lo(id), true);
        let d = self.or_pat_list(id);
        self.ir.seq(&[lead, d])
    }
    fn or_pat_list(&mut self, id: Id) -> D {
        let xs = self.kids(id);
        let line = (1..xs.len()).any(|i| {
            let bar = self.hi(xs[i - 1]);
            self.pending(bar)
                .chain(self.pending(self.lo(xs[i])))
                .any(|c| self.is_line_comment(c))
        });
        let short = xs.iter().all(|&x| self.is_short(x));
        let docs: Few<D> = xs.iter().map(|&x| self.pat(x)).collect();
        if xs.len() == 1 {
            return docs[0];
        }
        if line {
            let m = self.ir.mark();
            self.ir.push(docs[0]);
            for i in 1..xs.len() {
                let bar = self.hi(xs[i - 1]);
                for c in self.pending(bar) {
                    self.ir.push(if self.t.comments[c].flags & NL != 0 {
                        HARD
                    } else {
                        SPACE
                    });
                    let c = self.take(c);
                    self.ir.push(c);
                }
                self.ir.push(HARD);
                let b = self.ir.tok(bar);
                for d in [b, SPACE, docs[i]] {
                    self.ir.push(d);
                }
            }
            return self.ir.cat(m);
        }
        let bars: Few<D> = (1..xs.len())
            .map(|i| self.tok(self.hi(xs[i - 1])))
            .collect();
        if short && docs.iter().all(|&d| self.ir.flat(d) <= 20) {
            return self.ir.fill(&docs, true);
        }
        let build = |f: &mut Self, nl: D| {
            let m = f.ir.mark();
            f.ir.push(docs[0]);
            for i in 1..docs.len() {
                for d in [nl, bars[i - 1], SPACE, docs[i]] {
                    f.ir.push(d);
                }
            }
            f.ir.cat(m)
        };
        let one = build(self, SPACE);
        let v = build(self, HARD);
        self.ir.either(one, v)
    }
    /// Short patterns that may be packed onto lines.
    fn is_short(&self, id: Id) -> bool {
        match self.k(id) {
            N::WildPat | N::RestPat | N::LitPat | N::ConstPat => true,
            N::IdentPat => self.kids(id).iter().all(|&c| self.k(c) == N::Path),
            N::PathPat => self.child(id, N::MacroCall).is_none() && !self.style(Edition::E2027),
            N::TuplePat | N::ParenPat => {
                let k = self.kids(id);
                k.len() <= 1 && (self.k(id) == N::TuplePat || k.iter().all(|&c| self.is_short(c)))
            }
            N::TupleStructPat => {
                let k = self.kids(id);
                let segs = self.tree.children(k[0]).count();
                segs <= 1 && k.len() <= 2
            }
            N::RefPat | N::BoxPat | N::OrPat => self.tree.children(id).all(|c| self.is_short(c)),
            _ => false,
        }
    }
    fn struct_pat(&mut self, id: Id) -> D {
        let k = self.kids(id);
        let path = self.path(k[0]);
        let fields = &k[1..];
        let open = self.hi(k[0]);
        let close = self.hi(id) - 1;
        let pre = self.pre(open, true);
        if fields.is_empty() && !self.has_pending(close) {
            let e = BRACES;
            return self.ir.seq(&[path, pre, SPACE, e]);
        }
        let head = self.ir.seq(&[path, pre, SPACE, LBRACE]);
        let rest = fields.last().is_some_and(|&f| self.k(f) == N::RestPat);
        if self.list_comments(fields, close) || fields.iter().any(|&f| self.has_attr(f)) {
            let m = self.ir.mark();
            self.vertical(
                fields,
                close,
                Vert {
                    sep: COMMA,
                    trailing: true,
                    blanks: true,
                    align: true,
                },
                Self::pat,
            );
            let b = self.ir.cat(m);
            return self.block_of(head, b, RBRACE);
        }
        let docs = self.list_docs(fields, close, |f, x| f.pat(x));
        let sum = docs.iter().fold(0, |s, &d| s + self.ir.flat(d)) + 2 * (docs.len() as u32 - 1);
        let o = self.ir.seq(&[head, SPACE]);
        let c = self.ir.seq(&[SPACE, RBRACE]);
        let one = self.ir.row(o, &docs, c);
        let mut v = self.ir.column(head, &docs, RBRACE, !rest);
        if rest && docs.len() > 1 && sum > self.cfg.cap(18) && sum - 4 <= self.cfg.cap(18) {
            // If only the added `..` exceeds the limit, the fields stay on one line
            let b = self.ir.row(HARD, &docs, NIL);
            v = self.block_of(head, b, RBRACE);
        }
        self.ir.either_capped(one, v, sum <= self.cfg.cap(18))
    }
    fn tuple_pat(&mut self, id: Id) -> D {
        let k = self.kids(id);
        // Keep sequences with anything unknown as they are
        if k.iter().any(|&x| self.k(x) == N::Guard) {
            return self.generic(id);
        }
        let (name, items) = if self.k(id) == N::TupleStructPat {
            (self.path(k[0]), &k[1..])
        } else {
            (NIL, &k[..])
        };
        let open = if name == NIL {
            self.lo(id)
        } else {
            self.hi(k[0])
        };
        let close = self.hi(id) - 1;
        if items.is_empty() || self.list_comments(items, close) {
            let l = self.simple_list(open, items, close, true, INF, Self::pat);
            return self.ir.seq(&[name, l]);
        }
        let docs = self.list_docs(items, close, |f, x| f.node(x));
        let o = self.tok(open);
        let o = self.ir.seq(&[name, o]);
        let mut c = self.tok(close);
        if items.len() == 1 && self.k(id) == N::TuplePat && self.k(items[0]) != N::RestPat {
            c = self.ir.seq(&[COMMA, c]);
        }
        let one = self.ir.row(o, &docs, c);
        let vc = self.ir.tok(close);
        let v = if docs.len() > 1
            && items.iter().all(|&x| self.is_short(x))
            && docs.iter().all(|&d| self.ir.flat(d) <= 20)
            && false
        {
            let f = self.ir.fill(&docs, false);
            let b = self.ir.seq(&[HARD, f, COMMA]);
            self.block_of(o, b, vc)
        } else {
            self.ir.column(o, &docs, vc, true)
        };
        let flat = self.ir.flat(one);
        if docs.len() == 1 && self.ir.a(docs[0]).can_break {
            let mut x = items[0];
            while matches!(self.k(x), N::RefPat) {
                x = self.inner(x);
            }
            if matches!(self.k(x), N::TuplePat | N::StructPat | N::TupleStructPat) {
                let head = self.ir.a(one).head;
                return self
                    .ir
                    .choice(one, Rule::Head { one, head, vert: v }, one, flat);
            }
        }
        self.ir.either(one, v)
    }
}
