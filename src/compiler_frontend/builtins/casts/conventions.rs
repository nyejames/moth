//! Exact source-authored conversion contracts for casts, bounds and nominal applications.
//!
//! The compiler-owned cast traits supply the shapes. The receiver catalogue supplies canonical,
//! value-carried methods; comparison neither registers evidence nor materialises a body.

use super::targets::{BuiltinCastFallibility, BuiltinCastTarget};
use super::traits::{
    BUILTIN_CAST_TRAIT_ROWS, CoreCastTraitMetadata, builtin_cast_trait_metadata,
    core_cast_trait_for_target_and_fallibility,
};
use crate::compiler_frontend::ast::ReceiverMethodEntry;
use crate::compiler_frontend::ast::generic_bounds::{BoundLookup, SelectionMode};
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_messages::InvalidTraitConformanceReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::{
    ConversionMismatch, NearConversion, conversion_conflict, unavailable_conversion,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::{
    GenericSubstitutionDiagnostic, LabelDraftMessage,
};
use crate::compiler_frontend::datatypes::ReceiverKey;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::{FrozenIdentityHandle, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::definitions::ResolvedTraitRequirement;
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::evidence::requirement_matching::{
    SourceMethodComparison, compare_source_signature,
};
use crate::compiler_frontend::traits::ids::TraitId;
use rustc_hash::FxHashMap;

use BuiltinCastFallibility::{Fallible, Infallible};

pub(crate) struct Conversions<'a> {
    pub(crate) types: &'a TypeEnvironment,
    pub(crate) traits: &'a TraitEnvironment,
    pub(crate) lookup: BoundLookup<'a>,
    pub(crate) strings: &'a StringTable,
}

pub(crate) struct SelectedConversion {
    pub(crate) method_path: PathId,
    pub(crate) trait_id: TraitId,
    pub(crate) fallibility: BuiltinCastFallibility,
}

impl<'a> Conversions<'a> {
    pub(crate) fn is_named_receiver(&self, receiver: TypeId) -> bool {
        self.named_receiver_path(receiver).is_some()
    }

    pub(crate) fn has_potential_conflicts(&self) -> bool {
        !self.pair_index().is_empty()
    }

    pub(crate) fn visit_pair_methods(&self, receiver: TypeId, mut visit: impl FnMut(PathId)) {
        let Some(path) = self.named_receiver_path(receiver) else {
            return;
        };
        if let Some(targets) = self.pair_index().get(&path) {
            for &target in targets {
                if let Some(methods) = self.pair_methods(path, target) {
                    for method in methods {
                        visit(method.entry.function_path);
                    }
                }
            }
        }
    }

    /// Check local pairs in their declared receiver context. An exact match here does not
    /// depend on any later type arguments. The later authored method is the primary site.
    pub(crate) fn validate_declarations(&self) -> Result<(), DiagnosticDraft> {
        let mut first = None;
        for (&path, targets) in self.pair_index() {
            for &target in targets {
                let Some(methods @ [infallible, fallible]) = self.pair_methods(path, target) else {
                    continue;
                };
                let (Some(infallible_site), Some(fallible_site)) = (
                    infallible.entry.declaration_span,
                    fallible.entry.declaration_span,
                ) else {
                    continue;
                };
                let site = later_declaration(infallible_site, fallible_site);
                if first.as_ref().is_some_and(|(earlier, _, _, _)| {
                    declaration_order(*earlier) <= declaration_order(site)
                }) {
                    continue;
                }
                let Some(receiver) = infallible.entry.signature.parameters.first() else {
                    continue;
                };
                let receiver = receiver.type_id;
                if self.is_named_receiver(receiver)
                    && self.matches_pair(receiver, methods, SelectionMode::NominalProbe)
                {
                    first = Some((site, receiver, target, methods));
                }
            }
        }
        if let Some((site, receiver, target, methods)) = first {
            return Err(self.conflict(receiver, target, false, Some(site), methods));
        }
        Ok(())
    }

    /// Check the application actually established, not the set of arguments that might make
    /// a pair match. This is also sound for an open application inside a generic template.
    pub(crate) fn validate_application(
        &self,
        receiver: TypeId,
        site: Option<SourceSpan>,
    ) -> Result<(), DiagnosticDraft> {
        if !matches!(
            self.types.get(receiver),
            Some(TypeDefinition::GenericInstance(_))
        ) {
            return Ok(());
        }
        let Some(path) = self.named_receiver_path(receiver) else {
            return Ok(());
        };
        if let Some(targets) = self.pair_index().get(&path) {
            for &target in targets {
                if let Some(methods) = self.pair_methods(path, target)
                    && self.matches_pair(receiver, methods, SelectionMode::Probe)
                {
                    return Err(self.conflict(receiver, target, true, site, methods));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn select(
        &self,
        receiver: TypeId,
        target: BuiltinCastTarget,
        requested: Option<BuiltinCastFallibility>,
        site: Option<SourceSpan>,
    ) -> Result<Option<SelectedConversion>, DiagnosticDraft> {
        let Some(path) = self.named_receiver_path(receiver) else {
            return Ok(None);
        };
        let Some(metadata) = core_cast_trait_for_target_and_fallibility(target, Infallible) else {
            return Ok(None);
        };
        let mut infallible = self
            .lookup_method(path, builtin_cast_trait_metadata(metadata))
            .and_then(|method| method.check(self.types, receiver));
        let mut fallible = self
            .method_for_target(path, target, Fallible)
            .and_then(|method| method.check(self.types, receiver));
        // Only competing exact shapes need speculative eligibility. The selected
        // method's own limits are checked at the real call or bound demand.
        if let (Some(left), Some(right)) = (&infallible, &fallible)
            && left.exact()
            && right.exact()
        {
            let eligible = [left.method, right.method]
                .map(|method| self.eligible(receiver, method, SelectionMode::Probe));
            match eligible {
                [true, true] => {
                    let applied = matches!(
                        self.types.get(receiver),
                        Some(TypeDefinition::GenericInstance(_))
                    );
                    let methods = [left.method, right.method];
                    let site = if !applied
                        && let [Some(a), Some(b)] =
                            methods.map(|method| method.entry.declaration_span)
                    {
                        Some(later_declaration(a, b))
                    } else {
                        site
                    };
                    return Err(self.conflict(receiver, target, applied, site, methods));
                }
                [false, true] => infallible = None,
                [true, false] => fallible = None,
                [false, false] => {} // Report the requested method's unsatisfied limit below.
            }
        }
        let first = infallible.map(|method| (method, Infallible));
        let second = fallible.map(|method| (method, Fallible));
        let (first, second) = if requested == Some(Fallible) {
            (second, first)
        } else {
            (first, second)
        };
        let first = first.as_ref();
        let second = second.as_ref();
        if let Some((candidate, fallibility)) = first
            .filter(|(candidate, _)| candidate.exact())
            .or_else(|| second.filter(|(candidate, _)| requested.is_none() && candidate.exact()))
        {
            return Ok(Some(SelectedConversion {
                method_path: candidate.method.entry.function_path,
                trait_id: candidate.method.trait_id,
                fallibility: *fallibility,
            }));
        }
        // Correcting a near miss while leaving an exact opposite would cause a conflict.
        let near = second
            .filter(|(candidate, _)| candidate.exact())
            .or(first)
            .or_else(|| second.filter(|_| requested.is_none()));
        Err(self.unavailable(receiver, target, requested, site, near))
    }

    /// Identify the contract on an emitted runtime receiver, using its concrete signature
    /// rather than reselecting the method or registering evidence in the emitted domain.
    pub(crate) fn infallible_target(
        &self,
        receiver: TypeId,
        name: StringId,
        signature: &FunctionSignature,
    ) -> Option<BuiltinCastTarget> {
        let parameter = signature.parameters.first()?;
        let parameter_name = self.lookup.paths.component(parameter.id)?;
        if parameter.type_id != receiver
            || self.strings.resolve(parameter_name) != "this"
            || !self.is_named_receiver(receiver)
        {
            return None;
        }
        let name = self.strings.resolve(name);
        let metadata = BUILTIN_CAST_TRAIT_ROWS.iter().find(|metadata| {
            metadata.fallibility == Infallible && metadata.requirement_name == name
        })?;
        let (_, requirement) = self.contract(metadata)?;
        let comparison = compare_source_signature(self.types, receiver, requirement, signature)?;
        comparison.mismatch.is_none().then_some(metadata.target)
    }

    fn named_receiver_path(&self, receiver: TypeId) -> Option<PathId> {
        let definition = self.types.custom_type_for(receiver)?;
        let base = self.types.type_id_for_nominal_id(definition.id)?;
        if self.types.is_anonymous_custom_type(receiver)
            || matches!(
                self.types.canonical_identity_for_type_id(base),
                Some(CanonicalTypeIdentity::Builtin(_))
            )
        {
            return None;
        }
        Some(definition.path)
    }

    fn pair_index(&self) -> &FxHashMap<PathId, Vec<BuiltinCastTarget>> {
        self.lookup.receivers.conversion_pairs.get_or_init(|| {
            let method_names = &self.lookup.receivers.by_method_name;
            let mut pairs = FxHashMap::<PathId, Vec<BuiltinCastTarget>>::default();
            if method_names.is_empty() {
                return pairs;
            }
            for metadata in BUILTIN_CAST_TRAIT_ROWS
                .iter()
                .filter(|row| row.fallibility == Infallible)
            {
                let Some(name) = self.strings.existing(metadata.requirement_name) else {
                    continue;
                };
                let Some(entries) = method_names.get(&name) else {
                    continue;
                };
                let Some(opposite) =
                    core_cast_trait_for_target_and_fallibility(metadata.target, Fallible)
                else {
                    continue;
                };
                let Some(opposite_name) = self
                    .strings
                    .existing(builtin_cast_trait_metadata(opposite).requirement_name)
                else {
                    continue;
                };
                for entry in entries {
                    if let ReceiverKey::Custom(path) = entry.receiver
                        && entry.value_carried
                        && self
                            .lookup
                            .receivers
                            .value_carried(&entry.receiver, opposite_name)
                            .is_some()
                    {
                        let targets = pairs.entry(path).or_default();
                        if targets.last() != Some(&metadata.target) {
                            targets.push(metadata.target);
                        }
                    }
                }
            }
            pairs
        })
    }

    fn contract(
        &self,
        metadata: &CoreCastTraitMetadata,
    ) -> Option<(TraitId, &'a ResolvedTraitRequirement)> {
        let trait_id = self
            .traits
            .core_trait_id_for_static_name(metadata.trait_name)?;
        let requirement = self.traits.get(trait_id)?.requirements.first()?;
        Some((trait_id, requirement))
    }

    fn lookup_method(
        &self,
        path: PathId,
        metadata: &CoreCastTraitMetadata,
    ) -> Option<ConversionMethod<'a>> {
        let (trait_id, requirement) = self.contract(metadata)?;
        let entry = self.lookup.receivers.value_carried_from(
            &ReceiverKey::Custom(path),
            requirement.name,
            self.lookup.source_file,
        )?;
        Some(ConversionMethod {
            trait_id,
            requirement,
            entry,
        })
    }

    fn method_for_target(
        &self,
        path: PathId,
        target: BuiltinCastTarget,
        fallibility: BuiltinCastFallibility,
    ) -> Option<ConversionMethod<'a>> {
        let kind = core_cast_trait_for_target_and_fallibility(target, fallibility)?;
        self.lookup_method(path, builtin_cast_trait_metadata(kind))
    }

    fn pair_methods(
        &self,
        path: PathId,
        target: BuiltinCastTarget,
    ) -> Option<[ConversionMethod<'a>; 2]> {
        Some([
            self.method_for_target(path, target, Infallible)?,
            self.method_for_target(path, target, Fallible)?,
        ])
    }

    fn eligible(
        &self,
        receiver: TypeId,
        method: ConversionMethod<'_>,
        mode: SelectionMode,
    ) -> bool {
        let lookup = if mode == SelectionMode::NominalProbe {
            self.lookup.with_source(Some(method.entry.source_file))
        } else {
            self.lookup
        };
        lookup
            .probing(mode)
            .check_receiver_limits(
                method.entry.function_path,
                receiver,
                self.types,
                self.traits,
                self.strings,
                None,
            )
            .is_ok_and(|eligible| eligible)
    }

    fn matches_pair(
        &self,
        receiver: TypeId,
        methods: [ConversionMethod<'a>; 2],
        mode: SelectionMode,
    ) -> bool {
        methods.into_iter().all(|method| {
            method
                .check(self.types, receiver)
                .is_some_and(|checked| checked.exact() && self.eligible(receiver, method, mode))
        })
    }

    fn conflict(
        &self,
        receiver: TypeId,
        target: BuiltinCastTarget,
        applied: bool,
        site: Option<SourceSpan>,
        methods: [ConversionMethod<'a>; 2],
    ) -> DiagnosticDraft {
        let [(infallible, infallible_owner), (fallible, fallible_owner)] =
            methods.map(|method| self.method_site(method.entry));
        let mut diagnostic =
            conversion_conflict(receiver, target, applied, site, infallible, fallible);
        if applied && let Some(TypeDefinition::GenericInstance(instance)) = self.types.get(receiver)
        {
            let parameters = self
                .types
                .custom_type_definition(instance.base)
                .and_then(|definition| definition.generic_parameters)
                .and_then(|list| self.types.generic_parameters(list))
                .expect("an applied conversion receiver has a registered nominal parameter list");
            let substitutions = parameters
                .parameters
                .iter()
                .zip(&instance.arguments)
                .map(|(parameter, &argument)| GenericSubstitutionDiagnostic {
                    parameter_name: parameter.name,
                    concrete_type_id: argument,
                })
                .collect();
            diagnostic = diagnostic.with_primary_label(
                LabelDraftMessage::GenericInstantiationSubstitutions { substitutions },
            );
        }
        for (label, owner) in [infallible_owner, fallible_owner].into_iter().enumerate() {
            if let Some(owner) = owner {
                diagnostic = diagnostic.with_label_frozen_identity_handle(label, owner);
            }
        }
        diagnostic
    }

    fn unavailable(
        &self,
        receiver: TypeId,
        target: BuiltinCastTarget,
        requested: Option<BuiltinCastFallibility>,
        site: Option<SourceSpan>,
        near: Option<&(CheckedMethod<'a>, BuiltinCastFallibility)>,
    ) -> DiagnosticDraft {
        let Some((near, fallibility)) = near else {
            return unavailable_conversion(receiver, target, requested, None, site);
        };
        let entry = near.method.entry;
        let (method_site, owner) = self.method_site(entry);
        // Const methods do not compete for selection. Resolve their type arguments only if
        // the diagnostic needs to show the applied signature.
        let const_comparison;
        let comparison = if let Some(comparison) = &near.comparison {
            comparison
        } else {
            const_comparison = compare_source_signature(
                self.types,
                receiver,
                near.method.requirement,
                &entry.signature,
            )
            .expect("the receiver catalogue aligns the declared and applied receiver");
            &const_comparison
        };
        // Use the contract's This as a placeholder. Simultaneous binding keeps
        // a caller's already-applied Box of [Item] from becoming Box of [[Item]].
        let contract = self
            .traits
            .get(near.method.trait_id)
            .expect("resolved cast contract");
        let mut diagnostic = unavailable_conversion(
            contract.this_type,
            target,
            requested,
            Some(NearConversion {
                fallibility: *fallibility,
                mismatch: near.mismatch(self.types),
                signature: &entry.signature,
                evaluation: entry.evaluation,
                site: method_site,
            }),
            site,
        )
        .with_display_substitutions(
            std::iter::once((contract.this_type, receiver))
                .chain(comparison.display_substitutions()),
        );
        if let Some(owner) = owner {
            diagnostic = diagnostic.with_label_frozen_identity_handle(0, owner);
        }
        diagnostic
    }

    fn method_site(
        &self,
        method: &ReceiverMethodEntry,
    ) -> (Option<SourceSpan>, Option<FrozenIdentityHandle>) {
        if let Some((span, owner)) = self
            .lookup
            .receivers
            .imported_method_site(method.function_path)
        {
            return (Some(span), Some(owner));
        }
        let span = method.declaration_span.or_else(|| {
            if method.imported_origin.is_some() {
                return None;
            }
            method.signature.parameters.first()?.binding_span
        });
        (span, None)
    }
}

fn declaration_order(span: SourceSpan) -> (SourceId, bool, LocalSpan) {
    // These short method names only use overflow spans after the inline offset limit.
    // The tokenizer allocates those overflow entries in source order.
    (
        span.source(),
        span.local().inline_range().is_none(),
        span.local(),
    )
}

fn later_declaration(first: SourceSpan, second: SourceSpan) -> SourceSpan {
    if declaration_order(first) > declaration_order(second) {
        first
    } else {
        second
    }
}

#[derive(Clone, Copy)]
struct ConversionMethod<'a> {
    trait_id: TraitId,
    requirement: &'a ResolvedTraitRequirement,
    entry: &'a ReceiverMethodEntry,
}

impl<'a> ConversionMethod<'a> {
    fn check(self, types: &'a TypeEnvironment, receiver: TypeId) -> Option<CheckedMethod<'a>> {
        let comparison = if self.entry.evaluation.has_runtime_body() {
            Some(compare_source_signature(
                types,
                receiver,
                self.requirement,
                &self.entry.signature,
            )?)
        } else {
            None
        };
        Some(CheckedMethod {
            method: self,
            comparison,
        })
    }
}

struct CheckedMethod<'a> {
    method: ConversionMethod<'a>,
    /// Absent for const methods, which are not conversion candidates even with an exact shape.
    comparison: Option<SourceMethodComparison<'a>>,
}

impl CheckedMethod<'_> {
    fn exact(&self) -> bool {
        self.comparison
            .as_ref()
            .is_some_and(|comparison| comparison.mismatch.is_none())
    }

    fn mismatch(&self, types: &TypeEnvironment) -> ConversionMismatch {
        use InvalidTraitConformanceReason::{ParameterCountMismatch, ReceiverMutabilityMismatch};

        let Some(comparison) = &self.comparison else {
            return ConversionMismatch::Constant;
        };
        match comparison.mismatch.as_ref() {
            None => ConversionMismatch::Opposite,
            Some(ReceiverMutabilityMismatch { .. }) => ConversionMismatch::Access,
            Some(ParameterCountMismatch { .. }) => ConversionMismatch::Parameters,
            Some(_) => {
                let Some(returns) = self.method.entry.signature.return_contract.ordinary() else {
                    return ConversionMismatch::Returns(None);
                };
                let [found] = returns.success() else {
                    return ConversionMismatch::Returns(None);
                };
                let expected = self
                    .method
                    .requirement
                    .method()
                    .and_then(|method| method.return_contract.ordinary())
                    .and_then(|returns| returns.success().first())
                    .expect("core cast requirements always have one success slot");
                if comparison.matches_concrete_type(types, *expected, *found) {
                    ConversionMismatch::ErrorType(returns.error())
                } else {
                    ConversionMismatch::Returns(Some(*found))
                }
            }
        }
    }
}
