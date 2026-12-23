//! Builder-owned project configuration sections.
//!
//! WHAT: a builder describes the settings its projects may supply in `@config.moth`: strings and
//! bools with required or defaulted rules. `finish` adds them to the surface's setting catalogue.
//! WHY: configuration stays a compiler-owned compile-time source. The builder only declares setting
//! names, value types, required status and defaults, so validation, diagnostics and the stored
//! values keep their one existing owner.

use super::Error;
use crate::build_system::output::{
    BuilderIdentity, DEV_OUTPUT_FIELD, RELEASE_OUTPUT_FIELD, output_root_settings,
};
use crate::builder_surface::config_schema::{ConfigSchemaField, NamedConfigSectionSchema};
use crate::compiler_frontend::builder_root_slots::RootSlotType;
use crate::compiler_frontend::folded_value::{OwnedFoldedString, PublicFoldedValue};
use moth_lexical::identifier::{is_identifier, is_reserved_user_name};
use std::collections::HashSet;

/// The configuration section one builder definition declares.
///
/// `BuilderDefinitionDraft::config` passes this value to the description closure. A definition has
/// at most one section, and `finish` also registers the automatic `dev_output` and `release_output`
/// settings every builder section carries.
#[derive(Debug, Clone)]
pub struct ConfigSection {
    name: String,
    strings: Vec<StringSetting>,
    bools: Vec<BoolSetting>,
}

impl ConfigSection {
    pub(crate) fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            strings: Vec::new(),
            bools: Vec::new(),
        }
    }

    /// Declares a string setting.
    ///
    /// The returned setting records whether the setting is required and the value an omitted setting
    /// reads.
    pub fn string(&mut self, name: impl Into<String>) -> &mut StringSetting {
        self.strings.push(StringSetting {
            name: name.into(),
            required: false,
            default: None,
        });
        self.strings
            .last_mut()
            .expect("the string setting was just pushed")
    }

    /// Declares a bool setting.
    ///
    /// The returned setting records whether the setting is required and the value an omitted setting
    /// reads.
    pub fn bool(&mut self, name: impl Into<String>) -> &mut BoolSetting {
        self.bools.push(BoolSetting {
            name: name.into(),
            required: false,
            default: None,
        });
        self.bools
            .last_mut()
            .expect("the bool setting was just pushed")
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Validates the description and builds the section's settings.
    ///
    /// WHAT: rejects names and setting combinations the setting catalogue can't accept, then returns
    ///       the described settings plus the shared output roots.
    /// WHY: every mistake here belongs to the builder author, so `finish` must report it as an
    ///      invalid definition which names the section.
    pub(crate) fn build_schema(&self) -> Result<NamedConfigSectionSchema, Error> {
        validate_section_name(&self.name)?;
        self.validate_fields()?;

        let strings = self.strings.iter().map(|setting| {
            let default = setting
                .default
                .clone()
                .map(|value| PublicFoldedValue::String(OwnedFoldedString::Text(value)));
            declared_setting(&setting.name, RootSlotType::Text, setting.required, default)
        });
        let bools = self.bools.iter().map(|setting| {
            let default = setting.default.map(PublicFoldedValue::Bool);
            declared_setting(&setting.name, RootSlotType::Bool, setting.required, default)
        });

        Ok(NamedConfigSectionSchema {
            name: self.name.clone().into(),
            fields: strings.chain(bools).chain(output_root_settings()).collect(),
        })
    }

    /// Rejects setting names the schema or the shared settings store cannot accept.
    fn validate_fields(&self) -> Result<(), Error> {
        let mut field_names = HashSet::new();

        for (name, required, has_default) in self
            .strings
            .iter()
            .map(|setting| {
                (
                    setting.name.as_str(),
                    setting.required,
                    setting.default.is_some(),
                )
            })
            .chain(self.bools.iter().map(|setting| {
                (
                    setting.name.as_str(),
                    setting.required,
                    setting.default.is_some(),
                )
            }))
        {
            if !is_identifier(name) {
                return Err(Error::invalid_definition(format!(
                    "Config section '{}' setting '{name}' must be a Moth identifier.",
                    self.name
                )));
            }

            if is_reserved_user_name(name) {
                return Err(Error::invalid_definition(format!(
                    "Config section '{}' setting '{name}' is a reserved Moth name, so a project \
                     could never author it.",
                    self.name
                )));
            }

            if matches!(name, DEV_OUTPUT_FIELD | RELEASE_OUTPUT_FIELD) {
                return Err(Error::invalid_definition(format!(
                    "Config section '{}' setting '{name}' is reserved for the automatic output roots.",
                    self.name
                )));
            }

            if !field_names.insert(name) {
                return Err(Error::invalid_definition(format!(
                    "Config section '{}' declares setting '{name}' more than once.",
                    self.name
                )));
            }

            if required && has_default {
                return Err(Error::invalid_definition(format!(
                    "Config section '{}' setting '{name}' cannot be both required and defaulted.",
                    self.name
                )));
            }
        }

        Ok(())
    }
}

/// A declared string setting of a builder configuration section.
#[derive(Debug, Clone)]
pub struct StringSetting {
    name: String,
    required: bool,
    default: Option<String>,
}

impl StringSetting {
    /// Requires the project to author this setting.
    pub fn required(&mut self) -> &mut Self {
        self.required = true;
        self
    }

    /// Supplies the value the setting reads when the project omits it.
    pub fn default(&mut self, value: impl Into<String>) -> &mut Self {
        self.default = Some(value.into());
        self
    }
}

/// A declared bool setting of a builder configuration section.
#[derive(Debug, Clone)]
pub struct BoolSetting {
    name: String,
    required: bool,
    default: Option<bool>,
}

impl BoolSetting {
    /// Requires the project to author this setting.
    pub fn required(&mut self) -> &mut Self {
        self.required = true;
        self
    }

    /// Supplies the value the setting reads when the project omits it.
    pub fn default(&mut self, value: bool) -> &mut Self {
        self.default = Some(value);
        self
    }
}

fn declared_setting(
    name: &str,
    shape: RootSlotType,
    required: bool,
    default: Option<PublicFoldedValue>,
) -> ConfigSchemaField {
    let mut setting = ConfigSchemaField::new(name.to_owned(), shape);
    setting.required = required;
    setting.default = default;
    setting
}

/// Rejects a section name the compiler's config registries cannot accept.
///
/// Section names follow the custom-builder identity rule: a Moth identifier that is neither the
/// reserved `project` name nor a first-party builder identity, including ASCII case-only
/// variants, so a custom builder cannot claim the HTML builder's section. The shared reserved-name
/// policy applies too, because a project can never declare a constant with such a name.
fn validate_section_name(name: &str) -> Result<(), Error> {
    if name == "project" {
        return Err(Error::invalid_definition(
            "Config section name 'project' is reserved for the compiler's project settings.",
        ));
    }

    BuilderIdentity::custom(name)
        .map(|_| ())
        .map_err(|reason| {
            Error::invalid_definition(format!("Config section name '{name}' {reason}."))
        })?;

    if is_reserved_user_name(name) {
        return Err(Error::invalid_definition(format!(
            "Config section name '{name}' is a reserved Moth name, so a project could never \
             author it."
        )));
    }

    Ok(())
}
