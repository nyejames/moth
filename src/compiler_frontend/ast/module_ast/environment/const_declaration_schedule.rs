//! Resumes a typed constant or callable at its own publication boundary.
//!
//! Stage 3 supplies ordinary declaration prerequisites. A const receiver's actual method target
//! comes from Stage 4 nominal lookup, including when the receiver is computed or value-carried.
//! Both kinds of dependency must finish before their dependent publishes. Source order breaks
//! ties. A callable body and each of its defaults are independent cycle keys.

use super::builder::DeclarationPassLanes;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ConstSignatureDependencyContext, EarlyConstFunctionSignatures,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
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
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DeclarationStep {
    Resolve,
    ResolveShape,
    PrepareFields,
    ResolveField(PathId),
    PublishField(PathId),
    FinishDefaults,
    RequireContract,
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
    EnterField(PathId),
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
    stack: Vec<Visit>,
    early_signatures: &'a EarlyConstFunctionSignatures,
    states: Vec<Status>,
    nominal_shapes_ready: Vec<bool>,
    fields_prepared: Vec<bool>,
    parameters: FxHashMap<PathId, ParameterSlot>,
    fields: FxHashMap<PathId, DefaultSlot<'a>>,
}

fn cycle(
    ordering: &ConstSignatureDependencyContext,
    path: PathId,
    primary: Option<SourceSpan>,
    parameter: Option<SourceSpan>,
) -> ExpressionParseError {
    let mut diagnostic = project_config::circular_dependency(path, primary.or(parameter));
    if let Some(site) = parameter {
        diagnostic = diagnostic.with_label(
            Some(site),
            Some(LabelDraftMessage::DependencyCycleParticipant),
        );
    }
    for &(_, span) in ordering
        .active
        .iter()
        .skip_while(|(p, _)| *p != path)
        .skip(1)
        // Keep the diagnostic bounded independently of declaration-stack depth.
        .take(project_config::MAX_CYCLE_PARTICIPANTS)
    {
        diagnostic =
            diagnostic.with_label(span, Some(LabelDraftMessage::DependencyCycleParticipant));
    }
    diagnostic.into()
}

impl<'a> ConstDeclarationSchedule<'a> {
    pub(super) fn new(
        lanes: &'a DeclarationPassLanes,
        headers: &'a [Header],
        early_signatures: &'a EarlyConstFunctionSignatures,
    ) -> Result<Self, InfrastructureFailure> {
        let mut local_ids = FxHashMap::default();
        let mut states = Vec::new();
        let mut fields = FxHashMap::default();
        let mut parameters = FxHashMap::default();
        if let Some(prerequisites) = &lanes.const_declaration_prerequisites {
            early_signatures.borrow_mut().declaration_schedule =
                Some(ConstSignatureDependencyContext {
                    prerequisites: Rc::clone(prerequisites),
                    active: Vec::new(),
                });
            for &id in &lanes.ordered {
                let header = lanes.header(id, headers)?;
                local_ids.insert(header.declaration_path, id);
                if let HeaderKind::Function { signature, .. } = &header.kind
                    && signature.evaluation == CallableEvaluation::Const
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
                if let HeaderKind::Custom { members, .. } = &header.kind
                    && members.has_field_defaults()
                {
                    members.visit_definitions(
                        header.declaration_path,
                        None,
                        &mut |owner, syntax, _| {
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
            roots: lanes.ordered.iter(),
            local_ids,
            nominal_shapes_ready: vec![false; states.len()],
            fields_prepared: vec![false; states.len()],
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

    pub(super) fn next(
        &mut self,
        drain_active: bool,
    ) -> Result<Option<(DeclarationId, DeclarationStep)>, ExpressionParseError> {
        let Some(hard_edges) = &self.lanes.const_declaration_prerequisites else {
            if drain_active {
                return Ok(None);
            }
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
            if drain_active && ordering.active.is_empty() {
                return Ok(None);
            }
            let visit = if let Some(visit) = self.stack.pop() {
                visit
            } else if let Some(&id) = self.roots.next() {
                // The ordinary validation root must visit every default, even when
                // a previous call already completed the body with every slot supplied.
                let header = self.lanes.header(id, self.headers)?;
                if let HeaderKind::Function { signature, .. } = &header.kind
                    && signature.evaluation == CallableEvaluation::Const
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
                    if shape_only && self.nominal_shapes_ready[id.index()] {
                        continue;
                    }
                    let header = self.lanes.header(id, self.headers)?;
                    let site = match visit {
                        Visit::Enter(_, site) => site,
                        _ => None,
                    };
                    match self.states[id.index()] {
                        Status::Complete => continue,
                        Status::Active => {
                            return Err(cycle(
                                ordering,
                                header.declaration_path,
                                site.or(header.name_span),
                                None,
                            ));
                        }
                        Status::Unseen => self.states[id.index()] = Status::Active,
                    }
                    ordering
                        .active
                        .push((header.declaration_path, site.or(header.name_span)));
                    if shape_only {
                        self.stack.push(Visit::LeaveShape(id));
                        self.stack
                            .push(Visit::Step(id, DeclarationStep::ResolveShape));
                    } else {
                        self.stack.push(Visit::Leave(id));
                        self.stack.push(Visit::Step(id, DeclarationStep::Resolve));
                    }
                    if let Some(prerequisites) = hard_edges.get(&header.declaration_path) {
                        // Stage 3 already checks recursion. Type calls against contracts;
                        // the typed edge carries the site that demands an executable.
                        if matches!(header.kind, HeaderKind::Function { .. }) {
                            self.require_for_typing(prerequisites, &signatures.signatures)?;
                        } else {
                            for &dependency in prerequisites.iter().rev() {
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
                    // default. The canonical signature, not a fresh walk, owns it.
                    if !signatures_pending.contains_key(&path) {
                        continue;
                    }
                    let authored = signature.parameters[slot.index].span;
                    match slot.status {
                        Status::Complete => continue,
                        Status::Active => return Err(cycle(ordering, path, site, authored)),
                        Status::Unseen => {}
                    }
                    self.parameters.get_mut(&path).unwrap().status = Status::Active;
                    ordering.active.push((path, site.or(authored)));
                    self.stack.push(Visit::LeaveParameter(path));
                    self.stack.push(Visit::Step(
                        id,
                        DeclarationStep::ResolveParameter(slot.index),
                    ));
                    if let Some(prerequisites) = hard_edges.get(&path) {
                        self.require_for_typing(prerequisites, &signatures.signatures)?;
                    }
                }
                Visit::LeaveParameter(path) => {
                    ordering.active.pop();
                    self.parameters.get_mut(&path).unwrap().status = Status::Complete;
                }
                Visit::EnterField(path) => {
                    let slot = self.fields[&path];
                    let id = slot.declaration;
                    match slot.status {
                        Status::Complete => continue,
                        Status::Active => {
                            return Err(cycle(ordering, path, slot.member.span, None));
                        }
                        Status::Unseen => {}
                    }
                    self.fields.get_mut(&path).unwrap().status = Status::Active;
                    ordering.active.push((path, slot.member.span));
                    self.stack.push(Visit::LeaveField(path));
                    self.stack
                        .push(Visit::Step(id, DeclarationStep::ResolveField(path)));
                    if !self.fields_prepared[id.index()] {
                        self.stack
                            .push(Visit::Step(id, DeclarationStep::PrepareFields));
                        if !self.nominal_shapes_ready[id.index()] {
                            self.stack.push(Visit::EnterShape(id));
                        }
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
                    self.nominal_shapes_ready[id.index()] = true;
                    self.states[id.index()] = Status::Unseen;
                }
            }
        }
    }

    pub(super) fn fields_prepared(&self, id: DeclarationId) -> bool {
        self.fields_prepared[id.index()]
    }

    pub(super) fn mark_fields_prepared(&mut self, id: DeclarationId) {
        self.nominal_shapes_ready[id.index()] = true;
        self.fields_prepared[id.index()] = true;
    }

    pub(super) fn field(&self, path: PathId) -> DefaultSlot<'a> {
        self.fields[&path]
    }

    // Header edges to a nominal require its resolved members, not every authored default.
    // Actual omissions are scheduled separately and still require full publication.
    pub(super) fn require_contract_prerequisites(
        &mut self,
        paths: &mut Vec<PathId>,
    ) -> Result<(), InfrastructureFailure> {
        // Alias hints originate in a set. Match the deterministic Stage 3 order
        // even when a single nested call, rather than the initial queue, wakes them.
        paths.sort_unstable_by_key(|path| self.local_ids[path].index());
        paths.dedup();
        self.require_hard(paths)
    }

    pub(super) fn require_hard(
        &mut self,
        dependencies: &[PathId],
    ) -> Result<(), InfrastructureFailure> {
        for &path in dependencies.iter().rev() {
            self.push_prerequisite(path, None, false)?;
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
        for &RequiredDependency { path, site } in prerequisites.iter().rev() {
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
                if !self.nominal_shapes_ready[id.index()] {
                    self.stack.push(Visit::EnterShape(id));
                }
            }
            HeaderKind::Function { signature, .. }
                if contract_only && signature.evaluation == CallableEvaluation::Const =>
            {
                self.stack
                    .push(Visit::Step(id, DeclarationStep::RequireContract));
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

    pub(super) fn require(&mut self, dependencies: &[RequiredDependency]) {
        // Imported implementations already finished during materialisation in the consumer.
        for &RequiredDependency { path, site } in dependencies.iter().rev() {
            if let Some(&id) = self.local_ids.get(&path) {
                if self.states[id.index()] != Status::Complete {
                    self.stack.push(Visit::Enter(id, site));
                }
            } else if self.parameters.contains_key(&path) {
                self.stack.push(Visit::EnterParameter(path, site));
            } else if self.fields.contains_key(&path) {
                self.stack.push(Visit::EnterField(path));
            }
        }
    }
}
