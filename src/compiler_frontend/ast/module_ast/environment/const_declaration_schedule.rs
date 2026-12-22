//! Resumes a typed constant or callable at its own publication boundary.
//!
//! Stage 3 supplies ordinary declaration prerequisites. A const receiver's actual method target
//! comes from Stage 4 nominal lookup, including when the receiver is computed or value-carried.
//! Both kinds of dependency must finish before their dependent publishes. Source order breaks
//! ties. A callable body and each of its defaults are independent cycle keys.

use super::builder::DeclarationPassLanes;
use crate::compiler_frontend::ast::directive_wait::WaitRequirement;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ActiveRequiredFact, ConstSignatureDependencyContext, EarlyConstFunctionSignatures, RequiredFact,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    SignatureMemberKind, SignatureMemberSyntax,
};
use crate::compiler_frontend::headers::RequiredDependency;
use crate::compiler_frontend::headers::module_symbols::DeclarationId;
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use rustc_hash::FxHashMap;
use std::borrow::Cow;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DeclarationStep {
    Resolve,
    ResolveShape,
    PrepareFields(PathId),
    ResolveField(PathId),
    PublishField(PathId),
    FinishDefaults,
    RequireContract,
    ResolveContract,
    ResolveParameter(usize),
    PublishParameter(usize),
    PublishConstant,
}

#[derive(Clone, Copy)]
enum Visit {
    Enter(DeclarationId, Option<SourceSpan>),
    EnterParameter(PathId, Option<SourceSpan>),
    LeaveParameter(PathId),
    EnterShape(DeclarationId),
    EnterContract(DeclarationId, Option<SourceSpan>),
    LeaveContract(DeclarationId),
    EnterField(PathId, Option<SourceSpan>),
    LeaveField(PathId),
    Step(DeclarationId, DeclarationStep),
    Leave(DeclarationId),
    LeaveShape(DeclarationId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Unseen,
    Active,
    Complete,
}

#[derive(Clone, Copy)]
struct ParameterSlot {
    declaration: DeclarationId,
    index: usize,
    status: Status,
}

/// Typed field rows retain the source order of each common or payload declaration list.
#[derive(Clone, Copy)]
pub(super) struct DefaultSlot<'a> {
    declaration: DeclarationId,
    pub owner: PathId,
    pub variant: Option<usize>,
    pub index: usize,
    pub member: &'a SignatureMemberSyntax,
    status: Status,
}

pub(super) struct ConstDeclarationSchedule<'a> {
    lanes: &'a DeclarationPassLanes,
    headers: &'a [Header],
    roots: std::slice::Iter<'a, DeclarationId>,
    local_ids: FxHashMap<PathId, DeclarationId>,
    /// Maps each top-level and inline Custom Type path to its owning declaration.
    shape_owners: FxHashMap<PathId, DeclarationId>,
    stack: Vec<Visit>,
    early_signatures: &'a EarlyConstFunctionSignatures,
    states: Vec<Status>,
    shape_states: Vec<Status>,
    contract_active: Vec<bool>,
    parameters: FxHashMap<PathId, ParameterSlot>,
    fields: FxHashMap<PathId, DefaultSlot<'a>>,
}

impl<'a> ConstDeclarationSchedule<'a> {
    pub(super) fn new(
        lanes: &'a DeclarationPassLanes,
        headers: &'a [Header],
        roots: &'a [DeclarationId],
        early_signatures: &'a EarlyConstFunctionSignatures,
    ) -> Result<Self, InfrastructureFailure> {
        let mut local_ids = FxHashMap::default();
        let mut shape_owners = FxHashMap::default();
        let mut states = Vec::new();
        let mut fields = FxHashMap::default();
        let mut parameters = FxHashMap::default();
        if lanes.const_declaration_prerequisites.is_some() {
            early_signatures.borrow_mut().declaration_schedule =
                Some(ConstSignatureDependencyContext { active: Vec::new() });
            for &id in &lanes.ordered {
                let header = lanes.header(id, headers)?;
                local_ids.insert(header.declaration_path, id);
                if let HeaderKind::Function { signature, .. } = &header.kind
                    && signature.evaluation == CallableEvaluation::Const
                    && signature.has_defaults
                {
                    for (index, parameter) in signature.parameters.iter().enumerate() {
                        if parameter.default.is_some() {
                            parameters.insert(
                                parameter.id,
                                ParameterSlot {
                                    declaration: id,
                                    index,
                                    status: Status::Unseen,
                                },
                            );
                        }
                    }
                }
                if let HeaderKind::Custom { members, .. } = &header.kind {
                    let has_defaults = members.has_field_defaults();
                    members.visit_definitions(
                        header.declaration_path,
                        None,
                        &mut |owner, syntax, _| {
                            shape_owners.insert(owner, id);
                            if has_defaults {
                                let lists = std::iter::once((None, &syntax.fields)).chain(
                                    syntax
                                        .variants
                                        .iter()
                                        .enumerate()
                                        .map(|(index, variant)| (Some(index), &variant.fields)),
                                );
                                for (variant, list) in lists {
                                    for (index, member) in list.iter().enumerate() {
                                        if member.default.is_some()
                                            || matches!(member.kind, SignatureMemberKind::Inline(_))
                                        {
                                            fields.insert(
                                                member.id,
                                                DefaultSlot {
                                                    declaration: id,
                                                    owner,
                                                    variant,
                                                    index,
                                                    member,
                                                    status: Status::Unseen,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                            Ok::<_, InfrastructureFailure>(())
                        },
                    )?;
                }
            }
            states.resize(lanes.ordered.len(), Status::Unseen);
        }
        Ok(Self {
            lanes,
            headers,
            roots: roots.iter(),
            local_ids,
            shape_owners,
            shape_states: vec![Status::Unseen; states.len()],
            contract_active: vec![false; states.len()],
            fields,
            parameters,
            states,
            stack: Vec::new(),
            early_signatures,
        })
    }

    pub(super) fn enabled(&self) -> bool {
        self.lanes.const_declaration_prerequisites.is_some()
    }

    pub(super) fn shape_complete(&self, id: DeclarationId) -> bool {
        self.shape_states.get(id.index()).copied() == Some(Status::Complete)
    }

    pub(super) fn mark_shape_complete(&mut self, id: DeclarationId) {
        if let Some(state) = self.shape_states.get_mut(id.index()) {
            *state = Status::Complete;
        }
    }

    pub(super) fn next(
        &mut self,
    ) -> Result<Option<(DeclarationId, DeclarationStep)>, ExpressionParseError> {
        let Some(hard_edges) = &self.lanes.const_declaration_prerequisites else {
            return Ok(self.roots.next().map(|&id| (id, DeclarationStep::Resolve)));
        };
        let mut signatures = self.early_signatures.borrow_mut();
        let signatures = &mut *signatures;
        let signatures_pending = &signatures.pending_defaults;
        let ordering = signatures.declaration_schedule.as_mut().ok_or_else(|| {
            InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                "enabled const declaration schedule has no preparation state",
            )
        })?;
        loop {
            let visit = if let Some(visit) = self.stack.pop() {
                visit
            } else if let Some(&id) = self.roots.next() {
                // The ordinary validation root must visit every default, even when
                // a previous call already completed the body with every slot supplied.
                let header = self.lanes.header(id, self.headers)?;
                if let HeaderKind::Function { signature, .. } = &header.kind
                    && signature.evaluation == CallableEvaluation::Const
                    && signature.has_defaults
                {
                    for parameter in signature.parameters.iter().rev() {
                        if parameter.default.is_some() {
                            self.stack.push(Visit::EnterParameter(parameter.id, None));
                        }
                    }
                }
                Visit::Enter(id, None)
            } else {
                return Ok(None);
            };
            match visit {
                Visit::Enter(id, _) | Visit::EnterShape(id) => {
                    let shape_only = matches!(visit, Visit::EnterShape(_));
                    if shape_only && self.shape_states[id.index()] == Status::Complete {
                        continue;
                    }
                    let header = self.lanes.header(id, self.headers)?;
                    let site = match visit {
                        Visit::Enter(_, site) => site,
                        _ => None,
                    };
                    let fact = if shape_only {
                        RequiredFact::Shape(header.declaration_path)
                    } else {
                        RequiredFact::Declaration(header.declaration_path)
                    };
                    let state = if shape_only {
                        &mut self.shape_states[id.index()]
                    } else {
                        &mut self.states[id.index()]
                    };
                    match *state {
                        Status::Complete => continue,
                        Status::Active => {
                            return Err(ordering
                                .cycle_diagnostic(fact, site.or(header.name_span), site)
                                .into());
                        }
                        Status::Unseen => *state = Status::Active,
                    }
                    ordering.active.push(ActiveRequiredFact {
                        fact,
                        site: site.or(header.name_span),
                        declaration: header.name_span,
                    });
                    if shape_only {
                        self.stack.push(Visit::LeaveShape(id));
                        self.stack
                            .push(Visit::Step(id, DeclarationStep::ResolveShape));
                    } else {
                        self.stack.push(Visit::Leave(id));
                        self.stack.push(Visit::Step(id, DeclarationStep::Resolve));
                    }
                    if let Some(prerequisites) = hard_edges.get(&header.declaration_path) {
                        // Type calls against contracts. Typed body edges later demand
                        // executables and detect their own recursion.
                        if matches!(header.kind, HeaderKind::Function { .. }) {
                            self.require_for_typing(prerequisites, &signatures.signatures)?;
                        } else {
                            let prerequisites = self.ordered_dependencies(prerequisites);
                            let type_alias = matches!(header.kind, HeaderKind::TypeAlias { .. });
                            for dependency in prerequisites.iter().rev() {
                                // Local nominal identities are registered before aliases resolve.
                                // An alias target needs capacity constants and target aliases, but
                                // not a nominal's member shape and field-capacity dependencies.
                                // Ordinary roots still validate those members at their own turn.
                                if type_alias
                                    && let Some(&id) = self.local_ids.get(&dependency.path)
                                    && matches!(
                                        self.lanes.header(id, self.headers)?.kind,
                                        HeaderKind::Custom { .. }
                                    )
                                {
                                    continue;
                                }
                                self.push_prerequisite(dependency.path, dependency.site, false)?;
                            }
                        }
                    }
                }
                Visit::EnterParameter(path, site) => {
                    let slot = self.parameters[&path];
                    let id = slot.declaration;
                    let header = self.lanes.header(id, self.headers)?;
                    let HeaderKind::Function { signature, .. } = &header.kind else {
                        unreachable!()
                    };
                    // An earlier alias preparation can already have published this
                    // const default. The canonical signature, not a fresh walk, owns it.
                    if !signatures_pending.contains_key(&path) {
                        continue;
                    }
                    let authored = signature.parameters[slot.index].span;
                    match slot.status {
                        Status::Complete => continue,
                        Status::Active => {
                            return Err(ordering
                                .cycle_diagnostic(RequiredFact::Parameter(path), site, site)
                                .into());
                        }
                        Status::Unseen => {}
                    }
                    self.parameters.get_mut(&path).unwrap().status = Status::Active;
                    ordering.active.push(ActiveRequiredFact {
                        fact: RequiredFact::Parameter(path),
                        site: site.or(authored),
                        declaration: authored,
                    });
                    self.stack.push(Visit::LeaveParameter(path));
                    self.stack.push(Visit::Step(
                        id,
                        DeclarationStep::ResolveParameter(slot.index),
                    ));
                    if let Some(prerequisites) = hard_edges.get(&path) {
                        self.require_default_contracts_and_types(
                            prerequisites,
                            &signatures.signatures,
                        )?;
                    }
                }
                Visit::LeaveParameter(path) => {
                    ordering.active.pop();
                    self.parameters.get_mut(&path).unwrap().status = Status::Complete;
                }
                Visit::EnterContract(id, site) => {
                    let header = self.lanes.header(id, self.headers)?;
                    if signatures.signatures.contains_key(&header.declaration_path) {
                        continue;
                    }
                    let fact = RequiredFact::Contract(header.declaration_path);
                    if self.contract_active[id.index()] {
                        return Err(ordering
                            .cycle_diagnostic(fact, site.or(header.name_span), site)
                            .into());
                    }
                    self.contract_active[id.index()] = true;
                    ordering.active.push(ActiveRequiredFact {
                        fact,
                        site: site.or(header.name_span),
                        declaration: header.name_span,
                    });
                    self.stack.push(Visit::LeaveContract(id));
                    self.stack
                        .push(Visit::Step(id, DeclarationStep::ResolveContract));
                    self.stack
                        .push(Visit::Step(id, DeclarationStep::RequireContract));
                }
                Visit::LeaveContract(id) => {
                    ordering.active.pop();
                    self.contract_active[id.index()] = false;
                }
                Visit::EnterField(path, site) => {
                    let slot = self.fields[&path];
                    let id = slot.declaration;
                    match slot.status {
                        Status::Complete => continue,
                        Status::Active => {
                            return Err(ordering
                                .cycle_diagnostic(
                                    RequiredFact::Field(path),
                                    site.or(slot.member.span),
                                    site,
                                )
                                .into());
                        }
                        Status::Unseen => {}
                    }
                    self.fields.get_mut(&path).unwrap().status = Status::Active;
                    ordering.active.push(ActiveRequiredFact {
                        fact: RequiredFact::Field(path),
                        site: site.or(slot.member.span),
                        declaration: slot.member.span,
                    });
                    self.stack.push(Visit::LeaveField(path));
                    self.stack
                        .push(Visit::Step(id, DeclarationStep::ResolveField(path)));
                    self.stack
                        .push(Visit::Step(id, DeclarationStep::PrepareFields(path)));
                    if let Some(prerequisites) = hard_edges.get(&path) {
                        self.require_default_contracts_and_types(
                            prerequisites,
                            &signatures.signatures,
                        )?;
                    }
                    // The owning contract must be exact before a default prerequisite
                    // constructs a value of this type.
                    if self.shape_states[id.index()] != Status::Complete {
                        self.stack.push(Visit::EnterShape(id));
                    }
                }
                Visit::LeaveField(path) => {
                    ordering.active.pop();
                    self.fields.get_mut(&path).unwrap().status = Status::Complete;
                }
                Visit::Step(id, step) => return Ok(Some((id, step))),
                Visit::Leave(id) => {
                    ordering.active.pop();
                    self.states[id.index()] = Status::Complete;
                }
                Visit::LeaveShape(id) => {
                    ordering.active.pop();
                    self.shape_states[id.index()] = Status::Complete;
                }
            }
        }
    }

    pub(super) fn field(&self, path: PathId) -> DefaultSlot<'a> {
        self.fields[&path]
    }

    // Header edges to a nominal require its resolved members, not every authored default.
    // Actual omissions are scheduled separately and still require full publication.
    pub(super) fn require_contract_prerequisites(
        &mut self,
        dependencies: &[RequiredDependency],
    ) -> Result<(), InfrastructureFailure> {
        let dependencies = self.ordered_dependencies(dependencies);
        for dependency in dependencies.iter().rev() {
            self.push_prerequisite(dependency.path, dependency.site, false)?;
        }
        Ok(())
    }

    fn path_order(&self, path: PathId) -> usize {
        self.local_ids
            .get(&path)
            .copied()
            .or_else(|| self.parameters.get(&path).map(|slot| slot.declaration))
            .or_else(|| self.fields.get(&path).map(|slot| slot.declaration))
            .map_or(usize::MAX, |id| id.index())
    }

    fn dependency_order(&self, dependency: &RequiredDependency) -> ((u32, u32), usize) {
        let Some(range) = dependency.site.and_then(|span| span.local().inline_range()) else {
            // Extended and absent spans cannot be compared without their source
            // owner. Stable sorting retains the producer's occurrence order.
            return ((u32::MAX, u32::MAX), 0);
        };
        (
            (range.start(), range.end()),
            self.path_order(dependency.path),
        )
    }

    fn wait_requirement_order(&self, requirement: &WaitRequirement) -> ((u32, u32), usize) {
        let Some(range) = requirement
            .site
            .and_then(|span| span.local().inline_range())
        else {
            // Keep the producer's requirement order for extended or absent spans.
            return ((u32::MAX, u32::MAX), 0);
        };
        (
            (range.start(), range.end()),
            self.path_order(requirement.fact.path()),
        )
    }

    fn ordered_dependencies<'b>(
        &self,
        dependencies: &'b [RequiredDependency],
    ) -> Cow<'b, [RequiredDependency]> {
        if dependencies.is_sorted_by_key(|dependency| self.dependency_order(dependency)) {
            return Cow::Borrowed(dependencies);
        }
        let mut ordered = dependencies.to_vec();
        ordered.sort_by_key(|dependency| self.dependency_order(dependency));
        Cow::Owned(ordered)
    }

    fn require_default_contracts_and_types(
        &mut self,
        prerequisites: &[RequiredDependency],
        signatures: &FxHashMap<
            PathId,
            crate::compiler_frontend::ast::type_resolution::ResolvedFunctionSignature,
        >,
    ) -> Result<(), InfrastructureFailure> {
        // Prepare callable contracts and types before parsing a default, but defer constant
        // operand values until argument routing actually admits each operand slot.
        let prerequisites = self.ordered_dependencies(prerequisites);
        for &RequiredDependency { path, site, .. } in prerequisites.iter().rev() {
            if signatures.contains_key(&path) {
                continue;
            }
            if let Some(&id) = self.local_ids.get(&path)
                && matches!(
                    self.lanes.header(id, self.headers)?.kind,
                    HeaderKind::Constant { .. } | HeaderKind::Function { .. }
                )
            {
                continue;
            }
            self.push_prerequisite(path, site, true)?;
        }
        Ok(())
    }

    fn require_for_typing(
        &mut self,
        prerequisites: &[RequiredDependency],
        signatures: &FxHashMap<
            PathId,
            crate::compiler_frontend::ast::type_resolution::ResolvedFunctionSignature,
        >,
    ) -> Result<(), InfrastructureFailure> {
        let prerequisites = self.ordered_dependencies(prerequisites);
        for &RequiredDependency { path, site, .. } in prerequisites.iter().rev() {
            if !signatures.contains_key(&path) {
                self.push_prerequisite(path, site, true)?;
            }
        }
        Ok(())
    }

    fn push_prerequisite(
        &mut self,
        path: PathId,
        site: Option<SourceSpan>,
        contract_only: bool,
    ) -> Result<(), InfrastructureFailure> {
        let Some(&id) = self.local_ids.get(&path) else {
            return Ok(());
        };
        if self.states[id.index()] == Status::Complete {
            return Ok(());
        }
        let header = self.lanes.header(id, self.headers)?;
        match &header.kind {
            HeaderKind::Custom { .. } => {
                if self.shape_states[id.index()] != Status::Complete {
                    self.stack.push(Visit::EnterShape(id));
                }
            }
            HeaderKind::Function { signature, .. }
                if contract_only && signature.evaluation == CallableEvaluation::Const =>
            {
                self.stack.push(Visit::EnterContract(id, site));
            }
            _ => self.stack.push(Visit::Enter(id, site)),
        }
        Ok(())
    }

    pub(super) fn resume_after(
        &mut self,
        id: DeclarationId,
        step: DeclarationStep,
        dependencies: &[RequiredDependency],
    ) {
        self.stack.push(Visit::Step(id, step));
        self.require(dependencies);
    }

    /// Resume one suspended consumer once each exact wait requirement has completed.
    pub(super) fn resume_after_wait(
        &mut self,
        id: DeclarationId,
        step: DeclarationStep,
        requirements: &[WaitRequirement],
    ) -> Result<(), InfrastructureFailure> {
        self.stack.push(Visit::Step(id, step));
        // Path-based waits preserve authored order; contract facts keep their single selected
        // prerequisite and do not enter the declaration walk.
        let ordered: Cow<'_, [WaitRequirement]> = if requirements
            .is_sorted_by_key(|requirement| self.wait_requirement_order(requirement))
        {
            Cow::Borrowed(requirements)
        } else {
            let mut ordered = requirements.to_vec();
            ordered.sort_by_key(|requirement| self.wait_requirement_order(requirement));
            Cow::Owned(ordered)
        };
        for requirement in ordered.iter().rev() {
            self.require_fact(requirement.fact, requirement.site)?;
        }
        Ok(())
    }

    fn require_fact(
        &mut self,
        fact: RequiredFact,
        site: Option<SourceSpan>,
    ) -> Result<(), InfrastructureFailure> {
        match fact {
            RequiredFact::Declaration(path) => self.push_path_requirement(path, site),
            RequiredFact::Contract(path) => {
                let id = *self.local_ids.get(&path).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                        "a selected const receiver contract has no local declaration",
                    )
                })?;
                self.stack.push(Visit::EnterContract(id, site));
            }
            RequiredFact::Shape(path) => {
                let id = *self
                    .shape_owners
                    .get(&path)
                    .or_else(|| self.local_ids.get(&path))
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                            "a required type shape has no local declaration",
                        )
                    })?;
                if self.shape_states[id.index()] != Status::Complete {
                    self.stack.push(Visit::EnterShape(id));
                }
            }
            RequiredFact::Parameter(path) => {
                self.stack.push(Visit::EnterParameter(path, site));
            }
            RequiredFact::Field(path) => {
                self.stack.push(Visit::EnterField(path, site));
            }
        }
        Ok(())
    }

    fn push_path_requirement(&mut self, path: PathId, site: Option<SourceSpan>) {
        if let Some(&id) = self.local_ids.get(&path) {
            if self.states[id.index()] != Status::Complete {
                self.stack.push(Visit::Enter(id, site));
            }
        } else if self.parameters.contains_key(&path) {
            self.stack.push(Visit::EnterParameter(path, site));
        } else if self.fields.contains_key(&path) {
            self.stack.push(Visit::EnterField(path, site));
        }
    }

    pub(super) fn require(&mut self, dependencies: &[RequiredDependency]) {
        let dependencies = self.ordered_dependencies(dependencies);
        // Imported implementations already finished during materialisation in the consumer.
        for &RequiredDependency { path, site, .. } in dependencies.iter().rev() {
            self.push_path_requirement(path, site);
        }
    }
}

impl Drop for ConstDeclarationSchedule<'_> {
    fn drop(&mut self) {
        if self.enabled() {
            self.early_signatures.borrow_mut().declaration_schedule = None;
        }
    }
}
