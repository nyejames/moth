use super::index::SparseFunction;
use crate::compiler_frontend::analysis::borrow_checker::{BorrowCheckError, BorrowChecker};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::functions::HirFunction;
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, EntryPort, ObjectRef, PortId, Post, TypedCallAllocationFacts, ValueSource,
    lane::Lane,
};
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, CallField, FunctionReturnAliasSummary, PublicCallParameterSummary,
    allocation_outcomes,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModulePrivateExecutableCategory,
    ModulePrivateExecutableIdentity, ModuleRootRole, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
use rustc_hash::FxHashMap;
use std::convert::Infallible;

pub(super) fn build_sparse_index_for_test(
    checker: &mut BorrowChecker<'_>,
) -> Result<FxHashMap<FunctionId, SparseFunction>, BorrowCheckError> {
    checker.public_call_summaries =
        BorrowChecker::seed_public_call_summaries(checker.module, &checker.diagnostics)?;
    SparseFunction::build_sparse(checker)
}

pub(in super::super) fn admit_local_allocation<'a>(
    checker: &BorrowChecker<'_>,
    function: &HirFunction,
    parameters: &'a [PublicCallParameterSummary],
    facts: &'a TypedCallAllocationFacts,
) -> Result<CallAllocationAdmission<'a>, InfrastructureFailure> {
    let admission = CallAllocationAdmission::new(
        parameters,
        Some(facts),
        Some(allocation_outcomes(&function.return_contract)),
    )?;
    facts.validate_layout_after_shape(&checker.local_allocation_layout(function))?;
    Ok(admission)
}

pub(super) struct ResultFixture(pub(super) PreparedHirFixture);

impl ResultFixture {
    pub(super) fn new(source: &str) -> Self {
        Self(PreparedHirFixture::new(source))
    }

    pub(super) fn checker(&self) -> BorrowChecker<'_> {
        Self::checker_for(&self.0)
    }

    pub(super) fn checker_for(fixture: &PreparedHirFixture) -> BorrowChecker<'_> {
        BorrowChecker::new(
            &fixture.hir,
            &fixture.hir.type_environment,
            &fixture.packages,
            &fixture.paths,
            &fixture.strings,
        )
        .with_type_projection(&fixture.type_projection())
    }

    pub(super) fn indexed(&self) -> (BorrowChecker<'_>, FxHashMap<FunctionId, SparseFunction>) {
        let mut checker = self.checker();
        let indexes = build_sparse_index_for_test(&mut checker).expect("sparse index");
        (checker, indexes)
    }

    pub(super) fn with_results(
        &self,
        check: impl FnOnce(&dyn Fn(&str) -> FunctionId, &BorrowChecker<'_>),
    ) {
        let mut checker = self.checker();
        checker.build_public_call_summaries().unwrap();
        let by_name = |name: &str| named_function(&checker, name).id;
        check(&by_name, &checker);
    }
}

pub(super) fn named_function<'a>(checker: &BorrowChecker<'a>, name: &str) -> &'a HirFunction {
    checker
        .module
        .functions
        .iter()
        .find(|function| {
            checker.module.side_table.resolve_function_name(
                function.id,
                checker.path_fork,
                checker.string_table,
            ) == Some(name)
        })
        .unwrap_or_else(|| panic!("fixture should lower function {name}"))
}

pub(super) fn use_generated_call(
    fixture: &mut ResultFixture,
    provider: FunctionId,
) -> GeneratedFunctionIdentity {
    let identity = GeneratedFunctionIdentity::new(
        GeneratedDeclarationIdentity::ModulePrivate(ModulePrivateExecutableIdentity::new(
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("result-path-tests"),
                "main".to_owned(),
                ModuleRootRole::Normal,
            ),
            "@entry.moth".to_owned(),
            ModulePrivateExecutableCategory::GenericFunction,
            format!("provider_{}", provider.0),
            None,
        )),
        Box::new([]),
        Box::new([]),
    );
    let target = fixture
        .0
        .hir
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.statements)
        .find_map(|statement| match &mut statement.kind {
            HirStatementKind::Call { target, .. } if *target == CallTarget::Local(provider) => {
                Some(target)
            }
            _ => None,
        })
        .expect("the caller must call the declared provider");
    *target = CallTarget::Generated(Box::new(identity.clone()));
    identity
}

pub(super) fn with_results(
    source: &str,
    check: impl FnOnce(&dyn Fn(&str) -> FunctionId, &BorrowChecker<'_>),
) {
    ResultFixture::new(source).with_results(check);
}

pub(super) fn facts<'a>(
    checker: &'a BorrowChecker<'_>,
    function: FunctionId,
) -> &'a TypedCallAllocationFacts {
    let FunctionReturnAliasSummary::Known(facts) =
        &checker.public_call_summaries[&function].return_alias
    else {
        panic!("local HIR should publish a known summary");
    };
    facts
}

pub(super) fn for_each_post(lane: &Lane, mut visit: impl FnMut(&Post)) {
    lane.visit_compatible(
        crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::empty(),
        |_| Ok::<_, Infallible>(None),
        |_, product| {
            for post in product
                .components()
                .iter()
                .flat_map(|component| &component.alternatives)
            {
                visit(post);
            }
            Ok(())
        },
    )
    .unwrap();
}

pub(super) fn entry(
    facts: &TypedCallAllocationFacts,
    parameter: usize,
    path: &[CallField],
) -> Option<ObjectRef> {
    entry_value_port(&facts.ports, parameter, path).map(ObjectRef::Entry)
}

pub(super) fn entry_value_port(
    ports: &[EntryPort],
    parameter: usize,
    path: &[CallField],
) -> Option<PortId> {
    ports
        .iter()
        .position(|port| {
            matches!(port, EntryPort::Value { parameter: index, path: entry }
                if *index == parameter && entry.as_ref() == path)
        })
        .map(|port| PortId(port as u32))
}

pub(super) fn allocation(source: &ValueSource) -> Option<ObjectRef> {
    match source {
        ValueSource::Allocation(object) => Some(object.clone()),
        ValueSource::Scalar(_) => None,
    }
}

pub(super) fn cell_objects(post: &Post, cell: &CellPort) -> Option<Vec<ObjectRef>> {
    post.cells.iter().find_map(|(target, edit)| {
        if target != cell {
            return None;
        }
        let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
        Some(
            values
                .iter()
                .flatten()
                .filter_map(|value| allocation(&value.source))
                .collect(),
        )
    })
}

pub(super) fn result_objects(
    facts: &TypedCallAllocationFacts,
    post: &Post,
    slot: usize,
    path: &[CallField],
) -> Vec<ObjectRef> {
    let mut values: Vec<_> = post
        .results
        .iter()
        .filter_map(|(index, value)| {
            (*index == slot)
                .then(|| allocation(&value.source))
                .flatten()
        })
        .collect();
    for &selector in path {
        values = values
            .into_iter()
            .flat_map(|holder| {
                cell_objects(post, &CellPort::Edge(holder.clone(), selector)).unwrap_or_else(|| {
                    let ObjectRef::Entry(port) = holder else {
                        return Vec::new();
                    };
                    let EntryPort::Value { parameter, path } = &facts.ports[port.0 as usize] else {
                        return Vec::new();
                    };
                    let mut path = path.to_vec();
                    path.push(selector);
                    entry(facts, *parameter, &path).into_iter().collect()
                })
            })
            .collect();
    }
    values
}

pub(super) fn has_result_entry(
    facts: &TypedCallAllocationFacts,
    slot: usize,
    path: &[CallField],
    parameter: usize,
    entry_path: &[CallField],
) -> bool {
    let Some(source) = entry(facts, parameter, entry_path) else {
        return false;
    };
    let mut found = false;
    for_each_post(&facts.success, |post| {
        found |= result_objects(facts, post, slot, path).contains(&source);
    });
    found
}

pub(super) fn has_fresh_result(
    facts: &TypedCallAllocationFacts,
    slot: usize,
    path: &[CallField],
) -> bool {
    let mut found = false;
    for_each_post(&facts.success, |post| {
        found |= result_objects(facts, post, slot, path)
            .iter()
            .any(|value| !matches!(value, ObjectRef::Entry(_)));
    });
    found
}

pub(super) fn has_entry_cell_write(
    facts: &TypedCallAllocationFacts,
    target: (usize, &[CallField]),
    source: Option<(usize, &[CallField])>,
) -> bool {
    let Some((&selector, holder_path)) = target.1.split_last() else {
        return false;
    };
    let Some(holder) = entry(facts, target.0, holder_path) else {
        return false;
    };
    let cell = CellPort::Edge(holder, selector);
    let mut found = false;
    for_each_post(&facts.success, |post| {
        found |= cell_objects(post, &cell).is_some_and(|values| match source {
            Some((parameter, path)) => {
                entry(facts, parameter, path).is_some_and(|source| values.contains(&source))
            }
            None => values
                .iter()
                .any(|value| !matches!(value, ObjectRef::Entry(_))),
        });
    });
    found
}
