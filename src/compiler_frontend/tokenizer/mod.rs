//! Tokenizer stage modules.
//!
//! WHAT: lexes source text into tokens and applies the line-ending policy for quoted literals
//! and template bodies before parsing.

pub(crate) mod lexer;
pub(crate) mod line_scanning;
pub(crate) mod newline_handling;
mod numeric;
mod text_modes;
pub(crate) mod tokens;

pub(crate) use text_modes::char_literal_tail_width;
