//! Parse-only syntax shells for trait declarations and requirements.
//!
//! WHAT: data structures produced by header parsing when it encounters trait-related syntax.
//! WHY: header parsing owns top-level declaration discovery; these shells preserve the parsed
//!      shape so that later phases (AST, type resolution, evidence validation) can consume it.
//!
//! These shells intentionally stay parse-only; semantic trait identity belongs to AST environment
//! construction after dependency bindings, visibility and type metadata are available.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::signature_members::FunctionSignatureSyntax;
use crate::compiler_frontend::execution_constraints::RequiredConstraints;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathIdRemap, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap};

/// Parsed trait declaration shell: `TRAIT = { constraints, requirements }`
#[derive(Clone, Debug)]
pub struct TraitDeclarationSyntax {
    pub name: StringId,
    pub name_span: SourceSpan,
    /// Constraints written before the first requirement, which apply only to methods.
    pub constraints: RequiredConstraints,
    pub requirements: Vec<TraitRequirementSyntax>,
    pub span: SourceSpan,
}

/// One field or method requirement inside a trait block.
#[derive(Clone, Debug)]
pub struct TraitRequirementSyntax {
    pub name: StringId,
    pub span: SourceSpan,
    pub kind: TraitRequirementSyntaxKind,
}

#[derive(Clone, Debug)]
pub enum TraitRequirementSyntaxKind {
    Field(ParsedTypeRef),
    Method(FunctionSignatureSyntax),
}

impl TraitRequirementSyntax {
    pub(crate) fn method(&self) -> Option<&FunctionSignatureSyntax> {
        match &self.kind {
            TraitRequirementSyntaxKind::Field(_) => None,
            TraitRequirementSyntaxKind::Method(signature) => Some(signature),
        }
    }
}

impl TraitDeclarationSyntax {
    /// Remap every interned string owned by this trait declaration.
    // Called when merging per-file frontend outputs into the module-wide compilation.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.name = remap.get(self.name);
        for requirement in &mut self.requirements {
            requirement.remap_string_ids(remap);
        }
    }
    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        for requirement in &mut self.requirements {
            if let TraitRequirementSyntaxKind::Method(signature) = &mut requirement.kind {
                signature.remap_path_ids(remap);
            }
        }
    }

    pub fn validate_required_source_prefixes(
        &self,
        provisional_source_file: PathId,
        path_fork: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        for requirement in &self.requirements {
            requirement.validate_required_source_prefixes(provisional_source_file, path_fork)?;
        }
        Ok(())
    }
}

impl TraitRequirementSyntax {
    /// Remap every interned string owned by this requirement.
    // Called when merging per-file frontend outputs into the module-wide compilation.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.name = remap.get(self.name);
        match &mut self.kind {
            TraitRequirementSyntaxKind::Field(annotation) => annotation.remap_string_ids(remap),
            TraitRequirementSyntaxKind::Method(signature) => signature.remap_string_ids(remap),
        }
    }

    pub fn validate_required_source_prefixes(
        &self,
        provisional_source_file: PathId,
        path_fork: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        if let Some(signature) = self.method() {
            signature.validate_required_source_prefixes(provisional_source_file, path_fork)?;
        }
        Ok(())
    }
}
