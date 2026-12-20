//! Resumes a typed constant or callable at its own publication boundary.
//!
//! Stage 3 supplies ordinary declaration prerequisites. A const receiver's actual method target
//! comes from Stage 4 nominal lookup, including when the receiver is computed or value-carried.
//! Both kinds of dependency must finish before their dependent publishes. Source order breaks
//! ties, and an edge to an active declaration is an authored cycle.

use super::builder::DeclarationPassLanes;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ConstSignatureDependencyContext, EarlyConstFunctionSignatures,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    SignatureMemberKind, SignatureMemberSyntax,
};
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
    PrepareBody,
    PublishConstant,
}

#[derive(Clone, Copy)]
enum Visit {
    Enter(DeclarationId),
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
    fields: FxHashMap<PathId, DefaultSlot<'a>>,
}

fn cycle(
    ordering: &ConstSignatureDependencyContext,
    path: PathId,
    span: Option<SourceSpan>,
) -> ExpressionParseError {
    let mut diagnostic = project_config::circular_dependency(path, span);
    for &(_, span) in ordering
        .active
        .iter()
        .skip_while(|(p, _)| *p != path)
        .skip(1)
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
        if let Some(prerequisites) = &lanes.const_method_prerequisites {
            early_signatures.borrow_mut().declaration_schedule =
                Some(ConstSignatureDependencyContext {
                    prerequisites: Rc::clone(prerequisites),
                    active: Vec::new(),
                });
            for &id in &lanes.ordered {
                let header = lanes.header(id, headers)?;
                local_ids.insert(header.declaration_path, id);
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
            states,
            stack: Vec::new(),
            early_signatures,
        })
    }

    pub(super) fn enabled(&self) -> bool {
        self.lanes.const_method_prerequisites.is_some()
    }

    pub(super) fn next(
        &mut self,
    ) -> Result<Option<(DeclarationId, DeclarationStep)>, ExpressionParseError> {
        let Some(hard_edges) = &self.lanes.const_method_prerequisites else {
            return Ok(self.roots.next().map(|&id| (id, DeclarationStep::Resolve)));
        };
        let mut signatures = self.early_signatures.borrow_mut();
        let ordering = signatures.declaration_schedule.as_mut().ok_or_else(|| {
            InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                "enabled const declaration schedule has no preparation state",
            )
        })?;
        while let Some(visit) = self
            .stack
            .pop()
            .or_else(|| self.roots.next().copied().map(Visit::Enter))
        {
            match visit {
                Visit::Enter(id) | Visit::EnterShape(id) => {
                    let shape_only = matches!(visit, Visit::EnterShape(_));
                    if shape_only && self.nominal_shapes_ready[id.index()] {
                        continue;
                    }
                    let header = self.lanes.header(id, self.headers)?;
                    match self.states[id.index()] {
                        Status::Complete => continue,
                        Status::Active => {
                            return Err(cycle(ordering, header.declaration_path, header.name_span));
                        }
                        Status::Unseen => self.states[id.index()] = Status::Active,
                    }
                    ordering
                        .active
                        .push((header.declaration_path, header.name_span));
                    if shape_only {
                        self.stack.push(Visit::LeaveShape(id));
                        self.stack
                            .push(Visit::Step(id, DeclarationStep::ResolveShape));
                    } else {
                        self.stack.push(Visit::Leave(id));
                        self.stack.push(Visit::Step(id, DeclarationStep::Resolve));
                    }
                    if let Some(prerequisites) = hard_edges.get(&header.declaration_path) {
                        self.require_hard(prerequisites)?;
                    }
                }
                Visit::EnterField(path) => {
                    let slot = self.fields[&path];
                    let id = slot.declaration;
                    match slot.status {
                        Status::Complete => continue,
                        Status::Active => {
                            return Err(cycle(ordering, path, slot.member.span));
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
        Ok(None)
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
    fn require_hard(&mut self, dependencies: &[PathId]) -> Result<(), InfrastructureFailure> {
        for path in dependencies.iter().rev() {
            let Some(&id) = self.local_ids.get(path) else {
                continue;
            };
            if self.states[id.index()] == Status::Complete {
                continue;
            }
            let header = self.lanes.header(id, self.headers)?;
            if matches!(header.kind, HeaderKind::Custom { .. }) {
                if !self.nominal_shapes_ready[id.index()] {
                    self.stack.push(Visit::EnterShape(id));
                }
            } else {
                self.stack.push(Visit::Enter(id));
            }
        }
        Ok(())
    }

    pub(super) fn resume_after(
        &mut self,
        id: DeclarationId,
        step: DeclarationStep,
        dependencies: &[PathId],
    ) {
        self.stack.push(Visit::Step(id, step));
        self.require(dependencies);
    }

    pub(super) fn require(&mut self, dependencies: &[PathId]) {
        // Imported implementations already finished during materialisation in the consumer.
        for path in dependencies.iter().rev() {
            if let Some(&id) = self.local_ids.get(path) {
                if self.states[id.index()] != Status::Complete {
                    self.stack.push(Visit::Enter(id));
                }
            } else if self.fields.contains_key(path) {
                self.stack.push(Visit::EnterField(*path));
            }
        }
    }
}
