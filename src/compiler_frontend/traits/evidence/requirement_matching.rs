//! Exact member matching for trait evidence and symbolic forwarding.
//!
//! Compare resolved signatures without changing the type environment. Concrete selection
//! uses the receiver's value-carried surface; symbolic forwarding uses only the supplied
//! limit. Executable guarantees of selected methods are verified separately.

use super::diagnostics::{MethodLabelSite, with_field_label, with_method_label};
use super::environment::{
    SelectedMember, TraitEvidenceDefinition, TraitEvidenceKind, TraitRequirementEvidence,
};
use crate::compiler_frontend::ast::statements::functions::{
    CallbackContract, CallbackMismatchKind, FunctionParameter, FunctionSignature,
};
use crate::compiler_frontend::ast::{ReceiverMethodCatalog, ReceiverMethodEntry};
use crate::compiler_frontend::builtins::maps::MapBuiltinOp;
use crate::compiler_frontend::builtins::{CollectionBuiltinOp, is_byte_encoding_scalar};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_messages::InvalidTraitConformanceReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::invalid_trait_conformance;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::{
    GenericSubstitutionDiagnostic, LabelDraftMessage,
};
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::{MapShape, TypeEnvironment};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::traits::definitions::TraitRequirementKind;
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitMethodRequirement,
    TraitReceiverRequirement,
};
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::ids::TraitEvidenceId;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

/// Result for the connected trait-requirement matching family.
///
/// Requirement lookup and signature validation keep diagnosed failures as drafts
/// through the evidence-validation boundary.
type RequirementValidationResult<T = ()> = Result<T, DiagnosticDraft>;

pub(crate) enum MemberSelection<'a> {
    Matched(TraitEvidenceDefinition),
    Missing(&'a ResolvedTraitRequirement),
    BuiltinMismatch(&'a ResolvedTraitRequirement, InvalidTraitConformanceReason),
}

/// A field is identified by the applied owner and the requirement name. Re-resolve it
/// in the receiving domain: neither declaration offsets nor payload slots cross modules.
pub(crate) fn matches_common_field(
    receiver: TypeId,
    requirement: &ResolvedTraitRequirement,
    types: &TypeEnvironment,
    paths: &PathInternerFork,
) -> bool {
    matches!(requirement.kind, TraitRequirementKind::Field(expected)
        if types.field_for(receiver, requirement.name, paths).is_some_and(|field| field.type_id == expected))
}

/// Select only from the completed value-carried surface. A provider-private method captured
/// for a different body is callable by path but is not a capability of this value. Check a
/// matching source method's receiver limits before advancing to a later requirement.
pub(crate) fn select_members<'a>(
    receiver: TypeId,
    definition: &'a ResolvedTraitDefinition,
    traits: &TraitEnvironment,
    (receivers, source): (&ReceiverMethodCatalog, Option<PathId>),
    (types, paths, strings): (&TypeEnvironment, &PathInternerFork, &StringTable),
    span: Option<SourceSpan>,
    mut check_receiver_limits: impl FnMut(PathId) -> RequirementValidationResult<bool>,
) -> RequirementValidationResult<MemberSelection<'a>> {
    let key = types.receiver_key_for_type_id(receiver);
    let diagnostics = SignatureDiagnostics {
        traits,
        receivers,
        target_name: types
            .nominal_path(receiver)
            .and_then(|path| paths.component(*path))
            .unwrap_or(definition.name),
        trait_name: definition.name,
        span,
    };
    let mut requirements = Vec::with_capacity(definition.requirements.len());
    for requirement in &definition.requirements {
        let member = match &requirement.kind {
            TraitRequirementKind::Field(expected_type) => {
                let Some(field) = types.field_for(receiver, requirement.name, paths) else {
                    let reason = InvalidTraitConformanceReason::MethodInsteadOfField {
                        requirement_name: requirement.name,
                        receiver_type: receiver,
                    };
                    // Only probe the other kind after the required kind has no candidate.
                    // In particular, a method retained for dispatch by path is not visible here.
                    let method = key.as_ref().and_then(|key| {
                        receivers.value_carried_from(key, requirement.name, source)
                    });
                    if let Some(method) = method {
                        let diagnostic = diagnostics.requirement_mismatch(requirement, reason);
                        return Err(with_method_label(
                            diagnostic,
                            method,
                            receivers,
                            MethodLabelSite::Declaration,
                        ));
                    }
                    if key.is_none()
                        && public_builtin_method(receiver, requirement.name, types, strings)
                            .is_some()
                    {
                        // Public builtin operations have no authored declaration site.
                        return Err(diagnostics.requirement_mismatch(requirement, reason));
                    }
                    return Ok(MemberSelection::Missing(requirement));
                };
                if field.type_id != *expected_type {
                    let reason = InvalidTraitConformanceReason::FieldTypeMismatch {
                        requirement_name: requirement.name,
                        receiver_type: receiver,
                        expected_type: *expected_type,
                        found_type: field.type_id,
                    };
                    let diagnostic = diagnostics.requirement_mismatch(requirement, reason);
                    return Err(with_field_label(diagnostic, field, types));
                }
                SelectedMember::CommonField
            }
            TraitRequirementKind::Method(_) => {
                if let Some(key) = &key {
                    let Some(entry) = receivers.value_carried_from(key, requirement.name, source)
                    else {
                        if let Some(field) = types.field_for(receiver, requirement.name, paths) {
                            let reason = InvalidTraitConformanceReason::FieldInsteadOfMethod {
                                requirement_name: requirement.name,
                                receiver_type: receiver,
                            };
                            let diagnostic = diagnostics.requirement_mismatch(requirement, reason);
                            return Err(with_field_label(diagnostic, field, types));
                        }
                        return Ok(MemberSelection::Missing(requirement));
                    };
                    if !entry.evaluation.has_runtime_body() {
                        return Err(diagnostics.missing_method(requirement, entry));
                    }
                    let Some(comparison) =
                        compare_source_signature(types, receiver, requirement, &entry.signature)
                    else {
                        return Err(diagnostics.missing_method(requirement, entry));
                    };
                    if let Some(reason) = comparison.mismatch {
                        let diagnostic = diagnostics.mismatch(requirement, entry, reason);
                        let actual_types = comparison.actual_types;
                        if actual_types.parameters.is_empty() {
                            return Err(diagnostic);
                        }
                        // Capture the same applied receiver as the failing signature, even for
                        // access and arity mismatches that have no type-valued reason facts.
                        let substitutions = actual_types
                            .parameters
                            .iter()
                            .map(|&parameter| {
                                let Some(TypeDefinition::GenericParameter(declared)) =
                                    types.get(parameter)
                                else {
                                    unreachable!(
                                        "receiver substitution is aligned with nominal parameters"
                                    )
                                };
                                GenericSubstitutionDiagnostic {
                                    parameter_name: declared.name,
                                    concrete_type_id: parameter,
                                }
                            })
                            .collect();
                        return Err(diagnostic
                            .with_primary_label(
                                LabelDraftMessage::GenericInstantiationSubstitutions {
                                    substitutions,
                                },
                            )
                            .with_display_substitutions(
                                std::iter::once((definition.this_type, receiver))
                                    .chain(actual_types.bindings()),
                            ));
                    }
                    match check_receiver_limits(entry.function_path) {
                        Ok(true) => SelectedMember::Source(entry.function_path),
                        Ok(false) => return Ok(MemberSelection::Missing(requirement)),
                        Err(cause) => {
                            let diagnostic = traits.with_receiver_limit_requirement_label(
                                cause,
                                requirement,
                                definition.name,
                            );
                            return Err(with_method_label(
                                diagnostic,
                                entry,
                                receivers,
                                MethodLabelSite::Receiver,
                            ));
                        }
                    }
                } else {
                    match builtin_member(receiver, requirement, types, strings) {
                        None => return Ok(MemberSelection::Missing(requirement)),
                        Some(Err(reason)) => {
                            return Ok(MemberSelection::BuiltinMismatch(requirement, reason));
                        }
                        Some(Ok(member)) => member,
                    }
                }
            }
        };
        requirements.push(TraitRequirementEvidence {
            requirement_id: requirement.id,
            member,
        });
    }
    Ok(MemberSelection::Matched(TraitEvidenceDefinition {
        id: TraitEvidenceId(0),
        kind: TraitEvidenceKind::Selected,
        target_type_id: receiver,
        trait_id: definition.id,

        requirements,
    }))
}

/// An ordinary supplied limit can forward a demand without knowing the eventual concrete type.
/// Each declared method is checked in the same symbolic `This` context; extra members are inert.
pub(crate) fn implies(
    supplied: &ResolvedTraitDefinition,
    demanded: &ResolvedTraitDefinition,
    types: &TypeEnvironment,
) -> bool {
    first_unmet(supplied, demanded, types).is_none()
}

pub(crate) fn first_unmet<'a>(
    supplied: &ResolvedTraitDefinition,
    demanded: &'a ResolvedTraitDefinition,
    types: &TypeEnvironment,
) -> Option<&'a ResolvedTraitRequirement> {
    let signature_types = SignatureTypes {
        types,
        expected: TypeSubstitution::one(&demanded.this_type, &supplied.this_type),
        actual: TypeSubstitution::default(),
    };
    demanded.requirements.iter().find(|needed| {
        let Some(given) = supplied
            .requirements
            .iter()
            .find(|given| given.name == needed.name)
        else {
            return true;
        };

        !match (&given.kind, &needed.kind) {
            (TraitRequirementKind::Field(actual), TraitRequirementKind::Field(expected)) => {
                actual == expected
            }
            (TraitRequirementKind::Method(actual), TraitRequirementKind::Method(expected)) => {
                expected
                    .constraints
                    .iter()
                    .all(|constraint| actual.constraints.contains(constraint))
                    && signature_mismatch(
                        needed.name,
                        MethodSignature::from(expected),
                        MethodSignature::from(actual),
                        &signature_types,
                    )
                    .is_none()
            }
            _ => false,
        }
    })
}

enum BuiltinMethod {
    Collection(CollectionBuiltinOp, TypeId),
    Map(MapBuiltinOp, MapShape),
}

fn public_builtin_method(
    receiver: TypeId,
    name: StringId,
    types: &TypeEnvironment,
    strings: &StringTable,
) -> Option<BuiltinMethod> {
    let name = strings.resolve(name);
    if let Some(shape) = types.collection_shape(receiver) {
        let op = CollectionBuiltinOp::from_source_name(name, shape.fixed_capacity)?;
        return op
            .accepts_element_type(shape.element_type)
            .then_some(BuiltinMethod::Collection(op, shape.element_type));
    }
    let shape = types.map_shape(receiver)?;
    let op = MapBuiltinOp::from_source_name(name)?;
    Some(BuiltinMethod::Map(op, shape))
}

impl TraitMethodRequirement {
    /// Matching and concrete replay must select the same scalar. Only the scalar slot
    /// is needed here; the ordinary method comparison checks the full return contract.
    pub(crate) fn byte_encoding_scalar(&self, op: CollectionBuiltinOp) -> Option<TypeId> {
        match op.byte_value_slot() {
            Some(slot) => Some(self.parameters.get(slot)?.type_id),
            None => self.return_contract.ordinary()?.success().first().copied(),
        }
    }
}

/// Reuse the public operation, not a synthetic receiver signature. The same exact
/// rule guards rebasing of the selected operation onto the generated receiver.
pub(crate) fn builtin_member(
    receiver: TypeId,
    requirement: &ResolvedTraitRequirement,
    types: &TypeEnvironment,
    strings: &StringTable,
) -> Option<Result<SelectedMember, InvalidTraitConformanceReason>> {
    let required = requirement.method()?;
    let index = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let (member, mutable, rule) =
        match public_builtin_method(receiver, requirement.name, types, strings)? {
            BuiltinMethod::Collection(op, element) => {
                let element_or_scalar = if op.is_byte_encoding() {
                    let scalar = required.byte_encoding_scalar(op)?;
                    if !is_byte_encoding_scalar(scalar, types) {
                        return None;
                    }
                    scalar
                } else {
                    element
                };
                (
                    SelectedMember::Collection(op),
                    op.requires_mutable_receiver(),
                    op.rule(element_or_scalar, index),
                )
            }
            BuiltinMethod::Map(op, shape) => (
                SelectedMember::Map(op),
                op.requires_mutable_receiver(),
                op.rule(
                    shape.key_type,
                    shape.value_type,
                    types.builtins().bool,
                    index,
                ),
            ),
        };
    let error = if rule.fallible {
        Some(
            types
                .type_id_for_canonical_identity(&CanonicalTypeIdentity::Builtin(
                    CanonicalBuiltinType::Error,
                ))
                .expect("public builtin operations require the registered Error type"),
        )
    } else {
        None
    };
    let returns = FunctionReturnContract::from_slots(rule.success, error);
    let (TraitReceiverRequirement::Mutable { this_type }
    | TraitReceiverRequirement::Immutable { this_type }) = required.receiver;
    let slots = (0..rule.arguments.len()).map(|index| {
        (
            rule.arguments
                .get(index)
                .expect("index within public operation arity"),
            false,
            None,
        )
    });
    let mismatch = compare_method(
        requirement.name,
        MethodSignature::from(required),
        mutable,
        slots,
        &returns,
        &SignatureTypes {
            types,
            expected: TypeSubstitution::one(&this_type, &receiver),
            actual: TypeSubstitution::default(),
        },
    );
    Some(mismatch.map_or(Ok(member), Err))
}

struct SignatureDiagnostics<'a> {
    traits: &'a TraitEnvironment,
    receivers: &'a ReceiverMethodCatalog,
    target_name: StringId,
    trait_name: StringId,
    span: Option<SourceSpan>,
}

impl SignatureDiagnostics<'_> {
    fn requirement_mismatch(
        &self,
        requirement: &ResolvedTraitRequirement,
        reason: InvalidTraitConformanceReason,
    ) -> DiagnosticDraft {
        let diagnostic =
            invalid_trait_conformance(self.target_name, Some(self.trait_name), reason, self.span);
        self.traits.with_requirement_label(diagnostic, requirement)
    }

    fn mismatch(
        &self,
        requirement: &ResolvedTraitRequirement,
        method: &ReceiverMethodEntry,
        reason: InvalidTraitConformanceReason,
    ) -> DiagnosticDraft {
        let diagnostic = self.requirement_mismatch(requirement, reason);
        with_method_label(
            diagnostic,
            method,
            self.receivers,
            MethodLabelSite::Receiver,
        )
    }

    fn missing_method(
        &self,
        requirement: &ResolvedTraitRequirement,
        method: &ReceiverMethodEntry,
    ) -> DiagnosticDraft {
        self.mismatch(
            requirement,
            method,
            InvalidTraitConformanceReason::MissingMethod {
                requirement_name: requirement.name,
            },
        )
    }
}

struct MethodSignature<'a> {
    receiver_mutable: bool,
    parameters: &'a [FunctionParameter],
    return_contract: &'a FunctionReturnContract,
}

impl<'a> From<&'a TraitMethodRequirement> for MethodSignature<'a> {
    fn from(method: &'a TraitMethodRequirement) -> Self {
        Self {
            receiver_mutable: matches!(method.receiver, TraitReceiverRequirement::Mutable { .. }),
            parameters: &method.parameters,
            return_contract: &method.return_contract,
        }
    }
}

pub(crate) struct SourceMethodComparison<'a> {
    pub(crate) mismatch: Option<InvalidTraitConformanceReason>,
    actual_types: TypeSubstitution<'a>,
}

impl SourceMethodComparison<'_> {
    pub(crate) fn display_substitutions(
        &self,
    ) -> impl ExactSizeIterator<Item = (TypeId, TypeId)> + '_ {
        self.actual_types.bindings()
    }

    pub(crate) fn matches_concrete_type(
        &self,
        types: &TypeEnvironment,
        expected: TypeId,
        actual: TypeId,
    ) -> bool {
        SignatureTypes {
            types,
            expected: TypeSubstitution::default(),
            actual: self.actual_types,
        }
        .equal(expected, actual)
    }
}

/// Compare an already identified method with an ordinary or compiler-owned requirement.
/// This does not select candidates, record evidence or request a generic body.
pub(crate) fn compare_source_signature<'a>(
    types: &'a TypeEnvironment,
    receiver: TypeId,
    requirement: &ResolvedTraitRequirement,
    signature: &FunctionSignature,
) -> Option<SourceMethodComparison<'a>> {
    let required = requirement.method()?;
    let (TraitReceiverRequirement::Mutable { this_type }
    | TraitReceiverRequirement::Immutable { this_type }) = required.receiver;
    let (declared_receiver, parameters) = signature.parameters.split_first()?;
    let actual_types = receiver_substitution(types, declared_receiver.type_id, receiver)?;
    let actual = MethodSignature {
        receiver_mutable: declared_receiver.value_mode.is_mutable(),
        parameters,
        return_contract: &signature.return_contract,
    };
    let mismatch = signature_mismatch(
        requirement.name,
        MethodSignature::from(required),
        actual,
        &SignatureTypes {
            types,
            expected: TypeSubstitution::one(&this_type, &receiver),
            actual: actual_types,
        },
    );
    Some(SourceMethodComparison {
        mismatch,
        actual_types,
    })
}

/// Only the declaration's own receiver parameters are substituted. The checked application's
/// arguments may themselves contain parameters from an enclosing template; they are not inferred.
fn receiver_substitution(
    types: &TypeEnvironment,
    declared_receiver: TypeId,
    checked_receiver: TypeId,
) -> Option<TypeSubstitution<'_>> {
    if declared_receiver == checked_receiver {
        return Some(TypeSubstitution::default());
    }
    let (
        Some(TypeDefinition::GenericInstance(declared)),
        Some(TypeDefinition::GenericInstance(checked)),
    ) = (types.get(declared_receiver), types.get(checked_receiver))
    else {
        return None;
    };
    // Receiver declaration checking already aligns these parameters in nominal slot order.
    if declared.base != checked.base
        || declared.arguments.len() != checked.arguments.len()
        || !declared.arguments.iter().all(|argument| {
            matches!(
                types.get(*argument),
                Some(TypeDefinition::GenericParameter(_))
            )
        })
    {
        return None;
    }

    Some(TypeSubstitution {
        parameters: &declared.arguments,
        arguments: &checked.arguments,
    })
}

fn signature_mismatch(
    requirement_name: StringId,
    expected: MethodSignature<'_>,
    actual: MethodSignature<'_>,
    types: &SignatureTypes<'_>,
) -> Option<InvalidTraitConformanceReason> {
    compare_method(
        requirement_name,
        expected,
        actual.receiver_mutable,
        actual
            .parameters
            .iter()
            .map(|p| (p.type_id, p.value_mode.is_mutable(), p.callback.as_deref())),
        actual.return_contract,
        types,
    )
}

/// Compare a public operation or source method without constructing a callable for a builtin.
fn compare_method<'a>(
    requirement_name: StringId,
    expected: MethodSignature<'_>,
    mutable: bool,
    parameters: impl ExactSizeIterator<Item = (TypeId, bool, Option<&'a CallbackContract>)>,
    returns: &FunctionReturnContract,
    types: &SignatureTypes<'_>,
) -> Option<InvalidTraitConformanceReason> {
    use InvalidTraitConformanceReason::*;

    if expected.receiver_mutable != mutable {
        return Some(ReceiverMutabilityMismatch { requirement_name });
    }
    if expected.parameters.len() != parameters.len() {
        return Some(ParameterCountMismatch {
            requirement_name,
            expected: expected.parameters.len(),
            found: parameters.len(),
        });
    }

    // Argument names and defaults belong to the requirement's call routing, not to selection.
    for (index, (expected, (actual, mutable, callback))) in
        expected.parameters.iter().zip(parameters).enumerate()
    {
        let parameter_index = index + 1;
        // Imported signatures retain access, not the local binding's storage classification.
        if expected.value_mode.is_mutable() != mutable {
            return Some(ParameterModeMismatch {
                requirement_name,
                parameter_index,
            });
        }
        if !types.equal(expected.type_id, actual) {
            return Some(ParameterTypeMismatch {
                requirement_name,
                parameter_index,
                expected_type: types.requirement_display(expected.type_id),
                found_type: actual,
            });
        }

        // The requirement promises the callback to the method, reversing the outer comparison.
        // `mismatch_with` checks access and recursively reverses guarantees for callback inputs.
        // Retained callbacks are rejected before a signature is resolved.
        if let (Some(promised), Some(needed)) = (&expected.callback, callback)
            && let Some(mismatch) = promised.mismatch_with(needed)
        {
            return Some(match mismatch.kind {
                CallbackMismatchKind::Access => CallbackAccessMismatch {
                    requirement_name,
                    parameter_index,
                },
                CallbackMismatchKind::Guarantee(_) => CallbackGuaranteeMismatch {
                    requirement_name,
                    parameter_index,
                },
            });
        }
    }

    return_mismatch(requirement_name, expected.return_contract, returns, types)
}

fn return_mismatch(
    requirement_name: StringId,
    expected: &FunctionReturnContract,
    actual: &FunctionReturnContract,
    types: &SignatureTypes<'_>,
) -> Option<InvalidTraitConformanceReason> {
    use InvalidTraitConformanceReason::*;

    let (expected, actual) = match (expected.ordinary(), actual.ordinary()) {
        (Some(expected), Some(actual)) => (expected, actual),
        (None, None) => return None,
        _ => return Some(ReturnContractMismatch { requirement_name }),
    };
    let expected_count = expected.success().len() + usize::from(expected.is_fallible());
    let actual_count = actual.success().len() + usize::from(actual.is_fallible());
    if expected_count != actual_count {
        return Some(ReturnCountMismatch {
            requirement_name,
            expected: expected_count,
            found: actual_count,
        });
    }

    let type_mismatch = |return_index, expected, actual| {
        (!types.equal(expected, actual)).then(|| ReturnTypeMismatch {
            requirement_name,
            return_index,
            expected_type: types.requirement_display(expected),
            found_type: actual,
        })
    };

    for (index, (&expected, &actual)) in expected.success().iter().zip(actual.success()).enumerate()
    {
        if let Some(mismatch) = type_mismatch(index + 1, expected, actual) {
            return Some(mismatch);
        }
    }

    match (expected.error(), actual.error()) {
        (Some(expected_error), Some(actual_error)) => {
            type_mismatch(expected_count, expected_error, actual_error)
        }
        (None, None) => None,
        // Equal total counts with different channels means one side has an extra success slot.
        _ => Some(ReturnChannelMismatch {
            requirement_name,
            return_index: expected.success().len().min(actual.success().len()) + 1,
        }),
    }
}

/// A borrowed simultaneous substitution. Once a parameter is replaced its argument is already
/// in the checked context, so we do not apply the substitution inside that argument.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct TypeSubstitution<'a> {
    parameters: &'a [TypeId],
    arguments: &'a [TypeId],
}

impl<'a> TypeSubstitution<'a> {
    fn one(parameter: &'a TypeId, argument: &'a TypeId) -> Self {
        if parameter == argument {
            return Self::default();
        }
        Self {
            parameters: std::slice::from_ref(parameter),
            arguments: std::slice::from_ref(argument),
        }
    }

    fn bindings(&self) -> impl ExactSizeIterator<Item = (TypeId, TypeId)> + '_ {
        self.parameters
            .iter()
            .copied()
            .zip(self.arguments.iter().copied())
    }

    fn resolve(self, type_id: TypeId) -> (TypeId, Self) {
        if let Some(index) = self
            .parameters
            .iter()
            .position(|parameter| *parameter == type_id)
        {
            (self.arguments[index], Self::default())
        } else {
            (type_id, self)
        }
    }
}

struct SignatureTypes<'a> {
    types: &'a TypeEnvironment,
    expected: TypeSubstitution<'a>,
    actual: TypeSubstitution<'a>,
}

impl SignatureTypes<'_> {
    /// For an applied method, capture `This` and the method parameters simultaneously.
    /// Substituting into an already applied `This` would specialise it a second time.
    fn requirement_display(&self, id: TypeId) -> TypeId {
        if self.actual.parameters.is_empty() {
            self.expected.resolve(id).0
        } else {
            id
        }
    }

    /// Compare canonical structure without interning specialisations solely to check a demand.
    fn equal(&self, expected: TypeId, actual: TypeId) -> bool {
        // A requirement has no free types other than its own unique `This`.
        // Identical authored subtrees cannot contain the implementation's parameters.
        // Skip shared closed DAGs before descending into their arguments.
        if expected == actual
            && (!self.expected.parameters.is_empty() || self.actual.parameters.is_empty())
        {
            return true;
        }
        let (expected, expected_substitution) = self.expected.resolve(expected);
        let (actual, actual_substitution) = self.actual.resolve(actual);
        if expected == actual && expected_substitution == actual_substitution {
            return true;
        }
        let nested = SignatureTypes {
            types: self.types,
            expected: expected_substitution,
            actual: actual_substitution,
        };
        match (self.types.get(expected), self.types.get(actual)) {
            (
                Some(TypeDefinition::Constructed(expected)),
                Some(TypeDefinition::Constructed(actual)),
            ) => {
                expected.constructor == actual.constructor
                    && nested.equal_slots(&expected.arguments, &actual.arguments)
            }
            (
                Some(TypeDefinition::GenericInstance(expected)),
                Some(TypeDefinition::GenericInstance(actual)),
            ) => {
                expected.base == actual.base
                    && nested.equal_slots(&expected.arguments, &actual.arguments)
            }
            (Some(TypeDefinition::Function(expected)), Some(TypeDefinition::Function(actual))) => {
                expected.parameters.len() == actual.parameters.len()
                    && expected
                        .parameters
                        .iter()
                        .zip(&actual.parameters)
                        .all(|(expected, actual)| nested.equal(expected.type_id, actual.type_id))
                    && nested.equal_returns(&expected.return_contract, &actual.return_contract)
            }
            _ => expected == actual,
        }
    }

    fn equal_slots(&self, expected: &[TypeId], actual: &[TypeId]) -> bool {
        expected.len() == actual.len()
            && expected
                .iter()
                .zip(actual)
                .all(|(&expected, &actual)| self.equal(expected, actual))
    }

    fn equal_returns(
        &self,
        expected: &FunctionReturnContract,
        actual: &FunctionReturnContract,
    ) -> bool {
        match (expected.ordinary(), actual.ordinary()) {
            (Some(expected), Some(actual)) => {
                self.equal_slots(expected.success(), actual.success())
                    && match (expected.error(), actual.error()) {
                        (Some(expected), Some(actual)) => self.equal(expected, actual),
                        (None, None) => true,
                        _ => false,
                    }
            }
            (None, None) => true,
            _ => false,
        }
    }
}
