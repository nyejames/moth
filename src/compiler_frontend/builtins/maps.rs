//! Compiler-owned map builtin operation kinds and metadata.
//!
//! WHAT: identifies map operations that are language builtins, not user receiver methods.
//! WHY: parser and lowering stages need one explicit operation surface for map semantics.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapBuiltinOp {
    Get,
    Contains,
    Set,
    Remove,
    Clear,
    Length,
}

/// All public map operations use method syntax; member rules own their typed slots.
impl MapBuiltinOp {
    /// Resolves a source member name to a compiler-owned map operation.
    pub(crate) fn from_source_name(name: &str) -> Option<Self> {
        match name {
            "get" => Some(MapBuiltinOp::Get),
            "contains" => Some(MapBuiltinOp::Contains),
            "set" => Some(MapBuiltinOp::Set),
            "remove" => Some(MapBuiltinOp::Remove),
            "clear" => Some(MapBuiltinOp::Clear),
            "length" => Some(MapBuiltinOp::Length),
            _ => None,
        }
    }

    /// Returns the source member name for this operation.
    pub fn source_name(self) -> &'static str {
        match self {
            MapBuiltinOp::Get => "get",
            MapBuiltinOp::Contains => "contains",
            MapBuiltinOp::Set => "set",
            MapBuiltinOp::Remove => "remove",
            MapBuiltinOp::Clear => "clear",
            MapBuiltinOp::Length => "length",
        }
    }

    /// Whether the receiver must be accessed mutably.
    pub fn requires_mutable_receiver(self) -> bool {
        // Operations that modify map contents.
        matches!(
            self,
            MapBuiltinOp::Set | MapBuiltinOp::Remove | MapBuiltinOp::Clear
        )
    }
}
