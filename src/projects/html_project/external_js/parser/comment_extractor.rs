//! Extracts Moth annotations from JSDoc-style `/** ... */` comment blocks.
//!
//! Uses the shared JS scanner to distinguish comments from literals. This
//! extractor only splits annotation lines; the signature parser owns the head grammar.

use super::export_scanner::ExportScanner;
use super::parsed_js_module::{JsDiagnosticKind, JsParserDiagnostic, JsSourceSpan};
use crate::compiler_frontend::symbols::identifier_policy::IdentifierNamingKind;
use crate::projects::html_project::annotation_signature::{
    check_annotation_name, split_signature_payload,
};
use crate::projects::html_project::external_js::runtime_module_registry::RuntimeModuleRegistry;
use moth_lexical::identifier::is_identifier;

/// A single `@moth.*` annotation extracted from a comment block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedAnnotation<'a> {
    pub kind: AnnotationKind<'a>,
    /// The whole doc-comment block, which bounds where the declaration may start.
    pub block_span: JsSourceSpan,
    /// The authored `@moth.*` text, which diagnostics point at.
    pub directive_span: JsSourceSpan,
}

/// Classification of extracted annotations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnnotationKind<'a> {
    /// `@moth.opaque TypeName`
    Opaque { type_name: String },
    /// `@moth.sig moth_name {parameters -> results}`
    Sig {
        moth_name: String,
        signature_text: &'a str,
        signature_start: usize,
    },
    /// `@moth.const moth_name U32`
    Const {
        moth_name: String,
        type_name: String,
    },
}

/// Result of scanning a JS file for comment blocks.
pub struct CommentExtractionResult<'a> {
    pub annotations: Vec<ExtractedAnnotation<'a>>,
    pub diagnostics: Vec<JsParserDiagnostic>,
}

/// Scans source text for `/** ... */` blocks and extracts `@moth.*` annotations.
pub fn extract_annotations<'a>(
    source: &'a str,
    registry: &'a RuntimeModuleRegistry,
) -> CommentExtractionResult<'a> {
    CommentScanner::new(source, registry).scan()
}

struct CommentScanner<'a> {
    source: &'a str,
    cursor: ExportScanner<'a>,
    annotations: Vec<ExtractedAnnotation<'a>>,
    diagnostics: Vec<JsParserDiagnostic>,
}

impl<'a> CommentScanner<'a> {
    fn new(source: &'a str, registry: &'a RuntimeModuleRegistry) -> Self {
        Self {
            source,
            cursor: ExportScanner::new(source, registry),
            annotations: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn scan(mut self) -> CommentExtractionResult<'a> {
        while !self.cursor.is_at_end() {
            if self.cursor.peek_str("/**") {
                self.read_doc_comment_block();
            } else if self.cursor.skip_lexical_content_at_current() {
                continue;
            } else if self.cursor.current_char_opt() == Some('/')
                && self.cursor.slash_starts_regular_expression()
            {
                self.cursor.skip_regular_expression();
            } else {
                self.cursor.advance_char();
            }
        }

        CommentExtractionResult {
            annotations: self.annotations,
            diagnostics: self.diagnostics,
        }
    }

    // ------------------------
    //  Doc-comment block
    // ------------------------

    fn read_doc_comment_block(&mut self) {
        let block_start_byte = self.cursor.pos;
        self.cursor.advance_chars(3);
        let content_start = self.cursor.pos;

        while !self.cursor.is_at_end() && !self.cursor.peek_str("*/") {
            self.cursor.advance_char();
        }
        let content_end = self.cursor.pos;
        if self.cursor.peek_str("*/") {
            self.cursor.advance_chars(2);
        }

        let block_span = JsSourceSpan::range(block_start_byte, self.cursor.pos);
        self.parse_block_content(
            &self.source[content_start..content_end],
            content_start,
            block_span,
        );
    }

    fn parse_block_content(
        &mut self,
        content: &'a str,
        content_start: usize,
        block_span: JsSourceSpan,
    ) {
        let mut line_offset = 0;
        // Normalize line breaks and strip leading `*` from each line. Offsets stay in bytes so
        // the directive span can point into the authored source without rescanning it later.
        for raw_line_with_newline in content.split_inclusive('\n') {
            let raw_line_start = line_offset;
            line_offset += raw_line_with_newline.len();
            let raw_line = raw_line_with_newline
                .strip_suffix('\n')
                .unwrap_or(raw_line_with_newline);
            let raw_line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

            let trimmed = raw_line.trim_start();
            let leading = raw_line.len() - trimmed.len();
            let (after_star, directive_column) = if let Some(stripped) = trimmed.strip_prefix('*') {
                let after_star = stripped.trim_start();
                (after_star, leading + 1 + stripped.len() - after_star.len())
            } else {
                (trimmed, leading)
            };

            if after_star.starts_with("@moth.") {
                let directive_start = content_start + raw_line_start + directive_column;
                let directive_end = directive_start + after_star.trim_end().len();
                self.parse_annotation_line(
                    after_star,
                    block_span.clone(),
                    JsSourceSpan::range(directive_start, directive_end),
                );
            }
        }
    }

    fn parse_annotation_line(
        &mut self,
        line: &'a str,
        block_span: JsSourceSpan,
        directive_span: JsSourceSpan,
    ) {
        let mut tokens = line.split_whitespace();
        let directive = tokens.next().unwrap_or("");

        match directive {
            "@moth.opaque" => {
                if let Some(type_name) = tokens.next() {
                    if tokens.next() == Some("of") {
                        self.diagnostics.push(JsParserDiagnostic {
                            message: "External package types cannot be generic. Expose concrete opaque external types.".to_string(),
                            span: directive_span.clone(),
                            kind: JsDiagnosticKind::GenericExternalType,
                        });
                        return;
                    }

                    let name_start = annotation_name_start(line, directive.len(), &directive_span);
                    self.validate_name(type_name, name_start, IdentifierNamingKind::TypeLike);
                    self.annotations.push(ExtractedAnnotation {
                        kind: AnnotationKind::Opaque {
                            type_name: type_name.to_string(),
                        },
                        block_span,
                        directive_span,
                    });
                }
            }
            "@moth.sig" => {
                let payload = &line[directive.len()..];
                let payload_start = directive_span.byte_start + directive.len();
                if let Some(signature) = split_signature_payload(payload, payload_start) {
                    self.validate_name(
                        signature.name,
                        signature.name_start,
                        IdentifierNamingKind::ValueLike,
                    );
                    self.annotations.push(ExtractedAnnotation {
                        kind: AnnotationKind::Sig {
                            moth_name: signature.name.to_owned(),
                            signature_text: signature.head,
                            signature_start: signature.head_start,
                        },
                        block_span,
                        directive_span,
                    });
                } else {
                    self.diagnostics.push(JsParserDiagnostic {
                        message:
                            "`@moth.sig` must be followed by a Moth name and a signature head."
                                .to_string(),
                        span: directive_span,
                        kind: JsDiagnosticKind::UnsupportedTypeSyntax,
                    });
                }
            }
            "@moth.const" => {
                let moth_name = tokens.next();
                let type_name = tokens.next();
                if let (Some(moth_name), Some(type_name), None) =
                    (moth_name, type_name, tokens.next())
                    && is_identifier(moth_name)
                {
                    let name_start = annotation_name_start(line, directive.len(), &directive_span);
                    self.validate_name(moth_name, name_start, IdentifierNamingKind::ValueLike);
                    self.annotations.push(ExtractedAnnotation {
                        kind: AnnotationKind::Const {
                            moth_name: moth_name.to_string(),
                            type_name: type_name.to_string(),
                        },
                        block_span,
                        directive_span,
                    });
                } else {
                    self.diagnostics.push(JsParserDiagnostic {
                        message: "`@moth.const` requires one flat Moth name followed by `U32`."
                            .to_string(),
                        span: directive_span,
                        kind: JsDiagnosticKind::InvalidConstant,
                    });
                }
            }
            "@moth.package" => {
                self.diagnostics.push(JsParserDiagnostic {
                    message: "`@moth.package` is not supported in Moth JS module comments."
                        .to_string(),
                    span: directive_span,
                    kind: JsDiagnosticKind::UnsupportedPackageTag,
                });
            }
            unknown => {
                self.diagnostics.push(JsParserDiagnostic {
                    message: format!(
                        "Unknown Moth JS annotation `{unknown}`. Supported annotations are `@moth.opaque`, `@moth.sig` and `@moth.const`."
                    ),
                    span: directive_span,
                    kind: JsDiagnosticKind::UnknownMothDirective,
                });
            }
        }
    }

    /// Validate the authored Moth name, not the independent JavaScript export name.
    fn validate_name(&mut self, name: &str, name_start: usize, category: IdentifierNamingKind) {
        if let Some(error) = check_annotation_name(name, category) {
            self.diagnostics.push(JsParserDiagnostic {
                message: String::new(),
                span: JsSourceSpan::range(name_start, name_start + name.len()),
                kind: error.into(),
            });
        }
    }
}

fn annotation_name_start(line: &str, directive_len: usize, directive_span: &JsSourceSpan) -> usize {
    let remainder = line[directive_len..].trim_start();
    directive_span.byte_start + (line.len() - remainder.len())
}
