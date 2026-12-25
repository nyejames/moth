//! Call-target semantic resolution for borrow transfer.
//!
//! WHAT: maps HIR call targets to per-argument effects and result alias behavior.
//! WHY: external package access policy and user-function signature summaries are normalized once
//! here so statement transfer can stay focused on state transitions.

use super::{
    BorrowDiagnostics, ExternalPackageRegistry, FunctionId, FxHashMap, GeneratedFunctionIdentity,
    ModulePrivateExecutableIdentity, OriginFunctionId, PublicCallSummary,
};
use crate::compiler_frontend::analysis::borrow_checker::{BorrowCheckError, BorrowChecker};
use crate::compiler_frontend::external_packages::{
    CallTarget, CallbackContractId, ExternalAccessKind, ExternalFunctionDef, ExternalReturnAlias,
    ExternalReturnSlot,
};
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallParameterAccess,
};

use super::BorrowTransferContext;

pub(super) struct CallSemantics<'a> {
    call: BorrowedCall<'a>,
    arg_len: usize,
}

impl<'a> CallSemantics<'a> {
    pub(super) fn arg_effects(&self) -> impl ExactSizeIterator<Item = ArgEffect> + '_ {
        let call = self.call;
        (0..self.arg_len).map(move |index| call.arg_effect(index))
    }

    pub(super) fn arg_effect(&self, index: usize) -> ArgEffect {
        self.call.arg_effect(index)
    }

    pub(super) fn returns(&self) -> CallReturns<'a> {
        self.call.returns()
    }

    pub(super) fn user_summary(&self) -> Option<&'a PublicCallSummary> {
        match self.call {
            BorrowedCall::User(summary) => Some(summary),
            BorrowedCall::Host(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(in super::super) enum CallReturns<'a> {
    Summary(&'a FunctionReturnAliasSummary),
    External(&'a [ExternalReturnSlot]),
    Fresh,
}

/// Per-argument effect contract consumed by transfer.
///
/// Why this exists:
/// `~` call parameters are not always plain mutable borrows. They can either
/// remain a borrow or receive optional transfer responsibility based on last-use facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ArgEffect {
    SharedBorrow,
    MutableBorrow,
    MayConsumeShared,
    MayConsumeMutable,
}

impl ArgEffect {
    pub(super) fn may_write(self) -> bool {
        matches!(self, Self::MutableBorrow | Self::MayConsumeMutable)
    }
}

pub(super) fn resolve_call_semantics<'a>(
    context: &BorrowTransferContext<'a>,
    target: &CallTarget,
    arg_len: usize,
) -> Result<CallSemantics<'a>, BorrowCheckError> {
    let call = CallSignatures {
        registry: context.external_package_registry,
        local: context.public_call_summaries,
        imported: context.imported_call_summaries,
        callbacks: context.callback_call_summaries,
        private: context.module_private_call_summaries,
        generated: context.generated_call_summaries,
    }
    .resolve(target, arg_len, &context.diagnostics)?;
    Ok(CallSemantics { call, arg_len })
}

pub(in super::super) struct CallSignatures<'a> {
    registry: &'a ExternalPackageRegistry,
    local: &'a FxHashMap<FunctionId, PublicCallSummary>,
    imported: &'a FxHashMap<OriginFunctionId, PublicCallSummary>,
    callbacks: &'a FxHashMap<CallbackContractId, PublicCallSummary>,
    private: &'a FxHashMap<ModulePrivateExecutableIdentity, PublicCallSummary>,
    generated: &'a FxHashMap<GeneratedFunctionIdentity, PublicCallSummary>,
}

impl BorrowChecker<'_> {
    pub(in super::super) fn call_signatures(&self) -> CallSignatures<'_> {
        CallSignatures {
            registry: self.external_package_registry,
            local: &self.public_call_summaries,
            imported: &self.module.imported_call_summaries,
            callbacks: &self.module.callback_call_summaries,
            private: &self.module.module_private_call_summaries,
            generated: &self.module.generated_call_summaries,
        }
    }
}

#[derive(Clone, Copy)]
pub(in super::super) enum BorrowedCall<'a> {
    Host(&'a ExternalFunctionDef),
    User(&'a PublicCallSummary),
}

impl<'a> CallSignatures<'a> {
    pub(in super::super) fn summary(&self, target: &CallTarget) -> Option<&'a PublicCallSummary> {
        match target {
            CallTarget::Local(id) => self.local.get(id),
            CallTarget::CrossModule(origin) => self.imported.get(origin),
            CallTarget::ModulePrivate(identity) => self.private.get(identity),
            CallTarget::Generated(identity) => self.generated.get(identity.as_ref()),
            CallTarget::Callback(contract) => self.callbacks.get(contract),
            CallTarget::External(_) => None,
        }
    }

    pub(in super::super) fn resolve(
        &self,
        target: &CallTarget,
        arg_len: usize,
        diagnostics: &BorrowDiagnostics<'_>,
    ) -> Result<BorrowedCall<'a>, BorrowCheckError> {
        if let CallTarget::External(id) = target {
            let host = self.registry.get_function_by_id(*id).ok_or_else(|| {
                diagnostics.internal_error(format!(
                    "Borrow checker could not resolve host call target '{}'",
                    id.name(),
                ))
            })?;
            if host.parameters.len() != arg_len {
                return Err(diagnostics.internal_error(format!(
                    "Borrow checker found argument count mismatch for host function '{}': expected {}, got {}",
                    host.name, host.parameters.len(), arg_len,
                )));
            }
            for slot in host.hir_return_sources() {
                if let ExternalReturnAlias::AliasArgs(indices) = &slot.alias
                    && let Some(index) = indices.iter().find(|&&index| index >= arg_len)
                {
                    return Err(diagnostics.internal_error(format!(
                        "Borrow checker found out-of-range return-alias index {} for {} with {} argument(s)",
                        index, host.name, arg_len,
                    )));
                }
            }
            return Ok(BorrowedCall::Host(host));
        }
        let summary = self.summary(target).ok_or_else(|| {
            diagnostics.internal_error(format!(
                "Borrow checker is missing the public call summary for {target:?}"
            ))
        })?;
        if summary.parameters.len() != arg_len {
            return Err(diagnostics.internal_error(format!(
                "Borrow checker found argument count mismatch for {target:?}: expected {}, got {}",
                summary.parameters.len(),
                arg_len,
            )));
        }
        Ok(BorrowedCall::User(summary))
    }
}

impl<'a> BorrowedCall<'a> {
    fn arg_effect(self, index: usize) -> ArgEffect {
        match self {
            Self::Host(host) => match host.parameters[index].access_kind {
                ExternalAccessKind::Shared => ArgEffect::SharedBorrow,
                ExternalAccessKind::Mutable => ArgEffect::MutableBorrow,
            },
            Self::User(summary) => match summary.parameters[index].access {
                PublicCallParameterAccess::Shared => ArgEffect::MayConsumeShared,
                PublicCallParameterAccess::Mutable => ArgEffect::MayConsumeMutable,
            },
        }
    }

    pub(in super::super) fn is_mutable(self, index: usize) -> bool {
        self.arg_effect(index).may_write()
    }

    pub(in super::super) fn returns(self) -> CallReturns<'a> {
        match self {
            Self::Host(host) => CallReturns::External(host.hir_return_sources()),
            Self::User(summary) => CallReturns::Summary(&summary.return_alias),
        }
    }
}
