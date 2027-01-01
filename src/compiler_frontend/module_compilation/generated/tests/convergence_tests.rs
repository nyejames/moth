use super::*;
use crate::compiler_frontend::datatypes::CallableReturnShape;

use crate::build_system::create_project_modules::ProjectFrontendCompilation;
use crate::build_system::create_project_modules::compile_project_frontend;
use crate::builder_surface::BuilderSurface;
use crate::compiler_frontend::analysis::borrow_checker::{
    BorrowCheckReport, OptionalTransferStatus, check_borrows_with_projection_for_test,
    summarize_call_allocations_with_projection,
};
use crate::compiler_frontend::ast::generic_functions::registered_type_projection;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastTarget;
use crate::compiler_frontend::builtins::casts::traits::CoreCastTrait;
use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::diagnostic_bag::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::InvalidFallibleHandlingView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    InvalidTraitConformanceShape, InvalidTraitConformanceView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::{
    InvalidMutableAccessView, ReadOnlyAccess, SharedMutableConflictView, TypeMismatchView,
    type_mismatch,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::render::terse::format_terse_diagnostic_view;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, DiagnosticSeverity, InvalidMutableAccessReason, TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::execution_constraints::ExecutionConstraint;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalFunctionId};
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::failure_facts::HirFunctionFailureFacts;
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirNodeId, RegionId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::reachability::{
    HirModuleLinkFacts, ReachableNumericDelivery, collect_module_function_link_facts,
};
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind};
use crate::compiler_frontend::hir::terminators::{
    HirFallibleOperation, HirTerminator, RuntimeFailureKind,
};
use crate::compiler_frontend::module_compilation::generated::test_fixtures::{
    PublishedBoundary, assert_compiler_bug, test_sidecar,
};
use crate::compiler_frontend::module_compilation::generated::transaction::{
    GeneratedFunctionTransaction, GeneratedRequestEntry, GeneratedRequestFacts,
};
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, EntryPort, ExportPort, FamilyPort, FamilyPost, ObjectRef, Occurrence,
    PathAccess, PortId, Post, SupportId, TypedCallAllocationFacts, ValueRef, ValueSource,
    guard::{IdentityKind, Predicate},
    lane::{Component, Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    CallField, CallResultPath, FunctionReturnAliasSummary, PublicCallMutationEffect,
    PublicCallParameterAccess, PublicCallParameterSummary, PublicCallSummary,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModulePrivateExecutableCategory,
    ModulePrivateExecutableIdentity, ModuleRootRole, OriginFunctionId, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
use crate::projects::html_project::external_js::js_import_provider::JsExternalImportProvider;
use crate::projects::settings::Config;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs;

fn module_origin() -> StableModuleOriginIdentity {
    StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("convergence-tests"),
        "main".to_owned(),
        ModuleRootRole::Normal,
    )
}

pub(super) fn generated_identity(name: &str) -> GeneratedFunctionIdentity {
    GeneratedFunctionIdentity::new(
        GeneratedDeclarationIdentity::ModulePrivate(ModulePrivateExecutableIdentity::new(
            module_origin(),
            "@entry.moth".to_owned(),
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

fn private_identity(name: &str) -> ModulePrivateExecutableIdentity {
    ModulePrivateExecutableIdentity::new(
        module_origin(),
        "@entry.moth".to_owned(),
        ModulePrivateExecutableCategory::FreeFunction,
        name.to_owned(),
        None,
    )
}

fn origin(name: &str) -> OriginFunctionId {
    OriginFunctionId::new_free(module_origin(), name.to_owned())
}

fn empty_summary(error_reachable: bool) -> PublicCallSummary {
    PublicCallSummary {
        parameters: Vec::new(),
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            success: Lane::Returning(Product::default()),
            error: if error_reachable {
                returning_post(builtin_error_post())
            } else {
                Lane::Bottom
            },
            support_count: 1,
            ..Default::default()
        })),
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
        may_suspend: false,
    }
}

pub(super) fn summary() -> PublicCallSummary {
    empty_summary(false)
}

fn summary_with_error_lane() -> PublicCallSummary {
    empty_summary(true)
}

fn entry_value(parameter: usize, path: &[CallField]) -> EntryPort {
    EntryPort::Value {
        parameter,
        path: path.into(),
    }
}

fn allocation_value(object: ObjectRef) -> ValueRef {
    ValueRef {
        source: ValueSource::Allocation(object),
        access: PathAccess {
            restriction: None,
            derived_from: None,
        },
        dependencies: Vec::new(),
    }
}

fn builtin_error_post() -> Post {
    let error = ObjectRef::Exact(ExportPort::Result(CallResultPath {
        slot: 0,
        path: Vec::new(),
    }));
    Post {
        results: vec![(0, allocation_value(error.clone()))],
        retained: vec![(
            error,
            Some(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error)),
        )],
        ..Default::default()
    }
}

fn returning_post(post: Post) -> Lane {
    Lane::Returning(
        Product::new(vec![Component {
            support: SupportId(0),
            alternatives: vec![post],
        }])
        .unwrap(),
    )
}

fn lane_has_post(lane: &Lane, predicate: impl FnMut(&Post) -> bool) -> bool {
    lane_has_post_for(lane, |_| None, predicate)
}

fn lane_has_post_for(
    lane: &Lane,
    mut observe: impl FnMut(Predicate) -> Option<bool>,
    mut predicate: impl FnMut(&Post) -> bool,
) -> bool {
    lane.visit_compatible(
        crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::empty(),
        |test| Ok(observe(test)),
        |_, product| {
            if product
                .components()
                .iter()
                .flat_map(|component| &component.alternatives)
                .any(&mut predicate)
            {
                return Err(());
            }
            Ok(())
        },
    )
    .is_err()
}

fn entry_is(facts: &TypedCallAllocationFacts, object: &ObjectRef, port: &EntryPort) -> bool {
    matches!(object, ObjectRef::Entry(id) if facts.ports.get(id.0 as usize) == Some(port))
}

fn is_fresh(source: &ValueSource) -> bool {
    matches!(source, ValueSource::Allocation(object) if !matches!(object, ObjectRef::Entry(_)))
}

fn has_element_store(
    facts: &TypedCallAllocationFacts,
    lane: &Lane,
    parameter: usize,
    source_matches: impl Fn(&ValueSource) -> bool,
) -> bool {
    let holder = entry_value(parameter, &[]);
    lane_has_post(lane, |post| {
        post.families.iter().any(|(port, edit)| {
            if port.selector != CallField::Elem || !entry_is(facts, &port.receiver, &holder) {
                return false;
            }
            let (FamilyPost::Extend(values) | FamilyPost::ReplaceAll(values)) = edit;
            values
                .iter()
                .any(|(value, _)| source_matches(&value.source))
        })
    })
}

pub(super) fn stores_parameter(
    facts: &TypedCallAllocationFacts,
    lane: &Lane,
    target: usize,
    source: usize,
) -> bool {
    let source = entry_value(source, &[]);
    has_element_store(
        facts,
        lane,
        target,
        |value| matches!(value, ValueSource::Allocation(object) if entry_is(facts, object, &source)),
    )
}

pub(super) fn link_facts_for_calls(targets: Vec<CallTarget>) -> HirModuleLinkFacts {
    collect_module_function_link_facts(&hir_for_calls(targets))
        .expect("test HIR should produce link facts")
}

fn hir_for_calls(targets: Vec<CallTarget>) -> HirModule {
    let mut module = HirModule::new();
    module.functions.push(HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: Vec::new(),
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [],
            None,
        )),
    });
    module
        .function_provenance
        .insert(FunctionId(0), Default::default());
    module.blocks.push(HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: Vec::new(),
        statements: targets
            .into_iter()
            .enumerate()
            .map(|(index, target)| HirStatement {
                id: HirNodeId(index as u32),
                kind: HirStatementKind::Call {
                    target,
                    args: crate::compiler_frontend::hir::expression_store::HirValueRange::empty(),
                    results: Vec::new(),
                },
                span: None,
            })
            .collect(),
        terminator: HirTerminator::RuntimeFailure {
            message: "test convergence model".to_owned(),
            cause: None,
            kind: RuntimeFailureKind::NoMatchFallback,
        },
    });
    module
}

fn base_hir(
    public_origins: &[OriginFunctionId],
    private_identities: &[ModulePrivateExecutableIdentity],
) -> HirModule {
    let mut hir = HirModule::new();
    let function_count = public_origins.len() + private_identities.len();
    for index in 0..function_count {
        hir.functions.push(HirFunction {
            id: FunctionId(index as u32),
            entry: BlockId(0),
            params: Vec::new(),
            return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        });
        hir.function_provenance
            .insert(FunctionId(index as u32), Default::default());
    }
    for (index, origin) in public_origins.iter().enumerate() {
        hir.function_ids_by_origin
            .insert(origin.clone(), FunctionId(index as u32));
    }
    for (offset, identity) in private_identities.iter().enumerate() {
        hir.function_ids_by_private_origin.insert(
            identity.clone(),
            FunctionId((public_origins.len() + offset) as u32),
        );
    }
    hir
}

fn report(
    summaries: impl IntoIterator<Item = (FunctionId, PublicCallSummary)>,
) -> BorrowCheckReport {
    let mut report = BorrowCheckReport::default();
    report.analysis.public_call_summaries.extend(summaries);
    report
}

#[test]
fn direct_callers_are_exact_across_local_and_stable_targets() {
    let local = CallTarget::Local(FunctionId(0));
    let private = CallTarget::ModulePrivate(private_identity("helper"));
    let public_origin = origin("active");
    let public = CallTarget::CrossModule(public_origin.clone());
    let provider = CallTarget::CrossModule(origin("provider"));
    let generated = CallTarget::Generated(Box::new(generated_identity("callee")));
    let mut hir = hir_for_calls(vec![
        generated.clone(),
        private.clone(),
        public.clone(),
        provider.clone(),
        local.clone(),
        CallTarget::External(ExternalFunctionId::Synthetic(1)),
    ]);
    let mut second = hir.functions[0].clone();
    second.id = FunctionId(1);
    second.entry = BlockId(1);
    hir.function_provenance
        .insert(second.id, Default::default());
    hir.functions.push(second);

    let mut generated_call_block = hir.blocks[0].clone();
    generated_call_block.statements.truncate(1);
    generated_call_block.id = BlockId(1);
    hir.blocks.push(generated_call_block.clone());
    generated_call_block.id = BlockId(2);
    hir.blocks.push(generated_call_block);
    hir.blocks[0].terminator = HirTerminator::Jump {
        target: BlockId(2),
        args: Vec::new(),
    };

    let links = collect_module_function_link_facts(&hir).unwrap();
    let expected_edges = [
        (FunctionId(0), local.clone()),
        (FunctionId(0), public.clone()),
        (FunctionId(0), provider),
        (FunctionId(0), private.clone()),
        (FunctionId(0), generated.clone()),
        (FunctionId(1), generated.clone()),
        (FunctionId(0), generated.clone()),
    ];
    assert_eq!(
        links.direct_call_edges().collect::<Vec<_>>(),
        expected_edges
    );
    assert_eq!(
        links.direct_call_targets().collect::<Vec<_>>(),
        expected_edges.map(|(_, target)| target),
    );

    let callers = direct_callers_by_target(&links, |origin| origin == &public_origin);
    let sidecar_links = link_facts_for_calls(vec![generated.clone(), private.clone()]);
    let sidecar_callers =
        direct_callers_by_target(&sidecar_links, |origin| origin == &public_origin);
    assert_eq!(sidecar_callers[&generated], [FunctionId(0)]);
    assert_eq!(sidecar_callers[&private], [FunctionId(0)]);
    assert_eq!(
        callers,
        [
            (local, vec![FunctionId(0)]),
            (private, vec![FunctionId(0)]),
            (public, vec![FunctionId(0)]),
            (generated, vec![FunctionId(0), FunctionId(1)]),
        ]
        .into_iter()
        .collect(),
    );
}

#[test]
fn convergence_model_sorts_nodes_and_classifies_validated_call_targets() {
    let alpha = generated_identity("alpha");
    let beta = generated_identity("beta");
    let unknown = generated_identity("unknown");
    let private = private_identity("private");
    let cross_module = OriginFunctionId::new_free(module_origin(), "cross".to_owned());

    let base_facts = link_facts_for_calls(vec![
        CallTarget::Generated(Box::new(alpha.clone())),
        CallTarget::Generated(Box::new(unknown)),
        CallTarget::ModulePrivate(private.clone()),
        CallTarget::Local(FunctionId(0)),
        CallTarget::CrossModule(cross_module),
        CallTarget::External(ExternalFunctionId::Synthetic(1)),
    ]);
    let alpha_facts = link_facts_for_calls(vec![CallTarget::Generated(Box::new(beta.clone()))]);
    let beta_facts = link_facts_for_calls(vec![
        CallTarget::Generated(Box::new(alpha.clone())),
        CallTarget::ModulePrivate(private),
    ]);

    let model = ConvergenceModel::from_link_facts(
        &base_facts,
        vec![(&beta, &beta_facts), (&alpha, &alpha_facts)],
    );

    assert_eq!(model.node_count(), 3);
    assert_eq!(
        model.node(ConvergenceNodeId(0)),
        Some(&ConvergenceNode::BaseModule)
    );
    assert_eq!(
        model.node(ConvergenceNodeId(1)),
        Some(&ConvergenceNode::Generated(Box::new(alpha.clone())))
    );
    assert_eq!(
        model.node(ConvergenceNodeId(2)),
        Some(&ConvergenceNode::Generated(Box::new(beta.clone())))
    );
    assert_eq!(
        model.callers(ConvergenceNodeId(1)),
        Some(&[ConvergenceNodeId(0), ConvergenceNodeId(2)][..])
    );
    assert_eq!(
        model.callers(ConvergenceNodeId(2)),
        Some(&[ConvergenceNodeId(1)][..])
    );
    assert_eq!(
        model.callers(ConvergenceNodeId(0)),
        Some(&[ConvergenceNodeId(2)][..])
    );
    assert_eq!(
        model.active_public_callees(ConvergenceNodeId(0)),
        Some(&[][..]),
        "a provider CrossModule target remains a fixed leaf"
    );
    assert_eq!(
        model.active_public_callees(ConvergenceNodeId(1)),
        Some(&[][..]),
        "an unknown CrossModule target remains a fixed leaf"
    );
    assert_eq!(
        model.dirty_nodes([ConvergenceNodeId(1)]),
        vec![
            ConvergenceNodeId(0),
            ConvergenceNodeId(1),
            ConvergenceNodeId(2)
        ]
    );
    assert_eq!(
        model.dirty_nodes([ConvergenceNodeId(0)]),
        vec![
            ConvergenceNodeId(0),
            ConvergenceNodeId(1),
            ConvergenceNodeId(2)
        ]
    );
}

#[test]
fn convergence_model_keeps_provider_private_calls_as_fixed_leaves() {
    let generated = generated_identity("generated");
    let base_private = private_identity("base_private");
    let provider_private = private_identity("provider_private");
    let generated_facts = link_facts_for_calls(vec![
        CallTarget::ModulePrivate(base_private.clone()),
        CallTarget::ModulePrivate(provider_private.clone()),
    ]);
    let base_facts = link_facts_for_calls(Vec::new());
    let mut base_private_identities = rustc_hash::FxHashSet::default();
    base_private_identities.insert(base_private.clone());

    let model = ConvergenceModel::from_link_facts_for_base_callees(
        &base_facts,
        vec![(&generated, &generated_facts)],
        &rustc_hash::FxHashSet::default(),
        &base_private_identities,
    );

    assert_eq!(
        model.callers(ConvergenceNodeId(0)),
        Some(&[ConvergenceNodeId(1)][..])
    );
    assert_eq!(
        model.module_private_callees(ConvergenceNodeId(1)),
        Some(&[base_private][..])
    );
}

#[test]
fn convergence_model_classifies_active_base_public_cross_module_calls() {
    let generated = generated_identity("generated");
    let active_public = OriginFunctionId::new_free(module_origin(), "public_helper".to_owned());
    let generated_facts =
        link_facts_for_calls(vec![CallTarget::CrossModule(active_public.clone())]);
    let base_facts = link_facts_for_calls(Vec::new());
    let mut base_public_origins = rustc_hash::FxHashSet::default();
    base_public_origins.insert(active_public.clone());

    let model = ConvergenceModel::from_link_facts_for_base_callees(
        &base_facts,
        vec![(&generated, &generated_facts)],
        &base_public_origins,
        &rustc_hash::FxHashSet::default(),
    );

    assert_eq!(
        model.callers(ConvergenceNodeId(0)),
        Some(&[ConvergenceNodeId(1)][..])
    );
    assert_eq!(
        model.active_public_callees(ConvergenceNodeId(1)),
        Some(&[active_public][..])
    );
}

#[test]
fn convergence_models_keep_equal_identities_local_to_each_boundary() {
    let identity = generated_identity("shared");
    let first_base = link_facts_for_calls(Vec::new());
    let second_base = link_facts_for_calls(Vec::new());
    let first_generated = link_facts_for_calls(Vec::new());
    let second_generated = link_facts_for_calls(Vec::new());

    let first = ConvergenceModel::from_link_facts(&first_base, vec![(&identity, &first_generated)]);
    let second =
        ConvergenceModel::from_link_facts(&second_base, vec![(&identity, &second_generated)]);

    assert_eq!(
        first.node_id(&ConvergenceNode::Generated(Box::new(identity.clone()))),
        Some(ConvergenceNodeId(1))
    );
    assert_eq!(
        second.node_id(&ConvergenceNode::Generated(Box::new(identity))),
        Some(ConvergenceNodeId(1))
    );
    assert_eq!(first.callers(ConvergenceNodeId(1)), Some(&[][..]));
    assert_eq!(second.callers(ConvergenceNodeId(1)), Some(&[][..]));
}

#[test]
fn convergence_model_rejects_duplicate_local_generated_identities() {
    let identity = generated_identity("duplicate");
    let base_facts = link_facts_for_calls(Vec::new());
    let first_generated = link_facts_for_calls(Vec::new());
    let second_generated = link_facts_for_calls(Vec::new());

    let expected_message = format!(
        "convergence model received duplicate generated identity {:?}",
        identity
    );
    assert_compiler_bug(
        CompilerStage::ProjectBuildAssembly,
        &expected_message,
        || {
            ConvergenceModel::from_link_facts(
                &base_facts,
                vec![
                    (&identity, &first_generated),
                    (&identity, &second_generated),
                ],
            )
        },
    );
}

#[test]
fn convergence_base_changes_enqueue_only_callers_with_changed_direct_inputs() {
    let public_a = origin("public_a");
    let public_b = origin("public_b");
    let private_a = private_identity("private_a");
    let private_b = private_identity("private_b");
    let generated_a = generated_identity("generated_a");
    let generated_b = generated_identity("generated_b");
    let base_hir = base_hir(
        &[public_a.clone(), public_b.clone()],
        &[private_a.clone(), private_b.clone()],
    );
    let previous = report([
        (FunctionId(0), summary()),
        (FunctionId(1), summary()),
        (FunctionId(2), summary()),
        (FunctionId(3), summary()),
    ]);
    let next = report([
        (FunctionId(0), summary_with_error_lane()),
        (FunctionId(1), summary()),
        (FunctionId(2), summary_with_error_lane()),
        (FunctionId(3), summary()),
    ]);
    let changes = base_summary_changes(
        &base_hir,
        &previous.analysis.public_call_summaries,
        &next.analysis.public_call_summaries,
    )
    .expect("a widening base summary should be accepted");
    assert_eq!(changes.public, vec![public_a.clone()]);
    assert_eq!(changes.module_private, vec![private_a.clone()]);

    let base_facts = link_facts_for_calls(Vec::new());
    let generated_a_facts = link_facts_for_calls(vec![
        CallTarget::CrossModule(public_a.clone()),
        CallTarget::ModulePrivate(private_a.clone()),
    ]);
    let generated_b_facts = link_facts_for_calls(vec![
        CallTarget::CrossModule(public_b.clone()),
        CallTarget::ModulePrivate(private_b.clone()),
    ]);
    let mut base_public_origins = rustc_hash::FxHashSet::default();
    base_public_origins.insert(public_a);
    base_public_origins.insert(public_b);
    let mut base_private_identities = rustc_hash::FxHashSet::default();
    base_private_identities.insert(private_a);
    base_private_identities.insert(private_b);
    let model = ConvergenceModel::from_link_facts_for_base_callees(
        &base_facts,
        vec![
            (&generated_b, &generated_b_facts),
            (&generated_a, &generated_a_facts),
        ],
        &base_public_origins,
        &base_private_identities,
    );

    let mut queue = VecDeque::new();
    let mut queued_nodes = vec![false; model.node_count()];
    enqueue_base_dependents(&model, &changes, &mut queue, &mut queued_nodes);
    let expected_node = model
        .node_id(&ConvergenceNode::Generated(Box::new(generated_a)))
        .expect("generated A should have a node");
    assert_eq!(
        queue.into_iter().collect::<Vec<_>>(),
        vec![expected_node],
        "only the sidecar calling the widened public/private summaries should be rechecked"
    );
}

#[test]
fn convergence_install_reports_changes_and_preserves_provider_summaries() {
    let active_public = origin("active_public");
    let provider_public = origin("provider_public");
    let active_private = private_identity("active_private");
    let provider_private = private_identity("provider_private");
    let generated = generated_identity("generated");
    let stale = summary();
    let widened = summary_with_error_lane();
    let mut hir = HirModule::new();
    hir.imported_call_summaries
        .insert(active_public.clone(), stale.clone());
    hir.imported_call_summaries
        .insert(provider_public.clone(), stale.clone());
    hir.module_private_call_summaries
        .insert(provider_private.clone(), stale.clone());

    // Inputs outside the current dependency set stay installed until final link pruning.
    let generated_stale = [(generated.clone(), stale.clone())];
    let generated_widened = [(generated.clone(), widened.clone())];
    let public_widened = [(active_public.clone(), widened.clone())];
    let private_stale = [(active_private.clone(), stale.clone())];
    let private_widened = [(active_private.clone(), widened.clone())];
    let cases: [(&str, &[_], &[_], &[_], bool); 9] = [
        ("public replacement", &[], &public_widened, &[], true),
        ("unchanged public", &[], &public_widened, &[], false),
        (
            "generated insertion",
            &generated_stale,
            &public_widened,
            &[],
            true,
        ),
        (
            "unchanged generated",
            &generated_stale,
            &public_widened,
            &[],
            false,
        ),
        (
            "generated replacement",
            &generated_widened,
            &public_widened,
            &[],
            true,
        ),
        (
            "latent generated retained",
            &[],
            &public_widened,
            &[],
            false,
        ),
        (
            "private insertion",
            &[],
            &public_widened,
            &private_stale,
            true,
        ),
        (
            "private replacement",
            &[],
            &public_widened,
            &private_widened,
            true,
        ),
        (
            "unchanged private",
            &[],
            &public_widened,
            &private_widened,
            false,
        ),
    ];
    for (case, generated_summaries, public_summaries, private_summaries, allocation_changes) in
        cases
    {
        let changes = install_convergence_summaries(
            &mut hir,
            generated_summaries,
            public_summaries,
            private_summaries,
        )
        .unwrap();
        assert_eq!(changes.allocations_changed(), allocation_changes, "{case}");
    }

    assert_eq!(hir.generated_call_summaries.get(&generated), Some(&widened));
    assert_eq!(
        hir.imported_call_summaries.get(&active_public),
        Some(&widened)
    );
    assert_eq!(
        hir.module_private_call_summaries.get(&active_private),
        Some(&widened)
    );
    assert_eq!(
        hir.imported_call_summaries.get(&provider_public),
        Some(&stale),
        "provider CrossModule leaves must not be rewritten"
    );
    assert_eq!(
        hir.module_private_call_summaries.get(&provider_private),
        Some(&stale),
        "provider-private leaves must not be rewritten"
    );
}

#[test]
fn installing_settled_bottom_then_retention_only_refreshes_the_direct_caller() {
    let target = generated_identity("retain");
    let mut pending = summary();
    pending.parameters.push(PublicCallParameterSummary {
        access: PublicCallParameterAccess::Shared,
        mutation: PublicCallMutationEffect::NoWrite,
    });
    pending.return_alias = FunctionReturnAliasSummary::Pending;
    let bottom = PublicCallSummary {
        return_alias: FunctionReturnAliasSummary::Known(Box::default()),
        ..pending.clone()
    };
    let retaining = PublicCallSummary {
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            may_retain: vec![0],
            ..Default::default()
        })),
        ..pending.clone()
    };
    let links = link_facts_for_calls(vec![CallTarget::Generated(Box::new(target.clone()))]);
    let callers = direct_callers_by_target(&links, |_| false);
    let mut hir = HirModule::new();
    hir.generated_call_summaries.insert(target.clone(), pending);

    let settled = [(target.clone(), bottom)];
    let changes = install_convergence_summaries(&mut hir, &settled, &[], &[]).unwrap();
    assert!(!changes.allocations_changed());
    assert_eq!(hir.generated_call_summaries[&target], settled[0].1);

    let widened = [(target.clone(), retaining)];
    let changes = install_convergence_summaries(&mut hir, &widened, &[], &[]).unwrap();
    assert!(changes.allocations_changed());
    assert_eq!(
        callers[&CallTarget::Generated(Box::new(target.clone()))],
        vec![FunctionId(0)]
    );
    assert!(!changes.failure);
    assert!(!changes.mutation);
    assert_eq!(hir.generated_call_summaries[&target], widened[0].1);
    assert!(
        !install_convergence_summaries(&mut hir, &widened, &[], &[])
            .unwrap()
            .allocations_changed()
    );
}

#[test]
fn failure_only_convergence_updates_use_inference_without_allocation_extraction() {
    let mut hir = HirModule::new();
    let generated = generated_identity("producer");
    let private = private_identity("producer");
    let public = origin("producer");
    let stable = summary();
    install_convergence_summaries(
        &mut hir,
        &[(generated.clone(), stable.clone())],
        &[(public.clone(), stable.clone())],
        &[(private.clone(), stable.clone())],
    )
    .unwrap();
    let mut escaping = stable;
    escaping.escapes_builtin_failure = true;
    let generated_change = [(generated.clone(), escaping.clone())];
    let public_change = [(public.clone(), escaping.clone())];
    let private_change = [(private.clone(), escaping.clone())];
    let changes =
        install_convergence_summaries(&mut hir, &generated_change, &public_change, &private_change)
            .unwrap();
    assert_eq!(
        changes,
        CallInputChanges {
            failure: true,
            ..Default::default()
        }
    );
    assert!(matches!(
        BorrowVisit::select(ConvergencePhase::Failure, false, &changes),
        Some(BorrowVisit::InferFailure)
    ));
    assert_eq!(hir.generated_call_summaries[&generated], escaping);
    assert_eq!(hir.imported_call_summaries[&public], escaping);
    assert_eq!(hir.module_private_call_summaries[&private], escaping);
}

#[test]
fn convergence_direct_summaries_read_exact_active_base_report_facts() {
    let active_public = origin("active_public");
    let active_private = private_identity("active_private");
    let generated = generated_identity("generated");
    let base_hir = base_hir(
        std::slice::from_ref(&active_public),
        std::slice::from_ref(&active_private),
    );
    let base_report = report([
        (FunctionId(0), summary_with_error_lane()),
        (FunctionId(1), summary()),
    ]);
    let base_facts = link_facts_for_calls(Vec::new());
    let generated_facts = link_facts_for_calls(vec![
        CallTarget::CrossModule(active_public.clone()),
        CallTarget::ModulePrivate(active_private.clone()),
    ]);
    let mut base_public_origins = rustc_hash::FxHashSet::default();
    base_public_origins.insert(active_public.clone());
    let mut base_private_identities = rustc_hash::FxHashSet::default();
    base_private_identities.insert(active_private.clone());
    let model = ConvergenceModel::from_link_facts_for_base_callees(
        &base_facts,
        vec![(&generated, &generated_facts)],
        &base_public_origins,
        &base_private_identities,
    );
    let node = model
        .node_id(&ConvergenceNode::Generated(Box::new(generated)))
        .expect("generated node should exist");
    let published = PublishedBoundary::empty();
    let transaction = GeneratedFunctionTransaction::new(published.view());

    let direct = direct_convergence_summaries(&model, node, &transaction, &base_hir, &base_report)
        .expect("active-base summaries should resolve from the base report");

    assert_eq!(direct.generated, Vec::new());
    assert_eq!(
        direct.active_public,
        vec![(active_public, summary_with_error_lane())]
    );
    assert_eq!(direct.module_private, vec![(active_private, summary())]);
}

#[test]
fn convergence_base_changes_reject_a_narrowing_report() {
    let public_origin = origin("public");
    let hir = base_hir(std::slice::from_ref(&public_origin), &[]);
    let previous = report([(FunctionId(0), summary_with_error_lane())]);
    let next = report([(FunctionId(0), summary())]);

    let widened = base_summary_changes(
        &hir,
        &next.analysis.public_call_summaries,
        &previous.analysis.public_call_summaries,
    )
    .expect("adding the same error outcome must be a valid widening");
    assert_eq!(widened.public, [public_origin]);
    base_summary_changes(
        &hir,
        &previous.analysis.public_call_summaries,
        &next.analysis.public_call_summaries,
    )
    .expect_err("a narrowing base summary must stop convergence");
}

#[test]
fn builtin_failure_widening_uses_existing_base_change_lane() {
    let public = origin("public");
    let private = private_identity("private");
    let hir = base_hir(
        std::slice::from_ref(&public),
        std::slice::from_ref(&private),
    );
    let initial = summary();
    let mut escaping = initial.clone();
    escaping.escapes_builtin_failure = true;
    let previous = report([(FunctionId(0), initial.clone()), (FunctionId(1), initial)]);
    let next = report([(FunctionId(0), escaping.clone()), (FunctionId(1), escaping)]);

    let changes = base_summary_changes(
        &hir,
        &previous.analysis.public_call_summaries,
        &next.analysis.public_call_summaries,
    )
    .unwrap();
    assert_eq!(changes.public, vec![public]);
    assert_eq!(changes.module_private, vec![private]);
    assert!(
        base_summary_changes(
            &hir,
            &next.analysis.public_call_summaries,
            &previous.analysis.public_call_summaries
        )
        .is_err()
    );
}

#[test]
fn missing_base_summary_is_not_an_infallible_summary() {
    let hir = base_hir(&[origin("public")], &[]);
    let complete = report([(FunctionId(0), summary())]);
    let missing = BorrowCheckReport::default();

    assert_compiler_bug(
        CompilerStage::ProjectBuildAssembly,
        "previous base borrow report is missing summary for FunctionId(0)",
        || {
            base_summary_changes(
                &hir,
                &missing.analysis.public_call_summaries,
                &complete.analysis.public_call_summaries,
            )
        },
    );
    assert_compiler_bug(
        CompilerStage::ProjectBuildAssembly,
        "next base borrow report is missing summary for FunctionId(0)",
        || {
            base_summary_changes(
                &hir,
                &complete.analysis.public_call_summaries,
                &missing.analysis.public_call_summaries,
            )
        },
    );
}

#[test]
fn builtin_failure_inference_requires_semantic_facts_and_call_summary() {
    let hir = base_hir(&[origin("public")], &[]);
    let mut complete = report([(FunctionId(0), summary())]);
    let mut missing = BorrowCheckReport::default();

    assert_compiler_bug(
        CompilerStage::ProjectBuildAssembly,
        "implicit builtin failure analysis is missing call summary for FunctionId(0)",
        || infer_builtin_failure_summaries(&hir, &mut missing),
    );
    assert_compiler_bug(
        CompilerStage::ProjectBuildAssembly,
        "implicit builtin failure analysis is missing semantic facts for FunctionId(0)",
        || infer_builtin_failure_summaries(&hir, &mut complete),
    );
}

fn failure_contributor(source: HirBuiltinFailureSource) -> HirBuiltinFailureContributor {
    let codes = match &source {
        HirBuiltinFailureSource::NumericOperation => vec![BuiltinErrorCode::IntOverflow],
        HirBuiltinFailureSource::CompoundWriteBack { .. } => {
            vec![BuiltinErrorCode::IntCastOutOfRange]
        }
        HirBuiltinFailureSource::AuthoredCastConversion | HirBuiltinFailureSource::Call(_) => {
            vec![]
        }
    };
    HirBuiltinFailureContributor {
        condition: EquationPredicate::Always,
        source,
        span: None,
        codes,
    }
}

fn failure_facts(
    boundary: HirBuiltinFailureBoundary,
    sources: Vec<HirBuiltinFailureSource>,
) -> HirFunctionFailureFacts {
    HirFunctionFailureFacts {
        span: None,
        boundary,
        predicates: Vec::new(),
        contributors: sources.into_iter().map(failure_contributor).collect(),
        assertion_message_calls: vec![],
        deferred_custom_catches: vec![],
        infallible_cast_evidence: None,
        constraint: Default::default(),
    }
}

#[test]
fn numeric_failure_contributor_rejects_empty_or_non_implicit_catalog_codes() {
    for codes in [
        vec![],
        vec![BuiltinErrorCode::Unsupported],
        vec![BuiltinErrorCode::IntParseInvalidFormat],
        vec![BuiltinErrorCode::FloatBoundaryNonFinite],
        vec![BuiltinErrorCode::FloatFormatInvariant],
        vec![
            BuiltinErrorCode::IntOverflow,
            BuiltinErrorCode::FloatFormatInvariant,
        ],
    ] {
        let mut hir = base_hir(&[], &[private_identity("producer")]);
        let mut facts = failure_facts(
            HirBuiltinFailureBoundary::InferPrivate,
            vec![HirBuiltinFailureSource::NumericOperation],
        );
        facts.contributors[0].codes = codes;
        hir.function_failure_facts.insert(FunctionId(0), facts);
        let mut report = report([(FunctionId(0), summary())]);
        assert_compiler_bug(
            CompilerStage::ProjectBuildAssembly,
            "implicit numeric failure contributor must carry nonempty implicit builtin failure codes",
            || infer_builtin_failure_summaries(&hir, &mut report),
        );
    }
}

#[test]
fn a_handler_gate_stays_closed_in_a_cycle_without_a_failure_origin() {
    let helper = FunctionId(0);
    let protected = FunctionId(1);
    let mut hir = base_hir(
        &[],
        &[private_identity("helper"), private_identity("protected")],
    );
    let mut handler = failure_facts(
        HirBuiltinFailureBoundary::InferPrivate,
        vec![HirBuiltinFailureSource::NumericOperation],
    );
    handler.predicates.push(PredicateNode::Call {
        target: CallTarget::Local(protected),
        span: None,
    });
    handler.contributors[0].condition = EquationPredicate::Node(0);
    handler.contributors[0].span = Some(failure_witness_span(1));
    hir.function_failure_facts.insert(helper, handler);
    hir.function_failure_facts.insert(
        protected,
        failure_facts(
            HirBuiltinFailureBoundary::InferPrivate,
            vec![HirBuiltinFailureSource::Call(CallTarget::Local(helper))],
        ),
    );
    let mut report = report([(helper, summary()), (protected, summary())]);
    infer_builtin_failure_summaries(&hir, &mut report);
    assert!(
        report
            .analysis
            .public_call_summaries
            .values()
            .all(|row| !row.escapes_builtin_failure)
    );

    let facts = hir.function_failure_facts.get_mut(&protected).unwrap();
    facts.contributors.push(failure_contributor(
        HirBuiltinFailureSource::NumericOperation,
    ));
    infer_builtin_failure_summaries(&hir, &mut report);
    assert!(
        report
            .analysis
            .public_call_summaries
            .values()
            .all(|row| row.escapes_builtin_failure)
    );
    assert_eq!(
        active_builtin_failure_contributor(&hir, &report, helper)
            .unwrap()
            .span,
        Some(failure_witness_span(1))
    );
}

#[test]
fn gate_only_calls_are_required_convergence_dependencies() {
    let mut hir = base_hir(&[], &[private_identity("helper")]);
    let mut facts = failure_facts(
        HirBuiltinFailureBoundary::InferPrivate,
        vec![HirBuiltinFailureSource::NumericOperation],
    );
    let target = CallTarget::Generated(Box::new(generated_identity("protected")));
    facts.predicates.push(PredicateNode::Call {
        target: target.clone(),
        span: None,
    });
    facts.contributors[0].condition = EquationPredicate::Node(0);
    hir.function_failure_facts.insert(FunctionId(0), facts);
    let targets = deferred_validation_call_targets(&hir);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].target, target);
    assert!(matches!(
        targets[0].summary_requirement,
        SummaryRequirement::Required
    ));
}

#[test]
fn authored_cast_failure_contributor_accepts_cast_policy_codes_only() {
    for (code, accepted) in [
        (BuiltinErrorCode::IntParseInvalidFormat, true),
        (BuiltinErrorCode::IntCastOutOfRange, true),
        (BuiltinErrorCode::IntOverflow, false),
        (BuiltinErrorCode::FloatFormatInvariant, false),
    ] {
        let mut hir = base_hir(&[], &[private_identity("producer")]);
        let mut facts = failure_facts(
            HirBuiltinFailureBoundary::InferPrivate,
            vec![HirBuiltinFailureSource::AuthoredCastConversion],
        );
        facts.contributors[0].codes = vec![code];
        hir.function_failure_facts.insert(FunctionId(0), facts);
        let mut report = report([(FunctionId(0), summary())]);

        if accepted {
            infer_builtin_failure_summaries(&hir, &mut report);
        } else {
            assert_compiler_bug(
                CompilerStage::ProjectBuildAssembly,
                "implicit cast failure contributor carries a non-implicit builtin failure code",
                || infer_builtin_failure_summaries(&hir, &mut report),
            );
        }
    }
}

#[test]
fn builtin_failure_inference_reaches_local_recursive_fixed_point() {
    let mut hir = base_hir(
        &[],
        &[
            private_identity("first"),
            private_identity("second"),
            private_identity("producer"),
        ],
    );
    for index in 0..3 {
        let mut sources = vec![HirBuiltinFailureSource::Call(CallTarget::Local(
            FunctionId((index + 1) % 3),
        ))];
        if index == 2 {
            sources.push(HirBuiltinFailureSource::NumericOperation);
        }
        hir.function_failure_facts.insert(
            FunctionId(index),
            failure_facts(HirBuiltinFailureBoundary::InferPrivate, sources),
        );
    }
    let mut report = report((0..3).map(|index| (FunctionId(index), summary())));
    infer_builtin_failure_summaries(&hir, &mut report);
    assert!(
        report
            .analysis
            .public_call_summaries
            .values()
            .all(|summary| { summary.escapes_builtin_failure })
    );
}

#[test]
fn declared_error_and_export_boundaries_never_forward_builtin_failure_bit() {
    for boundary in [
        HirBuiltinFailureBoundary::BuiltinErrorSlot,
        HirBuiltinFailureBoundary::CustomErrorSlot(TypeId(7)),
        HirBuiltinFailureBoundary::ExportedNoSlot,
        HirBuiltinFailureBoundary::Never,
    ] {
        let mut hir = base_hir(&[origin("boundary")], &[]);
        hir.function_failure_facts.insert(
            FunctionId(0),
            failure_facts(boundary, vec![HirBuiltinFailureSource::NumericOperation]),
        );
        let mut report = report([(FunctionId(0), summary())]);
        infer_builtin_failure_summaries(&hir, &mut report);
        assert!(!report.analysis.public_call_summaries[&FunctionId(0)].escapes_builtin_failure);
        assert_eq!(
            builtin_failure_diagnostic(&hir, &report, FunctionId(0)).is_some(),
            boundary != HirBuiltinFailureBoundary::BuiltinErrorSlot,
        );
    }
}

fn failure_witness_span(index: u32) -> SourceSpan {
    let mut builder = ExtendedSpanBuilder::new();
    let local = LocalSpan::exact(index * 10, 3, &mut builder).unwrap();
    SourceSpan::new(SourceId::from_index(index as usize + 1), local)
}

#[derive(Debug, PartialEq, Eq)]
enum ExportedFailureOrigin {
    Operation,
    CompoundWriteBack { rendered_target: String },
}

#[derive(Debug, PartialEq, Eq)]
struct ExportedFailureWitness {
    call_spans: Vec<Option<SourceSpan>>,
    origin_span: Option<SourceSpan>,
    origin: ExportedFailureOrigin,
    elided_call_hops: u32,
}

fn exported_failure_witness(hir: &HirModule, report: &BorrowCheckReport) -> ExportedFailureWitness {
    let draft = builtin_failure_diagnostic(hir, report, FunctionId(0))
        .expect("exported failure fixture should produce a diagnostic");
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = diagnostics
        .first()
        .expect("the exported failure draft should compact");
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-RULE-0051",
        "the witness remains an invalid fallible-handling diagnostic"
    );
    assert!(matches!(
        diagnostic.primary_site(),
        SiteRef::Local(span) if span == failure_witness_span(0)
    ));
    assert_eq!(
        diagnostic.reason_key(),
        Some("invalid_fallible_handling.unhandled_builtin_failure_in_exported_function")
    );
    let facts = diagnostic
        .family_view::<InvalidFallibleHandlingView>()
        .expect("the exported failure should retain typed fallible-handling facts");
    let elided_call_hops = u32::try_from(
        facts
            .count
            .expect("the exported failure view retains its elided-hop count"),
    )
    .expect("the diagnostic count originated as a u32 witness value");

    let mut call_spans = Vec::new();
    let mut label_positions = Vec::new();
    let mut origin_span = None;
    let mut origin = ExportedFailureOrigin::Operation;
    let string_table = StringTable::new();
    for label in diagnostic.durable_labels() {
        let span = match label.site {
            SiteRef::Local(span) | SiteRef::Foreign { span, .. } => Some(span),
            SiteRef::Absent => None,
        };
        if let Some(span) = span {
            label_positions.push(span);
        }
        match label.message {
            DurableLabelMessage::BuiltinFailureCall => call_spans.push(span),
            DurableLabelMessage::BuiltinFailureOrigin => {
                origin_span = span;
                origin = ExportedFailureOrigin::Operation;
            }
            DurableLabelMessage::BuiltinWriteBackOrigin { target_type } => {
                origin_span = span;
                origin = ExportedFailureOrigin::CompoundWriteBack {
                    rendered_target: diagnostic.types().display_for_render(
                        target_type,
                        &string_table,
                        None,
                    ),
                };
            }
            _ => panic!("unexpected label role on builtin failure witness"),
        }
    }
    let mut expected_label_positions: Vec<_> = call_spans.iter().copied().flatten().collect();
    expected_label_positions.extend(origin_span);
    assert_eq!(label_positions, expected_label_positions);

    ExportedFailureWitness {
        call_spans,
        origin_span,
        origin,
        elided_call_hops,
    }
}

#[test]
fn builtin_failure_witness_resolves_local_private_and_generated_hops_in_order() {
    let private = private_identity("second");
    let generated = generated_identity("producer");
    let mut hir = base_hir(
        &[origin("boundary")],
        &[
            private_identity("first"),
            private.clone(),
            private_identity("producer"),
        ],
    );
    hir.function_ids_by_generated
        .insert(generated.clone(), FunctionId(3));
    let sources = [
        HirBuiltinFailureSource::Call(CallTarget::Local(FunctionId(1))),
        HirBuiltinFailureSource::Call(CallTarget::ModulePrivate(private.clone())),
        HirBuiltinFailureSource::Call(CallTarget::Generated(Box::new(generated.clone()))),
        HirBuiltinFailureSource::NumericOperation,
    ];
    for (index, source) in sources.into_iter().enumerate() {
        let boundary = if index == 0 {
            HirBuiltinFailureBoundary::ExportedNoSlot
        } else {
            HirBuiltinFailureBoundary::InferPrivate
        };
        let mut facts = failure_facts(boundary, vec![source]);
        facts.span = Some(failure_witness_span(index as u32));
        facts.contributors[0].span = Some(failure_witness_span(index as u32 + 4));
        if index == 3 {
            facts.contributors[0].codes = vec![
                BuiltinErrorCode::DivideByZero,
                BuiltinErrorCode::IntOverflow,
                BuiltinErrorCode::InvalidLoopStep,
                BuiltinErrorCode::RangeStepNoProgress,
            ];
        }
        hir.function_failure_facts
            .insert(FunctionId(index as u32), facts);
    }
    let mut escaping = summary();
    escaping.escapes_builtin_failure = true;
    hir.module_private_call_summaries
        .insert(private, escaping.clone());
    hir.generated_call_summaries.insert(generated, escaping);
    let mut report = report((0..4).map(|index| (FunctionId(index), summary())));

    infer_builtin_failure_summaries(&hir, &mut report);

    let witness = exported_failure_witness(&hir, &report);
    assert_eq!(
        witness.call_spans,
        (4..7)
            .map(|index| Some(failure_witness_span(index)))
            .collect::<Vec<_>>()
    );
    assert_eq!(witness.origin_span, Some(failure_witness_span(7)));
    assert_eq!(witness.elided_call_hops, 0);
}

#[test]
fn builtin_failure_witness_keeps_three_calls_and_origin_after_elided_middle_hops() {
    let mut hir = base_hir(
        &[origin("boundary")],
        &(1..6)
            .map(|index| private_identity(&format!("helper_{index}")))
            .collect::<Vec<_>>(),
    );
    for index in 0..6 {
        let boundary = if index == 0 {
            HirBuiltinFailureBoundary::ExportedNoSlot
        } else {
            HirBuiltinFailureBoundary::InferPrivate
        };
        let source = if index == 5 {
            HirBuiltinFailureSource::NumericOperation
        } else {
            HirBuiltinFailureSource::Call(CallTarget::Local(FunctionId(index + 1)))
        };
        let mut facts = failure_facts(boundary, vec![source]);
        facts.span = Some(failure_witness_span(index));
        facts.contributors[0].span = Some(failure_witness_span(index + 6));
        hir.function_failure_facts.insert(FunctionId(index), facts);
    }
    let mut report = report((0..6).map(|index| (FunctionId(index), summary())));

    infer_builtin_failure_summaries(&hir, &mut report);

    let witness = exported_failure_witness(&hir, &report);
    assert_eq!(
        witness.call_spans,
        (6..9)
            .map(|index| Some(failure_witness_span(index)))
            .collect::<Vec<_>>()
    );
    assert_eq!(witness.origin_span, Some(failure_witness_span(11)));
    assert_eq!(witness.elided_call_hops, 2);
}

#[test]
fn builtin_failure_witness_skips_recursive_back_edge_to_reach_later_origin() {
    let mut hir = base_hir(&[origin("boundary")], &[private_identity("recursive")]);
    let mut boundary = failure_facts(
        HirBuiltinFailureBoundary::ExportedNoSlot,
        vec![HirBuiltinFailureSource::Call(CallTarget::Local(
            FunctionId(1),
        ))],
    );
    boundary.span = Some(failure_witness_span(0));
    boundary.contributors[0].span = Some(failure_witness_span(2));
    hir.function_failure_facts.insert(FunctionId(0), boundary);
    let mut recursive = failure_facts(
        HirBuiltinFailureBoundary::InferPrivate,
        vec![
            HirBuiltinFailureSource::Call(CallTarget::Local(FunctionId(1))),
            HirBuiltinFailureSource::NumericOperation,
        ],
    );
    recursive.contributors[0].span = Some(failure_witness_span(3));
    recursive.contributors[1].span = Some(failure_witness_span(4));
    hir.function_failure_facts.insert(FunctionId(1), recursive);
    let mut report = report((0..2).map(|index| (FunctionId(index), summary())));

    infer_builtin_failure_summaries(&hir, &mut report);

    // The self-recursive call precedes the numeric producer in source order, but the
    // witness skips only the back-edge: the earlier boundary hop stays visible while the
    // recursive hop contributes no label and the later origin is retained.
    let witness = exported_failure_witness(&hir, &report);
    assert_eq!(witness.call_spans, vec![Some(failure_witness_span(2))]);
    assert_eq!(witness.origin_span, Some(failure_witness_span(4)));
    assert_eq!(witness.elided_call_hops, 0);
}

#[test]
fn builtin_failure_witness_skips_mutual_recursion_to_reach_later_origin() {
    let mut hir = base_hir(
        &[origin("boundary")],
        &[private_identity("first"), private_identity("second")],
    );
    let mut boundary = failure_facts(
        HirBuiltinFailureBoundary::ExportedNoSlot,
        vec![HirBuiltinFailureSource::Call(CallTarget::Local(
            FunctionId(1),
        ))],
    );
    boundary.span = Some(failure_witness_span(0));
    boundary.contributors[0].span = Some(failure_witness_span(2));
    hir.function_failure_facts.insert(FunctionId(0), boundary);
    let mut first = failure_facts(
        HirBuiltinFailureBoundary::InferPrivate,
        vec![
            HirBuiltinFailureSource::Call(CallTarget::Local(FunctionId(2))),
            HirBuiltinFailureSource::NumericOperation,
        ],
    );
    first.contributors[0].span = Some(failure_witness_span(3));
    first.contributors[1].span = Some(failure_witness_span(4));
    hir.function_failure_facts.insert(FunctionId(1), first);
    let mut second = failure_facts(
        HirBuiltinFailureBoundary::InferPrivate,
        vec![HirBuiltinFailureSource::Call(CallTarget::Local(
            FunctionId(1),
        ))],
    );
    second.contributors[0].span = Some(failure_witness_span(5));
    hir.function_failure_facts.insert(FunctionId(2), second);
    let mut report = report((0..3).map(|index| (FunctionId(index), summary())));
    infer_builtin_failure_summaries(&hir, &mut report);

    // The mutual cycle (first -> second -> first) carries no origin of its own: the witness
    // backtracks past the second hop and resolves the later numeric producer in the first
    // helper, so only the entry hop stays visible.
    let witness = exported_failure_witness(&hir, &report);
    assert_eq!(witness.call_spans, vec![Some(failure_witness_span(2))]);
    assert_eq!(witness.origin_span, Some(failure_witness_span(4)));
    assert_eq!(witness.elided_call_hops, 0);
}

#[test]
fn builtin_failure_witness_expands_each_recursive_body_once_before_late_origin() {
    // WHAT: every private body calls every other body before body 1's only numeric producer,
    //       so the origin is reachable only after the whole mutually recursive component.
    // WHY: path-only backtracking re-entered exhausted bodies through every simple path. The
    //      bounded search enters each body once, matching the AST witness for the same shape.
    const BODY_COUNT: u32 = 12;
    let private_names = (1..=BODY_COUNT)
        .map(|body| private_identity(&format!("body_{body}")))
        .collect::<Vec<_>>();
    let mut hir = base_hir(&[origin("boundary")], &private_names);
    let mut boundary = failure_facts(
        HirBuiltinFailureBoundary::ExportedNoSlot,
        vec![HirBuiltinFailureSource::Call(CallTarget::Local(
            FunctionId(1),
        ))],
    );
    boundary.span = Some(failure_witness_span(0));
    boundary.contributors[0].span = Some(failure_witness_span(1));
    hir.function_failure_facts.insert(FunctionId(0), boundary);
    for body in 1..=BODY_COUNT {
        let mut sources = (1..=BODY_COUNT)
            .filter(|callee| *callee != body)
            .map(|callee| HirBuiltinFailureSource::Call(CallTarget::Local(FunctionId(callee))))
            .collect::<Vec<_>>();
        if body == 1 {
            sources.push(HirBuiltinFailureSource::NumericOperation);
        }
        let mut facts = failure_facts(HirBuiltinFailureBoundary::InferPrivate, sources);
        if body == 1 {
            let origin = facts.contributors.last_mut().expect("body 1 has an origin");
            origin.span = Some(failure_witness_span(2));
        }
        hir.function_failure_facts.insert(FunctionId(body), facts);
    }
    let mut report = report((0..=BODY_COUNT).map(|index| (FunctionId(index), summary())));
    infer_builtin_failure_summaries(&hir, &mut report);

    let boundary_call = &hir.function_failure_facts[&FunctionId(0)].contributors[0];
    let mut entered = FxHashSet::from_iter([FunctionId(0)]);
    let witness = builtin_failure_witness_search(&hir, &report, boundary_call, &mut entered);
    assert_eq!(entered.len(), BODY_COUNT as usize + 1);
    assert_eq!(witness.call_spans, vec![Some(failure_witness_span(1))]);
    assert_eq!(witness.origin_span, Some(failure_witness_span(2)));
    assert_eq!(witness.elided_call_hops, 0);
    let exported = exported_failure_witness(&hir, &report);
    assert_eq!(exported.call_spans, witness.call_spans);
    assert_eq!(exported.origin_span, witness.origin_span);
    assert_eq!(exported.origin, ExportedFailureOrigin::Operation);
    assert_eq!(exported.elided_call_hops, witness.elided_call_hops);
}

#[test]
fn builtin_failure_witness_never_classifies_candidates_after_an_early_terminal_leaf() {
    // WHAT: a helper's first candidate is an escaping cross-module leaf, followed by many calls
    //       whose summaries are deliberately absent.
    // WHY: classifying a call without its exact summary is an infrastructure error, so the
    //      search succeeding proves it stopped at the leaf instead of ordering the whole body.
    const UNUSED_CALL_COUNT: usize = 10_000;
    let foreign = origin("foreign");
    let mut hir = base_hir(&[origin("boundary")], &[private_identity("helper")]);
    let mut boundary = failure_facts(
        HirBuiltinFailureBoundary::ExportedNoSlot,
        vec![HirBuiltinFailureSource::Call(CallTarget::Local(
            FunctionId(1),
        ))],
    );
    boundary.contributors[0].span = Some(failure_witness_span(1));
    hir.function_failure_facts.insert(FunctionId(0), boundary);
    let mut sources = vec![HirBuiltinFailureSource::Call(CallTarget::CrossModule(
        foreign.clone(),
    ))];
    sources.extend((0..UNUSED_CALL_COUNT).map(|index| {
        HirBuiltinFailureSource::Call(CallTarget::CrossModule(origin(&format!(
            "unsummarised_{index}"
        ))))
    }));
    let mut helper = failure_facts(HirBuiltinFailureBoundary::InferPrivate, sources);
    helper.contributors[0].span = Some(failure_witness_span(2));
    hir.function_failure_facts.insert(FunctionId(1), helper);
    let mut escaping = summary();
    escaping.escapes_builtin_failure = true;
    hir.imported_call_summaries
        .insert(foreign, escaping.clone());
    // Inference would classify every helper contributor, so the escape bit is installed directly.
    let report = report([(FunctionId(0), summary()), (FunctionId(1), escaping)]);

    let boundary_call = &hir.function_failure_facts[&FunctionId(0)].contributors[0];
    let mut entered = FxHashSet::from_iter([FunctionId(0)]);
    let witness = builtin_failure_witness_search(&hir, &report, boundary_call, &mut entered);
    assert_eq!(
        witness.call_spans,
        vec![Some(failure_witness_span(1)), Some(failure_witness_span(2))]
    );
    assert_eq!(witness.origin_span, None);
}

#[test]
fn builtin_failure_witness_keeps_origin_free_recursion_free_of_numeric_failure() {
    let mut hir = base_hir(&[origin("boundary")], &[private_identity("recursive")]);
    let mut boundary = failure_facts(
        HirBuiltinFailureBoundary::ExportedNoSlot,
        vec![HirBuiltinFailureSource::Call(CallTarget::Local(
            FunctionId(1),
        ))],
    );
    boundary.span = Some(failure_witness_span(0));
    boundary.contributors[0].span = Some(failure_witness_span(2));
    hir.function_failure_facts.insert(FunctionId(0), boundary);
    let mut recursive = failure_facts(
        HirBuiltinFailureBoundary::InferPrivate,
        vec![HirBuiltinFailureSource::Call(CallTarget::Local(
            FunctionId(1),
        ))],
    );
    recursive.contributors[0].span = Some(failure_witness_span(3));
    hir.function_failure_facts.insert(FunctionId(1), recursive);
    let mut report = report((0..2).map(|index| (FunctionId(index), summary())));
    infer_builtin_failure_summaries(&hir, &mut report);

    // Skipping back-edges must not invent an origin: a purely recursive graph converges to
    // no escaping failure, so the exported boundary carries no rejection at all.
    assert!(!report.analysis.public_call_summaries[&FunctionId(0)].escapes_builtin_failure);
    assert!(builtin_failure_diagnostic(&hir, &report, FunctionId(0)).is_none());
}

#[test]
fn builtin_failure_witness_stops_at_cross_module_summary_and_requires_that_summary() {
    let foreign = origin("foreign");
    let mut hir = base_hir(&[origin("boundary")], &[]);
    let mut facts = failure_facts(
        HirBuiltinFailureBoundary::ExportedNoSlot,
        vec![HirBuiltinFailureSource::Call(CallTarget::CrossModule(
            foreign.clone(),
        ))],
    );
    facts.span = Some(failure_witness_span(0));
    facts.contributors[0].span = Some(failure_witness_span(1));
    hir.function_failure_facts.insert(FunctionId(0), facts);
    let mut escaping = summary();
    escaping.escapes_builtin_failure = true;
    hir.imported_call_summaries
        .insert(foreign.clone(), escaping);
    let report = report([(FunctionId(0), summary())]);

    let witness = exported_failure_witness(&hir, &report);
    assert_eq!(witness.call_spans, vec![Some(failure_witness_span(1))]);
    assert_eq!(witness.origin_span, None);
    assert_eq!(witness.elided_call_hops, 0);

    hir.imported_call_summaries.remove(&foreign);
    assert_compiler_bug(
        CompilerStage::ProjectBuildAssembly,
        &format!(
            "implicit builtin failure contributor has no exact call summary for {:?}",
            CallTarget::CrossModule(foreign.clone())
        ),
        || builtin_failure_diagnostic(&hir, &report, FunctionId(0)),
    );
}

#[test]
fn builtin_failure_witness_stops_at_unavailable_call_before_later_origin() {
    // WHAT: an active cross-module leaf precedes a local numeric producer in source order.
    // WHY: the leaf is terminal, not skippable: the later producer would invent a connected
    //      origin across the hop already recorded as the visible boundary.
    let foreign = origin("foreign");
    let mut hir = base_hir(&[origin("boundary")], &[private_identity("helper")]);
    let mut boundary = failure_facts(
        HirBuiltinFailureBoundary::ExportedNoSlot,
        vec![HirBuiltinFailureSource::Call(CallTarget::Local(
            FunctionId(1),
        ))],
    );
    boundary.span = Some(failure_witness_span(0));
    boundary.contributors[0].span = Some(failure_witness_span(2));
    hir.function_failure_facts.insert(FunctionId(0), boundary);
    let mut helper = failure_facts(
        HirBuiltinFailureBoundary::InferPrivate,
        vec![
            HirBuiltinFailureSource::Call(CallTarget::CrossModule(foreign.clone())),
            HirBuiltinFailureSource::NumericOperation,
        ],
    );
    helper.contributors[0].span = Some(failure_witness_span(3));
    helper.contributors[1].span = Some(failure_witness_span(4));
    hir.function_failure_facts.insert(FunctionId(1), helper);
    let mut escaping = summary();
    escaping.escapes_builtin_failure = true;
    hir.imported_call_summaries.insert(foreign, escaping);
    let mut report = report((0..2).map(|index| (FunctionId(index), summary())));
    infer_builtin_failure_summaries(&hir, &mut report);

    let witness = exported_failure_witness(&hir, &report);
    assert_eq!(
        witness.call_spans,
        vec![Some(failure_witness_span(2)), Some(failure_witness_span(3))]
    );
    assert_eq!(witness.origin_span, None);
    assert_eq!(witness.elided_call_hops, 0);
}

#[test]
fn deferred_catch_uses_only_the_first_escaping_candidate() {
    let targets = [0, 1, 2].map(|index| CallTarget::Local(FunctionId(index)));
    let candidates = targets
        .iter()
        .enumerate()
        .map(|(index, target)| HirBuiltinFailureContributor {
            condition: EquationPredicate::Always,
            source: HirBuiltinFailureSource::Call(target.clone()),
            span: Some(failure_witness_span(index as u32 + 2)),
            codes: Vec::new(),
        })
        .collect();
    let catch = HirDeferredCustomCatchCheck {
        catch_span: Some(failure_witness_span(0)),
        error_type_id: crate::compiler_frontend::datatypes::ids::builtin_type_ids::BOOL,
        typed_producer_span: Some(failure_witness_span(1)),
        candidates,
        eligibility_only: false,
    };
    let draft =
        deferred_builtin_failure_diagnostic(std::slice::from_ref(&catch), &[], |candidate, _| {
            let HirBuiltinFailureSource::Call(target) = &candidate.source else {
                panic!("fixture candidate is a call")
            };
            assert_ne!(
                target, &targets[2],
                "later candidates cannot change the witness"
            );
            Some(target == &targets[1])
        })
        .expect("a custom catch with an escaping private call must be diagnosed");
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = diagnostics.first().expect("the catch diagnostic compacts");
    assert_eq!(
        diagnostic.reason_key(),
        Some("invalid_fallible_handling.custom_error_mixed_with_implicit_failure"),
    );
    let labels = diagnostic.durable_labels().collect::<Vec<_>>();
    assert!(matches!(
        labels.as_slice(),
        [typed, implicit]
            if matches!(typed.message, DurableLabelMessage::TypedFailureProducer { .. })
                && matches!(typed.site, SiteRef::Local(span) if span == failure_witness_span(1))
                && matches!(implicit.message, DurableLabelMessage::ImplicitFailureProducer)
                && matches!(implicit.site, SiteRef::Local(span) if span == failure_witness_span(3))
    ));
}

#[test]
fn assertion_message_candidates_validate_without_forwarding_failure() {
    let mut hir = base_hir(
        &[],
        &[private_identity("assertion"), private_identity("producer")],
    );
    let mut assertion = failure_facts(HirBuiltinFailureBoundary::InferPrivate, vec![]);
    assertion
        .assertion_message_calls
        .push(failure_contributor(HirBuiltinFailureSource::Call(
            CallTarget::Local(FunctionId(1)),
        )));
    hir.function_failure_facts.insert(FunctionId(0), assertion);
    hir.function_failure_facts.insert(
        FunctionId(1),
        failure_facts(
            HirBuiltinFailureBoundary::InferPrivate,
            vec![HirBuiltinFailureSource::NumericOperation],
        ),
    );
    let mut report = report((0..2).map(|index| (FunctionId(index), summary())));
    infer_builtin_failure_summaries(&hir, &mut report);
    assert!(!report.analysis.public_call_summaries[&FunctionId(0)].escapes_builtin_failure);
    assert!(builtin_failure_diagnostic(&hir, &report, FunctionId(0)).is_some());
    report
        .analysis
        .public_call_summaries
        .get_mut(&FunctionId(1))
        .unwrap()
        .escapes_builtin_failure = false;
    assert!(builtin_failure_diagnostic(&hir, &report, FunctionId(0)).is_none());
    report.analysis.public_call_summaries.remove(&FunctionId(1));
    assert!(builtin_failure_diagnostic(&hir, &report, FunctionId(0)).is_some());
}

#[test]
fn omitted_assertion_calls_use_existing_generated_reverse_dependencies() {
    use crate::compiler_frontend::module_compilation::generated::test_fixtures::test_sidecar;
    use crate::compiler_frontend::module_compilation::generated::transaction::GeneratedRequestFacts;

    let identity = generated_identity("assertion");
    let private = private_identity("producer");
    let initial = summary();
    let mut sidecar = test_sidecar(identity.clone(), initial.clone());
    let mut facts = failure_facts(HirBuiltinFailureBoundary::InferPrivate, vec![]);
    facts
        .assertion_message_calls
        .push(failure_contributor(HirBuiltinFailureSource::Call(
            CallTarget::ModulePrivate(private.clone()),
        )));
    sidecar
        .module
        .executable
        .hir
        .function_failure_facts
        .insert(FunctionId(0), facts);
    let published = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(published.view());
    let request = transaction.register_requests([GeneratedRequestFacts {
        identity: identity.clone(),
        display_name: "assertion".to_owned(),
        call_span: None,
    }])[0];
    transaction.enter(request);
    transaction.complete(request, initial.clone(), sidecar, Default::default());
    let base = base_hir(&[], std::slice::from_ref(&private));
    let base_links = link_facts_for_calls(vec![]);
    let private_identities = FxHashSet::from_iter([private.clone()]);
    let public_origins = FxHashSet::default();
    let mut model = ConvergenceModel::from_link_facts_for_base_callees(
        &base_links,
        transaction.completed_link_facts(),
        &public_origins,
        &private_identities,
    );
    assert!(model.include_failure_dependencies(
        &base,
        &transaction,
        &public_origins,
        &private_identities,
    ));
    assert_eq!(
        model.callers(ConvergenceNodeId(0)),
        Some(&[ConvergenceNodeId(1)][..])
    );
    let mut queue = VecDeque::new();
    let mut queued = vec![false; model.node_count()];
    enqueue_base_dependents(
        &model,
        &BaseSummaryChanges {
            public: vec![],
            module_private: vec![private],
        },
        &mut queue,
        &mut queued,
    );
    assert_eq!(
        queue.into_iter().collect::<Vec<_>>(),
        vec![ConvergenceNodeId(1)]
    );

    let mut escaping = initial.clone();
    escaping.escapes_builtin_failure = true;
    assert!(update_generated_summary(&mut transaction, &identity, escaping).unwrap());
    assert!(
        transaction
            .summary(&identity)
            .unwrap()
            .escapes_builtin_failure
    );
    assert!(update_generated_summary(&mut transaction, &identity, initial).is_err());
}

#[test]
fn generated_constraint_bits_must_not_narrow() {
    let identity = generated_identity("trap");
    let mut trapping = summary();
    trapping.may_trap = true;
    let sidecar = test_sidecar(identity.clone(), trapping.clone());
    let published = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(published.view());
    let request = transaction.register_requests([GeneratedRequestFacts {
        identity: identity.clone(),
        display_name: "trap".to_owned(),
        call_span: None,
    }])[0];
    transaction.enter(request);
    transaction.complete(request, trapping, sidecar, Default::default());

    let narrowed = summary();
    let error = update_generated_summary(&mut transaction, &identity, narrowed)
        .expect_err("a generated summary must not narrow its trap bit");
    assert!(
        error.message.contains("narrowed trap"),
        "unexpected transition error: {}",
        error.message
    );
}

#[test]
fn generated_error_store_widens_pending_and_cannot_be_removed() {
    let identity = generated_identity("storing");
    let mut pending = summary();
    pending.parameters = vec![
        PublicCallParameterSummary {
            access: PublicCallParameterAccess::Mutable,
            mutation: PublicCallMutationEffect::Writes,
        },
        PublicCallParameterSummary {
            access: PublicCallParameterAccess::Shared,
            mutation: PublicCallMutationEffect::NoWrite,
        },
    ];
    pending.return_alias = FunctionReturnAliasSummary::Pending;
    let sidecar = test_sidecar(identity.clone(), pending.clone());
    let published = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(published.view());
    let request = transaction.register_requests([GeneratedRequestFacts {
        identity: identity.clone(),
        display_name: "storing".to_owned(),
        call_span: None,
    }])[0];
    transaction.enter(request);

    let without_store = PublicCallSummary {
        parameters: pending.parameters.clone(),
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            ports: vec![entry_value(0, &[]), entry_value(1, &[])],
            support_count: 1,
            success: Lane::Returning(Product::default()),
            error: returning_post(builtin_error_post()),
            ..Default::default()
        })),
        ..summary()
    };
    transaction.complete(request, pending, sidecar, Default::default());
    assert!(update_generated_summary(&mut transaction, &identity, without_store.clone()).unwrap());

    let mut with_store = without_store.clone();
    let FunctionReturnAliasSummary::Known(facts) = &mut with_store.return_alias else {
        panic!("the fixture establishes both lanes");
    };
    let mut storing = builtin_error_post();
    storing.families.push((
        FamilyPort {
            receiver: ObjectRef::Entry(PortId(0)),
            selector: CallField::Elem,
        },
        FamilyPost::Extend(vec![(
            allocation_value(ObjectRef::Entry(PortId(1))),
            Occurrence::MaybeMany,
        )]),
    ));
    facts.error = facts.error.union(&returning_post(storing));
    assert!(update_generated_summary(&mut transaction, &identity, with_store.clone()).unwrap());
    assert!(update_generated_summary(&mut transaction, &identity, without_store).is_err());
    assert_eq!(transaction.summary(&identity), Some(&with_store));
}

/// All variants have identical declaration and allocation coordinates. Their only
/// difference is which source the exact store places in the mutable terminal.
pub(super) fn publication_store_summary(sources: &[u32]) -> PublicCallSummary {
    let mut row = summary();
    row.parameters = (0..4)
        .map(|index| PublicCallParameterSummary {
            access: if index == 0 {
                PublicCallParameterAccess::Mutable
            } else {
                PublicCallParameterAccess::Shared
            },
            mutation: if index == 0 {
                PublicCallMutationEffect::Writes
            } else {
                PublicCallMutationEffect::NoWrite
            },
        })
        .collect();
    row.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports: std::iter::once(EntryPort::Terminal(0))
            .chain((1..4).map(|index| entry_value(index, &[])))
            .collect(),
        support_count: 1,
        success: Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: sources
                    .iter()
                    .map(|&source| Post {
                        cells: vec![(
                            CellPort::Terminal(PortId(0)),
                            CellPost::Replace(vec![Some(allocation_value(ObjectRef::Entry(
                                PortId(source),
                            )))]),
                        )],
                        ..Default::default()
                    })
                    .collect(),
            }])
            .unwrap(),
        ),
        ..Default::default()
    }));
    row
}

#[test]
fn installing_call_inputs_rejects_a_stale_private_row_without_publishing_other_inputs() {
    let generated = generated_identity("generated");
    let public = origin("public");
    let private = private_identity("private");
    let old = publication_store_summary(&[1]);
    let stale = publication_store_summary(&[1, 3]);
    let widened = publication_store_summary(&[1, 2]);
    let mut hir = HirModule::new();
    hir.generated_call_summaries
        .insert(generated.clone(), old.clone());
    hir.imported_call_summaries
        .insert(public.clone(), old.clone());
    hir.module_private_call_summaries
        .insert(private.clone(), stale.clone());
    let error = install_convergence_summaries(
        &mut hir,
        &[(generated.clone(), widened.clone())],
        &[(public.clone(), widened.clone())],
        &[(private.clone(), widened)],
    )
    .expect_err("a stale private input cannot drop one of its retained stores");
    assert!(error.message.contains("typed call postconditions narrowed"));
    assert_eq!(hir.generated_call_summaries[&generated], old);
    assert_eq!(hir.imported_call_summaries[&public], old);
    assert_eq!(hir.module_private_call_summaries[&private], stale);

    hir.module_private_call_summaries
        .insert(private.clone(), old);
    let widened = publication_store_summary(&[1, 2]);
    let changes = install_convergence_summaries(
        &mut hir,
        &[(generated.clone(), widened.clone())],
        &[(public.clone(), widened.clone())],
        &[(private.clone(), widened.clone())],
    )
    .unwrap();
    assert!(changes.allocations_changed());
    assert_eq!(hir.generated_call_summaries[&generated], widened);
    assert_eq!(hir.imported_call_summaries[&public], widened);
    assert_eq!(hir.module_private_call_summaries[&private], widened);
}

pub(super) fn cold_fixture_metadata(
    fixture: &PreparedHirFixture,
    hir: &HirModule,
) -> BorrowCheckReport {
    summarize_call_allocations_with_projection(
        hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        &fixture.type_projection(),
    )
    .expect("cold fixture metadata must converge")
}

pub(super) fn fixture_function(fixture: &PreparedHirFixture, name: &str) -> FunctionId {
    fixture
        .hir
        .functions
        .iter()
        .find(|function| {
            fixture.hir.side_table.resolve_function_name(
                function.id,
                &fixture.paths,
                &fixture.strings,
            ) == Some(name)
        })
        .expect("fixture function must exist")
        .id
}

#[test]
fn first_call_input_must_fit_the_destination_outcome_before_any_inputs_are_installed() {
    let fixture = PreparedHirFixture::new(
        "returns_pair {source [I32]  -> I32, [I32]:\n    return 1, source\n}\n",
    );
    let provider = fixture_function(&fixture, "returns_pair");
    let provider_contract = fixture
        .hir
        .functions
        .iter()
        .find(|function| function.id == provider)
        .unwrap()
        .return_contract
        .clone();
    let report = cold_fixture_metadata(&fixture, &fixture.hir);
    let incoming = &report.analysis.public_call_summaries[&provider];
    assert_eq!(
        incoming
            .return_alias
            .facts()
            .unwrap()
            .success
            .result_extent(),
        2
    );
    let mut pending = incoming.clone();
    pending.reset_graph_payload();

    let generated = generated_identity("generated");
    let public = origin("public");
    let private = private_identity("private");
    let target = CallTarget::ModulePrivate(private.clone());
    let old = publication_store_summary(&[1]);
    let generated_rows = [(generated.clone(), publication_store_summary(&[1, 2]))];
    let public_rows = [(public.clone(), summary())];
    let private_rows = [(private.clone(), incoming.clone())];
    let first_slot = provider_contract.ordinary().unwrap().success()[0];
    let short_contract =
        HirFunctionReturnContract::Returns(CallableReturnShape::from_slots([first_slot], None));

    for installed in [None, Some(&pending)] {
        let mut hir = HirModule::new();
        hir.generated_call_summaries
            .insert(generated.clone(), old.clone());
        if let Some(installed) = installed {
            hir.module_private_call_summaries
                .insert(private.clone(), installed.clone());
        }
        hir.call_result_contracts
            .insert(target.clone(), short_contract.clone());
        let error =
            install_convergence_summaries(&mut hir, &generated_rows, &public_rows, &private_rows)
                .expect_err("slot 1 does not exist at the destination");
        assert!(
            error
                .message
                .contains("invalid typed postcondition shape or reference")
        );
        assert_eq!(hir.generated_call_summaries[&generated], old);
        assert!(!hir.imported_call_summaries.contains_key(&public));
        assert_eq!(hir.module_private_call_summaries.get(&private), installed);

        hir.call_result_contracts
            .insert(target.clone(), provider_contract.clone());
        install_convergence_summaries(&mut hir, &generated_rows, &public_rows, &private_rows)
            .expect("the same delivery fits the two-slot declaration");
        assert_eq!(
            hir.generated_call_summaries[&generated],
            generated_rows[0].1
        );
        assert_eq!(hir.imported_call_summaries[&public], public_rows[0].1);
        assert_eq!(&hir.module_private_call_summaries[&private], incoming);
    }
}

#[test]
fn builtin_failure_call_resolution_preserves_exact_summary_bits() {
    let private = private_identity("private");
    let generated = generated_identity("generated");
    let imported = origin("imported");
    let mut escaping = summary();
    escaping.escapes_builtin_failure = true;
    let mut hir = HirModule::new();
    install_convergence_summaries(
        &mut hir,
        &[(generated.clone(), escaping.clone())],
        &[(imported.clone(), escaping.clone())],
        &[(private.clone(), escaping.clone())],
    )
    .unwrap();
    let report = report([(FunctionId(0), escaping)]);

    for target in [
        CallTarget::Local(FunctionId(0)),
        CallTarget::CrossModule(imported),
        CallTarget::ModulePrivate(private),
        CallTarget::Generated(Box::new(generated)),
    ] {
        assert_eq!(retained_call_failure(&hir, &report, &target), Some(true));
    }
    let missing_local = CallTarget::Local(FunctionId(1));
    assert_compiler_bug(
        CompilerStage::ProjectBuildAssembly,
        "implicit builtin failure contributor has no exact call summary for Local(FunctionId(1))",
        || {
            require_call_failure(
                &missing_local,
                retained_call_failure(&hir, &report, &missing_local),
            )
        },
    );
    let missing_generated = CallTarget::Generated(Box::new(generated_identity("missing")));
    assert_compiler_bug(
        CompilerStage::ProjectBuildAssembly,
        &format!(
            "implicit builtin failure contributor has no exact call summary for {missing_generated:?}"
        ),
        || {
            require_call_failure(
                &missing_generated,
                retained_call_failure(&hir, &report, &missing_generated),
            )
        },
    );
}

#[test]
fn convergence_callers_queue_reaches_generated_cycle_without_duplicate_entries() {
    let generated_a = generated_identity("generated_a");
    let generated_b = generated_identity("generated_b");
    let base_facts = link_facts_for_calls(Vec::new());
    let generated_a_facts =
        link_facts_for_calls(vec![CallTarget::Generated(Box::new(generated_b.clone()))]);
    let generated_b_facts =
        link_facts_for_calls(vec![CallTarget::Generated(Box::new(generated_a.clone()))]);
    let model = ConvergenceModel::from_link_facts(
        &base_facts,
        vec![
            (&generated_b, &generated_b_facts),
            (&generated_a, &generated_a_facts),
        ],
    );
    let node_a = model
        .node_id(&ConvergenceNode::Generated(Box::new(generated_a)))
        .expect("generated A should have a node");
    let node_b = model
        .node_id(&ConvergenceNode::Generated(Box::new(generated_b)))
        .expect("generated B should have a node");

    let mut queue = VecDeque::new();
    let mut queued_nodes = vec![false; model.node_count()];
    enqueue_convergence_callers(&model, node_b, &mut queue, &mut queued_nodes);
    enqueue_convergence_callers(&model, node_a, &mut queue, &mut queued_nodes);

    assert_eq!(
        queue.into_iter().collect::<Vec<_>>(),
        vec![node_a, node_b],
        "the cycle should enqueue each generated caller once"
    );
}

#[cfg(all(feature = "timers", feature = "benchmark_counters"))]
fn counter_test_module() -> crate::compiler_frontend::module_compilation::Module {
    use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
    use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
    use crate::compiler_frontend::hir::reachability::HirModuleLinkFacts;
    use crate::compiler_frontend::module_compilation::artefact::{
        ModuleCompilerMetadata, ModuleExecutable, ModuleLinkFacts,
    };
    use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
    use std::sync::Arc;

    crate::compiler_frontend::module_compilation::Module {
        executable: ModuleExecutable {
            hir: HirModule::new(),
            resource_table: ModuleResourceTable::new(),
            type_environment: TypeEnvironment::new(),
            borrow_analysis: BorrowCheckReport::default(),
            numeric_proofs:
                crate::compiler_frontend::analysis::numeric_proofs::NumericProofs::default(),
            path_table: Arc::new(
                crate::compiler_frontend::symbols::path_interner::PathInternerBuilder::new()
                    .freeze(),
            ),
        },
        link_facts: ModuleLinkFacts {
            external_package_registry: Arc::new(ExternalPackageRegistry::new()),
            external_import_candidates: Vec::new(),
            functions: HirModuleLinkFacts::default(),
        },
        metadata: ModuleCompilerMetadata {
            entry: None,
            doc_fragments: Vec::new(),
            materialisation_context: None,
        },
    }
}

#[cfg(all(feature = "timers", feature = "benchmark_counters"))]
#[test]
fn unchanged_generated_summary_counts_comparison_without_change() {
    use crate::compiler_frontend::instrumentation::{
        capture_counters_for_test, log_frontend_counters, reset_frontend_counters,
    };
    use crate::compiler_frontend::module_compilation::GeneratedFunctionSidecar;
    use crate::timing::start_benchmark_collection;

    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let _counter_capture = capture_counters_for_test();
    reset_frontend_counters();
    let timing_session = start_benchmark_collection(true).expect("timing session should start");

    let identity = generated_identity("stable");
    let stable = summary();
    let published = PublishedBoundary::with_sidecar(
        identity.clone(),
        stable.clone(),
        GeneratedFunctionSidecar::new(identity.clone(), counter_test_module()),
    );
    let mut transaction = GeneratedFunctionTransaction::new(published.view());

    assert!(
        !super::update_generated_summary(&mut transaction, &identity, stable)
            .expect("an unchanged summary comparison should succeed")
    );

    log_frontend_counters();
    let observations = timing_session.finish();
    let counter_value = |name: &str| {
        observations
            .counters
            .iter()
            .find(|counter| counter.name == name)
            .map(|counter| counter.value)
            .unwrap_or(-1.0)
    };
    assert_eq!(counter_value("convergence_summary_comparisons"), 1.0);
    assert_eq!(counter_value("convergence_summary_changes"), 0.0);
}

#[test]
fn builtin_failure_witness_writeback_priority_is_local_to_its_arithmetic_at_each_hop() {
    for earlier in [false, true] {
        for private_hop in [false, true] {
            let mut hir = base_hir(&[origin("boundary")], &[private_identity("helper")]);
            let arithmetic_span = Some(failure_witness_span(2));
            let mut helper = failure_facts(
                if private_hop {
                    HirBuiltinFailureBoundary::InferPrivate
                } else {
                    HirBuiltinFailureBoundary::ExportedNoSlot
                },
                vec![
                    HirBuiltinFailureSource::NumericOperation,
                    HirBuiltinFailureSource::CompoundWriteBack {
                        target: TypeId(8),
                        arithmetic_span,
                    },
                ],
            );
            helper.span = Some(failure_witness_span(0));
            helper.contributors[0].span = arithmetic_span;
            helper.contributors[1].span = Some(failure_witness_span(3));
            if earlier {
                let mut unrelated = failure_contributor(HirBuiltinFailureSource::NumericOperation);
                unrelated.span = Some(failure_witness_span(1));
                helper.contributors.insert(0, unrelated);
            }
            let helper_id = FunctionId(u32::from(private_hop));
            hir.function_failure_facts.insert(helper_id, helper);
            if private_hop {
                let mut boundary = failure_facts(
                    HirBuiltinFailureBoundary::ExportedNoSlot,
                    vec![HirBuiltinFailureSource::Call(CallTarget::Local(helper_id))],
                );
                boundary.span = Some(failure_witness_span(0));
                boundary.contributors[0].span = Some(failure_witness_span(4));
                hir.function_failure_facts.insert(FunctionId(0), boundary);
            } else {
                hir.function_failure_facts.insert(
                    FunctionId(1),
                    failure_facts(HirBuiltinFailureBoundary::InferPrivate, vec![]),
                );
            }
            let mut report = report((0..2).map(|index| (FunctionId(index), summary())));
            infer_builtin_failure_summaries(&hir, &mut report);
            let witness = exported_failure_witness(&hir, &report);
            assert_eq!(
                witness.origin_span,
                Some(failure_witness_span(if earlier { 1 } else { 3 }))
            );
            assert_eq!(
                witness.origin,
                if earlier {
                    ExportedFailureOrigin::Operation
                } else {
                    ExportedFailureOrigin::CompoundWriteBack {
                        rendered_target: "TypeId(8)".to_owned(),
                    }
                }
            );
            assert_eq!(witness.call_spans.len(), usize::from(private_hop));
        }
    }
}

#[test]
fn builtin_failure_witness_skipped_back_edge_keeps_writeback_origin() {
    // WHAT: the recursive call precedes one compound update's arithmetic and matching
    //       write-back in source order.
    // WHY: skipping the back-edge must reapply the write-back policy instead of walking
    //      the remainder in raw order (which would report the arithmetic as Operation).
    let mut hir = base_hir(&[origin("boundary")], &[private_identity("recursive")]);
    let mut boundary = failure_facts(
        HirBuiltinFailureBoundary::ExportedNoSlot,
        vec![HirBuiltinFailureSource::Call(CallTarget::Local(
            FunctionId(1),
        ))],
    );
    boundary.span = Some(failure_witness_span(0));
    boundary.contributors[0].span = Some(failure_witness_span(2));
    hir.function_failure_facts.insert(FunctionId(0), boundary);
    let arithmetic_span = Some(failure_witness_span(3));
    let mut recursive = failure_facts(
        HirBuiltinFailureBoundary::InferPrivate,
        vec![
            HirBuiltinFailureSource::Call(CallTarget::Local(FunctionId(1))),
            HirBuiltinFailureSource::NumericOperation,
            HirBuiltinFailureSource::CompoundWriteBack {
                target: TypeId(8),
                arithmetic_span,
            },
        ],
    );
    recursive.contributors[0].span = Some(failure_witness_span(5));
    recursive.contributors[1].span = arithmetic_span;
    recursive.contributors[2].span = Some(failure_witness_span(6));
    hir.function_failure_facts.insert(FunctionId(1), recursive);
    let mut report = report((0..2).map(|index| (FunctionId(index), summary())));
    infer_builtin_failure_summaries(&hir, &mut report);

    let witness = exported_failure_witness(&hir, &report);
    assert_eq!(witness.call_spans, vec![Some(failure_witness_span(2))]);
    assert_eq!(witness.origin_span, Some(failure_witness_span(6)));
    assert_eq!(
        witness.origin,
        ExportedFailureOrigin::CompoundWriteBack {
            rendered_target: "TypeId(8)".to_owned(),
        }
    );
    assert_eq!(witness.elided_call_hops, 0);
}
// `builtin_failure_witness_keeps_three_calls_and_origin_after_elided_middle_hops`
// above owns the exact synthetic witness assertions (ordered call spans, origin
// span, and elided count). Determinism over real source lives with
// the frontend pipeline owner in
// `src/build_system/tests/compile_project_frontend_tests/package_materialisation_tests.rs`
// (`exported_private_chain_witness_rendering_is_stable_across_repeated_compilation`),
// which compiles real Moth source through the real pipeline and the real terse
// renderer; the synthetic harness here cannot vary declaration order or workers
// (its `Local`-call branch never reads `function_ids_by_private_origin`, and
// semantic jobs stay serial).

#[test]
fn reachable_generated_sidecars_follow_final_live_call_edges() {
    let alpha = generated_identity("alpha");
    let beta = generated_identity("beta");
    let orphan = generated_identity("orphan");
    let base_facts = link_facts_for_calls(vec![CallTarget::Generated(Box::new(alpha.clone()))]);
    let alpha_facts = link_facts_for_calls(vec![CallTarget::Generated(Box::new(beta.clone()))]);
    let beta_facts = link_facts_for_calls(vec![CallTarget::Generated(Box::new(alpha.clone()))]);
    let orphan_facts = link_facts_for_calls(vec![CallTarget::Generated(Box::new(
        generated_identity("orphan_child"),
    ))]);
    let known = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(known.view());
    let request = |identity: GeneratedFunctionIdentity, display_name: &str| GeneratedRequestFacts {
        identity,
        display_name: display_name.to_owned(),
        call_span: None,
    };
    let request_ids = transaction.register_requests([
        request(alpha.clone(), "alpha"),
        request(beta.clone(), "beta"),
        request(orphan.clone(), "orphan"),
    ]);

    for request_id in request_ids {
        let identity = transaction.identity(request_id).clone();
        assert_eq!(
            transaction.enter(request_id),
            GeneratedRequestEntry::Materialise
        );
        let mut sidecar = test_sidecar(identity.clone(), summary());
        sidecar.module.link_facts.functions = if identity == alpha {
            alpha_facts.clone()
        } else if identity == beta {
            beta_facts.clone()
        } else {
            orphan_facts.clone()
        };
        sidecar.module.executable.hir.expressions.freeze();
        transaction.complete(request_id, summary(), sidecar, Default::default());
    }

    let reachable =
        reachable_generated_sidecars(&base_facts, &mut transaction, None, |_, _, _| Ok(()))
            .expect("valid executable reachability")
            .all;
    assert_eq!(
        reachable,
        FxHashSet::from_iter([alpha.clone(), beta.clone()])
    );

    let mut hir = HirModule::new();
    let expected_summary = summary();
    hir.generated_call_summaries
        .insert(alpha.clone(), expected_summary.clone());
    hir.generated_call_summaries
        .insert(orphan.clone(), expected_summary);
    retain_live_call_summaries(&mut hir, &base_facts);
    assert_eq!(hir.generated_call_summaries.len(), 1);
    assert!(hir.generated_call_summaries.contains_key(&alpha));

    transaction.retain_reachable_sidecars(&reachable);
    assert_compiler_bug(
        CompilerStage::ProjectBuildAssembly,
        &format!("Generated transaction cannot find sidecar {orphan:?}"),
        || transaction.sidecar_mut(&orphan),
    );
    let (delta, warnings) = transaction.finish();
    assert_eq!(delta.records().len(), 2);
    assert_eq!(warnings.len(), 2);
}

fn compile_owned_service_fixture(
    source: &str,
    single_file: bool,
    external_sources: &[(&str, &str)],
) -> (
    CompilationOutcome<ProjectFrontendCompilation>,
    BoundaryAccumulator,
) {
    let directory = tempfile::tempdir().expect("the service fixture directory should exist");
    let source_root = directory.path().join("src");
    fs::create_dir_all(&source_root).expect("the service source root should exist");
    let source_path = source_root.join("@entry.moth");
    fs::write(&source_path, source).expect("the retained-fact fixture should be written");
    fs::write(
        directory.path().join("@config.moth"),
        "[in project_name:release]\n[in entry_root:src]\n",
    )
    .expect("the directory fixture config should be written");
    for (path, contents) in external_sources {
        let path = source_root.join(path);
        fs::create_dir_all(path.parent().expect("the fixture has a source root"))
            .expect("the fixture's module directory should exist");
        fs::write(path, contents).expect("the external service fixture should be written");
    }
    let entry = if single_file {
        source_path.clone()
    } else {
        directory.path().to_path_buf()
    };
    let mut config = Config::new(entry);
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(StringTable::new());
    let mut surface = BuilderSurface::with_mandatory_core();
    if !external_sources.is_empty() {
        surface
            .external_import_providers
            .register(std::sync::Arc::new(JsExternalImportProvider::new()));
    }
    let frontend = compile_project_frontend(
        &mut config,
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut surface,
        &mut warning_owner,
    )
    .expect("the canonical service should return its complete retained-fact outcome");
    fs::write(&source_path, "no semantic source remains\n")
        .expect("the original source should be replaced");
    (frontend, warning_owner)
}

#[test]
fn completed_service_settles_selected_handler_failure_routes() {
    const COMPUTATION: &str = "
T = {}
identity {value T  -> T:
    return value
}

compute_scaled_identity {value T, factor I32  -> T:
    computed = factor * 2
    return value
}
";
    for (protected, consumer, escapes) in [
        ("identity(value)", "helper(value)", false),
        (
            "compute_scaled_identity(value, value)",
            "helper(value) catch then 0",
            true,
        ),
    ] {
        let source = format!(
            "{COMPUTATION}
helper {{value I32  -> I32:
    comparison = {protected} is identity(value) catch {{
        doubled = value * 2
        then doubled is 0
    }}
    return value
}}

inspect {{value I32  -> I32:
    return {consumer}
}}

$runtime
[:[inspect(3)]]
"
        );
        let (outcome, _) = compile_owned_service_fixture(&source, true, &[]);
        let frontend = match outcome {
            CompilationOutcome::Success { value, .. } => value,
            CompilationOutcome::Diagnosed(reports) => {
                panic!("the selected handler fixture should compile for {protected}: {reports:?}");
            }
        };
        let module = frontend
            .project
            .successful_artefacts_in_module_id_order()
            .next()
            .expect("fixture owns a base module");
        let executable = &module.module.executable;
        let hir = &executable.hir;
        let helper = hir
            .function_ids_by_private_origin
            .iter()
            .find(|(origin, _)| origin.defining_name() == "helper")
            .map(|(_, id)| *id)
            .expect("helper stays reachable");
        let function = hir
            .functions
            .iter()
            .find(|function| function.id == helper)
            .unwrap();
        assert_eq!(
            function
                .return_contract
                .ordinary()
                .unwrap()
                .error()
                .is_some(),
            escapes
        );
        assert_eq!(
            executable.borrow_analysis.analysis.public_call_summaries[&helper]
                .escapes_builtin_failure,
            escapes
        );
        let facts = &hir.function_failure_facts[&helper];
        assert!(facts.predicates.is_empty());
        assert_eq!(
            facts
                .contributors
                .iter()
                .any(|row| matches!(row.source, HirBuiltinFailureSource::NumericOperation)),
            escapes
        );
        let reachable = collect_reachability_from_function_link_facts(
            &module.module.link_facts.functions,
            &[helper],
        )
        .expect("the completed link facts should select the helper");
        if escapes {
            let [numeric] = reachable.reachable_numeric_ops.as_slice() else {
                panic!("the live handler should emit its one checked operation");
            };
            assert_eq!(numeric.delivery, ReachableNumericDelivery::Invoke);
        } else {
            assert!(
                reachable.reachable_numeric_ops.is_empty(),
                "the dormant handler should emit no numeric operation for the target to validate"
            );
        }
    }
}

fn assert_final_allocation_facts_match_cold(
    frontend: &ProjectFrontendCompilation,
    strings: &StringTable,
) {
    let modules: Vec<_> = frontend.project.successful_module_views().collect();
    let base = &modules[0].executable;
    assert_eq!(
        frontend
            .project
            .successful_artefacts_in_module_id_order()
            .count(),
        1,
        "the cold oracle checks one base and its generated sidecars"
    );
    let table = &base.path_table;
    // All the fixture's executable views share the published path domain.
    let mut paths = PathInternerFork::empty();
    for index in 1..table.len() {
        let path = PathId::try_from_index(index).unwrap();
        assert_eq!(
            paths.try_intern_child(table.parent(path).unwrap(), table.component(path).unwrap()),
            Some(path)
        );
    }

    // Base convergence projects against the declaring arena, which has the private nominal
    // registrations. Sidecar convergence projects against each sidecar's executable types.
    let declaring_types = base
        .borrow_analysis
        .declaring_types_for_cold_check
        .as_ref()
        .expect("base compilation retains its declaring types for the cold oracle");
    let projections: Vec<_> = modules
        .iter()
        .enumerate()
        .map(|(index, module)| {
            registered_type_projection(
                if index == 0 {
                    declaring_types
                } else {
                    &module.executable.type_environment
                },
                &module.link_facts.external_package_registry,
            )
        })
        .collect();

    let mut hirs: Vec<_> = modules
        .iter()
        .map(|module| module.executable.hir.clone())
        .collect();
    let generated_roots: FxHashMap<_, _> = hirs
        .iter()
        .enumerate()
        .flat_map(|(index, hir)| {
            hir.function_ids_by_generated
                .iter()
                .map(move |(identity, &id)| (identity.clone(), (index, id)))
        })
        .collect();
    let mut allocations: Vec<FxHashMap<_, _>> = hirs
        .iter()
        .map(|hir| {
            hir.functions
                .iter()
                .map(|function| (function.id, FunctionReturnAliasSummary::Pending))
                .collect()
        })
        .collect();
    // Full rounds over final HIR, independent of the production dirty queue. Replace only
    // active allocation inputs; declaration contracts and true provider leaves remain exact.
    let mut converged = false;
    for _ in 0..16 {
        let next: Vec<_> = modules
            .iter()
            .zip(&mut hirs)
            .zip(&projections)
            .map(|((module, hir), projection)| {
                for (identity, summary) in &mut hir.imported_call_summaries {
                    if let Some(id) = base.hir.function_ids_by_origin.get(identity) {
                        summary.return_alias.clone_from(&allocations[0][id]);
                    }
                }
                for (identity, summary) in &mut hir.module_private_call_summaries {
                    if let Some(id) = base.hir.function_ids_by_private_origin.get(identity) {
                        summary.return_alias.clone_from(&allocations[0][id]);
                    }
                }
                for (identity, summary) in &mut hir.generated_call_summaries {
                    if let Some(&(index, id)) = generated_roots.get(identity) {
                        summary.return_alias.clone_from(&allocations[index][&id]);
                    }
                }
                summarize_call_allocations_with_projection(
                    hir,
                    &module.executable.type_environment,
                    &module.link_facts.external_package_registry,
                    &paths,
                    strings,
                    projection,
                )
                .expect("local allocation facts must converge from scratch on final HIR")
                .analysis
                .public_call_summaries
                .into_iter()
                .map(|(id, summary)| (id, summary.return_alias))
                .collect()
            })
            .collect();
        if next == allocations {
            converged = true;
            break;
        }
        allocations = next;
    }
    assert!(
        converged,
        "cold base and generated allocations did not stabilize"
    );

    for ((module, cold), projection) in modules.iter().copied().zip(allocations).zip(&projections) {
        let executable = &module.executable;
        let hir = &executable.hir;
        // Mutation effects need validated transfer. Recompute with final exact nonlocal inputs
        // rather than validating against the deliberately incomplete intermediate rounds above.
        let exact = check_borrows_with_projection_for_test(
            hir,
            &executable.type_environment,
            &module.link_facts.external_package_registry,
            &paths,
            strings,
            projection,
        )
        .expect("published HIR must independently pass borrow validation");
        let published = &executable.borrow_analysis.analysis.public_call_summaries;
        assert_eq!(cold.len(), hir.functions.len());
        assert_eq!(published.len(), hir.functions.len());
        for function in &hir.functions {
            let name = hir
                .side_table
                .function_name_path(function.id)
                .and_then(|path| paths.component(path))
                .map(|name| strings.resolve(name));
            let published = &published[&function.id];
            assert_eq!(
                published.return_alias, cold[&function.id],
                "published allocation facts differ from a cold pass for {name:?}"
            );
            let exact = &exact.analysis.public_call_summaries[&function.id];
            assert_eq!(
                published.return_alias, exact.return_alias,
                "published allocation facts differ with final installed inputs for {name:?}"
            );
            assert_eq!(published.parameters.len(), exact.parameters.len());
            for (index, (published, exact)) in published
                .parameters
                .iter()
                .zip(&exact.parameters)
                .enumerate()
            {
                assert_eq!(
                    published.mutation, exact.mutation,
                    "published mutation differs from a cold pass for parameter {index} of {name:?}"
                );
            }
        }
    }
}

#[test]
fn entry_and_routed_catch_metadata_do_not_requeue_allocation_extraction() {
    const SOURCE: &str = r#"sample {ready Bool  -> I32, Error!:
    if ready {
        return 1
    }
    return! Error("not ready")
}
result = sample(true) catch then 0
$runtime
[:[result]]
"#;
    let (frontend, _) = compile_owned_service_fixture(SOURCE, true, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = frontend
    else {
        panic!("infallible entry fixture should compile");
    };
    let (executable, entry) = frontend
        .successful_module_views()
        .find_map(|module| {
            let hir = &module.executable.hir;
            let start = hir.start_function?;
            let entry = hir.functions.iter().find(|function| function.id == start)?;
            Some((&module.executable, entry))
        })
        .expect("the fixture must publish an entry");
    assert!(entry.return_contract.ordinary().unwrap().error().is_none());
    assert!(
        executable.hir.blocks.iter().any(|block| matches!(
            &block.terminator,
            HirTerminator::Invoke {
                operation: HirFallibleOperation::Call {
                    target: CallTarget::Local(_),
                    ..
                },
                ..
            }
        )),
        "the typed catch keeps its already-routed call"
    );
    for function in &executable.hir.functions {
        assert_eq!(
            executable.borrow_analysis.metadata.visit_count(function.id),
            1
        );
    }
}

#[test]
fn fixed_numeric_range_fixture_converges_through_live_and_backedge_replay() {
    const SOURCE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/cases/fixed_numeric_range_runtime/input/@entry.moth",
    ));
    let (outcome, warnings) = compile_owned_service_fixture(SOURCE, false, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = outcome
    else {
        panic!("fixed numeric ranges must complete the production frontend");
    };
    assert!(frontend.successful_module_views().any(|module| {
        let hir = &module.executable.hir;
        hir.start_function
            .is_some_and(|entry| hir.functions.iter().any(|function| function.id == entry))
    }));
    assert_final_allocation_facts_match_cold(&frontend, warnings.string_table());
}

#[test]
fn forward_ordered_base_sidecar_chain_extracts_without_revisits() {
    const SOURCE: &str = "top {value I32  -> I32:\n    return middle(\"tag\", value)\n}\n\
        T = {}\n\
        middle {tag T, value I32  -> I32:\n    return leaf(value)\n}\n\
        leaf {value I32  -> I32:\n    return value\n}\n\
        $runtime\n[:[top(7)]]\n";
    let (outcome, _) = compile_owned_service_fixture(SOURCE, false, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = outcome
    else {
        panic!("the forward-ordered caller chain must compile");
    };
    let base = frontend.project.successful_module_views().next().unwrap();
    let sidecar = frontend.project.generated.sidecars().next().unwrap();
    assert_eq!(sidecar.identity.declaration().defining_name(), "middle");
    let private_id = |name| {
        base.executable
            .hir
            .function_ids_by_private_origin
            .iter()
            .find(|(identity, _)| identity.defining_name() == name)
            .map(|(_, &id)| id)
            .unwrap()
    };
    let top = private_id("top");
    let leaf = private_id("leaf");
    let root = sidecar.module.executable.hir.function_ids_by_generated[&sidecar.identity];
    let position = |id| {
        base.executable
            .hir
            .functions
            .iter()
            .position(|function| function.id == id)
            .unwrap()
    };
    assert!(position(top) < position(leaf));
    assert!(
        base.link_facts.functions.direct_call_edges().any(|(caller, target)| {
            caller == top && matches!(target, CallTarget::Generated(identity) if *identity == sidecar.identity)
        })
    );
    assert!(
        sidecar
            .module
            .link_facts
            .functions
            .direct_call_edges()
            .any(|(caller, target)| {
                caller == root
                    && matches!(target, CallTarget::ModulePrivate(identity)
                if base.executable.hir.function_ids_by_private_origin.get(&identity) == Some(&leaf))
            })
    );

    let mut extractions = 0;
    let mut revisits = 0;
    for executable in [&base.executable, &sidecar.module.executable] {
        for function in &executable.hir.functions {
            let visits = executable.borrow_analysis.metadata.visit_count(function.id);
            extractions += usize::from(visits != 0);
            revisits += visits.saturating_sub(1);
        }
    }
    assert_eq!(
        extractions,
        base.executable.hir.functions.len() + sidecar.module.executable.hir.functions.len()
    );
    assert_eq!(
        revisits, 0,
        "acyclic callers must wait for their pending callees"
    );
}

#[test]
fn module_and_single_file_results_reconverge_recursive_failure_facts_after_service_exit() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const SOURCE: &str = "helper {value I32, ready Bool  -> I32:\n\
        if ready {\n        return helper(value, ready)\n    }\n    return value * 2\n}\n\
        last {value I32, ready Bool  -> I32:\n    return helper(value, ready)\n}\n\
        inner {value I32, ready Bool  -> I32:\n    return last(value, ready)\n}\n\
        middle {value I32, ready Bool  -> I32:\n    return inner(value, ready)\n}\n\
        outer {value I32, ready Bool  -> I32:\n    return middle(value, ready)\n}\n\
        T = {}\n\
        forward {marker T, value I32, ready Bool  -> I32:\n\
            return outer(value, ready)\n}\n\
        Failure = ( message String )\n\
        message {value T  -> T:\n    return value\n}\n\
        check {value String :\n    assert(true, message(value))\n}\n\
        operand {value T  -> T:\n    return value\n}\n\
        load {value I32  -> I32, Failure!:\n    return value\n}\n\
        recover {value I32  -> I32:\n\
            return load(operand(value)) catch |failure| then 0\n}\n\
        check(\"safe\")\n\
        recovered = recover(1)\n\
        result = forward(1, recovered, false) catch then 0\n$runtime\n[: result=[result]]\n";

    for single_file in [false, true] {
        let (frontend, warning_owner) = compile_owned_service_fixture(SOURCE, single_file, &[]);
        let CompilationOutcome::Success {
            value: frontend, ..
        } = frontend
        else {
            panic!("the completed service fixture should produce a successful outcome");
        };

        let modules = frontend
            .project
            .successful_artefacts_in_module_id_order()
            .map(|artefact| &artefact.module)
            .collect::<Vec<_>>();
        assert_eq!(modules.len(), 1);
        let base = &modules[0].executable.hir;
        let helper = base
            .function_ids_by_private_origin
            .iter()
            .find(|(identity, _)| identity.defining_name() == "helper")
            .map(|(_, function)| *function)
            .expect("the base module retains its recursive helper identity");
        let facts = &base.function_failure_facts[&helper];
        assert_eq!(facts.contributors.len(), 2);
        assert!(matches!(
            facts.contributors[0].source,
            HirBuiltinFailureSource::Call(CallTarget::Local(function)) if function == helper
        ));
        assert!(matches!(
            facts.contributors[1].source,
            HirBuiltinFailureSource::NumericOperation
        ));
        assert_eq!(facts.contributors[1].codes, [BuiltinErrorCode::IntOverflow]);
        let recursive_span = facts.contributors[0]
            .span
            .expect("the retained recursive call has an authored span");
        let origin_span = facts.contributors[1]
            .span
            .expect("the retained arithmetic origin has an authored span");
        let recursive_range = recursive_span
            .resolve_with(ExtendedSpanBuilder::new().resolver_for(recursive_span.source()));
        let origin_range =
            origin_span.resolve_with(ExtendedSpanBuilder::new().resolver_for(origin_span.source()));
        assert!(recursive_range.start() < origin_range.start());
        assert_eq!(
            &SOURCE[origin_range.start() as usize..origin_range.end() as usize],
            "*"
        );

        // Fresh false failure bits force the owned semantic facts to establish the recursive
        // fixed point again. Neither preparation, AST nor TIR is available after the service.
        let mut base_report = report(
            base.functions
                .iter()
                .map(|function| (function.id, summary())),
        );
        infer_builtin_failure_summaries(base, &mut base_report);
        assert!(base_report.analysis.public_call_summaries[&helper].escapes_builtin_failure);
        let named_base_function = |name: &str| {
            base.function_ids_by_private_origin
                .iter()
                .find(|(identity, _)| identity.defining_name() == name)
                .map(|(_, function)| *function)
                .unwrap_or_else(|| panic!("the owned base module retains {name}"))
        };
        let outer = named_base_function("outer");
        let witness = builtin_failure_witness(
            base,
            &base_report,
            outer,
            &base.function_failure_facts[&outer].contributors[0],
        );
        assert_eq!(
            witness.call_spans,
            ["outer", "middle", "inner"].map(|name| base.function_failure_facts
                [&named_base_function(name)]
                .contributors[0]
                .span)
        );
        assert_eq!(witness.origin_span, Some(origin_span));
        assert_eq!(witness.elided_call_hops, 1);
        assert!(!witness.call_spans.contains(&Some(recursive_span)));

        let check = named_base_function("check");
        assert!(!base_report.analysis.public_call_summaries[&check].escapes_builtin_failure);
        assert!(builtin_failure_diagnostic(base, &base_report, check).is_none());
        assert!(
            !modules[0]
                .link_facts
                .functions
                .direct_call_targets()
                .any(|target| {
                    matches!(target, CallTarget::Generated(identity)
                if identity.declaration().defining_name() == "message")
                })
        );
        let recover = named_base_function("recover");
        assert!(!base_report.analysis.public_call_summaries[&recover].escapes_builtin_failure);
        assert!(builtin_failure_diagnostic(base, &base_report, recover).is_none());
        let load = named_base_function("load");
        let custom_type = base
            .functions
            .iter()
            .find(|function| function.id == load)
            .expect("the typed producer survives the service")
            .return_contract
            .ordinary()
            .expect("load fixture is ordinary")
            .error()
            .expect("load retains its custom failure channel");
        let diagnostic = type_mismatch(
            custom_type,
            custom_type,
            TypeMismatchContext::Assignment,
            None,
        );
        let prepared = PreparedDiagnosticBatch::capture_from_bag(
            DiagnosticBag::from(diagnostic),
            warning_owner.string_table().clone(),
            Some(&modules[0].executable.type_environment),
            Some(std::sync::Arc::clone(&modules[0].executable.path_table)),
        );
        let mut accumulator = BoundaryAccumulator::new();
        accumulator.append_prepared(prepared, None);
        let result: CompilationResult<()> = accumulator
            .finish(InstallMode::Frozen)
            .map(CompilationOutcome::Diagnosed);
        let Ok(CompilationOutcome::Diagnosed(reports)) = result else {
            panic!("the captured type mismatch should produce a diagnosed result");
        };
        let (diagnostic_report, view) = reports.iter().next().expect("captured custom type");
        let type_mismatch = view
            .family_view::<TypeMismatchView>()
            .expect("the diagnostic must retain type-mismatch facts");
        let type_context = DiagnosticRenderContext::for_report(diagnostic_report);
        assert_eq!(
            view.types().display_for_render(
                type_mismatch.expected,
                type_context.string_table,
                type_context.path_table(),
            ),
            "Failure"
        );
        let (typed_span, failure_block, error_local) = base
            .blocks
            .iter()
            .find_map(|block| match &block.terminator {
                HirTerminator::Invoke {
                    span,
                    operation:
                        HirFallibleOperation::Call {
                            target: CallTarget::Local(function),
                            ..
                        },
                    failure,
                    error_result,
                    ..
                } if *function == load => Some((
                    span.expect("the typed producer retains its authored site"),
                    *failure,
                    *error_result,
                )),
                _ => None,
            })
            .expect("the lawful custom catch retains load's routed typed error edge");
        let typed_range =
            typed_span.resolve_with(ExtendedSpanBuilder::new().resolver_for(typed_span.source()));
        assert_eq!(
            typed_range.start() as usize,
            SOURCE
                .find("load(operand(value))")
                .expect("the fixture contains one typed producer")
        );
        let error = base
            .blocks
            .iter()
            .flat_map(|block| &block.locals)
            .find(|local| local.id == error_local)
            .expect("the typed failure edge retains its error local");
        assert_eq!(error.ty, custom_type);
        let private_span = base
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .find_map(|statement| match &statement.kind {
                HirStatementKind::Call {
                    target: CallTarget::Generated(identity),
                    ..
                } if identity.declaration().defining_name() == "operand" => statement.span,
                _ => None,
            })
            .expect("the infallible protected operand remains a plain native call");
        let private_range = private_span
            .resolve_with(ExtendedSpanBuilder::new().resolver_for(private_span.source()));
        assert_eq!(
            private_range.start() as usize,
            SOURCE
                .find("operand(value)")
                .expect("the fixture contains one protected private call")
        );
        assert_ne!(private_span, typed_span);
        let fallback_start = SOURCE
            .find("catch |failure| then 0")
            .expect("the fixture contains one authored custom handler")
            + "catch |failure| then ".len();
        let mut handler_block = failure_block;
        let mut visited = FxHashSet::default();
        let handler_span = loop {
            assert!(
                visited.insert(handler_block),
                "the fallback route must not loop"
            );
            let block = base
                .blocks
                .iter()
                .find(|block| block.id == handler_block)
                .expect("the typed error route retains each target block");
            let fallback = block.statements.iter().find_map(|statement| {
                let HirStatementKind::Write { value, .. } = statement.kind else {
                    return None;
                };
                let span = base.expressions.expression(value).span?;
                let range =
                    span.resolve_with(ExtendedSpanBuilder::new().resolver_for(span.source()));
                (range.start() as usize == fallback_start).then_some(span)
            });
            if let Some(span) = fallback {
                break span;
            }
            let HirTerminator::Jump { target, .. } = block.terminator else {
                panic!("the custom failure route must reach its authored fallback");
            };
            handler_block = target;
        };
        assert_ne!(handler_span, typed_span);
        assert_ne!(handler_span, private_span);

        let sidecars = frontend.project.generated.sidecars().collect::<Vec<_>>();
        assert_eq!(sidecars.len(), 2);
        assert!(
            !sidecars
                .iter()
                .any(|sidecar| { sidecar.identity.declaration().defining_name() == "message" })
        );
        let operand = sidecars
            .iter()
            .find(|sidecar| sidecar.identity.declaration().defining_name() == "operand")
            .expect("the protected generic operand has completed concrete work");
        let operand_root =
            operand.module.executable.hir.function_ids_by_generated[&operand.identity];
        assert!(
            !operand
                .module
                .executable
                .borrow_analysis
                .analysis
                .public_call_summaries[&operand_root]
                .escapes_builtin_failure
        );
        assert!(
            operand
                .module
                .executable
                .hir
                .functions
                .iter()
                .find(|function| function.id == operand_root)
                .expect("the concrete operand retains its native contract")
                .return_contract
                .ordinary()
                .expect("operand fixture is ordinary")
                .error()
                .is_none()
        );
        let sidecar = sidecars
            .iter()
            .find(|sidecar| sidecar.identity.declaration().defining_name() == "forward")
            .expect("the private recursive forwarding request completed");
        assert_eq!(
            sidecar.identity.type_arguments(),
            [CanonicalTypeIdentity::Builtin(
                CanonicalBuiltinType::FixedScalar(FixedScalar::I32,)
            )]
        );
        let generated = &sidecar.module.executable.hir;
        let root = generated.function_ids_by_generated[&sidecar.identity];
        let generated_facts = &generated.function_failure_facts[&root];
        assert_eq!(generated_facts.contributors.len(), 1);
        assert!(matches!(
            &generated_facts.contributors[0].source,
            HirBuiltinFailureSource::Call(CallTarget::ModulePrivate(identity))
                if identity.defining_name() == "outer"
        ));
        let mut generated_report = report(
            generated
                .functions
                .iter()
                .map(|function| (function.id, summary())),
        );
        infer_builtin_failure_summaries(generated, &mut generated_report);
        assert!(generated_report.analysis.public_call_summaries[&root].escapes_builtin_failure);
        assert!(
            sidecar
                .module
                .executable
                .borrow_analysis
                .analysis
                .public_call_summaries[&root]
                .escapes_builtin_failure
        );
        let error_type = generated
            .functions
            .iter()
            .find(|function| function.id == root)
            .expect("the generated root remains executable")
            .return_contract
            .ordinary()
            .expect("generated root fixture is ordinary")
            .error()
            .expect("the generated private lane returns builtin failure");
        assert_eq!(
            sidecar
                .module
                .executable
                .type_environment
                .canonical_identity_for_type_id(error_type),
            Some(&CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error))
        );
    }
}

#[test]
fn materialised_generic_sidecar_projects_constraint_boundaries_and_fast_evidence() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const SOURCE: &str = "\
T = {}
$fast_math
probe {must NOT_FAIL, value T  -> U8:
    must NOT_USE_FAST_MATH
    marker I32 = 1
    return 200 + 56
}
result = probe(1)
$runtime
[: result=[result]]
";
    let (frontend, _) = compile_owned_service_fixture(SOURCE, true, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = frontend
    else {
        panic!("the materialised generic fixture should compile successfully");
    };

    let mut materialised_facts = None;
    for module in frontend.project.successful_module_views() {
        let hir = &module.executable.hir;
        for function in &hir.functions {
            let Some(facts) = hir.function_failure_facts.get(&function.id) else {
                continue;
            };
            if facts.constraint.fast_use.is_empty() {
                continue;
            }
            materialised_facts = Some(facts);
        }
    }
    let facts = materialised_facts
        .expect("the materialised instance sidecar should carry the generic body's fast evidence");
    let crate::compiler_frontend::hir::failure_facts::HirFastUseProvenance::AuthoredArithmetic =
        facts.constraint.fast_use[0].provenance
    else {
        panic!(
            "the folded addition should project as authored arithmetic, got {:?}",
            facts.constraint.fast_use
        );
    };
    assert!(
        facts
            .constraint
            .boundaries
            .iter()
            .any(|boundary| boundary.statement.is_none()
                && boundary
                    .required
                    .span(ExecutionConstraint::NotFail)
                    .is_some()),
        "the materialised function keeps its head constraint: {:?}",
        facts.constraint.boundaries
    );
    assert!(
        facts
            .constraint
            .boundaries
            .iter()
            .any(|boundary| boundary.statement.is_some()
                && boundary
                    .required
                    .span(ExecutionConstraint::NotUseFastMath)
                    .is_some()),
        "the materialised statement keeps its own constraint: {:?}",
        facts.constraint.boundaries
    );
}

const CONVERSION_EFFECT_SOURCE: &str = "
Item = {}
Selected = {}
Box of Item = (item Item, factor I32)

compute {item Selected, factor I32 -> Selected:
    if factor * 2 is 0 { return item }
    return item
}

to_string {this Box of Item -> Item:
    return compute(this.item, this.factor)
}
";

#[test]
fn selected_generic_guarantee_checks_uninvoked_methods_without_publishing_proof_code() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (body, invoke, reject) in [
        ("", false, false),
        ("assert(amount > 0)", false, true),
        ("", true, false),
    ] {
        let result = if invoke { "item.read()" } else { "42" };
        let source = format!(
            r#"
READS = {{
    read {{must NOT_FAIL, This -> I32}},
}}
Item = {{}}
Readable = READS
Box of Item = (label Item, value I32)
helper {{label Item, amount I32 -> I32:
    {body}
    return amount
}}
read {{this Box of Item -> I32:
    return helper(this.label, this.value)
}}
inspect {{item Readable -> I32:
    return {result}
}}
box Box of String = Box("local", 7)
answer = inspect(box)
"#
        );
        let (outcome, _) = compile_owned_service_fixture(&source, true, &[]);
        match outcome {
            CompilationOutcome::Success { value, .. } => {
                assert!(
                    !reject,
                    "the uncalled method's nested trap still violates its limit"
                );
                let mut names = value
                    .project
                    .generated
                    .sidecars()
                    .map(|body| body.identity.declaration().defining_name())
                    .collect::<Vec<_>>();
                let mut expected = vec!["inspect"];
                if invoke {
                    expected.extend(["read", "helper"]);
                }
                names.sort_unstable();
                expected.sort_unstable();
                assert_eq!(names, expected, "only actual calls may publish code");
            }
            CompilationOutcome::Diagnosed(reports) => {
                assert!(reject, "valid selected method: {reports:?}");
                assert_eq!(reports.counts().errors, 1);
                let (_, diagnostic) = reports
                    .iter_severity(DiagnosticSeverity::Error)
                    .next()
                    .unwrap();
                assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0091");
                assert_eq!(
                    diagnostic.reason_key(),
                    Some("invalid_source_constraint.trap_assertion")
                );
            }
        }
    }
}

#[test]
fn generated_specialization_rejects_expansion_through_mutual_calls() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for active in [true, false] {
        let source = format!(
            r#"Item = {{}}
Envelope of Item = (value Item)

grow_left {{
    value Item -> I32
:
    wrapped Envelope of Item = Envelope(value)
    return grow_right(wrapped)
}}

grow_right {{
    value Item -> I32
:
    wrapped Envelope of Item = Envelope(value)
    return grow_left(wrapped)
}}

selected #= {active}

probe {{
    -> I32
:
    if selected {{
        return grow_left("seed") catch then 0
    }}
    return 0
}}

answer = probe()
"#
        );
        let (outcome, _) = compile_owned_service_fixture(&source, true, &[]);
        let CompilationOutcome::Diagnosed(reports) = outcome else {
            panic!("a changing-shape cycle must diagnose (active: {active})");
        };
        assert_eq!(reports.counts().errors, 1);
        let (report, diagnostic) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .expect("one recursion diagnostic");
        assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0057");
        assert_eq!(
            diagnostic.reason_key(),
            Some("invalid_generic_instantiation.recursive_function_instantiation")
        );
        let position = DiagnosticRenderContext::for_report(report)
            .site_position(diagnostic.primary_site())
            .expect("the expansion should retain its authored call site");
        assert_eq!(position.line.trim(), "return grow_right(wrapped)");
    }
}

#[test]
fn generated_specialization_keeps_a_finite_peeling_chain_and_deduplicates_calls() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let mut source = String::from(
        r#"@done Done
STEP = {
    step {This -> I32},
}

Next = STEP
Node of Next = (next Next)

wrap {
    next Next -> Node of Next
:
    return Node(next)
}

relay {
    value Next -> I32
:
    return value.step()
}

step {
    this Node of Next -> I32
:
    return relay(this.next)
}

node_0 = Done(42)
"#,
    );
    const WRAPPERS: usize = 32;
    for index in 1..=WRAPPERS {
        writeln!(source, "node_{index} = wrap(node_{})", index - 1)
            .expect("appending to a string cannot fail");
    }
    writeln!(
        source,
        "first = relay(node_{WRAPPERS})\nsecond = relay(node_{WRAPPERS})"
    )
    .expect("appending to a string cannot fail");

    let (outcome, _) = compile_owned_service_fixture(
        &source,
        false,
        &[(
            "done.moth",
            "Done = (answer I32)\nstep {this Done -> I32: return this.answer}\n",
        )],
    );
    let frontend = match outcome {
        CompilationOutcome::Success { value, .. } => value,
        CompilationOutcome::Diagnosed(reports) => {
            panic!("each traversal removes one Node: {reports:?}")
        }
    };
    let generated = &frontend.project.generated;
    for (name, expected) in [
        ("wrap", WRAPPERS),
        ("step", WRAPPERS),
        ("relay", WRAPPERS + 1),
    ] {
        assert_eq!(
            generated
                .sidecars()
                .filter(|sidecar| sidecar.identity.declaration().defining_name() == name)
                .count(),
            expected,
            "{name} specialisations should be shared by both calls"
        );
    }
}

#[test]
fn generic_method_proof_recursion_rejects_growth_without_linking_proof_cycles() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (receiver, second_consumer, expected_consumers) in [
        ("wrap(this)", "", None),
        ("this", "", Some(1)),
        ("wrap(true)", "", Some(1)),
        ("wrap(wrap(true))", "", Some(1)),
        ("wrap(wrap(\"fixed\"))", "", Some(1)),
        (
            "this",
            "other Box of Bool = Box(true, 9)\nsecond = inspect(other)",
            Some(2),
        ),
    ] {
        let source = format!(
            r#"
READS = {{
    read {{must NOT_FAIL, This -> I32}},
}}
Item = {{}}
Readable = READS
Box of Item = (label Item, number I32)

wrap {{
    label Item -> Box of Item
:
    return Box(label, 7)
}}

read {{
    this Box of Item -> I32
:
    next = {receiver}
    return inspect(next)
}}

inspect {{
    item Readable -> I32
:
    return 42
}}

local Box of String = Box("local", 7)
answer = inspect(local)
{second_consumer}
"#
        );
        let (outcome, _) = compile_owned_service_fixture(&source, true, &[]);
        match outcome {
            CompilationOutcome::Success { value, .. } => {
                let expected_consumers = expected_consumers
                    .expect("an expanding chain of uncalled read proofs must be diagnosed");
                let names = value
                    .project
                    .generated
                    .sidecars()
                    .map(|sidecar| sidecar.identity.declaration().defining_name())
                    .collect::<Vec<_>>();
                assert_eq!(names, vec!["inspect"; expected_consumers]);
            }
            CompilationOutcome::Diagnosed(reports) => {
                assert!(
                    expected_consumers.is_none(),
                    "bounded proof with receiver {receiver}: {reports:?}"
                );
                assert_eq!(reports.counts().errors, 1);
                let (_, diagnostic) = reports
                    .iter_severity(DiagnosticSeverity::Error)
                    .next()
                    .expect("one recursion diagnosis");
                assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0057");
                assert_eq!(
                    diagnostic.reason_key(),
                    Some("invalid_generic_instantiation.recursive_function_instantiation")
                );
            }
        }
    }
}

#[test]
fn method_proof_growth_tracks_nested_substitutions_and_finite_slot_shifts() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let inspect = r#"
READS = { read {must NOT_FAIL, This -> I32}, }
Readable = READS
inspect {value Readable -> I32:
    return 42
}
Value = {}
Wrap of Value = (value Value)
wrap {value Value -> Wrap of Value: return Wrap(value)}
"#;
    let finite_proofs = format!(
        r#"{inspect}
Left = {{}}
Right = {{}}
Pair of Left, Right = (left Left, right Right)
pair {{left Left, right Right -> Pair of Left, Right: return Pair(left, right)}}
read {{this Pair of Left, Right -> I32:
    first = wrap(this.right)
    second Wrap of String = Wrap("fixed")
    return inspect(pair(first, second))
}}
seed Pair of String, String = Pair("left", "right")
answer = inspect(seed)
"#
    );
    // Each step belongs to its receiver's declaring file. All calls use the same
    // relay declaration, so growth must distinguish the actual dispatch paths.
    let flow = r#"
STEPS = {step {This -> I32}, }
Value = {}
Wrap of Value = (value Value)
Stepping = STEPS
relay {value Stepping -> I32:
    return value.step()
}
"#;
    let check = r#"
@flow STEPS, relay, Wrap
READS = { read {must NOT_FAIL, This -> I32}, }
Item = STEPS
Box of Item = (item Item)
Readable = READS
inspect {value Readable -> I32:
    return 42
}
read {this Box of Item -> I32:
    return relay(this.item)
}
"#;
    let finite_calls = format!(
        "@first First\n{check}\nSeed as First of String\nstart Box of Seed = Box(First(\"start\"))\nanswer = inspect(start)\n"
    );
    let distinct = [
        ("flow.moth", flow),
        (
            "first.moth",
            r#"@flow relay, Wrap
@second build_second
Value = {}
First of Value = (value Value)
step {this First of Value -> I32:
    wrapped Wrap of Value = Wrap(this.value)
    return relay(build_second(wrapped))
}
"#,
        ),
        (
            "second.moth",
            r#"@flow relay, Wrap
@third build_third
Value = {}
Second of Value = (value Value)
build_second {value Value -> Second of Value: return Second(value)}
step {this Second of Value -> I32:
    wrapped Wrap of Value = Wrap(this.value)
    return relay(build_third(wrapped))
}
"#,
        ),
        (
            "third.moth",
            r#"Value = {}
Third of Value = (value Value)
build_third {value Value -> Third of Value: return Third(value)}
step {this Third of Value -> I32:
    return 7
}
"#,
        ),
    ];
    // Packet repeats its payload in three type slots, so relay's one type argument grows
    // over several identical cycles even as Node.step consumes the finite chain.
    let finite_cycle = format!(
        r#"@node Node
@done Done
{check}
Layer1 as Wrap of I32
Layer2 as Wrap of Layer1
Layer3 as Wrap of Layer2
Layer4 as Wrap of Layer3
Layer5 as Wrap of Layer4
Layer6 as Wrap of Layer5
Layer7 as Wrap of Layer6
Layer8 as Wrap of Layer7
Layer9 as Wrap of Layer8
Tail as Node of Done, Layer9
Middle as Node of Tail, Layer5
Head as Node of Middle, Layer2
Chain as Node of Head, I32
second Layer2 = Wrap(Wrap(2))
third Layer5 = Wrap(Wrap(Wrap(second)))
fourth Layer9 = Wrap(Wrap(Wrap(Wrap(third))))
tail Tail = Node(Done(7), fourth)
chain Chain = Node(Node(Node(tail, third), second), 1)
seed Box of Chain = Box(chain)
answer = inspect(seed)
"#
    );
    let cycle = [
        ("flow.moth", flow),
        (
            "node.moth",
            r#"@flow STEPS, relay
@packet Packet
Next = STEPS
Value = {}
Node of Next, Value = (next Next, payload Value)
step {this Node of Next, Value -> I32:
    packet Packet of Next, Value, Value, Value = Packet(this.next, this.payload, this.payload, this.payload)
    return relay(packet)
}
"#,
        ),
        (
            "packet.moth",
            r#"@flow STEPS
Next = STEPS
First = {}
Second = {}
Third = {}
Packet of Next, First, Second, Third = (next Next, first First, second Second, third Third)
step {this Packet of Next, First, Second, Third -> I32:
    return this.next.step()
}
"#,
        ),
        (
            "done.moth",
            r#"Done = (number I32)
step {this Done -> I32:
    return this.number
}
"#,
        ),
    ];
    for (source, files, description) in [
        (finite_proofs, &[][..], "two parameter shifts"),
        (
            finite_calls,
            &distinct[..],
            "a finite sequence of executable methods",
        ),
        (
            finite_cycle,
            &cycle[..],
            "consuming a finite input along a repeated dispatch cycle",
        ),
    ] {
        let (outcome, _) = compile_owned_service_fixture(&source, files.is_empty(), files);
        let value = match outcome {
            CompilationOutcome::Success { value, .. } => value,
            CompilationOutcome::Diagnosed(reports) => {
                panic!("the substitutions settle after {description}: {reports:?}")
            }
        };
        assert_eq!(
            value
                .project
                .generated
                .sidecars()
                .map(|item| item.identity.declaration().defining_name())
                .collect::<Vec<_>>(),
            ["inspect"]
        );
    }

    let expanding = format!(
        r#"{inspect}
STEPS = {{ step {{This -> I32}}, }}
Shape of Value = (value Value)
shape {{value Value -> Shape of Value: return Shape(value)}}
Item = STEPS
Box of Item = (item Item)
boxed {{value Item -> Box of Item: return Box(value)}}
read {{this Box of Item -> I32:
    return this.item.step()
}}
step {{this Shape of Value -> I32:
    wrapped = wrap(this.value)
    nested = shape(wrapped)
    return inspect(boxed(nested))
}}
Start as Shape of String
seed Box of Start = Box(Shape("start"))
answer = inspect(seed)
"#
    );
    let (outcome, _) = compile_owned_service_fixture(&expanding, true, &[]);
    let CompilationOutcome::Diagnosed(reports) = outcome else {
        panic!("growth inside Shape must be rejected")
    };
    let (_, diagnostic) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .unwrap();
    assert_eq!(
        diagnostic.reason_key(),
        Some("invalid_generic_instantiation.recursive_function_instantiation"),
        "{reports:?}"
    );
}

#[test]
fn conversion_effect_uses_the_emitted_signature_and_settled_nested_call() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let source = format!(
        r#"{CONVERSION_EFFECT_SOURCE}
box Box of String = Box("label", 1)
number_box Box of I32 = Box(3, 1)
number = number_box.to_string()
"#
    );
    let (dormant, _) = compile_owned_service_fixture(&source, true, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = dormant
    else {
        panic!("the String application is dormant and the selected I32 method is not a conversion");
    };
    let mut emitted = frontend
        .project
        .generated
        .sidecars()
        .filter(|sidecar| sidecar.identity.declaration().defining_name() == "to_string");
    let called = emitted
        .next()
        .expect("the ordinary I32 method must be emitted");
    assert_eq!(
        called.identity.type_arguments(),
        &[CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        )]
    );
    assert!(
        emitted.next().is_none(),
        "the unused String application must not generate a conversion"
    );

    for demand in [
        "converted = box.to_string()",
        "Value = CASTABLE_TO_STRING
render {value Value -> String:
    return cast value
}
converted = render(box)",
    ] {
        let active = format!("{source}{demand}\n");
        let (outcome, _) = compile_owned_service_fixture(&active, true, &[]);
        let CompilationOutcome::Diagnosed(reports) = outcome else {
            panic!("the exact conversion must reject the escaping failure of its generated callee");
        };
        assert_eq!(reports.counts().errors, 1);
        let (report, view) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .expect("one diagnosed conversion");
        assert_eq!(view.descriptor().code, "MOTH-RULE-0073");
        assert_eq!(
            view.reason_key(),
            Some("invalid_trait_conformance.inferred_failure_in_infallible_cast")
        );
        let facts = view
            .family_view::<InvalidTraitConformanceView>()
            .expect("conversion effect carries its concrete source and target");
        let InvalidTraitConformanceShape::InferredFailureInInfallibleCast {
            receiver_type,
            target: BuiltinCastTarget::String,
        } = facts.shape
        else {
            panic!("unexpected conversion effect facts: {:?}", facts.shape);
        };
        assert!(matches!(
            view.primary_label_message(),
            Some(DurableLabelMessage::ConversionMethod {
                method: CoreCastTrait::CastableToString,
                receiver_type: Some(label_receiver),
            }) if label_receiver == receiver_type
        ));
        let context = DiagnosticRenderContext::for_report(report);
        assert!(format_terse_diagnostic_view(view, context).ends_with(
            "Box of String.to_string can fail, but conversion to String must always succeed"
        ));
        assert_eq!(
            context
                .site_position(view.primary_site())
                .map(|site| site.line),
            Some("to_string {this Box of Item -> Item:"),
            "the primary label names the authored generic signature"
        );
        let mut labels = view.durable_labels();
        let call = labels
            .next()
            .expect("the nested generated call is the witness");
        assert!(matches!(
            call.message,
            DurableLabelMessage::BuiltinFailureCall
        ));
        assert_eq!(
            context.site_position(call.site).map(|site| site.line),
            Some("    return compute(this.item, this.factor)"),
            "the escaping operation is attributed to the call in the conversion body"
        );
        assert!(labels.next().is_none());
    }
}

#[test]
fn generic_proofs_follow_live_consumers_in_late_handlers() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for fallback in ["inspect(boxed)", "read_match({: return inspect(boxed) })"] {
        for (operation, live) in [("", false), ("if factor * 2 is 0 {return value}", true)] {
            let source = format!(
                r#"
READS = {{ read {{must NOT_FAIL, This -> I32}}, }}
Item = {{}}
Readable = READS
Value = {{}}
Marker = {{}}
Box of Item = (label Item, number I32)
read {{this Box of Item -> I32:
    assert(this.number > 0)
    return this.number
}}
inspect {{item Readable -> Bool:
    return true
}}
calm {{value Value, factor I32 -> Value:
    {operation}
    return value
}}
read_match {{predicate {{-> Bool}} -> Bool:
    return predicate()
}}
compare {{marker Marker, boxed Box of String, left I32, right I32 -> Bool:
    return calm(left, left) < calm(right, right) catch {{
        then {fallback}
    }}
}}
ordered = compare(true, Box("label", 1), 1, 2)
"#
            );
            let (outcome, _) = compile_owned_service_fixture(&source, true, &[]);
            match outcome {
                CompilationOutcome::Success { value, .. } => {
                    assert!(
                        !live,
                        "a live bounded consumer must prove the unused method"
                    );
                    assert!(!value.project.generated.sidecars().any(|sidecar| matches!(
                        sidecar.identity.declaration().defining_name(),
                        "inspect" | "read"
                    )));
                }
                CompilationOutcome::Diagnosed(reports) => {
                    assert!(live, "closed fallback {fallback}: {reports:?}");
                    let (_, diagnostic) = reports
                        .iter_severity(DiagnosticSeverity::Error)
                        .next()
                        .unwrap();
                    assert_eq!(
                        diagnostic.reason_key(),
                        Some("invalid_source_constraint.trap_assertion"),
                        "{reports:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn generic_conversion_effect_requires_an_executable_catch_fallback() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (fallback_kind, fallback) in [
        ("direct", r#"        then boxed.to_string() is "label""#),
        (
            "callback",
            r#"        matched = read_match({:
            converted = boxed.to_string()
            return converted is "label"
        })
        then matched"#,
        ),
    ] {
        let valid = CONVERSION_EFFECT_SOURCE.replace("if factor * 2 is 0 { return item }", "");
        let opens = "    if factor * 2 is 0 { return value }\n";
        for (calm_check, conversion, reject) in [
            ("", CONVERSION_EFFECT_SOURCE, false),
            (opens, CONVERSION_EFFECT_SOURCE, true),
            (opens, valid.as_str(), false),
        ] {
            let source = format!(
                r#"{conversion}
Value = {{}}
Marker = {{}}
calm {{
    value Value, factor I32 -> Value
:
{calm_check}    return value
}}

read_match {{
    predicate {{-> Bool}} -> Bool
:
    return predicate()
}}

compare {{
    marker Marker, boxed Box of String, left I32, right I32 -> Bool
:
    return calm(left, left) < calm(right, right) catch {{
{fallback}
    }}
}}

box Box of String = Box("label", 1)
ordered = compare(true, box, 1, 2)
"#
            );
            let (outcome, _) = compile_owned_service_fixture(&source, true, &[]);
            match (reject, outcome) {
                (true, CompilationOutcome::Diagnosed(reports)) => {
                    assert_eq!(reports.counts().errors, 1, "{fallback_kind}: {reports:?}");
                    let (_, diagnostic) = reports
                        .iter_severity(DiagnosticSeverity::Error)
                        .next()
                        .expect("the conversion failure should be diagnosed");
                    assert_eq!(
                        diagnostic.descriptor().code,
                        "MOTH-RULE-0073",
                        "{fallback_kind}: {reports:?}"
                    );
                    assert_eq!(
                        diagnostic.reason_key(),
                        Some("invalid_trait_conformance.inferred_failure_in_infallible_cast"),
                        "{fallback_kind}"
                    );
                }
                (
                    false,
                    CompilationOutcome::Success {
                        value: frontend, ..
                    },
                ) => {
                    let sidecar_names = frontend
                        .project
                        .generated
                        .sidecars()
                        .map(|sidecar| sidecar.identity.declaration().defining_name())
                        .collect::<FxHashSet<_>>();
                    let mut expected = FxHashSet::from_iter(["calm", "compare"]);
                    if !calm_check.is_empty() {
                        expected.extend(["to_string", "compute"]);
                    }
                    assert_eq!(sidecar_names, expected, "{fallback_kind}");
                }
                (true, CompilationOutcome::Success { .. }) => {
                    panic!("the reachable {fallback_kind} fallback must reject the conversion");
                }
                (false, CompilationOutcome::Diagnosed(reports)) => {
                    panic!("the valid {fallback_kind} fallback must compile: {reports:?}");
                }
            }
        }
    }
}

#[test]
fn generated_body_validates_admitted_alias_entries() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for source in [
        include_str!(
            "../../../../../tests/cases/borrow_generated_alias_entry_retarget_rejected/input/@entry.moth"
        ),
        include_str!(
            "../../../../../tests/cases/borrow_generated_alias_entry_call_retarget_rejected/input/@entry.moth"
        ),
    ] {
        let (frontend, _) = compile_owned_service_fixture(source, false, &[]);
        let CompilationOutcome::Diagnosed(reports) = frontend else {
            panic!("the generated body must reject the later read through an admitted alias");
        };
        assert_eq!(reports.counts().errors, 1);
        let (report, diagnostic) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .expect("generated borrow diagnostic");
        assert_eq!(diagnostic.descriptor().code, "MOTH-BORROW-0003");
        assert!(
            diagnostic
                .family_view::<SharedMutableConflictView>()
                .is_some()
        );
        let (span, identity) = match diagnostic.primary_site() {
            SiteRef::Local(span) => (span, report.context()),
            SiteRef::Foreign {
                span,
                context: Some(identity),
                ..
            } => (span, identity),
            site => panic!("the primary site must resolve to the generic template: {site:?}"),
        };
        let read = source.find("dest.length()").unwrap();
        assert_eq!(span.byte_range(identity).start() as usize, read);
    }
}

#[test]
fn generated_call_keeps_retained_path_authority() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let source = r#"Box = (items [I32])
push {right ~Box :
    ~right.items.push(5)
}
T = {}
forward {marker T, right ~Box :
    push(~right)
}
items = [0]
box ~= Box(items)
forward(true, ~box)
io.line([:[items.length()]])
"#;
    let (frontend, _) = compile_owned_service_fixture(source, false, &[]);
    let CompilationOutcome::Diagnosed(reports) = frontend else {
        panic!("the completed generated call must reject the read-only child");
    };
    assert_eq!(reports.counts().errors, 1);
    let (report, diagnostic) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("the generated call has a permission diagnostic");
    assert_eq!(diagnostic.descriptor().code, "MOTH-BORROW-0007");
    let access = diagnostic
        .family_view::<InvalidMutableAccessView>()
        .expect("the diagnostic reports invalid mutable access");
    assert_eq!(access.reason, InvalidMutableAccessReason::ImmutablePlace);
    assert_eq!(
        access.read_only_access,
        Some(ReadOnlyAccess::RetainedReference)
    );
    assert!(
        access.related_place.is_some(),
        "the retained source is known"
    );
    let SiteRef::Local(span) = diagnostic.primary_site() else {
        panic!("the primary site is the caller's local actual");
    };
    let actual = source.find("~box").expect("the caller supplies the box");
    assert!(
        (actual..actual + "~box".len())
            .contains(&(span.byte_range(report.context()).start() as usize))
    );
}

#[test]
fn resultless_generic_store_keeps_the_nested_source_through_two_callers() {
    use crate::compiler_frontend::public_call_summary::typed::ScalarSource;
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const SOURCE: &str = r#"Leaf = (item I32)
Source = (inner Leaf)
Target = (item I32)
T = {}
put {dst ~Target, src Source, marker T :
    ~dst.item = src.inner.item
}
relay {dst ~Target, src Source  -> I32:
    put(~dst, src, true)
    return dst.item
}
top {dst ~Target, src Source  -> I32:
    return relay(~dst, src)
}
dst ~= Target(0)
src = Source(Leaf(17))
result = top(~dst, src)
$runtime
[:[result]]
"#;
    let (outcome, owner) = compile_owned_service_fixture(SOURCE, false, &[]);
    let frontend = match outcome {
        CompilationOutcome::Success { value, .. } => value,
        CompilationOutcome::Diagnosed(reports) => panic!("nested resultless store: {reports:?}"),
    };
    assert_final_allocation_facts_match_cold(&frontend, owner.string_table());
    let base = frontend.successful_module_views().next().unwrap();
    assert!(frontend.successful_module_views().any(|module| {
        module
            .executable
            .hir
            .function_ids_by_generated
            .keys()
            .any(|identity| identity.declaration().defining_name() == "put")
    }));
    let executable = &base.executable;
    let field = CallField::Field(0);
    let predecessor = entry_value(1, &[field, field]);
    let destination = entry_value(0, &[]);
    for name in ["relay", "top"] {
        let (_, id) = executable
            .hir
            .function_ids_by_private_origin
            .iter()
            .find(|(identity, _)| identity.defining_name() == name)
            .unwrap_or_else(|| panic!("missing boundary {name}"));
        let facts = executable.borrow_analysis.analysis.public_call_summaries[id]
            .return_alias
            .facts()
            .unwrap();
        let source = PortId(
            facts
                .ports
                .iter()
                .position(|port| *port == predecessor)
                .unwrap() as u32,
        );
        assert!(
            lane_has_post(&facts.success, |post| {
                let [(0, returned)] = post.results.as_slice() else {
                    return false;
                };
                returned.source == ValueSource::Scalar(ScalarSource::EntryValue(source))
                    && post.cells.iter().any(|(location, edit)| {
                        matches!(location, CellPort::Edge(holder, selector)
                        if *selector == field && entry_is(facts, holder, &destination))
                            && matches!(edit, CellPost::Replace(values)
                            if matches!(values.as_slice(), [Some(value)] if value == returned))
                    })
            }),
            "{name} lost the exact nested store: {facts:?}"
        );
    }
}

#[test]
fn completed_service_diagnoses_retained_generic_assertion_and_custom_catch_sites() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let assertion_source = "T = {}\nmessage {marker T, value I32  -> String:\n\
        number = value * 2\n    return \"unused\"\n}\n\
        check {value String :\n    assert(true, message(value, 1))\n}\ncheck(\"safe\")\n";
    let catch_source = "Failure = ( message String )\n\
        T = {}\n\
        operand {marker T, value I32  -> I32:\n    return value * 2\n}\n\
        load {value I32  -> I32, Failure!:\n    return value\n}\n\
        recover {value I32  -> I32:\n\
            return load(operand(value, value)) catch |failure| then 0\n}\n\
        recovered = recover(1)\n";

    for single_file in [false, true] {
        for (source, assertion) in [(assertion_source, true), (catch_source, false)] {
            let (frontend, _) = compile_owned_service_fixture(source, single_file, &[]);
            let CompilationOutcome::Diagnosed(reports) = frontend else {
                panic!("the completed generated fixture should produce a diagnosed result");
            };
            assert_eq!(reports.counts().errors, 1);
            let (report, view) = reports
                .iter_severity(
                    crate::compiler_frontend::compiler_messages::DiagnosticSeverity::Error,
                )
                .next()
                .expect("concrete generated failure should retain one diagnostic");
            let expected_reason_key = if assertion {
                "invalid_fallible_handling.assertion_message_cannot_escape"
            } else {
                "invalid_fallible_handling.custom_error_mixed_with_implicit_failure"
            };
            assert_eq!(view.reason_key(), Some(expected_reason_key));
            let identity = report.context();
            let context = DiagnosticRenderContext::for_report(report);
            let primary_site = view.primary_site();
            let span_start = |site: crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef<'_>| {
                match site {
                    crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Local(span) => {
                        span.byte_range(identity).start() as usize
                    }
                    crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
                        span,
                        context,
                        ..
                    } => span
                        .byte_range(context.expect("foreign site identity should be installed"))
                        .start() as usize,
                    crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Absent => {
                        panic!("the diagnosed semantic site retains an exact source span")
                    }
                }
            };
            let source_id = match primary_site {
                crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Local(span)
                | crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Foreign {
                    span,
                    ..
                } => span.source(),
                crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef::Absent => {
                    panic!("the source diagnosis retains its primary source")
                }
            };
            let snapshot = identity
                .line_index(source_id)
                .expect("the completed diagnosis retains its source line index");
            assert_eq!(
                (0..snapshot.line_count())
                    .map(|line| snapshot
                        .line_text(line)
                        .expect("each retained source line should resolve"))
                    .collect::<Vec<_>>(),
                source.lines().collect::<Vec<_>>()
            );
            if assertion {
                assert_eq!(
                    span_start(primary_site),
                    source
                        .find("message(value, 1)")
                        .expect("the fixture contains its inert message call")
                );
                assert_eq!(
                    context
                        .site_position(primary_site)
                        .expect("the retained inert message span resolves after source deletion")
                        .line,
                    "    assert(true, message(value, 1))"
                );
            } else {
                assert_eq!(
                    span_start(primary_site),
                    source
                        .find("catch |failure| then 0")
                        .expect("the fixture contains its custom handler")
                );
                let labels = view.durable_labels().collect::<Vec<_>>();
                assert_eq!(labels.len(), 2);
                assert!(matches!(
                    labels[0].message,
                    crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage::TypedFailureProducer { .. }
                ));
                assert!(matches!(
                    labels[1].message,
                    crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage::ImplicitFailureProducer
                ));
                assert_eq!(
                    span_start(labels[0].site),
                    source
                        .find("load(operand(value, value))")
                        .expect("the fixture contains its typed producer")
                );
                assert_eq!(
                    span_start(labels[1].site),
                    source
                        .find("operand(value, value)")
                        .expect("the fixture contains its generated private operand")
                );
                let label_text = crate::compiler_frontend::compiler_messages::render::terminal::format_label_messages_view(
                    view,
                    context,
                )
                .join("\n");
                assert!(
                    label_text.contains("Failure"),
                    "the typed producer label should name the custom error type: {label_text}"
                );
            }
        }
    }
}

#[test]
fn completed_service_keeps_inactive_generic_catch_out_of_executable_facts() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let source = r#"selected #= false

T = {}
multiply {marker T, operand I32  -> I32:
    io.line("discarded-generic-runtime-marker")
    return operand * 2
}

recover {value I32  -> I32:
    if selected {
        return multiply(true, value) catch then -7
    }
    return value
}

$runtime
[: proof:[recover(3)]]
"#;
    let (frontend, _) = compile_owned_service_fixture(source, false, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = frontend
    else {
        panic!("the discarded catch is valid for the exact concrete multiply body");
    };
    let artefacts = frontend
        .project
        .successful_artefacts_in_module_id_order()
        .collect::<Vec<_>>();
    let [artefact] = artefacts.as_slice() else {
        panic!("the fixture publishes one base module");
    };
    assert!(frontend.project.generated.sidecars().next().is_none());

    let module = &artefact.module;
    let hir = &module.executable.hir;
    let recover = hir
        .function_ids_by_private_origin
        .iter()
        .find(|(identity, _)| identity.defining_name() == "recover")
        .map(|(_, function)| *function)
        .expect("the real recover callable should survive publication");
    assert!(
        hir.function_failure_facts[&recover]
            .deferred_custom_catches
            .is_empty()
    );
    assert!(hir.generated_call_summaries.is_empty());
    let discarded_call = |target: &CallTarget| {
        matches!(
            target,
            CallTarget::Generated(_) | CallTarget::External(ExternalFunctionId::IoLine)
        )
    };
    for block in &hir.blocks {
        for statement in &block.statements {
            assert!(
                !matches!(&statement.kind, HirStatementKind::Call { target, .. }
                if discarded_call(target))
            );
        }
        assert!(!matches!(&block.terminator,
            HirTerminator::Invoke {
                operation: HirFallibleOperation::Call { target, .. },
                ..
            } | HirTerminator::NeverCall { target, .. } if discarded_call(target)));
    }

    let links = &module.link_facts.functions;
    assert!(
        !links
            .direct_call_targets()
            .any(|target| discarded_call(&target))
    );
    assert!(
        links
            .direct_external_calls()
            .all(|call| call.function_id != ExternalFunctionId::IoLine)
    );
    let io_package = module
        .link_facts
        .external_package_registry
        .resolve_function_package_id(ExternalFunctionId::IoLine)
        .expect("the fixture resolves the Core IO package");
    assert!(
        module
            .link_facts
            .external_import_candidates
            .iter()
            .all(|candidate| candidate.package_id != io_package)
    );
    let entry = hir.start_function.expect("the fixture has an entry");
    let reachable = collect_reachability_from_function_link_facts(links, &[entry])
        .expect("the completed link facts should select the entry");
    assert!(reachable.backend_selection().contains_function(recover));
    assert!(reachable.reachable_generated_functions.is_empty());
    assert!(
        !reachable
            .reachable_external_functions
            .contains(&ExternalFunctionId::IoLine)
    );
    assert!(reachable.reachable_numeric_ops.is_empty());
}

#[test]
fn active_and_inert_generic_message_share_one_completed_service_identity() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const SOURCE: &str = "T = {}\nmessage {value T  -> T:\n    return value\n}\n\
        check {value String :\n    assert(true, message(value))\n}\n\
        check(\"safe\")\nactive_message = message(\"live\")\n$runtime\n[: result=[active_message]]\n";
    for single_file in [false, true] {
        let (frontend, _) = compile_owned_service_fixture(SOURCE, single_file, &[]);
        let CompilationOutcome::Success {
            value: frontend, ..
        } = frontend
        else {
            panic!("the completed service fixture should produce a successful outcome");
        };
        let artefacts = frontend
            .project
            .successful_artefacts_in_module_id_order()
            .collect::<Vec<_>>();
        assert_eq!(artefacts.len(), 1);
        let base = &artefacts[0].module.executable.hir;
        let check = base
            .function_ids_by_private_origin
            .iter()
            .find(|(identity, _)| identity.defining_name() == "check")
            .map(|(_, function)| *function)
            .expect("the known-true assertion retains its checked function");
        let check_entry = base
            .functions
            .iter()
            .find(|function| function.id == check)
            .expect("the checked function retains its executable root")
            .entry;
        let check_block = base
            .blocks
            .iter()
            .find(|block| block.id == check_entry)
            .expect("the checked function retains its entry block");
        assert!(check_block.statements.is_empty());
        assert!(
            matches!(check_block.terminator, HirTerminator::Return(values)
            if base.expressions.values(values).is_empty())
        );
        let sidecars = frontend.project.generated.sidecars().collect::<Vec<_>>();
        assert_eq!(sidecars.len(), 1);
        let message = sidecars[0];
        assert_eq!(message.identity.declaration().defining_name(), "message");
        assert_eq!(
            message.identity.type_arguments(),
            [CanonicalTypeIdentity::string()]
        );
        let root = message.module.executable.hir.function_ids_by_generated[&message.identity];
        assert!(
            !message
                .module
                .executable
                .borrow_analysis
                .analysis
                .public_call_summaries[&root]
                .escapes_builtin_failure
        );
        let message_target_count = artefacts[0]
            .module
            .link_facts
            .functions
            .direct_call_targets()
            .filter(|target| {
                matches!(target, CallTarget::Generated(identity)
                    if identity.as_ref() == &message.identity)
            })
            .count();
        assert_eq!(
            message_target_count, 1,
            "the completed identity has exactly one executable base call"
        );
        let active_spans = base
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .filter_map(|statement| match &statement.kind {
                HirStatementKind::Call {
                    target: CallTarget::Generated(identity),
                    ..
                } if identity.as_ref() == &message.identity => statement.span,
                _ => None,
            })
            .collect::<Vec<_>>();
        let [span] = active_spans.as_slice() else {
            panic!("the shared identity has exactly one executable message producer");
        };
        assert_eq!(
            span.resolve_with(ExtendedSpanBuilder::new().resolver_for(span.source()))
                .start() as usize,
            SOURCE
                .find("message(\"live\")")
                .expect("the fixture has one active message call")
        );
        assert_ne!(
            span.resolve_with(ExtendedSpanBuilder::new().resolver_for(span.source()))
                .start() as usize,
            SOURCE
                .find("message(value)")
                .expect("the fixture has one inert message occurrence")
        );
    }
}

#[test]
fn final_generated_failure_lanes_keep_external_candidates_without_validation_only_sidecars() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    // Materialisation records the later private helper's protected call without a CFG failure
    // edge. Convergence must add the handler-only provider once that call becomes an Invoke.
    const SOURCE: &str = "@live.js touch, read, ready\n@dormant.js dormant\n\
        @recovery.js recover\n@active_message.js assertion_message\n\
        double {value I32  -> I32:\n    return value * 2\n}\n\
        T = {}\n\
        execute {marker T, value I32  -> I32:\n\
            doubled = double(value)\n    touch()\n    io.line(\"live\")\n\
            observed = read() catch then 0\n\
            recovered = late(value) catch then recover()\n\
            return doubled + observed + recovered\n}\n\
        late {value I32  -> I32:\n    return value + 2147483647\n}\n\
        message {marker T  -> String:\n    return dormant()\n}\n\
        active_message {marker T  -> String:\n    return assertion_message()\n}\n\
        assert(ready(), active_message(\"active assertion\"))\n\
        assert(true, message(\"checked\"))\n\
        result = execute(\"active\", 2) catch then 0\n$runtime\n[:[result]]\n";
    const LIVE: &str = "/** @moth.sig touch {} */\n\
        export function touch() {}\n\
        /** @moth.sig ready {-> Bool} */\n\
        export function ready() { return true; }\n\
        /** @moth.sig read {-> I32, Error!} */\n\
        export function read() { return { ok: true, value: 3 }; }\n";
    const DORMANT: &str = "/** @moth.sig dormant {-> String} */\n\
        export function dormant() { return \"unused\"; }\n";
    const RECOVERY: &str = "/** @moth.sig recover {-> I32} */\n\
        export function recover() { return 0; }\n";
    const ACTIVE_MESSAGE: &str = "/** @moth.sig assertion_message {-> String} */\n\
        export function assertion_message() { return \"active assertion provider\"; }\n";

    for single_file in [false, true] {
        let (frontend, _) = compile_owned_service_fixture(
            SOURCE,
            single_file,
            &[
                ("live.js", LIVE),
                ("dormant.js", DORMANT),
                ("recovery.js", RECOVERY),
                ("active_message.js", ACTIVE_MESSAGE),
            ],
        );
        let CompilationOutcome::Success {
            value: frontend, ..
        } = frontend
        else {
            panic!("the completed service fixture should produce a successful outcome");
        };
        let sidecars = frontend.project.generated.sidecars().collect::<Vec<_>>();
        assert_eq!(
            sidecars.len(),
            2,
            "only the executed and active-message generic instances should be published"
        );
        let sidecar = sidecars
            .iter()
            .find(|sidecar| sidecar.identity.declaration().defining_name() == "execute")
            .expect("the executed generic instance should be published");
        let active_message = sidecars
            .iter()
            .find(|sidecar| sidecar.identity.declaration().defining_name() == "active_message")
            .expect("the active assertion-message generic instance should be published");
        let hir = &sidecar.module.executable.hir;
        let root = hir.function_ids_by_generated[&sidecar.identity];
        let root_function = hir
            .functions
            .iter()
            .find(|function| function.id == root)
            .expect("the selected generated root should survive convergence");
        assert!(
            root_function
                .return_contract
                .ordinary()
                .expect("generated root fixture is ordinary")
                .error()
                .is_some(),
            "the private helper's inferred failure must rewrite the generated root's call lane"
        );
        assert!(hir.blocks.iter().any(|block| matches!(
            &block.terminator,
            HirTerminator::Invoke {
                operation: HirFallibleOperation::Call {
                    target: CallTarget::ModulePrivate(_),
                    ..
                },
                ..
            }
        )));
        assert!(
            hir.blocks.iter().any(|block| matches!(
                &block.terminator,
                HirTerminator::Invoke {
                    operation: HirFallibleOperation::Call {
                        target: CallTarget::ModulePrivate(identity),
                        ..
                    },
                    ..
                } if identity.defining_name() == "late"
            )),
            "the initially pending protected call must acquire its inferred failure edge"
        );
        let statement_external = hir
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .filter_map(|statement| match &statement.kind {
                HirStatementKind::Call {
                    target: CallTarget::External(function),
                    ..
                } => Some(*function),
                _ => None,
            })
            .collect::<FxHashSet<_>>();
        let invoked_external = hir
            .blocks
            .iter()
            .filter_map(|block| match &block.terminator {
                HirTerminator::Invoke {
                    operation:
                        HirFallibleOperation::Call {
                            target: CallTarget::External(function),
                            ..
                        },
                    ..
                } => Some(*function),
                _ => None,
            })
            .collect::<FxHashSet<_>>();
        assert_eq!(
            statement_external.len(),
            3,
            "touch, Core IO and the newly reachable recovery provider remain calls"
        );
        assert!(statement_external.contains(&ExternalFunctionId::IoLine));
        assert_eq!(
            invoked_external.len(),
            1,
            "read retains its typed error edge"
        );

        let reachability = collect_reachability_from_function_link_facts(
            &sidecar.module.link_facts.functions,
            &[root],
        )
        .expect("final generated link facts should match its rewritten root");
        let registry = &sidecar.module.link_facts.external_package_registry;
        let candidates = &sidecar.module.link_facts.external_import_candidates;
        assert_eq!(
            reachability.reachable_external_functions,
            statement_external
                .union(&invoked_external)
                .copied()
                .collect()
        );
        let assets = candidates
            .iter()
            .filter_map(|candidate| candidate.runtime_asset.as_ref())
            .collect::<Vec<_>>();
        assert_eq!(
            assets.len(),
            2,
            "only the live and recovery providers should supply generated runtime assets"
        );
        assert!(
            assets
                .iter()
                .any(|asset| asset.canonical_source_path.ends_with("live.js"))
        );
        assert!(
            assets
                .iter()
                .any(|asset| asset.canonical_source_path.ends_with("recovery.js")),
            "final candidate refresh must retain the provider first reached through the new failure edge"
        );
        assert!(assets.iter().all(|asset| asset.asset_kind == "js"));
        for call in &reachability.reachable_external_calls {
            assert!(registry.get_function_by_id(call.function_id).is_some());
            let package = registry
                .resolve_function_package_id(call.function_id)
                .expect("each final external call retains its registry owner");
            assert!(registry.get_package_by_id(package).is_some());
            if call.function_id == ExternalFunctionId::IoLine {
                assert!(
                    candidates
                        .iter()
                        .filter(|candidate| candidate.package_id == package)
                        .all(|candidate| candidate.runtime_asset.is_none()),
                    "a registered Core helper is valid without a provider asset"
                );
            } else {
                assert!(
                    candidates
                        .iter()
                        .any(|candidate| candidate.package_id == package),
                    "both external Call and Invoke must retain their provider candidate"
                );
            }
        }
        let message_hir = &active_message.module.executable.hir;
        let message_root = message_hir.function_ids_by_generated[&active_message.identity];
        let message_reachability = collect_reachability_from_function_link_facts(
            &active_message.module.link_facts.functions,
            &[message_root],
        )
        .expect("final active-message link facts should retain its provider call");
        assert_eq!(message_reachability.reachable_external_calls.len(), 1);
        assert_eq!(message_reachability.reachable_external_functions.len(), 1);
        let message_registry = &active_message.module.link_facts.external_package_registry;
        let message_call = &message_reachability.reachable_external_calls[0];
        assert!(
            message_registry
                .get_function_by_id(message_call.function_id)
                .is_some()
        );
        let message_package = message_registry
            .resolve_function_package_id(message_call.function_id)
            .expect("the active-message call retains its issuing registry");
        assert!(
            message_registry
                .get_package_by_id(message_package)
                .is_some()
        );
        let message_candidates = &active_message.module.link_facts.external_import_candidates;
        assert_eq!(message_candidates.len(), 1);
        assert_eq!(message_candidates[0].package_id, message_package);
        let message_asset = message_candidates[0]
            .runtime_asset
            .as_ref()
            .expect("the active-message provider must supply its sole runtime asset");
        assert!(
            message_asset
                .canonical_source_path
                .ends_with("active_message.js")
        );
        assert_eq!(message_asset.asset_kind, "js");
        assert_eq!(
            frontend
                .successful_module_views()
                .flat_map(|module| module.link_facts.functions.direct_call_targets())
                .filter_map(|target| match target {
                    CallTarget::Generated(identity) => {
                        Some(identity.declaration().defining_name().to_owned())
                    }
                    _ => None,
                })
                .collect::<FxHashSet<_>>(),
            FxHashSet::from_iter(["execute".to_owned(), "active_message".to_owned()]),
            "the published source facts retain both executable demands and no inert message"
        );
        for module in frontend.successful_module_views() {
            assert!(
                module
                    .link_facts
                    .functions
                    .direct_call_targets()
                    .all(|target| !matches!(
                        target,
                        CallTarget::Generated(identity)
                            if identity.declaration().defining_name() == "message"
                    )),
                "validation-only generic demand must not remain live"
            );
        }
    }
}

#[test]
fn rewritten_generated_handler_store_reaches_its_base_caller() {
    const SOURCE: &str = "T = {}\nstash {marker T, rows ~[[I32]], child [I32]  -> I32:\n\
            ~rows.push(child)\n    return 3\n}\n\
        forward {marker T, rows ~[[I32]], child [I32], value I32, again Bool  -> I32:\n\
            if again {\n        return relay(~rows, child, value, false)\n    }\n\
            result = late(value) catch then stash(\"handler\", ~rows, child)\n\
            return result\n}\n\
        late {value I32  -> I32:\n    return value + 2147483647\n}\n\
        relay {rows ~[[I32]], child [I32], value I32, again Bool  -> I32:\n\
            return forward(\"caller\", ~rows, child, value, again)\n}\n\
        rows ~[[I32]] = [[0]]\n\
        result = relay(~rows, [1], 2, true)\n$runtime\n[:[result]]\n";
    let (frontend, warning_owner) = compile_owned_service_fixture(SOURCE, false, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = frontend
    else {
        panic!("the generated handler fixture should compile");
    };
    assert_final_allocation_facts_match_cold(&frontend, warning_owner.string_table());
    let mut sidecars = frontend.project.generated.sidecars();
    let forward = sidecars
        .find(|sidecar| sidecar.identity.declaration().defining_name() == "forward")
        .expect("forward sidecar must be published");
    let hir = &forward.module.executable.hir;
    assert!(
        forward
            .module
            .link_facts
            .functions
            .direct_call_targets()
            .any(
                |target| matches!(target, CallTarget::ModulePrivate(identity)
                if identity.defining_name() == "relay")
            ),
        "forward must close the recursive edge to the base caller"
    );
    assert!(
        forward
            .module
            .link_facts
            .functions
            .direct_call_targets()
            .any(|target| matches!(target, CallTarget::Generated(identity)
                if identity.declaration().defining_name() == "stash")),
        "the newly routed handler must retain its generated dependency"
    );
    let root = hir.function_ids_by_generated[&forward.identity];
    let summary = &forward
        .module
        .executable
        .borrow_analysis
        .analysis
        .public_call_summaries[&root];
    let FunctionReturnAliasSummary::Known(facts) = &summary.return_alias else {
        panic!("forward must publish allocation facts");
    };
    assert!(facts.success.can_return());
    assert!(!facts.error.can_return());
    assert!(
        stores_parameter(facts, &facts.success, 1, 2),
        "the internally caught failure must publish its store on forward's success lane"
    );
    assert_eq!(
        frontend.successful_module_views().find_map(|module| {
            module
                .executable
                .hir
                .generated_call_summaries
                .get(&forward.identity)
        }),
        Some(summary),
        "the base caller must install the refreshed generated root summary"
    );
    let relay_summary = frontend
        .successful_module_views()
        .find_map(|module| {
            let executable = &module.executable;
            let (_, function) = executable
                .hir
                .function_ids_by_private_origin
                .iter()
                .find(|(identity, _)| identity.defining_name() == "relay")?;
            assert!(
                module
                    .link_facts
                    .functions
                    .callers_of(
                        &FxHashSet::from_iter([&forward.identity]),
                        &FxHashSet::default(),
                        &FxHashSet::default(),
                    )
                    .contains(function),
                "relay must call forward by its concrete generated identity"
            );
            executable
                .borrow_analysis
                .analysis
                .public_call_summaries
                .get(function)
        })
        .expect("relay must publish its summary");
    assert_eq!(
        relay_summary.parameters[0].mutation,
        PublicCallMutationEffect::Writes
    );
    let FunctionReturnAliasSummary::Known(relay_facts) = &relay_summary.return_alias else {
        panic!("relay must publish allocation facts");
    };
    assert!(relay_facts.success.can_return());
    assert!(!relay_facts.error.can_return());
    assert!(stores_parameter(relay_facts, &relay_facts.success, 0, 1));
}

#[test]
fn routed_private_builtin_error_message_store_is_fresh() {
    const SOURCE: &str = r#"risky_sum {value I32  -> I32:
    return value + 2147483647
}

recover {messages ~[String], value I32  -> I32:
    return risky_sum(value) catch |problem| {
        ~messages.push(problem.message)
        then 0
    }
}

messages ~[String] = []
result = recover(~messages, 2)
$runtime
[:[result]]
"#;
    let (frontend, warning_owner) = compile_owned_service_fixture(SOURCE, false, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = frontend
    else {
        panic!("the routed builtin error message store should compile");
    };
    assert_final_allocation_facts_match_cold(&frontend, warning_owner.string_table());
    let executable = &frontend
        .successful_module_views()
        .next()
        .unwrap()
        .executable;
    let function_named = |name| {
        executable
            .hir
            .function_ids_by_private_origin
            .iter()
            .find_map(|(identity, &id)| (identity.defining_name() == name).then_some(id))
            .unwrap_or_else(|| panic!("missing private function {name}"))
    };
    let checked = function_named("risky_sum");
    assert!(executable.hir.blocks.iter().any(|block| matches!(
        &block.terminator,
        HirTerminator::Invoke {
            operation: HirFallibleOperation::Call {
                target: CallTarget::Local(target),
                ..
            },
            ..
        } if *target == checked
    )));
    let recover = function_named("recover");
    let summary = &executable.borrow_analysis.analysis.public_call_summaries[&recover];
    let FunctionReturnAliasSummary::Known(facts) = &summary.return_alias else {
        panic!("recover must publish its allocation facts");
    };
    assert!(facts.success.can_return());
    assert!(!facts.error.can_return());
    assert!(has_element_store(facts, &facts.success, 0, is_fresh));
    assert_eq!(
        summary.parameters[0].mutation,
        PublicCallMutationEffect::Writes
    );
}

#[test]
fn no_success_private_call_does_not_publish_structural_suffix_writes() {
    assert_no_success_private_call_skips_suffix("value + 2147483647", true);
}

#[test]
fn ordinary_no_success_call_does_not_publish_structural_suffix_writes() {
    assert_no_success_private_call_skips_suffix("value", false);
}

fn assert_no_success_private_call_skips_suffix(total: &str, has_error_lane: bool) {
    const SOURCE: &str = "stop {value I32  -> I32:\n\
            total = TOTAL_EXPRESSION\n\
            assert(false, [:stop [total]])\n\
            return total\n}\n\
        probe {rows ~[I32], value I32 :\n\
            stop(value)\n    ~rows.push(1)\n}\n\
        $runtime\n[:ok]\n";
    let source = SOURCE.replace("TOTAL_EXPRESSION", total);
    let (frontend, _) = compile_owned_service_fixture(&source, false, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = frontend
    else {
        panic!("no-success private call fixture should compile");
    };
    let (module, probe) = frontend
        .successful_module_views()
        .find_map(|module| {
            module
                .executable
                .hir
                .function_ids_by_private_origin
                .iter()
                .find(|(identity, _)| identity.defining_name() == "probe")
                .map(|(_, &function)| (module, function))
        })
        .expect("the private probe is analysed");
    let executable = &module.executable;
    let analysis = &executable.borrow_analysis.analysis;
    let summary = &analysis.public_call_summaries[&probe];
    let FunctionReturnAliasSummary::Known(facts) = &summary.return_alias else {
        panic!("probe must publish its exact lane facts");
    };
    assert_eq!(facts.error.can_return(), has_error_lane);
    assert!(!facts.success.can_return());
    assert_eq!(
        summary.parameters[0].mutation,
        PublicCallMutationEffect::NoWrite
    );

    let entry = executable
        .hir
        .functions
        .iter()
        .find(|function| function.id == probe)
        .unwrap()
        .entry;
    let entry = executable.hir.block(entry).unwrap();
    let suffix = if has_error_lane {
        let HirTerminator::Invoke {
            operation:
                HirFallibleOperation::Call {
                    target: CallTarget::Local(_),
                    ..
                },
            success,
            ..
        } = &entry.terminator
        else {
            panic!("the private stop call must install a failure lane");
        };
        let ruled_out = analysis.terminator_facts[&entry.id].ruled_out;
        assert!(ruled_out.success && !ruled_out.error);
        executable.hir.block(*success).unwrap()
    } else {
        let call = entry
            .statements
            .iter()
            .find(|statement| {
                matches!(
                    &statement.kind,
                    HirStatementKind::Call {
                        target: CallTarget::Local(_),
                        ..
                    }
                )
            })
            .expect("the private stop call must remain an ordinary statement");
        assert!(analysis.statement_facts[&call.id].ruled_out.success);
        entry
    };
    let write = suffix
        .statements
        .iter()
        .find(|statement| {
            matches!(
                &statement.kind,
                HirStatementKind::Call {
                    target: CallTarget::External(ExternalFunctionId::CollectionPushGrowable),
                    ..
                }
            )
        })
        .expect("the push must remain structurally present after the call");
    // Mandatory caller validation still checks the continuation after an inferred diverging
    // callee (neither lane returns); a callee returning only on the error lane keeps exact lane
    // reachability. Public summary effect publication excludes the suffix write either way.
    assert_eq!(
        analysis.statement_facts.contains_key(&write.id),
        !has_error_lane
    );
}

#[test]
fn a_specialised_call_borrows_an_argument_that_its_live_result_keeps() {
    // A generic body can't copy an unconstrained value, so the other result is unrelated text.
    for (result_type, result, expected) in [
        ("Item", "value", OptionalTransferStatus::Borrow),
        ("String", "\"fresh\"", OptionalTransferStatus::Transfer),
    ] {
        let source = format!(
            "Item = {{}}\n\
             same {{value Item -> {result_type}:\n    return {result}\n}}\n\
             probe {{ -> String:\n    text ~= \"hello\"\n    kept = same(text)\n    return copy kept\n}}\n\
             $runtime\n[:[probe()]]\n"
        );
        let (frontend, _) = compile_owned_service_fixture(&source, false, &[]);
        let CompilationOutcome::Success {
            value: frontend, ..
        } = frontend
        else {
            panic!("the specialised call fixture should compile");
        };
        let (module, call) = frontend
            .successful_module_views()
            .find_map(|module| {
                let blocks = &module.executable.hir.blocks;
                let mut statements = blocks.iter().flat_map(|block| &block.statements);
                let call = statements.find(|statement| {
                    matches!(
                        &statement.kind,
                        HirStatementKind::Call {
                            target: CallTarget::Generated(_),
                            ..
                        }
                    )
                })?;
                Some((module, call))
            })
            .expect("probe calls the specialised function");
        let HirStatementKind::Call { args, .. } = &call.kind else {
            unreachable!("the selected statement is a call");
        };
        let executable = &module.executable;
        let argument = executable.hir.expressions.values(*args)[0];
        let facts = &executable.borrow_analysis.analysis.statement_facts[&call.id].values;
        assert_eq!(
            facts.get(argument).unwrap().optional_transfer,
            expected,
            "{result}"
        );
    }
}

#[test]
fn private_lane_refresh_propagates_error_stores_around_local_recursion() {
    const SOURCE: &str = r#"stop {value I32  -> I32:
    total = value + 2147483647
    assert(false, [:stop [total]])
    return total
}

ping {rows ~[[I32]], child [I32], again Bool, value I32  -> I32:
    if again {
        return pong(~rows, child, true, value)
    }
    return 7
}

pong {rows ~[[I32]], child [I32], fail Bool, value I32  -> I32:
    if fail {
        ~rows.push(child)
        return stop(value)
    }
    return ping(~rows, child, false, value)
}

pruned {rows ~[[I32]], child [I32], value I32  -> Bool:
    result = calm(value) < calm(1) catch {
        ~rows.push(child)
        return true
    }
    return result
}

calm {value I32  -> I32:
    return value
}

$runtime
[:ok]
"#;
    use crate::compiler_frontend::hir::utils::for_each_terminator_target;
    use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
    use crate::compiler_frontend::tests::hir_fixture_support::lower_hir;
    use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;

    let is_push = |statement: &HirStatement| {
        matches!(
            &statement.kind,
            HirStatementKind::Call {
                target: CallTarget::External(ExternalFunctionId::CollectionPushGrowable),
                ..
            }
        )
    };
    {
        let (ast, mut paths, mut strings) = parse_single_file_ast(SOURCE);
        let registry = default_external_package_registry(&mut strings);
        let hir = lower_hir(ast, &mut strings, &mut paths, &registry);
        let handler = hir
            .catch_handlers
            .iter()
            .find(|record| {
                hir.side_table
                    .function_name_path(record.owner)
                    .and_then(|path| paths.component(path))
                    .is_some_and(|name| strings.resolve(name) == "pruned")
            })
            .expect("the comparison must lower a handler before lane installation")
            .handler
            .block;
        let block = hir.blocks.iter().find(|block| block.id == handler).unwrap();
        assert!(block.statements.iter().any(is_push));
        for block in &hir.blocks {
            for_each_terminator_target(&block.terminator, |target| {
                assert_ne!(target, handler, "the provisional handler must be unrouted");
            });
        }
    }
    let (frontend, warning_owner) = compile_owned_service_fixture(SOURCE, false, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = frontend
    else {
        panic!("the mutually recursive private calls must compile");
    };
    assert_final_allocation_facts_match_cold(&frontend, warning_owner.string_table());
    let module = frontend.successful_module_views().next().unwrap();
    let executable = &module.executable;
    let hir = &executable.hir;
    let function_named = |name| {
        hir.function_ids_by_private_origin
            .iter()
            .find_map(|(identity, &id)| (identity.defining_name() == name).then_some(id))
            .unwrap_or_else(|| panic!("missing local function {name}"))
    };
    let ping = function_named("ping");
    let pong = function_named("pong");
    let stop = function_named("stop");
    let edges = &module.link_facts.functions;
    assert!(edges.local_call_edges().any(|edge| edge == (ping, pong)));
    assert!(edges.local_call_edges().any(|edge| edge == (pong, ping)));
    assert!(hir.blocks.iter().any(|block| matches!(
        &block.terminator,
        HirTerminator::Invoke {
            operation: HirFallibleOperation::Call {
                target: CallTarget::Local(target),
                ..
            },
            ..
        } if *target == stop
    )));

    let summary = |function| &executable.borrow_analysis.analysis.public_call_summaries[&function];
    for function in [ping, pong] {
        let FunctionReturnAliasSummary::Known(facts) = &summary(function).return_alias else {
            panic!("the recursive calls must publish allocation facts");
        };
        assert!(facts.success.can_return());
        assert!(!has_element_store(facts, &facts.success, 0, |_| true));
        assert!(facts.error.can_return());
        assert!(stores_parameter(facts, &facts.error, 0, 1));
    }

    let pruned = summary(function_named("pruned"));
    let FunctionReturnAliasSummary::Known(facts) = &pruned.return_alias else {
        panic!("the ordinary comparison must publish allocation facts");
    };
    assert!(facts.success.can_return());
    assert!(!has_element_store(facts, &facts.success, 0, |_| true));
    assert!(!facts.error.can_return());
    assert_eq!(
        pruned.parameters[0].mutation,
        PublicCallMutationEffect::NoWrite
    );
    let pushes = hir
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter(|statement| is_push(statement))
        .count();
    assert_eq!(
        pushes, 1,
        "only pong's push survives; the unrouted catch is pruned"
    );
}

#[test]
fn private_lane_handler_widens_result_topology_through_generated_caller() {
    use crate::compiler_frontend::tests::borrow_fixture_support::summarize_prepared_call_allocations;
    use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

    const DECLARATIONS: &str = r#"Pair = (left [I32], right [I32])

late {value I32  -> I32:
    return value + 2147483647
}

select {flag Bool, a [I32], b [I32], value I32  -> Pair:
    total = late(value) catch {
        return Pair(a, a)
    }
    if flag {
        return Pair(a, b)
    }
    return Pair(b, a)
}
"#;
    let has_pair = |facts: &TypedCallAllocationFacts, parameters: [usize; 2]| {
        let a = entry_value(1, &[]);
        let b = entry_value(2, &[]);
        let distinct_arguments = |predicate| {
            let Predicate::Equal(IdentityKind::Allocation, left, right) = predicate else {
                return None;
            };
            let left = facts.ports.get(left.0 as usize);
            let right = facts.ports.get(right.0 as usize);
            ((left == Some(&a) && right == Some(&b)) || (left == Some(&b) && right == Some(&a)))
                .then_some(false)
        };
        lane_has_post_for(&facts.success, distinct_arguments, |post| {
            let Some((_, result)) = post.results.iter().find(|(slot, _)| *slot == 0) else {
                return false;
            };
            let ValueSource::Allocation(holder) = &result.source else {
                return false;
            };
            [CallField::Field(0), CallField::Field(1)]
                .into_iter()
                .zip(parameters)
                .all(|(field, parameter)| {
                    let expected = entry_value(parameter, &[]);
                    post.cells.iter().any(|(cell, edit)| {
                        let CellPort::Edge(object, selector) = cell else {
                            return false;
                        };
                        let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
                        object == holder
                            && *selector == field
                            && matches!(
                                values.as_slice(),
                                [Some(ValueRef { source: ValueSource::Allocation(source), .. })]
                                    if entry_is(facts, source, &expected)
                            )
                    })
                })
        })
    };
    let fixture = PreparedHirFixture::new(DECLARATIONS);
    let initial_hir = &fixture.hir;
    let select = initial_hir
        .functions
        .iter()
        .find(|function| {
            initial_hir
                .side_table
                .function_name_path(function.id)
                .and_then(|path| fixture.paths.component(path))
                .is_some_and(|name| fixture.strings.resolve(name) == "select")
        })
        .expect("select must lower before lane installation")
        .id;
    let initial = summarize_prepared_call_allocations(&fixture)
        .expect("initial allocation facts must converge");
    let FunctionReturnAliasSummary::Known(before) =
        &initial.analysis.public_call_summaries[&select].return_alias
    else {
        panic!("ordinary exits must publish their result sources");
    };
    assert!(before.success.can_return());
    assert!(has_pair(before, [1, 2]));
    assert!(has_pair(before, [2, 1]));
    assert!(!has_pair(before, [1, 1]));

    let source = format!(
        "{DECLARATIONS}\n\
        T = {{}}\n\
        relay {{flag Bool, a [I32], b [I32], value I32, marker T  -> Pair:\n\
            return select(flag, a, b, value)\n}}\n\
        chosen = relay(true, [1], [2], 2, \"generated\")\n\
        $runtime\n[:[chosen.left.length()]]\n"
    );
    let (frontend, warning_owner) = compile_owned_service_fixture(&source, false, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = frontend
    else {
        panic!("routed sharing witness must compile");
    };
    assert_final_allocation_facts_match_cold(&frontend, warning_owner.string_table());
    let relay = frontend
        .project
        .generated
        .sidecars()
        .find(|sidecar| sidecar.identity.declaration().defining_name() == "relay")
        .expect("the generated caller must be published");
    let executable = &relay.module.executable;
    let root = executable.hir.function_ids_by_generated[&relay.identity];
    let FunctionReturnAliasSummary::Known(after) =
        &executable.borrow_analysis.analysis.public_call_summaries[&root].return_alias
    else {
        panic!("the caller must publish its result topology");
    };
    assert!(has_pair(after, [1, 2]));
    assert!(has_pair(after, [2, 1]));
    assert!(has_pair(after, [1, 1]));
    assert!(
        executable
            .hir
            .module_private_call_summaries
            .iter()
            .any(|(identity, summary)| {
                identity.defining_name() == "select"
                    && summary
                        .return_alias
                        .facts()
                        .is_some_and(|facts| has_pair(facts, [1, 1]))
            })
    );
}

#[test]
fn private_lane_refresh_handles_a_write_through_a_newly_reachable_holder() {
    const SOURCE: &str = r#"Holder = (items [I32])

produce {value I32  -> Holder:
    total = value + 2147483647
    empty [Holder] = []
    item = empty.get(total) catch {
        assert(false, "empty")
    }
    return item
}

recover {holder ~Holder, value I32  -> Holder:
    return produce(value) catch then holder
}

probe {holder ~Holder, value I32  -> [I32]:
    selected ~= recover(~holder, value)
    ~selected.items = [7]
    return selected.items
}
$runtime
[:ok]
"#;
    {
        use crate::compiler_frontend::tests::borrow_fixture_support::summarize_prepared_call_allocations;
        use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

        // Before lane installation, the lookup on the known-empty literal cannot return a
        // holder. Only installing `produce`'s escaping error makes the recovery arm reachable.
        let fixture = PreparedHirFixture::new(SOURCE);
        let hir = &fixture.hir;
        let initial = summarize_prepared_call_allocations(&fixture)
            .expect("initial allocation facts must converge");
        let facts = |name: &str| {
            let function = hir
                .functions
                .iter()
                .find(|function| {
                    hir.side_table
                        .function_name_path(function.id)
                        .and_then(|path| fixture.paths.component(path))
                        .is_some_and(|component| fixture.strings.resolve(component) == name)
                })
                .expect("the function lowers before lane installation");
            let FunctionReturnAliasSummary::Known(facts) =
                &initial.analysis.public_call_summaries[&function.id].return_alias
            else {
                panic!("{name} must publish known facts before installation");
            };
            facts.clone()
        };
        for name in ["produce", "recover", "probe"] {
            assert_eq!(
                facts(name).success,
                Lane::Bottom,
                "{name} before lane installation"
            );
        }
    }
    let (frontend, warning_owner) = compile_owned_service_fixture(SOURCE, false, &[]);
    let CompilationOutcome::Success {
        value: frontend, ..
    } = frontend
    else {
        panic!("the write through the recovered holder is valid and must converge to acceptance");
    };
    assert_final_allocation_facts_match_cold(&frontend, warning_owner.string_table());
    let probe = frontend
        .successful_module_views()
        .find_map(|module| {
            let (_, id) = module
                .executable
                .hir
                .function_ids_by_private_origin
                .iter()
                .find(|(identity, _)| identity.defining_name() == "probe")?;
            module
                .executable
                .borrow_analysis
                .analysis
                .public_call_summaries
                .get(id)
        })
        .expect("the private probe must retain its summary");
    let FunctionReturnAliasSummary::Known(facts) = &probe.return_alias else {
        panic!("probe must publish its exact lane facts");
    };
    assert!(facts.success.can_return());
    // A recovered holder allows the write to replace the old items, not join them.
    let holder = entry_value(0, &[]);
    assert!(lane_has_post(&facts.success, |post| {
        let Some((_, returned)) = post.results.iter().find(|(slot, _)| *slot == 0) else {
            return false;
        };
        is_fresh(&returned.source)
            && post.cells.iter().any(|(cell, edit)| {
                matches!(cell, CellPort::Edge(object, CallField::Field(0)) if entry_is(facts, object, &holder))
                    && matches!(
                        edit,
                        CellPost::Replace(values)
                            if matches!(values.as_slice(), [Some(value)] if value.source == returned.source)
                    )
            })
    }));
    let old_items = entry_value(0, &[CallField::Field(0)]);
    assert!(!lane_has_post(&facts.success, |post| {
        post.results.iter().any(|(_, result)| {
            matches!(&result.source, ValueSource::Allocation(object) if entry_is(facts, object, &old_items))
        })
    }));
}

#[path = "byte_encoding_tests.rs"]
mod byte_encoding_tests;

#[path = "constraint_summary_tests.rs"]
mod constraint_summary_tests;
