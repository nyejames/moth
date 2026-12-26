//! Public custom-builder SDK.
//!
//! WHAT: lets a separate Rust crate describe its packages, source kinds, entry destinations
//!       and configuration section, then check or build with that exact definition.
//! WHY: builders register through the compiler's existing package registries, build through the
//!      same orchestration as the CLI, and receive structured errors instead of reaching into
//!      compiler-internal builder plumbing.

mod compiled_project;
mod config_section;
mod definition;
mod error;
mod host_conversion;
mod host_requirements;
mod project;
mod schema;
mod static_content;

/// Deliberately re-exports the build system's single profile type.
///
/// WHAT: provides the canonical `moth::builder::BuildProfile` path.
/// WHY: the public SDK must use the existing profile type rather than define a second one.
pub use crate::build_system::build_profile::BuildProfile;
pub use crate::compiler_frontend::builder_root_slots::{
    RootSlotContract as EntryDestination, RootSlotType as EntryType,
};
pub use compiled_project::{
    BuildArtifacts, BuildContext, CompiledProject, ProjectPackage, Settings, WasmModule,
};
pub use config_section::{BoolSetting, ConfigSection, StringSetting};
pub use definition::{BuilderDefinition, BuilderDefinitionDraft, HostPackage, SourcePackage};
pub use error::{DiagnosticSite, Error, ErrorKind};
pub use moth_lexical::numeric::{
    decimal::NumberScale,
    fixed_scalar::{FixedScalar, FixedScalarValue},
};
pub use project::{
    BuildRequest, BuiltProject, ProjectBuilder, WrittenOutputs, build_project, check_project,
};
pub use schema::{
    Schema, SchemaBound, SchemaField, SchemaParameter, SchemaVariant, SourceSite, StaticType,
    StaticTypeKind,
};
pub use static_content::{
    CompiledEntry, Decimal, EntryFragment, ResourceOrigin, StaticValue, StaticValueKind,
    StructuralText, TextPiece,
};

#[cfg(test)]
mod tests;
