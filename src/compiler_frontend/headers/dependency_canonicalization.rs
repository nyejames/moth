//! Header local declaration-ordering hint canonicalization.
//!
//! WHAT: rewrites dependency-spelled local declaration-ordering hints into canonical resolved
//! symbol paths using bound visibility, and drops external or binding-only dependency hints.
//! It also annotates proven module-local alias and non-generic nominal names on the retained
//! parsed leaves, so Stage 4 reads them by declaration path instead of repeating name lookups,
//! and emits the writable capacity slots that `constant_dependencies` pairs with the retained
//! bare-capacity graph references.
//! WHY: Stage 3 compares exact header graph keys, so retained hints must use the same canonical
//! paths that dependency preparation exposes through file visibility. Same-file hints are preserved.

use crate::compiler_frontend::datatypes::parsed::{ParsedCollectionCapacity, ParsedTypeRef};
use crate::compiler_frontend::declaration_syntax::type_syntax::ParsedNamedTypeReference;
use crate::compiler_frontend::headers::binding_environment::{
    FileVisibility, HeaderBindingEnvironment, NamespaceMemberLookup, NamespaceTypeMember,
    SourceDeclarationTarget, lookup_namespace_member,
};
use crate::compiler_frontend::headers::module_symbols::ModuleSymbols;
use crate::compiler_frontend::headers::parse_file_headers::{
    HeaderPreparationFailure, RetainedDependencyClause,
};
use crate::compiler_frontend::headers::types::{
    DependencySelection, Header, HeaderKind, LocalDeclarationOrderingHint,
    LocalDeclarationOrderingHintOrigin, OrderingFact,
};
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use rustc_hash::FxHashMap;
use std::collections::HashSet;

/// Result of resolving one parsed named type through a declaration file's visibility package.
///
/// WHAT: distinguishes a canonical source declaration from an external type and an unresolved
/// spelling without reducing a qualified path to its terminal component.
/// WHY: Stage 3 ordering and alias waiting use the same namespace-aware identity route; external
/// types have no header graph node, while unresolved names remain available for later diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VisibleNamedTypeResolution<'a> {
    Declaration(&'a SourceDeclarationTarget),
    External,
    Unresolved,
}

/// Resolve a bare or namespace-qualified parsed type through file visibility.
///
/// WHAT: bare references use the visible alias/source maps; qualified references walk namespace
/// records and resolve their final type member to its canonical declaration path.
/// WHY: namespace aliases and direct declarations can share terminal names, so comparing only the
/// final textual component loses the declaration identity needed by ordering and waiting passes.
pub(crate) fn resolve_visible_named_type_path<'a>(
    type_reference: ParsedNamedTypeReference<'_>,
    visibility: &'a FileVisibility,
) -> VisibleNamedTypeResolution<'a> {
    match type_reference {
        ParsedNamedTypeReference::Bare { name, .. } => {
            if let Some(target) = visibility
                .visible_type_alias_names
                .get(&name)
                .or_else(|| visibility.visible_source_names.get(&name))
            {
                return VisibleNamedTypeResolution::Declaration(target);
            }

            if visibility.visible_external_symbols.contains_key(&name) {
                VisibleNamedTypeResolution::External
            } else {
                VisibleNamedTypeResolution::Unresolved
            }
        }
        ParsedNamedTypeReference::Qualified { path, .. } => {
            let Some((&root, members)) = path.split_first() else {
                return VisibleNamedTypeResolution::Unresolved;
            };
            let Some(mut record) = visibility.visible_namespace_records.get(&root) else {
                return VisibleNamedTypeResolution::Unresolved;
            };
            let Some((&final_name, intermediate)) = members.split_last() else {
                return VisibleNamedTypeResolution::Unresolved;
            };

            for segment in intermediate {
                match lookup_namespace_member(record, *segment) {
                    NamespaceMemberLookup::ChildNamespace(child) => record = child,
                    NamespaceMemberLookup::Value(_)
                    | NamespaceMemberLookup::Type
                    | NamespaceMemberLookup::Missing => {
                        return VisibleNamedTypeResolution::Unresolved;
                    }
                }
            }

            match record.type_members.get(&final_name) {
                Some(NamespaceTypeMember::SourceDeclaration(target)) => {
                    VisibleNamedTypeResolution::Declaration(target)
                }
                Some(NamespaceTypeMember::ExternalSymbol(_)) => {
                    VisibleNamedTypeResolution::External
                }
                None => VisibleNamedTypeResolution::Unresolved,
            }
        }
    }
}

/// Bind proven non-generic source uses and collect their writable capacity slots.
///
/// WHAT: annotates each eligible module-local alias or non-generic nominal name with its
///      declaration path, and pushes one position per bare capacity in `ParsedTypeRef` walk
///      order: a writable slot while `bind` is set, an empty position inside applied subtrees.
/// WHY: Stage 4 reads a bound occurrence by path instead of repeating the name lookup. This
///      helper neither selects a position for a retained graph reference nor fills a slot;
///      `constant_dependencies` selects positions in the same walk order and fills a slot only
///      after its local constant edge passes its source-order checks. The capacity walk preserves
///      the order used by `collect_capacity_references_in_parsed_ref`, so the two walks stay
///      aligned. Applied subtrees keep semantic type lookup.
pub(super) fn bind_local_type_uses<'a>(
    parsed: &'a mut ParsedTypeRef,
    visibility: &FileVisibility,
    module_symbols: &ModuleSymbols,
    capacities: &mut Vec<Option<CapacityBindingSlot<'a>>>,
    bind: bool,
) {
    let (reference, binding) = match parsed {
        ParsedTypeRef::Named {
            name,
            span,
            local_binding,
        } if bind => (
            ParsedNamedTypeReference::Bare {
                name: *name,
                span: *span,
                local_binding: None,
            },
            local_binding,
        ),
        ParsedTypeRef::Qualified {
            path,
            span,
            local_binding,
        } if bind && path.len() == 2 => (
            ParsedNamedTypeReference::Qualified {
                path,
                span: *span,
                local_binding: None,
            },
            local_binding,
        ),
        ParsedTypeRef::Applied {
            base, arguments, ..
        } => {
            bind_local_type_uses(base, visibility, module_symbols, capacities, false);
            for argument in arguments {
                bind_local_type_uses(argument, visibility, module_symbols, capacities, false);
            }
            return;
        }
        ParsedTypeRef::Collection {
            element,
            fixed_capacity,
            ..
        } => {
            if let Some(ParsedCollectionCapacity::BareConstant {
                name,
                span,
                local_binding,
            }) = fixed_capacity
            {
                capacities.push(bind.then_some(CapacityBindingSlot {
                    name: *name,
                    span: *span,
                    local_binding,
                }));
            }
            bind_local_type_uses(element, visibility, module_symbols, capacities, bind);
            return;
        }
        ParsedTypeRef::Map { key, value, .. } => {
            bind_local_type_uses(key, visibility, module_symbols, capacities, bind);
            bind_local_type_uses(value, visibility, module_symbols, capacities, bind);
            return;
        }
        ParsedTypeRef::Optional { inner, .. } => {
            bind_local_type_uses(inner, visibility, module_symbols, capacities, bind);
            return;
        }
        _ => return,
    };

    let VisibleNamedTypeResolution::Declaration(SourceDeclarationTarget::Local(path)) =
        resolve_visible_named_type_path(reference, visibility)
    else {
        return;
    };
    if matches!(reference, ParsedNamedTypeReference::Bare { .. })
        && !visibility.visible_declaration_paths.contains(path)
    {
        return;
    }
    if module_symbols.type_alias_paths.contains(path)
        || (module_symbols.nominal_type_paths.contains(path)
            && !module_symbols
                .generic_declarations_by_path
                .contains_key(path))
    {
        *binding = Some(*path);
    }
}

pub(super) struct CapacityBindingSlot<'a> {
    pub(super) name: StringId,
    pub(super) span: Option<SourceSpan>,
    pub(super) local_binding: &'a mut Option<PathId>,
}

/// Canonicalize retained local declaration-ordering hints using bound visibility.
///
/// WHAT: for each hint, if its path matches a file dependency the dependency's local name is
/// resolved through bound visibility to a canonical source path. Qualified namespace spellings
/// are resolved through the declaration file's namespace records. External or virtual/provider
/// dependencies with no header graph participant are dropped; same-file or unresolved hints are
/// preserved.
pub(super) fn canonicalize_local_ordering_hints(
    headers: &mut [Header],
    binding_environment: &HeaderBindingEnvironment,
    source_paths_by_source_id: &FxHashMap<SourceId, PathId>,
    file_dependency_clauses_by_source: &FxHashMap<PathId, Vec<RetainedDependencyClause>>,
    dependency_selections_by_source: &FxHashMap<PathId, Vec<DependencySelection>>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<(), HeaderPreparationFailure> {
    for header in headers.iter_mut() {
        let visibility = match binding_environment.visibility_for(
            &source_paths_by_source_id
                .get(&header.tokens.source())
                .copied()
                .expect("header body range has no prepared source-path identity"),
        ) {
            Ok(visibility) => visibility,
            Err(error) => return Err(HeaderPreparationFailure::Infrastructure(error.into())),
        };

        let file_dependency_clauses = file_dependency_clauses_by_source
            .get(
                &source_paths_by_source_id
                    .get(&header.tokens.source())
                    .copied()
                    .expect("header body range has no prepared source-path identity"),
            )
            .map(|dependencies| dependencies.as_slice())
            .unwrap_or(&[]);

        let mut canonical: HashSet<LocalDeclarationOrderingHint> =
            HashSet::with_capacity(header.local_ordering_hints.len());

        for hint in header.local_ordering_hints.drain() {
            if hint.fact() == OrderingFact::TypeValue
                && hint.origin() == LocalDeclarationOrderingHintOrigin::SourceOwned
                && (!visibility.reusable_generics.is_empty()
                    || !visibility.visible_trait_names.is_empty())
                && let Some(name) = path_fork.component(hint.path())
                && (visibility.reusable_generics.contains_key(&name)
                    || visibility.visible_trait_names.contains_key(&name))
            {
                // Generics have no graph node, and a bare trait does not denote a value type.
                // Only the bound parameter contracts below demand their local trait declarations.
                continue;
            }

            let selection_table = dependency_selections_by_source
                .get(
                    &source_paths_by_source_id
                        .get(&header.tokens.source())
                        .copied()
                        .expect("header body range has no prepared source-path identity"),
                )
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if hint.origin() == LocalDeclarationOrderingHintOrigin::QualifiedTypeSpelling {
                let mut scratch = Vec::new();
                let components = path_fork
                    .resolve_components(hint.path(), &mut scratch)
                    .to_vec();
                match resolve_visible_named_type_path(
                    ParsedNamedTypeReference::Qualified {
                        path: &components,
                        span: None,
                        local_binding: None,
                    },
                    visibility,
                ) {
                    VisibleNamedTypeResolution::Declaration(path) => {
                        canonical.insert(hint.with_path(*path.local_path()));
                    }
                    VisibleNamedTypeResolution::External
                    | VisibleNamedTypeResolution::Unresolved => {
                        // Non-declarations have no header graph participant. AST resolution owns
                        // the eventual unknown-type or namespace-misuse diagnostic.
                    }
                }
                continue;
            }

            if hint.origin() == LocalDeclarationOrderingHintOrigin::QualifiedReference {
                // Binding already proved this target. It has no authored local spelling to
                // canonicalize, so the provider/source identity is preserved verbatim.
                canonical.insert(hint);
                continue;
            }

            let mut matching_dependency = None;
            for dependency in file_dependency_clauses {
                let selections = match dependency.selections(selection_table) {
                    Ok(selections) => selections,
                    Err(error) => {
                        return Err(HeaderPreparationFailure::Infrastructure(error.into()));
                    }
                };
                if dependency.dependency.path == hint.path() && selections.is_empty() {
                    matching_dependency = dependency
                        .effective_namespace_local_name(string_table, path_fork)
                        .map(|local_name| (dependency, local_name));
                    if matching_dependency.is_some() {
                        break;
                    }
                    continue;
                }

                if let Some(selection) = selections.iter().find(|selection| {
                    path_fork.try_intern_child(dependency.dependency.path, selection.source_name)
                        == Some(hint.path())
                }) {
                    matching_dependency = Some((dependency, selection.local_name()));
                    break;
                }
            }
            if let Some((_dependency, local_name)) = matching_dependency {
                if let Some(resolved_path) = visibility
                    .visible_source_names
                    .get(&local_name)
                    .or_else(|| visibility.visible_type_alias_names.get(&local_name))
                {
                    canonical.insert(hint.with_path(*resolved_path.local_path()));
                }
                // External symbols and virtual or provider dependencies have no header graph
                // participant, so the dependency-spelled hint is dropped here.
            } else {
                // Same-file or already-canonical hint: preserve it.
                canonical.insert(hint);
            }
        }

        // Only bound parameters create limit dependencies. This covers selected same-module
        // traits even when their authored spelling did not name a local graph participant.
        if let HeaderKind::Function {
            generic_parameters, ..
        }
        | HeaderKind::Custom {
            generic_parameters, ..
        } = &header.kind
        {
            for parameter in &generic_parameters.parameters {
                for name in parameter.limit.traits() {
                    if let Some(SourceDeclarationTarget::Local(path)) =
                        visibility.visible_trait_names.get(name)
                    {
                        canonical.insert(LocalDeclarationOrderingHint::source_owned(*path));
                    }
                }
            }
        }
        header.local_ordering_hints = canonical;
    }

    Ok(())
}
