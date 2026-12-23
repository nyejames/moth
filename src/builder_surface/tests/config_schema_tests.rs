//! Config schema construction and builder surface validation tests.
//!
//! WHAT: covers setting declarations, the flat setting namespace and builder surface validation.
//! WHY: builder definitions must be deterministic and valid before project compilation.

use super::super::BuilderSurface;
use super::super::config_schema::{ConfigSchemaField, NamedConfigSectionSchema};
use crate::build_system::build::BackendBuilder;
use crate::builder_surface::PackageOrigin;
use crate::builder_surface::definition::BuilderSurfaceValidationError;
use crate::compiler_frontend::builder_root_slots::{
    PackageTypeExport, RootSlotContract, RootSlotSupply, RootSlotType,
};
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

#[test]
fn only_project_metadata_is_configurable_among_compiler_settings() {
    let surface = BuilderSurface::with_mandatory_core();
    let settings = surface
        .config_schemas
        .settings()
        .filter_map(|(section, setting)| section.is_none().then_some(setting))
        .collect::<Vec<_>>();
    for field in settings {
        assert_eq!(
            field.configurable,
            ["version", "author", "license"].contains(&field.name.as_ref()),
            "{}",
            field.name
        );
    }
}

fn surface_with_sections(sections: Vec<(&'static str, Vec<ConfigSchemaField>)>) -> BuilderSurface {
    let mut surface = BuilderSurface::with_mandatory_core();
    for (name, fields) in sections {
        surface
            .config_schemas
            .register_project_section(NamedConfigSectionSchema {
                name: name.into(),
                fields,
            });
    }
    surface
}

fn assert_invalid_definition(surface: BuilderSurface, expected: &str) {
    match surface.validate() {
        Err(BuilderSurfaceValidationError::InvalidDefinition(message)) => {
            assert!(message.contains(expected), "{message}");
        }
        other => panic!("expected an invalid definition, found {other:?}"),
    }
}

fn text_field(name: &'static str) -> ConfigSchemaField {
    ConfigSchemaField::new(name, RootSlotType::Text)
}

#[test]
fn setting_names_are_unique_across_the_compiler_and_every_section() {
    // A section setting can't take a compiler setting's name.
    assert_invalid_definition(
        surface_with_sections(vec![("game", vec![text_field("version")])]),
        "'version' is defined by",
    );
    // Two sections can't share a name.
    assert_invalid_definition(
        surface_with_sections(vec![
            ("game", vec![text_field("level")]),
            ("tools", vec![text_field("level")]),
        ]),
        "'level' is defined by",
    );
    // Only one section owns each output root.
    assert_invalid_definition(
        surface_with_sections(vec![
            ("game", vec![text_field("dev_output")]),
            ("tools", vec![text_field("dev_output")]),
        ]),
        "'dev_output' is defined by",
    );
}

#[test]
fn section_names_are_unique_and_not_reserved() {
    assert_invalid_definition(
        surface_with_sections(vec![("game", vec![]), ("game", vec![])]),
        "game",
    );
    assert_invalid_definition(surface_with_sections(vec![("project", vec![])]), "project");
}

#[test]
fn surface_rejects_contradictory_setting_declarations() {
    assert_invalid_definition(
        surface_with_sections(vec![(
            "game",
            vec![
                text_field("level")
                    .required()
                    .default(PublicFoldedValue::Bool(true)),
            ],
        )]),
        "level",
    );
}

#[test]
fn surface_rejects_unstorable_section_settings() {
    let optional = |inner| RootSlotType::Optional(Box::new(inner));
    let i32_type = RootSlotType::FixedScalar(FixedScalar::I32);
    let i32_default = PublicFoldedValue::FixedScalar(
        FixedScalarValue::signed(FixedScalar::I32, 1).expect("one fits I32"),
    );
    let fields = [
        ConfigSchemaField::new("value", i32_type.clone()),
        ConfigSchemaField::new("value", i32_type.clone()).default(i32_default),
        ConfigSchemaField::new("value", RootSlotType::Char),
        ConfigSchemaField::new(
            "value",
            RootSlotType::Collection(Box::new(RootSlotType::Text)),
        ),
        ConfigSchemaField::new("value", optional(i32_type)),
        ConfigSchemaField::new("value", optional(optional(RootSlotType::Text))),
        ConfigSchemaField::new("dev_output", RootSlotType::Bool),
        ConfigSchemaField::new("release_output", optional(RootSlotType::Text)),
    ];

    for field in fields {
        let description = format!("{}: {:?}", field.name, field.shape);
        let error = surface_with_sections(vec![("game", vec![field])])
            .validate()
            .expect_err(&description);
        assert!(
            matches!(error, BuilderSurfaceValidationError::InvalidDefinition(_)),
            "{description}: {error:?}"
        );
    }
}

#[test]
fn surface_accepts_storable_sections() {
    surface_with_sections(vec![
        (
            "game",
            vec![
                text_field("dev_output"),
                ConfigSchemaField::new(
                    "title",
                    RootSlotType::Optional(Box::new(RootSlotType::Text)),
                ),
            ],
        ),
        (
            "tools",
            vec![ConfigSchemaField::new(
                "enabled",
                RootSlotType::Optional(Box::new(RootSlotType::Bool)),
            )],
        ),
    ])
    .validate()
    .expect("supported setting types");
    HtmlProjectBuilder::new()
        .frontend_surface()
        .validate()
        .expect("HTML surface remains valid");
}

#[test]
fn surface_root_slots_reject_duplicates_and_unsupported_shapes() {
    let rejected = |register: &dyn Fn(&mut BuilderSurface), expected: &str| {
        let mut surface = BuilderSurface::with_mandatory_core();
        register(&mut surface);
        match surface.validate() {
            Err(BuilderSurfaceValidationError::InvalidDefinition(message)) => {
                assert!(message.contains(expected), "{message}");
            }
            other => panic!("expected an invalid definition, found {other:?}"),
        }
    };
    let contract = |received, supply| RootSlotContract {
        received,
        supply,
        required: false,
    };
    let number = || RootSlotType::FixedScalar(FixedScalar::I64);
    let optional = |inner| RootSlotType::Optional(Box::new(inner));

    rejected(
        &|surface| {
            surface.register_root_slot("title", RootSlotContract::collected_text());
            surface.register_root_slot("title", contract(number(), RootSlotSupply::Value));
        },
        "registered more than once",
    );
    rejected(
        &|surface| {
            surface.register_root_slot("count", contract(number(), RootSlotSupply::Collect));
        },
        "must receive text or a collection",
    );
    rejected(
        &|surface| {
            let nested = optional(optional(number()));
            let shape = RootSlotType::Collection(Box::new(nested));
            surface.register_root_slot("values", contract(shape, RootSlotSupply::Collect));
        },
        "optional of an optional",
    );
    rejected(
        &|surface| {
            let export =
                PackageTypeExport::new(PackageOrigin::Builder, "builder/absent", "", "Route");
            let shape = RootSlotType::Collection(Box::new(RootSlotType::Exported(export)));
            surface.register_root_slot("routes", contract(shape, RootSlotSupply::Collect));
        },
        "which the builder does not ship",
    );
}

#[test]
fn surface_root_slots_require_addressable_symbols() {
    let mut surface = BuilderSurface::with_mandatory_core();
    for name in ["title", "page_title", "_if", "Δ", "IF", "String"] {
        surface.register_root_slot(name, RootSlotContract::collected_text());
    }
    surface.validate().expect("symbol names are valid");

    for name in ["", "_", " ", "page title", "1", "1title", "if", "true"] {
        let mut surface = BuilderSurface::with_mandatory_core();
        surface.register_root_slot(name, RootSlotContract::collected_text());
        let error = surface.validate().expect_err("unaddressable root slot");
        let BuilderSurfaceValidationError::InvalidDefinition(message) = error;
        assert!(message.contains(&format!("{name:?}")), "{message}");
    }
}
