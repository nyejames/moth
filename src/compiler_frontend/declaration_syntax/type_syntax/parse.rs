//! Type-annotation parsing for declaration and signature syntax.
//!
//! WHAT: converts token streams into unresolved parsed type references, including narrow
//!      fixed-capacity collection syntax using integer literals or bare constant names.
//! WHY: parsing stays separate from semantic type resolution so header and AST
//!      callers can share syntax without rebuilding type-environment policy here.

use super::*;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::{
    CommonSyntaxMistakeReason, DiagnosticToken, GenericApplicationErrorReason,
    InvalidTypeAnnotationReason,
};
use crate::compiler_frontend::datatypes::parsed::ParsedCollectionCapacity;
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::DeclarationCursor;
use crate::compiler_frontend::numeric_text::parse::materialize_fixed_scalar;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::syntax_errors::expression_position::map_arrow_spacing_error;
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenPayloadOrigin, TokenRange, TokenRangeError,
    TokenRef, TokenTag, TokenViewError,
};
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use moth_lexical::numeric::grammar::{NumericLiteralKind, NumericLiteralSign};

/// Two-lane result for type-annotation parsing.
///
/// WHAT: carries authored-source diagnostics separately from internal compiler-state failures.
/// WHY: type parsing otherwise carries the large diagnostic value through every
///      successful declaration and signature parse, and infrastructure failures must abort
///      through the typed lane instead of becoming source diagnostics.
type TypeParseResult<T> = Result<T, HeaderParseFailure>;
/// A checked range over the source-owned tokens inside a bracket type.
#[derive(Clone, Copy)]
struct TypeTokenWindow<'a> {
    source: &'a SourceTokens,
    range: TokenRange,
    payload_origin: Option<TokenPayloadOrigin<'a>>,
    line_breaks: TypeLineBreaks,
}

impl<'a> TypeTokenWindow<'a> {
    fn new(
        source: &'a SourceTokens,
        range: TokenRange,
        payload_origin: Option<TokenPayloadOrigin<'a>>,
        line_breaks: TypeLineBreaks,
    ) -> Result<Self, TokenRangeError> {
        let mut window = Self {
            source,
            range: TokenRange::try_new_for(source, range.start(), range.end())?,
            payload_origin,
            line_breaks,
        };
        let start = window.skip_newlines_from(0);
        let mut end = window.len();
        if line_breaks == TypeLineBreaks::Whitespace {
            while end > start && window.token_tag_at(end - 1) == Some(TokenTag::NEWLINE) {
                end -= 1;
            }
        }
        if start != 0 || end != window.len() {
            window.range =
                window
                    .range_between(start, end)
                    .ok_or(TokenRangeError::OutOfBounds {
                        start: start as u32,
                        end: end as u32,
                        len: window.len(),
                    })?;
        }
        Ok(window)
    }

    fn len(self) -> usize {
        self.range.len() as usize
    }

    fn is_empty(self) -> bool {
        self.range.is_empty()
    }

    fn get(self, index: usize) -> Option<TokenRef<'a>> {
        let absolute = self.range.start().index().checked_add(index)?;
        if absolute >= self.range.end().index() {
            return None;
        }
        self.source
            .token(TokenIndex::try_from_index(absolute)?)
            .ok()
    }

    fn skip_newlines_from(self, mut index: usize) -> usize {
        if self.line_breaks == TypeLineBreaks::Whitespace {
            while self.token_tag_at(index) == Some(TokenTag::NEWLINE) {
                index += 1;
            }
        }
        index
    }

    fn diagnostic_token_from_ref(
        self,
        token: TokenRef<'a>,
        destination: &mut StringTable,
    ) -> Result<DiagnosticToken, TokenViewError> {
        DiagnosticToken::try_from_token_ref_in(
            token,
            self.payload_origin.map(|origin| origin.strings),
            destination,
        )
    }

    fn token_tag_at(self, index: usize) -> Option<TokenTag> {
        self.get(index).map(TokenRef::tag)
    }

    fn token_string_id_in(
        self,
        index: usize,
        destination: &mut StringTable,
    ) -> Result<Option<StringId>, InfrastructureFailure> {
        let Some(token) = self.get(index) else {
            return Ok(None);
        };
        let Some(id) = token.string_id() else {
            return Ok(None);
        };
        let Some(origin) = self.payload_origin else {
            return Ok(Some(id));
        };
        let spelling = origin.strings.try_resolve(id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("donor string handle {id:?} is outside its issuing frozen table"),
            )
        })?;
        Ok(Some(destination.intern(spelling)))
    }

    fn token_span_at(self, index: usize) -> Option<SourceSpan> {
        self.get(index).map(TokenRef::source_span)
    }

    fn range_between(self, start: usize, end: usize) -> Option<TokenRange> {
        if start > end || end > self.len() {
            return None;
        }
        let absolute_start = self.range.start().index().checked_add(start)?;
        let absolute_end = self.range.start().index().checked_add(end)?;
        let token_start = TokenIndex::try_from_index(absolute_start)?;
        let token_end = TokenIndex::try_from_index(absolute_end)?;
        TokenRange::try_new_for(self.source, token_start, token_end).ok()
    }

    fn subrange(self, start: usize, end: usize) -> Option<Self> {
        Self::new(
            self.source,
            self.range_between(start, end)?,
            self.payload_origin,
            self.line_breaks,
        )
        .ok()
    }

    fn cursor(self) -> Result<TokenCursor<'a>, TokenRangeError> {
        TokenCursor::new(self.source, self.range)
    }
}

// -------------------------
//  Type annotation parsing
// -------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TypeLineBreaks {
    Significant,
    Whitespace,
}

impl TypeLineBreaks {
    fn skip_whitespace(self, token_stream: &mut DeclarationCursor<'_>) {
        if self == Self::Whitespace {
            token_stream.skip_newlines();
        }
    }
}

/// Canonical declaration/type parser core. Callers must hand off a short-lived bounded cursor.
pub(crate) fn parse_type_annotation_cursor(
    token_stream: &mut DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    line_breaks: TypeLineBreaks,
) -> TypeParseResult<ParsedTypeRef> {
    // Only ordinary declaration targets may omit a type. Every signature and alias context
    // requires its annotation, so an omitted type is rejected at the authored token.
    if matches!(context, TypeAnnotationContext::DeclarationTarget)
        && matches!(
            token_stream.current_tag(),
            TokenTag::ASSIGN | TokenTag::NEWLINE | TokenTag::COMMA
        )
    {
        return Ok(ParsedTypeRef::Inferred);
    }

    parse_required_type(token_stream, context, string_table, line_breaks, false)
}

/// Custom Type fields may be followed by an inline declaration rather than another type argument.
pub(crate) fn parse_field_type_annotation_cursor(
    token_stream: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
) -> TypeParseResult<ParsedTypeRef> {
    parse_required_type(
        token_stream,
        TypeAnnotationContext::SignatureParameter,
        string_table,
        TypeLineBreaks::Whitespace,
        true,
    )
}

fn parse_required_type(
    token_stream: &mut DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    line_breaks: TypeLineBreaks,
    inline_fields: bool,
) -> TypeParseResult<ParsedTypeRef> {
    line_breaks.skip_whitespace(token_stream);
    let parsed_atom = parse_type_atom(token_stream, context, string_table, line_breaks)?;
    line_breaks.skip_whitespace(token_stream);
    let with_generic_arguments = parse_generic_arguments(
        token_stream,
        parsed_atom,
        context,
        string_table,
        line_breaks,
        inline_fields,
    )?;
    parse_optional_type_suffix(token_stream, with_generic_arguments, context)
}

fn parse_type_atom(
    token_stream: &mut DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    line_breaks: TypeLineBreaks,
) -> TypeParseResult<ParsedTypeRef> {
    let span = current_source_span(token_stream);

    // Explicit-width builtin scalars and `Byte` are keyword spellings with one token tag each,
    // so they reuse the builtin-scalar branch instead of growing one parser arm per type.
    if let Some(scalar) = fixed_scalar_for_builtin_type_tag(token_stream.current_tag()) {
        token_stream.advance();
        return Ok(ParsedTypeRef::BuiltinFixedScalar { scalar, span });
    }

    match token_stream.current_tag() {
        TokenTag::DATATYPE_BOOL => {
            token_stream.advance();
            Ok(ParsedTypeRef::BuiltinBool { span })
        }

        TokenTag::DATATYPE_CHAR => {
            token_stream.advance();
            Ok(ParsedTypeRef::BuiltinChar { span })
        }

        TokenTag::DATATYPE_NONE => Err(HeaderParseFailure::Diagnostic(
            names_declarations::invalid_type_annotation(
                context,
                InvalidTypeAnnotationReason::NoneNotAllowed,
                current_source_span(token_stream),
            ),
        )),

        TokenTag::MUST | TokenTag::TRAIT_THIS => {
            if token_stream.current_tag() == TokenTag::TRAIT_THIS {
                match context {
                    TypeAnnotationContext::TraitRequirement => {
                        token_stream.advance();
                        return Ok(ParsedTypeRef::This { span });
                    }
                    TypeAnnotationContext::TraitField => {
                        return Err(names_declarations::invalid_type_annotation(
                            context,
                            InvalidTypeAnnotationReason::TraitThisInField,
                            span,
                        )
                        .into());
                    }
                    _ => {}
                }
            }
            let _keyword = reserved_trait_keyword_or_dispatch_mismatch_for_tag(
                token_stream.current_tag(),
                CompilerStage::HeaderParsing,
                "type annotation parsing",
            )?;

            Err(HeaderParseFailure::Diagnostic(
                names_declarations::invalid_type_annotation(
                    context,
                    InvalidTypeAnnotationReason::ReservedTraitKeyword,
                    current_source_span(token_stream),
                ),
            ))
        }

        TokenTag::TEMPLATE_HEAD => {
            parse_bracket_type(token_stream, context, string_table, line_breaks)
        }

        TokenTag::AS => Err(HeaderParseFailure::Diagnostic(
            names_declarations::invalid_type_annotation(
                context,
                InvalidTypeAnnotationReason::AsNotValidHere,
                current_source_span(token_stream),
            ),
        )),
        TokenTag::TYPE => Err(HeaderParseFailure::Diagnostic(type_keyword_deferred_error(
            token_stream,
            context,
        ))),
        TokenTag::OF => {
            let found = current_diagnostic_token(token_stream, string_table)?;
            Err(HeaderParseFailure::Diagnostic(
                token_lexical::unexpected_token_from_tag(found, current_source_span(token_stream)),
            ))
        }
        TokenTag::SYMBOL => {
            let type_name = token_stream
                .current_string_id_in(string_table)
                .map_err(HeaderParseFailure::Infrastructure)?
                .ok_or_else(|| {
                    HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        "symbol token is missing its string payload",
                    ))
                })?;
            token_stream.advance();

            // Bare `Dec`/`Dec0`..`Dec256` spellings are builtin scaled-integer types,
            // not named types. Invalid numeric suffixes (`Dec01`, `Dec257`, `DecX`)
            // stay named so type resolution reports the familiar unknown-type diagnostic.
            if let Some(scale) = NumberScale::from_name(string_table.resolve(type_name)) {
                return Ok(ParsedTypeRef::BuiltinNumber { scale, span });
            }

            // Check for namespace-qualified type syntax: `Namespace.Type` or
            // `Namespace.Child.Type`. Collect all `Symbol . Symbol` segments into a
            // single qualified path while preserving bare single-symbol types.
            line_breaks.skip_whitespace(token_stream);
            if token_stream.current_tag() == TokenTag::DOT {
                let mut path = vec![type_name];

                while token_stream.current_tag() == TokenTag::DOT {
                    let trailing_dot_span = current_source_span(token_stream);
                    token_stream.advance(); // consume '.'
                    line_breaks.skip_whitespace(token_stream);

                    if token_stream.current_tag() == TokenTag::SYMBOL {
                        let member_name = token_stream
                            .current_string_id_in(string_table)
                            .map_err(HeaderParseFailure::Infrastructure)?
                            .ok_or_else(|| {
                                HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                                    CompilerStage::HeaderParsing,
                                    "symbol token is missing its string payload",
                                ))
                            })?;
                        path.push(member_name);
                        token_stream.advance();
                        line_breaks.skip_whitespace(token_stream);
                    } else {
                        let span = current_source_span(token_stream).or(trailing_dot_span);
                        let found = current_diagnostic_token(token_stream, string_table)?;
                        return Err(HeaderParseFailure::Diagnostic(
                            names_declarations::invalid_type_annotation(
                                context,
                                InvalidTypeAnnotationReason::ExpectedTypeAnnotation { found },
                                span,
                            ),
                        ));
                    }
                }

                return Ok(ParsedTypeRef::Qualified {
                    path,
                    span,
                    local_binding: None,
                });
            }

            Ok(ParsedTypeRef::Named {
                name: type_name,
                span,
                local_binding: None,
            })
        }
        TokenTag::COLON if matches!(context, TypeAnnotationContext::DeclarationTarget) => Err(
            HeaderParseFailure::Diagnostic(names_declarations::invalid_type_annotation(
                context,
                InvalidTypeAnnotationReason::UnexpectedColon,
                current_source_span(token_stream),
            )),
        ),
        other
            if matches!(context, TypeAnnotationContext::DeclarationTarget)
                && matches!(
                    other,
                    TokenTag::DOT
                        | TokenTag::ADD_ASSIGN
                        | TokenTag::SUBTRACT_ASSIGN
                        | TokenTag::DIVIDE_ASSIGN
                        | TokenTag::INT_DIVIDE_ASSIGN
                        | TokenTag::MULTIPLY_ASSIGN
                ) =>
        {
            let found = current_diagnostic_token(token_stream, string_table)?;
            Err(HeaderParseFailure::Diagnostic(
                names_declarations::invalid_type_annotation(
                    context,
                    InvalidTypeAnnotationReason::InvalidTokenAfterName { token: found },
                    current_source_span(token_stream),
                ),
            ))
        }
        _ => {
            let span = current_source_span(token_stream);
            let Some(token) = token_stream.canonical_cursor().current() else {
                return Err(HeaderParseFailure::Diagnostic(
                    token_lexical::unexpected_end_of_file(None, span),
                ));
            };
            let found = token_stream
                .diagnostic_token_from_ref(token, string_table)
                .map_err(|error| {
                    HeaderParseFailure::Infrastructure(
                        InfrastructureFailure::malformed_token_projection(
                            "type annotation diagnostic projection",
                            error,
                        ),
                    )
                })?;
            Err(HeaderParseFailure::Diagnostic(
                names_declarations::invalid_type_annotation(
                    context,
                    InvalidTypeAnnotationReason::ExpectedTypeAnnotation { found },
                    span,
                ),
            ))
        }
    }
}

/// The lexer shares bracket tokens between templates and types. Only a `->` at
/// this bracket level selects a map, so nested maps remain valid collection elements.
fn parse_bracket_type(
    token_stream: &mut DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    line_breaks: TypeLineBreaks,
) -> TypeParseResult<ParsedTypeRef> {
    let span = current_source_span(token_stream);
    token_stream.advance();
    let inner_range = collect_bracket_type_inner_range(token_stream)?;
    let source_tokens = token_stream.canonical_cursor().source_tokens();
    let inner = TypeTokenWindow::new(
        source_tokens,
        inner_range,
        token_stream.payload_origin(),
        line_breaks,
    )
    .map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("collection type inner range was invalid: {error:?}"),
        ))
    })?;
    if inner.is_empty() {
        let closing_span = current_source_span(token_stream);
        token_stream.advance();
        let found = DiagnosticToken::from_static_tag(TokenTag::TEMPLATE_CLOSE);
        return Err(HeaderParseFailure::Diagnostic(
            names_declarations::invalid_type_annotation(
                context,
                InvalidTypeAnnotationReason::ExpectedTypeAnnotation { found },
                closing_span,
            ),
        ));
    }
    token_stream.advance();

    match scan_map_arrows(inner) {
        MapArrowScan::None => {}
        MapArrowScan::One { index, arrow } => {
            return parse_map_type_from_inner_window(
                inner,
                index,
                arrow,
                context,
                string_table,
                span,
            );
        }
        MapArrowScan::Multiple => {
            return Err(HeaderParseFailure::Diagnostic(
                calls_data::invalid_map_type(InvalidMapTypeReason::MultipleMapSeparators, span),
            ));
        }
        MapArrowScan::Equals(equals) => {
            return Err(HeaderParseFailure::Diagnostic(
                token_lexical::common_syntax_mistake(
                    CommonSyntaxMistakeReason::MapEqualsSeparator,
                    Some(equals),
                ),
            ));
        }
    }

    if inner.len() == 1 && inner.token_tag_at(0) == Some(TokenTag::NUMERIC_LITERAL) {
        return Err(HeaderParseFailure::Diagnostic(
            calls_data::invalid_collection_type(
                InvalidCollectionTypeReason::ShorthandCapacityNotAllowed,
                span,
            ),
        ));
    }

    // Keep a brace after a named capacity in the element slot so the error points at the brace.
    let after_first = inner.skip_newlines_from(1);
    let (element_tokens, fixed_capacity) = if starts_capacity_prefix(inner)
        || (inner.token_tag_at(0) == Some(TokenTag::SYMBOL)
            && inner.token_tag_at(after_first) == Some(TokenTag::OPEN_CURLY))
    {
        if inner
            .token_tag_at(after_first)
            .is_some_and(capacity_expression_continues)
        {
            return Err(invalid_capacity_expression(inner.token_span_at(0)));
        }
        let capacity = parsed_capacity(inner, string_table)?;
        let element = inner
            .subrange(after_first, inner.len())
            .expect("capacity has a following token");
        (element, Some(capacity))
    } else {
        (inner, None)
    };

    let parsed = parse_type_slice(element_tokens, context, string_table)?;
    if let Some(extra) = parsed.next_token {
        if fixed_capacity.is_none()
            && inner.token_tag_at(0) == Some(TokenTag::SYMBOL)
            && (capacity_expression_continues(extra.tag())
                || (matches!(parsed.parsed_type, ParsedTypeRef::Qualified { .. })
                    && token_can_start_type_atom(extra.tag())))
        {
            return Err(invalid_capacity_expression(inner.token_span_at(0)));
        }
        return Err(unexpected_type_slice_token(
            element_tokens,
            extra,
            string_table,
        ));
    }

    let element = parsed.parsed_type;
    reject_trait_this_composition(&element, context, span)?;
    Ok(ParsedTypeRef::Collection {
        element: Box::new(element),
        span,
        fixed_capacity,
    })
}

fn starts_capacity_prefix(tokens: TypeTokenWindow<'_>) -> bool {
    tokens.token_tag_at(0) == Some(TokenTag::NUMERIC_LITERAL)
        || (tokens.token_tag_at(0) == Some(TokenTag::SYMBOL)
            && tokens
                .token_tag_at(tokens.skip_newlines_from(1))
                .is_some_and(token_can_start_type_atom))
}

fn capacity_expression_continues(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::ADD
            | TokenTag::SUBTRACT
            | TokenTag::MULTIPLY
            | TokenTag::DIVIDE
            | TokenTag::MODULUS
            | TokenTag::INT_DIVIDE
            | TokenTag::EXPONENT
            | TokenTag::OPEN_PARENTHESIS
            | TokenTag::DOT
    )
}

fn invalid_capacity_expression(span: Option<SourceSpan>) -> HeaderParseFailure {
    HeaderParseFailure::Diagnostic(calls_data::invalid_collection_type(
        InvalidCollectionTypeReason::CapacityNotConstant,
        span,
    ))
}

/// Bound recursive type parsing so it cannot consume tokens after the matching `]`.
fn collect_bracket_type_inner_range(
    token_stream: &mut DeclarationCursor<'_>,
) -> TypeParseResult<TokenRange> {
    let start = token_stream.canonical_cursor().position();
    let mut bracket_depth = 0usize;

    loop {
        match token_stream.current_tag() {
            TokenTag::TEMPLATE_CLOSE if bracket_depth == 0 => {
                let end = token_stream.canonical_cursor().position();
                return TokenRange::try_new_for(
                    token_stream.canonical_cursor().source_tokens(),
                    start,
                    end,
                )
                .map_err(|error| {
                    HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(CompilerStage::HeaderParsing, format!(
                        "collection type inner range exceeded its source owner: {error:?}",
                    )))
                });
            }
            TokenTag::TEMPLATE_CLOSE => {
                bracket_depth = bracket_depth.saturating_sub(1);
                token_stream.advance();
            }
            TokenTag::TEMPLATE_HEAD => {
                bracket_depth = bracket_depth.saturating_add(1);
                token_stream.advance();
            }
            TokenTag::EOF => {
                return Err(HeaderParseFailure::Diagnostic(
                    token_lexical::expected_token_from_projections(
                        DiagnosticToken::from_static_tag(TokenTag::TEMPLATE_CLOSE),
                        Some(DiagnosticToken::from_static_tag(TokenTag::EOF)),
                        current_source_span(token_stream),
                    ),
                ));
            }
            _ => token_stream.advance(),
        }
    }
}

/// Header parsing materialises a literal at `I64` so semantic resolution can
/// apply the positive `I32` bound and check the value and type of named constants.
fn parsed_capacity(
    tokens: TypeTokenWindow<'_>,
    string_table: &mut StringTable,
) -> TypeParseResult<ParsedCollectionCapacity> {
    let token_span = tokens.token_span_at(0);
    match tokens.token_tag_at(0) {
        Some(TokenTag::NUMERIC_LITERAL) => {
            let token = tokens.get(0).ok_or_else(|| {
                HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "capacity token payload is invalid",
                ))
            })?;
            let numeric = match tokens.payload_origin {
                Some(origin) => token.numeric_literal_in(origin.strings, string_table),
                None => token.numeric_literal().map(|literal| literal.cloned()),
            }
            .map_err(|error| {
                HeaderParseFailure::Infrastructure(
                    InfrastructureFailure::malformed_token_projection(
                        "collection capacity numeric payload",
                        error,
                    ),
                )
            })?
            .ok_or_else(|| {
                HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "capacity token payload is invalid",
                ))
            })?;

            if numeric.kind != NumericLiteralKind::WholeNumber {
                return Err(HeaderParseFailure::Diagnostic(
                    calls_data::invalid_collection_type(
                        InvalidCollectionTypeReason::CapacityNotInt,
                        token_span,
                    ),
                ));
            }

            let value =
                materialize_fixed_scalar(&numeric, numeric.sign, FixedScalar::I64, string_table)
                    .map_err(|reason| {
                        HeaderParseFailure::Diagnostic(token_lexical::invalid_number_literal(
                            numeric.source_text,
                            reason,
                            token_span,
                        ))
                    })?
                    .as_i64()
                    .ok_or_else(|| {
                        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                            CompilerStage::HeaderParsing,
                            "capacity literal must materialise as a signed I64 carrier",
                        ))
                    })?;

            if numeric.sign == NumericLiteralSign::Negative {
                return Err(HeaderParseFailure::Diagnostic(
                    calls_data::invalid_collection_type(
                        InvalidCollectionTypeReason::NegativeCapacity,
                        token_span,
                    ),
                ));
            }

            Ok(ParsedCollectionCapacity::Literal {
                value,
                span: token_span,
            })
        }
        Some(TokenTag::SYMBOL) => {
            let Some(name) = tokens
                .token_string_id_in(0, string_table)
                .map_err(HeaderParseFailure::Infrastructure)?
            else {
                return Err(HeaderParseFailure::Infrastructure(
                    InfrastructureFailure::internal(
                        CompilerStage::HeaderParsing,
                        "symbol token is missing its string payload",
                    ),
                ));
            };
            Ok(ParsedCollectionCapacity::BareConstant {
                name,
                span: token_span,
                local_binding: None,
            })
        }
        _ => Err(invalid_capacity_expression(token_span)),
    }
}

// -------------------------
//  Map type parsing helpers
// -------------------------

enum MapArrowScan<'a> {
    None,
    One {
        index: usize,
        arrow: TokenRef<'a>,
    },
    Multiple,
    /// A direct `=` is never valid in a bracket type.
    Equals(SourceSpan),
}

/// Ignore separators inside nested types and malformed parenthesised or braced fragments.
fn scan_map_arrows(tokens: TypeTokenWindow<'_>) -> MapArrowScan<'_> {
    let mut depth = 0usize;
    let mut scan = MapArrowScan::None;
    for index in 0..tokens.len() {
        let Some(token) = tokens.get(index) else {
            continue;
        };
        match token.tag() {
            TokenTag::TEMPLATE_HEAD | TokenTag::OPEN_CURLY | TokenTag::OPEN_PARENTHESIS => {
                depth += 1
            }
            TokenTag::TEMPLATE_CLOSE | TokenTag::CLOSE_CURLY | TokenTag::CLOSE_PARENTHESIS => {
                depth = depth.saturating_sub(1);
            }
            TokenTag::ASSIGN if depth == 0 => return MapArrowScan::Equals(token.source_span()),
            TokenTag::ARROW if depth == 0 => {
                scan = match scan {
                    MapArrowScan::None => MapArrowScan::One {
                        index,
                        arrow: token,
                    },
                    _ => MapArrowScan::Multiple,
                };
            }
            _ => {}
        }
    }

    scan
}

/// Parse a map type from the canonical range between `[` and `]`.
fn parse_map_type_from_inner_window(
    inner: TypeTokenWindow<'_>,
    arrow_index: usize,
    arrow: TokenRef<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
) -> TypeParseResult<ParsedTypeRef> {
    let key_tokens = inner
        .subrange(0, arrow_index)
        .expect("map key range is bounded by its separator");
    let value_tokens = inner
        .subrange(arrow_index + 1, inner.len())
        .expect("map value range is bounded by its separator");

    if key_tokens.is_empty() {
        return Err(HeaderParseFailure::Diagnostic(
            calls_data::invalid_map_type(InvalidMapTypeReason::EmptyMapKeyType, span),
        ));
    }

    if value_tokens.is_empty() {
        return Err(HeaderParseFailure::Diagnostic(
            calls_data::invalid_map_type(InvalidMapTypeReason::EmptyMapValueType, span),
        ));
    }

    if let Some(error) = map_arrow_spacing_error(arrow) {
        return Err(HeaderParseFailure::Diagnostic(error));
    }

    let key = parse_map_side(key_tokens, context, string_table, span)?;
    let value = parse_map_side(value_tokens, context, string_table, span)?;

    reject_trait_this_composition(&key, context, span)?;
    reject_trait_this_composition(&value, context, span)?;

    Ok(ParsedTypeRef::Map {
        key: Box::new(key),
        value: Box::new(value),
        span,
    })
}

fn parse_map_side(
    tokens: TypeTokenWindow<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
) -> TypeParseResult<ParsedTypeRef> {
    if tokens.len() > 1 && starts_capacity_prefix(tokens) {
        return Err(HeaderParseFailure::Diagnostic(
            calls_data::invalid_map_type(InvalidMapTypeReason::FixedCapacityNotAllowed, span),
        ));
    }

    let parsed = parse_type_slice(tokens, context, string_table)?;
    if let Some(extra) = parsed.next_token {
        if matches!(
            extra.tag(),
            TokenTag::START_TEMPLATE_BODY | TokenTag::NUMERIC_LITERAL
        ) {
            return Err(HeaderParseFailure::Diagnostic(
                calls_data::invalid_map_type(InvalidMapTypeReason::FixedCapacityNotAllowed, span),
            ));
        }
        return Err(unexpected_type_slice_token(tokens, extra, string_table));
    }
    Ok(parsed.parsed_type)
}

fn unexpected_type_slice_token(
    tokens: TypeTokenWindow<'_>,
    extra: TokenRef<'_>,
    string_table: &mut StringTable,
) -> HeaderParseFailure {
    match tokens.diagnostic_token_from_ref(extra, string_table) {
        Ok(found) => {
            HeaderParseFailure::Diagnostic(token_lexical::expected_token_from_projections(
                DiagnosticToken::from_static_tag(TokenTag::TEMPLATE_CLOSE),
                Some(found),
                Some(extra.source_span()),
            ))
        }
        Err(error) => HeaderParseFailure::Infrastructure(
            InfrastructureFailure::malformed_token_projection("bracket type trailing token", error),
        ),
    }
}

struct ParsedTypeSlice<'a> {
    parsed_type: ParsedTypeRef,
    next_token: Option<TokenRef<'a>>,
}

/// Parse a bounded canonical range as a type annotation.
fn parse_type_slice<'a>(
    tokens: TypeTokenWindow<'a>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
) -> TypeParseResult<ParsedTypeSlice<'a>> {
    let cursor = tokens.cursor().map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("type slice range was invalid: {error:?}",),
        ))
    })?;
    let mut stream = DeclarationCursor::new(cursor).with_payload_origin(tokens.payload_origin);
    let parsed_type = parse_required_type(
        &mut stream,
        context,
        string_table,
        tokens.line_breaks,
        false,
    )?;
    tokens.line_breaks.skip_whitespace(&mut stream);
    let next_token = stream
        .canonical_cursor()
        .current()
        .filter(|_| stream.current_tag() != TokenTag::EOF);

    Ok(ParsedTypeSlice {
        parsed_type,
        next_token,
    })
}

fn parse_generic_arguments(
    token_stream: &mut DeclarationCursor<'_>,
    parsed_type: ParsedTypeRef,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    line_breaks: TypeLineBreaks,
    inline_fields: bool,
) -> TypeParseResult<ParsedTypeRef> {
    let span = current_source_span(token_stream);

    if token_stream.current_tag() != TokenTag::OF {
        return Ok(parsed_type);
    }

    match parsed_type {
        ParsedTypeRef::This { .. } => {
            return Err(HeaderParseFailure::Diagnostic(
                trait_this_composition_error(context, current_source_span(token_stream)),
            ));
        }
        ParsedTypeRef::Named { .. } => {}
        // Qualified paths such as `io.input.Input` are concrete type references,
        // not generic bases. Generic application on them is unsupported because no resolved
        // generic base policy exists, so these paths fall through to the `OnNonNamedType` error.
        _ => {
            return Err(HeaderParseFailure::Diagnostic(
                generics_traits_api::invalid_generic_application(
                    GenericApplicationErrorReason::OnNonNamedType,
                    current_source_span(token_stream),
                ),
            ));
        }
    };

    token_stream.advance();
    line_breaks.skip_whitespace(token_stream);

    let mut arguments = Vec::new();
    loop {
        if generic_argument_list_is_finished(token_stream.current_tag()) {
            if arguments.is_empty() {
                return Err(HeaderParseFailure::Diagnostic(
                    generics_traits_api::invalid_generic_application(
                        GenericApplicationErrorReason::EmptyArgumentList,
                        current_source_span(token_stream),
                    ),
                ));
            }
            break;
        }

        let argument =
            parse_generic_type_argument(token_stream, context, string_table, line_breaks)?;
        arguments.push(argument);
        line_breaks.skip_whitespace(token_stream);

        match token_stream.current_tag() {
            TokenTag::COMMA
                if comma_separates_signature_member(
                    token_stream,
                    context,
                    line_breaks,
                    inline_fields,
                ) =>
            {
                break;
            }
            TokenTag::COMMA => {
                token_stream.advance();
                line_breaks.skip_whitespace(token_stream);
                if generic_argument_list_is_finished(token_stream.current_tag()) {
                    return Err(HeaderParseFailure::Diagnostic(
                        generics_traits_api::invalid_generic_application(
                            GenericApplicationErrorReason::MissingArgumentAfterComma,
                            current_source_span(token_stream),
                        ),
                    ));
                }
            }
            token if generic_argument_list_is_finished(token) => break,
            TokenTag::OF => {
                return Err(HeaderParseFailure::Diagnostic(
                    nested_generic_application_error(current_source_span(token_stream)),
                ));
            }
            _other => {
                let span = current_source_span(token_stream);
                let found = current_diagnostic_token(token_stream, string_table)?;
                return Err(HeaderParseFailure::Diagnostic(
                    token_lexical::unexpected_token_from_tag(found, span),
                ));
            }
        }
    }

    Ok(ParsedTypeRef::Applied {
        base: Box::new(parsed_type),
        arguments,
        span,
    })
}

/// Leave outer commas with their signature owner. A name followed by a type starts another
/// member, but a lone named type or qualified path can still be a generic argument.
fn comma_separates_signature_member(
    token_stream: &DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    line_breaks: TypeLineBreaks,
    inline_fields: bool,
) -> bool {
    if !matches!(
        context,
        TypeAnnotationContext::SignatureParameter
            | TypeAnnotationContext::SignatureReturn
            | TypeAnnotationContext::TraitRequirement
            | TypeAnnotationContext::TraitField
    ) {
        return false;
    }

    let mut following = token_stream.canonical_cursor();
    following.advance();
    while following
        .current()
        .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
    {
        following.advance();
    }
    let next = following.current().map(TokenRef::tag);
    if next == Some(TokenTag::MUST) {
        return true;
    }
    let immediately_before_callable_end = line_breaks == TypeLineBreaks::Whitespace
        && matches!(
            next,
            Some(
                TokenTag::ARROW
                    | TokenTag::COLON
                    | TokenTag::CLOSE_CURLY
                    | TokenTag::CLOSE_PARENTHESIS
            )
        );
    if context == TypeAnnotationContext::SignatureReturn || immediately_before_callable_end {
        return immediately_before_callable_end;
    }

    match next {
        Some(TokenTag::TYPE_PARAMETER_BRACKET | TokenTag::THIS) => return true,
        Some(TokenTag::OPEN_PARENTHESIS) if line_breaks == TypeLineBreaks::Whitespace => {
            return true;
        }
        Some(TokenTag::SYMBOL) => {}
        _ => return false,
    }

    following.advance();
    while following
        .current()
        .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
    {
        following.advance();
    }
    let Some(next) = following.current().map(TokenRef::tag) else {
        return false;
    };
    // Only field lists admit inline declarations. Use the shared structural classifier
    // to distinguish their contents from a grouped default on the final type argument.
    if next == TokenTag::ASSIGN && inline_fields {
        following.advance();
        while following
            .current()
            .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
        {
            following.advance();
        }
        if following.current().map(TokenRef::tag) != Some(TokenTag::OPEN_PARENTHESIS) {
            return false;
        }
        following.advance();
        return crate::compiler_frontend::headers::starts_custom_members(following, true);
    }
    // Leave a braced head with the member parser, not the preceding generic application.
    next == TokenTag::OPEN_CURLY || token_can_start_type_specification(next)
}

/// Recognise type starts for generic comma disambiguation and declaration dispatch.
/// Declaration dispatch also accepts `~` and `#` markers before the type itself.
pub(crate) fn token_can_start_type_specification(tag: TokenTag) -> bool {
    token_can_start_type_atom(tag) || matches!(tag, TokenTag::MUTABLE | TokenTag::HASH)
}

pub(crate) fn token_can_start_type_atom(tag: TokenTag) -> bool {
    tag.is_builtin_scalar_type_name()
        || matches!(
            tag,
            TokenTag::SYMBOL | TokenTag::TEMPLATE_HEAD | TokenTag::TRAIT_THIS
        )
}

fn parse_generic_type_argument(
    token_stream: &mut DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    line_breaks: TypeLineBreaks,
) -> TypeParseResult<ParsedTypeRef> {
    let argument_span = current_source_span(token_stream);
    let parsed_argument = parse_type_atom(token_stream, context, string_table, line_breaks)?;
    line_breaks.skip_whitespace(token_stream);
    reject_trait_this_composition(&parsed_argument, context, argument_span)?;

    if token_stream.current_tag() == TokenTag::OF {
        return Err(HeaderParseFailure::Diagnostic(
            nested_generic_application_error(current_source_span(token_stream)),
        ));
    }

    Ok(parsed_argument)
}
/// Decide whether a token terminates the generic argument list.
///
/// WHAT: lists the tags that cannot start a generic argument and therefore signal
///      the end of the `of <...>` application.
/// WHY: shared predicate so both the comma-after-argument check and the main loop use the
///      same boundary definition.
fn generic_argument_list_is_finished(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::ASSIGN
            | TokenTag::NEWLINE
            | TokenTag::COLON
            | TokenTag::ARROW
            | TokenTag::CLOSE_CURLY
            | TokenTag::CLOSE_PARENTHESIS
            | TokenTag::TYPE_PARAMETER_BRACKET
            | TokenTag::TEMPLATE_CLOSE
            | TokenTag::BANG
            | TokenTag::QUESTION_MARK
            | TokenTag::EOF
            | TokenTag::END
            | TokenTag::MUST
            | TokenTag::NUMERIC_LITERAL
    )
}

fn nested_generic_application_error(span: Option<SourceSpan>) -> DiagnosticDraft {
    generics_traits_api::invalid_generic_application(
        GenericApplicationErrorReason::NestedApplication,
        span,
    )
}

fn parse_optional_type_suffix(
    token_stream: &mut DeclarationCursor<'_>,
    parsed_type: ParsedTypeRef,
    context: TypeAnnotationContext,
) -> TypeParseResult<ParsedTypeRef> {
    let span = current_source_span(token_stream);

    if token_stream.current_tag() != TokenTag::QUESTION_MARK {
        return Ok(parsed_type);
    }

    reject_trait_this_composition(&parsed_type, context, span)?;

    if matches!(parsed_type, ParsedTypeRef::Optional { .. }) {
        return Err(HeaderParseFailure::Diagnostic(
            names_declarations::invalid_type_annotation(
                context,
                InvalidTypeAnnotationReason::DuplicateOptional,
                current_source_span(token_stream),
            ),
        ));
    }

    token_stream.advance();
    if token_stream.current_tag() == TokenTag::QUESTION_MARK {
        return Err(HeaderParseFailure::Diagnostic(
            names_declarations::invalid_type_annotation(
                context,
                InvalidTypeAnnotationReason::DuplicateOptional,
                current_source_span(token_stream),
            ),
        ));
    }

    Ok(ParsedTypeRef::Optional {
        inner: Box::new(parsed_type),
        span,
    })
}

/// Recursively check whether a parsed type contains `This` anywhere in its structure.
fn parsed_type_contains_trait_this(parsed_type: &ParsedTypeRef) -> bool {
    match parsed_type {
        ParsedTypeRef::This { .. } => true,
        ParsedTypeRef::Applied {
            base, arguments, ..
        } => {
            parsed_type_contains_trait_this(base)
                || arguments.iter().any(parsed_type_contains_trait_this)
        }
        ParsedTypeRef::Collection { element, .. }
        | ParsedTypeRef::Optional { inner: element, .. } => {
            parsed_type_contains_trait_this(element)
        }
        _ => false,
    }
}

fn reject_trait_this_composition(
    parsed_type: &ParsedTypeRef,
    context: TypeAnnotationContext,
    span: Option<SourceSpan>,
) -> TypeParseResult<()> {
    if parsed_type_contains_trait_this(parsed_type) {
        return Err(HeaderParseFailure::Diagnostic(
            trait_this_composition_error(context, span),
        ));
    }
    Ok(())
}

fn trait_this_composition_error(
    context: TypeAnnotationContext,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    names_declarations::invalid_type_annotation(
        context,
        InvalidTypeAnnotationReason::TraitThisMustBeDirect,
        span,
    )
}

fn type_keyword_deferred_error(
    token_stream: &DeclarationCursor<'_>,
    context: TypeAnnotationContext,
) -> DiagnosticDraft {
    names_declarations::invalid_type_annotation(
        context,
        InvalidTypeAnnotationReason::ExpectedTypeAnnotation {
            found: DiagnosticToken::from_static_tag(TokenTag::TYPE),
        },
        current_source_span(token_stream),
    )
}

fn current_diagnostic_token(
    token_stream: &DeclarationCursor<'_>,
    string_table: &mut StringTable,
) -> TypeParseResult<DiagnosticToken> {
    match token_stream.current_diagnostic_token(string_table) {
        Ok(Some(token)) => Ok(token),
        Ok(None) => Ok(DiagnosticToken::from_static_tag(TokenTag::EOF)),
        Err(error) => Err(HeaderParseFailure::Infrastructure(
            InfrastructureFailure::malformed_token_projection(
                "type annotation diagnostic projection",
                error,
            ),
        )),
    }
}

fn current_source_span(token_stream: &DeclarationCursor<'_>) -> Option<SourceSpan> {
    token_stream.current_span()
}
