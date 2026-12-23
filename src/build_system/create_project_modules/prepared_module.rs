//! Stage 0 handoff record for one prepared module.
//!
//! WHAT: pairs the compiler-owned [`PreparedModuleInput`] with the scheduling facts Stage 0 needs
//!       between preparation and the module compile call.
//! WHY: preparation produces two different kinds of fact. The semantic payload belongs to the
//!      compiler and travels into module compilation unchanged. Implicit builder-package
//!      activation is a Stage 0 scheduling decision made from the source set that was actually
//!      prepared, so it stays build-owned and never enters the compiler input.

use crate::compiler_frontend::builder_root_slots::{BuilderRootSlotSchema, PackageTypeExport};
use crate::compiler_frontend::module_compilation::PreparedModuleInput;
use crate::compiler_frontend::source::SourceSpan;

/// One prepared module as Stage 0 holds it before scheduling its compile job.
pub(crate) struct PreparedModule {
    /// The provider-independent semantic payload handed to module compilation.
    pub(crate) semantic: PreparedModuleInput,
    /// Whether the selected, actually prepared semantic source set contains a `.mtf` file.
    ///
    /// This remains separate from `PreparedModuleInput::candidate_source_ids`: the candidate IDs
    /// preserve every owned source used for module-local provider resolution, while implicit
    /// builder providers may be enabled only by sources Stage 0 actually prepared and reached.
    pub(crate) contains_moth_template: bool,
}

impl PreparedModule {
    /// The package exports this module's direct root inserts receive.
    ///
    /// Like the template prelude, each is a provider dependency which no source clause names.
    pub(crate) fn demanded_exports<'slots>(
        &self,
        root_slots: &'slots BuilderRootSlotSchema,
    ) -> Vec<(&'slots PackageTypeExport, SourceSpan)> {
        root_slots.demanded_exports(
            &self
                .semantic
                .prepared_header_syntax
                .top_level_const_fragments,
            &self.semantic.string_table,
        )
    }
}
