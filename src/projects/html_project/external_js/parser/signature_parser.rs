//! Parses the single-line, head-only `@moth.sig` grammar without the Moth source parser.
//!
//! Binding checks arity and type names; the provider rejects receivers.
//! This parser owns the restricted syntax, including rejection of compound types
//! other than the text spelling `[Char]`.

use super::parsed_js_module::{
    JsDiagnosticKind, JsParserDiagnostic, JsSourceSpan, ParsedParameter, ParsedReturnClause,
    ParsedReturnType, ParsedSignature,
};
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, naming_violation,
};
use moth_lexical::identifier::is_reserved_user_name;

/// Raw head text and the directive byte used for signature diagnostics.
pub struct SignatureParseInput<'a> {
    pub text: &'a str,
    pub base_byte: usize,
    pub signature_start: usize,
}

/// Result of parsing one signature head.
pub struct SignatureParseResult {
    pub signature: ParsedSignature,
    pub diagnostics: Vec<JsParserDiagnostic>,
}

/// Parses the brace-delimited head following the Moth-facing name.
///
/// Examples: `{id String -> CanvasElement, Error!}`, `{ctx ~Canvas2d, x F64}`, `{}`.
pub fn parse_signature(input: SignatureParseInput<'_>) -> SignatureParseResult {
    SignatureScanner::new(input).parse()
}

struct SignatureScanner<'a> {
    text: &'a str,
    pos: usize,
    base_byte: usize,
    signature_start: usize,
    diagnostics: Vec<JsParserDiagnostic>,
}

impl<'a> SignatureScanner<'a> {
    fn new(input: SignatureParseInput<'a>) -> Self {
        Self {
            text: input.text,
            pos: 0,
            base_byte: input.base_byte,
            signature_start: input.signature_start,
            diagnostics: Vec::new(),
        }
    }

    fn parse(mut self) -> SignatureParseResult {
        let has_unsupported_generic_parameters = self.consume_generic_parameter_preamble();

        if !self.consume_char('{') {
            self.emit_diagnostic(
                "Signature head must open with `{`.",
                JsDiagnosticKind::UnsupportedTypeSyntax,
            );
            return SignatureParseResult {
                signature: ParsedSignature {
                    parameters: Vec::new(),
                    return_clause: ParsedReturnClause::default(),
                    has_unsupported_generic_parameters: false,
                },
                diagnostics: self.diagnostics,
            };
        }

        let parameters = self.parse_parameters();

        let return_clause = if self.consume_prefix("->") {
            self.parse_returns()
        } else {
            ParsedReturnClause::default()
        };

        self.skip_whitespace();
        if !self.consume_char('}') && self.diagnostics.is_empty() {
            self.emit_diagnostic(
                "Expected `}` to close the signature head.",
                JsDiagnosticKind::UnsupportedTypeSyntax,
            );
        }

        self.skip_whitespace();
        if !self.is_at_end() && self.diagnostics.is_empty() {
            self.emit_diagnostic(
                "Unsupported trailing syntax in Moth JS module signature.",
                JsDiagnosticKind::UnsupportedTypeSyntax,
            );
        }

        SignatureParseResult {
            signature: ParsedSignature {
                parameters,
                return_clause,
                has_unsupported_generic_parameters,
            },
            diagnostics: self.diagnostics,
        }
    }

    fn consume_generic_parameter_preamble(&mut self) -> bool {
        if !self.consume_keyword("type") {
            return false;
        }

        self.emit_diagnostic(
            "External package functions cannot be generic. Expose concrete external functions or wrap them with source Moth generic functions.",
            JsDiagnosticKind::GenericExternalFunction,
        );

        // Recover at the ABI head without treating generic parameter names as external types.
        while !self.is_at_end() && !self.peek_char('{') {
            self.advance();
        }

        true
    }

    // ------------------------
    //  Parameter list
    // ------------------------

    fn parse_parameters(&mut self) -> Vec<ParsedParameter> {
        let mut parameters = Vec::new();
        let mut index = 0;
        let mut has_seen_receiver = false;

        loop {
            self.skip_whitespace();

            if self.at_parameter_list_end() {
                break;
            }

            let parameter_start = self.pos;
            if let Some(parameter) = self.parse_parameter(index, &mut has_seen_receiver) {
                parameters.push(parameter);
            }

            if self.pos != parameter_start {
                index += 1;
            }

            self.skip_whitespace();

            if self.at_parameter_list_end() {
                break;
            }

            if !self.consume_char(',') {
                self.emit_diagnostic(
                    "Parameters in a signature must be separated by commas.",
                    JsDiagnosticKind::UnsupportedTypeSyntax,
                );
                self.skip_to_parameter_boundary();
                self.consume_char(',');
            }
        }

        parameters
    }

    fn parse_parameter(
        &mut self,
        parameter_index: usize,
        has_seen_receiver: &mut bool,
    ) -> Option<ParsedParameter> {
        // Rest parameters are rejected before type parsing so recovery can stop
        // at the next boundary instead of consuming the rest of the signature.
        if self.peek_str("...") {
            self.emit_diagnostic(
                "Rest parameters are not supported in Moth JS module signatures.",
                JsDiagnosticKind::UnsupportedParameterPattern,
            );
            self.skip_to_parameter_boundary();
            return None;
        }

        // Destructuring patterns are rejected for the same reason: the subset
        // only accepts flat ABI slots.
        if self.peek_char('{') || self.peek_char('[') {
            self.emit_diagnostic(
                "Destructuring parameters are not supported in Moth JS module signatures.",
                JsDiagnosticKind::UnsupportedParameterPattern,
            );
            self.skip_to_parameter_boundary();
            return None;
        }

        let name_start = self.pos;
        let Some(name) = self.parse_identifier() else {
            self.emit_diagnostic(
                "Expected a parameter name in the signature head.",
                JsDiagnosticKind::UnsupportedTypeSyntax,
            );
            self.skip_to_parameter_boundary();
            return None;
        };

        // Optional parameters are rejected in the external signature subset.
        if self.consume_char('?') {
            self.emit_diagnostic(
                "Optional parameters are not supported in Moth JS module signatures.",
                JsDiagnosticKind::UnsupportedParameterPattern,
            );
            self.skip_to_parameter_boundary();
            return None;
        }

        let is_receiver = name == "this";
        if !is_receiver {
            let kind = if is_reserved_user_name(name) {
                Some(JsDiagnosticKind::ReservedMothName {
                    name: name.to_owned(),
                })
            } else {
                naming_violation(name, IdentifierNamingKind::ValueLike).map(|expected| {
                    JsDiagnosticKind::InvalidMothName {
                        name: name.to_owned(),
                        expected,
                    }
                })
            };
            if let Some(kind) = kind {
                let start = self.signature_start + name_start;
                self.diagnostics.push(JsParserDiagnostic {
                    message: String::new(),
                    span: JsSourceSpan::range(start, start + name.len()),
                    kind,
                });
            }
        }
        self.skip_whitespace();

        // The `~T` marker preserves the mutable/exclusive ABI contract for both
        // receivers (`this ~T`) and regular parameters (`name ~T`).
        let is_mutable = self.consume_char('~');

        let type_name = self.parse_type_annotation();

        if type_name.is_empty() {
            self.emit_diagnostic(
                "Missing type annotation in signature parameter.",
                JsDiagnosticKind::UnsupportedTypeSyntax,
            );
        }

        if is_receiver {
            if parameter_index != 0 {
                self.emit_diagnostic(
                    "Receiver parameter `this` must be the first parameter in a Moth JS module signature.",
                    JsDiagnosticKind::InvalidReceiverParameter,
                );
            }
            if *has_seen_receiver {
                self.emit_diagnostic(
                    "Receiver parameter `this` may appear at most once in a Moth JS module signature.",
                    JsDiagnosticKind::InvalidReceiverParameter,
                );
            }
            *has_seen_receiver = true;
        }

        Some(ParsedParameter {
            name: name.to_owned(),
            type_name,
            is_receiver,
            is_mutable,
        })
    }

    fn parse_type_annotation(&mut self) -> String {
        self.skip_whitespace();

        let start = self.pos;
        if self.consume_prefix("[Char]") {
            // Keep one canonical text slot for binding and registration.
            return self.finish_type_annotation("String");
        }

        let unsupported_compound = match self.current_char_opt() {
            Some('[') => Some((
                ']',
                "Collection types are not supported in Moth JS module signatures yet.",
            )),
            Some('{') => Some((
                '}',
                "Callback types are not supported in Moth JS module signatures.",
            )),
            _ => None,
        };
        if let Some((close, message)) = unsupported_compound {
            if let Some(missing) = self.skip_delimited(close) {
                self.emit_diagnostic(
                    format!("Expected `{missing}` to close the type annotation."),
                    JsDiagnosticKind::UnsupportedTypeSyntax,
                );
            } else {
                self.emit_diagnostic(message, JsDiagnosticKind::UnsupportedTypeSyntax);
            }
            return self.text[start..self.pos].to_owned();
        }

        self.scan_identifier_tail();

        self.finish_type_annotation(&self.text[start..self.pos])
    }

    fn finish_type_annotation(&mut self, name: &str) -> String {
        if self.consume_char('?') {
            let mut type_name = String::with_capacity(name.len() + 1);
            type_name.push_str(name);
            type_name.push('?');
            self.emit_diagnostic(
                "Option types are not supported in Moth JS module signatures yet.",
                JsDiagnosticKind::UnsupportedTypeSyntax,
            );
            return type_name;
        }

        name.to_owned()
    }

    // ------------------------
    //  Return types
    // ------------------------

    fn parse_returns(&mut self) -> ParsedReturnClause {
        self.skip_whitespace();

        // An explicit whole-contract `-> !` has no success slot and no error slot. It must be
        // the entire return clause: a following success type, `Error!`, comma or suffix would
        // mix contract forms.
        if self.consume_char('!') {
            self.skip_whitespace();
            if !self.at_head_end() {
                self.report_mixed_never_contract();
            }
            return ParsedReturnClause::Never;
        }

        let mut returns = Vec::new();
        let mut has_error_return = false;
        while !self.at_head_end() {
            let start = self.pos;
            let type_name = if self.consume_prefix("Error") {
                if self.consume_char('!') {
                    has_error_return = true;
                    self.skip_whitespace();
                    if self.consume_char(',') {
                        self.skip_whitespace();
                        if !self.at_head_end() {
                            self.emit_diagnostic(
                                "`Error!` must be the final return slot.",
                                JsDiagnosticKind::UnsupportedTypeSyntax,
                            );
                        }
                    }
                    break;
                }

                // Preserve identifier-only recovery for Error-prefixed names
                // that are not the exact `Error!` slot.
                self.scan_identifier_tail();
                self.text[start..self.pos].to_owned()
            } else {
                let type_name = self.parse_type_annotation();
                if type_name.is_empty() {
                    break;
                }

                if type_name.eq_ignore_ascii_case("void")
                    || type_name.eq_ignore_ascii_case("none")
                    || type_name.eq_ignore_ascii_case("unit")
                {
                    self.emit_diagnostic(
                        "Void/None/Unit return spellings are not supported. Omit `->` for no success return.",
                        JsDiagnosticKind::VoidReturn,
                    );
                }
                type_name
            };
            returns.push(ParsedReturnType { type_name });

            self.skip_whitespace();

            if !self.consume_char(',') {
                break;
            }
            self.skip_whitespace();
        }

        if returns.len() > 1 {
            self.emit_diagnostic(
                "Multi-success returns are not supported in Moth JS module signatures yet.",
                JsDiagnosticKind::MultiSuccessReturn,
            );
        }

        // `-> !` is a whole return contract, so a `!` after ordinary success returns (for
        // example `-> I32, !`) mixes contract forms exactly like leading `!` followed by return
        // syntax. Report the dedicated contract-shape diagnostic instead of the generic
        // trailing-syntax failure.
        self.skip_whitespace();
        if self.consume_char('!') {
            self.report_mixed_never_contract();
        }

        if !self.at_head_end() {
            if self.diagnostics.is_empty() {
                self.emit_diagnostic(
                    "Unexpected syntax in the signature result list.",
                    JsDiagnosticKind::UnsupportedTypeSyntax,
                );
            }
            self.skip_to_head_close();
        } else if self.peek_char('}')
            && returns.is_empty()
            && !has_error_return
            && self.diagnostics.is_empty()
        {
            self.emit_diagnostic(
                "Expected a return type after `->`.",
                JsDiagnosticKind::UnsupportedTypeSyntax,
            );
        }

        ParsedReturnClause::Returns {
            returns,
            has_error_return,
        }
    }

    fn report_mixed_never_contract(&mut self) {
        self.emit_diagnostic(
            "`-> !` is a whole return contract and cannot be combined with success returns, `Error!` or return aliases.",
            JsDiagnosticKind::MixedNeverReturnContract,
        );
        self.skip_to_head_close();
    }

    // ------------------------
    //  Helpers
    // ------------------------

    fn parse_identifier(&mut self) -> Option<&'a str> {
        let start = self.pos;
        let first = self.current_char_opt()?;
        if !first.is_alphabetic() && first != '_' {
            return None;
        }
        self.pos += first.len_utf8();
        self.scan_identifier_tail();
        Some(&self.text[start..self.pos])
    }

    fn scan_identifier_tail(&mut self) {
        while let Some(ch) = self.current_char_opt() {
            if !ch.is_alphanumeric() && ch != '_' {
                break;
            }
            self.pos += ch.len_utf8();
        }
    }

    fn consume_keyword(&mut self, expected: &str) -> bool {
        self.skip_whitespace();

        if !self.peek_str(expected) {
            return false;
        }

        let after_keyword = self.pos + expected.len();
        if self.text[after_keyword..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
        {
            return false;
        }

        self.pos = after_keyword;
        true
    }

    fn consume_char(&mut self, expected: char) -> bool {
        if self.current_char_opt() == Some(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn peek_char(&self, expected: char) -> bool {
        self.current_char_opt() == Some(expected)
    }

    fn peek_str(&self, s: &str) -> bool {
        self.text[self.pos..].starts_with(s)
    }

    fn consume_prefix(&mut self, prefix: &str) -> bool {
        if !self.peek_str(prefix) {
            return false;
        }
        self.pos += prefix.len();
        true
    }

    fn current_char_opt(&self) -> Option<char> {
        self.text[self.pos..].chars().next()
    }

    fn advance(&mut self) {
        if let Some(ch) = self.current_char_opt() {
            self.pos += ch.len_utf8();
        }
    }

    fn is_at_end(&self) -> bool {
        self.pos >= self.text.len()
    }

    fn skip_whitespace(&mut self) {
        while let Some(ch) = self.current_char_opt() {
            if ch.is_whitespace() {
                self.advance();
            } else {
                break;
            }
        }
    }

    fn at_head_end(&self) -> bool {
        self.peek_char('}') || self.is_at_end()
    }

    fn at_parameter_list_end(&self) -> bool {
        self.at_head_end() || self.peek_str("->")
    }

    fn skip_to_parameter_boundary(&mut self) {
        while !self.at_parameter_list_end() && !self.peek_char(',') {
            self.skip_rejected_item();
        }
    }

    fn skip_to_head_close(&mut self) {
        while !self.at_head_end() {
            self.skip_rejected_item();
        }
    }

    fn skip_rejected_item(&mut self) {
        let close = match self.current_char_opt() {
            Some('{') => '}',
            Some('[') => ']',
            _ => {
                self.advance();
                return;
            }
        };
        let _ = self.skip_delimited(close);
    }

    // A closer belongs to its nearest matching opener. Without a match, `}` is
    // left for the signature head and stray `]` stays inside the rejected type.
    fn skip_delimited(&mut self, mut close: char) -> Option<char> {
        self.advance();
        let mut outer_closers = Vec::new();
        let mut missing_closer = None;
        while let Some(ch) = self.current_char_opt() {
            match ch {
                '{' | '[' => {
                    outer_closers.push(close);
                    close = if ch == '{' { '}' } else { ']' };
                }
                '}' | ']' => {
                    if ch != close {
                        if let Some(enclosing) =
                            outer_closers.iter().rposition(|&outer| outer == ch)
                        {
                            missing_closer.get_or_insert(close);
                            outer_closers.truncate(enclosing);
                        } else if ch == '}' {
                            return Some(missing_closer.unwrap_or(close));
                        } else {
                            self.advance();
                            continue;
                        }
                    }
                    let Some(outer_close) = outer_closers.pop() else {
                        self.advance();
                        return missing_closer;
                    };
                    close = outer_close;
                }
                _ => {}
            }
            self.advance();
        }
        Some(missing_closer.unwrap_or(close))
    }

    fn emit_diagnostic(&mut self, message: impl Into<String>, kind: JsDiagnosticKind) {
        self.diagnostics.push(JsParserDiagnostic {
            message: message.into(),
            span: JsSourceSpan::at(self.base_byte),
            kind,
        });
    }
}
