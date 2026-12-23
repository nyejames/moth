//! Project-config setting catalogue.
//!
//! WHAT: the flat set of named settings one builder surface accepts in `@config.moth`: the
//!       compiler's project settings plus the settings of each registered builder section.
//! WHY: the config service types every direct named insert through the ordinary receiving slot
//!      rules, so a setting only declares its receiving type and the facts the build owner applies
//!      after folding.

use crate::compiler_frontend::builder_root_slots::{
    BuilderRootSlotSchema, RootSlotContract, RootSlotSupply, RootSlotType,
};
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// The reserved name of the record which used to hold the compiler's project settings.
const LEGACY_PROJECT_RECORD: &str = "project";

/// One setting `@config.moth` may supply.
#[derive(Clone, Debug)]
pub struct ConfigSchemaField {
    pub name: Cow<'static, str>,
    /// The type the setting's insert receives.
    pub shape: RootSlotType,
    /// Whether the project must supply this setting.
    pub required: bool,
    /// Value applied when the project omits this setting.
    pub(crate) default: Option<PublicFoldedValue>,
    /// Whether a compiler setting may depend on `$config` inputs. Builder settings always may.
    pub configurable: bool,
}

impl ConfigSchemaField {
    pub fn new(name: impl Into<Cow<'static, str>>, shape: RootSlotType) -> Self {
        Self {
            name: name.into(),
            shape,
            required: false,
            default: None,
            configurable: false,
        }
    }

    pub fn configurable(mut self) -> Self {
        self.configurable = true;
        self
    }

    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    pub(crate) fn default(mut self, value: PublicFoldedValue) -> Self {
        self.default = Some(value);
        self
    }
}

/// The settings one builder registers. The name owns the stored values and stays reserved so that
/// a legacy `name #= (...)` record is diagnosed.
#[derive(Clone, Debug)]
pub struct NamedConfigSectionSchema {
    pub name: Cow<'static, str>,
    pub fields: Vec<ConfigSchemaField>,
}

/// Every setting one builder surface accepts.
#[derive(Clone, Debug)]
pub struct ConfigSchemas {
    project: Vec<ConfigSchemaField>,
    project_sections: Vec<NamedConfigSectionSchema>,
    /// The flat namespace of all settings as typed config destinations.
    destinations: BuilderRootSlotSchema,
}

impl ConfigSchemas {
    pub fn new(project: Vec<ConfigSchemaField>) -> Self {
        let mut destinations = BuilderRootSlotSchema::default();
        register_destinations(&mut destinations, &project);
        Self {
            project,
            project_sections: Vec::new(),
            destinations,
        }
    }

    pub fn project_sections(&self) -> &[NamedConfigSectionSchema] {
        &self.project_sections
    }

    pub fn register_project_section(&mut self, section: NamedConfigSectionSchema) {
        register_destinations(&mut self.destinations, &section.fields);
        self.project_sections.push(section);
    }

    pub(crate) fn destinations(&self) -> &BuilderRootSlotSchema {
        &self.destinations
    }

    /// Names which held settings records before every setting became its own insert.
    pub(crate) fn reserved_record_names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(LEGACY_PROJECT_RECORD).chain(
            self.project_sections
                .iter()
                .map(|section| section.name.as_ref()),
        )
    }

    /// Finds one setting and the builder section which owns it, if any.
    pub(crate) fn setting(&self, name: &str) -> Option<(Option<&str>, &ConfigSchemaField)> {
        self.settings().find(|(_, field)| field.name == name)
    }

    /// Every setting with its owning builder section, compiler settings first.
    pub(crate) fn settings(&self) -> impl Iterator<Item = (Option<&str>, &ConfigSchemaField)> {
        self.project
            .iter()
            .map(|field| (None, field))
            .chain(self.project_sections.iter().flat_map(|section| {
                section
                    .fields
                    .iter()
                    .map(|field| (Some(section.name.as_ref()), field))
            }))
    }

    /// Checks section names, the flat setting namespace and every receiving type.
    pub(crate) fn validate(&self) -> Result<(), String> {
        let mut section_names = HashSet::new();
        for section in &self.project_sections {
            let name = section.name.as_ref();
            if name == LEGACY_PROJECT_RECORD {
                return Err(format!("Config section name '{name}' is reserved."));
            }
            if !section_names.insert(name) {
                return Err(format!(
                    "Config section '{name}' is registered more than once."
                ));
            }
        }

        let mut owners = HashMap::new();
        for (section, field) in self.settings() {
            let owner = match section {
                Some(section) => format!("config section '{section}'"),
                None => "the compiler".to_owned(),
            };
            if let Some(first) = owners.insert(field.name.as_ref(), owner) {
                return Err(format!(
                    "Config setting '{}' is defined by {first} and by {}.",
                    field.name,
                    owners[field.name.as_ref()]
                ));
            }
            // Config loads no packages, so no exported type could be bound.
            if field.shape.exported_type().is_some() {
                return Err(format!(
                    "Config setting '{}' cannot receive an exported package type.",
                    field.name
                ));
            }
            if field.required && field.default.is_some() {
                return Err(format!(
                    "Config setting '{}' cannot be both required and defaulted.",
                    field.name
                ));
            }
            if let Some(default) = &field.default
                && !default_matches_shape(default, &field.shape)
            {
                return Err(format!(
                    "Config setting '{}' has a default which does not match its declared type.",
                    field.name
                ));
            }
        }
        self.destinations.validate()
    }
}

/// Whether a registered default is a value of the setting's declared type. Exported package types
/// are refused before this, so they match nothing.
fn default_matches_shape(value: &PublicFoldedValue, shape: &RootSlotType) -> bool {
    use PublicFoldedValue as Value;

    match (shape, value) {
        (RootSlotType::Text, Value::String(_))
        | (RootSlotType::Bool, Value::Bool(_))
        | (RootSlotType::Char, Value::Char(_))
        | (RootSlotType::Optional(_), Value::OptionNone) => true,
        (RootSlotType::FixedScalar(scalar), Value::FixedScalar(value)) => value.scalar() == *scalar,
        (RootSlotType::Decimal(scale), Value::Number(number)) => number.scale() == *scale,
        (RootSlotType::Optional(inner), Value::OptionSome(value)) => {
            default_matches_shape(value, inner)
        }
        (RootSlotType::Collection(element), Value::Collection(items)) => items
            .iter()
            .all(|item| default_matches_shape(item, element)),
        _ => false,
    }
}

fn register_destinations(destinations: &mut BuilderRootSlotSchema, fields: &[ConfigSchemaField]) {
    for field in fields {
        destinations.register(
            field.name.as_ref(),
            RootSlotContract {
                received: field.shape.clone(),
                supply: RootSlotSupply::Value,
                // The build owner requires settings after it applies defaults.
                required: false,
            },
        );
    }
}
