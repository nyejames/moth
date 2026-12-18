//! Folded host-call transport fixtures.
//!
//! WHAT: proves that the result slots of a trusted folded host call survive the AST, HIR, JS,
//! constant-storage and export/import boundaries. Slots come from the real `materialise_success_slots`
//! and the carrier is committed by the same helper `fold_root` uses.
//! WHY: the single-value path is covered elsewhere. Multi-slot and optional slots only reach these
//! later boundaries through the carrier, so each boundary needs its own check. No second evaluator
//! and no public Core API are used.

use super::*;
use crate::backends::backend_feature_validation::{
    BackendFeatureValidationInput, validate_hir_backend_feature_support,
};
use crate::backends::external_package_validation::BackendTarget;
use crate::backends::js::test_symbol_helpers::expected_dev_local_name;
use crate::backends::js::{JsLoweringConfig, lower_hir_to_js};
use crate::backends::wasm::backend::lower_hir_to_wasm_module;
use crate::backends::wasm::request::WasmBackendRequest;
use crate::compiler_frontend::analysis::numeric_proofs::NumericProofs;
use crate::compiler_frontend::ast::ast_nodes::{MultiBindTargetKind, NodeKind};
use crate::compiler_frontend::ast::const_eval::external_calls::materialise_success_slots;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValueCandidate, ConstValueId, ConstValueMetadata, ConstValuePayload,
    ConstValueStore, ConstValueStoreError,
};
use crate::compiler_frontend::ast::expressions::call_argument::{CallAccessMode, CallArgument};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, MapEntry,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstRecordState;
use crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::values::{
    FoldedValueMaterialiser, materialize_public_folded_value,
};
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::statements::value_production::expression_build::{
    commit_constant_result_block, constant_result_block_slots,
};
use crate::compiler_frontend::ast::statements::value_production::types::{
    ProducedValues, ValueLexicalScope,
};
use crate::compiler_frontend::builtins::CollectionBuiltinOp;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity, CanonicalTypeProjectionContext,
    NominalOriginResolver, intern_canonical_builtin,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::UnsupportedBackendFeatureView;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, DiagnosticBag, InvalidMutableAccessReason, UnsupportedBackendFeatureReason,
};
use crate::compiler_frontend::datatypes::definitions::{CustomTypeDefinition, FieldDefinition};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{NominalTypeId, TypeId, builtin_type_ids};
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::external_packages::{
    CallTarget, ConstEvalLeafType, ConstEvalSlotType, ExternalFunctionId, ExternalPackageRegistry,
};
use crate::compiler_frontend::folded_value::{
    FoldedAllocationDefinition, FoldedValueGenericParameterResolver, FoldedValueProjectionContext,
    OwnedFoldedString, PublicFoldedField, PublicFoldedValue, convert_const_value_to_folded_value,
};
use crate::compiler_frontend::hir::expressions::{
    HirExpressionKind, HirVariantCarrier, OPTION_SOME_VARIANT_INDEX, ValueKind,
};
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::reachability::{
    collect_module_function_link_facts, collect_reachability_from_function_link_facts,
};
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::hir::validate_hir_module;
use crate::compiler_frontend::paths::module_resources::ResourceId;
use crate::compiler_frontend::paths::resource_identity::StableResourceOriginId;
use crate::compiler_frontend::semantic_identity::OriginTypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
};
use crate::compiler_frontend::tests::ast_fixture_support::{
    entry_start_node, fresh_success_returns, function_node, node, symbol,
};
use crate::compiler_frontend::tests::borrow_fixture_support::{
    assert_invalid_mutable_access_reason, run_borrow_checker_with_types,
};
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
use crate::compiler_frontend::tests::type_id_fixture_support::multi_bind_target;
use crate::compiler_frontend::tests::type_id_fixture_support::{
    build_ast_with_registered_types, lower_ast,
};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

fn child(
    parent: PathId,
    name: &str,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> PathId {
    path_fork
        .try_intern_child(parent, string_table.intern(name))
        .expect("test path fits")
}

/// Interns the `main.moth` module root path that fixture declarations hang from.
fn entry_path(path_fork: &mut PathInternerFork, string_table: &mut StringTable) -> PathId {
    symbol("main.moth", path_fork, string_table)
}

fn no_returns() -> FunctionSignature {
    FunctionSignature {
        parameters: vec![],
        return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots([], None)),
    }
}

fn i32_value(value: i64) -> FixedScalarValue {
    FixedScalarValue::signed(FixedScalar::I32, value).expect("test I32 value fits the I32 domain")
}

fn i32_payload(value: i64) -> ConstValuePayload {
    ConstValuePayload::FixedScalar(i32_value(value))
}

fn slot(leaf: ConstEvalLeafType, optional: bool) -> ConstEvalSlotType {
    ConstEvalSlotType { leaf, optional }
}

/// Runs the real slot materialiser over a folded host call and stages the resulting roots.
fn stage_call_slots(
    builder: &AstExpressionBuilder,
    constants: &mut ConstValueStore,
    call: ExprId,
    slots: &[ConstEvalSlotType],
    payloads: Vec<Option<ConstValuePayload>>,
) -> Vec<ConstValueId> {
    let view = builder.view(call).expect("test host call should be stored");
    let provenance = SyntheticInterfaceProvenance::empty();
    constants
        .stage_values(
            |values| -> Result<Option<Vec<ConstValueId>>, ConstantFoldError> {
                let mut ids = Vec::new();
                materialise_success_slots(
                    slots,
                    view.success_types(),
                    payloads.into_iter(),
                    view,
                    &provenance,
                    values,
                    &mut ids,
                )?;
                Ok(Some(ids))
            },
        )
        .expect("materialised slots should stage")
        .expect("staged slots should be selected")
}

/// Replaces `call` with the carrier `fold_root` builds for a multi-result folded host call.
fn folded_host_carrier(
    builder: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    call: ExprId,
    slots: &[ConstEvalSlotType],
    payloads: Vec<Option<ConstValuePayload>>,
) -> ExprId {
    let results = stage_call_slots(builder, constants, call, slots, payloads);
    let (success, value_mode) = {
        let view = builder.view(call).expect("test host call should be stored");
        (view.success_shape(), view.value_mode())
    };
    let carrier = commit_constant_result_block(builder, call, &results, PathId::ROOT, None)
        .expect("folded slots should commit their result block")
        .id();
    let carrier_view = builder
        .view(carrier)
        .expect("committed carrier should be stored");
    assert_eq!(
        carrier_view.success_shape(),
        success,
        "carrier should keep the call's success shape"
    );
    assert_eq!(
        carrier_view.value_mode(),
        value_mode,
        "carrier should keep the call's value mode"
    );
    let decoded = constant_result_block_slots(carrier_view)
        .expect("valid Host carrier")
        .expect("folded-result origin")
        .collect::<Result<Vec<_>, _>>()
        .expect("ordered constant rows");
    assert_eq!(decoded, results);
    carrier
}

/// A folded host call must reach HIR as constants, never as a host call statement.
fn assert_no_host_call(module: &HirModule) {
    let has_call = module
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .any(|statement| matches!(statement.kind, HirStatementKind::Call { .. }));
    assert!(
        !has_call,
        "folded host call should not lower to a HIR call statement"
    );
}

/// Every ordinary write in the module as `(target, value)`, in block and statement order.
fn ordered_writes(module: &HirModule) -> Vec<(HirWriteTarget, HirValueId)> {
    module
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(|statement| match statement.kind {
            HirStatementKind::Write { target, value } => Some((target, value)),
            _ => None,
        })
        .collect()
}

/// The single value that defines `local`. A local defined by a jump argument takes the value of
/// its source local, so the search follows that chain back to the expression that produced it.
fn defining_value(module: &HirModule, local: LocalId) -> HirValueId {
    let writes: Vec<HirValueId> = ordered_writes(module)
        .into_iter()
        .filter(|(target, _)| match target {
            HirWriteTarget::DefineLocal(defined) => *defined == local,
            HirWriteTarget::AssignPlace(place) => place.root == local,
        })
        .map(|(_, value)| value)
        .collect();
    let moved_from: Vec<LocalId> = module
        .blocks
        .iter()
        .filter_map(|block| match &block.terminator {
            HirTerminator::Jump { args, .. } => Some(args),
            _ => None,
        })
        .flatten()
        .filter(|argument| argument.destination == local)
        .map(|argument| argument.source)
        .collect();
    match (writes.as_slice(), moved_from.as_slice()) {
        ([value], []) => *value,
        ([], [source]) => defining_value(module, *source),
        _ => panic!(
            "local {local:?} should have one definition, found {} writes, {} jump args",
            writes.len(),
            moved_from.len()
        ),
    }
}

/// Follows local loads back to the expression that actually produced the value.
fn resolved_value(module: &HirModule, value: HirValueId) -> HirValueId {
    match &module.expressions.expression(value).kind {
        HirExpressionKind::Load(place) => {
            resolved_value(module, defining_value(module, place.root))
        }
        _ => value,
    }
}

fn resolved_kind(module: &HirModule, value: HirValueId) -> &HirExpressionKind {
    &module
        .expressions
        .expression(resolved_value(module, value))
        .kind
}

/// Whether `value` resolves to the I32 constant `expected`.
fn is_i32_constant(module: &HirModule, value: HirValueId, expected: i64) -> bool {
    matches!(
        resolved_kind(module, value),
        HirExpressionKind::FixedScalar(actual) if *actual == i32_value(expected)
    )
}

/// The HIR local whose source name is `name`.
fn local_named(
    module: &HirModule,
    name: &str,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
) -> LocalId {
    module
        .blocks
        .iter()
        .flat_map(|block| &block.locals)
        .find(|local| {
            module
                .side_table
                .resolve_local_name(local.id, path_fork, string_table)
                == Some(name)
        })
        .map(|local| local.id)
        .unwrap_or_else(|| panic!("HIR should declare a local named `{name}`"))
}

/// Nominal origins are never reached by these fixtures: the payloads are builtin types only.
struct NoNominalOrigins;

impl NominalOriginResolver for NoNominalOrigins {
    fn resolve_nominal_origin(
        &self,
        _nominal_id: NominalTypeId,
    ) -> Result<OriginTypeId, InfrastructureFailure> {
        Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "transport fixture has no nominal origins",
        ))
    }
}

/// Consumer side of the import. Builtin canonical types intern into the consumer's own environment.
struct ConsumerFixtureMaterialiser {
    type_environment: TypeEnvironment,
    path_fork: PathInternerFork,
}

impl FoldedValueMaterialiser for ConsumerFixtureMaterialiser {
    fn intern_resource_origin(
        &mut self,
        _origin: &StableResourceOriginId,
        _span: Option<SourceSpan>,
    ) -> Result<ResourceId, InfrastructureFailure> {
        Err(InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "transport fixture has no resource origins",
        ))
    }

    fn intern_canonical_type(
        &mut self,
        identity: &CanonicalTypeIdentity,
        _string_table: &mut StringTable,
    ) -> Result<TypeId, ConstValueStoreError> {
        match identity {
            CanonicalTypeIdentity::Builtin(builtin) => {
                intern_canonical_builtin(*builtin, &mut self.type_environment).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "builtin should intern in the consumer",
                    )
                    .into()
                })
            }
            CanonicalTypeIdentity::Collection {
                element,
                fixed_capacity,
            } => {
                let element = self.intern_canonical_type(element, _string_table)?;
                Ok(self
                    .type_environment
                    .intern_collection(element, *fixed_capacity))
            }
            CanonicalTypeIdentity::OrderedMap { key, value } => {
                let key = self.intern_canonical_type(key, _string_table)?;
                let value = self.intern_canonical_type(value, _string_table)?;
                Ok(self.type_environment.intern_map(key, value))
            }
            _ => Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "transport fixture imports builtin, collection and map types only",
            )
            .into()),
        }
    }

    fn path_fork(&mut self) -> &mut PathInternerFork {
        &mut self.path_fork
    }

    fn type_environment(&self) -> &TypeEnvironment {
        &self.type_environment
    }
}

#[test]
fn folded_graph_round_trips_shared_coercions_and_shared_inner_allocations() {
    let mut provider_types = TypeEnvironment::new();
    let scalar = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let inner_type = provider_types.intern_collection(scalar, Some(2));
    let outer_type = provider_types.intern_collection(scalar, None);
    let root_type = provider_types.intern_collection(outer_type, None);
    let provenance = |name| {
        SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
            SyntheticInterfaceClass::ProjectContext,
            "project",
            name,
        ))
    };
    let first = provenance("first");
    let repeat = provenance("repeat");
    let other = provenance("other");
    let metadata = |ty, provenance| {
        let mut metadata = ConstValueMetadata::resolved(ty, None, ValueMode::ImmutableOwned);
        metadata.synthetic_interface_provenance = provenance;
        metadata
    };
    let mut provider = ConstValueStore::default();
    let root = provider
        .stage_values(|candidate| {
            let inner = candidate.insert_value(
                metadata(inner_type, SyntheticInterfaceProvenance::empty()),
                ConstValuePayload::Collection(Vec::new()),
            )?;
            let wrapper = candidate.insert_value(
                metadata(outer_type, first.clone()),
                ConstValuePayload::Coerced(inner),
            )?;
            let occurrence = candidate
                .insert_shared_occurrence(metadata(outer_type, repeat.clone()), wrapper)?;
            let distinct = candidate.insert_value(
                metadata(outer_type, other.clone()),
                ConstValuePayload::Coerced(inner),
            )?;
            candidate
                .insert_value(
                    metadata(root_type, SyntheticInterfaceProvenance::empty()),
                    ConstValuePayload::Collection(vec![wrapper, occurrence, distinct]),
                )
                .map(Some)
        })
        .unwrap()
        .unwrap();
    let mut strings = StringTable::new();
    let paths = PathInternerFork::empty();
    let registry = ExternalPackageRegistry::new();
    let projection = CanonicalTypeProjectionContext::new(
        &NoNominalOrigins,
        &FoldedValueGenericParameterResolver,
        &registry,
    );
    let graph = convert_const_value_to_folded_value(
        &provider,
        root,
        &FoldedValueProjectionContext {
            type_environment: &provider_types,
            string_table: &strings,
            projection_context: &projection,
            path_fork: &paths,
            resources: None,
        },
    )
    .expect("the graph should project to owned folded data");

    let mut importer = ConsumerFixtureMaterialiser {
        type_environment: TypeEnvironment::new(),
        path_fork: PathInternerFork::empty(),
    };
    let expected_inner = importer.type_environment.intern_collection(scalar, Some(2));
    let expected_outer = importer.type_environment.intern_collection(scalar, None);
    let expected_root = importer
        .type_environment
        .intern_collection(expected_outer, None);
    let mut imported = ConstValueStore::default();
    let root = materialize_public_folded_value(
        &mut importer,
        &graph,
        expected_root,
        &mut imported,
        &mut strings,
        None,
    )
    .expect("the graph should decode in the consumer");
    let Some(ConstValuePayload::Collection(wrappers)) = imported.payload(root) else {
        panic!("expected three retyped collection occurrences");
    };
    let &[left, again, right] = wrappers.as_slice() else {
        panic!("expected two allocations, the first referenced twice");
    };
    assert_eq!(imported.shared_allocation(again), Some(left));
    assert_ne!(left, right);
    assert_eq!(imported.shared_allocation(right), Some(right));
    let inner = |row, provenance| {
        let metadata = imported
            .metadata(row)
            .expect("coercion occurrence metadata");
        assert_eq!(metadata.type_id, expected_outer);
        assert_eq!(metadata.synthetic_interface_provenance, provenance);
        let Some(ConstValuePayload::Coerced(inner)) = imported.payload(row) else {
            panic!("retyping must survive when the nested allocation is shared");
        };
        assert_eq!(imported.metadata(*inner).unwrap().type_id, expected_inner);
        imported
            .shared_allocation(*inner)
            .expect("the inner allocation is shared")
    };
    assert_eq!(inner(left, first.clone()), inner(again, repeat));
    assert_eq!(inner(left, first), inner(right, other));

    let mut paths = importer.path_fork;
    let scope = entry_path(&mut paths, &mut strings);
    let graph = child(scope, "graph", &mut paths, &mut strings);
    let writer = child(scope, "writer", &mut paths, &mut strings);
    let observer = child(scope, "observer", &mut paths, &mut strings);
    let mut builder = AstExpressionBuilder::new().unwrap();
    let call = builder
        .host_function_call_with_typed_arguments(
            ExternalFunctionId::IoPrint,
            vec![],
            vec![expected_root, expected_outer, expected_outer],
            false,
            None,
        )
        .unwrap();
    // The outer collection exercises postorder lowering. Its two exposed views also reach
    // ordered result slots: the first shares the wrapper; the third only shares its storage.
    let binding =
        commit_constant_result_block(&mut builder, call.id(), &[root, left, right], scope, None)
            .unwrap();
    let targets = [
        (graph, expected_root, ValueMode::ImmutableOwned),
        (writer, expected_outer, ValueMode::MutableOwned),
        (observer, expected_outer, ValueMode::ImmutableOwned),
    ]
    .map(|(path, ty, mode)| {
        multi_bind_target(path, ty, mode, MultiBindTargetKind::Declaration, None)
    });
    let writer_ref = builder
        .reference_with_type_id(
            writer,
            expected_outer,
            None,
            ValueMode::MutableOwned,
            ConstRecordState::RuntimeValue,
        )
        .unwrap();
    let observer_ref = builder
        .reference_with_type_id(
            observer,
            expected_outer,
            None,
            ValueMode::ImmutableOwned,
            ConstRecordState::RuntimeValue,
        )
        .unwrap();
    let item = builder
        .fixed_scalar(&mut imported, i32_value(1), None, ValueMode::ImmutableOwned)
        .unwrap();
    let push = builder
        .collection_builtin_call_with_typed_arguments(
            writer_ref,
            CollectionBuiltinOp::PushGrowable,
            vec![CallArgument::positional(item, CallAccessMode::Shared, None)],
            vec![],
            None,
        )
        .unwrap();
    let read = builder
        .collection_builtin_call_with_typed_arguments(
            observer_ref,
            CollectionBuiltinOp::Length,
            vec![],
            vec![scalar],
            None,
        )
        .unwrap();
    let body = vec![
        node(
            NodeKind::MultiBind {
                targets: targets.into(),
                value: binding.id(),
            },
            None,
        ),
        node(NodeKind::ExpressionStatement(push.id()), None),
        node(NodeKind::ExpressionStatement(read.id()), None),
    ];
    let ast = build_ast_with_registered_types(
        vec![entry_start_node(no_returns(), body)],
        builder,
        imported,
        importer.type_environment,
    );
    let (module, types) = lower_ast(ast, &mut strings, &mut paths, &registry)
        .expect("imported coercion graph should lower through HIR");
    validate_hir_module(&module, &types, &registry).expect("coerced loads should validate");

    let graph = local_named(&module, "graph", &paths, &strings);
    let HirExpressionKind::Collection(elements) =
        resolved_kind(&module, defining_value(&module, graph))
    else {
        panic!("expected the imported graph constructor");
    };
    let &[first, repeated, other] = module.expressions.values(*elements) else {
        panic!("expected all three imported occurrences");
    };
    let load_local = |value, ty| {
        let load = module.expressions.expression(value);
        assert_eq!((load.ty, load.value_kind), (ty, ValueKind::RValue));
        let HirExpressionKind::Load(place) = load.kind else {
            panic!("expected a shared allocation load");
        };
        assert!(place.projections.is_empty());
        place.root
    };
    let wrapper = load_local(first, expected_outer);
    assert_eq!(load_local(repeated, expected_outer), wrapper);
    let distinct_wrapper = load_local(other, expected_outer);
    assert_ne!(distinct_wrapper, wrapper);
    let cast_input = |value| {
        let cast = module.expressions.expression(value);
        assert_eq!(
            (cast.ty, cast.value_kind),
            (expected_outer, ValueKind::RValue)
        );
        let HirExpressionKind::Cast {
            source,
            policy: BuiltinCastPolicyId::FoldedCollectionCapacityErasure,
        } = cast.kind
        else {
            panic!("expected the folded collection view");
        };
        load_local(source, expected_inner)
    };
    assert_eq!(
        cast_input(defining_value(&module, wrapper)),
        cast_input(defining_value(&module, distinct_wrapper))
    );

    let error = run_borrow_checker_with_types(&module, &types, &registry, &paths, &strings)
        .expect_err("the exposed views should still alias across their separate coercions");
    assert_invalid_mutable_access_reason(
        error,
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn folded_map_graph_round_trips_shared_entries_and_distinct_equal_maps() {
    let mut provider_types = TypeEnvironment::new();
    let scalar = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let string = builtin_type_ids::STRING;
    let row_type = provider_types.intern_collection(scalar, None);
    let map_type = provider_types.intern_map(string, row_type);
    let root_type = provider_types.intern_collection(map_type, None);
    let mut strings = StringTable::new();
    let [priya, rob] = ["Priya", "Rob"].map(|text| strings.intern(text));
    let metadata = |ty| ConstValueMetadata::resolved(ty, None, ValueMode::ImmutableOwned);
    let mut provider = ConstValueStore::default();
    let root = provider
        .stage_values(|candidate| {
            let row = candidate
                .insert_value(metadata(row_type), ConstValuePayload::Collection(vec![]))?;
            let map = |candidate: &mut ConstValueCandidate<'_>| {
                let mut entries = Vec::new();
                for key in [priya, rob] {
                    let key = candidate.insert_value(
                        metadata(string),
                        ConstValuePayload::String(ConstStringValue::Text(key)),
                    )?;
                    // Both entries alias one row allocation.
                    entries.push(MapEntry { key, value: row });
                }
                candidate.insert_value(metadata(map_type), ConstValuePayload::Map(entries))
            };
            let shared = map(candidate)?;
            let repeated = candidate.insert_shared_occurrence(metadata(map_type), shared)?;
            let equal = map(candidate)?;
            candidate
                .insert_value(
                    metadata(root_type),
                    ConstValuePayload::Collection(vec![shared, repeated, equal]),
                )
                .map(Some)
        })
        .unwrap()
        .unwrap();
    let paths = PathInternerFork::empty();
    let registry = ExternalPackageRegistry::new();
    let projection = CanonicalTypeProjectionContext::new(
        &NoNominalOrigins,
        &FoldedValueGenericParameterResolver,
        &registry,
    );
    let graph = convert_const_value_to_folded_value(
        &provider,
        root,
        &FoldedValueProjectionContext {
            type_environment: &provider_types,
            string_table: &strings,
            projection_context: &projection,
            path_fork: &paths,
            resources: None,
        },
    )
    .expect("the map graph should project to owned folded data");

    let mut importer = ConsumerFixtureMaterialiser {
        type_environment: TypeEnvironment::new(),
        path_fork: PathInternerFork::empty(),
    };
    let expected_row = importer.type_environment.intern_collection(scalar, None);
    let expected_map = importer.type_environment.intern_map(string, expected_row);
    let expected_root = importer
        .type_environment
        .intern_collection(expected_map, None);
    let mut imported = ConstValueStore::default();
    let root = materialize_public_folded_value(
        &mut importer,
        &graph,
        expected_root,
        &mut imported,
        &mut strings,
        None,
    )
    .expect("the map graph should decode in the consumer");
    let Some(ConstValuePayload::Collection(maps)) = imported.payload(root) else {
        panic!("expected three imported map occurrences");
    };
    let &[shared, repeated, equal] = maps.as_slice() else {
        panic!("expected two map allocations, the first referenced twice");
    };
    assert_eq!(imported.shared_allocation(repeated), Some(shared));
    assert_ne!(imported.shared_allocation(equal), Some(shared));
    let rows = |map| {
        let Some(ConstValuePayload::Map(entries)) = imported.payload(map) else {
            panic!("expected an imported map payload");
        };
        let keys = entries
            .iter()
            .map(|entry| match imported.payload(entry.key) {
                Some(ConstValuePayload::String(ConstStringValue::Text(text))) => *text,
                _ => panic!("expected concrete text keys"),
            })
            .collect::<Vec<_>>();
        assert_eq!(keys, [priya, rob], "entries keep insertion order");
        assert_eq!(imported.metadata(map).unwrap().type_id, expected_map);
        entries
            .iter()
            .map(|entry| imported.shared_allocation(entry.value).unwrap())
            .collect::<Vec<_>>()
    };
    let [first, second] = rows(shared)[..] else {
        panic!("expected two entries");
    };
    assert_eq!(first, second, "both entries keep the one shared row");
    assert_eq!(rows(equal), [first, first]);

    let mut paths = importer.path_fork;
    let scope = entry_path(&mut paths, &mut strings);
    let graph = child(scope, "graph", &mut paths, &mut strings);
    let first = child(scope, "first", &mut paths, &mut strings);
    let mut builder = AstExpressionBuilder::new().unwrap();
    let call = builder
        .host_function_call_with_typed_arguments(
            ExternalFunctionId::IoPrint,
            vec![],
            vec![expected_root, expected_map],
            false,
            None,
        )
        .unwrap();
    // Multi-bind lowering needs two slots. The second reaches the map outside its graph.
    let binding =
        commit_constant_result_block(&mut builder, call.id(), &[root, shared], scope, None)
            .unwrap();
    let targets = [(graph, expected_root), (first, expected_map)].map(|(path, ty)| {
        multi_bind_target(
            path,
            ty,
            ValueMode::ImmutableOwned,
            MultiBindTargetKind::Declaration,
            None,
        )
    });
    let body = vec![node(
        NodeKind::MultiBind {
            targets: targets.into(),
            value: binding.id(),
        },
        None,
    )];
    let ast = build_ast_with_registered_types(
        vec![entry_start_node(no_returns(), body)],
        builder,
        imported,
        importer.type_environment,
    );
    let (module, types) = lower_ast(ast, &mut strings, &mut paths, &registry)
        .expect("the imported map graph should lower through HIR");
    validate_hir_module(&module, &types, &registry).expect("the map graph should validate");

    let graph = local_named(&module, "graph", &paths, &strings);
    let HirExpressionKind::Collection(elements) =
        resolved_kind(&module, defining_value(&module, graph))
    else {
        panic!("expected the imported graph constructor");
    };
    let &[shared, repeated, equal] = module.expressions.values(*elements) else {
        panic!("expected all three imported map occurrences");
    };
    let load_local = |value| {
        let HirExpressionKind::Load(place) = module.expressions.expression(value).kind else {
            panic!("expected a shared allocation load");
        };
        place.root
    };
    let shared = load_local(shared);
    assert_eq!(load_local(repeated), shared);
    // One map definition serves the repeated entry and the second slot. An equal map stays apart.
    let shared_map = resolved_value(&module, defining_value(&module, shared));
    let first = local_named(&module, "first", &paths, &strings);
    assert_eq!(
        resolved_value(&module, defining_value(&module, first)),
        shared_map
    );
    assert_ne!(resolved_value(&module, equal), shared_map);
    let row_locals = |map| {
        let HirExpressionKind::MapLiteral(entries) = resolved_kind(&module, map) else {
            panic!("expected a folded map literal");
        };
        module
            .expressions
            .map_entries(*entries)
            .iter()
            .map(|entry| load_local(entry.value))
            .collect::<Vec<_>>()
    };
    let shared_rows = row_locals(defining_value(&module, shared));
    assert_eq!(shared_rows.len(), 2);
    assert_eq!(shared_rows[0], shared_rows[1]);
    assert_eq!(row_locals(equal), shared_rows);
}

fn folded_collection_identity(
    element: CanonicalTypeIdentity,
    fixed_capacity: Option<usize>,
) -> CanonicalTypeIdentity {
    CanonicalTypeIdentity::Collection {
        element: Box::new(element),
        fixed_capacity,
    }
}

fn folded_allocation(
    index: usize,
    ty: &CanonicalTypeIdentity,
    value: PublicFoldedValue,
) -> PublicFoldedValue {
    PublicFoldedValue::AllocationDefinition {
        index,
        definition: Box::new(FoldedAllocationDefinition {
            type_identity: ty.clone(),
            value,
            provenance: SyntheticInterfaceProvenance::empty(),
        }),
    }
}

fn folded_allocation_reference(index: usize) -> PublicFoldedValue {
    PublicFoldedValue::AllocationReference {
        index,
        provenance: SyntheticInterfaceProvenance::empty(),
    }
}

fn folded_allocation_view(
    inner_type: &CanonicalTypeIdentity,
    value: PublicFoldedValue,
) -> PublicFoldedValue {
    PublicFoldedValue::AllocationCoercion {
        inner_type: Box::new(inner_type.clone()),
        value: Box::new(value),
        provenance: SyntheticInterfaceProvenance::empty(),
    }
}

#[test]
fn folded_import_rejects_shared_collection_coercions_that_change_capacity_or_element_type() {
    let mut strings = StringTable::new();
    let mut importer = ConsumerFixtureMaterialiser {
        type_environment: TypeEnvironment::new(),
        path_fork: PathInternerFork::empty(),
    };
    let fixed = folded_collection_identity(CanonicalTypeIdentity::string(), Some(2));
    let growable = folded_collection_identity(CanonicalTypeIdentity::string(), None);
    for (source, target) in [
        (
            &fixed,
            folded_collection_identity(CanonicalTypeIdentity::string(), Some(4)),
        ),
        (
            &fixed,
            folded_collection_identity(
                CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool),
                None,
            ),
        ),
        (&growable, fixed.clone()),
    ] {
        let root_type = CanonicalTypeIdentity::Collection {
            element: Box::new(target.clone()),
            fixed_capacity: None,
        };
        let root_type = importer
            .intern_canonical_type(&root_type, &mut strings)
            .unwrap();
        let graph = PublicFoldedValue::Collection(vec![
            folded_allocation(
                0,
                &target,
                folded_allocation_view(source, PublicFoldedValue::Collection(vec![])),
            ),
            folded_allocation_reference(0),
        ]);
        let error = materialize_public_folded_value(
            &mut importer,
            &graph,
            root_type,
            &mut ConstValueStore::default(),
            &mut strings,
            None,
        )
        .expect_err("the repeated wrapper must not retype its inner collection");
        assert_eq!(
            error.primary.message.as_ref(),
            "Imported folded coercion cannot change collection type except to erase capacity",
        );
    }
}

#[test]
fn folded_import_rejects_mixed_collection_views_only_when_their_backing_is_shared() {
    let fixed = folded_collection_identity(CanonicalTypeIdentity::string(), Some(2));
    let growable = folded_collection_identity(CanonicalTypeIdentity::string(), None);
    // Either view can author the backing allocation. An equal-type transparent wrapper must
    // not conceal a fixed occurrence, or itself look like an exposed use under the erasure.
    for (erased_first, shared) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut strings = StringTable::new();
        let mut importer = ConsumerFixtureMaterialiser {
            type_environment: TypeEnvironment::new(),
            path_fork: PathInternerFork::empty(),
        };
        let backing = folded_allocation(0, &fixed, PublicFoldedValue::Collection(vec![]));
        let other = if shared {
            folded_allocation_reference(0)
        } else {
            folded_allocation(1, &fixed, PublicFoldedValue::Collection(vec![]))
        };
        let fields = if erased_first {
            [
                (
                    "growable",
                    &growable,
                    folded_allocation_view(&fixed, backing),
                ),
                ("fixed", &fixed, folded_allocation_view(&fixed, other)),
            ]
        } else {
            [
                ("fixed", &fixed, backing),
                (
                    "growable",
                    &growable,
                    folded_allocation_view(&fixed, folded_allocation_view(&fixed, other)),
                ),
            ]
        };
        let record = symbol("Views", &mut importer.path_fork, &mut strings);
        let mut definitions = Vec::new();
        let mut values = Vec::new();
        for (name, ty, value) in fields {
            let type_id = importer.intern_canonical_type(ty, &mut strings).unwrap();
            definitions.push(FieldDefinition {
                name: child(record, name, &mut importer.path_fork, &mut strings),
                type_id,
                span: None,
            });
            values.push(PublicFoldedField {
                name: name.to_owned(),
                type_identity: ty.clone(),
                value,
            });
        }
        let (_, record_type) =
            importer
                .type_environment
                .register_nominal_custom(CustomTypeDefinition {
                    id: NominalTypeId(0),
                    path: record,
                    fields: definitions.into_boxed_slice(),
                    generic_parameters: None,
                    variants: Box::new([]),
                });
        let result = materialize_public_folded_value(
            &mut importer,
            &PublicFoldedValue::Record(values),
            record_type,
            &mut ConstValueStore::default(),
            &mut strings,
            None,
        );
        if shared {
            let error = result.expect_err("mixed views must not share one runtime collection");
            assert_eq!(
                error.primary.message.as_ref(),
                "Imported folded graph exposes fixed and growable views of one collection",
            );
        } else {
            result.expect("equal payloads from distinct allocations may use different views");
        }
    }
}

#[test]
fn folded_import_collection_view_preserves_wasm_collection_capability() {
    let fixed = folded_collection_identity(CanonicalTypeIdentity::string(), Some(2));
    let growable = folded_collection_identity(CanonicalTypeIdentity::string(), None);
    let registry = ExternalPackageRegistry::new();
    for items in [
        vec![],
        vec![PublicFoldedValue::String(OwnedFoldedString::Text(
            "one".to_owned(),
        ))],
    ] {
        let empty = items.is_empty();
        let mut strings = StringTable::new();
        let mut importer = ConsumerFixtureMaterialiser {
            type_environment: TypeEnvironment::new(),
            path_fork: PathInternerFork::empty(),
        };
        let target = importer
            .intern_canonical_type(&growable, &mut strings)
            .unwrap();
        let mut constants = ConstValueStore::default();
        let imported = materialize_public_folded_value(
            &mut importer,
            &folded_allocation_view(&fixed, PublicFoldedValue::Collection(items)),
            target,
            &mut constants,
            &mut strings,
            None,
        )
        .expect("a hidden fixed backing is a legal transport value");
        let mut builder = AstExpressionBuilder::new().unwrap();
        let expression = builder
            .constant(imported, target, None, ValueMode::ImmutableOwned)
            .unwrap();
        let ast = build_ast_with_registered_types(
            vec![entry_start_node(
                no_returns(),
                vec![node(NodeKind::ExpressionStatement(expression.id()), None)],
            )],
            builder,
            constants,
            importer.type_environment,
        );
        let mut paths = importer.path_fork;
        let (module, types) = lower_ast(ast, &mut strings, &mut paths, &registry).unwrap();
        validate_hir_module(&module, &types, &registry).unwrap();
        let link_facts = collect_module_function_link_facts(&module).unwrap();
        let reachability = collect_reachability_from_function_link_facts(
            &link_facts,
            &[module.start_function.unwrap()],
        )
        .unwrap();
        assert!(
            reachability.reachable_runtime_casts.iter().any(|cast| {
                cast.policy == BuiltinCastPolicyId::FoldedCollectionCapacityErasure
            })
        );
        let capability = validate_hir_backend_feature_support(
            BackendFeatureValidationInput {
                hir: &module,
                reachability: &reachability,
                target: BackendTarget::Wasm,
                type_environment: Some(&types),
            },
            &mut DiagnosticStringBuilder::new(&mut strings),
        );
        if empty {
            capability.expect("an empty String backing needs no unsupported Wasm feature");
            let borrow =
                run_borrow_checker_with_types(&module, &types, &registry, &paths, &strings)
                    .expect("the isolated collection view is legal at runtime");
            let wasm = lower_hir_to_wasm_module(
                &module,
                borrow.borrow_facts(),
                &NumericProofs::default(),
                &WasmBackendRequest::default(),
                &strings,
                &types,
                &paths.snapshot_table(),
            )
            .expect("the capacity-erased view should lower as a Wasm handle");
            assert!(wasm.wasm_bytes.is_some());
        } else {
            let error = capability.expect_err("non-empty backing still needs collection support");
            let compact = compact_bag_for_test(DiagnosticBag::from(error), None);
            let diagnostic = compact.first().expect("collection feature diagnostic");
            assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0064");
            assert_eq!(
                diagnostic
                    .family_view::<UnsupportedBackendFeatureView>()
                    .unwrap()
                    .reason,
                UnsupportedBackendFeatureReason::NonEmptyCollections,
            );
        }
    }
}

#[test]
fn multi_bind_of_folded_slots_lowers_in_order_to_hir_and_js() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let entry = entry_path(&mut path_fork, &mut string_table);
    let a_path = child(entry, "a", &mut path_fork, &mut string_table);
    let b_path = child(entry, "b", &mut path_fork, &mut string_table);
    let i32_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let mut builder =
        AstExpressionBuilder::new().expect("test expression builder should construct");
    let mut constants = ConstValueStore::default();
    let call = builder
        .host_function_call_with_typed_arguments(
            ExternalFunctionId::IoPrint,
            vec![],
            vec![i32_type, i32_type],
            false,
            None,
        )
        .expect("test host call should construct")
        .id();
    let carrier = folded_host_carrier(
        &mut builder,
        &mut constants,
        call,
        &[
            slot(ConstEvalLeafType::I32, false),
            slot(ConstEvalLeafType::I32, false),
        ],
        vec![Some(i32_payload(7)), Some(i32_payload(11))],
    );
    let targets = vec![
        multi_bind_target(
            a_path,
            i32_type,
            ValueMode::ImmutableOwned,
            MultiBindTargetKind::Declaration,
            None,
        ),
        multi_bind_target(
            b_path,
            i32_type,
            ValueMode::ImmutableOwned,
            MultiBindTargetKind::Declaration,
            None,
        ),
    ];
    let body = vec![node(
        NodeKind::MultiBind {
            targets,
            value: carrier,
        },
        None,
    )];
    let start_function = entry_start_node(no_returns(), body);
    let ast = build_ast_with_registered_types(
        vec![start_function],
        builder,
        constants,
        TypeEnvironment::new(),
    );
    let (module, type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect("folded multi-bind should lower to HIR");

    assert_no_host_call(&module);
    assert!(
        module
            .blocks
            .iter()
            .all(|block| !matches!(block.terminator, HirTerminator::Jump { .. })),
        "the folded carrier should not introduce a result join"
    );
    let a_local = local_named(&module, "a", &path_fork, &string_table);
    let b_local = local_named(&module, "b", &path_fork, &string_table);
    assert!(
        is_i32_constant(&module, defining_value(&module, a_local), 7),
        "a should bind the first folded slot, 7"
    );
    assert!(
        is_i32_constant(&module, defining_value(&module, b_local), 11),
        "b should bind the second folded slot, 11"
    );

    validate_hir_module(&module, &type_environment, &ExternalPackageRegistry::new())
        .expect("folded multi-bind HIR should validate");

    let js = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        JsLoweringConfig::direct_js(false),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("folded multi-bind HIR should lower to JS");
    let a_js = expected_dev_local_name("a", a_local.0);
    let b_js = expected_dev_local_name("b", b_local.0);
    let seven = js
        .source
        .find("__moth_binding(7);")
        .expect("slot 7 should be emitted as a constant");
    let eleven = js
        .source
        .find("__moth_binding(11);")
        .expect("slot 11 should be emitted as a constant");
    let a_assign = js
        .source
        .find(&format!("{a_js} = "))
        .expect("a should be assigned");
    let b_assign = js
        .source
        .find(&format!("{b_js} = "))
        .expect("b should be assigned");
    assert!(
        seven < eleven,
        "slot constants should be emitted in declared order:\n{}",
        js.source
    );
    assert!(
        eleven < a_assign,
        "slots should be staged before the target assignments:\n{}",
        js.source
    );
    assert!(
        a_assign < b_assign,
        "targets should be assigned in declared order:\n{}",
        js.source
    );
    assert!(
        !js.source.contains("__moth_io_print"),
        "folded host call should not emit a host helper:\n{}",
        js.source
    );
}

#[test]
fn folded_source_calls_define_one_shared_local_per_materialisation() {
    let source = r#"
pair #{  -> [I32], [I32], [I32], I32:
    items [I32] = [1]
    fresh_items [I32] = [2]
    return items, items, fresh_items, 7
}

probe {  -> I32:
    left ~[I32], right [I32], distinct [I32], sentinel I32 = pair()
    other_left ~[I32], other_right [I32], other_distinct [I32], last I32 = pair()
    return last
}

~[:[probe()]]
"#;
    let (ast, mut paths, mut strings) = parse_single_file_ast(source);
    let registry = ExternalPackageRegistry::new();
    let (module, types) =
        lower_ast(ast, &mut strings, &mut paths, &registry).expect("source calls should fold");
    validate_hir_module(&module, &types, &registry).expect("materialised loads should validate");
    assert!(
        module.functions.iter().all(|function| {
            module
                .side_table
                .resolve_function_name(function.id, &paths, &strings)
                != Some("pair")
        }),
        "the const producer must not become a runtime target"
    );
    assert!(
        module
            .blocks
            .iter()
            .all(|block| !matches!(block.terminator, HirTerminator::Jump { .. })),
        "the ordered roots must not introduce an artificial result join"
    );

    let load = |value| {
        let expression = module.expressions.expression(value);
        let HirExpressionKind::Load(place) = expression.kind else {
            panic!("expected a load, found {:?}", expression.kind);
        };
        assert!(place.projections.is_empty());
        assert_eq!(expression.value_kind, ValueKind::RValue);
        let local = module
            .blocks
            .iter()
            .flat_map(|block| &block.locals)
            .find(|local| local.id == place.root)
            .expect("the loaded local must exist");
        assert_eq!(expression.ty, local.ty);
        local
    };
    let operand = |name| {
        let receiver = local_named(&module, name, &paths, &strings);
        defining_value(&module, load(defining_value(&module, receiver)).id)
    };
    let [first, second] =
        [("left", "right"), ("other_left", "other_right")].map(|(left, right)| {
            let shared = load(operand(left));
            assert_eq!(shared.id, load(operand(right)).id);
            assert!(shared.mutable, "shared folded storage must be writable");
            assert!(matches!(
                module
                    .expressions
                    .expression(defining_value(&module, shared.id))
                    .kind,
                HirExpressionKind::Collection(_)
            ));
            shared.id
        });
    assert_ne!(first, second, "separate sites must not share");
    for name in ["distinct", "other_distinct"] {
        assert!(
            matches!(
                module.expressions.expression(operand(name)).kind,
                HirExpressionKind::Collection(_)
            ),
            "unshared storage needs no additional temporary"
        );
    }
    for name in ["sentinel", "last"] {
        assert!(
            matches!(
                module.expressions.expression(operand(name)).kind,
                HirExpressionKind::FixedScalar(value) if value == i32_value(7)
            ),
            "scalar slots need no additional temporary"
        );
    }
}

#[test]
fn folded_shared_join_retains_the_generated_runtime_call_before_borrow_check() {
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/cases/const_runtime_generated_identity_shared_rejected/input/@entry.moth"
    ));
    let PreparedHirFixture {
        hir,
        paths,
        strings,
        ..
    } = PreparedHirFixture::new(source);
    let module = hir.hir_module;
    assert!(
        module
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .any(|statement| matches!(
                &statement.kind,
                HirStatementKind::Call { target: CallTarget::Generated(target), .. }
                    if target.declaration().defining_name() == "identity"
            )),
        "the consumer must resolve to the generated identity before borrow rejection"
    );
    let result_jumps: Vec<_> = module
        .blocks
        .iter()
        .filter_map(|block| match &block.terminator {
            HirTerminator::Jump { args, .. } if !args.is_empty() => Some(args),
            _ => None,
        })
        .collect();
    assert_eq!(
        result_jumps.len(),
        2,
        "only the authored arms transfer results"
    );
    for args in result_jumps {
        assert_eq!(args.len(), 2);
        for (argument, name) in args.iter().zip(["inner_box", "inner_items"]) {
            let HirExpressionKind::Load(place) = module
                .expressions
                .expression(defining_value(&module, argument.source))
                .kind
            else {
                panic!("the authored jump must transfer the bound slot, not rebuild it");
            };
            assert_eq!(
                module
                    .side_table
                    .resolve_local_name(place.root, &paths, &strings),
                Some(name)
            );
        }
    }
    assert!(
        module.functions.iter().all(|function| {
            module
                .side_table
                .resolve_function_name(function.id, &paths, &strings)
                != Some("pair")
        }),
        "the source const producer must not be a runtime target"
    );
}

/// A read of the I32 local at `path`, as a `then` row produces it.
fn i32_read(builder: &mut AstExpressionBuilder, path: PathId) -> ExprId {
    builder
        .reference_with_type_id(
            path,
            builtin_type_ids::fixed_scalar(FixedScalar::I32),
            None,
            ValueMode::ImmutableOwned,
            ConstRecordState::RuntimeValue,
        )
        .expect("test reference should construct")
        .id()
}

/// The parser rejects a `then` row whose producer yields several values, so the folded carrier is
/// bound by an inner multi-bind and the block yields the two bound locals in row order.
#[test]
fn folded_slots_flow_through_a_then_row_into_a_multi_bind() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let entry = entry_path(&mut path_fork, &mut string_table);
    let a_path = child(entry, "a", &mut path_fork, &mut string_table);
    let b_path = child(entry, "b", &mut path_fork, &mut string_table);
    let x_path = child(entry, "x", &mut path_fork, &mut string_table);
    let y_path = child(entry, "y", &mut path_fork, &mut string_table);
    let i32_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    let mut builder =
        AstExpressionBuilder::new().expect("test expression builder should construct");
    let mut constants = ConstValueStore::default();
    let call = builder
        .host_function_call_with_typed_arguments(
            ExternalFunctionId::IoPrint,
            vec![],
            vec![i32_type, i32_type],
            false,
            None,
        )
        .expect("test host call should construct")
        .id();
    let carrier = folded_host_carrier(
        &mut builder,
        &mut constants,
        call,
        &[
            slot(ConstEvalLeafType::I32, false),
            slot(ConstEvalLeafType::I32, false),
        ],
        vec![Some(i32_payload(7)), Some(i32_payload(11))],
    );
    let bind_a_and_b = node(
        NodeKind::MultiBind {
            targets: vec![
                multi_bind_target(
                    a_path,
                    i32_type,
                    ValueMode::ImmutableOwned,
                    MultiBindTargetKind::Declaration,
                    None,
                ),
                multi_bind_target(
                    b_path,
                    i32_type,
                    ValueMode::ImmutableOwned,
                    MultiBindTargetKind::Declaration,
                    None,
                ),
            ],
            value: carrier,
        },
        None,
    );
    let a_read = i32_read(&mut builder, a_path);
    let b_read = i32_read(&mut builder, b_path);
    let yield_a_and_b = node(
        NodeKind::ThenValue(ProducedValues {
            expressions: vec![a_read, b_read],
            span: None,
        }),
        None,
    );
    let success = builder
        .success_from_slots(vec![i32_type, i32_type], None)
        .expect("two-slot success shape should construct");
    let scope_block = builder
        .value_block(
            ValueBlock::LexicalScope(ValueLexicalScope {
                body: vec![bind_a_and_b, yield_a_and_b],
                scope: entry,
                result_type_ids: vec![i32_type, i32_type],
                folded_result: false,
            }),
            None,
            success,
            ValueMode::ImmutableOwned,
        )
        .expect("lexical scope block should construct")
        .id();
    let outer_targets = vec![
        multi_bind_target(
            x_path,
            i32_type,
            ValueMode::ImmutableOwned,
            MultiBindTargetKind::Declaration,
            None,
        ),
        multi_bind_target(
            y_path,
            i32_type,
            ValueMode::ImmutableOwned,
            MultiBindTargetKind::Declaration,
            None,
        ),
    ];
    let body = vec![node(
        NodeKind::MultiBind {
            targets: outer_targets,
            value: scope_block,
        },
        None,
    )];
    let start_function = entry_start_node(no_returns(), body);
    let ast = build_ast_with_registered_types(
        vec![start_function],
        builder,
        constants,
        TypeEnvironment::new(),
    );
    let (module, type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect("folded slots through a then row should lower to HIR");

    assert_no_host_call(&module);
    let a_local = local_named(&module, "a", &path_fork, &string_table);
    let b_local = local_named(&module, "b", &path_fork, &string_table);
    let x_local = local_named(&module, "x", &path_fork, &string_table);
    let y_local = local_named(&module, "y", &path_fork, &string_table);
    let mut result_jumps = module
        .blocks
        .iter()
        .filter_map(|block| match &block.terminator {
            HirTerminator::Jump { args, .. } if !args.is_empty() => Some(args),
            _ => None,
        });
    let args = result_jumps
        .next()
        .expect("authored then must transfer its slots");
    assert!(
        result_jumps.next().is_none(),
        "the folded carrier must not add a result jump"
    );
    assert_eq!(args.len(), 2);
    for (argument, authored) in args.iter().zip([a_local, b_local]) {
        assert!(matches!(
            &module.expressions.expression(defining_value(&module, argument.source)).kind,
            HirExpressionKind::Load(place) if place.root == authored
        ));
    }
    assert!(
        is_i32_constant(&module, defining_value(&module, a_local), 7),
        "a should bind the first folded slot, 7"
    );
    assert!(
        is_i32_constant(&module, defining_value(&module, b_local), 11),
        "b should bind the second folded slot, 11"
    );

    for (local, expected) in [(x_local, 7), (y_local, 11)] {
        assert!(
            is_i32_constant(&module, defining_value(&module, local), expected),
            "{local:?} should receive then value {expected}"
        );
    }

    validate_hir_module(&module, &type_environment, &ExternalPackageRegistry::new())
        .expect("folded slots through a then row should validate");
}

#[test]
fn return_of_two_result_carrier_yields_constants_in_order() {
    let i32_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let entry = entry_path(&mut path_fork, &mut string_table);
    let pair_path = child(entry, "pair", &mut path_fork, &mut string_table);

    let mut builder =
        AstExpressionBuilder::new().expect("test expression builder should construct");
    let mut constants = ConstValueStore::default();
    let call = builder
        .host_function_call_with_typed_arguments(
            ExternalFunctionId::IoPrint,
            vec![],
            vec![i32_type, builtin_type_ids::BOOL],
            false,
            None,
        )
        .expect("test host call should construct")
        .id();
    let carrier = folded_host_carrier(
        &mut builder,
        &mut constants,
        call,
        &[
            slot(ConstEvalLeafType::I32, false),
            slot(ConstEvalLeafType::Bool, false),
        ],
        vec![Some(i32_payload(7)), Some(ConstValuePayload::Bool(true))],
    );
    let pair_signature = FunctionSignature {
        parameters: vec![],
        return_contract: FunctionReturnContract::Returns(fresh_success_returns(vec![
            i32_type,
            builtin_type_ids::BOOL,
        ])),
    };
    let pair_body = vec![node(NodeKind::Return(vec![carrier]), None)];
    let pair_function = function_node(pair_path, pair_signature, pair_body, None);
    let start_function = entry_start_node(no_returns(), vec![]);
    let ast = build_ast_with_registered_types(
        vec![pair_function, start_function],
        builder,
        constants,
        TypeEnvironment::new(),
    );
    let (module, type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect("returned folded carrier should lower to HIR");

    assert_no_host_call(&module);
    let returned = module
        .blocks
        .iter()
        .find_map(|block| match &block.terminator {
            HirTerminator::Return(range) => {
                let values = module.expressions.values(*range);
                (values.len() == 2).then(|| values.to_vec())
            }
            _ => None,
        })
        .expect("the pair function should return two values");
    assert!(
        is_i32_constant(&module, returned[0], 7),
        "the first return should be the folded I32 7"
    );
    assert!(
        matches!(
            resolved_kind(&module, returned[1]),
            HirExpressionKind::Bool(true)
        ),
        "the second return should be the folded Bool true"
    );
    validate_hir_module(&module, &type_environment, &ExternalPackageRegistry::new())
        .expect("returned folded carrier HIR should validate");
}

#[test]
fn mixed_bool_and_optional_carrier_binds_present_and_absent() {
    let i32_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let cases = [
        ("present", Some(i32_payload(5)), OPTION_SOME_VARIANT_INDEX),
        ("absent", None, 0),
    ];

    for (case, optional_payload, expected_variant) in cases {
        let present = optional_payload.is_some();
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let entry = entry_path(&mut path_fork, &mut string_table);
        let flag_path = child(entry, "flag", &mut path_fork, &mut string_table);
        let maybe_path = child(entry, "maybe", &mut path_fork, &mut string_table);

        let mut type_environment = TypeEnvironment::new();
        let option_i32 = type_environment.intern_option(i32_type);
        let mut builder =
            AstExpressionBuilder::new().expect("test expression builder should construct");
        let mut constants = ConstValueStore::default();
        let call = builder
            .host_function_call_with_typed_arguments(
                ExternalFunctionId::IoPrint,
                vec![],
                vec![builtin_type_ids::BOOL, option_i32],
                false,
                None,
            )
            .expect("test host call should construct")
            .id();
        let carrier = folded_host_carrier(
            &mut builder,
            &mut constants,
            call,
            &[
                slot(ConstEvalLeafType::Bool, false),
                slot(ConstEvalLeafType::I32, true),
            ],
            vec![Some(ConstValuePayload::Bool(true)), optional_payload],
        );
        let targets = vec![
            multi_bind_target(
                flag_path,
                builtin_type_ids::BOOL,
                ValueMode::ImmutableOwned,
                MultiBindTargetKind::Declaration,
                None,
            ),
            multi_bind_target(
                maybe_path,
                option_i32,
                ValueMode::ImmutableOwned,
                MultiBindTargetKind::Declaration,
                None,
            ),
        ];
        let body = vec![node(
            NodeKind::MultiBind {
                targets,
                value: carrier,
            },
            None,
        )];
        let start_function = entry_start_node(no_returns(), body);
        let ast = build_ast_with_registered_types(
            vec![start_function],
            builder,
            constants,
            type_environment,
        );
        let (module, type_environment) = lower_ast(
            ast,
            &mut string_table,
            &mut path_fork,
            &ExternalPackageRegistry::new(),
        )
        .expect("mixed carrier should lower to HIR");

        assert_no_host_call(&module);
        let flag = local_named(&module, "flag", &path_fork, &string_table);
        let maybe = local_named(&module, "maybe", &path_fork, &string_table);
        assert!(
            matches!(
                resolved_kind(&module, defining_value(&module, flag)),
                HirExpressionKind::Bool(true)
            ),
            "{case}: flag should bind the folded Bool"
        );
        let maybe_value = resolved_value(&module, defining_value(&module, maybe));
        let expression = module.expressions.expression(maybe_value);
        assert_eq!(
            expression.ty, option_i32,
            "{case}: maybe should keep its Option type"
        );
        let HirExpressionKind::VariantConstruct {
            carrier: HirVariantCarrier::Option,
            variant_index,
            fields,
        } = &expression.kind
        else {
            panic!(
                "{case}: maybe should bind an Option variant, found {:?}",
                expression.kind
            );
        };
        assert_eq!(
            *variant_index, expected_variant,
            "{case}: variant should match presence"
        );
        let fields = module.expressions.variant_fields(*fields);
        if present {
            assert_eq!(
                fields.len(),
                1,
                "{case}: present Option should carry one payload field"
            );
            assert_eq!(
                fields[0].name.map(|name| string_table.resolve(name)),
                Some("value"),
                "{case}: payload field should be named `value`"
            );
            let payload = resolved_value(&module, fields[0].value);
            assert!(
                is_i32_constant(&module, payload, 5),
                "{case}: payload should be the folded I32 5"
            );
        } else {
            assert!(
                fields.is_empty(),
                "{case}: absent Option should carry no payload"
            );
        }
        validate_hir_module(&module, &type_environment, &ExternalPackageRegistry::new())
            .expect("mixed carrier HIR should validate");
    }
}

/// A permitted per-slot leaf type, with the folded payload that each case stages for it.
#[derive(Clone, Copy, Debug)]
enum SlotLeaf {
    I32,
    Bool,
    Text,
}

impl SlotLeaf {
    const ALL: [SlotLeaf; 3] = [SlotLeaf::I32, SlotLeaf::Bool, SlotLeaf::Text];

    fn slot_leaf(self) -> ConstEvalLeafType {
        match self {
            SlotLeaf::I32 => ConstEvalLeafType::I32,
            SlotLeaf::Bool => ConstEvalLeafType::Bool,
            SlotLeaf::Text => ConstEvalLeafType::Text,
        }
    }

    fn type_id(self) -> TypeId {
        match self {
            SlotLeaf::I32 => builtin_type_ids::fixed_scalar(FixedScalar::I32),
            SlotLeaf::Bool => builtin_type_ids::BOOL,
            SlotLeaf::Text => builtin_type_ids::STRING,
        }
    }

    fn payload(self, strings: &mut StringTable) -> ConstValuePayload {
        match self {
            SlotLeaf::I32 => i32_payload(5),
            SlotLeaf::Bool => ConstValuePayload::Bool(true),
            SlotLeaf::Text => {
                ConstValuePayload::String(ConstStringValue::Text(strings.intern("hi")))
            }
        }
    }

    /// The JS literal that this payload lowers to.
    fn js_literal(self) -> &'static str {
        match self {
            SlotLeaf::I32 => "5",
            SlotLeaf::Bool => "true",
            SlotLeaf::Text => "\"hi\"",
        }
    }

    /// Whether `value` resolves to this leaf's folded payload.
    fn is_payload(&self, module: &HirModule, value: HirValueId) -> bool {
        match self {
            SlotLeaf::I32 => is_i32_constant(module, value, 5),
            SlotLeaf::Bool => matches!(resolved_kind(module, value), HirExpressionKind::Bool(true)),
            SlotLeaf::Text => matches!(
                resolved_kind(module, value),
                HirExpressionKind::StringLiteral(text) if text == "hi"
            ),
        }
    }
}

/// The JS body of the emitted `imported` function, from its header to its closing brace.
fn js_imported_body(source: &str) -> &str {
    let start = source
        .find("function moth_imported_fn")
        .expect("the imported function should be emitted");
    let end = source[start..]
        .find("\n}")
        .map(|offset| start + offset)
        .expect("the imported function should close");
    &source[start..end]
}

/// Every permitted leaf as a plain slot, and as an optional slot that is present and absent.
/// Each must keep its type through constant storage, export/import, HIR and JS lowering.
#[test]
fn folded_slot_types_survive_constant_storage_export_and_import() {
    let external_registry = ExternalPackageRegistry::new();
    let cases = SlotLeaf::ALL
        .into_iter()
        .flat_map(|leaf| [(leaf, false, true), (leaf, true, true), (leaf, true, false)]);

    for (leaf, optional, present) in cases {
        let case = format!("{leaf:?}, optional: {optional}, present: {present}");
        let leaf_type = leaf.type_id();

        // Producer: the real slot materialiser stages the constant, then it is published.
        let mut producer_types = TypeEnvironment::new();
        let producer_type = if optional {
            producer_types.intern_option(leaf_type)
        } else {
            leaf_type
        };
        let mut producer_strings = StringTable::new();
        let mut producer_paths = PathInternerFork::empty();
        let mut producer_builder =
            AstExpressionBuilder::new().expect("test expression builder should construct");
        let mut producer_constants = ConstValueStore::default();
        let call = producer_builder
            .host_function_call_with_typed_arguments(
                ExternalFunctionId::IoPrint,
                vec![],
                vec![producer_type],
                false,
                None,
            )
            .expect("test host call should construct")
            .id();
        let payload = present.then(|| leaf.payload(&mut producer_strings));
        let staged = stage_call_slots(
            &producer_builder,
            &mut producer_constants,
            call,
            &[slot(leaf.slot_leaf(), optional)],
            vec![payload],
        );
        let [constant] = staged.as_slice() else {
            panic!("{case}: one result slot should stage one constant");
        };
        let constant = *constant;
        let config_path = symbol("CONFIG", &mut producer_paths, &mut producer_strings);
        producer_constants
            .bind_module_constant(config_path, constant)
            .expect("module constant should bind");
        assert_eq!(
            producer_constants.value_for_path(&config_path),
            Some(constant),
            "{case}: published path should resolve to the staged constant"
        );

        // Export the published constant as a public folded value.
        let nominal_origins = NoNominalOrigins;
        let projection = CanonicalTypeProjectionContext::new(
            &nominal_origins,
            &FoldedValueGenericParameterResolver,
            &external_registry,
        );
        let export_context = FoldedValueProjectionContext {
            type_environment: &producer_types,
            string_table: &producer_strings,
            projection_context: &projection,
            resources: None,
            path_fork: &producer_paths,
        };
        let folded =
            convert_const_value_to_folded_value(&producer_constants, constant, &export_context)
                .expect("constant should export");

        // Import into a consumer environment, then return the constant from a consumer function.
        let mut consumer = ConsumerFixtureMaterialiser {
            type_environment: TypeEnvironment::new(),
            path_fork: PathInternerFork::empty(),
        };
        let consumer_type = if optional {
            consumer.type_environment.intern_option(leaf_type)
        } else {
            leaf_type
        };
        let mut consumer_constants = ConstValueStore::default();
        let mut consumer_strings = StringTable::new();
        let imported = materialize_public_folded_value(
            &mut consumer,
            &folded,
            consumer_type,
            &mut consumer_constants,
            &mut consumer_strings,
            None,
        )
        .unwrap_or_else(|_| panic!("{case}: constant should import"));
        let ConsumerFixtureMaterialiser {
            type_environment,
            mut path_fork,
        } = consumer;
        let entry = entry_path(&mut path_fork, &mut consumer_strings);
        let imported_path = child(entry, "imported", &mut path_fork, &mut consumer_strings);
        let mut builder =
            AstExpressionBuilder::new().expect("test expression builder should construct");
        let returned = builder
            .constant(imported, consumer_type, None, ValueMode::ImmutableOwned)
            .expect("imported constant should construct")
            .id();
        let imported_signature = FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(fresh_success_returns(vec![
                consumer_type,
            ])),
        };
        let imported_body = vec![node(NodeKind::Return(vec![returned]), None)];
        let imported_function =
            function_node(imported_path, imported_signature, imported_body, None);
        let start_function = entry_start_node(no_returns(), vec![]);
        let ast = build_ast_with_registered_types(
            vec![imported_function, start_function],
            builder,
            consumer_constants,
            type_environment,
        );
        let (module, type_environment) = lower_ast(
            ast,
            &mut consumer_strings,
            &mut path_fork,
            &external_registry,
        )
        .expect("imported constant should lower to HIR");

        assert_no_host_call(&module);
        let returned_value = module
            .blocks
            .iter()
            .find_map(|block| match &block.terminator {
                HirTerminator::Return(range) => match module.expressions.values(*range) {
                    [value] => Some(*value),
                    _ => None,
                },
                _ => None,
            })
            .expect("the imported function should return one value");
        let value = resolved_value(&module, returned_value);
        let expression = module.expressions.expression(value);
        assert_eq!(
            expression.ty, consumer_type,
            "{case}: the returned constant should keep its consumer type"
        );
        if optional {
            let HirExpressionKind::VariantConstruct {
                carrier: HirVariantCarrier::Option,
                variant_index,
                fields,
            } = &expression.kind
            else {
                panic!(
                    "{case}: expected an Option variant, found {:?}",
                    expression.kind
                );
            };
            let expected_variant = if present {
                OPTION_SOME_VARIANT_INDEX
            } else {
                0
            };
            assert_eq!(
                *variant_index, expected_variant,
                "{case}: variant index should match presence"
            );
            let fields = module.expressions.variant_fields(*fields);
            if present {
                assert_eq!(
                    fields.len(),
                    1,
                    "{case}: present Option should carry one payload field"
                );
                assert_eq!(
                    fields[0].name.map(|name| consumer_strings.resolve(name)),
                    Some("value"),
                    "{case}: payload field should be named `value`"
                );
                let payload = resolved_value(&module, fields[0].value);
                assert!(
                    leaf.is_payload(&module, payload),
                    "{case}: payload should be the folded constant"
                );
                assert_eq!(
                    module.expressions.expression(payload).ty,
                    leaf_type,
                    "{case}: payload should keep the slot type"
                );
            } else {
                assert!(
                    fields.is_empty(),
                    "{case}: absent Option should carry no payload"
                );
            }
        } else {
            assert!(
                leaf.is_payload(&module, value),
                "{case}: the returned constant should be the folded payload"
            );
        }
        validate_hir_module(&module, &type_environment, &external_registry)
            .expect("imported constant HIR should validate");

        // Backend: the imported function returns the same value, Option-wrapped when optional.
        let js = lower_hir_to_js(
            &module,
            &NumericProofs::default(),
            &consumer_strings,
            JsLoweringConfig::direct_js(false),
            &type_environment,
            &path_fork.snapshot_table(),
        )
        .expect("imported constant HIR should lower to JS");
        let body = js_imported_body(&js.source);
        let expected_return = match (optional, present) {
            (false, _) => format!("return {};", leaf.js_literal()),
            (true, true) if matches!(leaf, SlotLeaf::Text) => format!(
                "return {{ tag: \"some\", \"value\": __moth_retained_text({}) }};",
                leaf.js_literal()
            ),
            (true, true) => format!(
                "return {{ tag: \"some\", \"value\": {} }};",
                leaf.js_literal()
            ),
            (true, false) => "return { tag: \"none\" };".to_owned(),
        };
        assert!(
            body.contains(&expected_return),
            "{case}: imported function should contain `{expected_return}`:\n{body}"
        );
    }
}

#[test]
fn zero_result_carrier_expression_statement_adds_no_hir_statement() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();

    let mut builder =
        AstExpressionBuilder::new().expect("test expression builder should construct");
    let mut constants = ConstValueStore::default();
    let call = builder
        .host_function_call_with_typed_arguments(
            ExternalFunctionId::IoPrint,
            vec![],
            vec![],
            false,
            None,
        )
        .expect("test host call should construct")
        .id();
    let carrier = folded_host_carrier(&mut builder, &mut constants, call, &[], vec![]);
    let body = vec![node(NodeKind::ExpressionStatement(carrier), None)];
    let start_function = entry_start_node(no_returns(), body);
    let ast = build_ast_with_registered_types(
        vec![start_function],
        builder,
        constants,
        TypeEnvironment::new(),
    );
    let (module, type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect("zero-result carrier statement should lower to HIR");

    assert_no_host_call(&module);
    assert!(
        module
            .blocks
            .iter()
            .all(|block| !matches!(block.terminator, HirTerminator::Jump { .. })),
        "the zero-slot carrier should not introduce a result join"
    );
    // The entry `start()` fragment accumulator is the only statement. The zero-result carrier
    // adds none: no call, no expression statement and no result write.
    let statements: Vec<&HirStatementKind> = module
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .map(|statement| &statement.kind)
        .collect();
    assert!(
        matches!(
            statements.as_slice(),
            [HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(_),
                ..
            }]
        ),
        "zero-result carrier should add no statement beyond the entry accumulator: {statements:?}"
    );
    validate_hir_module(&module, &type_environment, &ExternalPackageRegistry::new())
        .expect("zero-result carrier HIR should validate");
}
