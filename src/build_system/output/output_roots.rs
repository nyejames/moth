//! Output-root contract that every builder section shares.
//!
//! WHAT: names the `dev_output` and `release_output` settings, their default folders, the
//!       declarations each builder section uses and the type that holds validated values.
//! WHY: output roots feed output resolution for every builder. One owner keeps the names,
//!      defaults and storage from drifting between builders.

use crate::builder_surface::config_schema::ConfigSchemaField;
use crate::compiler_frontend::builder_root_slots::RootSlotType;
use crate::compiler_frontend::folded_value::{OwnedFoldedString, PublicFoldedValue};

/// Schema field name for the development output root.
pub(crate) const DEV_OUTPUT_FIELD: &str = "dev_output";

/// Schema field name for the release output root.
pub(crate) const RELEASE_OUTPUT_FIELD: &str = "release_output";

/// Folder the development output root uses when a builder section omits it.
pub(crate) const DEFAULT_DEV_OUTPUT: &str = "_dev";

/// Folder the release output root uses when a builder section omits it.
pub(crate) const DEFAULT_RELEASE_OUTPUT: &str = "_release";

/// Output roots that a builder section validated, with `None` where the section set none.
///
/// WHAT: holds the `dev_output` and `release_output` values after schema defaults apply.
/// WHY: output resolution reads these values for every builder, so they live with the output
///      policy rather than in any one builder's section type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OutputRootSettings {
    pub(crate) dev_output: Option<String>,
    pub(crate) release_output: Option<String>,
}

/// The output-root settings every builder section carries.
///
/// WHAT: `dev_output` and `release_output` as string settings whose defaults are the folders a
///       project uses when it omits them.
/// WHY: every builder section carries the same settings with the same defaults, so they are
///      declared once here and each builder adds them.
pub(crate) fn output_root_settings() -> [ConfigSchemaField; 2] {
    [
        (DEV_OUTPUT_FIELD, DEFAULT_DEV_OUTPUT),
        (RELEASE_OUTPUT_FIELD, DEFAULT_RELEASE_OUTPUT),
    ]
    .map(|(name, folder)| {
        ConfigSchemaField::new(name, RootSlotType::Text).default(PublicFoldedValue::String(
            OwnedFoldedString::Text(folder.to_owned()),
        ))
    })
}
