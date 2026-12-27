//! HIR operators.
//!
//! WHAT: normalized binary and unary operator enums used by HIR expressions.
//! WHY: backends should consume semantic operators rather than frontend token kinds.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HirBinOp {
    /// Append an already lowered text chunk to a String or Char, producing String.
    StringAppend,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HirUnaryOp {
    Not,
    /// Encode HTML-sensitive characters in an already composed String.
    EscapeHtml,
}
