//! Immutable declaring-module context for generated generic functions.
//!
//! WHAT: captures stable syntax and canonical callable/value inputs before executable AST
//! lowering. Same-module requests and published providers reconstruct from those owned facts.
//! WHY: generated sidecars must compile in an independent type environment without reopening
//! source or retaining declaration/default expression graphs through summary convergence.
//!
//! The lane map is explicit: stable capture contracts are in `stable_types`,
//! frozen artefact reconstruction in `artefact_emit`, visibility/namespace capture in
//! `visibility`, pre-HIR detachment and publication in `preparation_freeze`, and sidecar
//! emission/evidence in `sidecar_build`. The remaining children own syntax, file-reference,
//! nominal-blueprint, semantic-closure and alias projection details.
mod alias_projection;
mod artefact_emit;
mod const_materialisation;
mod frozen_file_references;
mod frozen_syntax;
mod nominal_blueprints;
mod preparation_freeze;
mod semantic_closure;
mod sidecar_build;
mod stable_types;
mod visibility;

use crate::compiler_frontend::ast::AstBuildResult;
use crate::compiler_frontend::ast::authored_failure_validation::AuthoredFailureValidation;
#[cfg(test)]
use crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::values::materialize_public_folded_value;
use crate::compiler_frontend::ast::module_ast::finalization::finalizer::AuthoredFailureRequesterCapture;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::module_compilation::ProviderMaterialisationRegistry;
use crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity;
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;

pub(crate) use artefact_emit::ModuleMaterialisationContext;
#[cfg(test)]
pub(crate) use const_materialisation::reuse_probe;
pub(crate) use const_materialisation::{
    ConstFunctionMaterialisationTarget, materialise_imported_const_function,
    materialise_retained_const_function,
};
pub(crate) use nominal_blueprints::{registered_type_projection, with_registered_type_projection};
pub(crate) use preparation_freeze::{
    ModuleMaterialisationCapture, ModuleMaterialisationEnvironmentInput,
    ModuleMaterialisationPreparation, ModuleMaterialisationPreparationBuilder,
    ModuleMaterialisationPreparedBuilder,
};
pub(crate) use sidecar_build::bootstrap_call_summary_from_signature;
pub(crate) use stable_types::StableFunctionTarget;
use std::sync::Arc;

pub(crate) struct MaterialisedGenericAst {
    pub(crate) build_result: AstBuildResult,
    pub(crate) instance_path: PathId,
    pub(crate) source_owner: FrozenIdentityHandle,
}

#[derive(Clone, Copy)]
pub(crate) enum GenericMaterialisationPurpose {
    Executable,
    FailureValidation,
}

/// Transient handoff from concrete AST materialisation to its consumer.
#[allow(
    clippy::large_enum_variant,
    reason = "the result is consumed individually and keeping the executable AST by value avoids an allocation for every generated request"
)]
pub(crate) enum MaterialisedGenericBody {
    Executable(MaterialisedGenericAst),
    FailureValidation {
        validation: AuthoredFailureValidation,
        requester: Option<Box<AuthoredFailureRequesterCapture>>,
        instance_path: PathId,
        source_owner: FrozenIdentityHandle,
    },
}

impl MaterialisedGenericBody {
    pub(crate) fn into_executable(self) -> MaterialisedGenericAst {
        match self {
            Self::Executable(ast) => ast,
            Self::FailureValidation { .. } => {
                crate::compiler_bug!(
                    crate::compiler_frontend::compiler_messages::CompilerStage::GenericMaterialisation,
                    "Executable materialisation returned failure validation facts"
                )
            }
        }
    }
}

/// Active build services and requester facts for one published generic materialisation.
///
/// The published context owns only stable declaration artefacts. Build-lifetime registries,
/// source-path folding policy and the requester-local evidence environment enter through this
/// transient input and are never retained by successful module metadata.
pub(crate) struct ModuleMaterialisationInput<'a> {
    pub(crate) identity: &'a GeneratedFunctionIdentity,
    pub(crate) requester_context: &'a ModuleMaterialisationPreparation,
    pub(crate) requester_call_span: Option<SourceSpan>,
    pub(crate) external_package_registry: &'a Arc<ExternalPackageRegistry>,
    /// The live requester string table paired with `path_fork`.
    ///
    /// WHAT: the exact table generated materialisation interns into, so string IDs need no merge.
    /// WHY: mirroring `path_fork` keeps generated strings in the requester domain directly; the
    /// requester table is untouched between materialisation and lowering, so the IDs stay valid.
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork:
        &'a mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    pub(crate) style_directives: &'a StyleDirectiveRegistry,
    /// Completed provider rows that recover imported const function bodies during generated AST
    /// construction; the boundary registry is borrowed, never copied.
    pub(crate) provider_materialisations: &'a ProviderMaterialisationRegistry,
    pub(crate) template_const_loop_iteration_limit: usize,
    /// The requesting module owns generated work in current-schema attribution.
    #[cfg(feature = "timers")]
    pub(crate) timing_context: Option<crate::timing::TimingContext>,
}

#[cfg(test)]
#[path = "tests/frozen_body_tests.rs"]
mod frozen_body_tests;

#[cfg(test)]
#[path = "tests/semantic_closure_tests.rs"]
mod semantic_closure_tests;
