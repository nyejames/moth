//! Stable file-reference rows retained by generic-function materialisation.
//!
//! The capture representation owns source-owned path handles, prepared reference classes and
//! portable outcomes. Donor-local paths and string identifiers are resolved before a row crosses
//! the materialisation boundary.

use crate::compiler_frontend::ast::module_ast::scope_context::{
    FrozenResolvedFileReference, FrozenResolvedFileReferenceOutcome,
    Stage0ResolvedFileReferenceOutcome, Stage0ResolvedFileReferenceView,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{CompilerStage, PreparedFailure};
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::paths::file_references::PreparedFileReferenceClass;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::paths::resource_identity::PortableResourcePath;
use crate::compiler_frontend::symbols::path_interner::PathId;

#[derive(Clone)]
pub(super) struct StableResolvedFileReference {
    pub(super) path_syntax: PathSyntaxId,
    pub(super) class: PreparedFileReferenceClass,
    pub(super) outcome: StableResolvedFileReferenceOutcome,
}

#[derive(Clone)]
pub(super) enum StableResolvedFileReferenceOutcome {
    NoPhysicalTarget,
    Content { value: PublicFoldedValue },
    Resource { owner_relative_path: String },
    IdentifiedSourceKind,
}

impl StableResolvedFileReference {
    pub(super) fn capture(
        path_syntax: PathSyntaxId,
        resolved: Stage0ResolvedFileReferenceView<'_>,
        content_value_at_path: &impl Fn(&PathId) -> Result<PublicFoldedValue, PreparedFailure>,
    ) -> Result<Self, PreparedFailure> {
        let outcome = match resolved.outcome {
            Stage0ResolvedFileReferenceOutcome::NoPhysicalTarget => {
                StableResolvedFileReferenceOutcome::NoPhysicalTarget
            }
            Stage0ResolvedFileReferenceOutcome::Content {
                logical_path,
                value,
            } => {
                let value = match value {
                    Some(value) => value.clone(),
                    None => {
                        let logical_path = logical_path.ok_or_else(|| {
                            InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                                "ordinary content reference had no logical source path before capture",
                            )
                        })?;
                        capture_public_content_value(content_value_at_path(&logical_path)?)?
                    }
                };
                StableResolvedFileReferenceOutcome::Content { value }
            }
            Stage0ResolvedFileReferenceOutcome::Resource {
                owner_relative_path,
                ..
            } => StableResolvedFileReferenceOutcome::Resource {
                owner_relative_path: owner_relative_path.as_str().to_owned(),
            },
            Stage0ResolvedFileReferenceOutcome::IdentifiedSourceKind => {
                StableResolvedFileReferenceOutcome::IdentifiedSourceKind
            }
            Stage0ResolvedFileReferenceOutcome::Diagnostic(_) => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "persistent generic body retained a diagnosed file reference; generic body validation must report it before capture",
                ).into());
            }
        };

        Ok(Self {
            path_syntax,
            class: resolved.class,
            outcome,
        })
    }

    pub(super) fn materialise(&self) -> Result<FrozenResolvedFileReference, InfrastructureFailure> {
        let outcome = match &self.outcome {
            StableResolvedFileReferenceOutcome::NoPhysicalTarget => {
                FrozenResolvedFileReferenceOutcome::NoPhysicalTarget
            }
            StableResolvedFileReferenceOutcome::Content { value } => {
                FrozenResolvedFileReferenceOutcome::Content {
                    value: value.clone(),
                }
            }
            StableResolvedFileReferenceOutcome::Resource {
                owner_relative_path,
            } => FrozenResolvedFileReferenceOutcome::Resource {
                owner_relative_path: PortableResourcePath::from_portable_spelling(
                    owner_relative_path.clone(),
                )?,
            },
            StableResolvedFileReferenceOutcome::IdentifiedSourceKind => {
                FrozenResolvedFileReferenceOutcome::IdentifiedSourceKind
            }
        };

        Ok(FrozenResolvedFileReference {
            path_syntax: self.path_syntax,
            class: self.class,
            outcome,
        })
    }
}

fn capture_public_content_value(
    value: PublicFoldedValue,
) -> Result<PublicFoldedValue, InfrastructureFailure> {
    if !matches!(
        value,
        PublicFoldedValue::String(_) | PublicFoldedValue::ConstTemplate { .. }
    ) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "synthetic content constant did not retain a portable String or open template",
        ));
    }
    Ok(value)
}
