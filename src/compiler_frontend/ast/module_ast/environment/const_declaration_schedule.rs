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
use crate::compiler_frontend::headers::module_symbols::DeclarationId;
use crate::compiler_frontend::headers::parse_file_headers::Header;
use crate::compiler_frontend::symbols::path_interner::PathId;
use rustc_hash::FxHashMap;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DeclarationStep {
    Resolve,
    FinishDefaults,
    PublishConstant,
}

#[derive(Clone, Copy)]
enum Visit {
    Enter(DeclarationId),
    Step(DeclarationId, DeclarationStep),
    Leave(DeclarationId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Unseen,
    Active,
    Complete,
}

pub(super) struct ConstDeclarationSchedule<'a> {
    lanes: &'a DeclarationPassLanes,
    headers: &'a [Header],
    roots: std::slice::Iter<'a, DeclarationId>,
    local_ids: FxHashMap<PathId, DeclarationId>,
    stack: Vec<Visit>,
    early_signatures: &'a EarlyConstFunctionSignatures,
    states: Vec<Status>,
}

impl<'a> ConstDeclarationSchedule<'a> {
    pub(super) fn new(
        lanes: &'a DeclarationPassLanes,
        headers: &'a [Header],
        early_signatures: &'a EarlyConstFunctionSignatures,
    ) -> Result<Self, InfrastructureFailure> {
        let mut local_ids = FxHashMap::default();
        let mut states = Vec::new();
        if let Some(prerequisites) = &lanes.const_method_prerequisites {
            early_signatures.borrow_mut().declaration_schedule =
                Some(ConstSignatureDependencyContext {
                    prerequisites: Rc::clone(prerequisites),
                    active: Vec::new(),
                });
            for &id in &lanes.ordered {
                local_ids.insert(lanes.header(id, headers)?.declaration_path, id);
            }
            states.resize(lanes.ordered.len(), Status::Unseen);
        }
        Ok(Self {
            lanes,
            headers,
            roots: lanes.ordered.iter(),
            local_ids,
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
                Visit::Enter(id) => {
                    let header = self.lanes.header(id, self.headers)?;
                    match self.states[id.index()] {
                        Status::Complete => continue,
                        Status::Active => {
                            let mut diagnostic = project_config::circular_dependency(
                                header.declaration_path,
                                header.name_span,
                            );
                            for &(_, span) in ordering
                                .active
                                .iter()
                                .skip_while(|(path, _)| *path != header.declaration_path)
                                .skip(1)
                            {
                                diagnostic = diagnostic.with_label(
                                    span,
                                    Some(LabelDraftMessage::DependencyCycleParticipant),
                                );
                            }
                            return Err(diagnostic.into());
                        }
                        Status::Unseen => self.states[id.index()] = Status::Active,
                    }
                    ordering
                        .active
                        .push((header.declaration_path, header.name_span));
                    self.stack.push(Visit::Leave(id));
                    self.stack.push(Visit::Step(id, DeclarationStep::Resolve));
                    if let Some(prerequisites) = hard_edges.get(&header.declaration_path) {
                        self.require(prerequisites);
                    }
                }
                Visit::Step(id, step) => return Ok(Some((id, step))),
                Visit::Leave(id) => {
                    ordering.active.pop();
                    self.states[id.index()] = Status::Complete;
                }
            }
        }
        Ok(None)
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
        self.stack.extend(
            dependencies
                .iter()
                .rev()
                .filter_map(|path| self.local_ids.get(path).copied())
                .filter(|id| self.states[id.index()] != Status::Complete)
                .map(Visit::Enter),
        );
    }
}
