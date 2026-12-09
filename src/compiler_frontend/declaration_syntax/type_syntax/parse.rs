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
    DiagnosticToken, GenericApplicationErrorReason, InvalidParameterContractReason,
    InvalidTypeAnnotationReason, ParameterContractKind,
};
use crate::compiler_frontend::datatypes::parsed::ParsedCollectionCapacity;
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::DeclarationCursor;
use crate::compiler_frontend::numeric_text::parse::materialize_fixed_scalar;
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap, StringTable};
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
/// A borrowed, checked canonical window used for collection/map speculation.
///
/// The type parser never materialises a second owned token stream from a braced body. Every
/// speculative side and nested parse is a bounded range over the same source-owned arrays.
#[derive(Clone, Copy)]
struct TypeTokenWindow<'a> {
    source: &'a SourceTokens,
    range: TokenRange,
    payload_origin: Option<TokenPayloadOrigin<'a>>,
}

impl<'a> TypeTokenWindow<'a> {
    fn new(
        source: &'a SourceTokens,
        range: TokenRange,
        payload_origin: Option<TokenPayloadOrigin<'a>>,
    ) -> Result<Self, TokenRangeError> {
        source
            .full_range()
            .and_then(|_| TokenRange::try_new_for(source, range.start(), range.end()))
            .map(|range| Self {
                source,
                range,
                payload_origin,
            })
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

    fn subrange(self, start: usize, end: usize) -> Option<Self> {
        if start > end || end > self.len() {
            return None;
        }
        let absolute_start = self.range.start().index().checked_add(start)?;
        let absolute_end = self.range.start().index().checked_add(end)?;
        let token_start = TokenIndex::try_from_index(absolute_start)?;
        let token_end = TokenIndex::try_from_index(absolute_end)?;
        let range = TokenRange::try_new_for(self.source, token_start, token_end).ok()?;
        Self::new(self.source, range, self.payload_origin).ok()
    }

    fn cursor(self) -> Result<TokenCursor<'a>, TokenRangeError> {
        TokenCursor::new(self.source, self.range)
    }

    fn source_id(self) -> SourceId {
        self.range.source()
    }
}

// -------------------------
//  Type annotation parsing
// -------------------------

/// Canonical declaration/type parser core. Callers must hand off a short-lived bounded cursor.
pub(crate) fn parse_type_annotation_cursor(
    token_stream: &mut DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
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

    parse_required_type(token_stream, context, string_table)
}

fn parse_required_type(
    token_stream: &mut DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
) -> TypeParseResult<ParsedTypeRef> {
    parse_required_type_with_generic_application(token_stream, context, string_table, true)
}

fn parse_required_type_with_generic_application(
    token_stream: &mut DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    allow_generic_application: bool,
) -> TypeParseResult<ParsedTypeRef> {
    let parsed_atom = parse_type_atom(token_stream, context, string_table)?;

    parse_type_postfixes(
        token_stream,
        parsed_atom,
        context,
        string_table,
        allow_generic_application,
    )
}

fn parse_type_atom(
    token_stream: &mut DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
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

        TokenTag::DATATYPE_STRING => {
            token_stream.advance();
            Ok(ParsedTypeRef::BuiltinString { span })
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
            if matches!(context, TypeAnnotationContext::TraitRequirement)
                && token_stream.current_tag() == TokenTag::TRAIT_THIS
            {
                token_stream.advance();
                return Ok(ParsedTypeRef::This { span });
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

        TokenTag::OPEN_CURLY => parse_collection_type(token_stream, context, string_table),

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
            if token_stream.current_tag() == TokenTag::DOT {
                let mut path = vec![type_name];

                while token_stream.current_tag() == TokenTag::DOT {
                    let trailing_dot_span = current_source_span(token_stream);
                    token_stream.advance(); // consume '.'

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

#[derive(Clone, Debug)]
pub(crate) enum ParsedParameterContractSyntax {
    Value,
    Wire,
    Route {
        input: Option<ParsedTypeRef>,
        output_span: Option<SourceSpan>,
    },
}

impl ParsedParameterContractSyntax {
    pub(crate) fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        if let Self::Route {
            input: Some(input), ..
        } = self
        {
            input.remap_string_ids(remap);
        }
    }

    pub(crate) fn kind(&self) -> Option<ParameterContractKind> {
        match self {
            Self::Value => None,
            Self::Wire => Some(ParameterContractKind::Wire),
            Self::Route { .. } => Some(ParameterContractKind::Route),
        }
    }
}

fn parameter_contract_kind_at_cursor(
    token_stream: &DeclarationCursor<'_>,
    string_table: &mut StringTable,
) -> TypeParseResult<Option<ParameterContractKind>> {
    if token_stream.current_tag() != TokenTag::SYMBOL {
        return Ok(None);
    }
    let Some(name) = token_stream
        .current_string_id_in(string_table)
        .map_err(HeaderParseFailure::Infrastructure)?
    else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "parameter contract head symbol has no string payload",
        )
        .into());
    };
    Ok(ParameterContractKind::from_spelling(
        string_table.resolve(name),
    ))
}

/// Parse an ordinary parameter annotation or the parameter-only `Wire`/`Route` contract form.
///
/// WHAT: dispatches the compiler-owned `of` heads before ordinary type parsing and retains the
///       ordinary value type separately from any route input.
/// WHY: generic application remains the existing ordinary type syntax; contracts are signature
///       metadata and must not become parsed or resolved types.
pub(crate) fn parse_parameter_contract_or_type_annotation_cursor(
    token_stream: &mut DeclarationCursor<'_>,
    parameter_name: Option<StringId>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
) -> TypeParseResult<(ParsedTypeRef, ParsedParameterContractSyntax)> {
    let Some(contract_kind) = parameter_contract_kind_at_cursor(token_stream, string_table)? else {
        return Ok((
            parse_type_annotation_cursor(token_stream, context, string_table)?,
            ParsedParameterContractSyntax::Value,
        ));
    };
    let head_span = current_source_span(token_stream);
    if parameter_name.is_some_and(|name| string_table.resolve(name) == "this") {
        return Err(HeaderParseFailure::Diagnostic(
            generics_traits_api::invalid_parameter_contract(
                InvalidParameterContractReason::ReceiverContract {
                    contract: contract_kind,
                },
                head_span,
            ),
        ));
    }

    token_stream.advance();
    if token_stream.current_tag() != TokenTag::OF {
        return Err(HeaderParseFailure::Diagnostic(
            generics_traits_api::invalid_parameter_contract(
                InvalidParameterContractReason::MissingSpecification {
                    contract: contract_kind,
                },
                head_span,
            ),
        ));
    }
    token_stream.advance();
    while token_stream.current_tag() == TokenTag::NEWLINE {
        token_stream.advance();
    }
    if missing_contract_type(token_stream.current_tag()) {
        return Err(HeaderParseFailure::Diagnostic(
            generics_traits_api::invalid_parameter_contract(
                InvalidParameterContractReason::MissingSpecification {
                    contract: contract_kind,
                },
                current_source_span(token_stream),
            ),
        ));
    }
    if let Some(inner) = parameter_contract_kind_at_cursor(token_stream, string_table)? {
        return Err(HeaderParseFailure::Diagnostic(
            generics_traits_api::invalid_parameter_contract(
                InvalidParameterContractReason::NestedContract {
                    outer: contract_kind,
                    inner,
                },
                current_source_span(token_stream),
            ),
        ));
    }

    let first_type_span = current_source_span(token_stream);
    let first_type = parse_type_annotation_cursor(token_stream, context, string_table)?;
    if matches!(first_type, ParsedTypeRef::Applied { .. }) {
        let application_span = match &first_type {
            ParsedTypeRef::Applied { span, .. } => *span,
            _ => first_type_span,
        };
        return Err(HeaderParseFailure::Diagnostic(
            generics_traits_api::invalid_generic_application(
                GenericApplicationErrorReason::NestedApplication,
                application_span,
            ),
        ));
    }

    match contract_kind {
        ParameterContractKind::Wire => {
            if token_stream.current_tag() == TokenTag::ARROW {
                return Err(HeaderParseFailure::Diagnostic(
                    generics_traits_api::invalid_parameter_contract(
                        InvalidParameterContractReason::WireArrowNotAllowed,
                        current_source_span(token_stream),
                    ),
                ));
            }
            if token_can_start_type_specification(token_stream.current_tag()) {
                return Err(HeaderParseFailure::Diagnostic(
                    generics_traits_api::invalid_parameter_contract(
                        InvalidParameterContractReason::MultipleSpecificationTypes {
                            contract: contract_kind,
                        },
                        current_source_span(token_stream),
                    ),
                ));
            }
            Ok((first_type, ParsedParameterContractSyntax::Wire))
        }
        ParameterContractKind::Route if token_stream.current_tag() == TokenTag::ARROW => {
            token_stream.advance();
            while token_stream.current_tag() == TokenTag::NEWLINE {
                token_stream.advance();
            }
            if token_stream.current_tag() == TokenTag::ARROW {
                return Err(HeaderParseFailure::Diagnostic(
                    generics_traits_api::invalid_parameter_contract(
                        InvalidParameterContractReason::RouteRepeatedArrow,
                        current_source_span(token_stream),
                    ),
                ));
            }
            if missing_contract_type(token_stream.current_tag()) {
                return Err(HeaderParseFailure::Diagnostic(
                    generics_traits_api::invalid_parameter_contract(
                        InvalidParameterContractReason::RouteOutputMissing,
                        current_source_span(token_stream),
                    ),
                ));
            }
            if let Some(inner) = parameter_contract_kind_at_cursor(token_stream, string_table)? {
                return Err(HeaderParseFailure::Diagnostic(
                    generics_traits_api::invalid_parameter_contract(
                        InvalidParameterContractReason::NestedContract {
                            outer: contract_kind,
                            inner,
                        },
                        current_source_span(token_stream),
                    ),
                ));
            }
            let output_span = current_source_span(token_stream);
            let output_type = parse_type_annotation_cursor(token_stream, context, string_table)?;
            if matches!(output_type, ParsedTypeRef::Applied { .. }) {
                let application_span = match &output_type {
                    ParsedTypeRef::Applied { span, .. } => *span,
                    _ => output_span,
                };
                return Err(HeaderParseFailure::Diagnostic(
                    generics_traits_api::invalid_generic_application(
                        GenericApplicationErrorReason::NestedApplication,
                        application_span,
                    ),
                ));
            }
            if token_stream.current_tag() == TokenTag::ARROW {
                return Err(HeaderParseFailure::Diagnostic(
                    generics_traits_api::invalid_parameter_contract(
                        InvalidParameterContractReason::RouteRepeatedArrow,
                        current_source_span(token_stream),
                    ),
                ));
            }
            if token_can_start_type_specification(token_stream.current_tag()) {
                return Err(HeaderParseFailure::Diagnostic(
                    generics_traits_api::invalid_parameter_contract(
                        InvalidParameterContractReason::MultipleSpecificationTypes {
                            contract: contract_kind,
                        },
                        current_source_span(token_stream),
                    ),
                ));
            }
            Ok((
                output_type,
                ParsedParameterContractSyntax::Route {
                    input: Some(first_type),
                    output_span,
                },
            ))
        }
        ParameterContractKind::Route => {
            if token_can_start_type_specification(token_stream.current_tag()) {
                return Err(HeaderParseFailure::Diagnostic(
                    generics_traits_api::invalid_parameter_contract(
                        InvalidParameterContractReason::MultipleSpecificationTypes {
                            contract: contract_kind,
                        },
                        current_source_span(token_stream),
                    ),
                ));
            }
            Ok((
                first_type,
                ParsedParameterContractSyntax::Route {
                    input: None,
                    output_span: first_type_span,
                },
            ))
        }
    }
}

fn missing_contract_type(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::COMMA
            | TokenTag::TYPE_PARAMETER_BRACKET
            | TokenTag::ARROW
            | TokenTag::ASSIGN
            | TokenTag::NEWLINE
            | TokenTag::END
            | TokenTag::EOF
            | TokenTag::COLON
    )
}

fn parameter_contract_head(
    parsed_type: &ParsedTypeRef,
    string_table: &StringTable,
) -> Option<(ParameterContractKind, Option<SourceSpan>)> {
    let ParsedTypeRef::Named { name, span, .. } = parsed_type else {
        return None;
    };
    ParameterContractKind::from_spelling(string_table.resolve(*name)).map(|kind| (kind, *span))
}

fn parse_type_postfixes(
    token_stream: &mut DeclarationCursor<'_>,
    parsed_type: ParsedTypeRef,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    allow_generic_application: bool,
) -> TypeParseResult<ParsedTypeRef> {
    if let Some((contract, span)) = parameter_contract_head(&parsed_type, string_table) {
        return Err(HeaderParseFailure::Diagnostic(
            generics_traits_api::invalid_parameter_contract(
                InvalidParameterContractReason::InvalidPosition { contract },
                span,
            ),
        ));
    }
    let with_generic_arguments = parse_generic_arguments(
        token_stream,
        parsed_type,
        context,
        string_table,
        allow_generic_application,
    )?;
    parse_optional_type_suffix(token_stream, with_generic_arguments, context)
}

/// Parse a type annotation enclosed in `{...}`.
///
/// WHAT: handles both growable and fixed collection syntax at the parser boundary.
///
/// Two main cases:
///  1. Growable: `{T}` — the entire inner content parses as a single type.
///  2. Fixed:    `{N T}` — tokens before the element type become the capacity syntax.
///
/// Capacity-only shorthand (`{N}`) is only valid for declaration targets, where the
/// element type is inferred.
fn parse_collection_type(
    token_stream: &mut DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
) -> TypeParseResult<ParsedTypeRef> {
    let span = current_source_span(token_stream);
    token_stream.advance(); // consume '{'
    let inner_range = collect_collection_inner_range(token_stream)?;
    let source_tokens = token_stream.canonical_cursor().source_tokens();
    let inner = TypeTokenWindow::new(source_tokens, inner_range, token_stream.payload_origin())
        .map_err(|error| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("collection type inner range was invalid: {error:?}",),
            ))
        })?;
    token_stream.advance(); // consume the outer '}'

    if inner.is_empty() {
        return Ok(ParsedTypeRef::Collection {
            element: Box::new(ParsedTypeRef::Inferred),
            span,
            fixed_capacity: None,
        });
    }

    // Map type syntax `{K = V}` takes precedence over collection capacity splitting.
    match scan_top_level_assigns(inner) {
        TopLevelAssignScan::None => {}
        TopLevelAssignScan::One(assign_idx) => {
            return parse_map_type_from_inner_window(
                inner,
                assign_idx,
                context,
                string_table,
                span,
            );
        }
        TopLevelAssignScan::Multiple => {
            return Err(HeaderParseFailure::Diagnostic(
                calls_data::invalid_map_type(InvalidMapTypeReason::MultipleMapSeparators, span),
            ));
        }
    }

    if collection_type_slice_can_start_type(inner, context, string_table)? {
        let parsed_slice = parse_type_slice(inner, context, string_table)?;
        if let Some(extra_token) = parsed_slice.next_token {
            let found = inner
                .diagnostic_token_from_ref(extra_token.view, string_table)
                .map_err(|error| {
                    HeaderParseFailure::Infrastructure(
                        InfrastructureFailure::malformed_token_projection(
                            "collection element trailing token",
                            error,
                        ),
                    )
                })?;
            return Err(HeaderParseFailure::Diagnostic(
                token_lexical::expected_token_from_projections(
                    crate::compiler_frontend::compiler_messages::DiagnosticToken::from_static_tag(
                        TokenTag::CLOSE_CURLY,
                    ),
                    Some(found),
                    Some(SourceSpan::new(inner.source_id(), extra_token.span)),
                ),
            ));
        }

        let element = parsed_slice.parsed_type;
        reject_trait_this_composition(&element, context, span)?;
        return Ok(ParsedTypeRef::Collection {
            element: Box::new(element),
            span,
            fixed_capacity: None,
        });
    }

    for split_idx in 1..inner.len() {
        let Some(type_tokens) = inner.subrange(split_idx, inner.len()) else {
            continue;
        };
        if !collection_type_slice_can_start_type(type_tokens, context, string_table)? {
            continue;
        }

        if let Some(element) = parse_type_slice_exact(type_tokens, context, string_table)? {
            reject_trait_this_composition(&element, context, span)?;
            return Ok(ParsedTypeRef::Collection {
                element: Box::new(element),
                span,
                fixed_capacity: parsed_capacity(
                    inner
                        .subrange(0, split_idx)
                        .expect("split range is bounded"),
                    string_table,
                )?,
            });
        }
    }

    if matches!(context, TypeAnnotationContext::DeclarationTarget) {
        return Ok(ParsedTypeRef::Collection {
            element: Box::new(ParsedTypeRef::Inferred),
            span,
            fixed_capacity: parsed_capacity(inner, string_table)?,
        });
    }

    Err(HeaderParseFailure::Diagnostic(
        calls_data::invalid_collection_type(
            InvalidCollectionTypeReason::ShorthandCapacityNotAllowed,
            span,
        ),
    ))
}

/// Collect the canonical range between the current opening `{` and its matching `}`.
fn collect_collection_inner_range(
    token_stream: &mut DeclarationCursor<'_>,
) -> TypeParseResult<TokenRange> {
    let start = token_stream.canonical_cursor().position();
    let mut nested_collection_depth = 0usize;

    loop {
        match token_stream.current_tag() {
            TokenTag::CLOSE_CURLY if nested_collection_depth == 0 => {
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
            TokenTag::CLOSE_CURLY => {
                nested_collection_depth = nested_collection_depth.saturating_sub(1);
                token_stream.advance();
            }
            TokenTag::OPEN_CURLY => {
                nested_collection_depth = nested_collection_depth.saturating_add(1);
                token_stream.advance();
            }
            TokenTag::EOF => {
                return Err(HeaderParseFailure::Diagnostic(
                    token_lexical::expected_token_from_projections(crate::compiler_frontend::compiler_messages::DiagnosticToken::from_static_tag(TokenTag::CLOSE_CURLY), Some(DiagnosticToken::from_static_tag(TokenTag::EOF)), current_source_span(token_stream)),
                ));
            }
            _ => token_stream.advance(),
        }
    }
}

/// WHAT: accepts only a single integer literal or a single bare symbol token.
///       Anything else (arithmetic, calls, field access, floats, etc.) is rejected
///       with a structured diagnostic so users get the narrow-rule message at the
///       syntax site rather than a generic parse failure.
/// WHY: the language only allows literal-or-bare-const capacity in type position;
///      named constants can still hold arithmetic before they are used in type annotations.
///      Header parsing has no boundary scalar, so literals materialise at `I64`, the widest
///      lossless signed carrier; capacity resolution owns the exact `I32` capacity bound.
///      Capacity must be a positive integer literal.
fn parsed_capacity(
    tokens: TypeTokenWindow<'_>,
    string_table: &mut StringTable,
) -> TypeParseResult<Option<ParsedCollectionCapacity>> {
    if tokens.is_empty() {
        return Ok(None);
    }
    if tokens.len() == 1 {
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

                let value = materialize_fixed_scalar(
                    &numeric,
                    numeric.sign,
                    FixedScalar::I64,
                    string_table,
                )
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

                return Ok(Some(ParsedCollectionCapacity::Literal {
                    value,
                    span: token_span,
                }));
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
                return Ok(Some(ParsedCollectionCapacity::BareConstant {
                    name,
                    span: token_span,
                    local_binding: None,
                }));
            }
            _ => {}
        }
    }

    let span = tokens.get(0).map(TokenRef::source_span);
    Err(HeaderParseFailure::Diagnostic(
        calls_data::invalid_collection_type(InvalidCollectionTypeReason::CapacityNotConstant, span),
    ))
}

// -------------------------
//  Map type parsing helpers
// -------------------------

enum TopLevelAssignScan {
    None,
    One(usize),
    Multiple,
}

/// Scan a canonical range for top-level `=` tokens while tracking nested delimiters.
fn scan_top_level_assigns(tokens: TypeTokenWindow<'_>) -> TopLevelAssignScan {
    let mut depth = 0usize;
    let mut first_assign = None;
    for idx in 0..tokens.len() {
        let Some(tag) = tokens.token_tag_at(idx) else {
            continue;
        };
        match tag {
            TokenTag::OPEN_CURLY | TokenTag::OPEN_PARENTHESIS => depth += 1,
            TokenTag::CLOSE_CURLY | TokenTag::CLOSE_PARENTHESIS => {
                depth = depth.saturating_sub(1);
            }
            TokenTag::ASSIGN if depth == 0 => {
                if first_assign.is_some() {
                    return TopLevelAssignScan::Multiple;
                }
                first_assign = Some(idx);
            }
            _ => {}
        }
    }

    first_assign.map_or(TopLevelAssignScan::None, TopLevelAssignScan::One)
}

/// Parse a map type from the canonical range between `{` and `}`.
fn parse_map_type_from_inner_window(
    inner: TypeTokenWindow<'_>,
    assign_idx: usize,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
) -> TypeParseResult<ParsedTypeRef> {
    let key_tokens = inner
        .subrange(0, assign_idx)
        .expect("map key range is bounded by its separator");
    let value_tokens = inner
        .subrange(assign_idx + 1, inner.len())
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

    let key = try_parse_map_side(key_tokens, context, string_table, span)?;
    let value = try_parse_map_side(value_tokens, context, string_table, span)?;

    reject_trait_this_composition(&key, context, span)?;
    reject_trait_this_composition(&value, context, span)?;

    Ok(ParsedTypeRef::Map {
        key: Box::new(key),
        value: Box::new(value),
        span,
    })
}

/// Attempt to parse one side of a map type (`K` or `V`) from a canonical range.
fn try_parse_map_side(
    tokens: TypeTokenWindow<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
) -> TypeParseResult<ParsedTypeRef> {
    // Preserve contract diagnostics before the capacity fallback treats the head as a size.
    if tokens
        .token_string_id_in(0, string_table)?
        .is_some_and(|name| {
            ParameterContractKind::from_spelling(string_table.resolve(name)).is_some()
        })
    {
        return Ok(parse_type_slice(tokens, context, string_table)?.parsed_type);
    }

    if let Some(parsed) = parse_type_slice_exact(tokens, context, string_table)? {
        return Ok(parsed);
    }

    if map_side_looks_like_fixed_capacity(tokens, context, string_table)? {
        return Err(HeaderParseFailure::Diagnostic(
            calls_data::invalid_map_type(InvalidMapTypeReason::FixedCapacityNotAllowed, span),
        ));
    }

    if map_side_looks_like_postfix_capacity(tokens, context, string_table)? {
        return Err(HeaderParseFailure::Diagnostic(
            calls_data::invalid_map_type(InvalidMapTypeReason::FixedCapacityNotAllowed, span),
        ));
    }

    let parsed_slice = parse_type_slice(tokens, context, string_table)?;
    if let Some(extra_token) = parsed_slice.next_token {
        let found = tokens
            .diagnostic_token_from_ref(extra_token.view, string_table)
            .map_err(|error| {
                HeaderParseFailure::Infrastructure(
                    InfrastructureFailure::malformed_token_projection(
                        "map side trailing token",
                        error,
                    ),
                )
            })?;
        return Err(HeaderParseFailure::Diagnostic(
            token_lexical::expected_token_from_projections(
                crate::compiler_frontend::compiler_messages::DiagnosticToken::from_static_tag(
                    TokenTag::CLOSE_CURLY,
                ),
                Some(found),
                Some(SourceSpan::new(tokens.source_id(), extra_token.span)),
            ),
        ));
    }

    Ok(parsed_slice.parsed_type)
}
fn map_side_looks_like_fixed_capacity(
    tokens: TypeTokenWindow<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
) -> TypeParseResult<bool> {
    for split_idx in 1..tokens.len() {
        let Some(type_tokens) = tokens.subrange(split_idx, tokens.len()) else {
            continue;
        };
        if collection_type_slice_can_start_type(type_tokens, context, string_table)?
            && parse_type_slice_exact(type_tokens, context, string_table)?.is_some()
            && parsed_capacity(
                tokens
                    .subrange(0, split_idx)
                    .expect("capacity range is bounded"),
                string_table,
            )?
            .is_some()
        {
            return Ok(true);
        }
    }

    Ok(false)
}

/// Detect postfix capacity-like syntax on a map-type side.
fn map_side_looks_like_postfix_capacity(
    tokens: TypeTokenWindow<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
) -> TypeParseResult<bool> {
    for split_idx in 1..=tokens.len() {
        let Some(type_tokens) = tokens.subrange(0, split_idx) else {
            continue;
        };
        if !collection_type_slice_can_start_type(type_tokens, context, string_table)? {
            continue;
        }
        if parse_type_slice_exact(type_tokens, context, string_table)?.is_some() {
            let Some(remaining) = tokens.subrange(split_idx, tokens.len()) else {
                continue;
            };
            if remaining.is_empty() {
                continue;
            }
            return Ok(matches!(
                remaining.token_tag_at(0),
                Some(TokenTag::COLON) | Some(TokenTag::NUMERIC_LITERAL)
            ));
        }
    }
    Ok(false)
}

struct ParsedTypeSlice<'a> {
    parsed_type: ParsedTypeRef,
    next_token: Option<ParsedTypeSliceToken<'a>>,
}

struct ParsedTypeSliceToken<'a> {
    view: TokenRef<'a>,
    span: LocalSpan,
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
    let parsed_type = parse_required_type(&mut stream, context, string_table)?;
    let next_token = match stream.canonical_cursor().current() {
        Some(view) if stream.current_tag() != TokenTag::EOF => Some(ParsedTypeSliceToken {
            view,
            span: view.span(),
        }),
        _ => None,
    };

    Ok(ParsedTypeSlice {
        parsed_type,
        next_token,
    })
}

fn parse_type_slice_exact(
    tokens: TypeTokenWindow<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
) -> TypeParseResult<Option<ParsedTypeRef>> {
    let parsed_slice = match parse_type_slice(tokens, context, string_table) {
        Ok(parsed_slice) => parsed_slice,
        Err(HeaderParseFailure::Diagnostic(_)) => return Ok(None),
        Err(HeaderParseFailure::Infrastructure(error)) => {
            return Err(HeaderParseFailure::Infrastructure(error));
        }
    };
    Ok(parsed_slice
        .next_token
        .is_none()
        .then_some(parsed_slice.parsed_type))
}

/// Heuristic check: can the leading tokens of a range start a valid type annotation?
fn collection_type_slice_can_start_type(
    tokens: TypeTokenWindow<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
) -> TypeParseResult<bool> {
    let Some(first_tag) = tokens.token_tag_at(0) else {
        return Ok(false);
    };

    let can_start = match first_tag {
        tag if tag.is_builtin_scalar_type_name() => true,
        TokenTag::OPEN_CURLY => true,

        TokenTag::TRAIT_THIS => matches!(context, TypeAnnotationContext::TraitRequirement),

        TokenTag::SYMBOL => {
            if tokens.token_tag_at(1) == Some(TokenTag::DOT) {
                tokens
                    .token_string_id_in(2, string_table)?
                    .is_some_and(|member| symbol_spelling_looks_type_name(member, string_table))
            } else {
                tokens
                    .token_string_id_in(0, string_table)?
                    .is_some_and(|name| symbol_spelling_looks_type_name(name, string_table))
            }
        }

        _ => false,
    };

    Ok(can_start)
}

fn symbol_spelling_looks_type_name(name: StringId, string_table: &StringTable) -> bool {
    string_table
        .resolve(name)
        .chars()
        .next()
        .is_some_and(|first| first.is_uppercase())
}

fn parse_generic_arguments(
    token_stream: &mut DeclarationCursor<'_>,
    parsed_type: ParsedTypeRef,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
    allow_generic_application: bool,
) -> TypeParseResult<ParsedTypeRef> {
    let span = current_source_span(token_stream);

    if token_stream.current_tag() != TokenTag::OF {
        return Ok(parsed_type);
    }

    if !allow_generic_application {
        return Err(HeaderParseFailure::Diagnostic(
            nested_generic_application_error(span, context),
        ));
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

        let argument = parse_generic_type_argument(token_stream, context, string_table)?;
        arguments.push(argument);

        match token_stream.current_tag() {
            TokenTag::COMMA if comma_separates_signature_member(token_stream, context) => break,
            TokenTag::COMMA => {
                token_stream.advance();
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
                    nested_generic_application_error(current_source_span(token_stream), context),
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

/// Leave member separators with the enclosing `| ... |` parser. A name followed by
/// a type or access marker starts another member, regardless of naming conventions.
/// A lone named type or qualified path can still be another generic argument.
fn comma_separates_signature_member(
    token_stream: &DeclarationCursor<'_>,
    context: TypeAnnotationContext,
) -> bool {
    if !matches!(
        context,
        TypeAnnotationContext::SignatureParameter | TypeAnnotationContext::TraitRequirement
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

    match following.current().map(TokenRef::tag) {
        Some(TokenTag::TYPE_PARAMETER_BRACKET | TokenTag::THIS) => return true,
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
    token_can_start_type_specification(next)
}

/// Whether a token can begin an authored type specification.
///
/// WHAT: the one token set a type annotation may start with in signature, generic-argument and
///       declaration positions.
/// WHY: contract heads must report a second specification for every spelling the type grammar can
///      start with; a symbol-only test lets `Wire of String I32` or `Wire of String {I32}` fall
///      through to the generic unexpected-token error instead of the contract diagnostic.
pub(crate) fn token_can_start_type_specification(tag: TokenTag) -> bool {
    tag.is_builtin_scalar_type_name()
        || matches!(
            tag,
            TokenTag::SYMBOL
                | TokenTag::OPEN_CURLY
                | TokenTag::TRAIT_THIS
                | TokenTag::MUTABLE
                | TokenTag::HASH
        )
}

fn parse_generic_type_argument(
    token_stream: &mut DeclarationCursor<'_>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
) -> TypeParseResult<ParsedTypeRef> {
    let argument_span = current_source_span(token_stream);
    let parsed_argument = parse_type_atom(token_stream, context, string_table)?;
    if let Some((contract, span)) = parameter_contract_head(&parsed_argument, string_table) {
        return Err(HeaderParseFailure::Diagnostic(
            generics_traits_api::invalid_parameter_contract(
                InvalidParameterContractReason::InvalidPosition { contract },
                span,
            ),
        ));
    }

    reject_trait_this_composition(&parsed_argument, context, argument_span)?;

    if token_stream.current_tag() == TokenTag::OF {
        return Err(HeaderParseFailure::Diagnostic(
            nested_generic_application_error(current_source_span(token_stream), context),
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
            | TokenTag::TYPE_PARAMETER_BRACKET
            | TokenTag::CLOSE_CURLY
            | TokenTag::BANG
            | TokenTag::QUESTION_MARK
            | TokenTag::EOF
            | TokenTag::END
            | TokenTag::NUMERIC_LITERAL
    )
}

fn nested_generic_application_error(
    span: Option<SourceSpan>,
    _context: TypeAnnotationContext,
) -> DiagnosticDraft {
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
