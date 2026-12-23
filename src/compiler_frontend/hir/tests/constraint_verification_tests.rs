use super::*;
use crate::compiler_frontend::module_compilation::generated::{
    CompletedGeneratedFunction, GeneratedFunctionTransaction, KnownGeneratedFunctions,
};
use crate::compiler_frontend::semantic_identity::StablePackageIdentity;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId};
use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
use crate::compiler_frontend::tests::hir_fixture_support::lower_hir;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
use rustc_hash::FxHashMap;

/// One span in a fixed test source.
fn exact_span(start: u32, length: u32) -> SourceSpan {
    let mut extended = ExtendedSpanBuilder::new();
    let local =
        LocalSpan::exact(start, length, &mut extended).expect("test span sits below the limit");
    SourceSpan::new(SourceId::from_index(1), local)
}

/// A witness that crosses a sidecar boundary keeps each label in its owning source domain.
#[test]
fn a_cross_module_witness_label_names_its_own_source_domain() {
    let boundary_owner =
        FrozenIdentityHandle::for_domain(StablePackageIdentity::project_local("boundary"));
    let helper_owner =
        FrozenIdentityHandle::for_domain(StablePackageIdentity::project_local("helper"));
    let owners = [
        None,
        Some(boundary_owner.clone()),
        Some(helper_owner.clone()),
    ];
    let constraint = exact_span(0, 5);
    let boundary_hop = exact_span(10, 5);
    let base_hop = exact_span(20, 5);
    let evidence = exact_span(30, 3);
    let draft = invalid_source_constraint(
        InvalidSourceConstraintReason::FastOperation,
        None,
        None,
        ConstraintSite {
            span: constraint,
            origin: ConstraintOrigin::Authored {
                required_by_trait: false,
            },
        },
        Some(evidence),
        &[Some(boundary_hop), Some(base_hop)],
    );
    let owner_of = |module: usize| owners[module].as_ref();
    let draft = attach_label_owner(
        draft,
        0,
        WitnessSpan {
            module_index: 1,
            span: boundary_hop,
        },
        owner_of,
    );
    let draft = attach_label_owner(
        draft,
        1,
        WitnessSpan {
            module_index: 0,
            span: base_hop,
        },
        owner_of,
    );
    let draft = attach_label_owner(
        draft,
        2,
        WitnessSpan {
            module_index: 2,
            span: evidence,
        },
        owner_of,
    );

    assert!(
        draft.has_label_at_with_owner(Some(boundary_hop), Some(&boundary_owner)),
        "a boundary-module hop names the boundary module's declaring domain"
    );
    assert!(
        draft.has_label_at_with_owner(Some(base_hop), None),
        "the base module has no frozen handle and keeps live-resolution labels"
    );
    assert!(
        draft.has_label_at_with_owner(Some(evidence), Some(&helper_owner)),
        "the evidence label names the module that owns its source domain"
    );
    assert!(
        !draft.has_label_at_with_owner(Some(evidence), Some(&boundary_owner)),
        "the evidence label must not fall back to the boundary's domain"
    );
}

/// Lower one source into a base module and ask for the verification snapshot.
fn builds_universe(source: &str) -> Result<bool, InfrastructureFailure> {
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
    let records: Vec<CompletedGeneratedFunction> = Vec::new();
    let by_identity = FxHashMap::default();
    let known = KnownGeneratedFunctions::new(&records, &by_identity);
    let transaction = GeneratedFunctionTransaction::new(known);
    let report = BorrowCheckReport::default();
    ConstraintUniverse::build(&hir, &report, &transaction, registry.as_ref())
        .map(|universe| universe.is_some())
}

#[test]
fn an_unconstrained_module_skips_the_verification_universe() {
    let mut source = String::new();
    for index in 0..32 {
        source.push_str(&format!(
            "plain_{index} {{value I32  -> I32:\n    return value\n}}\n\n"
        ));
    }
    let built = builds_universe(&source).expect("no boundary means no snapshot");
    assert!(
        !built,
        "a module without boundaries must not pay for per-function analysis"
    );
}

#[test]
fn a_boundary_without_a_call_summary_is_an_infrastructure_failure() {
    let error = builds_universe("plain {must NOT_USE_FAST_MATH -> I32:\n    return 1\n}\n")
        .expect_err("a boundary requires a call summary");
    assert!(
        format!("{error:?}").contains("found no call summary"),
        "missing summaries must never default to ordinary, total evidence: {error:?}"
    );
}
