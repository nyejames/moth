//! Focused output policy, manifest and writer subsystem.
//!
//! WHAT: owns portable output-folder classification, validated plans, manifest recovery,
//! filesystem-safe batch emission and the output-root fields every builder section registers.
//! WHY: output ownership, cleanup and destination safety must exist once so CLI and the dev
//! server never drift. Backend-specific route semantics stay with the builder.

pub(crate) mod manifest;
mod orchestrator;
mod output_path;
mod output_roots;
mod platform;
mod policy;
#[cfg(test)]
#[path = "tests/probe.rs"]
pub(crate) mod probe;
mod publication;
mod staging;
pub(crate) use staging::is_publication_path;
mod writer;
pub(crate) use writer::OutputRejectionReason;
pub(crate) use writer::OutputWriteSummary;
#[cfg(test)]
pub(crate) use writer::{OutputDestinationOutcome, OutputWriteOutcome};

#[cfg(test)]
mod tests;

pub(crate) use output_path::{
    OutputPathIdentity, PortableRelativePath, output_path_identity, parse_native_relative_path,
    parse_relative_path, path_starts_with_component_identity, percent_encode_url_path,
    percent_encode_url_segment,
};
pub(crate) use output_roots::{
    DEFAULT_DEV_OUTPUT, DEFAULT_RELEASE_OUTPUT, DEV_OUTPUT_FIELD, OutputRootSettings,
    RELEASE_OUTPUT_FIELD, output_root_settings,
};
pub(crate) use policy::ValidatedOutputFolder;
pub(crate) use policy::canonical_output_root_for_identity;
pub(crate) use policy::classify_output_folder;
pub(crate) use policy::validate_output_folder_containment;

pub(crate) use policy::{
    BuilderIdentity, CleanupPolicy, OutputOwner, OutputPlan, SingleFileOutputPlan,
    ValidatedDirectoryOutputSettings, ValidatedOutputPlan,
};

pub(crate) use orchestrator::{WriteMode, WriteOptions, write_project_outputs};
