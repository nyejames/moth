//! Nominal blueprint agreement and diagnostic provenance.

use super::*;
use crate::compiler_frontend::canonical_type_identity::CanonicalBuiltinType;
use crate::compiler_frontend::semantic_identity::{
    OriginTypeId, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

fn field() -> NominalFieldBlueprint {
    NominalFieldBlueprint {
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
        generic_parameters: vec![NominalGenericParameterBlueprint {
            name: "T".to_owned(),
            exported_identity: None,
            bounds: Box::new([]),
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
    let mut changed = source.clone();
    changed.generic_parameters[0].name = "U".to_owned();
    assert!(source != changed);
    let mut changed = source.clone();
    changed.generic_parameters[0].bounds = vec![CanonicalTraitIdentity::Core(
        crate::compiler_frontend::canonical_type_identity::CanonicalCoreTraitIdentity::Displayable,
    )]
    .into_boxed_slice();
    assert!(source != changed);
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
