//! Type-syntax parsing and resolution regression tests.
//!
//! WHAT: validates type annotation parsing and type resolution in composite types.
//! WHY: type syntax is the source of truth for frontend type identity; parser drift here
//!      affects every downstream type check.

use crate::compiler_frontend::ast::TopLevelDeclarationTable;
use crate::compiler_frontend::ast::ast_nodes::Declaration;
use crate::compiler_frontend::ast::ast_nodes::DeclarationShell;
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;

use crate::compiler_frontend::ast::type_resolution::{
    ResolvedTypeAlias, TypeResolutionContext, resolve_parsed_type_annotation,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::{
    InvalidCollectionTypeCode, InvalidCollectionTypeView, InvalidMapTypeCode, InvalidMapTypeView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    GenericInstantiationShape, InvalidGenericApplicationView, InvalidGenericInstantiationView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::{
    InvalidTypeAnnotationCode, InvalidTypeAnnotationView, UnknownTypeNameView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    CommonSyntaxMistakeCode, CommonSyntaxMistakeView, ExpectedTokenView, UnexpectedTokenShape,
    UnexpectedTokenView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::diagnostics::view::FamilyView;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, DiagnosticDraft, DiagnosticToken, GenericApplicationErrorReason,
};
use crate::compiler_frontend::datatypes::definitions::{CustomTypeDefinition, TypeDefinition};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_parameters::TypeParameterId;
use crate::compiler_frontend::datatypes::ids::NominalTypeId;
use crate::compiler_frontend::datatypes::parsed::{ParsedCollectionCapacity, ParsedTypeRef};
use crate::compiler_frontend::datatypes::{TypeId, builtin_type_ids};
use crate::compiler_frontend::declaration_syntax::DeclarationCursor;
use crate::compiler_frontend::declaration_syntax::type_syntax::{
    ParsedNamedTypeReference, TypeAnnotationContext, TypeLineBreaks,
    builtin_scalar_type_name_for_tag, parse_type_annotation_cursor,
};
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::headers::module_symbols::GenericDeclarationKind;
use crate::compiler_frontend::numeric_text::token::NumericLiteralToken;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TestSourceTokensBuilder, TokenTag, TokenizerEntryMode,
};
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;
use std::rc::Rc;
use std::sync::Arc;

enum FixturePart {
    Static(TokenTag),
    Symbol(StringId),
    Numeric(NumericLiteralToken),
}

fn numeric_token(value: &str, string_table: &mut StringTable) -> FixturePart {
    FixturePart::Numeric(NumericLiteralToken::test_new(value, string_table))
}

fn stream_from_tokens(
    tokens: Vec<FixturePart>,
    _string_table: &mut StringTable,
) -> Arc<SourceTokens> {
    let mut builder = TestSourceTokensBuilder::new(SourceId::COMPILATION_ROOT);
    for token in tokens {
        match token {
            FixturePart::Static(tag) => builder
                .push_static(tag, LocalSpan::source_start())
                .expect("static type fixture token should build"),
            FixturePart::Symbol(value) => builder
                .push_symbol(TokenTag::SYMBOL, value, LocalSpan::source_start())
                .expect("symbol type fixture token should build"),
            FixturePart::Numeric(value) => builder
                .push_numeric(value, LocalSpan::source_start())
                .expect("numeric type fixture token should build"),
        }
    }
    builder
        .finish()
        .expect("canonical type fixture tokens should build")
}

/// Parse a type annotation through the canonical source owner and declaration cursor.
fn parse_type_annotation_test(
    stream: &Arc<SourceTokens>,
    context: TypeAnnotationContext,
    string_table: &mut StringTable,
) -> Result<ParsedTypeRef, HeaderParseFailure> {
    let range = stream
        .full_range()
        .expect("test canonical source owner must expose a checked full range");
    let cursor = stream
        .cursor(range)
        .expect("test canonical source owner must accept its checked full range");
    let mut declaration_cursor = DeclarationCursor::new(cursor);
    parse_type_annotation_cursor(
        &mut declaration_cursor,
        context,
        string_table,
        TypeLineBreaks::Significant,
    )
}

fn parse_type_source_error(source: &str, context: TypeAnnotationContext) -> DiagnosticDraft {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let path = paths
        .try_intern_portable_path("test.moth", &mut strings)
        .expect("test path fits");
    let mut spans = ExtendedSpanBuilder::new();
    let lexed = tokenize(
        source,
        path,
        TokenizerEntryMode::SourceFile,
        &StyleDirectiveRegistry::built_ins(),
        &mut strings,
        &mut paths,
        SourceId::COMPILATION_ROOT,
        &mut spans,
    )
    .expect("type fixture tokenizes");
    let range = lexed.tokens.full_range().expect("type token range fits");
    let mut cursor =
        DeclarationCursor::new(lexed.tokens.cursor(range).expect("type cursor is in range"));
    assert_eq!(cursor.current_tag(), TokenTag::MODULE_START);
    cursor.advance();
    unwrap_type_parse_diagnostic(
        parse_type_annotation_cursor(
            &mut cursor,
            context,
            &mut strings,
            TypeLineBreaks::Significant,
        )
        .expect_err("invalid type fixture must be rejected"),
    )
}

fn token(tag: TokenTag) -> FixturePart {
    FixturePart::Static(tag)
}
fn symbol_token(value: StringId) -> FixturePart {
    FixturePart::Symbol(value)
}

fn assert_diagnostic_family_view<View: FamilyView>(
    diagnostic: DiagnosticDraft,
    expected: impl FnOnce(View) -> bool,
    expected_description: &str,
) {
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = diagnostics
        .first()
        .expect("type syntax diagnostic should compact");
    let facts = diagnostic
        .family_view::<View>()
        .unwrap_or_else(|| panic!("expected {expected_description} family facts"));
    assert!(
        expected(facts),
        "expected {expected_description} typed family facts",
    );
}

/// Unwrap a type-syntax parse failure into its authored-source diagnostic.
///
/// WHAT: matches the typed `HeaderParseFailure` lane so tests pin the user diagnostic
///       instead of conflating infrastructure failure with a source diagnostic.
/// WHY: infrastructure failures must abort the test explicitly rather than being mistaken
///      for a source diagnostic.
fn unwrap_type_parse_diagnostic(failure: HeaderParseFailure) -> DiagnosticDraft {
    match failure {
        HeaderParseFailure::Diagnostic(diagnostic) => diagnostic,
        HeaderParseFailure::Infrastructure(error) => {
            panic!("type syntax infrastructure failure is not a source diagnostic: {error:?}")
        }
    }
}

fn register_single_parameter_struct(
    type_environment: &mut TypeEnvironment,
    path: &PathId,
    parameter_name: StringId,
) -> TypeId {
    let parameters = type_environment.register_generic_parameter_list(
        [(TypeParameterId(0), parameter_name)].into_iter(),
        &FxHashMap::default(),
    );
    let (_, type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: *path,
        fields: Box::new([]),
        generic_parameters: Some(parameters.list_id),
        variants: Box::new([]),
    });
    type_id
}

fn resolve_type_annotation_error(
    parsed: ParsedTypeRef,
    string_table: &mut StringTable,
    expected_failure: &str,
) -> DiagnosticDraft {
    let declaration_table = Rc::new(TopLevelDeclarationTable::new(
        Vec::new(),
        &PathInternerFork::empty(),
    ));
    let mut type_environment = TypeEnvironment::new();
    let const_values = ConstValueStore::default();
    let mut resolution_context = TypeResolutionContext::from_declaration_table(
        &declaration_table,
        &mut type_environment,
        &const_values,
    );

    resolve_parsed_type_annotation(&parsed, None, &mut resolution_context, string_table, None)
        .expect_err(expected_failure)
}

#[test]
fn declaration_context_allows_inferred_annotations() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![token(TokenTag::ASSIGN), token(TokenTag::EOF)],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("declaration type annotation should parse");

    assert_eq!(parsed, ParsedTypeRef::Inferred);
}

#[test]
fn resolved_type_annotation_carries_canonical_type_id() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let declaration_table = Rc::new(TopLevelDeclarationTable::new(
        Vec::new(),
        &PathInternerFork::empty(),
    ));
    let mut type_environment = TypeEnvironment::new();
    let const_values = ConstValueStore::default();
    let mut resolution_context = TypeResolutionContext::from_declaration_table(
        &declaration_table,
        &mut type_environment,
        &const_values,
    );

    let resolved = resolve_parsed_type_annotation(
        &ParsedTypeRef::BuiltinFixedScalar {
            scalar: FixedScalar::I32,
            span: None,
        },
        None,
        &mut resolution_context,
        &mut string_table,
        None,
    )
    .expect("builtin annotation resolution should succeed");

    assert_eq!(
        resolved.type_id,
        Some(builtin_type_ids::fixed_scalar(FixedScalar::I32))
    );
}

#[test]
fn resolved_inferred_annotation_has_no_type_id() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let declaration_table = Rc::new(TopLevelDeclarationTable::new(
        Vec::new(),
        &PathInternerFork::empty(),
    ));
    let mut type_environment = TypeEnvironment::new();
    let const_values = ConstValueStore::default();
    let mut resolution_context = TypeResolutionContext::from_declaration_table(
        &declaration_table,
        &mut type_environment,
        &const_values,
    );

    let resolved = resolve_parsed_type_annotation(
        &ParsedTypeRef::Inferred,
        None,
        &mut resolution_context,
        &mut string_table,
        None,
    )
    .expect("inferred annotation resolution should succeed");

    assert_eq!(resolved.type_id, None);
}

#[test]
fn declaration_context_parses_named_optional_type() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let point = string_table.intern("Point");
    let stream = stream_from_tokens(
        vec![
            symbol_token(point),
            token(TokenTag::QUESTION_MARK),
            token(TokenTag::ASSIGN),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("named optional declaration type annotation should parse");

    assert!(matches!(
        parsed,
        ParsedTypeRef::Optional {
            inner,
            span: Some(_),
        } if matches!(
            *inner,
            ParsedTypeRef::Named {
                name,
                span: Some(_),
                ..
            } if name == point
        )
    ));
}

#[test]
fn dec_family_spellings_parse_as_builtin_number_types() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();

    for (spelling, expected_scale) in [
        ("Dec", 0u16),
        ("Dec0", 0),
        ("Dec1", 1),
        ("Dec2", 2),
        ("Dec256", 256),
    ] {
        let name = string_table.intern(spelling);
        let stream = stream_from_tokens(
            vec![symbol_token(name), token(TokenTag::EOF)],
            &mut string_table,
        );

        let parsed = parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::DeclarationTarget,
            &mut string_table,
        )
        .unwrap_or_else(|failure| {
            panic!("{spelling:?} should parse as a builtin scaled type: {failure:?}")
        });

        let expected_scale =
            NumberScale::new(expected_scale).expect("test scale is within capacity");
        assert!(
            matches!(
                parsed,
                ParsedTypeRef::BuiltinNumber { scale, span: Some(_) } if scale == expected_scale
            ),
            "{spelling:?} should be the builtin scaled type at scale {expected_scale}, got {parsed:?}"
        );
    }
}

#[test]
fn builtin_scalar_spelling_mapper_covers_every_scalar_keyword() {
    // The mapper is the single spelling owner behind scalar-constructor diagnostics and
    // builtin-target header classification, so every scalar keyword must keep its authored
    // name here instead of falling through to a generic diagnostic.
    for (tag, spelling) in [
        (TokenTag::DATATYPE_BOOL, "Bool"),
        (TokenTag::DATATYPE_CHAR, "Char"),
        (TokenTag::DATATYPE_I8, "I8"),
        (TokenTag::DATATYPE_I16, "I16"),
        (TokenTag::DATATYPE_I32, "I32"),
        (TokenTag::DATATYPE_I64, "I64"),
        (TokenTag::DATATYPE_U8, "U8"),
        (TokenTag::DATATYPE_U16, "U16"),
        (TokenTag::DATATYPE_U32, "U32"),
        (TokenTag::DATATYPE_U64, "U64"),
        (TokenTag::DATATYPE_F16, "F16"),
        (TokenTag::DATATYPE_F32, "F32"),
        (TokenTag::DATATYPE_F64, "F64"),
        (TokenTag::DATATYPE_BYTE, "Byte"),
    ] {
        assert_eq!(
            builtin_scalar_type_name_for_tag(tag),
            Some(spelling),
            "{tag:?} should keep its authored spelling"
        );
    }
}

#[test]
fn invalid_and_retired_scaled_spellings_stay_named_types() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();

    // Invalid scale spellings (`Dec01`, `Dec257`) stay named so resolution reports the
    // familiar unknown-type diagnostic, and the `Number` spellings parse as ordinary named types.
    for spelling in ["Dec01", "Dec257", "DecBox", "Number", "Number0", "Number2"] {
        let name = string_table.intern(spelling);
        let stream = stream_from_tokens(
            vec![symbol_token(name), token(TokenTag::EOF)],
            &mut string_table,
        );

        let parsed = parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::DeclarationTarget,
            &mut string_table,
        )
        .unwrap_or_else(|failure| panic!("{spelling:?} should parse as a named type: {failure:?}"));

        assert!(
            matches!(
                parsed,
                ParsedTypeRef::Named { name: parsed_name, span: Some(_), .. } if parsed_name == name
            ),
            "{spelling:?} must stay on the named-type path, got {parsed:?}"
        );
    }
}

#[test]
fn signature_parameter_rejects_none_type() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![token(TokenTag::DATATYPE_NONE), token(TokenTag::EOF)],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::SignatureParameter,
            &mut string_table,
        )
        .expect_err("none parameter type should fail"),
    );

    assert_diagnostic_family_view::<InvalidTypeAnnotationView>(
        error,
        |facts| {
            facts.context == TypeAnnotationContext::SignatureParameter
                && facts.code == InvalidTypeAnnotationCode::NoneNotAllowed
        },
        "InvalidTypeAnnotation(NoneNotAllowed)",
    );
}

#[test]
fn signature_parameter_rejects_reserved_trait_this_type() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![token(TokenTag::TRAIT_THIS), token(TokenTag::EOF)],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::SignatureParameter,
            &mut string_table,
        )
        .expect_err("reserved trait keyword type should fail"),
    );

    assert_diagnostic_family_view::<InvalidTypeAnnotationView>(
        error,
        |facts| {
            facts.context == TypeAnnotationContext::SignatureParameter
                && facts.code == InvalidTypeAnnotationCode::ReservedTraitKeyword
        },
        "InvalidTypeAnnotation(ReservedTraitKeyword)",
    );
}

#[test]
fn declaration_target_rejects_type_keyword_inside_type_annotation() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![token(TokenTag::TYPE), token(TokenTag::EOF)],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::DeclarationTarget,
            &mut string_table,
        )
        .expect_err("type keyword should be reserved"),
    );

    assert_diagnostic_family_view::<InvalidTypeAnnotationView>(
        error,
        |facts| {
            facts.context == TypeAnnotationContext::DeclarationTarget
                && facts.code == InvalidTypeAnnotationCode::ExpectedTypeAnnotation
                && facts.token == Some(DiagnosticToken::from_static_tag(TokenTag::TYPE))
        },
        "InvalidTypeAnnotation(ExpectedTypeAnnotation(Type))",
    );
}

#[test]
fn signature_return_rejects_bare_of_keyword_with_structured_syntax_error() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![token(TokenTag::OF), token(TokenTag::EOF)],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::SignatureReturn,
            &mut string_table,
        )
        .expect_err("of keyword should fail in type position"),
    );

    assert_diagnostic_family_view::<UnexpectedTokenView>(
        error,
        |facts| {
            matches!(
                facts.shape,
                UnexpectedTokenShape::Token(found)
                    if found == DiagnosticToken::from_static_tag(TokenTag::OF)
            )
        },
        "UnexpectedToken(Of)",
    );
}

#[test]
fn parses_generic_type_application() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let box_name = string_table.intern("Box");
    let stream = stream_from_tokens(
        vec![
            symbol_token(box_name),
            token(TokenTag::OF),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ASSIGN),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("generic type application should parse");

    assert!(matches!(
        parsed,
        ParsedTypeRef::Applied {
            base,
            arguments,
            span: Some(_),
        } if matches!(
            *base,
            ParsedTypeRef::Named {
                name,
                span: Some(_),
                ..
            } if name == box_name
        ) && matches!(
            arguments.as_slice(),
            [ParsedTypeRef::Named { name, span: Some(_), .. }] if string_table.resolve(*name) == "String"
        )
    ));
}

#[test]
fn public_option_type_syntax_is_deferred() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let option_name = string_table.intern("Option");
    let stream = stream_from_tokens(
        vec![
            symbol_token(option_name),
            token(TokenTag::OF),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ASSIGN),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("public option syntax should parse before resolution rejects it");

    let error = resolve_type_annotation_error(
        parsed,
        &mut string_table,
        "public Option of T syntax should be rejected",
    );

    let compact = compact_bag_for_test(DiagnosticBag::from(error), None);
    let diagnostic = compact
        .first()
        .expect("unsupported option syntax should compact");
    let facts = diagnostic
        .family_view::<InvalidGenericInstantiationView>()
        .expect("unsupported option syntax should retain generic-instantiation facts");
    assert!(matches!(
        facts.shape,
        GenericInstantiationShape::OptionTypeSyntaxNotSupported { .. }
    ));
}

#[test]
fn public_result_type_syntax_is_deferred() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let result_name = string_table.intern("Result");
    let stream = stream_from_tokens(
        vec![
            symbol_token(result_name),
            token(TokenTag::OF),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::COMMA),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ASSIGN),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("public result syntax should parse before resolution rejects it");

    let error = resolve_type_annotation_error(
        parsed,
        &mut string_table,
        "public Result of T, E syntax should be rejected",
    );

    let compact = compact_bag_for_test(DiagnosticBag::from(error), None);
    let diagnostic = compact
        .first()
        .expect("unsupported result syntax should compact");
    let facts = diagnostic
        .family_view::<InvalidGenericInstantiationView>()
        .expect("unsupported result syntax should retain generic-instantiation facts");
    assert!(matches!(
        facts.shape,
        GenericInstantiationShape::ResultTypeSyntaxNotSupported { .. }
    ));
}

#[test]
fn parses_collection_of_generic_type_application() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let box_name = string_table.intern("Box");
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(box_name),
            token(TokenTag::OF),
            symbol_token(string_table.intern("String")),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::ASSIGN),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("collection element generic type application should parse");

    assert!(matches!(
        &parsed,
        ParsedTypeRef::Collection {
            element,
            span: Some(_),
            fixed_capacity: None,
        } if matches!(
            element.as_ref(),
            ParsedTypeRef::Applied {
                base,
                arguments,
                span: Some(_),
            } if matches!(
                base.as_ref(),
                ParsedTypeRef::Named {
                    name,
                    span: Some(_),
                    ..
                } if *name == box_name
            ) && matches!(
                arguments.as_slice(),
                [ParsedTypeRef::Named { name, span: Some(_), .. }] if string_table.resolve(*name) == "String"
            )
        )
    ));
}

#[test]
fn rejects_nested_generic_type_application() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let box_name = string_table.intern("Box");
    let map_name = string_table.intern("Map");
    let stream = stream_from_tokens(
        vec![
            symbol_token(box_name),
            token(TokenTag::OF),
            symbol_token(map_name),
            token(TokenTag::OF),
            symbol_token(string_table.intern("String")),
            token(TokenTag::COMMA),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::ASSIGN),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::DeclarationTarget,
            &mut string_table,
        )
        .expect_err("nested generic type application should fail"),
    );

    assert_diagnostic_family_view::<InvalidGenericApplicationView>(
        error,
        |facts| facts.reason == GenericApplicationErrorReason::NestedApplication,
        "InvalidGenericApplication(NestedApplication)",
    );
}

#[test]
fn duplicate_optional_marker_is_rejected() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            symbol_token(string_table.intern("String")),
            token(TokenTag::QUESTION_MARK),
            token(TokenTag::QUESTION_MARK),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::SignatureReturn,
            &mut string_table,
        )
        .expect_err("duplicate optional marker should fail"),
    );

    assert_diagnostic_family_view::<InvalidTypeAnnotationView>(
        error,
        |facts| facts.code == InvalidTypeAnnotationCode::DuplicateOptional,
        "InvalidTypeAnnotation(DuplicateOptional)",
    );
}

#[test]
fn alias_expanded_nested_optional_type_is_rejected() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let maybe_name = string_table.intern("MaybeString");
    let maybe_path = path_fork
        .try_intern_portable_path("MaybeString", &mut string_table)
        .expect("test path fits");

    let unresolved = ParsedTypeRef::Optional {
        inner: Box::new(ParsedTypeRef::Named {
            name: maybe_name,
            span: None,
            local_binding: None,
        }),
        span: None,
    };
    let declaration_table = Rc::new(TopLevelDeclarationTable::new(
        Vec::new(),
        &PathInternerFork::empty(),
    ));
    let mut type_environment = TypeEnvironment::new();
    let const_values = ConstValueStore::default();
    let mut visible_type_aliases = FxHashMap::default();
    visible_type_aliases.insert(
        maybe_name,
        crate::compiler_frontend::headers::binding_environment::SourceDeclarationTarget::Local(
            maybe_path.to_owned(),
        ),
    );

    let mut resolved_type_aliases = FxHashMap::default();
    resolved_type_aliases.insert(
        maybe_path,
        ResolvedTypeAlias {
            target_type_id: type_environment.intern_option(type_environment.builtins().string),
            declaration_span: None,
        },
    );

    let mut resolution_context = TypeResolutionContext {
        declaration_table: &declaration_table,
        const_values: &const_values,
        visible_declaration_ids: None,
        visible_external_symbols: None,
        visible_source_bindings: None,
        visible_type_aliases: Some(&visible_type_aliases),
        resolved_type_aliases: Some(&resolved_type_aliases),
        generic_declarations_by_path: None,
        generic_parameters: None,
        generic_substitutions: None,
        type_environment: &mut type_environment,
        visible_namespace_records: None,
        trait_environment: None,
        trait_evidence_environment: None,
        visible_trait_names: None,
        skip_unknown_type_name_candidates: false,
        excluded_unknown_type_name: None,
    };

    let error = resolve_parsed_type_annotation(
        &unresolved,
        None,
        &mut resolution_context,
        &mut string_table,
        None,
    )
    .expect_err("alias-expanded nested option should fail");

    let compact = compact_bag_for_test(DiagnosticBag::from(error), None);
    let diagnostic = compact
        .first()
        .expect("nested optional annotation should compact");
    let facts = diagnostic
        .family_view::<InvalidTypeAnnotationView>()
        .expect("nested optional annotation should retain typed facts");
    assert_eq!(facts.code, InvalidTypeAnnotationCode::NestedOptional);
}

#[test]
fn resolves_named_types_recursively_in_composite_types() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let point_name = string_table.intern("Point");
    let point_path = path_fork
        .try_intern_portable_path("Point", &mut string_table)
        .expect("test path fits");

    let mut type_environment = TypeEnvironment::new();
    let (_, point_type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: point_path.to_owned(),
        fields: Box::new([]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let declarations = vec![Declaration {
        id: point_path,
        type_id: point_type_id,
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Shell(DeclarationShell::Custom),
        binding_span: None,
        config_contract: None,
    }];
    let declaration_table = Rc::new(TopLevelDeclarationTable::new(declarations, &path_fork));
    let const_values = ConstValueStore::default();
    let mut resolution_context = TypeResolutionContext::from_declaration_table(
        &declaration_table,
        &mut type_environment,
        &const_values,
    );
    let unresolved = ParsedTypeRef::Collection {
        element: Box::new(ParsedTypeRef::Optional {
            inner: Box::new(ParsedTypeRef::Named {
                name: point_name,
                span: None,
                local_binding: None,
            }),
            span: None,
        }),
        span: None,
        fixed_capacity: None,
    };

    let resolved = resolve_parsed_type_annotation(
        &unresolved,
        None,
        &mut resolution_context,
        &mut string_table,
        None,
    )
    .expect("named type resolution should succeed");
    let collection_type_id = resolved.type_id.expect("collection should have a TypeId");
    let option_type_id = resolution_context
        .type_environment
        .collection_element_type(collection_type_id)
        .expect("collection should retain its option element type");

    assert_eq!(
        resolution_context
            .type_environment
            .option_inner_type(option_type_id),
        Some(point_type_id)
    );
}

#[test]
fn resolves_generic_instance_base_to_canonical_nominal_path() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let box_name = string_table.intern("Box");
    let t_name = string_table.intern("T");
    let box_path = path_fork
        .try_intern_portable_path("Box", &mut string_table)
        .expect("test path fits");
    let mut type_environment = TypeEnvironment::new();
    let const_values = ConstValueStore::default();
    let box_type_id = register_single_parameter_struct(&mut type_environment, &box_path, t_name);
    let declarations = vec![Declaration {
        id: box_path.to_owned(),
        type_id: box_type_id,
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Shell(DeclarationShell::Custom),
        binding_span: None,
        config_contract: None,
    }];
    let mut generic_declarations = FxHashMap::default();
    generic_declarations.insert(box_path.to_owned(), GenericDeclarationKind::Custom);

    let declaration_table = Rc::new(TopLevelDeclarationTable::new(declarations, &path_fork));
    let mut resolution_context = TypeResolutionContext {
        declaration_table: &declaration_table,
        const_values: &const_values,
        visible_declaration_ids: None,
        visible_external_symbols: None,
        visible_source_bindings: None,
        visible_type_aliases: None,
        resolved_type_aliases: None,
        generic_declarations_by_path: Some(&generic_declarations),
        generic_parameters: None,
        generic_substitutions: None,
        type_environment: &mut type_environment,
        visible_namespace_records: None,
        trait_environment: None,
        trait_evidence_environment: None,
        visible_trait_names: None,
        skip_unknown_type_name_candidates: false,
        excluded_unknown_type_name: None,
    };
    let unresolved = ParsedTypeRef::Applied {
        base: Box::new(ParsedTypeRef::Named {
            name: box_name,
            span: None,
            local_binding: None,
        }),
        arguments: vec![ParsedTypeRef::Named {
            name: string_table.intern("String"),
            span: None,
            local_binding: None,
        }],
        span: None,
    };

    let resolved = resolve_parsed_type_annotation(
        &unresolved,
        None,
        &mut resolution_context,
        &mut string_table,
        None,
    )
    .expect("generic base should resolve");
    let instance_type_id = resolved
        .type_id
        .expect("generic instance should have a TypeId");
    let expected_base = resolution_context
        .type_environment
        .nominal_id_for_path(&box_path)
        .expect("Box should retain its nominal identity");
    let Some(TypeDefinition::GenericInstance(instance)) =
        resolution_context.type_environment.get(instance_type_id)
    else {
        panic!("the resolved generic type should be a registered instance");
    };

    assert_eq!(instance.base, expected_base);
    assert_eq!(
        resolution_context
            .type_environment
            .nominal_path_by_id(instance.base),
        Some(&box_path)
    );
    assert_eq!(instance.arguments.as_ref(), &[builtin_type_ids::STRING]);
}

#[test]
fn generic_instance_resolution_rejects_wrong_arity() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let box_name = string_table.intern("Box");
    let t_name = string_table.intern("T");
    let unresolved = ParsedTypeRef::Applied {
        base: Box::new(ParsedTypeRef::Named {
            name: box_name,
            span: None,
            local_binding: None,
        }),
        arguments: vec![
            ParsedTypeRef::Named {
                name: string_table.intern("String"),
                span: None,
                local_binding: None,
            },
            ParsedTypeRef::BuiltinFixedScalar {
                scalar: FixedScalar::I32,
                span: None,
            },
        ],
        span: None,
    };

    let box_path = path_fork
        .try_intern_portable_path("Box", &mut string_table)
        .expect("test path fits");
    let mut type_environment = TypeEnvironment::new();
    let const_values = ConstValueStore::default();
    let box_type_id = register_single_parameter_struct(&mut type_environment, &box_path, t_name);
    let declarations = vec![Declaration {
        id: box_path.to_owned(),
        type_id: box_type_id,
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Shell(DeclarationShell::Custom),
        binding_span: None,
        config_contract: None,
    }];
    let mut generic_declarations = FxHashMap::default();
    generic_declarations.insert(box_path, GenericDeclarationKind::Custom);

    let declaration_table = Rc::new(TopLevelDeclarationTable::new(declarations, &path_fork));
    let mut resolution_context = TypeResolutionContext {
        declaration_table: &declaration_table,
        const_values: &const_values,
        visible_declaration_ids: None,
        visible_external_symbols: None,
        visible_source_bindings: None,
        visible_type_aliases: None,
        resolved_type_aliases: None,
        generic_declarations_by_path: Some(&generic_declarations),
        generic_parameters: None,
        generic_substitutions: None,
        type_environment: &mut type_environment,
        visible_namespace_records: None,
        trait_environment: None,
        trait_evidence_environment: None,
        visible_trait_names: None,
        skip_unknown_type_name_candidates: false,
        excluded_unknown_type_name: None,
    };

    let error = resolve_parsed_type_annotation(
        &unresolved,
        None,
        &mut resolution_context,
        &mut string_table,
        None,
    )
    .expect_err("wrong generic arity should fail");

    let compact = compact_bag_for_test(DiagnosticBag::from(error), None);
    let diagnostic = compact.first().expect("wrong generic arity should compact");
    let facts = diagnostic
        .family_view::<InvalidGenericInstantiationView>()
        .expect("wrong generic arity should retain typed facts");
    assert!(matches!(
        facts.shape,
        GenericInstantiationShape::WrongArgumentCount {
            type_name: Some(name),
            expected: 1,
            found: 2,
        } if name == box_name
    ));
}

#[test]
fn bare_generic_type_name_requires_type_arguments() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let box_name = string_table.intern("Box");
    let t_name = string_table.intern("T");
    let unresolved = ParsedTypeRef::Named {
        name: box_name,
        span: None,
        local_binding: None,
    };

    let box_path = path_fork
        .try_intern_portable_path("Box", &mut string_table)
        .expect("test path fits");
    let mut type_environment = TypeEnvironment::new();
    let const_values = ConstValueStore::default();
    let box_type_id = register_single_parameter_struct(&mut type_environment, &box_path, t_name);
    let declarations = vec![Declaration {
        id: box_path.to_owned(),
        type_id: box_type_id,
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Shell(DeclarationShell::Custom),
        binding_span: None,
        config_contract: None,
    }];
    let mut generic_declarations = FxHashMap::default();
    generic_declarations.insert(box_path, GenericDeclarationKind::Custom);

    let declaration_table = Rc::new(TopLevelDeclarationTable::new(declarations, &path_fork));
    let mut resolution_context = TypeResolutionContext {
        declaration_table: &declaration_table,
        const_values: &const_values,
        visible_declaration_ids: None,
        visible_external_symbols: None,
        visible_source_bindings: None,
        visible_type_aliases: None,
        resolved_type_aliases: None,
        generic_declarations_by_path: Some(&generic_declarations),
        generic_parameters: None,
        generic_substitutions: None,
        type_environment: &mut type_environment,
        visible_namespace_records: None,
        trait_environment: None,
        trait_evidence_environment: None,
        visible_trait_names: None,
        skip_unknown_type_name_candidates: false,
        excluded_unknown_type_name: None,
    };

    let error = resolve_parsed_type_annotation(
        &unresolved,
        None,
        &mut resolution_context,
        &mut string_table,
        None,
    )
    .expect_err("bare generic type name should fail");

    let compact = compact_bag_for_test(DiagnosticBag::from(error), None);
    let diagnostic = compact
        .first()
        .expect("missing generic arguments should compact");
    let facts = diagnostic
        .family_view::<InvalidGenericInstantiationView>()
        .expect("missing generic arguments should retain typed facts");
    assert!(matches!(
        facts.shape,
        GenericInstantiationShape::MissingTypeArguments {
            type_name: Some(name),
        } if name == box_name
    ));
}

#[test]
fn unknown_named_type_reports_consistent_error() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let missing = string_table.intern("Missing");

    let unresolved = ParsedTypeRef::Named {
        name: missing,
        span: None,
        local_binding: None,
    };
    let declaration_table = Rc::new(TopLevelDeclarationTable::new(
        vec![],
        &PathInternerFork::empty(),
    ));
    let mut type_environment = TypeEnvironment::new();
    let const_values = ConstValueStore::default();
    let mut resolution_context = TypeResolutionContext::from_declaration_table(
        &declaration_table,
        &mut type_environment,
        &const_values,
    );

    let error = resolve_parsed_type_annotation(
        &unresolved,
        None,
        &mut resolution_context,
        &mut string_table,
        None,
    )
    .expect_err("unknown type should fail");

    let compact = compact_bag_for_test(DiagnosticBag::from(error), None);
    let diagnostic = compact.first().expect("unknown type should compact");
    assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0035");
    let facts = diagnostic
        .family_view::<UnknownTypeNameView>()
        .expect("unknown type should retain typed name facts");
    assert_eq!(facts.name, missing);
}

#[test]
fn unresolved_generic_argument_does_not_intern_instance() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let box_name = string_table.intern("Box");
    let first_parameter = string_table.intern("T");
    let second_parameter = string_table.intern("U");
    let box_path = path_fork
        .try_intern_portable_path("Box", &mut string_table)
        .expect("test path fits");
    let mut type_environment = TypeEnvironment::new();
    let generic_parameters = type_environment.register_generic_parameter_list(
        [
            (TypeParameterId(0), first_parameter),
            (TypeParameterId(1), second_parameter),
        ]
        .into_iter(),
        &FxHashMap::default(),
    );
    let (_, box_type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: box_path.to_owned(),
        fields: Box::new([]),
        generic_parameters: Some(generic_parameters.list_id),
        variants: Box::new([]),
    });
    let declarations = vec![Declaration {
        id: box_path.to_owned(),
        type_id: box_type_id,
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Shell(DeclarationShell::Custom),
        binding_span: None,
        config_contract: None,
    }];
    let mut generic_declarations = FxHashMap::default();
    generic_declarations.insert(box_path, GenericDeclarationKind::Custom);
    let declaration_table = Rc::new(TopLevelDeclarationTable::new(declarations, &path_fork));
    let const_values = ConstValueStore::default();
    let mut resolution_context = TypeResolutionContext {
        declaration_table: &declaration_table,
        const_values: &const_values,
        visible_declaration_ids: None,
        visible_external_symbols: None,
        visible_source_bindings: None,
        visible_type_aliases: None,
        resolved_type_aliases: None,
        generic_declarations_by_path: Some(&generic_declarations),
        generic_parameters: None,
        generic_substitutions: None,
        type_environment: &mut type_environment,
        visible_namespace_records: None,
        trait_environment: None,
        trait_evidence_environment: None,
        visible_trait_names: None,
        skip_unknown_type_name_candidates: false,
        excluded_unknown_type_name: None,
    };
    let missing_type = string_table.intern("Missing");
    let unresolved = ParsedTypeRef::Applied {
        base: Box::new(ParsedTypeRef::Named {
            name: box_name,
            span: None,
            local_binding: None,
        }),
        arguments: vec![
            ParsedTypeRef::Named {
                name: string_table.intern("String"),
                span: None,
                local_binding: None,
            },
            ParsedTypeRef::Named {
                name: missing_type,
                span: None,
                local_binding: None,
            },
        ],
        span: None,
    };

    let error = resolve_parsed_type_annotation(
        &unresolved,
        None,
        &mut resolution_context,
        &mut string_table,
        None,
    )
    .expect_err("an unresolved generic argument must fail");
    let compact = compact_bag_for_test(DiagnosticBag::from(error), None);
    let diagnostic = compact
        .first()
        .expect("unresolved generic argument should compact");
    assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0035");
    let facts = diagnostic
        .family_view::<UnknownTypeNameView>()
        .expect("unresolved generic argument should retain typed name facts");
    assert_eq!(facts.name, missing_type);
    let interned_generic_instances = (0..128)
        .filter(|id| {
            matches!(
                resolution_context.type_environment.get(TypeId(*id)),
                Some(TypeDefinition::GenericInstance(_))
            )
        })
        .count();
    assert_eq!(
        interned_generic_instances, 0,
        "unresolved generic arguments must not intern a truncated instance"
    );
}

#[test]
fn parses_collection_with_capacity() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            numeric_token("64", &mut string_table),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("collection with capacity should parse");

    assert!(matches!(
        &parsed,
        ParsedTypeRef::Collection {
            fixed_capacity: Some(ParsedCollectionCapacity::Literal { value: 64, .. }),
            ..
        }
    ));
    assert!(matches!(
        &parsed,
        ParsedTypeRef::Collection { element, .. }
            if matches!(
                **element,
                ParsedTypeRef::BuiltinFixedScalar {
                    scalar: FixedScalar::I32,
                    span: Some(_),
                }
            )
    ));
}

#[test]
fn parses_collection_without_capacity() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("collection without capacity should parse");

    assert!(matches!(
        parsed,
        ParsedTypeRef::Collection {
            element,
            span: Some(_),
            fixed_capacity: None,
        } if matches!(
            *element,
            ParsedTypeRef::BuiltinFixedScalar {
                scalar: FixedScalar::I32,
                span: Some(_),
            }
        )
    ));
}

#[test]
fn rejects_old_post_element_collection_capacity_syntax() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            token(TokenTag::DATATYPE_I32),
            numeric_token("64", &mut string_table),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::DeclarationTarget,
            &mut string_table,
        )
        .expect_err("old post-element capacity syntax should not parse"),
    );

    assert_diagnostic_family_view::<ExpectedTokenView>(
        error,
        |facts| {
            facts.expected == DiagnosticToken::from_static_tag(TokenTag::TEMPLATE_CLOSE)
                && facts
                    .found
                    .is_some_and(|found| found.tag() == TokenTag::NUMERIC_LITERAL)
        },
        "ExpectedToken(TemplateClose, NumericLiteral(64))",
    );
}

#[test]
fn parses_collection_with_generic_element_and_capacity() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let box_name = string_table.intern("Box");
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            numeric_token("16", &mut string_table),
            symbol_token(box_name),
            token(TokenTag::OF),
            token(TokenTag::TEMPLATE_HEAD),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("collection with generic element and capacity should parse");

    let ParsedTypeRef::Collection {
        fixed_capacity: Some(ParsedCollectionCapacity::Literal { value: 16, .. }),
        element,
        ..
    } = parsed
    else {
        panic!("expected a fixed collection of capacity 16");
    };
    let ParsedTypeRef::Applied {
        base, arguments, ..
    } = *element
    else {
        panic!("expected a generic element type");
    };
    assert!(matches!(*base, ParsedTypeRef::Named { name, .. } if name == box_name));
    let [
        ParsedTypeRef::Collection {
            element,
            fixed_capacity: None,
            ..
        },
    ] = arguments.as_slice()
    else {
        panic!("expected a single growable collection argument");
    };
    assert!(matches!(
        **element,
        ParsedTypeRef::BuiltinFixedScalar {
            scalar: FixedScalar::I32,
            ..
        }
    ));
}

#[test]
fn rejects_collection_capacity_arithmetic_before_optional_element() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let capacity_name = string_table.intern("capacity");
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(capacity_name),
            token(TokenTag::ADD),
            numeric_token("16", &mut string_table),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::QUESTION_MARK),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::DeclarationTarget,
            &mut string_table,
        )
        .expect_err("arithmetic in capacity position should be rejected"),
    );

    assert_diagnostic_family_view::<InvalidCollectionTypeView>(
        error,
        |facts| facts.reason == InvalidCollectionTypeCode::CapacityNotConstant,
        "InvalidCollectionType(CapacityNotConstant)",
    );
}

#[test]
fn parses_nested_fixed_collection_bare_capacity_constants() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let rows_name = string_table.intern("rows");
    let cols_name = string_table.intern("cols");
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(rows_name),
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(cols_name),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("nested fixed collection should parse");

    let ParsedTypeRef::Collection {
        fixed_capacity: Some(rows_capacity),
        element,
        ..
    } = parsed
    else {
        panic!("expected outer fixed collection");
    };
    assert!(
        matches!(rows_capacity, ParsedCollectionCapacity::BareConstant { name, .. } if name == rows_name)
    );

    let ParsedTypeRef::Collection {
        fixed_capacity: Some(cols_capacity),
        element: inner_element,
        ..
    } = *element
    else {
        panic!("expected inner fixed collection element");
    };
    assert!(
        matches!(cols_capacity, ParsedCollectionCapacity::BareConstant { name, .. } if name == cols_name)
    );
    assert!(matches!(
        *inner_element,
        ParsedTypeRef::BuiltinFixedScalar {
            scalar: FixedScalar::I32,
            span: Some(_),
        }
    ));
}

#[test]
fn parses_namespaced_type_using_member_name_case() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let namespace_name = string_table.intern("canvas");
    let type_name = string_table.intern("Canvas2d");
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(namespace_name),
            token(TokenTag::DOT),
            symbol_token(type_name),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("namespaced collection element should parse");

    assert!(matches!(parsed, ParsedTypeRef::Collection {
        fixed_capacity: None,
        element,
        ..
    } if matches!(element.as_ref(), ParsedTypeRef::Qualified { path, .. }
        if path == &vec![namespace_name, type_name]
    )));
}

#[test]
fn rejects_capacity_without_element_in_signatures() {
    let error = parse_type_source_error("[8]", TypeAnnotationContext::SignatureParameter);
    assert_diagnostic_family_view::<InvalidCollectionTypeView>(
        error,
        |facts| facts.reason == InvalidCollectionTypeCode::ShorthandCapacityNotAllowed,
        "InvalidCollectionType(ShorthandCapacityNotAllowed)",
    );
}

#[test]
fn collection_element_name_does_not_depend_on_spelling_case() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("unknown_type");
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(name),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );
    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::TypeAliasTarget,
        &mut string_table,
    )
    .expect("a lone symbol is parsed as a named element, not a capacity");
    assert!(
        matches!(&parsed, ParsedTypeRef::Collection { element, fixed_capacity: None, .. }
            if matches!(element.as_ref(), ParsedTypeRef::Named { name: actual, .. } if *actual == name)
        )
    );
}

#[test]
fn bracket_type_requires_an_element_and_braces_do_not_start_a_type() {
    for (source, found) in [
        ("[]", TokenTag::TEMPLATE_CLOSE),
        ("{I32}", TokenTag::OPEN_CURLY),
        ("[capacity {I32}]", TokenTag::OPEN_CURLY),
    ] {
        let error = parse_type_source_error(source, TypeAnnotationContext::DeclarationTarget);
        assert_diagnostic_family_view::<InvalidTypeAnnotationView>(
            error,
            |facts| {
                facts.code == InvalidTypeAnnotationCode::ExpectedTypeAnnotation
                    && facts.token == Some(DiagnosticToken::from_static_tag(found))
            },
            "InvalidTypeAnnotation(ExpectedTypeAnnotation)",
        );
    }
}

#[test]
fn rejects_collection_type_missing_close_bracket_with_expected_token() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::DeclarationTarget,
            &mut string_table,
        )
        .expect_err("missing collection close delimiter should fail"),
    );

    assert_diagnostic_family_view::<ExpectedTokenView>(
        error,
        |facts| {
            facts.expected == DiagnosticToken::from_static_tag(TokenTag::TEMPLATE_CLOSE)
                && facts.found == Some(DiagnosticToken::from_static_tag(TokenTag::EOF))
        },
        "ExpectedToken(TemplateClose)",
    );
}

// -------------------------------------------------------------
//  Map type syntax parsing tests
// -------------------------------------------------------------

#[test]
fn parses_simple_map_type() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ARROW),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("simple map type should parse");

    assert!(matches!(parsed, ParsedTypeRef::Map {
        key,
        value,
        ..
    } if matches!(*key, ParsedTypeRef::Named { name, .. } if string_table.resolve(name) == "String")
        && matches!(*value, ParsedTypeRef::BuiltinFixedScalar { .. })
    ));
}

#[test]
fn parses_map_type_with_collection_value() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ARROW),
            token(TokenTag::TEMPLATE_HEAD),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::SignatureParameter,
        &mut string_table,
    )
    .expect("map with collection value should parse");

    assert!(matches!(parsed, ParsedTypeRef::Map {
        ref key,
        ref value,
        ..
    } if matches!(**key, ParsedTypeRef::Named { name, .. } if string_table.resolve(name) == "String")
        && matches!(**value, ParsedTypeRef::Collection { ref element, .. }
            if matches!(**element, ParsedTypeRef::BuiltinFixedScalar { .. })
        )
    ));
}

#[test]
fn parses_map_type_with_nested_map_value() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ARROW),
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ARROW),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::SignatureReturn,
        &mut string_table,
    )
    .expect("map with nested map value should parse");

    assert!(matches!(parsed, ParsedTypeRef::Map {
        key,
        value,
        ..
    } if matches!(*key, ParsedTypeRef::Named { name, .. } if string_table.resolve(name) == "String")
        && matches!(*value, ParsedTypeRef::Map { .. })
    ));
}

#[test]
fn parses_map_type_in_parameter_context() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            token(TokenTag::DATATYPE_BOOL),
            token(TokenTag::ARROW),
            symbol_token(string_table.intern("String")),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::SignatureParameter,
        &mut string_table,
    )
    .expect("map type in parameter context should parse");

    assert!(matches!(parsed, ParsedTypeRef::Map { .. }));
}

#[test]
fn rejects_map_type_with_empty_key() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            token(TokenTag::ARROW),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::DeclarationTarget,
            &mut string_table,
        )
        .expect_err("empty map key should fail"),
    );

    assert_diagnostic_family_view::<InvalidMapTypeView>(
        error,
        |facts| facts.reason == InvalidMapTypeCode::EmptyMapKeyType,
        "InvalidMapType(EmptyMapKeyType)",
    );
}

#[test]
fn rejects_map_type_with_empty_value() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ARROW),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::DeclarationTarget,
            &mut string_table,
        )
        .expect_err("empty map value should fail"),
    );

    assert_diagnostic_family_view::<InvalidMapTypeView>(
        error,
        |facts| facts.reason == InvalidMapTypeCode::EmptyMapValueType,
        "InvalidMapType(EmptyMapValueType)",
    );
}

#[test]
fn rejects_map_type_with_multiple_separators() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ARROW),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::ARROW),
            token(TokenTag::DATATYPE_BOOL),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::DeclarationTarget,
            &mut string_table,
        )
        .expect_err("multiple map separators should fail"),
    );

    assert_diagnostic_family_view::<InvalidMapTypeView>(
        error,
        |facts| facts.reason == InvalidMapTypeCode::MultipleMapSeparators,
        "InvalidMapType(MultipleMapSeparators)",
    );
}

#[test]
fn rejects_fixed_capacity_map_syntax_on_key_side() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            numeric_token("4", &mut string_table),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ARROW),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::SignatureParameter,
            &mut string_table,
        )
        .expect_err("fixed capacity on key side should fail"),
    );

    assert_diagnostic_family_view::<InvalidMapTypeView>(
        error,
        |facts| facts.reason == InvalidMapTypeCode::FixedCapacityNotAllowed,
        "InvalidMapType(FixedCapacityNotAllowed)",
    );
}

#[test]
fn rejects_fixed_capacity_map_syntax_on_value_side() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ARROW),
            numeric_token("4", &mut string_table),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::SignatureParameter,
            &mut string_table,
        )
        .expect_err("fixed capacity on value side should fail"),
    );

    assert_diagnostic_family_view::<InvalidMapTypeView>(
        error,
        |facts| facts.reason == InvalidMapTypeCode::FixedCapacityNotAllowed,
        "InvalidMapType(FixedCapacityNotAllowed)",
    );
}

#[test]
fn rejects_named_capacity_map_syntax() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let capacity_name = string_table.intern("capacity");
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(capacity_name),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ARROW),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::SignatureParameter,
            &mut string_table,
        )
        .expect_err("named capacity on map key side should fail"),
    );

    assert_diagnostic_family_view::<InvalidMapTypeView>(
        error,
        |facts| facts.reason == InvalidMapTypeCode::FixedCapacityNotAllowed,
        "InvalidMapType(FixedCapacityNotAllowed)",
    );
}

#[test]
fn rejects_postfix_capacity_map_syntax_with_colon() {
    let error = parse_type_source_error(
        "[String -> I32:5]",
        TypeAnnotationContext::SignatureParameter,
    );

    assert_diagnostic_family_view::<InvalidMapTypeView>(
        error,
        |facts| facts.reason == InvalidMapTypeCode::FixedCapacityNotAllowed,
        "InvalidMapType(FixedCapacityNotAllowed)",
    );
}

#[test]
fn rejects_postfix_numeric_capacity_on_either_map_side() {
    for source in ["[String -> I32 5]", "[String 5 -> I32]"] {
        let error = parse_type_source_error(source, TypeAnnotationContext::SignatureParameter);
        assert_diagnostic_family_view::<InvalidMapTypeView>(
            error,
            |facts| facts.reason == InvalidMapTypeCode::FixedCapacityNotAllowed,
            "InvalidMapType(FixedCapacityNotAllowed)",
        );
    }
}

#[test]
fn rejects_a_colon_before_the_map_separator_at_the_colon() {
    let source = "[String:5 -> I32]";
    let error = parse_type_source_error(source, TypeAnnotationContext::SignatureParameter);
    let mut spans = ExtendedSpanBuilder::new();
    let colon =
        LocalSpan::exact(source.find(':').unwrap() as u32, 1, &mut spans).expect("colon span fits");
    assert_eq!(
        error.primary_span(),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, colon))
    );
    assert_diagnostic_family_view::<ExpectedTokenView>(
        error,
        |facts| {
            facts.expected == DiagnosticToken::from_static_tag(TokenTag::TEMPLATE_CLOSE)
                && facts.found
                    == Some(DiagnosticToken::from_static_tag(
                        TokenTag::START_TEMPLATE_BODY,
                    ))
        },
        "ExpectedToken(TemplateClose)",
    );
}

#[test]
fn rejects_retired_and_tight_map_separators_at_the_separator() {
    for (source, separator, spacing) in [
        ("[String = I32]", "=", false),
        ("[= I32]", "=", false),
        ("[=]", "=", false),
        ("[String -> I32 = Bool]", "=", false),
        ("[String->I32]", "->", true),
        ("[String-> I32]", "->", true),
        ("[String ->I32]", "->", true),
    ] {
        let error = parse_type_source_error(source, TypeAnnotationContext::SignatureParameter);
        let mut spans = ExtendedSpanBuilder::new();
        let start = source.rfind(separator).expect("authored separator") as u32;
        let span = LocalSpan::exact(start, separator.len() as u32, &mut spans).expect("span fits");
        assert_eq!(
            error.primary_span(),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, span)),
            "{source}"
        );
        assert_diagnostic_family_view::<CommonSyntaxMistakeView>(
            error,
            |facts| match facts.reason {
                CommonSyntaxMistakeCode::MapEqualsSeparator => !spacing,
                CommonSyntaxMistakeCode::InvalidSymbolicSpacing => spacing,
                _ => false,
            },
            source,
        );
    }
}

#[test]
fn map_separator_inside_nested_brackets_is_ignored() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let stream = stream_from_tokens(
        vec![
            token(TokenTag::TEMPLATE_HEAD),
            token(TokenTag::TEMPLATE_HEAD),
            symbol_token(string_table.intern("String")),
            token(TokenTag::ARROW),
            token(TokenTag::DATATYPE_I32),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::ARROW),
            token(TokenTag::DATATYPE_BOOL),
            token(TokenTag::TEMPLATE_CLOSE),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::DeclarationTarget,
        &mut string_table,
    )
    .expect("map with inner map key should parse");

    assert!(matches!(parsed, ParsedTypeRef::Map {
        key,
        value,
        ..
    } if matches!(*key, ParsedTypeRef::Map { .. })
        && matches!(*value, ParsedTypeRef::BuiltinBool { .. })
    ));
}

#[test]
fn map_type_walker_visits_named_types_in_key_and_value() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let key_name = string_table.intern("MyKey");
    let value_name = string_table.intern("MyValue");

    let parsed = ParsedTypeRef::Map {
        key: Box::new(ParsedTypeRef::Named {
            name: key_name,
            span: None,
            local_binding: None,
        }),
        value: Box::new(ParsedTypeRef::Named {
            name: value_name,
            span: None,
            local_binding: None,
        }),
        span: None,
    };

    let mut found = Vec::new();
    crate::compiler_frontend::declaration_syntax::type_syntax::for_each_named_type_in_parsed_ref(
        &parsed,
        &mut |reference| found.push(reference),
    );

    assert_eq!(
        found,
        vec![
            ParsedNamedTypeReference::Bare {
                name: key_name,
                span: None,
                local_binding: None,
            },
            ParsedNamedTypeReference::Bare {
                name: value_name,
                span: None,
                local_binding: None,
            },
        ]
    );
}

#[test]
fn named_type_walker_preserves_qualified_path() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let root = string_table.intern("models");
    let member = string_table.intern("Names");
    let parsed = ParsedTypeRef::Qualified {
        path: vec![root, member],
        span: None,
        local_binding: None,
    };

    let mut found = Vec::new();
    crate::compiler_frontend::declaration_syntax::type_syntax::for_each_named_type_in_parsed_ref(
        &parsed,
        &mut |reference| found.push(reference),
    );

    assert_eq!(
        found,
        vec![ParsedNamedTypeReference::Qualified {
            path: &[root, member],
            span: None,
            local_binding: None,
        }]
    );
}

#[test]
fn parses_qualified_type_with_three_segments() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let root_name = string_table.intern("io");
    let child_name = string_table.intern("input");
    let type_name = string_table.intern("Input");
    let stream = stream_from_tokens(
        vec![
            symbol_token(root_name),
            token(TokenTag::DOT),
            symbol_token(child_name),
            token(TokenTag::DOT),
            symbol_token(type_name),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let parsed = parse_type_annotation_test(
        &stream,
        TypeAnnotationContext::SignatureParameter,
        &mut string_table,
    )
    .expect("qualified type should parse");

    assert!(matches!(parsed, ParsedTypeRef::Qualified { path, .. }
        if path == vec![root_name, child_name, type_name]
    ));
}

#[test]
fn rejects_generic_application_on_qualified_base() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let root_name = string_table.intern("io");
    let child_name = string_table.intern("input");
    let type_name = string_table.intern("Input");
    let stream = stream_from_tokens(
        vec![
            symbol_token(root_name),
            token(TokenTag::DOT),
            symbol_token(child_name),
            token(TokenTag::DOT),
            symbol_token(type_name),
            token(TokenTag::OF),
            symbol_token(string_table.intern("T")),
            token(TokenTag::EOF),
        ],
        &mut string_table,
    );

    let error = unwrap_type_parse_diagnostic(
        parse_type_annotation_test(
            &stream,
            TypeAnnotationContext::SignatureParameter,
            &mut string_table,
        )
        .expect_err("generic application on qualified base should fail"),
    );

    assert_diagnostic_family_view::<InvalidGenericApplicationView>(
        error,
        |facts| facts.reason == GenericApplicationErrorReason::OnNonNamedType,
        "InvalidGenericApplication(OnNonNamedType)",
    );
}
