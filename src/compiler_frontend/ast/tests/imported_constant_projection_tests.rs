//! Imported-constant declaration identity regression tests.
//!
//! WHAT: exercises the production append-and-publish boundary after semantic metadata holes and
//! compiler-owned rows.
//! WHY: imported constants must receive their ID from the declaration-table owner and publish that
//! exact ID to constant visibility; reconstructing either offset would let the two owners drift.

use super::*;
use super::{FoldedValueMaterialiser, materialize_public_folded_value};
use crate::compiler_frontend::ast::ast_nodes::DeclarationShell;
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValuePayload, ConstValueStore, ConstValueStoreError,
};
use crate::compiler_frontend::ast::{
    AstPublicInterfaceProjectionInput, ResolvedPublicTypeRoot, ResolvedPublicTypeRootKind,
    ResolvedPublicTypeRootTable,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity, intern_canonical_builtin,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::definitions::{CustomTypeDefinition, FieldDefinition};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{NominalTypeId, TypeId, builtin_type_ids};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_value::{
    FoldedAllocationDefinition, OwnedFoldedString, OwnedFoldedStringPiece, PublicFoldedField,
    PublicFoldedValue,
};
use crate::compiler_frontend::headers::module_symbols::{
    DeclarationId, OrderedSemanticDeclaration, OrderedSemanticDeclarationKind,
};
use crate::compiler_frontend::paths::module_resources::{ModuleResourceTable, ResourceId};
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::public_interface::{
    DirectExportSeed, PublicDeclarationSemantics, PublicInterfaceDraftBuilder,
    PublicInterfaceDraftBuilderInput,
};
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, ModuleRootRole, OriginConstantId, OriginTypeCategory, OriginTypeId,
    PublicExportRoute, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
};

use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::path::Path;
use std::rc::Rc;

#[test]
fn imported_constant_uses_the_next_table_id_and_publishes_it() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let alias_path = path_fork
        .try_intern_portable_path("Alias", &mut string_table)
        .expect("test path fits");
    let trait_path = path_fork
        .try_intern_portable_path("Trait", &mut string_table)
        .expect("test path fits");
    let start_path = path_fork
        .try_intern_portable_path("start", &mut string_table)
        .expect("test path fits");
    let builtin_path = path_fork
        .try_intern_portable_path("Builtin", &mut string_table)
        .expect("test path fits");
    let imported_path = path_fork
        .try_intern_portable_path("imported", &mut string_table)
        .expect("test path fits");

    let mut declaration_table = Rc::new(
        TopLevelDeclarationTable::from_stage3_order(
            vec![
                metadata_record(0, &alias_path, OrderedSemanticDeclarationKind::TypeAlias),
                metadata_record(1, &trait_path, OrderedSemanticDeclarationKind::Trait),
            ],
            vec![
                Declaration {
                    value: DeclarationValue::Shell(DeclarationShell::Function { receiver: None }),
                    value_mode: ValueMode::ImmutableReference,
                    ..declaration(&start_path, builtin_type_ids::NONE)
                },
                declaration(&builtin_path, builtin_type_ids::NONE),
            ],
            &path_fork,
        )
        .expect("semantic holes and compiler-owned rows should build"),
    );
    let mut resolved_constants = Rc::new(ResolvedConstantSet::default());

    let declaration_id = append_projected_constant(
        &mut declaration_table,
        &mut resolved_constants,
        {
            let mut constants = ConstValueStore::default();
            let folded = constants
                .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
                .expect("fixture bool fits store");
            constants
                .bind_module_constant(imported_path, folded)
                .expect("fixture bool binds");
            let mut declaration = declaration(&imported_path, builtin_type_ids::BOOL);
            declaration.value = DeclarationValue::Default(folded);
            declaration
        },
        &path_fork,
    )
    .expect("imported constant should append through the production owner");

    assert_eq!(declaration_id.index(), 4);
    assert_eq!(
        declaration_table.declaration_id_by_path(&imported_path),
        Some(declaration_id)
    );
    assert!(resolved_constants.contains(declaration_id));
}

/// Test-only import materialiser that delegates resource identity to a real consumer table and
/// interns builtin and registered nominal canonical types through a fresh consumer environment.
struct ConsumerFoldedValueMaterialiser {
    type_environment: TypeEnvironment,
    module_resources: ModuleResourceTable,
    path_fork: PathInternerFork,
    nominal_types: FxHashMap<OriginTypeId, TypeId>,
}

impl ConsumerFoldedValueMaterialiser {
    fn new() -> Self {
        Self {
            type_environment: TypeEnvironment::new(),
            module_resources: ModuleResourceTable::new(),
            path_fork: PathInternerFork::empty(),
            nominal_types: FxHashMap::default(),
        }
    }
}

impl FoldedValueMaterialiser for ConsumerFoldedValueMaterialiser {
    fn intern_resource_origin(
        &mut self,
        origin: &StableResourceOriginId,
        span: Option<SourceSpan>,
    ) -> Result<ResourceId, InfrastructureFailure> {
        Ok(self.module_resources.intern_origin(origin.clone(), span))
    }

    fn intern_canonical_type(
        &mut self,
        identity: &CanonicalTypeIdentity,
        _string_table: &mut StringTable,
    ) -> Result<TypeId, ConstValueStoreError> {
        match identity {
            CanonicalTypeIdentity::Builtin(builtin) => {
                // The `Error` builtin is seeded by real module compilation, which this fixture
                // never runs, so there is no consumer-local handle to return.
                intern_canonical_builtin(*builtin, &mut self.type_environment).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "record projection test materialiser has no consumer-local Error builtin",
                    )
                    .into()
                })
            }

            CanonicalTypeIdentity::SourceNominal(origin) => self.nominal_types.get(origin).copied()
                .ok_or_else(|| InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "record projection test materialiser has no registered nominal type",
                ).into()),
            CanonicalTypeIdentity::Collection { element, fixed_capacity } => {
                let element = self.intern_canonical_type(element, _string_table)?;
                Ok(self.type_environment.intern_collection(element, *fixed_capacity))
            }

            _ => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "record projection test materialiser interns builtin, collection and registered nominal types only",
            )
            .into()),
        }
    }

    fn type_environment(&self) -> &TypeEnvironment {
        &self.type_environment
    }

    fn path_fork(&mut self) -> &mut PathInternerFork {
        &mut self.path_fork
    }
}

#[test]
fn structural_string_round_trips_through_public_projection_and_import_materialisation() {
    let mut producer_string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let producer_type_environment = TypeEnvironment::new();
    let producer_string_type_id = producer_type_environment.builtins().string;
    let producer_module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("test-project"),
        "shapes".to_owned(),
        ModuleRootRole::Normal,
    );
    let producer_resource_origin = StableResourceOriginId::module_owned(
        producer_module_origin.clone(),
        PortableResourcePath::from_relative_logical_path(Path::new("assets/logo.svg"))
            .expect("relative resource path should be portable"),
    );
    let producer_offset_origin = StableResourceOriginId::module_owned(
        producer_module_origin.clone(),
        PortableResourcePath::from_relative_logical_path(Path::new("assets/offset.css"))
            .expect("relative resource path should be portable"),
    );
    let mut producer_resources = ModuleResourceTable::new();

    // Keep the producer handle nonzero so the empty consumer table must mint a different local ID.
    producer_resources.intern_origin(producer_offset_origin, None);
    let producer_resource_id =
        producer_resources.intern_origin(producer_resource_origin.clone(), None);
    let prefix = producer_string_table.intern("assets/");
    let target = producer_string_table.intern("/docs::guide");
    let constant_path = path_fork
        .try_intern_portable_path("logo", &mut producer_string_table)
        .expect("test path fits");
    let producer_pieces = vec![
        ConstStringPiece::Text(prefix),
        ConstStringPiece::Resource(producer_resource_id, 1),
        ConstStringPiece::SiteRoot(2),
        ConstStringPiece::GeneratedLink(target, 2),
    ];
    let mut const_values = ConstValueStore::default();
    let structural_id = const_values
        .insert_resolved(
            producer_string_type_id,
            ConstValuePayload::String(ConstStringValue::Pieces(producer_pieces)),
            None,
        )
        .expect("structural string constant should be representable in the value store");
    const_values
        .bind_module_constant(constant_path, structural_id)
        .expect("structural string constant binds");

    let root_table = ResolvedPublicTypeRootTable {
        roots: vec![ResolvedPublicTypeRoot {
            path: constant_path,
            kind: ResolvedPublicTypeRootKind::Constant {
                type_id: producer_string_type_id,
            },
        }],
        ..Default::default()
    };
    let origin = OriginDeclarationId::Constant(OriginConstantId::new(
        producer_module_origin.clone(),
        "logo".to_owned(),
    ));
    let export_seed = DirectExportSeed::new(
        producer_module_origin.clone(),
        vec![ExportBinding::new(
            producer_module_origin.clone(),
            PublicExportRoute::ROOT,
            "logo".to_owned(),
            origin.clone(),
        )],
        FxHashMap::from_iter([(constant_path, origin)]),
    );
    let projection_input = AstPublicInterfaceProjectionInput {
        root_table,
        trait_roots: vec![],

        callable_body_provenance: Default::default(),
    };
    let registry = ExternalPackageRegistry::new();
    let draft = PublicInterfaceDraftBuilder::new(PublicInterfaceDraftBuilderInput {
        path_fork: &path_fork,
        export_seed,
        public_interface_projection_input: projection_input,
        public_source_nominal_type_origins: &FxHashMap::default(),
        public_source_trait_origins: &FxHashMap::default(),
        type_environment: &producer_type_environment,
        external_registry: &registry,
        string_table: &producer_string_table,
        generic_function_templates: &FxHashMap::default(),
        const_values: &const_values,
        module_resources: Some(&producer_resources),
    })
    .build(&mut Default::default())
    .expect("producer public projection should build")
    .draft;

    let PublicDeclarationSemantics::Constant(constant) = &draft.declarations[0].semantics else {
        panic!("expected the projected declaration to be a constant");
    };
    assert_eq!(constant.type_identity, CanonicalTypeIdentity::string());
    let PublicFoldedValue::String(OwnedFoldedString::Pieces(projected_pieces)) =
        &constant.folded_value
    else {
        panic!("expected the projected constant to retain structural string pieces");
    };
    assert_eq!(
        projected_pieces,
        &vec![
            OwnedFoldedStringPiece::Text("assets/".to_owned()),
            OwnedFoldedStringPiece::Resource(producer_resource_origin.clone(), 1),
            OwnedFoldedStringPiece::SiteRoot(2),
            OwnedFoldedStringPiece::GeneratedLink("/docs::guide".to_owned(), 2),
        ]
    );

    let mut consumer_materialiser = ConsumerFoldedValueMaterialiser::new();
    assert!(consumer_materialiser.module_resources.origins().is_empty());
    let mut consumer_string_table = StringTable::new();
    let consumer_string_type_id = consumer_materialiser
        .intern_canonical_type(&constant.type_identity, &mut consumer_string_table)
        .unwrap();
    assert_eq!(consumer_string_type_id, builtin_type_ids::STRING);
    let mut consumer_constants = ConstValueStore::default();
    let _path_fork = PathInternerFork::empty();
    let consumer_span = SourceSpan::new(
        crate::compiler_frontend::source::SourceId::COMPILATION_ROOT,
        crate::compiler_frontend::source::LocalSpan::source_start(),
    );
    let materialised = super::import_folded_value(
        &mut consumer_materialiser,
        &constant.folded_value,
        consumer_string_type_id,
        &mut consumer_constants,
        &mut consumer_string_table,
        super::ImportedRootMetadata::new(Some(consumer_span), None, None),
    )
    .expect("consumer import projection should materialise structural string pieces");
    let ConstValuePayload::String(ConstStringValue::Pieces(consumer_pieces)) = consumer_constants
        .payload(materialised)
        .expect("materialised string has content")
    else {
        panic!("expected consumer materialisation to retain structural string pieces");
    };
    let [
        ConstStringPiece::Text(consumer_text),
        ConstStringPiece::Resource(consumer_resource, 1),
        ConstStringPiece::SiteRoot(2),
        ConstStringPiece::GeneratedLink(consumer_target, 2),
    ] = consumer_pieces.as_slice()
    else {
        panic!("consumer materialisation changed structural string piece order");
    };
    assert_eq!(consumer_string_table.resolve(*consumer_text), "assets/");
    assert_eq!(
        consumer_string_table.resolve(*consumer_target),
        "/docs::guide"
    );
    assert_ne!(*consumer_resource, producer_resource_id);
    let consumer_origin = consumer_materialiser
        .module_resources
        .try_origin(*consumer_resource)
        .expect("consumer resource handle should resolve in its own table")
        .origin
        .clone();
    assert_eq!(consumer_origin, producer_resource_origin);
    assert_eq!(
        consumer_materialiser
            .module_resources
            .try_origin(*consumer_resource)
            .expect("resource origin exists")
            .first_authored_span,
        None,
        "the consumer's budget witness is not an authored resource location",
    );
}

#[test]
fn anonymous_const_record_round_trips_through_public_projection_and_import_materialisation() {
    let mut producer_string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut producer_type_environment = TypeEnvironment::new();
    let record_path = path_fork
        .try_intern_portable_path("Record", &mut producer_string_table)
        .expect("record path");
    let nested_type_path = path_fork
        .try_intern_portable_path("Nested", &mut producer_string_table)
        .expect("nested type path");
    let count_path = path_fork
        .try_intern_child(nested_type_path, producer_string_table.intern("count"))
        .expect("field path");
    let year_path = path_fork
        .try_intern_child(record_path, producer_string_table.intern("year"))
        .expect("field path");
    let enabled_path = path_fork
        .try_intern_child(record_path, producer_string_table.intern("enabled"))
        .expect("field path");
    let nested_path = path_fork
        .try_intern_child(record_path, producer_string_table.intern("nested"))
        .expect("field path");
    let (_, nested_type) =
        producer_type_environment.register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path: nested_type_path,
            fields: vec![FieldDefinition {
                name: count_path,
                type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                span: None,
            }]
            .into_boxed_slice(),
            generic_parameters: None,
            variants: Box::new([]),
        });
    let (_, producer_marker) =
        producer_type_environment.register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path: record_path,
            fields: vec![
                FieldDefinition {
                    name: year_path,
                    type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                    span: None,
                },
                FieldDefinition {
                    name: enabled_path,
                    type_id: builtin_type_ids::BOOL,
                    span: None,
                },
                FieldDefinition {
                    name: nested_path,
                    type_id: nested_type,
                    span: None,
                },
            ]
            .into_boxed_slice(),
            generic_parameters: None,
            variants: Box::new([]),
        });
    let mut const_values = ConstValueStore::default();
    let year_id = const_values
        .insert_resolved(
            builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ConstValuePayload::FixedScalar(
                FixedScalarValue::signed(FixedScalar::I32, 2026).expect("2026 fits I32"),
            ),
            None,
        )
        .expect("fixture year fits store");
    let enabled_id = const_values
        .insert_resolved(builtin_type_ids::BOOL, ConstValuePayload::Bool(true), None)
        .expect("fixture enabled fits store");
    let count_id = const_values
        .insert_resolved(
            builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ConstValuePayload::FixedScalar(
                FixedScalarValue::signed(FixedScalar::I32, 7).expect("7 fits I32"),
            ),
            None,
        )
        .expect("fixture count fits store");
    let nested_id = {
        use crate::compiler_frontend::ast::const_values::store::{
            ConstValueField, ConstValueMetadata,
        };
        use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
        let mut metadata =
            ConstValueMetadata::resolved(nested_type, None, ValueMode::ImmutableOwned);
        metadata.value_kind = ConstValueKind::Composite;
        const_values
            .insert_value(
                metadata,
                ConstValuePayload::Record(vec![ConstValueField {
                    name: count_path,
                    value: count_id,
                }]),
            )
            .expect("fixture nested record fits store")
    };
    let constant_path = path_fork
        .try_intern_portable_path("meta", &mut producer_string_table)
        .expect("test path fits");
    {
        use crate::compiler_frontend::ast::const_values::store::{
            ConstValueField, ConstValueMetadata,
        };
        use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
        let mut metadata =
            ConstValueMetadata::resolved(producer_marker, None, ValueMode::ImmutableOwned);
        metadata.value_kind = ConstValueKind::Composite;
        let root_id = const_values
            .insert_value(
                metadata,
                ConstValuePayload::Record(vec![
                    ConstValueField {
                        name: year_path,
                        value: year_id,
                    },
                    ConstValueField {
                        name: enabled_path,
                        value: enabled_id,
                    },
                    ConstValueField {
                        name: nested_path,
                        value: nested_id,
                    },
                ]),
            )
            .expect("anonymous const record constant should be representable in the value store");
        const_values
            .bind_module_constant(constant_path, root_id)
            .expect("anonymous const record binds");
    }

    let producer_module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("test-project"),
        "shapes".to_owned(),
        ModuleRootRole::Normal,
    );
    let record_origin = OriginTypeId::new(
        producer_module_origin.clone(),
        "Record".to_owned(),
        OriginTypeCategory::Custom,
    );
    let nested_origin = OriginTypeId::new(
        producer_module_origin.clone(),
        "Nested".to_owned(),
        OriginTypeCategory::Custom,
    );
    let nominal_origins = FxHashMap::from_iter([
        (record_path, record_origin.clone()),
        (nested_type_path, nested_origin.clone()),
    ]);
    let root_table = ResolvedPublicTypeRootTable {
        roots: vec![ResolvedPublicTypeRoot {
            path: constant_path,
            kind: ResolvedPublicTypeRootKind::Constant {
                type_id: producer_marker,
            },
        }],
        ..Default::default()
    };
    let origin = OriginDeclarationId::Constant(OriginConstantId::new(
        producer_module_origin.clone(),
        "meta".to_owned(),
    ));
    let export_seed = DirectExportSeed::new(
        producer_module_origin.clone(),
        vec![ExportBinding::new(
            producer_module_origin.clone(),
            PublicExportRoute::ROOT,
            "meta".to_owned(),
            origin.clone(),
        )],
        FxHashMap::from_iter([(constant_path, origin)]),
    );
    let projection_input = AstPublicInterfaceProjectionInput {
        root_table,
        trait_roots: vec![],

        callable_body_provenance: Default::default(),
    };
    let registry = ExternalPackageRegistry::new();
    let draft = PublicInterfaceDraftBuilder::new(PublicInterfaceDraftBuilderInput {
        path_fork: &path_fork,
        export_seed,
        public_interface_projection_input: projection_input,
        public_source_nominal_type_origins: &nominal_origins,
        public_source_trait_origins: &FxHashMap::default(),
        type_environment: &producer_type_environment,
        external_registry: &registry,
        string_table: &producer_string_table,
        generic_function_templates: &FxHashMap::default(),
        const_values: &const_values,
        module_resources: None,
    })
    .build(&mut Default::default())
    .expect("producer public projection should build")
    .draft;

    let PublicDeclarationSemantics::Constant(constant) = &draft.declarations[0].semantics else {
        panic!("expected the projected declaration to be a constant");
    };
    assert_eq!(
        constant.type_identity,
        CanonicalTypeIdentity::SourceNominal(record_origin.clone())
    );
    let PublicFoldedValue::Record(exported_fields) = &constant.folded_value else {
        panic!("expected the projected constant to retain a folded record");
    };
    let exported_field_names = exported_fields
        .iter()
        .map(|field| field.name.as_str())
        .collect::<Vec<_>>();

    assert_eq!(exported_field_names, ["year", "enabled", "nested"]);
    assert_eq!(
        exported_fields[0].type_identity,
        CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(FixedScalar::I32))
    );
    assert_eq!(
        exported_fields[2].type_identity,
        CanonicalTypeIdentity::SourceNominal(nested_origin.clone())
    );

    let mut consumer_materialiser = ConsumerFoldedValueMaterialiser::new();
    let mut consumer_string_table = StringTable::new();
    let consumer_record_path = consumer_materialiser
        .path_fork
        .try_intern_portable_path("Record", &mut consumer_string_table)
        .expect("record path");
    let consumer_nested_path = consumer_materialiser
        .path_fork
        .try_intern_portable_path("Nested", &mut consumer_string_table)
        .expect("nested path");
    let count = consumer_materialiser
        .path_fork
        .try_intern_child(consumer_nested_path, consumer_string_table.intern("count"))
        .expect("field path");
    let year = consumer_materialiser
        .path_fork
        .try_intern_child(consumer_record_path, consumer_string_table.intern("year"))
        .expect("field path");
    let enabled = consumer_materialiser
        .path_fork
        .try_intern_child(
            consumer_record_path,
            consumer_string_table.intern("enabled"),
        )
        .expect("field path");
    let nested = consumer_materialiser
        .path_fork
        .try_intern_child(consumer_record_path, consumer_string_table.intern("nested"))
        .expect("field path");
    let (_, consumer_nested) = consumer_materialiser
        .type_environment
        .register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path: consumer_nested_path,
            fields: vec![FieldDefinition {
                name: count,
                type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                span: None,
            }]
            .into_boxed_slice(),
            generic_parameters: None,
            variants: Box::new([]),
        });
    let (_, consumer_marker) = consumer_materialiser
        .type_environment
        .register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path: consumer_record_path,
            fields: vec![
                FieldDefinition {
                    name: year,
                    type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                    span: None,
                },
                FieldDefinition {
                    name: enabled,
                    type_id: builtin_type_ids::BOOL,
                    span: None,
                },
                FieldDefinition {
                    name: nested,
                    type_id: consumer_nested,
                    span: None,
                },
            ]
            .into_boxed_slice(),
            generic_parameters: None,
            variants: Box::new([]),
        });
    consumer_materialiser
        .nominal_types
        .insert(record_origin, consumer_marker);
    consumer_materialiser
        .nominal_types
        .insert(nested_origin, consumer_nested);
    let mut consumer_constants = ConstValueStore::default();
    let _path_fork = PathInternerFork::empty();

    // The annotation alone cannot legitimise a payload with the wrong scalar identity.
    for bad in [
        PublicFoldedValue::Bool(true),
        PublicFoldedValue::FixedScalar(
            FixedScalarValue::signed(FixedScalar::I64, 2026).expect("2026 fits I64"),
        ),
    ] {
        let mut malformed = constant.folded_value.clone();
        let PublicFoldedValue::Record(fields) = &mut malformed else {
            unreachable!("fixture is a record");
        };
        fields[0].value = bad;
        let error = materialize_public_folded_value(
            &mut consumer_materialiser,
            &malformed,
            consumer_marker,
            &mut consumer_constants,
            &mut consumer_string_table,
            None,
        )
        .expect_err("a field payload must match its declared scalar identity");
        assert!(
            error
                .primary
                .message
                .contains("disagrees with its canonical type"),
            "{error:?}"
        );
    }

    let materialised = materialize_public_folded_value(
        &mut consumer_materialiser,
        &constant.folded_value,
        consumer_marker,
        &mut consumer_constants,
        &mut consumer_string_table,
        None,
    )
    .expect("consumer import projection should materialise an anonymous const record");

    assert_eq!(
        consumer_constants
            .metadata(materialised)
            .expect("materialised record has content")
            .type_id,
        consumer_marker
    );
    let ConstValuePayload::Record(imported_fields) = consumer_constants
        .payload(materialised)
        .expect("materialised record has content")
    else {
        panic!("expected consumer materialisation to rebuild an anonymous const record");
    };
    let imported_field_names = imported_fields
        .iter()
        .map(|field| {
            consumer_materialiser
                .path_fork
                .component(field.name)
                .map(|id| consumer_string_table.resolve(id))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        imported_field_names,
        vec![Some("year"), Some("enabled"), Some("nested")]
    );

    assert_eq!(
        consumer_constants
            .metadata(imported_fields[0].value)
            .expect("imported field has content")
            .type_id,
        builtin_type_ids::fixed_scalar(FixedScalar::I32)
    );
    assert!(matches!(
        consumer_constants.payload(imported_fields[0].value),
        Some(ConstValuePayload::FixedScalar(value))
            if *value == FixedScalarValue::signed(FixedScalar::I32, 2026).expect("2026 fits I32")
    ));
    assert!(matches!(
        consumer_constants.payload(imported_fields[1].value),
        Some(ConstValuePayload::Bool(true))
    ));

    // The nested field retains its own nominal identity across materialisation.
    assert_eq!(
        consumer_constants
            .metadata(imported_fields[2].value)
            .expect("nested field has content")
            .type_id,
        consumer_nested
    );
    let ConstValuePayload::Record(imported_nested_fields) = consumer_constants
        .payload(imported_fields[2].value)
        .expect("nested field has content")
    else {
        panic!("expected the nested imported field to stay an anonymous const record");
    };
    assert_eq!(imported_nested_fields.len(), 1);
    assert_eq!(
        consumer_materialiser
            .path_fork
            .component(imported_nested_fields[0].name)
            .map(|id| consumer_string_table.resolve(id)),
        Some("count")
    );
    assert!(matches!(
        consumer_constants.payload(imported_nested_fields[0].value),
        Some(ConstValuePayload::FixedScalar(value))
            if *value == FixedScalarValue::signed(FixedScalar::I32, 7).expect("7 fits I32")
    ));
}

#[test]
fn fixed_scalar_round_trips_through_import_materialisation_with_identity() {
    let mut consumer_materialiser = ConsumerFoldedValueMaterialiser::new();
    let mut consumer_string_table = StringTable::new();
    let mut consumer_constants = ConstValueStore::default();

    // `U64::MAX` must keep its exact bits: a narrower carrier cannot represent it.
    let u64_max =
        FixedScalarValue::unsigned(FixedScalar::U64, u64::MAX).expect("U64::MAX fits U64");
    let u64_type = builtin_type_ids::fixed_scalar(FixedScalar::U64);
    let materialised = materialize_public_folded_value(
        &mut consumer_materialiser,
        &PublicFoldedValue::FixedScalar(u64_max),
        u64_type,
        &mut consumer_constants,
        &mut consumer_string_table,
        None,
    )
    .expect("a fixed-scalar folded value should import");
    assert_eq!(
        consumer_constants
            .metadata(materialised)
            .expect("materialised scalar has content")
            .type_id,
        u64_type
    );
    assert!(matches!(
        consumer_constants.payload(materialised),
        Some(ConstValuePayload::FixedScalar(value)) if *value == u64_max
    ));

    // -0.0 stays negative through the import path: `==` would hide a sign flip.
    let neg_zero_f16 =
        FixedScalarValue::binary_float(FixedScalar::F16, -0.0).expect("-0.0 is a finite F16 value");
    let f16_type = builtin_type_ids::fixed_scalar(FixedScalar::F16);
    let materialised = materialize_public_folded_value(
        &mut consumer_materialiser,
        &PublicFoldedValue::FixedScalar(neg_zero_f16),
        f16_type,
        &mut consumer_constants,
        &mut consumer_string_table,
        None,
    )
    .expect("a signed-zero folded value should import");
    assert_eq!(
        consumer_constants
            .metadata(materialised)
            .expect("materialised scalar has content")
            .type_id,
        f16_type
    );
    let Some(ConstValuePayload::FixedScalar(imported)) = consumer_constants.payload(materialised)
    else {
        panic!("expected the import to rebuild a fixed-scalar value");
    };
    assert_eq!(
        f64::to_bits(imported.as_f64().expect("F16 reads as f64")),
        0x8000_0000_0000_0000
    );

    // Equal numeric payloads with distinct scalars keep distinct identities.
    let u8_five = FixedScalarValue::unsigned(FixedScalar::U8, 5).expect("5 fits U8");
    let u16_five = FixedScalarValue::unsigned(FixedScalar::U16, 5).expect("5 fits U16");
    let byte_five = FixedScalarValue::unsigned(FixedScalar::Byte, 5).expect("5 fits Byte");
    for (scalar, value) in [
        (FixedScalar::U8, u8_five),
        (FixedScalar::U16, u16_five),
        (FixedScalar::Byte, byte_five),
    ] {
        let expected = builtin_type_ids::fixed_scalar(scalar);
        let materialised = materialize_public_folded_value(
            &mut consumer_materialiser,
            &PublicFoldedValue::FixedScalar(value),
            expected,
            &mut consumer_constants,
            &mut consumer_string_table,
            None,
        )
        .expect("each scalar identity should import");
        assert_eq!(
            consumer_constants
                .metadata(materialised)
                .expect("materialised scalar has content")
                .type_id,
            expected
        );
        assert!(matches!(
            consumer_constants.payload(materialised),
            Some(ConstValuePayload::FixedScalar(round_tripped)) if *round_tripped == value
        ));
    }
    assert_ne!(u8_five, u16_five);
    assert_ne!(u8_five, byte_five);
}

#[test]
fn folded_range_import_preserves_each_endpoint_type_and_value() {
    let mut consumer_materialiser = ConsumerFoldedValueMaterialiser::new();
    let mut consumer_string_table = StringTable::new();
    let mut consumer_constants = ConstValueStore::default();
    let cases = [
        (
            FixedScalarValue::unsigned(FixedScalar::U16, u64::from(u16::MAX))
                .expect("U16 maximum fits U16"),
            FixedScalarValue::unsigned(FixedScalar::U64, u64::MAX).expect("U64 maximum fits U64"),
        ),
        (
            FixedScalarValue::binary_float(FixedScalar::F16, -0.0)
                .expect("negative zero is finite"),
            FixedScalarValue::binary_float(FixedScalar::F32, f64::from(f32::from_bits(1)))
                .expect("smallest F32 subnormal is finite"),
        ),
    ];

    for (start, end) in cases {
        let folded = PublicFoldedValue::Range {
            start: Box::new(PublicFoldedValue::FixedScalar(start)),
            end: Box::new(PublicFoldedValue::FixedScalar(end)),
        };
        let imported = materialize_public_folded_value(
            &mut consumer_materialiser,
            &folded,
            builtin_type_ids::RANGE,
            &mut consumer_constants,
            &mut consumer_string_table,
            None,
        )
        .expect("folded numeric range should import");
        let ConstValuePayload::Range {
            start: imported_start,
            end: imported_end,
        } = consumer_constants
            .payload(imported)
            .expect("imported range has content")
        else {
            panic!("range import must preserve its endpoint values");
        };

        for (endpoint, expected) in [(*imported_start, start), (*imported_end, end)] {
            assert_eq!(
                consumer_constants
                    .metadata(endpoint)
                    .expect("range endpoint has content")
                    .type_id,
                builtin_type_ids::fixed_scalar(expected.scalar())
            );
            assert!(matches!(
                consumer_constants.payload(endpoint),
                Some(ConstValuePayload::FixedScalar(value)) if *value == expected
            ));
        }
    }
}

#[test]
fn named_struct_record_import_keeps_the_struct_instance_path() {
    let mut consumer_string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut consumer_type_environment = TypeEnvironment::new();
    let title_path = path_fork
        .try_intern_portable_path("title", &mut consumer_string_table)
        .expect("test path fits");
    let year_path = path_fork
        .try_intern_portable_path("year", &mut consumer_string_table)
        .expect("test path fits");
    let struct_path = path_fork
        .try_intern_portable_path("Defaults", &mut consumer_string_table)
        .expect("test path fits");
    let (_, struct_type_id) =
        consumer_type_environment.register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path: struct_path,
            fields: Box::new([
                FieldDefinition {
                    name: title_path,
                    type_id: builtin_type_ids::STRING,
                    span: None,
                },
                FieldDefinition {
                    name: year_path,
                    type_id: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                    span: None,
                },
            ]),
            generic_parameters: None,
            variants: Box::new([]),
        });

    let folded = PublicFoldedValue::Record(vec![
        PublicFoldedField {
            name: "title".to_owned(),
            type_identity: CanonicalTypeIdentity::string(),
            value: PublicFoldedValue::String(OwnedFoldedString::Text("Moth".to_owned())),
        },
        PublicFoldedField {
            name: "year".to_owned(),
            type_identity: CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(
                FixedScalar::I32,
            )),
            value: PublicFoldedValue::FixedScalar(
                FixedScalarValue::signed(FixedScalar::I32, 2026).expect("2026 fits I32"),
            ),
        },
    ]);
    let mut consumer_materialiser = ConsumerFoldedValueMaterialiser {
        type_environment: consumer_type_environment,
        module_resources: ModuleResourceTable::new(),
        path_fork,
        nominal_types: FxHashMap::default(),
    };
    let mut consumer_constants = ConstValueStore::default();
    let materialised = materialize_public_folded_value(
        &mut consumer_materialiser,
        &folded,
        struct_type_id,
        &mut consumer_constants,
        &mut consumer_string_table,
        None,
    )
    .expect("named struct record should keep the struct instance import path");

    assert_eq!(
        consumer_constants
            .metadata(materialised)
            .expect("materialised record has content")
            .type_id,
        struct_type_id
    );
    let ConstValuePayload::Record(fields) = consumer_constants
        .payload(materialised)
        .expect("materialised record has content")
    else {
        panic!("named struct records must keep materialising as struct instances");
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(
        consumer_materialiser
            .path_fork
            .component(fields[0].name)
            .map(|id| consumer_string_table.resolve(id)),
        Some("title")
    );
    assert!(matches!(
        consumer_constants.payload(fields[0].value),
        Some(ConstValuePayload::String(ConstStringValue::Text(_)))
    ));
    assert_eq!(
        consumer_materialiser
            .path_fork
            .component(fields[1].name)
            .map(|id| consumer_string_table.resolve(id)),
        Some("year")
    );
    assert!(matches!(
        consumer_constants.payload(fields[1].value),
        Some(ConstValuePayload::FixedScalar(value))
            if *value == FixedScalarValue::signed(FixedScalar::I32, 2026).expect("2026 fits I32")
    ));
}

fn metadata_record(
    index: usize,
    path: &PathId,
    kind: OrderedSemanticDeclarationKind,
) -> OrderedSemanticDeclaration {
    OrderedSemanticDeclaration {
        declaration_id: DeclarationId::from_index(index),
        header_index: index,
        path: *path,
        kind,
        declaration: None,
    }
}

fn declaration(path: &PathId, type_id: TypeId) -> Declaration {
    Declaration {
        id: *path,
        type_id,
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Absent,
        binding_span: None,
        config_contract: None,
    }
}

fn folded_graph_child_type() -> CanonicalTypeIdentity {
    CanonicalTypeIdentity::Collection {
        element: Box::new(CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        )),
        fixed_capacity: None,
    }
}

fn folded_graph_member(member: &str) -> SyntheticInterfaceProvenance {
    SyntheticInterfaceProvenance::single(SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        member,
    ))
}

fn folded_graph_definition(
    value: PublicFoldedValue,
    provenance: SyntheticInterfaceProvenance,
) -> PublicFoldedValue {
    PublicFoldedValue::AllocationDefinition {
        index: 0,
        definition: Box::new(FoldedAllocationDefinition {
            type_identity: folded_graph_child_type(),
            value,
            provenance,
        }),
    }
}

#[test]
fn folded_graph_import_remaps_definitions_per_root_and_keeps_occurrence_provenance() {
    let mut importer = ConsumerFoldedValueMaterialiser::new();
    let mut strings = StringTable::new();
    let mut constants = ConstValueStore::default();
    let first = folded_graph_member("first");
    let second = folded_graph_member("second");
    let child_type = importer
        .intern_canonical_type(&folded_graph_child_type(), &mut strings)
        .unwrap();
    let root_type = importer
        .type_environment
        .intern_collection(child_type, None);
    let graph = PublicFoldedValue::Collection(vec![
        folded_graph_definition(PublicFoldedValue::Collection(Vec::new()), first.clone()),
        PublicFoldedValue::AllocationReference {
            index: 0,
            provenance: second.clone(),
        },
    ]);
    let mut import = || {
        let root = materialize_public_folded_value(
            &mut importer,
            &graph,
            root_type,
            &mut constants,
            &mut strings,
            None,
        )
        .unwrap();
        let Some(ConstValuePayload::Collection(children)) = constants.payload(root) else {
            panic!("expected the imported outer collection");
        };
        let [definition, occurrence] = children.as_slice() else {
            panic!("expected a definition and one occurrence");
        };
        assert_eq!(constants.shared_allocation(*definition), Some(*definition));
        assert_eq!(constants.shared_allocation(*occurrence), Some(*definition));
        assert!(constants.owned_payload(*occurrence).is_none());
        assert_eq!(
            constants
                .metadata(*definition)
                .unwrap()
                .synthetic_interface_provenance,
            first
        );
        assert_eq!(
            constants
                .metadata(*occurrence)
                .unwrap()
                .synthetic_interface_provenance,
            second
        );
        *definition
    };
    assert_ne!(
        import(),
        import(),
        "separate imports must own separate definitions"
    );
}

#[test]
fn imported_graph_reused_provenance_is_not_charged_per_reference() {
    let retained = |count, provenance: SyntheticInterfaceProvenance| {
        let mut importer = ConsumerFoldedValueMaterialiser::new();
        let mut strings = StringTable::new();
        let mut constants = ConstValueStore::default();
        let child = importer
            .intern_canonical_type(&folded_graph_child_type(), &mut strings)
            .unwrap();
        let ty = importer.type_environment.intern_collection(child, None);
        let mut items = vec![folded_graph_definition(
            PublicFoldedValue::Collection(Vec::new()),
            provenance.clone(),
        )];
        items.extend((0..count).map(|_| PublicFoldedValue::AllocationReference {
            index: 0,
            provenance: provenance.clone(),
        }));
        let root = materialize_folded_value(
            &mut importer,
            &PublicFoldedValue::Collection(items),
            ty,
            &mut constants,
            &mut strings,
            None,
        )
        .unwrap();
        let Some(ConstValuePayload::Collection(children)) = constants.payload(root) else {
            panic!("expected collection");
        };
        assert!(children.iter().all(|&child| child == children[0]));
        constants.execution_meter().borrow().retained_memory_bytes
    };
    let overhead = |count| {
        retained(count, folded_graph_member("shared"))
            - retained(count, SyntheticInterfaceProvenance::empty())
    };
    assert_eq!(overhead(1), overhead(50));
}

#[test]
fn folded_text_import_retains_shared_and_distinct_allocations() {
    let mut importer = ConsumerFoldedValueMaterialiser::new();
    let mut strings = StringTable::new();
    let mut constants = ConstValueStore::default();
    let text = importer
        .intern_canonical_type(&CanonicalTypeIdentity::string(), &mut strings)
        .unwrap();
    let outer = importer.type_environment.intern_collection(text, None);
    let definition = |index| PublicFoldedValue::AllocationDefinition {
        index,
        definition: Box::new(FoldedAllocationDefinition {
            type_identity: CanonicalTypeIdentity::string(),
            value: PublicFoldedValue::String(OwnedFoldedString::Text("λ🙂".to_owned())),
            provenance: SyntheticInterfaceProvenance::empty(),
        }),
    };
    let folded = PublicFoldedValue::Collection(vec![
        definition(0),
        PublicFoldedValue::AllocationReference {
            index: 0,
            provenance: SyntheticInterfaceProvenance::empty(),
        },
        definition(1),
    ]);
    let root = materialize_public_folded_value(
        &mut importer,
        &folded,
        outer,
        &mut constants,
        &mut strings,
        None,
    )
    .unwrap();
    let Some(ConstValuePayload::Collection(items)) = constants.payload(root) else {
        panic!("the imported outer collection must retain its members");
    };
    let [first, alias, independent] = items.as_slice() else {
        panic!("the imported allocation graph must retain three occurrences");
    };
    let first_definition = constants.shared_allocation(*first).unwrap();
    assert_eq!(constants.shared_allocation(*alias), Some(first_definition));
    assert_ne!(
        constants.shared_allocation(*independent).unwrap(),
        first_definition
    );
    for &item in items {
        assert!(matches!(
            constants.payload(item),
            Some(ConstValuePayload::String(ConstStringValue::Text(id))) if strings.resolve(*id) == "λ🙂"
        ));
    }
}

#[test]
fn imported_choice_payload_default_rejects_scalar_and_width_mismatches() {
    use crate::compiler_frontend::datatypes::definitions::CustomVariantDefinition;

    let mut importer = ConsumerFoldedValueMaterialiser::new();
    let mut strings = StringTable::new();
    let mut constants = ConstValueStore::default();
    let origin = OriginTypeId::new(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("test-project"),
            "choices".to_owned(),
            ModuleRootRole::Normal,
        ),
        "Result".to_owned(),
        OriginTypeCategory::Custom,
    );
    let path = importer
        .path_fork
        .try_intern_portable_path("Result", &mut strings)
        .unwrap();
    let field = importer
        .path_fork
        .try_intern_child(path, strings.intern("count"))
        .unwrap();
    let variant = strings.intern("Ready");
    let scalar = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let (_, choice) = importer
        .type_environment
        .register_nominal_custom(CustomTypeDefinition {
            id: NominalTypeId(0),
            path,
            generic_parameters: None,
            fields: Box::new([]),
            variants: vec![CustomVariantDefinition {
                name: variant,
                tag: 0,
                payload: vec![FieldDefinition {
                    name: field,
                    type_id: scalar,
                    span: None,
                }]
                .into_boxed_slice(),
                span: None,
            }]
            .into_boxed_slice(),
        });
    importer.nominal_types.insert(origin.clone(), choice);
    let make_default = |value| PublicFoldedValue::Choice {
        type_identity: Box::new(CanonicalTypeIdentity::SourceNominal(origin.clone())),
        variant_name: "Ready".to_owned(),
        fields: vec![PublicFoldedField {
            name: "count".to_owned(),
            type_identity: CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::FixedScalar(
                FixedScalar::I32,
            )),
            value,
        }],
    };
    let valid = make_default(PublicFoldedValue::FixedScalar(
        FixedScalarValue::signed(FixedScalar::I32, 7).unwrap(),
    ));
    let root = super::materialize_folded_value(
        &mut importer,
        &valid,
        choice,
        &mut constants,
        &mut strings,
        None,
    )
    .unwrap();
    let count = constants.value_count();
    for bad in [
        PublicFoldedValue::Bool(true),
        PublicFoldedValue::FixedScalar(FixedScalarValue::signed(FixedScalar::I64, 7).unwrap()),
    ] {
        let error = super::materialize_folded_value(
            &mut importer,
            &make_default(bad),
            choice,
            &mut constants,
            &mut strings,
            None,
        )
        .expect_err("a malformed payload default must be rejected");
        assert!(matches!(error, ConstValueStoreError::Infrastructure(_)));
        assert_eq!(constants.value_count(), count);
        assert!(matches!(
            constants.payload(root),
            Some(ConstValuePayload::Choice { .. })
        ));
    }
}

#[test]
fn imported_guards_and_checks_charge_each_occurrence_without_rendered_pieces() {
    use crate::compiler_frontend::folded_template::{
        InsertCheck, SlotDeclaration, SlotReceiver, TemplateOutput, TemplatePatternKind,
    };
    use crate::compiler_frontend::folded_value::{PublicConstTemplate, PublicTemplateSlotKey};
    let cost = |guards, raw_checks| {
        let mut constants = ConstValueStore::default();
        let template = PublicConstTemplate {
            kind: TemplatePatternKind::SlotInsert(PublicTemplateSlotKey::Default),
            output: TemplateOutput::Text,
            receivers: vec![SlotReceiver {
                key: PublicTemplateSlotKey::Default,
                output: TemplateOutput::Text,
                consumes_value: false,
                replay_condition: None,
                value: None,
            }],
            declarations: (0..guards)
                .flat_map(|_| {
                    [
                        SlotDeclaration::Guard {
                            receiver: 0,
                            fixed: None,
                        },
                        SlotDeclaration::EndGuard,
                    ]
                })
                .collect(),
            checks: vec![InsertCheck::Raw; raw_checks].into(),
            pieces: Vec::new(),
            formatted_insert: false,
            folded_provenance: Default::default(),
        };
        materialize_folded_value(
            &mut ConsumerFoldedValueMaterialiser::new(),
            &PublicFoldedValue::ConstTemplate {
                template: Box::new(template),
                folded: None,
            },
            builtin_type_ids::STRING,
            &mut constants,
            &mut StringTable::new(),
            None,
        )
        .unwrap();
        let meter = constants.execution_meter();
        let meter = meter.borrow();
        (meter.steps, meter.retained_memory_bytes)
    };
    let (steps, bytes) = cost(1, 0);
    assert_eq!(
        cost(2, 0),
        (
            steps + 2,
            bytes + 2 * std::mem::size_of::<SlotDeclaration<TypeId>>()
        )
    );
    assert_eq!(
        cost(1, 2),
        (
            steps + 2,
            bytes
                + 2 * std::mem::size_of::<InsertCheck<TypeId>>()
                + std::mem::size_of::<[usize; 2]>()
        )
    );
}

#[test]
fn imported_graph_respects_consumer_work_limit_and_preserves_committed_roots() {
    use super::materialize_folded_value;
    use crate::compiler_frontend::module_compilation::ConstExecutionLimits;

    let mut importer = ConsumerFoldedValueMaterialiser::new();
    let mut strings = StringTable::new();
    let mut constants = ConstValueStore::default();
    constants.set_const_execution_limits(ConstExecutionLimits {
        max_attempt_steps: 4,
        max_total_steps: 100,
        ..ConstExecutionLimits::default()
    });
    let root = materialize_folded_value(
        &mut importer,
        &PublicFoldedValue::Bool(true),
        builtin_type_ids::BOOL,
        &mut constants,
        &mut strings,
        None,
    )
    .expect("one scalar uses exactly four import and promotion steps");
    let previous_count = constants.value_count();
    let collection = importer
        .type_environment
        .intern_collection(builtin_type_ids::BOOL, None);
    let error = materialize_folded_value(
        &mut importer,
        &PublicFoldedValue::Collection(vec![
            PublicFoldedValue::Bool(false),
            PublicFoldedValue::Bool(true),
        ]),
        collection,
        &mut constants,
        &mut strings,
        None,
    )
    .expect_err("a larger graph exceeds the consumer's work allowance");
    assert!(matches!(error, ConstValueStoreError::Diagnostic(_)));
    assert_eq!(constants.value_count(), previous_count);
    assert!(matches!(
        constants.payload(root),
        Some(ConstValuePayload::Bool(true))
    ));
}

#[test]
fn imported_string_payload_accepts_the_exact_memory_boundary() {
    use crate::compiler_frontend::module_compilation::ConstExecutionLimits;

    let strings = [
        OwnedFoldedString::Text("abcd".to_owned()),
        OwnedFoldedString::Pieces(vec![OwnedFoldedStringPiece::Text("abcd".to_owned())]),
    ];
    for value in &strings {
        let bytes = match value {
            OwnedFoldedString::Text(text) => text.len(),
            OwnedFoldedString::Pieces(pieces) => {
                pieces.len() * std::mem::size_of::<ConstStringPiece>() + 4
            }
        };
        let mut constants = ConstValueStore::default();
        constants.set_const_execution_limits(ConstExecutionLimits {
            max_attempt_memory_bytes: bytes,
            ..ConstExecutionLimits::default()
        });
        let meter = constants.execution_meter();
        let (_, work) = standalone_template_budget(&constants, None);
        {
            let mut budget = EagerOrderedPublication::new(&work, None);
            charge_imported_string(&mut budget, value).expect("the exact allowance must fit");
        }
        assert_eq!(meter.borrow().retained_memory_bytes, 0);
        meter.borrow_mut().limits.max_attempt_memory_bytes = bytes - 1;
        let (_, work) = standalone_template_budget(&constants, None);
        {
            let mut budget = EagerOrderedPublication::new(&work, None);
            assert!(matches!(
                charge_imported_string(&mut budget, value),
                Err(ConstValueStoreError::Diagnostic(_))
            ));
        }
        assert_eq!(meter.borrow().retained_memory_bytes, 0);
    }
}

#[test]
fn imported_payload_memory_limit_refunds_failed_candidates() {
    use crate::compiler_frontend::ast::const_eval::{
        ConstBudgetCategory, ConstBudgetExhaustion, ConstBudgetUnit,
    };
    use crate::compiler_frontend::module_compilation::ConstExecutionLimits;

    const LIMIT: usize = 4096;
    let mut importer = ConsumerFoldedValueMaterialiser::new();
    let mut strings = StringTable::new();
    let mut constants = ConstValueStore::default();
    constants.set_const_execution_limits(ConstExecutionLimits {
        max_attempt_memory_bytes: LIMIT,
        ..ConstExecutionLimits::default()
    });
    let root = materialize_folded_value(
        &mut importer,
        &PublicFoldedValue::Bool(true),
        builtin_type_ids::BOOL,
        &mut constants,
        &mut strings,
        None,
    )
    .unwrap();
    let count = constants.value_count();
    let meter = constants.execution_meter();
    let retained = meter.borrow().retained_memory_bytes;
    let large = "x".repeat(LIMIT * 2);
    let template = |pieces, receivers, folded_provenance| PublicFoldedValue::ConstTemplate {
        template: Box::new(PublicConstTemplate {
            kind: TemplatePatternKind::Wrapper,
            output: TemplateOutput::Text,
            receivers,
            declarations: Vec::new(),
            checks: Default::default(),
            pieces,
            formatted_insert: false,
            folded_provenance,
        }),
        folded: None,
    };
    let provenance = folded_graph_member(&large);
    let cases = [
        PublicFoldedValue::String(OwnedFoldedString::Text(large.clone())),
        PublicFoldedValue::String(OwnedFoldedString::Pieces(vec![
            OwnedFoldedStringPiece::Text(large.clone()),
        ])),
        template(
            vec![TemplatePiece::Text(OwnedFoldedString::Text(large.clone()))],
            Vec::new(),
            SyntheticInterfaceProvenance::empty(),
        ),
        template(
            Vec::new(),
            vec![SlotReceiver {
                key: PublicTemplateSlotKey::Default,
                output: TemplateOutput::Text,
                consumes_value: true,
                replay_condition: Some(vec![vec![PublicTemplateSlotKey::Named(large)]]),
                value: None,
            }],
            SyntheticInterfaceProvenance::empty(),
        ),
        template(Vec::new(), Vec::new(), provenance),
    ];
    let consumer_span = SourceSpan::new(
        crate::compiler_frontend::source::SourceId::COMPILATION_ROOT,
        crate::compiler_frontend::source::LocalSpan::source_start(),
    );
    let expected = ConstBudgetExhaustion {
        category: ConstBudgetCategory::Memory,
        unit: ConstBudgetUnit::Mib,
        limit: LIMIT as u64,
        setting: Some("const_memory_limit_mb"),
        span: Some(consumer_span),
        span_owner: None,
        call_chain: Vec::new(),
    }
    .into_diagnostic();
    for value in &cases {
        let error = materialize_folded_value(
            &mut importer,
            value,
            builtin_type_ids::STRING,
            &mut constants,
            &mut strings,
            Some(consumer_span),
        )
        .expect_err("large imported payload must exhaust the consumer memory allowance");
        let ConstValueStoreError::Diagnostic(diagnostic) = error else {
            panic!("memory refusal must remain a source diagnostic");
        };
        assert_eq!(format!("{diagnostic:?}"), format!("{expected:?}"));
        assert_eq!(constants.value_count(), count);
        assert_eq!(meter.borrow().retained_memory_bytes, retained);
        assert!(matches!(
            constants.payload(root),
            Some(ConstValuePayload::Bool(true))
        ));
    }
    materialize_folded_value(
        &mut importer,
        &PublicFoldedValue::String(OwnedFoldedString::Text("small".to_owned())),
        builtin_type_ids::STRING,
        &mut constants,
        &mut strings,
        None,
    )
    .expect("failed attempts must not consume the next attempt's memory");
}

#[test]
fn imported_defaults_share_one_domain_without_merging_occurrence_sites() {
    use crate::compiler_frontend::source::{LocalSpan, SourceId};
    use std::sync::Arc;

    let mut owners = ImportedSiteOwners::default();
    let mut importer = ConsumerFoldedValueMaterialiser::new();
    let mut store = ConstValueStore::default();
    let mut strings = StringTable::new();
    let mut retained = Vec::new();
    for (offset, name) in [
        (1, "producer"),
        (2, "other"),
        (3, "producer"),
        (4, "producer"),
    ] {
        let donor = StablePackageIdentity::project_local(name);
        let span = SourceSpan::new(
            SourceId::COMPILATION_ROOT,
            LocalSpan::exact_inline(offset, 1).unwrap(),
        );
        let sites = FoldedSites {
            occurrences: vec![Some(FoldedSite { owner: None, span })],
            template_values: Vec::new(),
        };
        let id = import_folded_value(
            &mut importer,
            &PublicFoldedValue::Bool(true),
            builtin_type_ids::BOOL,
            &mut store,
            &mut strings,
            ImportedRootMetadata::default().with_sites(&sites, Some((&mut owners, &donor))),
        )
        .unwrap();
        let site = store.occurrence_site(store.value(id).unwrap()).unwrap();
        assert_eq!(site.span, span);
        let owner = site.owner.unwrap();
        assert_eq!(owner.as_ref(), &donor);
        retained.push(owner);
    }
    assert!(Arc::ptr_eq(&retained[0], &retained[2]));
    assert!(Arc::ptr_eq(&retained[0], &retained[3]));
}

#[test]
fn imported_graph_enforces_projection_depth_without_publishing_partial_values() {
    use crate::compiler_frontend::ast::const_values::const_execution::MAX_PROJECTION_DEPTH;

    let mut importer = ConsumerFoldedValueMaterialiser::new();
    let mut strings = StringTable::new();
    let mut constants = ConstValueStore::default();
    let mut folded = PublicFoldedValue::Bool(true);
    let mut ty = builtin_type_ids::BOOL;
    for _ in 1..MAX_PROJECTION_DEPTH {
        folded = PublicFoldedValue::OptionSome(Box::new(folded));
        ty = importer.type_environment.intern_option(ty);
    }
    let root = super::materialize_folded_value(
        &mut importer,
        &folded,
        ty,
        &mut constants,
        &mut strings,
        None,
    )
    .expect("a graph at the depth limit must import");
    let count = constants.value_count();
    let too_deep = PublicFoldedValue::OptionSome(Box::new(folded));
    let outer = importer.type_environment.intern_option(ty);
    let error = super::materialize_folded_value(
        &mut importer,
        &too_deep,
        outer,
        &mut constants,
        &mut strings,
        None,
    )
    .expect_err("a graph beyond the depth limit must be diagnosed");
    assert!(matches!(error, ConstValueStoreError::Diagnostic(_)));
    assert_eq!(constants.value_count(), count);
    assert!(constants.payload(root).is_some());
}

#[test]
fn imported_graph_checks_depth_at_each_shared_occurrence() {
    use crate::compiler_frontend::ast::const_values::const_execution::MAX_PROJECTION_DEPTH;
    let mut importer = ConsumerFoldedValueMaterialiser::new();
    let mut strings = StringTable::new();
    let mut constants = ConstValueStore::default();
    let child = importer
        .intern_canonical_type(&folded_graph_child_type(), &mut strings)
        .unwrap();
    let ty = importer.type_environment.intern_collection(child, None);
    let graph = |wrappers| {
        let mut alias = PublicFoldedValue::AllocationReference {
            index: 0,
            provenance: SyntheticInterfaceProvenance::empty(),
        };
        for _ in 0..wrappers {
            alias = PublicFoldedValue::AllocationCoercion {
                inner_type: Box::new(folded_graph_child_type()),
                value: Box::new(alias),
                provenance: SyntheticInterfaceProvenance::empty(),
            };
        }
        let leaf =
            PublicFoldedValue::FixedScalar(FixedScalarValue::signed(FixedScalar::I32, 1).unwrap());
        PublicFoldedValue::Collection(vec![
            folded_graph_definition(
                PublicFoldedValue::Collection(vec![leaf]),
                SyntheticInterfaceProvenance::empty(),
            ),
            alias,
        ])
    };
    let root = materialize_folded_value(
        &mut importer,
        &graph(MAX_PROJECTION_DEPTH - 3),
        ty,
        &mut constants,
        &mut strings,
        None,
    )
    .unwrap();
    let count = constants.value_count();
    let error = materialize_folded_value(
        &mut importer,
        &graph(MAX_PROJECTION_DEPTH - 2),
        ty,
        &mut constants,
        &mut strings,
        None,
    )
    .unwrap_err();
    assert!(matches!(error, ConstValueStoreError::Diagnostic(_)));
    assert_eq!(constants.value_count(), count);
    assert!(
        matches!(constants.payload(root),Some(ConstValuePayload::Collection(items)) if items.len()==2)
    );
}

#[test]
fn imported_template_default_and_splice_keep_independent_producer_sites() {
    use crate::compiler_frontend::canonical_type_identity::CanonicalTypeProjectionContext;
    use crate::compiler_frontend::folded_value::{
        FoldedValueGenericParameterResolver, FoldedValueProjectionContext,
        convert_const_value_to_folded_value, project_sited_value,
    };
    use crate::compiler_frontend::source::{LocalSpan, SourceId};

    let span = |start| {
        SourceSpan::new(
            SourceId::COMPILATION_ROOT,
            LocalSpan::exact_inline(start, 1).unwrap(),
        )
    };
    let element = builtin_type_ids::BOOL;
    let mut producer_types = TypeEnvironment::new();
    let collection = producer_types.intern_collection(element, None);
    let output = TemplateOutput::Ordered {
        collection,
        element,
    };
    let mut producer_values = ConstValueStore::default();
    let [first, unsited, last] = [
        (true, Some(span(10))),
        (false, None),
        (true, Some(span(20))),
    ]
    .map(|(value, site)| {
        producer_values
            .insert_resolved(element, ConstValuePayload::Bool(value), site)
            .unwrap()
    });
    let default = producer_values
        .insert_resolved(
            collection,
            ConstValuePayload::Collection(vec![first, unsited]),
            None,
        )
        .unwrap();
    let splice = producer_values
        .insert_resolved(collection, ConstValuePayload::Collection(vec![last]), None)
        .unwrap();
    let template = producer_values
        .insert_resolved(
            collection,
            ConstValuePayload::Template {
                template: StoredConstTemplate::Portable {
                    pattern: Box::new(ConstTemplatePattern {
                        kind: TemplatePatternKind::Wrapper,
                        output: output.clone(),
                        receivers: vec![SlotReceiver {
                            key: SlotKey::Default,
                            output,
                            consumes_value: true,
                            replay_condition: None,
                            value: None,
                        }],
                        declarations: Vec::new(),
                        checks: Default::default(),
                        pieces: vec![
                            TemplatePiece::Slot(TemplateSlot {
                                key: SlotKey::Default,
                                default: Some(SlotValue {
                                    type_id: collection,
                                    value: default,
                                    provenance: SyntheticInterfaceProvenance::empty(),
                                }),
                            }),
                            TemplatePiece::Splice(splice),
                        ],
                        formatted_insert: false,
                        folded_provenance: SyntheticInterfaceProvenance::empty(),
                    }),
                    authored_insert: None,
                    sites: None,
                },
                folded: None,
            },
            Some(span(1)),
        )
        .unwrap();
    let registry = ExternalPackageRegistry::new();
    let projection_context = CanonicalTypeProjectionContext::new(
        &producer_types,
        &FoldedValueGenericParameterResolver,
        &registry,
    );
    let projection = FoldedValueProjectionContext {
        type_environment: &producer_types,
        string_table: &StringTable::new(),
        projection_context: &projection_context,
        resources: None,
        path_fork: &PathInternerFork::empty(),
    };
    let (value, sites) = project_sited_value(&producer_values, template, &projection).unwrap();
    assert_eq!(sites.get(0), Some((None, span(1))));
    assert_eq!(
        value,
        convert_const_value_to_folded_value(&producer_values, template, &projection).unwrap(),
    );

    let donor = StablePackageIdentity::project_local("producer");
    let mut consumer = ConsumerFoldedValueMaterialiser::new();
    let consumer_collection = consumer.type_environment.intern_collection(element, None);
    let mut consumer_values = ConstValueStore::default();
    let imported = import_folded_value(
        &mut consumer,
        &value,
        consumer_collection,
        &mut consumer_values,
        &mut StringTable::new(),
        ImportedRootMetadata::default()
            .with_sites(&sites, Some((&mut ImportedSiteOwners::default(), &donor))),
    )
    .unwrap();
    let Some(ConstValuePayload::Template { template, .. }) = consumer_values.payload(imported)
    else {
        panic!("expected a rebuilt wrapper");
    };
    let [TemplatePiece::Slot(slot), TemplatePiece::Splice(splice)] =
        template.pattern().pieces.as_slice()
    else {
        panic!("expected the fallback and splice, in order");
    };
    let default = slot.default.as_ref().unwrap().value;
    let occurrence = |id| consumer_values.occurrence_site(consumer_values.value(id).unwrap());
    let Some(ConstValuePayload::Collection(default_items)) = consumer_values.payload(default)
    else {
        panic!("expected a rebuilt default collection");
    };
    let Some(ConstValuePayload::Collection(splice_items)) = consumer_values.payload(*splice) else {
        panic!("expected a rebuilt splice collection");
    };
    let [first, unsited] = default_items.as_slice() else {
        panic!("expected two default items");
    };
    let [last] = splice_items.as_slice() else {
        panic!("expected one splice item");
    };
    assert!(occurrence(*unsited).is_none());
    for (id, offset) in [(imported, 1), (*first, 10), (*last, 20)] {
        let site = occurrence(id).expect("the imported value keeps its producer site");
        assert_eq!(
            (site.owner.as_deref(), site.span),
            (Some(&donor), span(offset))
        );
    }
}

#[test]
fn imported_graph_counts_template_fallbacks_and_options_in_one_depth_limit() {
    use crate::compiler_frontend::ast::const_values::const_execution::MAX_PROJECTION_DEPTH;
    let mut importer = ConsumerFoldedValueMaterialiser::new();
    let mut strings = StringTable::new();
    let mut constants = ConstValueStore::default();
    let mut pieces = vec![TemplatePiece::Slot(TemplateSlot {
        key: PublicTemplateSlotKey::Default,
        default: Some(SlotValue {
            type_id: CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool),
            value: PublicFoldedValue::Bool(true),
            provenance: SyntheticInterfaceProvenance::empty(),
        }),
    })];
    let children = MAX_PROJECTION_DEPTH / 2;
    for _ in 0..children {
        pieces = vec![TemplatePiece::InsertChild { body: pieces }];
    }
    let mut folded = PublicFoldedValue::ConstTemplate {
        template: Box::new(PublicConstTemplate {
            kind: TemplatePatternKind::Wrapper,
            output: TemplateOutput::Text,
            receivers: Vec::new(),
            declarations: Vec::new(),
            checks: Default::default(),
            pieces,
            formatted_insert: false,
            folded_provenance: SyntheticInterfaceProvenance::empty(),
        }),
        folded: None,
    };
    let mut ty = builtin_type_ids::STRING;
    // One template value, its piece list and the fallback Bool consume three levels.
    for _ in children + 3..MAX_PROJECTION_DEPTH {
        folded = PublicFoldedValue::OptionSome(Box::new(folded));
        ty = importer.type_environment.intern_option(ty);
    }
    let root = materialize_folded_value(
        &mut importer,
        &folded,
        ty,
        &mut constants,
        &mut strings,
        None,
    )
    .unwrap();
    let count = constants.value_count();
    let outer = importer.type_environment.intern_option(ty);
    let error = materialize_folded_value(
        &mut importer,
        &PublicFoldedValue::OptionSome(Box::new(folded)),
        outer,
        &mut constants,
        &mut strings,
        None,
    )
    .unwrap_err();
    assert!(matches!(error, ConstValueStoreError::Diagnostic(_)));
    assert_eq!(constants.value_count(), count);
    assert!(matches!(
        constants.payload(root),
        Some(ConstValuePayload::OptionSome(_))
    ));
}

#[test]
fn folded_graph_import_rejects_unfinished_and_wrong_type_references() {
    let mut importer = ConsumerFoldedValueMaterialiser::new();
    let mut strings = StringTable::new();
    let mut constants = ConstValueStore::default();
    let child_type = importer
        .intern_canonical_type(&folded_graph_child_type(), &mut strings)
        .unwrap();
    let outer_type = importer
        .type_environment
        .intern_collection(child_type, None);
    let reference = PublicFoldedValue::AllocationReference {
        index: 0,
        provenance: SyntheticInterfaceProvenance::empty(),
    };
    let cycle = folded_graph_definition(
        PublicFoldedValue::Collection(vec![reference.clone()]),
        SyntheticInterfaceProvenance::empty(),
    );
    let unresolved = "does not name a completed definition in this root";
    let wrong_type = PublicFoldedValue::Collection(vec![
        folded_graph_definition(
            PublicFoldedValue::Collection(Vec::new()),
            SyntheticInterfaceProvenance::empty(),
        ),
        PublicFoldedValue::Collection(vec![reference.clone()]),
    ]);
    let wrong_index = PublicFoldedValue::AllocationDefinition {
        index: 1,
        definition: Box::new(FoldedAllocationDefinition {
            type_identity: folded_graph_child_type(),
            value: PublicFoldedValue::Collection(Vec::new()),
            provenance: SyntheticInterfaceProvenance::empty(),
        }),
    };
    for (folded, expected_type, reason) in [
        (&reference, child_type, unresolved),
        (&cycle, child_type, unresolved),
        (
            &wrong_type,
            outer_type,
            "no same-type allocation definition",
        ),
        (
            &wrong_index,
            child_type,
            "must have consecutive authored indices",
        ),
    ] {
        let before = constants.value_count();
        let failure = materialize_public_folded_value(
            &mut importer,
            folded,
            expected_type,
            &mut constants,
            &mut strings,
            None,
        )
        .unwrap_err();
        assert!(failure.primary.message.contains(reason), "{failure:?}");
        assert_eq!(
            constants.value_count(),
            before,
            "a malformed root must publish no partial graph"
        );
    }
}
