//! Declared bracket semantics retained beside a generic body's source tokens.

use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{
    GenericParameterId, GenericParameterListId, TypeId,
};
use crate::compiler_frontend::source::{LocalSpan, SourceSpan};
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// Spans belong to the retained donor token owner; element slots are declaration-relative.
/// Neither table carries a donor-local semantic type or expression identity.
#[derive(Debug, Default)]
pub(crate) struct GenericConstructionFacts {
    inferred_elements: FxHashMap<LocalSpan, usize>,
    contribution_roles: FxHashMap<LocalSpan, OrderedContributionRole>,
}

impl GenericConstructionFacts {
    pub(crate) fn is_empty(&self) -> bool {
        self.inferred_elements.is_empty() && self.contribution_roles.is_empty()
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
        arguments: Rc<[TypeId]>,
    },
}

impl GenericConstructionContext {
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
        arguments.get(index).copied().map(Some).ok_or_else(|| {
            invalid_generic_construction("inferred element slot is missing from substitutions")
        })
    }

    /// Whether the generic definition already accepted this body for every type argument.
    pub(crate) fn replays_checked_body(&self) -> bool {
        matches!(self, Self::Replay { .. })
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
