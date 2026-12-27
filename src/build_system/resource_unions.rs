//! Build-owned exact resource-origin unions.
//!
//! WHAT: owns the ordered, duplicate-free stable-origin set used by entry and package planning.
//! WHY: materialises the live semantic-origin union and, for entries, retains the selected
//! occurrence sites for output diagnostics without repeating the live-use walks.
//!
//! The helpers in this module read retained link facts and owned folded values. They never inspect
//! HIR directly, resolve paths, read bytes or assign output URLs. A generated sidecar is passed as
//! its own [`Module`], so its module-local `ResourceId` values are always resolved through the
//! sidecar's paired resource table.

use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, OwnedFoldedStringPiece, PublicConstTemplatePiece, PublicConstTemplateSlot,
    PublicFoldedField, PublicFoldedValue,
};
use crate::compiler_frontend::hir::reachability::HirReachability;
use crate::compiler_frontend::module_compilation::Module;
use crate::compiler_frontend::module_compilation::artefact::{
    ResolvedConstFragment, ResolvedConstFragmentValue,
};
use crate::compiler_frontend::paths::resource_identity::StableResourceOriginId;
use crate::compiler_frontend::public_interface::{
    PublicConstantSemantics, PublicDeclarationRecord, PublicDeclarationSemantics,
    PublicSemanticInterface,
};
use crate::compiler_frontend::semantic_identity::{OriginDeclarationId, StablePackageIdentity};
use crate::compiler_frontend::source::SourceSpan;
use rustc_hash::{FxHashMap, FxHashSet};

/// A live occurrence and the source domain of the module that used the resource.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResourceOccurrence {
    pub(crate) span: Option<SourceSpan>,
    pub(crate) source_domain: Option<StablePackageIdentity>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ResourceOccurrences {
    pub(crate) executable: Vec<ResourceOccurrence>,
    pub(crate) metadata: Vec<ResourceOccurrence>,
}

/// Ordered, duplicate-free live resource origins for one build target.
///
/// Origins are retained in first-seen order. Entry unions additionally retain the selected
/// executable and metadata occurrence sites; package unions do not need those sites.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ResourceOriginUnion {
    origins: Vec<StableResourceOriginId>,
    seen: FxHashSet<StableResourceOriginId>,
    occurrences: Option<FxHashMap<StableResourceOriginId, ResourceOccurrences>>,
}

impl ResourceOriginUnion {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn for_entry() -> Self {
        Self {
            occurrences: Some(FxHashMap::default()),
            ..Self::default()
        }
    }

    pub(crate) fn occurrences(
        &self,
    ) -> Option<&FxHashMap<StableResourceOriginId, ResourceOccurrences>> {
        self.occurrences.as_ref()
    }

    fn record_occurrence(
        &mut self,
        origin: &StableResourceOriginId,
        span: Option<SourceSpan>,
        source_domain: Option<&StablePackageIdentity>,
        executable: bool,
    ) {
        if let Some(occurrences) = &mut self.occurrences {
            let entry = occurrences.entry(origin.clone()).or_default();
            let occurrence = ResourceOccurrence {
                span,
                source_domain: source_domain.cloned(),
            };
            if executable {
                entry.executable.push(occurrence);
            } else {
                entry.metadata.push(occurrence);
            }
        }
    }

    /// Add one live origin, returning whether this was its first observation.
    pub(crate) fn insert(&mut self, origin: StableResourceOriginId) -> bool {
        if !self.seen.insert(origin.clone()) {
            return false;
        }
        self.origins.push(origin);
        true
    }

    #[cfg(test)]
    pub(crate) fn origins(&self) -> &[StableResourceOriginId] {
        &self.origins
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.origins.is_empty()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &StableResourceOriginId> {
        self.origins.iter()
    }
}

/// Append executable resource uses selected by one module reachability result.
///
/// The supplied module is the exact owner of the supplied reachability facts. This is deliberately
/// a fallible operation: crossing a module or generated-sidecar resource-table boundary is
/// compiler corruption and must not silently drop a resource.
pub(crate) fn append_reachable_resource_uses(
    union: &mut ResourceOriginUnion,
    module: &Module,
    reachability: &HirReachability,
    source_domain: Option<&StablePackageIdentity>,
) -> Result<(), InfrastructureFailure> {
    for resource_use in &reachability.reachable_resource_uses {
        let origin = module
            .executable
            .resource_table
            .try_origin(resource_use.resource_id)?
            .origin
            .clone();
        union.record_occurrence(&origin, resource_use.span, source_domain, true);
        union.insert(origin);
    }
    Ok(())
}

/// Append non-HIR resource pieces owned by one module's entry compile-time fragments.
///
/// An entryless module has no entry fragment schedule, so there is nothing to append.
pub(crate) fn append_const_fragment_resources(
    union: &mut ResourceOriginUnion,
    module: &Module,
    source_domain: Option<&StablePackageIdentity>,
) {
    let Some(entry) = &module.metadata.entry else {
        return;
    };
    for_each_fragment_piece(&entry.const_top_level_fragments, &mut |piece, span| {
        if let OwnedFoldedStringPiece::Resource(origin, _) = piece {
            union.record_occurrence(origin, span, source_domain, false);
            union.insert(origin.clone());
        }
    });
}

/// Visit every structural piece which entry fragments hold, with its authored site.
pub(crate) fn for_each_fragment_piece(
    fragments: &[ResolvedConstFragment],
    visit: &mut dyn FnMut(&OwnedFoldedStringPiece, Option<SourceSpan>),
) {
    for fragment in fragments {
        match &fragment.value {
            ResolvedConstFragmentValue::Text(text) => {
                for_each_piece(text, &mut |piece| visit(piece, fragment.span));
            }
            ResolvedConstFragmentValue::Typed(constant) => {
                let mut shared = SharedValues::default();
                match constant.sited_elements() {
                    Some(elements) => {
                        for (value, span) in elements {
                            // Each element is its own output occurrence of what it shares.
                            shared.visited.clear();
                            for_each_value_piece(value, &mut shared, &mut |piece| {
                                visit(piece, span.or(fragment.span))
                            });
                        }
                    }
                    None => for_each_value_piece(&constant.value, &mut shared, &mut |piece| {
                        visit(piece, fragment.span)
                    }),
                }
            }
        }
    }
}

/// Append one module's exact entry-owned resource union in liveness order.
///
/// Reachable executable uses are observed before compile-time fragment metadata, matching the
/// entry-planning contract and preserving first-seen order across both owners.
pub(crate) fn append_entry_module_resources(
    union: &mut ResourceOriginUnion,
    module: &Module,
    reachability: &HirReachability,
    source_domain: Option<&StablePackageIdentity>,
) -> Result<(), InfrastructureFailure> {
    append_reachable_resource_uses(union, module, reachability, source_domain)?;
    append_const_fragment_resources(union, module, source_domain);
    Ok(())
}

/// Append every resource-bearing folded value selected by one public interface's exports.
///
/// The interface's `declarations` vector is a closed semantic surface and may contain provider
/// records that are not themselves selected by this interface. Walking `export_bindings` first is
/// therefore essential: private/unselected closed records must not enter a package union.
/// Missing declarations indicate compiler-owned interface corruption and return `InfrastructureFailure`.
pub(crate) fn append_exported_interface_resources(
    union: &mut ResourceOriginUnion,
    interface: &PublicSemanticInterface,
) -> Result<(), InfrastructureFailure> {
    let mut pending = Vec::new();
    for binding in &interface.export_bindings {
        let origin = binding.origin();
        let declaration = interface.declaration(origin).ok_or_else(|| {
            InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                format!("export binding {origin:?} has no matching public declaration"),
            )
        })?;
        append_exported_declaration_resources(union, declaration);
        enqueue_hidden_member_types(declaration, &mut pending);
    }

    // Hidden records are part of the selected type's surface, even when a required sibling
    // prevents its parent field from having a folded default of its own.
    let mut seen = FxHashSet::default();
    while let Some(origin) = pending.pop() {
        if !seen.insert(origin.clone()) {
            continue;
        }
        let declaration = interface.declaration(&origin).ok_or_else(|| {
            InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                format!("hidden member {origin:?} has no matching public declaration"),
            )
        })?;
        append_exported_declaration_resources(union, declaration);
        enqueue_hidden_member_types(declaration, &mut pending);
    }

    Ok(())
}

fn enqueue_hidden_member_types(
    declaration: &PublicDeclarationRecord,
    pending: &mut Vec<OriginDeclarationId>,
) {
    let mut enqueue = |identity: &CanonicalTypeIdentity| {
        identity.visit(&mut |nested| {
            let origin = match nested {
                CanonicalTypeIdentity::SourceNominal(origin) => origin,
                CanonicalTypeIdentity::GenericInstance { base, .. } => base,
                _ => return,
            };
            if !origin.member_route().is_empty() || origin.const_site().is_some() {
                pending.push(OriginDeclarationId::Type(origin.clone()));
            }
        });
    };
    match &declaration.semantics {
        PublicDeclarationSemantics::Custom(custom) => {
            for field in custom.fields.iter().chain(
                custom
                    .variants
                    .iter()
                    .flat_map(|variant| &variant.payload_fields),
            ) {
                enqueue(&field.type_identity);
            }
        }
        PublicDeclarationSemantics::Constant(constant) => enqueue(&constant.type_identity),
        PublicDeclarationSemantics::TransparentAlias(alias) => enqueue(&alias.target_type_identity),
        PublicDeclarationSemantics::Function(_) | PublicDeclarationSemantics::Trait(_) => {}
    }
}

fn append_exported_declaration_resources(
    union: &mut ResourceOriginUnion,
    declaration: &PublicDeclarationRecord,
) {
    match &declaration.semantics {
        PublicDeclarationSemantics::Function(function) => {
            for parameter in &function.parameters {
                parameter.visit_defaults(&mut |default| append_public_folded_value(union, default));
            }
        }
        PublicDeclarationSemantics::Custom(custom) => {
            for field in custom.fields.iter().chain(
                custom
                    .variants
                    .iter()
                    .flat_map(|variant| &variant.payload_fields),
            ) {
                if let Some(default) = &field.folded_default {
                    append_public_folded_value(union, default);
                }
            }
            for method in &custom.receiver_methods {
                for parameter in &method.parameters {
                    parameter
                        .visit_defaults(&mut |default| append_public_folded_value(union, default));
                }
            }
        }
        PublicDeclarationSemantics::Constant(PublicConstantSemantics { folded_value, .. }) => {
            append_public_folded_value(union, folded_value);
        }
        PublicDeclarationSemantics::TransparentAlias(_) | PublicDeclarationSemantics::Trait(_) => {}
    }
}

/// Append all resource origins nested in one owned folded value.
pub(crate) fn append_public_folded_value(
    union: &mut ResourceOriginUnion,
    value: &PublicFoldedValue,
) {
    for_each_root_piece(value, &mut |piece| {
        if let OwnedFoldedStringPiece::Resource(origin, _) = piece {
            union.insert(origin.clone());
        }
    });
}

/// Allocations of one folded root, by their graph-local index.
///
/// A reference repeats its definition's resources unless they were already visited.
#[derive(Default)]
struct SharedValues<'a> {
    definitions: FxHashMap<usize, &'a PublicFoldedValue>,
    visited: FxHashSet<usize>,
}

/// The one structural visit of an owned folded value, in authored order.
fn for_each_value_piece<'a>(
    value: &'a PublicFoldedValue,
    shared: &mut SharedValues<'a>,
    visit: &mut dyn FnMut(&OwnedFoldedStringPiece),
) {
    match value {
        PublicFoldedValue::String(string) => for_each_piece(string, visit),
        PublicFoldedValue::ConstTemplate { template, .. } => {
            for_each_template_piece(&template.pieces, visit)
        }
        PublicFoldedValue::Collection(values) => {
            for value in values {
                for_each_value_piece(value, shared, visit);
            }
        }
        PublicFoldedValue::Map(entries) => {
            for entry in entries {
                for_each_value_piece(&entry.key, shared, visit);
                for_each_value_piece(&entry.value, shared, visit);
            }
        }
        PublicFoldedValue::Record(fields) => {
            for PublicFoldedField { value, .. } in fields {
                for_each_value_piece(value, shared, visit);
            }
        }
        PublicFoldedValue::Choice { fields, .. } => {
            for PublicFoldedField { value, .. } in fields {
                for_each_value_piece(value, shared, visit);
            }
        }
        PublicFoldedValue::Range { start, end } => {
            for_each_value_piece(start, shared, visit);
            for_each_value_piece(end, shared, visit);
        }
        PublicFoldedValue::OptionSome(value) => for_each_value_piece(value, shared, visit),
        PublicFoldedValue::AllocationDefinition { index, definition } => {
            shared.definitions.insert(*index, &definition.value);
            shared.visited.insert(*index);
            for_each_value_piece(&definition.value, shared, visit);
        }
        PublicFoldedValue::AllocationReference { index, .. } => {
            if shared.visited.insert(*index)
                && let Some(definition) = shared.definitions.get(index).copied()
            {
                for_each_value_piece(definition, shared, visit);
            }
        }
        PublicFoldedValue::AllocationCoercion { value, .. } => {
            for_each_value_piece(value, shared, visit);
        }
        PublicFoldedValue::FixedScalar(_)
        | PublicFoldedValue::Number(_)
        | PublicFoldedValue::Bool(_)
        | PublicFoldedValue::Char(_)
        | PublicFoldedValue::OptionNone => {}
    }
}

fn for_each_piece(string: &OwnedFoldedString, visit: &mut dyn FnMut(&OwnedFoldedStringPiece)) {
    if let OwnedFoldedString::Pieces(pieces) = string {
        for piece in pieces {
            visit(piece);
        }
    }
}

/// Visit a value which owns its own graph, such as each value held by a template.
fn for_each_root_piece(value: &PublicFoldedValue, visit: &mut dyn FnMut(&OwnedFoldedStringPiece)) {
    for_each_value_piece(value, &mut SharedValues::default(), visit);
}

fn for_each_template_piece(
    pieces: &[PublicConstTemplatePiece],
    visit: &mut dyn FnMut(&OwnedFoldedStringPiece),
) {
    for piece in pieces {
        match piece {
            PublicConstTemplatePiece::Text(string) => for_each_piece(string, visit),
            PublicConstTemplatePiece::Provenance(_) => {}
            PublicConstTemplatePiece::Slot(slot) => for_each_slot_piece(slot, visit),
            PublicConstTemplatePiece::InsertValue { value, .. } => {
                for_each_root_piece(&value.value, visit)
            }
            PublicConstTemplatePiece::Splice(value) => for_each_root_piece(value, visit),
            PublicConstTemplatePiece::BindingTest { test, body, .. } => {
                if let Some(constant) = test.constant() {
                    for_each_root_piece(&constant.value, visit);
                }
                for_each_template_piece(body, visit);
            }
            // Every boundary retains resources the consuming application can render.
            PublicConstTemplatePiece::InsertChild { body }
            | PublicConstTemplatePiece::InsertControl { body }
            | PublicConstTemplatePiece::SuppliedGuard { body, .. }
            | PublicConstTemplatePiece::Member { body, .. }
            | PublicConstTemplatePiece::Group { body, .. } => {
                for_each_template_piece(body, visit);
            }
            PublicConstTemplatePiece::SlotLoop {
                source: first,
                body: second,
                ..
            }
            | PublicConstTemplatePiece::LoopHead {
                aggregate: first,
                wrapper: second,
                ..
            } => {
                for_each_template_piece(first, visit);
                for_each_template_piece(second, visit);
            }
            PublicConstTemplatePiece::LoopItem { .. }
            | PublicConstTemplatePiece::LoopIndex { .. }
            | PublicConstTemplatePiece::LoopAggregate => {}
        }
    }
}

fn for_each_slot_piece(
    slot: &PublicConstTemplateSlot,
    visit: &mut dyn FnMut(&OwnedFoldedStringPiece),
) {
    if let Some(default) = &slot.default {
        for_each_root_piece(&default.value, visit);
    }
}

#[cfg(test)]
#[path = "tests/resource_union_tests.rs"]
mod tests;
