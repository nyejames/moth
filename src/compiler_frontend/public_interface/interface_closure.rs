//! Recursive semantic closure for completed public interfaces.
//!
//! WHAT: starts from one module's export bindings, joins provider-owned re-export origins to
//! immutable completed interfaces and retains every declaration, callable summary, canonical
//! type and trait reachable from that surface.
//! WHY: consumers bind from one provider interface only. A facade must carry the closed semantic
//! facts behind its aliases instead of forcing consumers to reopen transitive providers. Closure
//! runs against one transient combined index over every completed interface and a
//! declaration work queue, so it never scans every provider for each selected fact.

use super::model::OrderedCallDescriptorRecord;
use super::model::{
    ConcreteCallSummaryRecord, LocalPublicInterface, PublicCallableReturnContract,
    PublicCustomSemantics, PublicDeclarationRecord, PublicDeclarationSemantics,
    PublicFunctionCategory, PublicFunctionSemantics, PublicGenericParameterSurface,
    PublicInterfaceDraft, PublicParameterTypeSlot, PublicReceiverMethodCategory,
    PublicReceiverMethodSemantics, PublicSemanticInterface, PublicTraitSemantics,
};
use super::{ProviderInterfaceId, SourceProviderDependencySet};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTraitIdentity, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::semantic_identity::{OriginDeclarationId, OriginFunctionId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::sync::Arc;

impl PublicSemanticInterface {
    /// Close one completed local surface over the immutable interfaces selected by Stage 0.
    pub(crate) fn close_from_local(
        local: LocalPublicInterface,
        provider_dependencies: &SourceProviderDependencySet<'_>,
        external_registry: &ExternalPackageRegistry,
    ) -> Result<Self, InfrastructureFailure> {
        let LocalPublicInterface {
            draft,
            concrete_call_summaries,
            ordered_call_descriptors,
        } = local;
        let PublicInterfaceDraft {
            module_origin,
            export_bindings,
            export_diagnostic_provenance,
            binding_exports,
            declarations,
        } = draft;

        let mut direct = Self {
            module_origin,
            export_bindings,
            export_diagnostic_provenance,
            binding_exports,
            declarations,
            concrete_call_summaries,
            ordered_call_descriptors,
        };
        // Direct ordered rows must own their exact authority now; only genuinely
        // absent provider layouts can wait for the closed publication check.
        direct.validate_closure_input()?;

        let mut providers: Vec<(ProviderInterfaceId, &PublicSemanticInterface)> =
            provider_dependencies.providers().collect();
        providers.sort_by(|left, right| left.1.module_origin.cmp(&right.1.module_origin));
        // Collapse repeated references to one completed interface by its exact provider ID.
        // Provider registration already collapses or rejects equal-origin interfaces.
        providers.dedup_by(|left, right| left.0 == right.0);

        let mut closure = InterfaceClosure::new(&direct, providers);
        for binding in &direct.export_bindings {
            closure.work.enqueue_declaration(binding.origin().clone());
        }
        closure.compute()?;
        let (declarations, concrete_call_summaries, ordered_call_descriptors) =
            closure.into_selection().materialize(&mut direct)?;

        let interface = Self {
            module_origin: direct.module_origin,
            export_bindings: direct.export_bindings,
            export_diagnostic_provenance: direct.export_diagnostic_provenance,
            binding_exports: direct.binding_exports,
            declarations,
            concrete_call_summaries,
            ordered_call_descriptors,
        };
        interface.validate_for_publication()?;
        interface.validate_binding_targets(external_registry)?;
        Ok(interface)
    }
}

/// The closed fact vectors produced by one interface closure.
type ClosedInterfaceRecords = (
    Vec<PublicDeclarationRecord>,
    Vec<ConcreteCallSummaryRecord>,
    Vec<OrderedCallDescriptorRecord>,
);

/// Index position of one record inside one source interface.
///
/// `source` is 0 for the direct interface and `provider_index + 1` for each provider.
#[derive(Clone, Copy, Debug)]
struct RecordRef {
    source: usize,
    record: usize,
}

/// Immutable indexed lookup state shared by the closure work queue.
///
/// Combined origin and identity maps are built once over the direct interface and every unique
/// provider. Agreement checks stay O(k) for the few interfaces that publish the same key, and
/// every record access goes straight through the retained source vector index without a second
/// map lookup. Keeping the state separate from the mutable queues lets closure steps borrow
/// records from the state while enqueuing new work.
struct ClosureIndex<'direct, 'provider> {
    direct: &'direct PublicSemanticInterface,
    providers: Vec<&'provider PublicSemanticInterface>,
    declarations_by_origin: FxHashMap<OriginDeclarationId, Vec<RecordRef>>,
    summaries_by_origin: FxHashMap<OriginFunctionId, Vec<RecordRef>>,
}

impl<'direct, 'provider> ClosureIndex<'direct, 'provider> {
    fn new(
        direct: &'direct PublicSemanticInterface,
        providers: &[(ProviderInterfaceId, &'provider PublicSemanticInterface)],
    ) -> Self {
        let providers = providers
            .iter()
            .map(|(_, provider)| *provider)
            .collect::<Vec<_>>();

        let mut declarations_by_origin: FxHashMap<OriginDeclarationId, Vec<RecordRef>> =
            FxHashMap::default();
        let mut summaries_by_origin: FxHashMap<OriginFunctionId, Vec<RecordRef>> =
            FxHashMap::default();

        for (record, declaration) in direct.declarations.iter().enumerate() {
            declarations_by_origin
                .entry(declaration.origin.clone())
                .or_default()
                .push(RecordRef { source: 0, record });
        }
        for (record, summary) in direct.concrete_call_summaries.iter().enumerate() {
            summaries_by_origin
                .entry(summary.origin.clone())
                .or_default()
                .push(RecordRef { source: 0, record });
        }

        for (source, interface) in providers.iter().enumerate() {
            let source = source + 1;
            for (record, declaration) in interface.declarations.iter().enumerate() {
                declarations_by_origin
                    .entry(declaration.origin.clone())
                    .or_default()
                    .push(RecordRef { source, record });
            }
            for (record, summary) in interface.concrete_call_summaries.iter().enumerate() {
                summaries_by_origin
                    .entry(summary.origin.clone())
                    .or_default()
                    .push(RecordRef { source, record });
            }
        }

        Self {
            direct,
            providers,
            declarations_by_origin,
            summaries_by_origin,
        }
    }

    fn declaration_at(
        &self,
        reference: RecordRef,
    ) -> Result<&PublicDeclarationRecord, InfrastructureFailure> {
        let interface = if reference.source == 0 {
            Some(self.direct)
        } else {
            self.providers.get(reference.source - 1).copied()
        }
        .ok_or_else(|| {
            closure_error(format!(
                "closure index references missing source interface {}",
                reference.source
            ))
        })?;
        interface.declarations.get(reference.record).ok_or_else(|| {
            closure_error(format!(
                "closure index references missing declaration row {} in source {}",
                reference.record, reference.source
            ))
        })
    }

    fn summary_at(
        &self,
        reference: RecordRef,
    ) -> Result<&PublicCallSummary, InfrastructureFailure> {
        let interface = if reference.source == 0 {
            Some(self.direct)
        } else {
            self.providers.get(reference.source - 1).copied()
        }
        .ok_or_else(|| {
            closure_error(format!(
                "closure index references missing source interface {}",
                reference.source
            ))
        })?;
        interface
            .concrete_call_summaries
            .get(reference.record)
            .map(|record| &record.summary)
            .ok_or_else(|| {
                closure_error(format!(
                    "closure index references missing summary row {} in source {}",
                    reference.record, reference.source
                ))
            })
    }

    /// Find one declaration record across the direct interface and providers.
    ///
    /// All publishers of one origin must agree; the record is borrowed through the exact source
    /// vector index and moved or cloned once at finalization.
    fn find_declaration(
        &self,
        origin: &OriginDeclarationId,
    ) -> Result<&PublicDeclarationRecord, InfrastructureFailure> {
        let references = self.declarations_by_origin.get(origin).ok_or_else(|| {
            closure_error(format!(
                "reachable declaration origin {:?} is absent from the local and completed provider interfaces",
                origin
            ))
        })?;
        let first_record = self.declaration_at(references[0])?;

        for reference in &references[1..] {
            let candidate = self.declaration_at(*reference)?;
            if first_record != candidate {
                return Err(closure_error(format!(
                    "provider interfaces disagree on declaration origin {:?}",
                    origin
                )));
            }
        }

        Ok(first_record)
    }

    /// Validate that every interface publishing one concrete summary agrees on it.
    fn validate_summary_agreement(
        &self,
        origin: &OriginFunctionId,
    ) -> Result<(), InfrastructureFailure> {
        let references = self.summaries_by_origin.get(origin).ok_or_else(|| {
            closure_error(format!(
                "reachable concrete callable {:?} has no completed call summary",
                origin
            ))
        })?;
        let first = self.summary_at(references[0])?;
        let authority = |reference: RecordRef| {
            let source = if reference.source == 0 {
                self.direct
            } else {
                self.providers[reference.source - 1]
            };
            source.ordered_call_descriptor(origin)
        };
        let first_authority = authority(references[0]);

        for reference in &references[1..] {
            let candidate = self.summary_at(*reference)?;
            let same_authority = match (first_authority, authority(*reference)) {
                (None, None) => true,
                (Some(first), Some(candidate)) => Arc::ptr_eq(first, candidate),
                _ => false,
            };
            if first != candidate || !same_authority {
                return Err(closure_error(format!(
                    "provider interfaces disagree on concrete call summary {:?}",
                    origin
                )));
            }
        }

        Ok(())
    }
}

/// Publication and replay need complete representation records. A facade's callable surface
/// instead follows types that consumers can reach without inspecting private storage.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClosureReachability {
    Representation,
    Source,
}

/// Mutable closure queue and selection sets.
///
/// Kept separate from [`ClosureIndex`] so dependency walking can borrow records from the state
/// while enqueueing new declarations. The selection sets prevent processing a declaration or
/// checking a callable summary more than once.
struct ClosureWork {
    pending: VecDeque<OriginDeclarationId>,
    selected_declarations: FxHashSet<OriginDeclarationId>,
    selected_summaries: FxHashSet<OriginFunctionId>,
}

impl ClosureWork {
    fn new() -> Self {
        Self {
            pending: VecDeque::new(),
            selected_declarations: FxHashSet::default(),
            selected_summaries: FxHashSet::default(),
        }
    }

    fn enqueue_declaration(&mut self, origin: OriginDeclarationId) {
        if self.selected_declarations.insert(origin.clone()) {
            self.pending.push_back(origin);
        }
    }

    fn copy_callable_summaries(
        &mut self,
        state: &ClosureIndex<'_, '_>,
        declaration: &PublicDeclarationRecord,
    ) -> Result<(), InfrastructureFailure> {
        let mut callable_origins = Vec::new();
        collect_concrete_callable_origins(declaration, &mut callable_origins);

        for origin in callable_origins {
            if self.selected_summaries.insert(origin.clone()) {
                state.validate_summary_agreement(&origin)?;
            }
        }

        Ok(())
    }

    fn enqueue_declaration_dependencies(
        &mut self,
        declaration: &PublicDeclarationRecord,
        reachability: ClosureReachability,
    ) {
        match &declaration.semantics {
            PublicDeclarationSemantics::Function(function) => {
                self.enqueue_function_dependencies(function, reachability)
            }
            PublicDeclarationSemantics::Custom(custom) => {
                self.enqueue_custom_dependencies(custom, reachability)
            }
            PublicDeclarationSemantics::TransparentAlias(alias) => {
                self.enqueue_type(&alias.target_type_identity)
            }
            PublicDeclarationSemantics::Constant(constant) => {
                self.enqueue_type(&constant.type_identity);
                if reachability == ClosureReachability::Representation {
                    self.enqueue_folded_value(&constant.folded_value);
                }
            }
            PublicDeclarationSemantics::Trait(trait_semantics) => {
                self.enqueue_trait_dependencies(trait_semantics)
            }
        }
    }

    fn enqueue_function_dependencies(
        &mut self,
        function: &PublicFunctionSemantics,
        reachability: ClosureReachability,
    ) {
        self.enqueue_callable_dependencies(
            &function.parameters,
            &function.return_contract,
            reachability,
        );
        if let PublicFunctionCategory::GenericTemplate(template) = &function.category {
            self.enqueue_generic_parameters(&template.generic_parameters);
        }
    }

    fn enqueue_custom_dependencies(
        &mut self,
        custom: &PublicCustomSemantics,
        reachability: ClosureReachability,
    ) {
        self.enqueue_generic_parameters(&custom.generic_parameters);
        for field in custom.fields.iter().chain(
            custom
                .variants
                .iter()
                .flat_map(|variant| variant.payload_fields.iter()),
        ) {
            if reachability == ClosureReachability::Source && field.private {
                continue;
            }
            self.enqueue_type(&field.type_identity);
            if reachability == ClosureReachability::Representation
                && let Some(default) = &field.folded_default
            {
                self.enqueue_folded_value(default);
            }
        }
        for method in &custom.receiver_methods {
            self.enqueue_callable_dependencies(
                &method.parameters,
                &method.return_contract,
                reachability,
            );
            if let PublicReceiverMethodCategory::GenericTemplate(descriptor) = &method.category {
                self.enqueue_generic_parameters(&descriptor.generic_parameters);
            }
        }
    }

    fn enqueue_callable_dependencies(
        &mut self,
        parameters: &[PublicParameterTypeSlot],
        return_contract: &PublicCallableReturnContract,
        reachability: ClosureReachability,
    ) {
        for parameter in parameters {
            match reachability {
                ClosureReachability::Representation => parameter
                    .visit_type_identities(&mut |identity| self.enqueue_canonical_type(identity)),
                ClosureReachability::Source => self.enqueue_type(&parameter.type_identity),
            }
        }
        if let PublicCallableReturnContract::Returns { success, error } = return_contract {
            for return_slot in success {
                self.enqueue_type(&return_slot.type_identity);
            }
            if let Some(error_return) = error {
                self.enqueue_type(error_return);
            }
        }
    }

    fn enqueue_trait_dependencies(&mut self, trait_semantics: &PublicTraitSemantics) {
        trait_semantics.visit_concrete_type_identities(&mut |identity| self.enqueue_type(identity));
    }

    // A trait limit brings its requirements even when the facade does not bind its name.
    fn enqueue_generic_parameters(&mut self, parameters: &[PublicGenericParameterSurface]) {
        for parameter in parameters {
            for identity in parameter.limit.traits() {
                self.enqueue_trait(identity);
            }
        }
    }

    fn enqueue_type(&mut self, identity: &CanonicalTypeIdentity) {
        identity.visit(&mut |nested| self.enqueue_canonical_type(nested));
    }

    /// Select one visited canonical identity without recursing into its children.
    ///
    /// [`CanonicalTypeIdentity::visit`] and [`PublicFoldedValue::visit_type_identities`] own
    /// recursion. Keeping this callback non-recursive prevents folded values from walking a
    /// canonical identity subtree once for each enclosing visitor and once again here.
    fn enqueue_canonical_type(&mut self, identity: &CanonicalTypeIdentity) {
        match identity {
            CanonicalTypeIdentity::SourceNominal(origin) => {
                self.enqueue_declaration(OriginDeclarationId::Type(origin.clone()));
            }
            CanonicalTypeIdentity::GenericInstance { base, .. } => {
                self.enqueue_declaration(OriginDeclarationId::Type(base.clone()));
            }
            CanonicalTypeIdentity::Builtin(_)
            | CanonicalTypeIdentity::ModulePrivateNominal(_)
            | CanonicalTypeIdentity::ModulePrivateGenericInstance { .. }
            | CanonicalTypeIdentity::ExternalOpaque(_)
            | CanonicalTypeIdentity::Collection { .. }
            | CanonicalTypeIdentity::OrderedMap { .. }
            | CanonicalTypeIdentity::Option(_)
            | CanonicalTypeIdentity::Function(_)
            | CanonicalTypeIdentity::GenericParameter(_) => {}
        }
    }

    fn enqueue_trait(&mut self, identity: &CanonicalTraitIdentity) {
        if let CanonicalTraitIdentity::Source(origin) = identity {
            self.enqueue_declaration(OriginDeclarationId::Trait(origin.clone()));
        }
    }

    fn enqueue_folded_value(&mut self, value: &PublicFoldedValue) {
        value.visit_type_identities(&mut |identity| self.enqueue_canonical_type(identity));
    }
}

impl PublicSemanticInterface {
    /// Visit declarations reachable through this facade's source contracts, bindings first.
    ///
    /// A factory can expose a receiver without binding its type name. Conversely, a private
    /// field or a folded payload can retain another facade's selected methods without exposing
    /// a value of that type to consumers.
    pub(crate) fn visit_exposed_declarations<'a>(
        &'a self,
        mut visit: impl FnMut(&'a PublicDeclarationRecord) -> Result<(), InfrastructureFailure>,
    ) -> Result<(), InfrastructureFailure> {
        let mut work = ClosureWork::new();
        for binding in &self.export_bindings {
            work.enqueue_declaration(binding.origin().clone());
        }
        while let Some(origin) = work.pending.pop_front() {
            let declaration = self.declaration(&origin).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!(
                        "source-reachable origin {origin:?} has no matching public declaration"
                    ),
                )
            })?;
            visit(declaration)?;
            work.enqueue_declaration_dependencies(declaration, ClosureReachability::Source);
            // Projection reserves one row per template even without source spans.
            // Ordinary constants need no second walk of their folded graph.
            if let PublicDeclarationSemantics::Constant(constant) = &declaration.semantics
                && !constant.template_sites.is_empty()
            {
                self.enqueue_template_contracts(
                    &mut work,
                    &constant.type_identity,
                    &constant.folded_value,
                );
            }
        }
        Ok(())
    }

    /// A stored wrapper's String type omits the slot types callers must supply. Look
    /// through exposed values only, using the same slot contracts as source validation.
    fn enqueue_template_contracts(
        &self,
        work: &mut ClosureWork,
        ty: &CanonicalTypeIdentity,
        root: &PublicFoldedValue,
    ) {
        use PublicFoldedValue as Value;
        let mut definitions = None;
        let mut visited = FxHashSet::default();
        let mut pending = Vec::new();
        let mut next = Some((ty, root));
        while let Some((ty, value)) = next.take().or_else(|| pending.pop()) {
            match value {
                Value::ConstTemplate { template, .. } => {
                    template.find_contract_type(|identity| {
                        work.enqueue_type(identity);
                        None::<()>
                    });
                }
                Value::Record(fields) | Value::Choice { fields, .. } => {
                    let (CanonicalTypeIdentity::SourceNominal(base)
                    | CanonicalTypeIdentity::GenericInstance { base, .. }) = ty
                    else {
                        continue;
                    };
                    let Some(PublicDeclarationRecord {
                        semantics: PublicDeclarationSemantics::Custom(custom),
                        ..
                    }) = self.declaration(&OriginDeclarationId::Type(base.clone()))
                    else {
                        continue;
                    };
                    let payload = match value {
                        Value::Choice { variant_name, .. } => custom
                            .variants
                            .iter()
                            .find(|variant| variant.name == *variant_name)
                            .map_or(&[][..], |variant| variant.payload_fields.as_slice()),
                        _ => &[],
                    };
                    for (field, slot) in fields.iter().zip(custom.fields.iter().chain(payload)) {
                        if !slot.private {
                            pending.push((&field.type_identity, &field.value));
                        }
                    }
                }
                Value::Collection(items) => {
                    if let CanonicalTypeIdentity::Collection { element, .. } = ty {
                        pending.extend(items.iter().rev().map(|item| (element.as_ref(), item)));
                    }
                }
                Value::Map(entries) => {
                    if let CanonicalTypeIdentity::OrderedMap { value, .. } = ty {
                        pending.extend(
                            entries
                                .iter()
                                .rev()
                                .map(|entry| (value.as_ref(), &entry.value)),
                        );
                    }
                }
                Value::OptionSome(inner) => {
                    if let CanonicalTypeIdentity::Option(element) = ty {
                        next = Some((element, inner));
                    }
                }
                Value::AllocationCoercion {
                    inner_type, value, ..
                } => next = Some((inner_type, value)),
                Value::AllocationDefinition { index, definition } => {
                    if visited.insert(*index) {
                        next = Some((&definition.type_identity, &definition.value));
                    }
                }
                Value::AllocationReference { index, .. } => {
                    // A private occurrence may have owned the graph's physical definition.
                    if visited.insert(*index) {
                        let definition = definitions
                            .get_or_insert_with(|| root.allocation_definitions())[*index];
                        next = Some((&definition.type_identity, &definition.value));
                    }
                }
                Value::Number(_)
                | Value::FixedScalar(_)
                | Value::Bool(_)
                | Value::Char(_)
                | Value::String(_)
                | Value::Range { .. }
                | Value::OptionNone => {}
            }
        }
    }
}

/// Find concrete receiver contracts below the declaration roots replay will project.
///
/// The declaring capture already indexes its available records. Follow the same public
/// dependencies as interface publication without validating or copying provider summaries.
pub(in crate::compiler_frontend) fn reachable_receiver_summary_origins<'a>(
    roots: impl IntoIterator<Item = OriginDeclarationId>,
    declaration: impl Fn(&OriginDeclarationId) -> Option<&'a PublicDeclarationRecord>,
) -> Box<[OriginFunctionId]> {
    let mut work = ClosureWork::new();
    for origin in roots {
        work.enqueue_declaration(origin);
    }
    while let Some(origin) = work.pending.pop_front() {
        let Some(record) = declaration(&origin) else {
            continue;
        };
        work.enqueue_declaration_dependencies(record, ClosureReachability::Representation);
        if let PublicDeclarationSemantics::Custom(custom) = &record.semantics {
            work.selected_summaries
                .extend(concrete_receiver_origins(&custom.receiver_methods).cloned());
        }
    }
    let mut origins = work.selected_summaries.into_iter().collect::<Vec<_>>();
    origins.sort_unstable();
    origins.into_boxed_slice()
}

/// Work-queue closure over indexed completed interfaces.
struct InterfaceClosure<'direct, 'provider> {
    state: ClosureIndex<'direct, 'provider>,
    work: ClosureWork,
}

impl<'direct, 'provider> InterfaceClosure<'direct, 'provider> {
    fn new(
        direct: &'direct PublicSemanticInterface,
        providers: Vec<(ProviderInterfaceId, &'provider PublicSemanticInterface)>,
    ) -> Self {
        Self {
            state: ClosureIndex::new(direct, &providers),
            work: ClosureWork::new(),
        }
    }

    fn compute(&mut self) -> Result<(), InfrastructureFailure> {
        while let Some(origin) = self.work.pending.pop_front() {
            let declaration = self.state.find_declaration(&origin)?;
            self.work
                .enqueue_declaration_dependencies(declaration, ClosureReachability::Representation);
            self.work
                .copy_callable_summaries(&self.state, declaration)?;
        }

        Ok(())
    }

    /// Consume the closure into its selection facts for final materialization.
    fn into_selection(self) -> ClosureSelection<'provider> {
        let InterfaceClosure { state, work } = self;
        let ClosureIndex {
            providers,
            declarations_by_origin,
            summaries_by_origin,
            ..
        } = state;
        let ClosureWork {
            selected_declarations,
            selected_summaries,
            ..
        } = work;

        ClosureSelection {
            provider_sources: providers,
            declarations_by_origin,
            summaries_by_origin,
            selected_declarations,
            selected_summaries,
        }
    }
}

/// Owned selection facts used to materialize the final closed interface.
///
/// The direct interface is dropped with the closure so the owned direct records can move out;
/// provider records stay reachable through the retained borrowed source vector.
struct ClosureSelection<'provider> {
    provider_sources: Vec<&'provider PublicSemanticInterface>,
    declarations_by_origin: FxHashMap<OriginDeclarationId, Vec<RecordRef>>,
    summaries_by_origin: FxHashMap<OriginFunctionId, Vec<RecordRef>>,
    selected_declarations: FxHashSet<OriginDeclarationId>,
    selected_summaries: FxHashSet<OriginFunctionId>,
}

impl<'provider> ClosureSelection<'provider> {
    /// Move the selected direct records out once and clone the selected provider records.
    ///
    /// Final vectors are sorted by stable semantic identity so publication order never depends
    /// on provider dependency order.
    fn materialize(
        self,
        direct: &mut PublicSemanticInterface,
    ) -> Result<ClosedInterfaceRecords, InfrastructureFailure> {
        let mut declarations = Vec::with_capacity(self.selected_declarations.len());
        let mut moved_declarations = FxHashSet::default();
        drain_selected_direct_records(
            &mut direct.declarations,
            &self.selected_declarations,
            |declaration| declaration.origin.clone(),
            &mut moved_declarations,
            &mut declarations,
        );
        for origin in self
            .selected_declarations
            .iter()
            .filter(|origin| !moved_declarations.contains(*origin))
        {
            let reference = self
                .declarations_by_origin
                .get(origin)
                .and_then(|references| references.iter().find(|reference| reference.source != 0))
                .ok_or_else(|| {
                    closure_error(format!(
                        "selected declaration origin {:?} lost its provider record",
                        origin
                    ))
                })?;
            let source = self
                .provider_sources
                .get(reference.source - 1)
                .ok_or_else(|| {
                    closure_error(format!(
                        "selected declaration origin {:?} references missing source {}",
                        origin, reference.source
                    ))
                })?;
            let record = source.declarations.get(reference.record).ok_or_else(|| {
                closure_error(format!(
                    "selected declaration origin {:?} references missing row {}",
                    origin, reference.record
                ))
            })?;
            declarations.push(record.clone());
        }
        declarations.sort_by(|left, right| left.origin.cmp(&right.origin));

        let mut concrete_call_summaries = Vec::with_capacity(self.selected_summaries.len());
        let mut moved_summaries = FxHashSet::default();
        drain_selected_direct_records(
            &mut direct.concrete_call_summaries,
            &self.selected_summaries,
            |summary| summary.origin.clone(),
            &mut moved_summaries,
            &mut concrete_call_summaries,
        );
        let mut ordered_call_descriptors = std::mem::take(&mut direct.ordered_call_descriptors);
        ordered_call_descriptors.retain(|(origin, _)| moved_summaries.contains(origin));
        for origin in self
            .selected_summaries
            .iter()
            .filter(|origin| !moved_summaries.contains(*origin))
        {
            let reference = self
                .summaries_by_origin
                .get(origin)
                .and_then(|references| references.iter().find(|reference| reference.source != 0))
                .ok_or_else(|| {
                    closure_error(format!(
                        "selected summary origin {:?} lost its provider record",
                        origin
                    ))
                })?;
            let source = self
                .provider_sources
                .get(reference.source - 1)
                .ok_or_else(|| {
                    closure_error(format!(
                        "selected summary origin {:?} references missing source {}",
                        origin, reference.source
                    ))
                })?;
            let record = source
                .concrete_call_summaries
                .get(reference.record)
                .ok_or_else(|| {
                    closure_error(format!(
                        "selected summary origin {:?} references missing row {}",
                        origin, reference.record
                    ))
                })?;
            if let Some(descriptor) = source.ordered_call_descriptor(origin) {
                ordered_call_descriptors.push((origin.clone(), descriptor.clone()));
            }
            let summary = record.summary.clone();
            concrete_call_summaries.push(ConcreteCallSummaryRecord {
                origin: origin.clone(),
                summary,
            });
        }
        concrete_call_summaries.sort_by(|left, right| left.origin.cmp(&right.origin));

        ordered_call_descriptors.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        Ok((
            declarations,
            concrete_call_summaries,
            ordered_call_descriptors,
        ))
    }
}

/// Move every selected direct record out exactly once in one linear pass.
///
/// Unselected records keep their relative order in the owning vector; selected records move
/// into the output in their original order and are recorded in `moved`.
fn drain_selected_direct_records<K, T>(
    records: &mut Vec<T>,
    selected: &FxHashSet<K>,
    key_of: impl Fn(&T) -> K,
    moved: &mut FxHashSet<K>,
    output: &mut Vec<T>,
) where
    K: std::hash::Hash + Eq + Clone,
{
    let mut remaining = Vec::with_capacity(records.len());
    for record in records.drain(..) {
        let key = key_of(&record);
        if selected.contains(&key) {
            moved.insert(key);
            output.push(record);
        } else {
            remaining.push(record);
        }
    }
    *records = remaining;
}

fn collect_concrete_callable_origins(
    declaration: &PublicDeclarationRecord,
    origins: &mut Vec<OriginFunctionId>,
) {
    match &declaration.semantics {
        PublicDeclarationSemantics::Function(function) => {
            if matches!(function.category, PublicFunctionCategory::ConcreteLocal)
                && function.evaluation.has_runtime_body()
                && let OriginDeclarationId::Function(origin) = &declaration.origin
            {
                origins.push(origin.clone());
            }
        }
        PublicDeclarationSemantics::Custom(custom) => {
            origins.extend(concrete_receiver_origins(&custom.receiver_methods).cloned());
        }
        PublicDeclarationSemantics::TransparentAlias(_)
        | PublicDeclarationSemantics::Constant(_)
        | PublicDeclarationSemantics::Trait(_) => {}
    }
}

fn concrete_receiver_origins(
    methods: &[PublicReceiverMethodSemantics],
) -> impl Iterator<Item = &OriginFunctionId> {
    methods
        .iter()
        .filter(|method| method.has_concrete_runtime_body())
        .map(|method| &method.method_origin)
}

fn closure_error(detail: impl Into<String>) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!("public semantic interface closure: {}", detail.into()),
    )
}

#[cfg(test)]
#[path = "tests/interface_closure_private_tests.rs"]
mod interface_closure_private_tests;
