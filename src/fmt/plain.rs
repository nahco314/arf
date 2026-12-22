//! A shortcut for short statements that are formatted already.
//!
//! In most files, most statements fit on a line and stay as they are. When that is certain, the
//! source text is taken as one leaf instead of building every shape the statement could have.

use super::*;

impl Fmt<'_> {
    /// The statement `id` as a single leaf. `lo` is the first token after the attributes.
    pub(super) fn plain(&mut self, id: Id, lo: u32) -> Option<D> {
        let hi = self.hi(id);
        let (start, end) = (self.t.start[lo as usize], self.t.end[hi as usize - 1]);
        // Every limit on what may share a line is at least this wide, or is for something that
        // `is_plain` rejects.
        let room = self
            .cfg
            .max_width
            .saturating_sub(self.depth * self.cfg.tab_spaces);
        if !self.shortcut || end - start >= self.cfg.cap(60).min(60).min(room) {
            return None;
        }
        let parts = self.parts(id);
        let semi = self.tk(hi - 1) == T::Semi;
        let e = match self.k(id) {
            N::ExprStmt => parts[0],
            N::Let if semi => {
                if !self.space(lo) || !self.plain_pat(parts[0]) {
                    return None;
                }
                let mut at = self.hi(parts[0]);
                let mut value = 1;
                if self.tk(at) == T::Colon {
                    if !self.joint(at - 1) || !self.space(at) || !self.plain_path(parts[1]) {
                        return None;
                    }
                    at = self.hi(parts[1]);
                    value = 2;
                }
                if parts.len() != value + 1 || !self.space(at - 1) || !self.space(at) {
                    return None;
                }
                parts[value]
            }
            _ => return None,
        };
        let ok = match self.k(e) {
            N::Return if semi => match self.tree.children(e).next() {
                Some(x) => self.space(self.lo(e)) && self.is_plain(x),
                None => true,
            },
            _ => self.is_plain(e),
        };
        if !ok || semi && !self.joint(hi - 2) {
            return None;
        }
        let text = &self.src[start as usize..end as usize];
        if text.contains('\n') || (lo + 1..hi).any(|i| self.t.flags[i as usize] & COMMENT != 0) {
            return None;
        }
        Some(self.ir.plain(lo, hi))
    }
    /// Is there one space after the token?
    fn space(&self, i: u32) -> bool {
        let end = self.t.end[i as usize];
        self.t.start[i as usize + 1] == end + 1 && self.src.as_bytes()[end as usize] == b' '
    }
    fn all_joint(&self, lo: u32, hi: u32) -> bool {
        (lo..hi).all(|i| self.joint(i))
    }
    /// A path or a path type without any spaces.
    fn plain_path(&self, id: Id) -> bool {
        matches!(self.k(id), N::Path | N::PathType) && self.path_tokens(self.lo(id), self.hi(id))
    }
    fn path_tokens(&self, lo: u32, hi: u32) -> bool {
        self.all_joint(lo, hi - 1)
            && (lo..hi).all(|i| {
                let k = self.tk(i);
                is_ident(k)
                    || matches!(k, T::Colon | T::Dot | T::Int)
                    || k == T::Lt && i + 1 < hi && self.tk(i + 1) != T::Gt
                    || k == T::Gt
            })
    }
    fn plain_pat(&self, id: Id) -> bool {
        let (lo, hi) = (self.lo(id), self.hi(id));
        match self.k(id) {
            N::WildPat => true,
            N::IdentPat => hi - lo == 1 || hi - lo == 2 && self.tk(lo) == T::Mut && self.space(lo),
            _ => false,
        }
    }
    /// Is the expression certain to keep its text if it fits on the line?
    fn is_plain(&self, id: Id) -> bool {
        use N::*;
        let (lo, hi) = (self.lo(id), self.hi(id));
        match self.k(id) {
            Lit => self.tk(hi - 1) != T::Float || !self.text(hi - 1).ends_with('.'),
            PathExpr => self.path_tokens(lo, hi),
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
            Cast => {
                let mut k = self.tree.children(id);
                let (Some(x), Some(t)) = (k.next(), k.next()) else {
                    return false;
                };
                let a = self.hi(x);
                self.space(a - 1) && self.space(a) && self.plain_path(t) && self.is_plain(x)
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
                self.k(x) != Try && self.joint(hi - 2) && self.is_plain(x)
            }
            FieldExpr | N::Await => {
                let x = self.inner(id);
                let a = self.hi(x);
                self.joint(a - 1) && self.path_tokens(a, hi) && self.is_plain(x)
            }
            MethodCall => {
                let x = self.inner(id);
                let a = self.hi(x);
                let Some(args) = self.child(id, Args) else {
                    return false;
                };
                let b = self.lo(args);
                self.joint(a - 1)
                    && self.path_tokens(a, b)
                    && self.joint(b - 1)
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
            Tuple => self.tree.children(id).nth(1).is_some() && self.plain_list(id),
            Array => self.plain_list(id),
            MacroCall => {
                let mut k = self.tree.children(id);
                let (Some(p), Some(args)) = (k.next(), k.next()) else {
                    return false;
                };
                self.k(args) == MacroArgs
                    && matches!(self.tk(self.lo(args)), T::LParen | T::LBrack)
                    && self.path_tokens(lo, self.hi(p))
                    && self.all_joint(self.hi(p) - 1, self.lo(args))
                    && self.plain_list(args)
            }
            _ => false,
        }
    }
    /// The items of a bracketed list, with `, ` in between and nothing after the last.
    fn plain_list(&self, id: Id) -> bool {
        let close = self.hi(id) - 1;
        let mut at = self.lo(id);
        for (i, x) in self.tree.children(id).enumerate() {
            let ok = if i == 0 {
                self.lo(x) == at + 1 && self.joint(at)
            } else {
                self.lo(x) == at + 1
                    && self.tk(at) == T::Comma
                    && self.joint(at - 1)
                    && self.space(at)
            };
            if !ok || !self.is_plain(x) {
                return false;
            }
            at = self.hi(x);
        }
        if at == self.lo(id) {
            return at + 1 == close && self.joint(at);
        }
        at == close && self.joint(at - 1)
    }
}
