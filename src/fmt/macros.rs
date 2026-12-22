//! Definitions with `macro_rules!`. The left side of an arm stays as it is; only the body is
//! formatted.

use super::*;

impl Fmt<'_> {
    /// `None` if the body of any arm cannot be parsed. Then the whole macro stays as it is.
    pub(super) fn macro_rules(&mut self, id: Id, lo: u32) -> Option<D> {
        let arms = self.kids(id);
        let close = self.hi(id) - 1;
        let first = *arms.first()?;
        if self.tk(close) != T::RBrace
            || arms
                .iter()
                .any(|&a| self.k(a) != N::MacroArm || self.k(self.kids(a)[1]) == N::TokenTree)
        {
            return None;
        }
        // Up to the `{` after the name
        let open = self.lo(first) - 1;
        let bang = self.toks(lo, lo + 2);
        let name = self.toks(lo + 2, open);
        let o = self.tok(open);
        let m = self.ir.mark();
        self.vertical(
            &arms,
            close,
            Vert {
                sep: SEMI,
                trailing: true,
                blanks: true,
                align: false,
            },
            Self::macro_arm,
        );
        let b = self.ir.cat(m);
        let head = self.ir.seq(&[bang, SPACE, name, SPACE, o]);
        Some(self.block_of(head, b, RBRACE))
    }
    fn macro_arm(&mut self, id: Id) -> D {
        let k = self.kids(id);
        let (m, body) = (k[0], k[1]);
        let left = self.raw(self.lo(m), self.hi(m), false);
        let arrow = self.toks(self.hi(m), self.hi(m) + 2);
        let pre = self.pre(self.lo(body), true);
        let head = self.ir.seq(&[left, SPACE, arrow, SPACE, pre, LBRACE]);
        // The inner block of `{{ … }}` is not indented
        if let [s] = self.kids(body)[..]
            && self.k(s) == N::ExprStmt
            && self.hi(s) == self.hi(body) - 1
            && let Some(b) = self.plain_block(self.inner(s))
            && self.hi(b) == self.hi(s)
            && !self.has_pending(self.lo(b))
            && !self.has_pending(self.hi(b))
        {
            let b = self.block(b);
            return self.ir.seq(&[head, b, RBRACE]);
        }
        // It may expand to an expression, so add no `;` to a final `return`
        let close = self.hi(body) - 1;
        let old = std::mem::replace(&mut self.arm_end, close);
        let b = self.block_body(body);
        self.arm_end = old;
        self.ir.seq(&[head, b])
    }
}
