//! A handwritten recursive descent parser. It accepts more than rustc and reports no semantic
//! errors.
//!
//! It does not build the tree directly. It emits events, which are then turned into an array in
//! preorder. For left recursion, `precede` inserts a parent afterwards.

use crate::lexer::{Error, JOINT, T, Tokens};
use crate::tree::{N, Node, Tree};
use std::collections::HashMap;

pub struct Event {
    /// Tombstones are ignored.
    kind: N,
    /// At the start, the first token. At the end, one past the last token.
    tok: u32,
    /// At the start: the event of a parent inserted around this one (0 if none). At the end:
    /// `CLOSE`.
    link: u32,
}
const CLOSE: u32 = u32::MAX;

type R<X = ()> = Result<X, Error>;
type M = usize;
#[derive(Clone, Copy)]
struct Done(usize);

/// Limit on nesting. Beyond it, the file is left unchanged, as with a syntax error.
/// Lower on wasm, where the host decides the size of the stack.
const MAX_DEPTH: u32 = if cfg!(target_family = "wasm") {
    500
} else {
    4000
};

#[derive(Clone, Copy, PartialEq)]
enum MacroResult {
    Args,
    Opaque,
}

#[derive(Default)]
pub struct Buffers {
    events: Vec<Event>,
    stack: Vec<u32>,
    chain: Vec<N>,
}

struct Parser<'a> {
    src: &'a str,
    t: &'a Tokens,
    p: u32,
    /// End of the range to read. Only smaller while reading macro arguments.
    end: u32,
    ev: Vec<Event>,
    depth: u32,
    macros: HashMap<u32, MacroResult>,
    has_larrow: bool,
}

pub fn parse(src: &str, t: &Tokens) -> R<Tree> {
    let mut tree = Tree::default();
    parse_into(src, t, &mut Buffers::default(), &mut tree)?;
    Ok(tree)
}
/// Like `parse`, reusing the memory of `buf` and `tree`.
pub fn parse_into(src: &str, t: &Tokens, buf: &mut Buffers, tree: &mut Tree) -> R {
    let mut ev = std::mem::take(&mut buf.events);
    ev.clear();
    ev.reserve(t.len() * 2);
    let end = t.len() as u32 - 1;
    let mut p = Parser {
        src,
        t,
        p: 0,
        end,
        ev,
        depth: 0,
        macros: HashMap::new(),
        has_larrow: t.has_larrow,
    };
    // Fill number 0, because it means "no parent".
    p.ev.push(Event {
        kind: N::Tombstone,
        tok: 0,
        link: 0,
    });
    let m = p.open();
    let r = p.items_until_end();
    p.close(m, N::File);
    buf.events = p.ev;
    r?;
    build(buf, &mut tree.nodes);
    Ok(())
}

fn build(buf: &mut Buffers, nodes: &mut Vec<Node>) {
    let Buffers {
        events: ev,
        stack,
        chain,
    } = buf;
    nodes.clear();
    nodes.reserve(ev.len() / 2);
    stack.clear();
    chain.clear();
    for i in 1..ev.len() {
        let Event { kind, tok, link } = ev[i];
        if link == CLOSE {
            if kind != N::Tombstone {
                let id = stack.pop().unwrap();
                let size = nodes.len() as u32 - id;
                let n = &mut nodes[id as usize];
                n.hi = tok;
                n.size = size;
            }
            continue;
        }
        if kind == N::Tombstone {
            continue;
        }
        if link == 0 {
            stack.push(nodes.len() as u32);
            nodes.push(Node {
                kind,
                lo: tok,
                hi: tok,
                size: 1,
            });
            continue;
        }
        chain.push(kind);
        let mut l = link;
        while l != 0 {
            let e = &mut ev[l as usize];
            if e.kind != N::Tombstone {
                chain.push(e.kind);
            }
            e.kind = N::Tombstone;
            l = e.link;
        }
        while let Some(kind) = chain.pop() {
            stack.push(nodes.len() as u32);
            nodes.push(Node {
                kind,
                lo: tok,
                hi: tok,
                size: 1,
            });
        }
    }
    debug_assert!(stack.is_empty());
}

#[derive(Clone, Copy, PartialEq)]
struct Ctx {
    /// Are struct literals allowed?
    lit: bool,
    /// At the start of a statement, where no binary operator may follow a block-like expression.
    stmt: bool,
}
const EXPR: Ctx = Ctx {
    lit: true,
    stmt: false,
};
const COND: Ctx = Ctx {
    lit: false,
    stmt: false,
};
const STMT: Ctx = Ctx {
    lit: true,
    stmt: true,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Bin,
    Assign,
    Range,
    Cast,
}

impl<'a> Parser<'a> {
    // ---- Basics ----
    #[inline]
    fn nth(&self, n: u32) -> T {
        let i = self.p + n;
        if i >= self.end {
            T::Eof
        } else {
            self.t.list[i as usize].kind
        }
    }
    #[inline]
    fn cur(&self) -> T {
        self.nth(0)
    }
    #[inline]
    fn at(&self, k: T) -> bool {
        self.cur() == k
    }
    /// Is this a sequence of punctuation without gaps?
    fn at_seq(&self, ks: &[T]) -> bool {
        self.seq_from(0, ks)
    }
    fn seq_from(&self, from: u32, ks: &[T]) -> bool {
        ks.iter().enumerate().all(|(i, &k)| {
            let n = from + i as u32;
            self.nth(n) == k && (i + 1 == ks.len() || self.joint(n))
        })
    }
    #[inline]
    fn joint(&self, n: u32) -> bool {
        self.t.list[(self.p + n) as usize].flags & JOINT != 0
    }
    fn text(&self, n: u32) -> &'a str {
        if self.p + n >= self.end {
            ""
        } else {
            self.t.text(self.src, self.p + n)
        }
    }
    /// A contextual keyword.
    fn at_word(&self, w: &str) -> bool {
        self.word(0, w)
    }
    fn word(&self, n: u32, w: &str) -> bool {
        self.nth(n) == T::Ident && self.text(n) == w
    }
    #[inline]
    fn bump(&mut self) {
        self.p += 1;
    }
    fn eat(&mut self, k: T) -> bool {
        let y = self.at(k);
        if y {
            self.bump();
        }
        y
    }
    fn eat_word(&mut self, w: &str) -> bool {
        let y = self.at_word(w);
        if y {
            self.bump();
        }
        y
    }
    #[cold]
    fn err<X>(&self, msg: &str) -> R<X> {
        let i = self.p.min(self.t.len() as u32 - 1);
        let found = if self.p >= self.end && self.t.list[i as usize].kind == T::Eof {
            "end of file".to_string()
        } else {
            format!("`{}`", self.t.text(self.src, i))
        };
        Err(Error {
            offset: self.t.list[i as usize].start,
            msg: format!("expected {msg}, found {found}"),
        })
    }
    fn expect(&mut self, k: T, msg: &str) -> R {
        if self.eat(k) { Ok(()) } else { self.err(msg) }
    }
    fn open(&mut self) -> M {
        self.ev.push(Event {
            kind: N::Tombstone,
            tok: self.p,
            link: 0,
        });
        self.ev.len() - 1
    }
    fn close(&mut self, m: M, kind: N) -> Done {
        self.ev[m].kind = kind;
        self.ev.push(Event {
            kind,
            tok: self.p,
            link: CLOSE,
        });
        Done(m)
    }
    fn precede(&mut self, d: Done) -> M {
        let m = self.open();
        // Link to the outermost parent, so that `build` can walk from the inside out.
        self.ev[d.0].link = m as u32;
        m
    }
    fn leaf(&mut self, kind: N) -> Done {
        let m = self.open();
        self.bump();
        self.close(m, kind)
    }
    fn nested<X>(&mut self, f: impl FnOnce(&mut Self) -> R<X>) -> R<X> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            let i = self.p.min(self.t.len() as u32 - 1);
            return Err(Error {
                offset: self.t.list[i as usize].start,
                msg: "code is nested too deeply".into(),
            });
        }
        let r = f(self);
        self.depth -= 1;
        r
    }
    fn is_name(&self, n: u32) -> bool {
        matches!(self.nth(n), T::Ident | T::RawIdent | T::MacroVar)
    }
    fn name(&mut self) -> R {
        // In 2015, `async` and the like are ordinary names
        if self.is_name(0) || matches!(self.cur(), T::Async | T::Await | T::Dyn) {
            self.bump();
            Ok(())
        } else {
            self.err("identifier")
        }
    }
    /// Reads items separated by `,` from `open` to `close`.
    fn list(&mut self, close: T, mut f: impl FnMut(&mut Self) -> R) -> R {
        self.bump();
        while !self.at(close) {
            f(self)?;
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect(close, "`,` or closing delimiter")
    }
    fn token_tree(&mut self) -> Done {
        let m = self.open();
        self.p = self.t.list[self.p as usize].pair + 1;
        self.close(m, N::TokenTree)
    }
    fn at_delim(&self) -> bool {
        matches!(self.cur(), T::LParen | T::LBrace | T::LBrack)
    }

    // ---- Attributes and visibility ----
    fn attrs(&mut self) -> R {
        while self.at(T::Hash) && self.nth(1) == T::LBrack {
            let m = self.open();
            self.bump();
            self.bump();
            self.attr_body()?;
            self.close(m, N::Attr);
        }
        Ok(())
    }
    fn inner_attrs(&mut self) -> R {
        while self.at(T::Hash) && self.nth(1) == T::Bang && self.nth(2) == T::LBrack {
            let m = self.open();
            self.p += 3;
            self.attr_body()?;
            self.close(m, N::InnerAttr);
        }
        Ok(())
    }
    fn attr_body(&mut self) -> R {
        // The contents are just tokens here. The formatter interprets them.
        while !self.at(T::RBrack) {
            if self.at_delim() {
                self.p = self.t.list[self.p as usize].pair;
            } else if self.at(T::Eof) {
                return self.err("`]`");
            }
            self.bump();
        }
        self.bump();
        Ok(())
    }
    fn vis(&mut self) {
        let m = self.open();
        if self.at(T::Crate) && !self.seq_from(1, &[T::Colon, T::Colon]) {
            self.bump();
        } else if self.eat(T::Pub) {
            if self.at(T::LParen)
                && (self.nth(1) == T::In
                    || (matches!(self.nth(1), T::Crate | T::SelfLower | T::Super)
                        && self.nth(2) == T::RParen))
            {
                self.p = self.t.list[self.p as usize].pair + 1;
            }
        } else if self.at_restriction() {
            self.bump();
            self.p = self.t.list[self.p as usize].pair + 1;
            self.close(m, N::Vis);
            return;
        } else {
            return;
        }
        if self.at_restriction() {
            self.bump();
            self.p = self.t.list[self.p as usize].pair + 1;
        }
        self.close(m, N::Vis);
    }

    /// `mut(crate)`, `impl(in foo::bar)` (unstable)
    fn at_restriction(&self) -> bool {
        matches!(self.cur(), T::Mut | T::Impl)
            && self.nth(1) == T::LParen
            && (self.nth(2) == T::In
                || (matches!(self.nth(2), T::Crate | T::SelfLower | T::Super)
                    && self.nth(3) == T::RParen))
    }

    // ---- item ----
    fn items_until_end(&mut self) -> R {
        self.inner_attrs()?;
        while self.cur() != T::Eof {
            self.item_or_macro()?;
        }
        Ok(())
    }
    fn item_or_macro(&mut self) -> R {
        if self.at(T::Semi) {
            self.leaf(N::Empty);
            return Ok(());
        }
        let m = self.open();
        self.attrs()?;
        if self.item(m)? {
            return Ok(());
        }
        if self.at(T::Const) && self.nth(1) == T::LBrace {
            self.expr(STMT)?;
            self.close(m, N::ExprStmt);
            return Ok(());
        }
        if self.at_macro_call() {
            self.macro_call()?;
            self.eat(T::Semi);
            self.close(m, N::ExprStmt);
            return Ok(());
        }
        self.err("item")
    }

    /// Reads an item, if there is one. Its attributes are already inside `m`.
    fn item(&mut self, m: M) -> R<bool> {
        self.nested(|p| p.item_inner(m))
    }
    fn item_inner(&mut self, m: M) -> R<bool> {
        if self.is_name(0) && !self.contextual_item() {
            // `foo! { .. }`, `macro_rules! name { .. }`
            if self.at_word("macro_rules") && self.nth(1) == T::Bang && self.is_name(2) {
                self.p += 3;
                self.macro_rules()?;
                self.close(m, N::MacroRules);
                return Ok(true);
            }
            return Ok(false);
        }
        self.vis();
        if self.at_word("reuse") && (self.path_start(1) || matches!(self.nth(1), T::Lt | T::Impl)) {
            // Function delegation (unstable). Kept as it is.
            while !matches!(self.cur(), T::Semi | T::Eof)
                && !(self.at(T::LBrace) && self.t.list[self.p as usize - 1].kind != T::Colon)
            {
                self.p = self.t.list[self.p as usize].pair.max(self.p) + 1;
            }
            if self.at(T::LBrace) {
                self.token_tree();
                self.eat(T::Semi);
            } else {
                self.expect(T::Semi, "`;`")?;
            }
            self.close(m, N::TokenTree);
            return Ok(true);
        }
        let kind = match self.cur() {
            T::Use if self.nth(1) != T::Pipe && !matches!(self.nth(1), T::Move | T::Async) => {
                self.bump();
                self.use_tree()?;
                self.expect(T::Semi, "`;`")?;
                N::Use
            }
            T::Mod => {
                self.bump();
                self.name()?;
                self.mod_body()?
            }
            T::Struct => {
                self.bump();
                self.struct_rest()?;
                N::Struct
            }
            T::Ident if self.at_word("union") && self.is_name(1) => {
                self.bump();
                self.struct_rest()?;
                N::Union
            }
            T::Enum => {
                self.bump();
                self.name()?;
                self.generics()?;
                self.where_clause()?;
                if !self.at(T::LBrace) {
                    return self.err("`{`");
                }
                let v = self.open();
                self.list(T::RBrace, Self::variant)?;
                self.close(v, N::Variants);
                N::Enum
            }
            T::Type => {
                self.type_alias()?;
                N::TypeAlias
            }
            T::Static => {
                if self.static_is_closure() {
                    return Ok(false);
                }
                self.bump();
                self.eat(T::Mut);
                self.const_rest()?;
                N::Static
            }
            T::Const
                if matches!(
                    self.nth(1),
                    T::Ident | T::RawIdent | T::MacroVar | T::Underscore | T::Mut
                ) && !self.fn_ahead()
                    && !self.word(1, "auto")
                    && !(self.word(1, "gen") && matches!(self.nth(2), T::LBrace | T::Move)) =>
            {
                self.bump();
                self.eat(T::Mut);
                self.const_rest()?;
                N::Const
            }
            T::Const
                if !self.fn_ahead()
                    && !matches!(self.nth(1), T::Trait | T::Unsafe | T::Impl)
                    && !self.word(1, "auto") =>
            {
                return Ok(false);
            }
            T::Extern if self.nth(1) == T::Crate => {
                self.p += 2;
                if !self.eat(T::SelfLower) {
                    self.name()?;
                }
                if self.eat(T::As) && !self.eat(T::Underscore) {
                    self.name()?;
                }
                self.expect(T::Semi, "`;`")?;
                N::ExternCrate
            }
            T::Ident if self.at_word("macro") => {
                self.bump();
                self.name()?;
                if self.at(T::LParen) {
                    self.token_tree();
                }
                if !self.at(T::LBrace) {
                    return self.err("`{`");
                }
                self.macro_arms()?;
                N::MacroDef
            }
            _ => return self.qualified_item(m),
        };
        self.close(m, kind);
        Ok(true)
    }

    /// Can this be an item even though it starts with an identifier?
    fn contextual_item(&self) -> bool {
        let t = self.text(0);
        match t {
            "reuse" => self.path_start(1) || matches!(self.nth(1), T::Lt | T::Impl),
            "union" | "macro" => self.is_name(1) && self.nth(1) != T::Bang,
            "auto" => self.nth(1) == T::Trait,
            "default" | "safe" | "gen" | "final" => {
                matches!(
                    self.nth(1),
                    T::Fn
                        | T::Unsafe
                        | T::Async
                        | T::Const
                        | T::Extern
                        | T::Impl
                        | T::Type
                        | T::Static
                        | T::Pub
                        | T::Trait
                ) || (t == "default" && self.word(1, "gen"))
            }
            // A macro variable as visibility, such as `$vis fn`.
            _ => {
                self.nth(0) == T::MacroVar
                    && (matches!(
                        self.nth(1),
                        T::Fn
                            | T::Struct
                            | T::Enum
                            | T::Trait
                            | T::Impl
                            | T::Mod
                            | T::Use
                            | T::Type
                            | T::Static
                            | T::Unsafe
                            | T::Async
                            | T::Extern
                    ) || (self.nth(1) == T::Const && (self.is_name(2) || self.nth(2) == T::Fn)))
            }
        }
    }
    fn is_qualifier(&self, n: u32) -> bool {
        match self.nth(n) {
            T::Const | T::Async | T::Unsafe | T::Extern | T::Str | T::RawStr | T::MacroVar => true,
            T::Ident => matches!(self.text(n), "default" | "safe" | "gen" | "auto" | "final"),
            _ => false,
        }
    }
    /// Is this `fn` with only qualifiers before it?
    fn fn_ahead(&self) -> bool {
        let mut n = 0;
        while self.is_qualifier(n) {
            n += 1;
        }
        self.nth(n) == T::Fn
    }
    fn static_is_closure(&self) -> bool {
        matches!(self.nth(1), T::Pipe | T::Move | T::Async)
    }
    fn qualified_item(&mut self, m: M) -> R<bool> {
        let mut n = 0;
        while self.is_qualifier(n) {
            n += 1;
        }
        match self.nth(n) {
            T::Fn => {
                self.p += n + 1;
                self.fn_rest()?;
                self.close(m, N::Fn);
            }
            T::Trait => {
                self.p += n + 1;
                self.name()?;
                self.generics()?;
                if self.at(T::Colon) {
                    self.bump();
                    self.bounds()?;
                }
                if self.eat(T::Eq) {
                    self.bounds()?;
                    self.where_clause()?;
                    self.expect(T::Semi, "`;`")?;
                    self.close(m, N::TraitAlias);
                } else {
                    self.where_clause()?;
                    self.item_list()?;
                    self.close(m, N::Trait);
                }
            }
            T::Impl if n == 0 || self.nth(n - 1) != T::MacroVar || self.nth(0) == T::MacroVar => {
                self.p += n + 1;
                if self.at(T::Lt) && self.impl_generics() {
                    self.generics()?;
                }
                self.eat(T::Const);
                self.eat(T::Async);
                if self.nth(1) != T::LBrace {
                    self.eat(T::Bang);
                }
                self.ty()?;
                if self.eat(T::For) {
                    self.ty()?;
                }
                self.where_clause()?;
                self.item_list()?;
                self.close(m, N::Impl);
            }
            T::LBrace
                if n > 0
                    && matches!(
                        self.t.list[(self.p + n - 1) as usize].kind,
                        T::Extern | T::Str | T::RawStr
                    ) =>
            {
                self.p += n;
                self.item_list()?;
                self.close(m, N::ExternBlock);
            }
            T::Mod if n > 0 => {
                self.p += n + 1;
                self.name()?;
                let k = self.mod_body()?;
                self.close(m, k);
            }
            T::Type | T::Static if n > 0 => {
                let k = if self.nth(n) == T::Type {
                    N::TypeAlias
                } else {
                    N::Static
                };
                self.p += n;
                if k == N::TypeAlias {
                    self.type_alias()?;
                } else {
                    self.bump();
                    self.eat(T::Mut);
                    self.const_rest()?;
                }
                self.close(m, k);
            }
            T::Ident | T::Underscore if n > 0 && self.nth(n - 1) == T::Const => {
                self.p += n;
                self.const_rest()?;
                self.close(m, N::Const);
            }
            T::Struct | T::Enum | T::Use if n > 0 && self.nth(0) == T::MacroVar => {
                self.p += n;
                return self.item_inner(m);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn mod_body(&mut self) -> R<N> {
        if !self.eat(T::Semi) {
            self.item_list()?;
        }
        Ok(N::Mod)
    }
    fn impl_generics(&self) -> bool {
        // `impl<T> ..`, not `impl <T as X>::Y {}`
        match self.nth(1) {
            T::Gt | T::Hash | T::Const | T::Lifetime => true,
            T::Ident | T::RawIdent | T::MacroVar => {
                matches!(self.nth(2), T::Gt | T::Comma | T::Eq)
                    || (self.nth(2) == T::Colon && !self.seq_from(2, &[T::Colon, T::Colon]))
            }
            _ => false,
        }
    }
    fn item_list(&mut self) -> R {
        if !self.at(T::LBrace) {
            return self.err("`{`");
        }
        let m = self.open();
        self.bump();
        self.inner_attrs()?;
        while !self.at(T::RBrace) {
            self.item_or_macro()?;
        }
        self.bump();
        self.close(m, N::ItemList);
        Ok(())
    }
    fn type_alias(&mut self) -> R {
        self.bump();
        self.name()?;
        self.generics()?;
        if self.eat(T::Colon) {
            self.bounds()?;
        }
        self.where_clause()?;
        if self.eat(T::Eq) {
            self.ty()?;
        }
        self.where_clause()?;
        self.expect(T::Semi, "`;`")
    }
    fn const_rest(&mut self) -> R {
        if !self.eat(T::Underscore) {
            self.name()?;
        }
        self.generics()?;
        if self.eat(T::Colon) {
            self.ty()?;
        }
        self.where_clause()?;
        if self.eat(T::Eq) {
            self.expr(EXPR)?;
        }
        self.where_clause()?;
        self.expect(T::Semi, "`;`")
    }
    fn struct_rest(&mut self) -> R {
        self.name()?;
        self.generics()?;
        self.where_clause()?;
        match self.cur() {
            T::LBrace => self.fields(),
            T::LParen => {
                self.tuple_fields()?;
                self.where_clause()?;
                self.expect(T::Semi, "`;`")
            }
            _ => self.expect(T::Semi, "`{`, `(` or `;`"),
        }
    }
    fn fields(&mut self) -> R {
        let m = self.open();
        self.list(T::RBrace, |p| {
            let m = p.open();
            p.attrs()?;
            p.vis();
            p.eat(T::Unsafe);
            if p.at(T::Underscore) {
                p.bump();
            } else {
                p.name()?;
            }
            p.expect(T::Colon, "`:`")?;
            p.ty()?;
            if p.eat(T::Eq) {
                p.expr(EXPR)?;
            }
            p.close(m, N::Field);
            Ok(())
        })?;
        self.close(m, N::Fields);
        Ok(())
    }
    fn tuple_fields(&mut self) -> R {
        let m = self.open();
        self.list(T::RParen, |p| {
            let m = p.open();
            p.attrs()?;
            p.vis();
            p.ty()?;
            if p.eat(T::Eq) {
                p.expr(EXPR)?;
            }
            p.close(m, N::TupleField);
            Ok(())
        })?;
        self.close(m, N::TupleFields);
        Ok(())
    }
    fn variant(&mut self) -> R {
        let m = self.open();
        self.attrs()?;
        self.vis();
        if self.at_macro_call() {
            self.macro_call()?;
        } else {
            if !self.eat(T::Underscore) {
                self.name()?;
            }
            match self.cur() {
                T::LBrace => self.fields()?,
                T::LParen => self.tuple_fields()?,
                _ => {}
            }
            if self.eat(T::Eq) {
                self.expr(EXPR)?;
            }
        }
        self.close(m, N::Variant);
        Ok(())
    }
    fn use_tree(&mut self) -> R {
        let m = self.open();
        if self.at_seq(&[T::Colon, T::Colon]) {
            self.p += 2;
        }
        loop {
            match self.cur() {
                T::Star => {
                    self.bump();
                    break;
                }
                T::LBrace => {
                    let g = self.open();
                    self.nested(|p| p.list(T::RBrace, Self::use_tree))?;
                    self.close(g, N::UseGroup);
                    break;
                }
                T::SelfLower | T::Super | T::Crate => self.bump(),
                _ => self.name()?,
            }
            if self.at_seq(&[T::Colon, T::Colon]) {
                self.p += 2;
                continue;
            }
            if self.eat(T::As) && !self.eat(T::Underscore) {
                self.name()?;
            }
            break;
        }
        self.close(m, N::UseTree);
        Ok(())
    }
    fn fn_rest(&mut self) -> R {
        self.name()?;
        self.generics()?;
        if !self.at(T::LParen) {
            return self.err("`(`");
        }
        let m = self.open();
        self.list(T::RParen, |p| p.param(false))?;
        self.close(m, N::Params);
        self.ret()?;
        self.where_clause()?;
        if !self.eat(T::Semi) {
            if !self.at(T::LBrace) {
                return self.err("`{` or `;`");
            }
            self.block()?;
        }
        Ok(())
    }
    fn ret(&mut self) -> R {
        if self.at_seq(&[T::Minus, T::Gt]) {
            let m = self.open();
            self.p += 2;
            self.ty()?;
            self.close(m, N::Ret);
        }
        Ok(())
    }
    /// `anon`: parameters may lack a name (function pointers).
    fn param(&mut self, anon: bool) -> R {
        let m = self.open();
        self.attrs()?;
        // self
        let mut n = 0;
        if self.nth(n) == T::Amp {
            n += 1;
            if self.nth(n) == T::Lifetime {
                n += 1;
            }
            if self.word(n, "pin") && matches!(self.nth(n + 1), T::Mut | T::Const) {
                n += 2;
            }
        }
        if matches!(self.nth(n), T::Mut | T::Const) {
            n += 1;
        }
        if self.nth(n) == T::SelfLower && !self.seq_from(n + 1, &[T::Colon, T::Colon]) {
            self.p += n + 1;
            if self.eat(T::Colon) {
                self.ty()?;
            }
            self.close(m, N::SelfParam);
            return Ok(());
        }
        if self.at_seq(&[T::Dot, T::Dot, T::Dot]) {
            self.p += 3;
            self.close(m, N::Param);
            return Ok(());
        }
        // `pat: ty`, or just a type (2015 traits and function pointers).
        if self.at(T::Const) && self.nth(2) == T::Colon {
            self.bump();
        }
        let (p0, e0, d0) = (self.p, self.ev.len(), self.depth);
        if self.pat_single().is_ok() && self.at(T::Colon) && !self.at_seq(&[T::Colon, T::Colon]) {
            self.bump();
            if self.at_seq(&[T::Dot, T::Dot, T::Dot]) {
                self.p += 3;
            } else {
                self.ty()?;
            }
        } else {
            let failed_at = self.p;
            self.p = p0;
            self.ev.truncate(e0);
            self.depth = d0;
            let r = self.ty();
            if r.is_err() && !anon && failed_at > self.p {
                self.p = failed_at;
                return self.err("`:`");
            }
            r?;
        }
        self.close(m, N::Param);
        Ok(())
    }

    // ---- Generics ----
    fn generics(&mut self) -> R {
        if !self.at(T::Lt) {
            return Ok(());
        }
        let m = self.open();
        self.generic_params()?;
        self.close(m, N::GenericParams);
        Ok(())
    }
    fn generic_params(&mut self) -> R {
        self.bump();
        while !self.at(T::Gt) {
            let m = self.open();
            self.attrs()?;
            if self.eat(T::Lifetime) {
                if self.eat(T::Colon) {
                    self.bounds()?;
                }
            } else if self.eat(T::Const) {
                self.name()?;
                self.expect(T::Colon, "`:`")?;
                self.ty()?;
                if self.eat(T::Eq) {
                    self.const_arg()?;
                }
            } else {
                self.name()?;
                if self.eat(T::Colon) {
                    self.bounds()?;
                }
                if self.eat(T::Eq) {
                    self.ty()?;
                }
            }
            self.close(m, N::GenericParam);
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect(T::Gt, "`>`")
    }
    fn for_binder(&mut self) -> R {
        if self.at(T::For) && self.nth(1) == T::Lt {
            let m = self.open();
            self.bump();
            self.generics()?;
            self.close(m, N::ForBinder);
        }
        Ok(())
    }
    fn where_clause(&mut self) -> R {
        if !self.at(T::Where) {
            return Ok(());
        }
        let m = self.open();
        self.bump();
        while !matches!(self.cur(), T::LBrace | T::Semi | T::Eq | T::Eof) {
            let w = self.open();
            self.attrs()?;
            self.for_binder()?;
            if !self.eat(T::Lifetime) {
                self.ty()?;
            }
            if self.eat(T::Colon) {
                self.bounds()?;
            } else if self.eat(T::Eq) {
                self.eat(T::Eq);
                self.ty()?;
            } else {
                return self.err("`:`");
            }
            self.close(w, N::WherePred);
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.close(m, N::Where);
        Ok(())
    }
    fn at_bound(&self) -> bool {
        matches!(
            self.cur(),
            T::Lifetime
                | T::Question
                | T::Tilde
                | T::Bang
                | T::LParen
                | T::LBrack
                | T::For
                | T::Const
                | T::Async
                | T::Use
                | T::Lt
        ) || self.at_path_start()
    }
    fn bounds(&mut self) -> R {
        let m = self.open();
        while self.at_bound() {
            self.bound()?;
            if !self.eat(T::Plus) {
                break;
            }
        }
        self.close(m, N::Bounds);
        Ok(())
    }
    fn bound(&mut self) -> R {
        let m = self.open();
        if self.eat(T::Lifetime) {
        } else if self.at(T::Use) {
            self.bump();
            if !self.at(T::Lt) {
                return self.err("`<`");
            }
            self.list(T::Gt, |p| {
                if !matches!(p.cur(), T::Lifetime | T::SelfUpper) && !p.is_name(0) {
                    return p.err("identifier");
                }
                p.leaf(N::Name);
                Ok(())
            })?;
        } else if self.at(T::LParen) {
            self.bump();
            self.nested(Self::bound)?;
            self.expect(T::RParen, "`)`")?;
        } else {
            self.for_binder()?;
            if self.at(T::LBrack) {
                self.bump();
                self.expect(T::Const, "`const`")?;
                self.expect(T::RBrack, "`]`")?;
            } else if self.eat(T::Tilde) {
                self.expect(T::Const, "`const`")?;
            } else {
                self.eat(T::Const);
            }
            self.eat(T::Async);
            if !self.eat(T::Question) {
                self.eat(T::Bang);
            }
            self.for_binder()?;
            self.type_path()?;
        }
        self.close(m, N::Bound);
        Ok(())
    }

    // ---- Paths ----
    fn at_path_start(&self) -> bool {
        self.path_start(0)
    }
    fn path_start(&self, n: u32) -> bool {
        matches!(
            self.nth(n),
            T::Ident | T::RawIdent | T::MacroVar | T::SelfLower | T::SelfUpper | T::Super | T::Crate
        ) || self.seq_from(n, &[T::Colon, T::Colon])
    }
    fn segment_name(&mut self) -> R {
        if matches!(
            self.cur(),
            T::SelfLower | T::SelfUpper | T::Super | T::Crate
        ) {
            self.bump();
            Ok(())
        } else {
            self.name()
        }
    }
    /// `<T as Trait>`
    fn qself(&mut self) -> R {
        let m = self.open();
        self.bump();
        self.ty()?;
        if self.eat(T::As) {
            self.type_path()?;
        }
        self.expect(T::Gt, "`>`")?;
        self.close(m, N::QSelf);
        if !self.at_seq(&[T::Colon, T::Colon]) {
            return self.err("`::`");
        }
        Ok(())
    }
    fn type_path(&mut self) -> R {
        let m = self.open();
        if self.at(T::Lt) {
            self.nested(Self::qself)?;
        }
        if self.at_seq(&[T::Colon, T::Colon]) {
            self.p += 2;
        }
        loop {
            let s = self.open();
            self.segment_name()?;
            let turbofish =
                self.at_seq(&[T::Colon, T::Colon]) && matches!(self.nth(2), T::Lt | T::LParen);
            if turbofish {
                self.p += 2;
            }
            if self.at(T::Lt) && !self.at_seq(&[T::Lt, T::Eq]) {
                self.generic_args()?;
            } else if self.at(T::LParen) {
                self.paren_args()?;
            }
            self.close(s, N::Segment);
            if self.at_seq(&[T::Colon, T::Colon]) {
                self.p += 2;
            } else {
                break;
            }
        }
        self.close(m, N::Path);
        Ok(())
    }
    fn paren_args(&mut self) -> R {
        let a = self.open();
        if self.nth(1) == T::Dot && self.nth(2) == T::Dot {
            // `method(..): Bound`
            self.p += 3;
            self.expect(T::RParen, "`)`")?;
        } else {
            self.nested(|p| p.list(T::RParen, Self::paren_arg))?;
            self.ret()?;
        }
        self.close(a, N::ParenArgs);
        Ok(())
    }
    fn paren_arg(&mut self) -> R {
        // `Fn(name: T)` (unstable)
        if (self.is_name(0) || self.at(T::Underscore))
            && self.nth(1) == T::Colon
            && !self.seq_from(1, &[T::Colon, T::Colon])
        {
            return self.param(true);
        }
        self.ty()
    }
    fn expr_path(&mut self) -> R {
        let m = self.open();
        if self.at(T::Lt) {
            self.nested(Self::qself)?;
        }
        if self.at_seq(&[T::Colon, T::Colon]) {
            self.p += 2;
        }
        loop {
            let s = self.open();
            self.segment_name()?;
            if self.at_seq(&[T::Colon, T::Colon]) && self.nth(2) == T::Lt {
                self.p += 2;
                self.generic_args()?;
            } else if self.at_seq(&[T::Colon, T::Colon]) && self.nth(2) == T::LParen {
                self.p += 2;
                self.paren_args()?;
            }
            self.close(s, N::Segment);
            if self.at_seq(&[T::Colon, T::Colon]) {
                self.p += 2;
            } else {
                break;
            }
        }
        self.close(m, N::Path);
        Ok(())
    }
    fn generic_args(&mut self) -> R {
        let m = self.open();
        self.nested(|p| p.list(T::Gt, Self::generic_arg))?;
        self.close(m, N::GenericArgs);
        Ok(())
    }
    fn const_arg(&mut self) -> R {
        match self.cur() {
            T::Const if self.nth(1) == T::LBrace => {
                let m = self.open();
                self.bump();
                self.block()?;
                self.close(m, N::BlockExpr);
                Ok(())
            }
            T::LBrace => {
                let m = self.open();
                self.block()?;
                self.close(m, N::BlockExpr);
                Ok(())
            }
            T::Minus => {
                let m = self.open();
                self.bump();
                self.leaf(N::Lit);
                self.close(m, N::Unary);
                Ok(())
            }
            k if is_lit(k) => {
                self.leaf(N::Lit);
                Ok(())
            }
            _ => self.ty(),
        }
    }
    fn generic_arg(&mut self) -> R {
        if self.at(T::Lifetime) && self.nth(1) != T::Plus {
            self.leaf(N::Name);
            return Ok(());
        }
        // `Item = T`, `Item: Bound`, `Item<T> = U`
        if self.is_name(0) && self.assoc_ahead() {
            let m = self.open();
            self.bump();
            if self.at_seq(&[T::Colon, T::Colon, T::Lt])
                || self.at_seq(&[T::Colon, T::Colon, T::LParen])
            {
                self.p += 2;
            }
            if self.at(T::Lt) {
                self.generic_args()?;
            } else if self.at(T::LParen) {
                self.paren_args()?;
            }
            if self.eat(T::Colon) {
                self.bounds()?;
            } else {
                self.expect(T::Eq, "`=`")?;
                self.const_arg()?;
            }
            self.close(m, N::AssocArg);
            return Ok(());
        }
        self.const_arg()
    }
    fn assoc_ahead(&self) -> bool {
        let mut n = if self.seq_from(1, &[T::Colon, T::Colon]) {
            3
        } else {
            1
        };
        match self.nth(n) {
            T::Lt => {
                let mut depth = 0i32;
                loop {
                    match self.nth(n) {
                        T::Lt => depth += 1,
                        T::Gt if n > 0 && self.nth(n - 1) == T::Minus && self.joint(n - 1) => {}
                        T::Gt => depth -= 1,
                        T::LParen | T::LBrace | T::LBrack => {
                            n = self.t.list[(self.p + n) as usize].pair - self.p
                        }
                        T::Eof | T::Semi => return false,
                        _ => {}
                    }
                    n += 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            T::LParen => n = self.t.list[(self.p + n) as usize].pair + 1 - self.p,
            _ => {}
        }
        match self.nth(n) {
            T::Eq => !self.seq_from(n, &[T::Eq, T::Eq]),
            T::Colon => !self.seq_from(n, &[T::Colon, T::Colon]),
            _ => false,
        }
    }

    // ---- Types ----
    fn ty(&mut self) -> R {
        self.nested(|p| p.ty_inner(true))
    }
    fn ty_no_plus(&mut self) -> R {
        self.nested(|p| p.ty_inner(false))
    }
    fn ty_inner(&mut self, plus: bool) -> R {
        let m = self.open();
        let kind = match self.cur() {
            T::Bang => {
                self.bump();
                N::NeverType
            }
            T::Underscore => {
                self.bump();
                N::InferType
            }
            T::Amp => {
                self.bump();
                // `&&T` is a nested reference
                if self.at(T::Amp) {
                    self.ty_no_plus()?;
                } else {
                    self.eat(T::Lifetime);
                    if self.at_word("pin") && matches!(self.nth(1), T::Mut | T::Const) {
                        self.p += 2;
                    } else {
                        self.eat(T::Mut);
                    }
                    self.ty_no_plus()?;
                }
                N::RefType
            }
            T::Star => {
                self.bump();
                if !self.eat(T::Mut) && !self.eat(T::Const) {
                    return self.err("`mut` or `const`");
                }
                self.ty_no_plus()?;
                N::PtrType
            }
            T::LBrack => {
                self.bump();
                self.ty()?;
                if self.eat(T::Semi) {
                    self.expr(EXPR)?;
                    self.expect(T::RBrack, "`]`")?;
                    N::ArrayType
                } else {
                    self.expect(T::RBrack, "`]`")?;
                    N::SliceType
                }
            }
            T::LParen => {
                self.bump();
                let mut n = 0;
                let mut comma = false;
                while !self.at(T::RParen) {
                    self.ty()?;
                    n += 1;
                    comma = self.eat(T::Comma);
                    if !comma {
                        break;
                    }
                }
                self.expect(T::RParen, "`)`")?;
                if n == 1 && !comma {
                    let d = self.close(m, N::ParenType);
                    if plus && self.at(T::Plus) {
                        return self.bare_bounds(d);
                    }
                    return Ok(());
                }
                N::TupleType
            }
            T::Impl | T::Dyn => {
                let k = if self.at(T::Impl) {
                    N::ImplType
                } else {
                    N::DynType
                };
                self.bump();
                self.eat(T::Star);
                if plus {
                    self.bounds()?;
                } else {
                    let b = self.open();
                    if self.at_bound() {
                        self.bound()?;
                    }
                    self.close(b, N::Bounds);
                }
                k
            }
            T::For => {
                self.for_binder()?;
                if matches!(self.cur(), T::Fn | T::Unsafe | T::Extern) {
                    self.fn_ptr()?;
                    N::FnPtrType
                } else {
                    let b = self.open();
                    self.type_path()?;
                    self.close(b, N::PathType);
                    let d = self.close(m, N::BareBounds);
                    if plus && self.at(T::Plus) {
                        return self.bare_bounds(d);
                    }
                    return Ok(());
                }
            }
            T::Fn | T::Extern => {
                self.fn_ptr()?;
                N::FnPtrType
            }
            T::Unsafe if self.nth(1) == T::Lt => {
                self.bump();
                self.generics()?;
                self.ty()?;
                N::ForBinder
            }
            T::Unsafe => {
                self.fn_ptr()?;
                N::FnPtrType
            }
            T::Lifetime | T::Question => {
                self.bounds()?;
                N::BareBounds
            }
            _ if self.at(T::Lt) || self.at_path_start() => {
                if self.at_builtin() {
                    self.builtin();
                    self.close(m, N::PathType);
                    return Ok(());
                }
                if self.at_macro_call() {
                    self.macro_call()?;
                    // The MacroCall itself is the type
                    self.close(m, N::PathType);
                    return Ok(());
                }
                self.type_path()?;
                let d = self.close(m, N::PathType);
                if plus && self.at(T::Plus) {
                    return self.bare_bounds(d);
                }
                return Ok(());
            }
            _ => return self.err("type"),
        };
        self.close(m, kind);
        Ok(())
    }
    /// `Trait + Send` of 2015
    fn bare_bounds(&mut self, first: Done) -> R {
        let m = self.precede(first);
        while self.eat(T::Plus) {
            if !self.at_bound() {
                break;
            }
            self.bound()?;
        }
        self.close(m, N::BareBounds);
        Ok(())
    }
    fn fn_ptr(&mut self) -> R {
        self.eat(T::Unsafe);
        if self.eat(T::Extern) && matches!(self.cur(), T::Str | T::RawStr) {
            self.bump();
        }
        self.expect(T::Fn, "`fn`")?;
        if !self.at(T::LParen) {
            return self.err("`(`");
        }
        let m = self.open();
        self.list(T::RParen, |p| p.param(true))?;
        self.close(m, N::Params);
        if self.at_seq(&[T::Minus, T::Gt]) {
            let m = self.open();
            self.p += 2;
            self.ty_no_plus()?;
            self.close(m, N::Ret);
        }
        Ok(())
    }

    // ---- Patterns ----
    fn pat(&mut self) -> R {
        let m = self.open();
        let lead = self.at(T::Pipe);
        if lead {
            self.bump();
        }
        self.pat_single()?;
        if !lead && !self.at_or_pat() {
            return Ok(());
        }
        while self.at_or_pat() {
            self.bump();
            self.pat_single()?;
        }
        self.close(m, N::OrPat);
        Ok(())
    }
    fn at_or_pat(&self) -> bool {
        self.at(T::Pipe) && !self.at_seq(&[T::Pipe, T::Pipe]) && !self.at_seq(&[T::Pipe, T::Eq])
    }
    fn pat_single(&mut self) -> R {
        self.nested(Self::pat_inner)
    }
    fn at_range(&self) -> bool {
        self.at_seq(&[T::Dot, T::Dot])
    }
    fn eat_range(&mut self) {
        self.p += 2;
        if self.joint_back() && (self.at(T::Eq) || self.at(T::Dot)) {
            self.bump();
        }
    }
    fn joint_back(&self) -> bool {
        self.t.list[self.p as usize - 1].flags & JOINT != 0
    }
    fn at_pat_bound(&self) -> bool {
        matches!(self.cur(), T::Minus | T::Lt | T::Const)
            || is_lit(self.cur())
            || self.at_path_start()
    }
    fn pat_bound(&mut self) -> R {
        let m = self.open();
        match self.cur() {
            T::Minus => {
                self.bump();
                self.leaf(N::Lit);
                self.close(m, N::Unary);
            }
            T::Const => {
                self.bump();
                self.block()?;
                self.close(m, N::BlockExpr);
            }
            k if is_lit(k) => {
                self.bump();
                self.close(m, N::Lit);
            }
            _ => {
                self.expr_path()?;
                self.close(m, N::PathExpr);
            }
        }
        Ok(())
    }
    fn range_pat(&mut self, m: M) -> R {
        self.eat_range();
        if self.at_pat_bound() {
            self.pat_bound()?;
        }
        self.close(m, N::RangePat);
        Ok(())
    }
    fn pat_inner(&mut self) -> R {
        let m = self.open();
        let kind = match self.cur() {
            T::Underscore | T::Bang => {
                self.bump();
                N::WildPat
            }
            T::Dot if self.at_range() => {
                self.eat_range();
                if self.at_pat_bound() {
                    self.pat_bound()?;
                    N::RangePat
                } else {
                    N::RestPat
                }
            }
            T::Amp => {
                self.bump();
                if self.at_word("pin") && matches!(self.nth(1), T::Mut | T::Const) {
                    self.p += 2;
                } else if self.at(T::Mut) && !(self.is_name(1) && self.nth(2) == T::At) {
                    self.bump();
                }
                self.pat_single()?;
                N::RefPat
            }
            T::LParen => {
                let (n, comma) = self.pat_list(T::RParen)?;
                if n == 1 && !comma {
                    N::ParenPat
                } else {
                    N::TuplePat
                }
            }
            T::LBrack => {
                self.pat_list(T::RBrack)?;
                N::SlicePat
            }
            T::Const if self.nth(1) == T::LBrace => {
                self.pat_bound()?;
                if self.at_range() {
                    return self.range_pat(m);
                }
                N::ConstPat
            }
            T::Minus => {
                self.pat_bound()?;
                if self.at_range() {
                    return self.range_pat(m);
                }
                N::LitPat
            }
            k if is_lit(k) => {
                self.pat_bound()?;
                if self.at_range() {
                    return self.range_pat(m);
                }
                N::LitPat
            }
            T::Ident
                if self.at_word("box")
                    && !matches!(
                        self.nth(1),
                        T::Colon
                            | T::LParen
                            | T::LBrace
                            | T::Comma
                            | T::RParen
                            | T::At
                            | T::Pipe
                            | T::Eq
                            | T::RBrace
                            | T::RBrack
                            | T::In
                            | T::If
                            | T::Dot
                            | T::Bang
                            | T::Semi
                            | T::Eof
                    ) =>
            {
                self.bump();
                self.pat_single()?;
                N::BoxPat
            }
            T::Ref | T::Mut => {
                self.eat(T::Mut);
                self.eat(T::Ref);
                if self.at_word("pin") && matches!(self.nth(1), T::Mut | T::Const) {
                    self.p += 2;
                }
                self.eat(T::Mut);
                if !self.eat(T::SelfLower) {
                    self.name()?;
                }
                if self.eat(T::At) {
                    self.pat_single()?;
                }
                N::IdentPat
            }
            _ if self.at(T::Lt) || self.at_path_start() => {
                if self.at_macro_call() {
                    self.macro_call()?;
                    if self.at_range() {
                        return self.range_pat(m);
                    }
                    self.close(m, N::PathPat);
                    return Ok(());
                }
                if self.is_name(0) && self.nth(1) == T::At {
                    self.p += 2;
                    self.pat_single()?;
                    self.close(m, N::IdentPat);
                    return Ok(());
                }
                let single = !self.at(T::Lt)
                    && !self.seq_from(1, &[T::Colon, T::Colon])
                    && !self.at_seq(&[T::Colon, T::Colon]);
                let e = self.open();
                self.expr_path()?;
                match self.cur() {
                    T::LParen => {
                        self.pat_list(T::RParen)?;
                        N::TupleStructPat
                    }
                    T::LBrace => {
                        self.list(T::RBrace, Self::pat_field)?;
                        N::StructPat
                    }
                    T::Dot if self.at_range() => {
                        self.close(e, N::PathExpr);
                        return self.range_pat(m);
                    }
                    _ if single => N::IdentPat,
                    _ => N::PathPat,
                }
            }
            _ => return self.err("pattern"),
        };
        self.close(m, kind);
        Ok(())
    }
    fn pat_list(&mut self, close: T) -> R<(u32, bool)> {
        self.bump();
        let (mut n, mut comma) = (0, false);
        while !self.at(close) {
            self.attrs()?;
            self.pat()?;
            if self.at(T::If) {
                let g = self.open();
                self.bump();
                self.expr(EXPR)?;
                self.close(g, N::Guard);
            }
            // `(..)` is a tuple with one element
            comma = self.eat(T::Comma);
            n += 1;
            if n == 1 && !comma && self.t.list[self.p as usize - 1].kind == T::Dot {
                comma = true;
                break;
            }
            if !comma {
                break;
            }
        }
        self.expect(close, "`,` or closing delimiter")?;
        Ok((n, comma))
    }
    fn pat_field(&mut self) -> R {
        let m = self.open();
        self.attrs()?;
        if self.at_range() {
            self.p += 2;
            self.close(m, N::RestPat);
            return Ok(());
        }
        if (self.is_name(0) || self.at(T::Int)) && self.nth(1) == T::Colon {
            self.p += 2;
            self.pat()?;
        } else if self.at_macro_call() {
            self.macro_call()?;
        } else {
            self.eat_word("box");
            self.eat(T::Mut);
            self.eat(T::Ref);
            self.eat(T::Mut);
            self.name()?;
            if self.eat(T::At) {
                self.pat_single()?;
            }
        }
        self.close(m, N::PatField);
        Ok(())
    }

    // ---- Blocks and statements ----
    fn block(&mut self) -> R {
        if !self.at(T::LBrace) {
            return self.err("`{`");
        }
        self.nested(|p| {
            let m = p.open();
            p.bump();
            p.inner_attrs()?;
            while !p.at(T::RBrace) {
                p.stmt()?;
            }
            p.bump();
            p.close(m, N::Block);
            Ok(())
        })
    }
    /// One statement. The final expression is an `ExprStmt` too, without a semicolon.
    fn stmt(&mut self) -> R {
        if self.at(T::Semi) {
            self.leaf(N::Empty);
            return Ok(());
        }
        let m = self.open();
        self.attrs()?;
        if self.at(T::Let) || (self.at(T::Super) && self.nth(1) == T::Let) {
            self.eat(T::Super);
            self.bump();
            self.pat()?;
            if self.eat(T::Colon) {
                self.ty()?;
            }
            if self.eat(T::Eq) {
                self.expr(EXPR)?;
                if self.at(T::Else) {
                    let e = self.open();
                    self.bump();
                    self.block()?;
                    self.close(e, N::LetElse);
                }
            }
            self.end_stmt()?;
            self.close(m, N::Let);
            return Ok(());
        }
        if self.item(m)? {
            return Ok(());
        }
        let block_like = self.expr_stmt()?;
        if !self.eat(T::Semi) && !block_like && !matches!(self.cur(), T::RBrace | T::Eof) {
            return self.err("`;` or `}`");
        }
        self.close(m, N::ExprStmt);
        Ok(())
    }
    fn end_stmt(&mut self) -> R {
        if self.eat(T::Semi) || self.at(T::Eof) {
            Ok(())
        } else {
            self.err("`;`")
        }
    }
    /// Can the next statement follow without a semicolon?
    fn expr_stmt(&mut self) -> R<bool> {
        let lo = self.p;
        self.expr(STMT)?;
        let last = self.t.list[self.p as usize - 1].kind;
        if last != T::RBrace {
            // `foo![..]` and `foo!(..)` need a `;`, but may come last in a macro.
            return Ok(false);
        }
        Ok(self.block_like_from(lo))
    }
    /// Is everything since `lo` one expression that needs no `;`?
    fn block_like_from(&self, lo: u32) -> bool {
        // Look at the event of the expression that was closed last.
        let e = &self.ev[self.ev.len() - 1];
        match e.kind {
            N::BlockExpr | N::If | N::Match | N::While | N::Loop | N::For => {}
            N::MacroCall => {}
            _ => return false,
        }
        // It must start where the statement starts, unlike in `x = if .. {}`.
        let mut depth = 0i32;
        for ev in self.ev.iter().rev() {
            if ev.kind == N::Tombstone {
                continue;
            }
            depth += if ev.link == CLOSE { 1 } else { -1 };
            if depth == 0 {
                return ev.tok == lo;
            }
        }
        false
    }

    // ---- Expressions ----
    fn expr(&mut self, c: Ctx) -> R {
        self.nested(|p| p.expr_bp(0, c)).map(|_| ())
    }
    /// The next binary operator: (kind, number of tokens, left power, right power)
    fn peek_op(&self) -> Option<(Op, u32, u8, u8)> {
        use T::*;
        let j = self.nth(0) != Eof && self.joint(0);
        let n1 = if j { self.nth(1) } else { Eof };
        let j2 = n1 != Eof && self.joint(1);
        let n2 = if j2 { self.nth(2) } else { Eof };
        let bin = |n, l| Some((Op::Bin, n, l, l + 1));
        let asg = |n| Some((Op::Assign, n, 2, 1));
        match (self.nth(0), n1) {
            (Eq, Eq) => bin(2, 9),
            (Eq, Gt) => None,
            (Eq, _) => asg(1),
            (Bang, Eq) => bin(2, 9),
            (Lt, Lt) if n2 == Eq => asg(3),
            (Lt, Lt) => bin(2, 17),
            (Lt, Minus) => bin(1, 9),
            (Lt, Eq) => bin(2, 9),
            (Lt, _) => bin(1, 9),
            (Gt, Gt) if n2 == Eq => asg(3),
            (Gt, Gt) => bin(2, 17),
            (Gt, Eq) => bin(2, 9),
            (Gt, _) => bin(1, 9),
            (Dot, Dot) if matches!(n2, Eq | Dot) => Some((Op::Range, 3, 3, 4)),
            (Dot, Dot) => Some((Op::Range, 2, 3, 4)),
            (Pipe, Pipe) => bin(2, 5),
            (Amp, Amp) => bin(2, 7),
            (Plus | Minus | Star | Slash | Percent | Caret | Amp | Pipe, Eq)
                if n2 != Eq || self.nth(0) != Eof =>
            {
                asg(2)
            }
            (Pipe, _) => bin(1, 11),
            (Caret, _) => bin(1, 13),
            (Amp, _) => bin(1, 15),
            (Plus | Minus, _) => bin(1, 19),
            (Star | Slash | Percent, _) => bin(1, 21),
            (As, _) => Some((Op::Cast, 1, 23, 24)),
            _ => None,
        }
    }
    fn expr_bp(&mut self, min: u8, c: Ctx) -> R<Done> {
        let inner = Ctx { stmt: false, ..c };
        let mut lhs;
        if self.at_range() {
            // `..`, `..x`, `..=x`
            let m = self.open();
            self.eat_range();
            if self.at_expr_start(inner) {
                self.nested(|p| p.expr_bp(4, inner))?;
            }
            lhs = self.close(m, N::Range);
        } else {
            let (d, block_like) = self.unary(c)?;
            lhs = d;
            if c.stmt && block_like {
                return Ok(lhs);
            }
        }
        while let Some((op, len, l, r)) = self.peek_op() {
            if l < min {
                break;
            }
            let m = self.precede(lhs);
            self.p += len;
            let kind = match op {
                Op::Cast => {
                    self.ty_no_plus()?;
                    N::Cast
                }
                Op::Range => {
                    if self.at_expr_start(inner) {
                        self.nested(|p| p.expr_bp(r, inner))?;
                    }
                    N::Range
                }
                Op::Bin => {
                    self.nested(|p| p.expr_bp(r, inner))?;
                    N::Binary
                }
                Op::Assign => {
                    self.nested(|p| p.expr_bp(r, inner))?;
                    N::Assign
                }
            };
            lhs = self.close(m, kind);
        }
        Ok(lhs)
    }
    fn at_expr_start(&self, c: Ctx) -> bool {
        use T::*;
        match self.cur() {
            LBrace => c.lit,
            LParen | LBrack | Minus | Star | Bang | Amp | Pipe | Lt | Lifetime | Underscore
            | Hash => true,
            Use => matches!(self.nth(1), Pipe | Async | Move),
            If | Match | Loop | While | For | Unsafe | Async | Const | Move | Return | Break
            | Continue | Static | Let => true,
            Dot => self.at_range(),
            k => is_lit(k) || self.at_path_start(),
        }
    }
    /// An expression with prefix operators. The second value tells whether it is block-like, so
    /// that no operator follows.
    fn unary(&mut self, c: Ctx) -> R<(Done, bool)> {
        let inner = Ctx { stmt: false, ..c };
        if self.at_range() {
            return Ok((self.expr_bp(4, inner)?, false));
        }
        let m = self.open();
        match self.cur() {
            T::Minus | T::Star | T::Bang => {
                self.bump();
                self.nested(|p| p.unary(inner))?;
                Ok((self.close(m, N::Unary), false))
            }
            T::Amp => {
                self.bump();
                if self.at_word("raw")
                    && (self.nth(1) == T::Mut
                        || (self.nth(1) == T::Const && self.nth(2) != T::LBrace))
                {
                    self.p += 2;
                } else if self.at_word("pin") && matches!(self.nth(1), T::Mut | T::Const) {
                    self.p += 2;
                } else {
                    self.eat(T::Mut);
                }
                self.nested(|p| p.unary(inner))?;
                Ok((self.close(m, N::RefExpr), false))
            }
            T::Hash if self.nth(1) == T::LBrack => {
                self.attrs()?;
                // Attributes go outside of the node of the expression
                let (_, b) = self.nested(|p| p.unary(c))?;
                Ok((self.close(m, N::ExprStmt), b))
            }
            _ => self.postfix(c),
        }
    }
    fn postfix(&mut self, c: Ctx) -> R<(Done, bool)> {
        let (mut d, block_like) = self.atom(c)?;
        if c.stmt && block_like {
            // Only `.` and `?` can follow a block at the start of a statement.
            if !(self.at(T::Dot) && !self.at_range()) && !self.at(T::Question) {
                return Ok((d, true));
            }
        }
        loop {
            match self.cur() {
                T::Question => {
                    let m = self.precede(d);
                    self.bump();
                    d = self.close(m, N::Try);
                }
                T::LParen => {
                    let m = self.precede(d);
                    self.args()?;
                    d = self.close(m, N::Call);
                }
                T::LBrack => {
                    let m = self.precede(d);
                    self.bump();
                    self.expr(EXPR)?;
                    self.expect(T::RBrack, "`]`")?;
                    d = self.close(m, N::Index);
                }
                T::Dot if !self.at_range() => {
                    let m = self.precede(d);
                    self.bump();
                    let kind = match self.cur() {
                        T::Await => {
                            self.bump();
                            N::Await
                        }
                        T::Int | T::Float => {
                            self.bump();
                            N::FieldExpr
                        }
                        // Postfix syntax such as `x.match {}`
                        T::Use => {
                            self.bump();
                            N::Await
                        }
                        T::Match => {
                            self.bump();
                            self.arms()?;
                            N::Match
                        }
                        _ => {
                            if !(self.eat(T::SelfLower) || self.eat(T::SelfUpper)) {
                                self.name()?;
                            }
                            let turbo = self.at_seq(&[T::Colon, T::Colon]);
                            if turbo {
                                self.p += 2;
                                if !self.at(T::Lt) {
                                    return self.err("`<`");
                                }
                                self.generic_args()?;
                            }
                            if self.at(T::LParen) {
                                self.args()?;
                                N::MethodCall
                            } else if turbo {
                                return self.err("`(`");
                            } else {
                                N::FieldExpr
                            }
                        }
                    };
                    d = self.close(m, kind);
                }
                _ => return Ok((d, false)),
            }
        }
    }
    fn args(&mut self) -> R {
        let m = self.open();
        self.list(T::RParen, |p| p.expr(EXPR))?;
        self.close(m, N::Args);
        Ok(())
    }
    /// Do `!` and a bracket follow the path?
    fn at_macro_call(&self) -> bool {
        if !self.at_path_start() {
            return false;
        }
        let mut n = 0;
        if self.seq_from(0, &[T::Colon, T::Colon]) {
            n = 2;
        }
        loop {
            if !matches!(
                self.nth(n),
                T::Ident
                    | T::RawIdent
                    | T::MacroVar
                    | T::SelfLower
                    | T::SelfUpper
                    | T::Super
                    | T::Crate
            ) {
                return false;
            }
            n += 1;
            if self.seq_from(n, &[T::Colon, T::Colon]) {
                n += 2;
            } else {
                break;
            }
        }
        self.nth(n) == T::Bang && matches!(self.nth(n + 1), T::LParen | T::LBrace | T::LBrack)
    }
    /// `builtin # name(..)` (unstable)
    fn at_builtin(&self) -> bool {
        self.at_word("builtin")
            && self.nth(1) == T::Hash
            && self.is_name(2)
            && self.nth(3) == T::LParen
    }
    fn builtin(&mut self) -> Done {
        let m = self.open();
        self.p = self.t.list[self.p as usize + 3].pair + 1;
        self.close(m, N::TokenTree)
    }
    fn macro_call(&mut self) -> R<Done> {
        let m = self.open();
        let path = self.open();
        while !self.at(T::Bang) {
            self.bump();
        }
        self.close(path, N::Path);
        self.bump();
        self.macro_body();
        Ok(self.close(m, N::MacroCall))
    }
    /// A body in braces always stays as tokens. Anything else is tried as arguments.
    fn macro_body(&mut self) {
        let at = self.p;
        if self.at(T::LBrace) || self.macros.get(&at) == Some(&MacroResult::Opaque) {
            self.token_tree();
            return;
        }
        let (end0, e0, d0) = (self.end, self.ev.len(), self.depth);
        let close = self.t.list[at as usize].pair;
        self.end = close;
        let m = self.open();
        self.bump();
        let ok = self.macro_args(close).is_ok() && self.p == close;
        self.end = end0;
        if ok {
            self.p = close + 1;
            self.close(m, N::MacroArgs);
            self.macros.insert(at, MacroResult::Args);
        } else {
            self.ev.truncate(e0);
            self.depth = d0;
            self.p = at;
            self.macros.insert(at, MacroResult::Opaque);
            self.token_tree();
        }
    }
    fn macro_args(&mut self, close: u32) -> R {
        // To a macro, `<-` is a single token, so it must not be split as in an expression
        if self.has_larrow && (self.p..close).any(|i| self.t.is_larrow(i)) {
            return self.err("no `<-`");
        }
        let bracket = self.t.list[close as usize].kind == T::RBrack;
        let mut first = true;
        while self.p < close {
            self.macro_arg()?;
            if self.p == close {
                break;
            }
            if self.at(T::Semi) && first && bracket {
                // `vec![x; n]`
                self.bump();
                self.macro_arg()?;
                let m = self.open();
                self.close(m, N::MacroRepeat);
                break;
            }
            first = false;
            self.expect(T::Comma, "`,`")?;
        }
        Ok(())
    }
    /// Tries, in the same order as rustfmt: a lone keyword, expression, type, pattern, item.
    fn macro_arg(&mut self) -> R {
        if is_keyword(self.cur())
            && matches!(self.nth(1), T::Comma | T::Eof)
            && !matches!(self.cur(), T::SelfLower | T::True | T::False)
        {
            self.leaf(N::MacroKeyword);
            return Ok(());
        }
        let (p0, e0, d0) = (self.p, self.ev.len(), self.depth);
        let tries: [fn(&mut Self) -> R; 4] = [
            |p| p.expr(EXPR),
            Self::ty,
            Self::pat,
            |p| {
                let m = p.open();
                p.attrs()?;
                if p.item(m)? { Ok(()) } else { p.err("item") }
            },
        ];
        for f in tries {
            if f(self).is_ok() && matches!(self.cur(), T::Comma | T::Semi | T::Eof) {
                return Ok(());
            }
            self.p = p0;
            self.ev.truncate(e0);
            self.depth = d0;
        }
        self.err("macro argument")
    }
    fn macro_rules(&mut self) -> R {
        if !self.at_delim() {
            return self.err("`{`");
        }
        let brace = self.at(T::LBrace);
        self.macro_arms()?;
        if !brace {
            self.eat(T::Semi);
        }
        Ok(())
    }
    /// The body of an arm. Tries items, then statements; otherwise it stays as tokens.
    fn macro_arm_body(&mut self) {
        let (at, close) = (self.p, self.t.list[self.p as usize].pair);
        let (end0, e0, d0) = (self.end, self.ev.len(), self.depth);
        // `$( … )*` is not Rust syntax
        if self.t.list[at as usize..close as usize]
            .iter()
            .any(|t| t.kind == T::Dollar)
        {
            self.token_tree();
            return;
        }
        let tries: [(N, fn(&mut Self) -> R); 2] = [
            (N::ItemList, Self::items_until_end),
            (N::Block, |p| {
                p.inner_attrs()?;
                while !p.at(T::Eof) {
                    p.stmt()?;
                }
                Ok(())
            }),
        ];
        for (kind, f) in tries {
            self.end = close;
            let m = self.open();
            self.bump();
            let ok = f(self).is_ok() && self.p == close;
            self.end = end0;
            if ok {
                self.p = close + 1;
                self.close(m, kind);
                return;
            }
            self.ev.truncate(e0);
            self.depth = d0;
            self.p = at;
        }
        self.token_tree();
    }
    /// A list of `(matcher) => {body}`. Stays as tokens if it looks different.
    fn macro_arms(&mut self) -> R {
        let (open, close) = (self.p, self.t.list[self.p as usize].pair);
        let e0 = self.ev.len();
        self.bump();
        while self.p < close {
            let m = self.open();
            let ok = self.at_delim() && {
                self.token_tree();
                self.at_seq(&[T::Eq, T::Gt]) && {
                    self.p += 2;
                    self.at_delim() && {
                        self.macro_arm_body();
                        true
                    }
                }
            };
            if !ok {
                self.ev.truncate(e0);
                self.p = open;
                self.token_tree();
                return Ok(());
            }
            self.close(m, N::MacroArm);
            self.eat(T::Semi);
        }
        self.bump();
        Ok(())
    }

    fn atom(&mut self, c: Ctx) -> R<(Done, bool)> {
        use T::*;
        let m = self.open();
        let mut block_like = false;
        let kind = match self.cur() {
            k if is_lit(k) => {
                self.bump();
                N::Lit
            }
            LParen => {
                self.bump();
                let (mut n, mut comma) = (0, false);
                while !self.at(RParen) {
                    self.expr(EXPR)?;
                    n += 1;
                    comma = self.eat(Comma);
                    if !comma {
                        break;
                    }
                }
                self.expect(RParen, "`)`")?;
                if n == 1 && !comma { N::Paren } else { N::Tuple }
            }
            LBrack => {
                self.bump();
                let mut kind = N::Array;
                let mut n = 0;
                while !self.at(RBrack) {
                    self.expr(EXPR)?;
                    n += 1;
                    if n == 1 && self.eat(Semi) {
                        self.expr(EXPR)?;
                        kind = N::Repeat;
                        break;
                    }
                    if !self.eat(Comma) {
                        break;
                    }
                }
                self.expect(RBrack, "`]`")?;
                kind
            }
            LBrace => {
                self.block()?;
                block_like = true;
                N::BlockExpr
            }
            Unsafe => {
                self.bump();
                self.block()?;
                block_like = true;
                N::BlockExpr
            }
            If => {
                block_like = true;
                self.if_expr()?
            }
            While => {
                self.bump();
                self.expr(COND)?;
                self.block()?;
                block_like = true;
                N::While
            }
            Loop => {
                self.bump();
                self.block()?;
                block_like = true;
                N::Loop
            }
            For if self.nth(1) == Lt => return self.closure(m).map(|d| (d, false)),
            For => {
                self.bump();
                self.eat(Await);
                self.pat()?;
                self.expect(In, "`in`")?;
                self.expr(COND)?;
                self.block()?;
                block_like = true;
                N::For
            }
            Match => {
                self.bump();
                self.expr(COND)?;
                self.arms()?;
                block_like = true;
                N::Match
            }
            Lifetime => {
                let l = self.open();
                self.bump();
                self.expect(Colon, "`:`")?;
                self.close(l, N::Label);
                // The label goes into a BlockExpr around the loop.
                match self.cur() {
                    Loop | While | For | LBrace => {
                        self.atom(c)?;
                    }
                    _ => return self.err("loop or block"),
                }
                block_like = true;
                N::BlockExpr
            }
            Let => {
                self.bump();
                self.pat()?;
                self.expect(Eq, "`=`")?;
                // Leave out operators weaker than `&&`
                self.nested(|p| p.expr_bp(8, Ctx { stmt: false, ..c }))?;
                N::LetCond
            }
            Use if matches!(self.nth(1), Pipe | Async | Move) => {
                return self.closure(m).map(|d| (d, false));
            }
            Async | Static | Move | Pipe => {
                let mut n = 0;
                while matches!(self.nth(n), Async | Static | Move | Use) || self.word(n, "gen") {
                    n += 1;
                }
                if self.nth(n) == Pipe {
                    return self.closure(m).map(|d| (d, false));
                }
                if self.at(Move) && self.nth(1) == LParen {
                    // `move(expr)` (unstable)
                    let f = self.open();
                    self.bump();
                    self.close(f, N::MacroKeyword);
                    self.args()?;
                    return Ok((self.close(m, N::Call), false));
                }
                self.p += n;
                self.block()?;
                block_like = true;
                N::BlockExpr
            }
            Const => {
                let mut n = 1;
                while matches!(self.nth(n), Async | Static | Move | Use) {
                    n += 1;
                }
                if self.nth(n) == Pipe {
                    return self.closure(m).map(|d| (d, false));
                }
                self.p += n;
                self.block()?;
                block_like = true;
                N::BlockExpr
            }
            Return => {
                self.bump();
                self.opt_operand(c)?;
                N::Return
            }
            Break => {
                self.bump();
                self.eat(Lifetime);
                self.opt_operand(c)?;
                N::Break
            }
            Continue => {
                self.bump();
                self.eat(Lifetime);
                N::Continue
            }
            Underscore => {
                self.bump();
                N::Underscore
            }
            Ident if self.contextual_expr(c) => {
                let w = self.text(0);
                self.bump();
                match w {
                    "yield" => {
                        self.opt_operand(c)?;
                        N::Yield
                    }
                    "become" => {
                        self.opt_operand(c)?;
                        N::Become
                    }
                    "do" => {
                        self.bump();
                        self.opt_operand(c)?;
                        N::Yeet
                    }
                    "use" => unreachable!(),
                    // try, gen
                    _ => {
                        if self.at_word("bikeshed") {
                            self.bump();
                            self.ty()?;
                        }
                        self.eat(Move);
                        self.block()?;
                        block_like = true;
                        N::BlockExpr
                    }
                }
            }
            _ if self.at(Lt) || self.at_path_start() => {
                // The MacroCall itself is the expression, so the opened m is not used.
                if self.at_macro_call() {
                    let d = self.macro_call()?;
                    return Ok((d, self.t.list[self.p as usize - 1].kind == RBrace));
                }
                if self.at_builtin() {
                    return Ok((self.builtin(), false));
                }
                self.expr_path()?;
                if c.lit && self.at(LBrace) {
                    let f = self.open();
                    self.list(RBrace, Self::struct_field)?;
                    self.close(f, N::StructFields);
                    N::StructLit
                } else {
                    N::PathExpr
                }
            }
            _ => return self.err("expression"),
        };
        Ok((self.close(m, kind), block_like))
    }
    fn contextual_expr(&self, c: Ctx) -> bool {
        match self.text(0) {
            "yield" | "become" => {
                // Not when used as an identifier (old editions)
                !matches!(self.nth(1), T::Dot | T::Eq | T::Colon) && {
                    let next = Parser {
                        src: self.src,
                        t: self.t,
                        p: self.p + 1,
                        end: self.end,
                        ev: Vec::new(),
                        depth: 0,
                        macros: HashMap::new(),
                        has_larrow: false,
                    };
                    next.at(T::Semi)
                        || next.at(T::RParen)
                        || next.at(T::RBrace)
                        || next.at(T::Comma)
                        || next.at_expr_start(c)
                }
            }
            "do" => self.word(1, "yeet"),
            "try" => self.nth(1) == T::LBrace || self.word(1, "bikeshed"),
            "gen" => self.nth(1) == T::LBrace && c.lit || self.nth(1) == T::Move,
            _ => false,
        }
    }
    /// Reads the expression after `return` and the like, if there is one.
    fn opt_operand(&mut self, c: Ctx) -> R {
        let c = Ctx { stmt: false, ..c };
        if self.at_expr_start(c) {
            self.nested(|p| p.expr_bp(0, c))?;
        }
        Ok(())
    }
    fn struct_field(&mut self) -> R {
        let m = self.open();
        self.attrs()?;
        if self.at_range() {
            self.p += 2;
            if !self.at(T::RBrace) {
                self.expr(EXPR)?;
            }
            self.close(m, N::StructBase);
            return Ok(());
        }
        if (self.is_name(0) || self.at(T::Int))
            && self.nth(1) == T::Colon
            && !self.seq_from(1, &[T::Colon, T::Colon])
        {
            self.p += 2;
            self.expr(EXPR)?;
        } else {
            self.name()?;
        }
        self.close(m, N::StructField);
        Ok(())
    }
    fn if_expr(&mut self) -> R<N> {
        self.bump();
        self.expr(COND)?;
        self.block()?;
        if self.eat(T::Else) {
            if self.at(T::If) {
                // A sequence of `else if` can be long. The depth limit covers it.
                self.nested(|p| {
                    let m = p.open();
                    let k = p.if_expr()?;
                    p.close(m, k);
                    Ok(())
                })?;
            } else {
                self.block()?;
            }
        }
        Ok(N::If)
    }
    fn arms(&mut self) -> R {
        if !self.at(T::LBrace) {
            return self.err("`{`");
        }
        let m = self.open();
        self.bump();
        self.inner_attrs()?;
        while !self.at(T::RBrace) {
            let a = self.open();
            self.attrs()?;
            self.pat()?;
            if self.at(T::If) {
                let g = self.open();
                self.bump();
                self.expr(EXPR)?;
                self.close(g, N::Guard);
            }
            let mut need_comma = false;
            if self.at_seq(&[T::Eq, T::Gt]) {
                self.p += 2;
                // The comma is optional after a body that starts with `{}`.
                need_comma = !self.expr_stmt()?;
            }
            self.close(a, N::Arm);
            if !self.eat(T::Comma) && need_comma && !self.at(T::RBrace) {
                return self.err("`,` or `}`");
            }
        }
        self.bump();
        self.close(m, N::Arms);
        Ok(())
    }
    fn closure(&mut self, m: M) -> R<Done> {
        self.for_binder()?;
        while !self.at(T::Pipe) {
            if !matches!(
                self.cur(),
                T::Const | T::Static | T::Async | T::Move | T::Use
            ) && !self.at_word("gen")
            {
                return self.err("`|`");
            }
            self.bump();
        }
        let ps = self.open();
        self.bump();
        while !self.at(T::Pipe) {
            let a = self.open();
            self.attrs()?;
            self.pat_single()?;
            if self.eat(T::Colon) {
                self.ty()?;
            }
            self.close(a, N::Param);
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect(T::Pipe, "`|`")?;
        self.close(ps, N::ClosureParams);
        if self.at_seq(&[T::Minus, T::Gt]) {
            let r = self.open();
            self.p += 2;
            self.ty_no_plus()?;
            self.close(r, N::Ret);
            let b = self.open();
            self.block()?;
            self.close(b, N::BlockExpr);
        } else {
            self.expr(EXPR)?;
        }
        Ok(self.close(m, N::Closure))
    }
}

fn is_lit(k: T) -> bool {
    matches!(
        k,
        T::Int | T::Float | T::Str | T::RawStr | T::Char | T::True | T::False
    )
}
fn is_keyword(k: T) -> bool {
    k as u8 >= T::As as u8
}
