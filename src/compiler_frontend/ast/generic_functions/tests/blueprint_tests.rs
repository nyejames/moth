//! Nominal blueprint agreement and diagnostic provenance.

use super::super::stable_types::StableGenericParameter;
use super::*;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalCoreTraitIdentity, CanonicalTraitIdentity,
};
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::semantic_identity::{
    ConstSiteOrigin, ConstSiteOwner, OriginTypeId, StableModuleOriginIdentity,
    StableOwnedSourceIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::ForcedExhaustionGuard;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::sync::Arc;

fn field() -> NominalFieldBlueprint {
    NominalFieldBlueprint {
        private: false,
        default_sites: Default::default(),
        name: "value".to_owned(),
        field_type: MaterialisationTypeBlueprint::Canonical(CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        )),
        folded_default: Some(PublicFoldedValue::FixedScalar(
            FixedScalarValue::signed(FixedScalar::I32, 7).expect("7 fits I32"),
        )),
        span: Some(SourceSpan::new(
            SourceId::COMPILATION_ROOT,
            LocalSpan::source_start(),
        )),
    }
}

fn blueprint() -> NominalMaterialisationBlueprint {
    NominalMaterialisationBlueprint {
        generic_parameters: vec![StableGenericParameter {
            name: "T".to_owned(),
            exported_identity: None,
            limit: GenericLimit::Unrestricted,
        }]
        .into_boxed_slice(),
        definition: NominalMaterialisationDefinition {
            fields: vec![field()].into_boxed_slice(),
            variants: vec![NominalChoiceVariantBlueprint {
                name: "Some".to_owned(),
                tag: 0,
                payload_fields: vec![field()].into_boxed_slice(),
            }]
            .into_boxed_slice(),
        },
    }
}

#[test]
fn hidden_const_blueprint_path_exhaustion_stays_a_source_diagnostic() {
    use super::super::artefact_emit::ModuleMaterialisationContext;
    use super::super::const_materialisation::{
        ConstFunctionMaterialisationTarget, register_materialised_nominals,
    };
    use super::super::stable_types::StableNominalBinding;
    use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
    use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
    use crate::compiler_frontend::ast::module_ast::environment::TopLevelDeclarationTable;
    use crate::compiler_frontend::ast::templates::tir::TemplateIrStore;
    use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
    use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
    use std::cell::RefCell;

    let module = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("blueprint-tests"),
        "provider".to_owned(),
        ModuleRootRole::Normal,
    );
    let source = StableOwnedSourceIdentity::from_relative_source_path(
        module.clone(),
        std::path::Path::new("@mod.moth"),
    )
    .expect("the provider source has a portable path");
    let identity =
        CanonicalTypeIdentity::SourceNominal(OriginTypeId::from_const_site(ConstSiteOrigin {
            owner: ConstSiteOwner::PrivateConstant {
                source,
                name: "settings".to_owned(),
            },
            ordinal: 0,
        }));
    let mut context = ModuleMaterialisationContext::from_const_origins_for_test(vec![None]);
    let row = &mut Arc::make_mut(&mut context.const_functions)[0];
    let mut definition = blueprint();
    definition.generic_parameters = Box::new([]);
    definition.definition.fields = Box::new([]);
    row.nominal_blueprints.insert(identity, definition.clone());
    let mut target = ConstFunctionMaterialisationTarget {
        declaration_table: &mut Rc::new(TopLevelDeclarationTable::empty()),
        resolved_constants: &mut Rc::default(),
        early_const_function_signatures: &Default::default(),
        const_function_executables: &Default::default(),
        type_environment: &mut TypeEnvironment::new(),
        expression_builder: &mut AstExpressionBuilder::new().unwrap(),
        const_values: &mut ConstValueStore::default(),
        string_table: &mut StringTable::new(),
        path_fork: &mut PathInternerFork::empty(),
        external_package_registry: &Arc::new(ExternalPackageRegistry::new()),
        style_directives: &StyleDirectiveRegistry::built_ins(),
        file_value_resolution: None,
        template_ir_store: &Rc::new(RefCell::new(TemplateIrStore::new())),
        provider_materialisations: None,
        materialised_const_provider_origins: &mut FxHashMap::default(),
        materialised_const_function_paths: &mut FxHashSet::default(),
        materialised_const_constant_paths: &mut FxHashSet::default(),
        budget_span: None,
        budget_owner: None,
    };
    let mut fields = FxHashMap::default();
    let mut variants = FxHashMap::default();
    let exhausted = ForcedExhaustionGuard::new();
    let error = register_materialised_nominals(row, &mut fields, &mut variants, &mut target)
        .expect_err("an unregistered hidden const identity needs a new path");
    assert!(matches!(error, ExpressionParseError::Diagnostic(_)));
    drop(exhausted);

    // Two visible routes and a second reachable helper must reuse the same folded slots.
    let named = CanonicalTypeIdentity::SourceNominal(OriginTypeId::new(
        module.clone(),
        "Choice".into(),
        OriginTypeCategory::Custom,
    ));
    row.nominal_blueprints.clear();
    row.nominal_blueprints.insert(named.clone(), definition);
    row.nominals = ["Choice", "Alias"]
        .map(|name| StableNominalBinding {
            local_path: target
                .path_fork
                .try_intern_portable_path(name, target.string_table)
                .unwrap(),
            identity: named.clone(),
        })
        .into();
    let before = target.const_values.value_count();
    for _ in 0..2 {
        register_materialised_nominals(row, &mut fields, &mut variants, &mut target).unwrap();
        assert_eq!(
            target.const_values.value_count() - before,
            1,
            "one published payload default"
        );
    }
    row.nominals[0].identity = CanonicalTypeIdentity::SourceNominal(OriginTypeId::new(
        module,
        "Missing".into(),
        OriginTypeCategory::Custom,
    ));
    let error = register_materialised_nominals(row, &mut fields, &mut variants, &mut target)
        .expect_err("a missing retained blueprint is a malformed contract");
    let ExpressionParseError::Infrastructure(errors) = error else {
        panic!("a malformed blueprint contract must remain an infrastructure failure");
    };
    assert_eq!(errors.primary.kind, InfrastructureFailureKind::Internal);
}

#[test]
fn nominal_blueprint_agreement_checks_both_member_sets_but_not_provenance() {
    let source = blueprint();
    let mut imported = source.clone();
    imported.definition.fields[0].span = None;
    imported.definition.variants[0].payload_fields[0].span = None;
    assert!(source == imported);
    imported.merge_provenance_from(&source);
    assert!(imported.definition.fields[0].span == source.definition.fields[0].span);
    assert!(
        imported.definition.variants[0].payload_fields[0].span
            == source.definition.variants[0].payload_fields[0].span
    );

    let mut changed = source.clone();
    changed.definition.fields[0].name = "other".to_owned();
    assert!(source != changed);
    let mut changed = source.clone();
    changed.definition.fields[0].field_type = MaterialisationTypeBlueprint::Canonical(
        CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool),
    );
    assert!(source != changed);
    let mut changed = source.clone();
    changed.definition.fields[0].folded_default = None;
    assert!(source != changed);
    let mut changed = source.clone();
    changed.definition.variants[0].payload_fields[0].folded_default = None;
    assert!(source != changed);
    let mut changed = source.clone();
    changed.definition.variants[0].name = "None".to_owned();
    assert!(source != changed);
    let mut changed = source.clone();
    changed.definition.variants[0].tag = 1;
    assert!(source != changed);
    let mut changed = source.clone();
    changed.definition.variants[0].payload_fields[0].name = "other".to_owned();
    assert!(source != changed);
    let mut renamed = source.clone();
    renamed.generic_parameters[0].name = "U".to_owned();
    assert!(source == renamed);
    let mut changed = source.clone();
    for limit in [
        GenericLimit::Numeric(NumericFamily::Integer),
        GenericLimit::Trait {
            identity: CanonicalTraitIdentity::Core(CanonicalCoreTraitIdentity::Displayable),
            direct: false,
        },
    ] {
        changed.generic_parameters[0].limit = limit;
        assert!(source != changed);
    }
    let origin = OriginTypeId::new(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("blueprint-tests"),
            "provider".to_owned(),
            ModuleRootRole::Normal,
        ),
        "Box".to_owned(),
        OriginTypeCategory::Custom,
    );
    let mut changed = source.clone();
    changed.generic_parameters[0].exported_identity = Some(ExportedGenericParameterIdentity::new(
        GenericDeclarationOrigin::nominal_type(origin).expect("custom origins declare generics"),
        0,
        "T".to_owned(),
    ));
    assert!(source != changed);
}
