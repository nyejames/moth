//! Generic parameter declarations and scope validation.
//!
//! WHAT: owns parsed generic parameter IDs/lists and validates their declaration-local names.
//! WHY: header parsing and AST validation need the same parameter rules, while semantic
//!      type identity stays in `TypeEnvironment` as canonical `GenericParameterId`s.

use crate::compiler_frontend::builtins::record_types::is_reserved_builtin_symbol;
use crate::compiler_frontend::compiler_messages::InvalidDeclarationReason;
use crate::compiler_frontend::datatypes::display::STRING_TYPE_SPELLING;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{
    GenericParameterId, GenericParameterListId, TypeId,
};
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap, StringTable};
use crate::compiler_frontend::traits::ids::TraitId;
use moth_lexical::identifier::is_reserved_dec_family_name;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use rustc_hash::{FxHashMap, FxHashSet};

/// Semantic diagnostic input for generic-parameter scope validation.
///
/// WHAT: preserves the reason and authored parameter span until the caller selects
/// the final diagnostic site.
/// WHY: AST and declaration parsing have distinct, established span-selection rules.
#[derive(Debug)]
pub(crate) struct GenericParameterScopeFailure {
    pub(crate) reason: InvalidDeclarationReason,
    pub(crate) parameter_span: Option<SourceSpan>,
}

type GenericParameterScopeResult<T> = Result<T, GenericParameterScopeFailure>;

// -----------------------------------------------------------
//  Generic Parameter Declarations
// -----------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeParameterId(pub u32);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GenericParameter {
    pub id: TypeParameterId,
    pub name: StringId,
    pub span: Option<SourceSpan>,
    pub trait_bounds: Vec<GenericTraitBound>,
}

/// Parsed declaration-site trait bound on one generic parameter.
///
/// WHAT: records `type T is TRAIT` before AST resolves `TRAIT` to a stable `TraitId`.
/// WHY: bounds belong to generic parameter metadata from the start; later stages should not
///      recover them from raw tokens or a parallel declaration table.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GenericTraitBound {
    pub trait_name: StringId,
    pub span: Option<SourceSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GenericParameterList {
    pub parameters: Vec<GenericParameter>,
}

impl GenericParameter {
    /// Remap the parameter name and all bound names into a merged string table.
    ///
    // Called by per-file frontend output remapping before module-wide dependency sorting.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.name = remap.get(self.name);
        for trait_bound in &mut self.trait_bounds {
            trait_bound.remap_string_ids(remap);
        }
    }

    pub fn rebind_source_identity(&mut self, source_id: SourceId) {
        if let Some(span) = &mut self.span {
            *span = SourceSpan::new(source_id, span.local());
        }
        for trait_bound in &mut self.trait_bounds {
            trait_bound.rebind_source_identity(source_id);
        }
    }
}

impl GenericParameterList {
    /// Remap every generic parameter in this list.
    ///
    // Called by per-file frontend output remapping before module-wide dependency sorting.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        for parameter in &mut self.parameters {
            parameter.remap_string_ids(remap);
        }
    }

    pub fn rebind_source_identity(&mut self, source_id: SourceId) {
        for parameter in &mut self.parameters {
            parameter.rebind_source_identity(source_id);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.parameters.is_empty()
    }

    pub(crate) fn contains_name(&self, name: StringId) -> bool {
        self.parameters
            .iter()
            .any(|parameter| parameter.name == name)
    }
}

impl GenericTraitBound {
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.trait_name = remap.get(self.trait_name);
    }

    pub fn rebind_source_identity(&mut self, source_id: SourceId) {
        if let Some(span) = &mut self.span {
            *span = SourceSpan::new(source_id, span.local());
        }
    }
}

// -----------------------------------------------------------
//  Scope Validation
// -----------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct GenericParameterScope {
    parameters_by_name: FxHashMap<StringId, ScopedGenericParameter>,
}

/// Generic type state visible while parsing one executable generic body.
///
/// WHAT: pairs the canonical parameter names visible in source annotations with
/// optional concrete substitutions for an emitted generic function instance.
/// WHY: template validation should resolve `T` to its generic parameter `TypeId`,
/// while concrete instance emission must resolve the same annotation to the
/// inferred concrete `TypeId`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActiveGenericTypeContext {
    /// The body's own declaration. Its parameters may share a generic type's identities.
    pub(crate) parameter_list_id: GenericParameterListId,
    pub(crate) parameter_scope: GenericParameterScope,
    pub(crate) substitutions: Option<FxHashMap<GenericParameterId, TypeId>>,
    pub(crate) source_parameter_by_rebased_path: FxHashMap<PathId, GenericParameterId>,
}

impl ActiveGenericTypeContext {
    /// Returns the trait bounds the body's own declaration places on one of its parameters.
    ///
    /// A public receiver method shares its type's parameter identities but declares its own
    /// bounds, so the bounds recorded for the identity belong to the type and may differ.
    pub(crate) fn declared_bounds<'environment>(
        &self,
        parameter_id: GenericParameterId,
        type_environment: &'environment TypeEnvironment,
    ) -> Option<&'environment [TraitId]> {
        type_environment
            .generic_parameters(self.parameter_list_id)?
            .parameters
            .iter()
            .find(|parameter| parameter.id == parameter_id)
            .map(|parameter| parameter.trait_bounds.as_slice())
    }
}

/// A generic parameter visible while resolving one declaration.
///
/// WHAT: pairs the parsed declaration-local ID with the canonical semantic ID
/// allocated by `TypeEnvironment`.
/// WHY: unused-parameter validation stays parse-local, while every semantic
/// `TypeId` must use declaration-unique canonical generic parameter identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScopedGenericParameter {
    pub(crate) local_id: TypeParameterId,
    pub(crate) canonical_id: Option<GenericParameterId>,
    pub(crate) name: StringId,
    pub(crate) span: Option<SourceSpan>,
}

impl GenericParameterScope {
    pub(crate) fn empty() -> Self {
        Self {
            parameters_by_name: FxHashMap::default(),
        }
    }

    pub(crate) fn from_parameter_list(
        parameter_list: &GenericParameterList,
        canonical_by_local: Option<&FxHashMap<TypeParameterId, GenericParameterId>>,
        forbidden_names: &FxHashSet<StringId>,
        string_table: &StringTable,
    ) -> GenericParameterScopeResult<Self> {
        let mut scope = Self::empty();

        for parameter in &parameter_list.parameters {
            if scope.parameters_by_name.contains_key(&parameter.name) {
                return Err(GenericParameterScopeFailure {
                    reason: InvalidDeclarationReason::DuplicateGenericParameter {
                        parameter_name: parameter.name,
                    },
                    parameter_span: parameter.span,
                });
            }

            if forbidden_names.contains(&parameter.name) {
                return Err(GenericParameterScopeFailure {
                    reason: InvalidDeclarationReason::GenericParameterNameCollision {
                        parameter_name: parameter.name,
                    },
                    parameter_span: parameter.span,
                });
            }

            let parameter_name = string_table.resolve(parameter.name);
            if is_reserved_generic_parameter_name(parameter_name) {
                return Err(GenericParameterScopeFailure {
                    reason: InvalidDeclarationReason::ReservedGenericParameterName {
                        parameter_name: parameter.name,
                    },
                    parameter_span: parameter.span,
                });
            }

            scope.parameters_by_name.insert(
                parameter.name,
                scoped_parameter(parameter, canonical_by_local),
            );
        }

        Ok(scope)
    }

    /// Builds a source-name lookup from a canonical `TypeEnvironment` parameter list.
    ///
    /// WHAT: recreates the body-resolution view after signatures have already
    /// been canonicalized and stored in `TypeEnvironment`.
    /// WHY: generic body parsing resolves source names from canonical parameters in
    /// `TypeEnvironment`, so local annotations can resolve names such as `T`.
    pub(crate) fn from_canonical_parameter_list(
        parameter_list: &crate::compiler_frontend::datatypes::environment::GenericParameterList,
    ) -> Self {
        let mut scope = Self::empty();

        for parameter in &parameter_list.parameters {
            scope.parameters_by_name.insert(
                parameter.name,
                ScopedGenericParameter {
                    // The local ID is only a diagnostic placeholder; `canonical_id` carries
                    // type identity for body emission.
                    local_id: TypeParameterId(parameter.id.0),
                    canonical_id: Some(parameter.id),
                    name: parameter.name,
                    span: None,
                },
            );
        }

        scope
    }

    pub(crate) fn resolve(&self, name: StringId) -> Option<&ScopedGenericParameter> {
        self.parameters_by_name.get(&name)
    }

    pub(crate) fn contains_name(&self, name: StringId) -> bool {
        self.parameters_by_name.contains_key(&name)
    }

    /// Visible generic parameter names in this scope.
    pub(crate) fn parameter_names(&self) -> impl Iterator<Item = StringId> + '_ {
        self.parameters_by_name.keys().copied()
    }
}

fn scoped_parameter(
    parameter: &GenericParameter,
    canonical_by_local: Option<&FxHashMap<TypeParameterId, GenericParameterId>>,
) -> ScopedGenericParameter {
    ScopedGenericParameter {
        local_id: parameter.id,
        canonical_id: canonical_by_local.and_then(|mapping| mapping.get(&parameter.id).copied()),
        name: parameter.name,
        span: parameter.span,
    }
}

// -----------------------------------------------------------
//  Naming Invariants
// -----------------------------------------------------------

fn is_reserved_generic_parameter_name(name: &str) -> bool {
    matches!(name, "Bool" | "Char" | STRING_TYPE_SPELLING)
        || is_reserved_builtin_symbol(name)
        // Explicit-width spellings and `Byte` are builtin type names too, so a generic parameter
        // must not shadow them.
        || FixedScalar::from_name(name).is_some()
        // The reserved `Dec` family shares the identifier-shadow reservation: any casing,
        // leading-underscore and digit-suffix spelling would shadow the builtin exact-decimal
        // type, so it is rejected through the same family predicate the shadow policy uses.
        || is_reserved_dec_family_name(name)
}
