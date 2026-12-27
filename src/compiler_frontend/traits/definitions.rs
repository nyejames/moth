//! Resolved trait metadata produced during AST environment construction.
//!
//! WHAT: stores trait definitions after names, visibility, `This`, and requirement signatures
//! have been resolved into compiler-owned identities.
//! WHY: trait declarations and evidence have a focused lookup surface separate from value and
//!      nominal type declarations.

use crate::compiler_frontend::ast::statements::functions::FunctionParameter;
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::execution_constraints::{ConstraintSet, RequiredConstraints};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::traits::ids::{TraitId, TraitRequirementId};

/// Source/visibility ownership for a resolved trait definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TraitVisibility {
    /// Authored source trait. `exported` means the trait is public at its owner: declared in
    /// its module root's public export surface, or imported from a provider's public interface.
    /// Re-exported local traits are recognised through the root's export entries instead.
    Source { exported: bool },
    /// Compiler-owned core trait metadata visible without a user declaration.
    Core,
}

/// Resolved member requirement inside a trait declaration.
#[derive(Clone, Debug)]

pub(crate) struct ResolvedTraitRequirement {
    pub(crate) id: TraitRequirementId,
    pub(crate) name: StringId,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) kind: TraitRequirementKind,
}

impl ResolvedTraitRequirement {
    pub(crate) fn method(&self) -> Option<&TraitMethodRequirement> {
        match &self.kind {
            TraitRequirementKind::Field(_) => None,
            TraitRequirementKind::Method(method) => Some(method),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum TraitRequirementKind {
    Field(TypeId),
    Method(TraitMethodRequirement),
}

#[derive(Clone, Debug)]
pub(crate) struct TraitMethodRequirement {
    pub(crate) receiver: TraitReceiverRequirement,
    /// The parameters after the receiver. Defaults on a callback's inputs mean nothing here,
    /// because only the selected method invokes the callback.
    pub(crate) parameters: Vec<FunctionParameter>,
    pub(crate) return_contract: FunctionReturnContract,
    /// The guarantees every selected method must prove: the trait's own and this requirement's.
    pub(crate) constraints: ConstraintSet,
    /// Where this module states those guarantees, empty for a trait projected from another module
    /// or into a generated one.
    ///
    /// A guarantee stated at both levels keeps the requirement's own site.
    pub(crate) constraint_sites: RequiredConstraints,
}

/// Required receiver access for a trait method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TraitReceiverRequirement {
    Immutable { this_type: TypeId },
    Mutable { this_type: TypeId },
}

/// Complete resolved trait definition.
#[derive(Clone, Debug)]

pub(crate) struct ResolvedTraitDefinition {
    pub(crate) id: TraitId,
    pub(crate) name: StringId,
    pub(crate) canonical_path: PathId,
    pub(crate) source_file: PathId,
    pub(crate) this_type: TypeId,
    pub(crate) requirements: Vec<ResolvedTraitRequirement>,
    pub(crate) declaration_span: Option<SourceSpan>,
    pub(crate) visibility: TraitVisibility,
}
