//! `macro_rules!` の定義。腕の左辺は原文のまま、本体だけを整形する。

use super::*;

impl Fmt<'_> {
    /// 本体を解釈できない腕が 1 つでもあれば `None`。そのときは全体を原文のまま残す。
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
        // 名前の後ろの `{` まで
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
        // `{{ … }}` は中のブロックを字下げしない
        if let [s] = self.kids(body)[..]
            && self.k(s) == N::ExprStmt
            && self.hi(s) == self.hi(body) - 1
            && let Some(b) = self.plain_block(self.kids(s)[0])
            && self.hi(b) == self.hi(s)
            && !self.has_pending(self.lo(b))
            && !self.has_pending(self.hi(b))
        {
            let b = self.block(b);
            return self.ir.seq(&[head, b, RBRACE]);
        }
        // 展開先が式かもしれないので、最後の `return` に `;` を足さない
        let close = self.hi(body) - 1;
        let old = std::mem::replace(&mut self.arm_end, close);
        let b = self.block_body(body);
        self.arm_end = old;
        self.ir.seq(&[head, b])
    }
}
