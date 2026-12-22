//! The flat syntax tree. Nodes are in preorder; children are read by jumping `size` ahead, starting
//! right after the parent.

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
#[rustfmt::skip]
pub enum N {
    Tombstone, File,
    // Shared
    Attr, InnerAttr, Vis, Name, TokenTree, MacroCall,
    // item
    Fn, Struct, Union, Enum, Trait, TraitAlias, Impl, Mod, Use, ExternCrate, ExternBlock,
    Const, Static, TypeAlias, MacroRules, MacroArm, MacroDef,
    GenericParams, GenericParam, Where, WherePred, Params, Param, SelfParam, Ret,
    Fields, Field, TupleFields, TupleField, Variants, Variant, ItemList, UseTree, UseGroup,
    // Types
    PathType, RefType, PtrType, TupleType, ParenType, ArrayType, SliceType, FnPtrType,
    NeverType, InferType, ImplType, DynType, BareBounds, Bounds, Bound, ForBinder, PatType,
    // Paths
    Path, Segment, GenericArgs, AssocArg, ParenArgs, QSelf,
    // Patterns
    IdentPat, WildPat, RestPat, RefPat, TuplePat, ParenPat, SlicePat, PathPat, TupleStructPat,
    StructPat, PatField, RangePat, LitPat, OrPat, BoxPat, ConstPat,
    // Expressions
    Lit, PathExpr, Unary, RefExpr, Binary, Assign, Range, Cast, Call, Args, MethodCall,
    FieldExpr, Index, Try, Await, Paren, Tuple, Array, Repeat, StructLit, StructFields,
    StructField, StructBase, Block, BlockExpr, If, LetCond, While, Loop, For, Match, Arms, Arm, Guard,
    Closure, ClosureParams, Return, Break, Continue, Yield, Become, Yeet, Underscore, Label,
    // Statements
    Let, LetElse, ExprStmt, Empty,
    // Macro arguments that could be parsed
    MacroArgs, MacroRepeat, MacroKeyword,
}

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub kind: N,
    /// The first token.
    pub lo: u32,
    /// One past the last token.
    pub hi: u32,
    /// Number of nodes in the subtree, including this one.
    pub size: u32,
}

#[derive(Default, Debug)]
pub struct Tree {
    pub nodes: Vec<Node>,
}

pub type Id = u32;

/// The children in order. Only tokens that belong to no child node appear.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum El {
    Tok(u32),
    Node(Id),
}

impl Tree {
    #[inline]
    pub fn get(&self, id: Id) -> Node {
        self.nodes[id as usize]
    }
    #[inline]
    pub fn kind(&self, id: Id) -> N {
        self.nodes[id as usize].kind
    }
    pub fn children(&self, id: Id) -> Children<'_> {
        Children {
            tree: self,
            next: id + 1,
            end: id + self.get(id).size,
        }
    }
    pub fn child(&self, id: Id, kind: N) -> Option<Id> {
        self.children(id).find(|&c| self.kind(c) == kind)
    }
    pub fn elements(&self, id: Id) -> Elements<'_> {
        let n = self.get(id);
        Elements {
            tree: self,
            next: id + 1,
            end: id + n.size,
            tok: n.lo,
            hi: n.hi,
        }
    }
}

#[derive(Clone)]
pub struct Children<'a> {
    tree: &'a Tree,
    next: Id,
    end: Id,
}

impl Iterator for Children<'_> {
    type Item = Id;
    fn next(&mut self) -> Option<Id> {
        if self.next >= self.end {
            return None;
        }
        let id = self.next;
        self.next += self.tree.get(id).size;
        Some(id)
    }
}

#[derive(Clone)]
pub struct Elements<'a> {
    tree: &'a Tree,
    next: Id,
    end: Id,
    tok: u32,
    hi: u32,
}

impl Iterator for Elements<'_> {
    type Item = El;
    fn next(&mut self) -> Option<El> {
        if self.next < self.end {
            let n = self.tree.get(self.next);
            if n.lo == self.tok {
                let id = self.next;
                self.next += n.size;
                self.tok = n.hi;
                return Some(El::Node(id));
            }
        }
        if self.tok >= self.hi {
            return None;
        }
        self.tok += 1;
        Some(El::Tok(self.tok - 1))
    }
}
