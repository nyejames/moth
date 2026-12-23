//! Header-stage binding environment data shapes.
//!
//! WHAT: defines `FileVisibility` and `HeaderBindingEnvironment`, the per-file visibility maps
//! produced by header binding preparation and consumed by dependency sorting and AST.
//! WHY: after header parsing, every source file needs a stable, complete visibility snapshot
//! so later stages do not rebuild dependency bindings or rediscover top-level symbols.
//! MUST NOT: parse executable bodies, fold constants, or perform AST semantic validation.

use crate::compiler_frontend::builder_root_slots::PackageTypeExport;
use crate::compiler_frontend::canonical_type_identity::CanonicalEvidenceIdentity;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, NamespaceMemberRole, NamespaceRecordKind,
};
use crate::compiler_frontend::external_packages::ExternalSymbolId;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_interface::{PublicDeclarationRecord, PublicEvidenceRecord};
use crate::compiler_frontend::semantic_identity::{
    ModulePrivateExecutableIdentity, OriginDeclarationId, OriginFunctionId,
};
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;

use super::qualified_targets::{QualifiedReferenceTargets, ResolvedQualifiedReference};

/// A member of a namespace record that is valid in value/expression context.
#[derive(Clone, Debug)]
pub(crate) enum NamespaceValueMember {
    SourceDeclaration(SourceDeclarationTarget),
    ExternalSymbol(ExternalSymbolId),
}

/// A member of a namespace record that is valid in type context.
#[derive(Clone, Debug)]
pub(crate) enum NamespaceTypeMember {
    SourceDeclaration(SourceDeclarationTarget),
    ExternalSymbol(ExternalSymbolId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NamespaceRecordSource {
    SourceFile(PathId),
    ExternalPackage(StringId),
}

/// A field-access-only namespace binding record built from one dependency surface.
///
/// WHAT: maps member names to their resolved targets so AST can resolve
/// `namespace.member` and `namespace.Type` without rebuilding binding visibility.
/// WHY: namespace bindings expose value and type members separately; mixing them
/// in the wrong context produces targeted diagnostics. External package surfaces
/// can additionally expose child namespace records for nested symbol paths.
/// BOUNDARY: source and public export namespace records remain shallow; child namespaces
/// are only built from external package symbol paths.
#[derive(Clone, Debug)]
pub(crate) struct NamespaceRecord {
    pub(crate) value_members: FxHashMap<StringId, NamespaceValueMember>,
    pub(crate) type_members: FxHashMap<StringId, NamespaceTypeMember>,
    /// Child namespace records for external package surfaces that expose nested
    /// namespaces such as `io.input`.
    ///
    /// WHAT: maps a namespace member name to its own namespace record, allowing
    /// nested dotted paths to be represented at header/binding visibility without
    /// creating runtime namespace values.
    /// WHY: external packages can register multi-component symbol paths; this tree
    /// mirrors those paths so later phases can walk them by dotted name.
    /// BOUNDARY: source and public export namespace records remain shallow; child namespaces
    /// are only populated from external package symbol paths.
    pub(crate) child_namespaces: FxHashMap<StringId, NamespaceRecord>,
    /// Where this namespace record originated.
    ///
    /// WHAT: records whether the record was built from a source file, a public export, or an
    /// external package surface. AST uses this to produce the correct diagnostic for
    /// nested traversal attempts: source and public export records are shallow, so any
    /// second dot is rejected with the existing `nested_traversal` diagnostic, while
    /// external records may expose child namespaces.
    /// WHY: the record structure itself does not encode origin; keeping origin here lets
    /// value-position traversal respect the source/public export shallow boundary without
    /// rebuilding binding visibility in the expression parser.
    pub(crate) record_source: NamespaceRecordSource,
    /// Authored `@path` from the dependency clause that bound this record.
    ///
    /// WHAT: the source-visible clause path, not the internal registry path.
    /// WHY: qualification guidance must suggest a clause that can actually resolve.
    pub(crate) authored_clause_path: Option<StringId>,
}

impl NamespaceRecord {
    /// Create an empty namespace record with the given origin.
    ///
    /// WHAT: helper used by record builders and tests to start a fresh record.
    /// WHY: every record must carry its origin so AST traversal can distinguish
    /// shallow source/public export records from recursive external package records.
    pub(crate) fn empty(record_source: NamespaceRecordSource) -> Self {
        Self {
            value_members: FxHashMap::default(),
            type_members: FxHashMap::default(),
            child_namespaces: FxHashMap::default(),
            record_source,
            authored_clause_path: None,
        }
    }

    /// Direct member names of this exact node for one diagnostic role.
    ///
    /// WHAT: plain collect of the matching map keys. Sorting and dedup live in the
    /// diagnostic constructors.
    /// WHY: value, type, and nested producers share one candidate source.
    pub(crate) fn member_names_for_role(&self, role: NamespaceMemberRole) -> Vec<StringId> {
        match role {
            NamespaceMemberRole::Value => self.value_members.keys().copied().collect(),
            NamespaceMemberRole::Type => self.type_members.keys().copied().collect(),
            NamespaceMemberRole::ChildNamespace => self.child_namespaces.keys().copied().collect(),
        }
    }

    /// Origin kind of this exact namespace node.
    pub(crate) fn kind(&self) -> NamespaceRecordKind {
        match self.record_source {
            NamespaceRecordSource::SourceFile(_) => NamespaceRecordKind::Source,
            NamespaceRecordSource::ExternalPackage(_) => NamespaceRecordKind::ExternalPackage,
        }
    }
}

/// Result of looking up one dotted name inside a namespace record.
///
/// WHAT: tells the caller whether the name leads to another namespace, a value leaf,
/// a type leaf, or is absent. The caller decides how to report each case based on
/// position in the dotted path.
/// WHY: traversal and diagnostics are separate concerns; this enum lets the parser
/// loop stay readable while the lookup details live in one place.
/// BOUNDARY: this is shared between value-position namespace access and type-position
/// namespace resolution; keep it near `NamespaceRecord` so both stages use the same
/// member-classification semantics.
pub(crate) enum NamespaceMemberLookup<'a> {
    ChildNamespace(&'a NamespaceRecord),
    Value(&'a NamespaceValueMember),
    Type,
    Missing,
}

/// Look up one member name in a namespace record.
///
/// WHAT: searches child namespaces first, then value members, then type members.
/// WHY: namespace slots are exclusive in the record builder, so at most one branch
/// can match; the order only affects which diagnostic the caller produces when a
/// name is both a namespace and a leaf (which cannot happen for valid records).
pub(crate) fn lookup_namespace_member<'a>(
    record: &'a NamespaceRecord,
    name: StringId,
) -> NamespaceMemberLookup<'a> {
    if let Some(child) = record.child_namespaces.get(&name) {
        return NamespaceMemberLookup::ChildNamespace(child);
    }

    if let Some(value_member) = record.value_members.get(&name) {
        return NamespaceMemberLookup::Value(value_member);
    }

    if record.type_members.contains_key(&name) {
        return NamespaceMemberLookup::Type;
    }

    NamespaceMemberLookup::Missing
}

/// One receiver method made visible to a source file.
///
/// WHAT: stores the canonical function path plus the dependency/declaration span that made the
/// method visible.
/// WHY: receiver methods live in the receiver-call namespace rather than the ordinary value
/// namespace, so they need their own visibility entries and diagnostics.
#[derive(Clone, Debug)]
pub(crate) struct ReceiverMethodVisibility {
    pub(crate) target: SourceFunctionTarget,
    pub(crate) span: Option<SourceSpan>,
}

/// One source declaration visible in a consumer file.
///
/// Local declarations retain their module-local path handle. Imported declarations retain the
/// stable origin selected from a completed provider interface plus a consumer-local path handle
/// used only to index projected AST facts.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SourceDeclarationTarget {
    Local(PathId),
    Imported {
        origin: OriginDeclarationId,
        local_path: PathId,
    },
}

impl SourceDeclarationTarget {
    pub(crate) fn local_path(&self) -> &PathId {
        match self {
            Self::Local(path)
            | Self::Imported {
                local_path: path, ..
            } => path,
        }
    }
}

impl std::ops::Deref for SourceDeclarationTarget {
    type Target = PathId;

    fn deref(&self) -> &Self::Target {
        self.local_path()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SourceFunctionTarget {
    Local(PathId),
    Imported {
        origin: OriginFunctionId,
        local_path: PathId,
    },
    Generated {
        identity: crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity,
        local_path: PathId,
    },
    ModulePrivate {
        identity: ModulePrivateExecutableIdentity,
        local_path: PathId,
    },
}

impl SourceFunctionTarget {
    pub(crate) fn local_path(&self) -> &PathId {
        match self {
            Self::Local(path)
            | Self::Imported {
                local_path: path, ..
            }
            | Self::Generated {
                local_path: path, ..
            }
            | Self::ModulePrivate {
                local_path: path, ..
            } => path,
        }
    }

    /// Whether both targets name the same executable declaration.
    ///
    /// WHAT: imported targets compare by stable provider origin; every other target compares by
    ///       its canonical local path.
    /// WHY: one imported method declaration can be bound through several consumer-local aliases,
    ///      so an imported target's local path identifies a binding, not the method.
    pub(crate) fn same_function_declaration(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Imported { origin: left, .. }, Self::Imported { origin: right, .. }) => {
                left == right
            }
            _ => self.local_path() == other.local_path(),
        }
    }
}

impl std::ops::Deref for SourceFunctionTarget {
    type Target = PathId;

    fn deref(&self) -> &Self::Target {
        self.local_path()
    }
}

/// Per-file visible-name environment.
///
/// WHAT: maps the names visible in one source file to their resolved targets.
/// WHY: AST `ScopeContext` consumes this directly instead of rebuilding binding visibility.
///
/// Includes same-file declarations, source dependencies, external symbols, type aliases, and
/// builtin/prelude reservations. Name collision policy is enforced during construction.
#[derive(Clone, Debug, Default)]
pub(crate) struct FileVisibility {
    /// Declaration paths that are visible in this file (including builtins).
    /// Used as an access gate for permission checks.
    ///
    /// WHY: AST scopes gate every name lookup through this set and a body scope that declares a
    /// local needs its own copy. Sharing the header-built set by handle means only a scope that
    /// actually mutates it pays for one, instead of every scope copying the whole module's paths.
    pub(crate) visible_declaration_paths: Arc<FxHashSet<PathId>>,

    /// Source-visible names → canonical declaration path.
    /// Includes same-file declarations and imported source symbols (aliased or not).
    pub(crate) visible_source_names: FxHashMap<StringId, SourceDeclarationTarget>,

    /// Type aliases: local visible name → canonical type alias path.
    pub(crate) visible_type_alias_names: FxHashMap<StringId, SourceDeclarationTarget>,

    /// Trait declarations: local visible name → canonical trait path.
    ///
    /// WHY: traits are compile-time contracts, not value declarations or datatypes. Keeping them
    /// in their own map lets conformances and generic bounds resolve imported trait names without
    /// making `TRAIT` usable as a normal type annotation.
    pub(crate) visible_trait_names: FxHashMap<StringId, SourceDeclarationTarget>,

    /// External package functions/types/constants visible from this file.
    /// Populated by explicit virtual-package dependencies and prelude symbols.
    pub(crate) visible_external_symbols: FxHashMap<StringId, ExternalSymbolId>,

    /// Authored spans in this file for names bound to a dependency or external declaration.
    ///
    /// WHY: a duplicate-declaration label must point at the spelling the user wrote here, which
    /// may be an alias whose declaration lives in another file. Same-file declarations keep
    /// their spans on their own owners and must not be duplicated into this map; prelude symbols
    /// and namespace aliases have no authored span and therefore have no entry.
    pub(crate) dependency_binding_spans: FxHashMap<StringId, SourceSpan>,

    /// Authored declaration spans for this file's entry-body runtime bindings.
    ///
    /// WHAT: records top-level runtime assignment names, which are not module declarations and
    ///       therefore never enter `visible_source_names`.
    /// WHY: a constant context that names one of them reports a non-constant reference with a
    ///      label at the authored binding instead of an unknown-name diagnostic.
    pub(crate) start_body_binding_spans: FxHashMap<StringId, SourceSpan>,

    /// Namespace namespace binding records visible in this file.
    /// Populated by bare `@path` and `@path as alias` syntax.
    pub(crate) visible_namespace_records: FxHashMap<StringId, NamespaceRecord>,

    /// Receiver methods visible in this file.
    /// Key is the source method name.
    /// Value is the list of canonical function paths with that local name.
    /// WHY: receiver methods are callable only through receiver syntax, not as free
    ///      functions or dependency-namespace value members. Binding preparation derives
    ///      this map from visible receiver types so AST lookup can filter the
    ///      module-wide catalog by file.
    ///      Multiple paths per name are needed because different receiver types can
    ///      share a method name (e.g. Person.name and Company.name).
    ///      Only same-file nominal receiver types contribute source-authored methods;
    ///      builtins, external types, and types declared in other files do not.
    pub(crate) visible_receiver_methods: FxHashMap<StringId, Vec<ReceiverMethodVisibility>>,
}

impl FileVisibility {
    /// The one visible namespace that has this name as a direct value member.
    ///
    /// WHAT: used only after an unqualified value lookup has already failed.
    /// Returns `None` when zero or several namespaces expose the name.
    /// WHY: qualification guidance must not choose arbitrarily among colliding aliases.
    pub(crate) fn unique_namespace_with_value_member(
        &self,
        name: StringId,
    ) -> Option<(StringId, &NamespaceRecord)> {
        let mut found = None;
        for (alias, record) in &self.visible_namespace_records {
            if !record.value_members.contains_key(&name) {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some((*alias, record));
        }
        found
    }
}

/// Header-built binding environment for the entire module.
///
/// WHAT: collects one `FileVisibility` per parsed source file.
/// WHY: dependency sorting and AST need stable per-file visibility without rebuilding binding
/// semantics in later stages.
#[derive(Debug, Default)]
pub(crate) struct HeaderBindingEnvironment {
    /// One shared visibility package per source file.
    ///
    /// WHY: every AST pass that walks headers needs the visibility of the file each header came
    /// from. Handing out a handle keeps that lookup free, so a module with many declarations in
    /// one file does not copy its whole visibility package once per declaration.
    pub(crate) file_visibility_by_source: FxHashMap<PathId, Arc<FileVisibility>>,
    /// Consumer-local declaration paths mapped to their stable provider origins.
    ///
    /// WHAT: aliases and namespace members reference the one record stored under
    ///       [`HeaderBindingEnvironment::imported_declarations_by_origin`] rather than duplicating a
    ///       complete declaration payload per local path.
    pub(crate) imported_declarations_by_local_path: FxHashMap<PathId, OriginDeclarationId>,
    /// Consumer-authored import-site spans keyed by the projected local declaration path.
    ///
    /// WHAT: the selected-name span from the direct-selection or qualified-reference clause.
    /// WHY: imported declarations cross the interface boundary without provider source spans, but
    ///      a consumer diagnostic can still point at the binding that introduced the callee.
    pub(crate) imported_declaration_spans_by_local_path: FxHashMap<PathId, SourceSpan>,
    /// Exported types which direct root inserts receive, each with its local declaration path.
    ///
    /// The path is registered for projection only. No file sees a name for it.
    pub(crate) root_receivers: Vec<(PackageTypeExport, PathId)>,
    /// Unselected trait and evidence roots can still pull default graphs into the consumer.
    /// Two facades of one module need not expose the same roots.
    pub(crate) imported_trait_spans: FxHashMap<OriginDeclarationId, SourceSpan>,
    pub(crate) imported_evidence_spans: FxHashMap<CanonicalEvidenceIdentity, SourceSpan>,
    /// Requester site for generated imports and evidence-only closure roots without a binding.
    pub(crate) imported_projection_request_span: Option<SourceSpan>,
    /// Identity domain of the generated request site, when different from this module.
    pub(crate) imported_projection_request_owner:
        Option<crate::compiler_frontend::source::FrozenIdentityHandle>,
    /// Resolved targets for authored expression-qualified references.
    ///
    /// WHAT: one shared map with one entry per `(owning source, authored path row)` occurrence.
    ///       Imported entries also register their consumer-local path in
    ///       `imported_declarations_by_local_path` so AST projects the declaration without
    ///       receiving a visible local name.
    /// WHY: AST lowering, value services and Stage 3 ordering consume the binding proved here;
    ///      neither may look the selected name up by text or probe provider state again. Sharing
    ///      one handle keeps a module-wide map from being deep-copied per consumer.
    pub(crate) qualified_reference_targets: Arc<QualifiedReferenceTargets>,
    /// Stable declaration closure supplied by completed provider interfaces.
    ///
    /// AST projects these records into consumer-local semantic handles. Keeping the stable
    /// records here lets nested canonical types resolve without retaining or reopening donor
    /// syntax, AST, HIR or donor-local `TypeId` values.
    pub(crate) imported_declarations_by_origin: FxHashMap<
        crate::compiler_frontend::semantic_identity::OriginDeclarationId,
        PublicDeclarationRecord,
    >,
    /// Stable reusable evidence supplied by imported provider interfaces, keyed by canonical
    /// evidence identity.
    ///
    /// Equal records deduplicate; differing records claiming one identity fail before AST
    /// projection.
    pub(crate) imported_evidence_by_identity:
        FxHashMap<CanonicalEvidenceIdentity, PublicEvidenceRecord>,
    /// Stable concrete call summaries supplied by imported provider interfaces, keyed by
    /// function origin.
    ///
    /// Local function contracts reference these summaries by origin instead of cloning the
    /// summary payload per alias or receiver method.
    pub(crate) imported_call_summaries_by_origin: FxHashMap<OriginFunctionId, PublicCallSummary>,
    pub(crate) imported_ordered_descriptors: FxHashMap<
        OriginFunctionId,
        Arc<crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor>,
    >,
    pub(crate) imported_functions_by_local_path: FxHashMap<PathId, ImportedFunctionContract>,
}

#[derive(Clone, Debug)]
pub(crate) struct ImportedFunctionContract {
    pub(crate) target: SourceFunctionTarget,
}

impl FileVisibility {
    /// Mutable access to the visible-declaration gate while binding construction runs.
    ///
    /// WHY: the gate is published as a shared handle, but only binding construction writes to
    /// it and it holds the sole reference at that point, so this never copies the set.
    pub(crate) fn visible_declaration_paths_mut(&mut self) -> &mut FxHashSet<PathId> {
        Arc::make_mut(&mut self.visible_declaration_paths)
    }
}

impl HeaderBindingEnvironment {
    /// Return the visibility map for a parsed source file.
    ///
    /// WHY: missing visibility means header preparation failed to populate its stage contract.
    /// This should only happen if a file was added to `module_file_paths` without running
    /// binding environment construction.
    pub(crate) fn visibility_for(
        &self,
        source_file: &PathId,
    ) -> Result<&Arc<FileVisibility>, InfrastructureFailure> {
        self.file_visibility_by_source.get(source_file).ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::HeaderParsing, format!(
                "Missing visibility entry for source file. This is a compiler bug: header parsing did not produce a visibility map for '{source_file:?}'."
            ))
        })
    }

    /// Resolve one authored expression-qualified reference by its owning source and path row.
    ///
    /// WHAT: the exact lookup Stage 3 and AST use. It returns `None` only for a path row that was
    ///       not recognized as a qualified occurrence.
    /// WHY: the map key is file-local path syntax plus source identity, so the caller never
    ///      reconstructs a selected name or a provider path from tokens.
    pub(crate) fn qualified_reference_target(
        &self,
        source: SourceId,
        path_syntax: PathSyntaxId,
    ) -> Option<&ResolvedQualifiedReference> {
        self.qualified_reference_targets.get(&(source, path_syntax))
    }
}
