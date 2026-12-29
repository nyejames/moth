//! Per-module generated-function transaction.
//!
//! WHAT: the request state machine one module compilation runs to reach its local generated fixed
//!       point — request registration and deduplication against already published work, recursion
//!       detection, completed record storage and the final delta.
//! WHY:  reaching that fixed point is compiler semantics: it interleaves materialisation, HIR
//!       lowering, borrow analysis and summary convergence. The boundary store owns what happens
//!       afterwards. A transaction publishes nothing: a diagnosed module simply drops it.

use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::hir::reachability::HirModuleLinkFacts;
use crate::compiler_frontend::module_compilation::generated::artefacts::{
    CompletedGeneratedFunction, GeneratedFunctionDelta, GeneratedFunctionId,
    GeneratedFunctionSidecar,
};
use crate::compiler_frontend::module_compilation::generated::known::KnownGeneratedFunctions;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor;
use crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity;
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

/// Dense index of one request inside this transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct GeneratedRequestId(usize);

impl GeneratedRequestId {
    fn index(self) -> usize {
        self.0
    }
}

/// A call edge being visited, distinct from the first registration of its canonical key.
#[derive(Clone, Copy)]
pub(in crate::compiler_frontend::module_compilation) struct GeneratedRequestVisit {
    pub(super) id: GeneratedRequestId,
    pub(super) call_span: Option<SourceSpan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum GeneratedRequestState {
    Pending,
    Materialising,
    Complete,
}

struct GeneratedRequestRecord {
    identity: GeneratedFunctionIdentity,
    display_name: String,
    call_span: Option<(SourceSpan, FrozenIdentityHandle)>,
    state: GeneratedRequestState,
}

/// One generated request as authored by AST, carrying the call span diagnostics need.
#[derive(Clone, Debug)]
pub(crate) struct GeneratedRequestFacts<'requester> {
    pub(crate) identity: GeneratedFunctionIdentity,
    pub(crate) display_name: String,
    pub(crate) call_span: Option<(SourceSpan, &'requester FrozenIdentityHandle)>,
}

/// Result of attempting to enter one request during depth-first fixed-point materialisation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GeneratedRequestEntry {
    Materialise,
    Complete,
    Recursive,
}

/// A module-wide budget for concrete generated keys, shared by executable and proof requests.
pub(crate) struct GeneratedSpecializationWork {
    remaining: usize,
    largest_key: usize,
    projected: FxHashSet<GeneratedFunctionIdentity>,
}

impl Default for GeneratedSpecializationWork {
    fn default() -> Self {
        Self::new(65_536)
    }
}

impl GeneratedSpecializationWork {
    pub(super) fn new(remaining: usize) -> Self {
        Self {
            remaining,
            largest_key: 0,
            projected: FxHashSet::default(),
        }
    }

    pub(super) fn projection_allowance(&self) -> usize {
        // A key that would not fit the remainder may still be a duplicate of an earlier key.
        // At most one bounded candidate exists beyond the retained keys while testing equality.
        self.remaining.max(self.largest_key)
    }

    pub(super) fn retain(
        &mut self,
        identity: GeneratedFunctionIdentity,
        nodes: usize,
    ) -> Option<GeneratedFunctionIdentity> {
        if let Some(existing) = self.projected.get(&identity) {
            return Some(existing.clone());
        }
        self.remaining = self.remaining.checked_sub(nodes)?;
        self.largest_key = self.largest_key.max(nodes);
        self.projected.insert(identity.clone());
        Some(identity)
    }
}

/// Transactional request state for one module compilation.
///
/// Already published boundary summaries seed the transaction through an immutable view, while
/// newly produced sidecars stay local until the module has completed and its string IDs have been
/// merged.
pub(crate) struct GeneratedFunctionTransaction<'a> {
    known: KnownGeneratedFunctions<'a>,
    records: Vec<GeneratedRequestRecord>,
    ids_by_identity: FxHashMap<GeneratedFunctionIdentity, GeneratedRequestId>,
    completed_records: Vec<CompletedGeneratedFunction>,
    completed_by_identity: FxHashMap<GeneratedFunctionIdentity, GeneratedFunctionId>,
    /// Transient warnings keyed separately from warning-free sidecar payloads through convergence.
    completed_warnings: FxHashMap<GeneratedFunctionIdentity, DiagnosticBag>,
    pub(in crate::compiler_frontend::module_compilation) specialization_work:
        GeneratedSpecializationWork,
}

impl<'a> GeneratedFunctionTransaction<'a> {
    pub(crate) fn new(known: KnownGeneratedFunctions<'a>) -> Self {
        Self {
            known,
            records: Vec::new(),
            ids_by_identity: FxHashMap::default(),
            completed_records: Vec::new(),
            completed_by_identity: FxHashMap::default(),
            completed_warnings: FxHashMap::default(),
            specialization_work: GeneratedSpecializationWork::default(),
        }
    }

    /// Register newly emitted requests, skipping anything already published or completed here.
    pub(crate) fn register_requests<'requester>(
        &mut self,
        requests: impl IntoIterator<Item = GeneratedRequestFacts<'requester>>,
    ) -> Vec<GeneratedRequestId> {
        self.register_requests_with(requests, |id, _| id)
    }

    pub(super) fn register_requests_with<'requester, Visit>(
        &mut self,
        requests: impl IntoIterator<Item = GeneratedRequestFacts<'requester>>,
        visit: impl Fn(GeneratedRequestId, Option<SourceSpan>) -> Visit,
    ) -> Vec<Visit> {
        let mut requests = requests.into_iter().collect::<Vec<_>>();
        requests.sort_by(|left, right| left.identity.cmp(&right.identity));
        requests.dedup_by(|left, right| left.identity == right.identity);

        let mut visits = Vec::with_capacity(requests.len());
        for request in requests {
            if self.known.contains(&request.identity)
                || self.completed_by_identity.contains_key(&request.identity)
            {
                continue;
            }

            let call_span = request.call_span;
            let request_id = if let Some(request_id) = self.ids_by_identity.get(&request.identity) {
                *request_id
            } else {
                let request_id = GeneratedRequestId(self.records.len());
                self.ids_by_identity
                    .insert(request.identity.clone(), request_id);
                self.records.push(GeneratedRequestRecord {
                    identity: request.identity,
                    display_name: request.display_name,
                    call_span: call_span.map(|(span, owner)| (span, owner.clone())),
                    state: GeneratedRequestState::Pending,
                });
                request_id
            };
            visits.push(visit(request_id, call_span.map(|(span, _)| span)));
        }
        visits
    }

    /// The request registered here for one identity, absent when it was already published.
    pub(crate) fn request_id(
        &self,
        identity: &GeneratedFunctionIdentity,
    ) -> Option<GeneratedRequestId> {
        self.ids_by_identity.get(identity).copied()
    }

    pub(crate) fn identity(&self, request_id: GeneratedRequestId) -> &GeneratedFunctionIdentity {
        self.records
            .get(request_id.index())
            .map(|record| &record.identity)
            .unwrap_or_else(|| out_of_range(request_id))
    }

    /// The display facts one request owns for diagnostics.
    pub(crate) fn request_facts(
        &self,
        request_id: GeneratedRequestId,
    ) -> (&str, Option<(SourceSpan, &FrozenIdentityHandle)>) {
        self.records
            .get(request_id.index())
            .map(|record| {
                (
                    record.display_name.as_str(),
                    record
                        .call_span
                        .as_ref()
                        .map(|(span, owner)| (*span, owner)),
                )
            })
            .unwrap_or_else(|| out_of_range(request_id))
    }

    pub(crate) fn enter(&mut self, request_id: GeneratedRequestId) -> GeneratedRequestEntry {
        let record = self
            .records
            .get_mut(request_id.index())
            .unwrap_or_else(|| out_of_range(request_id));
        match record.state {
            GeneratedRequestState::Pending => {
                record.state = GeneratedRequestState::Materialising;
                GeneratedRequestEntry::Materialise
            }
            GeneratedRequestState::Materialising => GeneratedRequestEntry::Recursive,
            GeneratedRequestState::Complete => GeneratedRequestEntry::Complete,
        }
    }

    pub(crate) fn complete(
        &mut self,
        request_id: GeneratedRequestId,
        summary: PublicCallSummary,
        sidecar: GeneratedFunctionSidecar,
        warnings: DiagnosticBag,
    ) {
        let record = self
            .records
            .get_mut(request_id.index())
            .unwrap_or_else(|| out_of_range(request_id));
        if record.state != GeneratedRequestState::Materialising {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated request {:?} completed from an invalid transaction state",
                record.identity
            );
        }
        if sidecar.identity != record.identity {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated sidecar identity disagrees with its request"
            );
        }
        if self.completed_by_identity.contains_key(&record.identity) {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated request {:?} completed more than once",
                record.identity
            );
        }

        record.state = GeneratedRequestState::Complete;
        let identity = record.identity.clone();
        let generated_id = GeneratedFunctionId::new(self.completed_records.len());
        self.completed_by_identity
            .insert(identity.clone(), generated_id);
        self.completed_records.push(CompletedGeneratedFunction {
            identity: identity.clone(),
            summary,
            sidecar,
        });
        self.completed_warnings.insert(identity, warnings);
    }

    /// The current summary for one generated function, local first and then already published.
    pub(crate) fn summary(
        &self,
        identity: &GeneratedFunctionIdentity,
    ) -> Option<&PublicCallSummary> {
        self.completed_by_identity
            .get(identity)
            .and_then(|id| self.completed_records.get(id.index()))
            .map(|record| &record.summary)
            .or_else(|| self.known.summary(identity))
    }

    pub(super) fn known_functions(&self) -> KnownGeneratedFunctions<'a> {
        self.known
    }

    pub(super) fn ordered_descriptor(
        &self,
        identity: &GeneratedFunctionIdentity,
    ) -> Option<&Arc<OrderedDescriptor>> {
        self.summary_record(identity)?.ordered_descriptor()
    }

    pub(super) fn summary_record(
        &self,
        identity: &GeneratedFunctionIdentity,
    ) -> Option<&CompletedGeneratedFunction> {
        self.completed_record(identity)
            .or_else(|| self.known.record(identity))
    }

    fn completed_record(
        &self,
        identity: &GeneratedFunctionIdentity,
    ) -> Option<&CompletedGeneratedFunction> {
        self.completed_by_identity
            .get(identity)
            .and_then(|id| self.completed_records.get(id.index()))
    }

    pub(crate) fn completed_link_facts(
        &self,
    ) -> impl Iterator<Item = (&GeneratedFunctionIdentity, &HirModuleLinkFacts)> + '_ {
        self.completed_records.iter().map(|record| {
            (
                &record.identity,
                &record.sidecar.module.link_facts.functions,
            )
        })
    }

    /// Borrow one completed sidecar without taking mutable access.
    ///
    /// WHY: verification reads every completed sidecar's final HIR and source owner after phase B;
    ///      mutable access belongs only to the publication stages around it.
    pub(crate) fn sidecar(
        &self,
        identity: &GeneratedFunctionIdentity,
    ) -> &GeneratedFunctionSidecar {
        let record_id = self.completed_by_identity.get(identity).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated transaction cannot find sidecar {identity:?}"
            )
        });
        self.completed_records
            .get(record_id.index())
            .map(|record| &record.sidecar)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated transaction sidecar index for {identity:?} is out of range"
                )
            })
    }

    pub(crate) fn sidecar_mut(
        &mut self,
        identity: &GeneratedFunctionIdentity,
    ) -> &mut GeneratedFunctionSidecar {
        let record_id = self.completed_by_identity.get(identity).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated transaction cannot find sidecar {identity:?}"
            )
        });
        self.completed_records
            .get_mut(record_id.index())
            .map(|record| &mut record.sidecar)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated transaction sidecar index for {identity:?} is out of range"
                )
            })
    }
    pub(crate) fn sidecar_and_warnings_mut(
        &mut self,
        identity: &GeneratedFunctionIdentity,
    ) -> (&mut GeneratedFunctionSidecar, &mut DiagnosticBag) {
        let record_id = self.completed_by_identity.get(identity).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated transaction cannot find sidecar {identity:?}"
            )
        });
        let sidecar = &mut self
            .completed_records
            .get_mut(record_id.index())
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated transaction sidecar index for {identity:?} is out of range"
                )
            })
            .sidecar;
        let warnings = self
            .completed_warnings
            .get_mut(identity)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated transaction cannot find warnings for sidecar {identity:?}"
                )
            });
        (sidecar, warnings)
    }

    pub(super) fn summary_mut(
        &mut self,
        identity: &GeneratedFunctionIdentity,
    ) -> &mut PublicCallSummary {
        let record_id = self.completed_by_identity.get(identity).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated transaction cannot update unknown completed request {identity:?}"
            )
        });
        self.completed_records
            .get_mut(record_id.index())
            .map(|record| &mut record.summary)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated transaction summary index for {identity:?} is out of range"
                )
            })
    }

    /// Reset the authoritative unpublished roots before callers read final-graph inputs.
    pub(super) fn reset_graph_payloads<'identity>(
        &mut self,
        dirty_roots: impl IntoIterator<Item = &'identity GeneratedFunctionIdentity>,
    ) {
        for identity in dirty_roots {
            self.summary_mut(identity).reset_graph_payload();
        }
    }

    /// Retain only completed sidecars reachable from the final executable call graph.
    ///
    /// The request and completion IDs are transaction-local, so they are rebuilt together after
    /// convergence has validated every materialised body and unreachable handler work is removed.
    pub(crate) fn retain_reachable_sidecars(
        &mut self,
        reachable: &FxHashSet<GeneratedFunctionIdentity>,
    ) {
        if let Some(record) = self
            .records
            .iter()
            .find(|record| record.state != GeneratedRequestState::Complete)
        {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated transaction stopped before request {:?} completed",
                record.identity
            );
        }
        if self.records.len() != self.completed_records.len() {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated transaction request and sidecar records disagree after convergence"
            );
        }
        self.completed_records
            .retain(|record| reachable.contains(&record.identity));
        self.completed_warnings
            .retain(|identity, _| reachable.contains(identity));
        self.completed_by_identity = self
            .completed_records
            .iter()
            .enumerate()
            .map(|(index, record)| (record.identity.clone(), GeneratedFunctionId::new(index)))
            .collect();
        self.records
            .retain(|record| reachable.contains(&record.identity));
        self.ids_by_identity = self
            .records
            .iter()
            .enumerate()
            .map(|(index, record)| (record.identity.clone(), GeneratedRequestId(index)))
            .collect();
    }

    pub(crate) fn finish(mut self) -> (GeneratedFunctionDelta, Vec<DiagnosticBag>) {
        if let Some(record) = self
            .records
            .iter()
            .find(|record| record.state != GeneratedRequestState::Complete)
        {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated transaction stopped before request {:?} completed",
                record.identity
            );
        }
        if self
            .completed_records
            .iter()
            .any(|record| !record.sidecar.module.executable.hir.expressions.is_frozen())
        {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated transaction cannot publish a growing HIR expression store"
            );
        }
        let mut warnings = Vec::with_capacity(self.completed_records.len());
        for record in &self.completed_records {
            let Some(record_warnings) = self.completed_warnings.remove(&record.identity) else {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated transaction cannot find warnings for completed sidecar {:?}",
                    record.identity
                );
            };
            warnings.push(record_warnings);
        }
        if !self.completed_warnings.is_empty() {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated transaction retained warnings without completed sidecars"
            );
        }
        (
            GeneratedFunctionDelta::from_records(self.completed_records),
            warnings,
        )
    }
}

fn out_of_range(request_id: GeneratedRequestId) -> ! {
    crate::compiler_bug!(
        CompilerStage::ProjectBuildAssembly,
        "Generated transaction received out-of-range request id {}",
        request_id.index()
    )
}

#[cfg(test)]
#[path = "tests/transaction_tests.rs"]
mod tests;
