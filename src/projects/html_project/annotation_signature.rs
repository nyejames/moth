//! Owns the concrete Moth head grammar shared by `@moth.sig` annotations.
//!
//! Hosts extract one authored payload from a comment, retain its byte offsets and associate it
//! with a declaration. This module knows neither host syntax nor which named types a host ABI
//! can carry. It returns typed issues and recovered head facts; hosts must not register an invalid
//! head.

use crate::compiler_frontend::compiler_messages::{NamingConvention, ReservedNameOwner};
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, compiler_owned_name, naming_violation,
};
use moth_lexical::identifier::is_reserved_user_name;
use std::ops::Range;

/// Name and head borrowed directly from the authored payload, without comment delimiters.
pub(crate) struct SignaturePayload<'a> {
    pub(crate) name: &'a str,
    pub(crate) name_start: usize,
    pub(crate) head: &'a str,
    pub(crate) head_start: usize,
}

/// Splits the text after `@moth.sig`. Name validation and head parsing are separate so a host
/// can report a name issue even when there is no callable declaration to bind.
pub(crate) fn split_signature_payload(
    payload: &str,
    payload_start: usize,
) -> Option<SignaturePayload<'_>> {
    let content = payload.trim_start();
    let name_end = content
        .find(|character: char| !character.is_alphanumeric() && character != '_')
        .unwrap_or(content.len());
    if name_end == 0 {
        return None;
    }

    let (name, after_name) = content.split_at(name_end);
    let head = after_name.trim_start();
    Some(SignaturePayload {
        name,
        name_start: payload_start + (payload.len() - content.len()),
        head,
        head_start: payload_start + (payload.len() - head.len()),
    })
}

/// Applies the source binding policy to a Moth-facing annotation name, never a host export name.
pub(crate) fn check_annotation_name(
    name: &str,
    category: IdentifierNamingKind,
) -> Option<AnnotationNameError> {
    let reserved = if is_reserved_user_name(name) {
        Some(ReservedNameOwner::Keyword)
    } else {
        compiler_owned_name(name)
    };
    if let Some(reserved_by) = reserved {
        return Some(AnnotationNameError::Reserved {
            name: name.to_owned(),
            reserved_by,
        });
    }
    naming_violation(name, category).map(|expected| AnnotationNameError::Naming {
        name: name.to_owned(),
        expected,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AnnotationNameError {
    Naming {
        name: String,
        expected: NamingConvention,
    },
    Reserved {
        name: String,
        reserved_by: ReservedNameOwner,
    },
}

/// Raw head text and its location in the original source.
pub(crate) struct SignatureParseInput<'a> {
    pub(crate) text: &'a str,
    pub(crate) head_start: usize,
    pub(crate) directive_start: usize,
}

/// Recovered signature and all issues encountered parsing its head.
pub(crate) struct SignatureParseResult {
    /// Without an opening brace there is no head to validate.
    pub(crate) signature: Option<ParsedSignature>,
    pub(crate) diagnostics: Vec<SignatureDiagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SignatureDiagnostic {
    pub(crate) kind: SignatureDiagnosticKind,
    /// Half-open UTF-8 byte range in the unmodified source. Grammar issues anchor at the directive;
    /// name issues cover the complete identifier.
    pub(crate) range: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SignatureDiagnosticKind {
    Name(AnnotationNameError),
    MissingHeadOpen,
    MissingHeadClose,
    TrailingSyntax,
    MissingParameterSeparator,
    RestParameter,
    DestructuringParameter,
    MissingParameterName,
    OptionalParameter,
    MissingParameterType,
    ReceiverNotFirst,
    DuplicateReceiver,
    CollectionType,
    CallbackType,
    MissingTypeCloser(char),
    OptionalType,
    VoidReturn,
    ErrorReturnNotFinal,
    MultiSuccessReturn,
    UnexpectedReturnSyntax,
    MissingReturnType,
    MixedNeverReturnContract,
}

/// Moth-facing parameter and access spelling. Hosts classify whether they admit receivers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedParameter {
    pub(crate) name: String,
    pub(crate) type_name: String,
    pub(crate) is_receiver: bool,
    pub(crate) is_mutable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedReturnType {
    pub(crate) type_name: String,
}

/// Ordinary success and error slots are distinct from the whole `-> !` contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ParsedReturnClause {
    Returns {
        // Recovery retains the authored success slots even when there are too many.
        returns: Vec<ParsedReturnType>,
        has_error_return: bool,
    },
    Never,
}

impl Default for ParsedReturnClause {
    fn default() -> Self {
        Self::Returns {
            returns: Vec::new(),
            has_error_return: false,
        }
    }
}

/// Parsed source-level head. Named types still need resolution under the host's profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedSignature {
    pub(crate) parameters: Vec<ParsedParameter>,
    pub(crate) return_clause: ParsedReturnClause,
}

impl ParsedSignature {
    /// Returns true if the first parameter is a receiver (`this`).
    pub(crate) fn has_receiver(&self) -> bool {
        self.parameters
            .first()
            .is_some_and(|parameter| parameter.is_receiver)
    }
}

/// Parses the brace-delimited head following the Moth-facing name.
///
/// Examples: `{id String -> CanvasElement, Error!}`, `{ctx ~Canvas2d, x F64}`, `{}`.
pub(crate) fn parse_signature(input: SignatureParseInput<'_>) -> SignatureParseResult {
    SignatureScanner::new(input).parse()
}

struct SignatureScanner<'a> {
    text: &'a str,
    pos: usize,
    head_start: usize,
    directive_start: usize,
    diagnostics: Vec<SignatureDiagnostic>,
}

impl<'a> SignatureScanner<'a> {
    fn new(input: SignatureParseInput<'a>) -> Self {
        Self {
            text: input.text,
            pos: 0,
            head_start: input.head_start,
            directive_start: input.directive_start,
            diagnostics: Vec::new(),
        }
    }

    fn parse(mut self) -> SignatureParseResult {
        self.skip_whitespace();
        if !self.consume_char('{') {
            self.emit_diagnostic(SignatureDiagnosticKind::MissingHeadOpen);
            return SignatureParseResult {
                signature: None,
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
            self.emit_diagnostic(SignatureDiagnosticKind::MissingHeadClose);
        }

        self.skip_whitespace();
        if !self.is_at_end() && self.diagnostics.is_empty() {
            self.emit_diagnostic(SignatureDiagnosticKind::TrailingSyntax);
        }

        SignatureParseResult {
            signature: Some(ParsedSignature {
                parameters,
                return_clause,
            }),
            diagnostics: self.diagnostics,
        }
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
                self.emit_diagnostic(SignatureDiagnosticKind::MissingParameterSeparator);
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
            self.emit_diagnostic(SignatureDiagnosticKind::RestParameter);
            self.skip_to_parameter_boundary();
            return None;
        }

        // Destructuring patterns are rejected for the same reason: the subset
        // only accepts flat ABI slots.
        if self.peek_char('{') || self.peek_char('[') {
            self.emit_diagnostic(SignatureDiagnosticKind::DestructuringParameter);
            self.skip_to_parameter_boundary();
            return None;
        }

        let name_start = self.pos;
        let Some(name) = self.parse_identifier() else {
            self.emit_diagnostic(SignatureDiagnosticKind::MissingParameterName);
            self.skip_to_parameter_boundary();
            return None;
        };

        // Optional parameters are rejected in the external signature subset.
        if self.consume_char('?') {
            self.emit_diagnostic(SignatureDiagnosticKind::OptionalParameter);
            self.skip_to_parameter_boundary();
            return None;
        }

        let is_receiver = name == "this";
        if !is_receiver
            && let Some(error) = check_annotation_name(name, IdentifierNamingKind::ValueLike)
        {
            let start = self.head_start + name_start;
            self.diagnostics.push(SignatureDiagnostic {
                range: start..start + name.len(),
                kind: SignatureDiagnosticKind::Name(error),
            });
        }
        self.skip_whitespace();

        // The `~T` marker preserves the mutable/exclusive ABI contract for both
        // receivers (`this ~T`) and regular parameters (`name ~T`).
        let is_mutable = self.consume_char('~');

        let type_name = self.parse_type_annotation();

        if type_name.is_empty() {
            self.emit_diagnostic(SignatureDiagnosticKind::MissingParameterType);
        }

        if is_receiver {
            if parameter_index != 0 {
                self.emit_diagnostic(SignatureDiagnosticKind::ReceiverNotFirst);
            }
            if *has_seen_receiver {
                self.emit_diagnostic(SignatureDiagnosticKind::DuplicateReceiver);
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
            Some('[') => Some((']', SignatureDiagnosticKind::CollectionType)),
            Some('{') => Some(('}', SignatureDiagnosticKind::CallbackType)),
            _ => None,
        };
        if let Some((close, kind)) = unsupported_compound {
            if let Some(missing) = self.skip_delimited(close) {
                self.emit_diagnostic(SignatureDiagnosticKind::MissingTypeCloser(missing));
            } else {
                self.emit_diagnostic(kind);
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
            self.emit_diagnostic(SignatureDiagnosticKind::OptionalType);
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
                            self.emit_diagnostic(SignatureDiagnosticKind::ErrorReturnNotFinal);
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
                    self.emit_diagnostic(SignatureDiagnosticKind::VoidReturn);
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
            self.emit_diagnostic(SignatureDiagnosticKind::MultiSuccessReturn);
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
                self.emit_diagnostic(SignatureDiagnosticKind::UnexpectedReturnSyntax);
            }
            self.skip_to_head_close();
        } else if self.peek_char('}')
            && returns.is_empty()
            && !has_error_return
            && self.diagnostics.is_empty()
        {
            self.emit_diagnostic(SignatureDiagnosticKind::MissingReturnType);
        }

        ParsedReturnClause::Returns {
            returns,
            has_error_return,
        }
    }

    fn report_mixed_never_contract(&mut self) {
        self.emit_diagnostic(SignatureDiagnosticKind::MixedNeverReturnContract);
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

    fn emit_diagnostic(&mut self, kind: SignatureDiagnosticKind) {
        self.diagnostics.push(SignatureDiagnostic {
            range: self.directive_start..self.directive_start,
            kind,
        });
    }
}
