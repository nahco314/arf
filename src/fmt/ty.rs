//! Types, paths, generics and function parameters.

use super::*;

impl Fmt<'_> {
    pub(super) fn ty(&mut self, id: Id) -> D {
        match self.k(id) {
            N::GenericArgs | N::GenericParams => {
                let n = self.tree.get(id);
                let items = self.kids(id);
                if let [x] = items[..]
                    && self.k(x) == N::TupleType
                    && !self.list_comments(&items, n.hi - 1)
                {
                    // Open as `Vec<(`
                    let (o, d, c) = (self.tok(n.lo), self.node(x), self.tok(n.hi - 1));
                    return self.ir.seq(&[o, d, c]);
                }
                self.simple_list(n.lo, &items, n.hi - 1, true, INF, Self::node)
            }
            N::TupleType => {
                let n = self.tree.get(id);
                let items = self.kids(id);
                if items.len() == 1 {
                    let o = self.tok(n.lo);
                    let d = self.node(items[0]);
                    let d = self.with_after(d, n.hi - 2);
                    let c = self.tok(n.hi - 1);
                    return self.ir.seq(&[o, d, COMMA, c]);
                }
                self.simple_list(n.lo, &items, n.hi - 1, true, self.cfg.cap(60), Self::node)
            }
            N::Params => {
                let n = self.tree.get(id);
                let items = self.kids(id);
                let trailing = !self.is_variadic(&items);
                self.simple_list(n.lo, &items, n.hi - 1, trailing, INF, Self::param)
            }
            N::ParenArgs => {
                // `Fn(A, B) -> C`
                let n = self.tree.get(id);
                let close = self.t.list[n.lo as usize].pair;
                let items: Few<Id> = self
                    .tree
                    .children(id)
                    .filter(|&c| self.k(c) != N::Ret)
                    .collect();
                if items.is_empty() {
                    return self.generic(id);
                }
                let l = self.simple_list(n.lo, &items, close, true, INF, Self::node);
                match self.child(id, N::Ret) {
                    Some(r) => {
                        let r = self.node(r);
                        let one = self.ir.seq(&[l, SPACE, r]);
                        let v = self.ir.broken(l);
                        let v = self.ir.seq(&[v, SPACE, r]);
                        self.ir.either(one, v)
                    }
                    None => l,
                }
            }
            N::Bounds => self.bounds(id),
            N::Param | N::SelfParam => self.param(id),
            _ => self.generic(id),
        }
    }
    pub(super) fn is_variadic(&self, items: &[Id]) -> bool {
        items.last().is_some_and(|&x| {
            let h = self.hi(x);
            h - self.lo(x) >= 3
                && self.tk(h - 1) == T::Dot
                && self.tk(h - 2) == T::Dot
                && self.tk(h - 3) == T::Dot
        })
    }
    pub(super) fn param(&mut self, id: Id) -> D {
        self.with_inline_attr(id)
    }
    /// Keeps a single attribute on the same line.
    pub(super) fn with_inline_attr(&mut self, id: Id) -> D {
        if !self.has_attr(id) {
            return self.generic(id);
        }
        let attrs = self
            .tree
            .children(id)
            .take_while(|&c| self.k(c) == N::Attr)
            .count();
        let a = self.tree.children(id).next().unwrap();
        let lo = self.hi(a);
        if attrs > 1 || self.has_own(lo) {
            return self.with_attrs(id, |f, id, lo| f.range(id, lo, f.hi(id)));
        }
        let a = self.attr(a);
        let r = self.range(id, lo, self.hi(id));
        let one = self.ir.seq(&[a, SPACE, r]);
        let v = self.ir.seq(&[a, HARD, r]);
        let flat = self.ir.flat(one);
        self.ir.choice(
            one,
            Rule::Fits {
                one,
                width: self.ir.flat(a),
                vert: v,
            },
            one,
            flat,
        )
    }
    /// `A + B` on one line, or one per line with a leading `+`.
    pub(super) fn bounds(&mut self, id: Id) -> D {
        let xs = self.kids(id);
        if xs.is_empty() {
            return NIL;
        }
        let docs: Few<D> = xs.iter().map(|&x| self.node(x)).collect();
        let d = self.plus_list(&xs, &docs);
        let end = self.hi(id) - 1;
        if self.hi(*xs.last().unwrap()) > end {
            return d;
        }
        // A redundant `+`
        let p = self.tok(end);
        self.ir.seq(&[d, SPACE, p])
    }
    pub(super) fn plus_list(&mut self, xs: &[Id], docs: &[D]) -> D {
        if docs.len() == 1 {
            return docs[0];
        }
        let ops: Few<D> = (1..xs.len())
            .map(|i| {
                let p = self.hi(xs[i - 1]);
                self.tok(p)
            })
            .collect();
        let m = self.ir.mark();
        self.ir.push(docs[0]);
        for i in 1..docs.len() {
            for d in [SPACE, ops[i - 1], SPACE, docs[i]] {
                self.ir.push(d);
            }
        }
        let one = self.ir.cat(m);
        let m = self.ir.mark();
        for i in 1..docs.len() {
            for d in [HARD, ops[i - 1], SPACE, docs[i]] {
                self.ir.push(d);
            }
        }
        let rest = self.ir.cat(m);
        let rest = self.ir.indent(rest);
        let v = self.ir.seq(&[docs[0], rest]);
        self.ir.either(one, v)
    }
    /// A path in an expression. Does not break the generic arguments if they fit on one line.
    pub(super) fn path(&mut self, id: Id) -> D {
        let d = self.generic(id);
        let flat = self.ir.flat(d);
        if !self.ir.a(d).can_break || flat >= INF {
            return d;
        }
        // Open the arguments that follow first. Break this only if it does not fit by itself
        let one = self.ir.flatten(d);
        self.ir.choice(
            one,
            Rule::Fits {
                one,
                width: flat,
                vert: d,
            },
            one,
            flat,
        )
    }
}
