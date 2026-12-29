//! Semantic choices and reported warning sites retained beside a checked generic body's tokens.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::receiver_methods::TemplateCall;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{
    GenericParameterId, GenericParameterListId, TypeId,
};
use crate::compiler_frontend::source::{LocalSpan, SourceSpan};
use crate::compiler_frontend::traits::ids::{TraitId, TraitRequirementId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// The declared parameter and bound supplying a symbolic member call or hidden cast call.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BoundMethodSlot {
    pub(crate) parameter: usize,
    pub(crate) bound: usize,
}

impl BoundMethodSlot {
    /// Validation uses this module's exact requirement, including for core traits which
    /// share a synthetic path. Only the declaration-relative slots survive replay.
    pub(crate) fn record(
        self,
        context: &ScopeContext,
        span: Option<SourceSpan>,
        trait_id: TraitId,
        requirement: TraitRequirementId,
    ) {
        let Some(span) = span else { return };
        if let Some(GenericConstructionContext::Record { facts, .. }) =
            &context.generic_construction
        {
            facts.borrow_mut().bound_methods.insert(span.local(), self);
        }
        context.receiver_methods.template_calls.borrow_mut().insert(
            span,
            TemplateCall::BoundMethod {
                parameter: self.parameter,
                trait_id,
                requirement,
            },
        );
    }
}

/// Spans belong to the retained donor token owner. Slots are declaration-relative and carry no
/// donor-local semantic identity.
#[derive(Debug, Default)]
pub(crate) struct GenericConstructionFacts {
    inferred_elements: FxHashMap<LocalSpan, usize>,
    contribution_roles: FxHashMap<LocalSpan, OrderedContributionRole>,
    bound_methods: FxHashMap<LocalSpan, BoundMethodSlot>,
    warned_unreachable_match_arms: FxHashSet<LocalSpan>,
}

impl GenericConstructionFacts {
    pub(crate) fn is_empty(&self) -> bool {
        !self.has_construction_choices() && self.warned_unreachable_match_arms.is_empty()
    }

    fn has_construction_choices(&self) -> bool {
        !self.inferred_elements.is_empty()
            || !self.contribution_roles.is_empty()
            || !self.bound_methods.is_empty()
    }
}

#[derive(Clone, Debug)]
pub(crate) enum GenericConstructionContext {
    Record {
        facts: Rc<RefCell<GenericConstructionFacts>>,
        parameters: GenericParameterListId,
    },
    Replay {
        facts: Arc<GenericConstructionFacts>,
        arguments: Option<Rc<[TypeId]>>,
    },
}

impl GenericConstructionContext {
    pub(crate) fn replay(facts: &Arc<GenericConstructionFacts>, arguments: &[TypeId]) -> Self {
        Self::Replay {
            facts: Arc::clone(facts),
            arguments: (!facts.inferred_elements.is_empty()).then(|| Rc::from(arguments)),
        }
    }

    pub(crate) fn record_inferred_element(
        &self,
        span: SourceSpan,
        parameter: GenericParameterId,
        environment: &TypeEnvironment,
    ) -> Result<(), InfrastructureFailure> {
        let Self::Record { facts, parameters } = self else {
            return Err(invalid_generic_construction(
                "replay tried to infer a receiver",
            ));
        };
        let index = environment
            .generic_parameters(*parameters)
            .and_then(|list| {
                list.parameters
                    .iter()
                    .position(|entry| entry.id == parameter)
            })
            .ok_or_else(|| {
                invalid_generic_construction("inferred element is not a declared parameter")
            })?;
        facts
            .borrow_mut()
            .inferred_elements
            .insert(span.local(), index);
        Ok(())
    }

    pub(crate) fn inferred_element(
        &self,
        span: SourceSpan,
    ) -> Result<Option<TypeId>, InfrastructureFailure> {
        let Self::Replay { facts, arguments } = self else {
            return Ok(None);
        };
        let Some(&index) = facts.inferred_elements.get(&span.local()) else {
            return Ok(None);
        };
        arguments
            .as_deref()
            .and_then(|arguments| arguments.get(index))
            .copied()
            .map(Some)
            .ok_or_else(|| {
                invalid_generic_construction("inferred element slot is missing from substitutions")
            })
    }

    /// Whether replay carries checked construction choices, rather than just warning sites.
    pub(crate) fn replays_checked_body(&self) -> bool {
        matches!(self, Self::Replay { facts, .. } if facts.has_construction_choices())
    }

    /// Validation reports authored unreachable arms even when the body is never instantiated.
    /// Replay can report newly unreachable arms, such as literals that round to the same value.
    pub(crate) fn should_report_unreachable_match_arm(&self, span: SourceSpan) -> bool {
        let site = span.local();
        match self {
            Self::Record { facts, .. } => {
                facts
                    .borrow_mut()
                    .warned_unreachable_match_arms
                    .insert(site);
                true
            }
            Self::Replay { facts, .. } => !facts.warned_unreachable_match_arms.contains(&site),
        }
    }

    pub(crate) fn retained_role(
        &self,
        span: Option<SourceSpan>,
    ) -> Option<OrderedContributionRole> {
        let Self::Replay { facts, .. } = self else {
            return None;
        };
        facts.contribution_roles.get(&span?.local()).copied()
    }

    pub(crate) fn retained_bound_method(
        &self,
        span: Option<SourceSpan>,
    ) -> Option<BoundMethodSlot> {
        let Self::Replay { facts, .. } = self else {
            return None;
        };
        facts.bound_methods.get(&span?.local()).copied()
    }

    pub(crate) fn record_role(&self, span: Option<SourceSpan>, role: OrderedContributionRole) {
        if let (Self::Record { facts, .. }, Some(span)) = (self, span) {
            facts
                .borrow_mut()
                .contribution_roles
                .insert(span.local(), role);
        }
    }
}

fn invalid_generic_construction(message: &str) -> InfrastructureFailure {
    InfrastructureFailure::internal(CompilerStage::GenericMaterialisation, message.to_owned())
}
