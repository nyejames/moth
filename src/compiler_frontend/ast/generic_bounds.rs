//! Demand-driven limits on generic calls and nominal applications.
//!
//! Inference supplies the target. A symbolic parameter must cover the demand with one
//! declared bound; an applied receiver selects only its value-carried members.
use crate::compiler_frontend::ast::ReceiverMethodCatalog;
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::generic_functions::GenericFunctionTemplate;
use crate::compiler_frontend::ast::module_ast::scope_context::DeferredNominalBounds;
use crate::compiler_frontend::ast::receiver_methods::ConversionProbeResolution;
use crate::compiler_frontend::builtins::casts::conventions::Conversions;
use crate::compiler_frontend::builtins::casts::evidence::builtin_cast_proves_core_trait;
use crate::compiler_frontend::builtins::casts::targets::builtin_cast_target_for_type;
use crate::compiler_frontend::compiler_messages::InvalidGenericInstantiationReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    invalid_generic_instantiation, invalid_trait_conformance, numeric_family_mismatch,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::{
    GenericSubstitutionDiagnostic, LabelDraftMessage,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::{GenericParameter, TypeEnvironment};
use crate::compiler_frontend::datatypes::generic_parameters::GenericLimit;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;

use crate::compiler_frontend::datatypes::ids::GenericParameterListId;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::traits::definitions::ResolvedTraitDefinition;
use crate::compiler_frontend::traits::definitions::ResolvedTraitRequirement;
use crate::compiler_frontend::traits::environment::CoreTraitKind;
use crate::compiler_frontend::traits::evidence::environment::{
    SelectedMember, TraitEvidenceDefinition, TraitEvidenceKind, TraitRequirementEvidence,
};
use crate::compiler_frontend::traits::evidence::implies;
use crate::compiler_frontend::traits::evidence::requirement_matching::{
    MemberSelection, select_members,
};
use rustc_hash::FxHashMap;

use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::evidence::TraitEvidenceEnvironment;
use crate::compiler_frontend::traits::ids::{TraitEvidenceId, TraitId};
use rustc_hash::FxHashSet;

type GenericBoundValidationResult<T> = Result<T, DiagnosticDraft>;
/// A nominal application can demand a guarantee without making a call.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NominalDemand {
    pub(crate) target: TypeId,
    pub(crate) trait_id: TraitId,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) catch_scope: Option<PathId>,
    pub(crate) constructor: bool,
}

/// Evidence selected for a concrete trait bound in the requester context.
///
/// Only registered evidence carries an evidence ID. An on-demand builtin proof retains the
/// exact requester-local source and trait pair so request freezing can canonicalize it without
/// mutating the evidence registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoundEvidenceSelection {
    Registered(TraitEvidenceId),
    Matched {
        target_type_id: TypeId,
        trait_id: TraitId,
    },
    BuiltinCastProof {
        source_type_id: TypeId,
        trait_id: TraitId,
    },
}

#[derive(Clone, Copy)]
pub(crate) struct BoundLookup<'a> {
    pub(crate) evidence: &'a TraitEvidenceEnvironment,
    pub(crate) receivers: &'a ReceiverMethodCatalog,
    pub(crate) paths: &'a PathInternerFork,
    templates: Option<&'a FxHashMap<PathId, GenericFunctionTemplate>>,
    probe_templates: Option<&'a FxHashMap<PathId, GenericFunctionTemplate>>,
    parameters: Option<GenericParameterListId>,
    scope: Option<&'a ScopeContext>,
    pub(crate) source_file: Option<PathId>,
    pub(crate) demand_slot: Option<usize>,
    occurrence: Option<SourceSpan>,
    constructor: bool,
    record_nominal_guarantees: bool,
    mode: SelectionMode,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectionMode {
    Demand,
    Probe,
    NominalProbe,
}

/// A limit validates a selected argument. It is never a source of inference
/// evidence, and numeric membership never creates a trait dictionary.
pub(super) fn validate_numeric_limit(
    parameter: &GenericParameter,
    actual: TypeId,
    types: &TypeEnvironment,
    span: Option<SourceSpan>,
) -> GenericBoundValidationResult<()> {
    let GenericLimit::Numeric(required) = parameter.limit else {
        return Ok(());
    };
    let witness = if let Some(family) = types.numeric_parameter_family(actual) {
        if family.implies(required) {
            return Ok(());
        }
        family.counterexample(required)
    } else {
        if NumericScalar::from_type_id(actual, types)
            .is_some_and(|scalar| required.contains(scalar))
        {
            return Ok(());
        }
        None
    };
    Err(numeric_family_mismatch(required, actual, witness, span))
}

pub(crate) fn applied_receiver_arguments<'a>(
    template: &GenericFunctionTemplate,
    receiver: TypeId,
    types: &'a TypeEnvironment,
) -> Option<impl Iterator<Item = (&'a GenericParameter, TypeId)>> {
    let parameters = types.generic_parameters(template.generic_parameter_list_id)?;
    let TypeDefinition::GenericInstance(instance) = types.get(receiver)? else {
        return None;
    };
    (parameters.parameters.len() == instance.arguments.len()).then(|| {
        parameters
            .parameters
            .iter()
            .zip(instance.arguments.iter().copied())
    })
}

impl<'a> BoundLookup<'a> {
    fn template_for(&self, path: PathId) -> Option<&'a GenericFunctionTemplate> {
        self.templates
            .and_then(|templates| templates.get(&path))
            .or_else(|| self.probe_templates?.get(&path))
    }

    pub(crate) fn with_probe_templates(
        mut self,
        templates: &'a FxHashMap<PathId, GenericFunctionTemplate>,
    ) -> Self {
        self.probe_templates = Some(templates);
        self.probing(SelectionMode::Probe)
    }

    /// The receiver alone supplies the method's type arguments. Each argument is a
    /// proper subterm, so recursively selecting its bounds cannot depend on this pair.
    pub(crate) fn check_receiver_limits(
        self,
        path: PathId,
        receiver: TypeId,
        types: &TypeEnvironment,
        traits: &TraitEnvironment,
        strings: &StringTable,
        span: Option<SourceSpan>,
    ) -> GenericBoundValidationResult<bool> {
        let Some(template) = self.template_for(path) else {
            return Ok(true);
        };
        let Some(arguments) = applied_receiver_arguments(template, receiver, types) else {
            return Ok(false);
        };
        for (index, (parameter, argument)) in arguments.enumerate() {
            if let Err(diagnostic) = validate_numeric_limit(parameter, argument, types, span) {
                if self.mode == SelectionMode::Demand {
                    return Err(diagnostic);
                }
                return Ok(false);
            }
            for &bound in parameter.limit.traits() {
                // A method's own receiver is not an unrestricted type application.
                // On an open slot only the nominal declaration's limits can make
                // both signatures applicable for every possible substitution.
                if self.mode == SelectionMode::NominalProbe
                    && types.bare_generic_parameter(argument).is_some()
                {
                    let Some(owner) = types
                        .generic_parameter_list_id_for_type(receiver)
                        .and_then(|id| types.generic_parameters(id))
                    else {
                        return Ok(false);
                    };
                    let required = traits.get(bound).expect("resolved receiver limit");
                    if !owner.parameters[index]
                        .limit
                        .traits()
                        .iter()
                        .any(|id| supplies(*id, required, types, traits))
                    {
                        return Ok(false);
                    }
                    continue;
                }
                if self.mode == SelectionMode::Probe
                    && self
                        .receivers
                        .conversion_probe_matches
                        .contains(&(argument, bound))
                {
                    continue;
                }
                select_bound(
                    argument,
                    bound,
                    types,
                    traits,
                    self,
                    strings,
                    BoundDemand::Function {
                        name: self.paths.component(path),
                        parameter: parameter.name,
                        span,
                    },
                )?;
            }
        }
        Ok(true)
    }

    /// A closed limit can be decided in the declaring scope without retaining its methods.
    /// An open limit is an optional predicate, not a required callable selection.
    fn retain_conversion_probes(
        self,
        owner: GenericParameterListId,
        path: PathId,
        receiver: TypeId,
        types: &TypeEnvironment,
        traits: &TraitEnvironment,
        strings: &StringTable,
    ) {
        let Some(template) = self.templates.and_then(|templates| templates.get(&path)) else {
            return;
        };
        let Some(arguments) = applied_receiver_arguments(template, receiver, types) else {
            return;
        };
        for (parameter, argument) in arguments {
            // The generated domain already knows builtin operations. Only a named
            // receiver or an argument that could become one needs a retained check.
            if parameter.limit.traits().is_empty()
                || !matches!(
                    types.get(argument),
                    Some(
                        TypeDefinition::GenericParameter(_)
                            | TypeDefinition::GenericInstance(_)
                            | TypeDefinition::Custom(_)
                    )
                )
            {
                continue;
            }
            let open = types.contains_generic_parameter(argument);
            for &bound in parameter.limit.traits() {
                let resolution = if open {
                    ConversionProbeResolution::AfterSubstitution
                } else if select_bound(
                    argument,
                    bound,
                    types,
                    traits,
                    self.probing(SelectionMode::Probe),
                    strings,
                    BoundDemand::Function {
                        name: self.paths.component(path),
                        parameter: parameter.name,
                        span: None,
                    },
                )
                .is_ok_and(|selection| selection.is_some())
                {
                    ConversionProbeResolution::DeclaringMatch
                } else {
                    continue;
                };
                self.receivers
                    .template_conversion_probes
                    .borrow_mut()
                    .entry(owner)
                    .or_default()
                    .insert((argument, bound, resolution));
            }
        }
    }

    /// Retain a selection and the proofs needed by its selected methods' own limits.
    ///
    /// A cache hit can originate outside the template. Follow exact installed selections so
    /// every template that relies on the cached proof retains the same transitive dependencies.
    fn retain_template_selection(
        self,
        row: &TraitEvidenceDefinition,
        demanded: &TraitEvidenceEnvironment,
        types: &TypeEnvironment,
    ) {
        let Some(owner) = self
            .parameters
            .filter(|_| self.mode == SelectionMode::Demand)
        else {
            return;
        };
        let mut template_methods = self.receivers.template_methods.borrow_mut();
        let mut template_evidence = self.receivers.template_evidence.borrow_mut();
        let mut root = Some(row);
        let mut pending = Vec::new();
        while let Some(row) = root.take().or_else(|| pending.pop()) {
            if row.kind == TraitEvidenceKind::Builtin {
                continue;
            }
            if !types.contains_generic_parameter(row.target_type_id)
                && !template_evidence
                    .entry(owner)
                    .or_default()
                    .insert((row.target_type_id, row.trait_id))
            {
                continue;
            }

            for method in row
                .requirements
                .iter()
                .filter_map(|selection| selection.member.source_path())
            {
                template_methods.entry(owner).or_default().insert(method);
                let Some(template) = self.templates.and_then(|templates| templates.get(&method))
                else {
                    continue;
                };
                let Some(TypeDefinition::GenericInstance(instance)) = types.get(row.target_type_id)
                else {
                    continue;
                };
                let Some(parameters) = types.generic_parameters(template.generic_parameter_list_id)
                else {
                    continue;
                };
                for (parameter, &argument) in parameters.parameters.iter().zip(&instance.arguments)
                {
                    for &bound in parameter.limit.traits() {
                        let selection = self
                            .evidence
                            .lookup(argument, bound)
                            .and_then(|id| self.evidence.get(id))
                            .or_else(|| {
                                demanded
                                    .lookup(argument, bound)
                                    .and_then(|id| demanded.get(id))
                            });
                        if let Some(selection) = selection {
                            pending.push(selection);
                        }
                    }
                }
            }
        }
    }

    /// An eligibility probe must not retain a selection for a rejected method.
    pub(crate) fn probing(mut self, mode: SelectionMode) -> Self {
        self.mode = mode;
        self
    }

    pub(crate) fn with_source(mut self, source: Option<PathId>) -> Self {
        self.source_file = source.filter(|&source| self.receivers.has_source_scope(source));
        self
    }

    pub(crate) fn at_occurrence(mut self, span: Option<SourceSpan>) -> Self {
        self.occurrence = span;
        self
    }

    pub(crate) fn at_constructor(mut self, slot: Option<usize>) -> Self {
        self.constructor = true;
        self.demand_slot = slot;
        self
    }
    pub(crate) fn signature_only(mut self) -> Self {
        self.record_nominal_guarantees = false;
        self
    }

    pub(crate) fn in_scope(context: &'a ScopeContext, paths: &'a PathInternerFork) -> Self {
        Self {
            evidence: context.trait_evidence_environment(),
            receivers: &context.receiver_methods,
            paths,
            templates: context
                .shared
                .lookups
                .as_ref()
                .map(|lookups| &lookups.generic_function_templates_by_path),
            probe_templates: None,
            parameters: context
                .active_generic_type_context()
                .map(|active| active.parameter_list_id),
            scope: Some(context),
            source_file: context
                .source_file_scope
                .filter(|&source| context.receiver_methods.has_source_scope(source)),
            demand_slot: None,
            occurrence: None,
            constructor: false,
            record_nominal_guarantees: !context.is_const_body(),
            mode: SelectionMode::Demand,
        }
    }

    pub(crate) fn declarations(
        evidence: &'a TraitEvidenceEnvironment,
        receivers: &'a ReceiverMethodCatalog,
        paths: &'a PathInternerFork,
        templates: &'a FxHashMap<PathId, GenericFunctionTemplate>,
        parameters: Option<GenericParameterListId>,
    ) -> Self {
        Self {
            evidence,
            receivers,
            paths,
            templates: Some(templates),
            probe_templates: None,
            parameters,
            scope: None,
            source_file: None,
            demand_slot: None,
            occurrence: None,
            constructor: false,
            record_nominal_guarantees: true,
            mode: SelectionMode::Demand,
        }
    }
}

pub(crate) struct GenericBoundEvidenceContext<'a> {
    pub(crate) type_environment: &'a TypeEnvironment,
    pub(crate) trait_environment: Option<&'a TraitEnvironment>,
    pub(crate) lookup: Option<BoundLookup<'a>>,
    pub(crate) strings: &'a StringTable,
}

pub(crate) fn validate_nominal_generic_bound_evidence(
    type_id: TypeId,
    instance_name: Option<StringId>,
    span: Option<SourceSpan>,
    context: &GenericBoundEvidenceContext<'_>,
) -> GenericBoundValidationResult<()> {
    if let Some(scope) = context.lookup.and_then(|lookup| lookup.scope)
        && let Some(preparation) = &scope.early_const_function_signatures
    {
        // Declaration expressions can run before local or imported nominal limits, receiver
        // contracts or conversion evidence are installed. Keep the exact application and its
        // occurrence for the completed-surface pass instead of inspecting any provisional row.
        preparation
            .borrow_mut()
            .deferred_nominal_bounds
            .push(DeferredNominalBounds {
                type_id,
                instance_name,
                span,
                source_file: scope.source_file_scope,
            });
        return Ok(());
    }
    let mut visited = FxHashSet::default();
    validate_type_recursive(
        type_id,
        instance_name,
        span,
        context,
        ApplicationChecks::BoundsAndConversions,
        &mut visited,
    )
}

/// Recover an installed selection in this environment. Ordinary requirements never
/// retry an applied argument's nominal constructor.
pub(crate) fn evidence_for_type(
    type_id: TypeId,
    trait_id: TraitId,
    type_environment: &TypeEnvironment,
    trait_environment: &TraitEnvironment,
    evidence_environment: &TraitEvidenceEnvironment,
) -> Option<BoundEvidenceSelection> {
    if let Some(evidence_id) = evidence_environment.lookup(type_id, trait_id) {
        return Some(BoundEvidenceSelection::Registered(evidence_id));
    }

    builtin_cast_proves_core_trait(type_id, trait_id, type_environment, trait_environment)
        .then_some(BoundEvidenceSelection::BuiltinCastProof {
            source_type_id: type_id,
            trait_id,
        })
}

fn is_conversion(traits: &TraitEnvironment, id: TraitId) -> bool {
    matches!(
        traits.core_trait_kind(id),
        Some(CoreTraitKind::Castable { .. })
    )
}

/// One declaration has to imply the entire demand. A cast bound is a conversion
/// obligation, never a promise that a callable method exists (or vice versa).
fn supplies(
    supplied: TraitId,
    demanded: &ResolvedTraitDefinition,
    types: &TypeEnvironment,
    traits: &TraitEnvironment,
) -> bool {
    supplied == demanded.id
        || (!is_conversion(traits, supplied)
            && !is_conversion(traits, demanded.id)
            && traits
                .get(supplied)
                .is_some_and(|limit| implies(limit, demanded, types)))
}

/// A materialised caller owns only the members selected for its declared limit.
/// Project by requirement name, not by local slot or current method visibility.
fn forwarded_selection(
    receiver: TypeId,
    demanded: &ResolvedTraitDefinition,
    types: &TypeEnvironment,
    traits: &TraitEnvironment,
    lookup: BoundLookup<'_>,
) -> Option<TraitEvidenceDefinition> {
    let active = lookup.scope?.active_generic_type_context()?;
    let substitutions = active.substitutions.as_ref()?;
    for (parameter, actual) in substitutions {
        if *actual != receiver {
            continue;
        }
        for supplied in active.declared_bounds(*parameter, types)? {
            if !supplies(*supplied, demanded, types, traits) {
                continue;
            }
            let source = traits.get(*supplied)?;
            let row = lookup
                .evidence
                .get(lookup.evidence.lookup(receiver, *supplied)?)?;
            let requirements = demanded
                .requirements
                .iter()
                .map(|required| {
                    let member_id = source
                        .requirements
                        .iter()
                        .find(|member| member.name == required.name)?
                        .id;
                    let selected = row
                        .requirements
                        .iter()
                        .find(|selected| selected.requirement_id == member_id)?;
                    Some(TraitRequirementEvidence {
                        requirement_id: required.id,
                        member: selected.member,
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            return Some(TraitEvidenceDefinition {
                id: TraitEvidenceId(0),
                kind: TraitEvidenceKind::Selected,
                target_type_id: receiver,
                trait_id: demanded.id,

                requirements,
            });
        }
    }
    None
}

/// The site is deliberately not part of a successful match. A failure is
/// rendered for the present caller, never replayed from an earlier demand.
#[derive(Clone, Copy)]
pub(crate) enum BoundDemand {
    Function {
        name: Option<StringId>,
        parameter: StringId,
        span: Option<SourceSpan>,
    },
    Nominal {
        name: Option<StringId>,
        parameter: StringId,
        span: Option<SourceSpan>,
    },
}

impl BoundDemand {
    fn span(self) -> Option<SourceSpan> {
        match self {
            Self::Function { span, .. } | Self::Nominal { span, .. } => span,
        }
    }

    fn missing(
        self,
        concrete_type_id: TypeId,
        traits: &TraitEnvironment,
        definition: &ResolvedTraitDefinition,
        member: Option<&ResolvedTraitRequirement>,
    ) -> DiagnosticDraft {
        let trait_name = definition.name;
        let member_name = member.map(|requirement| requirement.name);
        let (subject, reason) = match self {
            Self::Function {
                name,
                parameter: parameter_name,
                ..
            } => (
                name,
                InvalidGenericInstantiationReason::MissingTraitEvidence {
                    parameter_name,
                    trait_name,
                    concrete_type_id,
                    member_name,
                },
            ),
            Self::Nominal {
                name,
                parameter: parameter_name,
                ..
            } => (
                name,
                InvalidGenericInstantiationReason::MissingNominalTraitEvidence {
                    parameter_name,
                    trait_name,
                    concrete_type_id,
                    member_name,
                },
            ),
        };
        let diagnostic = invalid_generic_instantiation(subject, reason, self.span());
        if let Some(member) = member {
            traits.with_requirement_label(diagnostic, member)
        } else {
            diagnostic
        }
    }
}

pub(crate) fn select_bound(
    target_type_id: TypeId,
    trait_id: TraitId,
    types: &TypeEnvironment,
    traits: &TraitEnvironment,
    lookup: BoundLookup<'_>,
    strings: &StringTable,
    demand: BoundDemand,
) -> GenericBoundValidationResult<Option<BoundEvidenceSelection>> {
    let definition = traits
        .get(trait_id)
        .expect("resolved bound must have a trait definition");
    let span = demand.span();
    if let Some(parameter) = types.bare_generic_parameter(target_type_id) {
        let bounds = lookup
            .parameters
            .and_then(|id| types.generic_parameters(id))
            .and_then(|list| list.parameters.iter().find(|slot| slot.id == parameter))
            .map(|slot| slot.limit.traits())
            .or_else(|| types.trait_bounds_for_generic_parameter(parameter))
            .unwrap_or_default();
        if bounds
            .iter()
            .any(|bound| supplies(*bound, definition, types, traits))
        {
            // Validation proves the implication. Only replay after substitution has a concrete request.
            return Ok(None);
        }
        let supplied = bounds.first().and_then(|id| traits.get(*id));
        let missing = supplied
            .and_then(|limit| {
                crate::compiler_frontend::traits::evidence::requirement_matching::first_unmet(
                    limit, definition, types,
                )
            })
            .or_else(|| definition.requirements.first());
        let mut diagnostic = demand.missing(target_type_id, traits, definition, missing);
        if let Some(actual) = supplied.and_then(|limit| {
            limit
                .requirements
                .iter()
                .find(|member| Some(member.name) == missing.map(|needed| needed.name))
        }) {
            diagnostic = traits.with_requirement_label(diagnostic, actual);
        }
        return Err(diagnostic);
    }
    if let Some(selected) =
        evidence_for_type(target_type_id, trait_id, types, traits, lookup.evidence)
    {
        if let BoundEvidenceSelection::Registered(id) = selected
            && let Some(row) = lookup.evidence.get(id)
        {
            lookup.retain_template_selection(row, &lookup.receivers.demanded.borrow(), types);
        }
        return Ok(Some(selected));
    }

    let matched = BoundEvidenceSelection::Matched {
        target_type_id,
        trait_id,
    };
    let proof_scope = lookup
        .source_file
        .map(|source| (target_type_id, trait_id, source));
    // A receiver's evidence is canonical, but availability of that same proof is not. In
    // particular, checking only the root member would miss a private limit of that method.
    if proof_scope.is_none_or(|key| lookup.receivers.demanded_in_source.borrow().contains(&key)) {
        let demanded = lookup.receivers.demanded.borrow();
        if let Some(row) = demanded
            .lookup(target_type_id, trait_id)
            .and_then(|id| demanded.get(id))
        {
            lookup.retain_template_selection(row, &demanded, types);
            return Ok(Some(matched));
        }
    }
    let row = if let Some(row) =
        forwarded_selection(target_type_id, definition, types, traits, lookup)
    {
        row
    } else if let Some(CoreTraitKind::Castable {
        target,
        fallibility,
    }) = traits.core_trait_kind(trait_id)
    {
        let conversions = Conversions {
            types,
            traits,
            lookup,
            strings,
        };
        let Some(selected) = conversions.select(target_type_id, target, Some(fallibility), span)?
        else {
            // A builtin pair cannot be supplied by a user-defined receiver method.
            let member =
                match builtin_cast_target_for_type(target_type_id, types, strings, lookup.paths) {
                    Some(_) => None,
                    None => definition.requirements.first(),
                };
            return Err(demand.missing(target_type_id, traits, definition, member));
        };

        // Pair selection establishes the shape. Check the chosen method's own
        // limits at this demand, just as select_members does for ordinary methods.
        let required = &definition.requirements[0];
        if !lookup.check_receiver_limits(
            selected.method_path,
            target_type_id,
            types,
            traits,
            strings,
            span,
        )? {
            return Err(demand.missing(target_type_id, traits, definition, Some(required)));
        }
        TraitEvidenceDefinition {
            id: TraitEvidenceId(0),
            kind: TraitEvidenceKind::Selected,
            target_type_id,
            trait_id: selected.trait_id,

            requirements: vec![TraitRequirementEvidence {
                requirement_id: required.id,
                member: SelectedMember::Source(selected.method_path),
            }],
        }
    } else {
        match select_members(
            target_type_id,
            definition,
            traits,
            (lookup.receivers, lookup.source_file),
            (types, lookup.paths, strings),
            span,
            |path| lookup.check_receiver_limits(path, target_type_id, types, traits, strings, span),
        )? {
            MemberSelection::Matched(row) => row,
            MemberSelection::BuiltinMismatch(member, reason) => {
                let (BoundDemand::Function { parameter, .. }
                | BoundDemand::Nominal { parameter, .. }) = demand;
                let draft =
                    invalid_trait_conformance(parameter, Some(definition.name), reason, span)
                        .with_primary_label(LabelDraftMessage::GenericInstantiationSubstitutions {
                            substitutions: vec![GenericSubstitutionDiagnostic {
                                parameter_name: parameter,
                                concrete_type_id: target_type_id,
                            }],
                        });
                return Err(traits.with_requirement_label(draft, member));
            }
            MemberSelection::Missing(member) => {
                return Err(demand.missing(target_type_id, traits, definition, Some(member)));
            }
        }
    };
    if lookup.mode != SelectionMode::Demand {
        return Ok(Some(matched));
    }
    lookup.retain_template_selection(&row, &lookup.receivers.demanded.borrow(), types);
    if !types.contains_generic_parameter(target_type_id) {
        let mut demanded = lookup.receivers.demanded.borrow_mut();
        if demanded.lookup(target_type_id, trait_id).is_none() {
            demanded.insert(row);
        }
        if let Some(key) = proof_scope {
            lookup.receivers.demanded_in_source.borrow_mut().insert(key);
        }
    }
    Ok(Some(matched))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ApplicationChecks {
    BoundsAndConversions,
    Conversions,
}

impl GenericBoundEvidenceContext<'_> {
    fn conversions(&self) -> Option<Conversions<'_>> {
        let lookup = self.lookup?;
        Some(Conversions {
            types: self.type_environment,
            traits: self.trait_environment?,
            lookup,
            strings: self.strings,
        })
    }

    /// An imported value can supply a bounded nominal as an inferred argument
    /// without ever spelling its application in this module. Select those members
    /// before detaching the requester, but don't activate an unused guarantee.
    pub(super) fn retain_argument_selections(
        &self,
        arguments: &[TypeId],
        span: Option<SourceSpan>,
    ) -> GenericBoundValidationResult<()> {
        let context = GenericBoundEvidenceContext {
            lookup: self.lookup.map(BoundLookup::signature_only),
            ..*self
        };
        let mut visited = FxHashSet::default();
        for &argument in arguments {
            if matches!(
                self.type_environment.get(argument),
                Some(
                    TypeDefinition::GenericInstance(_)
                        | TypeDefinition::Constructed(_)
                        | TypeDefinition::Function(_)
                )
            ) {
                validate_type_recursive(
                    argument,
                    None,
                    span,
                    &context,
                    ApplicationChecks::BoundsAndConversions,
                    &mut visited,
                )?;
            }
        }
        Ok(())
    }

    /// Substitution can establish an application that never appeared in source.
    /// Its declared limits were checked symbolically; a conversion conflict, in
    /// contrast, can appear for the first time here.
    pub(super) fn validate_substituted_applications(
        &self,
        roots: impl Iterator<Item = TypeId>,
        span: Option<SourceSpan>,
    ) -> GenericBoundValidationResult<()> {
        if !self
            .conversions()
            .is_some_and(|pairs| pairs.has_potential_conflicts())
        {
            return Ok(());
        }
        let mut visited = FxHashSet::default();
        for root in roots {
            validate_type_recursive(
                root,
                None,
                span,
                self,
                ApplicationChecks::Conversions,
                &mut visited,
            )?;
        }
        Ok(())
    }
}

fn validate_type_recursive(
    type_id: TypeId,
    instance_name: Option<StringId>,
    span: Option<SourceSpan>,
    context: &GenericBoundEvidenceContext<'_>,
    checks: ApplicationChecks,
    visited: &mut FxHashSet<(TypeId, ApplicationChecks)>,
) -> GenericBoundValidationResult<()> {
    if !visited.insert((type_id, checks)) {
        return Ok(());
    }

    match context.type_environment.get(type_id) {
        Some(TypeDefinition::GenericInstance(instance)) => {
            if let Some(pairs) = context
                .conversions()
                .filter(|pairs| pairs.has_potential_conflicts())
            {
                let methods = pairs.lookup.receivers;
                let owner = pairs
                    .lookup
                    .parameters
                    .filter(|_| context.type_environment.contains_generic_parameter(type_id));
                // Retention is per template. Cache only complete successful field walks;
                // a failure always belongs to this application site.
                let key = (type_id, owner, pairs.lookup.source_file);
                if !methods.checked_conversions.borrow().contains(&key) {
                    pairs.validate_application(type_id, span)?;
                    if let Some(owner) = owner {
                        pairs.visit_pair_methods(type_id, |path| {
                            methods
                                .template_methods
                                .borrow_mut()
                                .entry(owner)
                                .or_default()
                                .insert(path);
                            pairs.lookup.retain_conversion_probes(
                                owner,
                                path,
                                type_id,
                                pairs.types,
                                pairs.traits,
                                pairs.strings,
                            );
                        });
                    }
                    // Outer of T can hide Inner of T behind a field or variant payload.
                    for field in context.type_environment.all_custom_fields(type_id) {
                        validate_type_recursive(
                            field.type_id,
                            None,
                            span,
                            context,
                            ApplicationChecks::Conversions,
                            visited,
                        )?;
                    }
                    methods.checked_conversions.borrow_mut().insert(key);
                }
            }
            if checks == ApplicationChecks::BoundsAndConversions {
                validate_instance_bounds(type_id, instance_name, span, context)?;
            }

            for argument in &instance.arguments {
                validate_type_recursive(*argument, None, span, context, checks, visited)?;
            }
        }

        Some(TypeDefinition::Constructed(definition)) => {
            for argument in &definition.arguments {
                validate_type_recursive(*argument, None, span, context, checks, visited)?;
            }
        }

        Some(TypeDefinition::Function(definition)) => {
            for parameter in &definition.parameters {
                validate_type_recursive(parameter.type_id, None, span, context, checks, visited)?;
            }

            if let Some(returns) = definition.return_contract.ordinary() {
                for return_type in returns.success() {
                    validate_type_recursive(*return_type, None, span, context, checks, visited)?;
                }

                if let Some(error_type) = returns.error() {
                    validate_type_recursive(error_type, None, span, context, checks, visited)?;
                }
            }
        }

        Some(
            TypeDefinition::Builtin(..)
            | TypeDefinition::Custom(..)
            | TypeDefinition::External(..)
            | TypeDefinition::GenericParameter(..),
        )
        | None => {}
    }

    Ok(())
}

/// A generic receiver declares a domain, not an application of that domain.
/// Check its nominal limits without caching a successful conversion check: a
/// subsequent annotation in the same method is an actual application.
pub(super) fn validate_instance_bounds(
    instance_type_id: TypeId,
    instance_name: Option<StringId>,
    span: Option<SourceSpan>,
    context: &GenericBoundEvidenceContext<'_>,
) -> GenericBoundValidationResult<()> {
    let Some(TypeDefinition::GenericInstance(instance)) =
        context.type_environment.get(instance_type_id)
    else {
        return Ok(());
    };

    let Some(parameter_list_id) = context
        .type_environment
        .generic_parameter_list_id_for_type(instance_type_id)
    else {
        return Ok(());
    };
    let Some(parameter_list) = context
        .type_environment
        .generic_parameters(parameter_list_id)
    else {
        return Ok(());
    };

    for (parameter, concrete_type_id) in parameter_list.parameters.iter().zip(&instance.arguments) {
        validate_numeric_limit(parameter, *concrete_type_id, context.type_environment, span)?;
        for trait_id in parameter.limit.traits() {
            validate_single_bound(
                instance_name,
                parameter.name,
                *concrete_type_id,
                *trait_id,
                span,
                context,
            )?;
        }
    }

    Ok(())
}

fn validate_single_bound(
    instance_name: Option<StringId>,
    parameter_name: StringId,
    concrete_type_id: TypeId,
    trait_id: TraitId,
    span: Option<SourceSpan>,
    context: &GenericBoundEvidenceContext<'_>,
) -> GenericBoundValidationResult<()> {
    let Some(trait_environment) = context.trait_environment else {
        return Ok(());
    };
    let Some(lookup) = context.lookup else {
        return Ok(());
    };

    let selection = select_bound(
        concrete_type_id,
        trait_id,
        context.type_environment,
        trait_environment,
        lookup,
        context.strings,
        BoundDemand::Nominal {
            name: instance_name,
            parameter: parameter_name,
            span,
        },
    )?;
    if lookup.record_nominal_guarantees
        && matches!(
            selection,
            Some(BoundEvidenceSelection::Matched { .. } | BoundEvidenceSelection::Registered(_))
        )
        && !context
            .type_environment
            .contains_generic_parameter(concrete_type_id)
        // The selected generic receiver can impose further limits even if this
        // particular trait has no guarantee of its own. Keep its application active.
        && (matches!(context.type_environment.get(concrete_type_id), Some(TypeDefinition::GenericInstance(_))) || trait_environment.get(trait_id).is_some_and(|definition| {
            definition.requirements.iter().any(|requirement| {
                requirement.method().is_some_and(|method| method.constraints.iter().next().is_some())
            })
        }))
    {
        let demand = NominalDemand {
            target: concrete_type_id,
            trait_id,
            span: lookup.occurrence.or(span),
            constructor: lookup.constructor,
            catch_scope: lookup.scope.and_then(|scope| scope.catch_scope),
        };
        if let Some(scope) = lookup.scope {
            if !scope.generic_template_validation {
                use crate::compiler_frontend::ast::generic_functions::GenericRequestSlot;
                let mut ledger = scope
                    .shared
                    .generic_function_instantiation_requests
                    .borrow_mut();
                if let Some(index) = lookup.demand_slot {
                    match &mut ledger[index] {
                        GenericRequestSlot::DeferredNominal {
                            catch_scope,
                            demands,
                        } => demands.push(NominalDemand {
                            catch_scope: *catch_scope,
                            ..demand
                        }),
                        GenericRequestSlot::Dropped => (),
                        _ => unreachable!("retained constructor owns its nominal demand slot"),
                    }
                } else {
                    ledger.push(GenericRequestSlot::NominalDemand(demand));
                }
            }
        } else {
            lookup
                .receivers
                .active_nominal_demands
                .borrow_mut()
                .push(demand);
        }
    }
    Ok(())
}
