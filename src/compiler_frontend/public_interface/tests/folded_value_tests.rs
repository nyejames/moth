//! Focused unit tests for folded-value projection of directly exported constants.
//!
//! WHAT: exercises the constant folded-value projection owned by the declaration-record
//! projection in `direct_projection`: exact defining-path join, owned backend-neutral value
//! vocabulary, option-present/absent projection, finite-float semantics, and totality
//! failures for missing, duplicate and unsupported folded facts. These are projection
//! invariants integration output cannot inspect, so they own a focused test beside the
//! projection owner.
//!
//! This module reuses shared fixtures from `test_support`.

use super::super::{
    DirectExportSeed, ProviderDependencyKind, PublicConstantSemantics, PublicDeclarationRecord,
    PublicDeclarationSemantics, PublicInterfaceDraftBuildFailure, PublicInterfaceDraftBuilder,
    PublicInterfaceDraftBuilderInput, PublicSemanticInterface, SourceProviderDependency,
    SourceProviderDependencySet,
};
use super::test_support::{
    choice_origin, constant_origin, module_origin, nominal_origins_map, register_struct,
    struct_origin,
};
use crate::compiler_frontend::ast::AstPublicInterfaceProjectionInput;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValueId, ConstValueMetadata, ConstValuePayload,
    ConstValueStore, ConstValueStoreError,
};
use crate::compiler_frontend::ast::expressions::expression::{
    ChoiceConstructInput, CollectionExpressionType,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ConstructorField, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::{
    ResolvedPublicTypeRoot, ResolvedPublicTypeRootKind, ResolvedPublicTypeRootTable,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::definitions::{
    CustomTypeDefinition, CustomVariantDefinition, FieldDefinition,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::NominalTypeId;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_template::TemplateSites;
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, PublicFoldedValue, owned_folded_string_from_const_string,
};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::semantic_identity::{
    ConstSiteOrigin, ConstSiteOwner, ExportBinding, OriginDeclarationId, OriginTypeId,
    PublicExportRoute,
};
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::identity::DependencyShellId;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

use rustc_hash::FxHashMap;

#[test]
fn public_constant_equality_ignores_template_diagnostic_sites() {
    let mut spans = ExtendedSpanBuilder::new();
    let span = SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::exact(10, 2, &mut spans).expect("fixture span fits"),
    );
    let original = PublicConstantSemantics {
        sites: Default::default(),
        type_identity: CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool),
        folded_value: PublicFoldedValue::Bool(true),
        template_sites: vec![TemplateSites {
            declaration: Some(span),
            declarations: Box::new([]),
            checks: Default::default(),
            receivers: Box::new([]),
            owner: None,
        }],
    };
    let mut moved = original.clone();
    moved.template_sites.clear();
    assert_eq!(original, moved);

    moved.folded_value = PublicFoldedValue::Bool(false);
    assert_ne!(original, moved);
    moved.folded_value = PublicFoldedValue::Bool(true);
    moved.type_identity = CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Char);
    assert_ne!(original, moved);
}

// ---------------------------------------------------------------------------
//  Shared helpers
// ---------------------------------------------------------------------------

/// Typed expression builder and constant store for one fixture. Literal rows and the constant
/// ids they ingest into resolve against this one store, so both must share it.
struct ConstFixture {
    builder: AstExpressionBuilder,
    constants: ConstValueStore,
}

impl ConstFixture {
    fn new() -> Self {
        Self {
            builder: AstExpressionBuilder::new().unwrap(),
            constants: ConstValueStore::default(),
        }
    }

    /// Ingest one expression into the store as a constant value, without binding it.
    fn ingest_expr(
        &mut self,
        value: OwnedExpr,
        env: &TypeEnvironment,
    ) -> Result<crate::compiler_frontend::ast::const_values::ConstValueId, ConstValueStoreError>
    {
        let view = self
            .builder
            .view_owned(value)
            .expect("fixture expression is a bound row");
        self.constants
            .ingest_view(view, env, &mut StringTable::default(), &mut |_| {
                Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "folded-value fixtures contain no templates",
                )
                .into())
            })
    }

    /// Ingest one module-constant initializer and bind it to its exact defining path.
    fn bind_module_constant(
        &mut self,
        defining_path: PathId,
        value: OwnedExpr,
        env: &TypeEnvironment,
    ) {
        let id = self
            .ingest_expr(value, env)
            .expect("fixture initializer folds to a constant value");
        self.constants
            .bind_module_constant(defining_path, id)
            .expect("fixture defining path binds once");
    }
}

fn constant_root(
    name: &str,
    type_id: crate::compiler_frontend::datatypes::ids::TypeId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> ResolvedPublicTypeRoot {
    ResolvedPublicTypeRoot {
        path: path_fork
            .try_intern_portable_path(name, string_table)
            .expect("test path fits"),
        kind: ResolvedPublicTypeRootKind::Constant { type_id },
    }
}

/// Build one constant export binding for the given public name.
fn constant_binding(name: &str) -> ExportBinding {
    ExportBinding::new(
        module_origin(),
        PublicExportRoute::ROOT,
        name.to_owned(),
        OriginDeclarationId::Constant(constant_origin(name)),
    )
}

/// One materialised `I32` fixture value; panics when the fixture literal is out of range.
fn i32_value(value: i64) -> FixedScalarValue {
    FixedScalarValue::signed(FixedScalar::I32, value).expect("I32 literal in range")
}

/// One materialised `F64` fixture value; panics when the fixture literal is not exactly
/// representable at `F64`.
fn f64_value(value: f64) -> FixedScalarValue {
    FixedScalarValue::binary_float(FixedScalar::F64, value)
        .expect("F64 fixture literal is exactly representable")
}

/// Run the draft builder over constant-only roots and bindings, returning the projected
/// declaration records. This is the test entry point for the folded-value projection: the
/// builder folds each public constant root's value by exact defining path during the
/// per-binding declaration projection.
fn build_constant_records(
    roots: Vec<ResolvedPublicTypeRoot>,
    bindings: Vec<ExportBinding>,
    constants: &ConstValueStore,
    nominal_origins: &FxHashMap<PathId, OriginTypeId>,
    env: &TypeEnvironment,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<Vec<PublicDeclarationRecord>, PublicInterfaceDraftBuildFailure> {
    let root_table = ResolvedPublicTypeRootTable {
        roots,
        receiver_methods: vec![],
        trait_source_facts: FxHashMap::default(),
        ..Default::default()
    };
    // A root can be orphaned: supply its identity independently of the bindings under test.
    let local_origins = root_table
        .roots
        .iter()
        .map(|root| {
            let name = string_table.resolve(path_fork.component(root.path).unwrap());
            (
                root.path,
                OriginDeclarationId::Constant(constant_origin(name)),
            )
        })
        .collect();
    let export_seed = DirectExportSeed::new(module_origin(), bindings, local_origins);
    let projection_input = AstPublicInterfaceProjectionInput {
        root_table,
        trait_roots: vec![],
        callable_body_provenance: Default::default(),
    };
    let registry = ExternalPackageRegistry::new();
    PublicInterfaceDraftBuilder::new(PublicInterfaceDraftBuilderInput {
        path_fork,
        export_seed,
        public_interface_projection_input: projection_input,
        public_source_nominal_type_origins: nominal_origins,
        public_source_trait_origins: &FxHashMap::default(),
        type_environment: env,
        external_registry: &registry,
        string_table,
        generic_function_templates: &FxHashMap::default(),
        const_values: constants,
        module_resources: None,
    })
    .build(&mut Default::default())
    .map(|result| result.draft.declarations)
}

fn expect_infrastructure_failure(
    failure: PublicInterfaceDraftBuildFailure,
) -> InfrastructureFailure {
    match failure {
        PublicInterfaceDraftBuildFailure::Infrastructure(error) => error,
        PublicInterfaceDraftBuildFailure::Diagnostic(_) => {
            panic!("expected an infrastructure failure")
        }
    }
}

// ---------------------------------------------------------------------------
//  Scalar folded values
// ---------------------------------------------------------------------------

#[test]
fn constant_record_owns_scalar_i32_folded_value() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let mut fixture = ConstFixture::new();

    let value_path = path_fork
        .try_intern_portable_path("value", &mut string_table)
        .expect("test path fits");
    let value = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            i32_value(42),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    fixture.bind_module_constant(value_path, value, &env);

    let root = constant_root("value", int_id, &mut string_table, &mut path_fork);
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("value")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for a scalar int constant");

    assert_eq!(records.len(), 1);
    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    assert_eq!(
        semantics.folded_value,
        PublicFoldedValue::FixedScalar(i32_value(42))
    );
}

#[test]
fn constant_record_owns_scalar_u64_folded_value_above_i64_max() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let uint_id = builtin_type_ids::fixed_scalar(FixedScalar::U64);
    let mut fixture = ConstFixture::new();

    let value_path = path_fork
        .try_intern_portable_path("value", &mut string_table)
        .expect("test path fits");
    let value = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            FixedScalarValue::unsigned(FixedScalar::U64, u64::MAX).expect("U64::MAX fits U64"),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    fixture.bind_module_constant(value_path, value, &env);

    let root = constant_root("value", uint_id, &mut string_table, &mut path_fork);
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("value")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for a scalar uint constant");

    assert_eq!(records.len(), 1);
    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    // A value above `i64::MAX` survives the `ConstValueStore -> PublicFoldedValue`
    // projection with its exact u64 payload, never truncated to a signed carrier.
    assert_eq!(
        semantics.folded_value,
        PublicFoldedValue::FixedScalar(
            FixedScalarValue::unsigned(FixedScalar::U64, u64::MAX).expect("U64::MAX fits U64")
        )
    );
}

#[test]
fn fixed_scalar_constants_project_with_exact_bits_and_scalar_identity() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let mut fixture = ConstFixture::new();

    let u64_max =
        FixedScalarValue::unsigned(FixedScalar::U64, u64::MAX).expect("U64::MAX fits U64");
    let neg_zero_f16 =
        FixedScalarValue::binary_float(FixedScalar::F16, -0.0).expect("-0.0 is a finite F16 value");
    let u8_five = FixedScalarValue::unsigned(FixedScalar::U8, 5).expect("5 fits U8");
    let u16_five = FixedScalarValue::unsigned(FixedScalar::U16, 5).expect("5 fits U16");
    let byte_five = FixedScalarValue::unsigned(FixedScalar::Byte, 5).expect("5 fits Byte");

    let declarations = [
        ("big", u64_max),
        ("neg_zero", neg_zero_f16),
        ("u8_five", u8_five),
        ("u16_five", u16_five),
        ("byte_five", byte_five),
    ];
    for (name, value) in &declarations {
        let expr = fixture
            .builder
            .fixed_scalar(
                &mut fixture.constants,
                *value,
                None,
                ValueMode::ImmutableOwned,
            )
            .expect("fixture literal builds");
        let path = path_fork
            .try_intern_portable_path(name, &mut string_table)
            .expect("test path fits");
        fixture.bind_module_constant(path, expr, &env);
    }
    let roots = declarations
        .iter()
        .map(|(name, value)| {
            constant_root(
                name,
                builtin_type_ids::fixed_scalar(value.scalar()),
                &mut string_table,
                &mut path_fork,
            )
        })
        .collect::<Vec<_>>();
    let bindings = declarations
        .iter()
        .map(|(name, _)| constant_binding(name))
        .collect::<Vec<_>>();

    let records = build_constant_records(
        roots,
        bindings,
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for fixed-scalar constants");

    assert_eq!(records.len(), declarations.len());
    for ((name, expected), record) in declarations.iter().zip(records.iter()) {
        let PublicDeclarationSemantics::Constant(semantics) = &record.semantics else {
            panic!("expected constant semantics for {name}");
        };
        assert_eq!(
            semantics.type_identity,
            CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(expected.scalar())),
            "projection must publish the exact canonical {name} type, not a donor-local ID",
        );
        assert_eq!(
            semantics.folded_value,
            PublicFoldedValue::FixedScalar(*expected),
            "projection must keep the exact {name} bits with scalar identity",
        );
    }

    // Equal numeric payloads with distinct scalars stay distinct through projection.
    assert_ne!(
        PublicFoldedValue::FixedScalar(u8_five),
        PublicFoldedValue::FixedScalar(u16_five)
    );
    assert_ne!(
        PublicFoldedValue::FixedScalar(u8_five),
        PublicFoldedValue::FixedScalar(byte_five)
    );
    // Signed zero is distinct from positive zero at the exact-bit level.
    assert_ne!(
        PublicFoldedValue::FixedScalar(neg_zero_f16),
        PublicFoldedValue::FixedScalar(
            FixedScalarValue::binary_float(FixedScalar::F16, 0.0)
                .expect("+0.0 is a finite F16 value")
        )
    );
}

#[test]
fn public_constant_record_retains_project_context_provenance() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let mut fixture = ConstFixture::new();

    let value_path = path_fork
        .try_intern_portable_path("project_value", &mut string_table)
        .expect("test path fits");
    let member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        "project_value",
    );
    // Provenance rides on the stored constant's metadata. A decorated literal row does not
    // carry it into ingestion, so the provenanced constant is inserted directly.
    let value = fixture
        .constants
        .insert_value(
            ConstValueMetadata {
                synthetic_interface_provenance: SyntheticInterfaceProvenance::single(
                    member.clone(),
                ),
                ..ConstValueMetadata::resolved(int_id, None, ValueMode::ImmutableOwned)
            },
            ConstValuePayload::FixedScalar(i32_value(7)),
        )
        .expect("fixture provenance constant inserts");
    fixture
        .constants
        .bind_module_constant(value_path, value)
        .expect("fixture defining path binds once");

    let records = build_constant_records(
        vec![constant_root(
            "project_value",
            int_id,
            &mut string_table,
            &mut path_fork,
        )],
        vec![constant_binding("project_value")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("project-context constant should project");

    assert_eq!(
        records[0].synthetic_interface_provenance.members(),
        &[member],
        "the declaration record must retain project-context provenance from its folded root",
    );
}

#[test]
fn constant_record_owns_scalar_bool_and_char_folded_values() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let bool_id = env.builtins().bool;
    let char_id = env.builtins().char;
    let mut fixture = ConstFixture::new();

    let bool_path = path_fork
        .try_intern_portable_path("flag", &mut string_table)
        .expect("test path fits");
    let char_path = path_fork
        .try_intern_portable_path("letter", &mut string_table)
        .expect("test path fits");
    let bool_expr = fixture
        .builder
        .bool(
            &mut fixture.constants,
            true,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    let char_expr = fixture
        .builder
        .char(&mut fixture.constants, 'A', None, ValueMode::ImmutableOwned)
        .expect("fixture literal builds");
    fixture.bind_module_constant(bool_path, bool_expr, &env);
    fixture.bind_module_constant(char_path, char_expr, &env);

    let bool_root = constant_root("flag", bool_id, &mut string_table, &mut path_fork);
    let char_root = constant_root("letter", char_id, &mut string_table, &mut path_fork);
    let records = build_constant_records(
        vec![bool_root, char_root],
        vec![constant_binding("flag"), constant_binding("letter")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for bool and char constants");

    assert_eq!(records.len(), 2);
    let PublicDeclarationSemantics::Constant(bool_sem) = &records[0].semantics else {
        panic!("expected constant semantics for bool");
    };
    assert_eq!(bool_sem.folded_value, PublicFoldedValue::Bool(true));

    let PublicDeclarationSemantics::Constant(char_sem) = &records[1].semantics else {
        panic!("expected constant semantics for char");
    };
    assert_eq!(char_sem.folded_value, PublicFoldedValue::Char('A'));
}

#[test]
fn constant_record_owns_scalar_f64_folded_value() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let float_id = builtin_type_ids::fixed_scalar(FixedScalar::F64);
    let mut fixture = ConstFixture::new();

    let value_path = path_fork
        .try_intern_portable_path("pi", &mut string_table)
        .expect("test path fits");
    let value = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            f64_value(3.5),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    fixture.bind_module_constant(value_path, value, &env);

    let root = constant_root("pi", float_id, &mut string_table, &mut path_fork);
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("pi")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for a scalar float constant");

    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    assert_eq!(
        semantics.folded_value,
        PublicFoldedValue::FixedScalar(f64_value(3.5))
    );
}

#[test]
fn constant_record_preserves_negative_zero_exact_bits() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let float_id = builtin_type_ids::fixed_scalar(FixedScalar::F64);
    let mut fixture = ConstFixture::new();

    let value_path = path_fork
        .try_intern_portable_path("zero", &mut string_table)
        .expect("test path fits");
    let value = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            f64_value(-0.0),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    fixture.bind_module_constant(value_path, value, &env);

    let root = constant_root("zero", float_id, &mut string_table, &mut path_fork);
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("zero")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for a negative-zero float constant");

    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    // The folded value must retain the exact negative-zero bits. Ordinary f64 equality
    // treats -0.0 == 0.0, so exact-bit identity must distinguish them.
    assert_ne!(
        semantics.folded_value,
        PublicFoldedValue::FixedScalar(f64_value(0.0)),
        "negative zero must remain distinct from positive zero in folded-value identity"
    );
    assert_eq!(
        semantics.folded_value,
        PublicFoldedValue::FixedScalar(f64_value(-0.0)),
        "negative zero must survive folded-value projection with exact bits"
    );
}

#[test]
fn constant_record_owns_folded_template_string_value() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let string_id = env.builtins().string;
    let mut fixture = ConstFixture::new();

    let folded_text = string_table.intern("Hello, Moth!");
    let value_path = path_fork
        .try_intern_portable_path("heading", &mut string_table)
        .expect("test path fits");
    let value = fixture
        .builder
        .string_slice(
            &mut fixture.constants,
            folded_text,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    fixture.bind_module_constant(value_path, value, &env);

    let root = constant_root("heading", string_id, &mut string_table, &mut path_fork);
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("heading")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for a folded template string constant");

    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    assert_eq!(
        semantics.folded_value,
        PublicFoldedValue::String(OwnedFoldedString::Text("Hello, Moth!".to_owned()))
    );
}

#[test]
fn constant_record_owns_const_record_with_ordered_field_names_and_values() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let mut fixture = ConstFixture::new();

    let title_path = path_fork
        .try_intern_portable_path("title", &mut string_table)
        .expect("test path fits");
    let year_path = path_fork
        .try_intern_portable_path("year", &mut string_table)
        .expect("test path fits");
    let string_id = env.builtins().string;
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let (_, struct_type_id) = register_struct(
        &mut env,
        &mut string_table,
        "Defaults",
        Box::new([
            FieldDefinition {
                name: title_path,
                type_id: string_id,
                span: None,
            },
            FieldDefinition {
                name: year_path,
                type_id: int_id,
                span: None,
            },
        ]),
        None,
        &mut path_fork,
    );

    let title_text = string_table.intern("Moth");
    let title_expr = fixture
        .builder
        .string_slice(
            &mut fixture.constants,
            title_text,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    let year_expr = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            i32_value(2026),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    let defaults_expr = fixture
        .builder
        .struct_instance(
            vec![
                ConstructorField {
                    name: title_path,
                    slot: 0,
                    authored_ordinal: None,
                    value: title_expr,
                },
                ConstructorField {
                    name: year_path,
                    slot: 1,
                    authored_ordinal: None,
                    value: year_expr,
                },
            ],
            struct_type_id,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture struct builds");

    let value_path = path_fork
        .try_intern_portable_path("defaults", &mut string_table)
        .expect("test path fits");
    fixture.bind_module_constant(value_path, defaults_expr, &env);

    let struct_origin = struct_origin("Defaults");
    let nominal_origins = nominal_origins_map(
        vec![("Defaults", struct_origin.clone())],
        &mut string_table,
        &mut path_fork,
    );

    let root = constant_root(
        "defaults",
        struct_type_id,
        &mut string_table,
        &mut path_fork,
    );
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("defaults")],
        &fixture.constants,
        &nominal_origins,
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for a const record");

    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    let PublicFoldedValue::Record(fields) = &semantics.folded_value else {
        panic!("expected a folded record, got {:?}", semantics.folded_value);
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].name, "title");
    assert_eq!(
        fields[0].value,
        PublicFoldedValue::String(OwnedFoldedString::Text("Moth".to_owned()))
    );
    assert_eq!(fields[1].name, "year");
    assert_eq!(
        fields[1].value,
        PublicFoldedValue::FixedScalar(i32_value(2026))
    );
}

#[test]
fn constant_record_owns_recursive_const_record_fields() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let mut fixture = ConstFixture::new();

    let inner_field_path = path_fork
        .try_intern_portable_path("inner", &mut string_table)
        .expect("test path fits");
    let depth_path = path_fork
        .try_intern_portable_path("depth", &mut string_table)
        .expect("test path fits");
    let none_id = env.builtins().none;
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let (_, outer_type_id) = register_struct(
        &mut env,
        &mut string_table,
        "Outer",
        Box::new([FieldDefinition {
            name: inner_field_path,
            type_id: none_id,
            span: None,
        }]),
        None,
        &mut path_fork,
    );
    let (_, inner_type_id) = register_struct(
        &mut env,
        &mut string_table,
        "Inner",
        Box::new([FieldDefinition {
            name: depth_path,
            type_id: int_id,
            span: None,
        }]),
        None,
        &mut path_fork,
    );

    let depth_expr = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            i32_value(7),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    let inner_instance = fixture
        .builder
        .struct_instance(
            vec![ConstructorField {
                name: depth_path,
                slot: 0,
                authored_ordinal: None,
                value: depth_expr,
            }],
            inner_type_id,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture struct builds");
    let outer_instance = fixture
        .builder
        .struct_instance(
            vec![ConstructorField {
                name: inner_field_path,
                slot: 0,
                authored_ordinal: None,
                value: inner_instance,
            }],
            outer_type_id,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture struct builds");

    let value_path = path_fork
        .try_intern_portable_path("nested", &mut string_table)
        .expect("test path fits");
    fixture.bind_module_constant(value_path, outer_instance, &env);

    // Both nested nominals resolve to source origins: the outer constant's own type and the
    // nested field's identity both project through the same canonical projection owner.
    let outer_origin = struct_origin("Outer");
    let inner_origin = struct_origin("Inner");
    let nominal_origins = nominal_origins_map(
        vec![
            ("Outer", outer_origin.clone()),
            ("Inner", inner_origin.clone()),
        ],
        &mut string_table,
        &mut path_fork,
    );

    let root = constant_root("nested", outer_type_id, &mut string_table, &mut path_fork);
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("nested")],
        &fixture.constants,
        &nominal_origins,
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for a recursive const record");

    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    let PublicFoldedValue::Record(outer_fields) = &semantics.folded_value else {
        panic!("expected a folded record");
    };
    assert_eq!(outer_fields.len(), 1);
    assert_eq!(outer_fields[0].name, "inner");
    let PublicFoldedValue::Record(inner_fields) = &outer_fields[0].value else {
        panic!("expected a nested folded record");
    };
    assert_eq!(inner_fields.len(), 1);
    assert_eq!(inner_fields[0].name, "depth");
    assert_eq!(
        inner_fields[0].value,
        PublicFoldedValue::FixedScalar(i32_value(7))
    );
}

#[test]
fn constant_record_owns_choice_with_stable_variant_name() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let mut fixture = ConstFixture::new();

    let choice_path = path_fork
        .try_intern_portable_path("Status", &mut string_table)
        .expect("test path fits");
    let variants: Box<[CustomVariantDefinition]> = Box::new([
        CustomVariantDefinition {
            name: string_table.intern("Active"),
            tag: 0,
            payload: Box::new([]),
            span: None,
        },
        CustomVariantDefinition {
            name: string_table.intern("Inactive"),
            tag: 1,
            payload: Box::new([]),
            span: None,
        },
    ]);
    let (_, choice_type_id) = env.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: choice_path,
        fields: Box::new([]),
        variants,
        generic_parameters: None,
    });

    let choice_expr = fixture
        .builder
        .choice_construct(ChoiceConstructInput {
            tag: 1,
            fields: vec![],
            type_id: choice_type_id,
            span: None,
            value_mode: ValueMode::ImmutableOwned,
        })
        .expect("fixture choice builds");

    let value_path = path_fork
        .try_intern_portable_path("state", &mut string_table)
        .expect("test path fits");
    fixture.bind_module_constant(value_path, choice_expr, &env);

    let choice_origin = choice_origin("Status");
    let nominal_origins = nominal_origins_map(
        vec![("Status", choice_origin.clone())],
        &mut string_table,
        &mut path_fork,
    );

    let root = constant_root("state", choice_type_id, &mut string_table, &mut path_fork);
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("state")],
        &fixture.constants,
        &nominal_origins,
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for a choice constant");

    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    let PublicFoldedValue::Choice {
        variant_name,
        fields,
        ..
    } = &semantics.folded_value
    else {
        panic!("expected a folded choice, got {:?}", semantics.folded_value);
    };
    assert_eq!(variant_name, "Inactive");
    assert!(fields.is_empty());
}

#[test]
fn constant_record_owns_collection_of_folded_values() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let mut fixture = ConstFixture::new();

    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let items = [10, 20, 30]
        .into_iter()
        .map(|value| {
            fixture
                .builder
                .fixed_scalar(
                    &mut fixture.constants,
                    i32_value(value),
                    None,
                    ValueMode::ImmutableOwned,
                )
                .expect("fixture literal builds")
        })
        .collect::<Vec<_>>();
    let collection_type_id = env.intern_collection(int_id, None);
    let collection_expr = fixture
        .builder
        .collection_with_type_id(
            items,
            CollectionExpressionType {
                element_type_id: int_id,
                fixed_capacity: None,
                collection_type_id: Some(collection_type_id),
            },
            &mut env,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture collection builds");

    let value_path = path_fork
        .try_intern_portable_path("scores", &mut string_table)
        .expect("test path fits");
    fixture.bind_module_constant(value_path, collection_expr, &env);

    let root = constant_root(
        "scores",
        collection_type_id,
        &mut string_table,
        &mut path_fork,
    );
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("scores")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for a collection constant");

    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    let PublicFoldedValue::Collection(values) = &semantics.folded_value else {
        panic!("expected a folded collection");
    };
    assert_eq!(values.len(), 3);
    assert_eq!(values[0], PublicFoldedValue::FixedScalar(i32_value(10)));
    assert_eq!(values[1], PublicFoldedValue::FixedScalar(i32_value(20)));
    assert_eq!(values[2], PublicFoldedValue::FixedScalar(i32_value(30)));
}

fn graph_occurrence_provenance(member: &str) -> SyntheticInterfaceProvenance {
    SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        member,
    ))
}

enum GraphShape {
    Shared { definition_first: bool },
    Distinct { through_occurrences: bool },
}

fn provider_with_nested_graph(
    shape: GraphShape,
    unrelated_rows: usize,
    span_start: u32,
) -> PublicSemanticInterface {
    let mut strings = StringTable::new();
    let mut paths = PathInternerFork::empty();
    let mut types = TypeEnvironment::new();
    let mut constants = ConstValueStore::default();
    let mut spans = ExtendedSpanBuilder::new();
    let span = Some(SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::exact(span_start, 1, &mut spans).unwrap(),
    ));
    let i32_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let inner_type = types.intern_collection(i32_type, None);
    let outer_type = types.intern_collection(inner_type, None);
    for _ in 0..unrelated_rows {
        constants
            .insert_resolved(i32_type, ConstValuePayload::FixedScalar(i32_value(9)), None)
            .unwrap();
    }
    let element = constants
        .insert_resolved(i32_type, ConstValuePayload::FixedScalar(i32_value(1)), span)
        .unwrap();
    let insert_child = |store: &mut ConstValueStore, member| -> ConstValueId {
        store
            .insert_value(
                ConstValueMetadata {
                    value_kind: ConstValueKind::Composite,
                    synthetic_interface_provenance: graph_occurrence_provenance(member),
                    ..ConstValueMetadata::resolved(inner_type, span, ValueMode::ImmutableOwned)
                },
                ConstValuePayload::Collection(vec![element]),
            )
            .unwrap()
    };
    let insert_alias = |store: &mut ConstValueStore, definition, location, member| {
        store
            .stage_values(|candidate| {
                candidate
                    .insert_imported_allocation_reference::<ConstValueStoreError>(
                        definition,
                        inner_type,
                        location,
                        None,
                        graph_occurrence_provenance(member),
                        &mut (),
                    )
                    .map(Some)
            })
            .unwrap()
            .unwrap()
    };
    let items = match shape {
        GraphShape::Shared { definition_first } => {
            let (owner, alias) = if definition_first {
                ("first", "second")
            } else {
                ("second", "first")
            };
            let definition = insert_child(&mut constants, owner);
            let alias = insert_alias(&mut constants, definition, span, alias);
            if definition_first {
                vec![definition, alias]
            } else {
                vec![alias, definition]
            }
        }
        GraphShape::Distinct {
            through_occurrences,
        } => ["first", "second"]
            .map(|member| {
                let row = insert_child(&mut constants, member);
                if through_occurrences {
                    insert_alias(&mut constants, row, None, member)
                } else {
                    row
                }
            })
            .to_vec(),
    };
    let root = constant_root("graph", outer_type, &mut strings, &mut paths);
    let value = constants
        .insert_resolved(outer_type, ConstValuePayload::Collection(items), span)
        .unwrap();
    constants.bind_module_constant(root.path, value).unwrap();
    let binding = constant_binding("graph");
    let declarations = build_constant_records(
        vec![root],
        vec![binding.clone()],
        &constants,
        &FxHashMap::default(),
        &types,
        &strings,
        &paths,
    )
    .unwrap();
    PublicSemanticInterface {
        module_origin: module_origin(),
        export_bindings: vec![binding],
        export_diagnostic_provenance: Vec::new(),
        binding_exports: Vec::new(),
        declarations,
        concrete_call_summaries: Vec::new(),
        ordered_call_descriptors: Vec::new(),
    }
}

#[test]
fn folded_graph_sharing_participates_in_provider_interface_comparison() {
    let shared = provider_with_nested_graph(
        GraphShape::Shared {
            definition_first: true,
        },
        0,
        1,
    );
    let isomorphic = provider_with_nested_graph(
        GraphShape::Shared {
            definition_first: false,
        },
        8,
        1,
    );
    let span_only = provider_with_nested_graph(
        GraphShape::Shared {
            definition_first: true,
        },
        0,
        15,
    );
    let distinct = provider_with_nested_graph(
        GraphShape::Distinct {
            through_occurrences: false,
        },
        0,
        1,
    );
    let singly_reached = provider_with_nested_graph(
        GraphShape::Distinct {
            through_occurrences: true,
        },
        0,
        1,
    );
    let register = |left, right| {
        let authored = |slot, interface| SourceProviderDependency {
            kind: ProviderDependencyKind::Authored {
                shell: DependencyShellId::new(SourceId::COMPILATION_ROOT, slot),
                route: PublicExportRoute::ROOT,
            },
            interface,
        };
        SourceProviderDependencySet::new(vec![authored(0, left), authored(1, right)])
            .map(|set| set.interfaces().count())
    };
    assert_eq!(register(&shared, &isomorphic).unwrap(), 1);
    assert_eq!(register(&shared, &span_only).unwrap(), 1);
    assert_eq!(register(&distinct, &singly_reached).unwrap(), 1);
    assert!(
        register(&shared, &distinct)
            .unwrap_err()
            .message
            .contains("disagrees")
    );
    assert_eq!(
        shared.declarations[0].synthetic_interface_provenance,
        distinct.declarations[0].synthetic_interface_provenance,
    );

    let PublicDeclarationSemantics::Constant(constant) = &shared.declarations[0].semantics else {
        panic!("expected a constant export");
    };
    let PublicFoldedValue::Collection(children) = &constant.folded_value else {
        panic!("expected the outer collection");
    };
    let [
        PublicFoldedValue::AllocationDefinition {
            index: 0,
            definition,
        },
        PublicFoldedValue::AllocationReference {
            index: 0,
            provenance,
        },
    ] = children.as_slice()
    else {
        panic!("expected one definition and its backreference: {children:?}");
    };
    assert_eq!(definition.provenance, graph_occurrence_provenance("first"));
    assert_eq!(*provenance, graph_occurrence_provenance("second"));
}

// ---------------------------------------------------------------------------
//  Option folded values
// ---------------------------------------------------------------------------

#[test]
fn constant_record_owns_option_some_value() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let mut fixture = ConstFixture::new();

    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let option_type_id = env.intern_option(int_id);

    let inner = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            i32_value(42),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    let coerced = fixture
        .builder
        .coerced(inner, option_type_id)
        .expect("fixture coercion builds");

    let value_path = path_fork
        .try_intern_portable_path("maybe_value", &mut string_table)
        .expect("test path fits");
    fixture.bind_module_constant(value_path, coerced, &env);

    let root = constant_root(
        "maybe_value",
        option_type_id,
        &mut string_table,
        &mut path_fork,
    );
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("maybe_value")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for an option-present constant");

    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    let PublicFoldedValue::OptionSome(inner) = &semantics.folded_value else {
        panic!(
            "expected a folded OptionSome value, got {:?}",
            semantics.folded_value
        );
    };
    assert_eq!(
        inner.as_ref(),
        &PublicFoldedValue::FixedScalar(i32_value(42))
    );
}

#[test]
fn constant_record_owns_nested_option_some_value() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let mut fixture = ConstFixture::new();

    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let inner_option_id = env.intern_option(int_id);
    let outer_option_id = env.intern_option(inner_option_id);

    let inner = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            i32_value(7),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    let inner_option = fixture
        .builder
        .coerced(inner, inner_option_id)
        .expect("fixture coercion builds");
    let outer_option = fixture
        .builder
        .coerced(inner_option, outer_option_id)
        .expect("fixture coercion builds");

    let value_path = path_fork
        .try_intern_portable_path("doubly_maybe", &mut string_table)
        .expect("test path fits");
    fixture.bind_module_constant(value_path, outer_option, &env);

    let root = constant_root(
        "doubly_maybe",
        outer_option_id,
        &mut string_table,
        &mut path_fork,
    );
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("doubly_maybe")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for a nested option-present constant");

    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    let PublicFoldedValue::OptionSome(outer) = &semantics.folded_value else {
        panic!(
            "expected a folded outer OptionSome, got {:?}",
            semantics.folded_value
        );
    };
    let PublicFoldedValue::OptionSome(inner) = outer.as_ref() else {
        panic!("expected a folded inner OptionSome, got {:?}", outer);
    };
    assert_eq!(
        inner.as_ref(),
        &PublicFoldedValue::FixedScalar(i32_value(7))
    );
}

#[test]
fn constant_record_projects_option_none_value() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let mut fixture = ConstFixture::new();

    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let option_type_id = env.intern_option(int_id);

    // `none` for `I32?`. The const classifier currently rejects a standalone `none` as a
    // module constant initializer, so this exercises the projection arm directly through the
    // builder boundary rather than the full parser path.
    let none_expr = fixture
        .builder
        .option_none_with_type_id(&mut fixture.constants, int_id, &mut env, None)
        .expect("fixture none builds");

    let value_path = path_fork
        .try_intern_portable_path("absent", &mut string_table)
        .expect("test path fits");
    fixture.bind_module_constant(value_path, none_expr, &env);

    let root = constant_root("absent", option_type_id, &mut string_table, &mut path_fork);
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("absent")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds for an option-absent constant");

    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    assert_eq!(semantics.folded_value, PublicFoldedValue::OptionNone);
}

// ---------------------------------------------------------------------------
//  Exact defining-path join regressions
// ---------------------------------------------------------------------------

#[test]
fn join_allows_two_module_constants_sharing_a_leaf_name_with_distinct_paths() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let mut fixture = ConstFixture::new();

    // Two module constants whose last path component is the same leaf name "value" but
    // whose exact defining paths differ in the parent component. The public constant root
    // selects the exact public path, so the private same-leaf path is an unmatched extra
    // ignored by the fold.
    let mut public_path = path_fork
        .try_intern_portable_path("scope", &mut string_table)
        .expect("test path fits");
    public_path = path_fork
        .try_intern_child(public_path, string_table.intern("value"))
        .expect("test path fits");
    let mut private_path = path_fork
        .try_intern_portable_path("other", &mut string_table)
        .expect("test path fits");
    private_path = path_fork
        .try_intern_child(private_path, string_table.intern("value"))
        .expect("test path fits");

    let public_expr = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            i32_value(1),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    fixture.bind_module_constant(public_path, public_expr, &env);
    let private_expr = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            i32_value(2),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    fixture.bind_module_constant(private_path, private_expr, &env);

    let root = ResolvedPublicTypeRoot {
        path: public_path,
        kind: ResolvedPublicTypeRootKind::Constant { type_id: int_id },
    };
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("value")],
        &fixture.constants,
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    )
    .expect("join succeeds when two constants share a leaf name but differ in exact path");

    let PublicDeclarationSemantics::Constant(semantics) = &records[0].semantics else {
        panic!("expected constant semantics");
    };
    // The root selects the exact public path, so the value is 1, not 2.
    assert_eq!(
        semantics.folded_value,
        PublicFoldedValue::FixedScalar(i32_value(1))
    );
}

// ---------------------------------------------------------------------------
//  Folded-value totality failures
// ---------------------------------------------------------------------------

#[test]
fn join_rejects_constant_binding_without_matching_module_constant() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    // A constant root whose defining path has no matching finalized module constant
    // declaration: the folded value cannot be projected.
    let root = constant_root("missing", int_id, &mut string_table, &mut path_fork);
    let result = build_constant_records(
        vec![root],
        vec![constant_binding("missing")],
        &ConstValueStore::default(),
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    );

    assert!(result.is_err());
    let message = expect_infrastructure_failure(result.unwrap_err())
        .message
        .clone();
    assert!(
        message.contains("no matching finalized module constant declaration"),
        "expected a missing-module-constant diagnostic, got: {message}"
    );
}

#[test]
fn const_store_rejects_duplicate_module_constant_defining_paths() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let mut fixture = ConstFixture::new();

    // Two module constant declarations with the exact same defining path: a silent overwrite
    // must not happen. The store rejects the second binding at the bind site, before any
    // projection can observe it.
    let dup_path = path_fork
        .try_intern_portable_path("dup", &mut string_table)
        .expect("test path fits");
    let first = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            i32_value(1),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    fixture.bind_module_constant(dup_path, first, &env);

    let second = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            i32_value(2),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    let second_id = fixture
        .ingest_expr(second, &env)
        .expect("fixture initializer folds to a constant value");
    let result = fixture.constants.bind_module_constant(dup_path, second_id);

    match result {
        Err(ConstValueStoreError::Infrastructure(error)) => assert!(
            error
                .primary
                .message
                .contains("Duplicate constant path binding."),
            "expected a duplicate-path diagnostic, got: {}",
            error.primary.message
        ),
        other => panic!("expected a duplicate-path infrastructure error, got {other:?}"),
    }
}

#[test]
fn join_rejects_extra_constant_root_without_export_binding() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);

    // A public constant root whose name has no export binding: an unconsumed public fact must
    // fail deterministically rather than leak silently.
    let orphan_root = constant_root("orphan", int_id, &mut string_table, &mut path_fork);
    let result = build_constant_records(
        vec![orphan_root],
        vec![],
        &ConstValueStore::default(),
        &FxHashMap::default(),
        &env,
        &string_table,
        &path_fork,
    );

    assert!(result.is_err());
    let message = expect_infrastructure_failure(result.unwrap_err())
        .message
        .clone();
    assert!(
        message.contains("no matching export binding"),
        "expected an unconsumed-root diagnostic, got: {message}"
    );
}

#[test]
fn ingest_rejects_unbound_reference_in_module_constant() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let env = TypeEnvironment::new();
    let int_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let mut fixture = ConstFixture::new();

    // A reference to a constant with no folded binding cannot become a stored constant value.
    // The store rejects it at ingestion, so projection never observes an unsupported shape.
    let other_path = path_fork
        .try_intern_portable_path("other_constant", &mut string_table)
        .expect("test path fits");
    let reference_expr = fixture
        .builder
        .reference_with_type_id(other_path, int_id, None, ValueMode::ImmutableOwned)
        .expect("fixture reference builds");
    match fixture.ingest_expr(reference_expr, &env) {
        Ok(_) => panic!("an unbound reference must not ingest as a constant value"),
        Err(ConstValueStoreError::Infrastructure(error)) => assert!(
            error
                .primary
                .message
                .contains("Constant reference has no folded binding."),
            "expected an unbound-reference diagnostic, got: {}",
            error.primary.message
        ),
        Err(other) => panic!("expected an unbound-reference infrastructure error, got {other:?}"),
    }
}

#[test]
fn public_structural_string_preserves_resource_identity_and_piece_order() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let mut resources = ModuleResourceTable::new();
    let origin = StableResourceOriginId::module_owned(
        module_origin(),
        PortableResourcePath::from_relative_logical_path(std::path::Path::new("assets/logo.svg"))
            .expect("relative resource path should be portable"),
    );
    let resource = resources.intern_origin(origin.clone(), None);
    let prefix = string_table.intern("assets/");
    let folded = ConstStringValue::Pieces(vec![
        ConstStringPiece::Text(prefix),
        ConstStringPiece::Resource(resource, 0),
        ConstStringPiece::SiteRoot(0),
    ]);

    let projected = owned_folded_string_from_const_string(&folded, &resources, &string_table)
        .expect("structural string should project");
    assert_eq!(
        projected,
        OwnedFoldedString::Pieces(vec![
            crate::compiler_frontend::folded_value::OwnedFoldedStringPiece::Text(
                "assets/".to_owned(),
            ),
            crate::compiler_frontend::folded_value::OwnedFoldedStringPiece::Resource(origin, 0),
            crate::compiler_frontend::folded_value::OwnedFoldedStringPiece::SiteRoot(0),
        ])
    );
    assert_eq!(projected.into_text(), None);
    assert_eq!(
        OwnedFoldedString::Text("plain".to_owned()).into_text(),
        Some("plain".to_owned())
    );
}

#[test]
fn text_is_available_for_a_piece_list_that_carries_only_text() {
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();
    let resources = ModuleResourceTable::new();
    let head = string_table.intern("docs/");
    let tail = string_table.intern("intro.html");
    let folded = ConstStringValue::Pieces(vec![
        ConstStringPiece::Text(head),
        ConstStringPiece::Text(tail),
    ]);

    let projected = owned_folded_string_from_const_string(&folded, &resources, &string_table)
        .expect("an all-text piece list needs no resource table entry");

    // Availability must match `require_concrete_text`: only a Resource or SiteRoot piece withholds
    // text, so a piece list carrying only text concatenates in authored order.
    assert_eq!(projected.into_text(), Some("docs/intro.html".to_owned()));
}

#[test]
fn folded_record_fields_carry_type_identity_from_field_metadata() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut env = TypeEnvironment::new();
    let mut fixture = ConstFixture::new();

    let nested_path = path_fork
        .try_intern_portable_path("Nested", &mut string_table)
        .expect("test path fits");
    let enabled_path = path_fork
        .try_intern_child(nested_path, string_table.intern("enabled"))
        .expect("test path fits");
    let (_, nested_type) = register_struct(
        &mut env,
        &mut string_table,
        "Nested",
        vec![FieldDefinition {
            name: enabled_path,
            type_id: builtin_type_ids::BOOL,
            span: None,
        }]
        .into_boxed_slice(),
        None,
        &mut path_fork,
    );
    let root_path = path_fork
        .try_intern_portable_path("Root", &mut string_table)
        .expect("test path fits");
    let year_path = path_fork
        .try_intern_child(root_path, string_table.intern("year"))
        .expect("test path fits");
    let flags_path = path_fork
        .try_intern_child(root_path, string_table.intern("flags"))
        .expect("test path fits");
    let (_, root_type) = register_struct(
        &mut env,
        &mut string_table,
        "Root",
        vec![
            FieldDefinition {
                name: year_path,
                type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                span: None,
            },
            FieldDefinition {
                name: flags_path,
                type_id: nested_type,
                span: None,
            },
        ]
        .into_boxed_slice(),
        None,
        &mut path_fork,
    );
    let owner = OriginDeclarationId::Constant(constant_origin("meta"));
    let root_origin = OriginTypeId::from_const_site(ConstSiteOrigin {
        owner: ConstSiteOwner::Declaration(owner.clone()),
        ordinal: 1,
    });
    let nested_origin = OriginTypeId::from_const_site(ConstSiteOrigin {
        owner: ConstSiteOwner::Declaration(owner),
        ordinal: 0,
    });
    for (origin, id) in [(&root_origin, root_type), (&nested_origin, nested_type)] {
        env.register_canonical_identity(CanonicalTypeIdentity::SourceNominal(origin.clone()), id)
            .expect("register literal site");
    }
    let enabled_expr = fixture
        .builder
        .bool(
            &mut fixture.constants,
            true,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    let nested_record = fixture
        .builder
        .struct_instance(
            vec![ConstructorField {
                name: enabled_path,
                slot: 0,
                authored_ordinal: None,
                value: enabled_expr,
            }],
            nested_type,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture struct builds");

    let year_expr = fixture
        .builder
        .fixed_scalar(
            &mut fixture.constants,
            i32_value(2026),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal builds");
    let record = fixture
        .builder
        .struct_instance(
            vec![
                ConstructorField {
                    name: year_path,
                    slot: 0,
                    authored_ordinal: None,
                    value: year_expr,
                },
                ConstructorField {
                    name: flags_path,
                    slot: 1,
                    authored_ordinal: None,
                    value: nested_record,
                },
            ],
            root_type,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture struct builds");

    let value_path = path_fork
        .try_intern_portable_path("meta", &mut string_table)
        .expect("test path fits");
    fixture.bind_module_constant(value_path, record, &env);

    let nominal_origins = nominal_origins_map(
        vec![
            ("Root", root_origin.clone()),
            ("Nested", nested_origin.clone()),
        ],
        &mut string_table,
        &mut path_fork,
    );
    let root = constant_root("meta", root_type, &mut string_table, &mut path_fork);
    let records = build_constant_records(
        vec![root],
        vec![constant_binding("meta")],
        &fixture.constants,
        &nominal_origins,
        &env,
        &string_table,
        &path_fork,
    )
    .expect("an anonymous const record folds to the public vocabulary");

    let Some(semantics) = records.iter().find_map(|record| match &record.semantics {
        PublicDeclarationSemantics::Constant(semantics) => Some(semantics),
        _ => None,
    }) else {
        panic!("expected constant semantics");
    };

    // The root and nested field each retain their own const-site nominal identity.
    assert_eq!(
        semantics.type_identity,
        CanonicalTypeIdentity::SourceNominal(root_origin)
    );
    let PublicFoldedValue::Record(folded_fields) = &semantics.folded_value else {
        panic!("expected a folded record");
    };

    assert_eq!(folded_fields.len(), 2);

    // The scalar field projects to its builtin identity.
    assert_eq!(folded_fields[0].name, "year");
    assert_eq!(
        folded_fields[0].type_identity,
        CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(FixedScalar::I32))
    );

    // The nested field retains the identity of its own literal site.
    assert_eq!(folded_fields[1].name, "flags");
    assert_eq!(
        folded_fields[1].type_identity,
        CanonicalTypeIdentity::SourceNominal(nested_origin)
    );
}
