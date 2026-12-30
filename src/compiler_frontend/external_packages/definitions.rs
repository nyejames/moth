//! Definitions for external functions, types, constants, and packages.
//!
//! WHAT: describes the metadata for individual external symbols and the packages that group them.
//! WHY: the registry stores these definitions so the frontend and backends can query signatures
//! and lowering metadata without re-parsing binding files.
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};

use super::abi::{ExternalAbiType, ExternalParameter, ExternalReturnAlias, ExternalSignatureType};
use super::ids::{ExternalConstantId, ExternalFunctionId, ExternalPackageId, ExternalTypeId};
use super::symbol_path::ExternalSymbolPath;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use rustc_hash::FxHashMap;

/// Closed numeric evidence registered for one opaque external callable.
///
/// WHAT: whether the provider contract certifies fast use, traps and recoverable failure, or
///       leaves them unknown.
/// WHY: a foreign signature cannot prove the absence of fast arithmetic or traps. Constraint
///      verification therefore treats an unregistered callable as unknown evidence and accepts
///      only explicit per-callable evidence admitted with its official implementation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ExternalNumericContract {
    /// No registered evidence. Callers treat fast use and traps as unknown, not as certified
    /// absence.
    #[default]
    Unknown,
    /// Closed facts. Copying them does not authorise another registration.
    Trusted(TrustedExternalNumericContract),
}

/// The three numeric facts a trusted external callable contract may certify.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrustedExternalNumericContract {
    /// Whether the callable selects fast numeric semantics. Its successful external float
    /// results trap on non-finite values at the caller's validation boundary.
    pub uses_fast_semantics: bool,
    /// Whether the callable can execute a Moth semantic trap.
    pub may_trap: bool,
    /// Whether the callable can return a recoverable error. Registration requires a fallible
    /// return contract.
    pub may_fail: bool,
}

/// Builds independent hazard combinations for registry and lowering tests.
#[cfg(test)]
pub(crate) fn trusted_numeric_contract(
    uses_fast_semantics: bool,
    may_trap: bool,
    may_fail: bool,
) -> ExternalNumericContract {
    ExternalNumericContract::Trusted(TrustedExternalNumericContract {
        uses_fast_semantics,
        may_trap,
        may_fail,
    })
}

/// Whether calling one external can suspend the current task.
///
/// WHAT: the wait evidence registered for one callable, apart from its numeric contract.
/// WHY: the two facts are independent. A trusted numeric contract says nothing about waiting,
///      and a compiler-owned collection helper never waits although its numeric behaviour stays
///      unclassified. Only an official Core registration or trusted scalar adapter can state
///      anything but `Unknown`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ExternalSuspension {
    /// No registered evidence. Callers treat a wait as possible.
    #[default]
    Unknown,
    /// Every call returns without suspending.
    Never,
    /// A call can suspend.
    Possible,
}

/// Backend-specific lowering metadata for an external function.
#[derive(Debug, Clone, Default)]
pub struct ExternalFunctionLowerings {
    pub js: Option<ExternalJsLowering>,
}

/// JavaScript backend lowering strategy for an external function.
#[derive(Debug, Clone)]
pub enum ExternalJsLowering {
    /// Emit a call to a bare JS runtime helper identifier, not a callee expression.
    RuntimeFunction(String),
    /// Emit an inline JS expression by substituting lowered arguments into a template.
    InlineExpression(String),
    /// Provider-created ES module export that generated HTML glue must import and call.
    ExternalModuleExport { export_name: String },
}

/// The plain named-import and runtime-helper profiles use unescaped ASCII identifiers.
pub(crate) fn is_plain_js_identifier(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || matches!(first, '_' | '$'))
        && characters.all(is_js_name_character)
}

pub(super) fn is_js_name_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '$')
}

/// Compiler-owned Rust evaluation selected by trusted registration; it is not a source
/// annotation, callback, name lookup, or lowering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalConstEvalOp {
    Text(TextConstEvalOp),
}

/// Trusted compiler-owned operations for Core Text functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextConstEvalOp {
    Length,
    IsEmpty,
    Contains,
    StartsWith,
    EndsWith,
}

impl TextConstEvalOp {
    /// Parameter leaves in call order. Every Core Text parameter is a `Text` leaf, so a
    /// signature with any other parameter type cannot register.
    pub fn parameter_types(self) -> &'static [ConstEvalLeafType] {
        match self {
            TextConstEvalOp::Length | TextConstEvalOp::IsEmpty => &[ConstEvalLeafType::Text],
            TextConstEvalOp::Contains | TextConstEvalOp::StartsWith | TextConstEvalOp::EndsWith => {
                &[ConstEvalLeafType::Text, ConstEvalLeafType::Text]
            }
        }
    }

    /// Success slots in result order. This table is the single source for the slot count and
    /// each slot's type, so registration and the materialiser cannot disagree about them.
    pub fn success_slot_types(self) -> &'static [ConstEvalSlotType] {
        match self {
            TextConstEvalOp::Length => &[ConstEvalSlotType {
                leaf: ConstEvalLeafType::I32,
                optional: false,
            }],
            TextConstEvalOp::IsEmpty
            | TextConstEvalOp::Contains
            | TextConstEvalOp::StartsWith
            | TextConstEvalOp::EndsWith => &[ConstEvalSlotType {
                leaf: ConstEvalLeafType::Bool,
                optional: false,
            }],
        }
    }
}

/// Builtin leaf types a trusted constant evaluation reads or produces. Builtin ids are fixed,
/// so a registered signature maps to its `TypeId` without a type environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstEvalLeafType {
    Text,
    I32,
    Bool,
}

impl ConstEvalLeafType {
    pub(crate) fn type_id(self) -> TypeId {
        match self {
            ConstEvalLeafType::Text => builtin_type_ids::STRING,
            ConstEvalLeafType::I32 => builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ConstEvalLeafType::Bool => builtin_type_ids::BOOL,
        }
    }
}

/// One success slot of a trusted constant evaluation: a builtin leaf, optionally wrapped in a
/// single optional layer. Nested optionals have no representation here, so they cannot register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConstEvalSlotType {
    pub leaf: ConstEvalLeafType,
    pub optional: bool,
}

impl ExternalConstEvalOp {
    /// Reports whether the parameter and success-slot types exactly match this operation's
    /// table. A signature the materialiser cannot build from builtin leaves never registers.
    pub fn matches_signature(
        self,
        parameters: &[ExternalParameter],
        success_slots: &[ExternalReturnSlot],
    ) -> bool {
        let ExternalConstEvalOp::Text(operation) = self;
        let parameter_types = operation.parameter_types();
        let slot_types = operation.success_slot_types();

        parameters.len() == parameter_types.len()
            && parameters
                .iter()
                .zip(parameter_types)
                .all(|(parameter, leaf)| {
                    const_eval_leaf_type(&parameter.language_type) == Some(*leaf)
                })
            && success_slots.len() == slot_types.len()
            && success_slots
                .iter()
                .zip(slot_types)
                .all(|(slot, expected)| const_eval_slot_type(&slot.value_type) == Some(*expected))
    }
}

/// Maps a signature to a builtin leaf. Every other signature, including `Char`, handles and
/// nested optionals, yields `None`, so it cannot register.
fn const_eval_leaf_type(signature: &ExternalSignatureType) -> Option<ConstEvalLeafType> {
    match signature {
        ExternalSignatureType::Abi(ExternalAbiType::Utf8Str) => Some(ConstEvalLeafType::Text),
        ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::I32)) => {
            Some(ConstEvalLeafType::I32)
        }
        ExternalSignatureType::Abi(ExternalAbiType::Bool) => Some(ConstEvalLeafType::Bool),
        _ => None,
    }
}

/// Maps a success signature to a slot. One optional layer may wrap a builtin leaf; a second
/// layer reaches `const_eval_leaf_type` as `Optional` and is rejected there.
fn const_eval_slot_type(signature: &ExternalSignatureType) -> Option<ConstEvalSlotType> {
    match signature {
        ExternalSignatureType::Optional(inner) => Some(ConstEvalSlotType {
            leaf: const_eval_leaf_type(inner)?,
            optional: true,
        }),
        leaf => Some(ConstEvalSlotType {
            leaf: const_eval_leaf_type(leaf)?,
            optional: false,
        }),
    }
}

/// The return contract of one binding-backed external function.
///
/// WHAT: separates the ordinary success/error signature from an explicit whole-contract
///       `-> !` binding.
/// WHY: a Never binding has no success aliases and no error slot, so representing it as an
///      empty ordinary signature would make it indistinguishable from a void success and
///      would let call construction manufacture a value. The enum makes that mixing
///      impossible by construction.
#[derive(Debug, Clone)]
pub enum ExternalFunctionReturnContract {
    /// Ordinary success-channel slots and the optional final error slot, matching source
    /// callable contracts.
    Returns {
        /// Success-channel return slots exposed to Moth callers, in order.
        success: Vec<ExternalReturnSlot>,
        /// Optional final error slot. This maps to `T!` on source functions.
        error: Option<ExternalSignatureType>,
    },
    /// An explicit `-> !` binding contract. It has no success slot, no error slot and no
    /// return alias.
    Never,
}

/// Borrowed ordinary channels of an external return contract.
///
/// WHAT: the success slots and optional error slot of the `Returns` variant.
/// WHY: HIR and backend readers that only own an ordinary path can prove the variant once
///      instead of matching every field access site.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ExternalReturnsView<'a> {
    pub(crate) success: &'a [ExternalReturnSlot],
    pub(crate) error: Option<&'a ExternalSignatureType>,
}

/// Mutable ordinary channels used by unit tests that exercise post-admission validation guards.
#[cfg(test)]
pub(crate) struct ExternalReturnsMut<'a> {
    pub(crate) success: &'a mut Vec<ExternalReturnSlot>,
    pub(crate) error: &'a mut Option<ExternalSignatureType>,
}

impl ExternalFunctionReturnContract {
    /// Returns the ordinary channels, or `None` for a `-> !` contract.
    pub(crate) fn ordinary(&self) -> Option<ExternalReturnsView<'_>> {
        match self {
            Self::Returns { success, error } => Some(ExternalReturnsView {
                success,
                error: error.as_ref(),
            }),
            Self::Never => None,
        }
    }

    /// Mutable ordinary channels for tests that corrupt a registered signature after admission.
    #[cfg(test)]
    pub(crate) fn ordinary_mut(&mut self) -> Option<ExternalReturnsMut<'_>> {
        match self {
            Self::Returns { success, error } => Some(ExternalReturnsMut { success, error }),
            Self::Never => None,
        }
    }

    pub fn is_never(&self) -> bool {
        matches!(self, Self::Never)
    }

    pub(crate) fn is_fallible(&self) -> bool {
        matches!(self, Self::Returns { error: Some(_), .. })
    }
}

/// Builder-friendly ordinary return-contract constructor.
pub fn external_returns(
    success: Vec<ExternalReturnSlot>,
    error: Option<ExternalSignatureType>,
) -> ExternalFunctionReturnContract {
    ExternalFunctionReturnContract::Returns { success, error }
}

/// Builder-friendly explicit whole-contract `-> !` constructor.
pub fn external_never() -> ExternalFunctionReturnContract {
    ExternalFunctionReturnContract::Never
}

/// Full definition of a single external function.
#[derive(Debug)]
pub struct ExternalFunctionDef {
    /// Leaf symbol name within its package.
    ///
    /// WHAT: the final path component, used for diagnostics and lowering.
    /// WHY: the full path is owned by the registry's package path-to-ID maps; the definition
    /// only needs its leaf identity.
    pub name: String,
    pub parameters: Vec<ExternalParameter>,
    /// The callable return contract supplied by builder metadata.
    ///
    /// WHAT: ordinary success/error channels or an explicit whole-contract `-> !`.
    /// WHY: fallible external calls must be handled with postfix `!` or `catch` without
    /// manufacturing public raw `Result` values, while a Never binding exposes no result at
    /// all.
    pub return_contract: ExternalFunctionReturnContract,
    /// Optional compiler-owned constant-evaluation operation.
    pub const_eval: Option<ExternalConstEvalOp>,
    /// Closed numeric evidence admitted for this implementation, or `Unknown`.
    pub numeric_contract: ExternalNumericContract,
    /// Whether a call can wait; `Unknown` without compiler-admitted evidence.
    pub suspension: ExternalSuspension,
    /// Backend-specific lowering metadata.
    pub lowerings: ExternalFunctionLowerings,
}

impl Clone for ExternalFunctionDef {
    fn clone(&self) -> Self {
        increment_frontend_counter(FrontendCounter::ExternalFunctionDefinitionCloneCount);
        Self {
            name: self.name.clone(),
            parameters: self.parameters.clone(),
            return_contract: self.return_contract.clone(),
            const_eval: self.const_eval,
            numeric_contract: self.numeric_contract,
            suspension: self.suspension,
            lowerings: self.lowerings.clone(),
        }
    }
}

impl ExternalFunctionDef {
    pub(crate) fn is_fallible(&self) -> bool {
        self.return_contract.is_fallible()
    }

    /// Ordered registry facts. These certify which argument roots a result may retain,
    /// not its projected paths or whether two native results share fresh storage.
    pub(crate) fn hir_return_sources(&self) -> &[ExternalReturnSlot] {
        self.return_contract
            .ordinary()
            .map_or(&[], |returns| returns.success)
    }
}

/// One success-channel return slot for an external function.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExternalReturnSlot {
    pub value_type: ExternalSignatureType,
    pub alias: ExternalReturnAlias,
}

impl ExternalReturnSlot {
    pub fn fresh(value_type: impl Into<ExternalSignatureType>) -> Self {
        Self {
            value_type: value_type.into(),
            alias: ExternalReturnAlias::Fresh,
        }
    }

    pub fn alias_args(
        value_type: impl Into<ExternalSignatureType>,
        parameter_indices: Vec<usize>,
    ) -> Self {
        Self {
            value_type: value_type.into(),
            alias: ExternalReturnAlias::AliasArgs(parameter_indices),
        }
    }
}

/// Builder-friendly signature constructor for one-slot success metadata.
pub fn external_success_returns(
    success_type: impl Into<ExternalSignatureType>,
    success_alias: ExternalReturnAlias,
) -> Vec<ExternalReturnSlot> {
    let success_type = success_type.into();
    if success_type.represents_moth_value() {
        vec![ExternalReturnSlot {
            value_type: success_type,
            alias: success_alias,
        }]
    } else {
        Vec::new()
    }
}

/// Definition of a single opaque external type exposed by a virtual package.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExternalTypeDef {
    /// Leaf symbol name within its package.
    pub name: String,
    /// Stable package ID rather than a static string so dynamic and built-in packages
    /// share the same identity model.
    pub package_id: ExternalPackageId,
    pub abi_type: ExternalAbiType,
}

/// Compile-time value for an external package constant.
///
/// WHAT: separates materialised constants from raw host registration inputs.
/// WHY: publication and literal bindings already own valid exact values, while raw host
/// inputs need source-use range and finiteness diagnostics before becoming scalar values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExternalConstantValue {
    /// Already validated scalar payload used by literal bindings and published constants.
    Fixed(FixedScalarValue),
    /// Host boundary input retained until projection can report a diagnostic at its source use.
    ///
    /// Unlike `Fixed`, this is not a materialised value: its exact scalar identity and raw
    /// payload may describe an out-of-range `U32` or a non-finite `F64`.
    Registered {
        scalar: FixedScalar,
        raw: ExternalConstantRawValue,
    },
    StringSlice(&'static str),
    Bool(bool),
}

/// Unvalidated host payload families accepted at the external constant registration boundary.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExternalConstantRawValue {
    Unsigned(u64),
    BinaryFloat(f64),
}

impl ExternalConstantValue {
    /// Returns true for scalar values that are valid in const contexts.
    pub fn is_scalar(self) -> bool {
        matches!(
            self,
            Self::Fixed(_) | Self::Registered { .. } | Self::Bool(_)
        )
    }

    /// Returns true when this payload is the representation `data_type` requires.
    ///
    /// Fixed payloads must carry exactly the declared scalar, so a `U32` slot cannot hold an
    /// `I32` value even when the number would fit.
    pub(crate) fn matches_signature_type(self, data_type: &ExternalSignatureType) -> bool {
        match (data_type, self) {
            (ExternalSignatureType::Abi(ExternalAbiType::Bool), Self::Bool(_))
            | (ExternalSignatureType::Abi(ExternalAbiType::Utf8Str), Self::StringSlice(_)) => true,

            (ExternalSignatureType::Abi(ExternalAbiType::Fixed(scalar)), Self::Fixed(value)) => {
                value.scalar() == *scalar
            }
            (
                ExternalSignatureType::Abi(ExternalAbiType::Fixed(signature_scalar)),
                Self::Registered { scalar, raw },
            ) => {
                scalar == *signature_scalar
                    && matches!(
                        (scalar, raw),
                        (FixedScalar::U32, ExternalConstantRawValue::Unsigned(_))
                            | (FixedScalar::F64, ExternalConstantRawValue::BinaryFloat(_))
                    )
            }

            _ => false,
        }
    }
}

/// Definition of a single external constant exposed by a virtual package.
#[derive(Debug, Clone)]
pub struct ExternalConstantDef {
    /// Leaf symbol name within its package.
    pub name: String,
    /// Semantic signature type visible to Moth callers.
    pub data_type: ExternalSignatureType,
    pub value: ExternalConstantValue,
}

/// File providers publish a normal selection surface only through an admitted file clause.
/// Their internal package identity is not an authored virtual dependency prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PackageAccess {
    Virtual,
    FileProvider,
    Implicit,
}

/// A single virtual package provided by a project builder.
#[derive(Debug)]
pub struct ExternalPackage {
    pub id: ExternalPackageId,
    pub path: String,
    pub metadata: crate::builder_surface::PackageMetadata,
    pub(crate) access: PackageAccess,
    /// Path-to-ID surface map for registered functions.
    ///
    /// WHAT: maps the full symbol path inside this package to its stable function ID.
    /// WHY: this is the canonical package surface; full definitions live in the registry's
    /// `functions_by_id` map so the package does not store duplicate clones.
    pub function_ids: FxHashMap<ExternalSymbolPath, ExternalFunctionId>,
    /// Path-to-ID surface map for registered types.
    pub type_ids: FxHashMap<ExternalSymbolPath, ExternalTypeId>,
    /// Path-to-ID surface map for registered constants.
    pub constant_ids: FxHashMap<ExternalSymbolPath, ExternalConstantId>,
}

impl Clone for ExternalPackage {
    fn clone(&self) -> Self {
        increment_frontend_counter(FrontendCounter::ExternalPackageDefinitionCloneCount);
        Self {
            id: self.id,
            path: self.path.clone(),
            metadata: self.metadata,
            access: self.access,
            function_ids: self.function_ids.clone(),
            type_ids: self.type_ids.clone(),
            constant_ids: self.constant_ids.clone(),
        }
    }
}

impl ExternalPackage {
    pub(crate) fn new(
        id: ExternalPackageId,
        path: impl Into<String>,
        metadata: crate::builder_surface::PackageMetadata,
        access: PackageAccess,
    ) -> Self {
        Self {
            id,
            path: path.into(),
            metadata,
            access,
            function_ids: FxHashMap::default(),
            type_ids: FxHashMap::default(),
            constant_ids: FxHashMap::default(),
        }
    }

    pub(crate) fn source_bindable(&self) -> bool {
        self.access != PackageAccess::Implicit
    }

    /// Iterates over function symbol paths and their IDs.
    ///
    /// WHAT: exposes the package function surface for namespace-record construction.
    /// WHY: callers should not depend on the internal HashMap representation.
    pub fn function_symbol_ids(
        &self,
    ) -> impl Iterator<Item = (&ExternalSymbolPath, &ExternalFunctionId)> {
        self.function_ids.iter()
    }

    /// Iterates over type symbol paths and their IDs.
    pub fn type_symbol_ids(&self) -> impl Iterator<Item = (&ExternalSymbolPath, &ExternalTypeId)> {
        self.type_ids.iter()
    }

    /// Iterates over constant symbol paths and their IDs.
    pub fn constant_symbol_ids(
        &self,
    ) -> impl Iterator<Item = (&ExternalSymbolPath, &ExternalConstantId)> {
        self.constant_ids.iter()
    }
}

/// Builder-friendly spec for registering an external function.
///
/// WHAT: carries the metadata needed to register a function without forcing
/// the caller to construct the full `ExternalFunctionDef` and pick a stable ID.
/// WHY: builder packages should not need to hardcode `ExternalFunctionId` enum variants.
#[derive(Debug, Clone)]
pub struct ExternalFunctionSpec {
    /// Leaf symbol name within its package.
    pub name: String,
    pub parameters: Vec<ExternalParameter>,
    pub return_contract: ExternalFunctionReturnContract,
    /// Optional compiler-owned constant-evaluation operation.
    pub const_eval: Option<ExternalConstEvalOp>,
    /// Registered closed numeric evidence; defaults to `Unknown`.
    pub numeric_contract: ExternalNumericContract,
    /// Whether a call can wait; `Unknown` without compiler-admitted evidence.
    pub suspension: ExternalSuspension,
    pub lowerings: ExternalFunctionLowerings,
}

impl From<ExternalFunctionSpec> for ExternalFunctionDef {
    fn from(spec: ExternalFunctionSpec) -> Self {
        ExternalFunctionDef {
            name: spec.name,
            parameters: spec.parameters,
            return_contract: spec.return_contract,
            const_eval: spec.const_eval,
            numeric_contract: spec.numeric_contract,
            suspension: spec.suspension,
            lowerings: spec.lowerings,
        }
    }
}

/// Builder-friendly spec for registering an external type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExternalTypeSpec {
    /// Leaf symbol name within its package.
    pub name: String,
    pub abi_type: ExternalAbiType,
}
