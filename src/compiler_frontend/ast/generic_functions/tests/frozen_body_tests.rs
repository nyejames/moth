//! Focused tests for frozen generic body and resource-default materialisation.
//!
//! WHAT: proves canonical token payloads reach a requester through one source-owned token
//! window, repeated spellings share one string entry, frozen resource defaults cross the
//! generated sidecar boundary through stable origins, and retained bodies stay `Send` without
//! owning a second token store.
//! WHY: the integration case `generic_parameter_default_file_value_success` owns authored
//! `@assets/logo.svg` syntax through Stage 0 resolution. These tests own the freeze-to-sidecar
//! seam from that resolved AST representation while keeping donor source identity explicit.

use super::super::{
    GenericFunctionBody, GenericFunctionInstantiationRequest, GenericFunctionTemplate,
    MaterialisedDonorContext,
};
use super::ModuleMaterialisationInput;
use super::artefact_emit::{ModuleMaterialisationContext, check_materialisation_row_identity};
use super::frozen_syntax::{SharedDonorIdentity, StableBodyCaptureFacts, StableBodySyntax};
use super::preparation_freeze::{ModuleMaterialisationCapture, ModuleMaterialisationPreparation};
use super::stable_types::GeneratedFoldedValueMaterialiser;
use crate::build_system::create_project_modules::compile_project_frontend;
use crate::builder_surface::BuilderSurface;
use crate::builder_surface::core_packages::register_core_random_package;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceResolutions;
use crate::compiler_frontend::ast::AstBuildResult;
use crate::compiler_frontend::ast::Stage0ResolutionFacts;
use crate::compiler_frontend::ast::ast_nodes::{AstNode, NodeKind};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::ExpressionOperationView;
use crate::compiler_frontend::ast::generic_bounds::evidence_for_type;
use crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::values::materialize_owned_folded_string;
use crate::compiler_frontend::ast::module_ast::scope_context::Stage0FileReference;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTraitIdentity, CanonicalTypeIdentity,
    ModulePrivateNominalIdentity, ModulePrivateTraitIdentity,
};
use crate::compiler_frontend::compiler_errors::{
    CompilationOutcome, InfrastructureFailure, InfrastructureFailureKind,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::unexpected_token_from_tag;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::render::terminal::format_guidance_view;
use crate::compiler_frontend::compiler_messages::render::terse::format_terse_diagnostic_reports;
use crate::compiler_frontend::datatypes::ids::GenericParameterListId;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::datatypes::{builtin_type_ids, environment::TypeEnvironment};
use crate::compiler_frontend::execution_constraints::{
    ConstraintObligations, ExecutionConstraint, SelectedMethod,
};
use crate::compiler_frontend::external_packages::{
    CallTarget, ExternalPackageRegistry, ExternalSymbolId,
};
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, OwnedFoldedStringPiece, PublicFoldedValue,
};
use crate::compiler_frontend::headers::binding_environment::{
    ResolvedQualifiedTarget, SourceFunctionTarget,
};
use crate::compiler_frontend::headers::parse_file_headers::{
    FileRole, HeaderParseOptions, bind_module_headers, prepare_file_from_tokens,
    prepare_header_syntax,
};
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::functions::HirFunctionOriginLookup;
use crate::compiler_frontend::hir::hir_builder::lower_module;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::module_compilation::ProviderMaterialisationRegistry;
use crate::compiler_frontend::module_compilation::generated::{
    GeneratedRequestProjectionFailure, install_generated_request_contracts,
};
use crate::compiler_frontend::numeric_text::token::NumericLiteralToken;
use crate::compiler_frontend::paths::file_references::{
    ResolvedFileMember, ResolvedFileReference, ResolvedFileReferenceOutcome,
    ResolvedFileReferenceTable, ResourceSourceId,
};
use crate::compiler_frontend::paths::module_resources::{ModuleResourceTable, ResourceId};
use crate::compiler_frontend::paths::module_roots::ModuleRootTable;
use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
use crate::compiler_frontend::paths::path_syntax::{PathSyntaxId, PathSyntaxTable};
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId, StableResourceOwnerId,
};
use crate::compiler_frontend::public_interface::PublicSemanticInterface;
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModulePrivateExecutableCategory,
    ModulePrivateExecutableIdentity, ModuleRootRole, OriginFunctionId, OriginTypeCategory,
    OriginTypeId, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, FrozenIdentityHandle, LocalSpan, SourceDatabase, SourceId,
};
use crate::compiler_frontend::source_packages::root_file::PreparedSourcePackageRoots;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{
    PathId, PathInternerBuilder, PathInternerFork,
};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tests::parse_support::{
    CONTENT_FILE, URL_FILE, content_outcome, parse_single_file_ast_build_result,
    parse_single_file_ast_build_result_with_path, tokenize_source_for_test, url_outcome,
};
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TestSourceTokensBuilder, TokenIndex, TokenRange, TokenTag, TokenViewError,
    TokenizerEntryMode,
};
use crate::compiler_frontend::traits::definitions::TraitRequirementKind;
use crate::compiler_frontend::traits::definitions::TraitVisibility;
use crate::compiler_frontend::{AstBuildRequest, CompilerFrontend};
use crate::projects::settings::Config;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use moth_lexical::numeric::grammar::{NumericExponentSign, NumericLiteralKind, NumericLiteralSign};
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// Rows captured with one generic body, in first-reference order.
fn frozen_rows(facts: &Stage0ResolutionFacts) -> Vec<&ResolvedFileReference<PublicFoldedValue>> {
    match facts {
        Stage0ResolutionFacts::FrozenGeneric(references) => references.iter().collect(),
        Stage0ResolutionFacts::Ordinary { .. } => panic!("a captured body retains frozen rows"),
    }
}

/// The one file selected by a captured reference.
///
/// A requester has its own resource registry, so no captured row may keep a donor handle.
fn frozen_member(
    facts: &Stage0ResolutionFacts,
    source: SourceId,
    path_syntax: PathSyntaxId,
) -> &ResolvedFileMember<PublicFoldedValue> {
    let Some(Stage0FileReference::Frozen(reference)) = facts.lookup(source, path_syntax) else {
        panic!("the body should retain a frozen path row");
    };
    let ResolvedFileReferenceOutcome::Files(members) = &reference.outcome else {
        panic!("the captured path should select a file: {reference:?}");
    };
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].resource, None);
    &members[0]
}

fn token_span() -> LocalSpan {
    LocalSpan::source_start()
}

fn sample_tokens(
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> (Arc<SourceTokens>, PathSyntaxId) {
    let numeric = NumericLiteralToken::new(
        NumericLiteralSign::Negative,
        string_table.intern("-12.5"),
        string_table.intern("12.5"),
        NumericLiteralKind::DecimalPoint,
        2,
        1,
        0,
        NumericExponentSign::None,
    );
    let mut path_syntax = PathSyntaxTable::with_source(SourceId::COMPILATION_ROOT);
    let path_id = path_syntax
        .try_push_for_source(
            path_fork
                .try_intern_components(&[
                    string_table.intern("provider"),
                    string_table.intern("CONST"),
                ])
                .expect("test path fits"),
            SourceId::COMPILATION_ROOT,
            token_span(),
        )
        .expect("test path syntax row should fit");
    let mut builder =
        TestSourceTokensBuilder::with_path_syntax(SourceId::COMPILATION_ROOT, path_syntax);
    builder
        .push_symbol(TokenTag::SYMBOL, string_table.intern("hello"), token_span())
        .expect("symbol fixture token should be valid");
    builder
        .push_symbol(
            TokenTag::STYLE_DIRECTIVE,
            string_table.intern("md"),
            token_span(),
        )
        .expect("style directive fixture token should be valid");
    builder
        .push_symbol(
            TokenTag::STRING_SLICE_LITERAL,
            string_table.intern("slice text"),
            token_span(),
        )
        .expect("string fixture token should be valid");
    builder
        .push_symbol(
            TokenTag::RAW_STRING_LITERAL,
            string_table.intern("raw text"),
            token_span(),
        )
        .expect("raw string fixture token should be valid");
    builder
        .push_char(TokenTag::CHAR_LITERAL, 'x', token_span())
        .expect("char fixture token should be valid");
    builder
        .push_bool(TokenTag::BOOL_LITERAL, true, token_span())
        .expect("boolean fixture token should be valid");
    builder
        .push_numeric(numeric, token_span())
        .expect("numeric fixture token should be valid");
    builder
        .push_path(TokenTag::PATH, path_id, token_span())
        .expect("path fixture token should be valid");
    builder
        .push_symbol(
            TokenTag::SYMBOL,
            string_table.intern("import"),
            token_span(),
        )
        .expect("import fixture token should be valid");
    builder
        .push_static(TokenTag::CHANNEL_RECEIVE, token_span())
        .expect("channel fixture token should be valid");
    (
        builder
            .finish()
            .expect("canonical token fixture should finish"),
        path_id,
    )
}

fn body_view(original: &Arc<SourceTokens>, declaration_path: PathId) -> GenericFunctionBody {
    let range = original
        .full_range()
        .expect("test token range must be in bounds");
    GenericFunctionBody::source(Arc::clone(original), range, None, declaration_path)
        .expect("test generic body should retain its checked source range")
}
fn capture_test_body(
    original: &Arc<SourceTokens>,
    source_file: &PathId,
    declaration_path: &PathId,
    path_fork: &PathInternerFork,
    source_table: &StringTable,
) -> StableBodySyntax {
    let source_file_id = original.source();

    let mut resolved_references = ResolvedFileReferenceTable::default();
    for (path_syntax, _) in original
        .path_syntax_table()
        .expect("test fixture should expose its path table")
        .iter()
    {
        resolved_references
            .push(ResolvedFileReference {
                source_file: source_file_id,
                path_syntax,
                class: URL_FILE,
                outcome: url_outcome("assets/test.svg", Some(ResourceSourceId::from_index(0))),
            })
            .expect("test path rows should be unique");
    }
    let facts =
        Stage0ResolutionFacts::ordinary(resolved_references, SourceDatabase::empty().into());
    let no_content_value = |_path: &PathId| -> Result<PublicFoldedValue, PreparedFailure> {
        Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "test body has no content value resolver",
        )
        .into())
    };
    let body = body_view(original, *declaration_path);
    let donor_identity = SharedDonorIdentity::freeze(source_table);
    StableBodySyntax::capture(
        &body,
        *source_file,
        path_fork,
        Some(&donor_identity),
        StableBodyCaptureFacts {
            qualified_references: Vec::new(),
            stage0_resolution_facts: Some(&facts),
            frozen_identity_handle: FrozenIdentityHandle::new(),
        },
        &no_content_value,
    )
    .expect("test body path rows should be resolved before capture")
}
fn canonical_tokens_with_path_syntax(
    source: SourceId,
    path_syntax: PathSyntaxTable,
    fill: impl FnOnce(&mut TestSourceTokensBuilder),
) -> Arc<SourceTokens> {
    let mut builder = TestSourceTokensBuilder::with_path_syntax(source, path_syntax);
    fill(&mut builder);
    builder
        .finish()
        .expect("canonical token fixture should finish")
}

/// Build a materialisation fork that retains the complete source path domain.
///
/// Frozen bodies keep build-wide `PathId`s directly, so an independent generated fork must inherit
/// every source node rather than relying on equal numeric IDs. Its string table is cloned for the
/// same reason: inherited path components retain their source-table `StringId`s.
fn generated_materialisation_domain(
    source_fork: &PathInternerFork,
    source_table: &StringTable,
) -> (PathInternerFork, StringTable) {
    (
        source_fork.fork_source().fork_for_module(),
        source_table.clone(),
    )
}

fn direct_content_body_fixture() -> (
    Arc<SourceTokens>,
    PathId,
    PathInternerFork,
    StringTable,
    Stage0ResolutionFacts,
    PathSyntaxId,
    StableResourceOriginId,
) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_file = path_fork
        .try_intern_portable_path("@mod.moth", &mut string_table)
        .expect("test path fits");
    let source_files = SourceDatabase::build(
        [PathBuf::from("@mod.moth"), PathBuf::from("@private.mtf")],
        Path::new("@mod.moth"),
        None,
        &mut string_table,
    )
    .expect("content fixture source identities should build");
    let body_file_id = source_files
        .get_by_canonical_path(Path::new("@mod.moth"))
        .expect("content fixture body source identity should be registered")
        .id;
    let path_span = LocalSpan::source_start();
    let mut path_syntax = PathSyntaxTable::with_source(body_file_id);
    let path_id = path_syntax
        .try_push_for_source(
            path_fork
                .try_intern_portable_path("@private.mtf", &mut string_table)
                .expect("test path fits"),
            body_file_id,
            path_span,
        )
        .expect("test path syntax row should fit");
    let mut builder = TestSourceTokensBuilder::with_path_syntax(body_file_id, path_syntax);
    builder
        .push_path(TokenTag::PATH, path_id, path_span)
        .expect("content path fixture token should be valid");
    let body = builder
        .finish()
        .expect("canonical content fixture should finish");

    let mut resolved_references = ResolvedFileReferenceTable::default();
    resolved_references
        .push(ResolvedFileReference {
            source_file: body_file_id,
            path_syntax: path_id,
            class: CONTENT_FILE,
            outcome: content_outcome(
                "private.mtf",
                source_files
                    .get_by_canonical_path(Path::new("@private.mtf"))
                    .expect("content fixture target identity should be registered")
                    .id,
            ),
        })
        .expect("content fixture path rows should be unique");
    let facts = Stage0ResolutionFacts::ordinary(resolved_references, source_files.into());
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("frozen-content-tests"),
        "main".to_owned(),
        ModuleRootRole::Normal,
    );
    let resource_origin = StableResourceOriginId::module_owned(
        module_origin,
        PortableResourcePath::from_relative_logical_path(Path::new("assets/private.svg"))
            .expect("content fixture resource path should be portable"),
    );
    (
        body,
        source_file,
        path_fork,
        string_table,
        facts,
        path_id,
        resource_origin,
    )
}

#[test]
fn frozen_content_value_captures_and_reinterns_resource_pieces() {
    let (body, source_file, path_fork, source_table, facts, _, resource_origin) =
        direct_content_body_fixture();
    let body = body_view(&body, source_file);
    let donor_identity = SharedDonorIdentity::freeze(&source_table);
    let frozen = StableBodySyntax::capture(
        &body,
        source_file,
        &path_fork,
        Some(&donor_identity),
        StableBodyCaptureFacts {
            qualified_references: Vec::new(),
            stage0_resolution_facts: Some(&facts),
            frozen_identity_handle: FrozenIdentityHandle::new(),
        },
        &|_| {
            Ok(PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
                OwnedFoldedStringPiece::Text("private content: ".to_owned()),
                OwnedFoldedStringPiece::Resource(resource_origin.clone(), 0),
            ])))
        },
    )
    .expect("ordinary content value should be captured before freezing");
    let path_id = frozen_rows(&frozen.resolution_facts)[0].path_syntax;
    let Some(PublicFoldedValue::String(value)) = &frozen_member(
        &frozen.resolution_facts,
        frozen.canonical_donor_file_id(),
        path_id,
    )
    .content
    else {
        panic!("content fixture should retain a folded content value");
    };
    assert!(matches!(
        value,
        OwnedFoldedString::Pieces(pieces)
            if matches!(pieces.as_slice(), [
                OwnedFoldedStringPiece::Text(_),
                OwnedFoldedStringPiece::Resource(origin, 0),
            ] if origin == &resource_origin)
    ));

    let (mut path_fork, mut generated_table) =
        generated_materialisation_domain(&path_fork, &source_table);
    let generated_source_file = path_fork
        .try_intern_portable_path("@mod.moth", &mut generated_table)
        .expect("test path fits");
    let materialised = frozen
        .materialise(generated_source_file, &mut path_fork)
        .expect("frozen content body should materialise");
    let Some(PublicFoldedValue::String(value)) = &frozen_member(
        &materialised.resolution_facts,
        frozen.canonical_donor_file_id(),
        path_id,
    )
    .content
    else {
        panic!("materialised content row should carry its folded value");
    };
    let module_resources = Rc::new(RefCell::new(ModuleResourceTable::new()));

    let string_value = materialize_owned_folded_string(value, &mut generated_table, |origin| {
        Ok(module_resources
            .borrow_mut()
            .intern_origin(origin.clone(), None))
    })
    .expect("frozen content value should lower to a structural string");
    let ConstStringValue::Pieces(pieces) = string_value else {
        panic!("resource-bearing content should remain a structural string");
    };
    let [
        ConstStringPiece::Text(prefix),
        ConstStringPiece::Resource(resource, 0),
    ] = pieces.as_slice()
    else {
        panic!("content should retain text and resource pieces, got {pieces:?}");
    };
    assert_eq!(generated_table.resolve(*prefix), "private content: ");
    let sidecar_resources = module_resources.borrow();
    assert_eq!(sidecar_resources.origins().len(), 1);
    assert_eq!(
        sidecar_resources
            .try_origin(*resource)
            .expect("sidecar resource handle should resolve")
            .origin,
        resource_origin,
    );
}

#[test]
fn missing_content_fold_fails_loudly_during_capture() {
    let (body, source_file, path_fork, source_table, facts, _, _) = direct_content_body_fixture();
    let body = body_view(&body, source_file);
    let donor_identity = SharedDonorIdentity::freeze(&source_table);
    let error = match StableBodySyntax::capture(
        &body,
        source_file,
        &path_fork,
        Some(&donor_identity),
        StableBodyCaptureFacts {
            qualified_references: Vec::new(),
            stage0_resolution_facts: Some(&facts),
            frozen_identity_handle: FrozenIdentityHandle::new(),
        },
        &|_| {
            Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "synthetic content constant was not folded before capture",
            )
            .into())
        },
    ) {
        Ok(_) => panic!("capture must reject content without a folded value"),
        Err(error) => error,
    };
    let PreparedFailure::Infrastructure(errors) = error else {
        panic!("expected infrastructure failure, got {error:?}");
    };
    let error = errors.primary;
    assert!(
        error
            .message
            .contains("synthetic content constant was not folded before capture"),
        "unexpected content capture error: {error:?}"
    );
}

#[test]
fn frozen_body_preserves_donor_range_and_path_spelling() {
    let mut source_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (original, _) = sample_tokens(&mut source_table, &mut path_fork);
    let source_file = path_fork
        .try_intern_portable_path("src/@mod.moth", &mut source_table)
        .expect("test path fits");
    let frozen = capture_test_body(
        &original,
        &source_file,
        &source_file,
        &path_fork,
        &source_table,
    );
    let (mut generated_path_fork, mut generated_table) =
        generated_materialisation_domain(&path_fork, &source_table);
    let generated_source_file = generated_path_fork
        .try_intern_portable_path("src/@mod.moth", &mut generated_table)
        .expect("test path fits");
    let path_id = frozen_rows(&frozen.resolution_facts)[0].path_syntax;
    let materialised = frozen
        .materialise(generated_source_file, &mut generated_path_fork)
        .expect("frozen body should materialise");
    assert_eq!(
        materialised.donor_file_id(),
        SourceId::COMPILATION_ROOT,
        "materialised generic syntax must retain its concrete donor identity",
    );
    let materialised_body = materialised
        .into_generic_body()
        .expect("materialised body should retain its checked range");
    let parse_owner = materialised_body.parse_owner();
    let owner = parse_owner.owner.as_ref();
    assert!(
        materialised_body
            .resolution_facts()
            .expect("materialised body should retain Stage 0 facts")
            .lookup(SourceId::COMPILATION_ROOT, path_id)
            .is_some(),
        "materialised facts must accept the same concrete donor identity",
    );

    assert_eq!(
        materialised_body.token_range(),
        frozen.token_range,
        "materialisation preserves the retained donor range",
    );
    assert_eq!(
        materialised_body.token_sequence(),
        frozen.token_sequence,
        "materialisation preserves the retained donor sequence",
    );
    let materialised_path_syntax = owner
        .path_syntax_table()
        .expect("the borrowed owner should retain donor path rows");
    let path = materialised_path_syntax
        .try_path(path_id)
        .expect("valid donor path handle")
        .root;
    assert_eq!(
        path_fork.render_portable(path, &source_table, &mut Vec::new()),
        "provider/CONST",
        "the retained path row preserves donor spelling",
    );
}

#[test]
fn frozen_body_keeps_declaration_path_distinct_from_owning_source_file() {
    let mut source_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (original, _) = sample_tokens(&mut source_table, &mut path_fork);
    let source_file = path_fork
        .try_intern_portable_path("src/@mod.moth", &mut source_table)
        .expect("test path fits");
    let declaration_path = path_fork
        .try_intern_child(source_file, source_table.intern("generic_fn"))
        .expect("test declaration path fits");

    let frozen = capture_test_body(
        &original,
        &source_file,
        &declaration_path,
        &path_fork,
        &source_table,
    );
    let (mut path_fork, mut generated_table) =
        generated_materialisation_domain(&path_fork, &source_table);
    let generated_source_file = path_fork
        .try_intern_portable_path("src/@mod.moth", &mut generated_table)
        .expect("test path fits");
    let materialised = frozen
        .materialise(generated_source_file, &mut path_fork)
        .expect("the frozen body should retain its distinct declaration and file identities");

    assert_eq!(
        path_fork.render_portable(
            materialised.declaration_path,
            &generated_table,
            &mut Vec::new(),
        ),
        "src/@mod.moth/generic_fn",
    );
    assert_eq!(
        materialised.donor_file_id(),
        SourceId::COMPILATION_ROOT,
        "the canonical owner identity must remain distinct from declaration paths",
    );
    let materialised_body = materialised
        .into_generic_body()
        .expect("materialised body should retain its checked range");
    let parse_owner = materialised_body.parse_owner();
    let owner = parse_owner.owner.as_ref();
    owner
        .path_syntax_table()
        .expect("the borrowed owner should retain donor path rows")
        .validate_file_owned_locations(SourceId::COMPILATION_ROOT)
        .expect("canonical path rows stay owned by the donor source file");
}

#[test]
fn frozen_body_preserves_multiple_referenced_canonical_path_expressions() {
    let mut source_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut path_syntax = PathSyntaxTable::with_source(SourceId::COMPILATION_ROOT);
    let base_span = LocalSpan::source_start();

    // The body references donor row 2 before donor row 0. Donor row 1 is deliberately
    // unreferenced, so retained facts must preserve the original donor handles and omit the
    // unreferenced row rather than inventing a second body-local handle domain.
    let first_donor_path = path_syntax
        .try_push_for_source(
            path_fork
                .try_intern_components(&[
                    source_table.intern("provider"),
                    source_table.intern("first"),
                ])
                .expect("test path fits"),
            SourceId::COMPILATION_ROOT,
            base_span,
        )
        .expect("test path syntax row should fit");
    let _unreferenced_donor_path = path_syntax
        .try_push_for_source(
            path_fork
                .try_intern_portable_path("provider/unused", &mut source_table)
                .expect("test path fits"),
            SourceId::COMPILATION_ROOT,
            base_span,
        )
        .expect("test path syntax row should fit");
    let second_donor_path = path_syntax
        .try_push_for_source(
            path_fork
                .try_intern_components(&[
                    source_table.intern("provider"),
                    source_table.intern("second"),
                ])
                .expect("test path fits"),
            SourceId::COMPILATION_ROOT,
            base_span,
        )
        .expect("test path syntax row should fit");
    let source_file = path_fork
        .try_intern_portable_path("src/@mod.moth", &mut source_table)
        .expect("test path fits");
    let mut builder =
        TestSourceTokensBuilder::with_path_syntax(SourceId::COMPILATION_ROOT, path_syntax);
    builder
        .push_path(TokenTag::PATH, second_donor_path, base_span)
        .expect("second path fixture token should be valid");
    builder
        .push_path(TokenTag::PATH, first_donor_path, base_span)
        .expect("first path fixture token should be valid");
    let original = builder
        .finish()
        .expect("canonical path fixture should finish");

    let mut resolved_references = ResolvedFileReferenceTable::default();
    for (path_syntax, owner_relative_path) in [
        (first_donor_path, "assets/first.svg"),
        (_unreferenced_donor_path, "assets/unused.svg"),
        (second_donor_path, "assets/second.svg"),
    ] {
        resolved_references
            .push(ResolvedFileReference {
                source_file: SourceId::from_index(0),
                path_syntax,
                class: URL_FILE,
                outcome: url_outcome(owner_relative_path, Some(ResourceSourceId::from_index(0))),
            })
            .expect("remapping fixture path rows should be unique");
    }
    let facts =
        Stage0ResolutionFacts::ordinary(resolved_references, SourceDatabase::empty().into());
    let generic_body = body_view(&original, source_file);
    let donor_identity = SharedDonorIdentity::freeze(&source_table);
    let frozen = StableBodySyntax::capture(
        &generic_body,
        source_file,
        &path_fork,
        Some(&donor_identity),
        StableBodyCaptureFacts {
            qualified_references: Vec::new(),
            stage0_resolution_facts: Some(&facts),
            frozen_identity_handle: FrozenIdentityHandle::new(),
        },
        &|_| {
            Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "remapping fixture has no content values",
            )
            .into())
        },
    )
    .expect("remapping fixture body should freeze");

    let retained_ids = frozen_rows(&frozen.resolution_facts)
        .into_iter()
        .map(|reference| reference.path_syntax)
        .collect::<Vec<_>>();
    let captured_token_ids = (0..original.len())
        .filter_map(|index| {
            let index = TokenIndex::try_from_index(index)?;
            original.token(index).ok()?.path_syntax_id()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        captured_token_ids, retained_ids,
        "captured path facts must preserve donor handles in first-reference order",
    );

    let (mut path_fork, mut generated_table) =
        generated_materialisation_domain(&path_fork, &source_table);
    let generated_source_file = path_fork
        .try_intern_portable_path("src/@mod.moth", &mut generated_table)
        .expect("test path fits");
    let materialised = frozen
        .materialise(generated_source_file, &mut path_fork)
        .expect("remapping fixture body should materialise");
    let materialised_owner = materialised.donor_file_id();
    let materialised_body = materialised
        .into_generic_body()
        .expect("materialised body should retain its checked source range");
    let parse_owner = materialised_body.parse_owner();
    let owner = parse_owner.owner.as_ref();
    let parser_token_ids = owner
        .shapes()
        .iter()
        .filter_map(|shape| shape.path_syntax_id())
        .collect::<Vec<_>>();
    assert_eq!(
        parser_token_ids, captured_token_ids,
        "a same-boundary borrowed owner must preserve the donor PathSyntaxIds used by facts",
    );
    for path_id in &retained_ids {
        assert!(
            materialised_body
                .resolution_facts()
                .expect("materialised body should retain Stage 0 facts")
                .lookup(materialised_owner, *path_id)
                .is_some(),
            "every parser path handle must resolve in the retained donor facts",
        );
    }
    assert!(
        materialised_body
            .resolution_facts()
            .expect("materialised body should retain Stage 0 facts")
            .lookup(materialised_owner, _unreferenced_donor_path)
            .is_none(),
        "unreferenced donor rows must not be retained in generic facts",
    );
    let resolve_resource = |path_id| {
        let facts = materialised_body
            .resolution_facts()
            .expect("materialised body should retain Stage 0 facts");
        frozen_member(facts, materialised_owner, path_id)
            .owner_relative_path
            .as_str()
            .to_owned()
    };
    assert_eq!(
        resolve_resource(retained_ids[0]),
        "assets/second.svg",
        "the first retained handle must resolve the row referenced by donor handle 2",
    );
    assert_eq!(
        resolve_resource(retained_ids[1]),
        "assets/first.svg",
        "the second retained handle must resolve the row referenced by donor handle 0",
    );
}

#[test]
fn repeated_spellings_share_one_frozen_string_entry() {
    let mut source_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let symbol_id = source_table.intern("hello");
    let mut path_syntax = PathSyntaxTable::with_source(SourceId::COMPILATION_ROOT);
    let path_span = token_span();
    let path_id = path_syntax
        .try_push_for_source(
            path_fork
                .try_intern_components(&[symbol_id])
                .expect("test path fits"),
            SourceId::COMPILATION_ROOT,
            path_span,
        )
        .expect("test path syntax row should fit");
    let original =
        canonical_tokens_with_path_syntax(SourceId::COMPILATION_ROOT, path_syntax, |builder| {
            builder
                .push_symbol(TokenTag::SYMBOL, symbol_id, path_span)
                .expect("first symbol fixture token should be valid");
            builder
                .push_symbol(TokenTag::SYMBOL, symbol_id, path_span)
                .expect("second symbol fixture token should be valid");
            builder
                .push_path(TokenTag::PATH, path_id, path_span)
                .expect("path fixture token should be valid");
        });
    let source_file = path_fork
        .try_intern_portable_path("src/@mod.moth", &mut source_table)
        .expect("test path fits");
    let frozen = capture_test_body(
        &original,
        &source_file,
        &source_file,
        &path_fork,
        &source_table,
    );
    assert_eq!(
        frozen_rows(&frozen.resolution_facts).len(),
        1,
        "repeated path spellings should retain one compact donor reference row",
    );
    assert_eq!(
        frozen.canonical_donor_file_id(),
        SourceId::COMPILATION_ROOT,
        "stable syntax should retain the canonical donor owner",
    );
}
#[test]
fn source_body_captures_share_donor_strings_after_construction_owners_drop() {
    let (body_file, source_file, path_fork, source_table, facts, _, _) =
        direct_content_body_fixture();
    let body = body_view(&body_file, source_file);
    let donor_identity = SharedDonorIdentity::freeze(&source_table);
    let content_value = |_path: &PathId| -> Result<PublicFoldedValue, PreparedFailure> {
        Ok(PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Text("retained".to_owned()),
        ])))
    };
    let capture = || {
        StableBodySyntax::capture(
            &body,
            source_file,
            &path_fork,
            Some(&donor_identity),
            StableBodyCaptureFacts {
                qualified_references: Vec::new(),
                stage0_resolution_facts: Some(&facts),
                frozen_identity_handle: FrozenIdentityHandle::new(),
            },
            &content_value,
        )
        .expect("source body should capture with one declaring donor")
    };
    let first = capture();
    let second = capture();
    let first_strings = first
        .source_string_table
        .as_ref()
        .expect("source capture should retain donor strings");
    let second_strings = second
        .source_string_table
        .as_ref()
        .expect("every source capture should retain donor strings");
    assert!(
        Arc::ptr_eq(first_strings, second_strings),
        "templates in one declaring domain must share one frozen donor allocation",
    );

    let (mut generated_path_fork, mut generated_table) =
        generated_materialisation_domain(&path_fork, &source_table);
    let generated_source_file = generated_path_fork
        .try_intern_portable_path("@mod.moth", &mut generated_table)
        .expect("generated source path should fit");
    drop(donor_identity);
    drop(source_table);
    drop(body_file);
    drop(body);

    let materialised = first
        .materialise(generated_source_file, &mut generated_path_fork)
        .expect("shared donor strings should keep the body materialisable after source drop");
    let materialised_body = materialised
        .into_generic_body()
        .expect("materialised body should retain its checked source owner");
    let parse_owner = materialised_body.parse_owner();
    let owner = parse_owner.owner.as_ref();
    assert_eq!(
        owner.len(),
        1,
        "the retained body must remain bounded after its construction owners drop",
    );
}

#[test]
fn preparation_clones_share_one_frozen_donor_allocation() {
    let fixture = resource_body_materialisation_fixture(None);
    let cloned = fixture.preparation.clone();
    let donor_strings = fixture.preparation.stable_context.artefacts[0]
        .body
        .source_string_table
        .as_ref()
        .expect("detachment retains donor strings");
    let cloned_strings = cloned.stable_context.artefacts[0]
        .body
        .source_string_table
        .as_ref()
        .expect("a detached clone retains donor strings");
    assert!(
        Arc::ptr_eq(donor_strings, cloned_strings),
        "every clone of one declaring preparation must share one frozen donor allocation",
    );
}

#[test]
fn a_materialised_body_with_only_a_path_identity_is_rejected() {
    let source = SourceId::COMPILATION_ROOT;
    let source_file = PathId::ROOT;
    let path_fork = PathInternerFork::empty();
    let owner = canonical_tokens_with_path_syntax(
        source,
        PathSyntaxTable::with_source(source),
        |builder| {
            builder
                .push_static(TokenTag::EOF, token_span())
                .expect("EOF fixture token should be valid");
        },
    );
    let error = match GenericFunctionBody::materialised(
        Arc::clone(&owner),
        TokenRange::from_raw(source, 0, 1).expect("fixture range should fit"),
        None,
        source_file,
        MaterialisedDonorContext {
            resolution_facts: Arc::new(Stage0ResolutionFacts::FrozenGeneric(Default::default())),
            frozen_identity_handle: FrozenIdentityHandle::new(),
            source_path_table: Some(Arc::new(path_fork.snapshot_table())),
            source_string_table: None,
            construction_facts: None,
        },
    ) {
        Ok(_) => panic!("a path identity without its string owner must be rejected"),
        Err(error) => error,
    };
    assert!(
        error
            .message
            .contains("incomplete source identity table pair"),
        "unexpected incomplete donor error: {error:?}",
    );
}

#[test]
fn canonical_string_only_donors_borrow_identity_without_retaining_file_tokens() {
    let source = SourceId::COMPILATION_ROOT;
    let source_file = PathId::ROOT;
    let path_fork = PathInternerFork::empty();
    let mut donor_string_table = StringTable::new();
    let donor_symbol = donor_string_table.intern("donor");
    let owner = canonical_tokens_with_path_syntax(
        source,
        PathSyntaxTable::with_source(source),
        |builder| {
            builder
                .push_symbol(TokenTag::SYMBOL, donor_symbol, token_span())
                .expect("symbol fixture token should be valid");
        },
    );
    let end = TokenIndex::try_from_index(owner.len()).expect("test token range fits");
    let range = TokenRange::try_new_for(
        owner.as_ref(),
        TokenIndex::try_from_index(0).expect("test token range fits"),
        end,
    )
    .expect("test token range must be in bounds");
    let body = GenericFunctionBody::materialised(
        owner,
        range,
        None,
        source_file,
        MaterialisedDonorContext {
            resolution_facts: Arc::new(Stage0ResolutionFacts::FrozenGeneric(Default::default())),
            frozen_identity_handle: FrozenIdentityHandle::new(),
            source_path_table: None,
            source_string_table: Some(Arc::new(donor_string_table.freeze())),
            construction_facts: None,
        },
    )
    .expect("canonical body should retain its donor strings");
    let donor_identity = SharedDonorIdentity::freeze(&StringTable::new());
    let frozen = StableBodySyntax::capture(
        &body,
        source_file,
        &path_fork,
        Some(&donor_identity),
        StableBodyCaptureFacts {
            qualified_references: Vec::new(),
            stage0_resolution_facts: body.resolution_facts().map(Arc::as_ref),
            frozen_identity_handle: FrozenIdentityHandle::new(),
        },
        &|_| {
            Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "no content rows",
            )
            .into())
        },
    )
    .expect("a string-only canonical donor should capture");
    let mut materialised_path_fork = PathInternerFork::empty();
    let mut materialised_strings = StringTable::new();
    let requester_symbol = materialised_strings.intern("requester");
    assert_eq!(
        requester_symbol, donor_symbol,
        "the fixture must exercise a colliding StringId",
    );
    let materialised = frozen
        .materialise(source_file, &mut materialised_path_fork)
        .expect("a string-only canonical donor should stay on the canonical lane");
    let materialised_body = materialised
        .into_generic_body()
        .expect("canonical string-only body should retain its checked range");
    let parse_owner = materialised_body.parse_owner();
    let (cursor, source_id) = parse_owner
        .cursor()
        .expect("a borrowed parse owner should borrow its canonical cursor");
    assert_eq!(source_id, source);
    let symbol = cursor
        .current_string_id_in(&mut materialised_strings)
        .expect("the donor symbol payload should translate")
        .expect("the current token should carry a symbol payload");
    assert_eq!(
        materialised_strings.resolve(symbol),
        "donor",
        "the borrowed cursor must resolve colliding donor StringIds to the donor spelling",
    );
    let projected = cursor
        .current_diagnostic_token(&mut materialised_strings)
        .expect("materialised body diagnostic projection should succeed")
        .expect("materialised body should expose its current token");
    let compact = compact_bag_for_test(
        DiagnosticBag::from(unexpected_token_from_tag(projected, None)),
        None,
    );
    let rendered = format_guidance_view(
        compact
            .first()
            .expect("projected token diagnostic compacts"),
        DiagnosticRenderContext::new(&materialised_strings),
    )
    .join("\n");
    assert!(
        rendered.contains("donor"),
        "materialised-body diagnostics must render donor spelling, got {rendered:?}",
    );
}

#[test]
fn malformed_materialised_donor_text_handle_is_infrastructure_failure() {
    let source = SourceId::COMPILATION_ROOT;
    let source_file = PathId::ROOT;
    let invalid_handle = StringId::from_index(0);
    let owner = canonical_tokens_with_path_syntax(
        source,
        PathSyntaxTable::with_source(source),
        |builder| {
            builder
                .push_symbol(TokenTag::SYMBOL, invalid_handle, token_span())
                .expect("malformed donor symbol shape should still be packable");
        },
    );
    let end = TokenIndex::try_from_index(owner.len()).expect("test token range fits");
    let range = TokenRange::try_new_for(
        owner.as_ref(),
        TokenIndex::try_from_index(0).expect("test token range fits"),
        end,
    )
    .expect("test token range must be in bounds");
    let empty_donor_strings = StringTable::new();
    let body = GenericFunctionBody::materialised(
        owner,
        range,
        None,
        source_file,
        MaterialisedDonorContext {
            resolution_facts: Arc::new(Stage0ResolutionFacts::FrozenGeneric(Default::default())),
            frozen_identity_handle: FrozenIdentityHandle::new(),
            source_path_table: None,
            source_string_table: Some(Arc::new(empty_donor_strings.freeze())),
            construction_facts: None,
        },
    )
    .expect("malformed donor body should retain its checked owner");
    let parse_owner = body.parse_owner();
    let (cursor, _) = parse_owner
        .cursor()
        .expect("materialised donor body should construct its cursor");
    let error = cursor
        .current_diagnostic_token(&mut StringTable::new())
        .expect_err("malformed donor text must fail diagnostic projection");
    assert_eq!(error, TokenViewError::MalformedStringHandle);
    let infrastructure = InfrastructureFailure::internal(
        CompilerStage::GenericMaterialisation,
        format!("materialised body diagnostic projection token payload was malformed: {error:?}"),
    );
    assert_eq!(infrastructure.kind, InfrastructureFailureKind::Internal);
}

#[test]
fn donor_numeric_literal_text_renders_through_borrowed_origin() {
    let source = SourceId::COMPILATION_ROOT;
    let source_file = PathId::ROOT;
    let path_fork = PathInternerFork::empty();
    let mut donor_strings = StringTable::new();
    let donor_numeric = NumericLiteralToken::new(
        NumericLiteralSign::Negative,
        donor_strings.intern("-12.5"),
        donor_strings.intern("12.5"),
        NumericLiteralKind::DecimalPoint,
        2,
        1,
        0,
        NumericExponentSign::None,
    );
    let donor_authored_text = donor_numeric.source_text;
    let donor_normalized_text = donor_numeric.normalized_text;
    let owner = canonical_tokens_with_path_syntax(
        source,
        PathSyntaxTable::with_source(source),
        |builder| {
            builder
                .push_numeric(donor_numeric, token_span())
                .expect("numeric fixture token should be valid");
        },
    );
    let end = TokenIndex::try_from_index(owner.len()).expect("test token range fits");
    let range = TokenRange::try_new_for(
        owner.as_ref(),
        TokenIndex::try_from_index(0).expect("test token range fits"),
        end,
    )
    .expect("test token range must be in bounds");
    let body = GenericFunctionBody::materialised(
        owner,
        range,
        None,
        source_file,
        MaterialisedDonorContext {
            resolution_facts: Arc::new(Stage0ResolutionFacts::FrozenGeneric(Default::default())),
            frozen_identity_handle: FrozenIdentityHandle::new(),
            source_path_table: None,
            source_string_table: Some(Arc::new(donor_strings.freeze())),
            construction_facts: None,
        },
    )
    .expect("a numeric donor body should retain its donor strings");
    let donor_identity = SharedDonorIdentity::freeze(&StringTable::new());
    let stable = StableBodySyntax::capture(
        &body,
        source_file,
        &path_fork,
        Some(&donor_identity),
        StableBodyCaptureFacts {
            qualified_references: Vec::new(),
            stage0_resolution_facts: body.resolution_facts().map(Arc::as_ref),
            frozen_identity_handle: FrozenIdentityHandle::new(),
        },
        &|_| {
            Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "no content rows",
            )
            .into())
        },
    )
    .expect("a numeric donor body should capture");
    let mut materialised_path_fork = PathInternerFork::empty();
    let mut materialised_strings = StringTable::new();
    // The requester domain names different text behind the donor's numeric literal StringIds.
    assert_eq!(
        materialised_strings.intern("requester authored"),
        donor_authored_text,
        "the fixture must collide with the donor's authored-text StringId",
    );
    assert_eq!(
        materialised_strings.intern("requester normalized"),
        donor_normalized_text,
        "the fixture must collide with the donor's normalized-text StringId",
    );
    let materialised_body = stable
        .materialise(source_file, &mut materialised_path_fork)
        .expect("a numeric donor body should materialise")
        .into_generic_body()
        .expect("a numeric donor body should retain its checked range");
    let parse_owner = materialised_body.parse_owner();
    let (cursor, source_id) = parse_owner
        .cursor()
        .expect("the donor body should borrow its canonical cursor");
    assert_eq!(source_id, source);
    let numeric = cursor
        .current_numeric_literal_in(&mut materialised_strings)
        .expect("the donor numeric payload should translate")
        .expect("the current token should carry a numeric payload");
    assert_eq!(
        materialised_strings.resolve(numeric.source_text),
        "-12.5",
        "the borrowed numeric literal must keep the donor's authored text",
    );
    assert_eq!(
        materialised_strings.resolve(numeric.normalized_text),
        "12.5",
        "the borrowed numeric literal must keep the donor's normalized text",
    );
    assert_eq!(
        (
            numeric.kind,
            numeric.digit_count,
            numeric.fractional_digit_count,
        ),
        (NumericLiteralKind::DecimalPoint, 2, 1),
        "typed payload translation must not disturb the donor's lexical facts",
    );
    let projected = cursor
        .current_diagnostic_token(&mut materialised_strings)
        .expect("donor numeric diagnostic projection should succeed")
        .expect("the current numeric token should project into a diagnostic token");
    let compact = compact_bag_for_test(
        DiagnosticBag::from(unexpected_token_from_tag(projected, None)),
        None,
    );
    let rendered = format_guidance_view(
        compact
            .first()
            .expect("projected numeric token diagnostic compacts"),
        DiagnosticRenderContext::new(&materialised_strings),
    )
    .join("\n");
    assert!(
        rendered.contains("-12.5"),
        "numeric donor diagnostics must render donor-authored text, got {rendered:?}",
    );
    assert!(
        !rendered.contains("requester authored"),
        "numeric donor diagnostics must not use colliding requester text, got {rendered:?}",
    );
}

/// A segmented donor body borrows its canonical owner and registered sequence.
///
/// The skipped donor tokens remain outside the parser view while donor payload spelling is
/// translated only when consumed through the borrowed cursor.
#[test]
fn a_segmented_donor_body_borrows_its_source_sequence() {
    let source = SourceId::COMPILATION_ROOT;
    let mut donor_strings = StringTable::new();
    let mut spans = ExtendedSpanBuilder::default();
    let span_at = |offset: u32, spans: &mut ExtendedSpanBuilder| {
        LocalSpan::exact(offset, 2, spans).expect("fixture spans fit inline")
    };
    let skipped_numeric = NumericLiteralToken::new(
        NumericLiteralSign::Positive,
        donor_strings.intern("7"),
        donor_strings.intern("7"),
        NumericLiteralKind::WholeNumber,
        1,
        0,
        0,
        NumericExponentSign::None,
    );
    let kept_numeric = NumericLiteralToken::new(
        NumericLiteralSign::Negative,
        donor_strings.intern("-12.5"),
        donor_strings.intern("12.5"),
        NumericLiteralKind::DecimalPoint,
        2,
        1,
        0,
        NumericExponentSign::None,
    );
    let mut builder =
        TestSourceTokensBuilder::with_path_syntax(source, PathSyntaxTable::with_source(source));
    builder
        .push_symbol(
            TokenTag::SYMBOL,
            donor_strings.intern("alpha"),
            span_at(0, &mut spans),
        )
        .expect("alpha fixture token should be valid");
    builder
        .push_numeric(skipped_numeric, span_at(8, &mut spans))
        .expect("skipped numeric token should be valid");
    builder
        .push_symbol(
            TokenTag::SYMBOL,
            donor_strings.intern("beta"),
            span_at(16, &mut spans),
        )
        .expect("beta fixture token should be valid");
    builder
        .push_numeric(kept_numeric, span_at(24, &mut spans))
        .expect("kept numeric token should be valid");
    builder
        .push_static(TokenTag::EOF, span_at(32, &mut spans))
        .expect("EOF fixture token should be valid");
    let mut donor_owner = builder
        .finish_unfrozen()
        .expect("canonical sequence fixture should finish");
    let segments = [
        TokenRange::from_raw(source, 0, 1).expect("fixture segment should be ordered"),
        TokenRange::from_raw(source, 2, 5).expect("fixture segment should be ordered"),
    ];
    let owner =
        Arc::get_mut(&mut donor_owner).expect("canonical sequence owner should be uniquely owned");
    let sequence = owner
        .try_register_token_sequence(&segments)
        .expect("ordered adjacent segments should register");
    owner.freeze_numeric_literals();
    let donor_owner = donor_owner;
    let body = GenericFunctionBody::materialised(
        Arc::clone(&donor_owner),
        TokenRange::from_raw(source, 0, 5).expect("covering range should be ordered"),
        Some(sequence),
        PathId::ROOT,
        MaterialisedDonorContext {
            resolution_facts: Arc::new(Stage0ResolutionFacts::FrozenGeneric(Default::default())),
            frozen_identity_handle: FrozenIdentityHandle::new(),
            source_path_table: None,
            source_string_table: Some(Arc::new(donor_strings.freeze())),
            construction_facts: None,
        },
    )
    .expect("a segmented donor body should retain its donor strings");

    // The requester names different text behind the donor's payload StringIds.
    let mut requester_strings = StringTable::new();
    let _requester_fork = PathInternerFork::empty();
    requester_strings.intern("requester alpha");
    requester_strings.intern("requester beta");
    let parse_owner = body.parse_owner();
    let owner = parse_owner.owner.as_ref();

    let donor_indices = [0usize, 2, 3, 4];
    assert_eq!(
        parse_owner.token_sequence,
        Some(sequence),
        "the parse owner must retain the donor's segmented sequence",
    );
    assert_eq!(
        owner.source(),
        source,
        "the borrowed owner keeps the donor source identity",
    );
    let (mut cursor, source_id) = parse_owner
        .cursor()
        .expect("a segmented donor body should borrow its canonical cursor");
    assert_eq!(source_id, source);
    let tags = (0..donor_indices.len())
        .map(|offset| {
            cursor
                .token_ref_at_offset(offset)
                .expect("the segmented cursor should expose each retained token")
                .tag()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        tags,
        donor_indices
            .iter()
            .map(|index| donor_owner.shapes()[*index].tag())
            .collect::<Vec<_>>(),
        "the borrowed sequence preserves donor tags in sequence order",
    );
    let spans = (0..donor_indices.len())
        .map(|offset| {
            cursor
                .token_ref_at_offset(offset)
                .expect("the segmented cursor should expose each retained span")
                .span()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        spans,
        donor_indices
            .iter()
            .map(|index| donor_owner.spans()[*index])
            .collect::<Vec<_>>(),
        "the borrowed sequence preserves donor spans for diagnostics",
    );

    let _donor_strings = parse_owner
        .payload_origin
        .expect("materialised bodies retain donor string identity");
    let alpha = cursor
        .current_string_id_in(&mut requester_strings)
        .expect("the first donor symbol should translate")
        .expect("the first sequence token should be a symbol");
    assert_eq!(requester_strings.resolve(alpha), "alpha");
    cursor
        .set_position(2)
        .expect("the segmented cursor should seek to its numeric token");
    let numeric = cursor
        .current_numeric_literal_in(&mut requester_strings)
        .expect("the donor numeric payload should translate")
        .expect("the retained sequence should include one numeric token");
    assert_eq!(requester_strings.resolve(numeric.source_text), "-12.5");
    assert_eq!(requester_strings.resolve(numeric.normalized_text), "12.5");
}

#[test]
fn donor_path_handles_render_through_borrowed_origin() {
    let source = SourceId::COMPILATION_ROOT;
    let mut donor_strings = StringTable::new();
    let mut donor_builder = PathInternerBuilder::new();
    let donor_root = donor_builder
        .try_intern_portable_path("provider/CONST", &mut donor_strings)
        .expect("donor paths fit the checked table");
    let donor_path_table = Arc::new(donor_builder.freeze());
    let mut path_syntax = PathSyntaxTable::with_source(source);
    let path_handle = path_syntax
        .try_push_for_source(donor_root, source, token_span())
        .expect("test path syntax row should fit");
    let owner = canonical_tokens_with_path_syntax(source, path_syntax, |builder| {
        builder
            .push_path(TokenTag::PATH, path_handle, token_span())
            .expect("path fixture token should be valid");
    });
    let end = TokenIndex::try_from_index(owner.len()).expect("test token range fits");
    let range = TokenRange::try_new_for(
        owner.as_ref(),
        TokenIndex::try_from_index(0).expect("test token range fits"),
        end,
    )
    .expect("test token range must be in bounds");
    let body = GenericFunctionBody::materialised(
        owner,
        range,
        None,
        PathId::ROOT,
        MaterialisedDonorContext {
            resolution_facts: Arc::new(Stage0ResolutionFacts::FrozenGeneric(Default::default())),
            frozen_identity_handle: FrozenIdentityHandle::new(),
            source_path_table: Some(Arc::clone(&donor_path_table)),
            source_string_table: Some(Arc::new(donor_strings.freeze())),
            construction_facts: None,
        },
    )
    .expect("a path-bearing donor body should retain its donor pair");

    // The requester fork interns a colliding path, but the borrowed cursor must preserve the
    // donor spelling through its retained path/string identity.
    let mut requester_strings = StringTable::new();
    let mut requester_fork = PathInternerFork::empty();
    let requester_other = requester_fork
        .try_intern_portable_path("shared/OTHER", &mut requester_strings)
        .expect("requester paths fit the checked table");
    assert_eq!(
        requester_other, donor_root,
        "the fixture must exercise a colliding PathId",
    );

    let parse_owner = body.parse_owner();
    let (cursor, source_id) = parse_owner
        .cursor()
        .expect("the donor body should borrow its source cursor");
    assert_eq!(source_id, source);
    let donor_row = cursor
        .current_path_syntax()
        .expect("the donor path payload should validate")
        .expect("the current token should carry a path row");
    let donor_strings = parse_owner
        .payload_origin
        .expect("path-bearing bodies retain donor identity");
    let mut scratch = Vec::new();
    assert_eq!(
        donor_path_table.render_portable_frozen(donor_row.root, donor_strings, &mut scratch),
        "provider/CONST",
        "the borrowed path row must preserve the donor spelling",
    );
    assert_eq!(
        donor_row.span,
        token_span(),
        "the borrowed path row must preserve the donor authored span",
    );
}

#[test]
fn frozen_body_syntax_is_send_without_donor_identity() {
    fn assert_send<T: Send>() {}

    assert_send::<StableBodySyntax>();
}

fn generated_identity(name: &str) -> GeneratedFunctionIdentity {
    let origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("frozen-tests"),
        "main".to_owned(),
        ModuleRootRole::Normal,
    );
    GeneratedFunctionIdentity::new(
        GeneratedDeclarationIdentity::ModulePrivate(ModulePrivateExecutableIdentity::new(
            origin,
            "main.moth".to_owned(),
            ModulePrivateExecutableCategory::GenericFunction,
            name.to_owned(),
            None,
        )),
        Box::new([CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        )]),
        Box::new([]),
    )
}

#[test]
fn generated_materialisation_requires_live_table_to_extend_requester_prefix() {
    let fixture = resource_body_materialisation_fixture(None);
    let mut boundary_strings = fixture.preparation.string_table.clone();
    boundary_strings.intern("provider-only/generated");

    fixture
        .preparation
        .validate_requester_string_prefix(&boundary_strings)
        .expect("the requester table should remain a live-table prefix");
}

#[test]
fn generated_materialisation_rejects_an_incompatible_string_prefix() {
    let fixture = resource_body_materialisation_fixture(None);
    let rows = fixture
        .preparation
        .string_table
        .iter()
        .map(|(_, string)| string.to_owned())
        .collect::<Vec<_>>();

    // Every rejected table must fail with the prefix invariant, not an unrelated error.
    let assert_prefix_rejected = |live_strings: &StringTable, case: &str| {
        let error = fixture
            .preparation
            .validate_requester_string_prefix(live_strings)
            .expect_err(case);
        assert!(
            error
                .message
                .contains("not an exact prefix of the live boundary string table"),
            "{case}: the failure should identify the incompatible string domain: {}",
            error.message
        );
    };

    // Empty live table: no requester row survives.
    assert_prefix_rejected(
        &StringTable::new(),
        "a live table without the requester rows must be rejected",
    );

    // Strict truncation: one requester row is missing while the rest still match.
    let mut truncated = StringTable::new();
    for string in &rows[..rows.len() - 1] {
        truncated.intern(string);
    }
    assert_eq!(
        truncated.len(),
        rows.len() - 1,
        "the fixture must build a shortened live table"
    );
    assert_prefix_rejected(&truncated, "a shortened live table must be rejected");

    // Equal length, different spelling: the last live row spells a different string.
    let mut foreign = StringTable::new();
    for string in &rows[..rows.len() - 1] {
        foreign.intern(string);
    }
    foreign.intern(&format!("{}?", rows[rows.len() - 1]));
    assert_eq!(
        foreign.len(),
        rows.len(),
        "the fixture must build an equal-length foreign table"
    );
    assert_prefix_rejected(
        &foreign,
        "an equal-length live table with a different spelling must be rejected",
    );
}

#[test]
fn detachment_releases_recursive_lookup_owners_before_ast_lowering() {
    let source = concat!(
        "suffix #String = \"retained\"\n",
        "T = {}\n",
        "$fast_math\n",
        "draw {must NOT_USE_FAST_MATH, name T, fallback String = [[:donor-default[from]]:]  -> String:\n",
        "    return suffix\n",
        "}\n",
    );
    let (mut build_result, donor_paths, donor_strings) =
        parse_single_file_ast_build_result(source).expect("generic source should build");
    let mut builder = build_result
        .materialisation_context
        .take()
        .expect("module builds retain their materialisation capture");
    let template = builder
        .generic_function_templates_mut()
        .values_mut()
        .next()
        .expect("the source retains draw");
    let identity = generated_identity("draw");
    template.declaration_identity = Some(identity.declaration().clone());

    let signatures = Rc::downgrade(&builder.context().resolved_function_signatures_by_path);
    let fields = Rc::downgrade(&builder.context().resolved_struct_fields_by_path);
    let variants = Rc::downgrade(&builder.context().choice_variant_shells_by_path);
    assert!(signatures.upgrade().is_some());
    assert!(fields.upgrade().is_some());
    assert!(variants.upgrade().is_some());

    let prepared = builder
        .detach(
            &build_result.ast.const_values,
            &[],
            &ModuleResourceTable::new(),
            &donor_paths,
        )
        .expect("completed generic inputs should detach");
    let mut retained = prepared.context().clone();
    let public_interface = PublicSemanticInterface {
        module_origin: identity.declaration().module_origin().clone(),
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };
    let frozen = prepared
        .freeze(&[&public_interface], &FxHashMap::default())
        .expect("detached inputs should freeze without their lookup owners")
        .expect("draw retains a frozen provider");

    // The executable AST is still available to lower. Retaining its generic preparation must
    // not keep the capture's signature and field-default expression owners alive.
    assert!(!build_result.ast.nodes.is_empty());
    assert!(signatures.upgrade().is_none());
    assert!(fields.upgrade().is_none());
    assert!(variants.upgrade().is_none());
    let (declaring_context, template_index) = retained
        .declaring_context_for_identity(identity.declaration())
        .expect("stable generic syntax survives capture release");
    let artefact = &declaring_context.artefacts[template_index];
    assert!(
        artefact.fast_math,
        "the provider declaration's arithmetic mode must cross the frozen boundary with its body"
    );
    assert!(
        artefact
            .required_constraints
            .span(ExecutionConstraint::NotUseFastMath)
            .is_some(),
        "the provider head's constraint and its label must cross the frozen boundary too"
    );
    assert_eq!(artefact.signature.parameters.len(), 2);
    assert_eq!(
        artefact.signature.parameters[1].folded_default.as_ref(),
        Some(&PublicFoldedValue::String(OwnedFoldedString::Text(
            "donor-default".to_owned()
        )))
    );
    assert!(!artefact.body.token_range.is_empty());
    let donor_function = artefact.function_path;

    // Release the executable/validation store before either supported later-instance route.
    drop(build_result);
    let (requester_build, mut paths, mut strings) =
        parse_single_file_ast_build_result("requester_padding #String = \"not-the-donor\"\n")
            .expect("the independent requester should build");
    let requester = prepare_closure_fixture(requester_build, &paths);
    let donor_name = donor_paths
        .component(donor_function)
        .expect("draw has a donor-local name");
    for index in 0..donor_paths.len() {
        paths
            .try_intern_portable_path(&format!("requester/padding-{index}"), &mut strings)
            .expect("requester padding paths fit");
    }
    assert_ne!(strings.try_resolve(donor_name), Some("draw"));
    let rebased = |context: &ModuleMaterialisationContext,
                   paths: &mut PathInternerFork,
                   strings: &mut StringTable| {
        context
            .rebased_for_requester_with(
                &donor_paths.snapshot_table(),
                &donor_strings,
                paths,
                strings,
            )
            .expect("retained syntax should rebase into the requester domain")
    };
    let frozen = rebased(&frozen, &mut paths, &mut strings);
    retained.stable_context = Arc::new(rebased(&retained.stable_context, &mut paths, &mut strings));
    assert_ne!(
        retained.stable_context.artefacts[0].function_path,
        donor_function,
    );
    drop(donor_paths);
    drop(donor_strings);

    let string_identity = GeneratedFunctionIdentity::new(
        identity.declaration().clone(),
        Box::new([CanonicalTypeIdentity::string()]),
        Box::new([]),
    );
    for (use_frozen_provider, identity, expected_type) in [
        (
            false,
            &identity,
            builtin_type_ids::fixed_scalar(FixedScalar::I32),
        ),
        (
            true,
            &identity,
            builtin_type_ids::fixed_scalar(FixedScalar::I32),
        ),
        (false, &string_identity, builtin_type_ids::STRING),
        (true, &string_identity, builtin_type_ids::STRING),
    ] {
        let mut sibling_strings = strings.clone_preserving_inherited_prefix();
        let mut sibling_paths = paths.fork_source().fork_for_module();
        let provider_materialisations = empty_provider_materialisations();
        let materialised = if use_frozen_provider {
            frozen
                .materialise_ast_at(
                    0,
                    ModuleMaterialisationInput {
                        identity,
                        requester_context: &requester,
                        requester_call_span: None,
                        provider_materialisations: &provider_materialisations,
                        external_package_registry: &requester.external_package_registry,
                        string_table: &mut sibling_strings,
                        path_fork: &mut sibling_paths,
                        style_directives: &requester.style_directives,
                        template_const_loop_iteration_limit: requester
                            .template_const_loop_iteration_limit,
                        #[cfg(feature = "timers")]
                        timing_context: None,
                    },
                )
                .expect("the frozen provider should instantiate after store release")
        } else {
            materialise_closure_request(
                &retained,
                &requester,
                identity,
                &mut sibling_strings,
                &mut sibling_paths,
            )
        };
        let signature = materialised
            .build_result
            .ast
            .nodes
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::Function(path, signature, _) if *path == materialised.instance_path => {
                    Some(signature)
                }
                _ => None,
            })
            .expect("each route should emit draw");
        assert_eq!(signature.parameters[0].type_id, expected_type,);
        assert_eq!(signature.parameters[1].type_id, builtin_type_ids::STRING);
        assert_eq!(
            sibling_paths
                .component(signature.parameters[1].id)
                .map(|name| sibling_strings.resolve(name)),
            Some("fallback"),
        );
        assert!(matches!(
            materialised.build_result.ast.const_values.payload(
                signature.parameters[1].default.expect("fallback retains its default"),
            ),
            Some(ConstValuePayload::String(ConstStringValue::Text(text)))
                if sibling_strings.resolve(*text) == "donor-default"
        ));
        let lowered = lower_module(
            materialised.build_result.ast,
            &mut sibling_strings,
            &mut sibling_paths,
            HirFunctionOriginLookup::default(),
            materialised.build_result.module_resources,
            Default::default(),
            &requester.external_package_registry,
        )
        .expect("the later concrete body should lower without the declaring store");
        assert!(lowered.hir_module.blocks.iter().any(|block| {
            let HirTerminator::Return(values) = &block.terminator else {
                return false;
            };
            lowered
                .hir_module
                .expressions
                .values(*values)
                .iter()
                .any(|value| {
                    matches!(
                        &lowered.hir_module.expressions.expression(*value).kind,
                        HirExpressionKind::StringLiteral(text) if text == "retained"
                    )
                })
        }));
    }
    assert!(requester.stable_context.artefacts.is_empty());
}

#[test]
fn published_siblings_materialise_independently_and_leave_the_retained_context_frozen() {
    let fixture = resource_body_materialisation_fixture(None);
    let declaration_identity = fixture
        .context
        .artefacts
        .first()
        .expect("the frozen context should retain one generic artefact")
        .declaration_identity
        .clone();
    let string_identity = GeneratedFunctionIdentity::new(
        declaration_identity,
        Box::new([CanonicalTypeIdentity::string()]),
        Box::new([]),
    );
    let materialise = |identity: &GeneratedFunctionIdentity| {
        let mut live_strings = fixture
            .preparation
            .string_table
            .clone_preserving_inherited_prefix();
        let mut path_fork = fixture.owner_path_fork.fork_source().fork_for_module();
        let provider_materialisations = empty_provider_materialisations();
        fixture
            .context
            .materialise_ast_at(
                0,
                ModuleMaterialisationInput {
                    identity,
                    requester_context: &fixture.preparation,
                    requester_call_span: None,
                    provider_materialisations: &provider_materialisations,
                    external_package_registry: &fixture.preparation.external_package_registry,
                    string_table: &mut live_strings,
                    path_fork: &mut path_fork,
                    style_directives: &fixture.preparation.style_directives,
                    template_const_loop_iteration_limit: fixture
                        .preparation
                        .template_const_loop_iteration_limit,
                    #[cfg(feature = "timers")]
                    timing_context: None,
                },
            )
            .expect("the frozen generic should materialise")
    };

    let int_sibling = materialise(&fixture.identity);
    let string_sibling = materialise(&string_identity);

    let parameter_type = |materialised: &super::MaterialisedGenericAst| {
        materialised
            .build_result
            .ast
            .nodes
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::Function(path, signature, _) if path == &materialised.instance_path => {
                    Some(signature.parameters[0].type_id)
                }
                _ => None,
            })
            .expect("the sidecar emits draw with its concrete parameter")
    };
    assert_eq!(
        parameter_type(&int_sibling),
        builtin_type_ids::fixed_scalar(FixedScalar::I32)
    );
    assert_eq!(parameter_type(&string_sibling), builtin_type_ids::STRING);

    // Sibling requests consume the same owned stable body, never replacing its retained syntax.
    let (declaring_context, template_index) = fixture
        .preparation
        .declaring_context_for_identity(fixture.identity.declaration())
        .expect("the detached preparation retains draw");
    let retained = &declaring_context.artefacts[template_index];
    assert_eq!(
        retained.body.token_range, fixture.context.artefacts[0].body.token_range,
        "sibling materialisation must leave the declaring stable body unchanged",
    );
}

fn retained_template(
    path: PathId,
    declaration_identity: GeneratedDeclarationIdentity,
    has_body: bool,
) -> GenericFunctionTemplate {
    GenericFunctionTemplate {
        external_binding: None,
        function_path: path,
        source_file: path,
        declaration_identity: Some(declaration_identity),
        generic_parameter_owner: None,
        generic_parameter_list_id: GenericParameterListId(0),
        signature: FunctionSignature::default(),
        fast_math: false,
        required_constraints: ConstraintObligations::default(),
        symbolic_guarantee_dependencies: Default::default(),
        body_tokens: has_body.then(|| {
            let owner = TestSourceTokensBuilder::new(SourceId::COMPILATION_ROOT)
                .finish()
                .expect("canonical empty source fixture should finish");
            body_view(&owner, path)
        }),
        declaration_span: None,
    }
}

struct ResourceDefaultMaterialisationFixture {
    preparation: ModuleMaterialisationPreparation,
    owner_path_fork: PathInternerFork,
    context: ModuleMaterialisationContext,
    identity: GeneratedFunctionIdentity,
    declaring_resources: ModuleResourceTable,
    declaring_resource: ResourceId,
    resource_origin: StableResourceOriginId,
}

fn resource_default_materialisation_fixture(
    const_template_default: bool,
) -> ResourceDefaultMaterialisationFixture {
    let source = if const_template_default {
        "T = {}\ndraw {name T, suffix String = [[:donor-prefix[from]]:]  -> String:\n    return suffix\n}\n"
    } else {
        "T = {}\ndraw {name T, suffix String = \"fallback\"  -> String:\n    return \"ok\"\n}\n"
    };
    let (mut build_result, path_fork, string_table) =
        parse_single_file_ast_build_result(source).expect("generic source should build");

    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("resource-default-tests"),
        "main".to_owned(),
        ModuleRootRole::Normal,
    );
    let resource_origin = StableResourceOriginId::module_owned(
        module_origin.clone(),
        PortableResourcePath::from_relative_logical_path(Path::new("assets/logo.svg"))
            .expect("resource path should be portable"),
    );
    let decoy_origin = StableResourceOriginId::module_owned(
        module_origin.clone(),
        PortableResourcePath::from_relative_logical_path(Path::new("assets/decoy.svg"))
            .expect("decoy resource path should be portable"),
    );
    let mut declaring_resources = ModuleResourceTable::new();
    declaring_resources.intern_origin(decoy_origin, None);
    let declaring_resource = declaring_resources.intern_origin(resource_origin.clone(), None);

    let template = build_result
        .materialisation_context
        .as_mut()
        .expect("module builds retain their materialisation context")
        .generic_function_templates_mut()
        .values_mut()
        .next()
        .expect("the source should retain one generic template");
    let declaration_identity =
        GeneratedDeclarationIdentity::ModulePrivate(ModulePrivateExecutableIdentity::new(
            module_origin.clone(),
            "@entry.moth".to_owned(),
            ModulePrivateExecutableCategory::GenericFunction,
            "draw".to_owned(),
            None,
        ));
    template.declaration_identity = Some(declaration_identity.clone());
    let parameter = template
        .signature
        .parameters
        .iter_mut()
        .find(|parameter| {
            path_fork
                .component(parameter.id)
                .map(|id| string_table.resolve(id))
                == Some("suffix")
        })
        .expect("the generic should retain its suffix parameter");
    // The resolved AST seam owns the resource handle; the authored template still owns its
    // structure and text. Detach must project both before the donor constant store is dropped.
    let mut pieces = Vec::new();
    if const_template_default {
        let text = string_table
            .iter()
            .find_map(|(id, text)| (text == "donor-prefix").then_some(id))
            .expect("the authored template owns its prefix text");
        pieces.push(ConstStringPiece::Text(text));
    }
    pieces.push(ConstStringPiece::Resource(declaring_resource, 0));
    let folded = ConstStringValue::Pieces(pieces);
    let resource_default = if const_template_default {
        let original = parameter
            .default
            .expect("the settled template supplies the source default");
        let metadata = build_result
            .ast
            .const_values
            .metadata(original)
            .expect("the source default retains its metadata")
            .clone();
        build_result
            .ast
            .const_values
            .insert_value(metadata, ConstValuePayload::String(folded))
    } else {
        build_result.ast.const_values.insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(folded),
            parameter.binding_span,
        )
    }
    .expect("resource default should enter the declaring constant store");
    parameter.default = Some(resource_default);

    let mut builder = build_result
        .materialisation_context
        .expect("module builds retain their materialisation capture");
    builder.context.module_origin = Some(module_origin.clone());
    let public_interface = PublicSemanticInterface {
        module_origin,
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };
    let prepared = builder
        .detach(
            &build_result.ast.const_values,
            &[],
            &declaring_resources,
            &path_fork,
        )
        .expect("generic resource default should detach");
    let preparation = prepared.context().clone();
    let context = prepared
        .freeze(&[&public_interface], &FxHashMap::default())
        .expect("generic resource default should freeze")
        .expect("the retained generic should produce a materialisation context");
    let identity = GeneratedFunctionIdentity::new(
        declaration_identity,
        Box::new([CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        )]),
        Box::new([]),
    );

    ResourceDefaultMaterialisationFixture {
        preparation,
        context,
        owner_path_fork: path_fork,
        identity,
        declaring_resources,
        declaring_resource,
        resource_origin,
    }
}

struct ResourceBodyMaterialisationFixture {
    preparation: ModuleMaterialisationPreparation,
    context: ModuleMaterialisationContext,
    owner_path_fork: PathInternerFork,
    identity: GeneratedFunctionIdentity,
    resource_origin: StableResourceOriginId,
}

fn resource_body_materialisation_fixture(
    scoped_owner: Option<StableResourceOwnerId>,
) -> ResourceBodyMaterialisationFixture {
    let source = "T = {}\ndraw {name T  -> String:\n    return \"placeholder\"\n}\n";
    let (mut build_result, mut path_fork, string_table) =
        parse_single_file_ast_build_result(source).expect("generic source should build");

    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("resource-body-tests"),
        "main".to_owned(),
        ModuleRootRole::Normal,
    );
    let logical_path = if scoped_owner.is_some() {
        "logo.svg"
    } else {
        "assets/logo.svg"
    };
    let resource_origin = StableResourceOriginId::new(
        scoped_owner
            .clone()
            .unwrap_or_else(|| StableResourceOwnerId::Module(module_origin.clone())),
        PortableResourcePath::from_relative_logical_path(Path::new(logical_path))
            .expect("resource path should be portable"),
    );
    let declaration_identity =
        GeneratedDeclarationIdentity::ModulePrivate(ModulePrivateExecutableIdentity::new(
            module_origin.clone(),
            "@entry.moth".to_owned(),
            ModulePrivateExecutableCategory::GenericFunction,
            "draw".to_owned(),
            None,
        ));
    let assets_component = build_result
        .materialisation_context
        .as_mut()
        .expect("module builds retain their materialisation context")
        .context
        .string_table
        .intern("assets");
    let logo_component = build_result
        .materialisation_context
        .as_mut()
        .expect("module builds retain their materialisation context")
        .context
        .string_table
        .intern("logo.svg");

    let (body_source_file, body_path_syntax) = {
        let template = build_result
            .materialisation_context
            .as_mut()
            .expect("module builds retain their materialisation context")
            .generic_function_templates_mut()
            .values_mut()
            .next()
            .expect("the source should retain one generic template");
        template.declaration_identity = Some(declaration_identity.clone());
        let declaration_path = template.function_path;
        let body = template
            .body_tokens
            .as_ref()
            .expect("the generic should retain its body tokens");
        let body_table = string_table.clone();
        let (body_owner, body_range, body_sequence) = body.canonical_view();
        assert!(
            body_sequence.is_none(),
            "the authored source fixture body is contiguous"
        );
        let body_file_id = body_owner.source();
        let placeholder_span = (body_range.start().index()..body_range.end().index())
            .find_map(|index| {
                let token_index = TokenIndex::try_from_index(index)?;
                let token = body_owner.token(token_index).ok()?;
                (token.tag() == TokenTag::STRING_SLICE_LITERAL)
                    .then(|| {
                        token
                            .string_id()
                            .filter(|id| body_table.resolve(*id) == "placeholder")
                            .map(|_| token.span())
                    })
                    .flatten()
            })
            .expect("the placeholder body literal should be present");
        let mut path_syntax = PathSyntaxTable::with_source(body_file_id);
        let path_id = path_syntax
            .try_push_for_source(
                path_fork
                    .try_intern_components(&[assets_component, logo_component])
                    .expect("test path fits"),
                body_file_id,
                placeholder_span,
            )
            .expect("test path syntax row should fit");
        let mut builder = TestSourceTokensBuilder::with_path_syntax(body_file_id, path_syntax);
        for index in body_range.start().index()..body_range.end().index() {
            let token_index =
                TokenIndex::try_from_index(index).expect("source body token index should fit");
            let token = body_owner
                .token(token_index)
                .expect("source body token should remain readable");
            let span = token.span();
            match token.tag() {
                TokenTag::SYMBOL
                | TokenTag::STYLE_DIRECTIVE
                | TokenTag::STRING_SLICE_LITERAL
                | TokenTag::RAW_STRING_LITERAL => {
                    let string_id = token
                        .string_id()
                        .expect("string-shaped source token should carry its payload");
                    if token.tag() == TokenTag::STRING_SLICE_LITERAL
                        && body_table.resolve(string_id) == "placeholder"
                    {
                        builder
                            .push_path(TokenTag::PATH, path_id, span)
                            .expect("replacement path token should be valid");
                    } else {
                        builder
                            .push_symbol(token.tag(), string_id, span)
                            .expect("string source token should be valid");
                    }
                }
                TokenTag::NUMERIC_LITERAL => {
                    builder
                        .push_numeric(
                            token
                                .numeric_literal()
                                .expect("numeric source token should validate")
                                .expect("numeric source token should carry its payload")
                                .clone(),
                            span,
                        )
                        .expect("numeric source token should be valid");
                }
                TokenTag::CHAR_LITERAL => {
                    builder
                        .push_char(
                            TokenTag::CHAR_LITERAL,
                            token
                                .char_value()
                                .expect("char source token should validate"),
                            span,
                        )
                        .expect("char source token should be valid");
                }
                TokenTag::BOOL_LITERAL => {
                    builder
                        .push_bool(
                            TokenTag::BOOL_LITERAL,
                            token
                                .bool_value()
                                .expect("bool source token should validate"),
                            span,
                        )
                        .expect("bool source token should be valid");
                }
                TokenTag::PATH => {
                    builder
                        .push_path(
                            TokenTag::PATH,
                            token
                                .path_syntax_id()
                                .expect("path source token should carry its handle"),
                            span,
                        )
                        .expect("path source token should be valid");
                }
                tag => {
                    builder
                        .push_static(tag, span)
                        .expect("static source token should be valid");
                }
            }
        }
        let body_owner = builder
            .finish()
            .expect("canonical resource body fixture should finish");
        let body_source_file = body_file_id;
        template.body_tokens = Some(body_view(&body_owner, declaration_path));
        (body_source_file, path_id)
    };
    let mut resolved_references = ResolvedFileReferenceTable::default();
    resolved_references
        .push(ResolvedFileReference {
            source_file: body_source_file,
            path_syntax: body_path_syntax,
            class: URL_FILE,
            outcome: ResolvedFileReferenceOutcome::Files(vec![ResolvedFileMember {
                owner_relative_path: resource_origin.logical_path().clone(),
                scoped_owner: scoped_owner.map(Arc::new),
                content: None,
                resource: Some(ResourceSourceId::from_index(0)),
                snapshot: None,
            }]),
        })
        .expect("test body path rows should be unique");
    build_result
        .materialisation_context
        .as_mut()
        .expect("module builds retain their materialisation context")
        .context
        .stage0_resolution_facts = Some(Arc::new(Stage0ResolutionFacts::ordinary(
        resolved_references,
        SourceDatabase::empty().into(),
    )));

    let mut builder = build_result
        .materialisation_context
        .expect("module builds retain their materialisation capture");
    builder.context.module_origin = Some(module_origin.clone());
    let public_interface = PublicSemanticInterface {
        module_origin,
        export_bindings: Vec::new(),
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations: Vec::new(),
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    };
    let prepared = builder
        .detach(
            &build_result.ast.const_values,
            &[],
            &ModuleResourceTable::new(),
            &path_fork,
        )
        .expect("generic resource body should detach");
    let preparation = prepared.context().clone();
    let context = prepared
        .freeze(&[&public_interface], &FxHashMap::default())
        .expect("generic resource body should freeze")
        .expect("the retained generic should produce a materialisation context");
    let identity = GeneratedFunctionIdentity::new(
        declaration_identity,
        Box::new([CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        )]),
        Box::new([]),
    );

    ResourceBodyMaterialisationFixture {
        preparation,
        context,
        owner_path_fork: path_fork,
        identity,
        resource_origin,
    }
}

fn generated_body_resource_handle(materialised: &super::MaterialisedGenericAst) -> ResourceId {
    let function = materialised
        .build_result
        .ast
        .nodes
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::Function(path, _, body) if path == &materialised.instance_path => Some(body),
            _ => None,
        })
        .expect("materialisation should emit the generated function");
    let [
        AstNode {
            kind: NodeKind::Return(values),
            ..
        },
    ] = function.as_slice()
    else {
        panic!("generated function should contain one return node, got {function:?}");
    };
    let [value] = values.as_slice() else {
        panic!("generated function should return one value, got {values:?}");
    };
    let expression = materialised
        .build_result
        .ast
        .expressions
        .view(*value)
        .expect("generated return belongs to its AST");
    let ExpressionOperationView::Constant(value_id) = expression.operation() else {
        panic!("expected constant resource return");
    };
    structural_resource_handle(&materialised.build_result.ast.const_values, value_id)
}

fn structural_resource_handle(constants: &ConstValueStore, value_id: ConstValueId) -> ResourceId {
    let Some(ConstValuePayload::String(ConstStringValue::Pieces(pieces))) =
        constants.payload(value_id)
    else {
        panic!("expected a structural string constant");
    };
    let [ConstStringPiece::Resource(resource, 0)] = pieces.as_slice() else {
        panic!("expected one resource piece, got {pieces:?}");
    };
    *resource
}

#[test]
fn frozen_resource_parameter_default_materialises_into_a_sidecar_local_table() {
    let fixture = resource_default_materialisation_fixture(false);
    let artefact = fixture
        .context
        .artefacts
        .first()
        .expect("the frozen context should retain one generic artefact");
    let parameter = artefact
        .signature
        .parameters
        .iter()
        .find(|parameter| parameter.name == "suffix")
        .expect("the frozen signature should retain its suffix parameter");
    let Some(PublicFoldedValue::String(OwnedFoldedString::Pieces(pieces))) =
        parameter.folded_default.as_ref()
    else {
        panic!("the parameter default should freeze as a structural public string");
    };
    assert_eq!(
        pieces.as_slice(),
        &[OwnedFoldedStringPiece::Resource(
            fixture.resource_origin.clone(),
            0,
        )],
        "freezing must carry the stable resource origin, not a donor ResourceId"
    );

    let mut path_fork = fixture.owner_path_fork.fork_source().fork_for_module();
    let mut live_strings = fixture
        .preparation
        .string_table
        .clone_preserving_inherited_prefix();
    let provider_materialisations = empty_provider_materialisations();
    let materialised = fixture
        .context
        .materialise_ast_at(
            0,
            ModuleMaterialisationInput {
                identity: &fixture.identity,
                requester_context: &fixture.preparation,
                requester_call_span: None,
                provider_materialisations: &provider_materialisations,
                external_package_registry: &fixture.preparation.external_package_registry,
                string_table: &mut live_strings,
                path_fork: &mut path_fork,
                style_directives: &fixture.preparation.style_directives,
                template_const_loop_iteration_limit: fixture
                    .preparation
                    .template_const_loop_iteration_limit,
                #[cfg(feature = "timers")]
                timing_context: None,
            },
        )
        .expect("the frozen generic should materialise");
    let generated_signature = materialised
        .build_result
        .ast
        .nodes
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::Function(path, signature, _) if path == &materialised.instance_path => {
                Some(signature)
            }
            _ => None,
        })
        .expect("materialisation should emit the generated function");
    let generated_parameter = generated_signature
        .parameters
        .iter()
        .find(|parameter| {
            parameter.default.is_some_and(|value_id| {
                matches!(
                    materialised.build_result.ast.const_values.payload(value_id),
                    Some(ConstValuePayload::String(ConstStringValue::Pieces(_)))
                )
            })
        })
        .expect("the generated signature should retain its suffix resource parameter");
    let sidecar_resource = structural_resource_handle(
        &materialised.build_result.ast.const_values,
        generated_parameter.default.expect("fixture default"),
    );

    assert_eq!(
        fixture
            .declaring_resources
            .try_origin(fixture.declaring_resource)
            .expect("the declaring handle should resolve")
            .origin,
        fixture.resource_origin,
    );
    let sidecar_resources = materialised
        .build_result
        .module_resources
        .as_ref()
        .expect("generated AST should retain its sidecar resource table");
    let sidecar_resources = sidecar_resources.borrow();
    assert_eq!(
        sidecar_resources.origins().len(),
        1,
        "the generated default should add one sidecar-local origin"
    );
    let sidecar_origin = sidecar_resources
        .try_origin(sidecar_resource)
        .expect("the generated handle should resolve in its sidecar table");
    assert_eq!(
        sidecar_origin.origin, fixture.resource_origin,
        "the sidecar handle must round-trip to the frozen stable origin"
    );
    assert!(
        sidecar_origin.first_authored_span.is_some(),
        "resource provenance should retain an authored source span",
    );
}

#[test]
fn const_template_parameter_default_survives_detach_freeze_and_sidecar_local_rebasing() {
    let ResourceDefaultMaterialisationFixture {
        preparation,
        owner_path_fork: donor_paths,
        context,
        identity,
        declaring_resources,
        declaring_resource,
        resource_origin,
    } = resource_default_materialisation_fixture(true);
    let donor_parameter = &context.artefacts[0].signature.parameters[1];
    let Some(PublicFoldedValue::String(OwnedFoldedString::Pieces(expected_pieces))) =
        donor_parameter.folded_default.as_ref()
    else {
        panic!("detachment must preserve the settled template's structural String");
    };
    assert_eq!(
        expected_pieces,
        &[
            OwnedFoldedStringPiece::Text("donor-prefix".to_owned()),
            OwnedFoldedStringPiece::Resource(resource_origin.clone(), 0),
        ],
    );
    let expected_span = donor_parameter.span;
    let donor_text = preparation
        .string_table
        .iter()
        .find_map(|(id, text)| (text == "donor-prefix").then_some(id))
        .expect("the authored template text has a donor string handle");
    let (requester_build, mut paths, mut strings) =
        parse_single_file_ast_build_result("requester_text #String = \"foreign-prefix\"\n")
            .expect("the independent requester should build");
    let requester = prepare_closure_fixture(requester_build, &paths);
    for index in 0..preparation.string_table.len() {
        strings.intern(&format!("requester-string-{index}"));
    }
    assert_ne!(strings.try_resolve(donor_text), Some("donor-prefix"));
    let context = context
        .rebased_for_requester_with(
            &donor_paths.snapshot_table(),
            &preparation.string_table,
            &mut paths,
            &mut strings,
        )
        .expect("the frozen template should rebase into an unrelated requester domain");
    drop(preparation);
    drop(donor_paths);
    drop(declaring_resources);

    let provider_materialisations = empty_provider_materialisations();
    let materialised = context
        .materialise_ast_at(
            0,
            ModuleMaterialisationInput {
                identity: &identity,
                requester_context: &requester,
                requester_call_span: None,
                provider_materialisations: &provider_materialisations,
                external_package_registry: &requester.external_package_registry,
                string_table: &mut strings,
                path_fork: &mut paths,
                style_directives: &requester.style_directives,
                template_const_loop_iteration_limit: requester.template_const_loop_iteration_limit,
                #[cfg(feature = "timers")]
                timing_context: None,
            },
        )
        .expect("the frozen template default should materialise after all donor owners drop");
    let signature = materialised
        .build_result
        .ast
        .nodes
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::Function(path, signature, _) if *path == materialised.instance_path => {
                Some(signature)
            }
            _ => None,
        })
        .expect("draw must emit its concrete signature");
    let parameter = &signature.parameters[1];
    assert_eq!(parameter.type_id, builtin_type_ids::STRING);
    assert_eq!(
        paths.component(parameter.id).map(|id| strings.resolve(id)),
        Some("suffix")
    );
    let default = parameter
        .default
        .expect("the sidecar signature retains the actual default");
    let constants = &materialised.build_result.ast.const_values;
    let Some(ConstValuePayload::String(ConstStringValue::Pieces(pieces))) =
        constants.payload(default)
    else {
        panic!("the generated default must retain ordinary structural String content");
    };
    assert_eq!(parameter.binding_span, expected_span);
    assert_eq!(
        constants
            .metadata(default)
            .expect("the default retains metadata")
            .span,
        None,
        "the declaring parameter's offset cannot identify a requester-local datum"
    );
    let [
        ConstStringPiece::Text(text),
        ConstStringPiece::Resource(resource, 0),
    ] = pieces.as_slice()
    else {
        panic!("the sidecar must retain ordered text and resource pieces");
    };
    assert_eq!(strings.resolve(*text), "donor-prefix");
    assert_ne!(*text, donor_text);
    assert_ne!(*resource, declaring_resource);
    let resources = materialised
        .build_result
        .module_resources
        .as_ref()
        .expect("the generated default owns a local resource table")
        .borrow();
    let origin = resources
        .try_origin(*resource)
        .expect("the generated resource must resolve locally");
    assert_eq!(origin.origin, resource_origin);
    assert_eq!(origin.first_authored_span, expected_span);
}

#[test]
fn materialised_generic_bodies_keep_colliding_path_facts_separate() {
    let capture = |relative_path: &str| {
        let mut source_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let source_file = path_fork
            .try_intern_portable_path("body.moth", &mut source_table)
            .expect("test path fits");
        let path_span = token_span();
        let mut path_syntax = PathSyntaxTable::with_source(SourceId::COMPILATION_ROOT);
        let path_id = path_syntax
            .try_push_for_source(
                path_fork
                    .try_intern_portable_path("@resource.bin", &mut source_table)
                    .expect("test path fits"),
                SourceId::COMPILATION_ROOT,
                path_span,
            )
            .expect("test path syntax row should fit");
        let mut body_builder =
            TestSourceTokensBuilder::with_path_syntax(SourceId::COMPILATION_ROOT, path_syntax);
        body_builder
            .push_path(TokenTag::PATH, path_id, path_span)
            .expect("collision fixture path token should be valid");
        let body = body_builder
            .finish()
            .expect("collision fixture source tokens should finish");
        let mut resolved_references = ResolvedFileReferenceTable::default();
        resolved_references
            .push(ResolvedFileReference {
                source_file: SourceId::from_index(0),
                path_syntax: path_id,
                class: URL_FILE,
                outcome: url_outcome(relative_path, Some(ResourceSourceId::from_index(0))),
            })
            .expect("collision fixture path rows should be unique");
        let facts =
            Stage0ResolutionFacts::ordinary(resolved_references, SourceDatabase::empty().into());
        let generic_body = body_view(&body, source_file);
        let donor_identity = SharedDonorIdentity::freeze(&source_table);
        let frozen = StableBodySyntax::capture(
            &generic_body,
            source_file,
            &path_fork,
            Some(&donor_identity),
            StableBodyCaptureFacts {
                qualified_references: Vec::new(),
                stage0_resolution_facts: Some(&facts),
                frozen_identity_handle: FrozenIdentityHandle::new(),
            },
            &|_| {
                Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "collision fixture has no content values",
                )
                .into())
            },
        )
        .expect("collision fixture body should freeze");
        let path_syntax_id = frozen_rows(&frozen.resolution_facts)[0].path_syntax;
        let owner_path_fork = path_fork;
        let owner_string_table = source_table;
        (frozen, path_syntax_id, owner_path_fork, owner_string_table)
    };

    let (first_frozen, first_path_id, first_path_fork, first_string_table) =
        capture("assets/first.svg");
    let (second_frozen, second_path_id, second_path_fork, second_string_table) =
        capture("assets/second.svg");
    assert_eq!(
        first_path_id, second_path_id,
        "independent body captures should preserve the same source-owned handle when their row order matches"
    );

    let materialise = |(frozen, owner_path_fork, owner_string_table): (
        StableBodySyntax,
        PathInternerFork,
        StringTable,
    )| {
        let (mut path_fork, mut generated_table) =
            generated_materialisation_domain(&owner_path_fork, &owner_string_table);
        let generated_source_file = path_fork
            .try_intern_portable_path("body.moth", &mut generated_table)
            .expect("test path fits");
        let materialised = frozen
            .materialise(generated_source_file, &mut path_fork)
            .expect("collision fixture body should materialise");
        materialised
            .into_generic_body()
            .expect("collision fixture should retain a checked generic body")
    };
    let first_body = materialise((first_frozen, first_path_fork, first_string_table));
    let second_body = materialise((second_frozen, second_path_fork, second_string_table));

    let target_path = |body: &GenericFunctionBody, path_id: PathSyntaxId| {
        let facts = body
            .resolution_facts()
            .expect("materialised body should carry its Stage 0 facts");
        frozen_member(facts, body.donor_source_id(), path_id)
            .owner_relative_path
            .as_str()
            .to_owned()
    };

    assert_eq!(
        target_path(&first_body, first_path_id),
        "assets/first.svg",
        "first body must resolve its own row"
    );
    assert_eq!(
        target_path(&second_body, second_path_id),
        "assets/second.svg",
        "second body must resolve its own row despite the colliding handle"
    );
}

#[test]
fn frozen_resource_body_materialises_into_a_sidecar_local_table() {
    let fixture = resource_body_materialisation_fixture(None);
    let mut path_fork = fixture.owner_path_fork.fork_source().fork_for_module();
    let mut live_strings = fixture
        .preparation
        .string_table
        .clone_preserving_inherited_prefix();
    let provider_materialisations = empty_provider_materialisations();
    let materialised = fixture
        .context
        .materialise_ast_at(
            0,
            ModuleMaterialisationInput {
                identity: &fixture.identity,
                requester_context: &fixture.preparation,
                requester_call_span: None,
                provider_materialisations: &provider_materialisations,
                external_package_registry: &fixture.preparation.external_package_registry,
                string_table: &mut live_strings,
                path_fork: &mut path_fork,
                style_directives: &fixture.preparation.style_directives,
                template_const_loop_iteration_limit: fixture
                    .preparation
                    .template_const_loop_iteration_limit,
                #[cfg(feature = "timers")]
                timing_context: None,
            },
        )
        .expect("the frozen generic body should materialise");
    let generated_resource = generated_body_resource_handle(&materialised);
    let sidecar_resources = materialised
        .build_result
        .module_resources
        .as_ref()
        .expect("generated AST should retain its sidecar resource table");
    let sidecar_resources = sidecar_resources.borrow();
    assert_eq!(
        sidecar_resources.origins().len(),
        1,
        "the generated body should add one sidecar-local origin"
    );
    assert_eq!(
        sidecar_resources
            .try_origin(generated_resource)
            .expect("the generated body handle should resolve in its sidecar table")
            .origin,
        fixture.resource_origin,
        "the generated body handle must round-trip to the frozen stable origin"
    );
}

#[test]
fn frozen_resource_body_captures_resolved_subset_before_materialisation() {
    let fixture = resource_body_materialisation_fixture(None);
    let artefact = fixture
        .context
        .artefacts
        .first()
        .expect("the frozen context should retain one generic artefact");
    assert_eq!(
        artefact.body.canonical_donor_file_id(),
        SourceId::COMPILATION_ROOT,
        "the frozen body should retain its canonical donor source owner",
    );
    let [reference] = frozen_rows(&artefact.body.resolution_facts)[..] else {
        panic!("the frozen body should retain one resolved-reference row");
    };
    assert_eq!(
        reference.path_syntax,
        PathSyntaxId::try_from_index(0).expect("compact path handle fits"),
        "the captured resolved row must use the compact path handle",
    );
    assert_eq!(reference.class, URL_FILE);
    assert_eq!(
        frozen_member(
            &artefact.body.resolution_facts,
            reference.source_file,
            reference.path_syntax,
        )
        .owner_relative_path
        .as_str(),
        "assets/logo.svg",
        "the frozen body must retain the resolved resource path without materialising",
    );
}

#[test]
fn resource_root_repeated_frozen_body_materialisations_preserve_the_producer() {
    let fixture =
        resource_body_materialisation_fixture(Some(StableResourceOwnerId::ResourceRoot {
            package: StablePackageIdentity::project_local("resource-body-tests"),
            directory: "shared/assets".to_owned(),
        }));
    let facts = &fixture.context.artefacts[0].body.resolution_facts;
    let [reference] = frozen_rows(facts)[..] else {
        panic!("the generic should capture just its URL reference");
    };
    let member = frozen_member(facts, reference.source_file, reference.path_syntax);
    assert_eq!(
        member.scoped_owner.as_deref(),
        Some(fixture.resource_origin.owner())
    );
    let materialise = || {
        let mut path_fork = fixture.owner_path_fork.fork_source().fork_for_module();
        let mut live_strings = fixture
            .preparation
            .string_table
            .clone_preserving_inherited_prefix();
        let provider_materialisations = empty_provider_materialisations();
        fixture
            .context
            .materialise_ast_at(
                0,
                ModuleMaterialisationInput {
                    identity: &fixture.identity,
                    requester_context: &fixture.preparation,
                    requester_call_span: None,
                    provider_materialisations: &provider_materialisations,
                    external_package_registry: &fixture.preparation.external_package_registry,
                    string_table: &mut live_strings,
                    path_fork: &mut path_fork,
                    style_directives: &fixture.preparation.style_directives,
                    template_const_loop_iteration_limit: fixture
                        .preparation
                        .template_const_loop_iteration_limit,
                    #[cfg(feature = "timers")]
                    timing_context: None,
                },
            )
            .expect("the frozen generic body should materialise")
    };
    let first = materialise();
    let second = materialise();
    let body_origin = |materialised: &super::MaterialisedGenericAst| {
        let resource = generated_body_resource_handle(materialised);
        let sidecar_resources = materialised
            .build_result
            .module_resources
            .as_ref()
            .expect("generated AST should retain its sidecar resource table");
        let sidecar_resources = sidecar_resources.borrow();
        assert_eq!(
            sidecar_resources.origins().len(),
            1,
            "each body materialisation should retain one sidecar origin row"
        );
        sidecar_resources
            .try_origin(resource)
            .expect("the body handle should resolve in its own sidecar table")
            .origin
            .clone()
    };
    let first_origin = body_origin(&first);
    let second_origin = body_origin(&second);
    assert_eq!(
        first_origin, fixture.resource_origin,
        "the first body materialisation must preserve its frozen stable origin"
    );
    assert_eq!(
        second_origin, fixture.resource_origin,
        "the second body materialisation must preserve its frozen stable origin"
    );
    assert_eq!(
        first_origin, second_origin,
        "independent body materialisations must preserve one stable resource origin"
    );
}

/// WHAT: owns idempotence within one shared sidecar table: repeated projections of one frozen
///       default reuse one local handle and one origin row.
/// WHY: `intern_origin` must collapse repeated stable-origin projections without making a
///      `ResourceId` valid outside the table that issued it.

#[test]
fn repeated_frozen_resource_default_projection_reuses_one_sidecar_handle() {
    let fixture = resource_default_materialisation_fixture(false);
    let folded_default = fixture
        .context
        .artefacts
        .first()
        .expect("the frozen context should retain one generic artefact")
        .signature
        .parameters
        .iter()
        .find(|parameter| parameter.name == "suffix")
        .and_then(|parameter| parameter.folded_default.as_ref())
        .expect("the frozen suffix parameter should have a default");

    // This repeat proof keeps the one table shared by all folded-value projections inside one
    // generated materialisation.
    let mut type_environment = TypeEnvironment::new();
    let string_type_id = type_environment.builtins().string;
    let external_registry = ExternalPackageRegistry::new();
    let module_resources = Rc::new(RefCell::new(ModuleResourceTable::new()));
    let mut path_fork = fixture.owner_path_fork.fork_source().fork_for_module();
    let mut materialiser = GeneratedFoldedValueMaterialiser {
        type_environment: &mut type_environment,
        external_registry: &external_registry,
        nominal_source: &fixture.preparation,
        module_resources: Rc::clone(&module_resources),
        path_fork: &mut path_fork,
    };
    let mut string_table = StringTable::new();
    let mut const_values = ConstValueStore::default();
    let first = super::materialize_public_folded_value(
        &mut materialiser,
        folded_default,
        string_type_id,
        &mut const_values,
        &mut string_table,
        None,
    )
    .expect("the first frozen default projection should succeed");
    let second = super::materialize_public_folded_value(
        &mut materialiser,
        folded_default,
        string_type_id,
        &mut const_values,
        &mut string_table,
        None,
    )
    .expect("the repeated frozen default projection should succeed");
    let first_resource = structural_resource_handle(&const_values, first);
    let second_resource = structural_resource_handle(&const_values, second);

    assert_eq!(
        first_resource, second_resource,
        "one sidecar table must reuse the handle for a repeated stable origin"
    );
    let module_resources = module_resources.borrow();
    assert_eq!(
        module_resources.origins().len(),
        1,
        "repeated projection must retain one sidecar table row"
    );
    assert_eq!(
        module_resources
            .try_origin(first_resource)
            .expect("the reused handle should resolve in the shared sidecar table")
            .origin,
        fixture.resource_origin,
    );
}

/// WHAT: owns stable-origin identity across independent materialisations: each fresh sidecar
///       resolves its own handle to the origin frozen by the declaring module.
/// WHY: production materialisation must re-intern the frozen origin for every generated AST
///      rather than minting a distinct origin for each call.
#[test]
fn repeated_frozen_resource_default_materialisations_preserve_stable_origin_across_sidecars() {
    let fixture = resource_default_materialisation_fixture(false);
    let folded_default = fixture
        .context
        .artefacts
        .first()
        .expect("the frozen context should retain one generic artefact")
        .signature
        .parameters
        .iter()
        .find(|parameter| parameter.name == "suffix")
        .and_then(|parameter| parameter.folded_default.as_ref())
        .expect("the frozen suffix parameter should have a default");
    let PublicFoldedValue::String(OwnedFoldedString::Pieces(pieces)) = folded_default else {
        panic!("the parameter default should freeze as a structural public string");
    };
    let [OwnedFoldedStringPiece::Resource(frozen_origin, 0)] = pieces.as_slice() else {
        panic!("the frozen default should retain one stable resource origin");
    };
    assert_eq!(
        frozen_origin, &fixture.resource_origin,
        "the public folded default must retain the declaring module's origin"
    );

    let materialise_once = || {
        let mut path_fork = fixture.owner_path_fork.fork_source().fork_for_module();
        let mut live_strings = fixture
            .preparation
            .string_table
            .clone_preserving_inherited_prefix();
        let provider_materialisations = empty_provider_materialisations();
        fixture
            .context
            .materialise_ast_at(
                0,
                ModuleMaterialisationInput {
                    identity: &fixture.identity,
                    requester_context: &fixture.preparation,
                    requester_call_span: None,
                    provider_materialisations: &provider_materialisations,
                    external_package_registry: &fixture.preparation.external_package_registry,
                    string_table: &mut live_strings,
                    path_fork: &mut path_fork,
                    style_directives: &fixture.preparation.style_directives,
                    template_const_loop_iteration_limit: fixture
                        .preparation
                        .template_const_loop_iteration_limit,
                    #[cfg(feature = "timers")]
                    timing_context: None,
                },
            )
            .expect("the frozen generic should materialise")
    };
    let first_materialised = materialise_once();
    let second_materialised = materialise_once();

    let generated_resource = |materialised: &super::MaterialisedGenericAst| {
        let generated_signature = materialised
            .build_result
            .ast
            .nodes
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::Function(path, signature, _) if path == &materialised.instance_path => {
                    Some(signature)
                }
                _ => None,
            })
            .expect("materialisation should emit the generated function");
        let generated_parameter = generated_signature
            .parameters
            .iter()
            .find(|parameter| {
                parameter.default.is_some_and(|value_id| {
                    matches!(
                        materialised.build_result.ast.const_values.payload(value_id),
                        Some(ConstValuePayload::String(ConstStringValue::Pieces(_)))
                    )
                })
            })
            .expect("the generated signature should retain its suffix resource parameter");
        structural_resource_handle(
            &materialised.build_result.ast.const_values,
            generated_parameter.default.expect("fixture default"),
        )
    };
    let first_resource = generated_resource(&first_materialised);
    let second_resource = generated_resource(&second_materialised);

    let first_origin = {
        let sidecar_resources = first_materialised
            .build_result
            .module_resources
            .as_ref()
            .expect("first generated AST should retain its sidecar resource table");
        let sidecar_resources = sidecar_resources.borrow();
        assert_eq!(
            sidecar_resources.origins().len(),
            1,
            "the first materialisation should retain one sidecar origin row"
        );
        sidecar_resources
            .try_origin(first_resource)
            .expect("the first handle should resolve in its own sidecar table")
            .origin
            .clone()
    };
    let second_origin = {
        let sidecar_resources = second_materialised
            .build_result
            .module_resources
            .as_ref()
            .expect("second generated AST should retain its sidecar resource table");
        let sidecar_resources = sidecar_resources.borrow();
        assert_eq!(
            sidecar_resources.origins().len(),
            1,
            "the second materialisation should retain one sidecar origin row"
        );
        sidecar_resources
            .try_origin(second_resource)
            .expect("the second handle should resolve in its own sidecar table")
            .origin
            .clone()
    };

    assert_eq!(
        first_origin, *frozen_origin,
        "the first sidecar must resolve to the origin frozen in the public default"
    );
    assert_eq!(
        second_origin, *frozen_origin,
        "the second sidecar must resolve to the origin frozen in the public default"
    );
    assert_eq!(
        first_origin, second_origin,
        "independent materialisations must preserve one stable resource origin"
    );
}

#[test]
fn requester_template_identity_index_is_exact_and_rejects_duplicate_bodies() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let identity = generated_identity("indexed").declaration().clone();
    let body_path = path_fork
        .try_intern_portable_path("src/indexed.moth", &mut string_table)
        .expect("test path fits");
    let imported_path = path_fork
        .try_intern_portable_path("src/imported.moth", &mut string_table)
        .expect("test path fits");
    let mut templates = FxHashMap::default();
    templates.insert(
        body_path,
        retained_template(body_path, identity.clone(), true),
    );
    templates.insert(
        imported_path,
        retained_template(imported_path, identity.clone(), false),
    );

    let index = ModuleMaterialisationCapture::generic_template_identity_index(&templates)
        .expect("bodyless imported templates must not conflict with retained bodies");
    assert_eq!(index.get(&identity), Some(&body_path));

    let duplicate_path = path_fork
        .try_intern_portable_path("src/duplicate.moth", &mut string_table)
        .expect("test path fits");
    templates.insert(
        duplicate_path,
        retained_template(duplicate_path, identity, true),
    );
    assert!(
        ModuleMaterialisationCapture::generic_template_identity_index(&templates).is_err(),
        "two retained bodies must not publish one declaration identity"
    );
}

#[test]
fn frozen_lookup_is_scoped_to_the_retained_source() {
    let owner = SourceId::COMPILATION_ROOT;
    let path_syntax = PathSyntaxId::try_from_index(0).expect("compact path handle fits");
    let mut references = ResolvedFileReferenceTable::default();
    references
        .push(ResolvedFileReference {
            source_file: owner,
            path_syntax,
            class: URL_FILE,
            outcome: url_outcome("assets/logo.svg", None),
        })
        .expect("the first row should be unique");
    let facts = Stage0ResolutionFacts::FrozenGeneric(references);
    assert!(facts.lookup(owner, path_syntax).is_some());
    assert!(
        facts.lookup(SourceId::from_index(7), path_syntax).is_none(),
        "a requester source with the same path handle must not read the donor row"
    );
}

#[test]
fn generic_body_rejects_foreign_source_range() {
    let owner = TestSourceTokensBuilder::new(SourceId::COMPILATION_ROOT)
        .finish()
        .expect("empty canonical source owner should finish");
    let foreign_range =
        TokenRange::from_raw(SourceId::from_index(7), 0, 0).expect("range ordering is valid");
    let error = GenericFunctionBody::source(owner, foreign_range, None, PathId::ROOT)
        .expect_err("a generic body must reject a range owned by another source");
    assert!(
        error.message.contains("foreign source identity"),
        "unexpected foreign-range error: {error:?}",
    );
}
#[test]
fn stale_in_range_template_row_fails_declaration_identity_validation() {
    let expected = generated_identity("expected");
    let stale = generated_identity("stale");
    let context = ModuleMaterialisationContext::from_identities_for_test(vec![
        expected.declaration().clone(),
    ]);
    let artefact = &context.artefacts[0];

    check_materialisation_row_identity(artefact, &expected)
        .expect("the indexed row matches the request identity");
    let error = check_materialisation_row_identity(artefact, &stale)
        .expect_err("a stale but in-range row must never materialise");
    assert!(
        error.message.contains("declaration identity"),
        "unexpected declaration identity error: {error:?}"
    );
}

#[test]
fn provider_context_rebases_same_index_foreign_paths_by_spelling_for_the_requester() {
    // A published provider context retains the path table and source string table that issued
    // its retained `PathId`s. A requester from an independent boundary can hold a different
    // spelling at the same numeric index, so numeric reuse would render the wrong module.
    // The rebase must re-intern every retained path by spelling into the requester's fork and
    // rewrite the retained artefact paths through that remap.
    let mut provider_strings = StringTable::new();
    let mut provider_builder = PathInternerBuilder::new();
    let provider_source_file = provider_builder
        .try_intern_portable_path("provider/@mod.moth", &mut provider_strings)
        .expect("provider paths fit the checked table");
    let provider_function_path = provider_builder
        .try_intern_portable_path("provider/@mod.moth/generate", &mut provider_strings)
        .expect("provider paths fit the checked table");
    let provider_path_table = Arc::new(provider_builder.freeze());
    let source_string_table = Arc::new(provider_strings.freeze());

    let mut context = ModuleMaterialisationContext::from_identities_for_test(vec![
        generated_identity("published").declaration().clone(),
    ]);
    let row = Arc::make_mut(&mut context.artefacts[0]);
    row.source_file = provider_source_file;
    row.function_path = provider_function_path;
    context.install_identity_tables(Arc::clone(&provider_path_table), source_string_table);

    // The requester's fork already interns "shared/@mod.moth" at indexes the provider table
    // also occupies, while naming different components behind them: same numeric index,
    // different spelling domains.
    let mut requester_strings = StringTable::new();
    requester_strings.intern("shared");
    requester_strings.intern("@mod.moth");
    let mut requester_fork = PathInternerFork::empty();
    let requester_shared = requester_fork
        .try_intern_portable_path("shared/@mod.moth", &mut requester_strings)
        .expect("requester paths fit the checked table");

    let rebased = context
        .rebased_for_requester(&mut requester_fork, &mut requester_strings)
        .expect("a well-formed provider context rebases into the requester domain");

    let artefact = &rebased.artefacts[0];
    assert_ne!(
        artefact.source_file, provider_source_file,
        "the requester domain must re-issue the retained source path"
    );
    assert_ne!(
        artefact.function_path, provider_function_path,
        "the requester domain must re-issue the retained function path"
    );

    // Both spellings must render correctly in their own domains, and the requester's
    // remapped paths must resolve through the requester's live fork table. The returned
    // context does not retain another complete requester snapshot.
    let requester_table = requester_fork.snapshot_table();
    let requester_frozen_strings = Arc::new(requester_strings.clone().freeze());
    let mut scratch = Vec::new();
    assert_eq!(
        provider_path_table.render_portable_frozen(
            context.artefacts[0].source_file,
            context
                .source_string_table
                .as_ref()
                .expect("source strings"),
            &mut scratch
        ),
        "provider/@mod.moth"
    );
    assert_eq!(
        requester_table.render_portable_frozen(
            artefact.source_file,
            &requester_frozen_strings,
            &mut scratch
        ),
        "provider/@mod.moth",
        "the requester spelling must follow the provider's, not its own colliding node"
    );
    let requester_rendered_function = requester_table.render_portable_frozen(
        artefact.function_path,
        &requester_frozen_strings,
        &mut scratch,
    );
    assert_eq!(
        requester_rendered_function, "provider/@mod.moth/generate",
        "the remapped function path must spell the provider's components"
    );
    assert_ne!(
        requester_table.render_portable_frozen(
            artefact.source_file,
            &requester_frozen_strings,
            &mut scratch
        ),
        requester_table.render_portable_frozen(
            requester_shared,
            &requester_frozen_strings,
            &mut scratch
        ),
        "the same numeric prefix must not collapse distinct domains"
    );
}

#[cfg(feature = "data_layout_memory_probe")]
#[test]
fn const_closure_rebase_records_requester_remap_ledger_totals() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    crate::compiler_frontend::instrumentation::prepare_memory_ledger();
    crate::compiler_frontend::instrumentation::reset_memory_ledger();

    let mut provider_strings = StringTable::new();
    let mut provider_builder = PathInternerBuilder::new();
    let provider_function_path = provider_builder
        .try_intern_portable_path("provider/@package.moth/decorate", &mut provider_strings)
        .expect("provider const path should fit");
    let provider_path_table = Arc::new(provider_builder.freeze());
    let provider_source_strings = Arc::new(provider_strings.freeze());
    let origin = OriginFunctionId::new_free(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("test"),
            "main".to_owned(),
            ModuleRootRole::Normal,
        ),
        "decorate".to_owned(),
    );
    let mut context = ModuleMaterialisationContext::from_const_origins_with_identity_for_test(
        vec![Some(origin)],
        provider_path_table,
        provider_source_strings,
    );
    Arc::make_mut(&mut context.const_functions)[0].function_path = provider_function_path;

    let mut requester_fork = PathInternerFork::empty();
    let mut requester_strings = StringTable::new();
    let rows = context
        .rebased_const_closure_for_requester(&[0], &mut requester_fork, &mut requester_strings)
        .expect("the const closure should rebase")
        .expect("the context retains its const identity pair");
    assert_eq!(rows.len(), 1, "the selected const row should rebase once");

    let snapshot = crate::compiler_frontend::instrumentation::snapshot_memory_ledger();
    crate::compiler_frontend::instrumentation::reset_memory_ledger();
    assert_eq!(
        snapshot.requester_remap_count, 1,
        "one const closure rebase must record one requester remap"
    );
    assert!(
        snapshot.requester_remap_used_bytes > 0,
        "the const closure mapping must contribute used bytes"
    );
    assert!(
        snapshot.requester_remap_capacity_bytes >= snapshot.requester_remap_used_bytes,
        "the recorded capacity must cover the mapped rows"
    );
}

#[test]
fn incomplete_or_missing_retained_identity_pair_rejects_rebase() {
    let mut incomplete = ModuleMaterialisationContext::from_identities_for_test(vec![
        generated_identity("incomplete").declaration().clone(),
    ]);
    incomplete.path_table = Some(Arc::new(PathInternerFork::empty().snapshot_table()));
    let mut requester_fork = PathInternerFork::empty();
    let mut requester_strings = StringTable::new();
    let error = incomplete
        .rebased_for_requester(&mut requester_fork, &mut requester_strings)
        .err()
        .expect("an incomplete retained identity pair must reject rebasing");
    assert!(
        error.message.contains("incomplete identity table pair"),
        "unexpected incomplete-pair error: {error:?}"
    );

    let missing = ModuleMaterialisationContext::from_identities_for_test(vec![
        generated_identity("missing").declaration().clone(),
    ]);
    let error = missing
        .rebased_for_requester(&mut requester_fork, &mut requester_strings)
        .err()
        .expect("a rebase without an issuing identity pair must reject");
    assert!(
        error
            .message
            .contains("cannot rebase without an issuing identity table pair"),
        "unexpected missing-pair error: {error:?}"
    );
}

#[test]
fn materialised_body_declaration_cursor_translates_colliding_symbol_payloads() {
    let source = SourceId::COMPILATION_ROOT;
    let source_file = PathId::ROOT;
    let mut donor_strings = StringTable::new();
    let donor_current = donor_strings.intern("donor current");
    let donor_token_at = donor_strings.intern("donor token-at");
    let mut builder = TestSourceTokensBuilder::new(source);
    builder
        .push_symbol(TokenTag::SYMBOL, donor_current, token_span())
        .expect("donor current token should be valid");
    builder
        .push_symbol(TokenTag::SYMBOL, donor_token_at, token_span())
        .expect("donor token-at token should be valid");
    let owner = builder
        .finish()
        .expect("canonical symbol fixture should finish");
    let end = TokenIndex::try_from_index(owner.len()).expect("test range should fit");
    let range = TokenRange::try_new_for(
        owner.as_ref(),
        TokenIndex::try_from_index(0).expect("test range should fit"),
        end,
    )
    .expect("test range should be in bounds");
    let body = GenericFunctionBody::materialised(
        owner,
        range,
        None,
        source_file,
        MaterialisedDonorContext {
            resolution_facts: Arc::new(Stage0ResolutionFacts::FrozenGeneric(Default::default())),
            frozen_identity_handle: FrozenIdentityHandle::new(),
            source_path_table: None,
            source_string_table: Some(Arc::new(donor_strings.freeze())),
            construction_facts: None,
        },
    )
    .expect("the materialised body should retain its donor strings");

    let mut requester_strings = StringTable::new();
    let requester_current = requester_strings.intern("requester current");
    let requester_token_at = requester_strings.intern("requester token-at");
    assert_eq!(
        requester_current, donor_current,
        "the fixture must collide on the current symbol handle",
    );
    assert_eq!(
        requester_token_at, donor_token_at,
        "the fixture must collide on the token-at symbol handle",
    );

    let parse_owner = body.parse_owner();
    let (cursor, source_id) = parse_owner
        .cursor()
        .expect("the materialised body should borrow its canonical cursor");
    assert_eq!(source_id, source);
    let declaration = cursor.declaration_cursor();
    let current = declaration
        .current_string_id_in(&mut requester_strings)
        .expect("the declaration cursor should translate its current donor symbol")
        .expect("the current token should carry a symbol payload");
    assert_eq!(
        requester_strings.resolve(current),
        "donor current",
        "DeclarationCursor must resolve current symbols through the donor origin",
    );
    let token_at = declaration
        .token_string_id_at_in(1, &mut requester_strings)
        .expect("the declaration cursor should translate its token-at donor symbol")
        .expect("the token-at position should carry a symbol payload");
    assert_eq!(
        requester_strings.resolve(token_at),
        "donor token-at",
        "token-at reads must resolve through the donor origin rather than raw requester IDs",
    );
}

/// Exercise the same captured declaring inputs across independently reconstructed sidecars.
pub(super) fn prepare_closure_fixture(
    build_result: AstBuildResult,
    path_fork: &PathInternerFork,
) -> ModuleMaterialisationPreparation {
    let fixture = generated_identity("fixture");
    prepare_closure_fixture_for_origin(
        build_result,
        path_fork,
        fixture.declaration().module_origin(),
    )
}

fn prepare_closure_fixture_for_origin(
    mut build_result: AstBuildResult,
    path_fork: &PathInternerFork,
    origin: &StableModuleOriginIdentity,
) -> ModuleMaterialisationPreparation {
    let mut builder = build_result
        .materialisation_context
        .take()
        .expect("the module retains its declaring capture");
    builder
        .install_concrete_executable_contracts(
            &build_result.ast.const_values,
            origin,
            &FxHashMap::default(),
            &FxHashMap::default(),
            &ModuleResourceTable::new(),
            path_fork,
        )
        .expect("private callable and nominal identities should install");
    let signatures = Rc::downgrade(&builder.context().resolved_function_signatures_by_path);
    let fields = Rc::downgrade(&builder.context().resolved_struct_fields_by_path);
    let variants = Rc::downgrade(&builder.context().choice_variant_shells_by_path);
    let preparation = builder
        .finish_preparation(
            &build_result.ast.const_values,
            &ModuleResourceTable::new(),
            path_fork,
        )
        .expect("the declaring closure should detach");
    drop(build_result);
    assert!(signatures.upgrade().is_none());
    assert!(fields.upgrade().is_none());
    assert!(variants.upgrade().is_none());
    preparation
}

pub(super) fn closure_request(
    preparation: &ModuleMaterialisationPreparation,
    name: &str,
) -> GeneratedFunctionIdentity {
    let declaration = preparation
        .stable_context
        .artefacts
        .iter()
        .find(|artefact| artefact.declaration_identity.defining_name() == name)
        .expect("the declaring context retains the requested template");
    GeneratedFunctionIdentity::new(
        declaration.declaration_identity.clone(),
        Box::new([CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        )]),
        Box::new([]),
    )
}

fn empty_provider_materialisations() -> ProviderMaterialisationRegistry {
    ProviderMaterialisationRegistry::default()
}

pub(super) fn materialise_closure_request(
    declaring: &ModuleMaterialisationPreparation,
    requester: &ModuleMaterialisationPreparation,
    identity: &GeneratedFunctionIdentity,
    strings: &mut StringTable,
    paths: &mut PathInternerFork,
) -> super::MaterialisedGenericAst {
    let provider_materialisations = empty_provider_materialisations();
    declaring
        .materialise_ast(
            identity,
            requester,
            None,
            strings,
            paths,
            &provider_materialisations,
            #[cfg(feature = "timers")]
            None,
        )
        .expect("the stable declaring closure should reconstruct a sidecar")
}

#[test]
fn replayed_nested_nominal_application_demands_its_private_builtin_proof() {
    let (build, mut paths, mut strings) = parse_single_file_ast_build_result(
        r#"
READS = { get {must NOT_FAIL, This, index I32 -> I32, Error!}, }
Subject = READS
Inspection of Subject = (subject Subject)

Marker = {}
probe {marker Marker, items [I32] -> I32:
    inspections [Inspection of [I32]] = [Inspection(items)]
    return inspections.length()
}
"#,
    )
    .expect("template validation should check the builtin signature without requiring its proof");
    let preparation = prepare_closure_fixture(build, &paths);
    let identity = closure_request(&preparation, "probe");
    let materialised = materialise_closure_request(
        &preparation,
        &preparation,
        &identity,
        &mut strings,
        &mut paths,
    );
    assert!(
        materialised
            .build_result
            .selected_method_constraints
            .iter()
            .any(|check| matches!(
                check.method,
                SelectedMethod::FallibleBuiltin(name) if strings.resolve(name) == "get"
            ) && check.constraint == Some(ExecutionConstraint::NotFail)),
        "the concrete application must demand the private limit's unused builtin proof"
    );
}

#[test]
fn generated_private_trait_requirement_retains_provider_request() {
    let provider_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("frozen-tests"),
        "provider".to_owned(),
        ModuleRootRole::Normal,
    );
    let (provider_build, provider_paths, provider_strings) =
        parse_single_file_ast_build_result_with_path(
            r#"
Request = (:Query,)
Stamp = (sequence I32)

HANDLER = {
    stamp Stamp,
    handle {This, request Request -> String},
}

T = {}
Receiver = HANDLER
Packet of T = (payload T, stamp Stamp)

handle {
    this Packet of T, query Request -> String
:
    return "handled"
}

render {
    value Receiver -> String
:
    return value.handle(request = Request::Query)
}

$export
show {
    value T -> String
:
    packet Packet of I32 = Packet(42, Stamp(7))
    return render(packet)
}
"#,
            "provider/@mod.moth",
        )
        .expect("the provider should build from source");
    let public_surface = &provider_build.public_interface_projection_input;
    let [show] = public_surface.root_table.roots.as_slice() else {
        panic!("show must be the only public declaration");
    };
    assert_eq!(
        provider_paths
            .component(show.path)
            .map(|name| provider_strings.resolve(name)),
        Some("show"),
    );
    assert!(
        public_surface.trait_roots.is_empty(),
        "HANDLER must not be published"
    );
    let mut provider =
        prepare_closure_fixture_for_origin(provider_build, &provider_paths, &provider_origin);
    let identity = closure_request(&provider, "show");
    let (requester_build, mut paths, mut strings) =
        parse_single_file_ast_build_result("Request = (other Bool)\n")
            .expect("the independent requester should build");
    let requester = prepare_closure_fixture(requester_build, &paths);

    provider.stable_context = Arc::new(
        provider
            .stable_context
            .rebased_for_requester_with(
                &provider_paths.snapshot_table(),
                &provider_strings,
                &mut paths,
                &mut strings,
            )
            .expect("the provider should retain its declaring paths in the requester"),
    );
    let mut generated =
        materialise_closure_request(&provider, &requester, &identity, &mut strings, &mut paths);
    let context = generated
        .build_result
        .materialisation_context
        .as_ref()
        .expect("the nested request retains the sidecar environment")
        .context();
    let trait_identity = CanonicalTraitIdentity::ModulePrivate(ModulePrivateTraitIdentity::new(
        provider_origin.clone(),
        "provider/@mod.moth/HANDLER".to_owned(),
    ));
    let trait_id = context
        .trait_environment
        .id_for_canonical_identity(&trait_identity)
        .expect("the generated environment must install the provider-private HANDLER");
    let handler = context
        .trait_environment
        .get(trait_id)
        .expect("HANDLER must be resolved");
    assert_eq!(
        handler.visibility,
        TraitVisibility::Source { exported: false }
    );
    assert_eq!(
        paths.render_portable(handler.source_file, &strings, &mut Vec::new()),
        "provider/@mod.moth",
    );
    let TraitRequirementKind::Field(stamp) = handler.requirements[0].kind else {
        panic!("HANDLER must retain its common field");
    };
    assert_eq!(
        context
            .type_environment
            .canonical_identity_for_type_id(stamp),
        Some(&CanonicalTypeIdentity::ModulePrivateNominal(
            ModulePrivateNominalIdentity::new(
                provider_origin.clone(),
                "provider/@mod.moth/Stamp".to_owned(),
                OriginTypeCategory::Custom
            )
        ))
    );
    let requirement = handler
        .requirements
        .iter()
        .find(|requirement| strings.resolve(requirement.name) == "handle")
        .expect("HANDLER must retain its authored method");
    let [request] = requirement
        .method()
        .expect("method requirement")
        .parameters
        .as_slice()
    else {
        panic!("HANDLER.handle must retain its non-receiver parameter");
    };
    let request_identity =
        CanonicalTypeIdentity::ModulePrivateNominal(ModulePrivateNominalIdentity::new(
            provider_origin,
            "provider/@mod.moth/Request".to_owned(),
            OriginTypeCategory::Custom,
        ));
    assert_eq!(
        context
            .type_environment
            .canonical_identity_for_type_id(request.type_id),
        Some(&request_identity),
    );

    let visibility = context
        .binding_environment
        .file_visibility_by_source
        .get(&handler.source_file)
        .expect("the generated source must retain a visibility row");
    assert!(
        visibility
            .visible_source_names
            .keys()
            .chain(visibility.visible_type_alias_names.keys())
            .all(|&name| strings.resolve(name) != "Request"),
        "the signature dependency must not make Request visible by name",
    );
    let provider_request_paths: Vec<_> = context
        .nominal_type_ids_by_path
        .iter()
        .filter_map(|(&path, &type_id)| (type_id == request.type_id).then_some(path))
        .collect();
    assert!(
        !provider_request_paths.is_empty(),
        "the generated environment must install the provider's exact Request declaration",
    );
    assert!(
        provider_request_paths
            .iter()
            .all(|path| !visibility.visible_declaration_paths.contains(path)),
        "the signature dependency must not make Request visible through declaration fallback",
    );

    let capture = generated
        .build_result
        .materialisation_context
        .take()
        .expect("render has a requester context");
    let mut requests = install_generated_request_contracts(
        &generated.build_result.deferred_generic_requests,
        capture.context(),
        capture.context().generic_function_templates(),
        &capture.context().external_package_registry,
        &paths,
        &mut generated.build_result.ast,
        &mut Default::default(),
    )
    .expect("the frozen private handler selection must issue the render request");
    let render = requests.pop().expect("show requests render").identity;
    assert_eq!(render.declaration().defining_name(), "render");
    assert!(requests.is_empty());
    assert_eq!(render.evidence()[0].trait_identity(), &trait_identity);
    let resources = generated
        .build_result
        .module_resources
        .as_ref()
        .expect("sidecar resources")
        .borrow();
    let replay = capture
        .finish_preparation(&generated.build_result.ast.const_values, &resources, &paths)
        .expect("render's exact concrete selection must detach");
    drop(resources);
    drop(generated);

    let mut rendered =
        materialise_closure_request(&provider, &replay, &render, &mut strings, &mut paths);
    let capture = rendered
        .build_result
        .materialisation_context
        .as_ref()
        .expect("the generated handle has a requester context");
    let requests = install_generated_request_contracts(
        &rendered.build_result.deferred_generic_requests,
        capture.context(),
        capture.context().generic_function_templates(),
        &capture.context().external_package_registry,
        &paths,
        &mut rendered.build_result.ast,
        &mut Default::default(),
    )
    .expect("render should dispatch to the retained private receiver template");
    let [handle] = requests.as_slice() else {
        panic!("render must request exactly one handler");
    };
    let original_handle = provider
        .stable_context
        .declaration_rows()
        .find_map(|(declaration, _)| {
            (declaration.defining_name() == "handle").then_some(declaration)
        })
        .expect("the provider owns the handler template");
    assert_eq!(handle.identity.declaration(), original_handle);
    assert_eq!(
        handle.identity.type_arguments(),
        &[CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32,)
        )],
    );
}

#[test]
fn replay_projects_unnamed_receiver_methods_and_retains_only_reachable_summaries() {
    let project = tempfile::tempdir().expect("the project fixture should create");
    for (name, source) in [
        ("@config.moth", "[in project_name:docs]\n"),
        (
            "@entry.moth",
            r#"
@carrier make_numbers, make_flags
@consumer from_concrete, from_symbolic, receipt_from_factory, keep

number = from_concrete(false, make_numbers())
flag = from_symbolic(make_flags())
receipt = receipt_from_factory(false)
marker = keep(true)

$runtime
[:[number] [flag] [receipt] [marker]]
"#,
        ),
        (
            "carrier/@package.moth",
            r#"
T = {}

$export
Box of T = (payload T, code I32)

read_code {
    this Box of T -> I32
:
    return this.code
}

$export
Receipt = (total I32)

receipt_total {
    this Receipt -> I32
:
    return this.total
}

$export
Unused = (count I32)

unrelated {
    this Unused -> I32
:
    return this.count
}

$export
Envelope of T = (boxed Box of T, receipt Receipt)

$export
make_numbers {
    -> Envelope of I32
:
    return Envelope(Box(9, 17), Receipt(31))
}

$export
make_flags {
    -> Envelope of Bool
:
    return Envelope(Box(true, 23), Receipt(37))
}

$export
Box.read_code, Receipt.receipt_total, Unused.unrelated
"#,
        ),
        (
            "consumer/@mod.moth",
            r#"
@carrier make_numbers

$export
@carrier Envelope, Unused

READ_CODE = {
    read_code {This -> I32},
}

Data = READ_CODE
read_bound {
    item Data -> I32
:
    return item.read_code()
}

HAS_RECEIPT = {
    receipt_total {This -> I32},
}

Value = HAS_RECEIPT
total_bound {value Value -> I32:
    return value.receipt_total()
}

Marker = {}
T = {}

$export
from_concrete {
    marker Marker, envelope Envelope of I32 -> I32
:
    code = read_bound(envelope.boxed)
    return total_bound(envelope.receipt)
}

$export
from_symbolic {
    envelope Envelope of T -> I32
:
    return read_bound(envelope.boxed)
}

$export
receipt_from_factory {
    marker Marker -> I32
:
    return make_numbers().receipt.total
}

$export
keep {
    item T -> T
:
    return item
}
"#,
        ),
    ] {
        let path = project.path().join(name);
        std::fs::create_dir_all(path.parent().expect("fixture file has a parent"))
            .expect("the project fixture directory should create");
        std::fs::write(path, source).expect("the project fixture source should write");
    }

    let mut config = Config::new(project.path().to_owned());
    config.project_name = "docs".to_owned();
    let frontend = match compile_project_frontend(
        &mut config,
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut BuilderSurface::with_mandatory_core(),
        &mut BoundaryAccumulator::with_root_string_table(StringTable::new()),
    )
    .expect("the canonical frontend should complete")
    {
        CompilationOutcome::Success { value, .. } => value,
        CompilationOutcome::Diagnosed(reports) => panic!(
            "receiver replay must succeed: {}",
            format_terse_diagnostic_reports(&reports).join("\n"),
        ),
    };
    frontend
        .project
        .require_all_successful()
        .expect("all three module artefacts must publish");

    let carrier = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .filter_map(|artifact| artifact.support_interface.as_ref())
        .find(|interface| {
            interface
                .concrete_call_summaries
                .iter()
                .any(|record| record.origin.defining_name() == "receipt_total")
        })
        .expect("the carrier package publishes receiver summaries on its support interface");
    let box_origin = OriginTypeId::new(
        carrier.module_origin.clone(),
        "Box".to_owned(),
        OriginTypeCategory::Custom,
    );
    let read_code = GeneratedDeclarationIdentity::Public(OriginFunctionId::new_receiver(
        carrier.module_origin.clone(),
        "read_code".to_owned(),
        box_origin,
    ));

    let generated_methods = frontend
        .project
        .generated
        .sidecars()
        .filter(|sidecar| sidecar.identity.declaration() == &read_code)
        .map(|sidecar| sidecar.identity.type_arguments())
        .collect::<Vec<_>>();
    for scalar in [
        CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        CanonicalBuiltinType::Bool,
    ] {
        let argument = [CanonicalTypeIdentity::Builtin(scalar)];
        assert!(
            generated_methods.contains(&argument.as_slice()),
            "both concrete and symbolic field receivers must reach Box's actual method body",
        );
    }

    let summary = |name| {
        carrier
            .concrete_call_summaries
            .iter()
            .find(|record| record.origin.defining_name() == name)
            .expect("the same provider publishes both concrete receiver methods")
    };
    let receipt = summary("receipt_total");
    let unrelated = summary("unrelated");
    let consumer = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .find(|artifact| {
            artifact.normal_interface.as_ref().is_some_and(|interface| {
                interface
                    .module_origin
                    .logical_module_path()
                    .ends_with("consumer")
            })
        })
        .expect("the consumer publishes its normal interface");
    assert!(
        consumer
            .normal_interface
            .as_ref()
            .expect("the consumer publishes its facade")
            .concrete_call_summaries
            .iter()
            .any(|record| record.origin == unrelated.origin),
        "the unrelated method must be available at both detach and publication",
    );
    let declaring = consumer
        .module
        .metadata
        .materialisation_context
        .as_ref()
        .expect("the consumer publishes its retained templates");
    assert!(
        declaring
            .concrete_call_summaries
            .iter()
            .any(|record| record.origin == receipt.origin && record.summary == receipt.summary),
        "the factory's returned Envelope must carry its unnamed Receipt summary",
    );
    let concrete = declaring
        .artefacts
        .iter()
        .find(|artefact| artefact.declaration_identity.defining_name() == "from_concrete")
        .expect("signature-only envelope consumer");
    assert!(
        concrete.receiver_summary_origins.contains(&receipt.origin),
        "the selected concrete receiver's origin is needed even without a direct import"
    );
    assert!(
        declaring
            .concrete_call_summaries
            .iter()
            .all(|record| record.origin != unrelated.origin),
        "an unrelated nominal from the same provider must not retain its method summary",
    );
    let factory = declaring
        .artefacts
        .iter()
        .find(|artefact| artefact.declaration_identity.defining_name() == "receipt_from_factory")
        .expect("the factory wrapper is retained");
    assert_eq!(
        factory.receiver_summary_origins.as_ref(),
        std::slice::from_ref(&receipt.origin),
    );
    let keep = declaring
        .artefacts
        .iter()
        .find(|artefact| artefact.declaration_identity.defining_name() == "keep")
        .expect("the generic identity is retained");
    assert!(
        keep.receiver_summary_origins.is_empty(),
        "the identity sidecar must not inherit the wrapper's receiver summary",
    );
}

#[test]
fn callable_only_nominal_signature_retains_private_blueprint() {
    let (build_result, path_fork, mut strings) = parse_single_file_ast_build_result(concat!(
        "Packet = (details = (text String = \"retained\"))\n",
        "make {  -> Packet:\n    return Packet()\n}\n",
        "T = {}\ndraw {value T  -> String:\n    return make().details.text\n}\n",
    ))
    .expect("private callable nominal source should build");
    let preparation = prepare_closure_fixture(build_result, &path_fork);
    let identity = closure_request(&preparation, "draw");
    let (declaring_context, template_index) = preparation
        .declaring_context_for_identity(identity.declaration())
        .expect("draw is retained");
    let artefact = &declaring_context.artefacts[template_index];
    assert!(
        artefact
            .visibility
            .source_names
            .iter()
            .chain(artefact.visibility.type_alias_names.iter())
            .all(|binding| binding.visible_name != "Packet"),
        "a callable-only Packet blueprint must not add a source-visible nominal name",
    );
    assert!(
        artefact
            .visibility
            .source_names
            .iter()
            .any(|binding| binding.visible_name == "make"),
        "the generic body must retain its selected helper name",
    );
    let child = artefact.nominal_blueprints.keys().find(|identity| matches!(identity,
        CanonicalTypeIdentity::ModulePrivateNominal(origin) if !origin.member_route().is_empty()
    )).expect("the callable result retains its private inline child");
    assert!(
        !artefact
            .nominals
            .iter()
            .any(|binding| &binding.identity == child),
        "the inline child must not gain a source declaration"
    );
    let mut generated_paths = path_fork.fork_source().fork_for_module();
    let materialised = materialise_closure_request(
        &preparation,
        &preparation,
        &identity,
        &mut strings,
        &mut generated_paths,
    );
    assert!(materialised.build_result.ast.nodes.iter().any(|node|
        matches!(&node.kind, NodeKind::Function(path, _, _) if *path == materialised.instance_path)
    ), "draw must materialise against the private helper's retained nominal result");
    lower_closure_request(
        materialised,
        &preparation,
        &mut strings,
        &mut generated_paths,
    );
}

fn assert_nested_closure_materialises(
    build_result: AstBuildResult,
    path_fork: PathInternerFork,
    mut strings: StringTable,
    distinct_sources: bool,
) {
    let preparation = prepare_closure_fixture(build_result, &path_fork);
    let outer_identity = closure_request(&preparation, "outer");
    let inner_identity = closure_request(&preparation, "inner");
    let (outer_context, outer_index) = preparation
        .declaring_context_for_identity(outer_identity.declaration())
        .expect("outer");
    let outer = &outer_context.artefacts[outer_index];
    let (inner_context, inner_index) = preparation
        .declaring_context_for_identity(inner_identity.declaration())
        .expect("inner");
    let inner = &inner_context.artefacts[inner_index];
    assert_eq!(outer.source_file != inner.source_file, distinct_sources);
    assert!(
        outer.local_declarations.is_empty(),
        "the outer body must not itself select the helper-only constant"
    );
    assert!(
        !inner.local_declarations.is_empty(),
        "the inner body owns its independent constant visibility"
    );

    let mut generated_paths = path_fork.fork_source().fork_for_module();
    let mut outer = materialise_closure_request(
        &preparation,
        &preparation,
        &outer_identity,
        &mut strings,
        &mut generated_paths,
    );
    assert_eq!(outer.build_result.deferred_generic_requests.len(), 1);
    let resources = outer
        .build_result
        .module_resources
        .as_ref()
        .expect("the sidecar owns resources")
        .borrow();
    let nested = outer
        .build_result
        .materialisation_context
        .take()
        .expect("the outer sidecar retains its nested request capture")
        .finish_preparation(
            &outer.build_result.ast.const_values,
            &resources,
            &generated_paths,
        )
        .expect("nested templates keep their original declaring closure at detach");
    drop(resources);
    drop(outer);
    drop(preparation);

    let inner = materialise_closure_request(
        &nested,
        &nested,
        &inner_identity,
        &mut strings,
        &mut generated_paths,
    );
    assert!(inner.build_result.deferred_generic_requests.is_empty());
    let signature = inner
        .build_result
        .ast
        .nodes
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::Function(path, signature, _) if *path == inner.instance_path => {
                Some(signature)
            }
            _ => None,
        })
        .expect("the nested concrete helper emits its signature");
    assert!(matches!(
        inner.build_result.ast.const_values.payload(
            signature.parameters[1].default.expect("the nested helper keeps its omitted default"),
        ),
        Some(ConstValuePayload::String(ConstStringValue::Text(text)))
            if strings.resolve(*text) == "inner-only"
    ));
    let lowered = lower_module(
        inner.build_result.ast,
        &mut strings,
        &mut generated_paths,
        HirFunctionOriginLookup::default(),
        inner.build_result.module_resources,
        Default::default(),
        &nested.external_package_registry,
    )
    .expect("the inner return must lower its retained helper-only constant");
    assert!(
        lowered.hir_module.blocks.iter().any(|block| {
            let HirTerminator::Return(values) = &block.terminator else {
                return false;
            };
            lowered
                .hir_module
                .expressions
                .values(*values)
                .iter()
                .any(
                    |value| match &lowered.hir_module.expressions.expression(*value).kind {
                        HirExpressionKind::StringLiteral(text) => text == "inner-only",
                        HirExpressionKind::StructuralString { pieces } => {
                            let mut text = String::new();
                            for piece in lowered.hir_module.expressions.string_pieces(*pieces) {
                                let ConstStringPiece::Text(id) = piece else {
                                    return false;
                                };
                                text.push_str(strings.resolve(*id));
                            }
                            text == "inner-only"
                        }
                        _ => false,
                    },
                )
        }),
        "inner must return the exact helper-only constant after its original capture is released"
    );
}

/// Unused folded text must not survive detach merely because its source owner is retained.
#[test]
fn detached_generic_retains_only_installed_string_constants_after_store_release() {
    let mut source = String::new();
    for index in 0..64 {
        let text = format!("{index:04}{}", "x".repeat(4092));
        source.push_str(&format!(
            "fixture_constant_{index:04} #String = \"{text}\"\n"
        ));
    }
    // The required constant's value is inlined from its sibling, not a retained path edge.
    source.push_str(concat!(
        "required #String = fixture_constant_0000\n",
        "T = {}\nprobe {value T  -> String:\n    return required\n}\n",
    ));
    let (build_result, paths, mut strings) =
        parse_single_file_ast_build_result(&source).expect("string constants should build");
    let preparation = prepare_closure_fixture(build_result, &paths);
    drop(source);
    let identity = closure_request(&preparation, "probe");
    let closure = &preparation.stable_context.semantic_closure;
    assert_eq!(closure.constants.len(), 1);
    let retained = &closure.constants[0];
    assert_eq!(
        paths
            .component(retained.local_path)
            .map(|id| strings.resolve(id)),
        Some("required"),
    );
    let PublicFoldedValue::String(OwnedFoldedString::Text(text)) = &retained.value else {
        panic!("the required constant should retain its completed text");
    };
    let expected = format!("0000{}", "x".repeat(4092));
    assert_eq!(text, &expected);
    assert_eq!(
        preparation.stable_context.artefacts[0]
            .local_declarations
            .as_ref(),
        &[retained.local_path],
    );

    // prepare_closure_fixture consumed and dropped the original AST and constant store.
    let mut generated_paths = paths.fork_source().fork_for_module();
    let materialised = materialise_closure_request(
        &preparation,
        &preparation,
        &identity,
        &mut strings,
        &mut generated_paths,
    );
    let lowered = lower_module(
        materialised.build_result.ast,
        &mut strings,
        &mut generated_paths,
        HirFunctionOriginLookup::default(),
        materialised.build_result.module_resources,
        Default::default(),
        &preparation.external_package_registry,
    )
    .expect("the concrete body should lower after declaring store release");
    assert!(
        lowered.hir_module.blocks.iter().any(|block| {
            let HirTerminator::Return(values) = &block.terminator else {
                return false;
            };
            lowered
                .hir_module
                .expressions
                .values(*values)
                .iter()
                .any(
                    |value| match &lowered.hir_module.expressions.expression(*value).kind {
                        HirExpressionKind::StringLiteral(text) => text == &expected,
                        HirExpressionKind::StructuralString { pieces } => {
                            let mut text = String::new();
                            for piece in lowered.hir_module.expressions.string_pieces(*pieces) {
                                let ConstStringPiece::Text(id) = piece else {
                                    return false;
                                };
                                text.push_str(strings.resolve(*id));
                            }
                            text == expected
                        }
                        _ => false,
                    },
                )
        }),
        "the released-store instance must return the required text"
    );
}

#[test]
fn no_generic_preparation_retains_no_local_folded_payload() {
    let text = "x".repeat(4096);
    let source = format!(
        "unused #String = \"{text}\"\n\
         TextAlias as String\n\
         echo {{value String = unused  -> String:\n    return value\n}}\n",
    );
    let (build_result, paths, _) =
        parse_single_file_ast_build_result(&source).expect("non-generic source should build");
    let preparation = prepare_closure_fixture(build_result, &paths);
    assert!(preparation.stable_context.artefacts.is_empty());
    assert!(
        preparation
            .stable_context
            .semantic_closure
            .constants
            .is_empty()
    );
    assert!(
        preparation
            .stable_context
            .semantic_closure
            .aliases
            .is_empty()
    );
    assert!(
        !preparation.callable_contracts.is_empty(),
        "skipping the dropped closure must preserve concrete requester contracts",
    );
}

#[test]
fn nested_template_retains_helper_only_constant_after_declaring_capture_release() {
    let (build_result, paths, strings) = parse_single_file_ast_build_result(concat!(
        "hidden #String = \"inner-only\"\n",
        "T = {}\ninner {value T, suffix String = [[:[hidden][from]]:]  -> String:\n    return hidden\n}\n",
        "outer {value T  -> String:\n    return inner(value)\n}\n",
    ))
    .expect("nested generic source should build");
    assert_nested_closure_materialises(build_result, paths, strings, false);
}

#[test]
fn frozen_qualified_scalar_call_rebases_to_the_active_registry() {
    let mut donor_registry = ExternalPackageRegistry::new().with_test_packages_for_integration();
    register_core_random_package(&mut donor_registry);
    let mut recipient_registry = ExternalPackageRegistry::new();
    register_core_random_package(&mut recipient_registry);
    let recipient_registry = recipient_registry.with_test_packages_for_integration();
    let second_id = |registry: &ExternalPackageRegistry| {
        let Some(ExternalSymbolId::Function(id)) =
            registry.resolve_package_symbol("@core/scalars", "second")
        else {
            panic!("each registry must expose the scalar binding");
        };
        id
    };
    let donor_id = second_id(&donor_registry);
    let recipient_id = second_id(&recipient_registry);
    assert_ne!(
        donor_id, recipient_id,
        "test with different declaration IDs"
    );
    let donor_symbol = donor_registry
        .canonical_symbol_identity(ExternalSymbolId::Function(donor_id))
        .expect("second has a canonical identity");
    let arguments = [NumericScalar::Fixed(FixedScalar::I64)];
    let donor_instance = donor_registry
        .scalar_instance_id(donor_id, &arguments)
        .expect("the donor maps I64");
    let recipient_instance = recipient_registry
        .scalar_instance_id(recipient_id, &arguments)
        .expect("the recipient maps I64");
    assert_ne!(
        donor_instance, recipient_instance,
        "test with different concrete instance IDs",
    );

    let (build, mut paths, mut strings) = parse_closure_files_with_registry(
        &[(
            "@entry.moth",
            r#"Reading = INTEGER

forward {
    a Reading, b Reading -> Reading
:
    return @core/scalars second(a, b)
}
"#,
        )],
        donor_registry,
    );
    let donor = prepare_closure_fixture(build, &paths);
    let declaring_context = &donor.stable_context;
    let [forward] = declaring_context.artefacts.as_ref() else {
        panic!("the declaring context must retain only forward");
    };
    let [(_, qualified)] = forward.body.qualified_references.as_ref() else {
        panic!("forward must retain its qualified occurrence");
    };
    assert!(matches!(
        &qualified.target,
        ResolvedQualifiedTarget::External { symbol_id } if symbol_id == &donor_symbol
    ));
    let identity = GeneratedFunctionIdentity::new(
        forward.declaration_identity.clone(),
        Box::new([CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I64),
        )]),
        Box::new([]),
    );
    let mut requester = donor.clone();
    requester.external_package_registry = Arc::new(recipient_registry);
    let providers = empty_provider_materialisations();
    let generated = declaring_context
        .materialise_ast_at(
            0,
            ModuleMaterialisationInput {
                identity: &identity,
                requester_context: &requester,
                requester_call_span: None,
                external_package_registry: &requester.external_package_registry,
                string_table: &mut strings,
                path_fork: &mut paths,
                style_directives: &requester.style_directives,
                provider_materialisations: &providers,
                template_const_loop_iteration_limit: requester.template_const_loop_iteration_limit,
                #[cfg(feature = "timers")]
                timing_context: None,
            },
        )
        .expect("the retained qualified call must open in the independent registry");
    let lowered = lower_module(
        generated.build_result.ast,
        &mut strings,
        &mut paths,
        HirFunctionOriginLookup::default(),
        generated.build_result.module_resources,
        Default::default(),
        &requester.external_package_registry,
    )
    .expect("the generated body must lower against the recipient registry");
    assert!(
        lowered
            .hir_module
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .any(|statement| matches!(
                statement.kind,
                HirStatementKind::Call { target: CallTarget::External(id), .. }
                    if id == recipient_instance
            )),
        "the generated wrapper must call the recipient's concrete binding instance",
    );
}

/// Build real per-file binding rows rather than relabelling a single-file token fixture.
pub(super) fn parse_closure_files(
    files: &[(&str, &str)],
) -> (AstBuildResult, PathInternerFork, StringTable) {
    parse_closure_files_with_registry(files, ExternalPackageRegistry::new())
}

fn parse_closure_files_with_registry(
    files: &[(&str, &str)],
    registry: ExternalPackageRegistry,
) -> (AstBuildResult, PathInternerFork, StringTable) {
    let directory = tempfile::tempdir().expect("the fixture directory should create");
    let mut canonical_files = Vec::new();
    for (name, source) in files {
        let path = directory.path().join(name);
        std::fs::write(&path, source).expect("the fixture source should write");
        canonical_files.push(std::fs::canonicalize(path).expect("the source should canonicalise"));
    }
    let root = std::fs::canonicalize(directory.path()).expect("the root should canonicalise");
    let resolver = ProjectPathResolver::new_with_module_roots(
        root.clone(),
        root,
        PreparedSourcePackageRoots::default(),
        ModuleRootTable::empty(),
    );
    let entry = &canonical_files[0];
    let mut strings = StringTable::new();
    let sources = Arc::new(
        SourceDatabase::build(&canonical_files, entry, Some(&resolver), &mut strings)
            .expect("the real source snapshots should register"),
    );
    let styles = StyleDirectiveRegistry::built_ins();
    let registry = Arc::new(registry);
    let mut frontend = CompilerFrontend::new(
        Default::default(),
        strings,
        sources.fork_path_interner(),
        &styles,
        &registry,
        Some(&resolver),
        &sources,
    );
    let options = HeaderParseOptions {
        selected_file: sources
            .get_by_canonical_path(entry)
            .map(|source| (source.id, FileRole::ActiveEntryRoot)),
        ..Default::default()
    };
    let mut outputs = Vec::new();
    let mut const_offset = 0;
    let mut runtime_offset = 0;
    for ((_, source), path) in files.iter().zip(&canonical_files) {
        let mut spans = ExtendedSpanBuilder::new();
        let (owner, syntax) = tokenize_source_for_test(
            &mut frontend,
            source,
            path,
            TokenizerEntryMode::SourceFile,
            &mut spans,
        )
        .expect("the real source should tokenize");
        let logical_path = sources
            .get_by_canonical_path(path)
            .expect("registered source")
            .logical_path;
        let output = prepare_file_from_tokens(
            owner,
            logical_path,
            syntax,
            &options,
            &mut frontend.string_table,
            const_offset,
            runtime_offset,
            &mut spans,
            &mut frontend.path_fork,
        )
        .expect("the source declarations should prepare");
        const_offset += output.const_template_count;
        runtime_offset += output.runtime_fragment_count;
        outputs.push(output);
    }
    let syntax = prepare_header_syntax(
        &mut outputs,
        &mut frontend.string_table,
        &mut |source, diagnostic| {
            crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(
                diagnostic, source,
            )
        },
        &mut frontend.path_fork,
    )
    .expect("the module declarations should prepare");
    let bound = bind_module_headers(
        syntax,
        &registry,
        ExternalImportSourceResolutions::default(),
        &Default::default(),
        Some(&resolver),
        &sources,
        &mut frontend.string_table,
        &mut frontend.path_fork,
    )
    .expect("the distinct file dependency bindings should resolve");
    let sorted = frontend
        .sort_headers(bound, &ResolvedFileReferenceTable::default())
        .expect("the module declarations should sort");
    let build_result = frontend
        .headers_to_ast(
            AstBuildRequest {
                sorted,
                module_anchor_path: entry,
                synthesizes_entry_start: true,
                capacity_estimate: Default::default(),
                resolved_file_references: ResolvedFileReferenceTable::default(),
                module_origin: None,
                source_module_origins: None,
                public_source_trait_origins: Arc::default(),
                build_config_values: Arc::new(Default::default()),
                builder_root_slots: None,
                provider_materialisations: None,
            },
            #[cfg(feature = "timers")]
            None,
        )
        .expect("the distinct-source generic module should build");
    (build_result, frontend.path_fork, frontend.string_table)
}

#[test]
fn nested_template_retains_distinct_source_dependency_visibility() {
    let (build_result, paths, strings) = parse_closure_files(&[
        ("@entry.moth", "@outer outer\n"),
        (
            "outer.moth",
            "@inner inner\nT = {}\nouter {value T  -> String:\n    return inner(value)\n}\n",
        ),
        (
            "inner.moth",
            "@secret hidden\nT = {}\ninner {value T, suffix String = [[:[hidden][from]]:]  -> String:\n    return hidden\n}\n",
        ),
        ("secret.moth", "hidden #String = \"inner-only\"\n"),
    ]);
    assert_nested_closure_materialises(build_result, paths, strings, true);
}

fn lower_closure_request(
    materialised: super::MaterialisedGenericAst,
    preparation: &ModuleMaterialisationPreparation,
    strings: &mut StringTable,
    paths: &mut PathInternerFork,
) {
    let lowered = lower_module(
        materialised.build_result.ast,
        strings,
        paths,
        HirFunctionOriginLookup::default(),
        materialised.build_result.module_resources,
        Default::default(),
        &preparation.external_package_registry,
    )
    .expect("callable-only nominal shells must survive generated HIR lowering");
    assert!(!lowered.hir_module.functions.is_empty());
}

#[test]
fn callable_only_choice_signature_retains_private_hir_shell() {
    let (build_result, path_fork, mut strings) = parse_single_file_ast_build_result(concat!(
        "Signal = (label String = \"ready\" :\n    Ready = (detail = (count I32 = 4)),\n    Waiting,\n)\n",
        "make {  -> Signal:\n    return Signal::Ready()\n}\n",
        "T = {}\ndraw {value T  -> Bool:\n    return make() is make()\n}\n",
    ))
    .expect("private callable choice source should build");
    let preparation = prepare_closure_fixture(build_result, &path_fork);
    let identity = closure_request(&preparation, "draw");
    let (declaring_context, template_index) = preparation
        .declaring_context_for_identity(identity.declaration())
        .expect("draw");
    let artefact = &declaring_context.artefacts[template_index];
    assert!(
        artefact
            .visibility
            .source_names
            .iter()
            .chain(artefact.visibility.type_alias_names.iter())
            .all(|binding| binding.visible_name != "Signal"),
        "a callable-only Signal shell must not add a source-visible nominal name",
    );
    assert!(
        artefact
            .visibility
            .source_names
            .iter()
            .any(|binding| binding.visible_name == "make"),
        "the generic body must retain its selected helper name",
    );
    let mut paths = path_fork.fork_source().fork_for_module();
    let materialised = materialise_closure_request(
        &preparation,
        &preparation,
        &identity,
        &mut strings,
        &mut paths,
    );
    assert!(
        !materialised.build_result.ast.choice_definitions.is_empty(),
        "the helper's choice result needs a HIR-facing nominal shell"
    );
    lower_closure_request(materialised, &preparation, &mut strings, &mut paths);
}

#[test]
fn repeated_bounded_forwarding_preserves_bodyless_receiver_parameter_owner() {
    let (mut build_result, mut path_fork, mut strings) = parse_closure_files(&[
        (
            "@entry.moth",
            concat!(
                "@label DISPLAY_TEXT, Label\n@box Box\n",
                "LabelBox as Box of Label\n",
                "SHORT_DISPLAY = {\n    display {This -> String},\n}\n",
                "InnerValue = SHORT_DISPLAY\ninner {value InnerValue  -> String:\n",
                "    return value.display()\n}\n",
                "MiddleValue = DISPLAY_TEXT\nmiddle {value MiddleValue  -> String:\n",
                "    return inner(value)\n}\n",
                "OuterValue = DISPLAY_TEXT\nouter {value OuterValue  -> String:\n",
                "    return middle(value)\n}\n",
                "boxed LabelBox = Box(Label(\"ok\"))\nresult = outer(boxed)\n",
            ),
        ),
        (
            "label.moth",
            concat!(
                "DISPLAY_TEXT = {\n    display {This -> String},\n    quality I32,\n}\n",
                "Label = (text String, quality I32 = 0)\n",
                "display {this Label  -> String:\n    return this.text\n}\n",
            ),
        ),
        (
            "box.moth",
            concat!(
                "@label DISPLAY_TEXT\n",
                "T = DISPLAY_TEXT\nBox of T = (value T, quality I32 = 0)\n",
                "display {this Box of T  -> String:\n",
                "    return this.value.display()\n}\n",
            ),
        ),
    ]);
    let mut builder = build_result
        .materialisation_context
        .take()
        .expect("declaring capture");
    let origin = generated_identity("fixture")
        .declaration()
        .module_origin()
        .clone();
    let box_path = *builder
        .context()
        .nominal_type_ids_by_path
        .keys()
        .find(|path| {
            path_fork
                .component(**path)
                .is_some_and(|id| strings.resolve(id) == "Box")
        })
        .expect("Box has its declaring nominal path");
    let method_path = *builder
        .context()
        .generic_function_templates_by_path
        .iter()
        .find_map(|(path, template)| {
            (template.generic_parameter_owner.is_some()
                || template
                    .signature
                    .parameters
                    .first()
                    .is_some_and(|parameter| {
                        path_fork
                            .component(parameter.id)
                            .is_some_and(|id| strings.resolve(id) == "this")
                    }))
            .then_some(path)
        })
        .expect("Box retains its aligned generic display method");
    let box_origin =
        OriginTypeId::new(origin.clone(), "Box".to_owned(), OriginTypeCategory::Custom);
    let method_origin =
        OriginFunctionId::new_receiver(origin.clone(), "display".to_owned(), box_origin.clone());
    builder
        .install_concrete_executable_contracts(
            &build_result.ast.const_values,
            &origin,
            &FxHashMap::from_iter([(method_path, method_origin.clone())]),
            &FxHashMap::from_iter([(box_path, box_origin.clone())]),
            &ModuleResourceTable::new(),
            &path_fork,
        )
        .expect("public receiver ownership should install on the nominal's shared parameters");
    let alias_type = builder
        .context()
        .resolved_type_aliases_by_path
        .iter()
        .find_map(|(path, alias)| {
            path_fork
                .component(*path)
                .is_some_and(|id| strings.resolve(id) == "LabelBox")
                .then_some(alias.target_type_id)
        })
        .expect("the instantiated Box of Label alias should resolve");
    let target_identity = builder
        .context()
        .stable_type_identity(alias_type)
        .expect("Box of Label should have one canonical concrete identity");
    let trait_definition = builder
        .context()
        .trait_environment
        .definitions()
        .find(|definition| {
            path_fork
                .component(definition.canonical_path)
                .is_some_and(|id| strings.resolve(id) == "DISPLAY_TEXT")
        })
        .expect("the source trait is resolved");
    let trait_id = builder
        .context()
        .trait_environment
        .id_for_path(&trait_definition.canonical_path)
        .expect("the trait path has its dense identity");
    let selected_evidence = evidence_for_type(
        alias_type,
        trait_id,
        &builder.context().type_environment,
        &builder.context().trait_environment,
        &builder.context().trait_evidence_environment,
    )
    .expect("the concrete Box of Label selects its real conformance evidence");
    let outer = builder
        .context()
        .generic_function_templates_by_path
        .values()
        .find(|template| {
            template
                .declaration_identity
                .as_ref()
                .is_some_and(|identity| identity.defining_name() == "outer")
        })
        .expect("the declaring capture retains outer");
    let active_span = build_result
        .deferred_generic_requests
        .first()
        .and_then(|request| request.call_span)
        .expect("the real outer call retains its authored source span");
    let validation_span = outer
        .declaration_span
        .expect("outer retains its distinct declaration source span");
    assert_ne!(active_span, validation_span);
    let mut outer_request = GenericFunctionInstantiationRequest::generated(
        outer
            .declaration_identity
            .as_ref()
            .expect("outer's stable declaration"),
        outer.function_path,
        Box::new([alias_type]),
        &mut path_fork,
        &mut strings,
        Some(active_span),
    )
    .expect("the concrete outer request should issue");
    outer_request.evidence = Box::new([selected_evidence]);
    let mut validation_request = outer_request.clone();
    validation_request.call_span = Some(validation_span);
    let mut issued = install_generated_request_contracts(
        [&outer_request, &validation_request],
        builder.context(),
        builder.context().generic_function_templates(),
        &builder.context().external_package_registry,
        &path_fork,
        &mut build_result.ast,
        &mut Default::default(),
    )
    .expect("the real request owner should canonicalise the selected evidence");
    assert_eq!(
        issued.len(),
        1,
        "identical active and validation requests share one contract"
    );
    assert_eq!(issued[0].call_span, Some(active_span));
    let mut identity = issued.remove(0).identity;
    assert_eq!(
        identity.type_arguments(),
        std::slice::from_ref(&target_identity),
    );
    let [selected] = identity.evidence() else {
        panic!("outer must retain its one selected bound");
    };
    assert_eq!(
        selected.target_type_identity(),
        &target_identity,
        "the issued evidence must select the applied Box of Label, not bare Box",
    );

    let strong_trait = selected.trait_identity().clone();
    let weak_trait = builder
        .context()
        .trait_environment
        .definitions()
        .find(|definition| strings.resolve(definition.name) == "SHORT_DISPLAY")
        .and_then(|definition| {
            builder
                .context()
                .trait_environment
                .canonical_identity_for_id(definition.id)
        })
        .expect("the inner function has its own private trait identity")
        .clone();
    // Both concrete arguments satisfy the real bound, but their canonical identities and
    // selected evidence differ. A colliding local path must not select the first one's body.
    let label_type = *builder
        .context()
        .nominal_type_ids_by_path
        .iter()
        .find_map(|(path, type_id)| {
            path_fork
                .component(*path)
                .is_some_and(|id| strings.resolve(id) == "Label")
                .then_some(type_id)
        })
        .expect("the real Label nominal owns a requester-local type");
    let label_identity = builder
        .context()
        .stable_type_identity(label_type)
        .expect("Label has its own canonical nominal identity");
    let label_evidence = evidence_for_type(
        label_type,
        trait_id,
        &builder.context().type_environment,
        &builder.context().trait_environment,
        &builder.context().trait_evidence_environment,
    )
    .expect("Label independently satisfies the same DISPLAY_TEXT bound");
    let mut colliding_request = outer_request.clone();
    colliding_request.key.type_arguments = Box::new([label_type]);
    colliding_request.evidence = Box::new([label_evidence]);
    let collision = install_generated_request_contracts(
        [&colliding_request],
        builder.context(),
        builder.context().generic_function_templates(),
        &builder.context().external_package_registry,
        &path_fork,
        &mut build_result.ast,
        &mut Default::default(),
    );
    let Err(GeneratedRequestProjectionFailure::Infrastructure(collision)) = collision else {
        panic!("different canonical instances cannot share one local target path");
    };
    assert_eq!(collision.kind, InfrastructureFailureKind::Internal);
    assert_eq!(
        &*collision.message,
        "Generated request path collides with another imported or generated callable",
    );
    let contract = &build_result.ast.imported_functions_by_local_path[&outer_request.instance_path];
    assert!(matches!(
        &contract.target,
        SourceFunctionTarget::Generated {
            identity: installed,
            local_path,
        } if installed == &identity && *local_path == outer_request.instance_path
    ));
    // An imported generic evidence method supplies its contract, never its executable body.
    builder
        .generic_function_templates_mut()
        .get_mut(&method_path)
        .expect("Box display is retained")
        .body_tokens = None;
    let mut preparation = builder
        .finish_preparation(
            &build_result.ast.const_values,
            &ModuleResourceTable::new(),
            &path_fork,
        )
        .expect("the bodyless receiver contract should detach");
    let original = preparation
        .generic_callable_for_path(&method_path)
        .expect("bodyless contract");
    let receiver_owner = original
        .generic_parameter_owner
        .clone()
        .expect("public receiver parameter owner");
    assert_eq!(
        receiver_owner.nominal_type_origin(),
        Some(&box_origin),
        "the original bodyless contract must use Box's own parameter-list owner",
    );
    let parameter_identity = original.generic_parameters[0]
        .exported_identity
        .clone()
        .expect("the fixture must exercise a public nominal parameter identity");
    let mut paths = path_fork.fork_source().fork_for_module();
    let provider_materialisations = empty_provider_materialisations();
    for name in ["outer", "middle", "inner"] {
        assert_eq!(
            identity.declaration().defining_name(),
            name,
            "nested requests must come from the actual forwarding body"
        );
        let mut materialised = preparation
            .materialise_ast(
                &identity,
                &preparation,
                None,
                &mut strings,
                &mut paths,
                &provider_materialisations,
                #[cfg(feature = "timers")]
                None,
            )
            .unwrap_or_else(|messages| {
                panic!("{name} bounded forwarding materialisation failed: {messages:?}");
            });
        assert_eq!(
            materialised.build_result.deferred_generic_requests.len(),
            1,
            "each forwarding body must retain exactly its next generic call"
        );
        let resources = materialised
            .build_result
            .module_resources
            .as_ref()
            .expect("sidecar resources")
            .borrow();
        let next_builder = materialised
            .build_result
            .materialisation_context
            .take()
            .expect("the next request has a generated capture");
        let mut issued = install_generated_request_contracts(
            &materialised.build_result.deferred_generic_requests,
            next_builder.context(),
            next_builder.context().generic_function_templates(),
            &next_builder.context().external_package_registry,
            &paths,
            &mut materialised.build_result.ast,
            &mut Default::default(),
        )
        .expect("nested canonical requests must use their actual selected evidence");
        let capture = next_builder.context();
        let receiver = capture.resolved_function_signatures_by_path[&method_path]
            .receiver
            .as_ref()
            .expect("the installed signature retains its receiver key");
        let method_name = paths.component(method_path).expect("the method has a name");
        assert!(
            capture
                .receiver_methods
                .value_carried(receiver, method_name)
                .is_none(),
            "a bodyless requester contract must not add a value-carried method",
        );
        let next = next_builder
            .finish_preparation(
                &materialised.build_result.ast.const_values,
                &resources,
                &paths,
            )
            .expect(
                "repeated bodyless receiver reconstruction must reuse the nominal parameter owner",
            );
        drop(resources);
        let demand = &identity.evidence()[0];
        let target = next
            .evidence_target(demand.target_type_identity())
            .expect("the target application must resolve in its issuer");
        let bound = next
            .trait_environment
            .id_for_canonical_identity(demand.trait_identity())
            .expect("the trait must resolve in its issuer");
        let reinstalled = next
            .trait_evidence_environment
            .lookup(target, bound)
            .and_then(|evidence_id| next.trait_evidence_environment.get(evidence_id))
            .expect("the consumer must reinstall the selected row");
        assert_eq!(
            next.stable_type_identity(reinstalled.target_type_id)
                .expect("the installed receiver has a canonical identity"),
            target_identity,
            "the consumer must rebase the exact application",
        );
        assert_eq!(
            reinstalled.requirements[0].member.source_path(),
            Some(method_path),
            "the consumer must reuse the selected Box method",
        );
        let contract = next
            .generic_callable_for_path(&method_path)
            .expect("bodyless receiver survives");
        assert!(
            contract.receiver.is_some(),
            "bodyless evidence methods must remain receiver methods"
        );
        assert_eq!(
            contract.generic_parameter_owner.as_ref(),
            Some(&receiver_owner),
            "the public receiver must retain its exact parameter-list owner",
        );
        assert_eq!(
            contract
                .generic_parameter_owner
                .as_ref()
                .and_then(|owner| owner.nominal_type_origin()),
            Some(&box_origin),
            "the receiver parameter owner must retain the same canonical nominal identity",
        );
        assert_eq!(
            contract.generic_parameters[0].exported_identity.as_ref(),
            Some(&parameter_identity)
        );
        let next_identity = &issued[0].identity;
        if name == "inner" {
            assert_eq!(
                next_identity.declaration(),
                &GeneratedDeclarationIdentity::Public(method_origin.clone()),
                "the final bounded dispatch must target the original public Box method",
            );
            assert_eq!(
                next_identity.type_arguments(),
                std::slice::from_ref(&label_identity),
                "the receiver method must infer the original Box argument",
            );
            let [selected] = next_identity.evidence() else {
                panic!("the Box method must retain its own selected bound");
            };
            assert_eq!(selected.target_type_identity(), &label_identity);
            assert_eq!(selected.trait_identity(), &strong_trait);
        } else if name == "middle" {
            let [selected] = next_identity.evidence() else {
                panic!("the weaker call must retain its selected member");
            };
            assert_eq!(selected.target_type_identity(), &target_identity);
            assert_eq!(selected.trait_identity(), &weak_trait);
        } else {
            assert_eq!(
                next_identity.evidence(),
                identity.evidence(),
                "forwarding must not change the selected applied target or trait",
            );
        }
        preparation = next;
        identity = issued.remove(0).identity;
    }
}

#[test]
fn materialised_generic_body_does_not_republish_local_docs() {
    let (build_result, path_fork, mut strings) = parse_single_file_ast_build_result(concat!(
        "T = {}\ndraw {value T  -> String:\n",
        "    --[:Authored local docs.]\n",
        "    text #String = \"x\"\n",
        "    return text\n",
        "}\n",
    ))
    .expect("the generic declaration should build");
    let mut paths = path_fork;
    let preparation = prepare_closure_fixture(build_result, &paths);
    let identity = closure_request(&preparation, "draw");
    let materialised = materialise_closure_request(
        &preparation,
        &preparation,
        &identity,
        &mut strings,
        &mut paths,
    );
    assert!(
        materialised.build_result.ast.doc_fragments.is_empty(),
        "generated bodies must validate documentation without republishing it"
    );
}
