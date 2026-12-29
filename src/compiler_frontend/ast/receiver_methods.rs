//! Receiver-method catalogue, authored access, and shared diagnostics.
//!
//! Pending and completed methods share the same access rules. The complete catalogue also
//! records private methods for declaration checks and replay of exact authored calls.
//!
//! Source-authored methods belong to the nominal's authored module, or to its own root-local
//! file. Builtin and external receivers use compiler-owned operations or free functions.

use crate::compiler_frontend::ast::ast_nodes::{ChoiceVariant, Declaration};
use crate::compiler_frontend::ast::generic_bounds::NominalDemand;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::type_resolution::ResolvedFunctionSignature;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastTarget;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::invalid_receiver_call;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    duplicate_receiver_method, invalid_receiver_declaration,
};
use crate::compiler_frontend::compiler_messages::{
    InvalidReceiverCallReason, InvalidReceiverDeclarationReason,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::ReceiverKey;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::GenericParameterListId;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::headers::module_symbols::{ModuleSymbols, share_authored_module};
use crate::compiler_frontend::headers::parse_file_headers::{FileRole, Header, HeaderKind};
use crate::compiler_frontend::semantic_identity::OriginFunctionId;
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::evidence::TraitEvidenceEnvironment;
use crate::compiler_frontend::traits::ids::{TraitId, TraitRequirementId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

pub(crate) enum ReceiverMethodCatalogError {
    Diagnostic(DiagnosticDraft),
    Infrastructure(Box<InfrastructureFailure>),
}

impl From<DiagnosticDraft> for ReceiverMethodCatalogError {
    fn from(diagnostic: DiagnosticDraft) -> Self {
        ReceiverMethodCatalogError::Diagnostic(diagnostic)
    }
}

impl From<InfrastructureFailure> for ReceiverMethodCatalogError {
    fn from(error: InfrastructureFailure) -> Self {
        ReceiverMethodCatalogError::Infrastructure(Box::new(error))
    }
}

/// Canonical metadata for one receiver method declaration.
#[derive(Clone)]
pub(crate) struct ReceiverMethodEntry {
    pub(crate) function_path: PathId,
    pub(crate) receiver: ReceiverKey,
    pub(crate) source_file: PathId,
    /// Authored method-name span for local declarations, used when validating attachment before
    /// the final catalogue pass. Imported and materialised entries carry `None`.
    pub(crate) declaration_span: Option<SourceSpan>,
    pub(crate) receiver_mutable: bool,
    pub(crate) evaluation: CallableEvaluation,
    /// Stable provider identity for a method captured across a module boundary.
    pub(crate) imported_origin: Option<OriginFunctionId>,
    /// Whether a value of `receiver` carries this method into the owning module.
    ///
    /// WHAT: true for the module's own receiver methods, for public methods projected from imported
    /// nominals, and for methods that a materialised body could reach by value in its original
    /// authored scope. False for a method installed only for exact dispatch by function path.
    /// WHY: value-carried lookup must not expose a provider-private method just because a
    /// materialised body calls it. Path-only rows are also excluded from bare-call diagnostics.
    pub(crate) value_carried: bool,
    pub(crate) signature: FunctionSignature,
}

/// Template-only argument correspondence. The selected AST walk determines which
/// sites execute; validation of a dead region must not itself create an effect.
#[derive(Clone)]
pub(crate) enum TemplateCall {
    BoundMethod {
        parameter: usize,
        trait_id: TraitId,
        requirement: TraitRequirementId,
    },
    Forward {
        callee: PathId,
        slots: Box<[(usize, usize)]>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ConversionProbeResolution {
    DeclaringMatch,
    AfterSubstitution,
}

type ConversionProbe = (TypeId, TraitId, ConversionProbeResolution);
type CheckedConversion = (TypeId, Option<GenericParameterListId>, Option<PathId>);

#[derive(Clone, Copy, Default)]
struct AuthoredReceiverScope {
    package: Option<PathId>,
    module: Option<PathId>,
    root_local: bool,
}

impl AuthoredReceiverScope {
    fn shares_owner(self, other: Self) -> bool {
        share_authored_module(self.package, self.module, other.package, other.module)
    }
}

#[derive(Clone, Copy)]
pub(super) struct AuthoredReceiverSelection {
    pub(super) facade: PathId,
    pub(super) span: SourceSpan,
}

/// Source access is independent of the executable origin: a standalone executable can
/// contain foreign facade declarations. The same selected receiver/name keys authorize
/// pending and ready contracts; completion checks the actual catalogue before projection.
#[derive(Default)]
pub(crate) struct AuthoredReceiverAccess {
    sources: FxHashMap<PathId, AuthoredReceiverScope>,
    pub(super) selections: FxHashMap<(PathId, StringId), Vec<AuthoredReceiverSelection>>,
    /// Only queried after member lookup failed. These names never enter the catalogue.
    pub(super) imported_unselected_sites:
        FxHashMap<(PathId, StringId), (SourceSpan, FrozenIdentityHandle)>,
    pub(super) flattened: bool,
}

impl AuthoredReceiverAccess {
    pub(super) fn from_symbols(symbols: &ModuleSymbols) -> Self {
        // Private storage needs the same author scopes even in modules without methods.
        // Owned bodies in an ordinary compilation already share one boundary; still retain
        // authored root-local targets. A helper selected to run a synthetic entry remains shared,
        // and reached facades have the same author access as when active.
        let sources = symbols
            .file_roles_by_source
            .iter()
            .map(|(&source, role)| {
                (
                    source,
                    AuthoredReceiverScope {
                        package: symbols
                            .file_package_membership
                            .get(&source)
                            .and_then(|prefix| symbols.source_package_root_files.get(prefix))
                            .copied(),
                        module: symbols.file_module_membership.get(&source).copied(),
                        root_local: role.is_module_root(),
                    },
                )
            })
            .collect();
        Self {
            sources,
            selections: FxHashMap::default(),
            imported_unselected_sites: FxHashMap::default(),
            flattened: symbols
                .file_roles_by_source
                .values()
                .any(|role| matches!(role, FileRole::ReachedApiFacadeRoot(_))),
        }
    }

    pub(super) fn sources_share_owner(&self, first: PathId, second: PathId) -> bool {
        self.sources
            .get(&first)
            .zip(self.sources.get(&second))
            .is_some_and(|(&first, &second)| first.shares_owner(second))
    }

    /// Resolving aliases supplies a canonical receiver path, but grants no attachment rights.
    pub(super) fn validate_attachment_owner(
        &self,
        receiver: &ReceiverKey,
        method_source_file: PathId,
        nominal_source_by_path: &FxHashMap<PathId, PathId>,
        span: Option<SourceSpan>,
    ) -> Result<PathId, DiagnosticDraft> {
        let reason = match receiver {
            ReceiverKey::Custom(path) => {
                // The receiver is already resolved. A projected type has no local owner,
                // so reject it exactly as a foreign authored type in a standalone build.
                if let Some(&owner_file) = nominal_source_by_path.get(path)
                    && let Some(&owner) = self.sources.get(&owner_file)
                    && let Some(&method) = self.sources.get(&method_source_file)
                    && (owner_file == method_source_file
                        || (!owner.root_local && !method.root_local && method.shares_owner(owner)))
                {
                    return Ok(owner_file);
                }
                InvalidReceiverDeclarationReason::NonlocalSourceType
            }
            ReceiverKey::External(_) => InvalidReceiverDeclarationReason::ExternalOpaqueType,
            ReceiverKey::BuiltinScalar(_) => InvalidReceiverDeclarationReason::BuiltinScalarType,
        };
        Err(invalid_receiver_declaration(reason, span))
    }

    pub(crate) fn allows_source_method(
        &self,
        requester: Option<PathId>,
        owner: PathId,
        receiver: &ReceiverKey,
        name: StringId,
    ) -> bool {
        let Some(requester) = requester else {
            return true; // complete-catalogue declaration probes
        };
        let Some(&owner_scope) = self.sources.get(&owner) else {
            return true; // projected contracts and already-filtered bodies
        };
        self.shares_method_scope_with(requester, owner, owner_scope)
            || self.is_selected(receiver, name)
    }

    pub(super) fn shares_method_scope(&self, requester: PathId, owner: PathId) -> bool {
        self.sources.get(&owner).is_some_and(|&owner_scope| {
            self.shares_method_scope_with(requester, owner, owner_scope)
        })
    }

    fn shares_method_scope_with(
        &self,
        requester: PathId,
        owner: PathId,
        owner_scope: AuthoredReceiverScope,
    ) -> bool {
        requester == owner
            || (!owner_scope.root_local
                && self
                    .sources
                    .get(&requester)
                    .is_some_and(|requester| requester.shares_owner(owner_scope)))
    }

    pub(super) fn is_selected(&self, receiver: &ReceiverKey, name: StringId) -> bool {
        matches!(receiver, ReceiverKey::Custom(path) if self.selections.contains_key(&(*path, name)))
    }

    /// A requester-wide optional probe has no lexical authorization for an owner-private
    /// method in a flattened executable. Such a requester may still supply exact evidence.
    pub(super) fn allows_ambient_probe(&self, entry: &ReceiverMethodEntry, name: StringId) -> bool {
        !self.flattened
            || entry.imported_origin.is_some()
            || !self.sources.contains_key(&entry.source_file)
            || self.is_selected(&entry.receiver, name)
    }
}

/// Receiver-method lookup tables used by parser and diagnostics.
#[derive(Clone, Default)]
pub(crate) struct ReceiverMethodCatalog {
    pub(crate) authored_access: Rc<AuthoredReceiverAccess>,
    /// Successful proofs are local to this completed receiver surface. Freezing a requester
    /// copies only the selected members, never these lookup indexes.
    pub(crate) demanded: RefCell<TraitEvidenceEnvironment>,
    /// Methods a template directly selects, including on open receiver types.
    pub(crate) template_methods: RefCell<FxHashMap<GenericParameterListId, FxHashSet<PathId>>>,
    /// Closed selections that replay in this template, not every proof cached in the module.
    pub(crate) template_evidence:
        RefCell<FxHashMap<GenericParameterListId, FxHashSet<(TypeId, TraitId)>>>,
    pub(crate) active_nominal_demands: RefCell<Vec<NominalDemand>>,
    pub(crate) template_calls: RefCell<FxHashMap<SourceSpan, TemplateCall>>,
    /// Only receivers with both conventional names for a target can conflict after substitution.
    pub(crate) conversion_pairs: OnceCell<FxHashMap<PathId, Vec<BuiltinCastTarget>>>,
    pub(crate) checked_conversions: RefCell<FxHashSet<CheckedConversion>>,
    pub(crate) demanded_in_source: RefCell<FxHashSet<(TypeId, TraitId, PathId)>>,
    /// Optional receiver limits reached by conversion pairs in an open application.
    pub(crate) template_conversion_probes:
        RefCell<FxHashMap<GenericParameterListId, FxHashSet<ConversionProbe>>>,
    /// Positive checks for those limits. Used only by speculative conversion probes.
    pub(crate) conversion_probe_matches: FxHashSet<(TypeId, TraitId)>,
    pub(crate) by_receiver_and_name: FxHashMap<(ReceiverKey, StringId), Vec<ReceiverMethodEntry>>,
    /// Index by bare method name for "called as free function" diagnostics.
    ///
    /// WHAT: maps a method name to all receiver methods with that name, regardless of receiver
    /// type, so that `method(value)` can produce a targeted diagnostic.
    /// The conversion check uses this index to seed possible pairs, never to select a method.
    pub(crate) by_method_name: FxHashMap<StringId, Vec<ReceiverMethodEntry>>,
    /// Maps canonical function path to its receiver-method entry.
    /// Exact selected calls and generic replay use this index independently of name visibility.
    pub(crate) by_function_path: FxHashMap<PathId, ReceiverMethodEntry>,
    /// Provider sites never enter the locally resolved receiver signatures.
    pub(crate) imported_method_sites: FxHashMap<PathId, (SourceSpan, FrozenIdentityHandle)>,
}

impl ReceiverMethodCatalog {
    /// Field-only proofs do not depend on which file demanded them.
    pub(super) fn has_source_scope(&self, source: PathId) -> bool {
        !self.by_function_path.is_empty()
            && self.authored_access.sources.len() > 1
            && self.authored_access.sources.contains_key(&source)
    }

    pub(crate) fn imported_method_site(
        &self,
        path: PathId,
    ) -> Option<(SourceSpan, FrozenIdentityHandle)> {
        self.imported_method_sites.get(&path).cloned()
    }

    /// A value carries only methods from its defining surface, never a path-only
    /// binding installed to execute a provider-private body.
    pub(crate) fn value_carried(
        &self,
        receiver: &ReceiverKey,
        name: StringId,
    ) -> Option<&ReceiverMethodEntry> {
        self.by_receiver_and_name
            .get(&(receiver.clone(), name))?
            .iter()
            .find(|entry| entry.value_carried)
    }

    pub(crate) fn value_carried_from(
        &self,
        receiver: &ReceiverKey,
        name: StringId,
        source: Option<PathId>,
    ) -> Option<&ReceiverMethodEntry> {
        self.by_receiver_and_name
            .get(&(receiver.clone(), name))?
            .iter()
            .find(|entry| entry.value_carried && self.allows_method_from(entry, name, source))
    }

    pub(crate) fn allows_method_from(
        &self,
        entry: &ReceiverMethodEntry,
        name: StringId,
        source: Option<PathId>,
    ) -> bool {
        entry.imported_origin.is_some()
            || self.authored_access.allows_source_method(
                source,
                entry.source_file,
                &entry.receiver,
                name,
            )
    }

    /// Installs all three indexes together. A duplicate function path leaves the catalog intact.
    pub(crate) fn insert_unique(
        &mut self,
        method_name: StringId,
        entry: ReceiverMethodEntry,
    ) -> bool {
        let std::collections::hash_map::Entry::Vacant(slot) =
            self.by_function_path.entry(entry.function_path)
        else {
            return false;
        };
        self.by_receiver_and_name
            .entry((entry.receiver.clone(), method_name))
            .or_default()
            .push(entry.clone());
        self.by_method_name
            .entry(method_name)
            .or_default()
            .push(entry.clone());
        slot.insert(entry);
        let _ = self.conversion_pairs.take();
        self.checked_conversions.get_mut().clear();
        true
    }

    /// Function paths of the value-carried methods whose bare name satisfies `is_referenced`.
    ///
    /// WHAT: walks the receiver-and-name index that value-carried dispatch reads.
    /// WHY: `by_method_name` is diagnostic-only, so it cannot decide which methods a value
    /// carries. Paths are sorted so the captured artefact order stays deterministic.
    pub(crate) fn value_carried_paths_named(
        &self,
        source: PathId,
        is_referenced: impl Fn(StringId) -> bool,
    ) -> Vec<PathId> {
        let mut paths = self
            .by_receiver_and_name
            .iter()
            .filter(|((_, name), _)| is_referenced(*name))
            .flat_map(|((_, name), entries)| {
                entries.iter().filter(move |entry| {
                    entry.value_carried && self.allows_method_from(entry, *name, Some(source))
                })
            })
            .map(|entry| entry.function_path)
            .collect::<Vec<_>>();
        paths.sort();
        paths
    }
}

/// Inputs required to build the receiver-method catalog.
///
/// WHAT: groups the resolved signature and source ownership side tables used while building the
/// receiver method catalog.
/// WHY: catalog construction sits at the join between header discovery and AST semantic typing;
/// keeping the inputs named makes that boundary easier to audit than a long positional list.
pub(crate) struct BuildReceiverMethodCatalogInput<'a> {
    pub(crate) sorted_headers: &'a [Header],
    pub(crate) resolved_function_signatures_by_path:
        &'a FxHashMap<PathId, ResolvedFunctionSignature>,
    pub(crate) type_environment: &'a TypeEnvironment,
    pub(crate) authored_access: &'a Rc<AuthoredReceiverAccess>,
    pub(crate) nominal_source_by_path: &'a FxHashMap<PathId, PathId>,
    pub(crate) source_file_by_symbol_path: &'a FxHashMap<PathId, PathId>,
    pub(crate) path_fork: &'a PathInternerFork,
    pub(crate) string_table: &'a StringTable,
    /// Whether authored receiver declarations are validated at their final catalogue position.
    ///
    /// WHAT: readiness catalogues during declaration preparation index resolved contracts before
    ///       their field-name/duplicate/source-location validation runs.
    /// WHY: early preparation needs ready rows for dispatch, but declaration validation must keep
    ///      its ordinary late-pass diagnostic order.
    pub(crate) validate_declarations: bool,
}

/// Resolve a source-facing receiver name for diagnostics.
///
/// WHAT: returns the final source path component for a struct or choice receiver, and an interned
///       spelling for compiler-owned external and builtin receivers.
/// WHY: the receiver key's `Debug` form is an internal identity, so diagnostics must show the
///      name the author declared instead of a path-table index.
pub(crate) fn receiver_kind_label(
    receiver: &ReceiverKey,
    path_fork: &PathInternerFork,
    string_table: &mut StringTable,
) -> StringId {
    match receiver {
        ReceiverKey::Custom(path) => path_fork.try_component(*path).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "source receiver key {path:?} has no final path component; this is a compiler bug",
            )
        }),
        ReceiverKey::External(type_id) => string_table.intern(&format!("External({})", type_id.0)),
        ReceiverKey::BuiltinScalar(builtin) => string_table.intern(&format!("{builtin:?}")),
    }
}

/// Build a diagnostic for free-function style calls to receiver-only methods.
pub(crate) fn free_function_receiver_method_call_error(
    method_name: StringId,
    method_entry: &ReceiverMethodEntry,
    span: Option<SourceSpan>,
    path_fork: &PathInternerFork,
    string_table: &mut StringTable,
) -> DiagnosticDraft {
    let receiver_type_id = receiver_kind_label(&method_entry.receiver, path_fork, string_table);

    invalid_receiver_call(
        InvalidReceiverCallReason::CalledAsFreeFunction,
        Some(receiver_type_id),
        Some(method_name),
        None,
        None,
        span,
    )
}

/// Validate that a source-authored receiver method may legally attach to its receiver and does not
/// collide with any common or payload field name.
///
/// Early retained shells carry field and variant names before `TypeEnvironment` holds final member
/// definitions, so both sources are checked without forcing unrelated capacities or defaults.
pub(crate) struct ReceiverMethodAttachment<'a> {
    pub(crate) receiver: &'a ReceiverKey,
    pub(crate) receiver_type_id: Option<TypeId>,
    pub(crate) method_name: StringId,
    pub(crate) method_source_file: PathId,
    pub(crate) declaration_span: Option<SourceSpan>,
    pub(crate) authored_access: &'a AuthoredReceiverAccess,
    pub(crate) nominal_source_by_path: &'a FxHashMap<PathId, PathId>,
    pub(crate) type_environment: &'a TypeEnvironment,
    pub(crate) resolved_struct_fields_by_path: Option<&'a FxHashMap<PathId, Vec<Declaration>>>,
    pub(crate) choice_variant_shells_by_path: Option<&'a FxHashMap<PathId, Vec<ChoiceVariant>>>,
    pub(crate) path_fork: &'a PathInternerFork,
}

pub(crate) fn validate_source_receiver_method_attachment(
    input: ReceiverMethodAttachment<'_>,
) -> Result<(), DiagnosticDraft> {
    input.authored_access.validate_attachment_owner(
        input.receiver,
        input.method_source_file,
        input.nominal_source_by_path,
        input.declaration_span,
    )?;

    // A method belongs to the whole type, so even an inactive payload reserves its names.
    let conflicts_with_environment = input.receiver_type_id.is_some_and(|type_id| {
        input
            .type_environment
            .all_custom_fields(type_id)
            .any(|field| input.path_fork.component(field.name) == Some(input.method_name))
    });
    let conflicts_with_shell = match input.receiver {
        ReceiverKey::Custom(nominal_path) => {
            let common_conflict = input
                .resolved_struct_fields_by_path
                .and_then(|fields| fields.get(nominal_path))
                .is_some_and(|fields| {
                    fields
                        .iter()
                        .any(|field| input.path_fork.component(field.id) == Some(input.method_name))
                });
            let variant_conflict = input
                .choice_variant_shells_by_path
                .and_then(|variants| variants.get(nominal_path))
                .is_some_and(|variants| {
                    variants.iter().any(|variant| {
                        variant.fields().iter().any(|field| {
                            input.path_fork.component(field.id) == Some(input.method_name)
                        })
                    })
                });
            common_conflict || variant_conflict
        }
        ReceiverKey::External(_) | ReceiverKey::BuiltinScalar(_) => false,
    };
    if conflicts_with_environment || conflicts_with_shell {
        return Err(invalid_receiver_declaration(
            InvalidReceiverDeclarationReason::FieldNameConflict,
            input.declaration_span,
        ));
    }

    Ok(())
}

/// Collect receiver methods and validate receiver/member naming constraints.
pub(crate) fn build_receiver_method_catalog(
    input: BuildReceiverMethodCatalogInput<'_>,
) -> Result<ReceiverMethodCatalog, ReceiverMethodCatalogError> {
    // WHAT: materializes receiver methods into lookup tables keyed by receiver/name and by name.
    // WHY: parser diagnostics and dot-call lowering both need stable, deterministic method lookup
    // without scanning declaration vectors at call sites.
    let mut catalog = ReceiverMethodCatalog {
        authored_access: Rc::clone(input.authored_access),
        ..ReceiverMethodCatalog::default()
    };

    // ----------------------------
    //  Filter function headers with receivers
    // ----------------------------
    for header in input.sorted_headers {
        let HeaderKind::Function { .. } = &header.kind else {
            continue;
        };

        let Some(resolved_signature) = input
            .resolved_function_signatures_by_path
            .get(&header.declaration_path)
        else {
            continue;
        };

        let Some(receiver) = resolved_signature.receiver.as_ref() else {
            continue;
        };

        let Some(method_name) = input.path_fork.component(header.declaration_path) else {
            continue;
        };
        let Some(method_source_file) = input
            .source_file_by_symbol_path
            .get(&header.declaration_path)
            .copied()
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "Receiver method '{}' is missing canonical source-file metadata.",
                    input.path_fork.render_portable(
                        header.declaration_path,
                        input.string_table,
                        &mut Vec::new(),
                    )
                ),
            )
            .into());
        };

        if input.validate_declarations {
            validate_source_receiver_method_attachment(ReceiverMethodAttachment {
                receiver,
                receiver_type_id: resolved_signature
                    .signature
                    .parameters
                    .first()
                    .map(|parameter| parameter.type_id),
                method_name,
                method_source_file,
                declaration_span: header.name_span,
                authored_access: input.authored_access,
                nominal_source_by_path: input.nominal_source_by_path,
                type_environment: input.type_environment,
                resolved_struct_fields_by_path: None,
                choice_variant_shells_by_path: None,
                path_fork: input.path_fork,
            })?;

            if let Some(previous) = catalog.value_carried(receiver, method_name) {
                return Err(
                    duplicate_receiver_method(previous.declaration_span, header.name_span).into(),
                );
            }
        }

        let receiver_mutable = resolved_signature
            .signature
            .parameters
            .first()
            .is_some_and(|parameter| parameter.value_mode.is_mutable());

        let entry = ReceiverMethodEntry {
            function_path: header.declaration_path,
            receiver: receiver.to_owned(),
            source_file: method_source_file,
            declaration_span: header.name_span,
            receiver_mutable,
            evaluation: resolved_signature.evaluation,
            imported_origin: None,
            value_carried: true,
            signature: resolved_signature.signature.to_owned(),
        };

        if !catalog.insert_unique(method_name, entry) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Source receiver method path was registered more than once",
            )
            .into());
        }
    }

    Ok(catalog)
}

#[cfg(test)]
#[path = "tests/receiver_access_proof_tests.rs"]
mod receiver_access_proof_tests;
