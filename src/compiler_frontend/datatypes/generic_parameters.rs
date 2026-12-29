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
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::source::{SourceId, SourceSpan};

use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap, StringTable};
use crate::compiler_frontend::traits::ids::TraitId;
use moth_lexical::identifier::is_reserved_dec_family_name;
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarClass};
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

/// Closed semantic limits. These names are not lexical keywords, trait identities or ABI widths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum NumericFamily {
    Numeric,
    Integer,
    SignedInteger,
    Float,
    Dec,
    Int16Plus,
    Int32Plus,
    Float32Plus,
}

impl NumericFamily {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Numeric => "NUMERIC",
            Self::Integer => "INTEGER",
            Self::SignedInteger => "SIGNED_INTEGER",
            Self::Float => "FLOAT",
            Self::Dec => "DEC",
            Self::Int16Plus => "INT_16_PLUS",
            Self::Int32Plus => "INT_32_PLUS",
            Self::Float32Plus => "FLOAT_32_PLUS",
        }
    }
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "NUMERIC" => Self::Numeric,
            "INTEGER" => Self::Integer,
            "SIGNED_INTEGER" => Self::SignedInteger,
            "FLOAT" => Self::Float,
            "DEC" => Self::Dec,
            "INT_16_PLUS" => Self::Int16Plus,
            "INT_32_PLUS" => Self::Int32Plus,
            "FLOAT_32_PLUS" => Self::Float32Plus,
            _ => return None,
        })
    }

    /// Whether this closed family admits one canonical numeric scalar.
    ///
    /// `Byte` (octet), `Bool` and `Char` are never members, and `DEC`/`NUMERIC` admit every
    /// canonical `Dec` scale (`Dec` and `Dec0` share scale zero).
    pub(crate) fn contains(self, scalar: NumericScalar) -> bool {
        match scalar {
            NumericScalar::Fixed(scalar) => match self {
                Self::Numeric => scalar.class() != FixedScalarClass::Octet,
                Self::Integer => matches!(
                    scalar.class(),
                    FixedScalarClass::SignedInteger | FixedScalarClass::UnsignedInteger
                ),
                Self::SignedInteger => scalar.class() == FixedScalarClass::SignedInteger,
                Self::Float => scalar.class() == FixedScalarClass::BinaryFloat,
                Self::Dec => false,
                Self::Int16Plus => matches!(
                    scalar,
                    FixedScalar::I16
                        | FixedScalar::U16
                        | FixedScalar::I32
                        | FixedScalar::U32
                        | FixedScalar::I64
                        | FixedScalar::U64
                ),
                Self::Int32Plus => matches!(
                    scalar,
                    FixedScalar::I32 | FixedScalar::U32 | FixedScalar::I64 | FixedScalar::U64
                ),
                Self::Float32Plus => matches!(scalar, FixedScalar::F32 | FixedScalar::F64),
            },
            NumericScalar::Number(_) => matches!(self, Self::Numeric | Self::Dec),
        }
    }

    /// Whether every member of `self` is also a member of `required`, so a parameter
    /// limited to `self` can be forwarded to a slot requiring `required`.
    pub(crate) fn implies(self, required: Self) -> bool {
        self.counterexample(required).is_none()
    }

    /// One member of `self` outside `required`, or `None` when `self` implies `required`.
    ///
    /// Every non-decimal family's complete fixed membership is in `witnesses()`, and for
    /// `DEC`/`NUMERIC` two distinct scales suffice: only `Numeric` and `Dec` admit both
    /// `Dec0` and `Dec1` alongside whatever fixed witnesses apply, so `Dec0` itself fails
    /// every non-`Dec`/`Numeric` requirement. No `Dec` scale enumeration is needed.
    pub(crate) fn counterexample(self, required: Self) -> Option<NumericScalar> {
        self.witnesses().find(|scalar| !required.contains(*scalar))
    }

    /// Compact representatives for family-wide proofs: every included fixed member and,
    /// for families admitting `Dec`, the two canonical boundary scales `Dec0` and `Dec1`.
    pub(crate) fn witnesses(self) -> impl Iterator<Item = NumericScalar> {
        // Scale equality and zero versus positive scale are the only decimal
        // distinctions in the operator table. Zero is also the strictest scale
        // for exact literal reception.
        const ONE: NumberScale = NumberScale::new(1).expect("valid decimal scale");
        FixedScalar::ALL
            .into_iter()
            .map(NumericScalar::Fixed)
            .chain([
                NumericScalar::Number(NumberScale::ZERO),
                NumericScalar::Number(ONE),
            ])
            .filter(move |scalar| self.contains(*scalar))
    }
}

/// One limit per owner-local slot. Only the trait identity changes when a
/// declaration crosses a source, semantic or canonical boundary. A direct
/// input has a display spelling, but never a name in a generic body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) enum GenericLimit<T> {
    #[default]
    Unrestricted,
    Numeric(NumericFamily),
    Trait {
        identity: T,
        direct: bool,
    },
}

impl<T> GenericLimit<T> {
    pub(crate) fn is_direct(&self) -> bool {
        matches!(self, Self::Trait { direct: true, .. })
    }

    /// Evidence consumers see zero or one trait, never a synthetic empty or numeric trait.
    pub(crate) fn traits(&self) -> &[T] {
        match self {
            Self::Trait { identity, .. } => std::slice::from_ref(identity),
            Self::Unrestricted | Self::Numeric(_) => &[],
        }
    }

    pub(crate) fn try_map_trait<U, E>(
        &self,
        resolve: impl FnOnce(&T) -> Result<U, E>,
    ) -> Result<GenericLimit<U>, E> {
        Ok(match self {
            Self::Unrestricted => GenericLimit::Unrestricted,
            Self::Numeric(family) => GenericLimit::Numeric(*family),
            Self::Trait { identity, direct } => GenericLimit::Trait {
                identity: resolve(identity)?,
                direct: *direct,
            },
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeParameterId(pub u32);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GenericParameter {
    pub id: TypeParameterId,
    pub name: StringId,
    pub span: Option<SourceSpan>,
    pub(crate) limit: GenericLimit<StringId>,
    pub(crate) limit_span: Option<SourceSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GenericParameterList {
    pub parameters: Vec<GenericParameter>,
}

impl GenericParameter {
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.name = remap.get(self.name);
        if let GenericLimit::Trait { identity, .. } = &mut self.limit {
            *identity = remap.get(*identity);
        }
    }

    pub fn rebind_source_identity(&mut self, source_id: SourceId) {
        for span in [&mut self.span, &mut self.limit_span].into_iter().flatten() {
            *span = SourceSpan::new(source_id, span.local());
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
}

// -----------------------------------------------------------
//  Scope Validation
// -----------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ParameterKey {
    Named(StringId),
    Direct(SourceSpan),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct GenericParameterScope {
    parameters: FxHashMap<ParameterKey, ScopedGenericParameter>,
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
}

impl ActiveGenericTypeContext {
    /// Only a trait limit grants access to requirements in the template body.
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
            .map(|parameter| parameter.limit.traits())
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
        Self::default()
    }

    pub(crate) fn resolve_direct(&self, span: SourceSpan) -> Option<GenericParameterId> {
        self.parameters
            .get(&ParameterKey::Direct(span))?
            .canonical_id
    }

    pub(crate) fn from_parameter_list(
        parameter_list: &GenericParameterList,
        canonical_by_local: Option<&FxHashMap<TypeParameterId, GenericParameterId>>,
        forbidden_names: &FxHashSet<StringId>,
        string_table: &StringTable,
    ) -> GenericParameterScopeResult<Self> {
        let mut scope = Self::empty();

        for parameter in &parameter_list.parameters {
            if parameter.limit.is_direct() {
                if let Some(site) = parameter.span {
                    scope.parameters.insert(
                        ParameterKey::Direct(site),
                        scoped_parameter(parameter, canonical_by_local),
                    );
                }
                continue;
            }
            if scope.contains_name(parameter.name) {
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

            scope.parameters.insert(
                ParameterKey::Named(parameter.name),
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
            if parameter.limit.is_direct() {
                continue;
            }
            scope.parameters.insert(
                ParameterKey::Named(parameter.name),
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
        self.parameters.get(&ParameterKey::Named(name))
    }

    pub(crate) fn contains_name(&self, name: StringId) -> bool {
        self.resolve(name).is_some()
    }

    /// Visible generic parameter names in this scope.
    pub(crate) fn parameter_names(&self) -> impl Iterator<Item = StringId> + '_ {
        self.parameters.keys().filter_map(|key| match key {
            ParameterKey::Named(name) => Some(*name),
            ParameterKey::Direct(_) => None,
        })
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
