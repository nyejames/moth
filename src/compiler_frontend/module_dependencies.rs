//! Stage 3 dependency ordering for parsed Moth headers.
//!
//! WHAT: resolves retained local declaration-ordering hints into a dependency graph over top-level
//! headers, topologically sorts that graph, then appends `StartFunction` headers in source order.
//! Finalizes the header-owned `ModuleSymbols` package: declarations are built from the sorted
//! headers and appended with builtin declarations.
//!
//! ## Stage contract
//!
//! Stage 3 resolves retained hints into top-level declaration dependency edges.
//! Hints include type-surface, constant-initializer and const-function body and default
//! references. Ordinary executable function and entry-body references remain excluded.
//!
//! **Entry header excluded from the graph.** `StartFunction` headers are not graph participants —
//! they have no dependents and cannot be imported. They are appended after the sorted top-level
//! headers so AST emission sees all top-level declarations before processing the entry body.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, PreparedFailure};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::headers::RequiredDependency;
use crate::compiler_frontend::headers::binding_environment::HeaderBindingEnvironment;
use crate::compiler_frontend::headers::module_symbols::{ModuleSymbols, PublicExportEntry};
use crate::compiler_frontend::headers::parse_file_headers::LocalDeclarationOrderingHintOrigin;
use crate::compiler_frontend::headers::parse_file_headers::{
    BoundModuleHeaders, Header, HeaderKind, LocalDeclarationOrderingHint, OrderingFact,
    TopLevelConstFragment,
};
use crate::compiler_frontend::headers::synthetic_content_header::content_constant_path;
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::paths::file_references::{
    ResolvedFileReferenceOutcome, ResolvedFileReferenceTable, ResolvedFileReferenceTarget,
};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::semantic_identity::OriginDeclarationId;
use crate::compiler_frontend::source::{SourceDatabase, SourceId, SourceSpan};
use crate::compiler_frontend::source_packages::match_package_prefix;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::header_log;
use rustc_hash::{FxHashMap, FxHashSet};

/// Dependency-sorted module headers with a finalized symbol package.
///
/// WHAT: the output of `resolve_module_dependencies` — sorted headers and a `ModuleSymbols`
/// whose `declarations` Vec is in dependency order and includes builtin declarations.
/// WHY: all downstream stages (AST construction, build orchestration) consume this single bundle
/// without re-sorting or re-packaging the top-level symbol data.
#[derive(Debug)]
pub(crate) struct SortedHeaders {
    pub(crate) source_token_owners: crate::compiler_frontend::headers::SourceTokenOwners,
    pub(crate) headers: Vec<Header>,
    pub(crate) source_build_config_contracts:
        Vec<crate::compiler_frontend::declaration_syntax::build_config_contract::SourceBuildConfigContract>,
    pub(crate) top_level_const_fragments: Vec<TopLevelConstFragment>,
    pub(crate) entry_runtime_fragment_count: usize,
    pub(crate) module_symbols: ModuleSymbols,
    pub(crate) binding_environment: HeaderBindingEnvironment,
}

/// Stage 0 resolved content-source targets for declaration ordering.
///
/// WHAT: maps one prepared, non-dependency content-class path occurrence (the referencing `SourceId`
/// plus the row's `PathSyntaxId` handle) to the exact graph key of that occurrence's resolved
/// content source's synthetic `content` constant. Occurrences whose Stage 0 outcome is not a
/// settled content target (missing, invalid, or unsupported) are absent, so ordering defers them.
/// WHY: an authored `@`-path is module-root-relative while header graph keys are logical
/// (entry-root-relative) paths, so Stage 3 resolves content edges through the canonical resolved
/// targets instead of re-deriving the authored spelling. The index is preparation and Stage 0
/// owned data; it involves no expression parsing.
pub(in crate::compiler_frontend) struct ContentSourceTargets {
    targets: FxHashMap<(SourceId, PathSyntaxId), PathId>,
}

impl ContentSourceTargets {
    pub(in crate::compiler_frontend) fn empty() -> Self {
        Self {
            targets: FxHashMap::default(),
        }
    }

    /// Build the index from Stage 0's resolved table and the module source identities.
    pub(in crate::compiler_frontend) fn from_resolved_references(
        resolved_references: &ResolvedFileReferenceTable,
        source_files: &SourceDatabase,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> Result<Self, InfrastructureFailure> {
        let mut targets = FxHashMap::default();

        for reference in resolved_references.iter() {
            let ResolvedFileReferenceOutcome::Target(ResolvedFileReferenceTarget::ContentSource {
                source,
            }) = &reference.outcome
            else {
                continue;
            };
            let Some(identity) = source_files.get(*source) else {
                continue;
            };
            let logical_path = identity.logical_path;

            targets.insert(
                (reference.source_file, reference.path_syntax),
                content_constant_path(logical_path, path_fork, string_table)?,
            );
        }

        Ok(Self { targets })
    }

    /// The resolved content constant graph key for one content hint occurrence.
    fn content_header_path(
        &self,
        hint: &LocalDeclarationOrderingHint,
        referencing_file: SourceId,
    ) -> Option<PathId> {
        self.targets
            .get(&(referencing_file, hint.occurrence()?))
            .copied()
    }
}

/// Tracks which modules are temporarily marked (in the current DFS stack)
/// and which have been permanently visited.
struct DependencyTracker {
    ordered_dependencies: Option<FxHashMap<PathId, Vec<RequiredDependency>>>,
    temp_mark: FxHashSet<PathId>,
    visited: FxHashSet<PathId>,
    reported_cycle_nodes: FxHashSet<PathId>,
    stack: Vec<PathId>,
    visit_count: usize,
}
impl DependencyTracker {
    fn new(capacity: usize) -> Self {
        DependencyTracker {
            ordered_dependencies: None,
            temp_mark: FxHashSet::with_capacity_and_hasher(capacity, Default::default()),
            visited: FxHashSet::with_capacity_and_hasher(capacity, Default::default()),
            reported_cycle_nodes: FxHashSet::default(),
            stack: Vec::with_capacity(capacity),
            visit_count: 0,
        }
    }

    fn enter(&mut self, path: PathId) {
        self.temp_mark.insert(path);
        self.stack.push(path);
    }

    fn is_in_current_stack(&self, path: &PathId) -> bool {
        self.temp_mark.contains(path)
    }

    fn abandon(&mut self, path: &PathId) {
        self.temp_mark.remove(path);

        if self.stack.last() == Some(path) {
            self.stack.pop();
        } else {
            self.stack.retain(|stack_path| stack_path != path);
        }
    }

    fn finish(&mut self, path: &PathId) {
        self.abandon(path);
        self.visited.insert(*path);
    }
}

/// Header dependency graph plus the path-resolution rules that make graph edges sortable.
///
/// WHAT: owns the graph keys, source-order indexes, and resolved edge construction used by DFS.
/// WHY: dependency sorting needs one place where exact header membership, source-backed package public
/// fallback, same-file hint deferral, and stable edge ordering are applied consistently.
struct DependencyGraph<'a> {
    headers_by_path: FxHashMap<PathId, Header>,
    source_order_by_path: FxHashMap<PathId, usize>,
    ordered_paths: Vec<PathId>,
    source_package_public_exports: &'a FxHashMap<String, FxHashSet<PublicExportEntry>>,
    provider_interface_paths: &'a FxHashMap<PathId, OriginDeclarationId>,
    content_source_targets: &'a ContentSourceTargets,
    source_paths_by_source_id: &'a FxHashMap<SourceId, PathId>,
}

impl<'a> DependencyGraph<'a> {
    fn from_headers(
        headers: Vec<Header>,
        source_package_public_exports: &'a FxHashMap<String, FxHashSet<PublicExportEntry>>,
        provider_interface_paths: &'a FxHashMap<PathId, OriginDeclarationId>,
        content_source_targets: &'a ContentSourceTargets,
        source_paths_by_source_id: &'a FxHashMap<SourceId, PathId>,
    ) -> Self {
        let mut headers_by_path: FxHashMap<PathId, Header> =
            FxHashMap::with_capacity_and_hasher(headers.len(), Default::default());
        let mut source_order_by_path: FxHashMap<PathId, usize> =
            FxHashMap::with_capacity_and_hasher(headers.len(), Default::default());
        let mut ordered_paths: Vec<PathId> = Vec::with_capacity(headers.len());

        for header in headers {
            header_log!(header);

            let path = header.declaration_path;
            source_order_by_path.insert(path, ordered_paths.len());
            ordered_paths.push(path);
            headers_by_path.insert(path, header);
        }

        Self {
            headers_by_path,
            source_order_by_path,
            ordered_paths,
            source_package_public_exports,
            provider_interface_paths,
            content_source_targets,
            source_paths_by_source_id,
        }
    }

    fn len(&self) -> usize {
        self.headers_by_path.len()
    }

    fn ordered_paths(&self) -> &[PathId] {
        &self.ordered_paths
    }

    fn header_for_path(&self, path: &PathId) -> Option<&Header> {
        self.headers_by_path.get(path)
    }

    fn resolve_requested_path(
        &self,
        requested_path: PathId,
        string_table: &StringTable,
        path_fork: &PathInternerFork,
    ) -> Option<ResolvedGraphPath> {
        if self.headers_by_path.contains_key(&requested_path) {
            return Some(ResolvedGraphPath::Header(requested_path));
        }
        if self.provider_interface_paths.contains_key(&requested_path) {
            return Some(ResolvedGraphPath::ProviderInterface(requested_path));
        }

        // Source-backed package public dependencies can use a public prefix path that differs from the
        // concrete root-file header path. Accept those public edges without treating them as
        // graph nodes.
        if self.is_source_package_public_export_path(requested_path, string_table, path_fork) {
            return Some(ResolvedGraphPath::SourcePackagePublicExport(requested_path));
        }

        None
    }

    fn source_order_for_requested_path(
        &self,
        requested_path: PathId,
        string_table: &StringTable,
        path_fork: &PathInternerFork,
    ) -> Option<usize> {
        let resolved_path =
            match self.resolve_requested_path(requested_path, string_table, path_fork)? {
                ResolvedGraphPath::Header(path) => path,
                ResolvedGraphPath::ProviderInterface(_)
                | ResolvedGraphPath::SourcePackagePublicExport(_) => return None,
            };

        self.source_order_by_path.get(&resolved_path).copied()
    }

    fn sorted_dependency_edges_for_header(
        &self,
        header: &Header,
        string_table: &StringTable,
        path_fork: &PathInternerFork,
    ) -> Vec<ResolvedDependencyEdge> {
        let source = header.tokens.source();

        // Repeated occurrences of one target and fact share an edge, but distinct facts must
        // survive for the Stage 3 sort and Stage 4 prerequisites.
        let mut edges = Vec::with_capacity(header.local_ordering_hints.len());
        for hint in &header.local_ordering_hints {
            let mut edge =
                self.resolve_dependency_edge(header, source, hint, string_table, path_fork);
            edge.fact = hint.fact();
            edge.site = hint.occurrence_span();
            edges.push(edge);
        }

        let mut scratch = Vec::new();
        edges.sort_by(|left, right| {
            let left_order = self.source_order_for_edge(left);
            let right_order = self.source_order_for_edge(right);

            left_order
                .cmp(&right_order)
                .then_with(|| {
                    let left_text =
                        path_fork.render_portable(left.requested_path, string_table, &mut scratch);
                    let right_text =
                        path_fork.render_portable(right.requested_path, string_table, &mut scratch);
                    left_text.cmp(&right_text)
                })
                .then_with(|| match (left.site, right.site) {
                    (Some(left), Some(right)) => {
                        use crate::compiler_frontend::headers::hint_span_order_range;
                        hint_span_order_range(left).cmp(&hint_span_order_range(right))
                    }
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                })
        });
        let mut seen_targets = FxHashSet::default();
        edges.retain(|edge| {
            edge.resolved_path
                .is_none_or(|path| seen_targets.insert((path, edge.fact)))
        });

        edges
    }
    fn resolve_dependency_edge(
        &self,
        header: &Header,
        source: SourceId,
        hint: &LocalDeclarationOrderingHint,
        string_table: &StringTable,
        path_fork: &PathInternerFork,
    ) -> ResolvedDependencyEdge {
        // Stage 3 turns a retained local declaration-ordering hint into a sortable graph edge.
        // It consumes the typed hint rather than reconstructing the requested path from
        // RetainedDependencyClause or source syntax. Content hints resolve their exact graph key
        // through the Stage 0 resolved-reference table instead of re-deriving the authored
        // spelling, so a module-relative authored occurrence still targets the canonical
        // content constant.
        // Content-source hints carry the exact authored path span because synthetic `content`
        // headers intentionally have deferred path tables. Reading a generated header's token
        // stream here would reopen a detached path-table owner and can panic at the stage boundary.
        let span = if hint.origin() == LocalDeclarationOrderingHintOrigin::ContentSource
            || hint.origin() == LocalDeclarationOrderingHintOrigin::QualifiedReference
        {
            hint.occurrence_span().or(header.name_span)
        } else {
            header.name_span
        };
        let requested_path = if hint.origin() == LocalDeclarationOrderingHintOrigin::ContentSource {
            let Some(resolved_path) = self
                .content_source_targets
                .content_header_path(hint, source)
            else {
                return ResolvedDependencyEdge {
                    site: None,
                    fact: OrderingFact::TypeValue,
                    requested_path: hint.path(),
                    resolved_path: None,
                    span,
                    source_order: None,
                    kind: DependencyEdgeKind::MissingContentSource,
                };
            };

            resolved_path
        } else {
            hint.path()
        };

        let source_order =
            self.source_order_for_requested_path(requested_path, string_table, path_fork);

        match self.resolve_requested_path(requested_path, string_table, path_fork) {
            Some(ResolvedGraphPath::Header(resolved_path)) => ResolvedDependencyEdge {
                site: None,
                fact: OrderingFact::TypeValue,
                requested_path,
                resolved_path: Some(resolved_path),
                span,
                source_order,
                kind: DependencyEdgeKind::GraphHeader,
            },
            Some(ResolvedGraphPath::SourcePackagePublicExport(resolved_path)) => {
                ResolvedDependencyEdge {
                    site: None,
                    fact: OrderingFact::TypeValue,
                    requested_path,
                    resolved_path: Some(resolved_path),
                    span,
                    source_order,
                    kind: DependencyEdgeKind::SourcePackagePublicExport,
                }
            }
            Some(ResolvedGraphPath::ProviderInterface(resolved_path)) => ResolvedDependencyEdge {
                site: None,
                fact: OrderingFact::TypeValue,
                requested_path,
                resolved_path: Some(resolved_path),
                span,
                source_order,
                kind: DependencyEdgeKind::ProviderInterface,
            },
            None if self.is_same_file_symbol_hint(
                requested_path,
                *self
                    .source_paths_by_source_id
                    .get(&header.tokens.source())
                    .expect("header body range has no prepared source-path identity"),
                path_fork,
            ) =>
            {
                ResolvedDependencyEdge {
                    site: None,
                    fact: OrderingFact::TypeValue,
                    requested_path,
                    resolved_path: None,
                    span,
                    source_order,
                    kind: DependencyEdgeKind::SameFileSymbolHint,
                }
            }
            None if hint.origin() == LocalDeclarationOrderingHintOrigin::ContentSource => {
                ResolvedDependencyEdge {
                    site: None,
                    fact: OrderingFact::TypeValue,
                    requested_path,
                    resolved_path: None,
                    span,
                    source_order,
                    kind: DependencyEdgeKind::MissingContentSource,
                }
            }
            None => ResolvedDependencyEdge {
                site: None,
                fact: OrderingFact::TypeValue,
                requested_path,
                resolved_path: None,
                span,
                source_order,
                kind: DependencyEdgeKind::Missing,
            },
        }
    }

    fn source_order_for_edge(&self, edge: &ResolvedDependencyEdge) -> usize {
        edge.source_order.unwrap_or(usize::MAX)
    }

    fn is_source_package_public_export_path(
        &self,
        path: PathId,
        string_table: &StringTable,
        path_fork: &PathInternerFork,
    ) -> bool {
        let mut scratch = Vec::new();
        let components = path_fork.resolve_components(path, &mut scratch);

        let Some((package_prefix, _)) = match_package_prefix(
            self.source_package_public_exports.keys(),
            components,
            string_table,
        ) else {
            return false;
        };
        let Some(export_name) = path_fork.component(path) else {
            return false;
        };

        self.source_package_public_exports
            .get(package_prefix)
            .is_some_and(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.route.is_none() && entry.export_name == export_name)
            })
    }

    fn is_same_file_symbol_hint(
        &self,
        path: PathId,
        source_file: PathId,
        path_fork: &PathInternerFork,
    ) -> bool {
        path_fork.parent(path) == Some(source_file)
    }
}

struct ResolvedDependencyEdge {
    site: Option<SourceSpan>,
    fact: OrderingFact,
    requested_path: PathId,
    resolved_path: Option<PathId>,
    span: Option<SourceSpan>,
    source_order: Option<usize>,
    kind: DependencyEdgeKind,
}

enum ResolvedGraphPath {
    Header(PathId),
    ProviderInterface(PathId),
    SourcePackagePublicExport(PathId),
}
enum DependencyEdgeKind {
    GraphHeader,
    ProviderInterface,
    SourcePackagePublicExport,
    SameFileSymbolHint,
    /// A content-source hint whose synthetic content constant never became a graph header.
    ///
    /// WHY: Stage 0 retains the user-facing diagnostic for a missing, invalid, or unsupported
    /// content target; ordering must defer to that lane instead of raising a second error.
    MissingContentSource,
    Missing,
}

type VisitResult = Result<(), DiagnosticDraft>;

/// Topologically sort headers and finalize the header-owned module symbol package.
///
/// WHAT: resolves retained hints, sorts top-level declaration headers (non-entry) by the resulting
/// dependency edges, then appends `StartFunction` headers in source order. Builds the
/// `declarations` Vec in sorted order and appends builtin declarations.
///
/// WHY: `StartFunction` is excluded from the dependency graph — it is build-system-only and
/// cannot be imported by other headers. All other headers are sorted by edges resolved from their
/// retained type-surface and constant-initializer hints so AST sees dependencies first.
pub(in crate::compiler_frontend) fn resolve_module_dependencies(
    parsed: BoundModuleHeaders,
    content_source_targets: &ContentSourceTargets,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<SortedHeaders, PreparedFailure> {
    let BoundModuleHeaders {
        headers,
        source_token_owners,
        source_build_config_contracts,
        top_level_const_fragments,
        entry_runtime_fragment_count,
        mut module_symbols,
        binding_environment,
        ..
    } = parsed;
    // Partition: StartFunction headers are appended last, not sorted.
    // WHY: start is build-system-only and has no dependents. Module-root declarations remain graph
    // participants because other modules can depend on their public constants and type surfaces;
    // header dependency visibility, not dependency sorting, owns whether those declarations are visible.
    let mut start_headers: Vec<Header> = Vec::new();
    let top_level_headers: Vec<Header> = headers
        .into_iter()
        .filter_map(|h| {
            if matches!(h.kind, HeaderKind::StartFunction { .. }) {
                start_headers.push(h);
                None
            } else {
                Some(h)
            }
        })
        .collect();
    let dependency_header_count = top_level_headers.len();
    let dependency_edge_count = top_level_headers
        .iter()
        .map(|header| header.local_ordering_hints.len())
        .sum();

    let (mut sorted, dependency_visit_count) = {
        let graph = DependencyGraph::from_headers(
            top_level_headers,
            &module_symbols.source_package_public_exports,
            &binding_environment.imported_declarations_by_local_path,
            content_source_targets,
            &module_symbols.source_paths_by_source_id,
        );
        let mut diagnostic_bag = DiagnosticBag::new();
        // Resolve retained hints and topologically sort the resulting dependency edges.
        let mut tracker = DependencyTracker::new(graph.len());
        // Typed calls can demand any local const callable out of declaration order.
        // Retain hard prerequisites for the declaration scheduler in those modules.
        let has_const_function = graph.ordered_paths().iter().any(|path| {
            graph.header_for_path(path).is_some_and(|header| {
                matches!(&header.kind, HeaderKind::Function { signature, .. }
                if signature.evaluation == CallableEvaluation::Const)
            })
        });
        // Only omitted fields introduce extra dependencies. A supplied slot must not
        // inherit the authored default's edges and create a false declaration cycle.
        // Defaults also need callable contracts and bodies when no module constant uses them:
        // every authored default is completed even if no constructor omits its field.
        let has_custom_default = !has_const_function
            && graph.ordered_paths().iter().any(|path| {
                matches!(
                    graph.header_for_path(path).map(|header| &header.kind),
                    Some(HeaderKind::Custom { members, .. }) if members.has_field_defaults()
                )
            });
        // A Custom Type whose fields depend on a local capacity or alias must publish its exact
        // contract before an earlier constructor types operands against provisional shell types.
        let has_custom_type_prerequisite = !has_const_function
            && !has_custom_default
            && graph.ordered_paths().iter().any(|path| {
                graph.header_for_path(path).is_some_and(|header| {
                    matches!(header.kind, HeaderKind::Custom { .. })
                        && header
                            .local_ordering_hints
                            .iter()
                            .any(|hint| hint.fact() == OrderingFact::TypeValue)
                })
            });
        // A constant-dependent alias resolves before user traits through demand-driven roots so
        // unrelated declarations do not run in the pre-trait alias barrier.
        let has_constant_dependent_alias = !has_const_function
            && !has_custom_default
            && !has_custom_type_prerequisite
            && graph.ordered_paths().iter().any(|path| {
                graph.header_for_path(path).is_some_and(|header| {
                    matches!(header.kind, HeaderKind::TypeAlias { .. })
                        && !header.capacity_references.is_empty()
                })
            });
        if has_const_function
            || has_custom_default
            || has_custom_type_prerequisite
            || has_constant_dependent_alias
        {
            tracker.ordered_dependencies = Some(FxHashMap::default());
        }
        let mut sorted: Vec<Header> = Vec::with_capacity(graph.len());
        for path in graph.ordered_paths() {
            if !tracker.visited.contains(path) && !tracker.reported_cycle_nodes.contains(path) {
                let diagnostic_span = graph
                    .header_for_path(path)
                    .and_then(|header| header.name_span);

                match visit_node(
                    *path,
                    &graph,
                    &mut tracker,
                    &mut sorted,
                    string_table,
                    path_fork,
                    diagnostic_span,
                ) {
                    Ok(()) => {}
                    Err(error) => diagnostic_bag.push(error),
                }
            }
        }

        if diagnostic_bag.has_errors() {
            drop(graph);
            let table = string_table.take_for_handoff();
            let batch = PreparedDiagnosticBatch::capture_with_required_paths(
                diagnostic_bag,
                table,
                None,
                || Some(std::sync::Arc::new(path_fork.shared_table())),
            )
            .map_err(PreparedFailure::from)?;
            return Err(PreparedFailure::Diagnosed(batch));
        }

        module_symbols.const_declaration_prerequisites = tracker.ordered_dependencies;
        (sorted, tracker.visit_count)
    };

    // Append start headers after the sorted top-level headers.
    // WHY: start sees all declarations and cannot be imported, so it must come last.
    sorted.extend(start_headers);

    // Build the complete sorted declaration placeholder list from the topologically
    // ordered headers and append builtins.
    // WHY: declarations must be in sorted order so AST passes see dependencies before dependents.
    module_symbols.build_sorted_declarations(&sorted);

    add_frontend_counter(
        FrontendCounter::DependencyHeaderCount,
        dependency_header_count,
    );
    add_frontend_counter(FrontendCounter::DependencyEdgeCount, dependency_edge_count);
    add_frontend_counter(
        FrontendCounter::DependencyVisitCount,
        dependency_visit_count,
    );

    Ok(SortedHeaders {
        source_token_owners,
        headers: sorted,
        source_build_config_contracts,
        top_level_const_fragments,
        entry_runtime_fragment_count,
        module_symbols,
        binding_environment,
    })
}

/// DFS visit for one module node, pushing clones into `sorted`.
fn visit_node(
    node_path: PathId,
    graph: &DependencyGraph<'_>,
    tracker: &mut DependencyTracker,
    sorted: &mut Vec<Header>,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
    diagnostic_span: Option<SourceSpan>,
) -> VisitResult {
    tracker.visit_count += 1;

    let Some(resolved_graph_path) =
        graph.resolve_requested_path(node_path, string_table, path_fork)
    else {
        return Err(imports::missing_import_target(node_path, diagnostic_span));
    };

    let resolved_path = match resolved_graph_path {
        ResolvedGraphPath::Header(path) => path,
        ResolvedGraphPath::ProviderInterface(path)
        | ResolvedGraphPath::SourcePackagePublicExport(path) => {
            tracker.visited.insert(path);
            return Ok(());
        }
    };

    if tracker.is_in_current_stack(&resolved_path) {
        // Preserve the established primary site: the declaration whose walk entered the cycle.
        // The retained stack labels a bounded suffix in walk order; the re-entered declaration is
        // the primary site, so it is labelled once there rather than again in the chain.
        let Some(cycle_start) = tracker.stack.iter().position(|node| *node == resolved_path) else {
            crate::compiler_bug!(
                CompilerStage::DependencyResolution,
                "dependency ordering re-entered a path that is missing from its own stack"
            );
        };
        let mut diagnostic = project_config::circular_dependency(resolved_path, diagnostic_span);
        // Only the active cycle suffix belongs to this report. Ancestors may still lead
        // to independent failures when visited from another root.
        tracker
            .reported_cycle_nodes
            .extend(tracker.stack[cycle_start..].iter().copied());
        let mut labelled_spans = Vec::new();
        for node in tracker.stack[cycle_start..]
            .iter()
            .copied()
            .chain(std::iter::once(resolved_path))
        {
            let Some(header) = graph.header_for_path(&node) else {
                continue;
            };
            if header.name_span == diagnostic_span || labelled_spans.contains(&header.name_span) {
                continue;
            }
            if labelled_spans.len() == project_config::MAX_CYCLE_PARTICIPANTS {
                break;
            }
            labelled_spans.push(header.name_span);
            diagnostic = diagnostic.with_label(
                header.name_span,
                Some(LabelDraftMessage::DependencyCycleParticipant),
            );
        }
        return Err(diagnostic);
    }

    // The module cannot be published after a cycle. Skip its reported participants
    // during later recovery walks, while continuing to discover independent errors.
    if tracker.reported_cycle_nodes.contains(&resolved_path) {
        return Ok(());
    }

    if !tracker.visited.contains(&resolved_path) {
        let Some(header) = graph.header_for_path(&resolved_path) else {
            let mut scratch = Vec::new();
            crate::compiler_bug!(
                CompilerStage::DependencyResolution,
                "Dependency ordering resolved '{}' but it was missing from the graph.",
                path_fork.render_portable(resolved_path, string_table, &mut scratch)
            );
        };

        // Retain every fact for Stage 4, but sort only on genuine type/value prerequisites.
        // Structural provider edges still follow their existing traversal rules.
        let dependency_edges =
            graph.sorted_dependency_edges_for_header(header, string_table, path_fork);
        if let Some(dependencies) = &mut tracker.ordered_dependencies {
            for edge in &dependency_edges {
                if !matches!(edge.kind, DependencyEdgeKind::GraphHeader) {
                    continue;
                }
                let Some(target) = edge.resolved_path else {
                    continue;
                };
                let dependency = RequiredDependency {
                    path: target,
                    site: edge.site.or(edge.span),
                };
                if let OrderingFact::ParameterDefault(slot) | OrderingFact::FieldDefault(slot) =
                    edge.fact
                {
                    // Defaults retain prerequisites on the owning slot. Typed calls add
                    // bodies and omitted slots later.
                    dependencies.entry(slot).or_default().push(dependency);
                } else {
                    dependencies
                        .entry(resolved_path)
                        .or_default()
                        .push(dependency);
                }
            }
        }
        tracker.enter(resolved_path);
        for edge in &dependency_edges {
            if edge.fact != OrderingFact::TypeValue
                && matches!(edge.kind, DependencyEdgeKind::GraphHeader)
            {
                continue;
            }
            if let Err(error) =
                visit_dependency_edge(edge, graph, tracker, sorted, string_table, path_fork)
            {
                tracker.abandon(&resolved_path);
                return Err(error);
            }
        }

        sorted.push(header.clone());
        tracker.finish(&resolved_path);
    }

    Ok(())
}

fn visit_dependency_edge(
    edge: &ResolvedDependencyEdge,
    graph: &DependencyGraph<'_>,
    tracker: &mut DependencyTracker,
    sorted: &mut Vec<Header>,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> VisitResult {
    match edge.kind {
        DependencyEdgeKind::GraphHeader => {
            let Some(resolved_path) = edge.resolved_path else {
                crate::compiler_bug!(
                    CompilerStage::DependencyResolution,
                    "Dependency edge was classified as a graph header without a resolved path."
                );
            };

            visit_node(
                resolved_path,
                graph,
                tracker,
                sorted,
                string_table,
                path_fork,
                edge.span,
            )
        }

        DependencyEdgeKind::ProviderInterface | DependencyEdgeKind::SourcePackagePublicExport => {
            if let Some(resolved_path) = edge.resolved_path {
                tracker.visited.insert(resolved_path);
            }

            Ok(())
        }

        DependencyEdgeKind::SameFileSymbolHint => {
            // Same-file named-type edges are only ordering hints while header parsing is still
            // discovering the file. If the target never materializes as a header, let later type
            // resolution emit the user-facing "Unknown type" diagnostic.
            Ok(())
        }

        DependencyEdgeKind::MissingContentSource => {
            // A content target that never materialized is diagnosed through the Stage 0
            // resolved-reference lane (missing, invalid, or unsupported target), so ordering
            // defers instead of raising a second error for the same occurrence.
            Ok(())
        }

        DependencyEdgeKind::Missing => Err(imports::missing_import_target(
            edge.requested_path,
            edge.span,
        )),
    }
}

#[cfg(test)]
#[path = "tests/module_dependencies_tests.rs"]
mod module_dependencies_tests;
