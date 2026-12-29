//! Visible source and external symbol lookup for AST scope contexts.
//!
//! WHAT: provides `ScopeContext` methods that resolve names to local declarations,
//! source-visible symbols, receiver methods, and external package items.
//! WHY: expression and type parsing need a single, consistent lookup surface that
//! respects file-local visibility, dependency aliases and receiver-call boundaries.
//!
//! All lookups in this file are read-only with respect to `ScopeContext` state.
//! Mutations to local declarations and visibility live in sibling modules
//! (`builders`, `local_declarations`, `diagnostic_sinks`).

use super::*;
use crate::compiler_frontend::ast::generic_functions::GenericFunctionTemplate;
use crate::compiler_frontend::ast::statements::functions::CallbackContract;
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, generics_traits_api, names_declarations,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, InvalidAssignmentTargetReason, InvalidConstraintUseReason,
    InvalidThisUsageReason, NameNamespace, ReservedNameOwner,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::display::STRING_TYPE_SPELLING;
use crate::compiler_frontend::datatypes::environment::{PrivateFieldOwner, TypeEnvironment};
use crate::compiler_frontend::execution_constraints::ExecutionConstraint;
use crate::compiler_frontend::execution_constraints::misplaced_constraint_name;
use crate::compiler_frontend::headers::binding_environment::{
    NamespaceTypeMember, SourceFunctionTarget,
};
use crate::compiler_frontend::semantic_identity::GeneratedDeclarationIdentity;
use crate::compiler_frontend::symbols::identifier_policy::compiler_owned_name_collision;
use std::borrow::Cow;
use std::cell::Ref;
use std::sync::Arc;

/// A local or source-visible declaration, including a pending numeric binding.
pub(crate) enum ScopeDeclarationRef<'a> {
    Local {
        declaration: Rc<Declaration>,
        binding_span: Option<SourceSpan>,
    },
    Shared(&'a Declaration),
    PendingNumeric {
        binding: crate::compiler_frontend::ast::numeric_construction::NumericBindingId,
        binding_span: Option<SourceSpan>,
    },
}

impl ScopeDeclarationRef<'_> {
    /// Return a borrowed view of a declaration that already has a selected type.
    pub(crate) fn ready_declaration(&self) -> Option<&Declaration> {
        match self {
            Self::Local { declaration, .. } => Some(declaration.as_ref()),
            Self::Shared(declaration) => Some(declaration),
            Self::PendingNumeric { .. } => None,
        }
    }

    pub(crate) fn pending_binding(
        &self,
    ) -> Option<crate::compiler_frontend::ast::numeric_construction::NumericBindingId> {
        match self {
            Self::PendingNumeric { binding, .. } => Some(*binding),
            _ => None,
        }
    }
    /// The authored binding location of the referenced declaration, when it has one.
    ///
    /// WHAT: locals and pending bindings use their frame entry; shared declarations use the
    ///       declaration row's own binding span.
    /// WHY: duplicate-declaration diagnostics label the earlier authored binding, and an
    ///      imported or projected declaration keeps that span on its row.
    pub(crate) fn binding_span(&self) -> Option<SourceSpan> {
        match self {
            ScopeDeclarationRef::Local { binding_span, .. }
            | ScopeDeclarationRef::PendingNumeric { binding_span, .. } => *binding_span,
            ScopeDeclarationRef::Shared(declaration) => declaration.binding_span,
        }
    }
}

impl ScopeContext {
    // --------------------------
    //  Symbol lookup
    // --------------------------

    pub(crate) fn get_reference<'a>(&'a self, name: &StringId) -> Option<ScopeDeclarationRef<'a>> {
        // 1. Body-local declarations shadow every source-visible declaration.
        if let Some((slot, binding_span)) = self.arena.borrow().lookup(self.current_frame_id, name)
        {
            match slot {
                LocalDeclarationSlot::Ready(declaration) => {
                    return Some(ScopeDeclarationRef::Local {
                        declaration,
                        binding_span,
                    });
                }
                LocalDeclarationSlot::Pending { binding, domain } => {
                    // An unfinished binding from another independent body root is not visible here:
                    // its dense ID indexes that body's construction tables. The name keeps
                    // resolving through the ordinary module-visible path below, exactly as if the
                    // foreign body-local declaration did not shadow it.
                    if domain == self.numeric_domain_id() {
                        return Some(ScopeDeclarationRef::PendingNumeric {
                            binding,
                            binding_span,
                        });
                    }
                    // A closure reads the finished binding of the body that formed it.
                    if let Some(declaration) =
                        self.arena.borrow().completed_numeric((domain, binding))
                    {
                        return Some(ScopeDeclarationRef::Local {
                            declaration: Rc::clone(declaration),
                            binding_span,
                        });
                    }
                }
            }
        }

        // 2. Source-visible names → canonical declaration path.
        // Includes same-file declarations and imported source symbols (aliased or not).
        // When file_visibility is populated (production contexts), this is the
        // *only* path for cross-file name lookup. The fallback below is only for test
        // contexts that do not set file_visibility.
        // Skip receiver methods: they must be called via receiver syntax, and the
        // receiver method catalog handles their lookup.
        if let Some(file_visibility) = &self.file_visibility {
            if let Some(canonical_path) = file_visibility.visible_source_names.get(name)
                && let Some(declaration) = self
                    .shared
                    .top_level_declarations
                    .get_by_path(canonical_path)
                && !declaration.is_receiver_function()
            {
                return Some(ScopeDeclarationRef::Shared(declaration));
            }
            // file_visibility is set but name not found — do not fall back.
            // This ensures dependency aliases hide the original name.
            return None;
        }
        self.shared
            .top_level_declarations
            .get_visible_non_receiver_by_name(*name, self.visible_declaration_ids.as_deref())
            .map(ScopeDeclarationRef::Shared)
    }

    /// Read an occurrence already bound in the defining header's file visibility.
    ///
    /// WHY: header binding proved this path against that file's visibility, so this read must not
    ///      repeat a visibility check. Callers may only pass a path the binder already selected.
    pub(crate) fn bound_module_declaration(&self, path: &PathId) -> Option<&Declaration> {
        self.shared.top_level_declarations.get_by_path(path)
    }

    /// Source-visible spelling of a declaration, for diagnostic text.
    ///
    /// WHY: a dependency alias is the spelling the user imported under, so rendered names must
    /// follow this file's visibility rather than the declaration's canonical name. The caller's
    /// `preferred` spelling wins when it still resolves to `declaration`. Otherwise the
    /// lexically smallest visible spelling is chosen, so the result never depends on hash order.
    pub(crate) fn visible_name_for_declaration(
        &self,
        declaration: &PathId,
        preferred: Option<StringId>,
        string_table: &StringTable,
    ) -> Option<StringId> {
        let visibility = self.file_visibility.as_ref()?;
        if let Some(name) = preferred {
            let resolves_here = visibility
                .visible_source_names
                .get(&name)
                .is_some_and(|target| target.local_path() == declaration);
            if resolves_here {
                return Some(name);
            }
        }
        visibility
            .visible_source_names
            .iter()
            .filter(|(_, target)| target.local_path() == declaration)
            .map(|(name, _)| *name)
            .min_by(|left, right| {
                string_table
                    .resolve(*left)
                    .cmp(string_table.resolve(*right))
            })
    }

    /// Reject body bindings that would hide a bound or compiler-owned name.
    ///
    /// Declaration lookup can miss compile-time names and source declarations not yet emitted.
    /// Consume their existing visibility owners without changing value lookup or assignment.
    /// A visible authored name is the ordinary duplicate-declaration rule, so the diagnostic
    /// labels the earlier binding whenever the visibility record keeps its source span.
    pub(crate) fn check_body_binding_visibility(
        &self,
        name: StringId,
        span: Option<SourceSpan>,
        string_table: &StringTable,
    ) -> Option<DiagnosticDraft> {
        if let Some(diagnostic) = compiler_owned_name_collision(name, span, string_table) {
            return Some(diagnostic);
        }

        // `DISPLAYABLE` is a core trait a module may still declare, so only bindings refuse it.
        if self
            .trait_environment()
            .core_trait_id_for_name(name, string_table)
            .is_some()
        {
            return Some(names_declarations::reserved_name_collision(
                name,
                ReservedNameOwner::CoreTrait,
                span,
            ));
        }

        let visible = self.file_visibility.as_ref().is_some_and(|visibility| {
            visibility.visible_source_names.contains_key(&name)
                || visibility.visible_type_alias_names.contains_key(&name)
                || visibility.visible_trait_names.contains_key(&name)
                || visibility.reusable_generics.contains_key(&name)
                || visibility.visible_external_symbols.contains_key(&name)
                || visibility.visible_namespace_records.contains_key(&name)
        });
        if visible {
            return Some(self.duplicate_declaration(
                name,
                span,
                self.declaration_binding_span(name),
            ));
        }
        None
    }

    /// Build the ordinary duplicate-declaration diagnostic for a new binding.
    ///
    /// WHAT: builds `DuplicateDeclaration` and labels the earlier authored binding when one
    ///       exists.
    /// WHY: every redeclaration site shares the dependency-first span preference and the same
    ///      label, so the diagnostic shape lives with the scope instead of at each owner.
    pub(crate) fn duplicate_declaration(
        &self,
        name: StringId,
        span: Option<SourceSpan>,
        fallback_previous_span: Option<SourceSpan>,
    ) -> DiagnosticDraft {
        let diagnostic = names_declarations::duplicate_declaration(name, span);
        match self.previous_declaration_span(name, fallback_previous_span) {
            Some(previous) => {
                diagnostic.with_label(Some(previous), Some(LabelDraftMessage::PreviousDeclaration))
            }
            None => diagnostic,
        }
    }

    /// The earlier authored binding to label for a visible name.
    ///
    /// WHAT: prefers the dependency or external-import spelling authored in this file, then the
    ///       fallback the caller resolved from the visible reference.
    /// WHY: an aliased import's declaration lives in another file, so its own span would label
    ///      the wrong file. Same-file declarations fall back to their own span, which already
    ///      has a single owner.
    pub(crate) fn previous_declaration_span(
        &self,
        name: StringId,
        fallback: Option<SourceSpan>,
    ) -> Option<SourceSpan> {
        self.file_visibility
            .as_ref()
            .and_then(|visibility| visibility.dependency_binding_spans.get(&name).copied())
            .or(fallback)
    }

    /// The authored binding location a same-file visible owner records, when any.
    ///
    /// WHAT: reads the declaration, alias or trait span behind the visible name.
    /// WHY: a duplicate-declaration label must point at the earlier authored binding, never at an
    ///      invented or reconstructed location. Namespace records and prelude symbols are
    ///      compiler-owned or alias-only views, so they have no authored binding span.
    fn declaration_binding_span(&self, name: StringId) -> Option<SourceSpan> {
        let visibility = self.file_visibility.as_ref()?;
        if let Some(generic) = visibility.reusable_generics.get(&name) {
            return Some(generic.span);
        }
        if let Some(target) = visibility.visible_source_names.get(&name) {
            return self
                .shared
                .top_level_declarations
                .get_by_path(target.local_path())
                .and_then(|declaration| declaration.binding_span);
        }
        if let Some(target) = visibility.visible_type_alias_names.get(&name) {
            return self
                .shared
                .resolved_type_aliases
                .as_deref()?
                .get(target.local_path())
                .and_then(|alias| alias.declaration_span);
        }
        if let Some(target) = visibility.visible_trait_names.get(&name) {
            let traits = &self.shared.trait_environment;
            return traits
                .id_for_path(target.local_path())
                .and_then(|id| traits.get(id))
                .and_then(|definition| definition.declaration_span);
        }
        None
    }

    /// Resolve the reserved receiver binding and report its shared availability rules.
    pub(crate) fn resolve_this_reference(
        &self,
        this_id: StringId,
        span: SourceSpan,
    ) -> Result<ScopeDeclarationRef<'_>, DiagnosticDraft> {
        if self.is_assignment_target_unavailable(this_id) {
            return Err(names_declarations::invalid_assignment_target(
                InvalidAssignmentTargetReason::UnavailableInCatchRecovery,
                Some(this_id),
                None,
                None,
                Some(span),
            ));
        }

        self.get_reference(&this_id).ok_or_else(|| {
            generics_traits_api::invalid_this_usage(
                InvalidThisUsageReason::NotInReceiverMethod,
                Some(span),
            )
        })
    }

    /// Resolve a source-visible value name for a place root, preserving namespace diagnostics.
    pub(crate) fn resolve_value_reference(
        &self,
        name: StringId,
        span: SourceSpan,
        string_table: &StringTable,
    ) -> Result<ScopeDeclarationRef<'_>, DiagnosticDraft> {
        self.get_reference(&name)
            .ok_or_else(|| self.unresolved_unqualified_value_name(name, span, string_table))
    }

    /// Diagnose a non-value name, distinguishing visible aliases from unknown names.
    ///
    /// WHAT: names an execution constraint used as a value, then scans visible namespace records
    ///       only after ordinary value lookup has failed.
    /// WHY: expression identifiers and place roots share this error path. A constant context
    ///      additionally recognises a runtime-root binding, whose name is absent from ordinary
    ///      visibility because the compiler-owned entry body is not a module declaration.
    pub(crate) fn unresolved_unqualified_value_name(
        &self,
        name: StringId,
        span: SourceSpan,
        string_table: &StringTable,
    ) -> DiagnosticDraft {
        if let Some(diagnostic) = misplaced_constraint_name(
            InvalidConstraintUseReason::NameUsedAsValue,
            name,
            Some(span),
            string_table,
        ) {
            return diagnostic;
        }

        if self.is_visible_type_alias_name(name, string_table) {
            return names_declarations::namespace_misuse(
                name,
                NameNamespace::Value,
                NameNamespace::Type,
                Some(span),
            );
        }

        let visibility = self.shared.file_visibility.as_ref();
        if self.kind.is_constant_context()
            && let Some(declaration_span) = visibility
                .and_then(|visibility| visibility.start_body_binding_spans.get(&name))
                .copied()
        {
            return choices_control_flow::compile_time_evaluation_error(
                CompileTimeEvaluationErrorReason::NonConstantReferenceInConstant,
                Some(name),
                Some(span),
            )
            .with_label(
                Some(declaration_span),
                Some(LabelDraftMessage::PreviousDeclaration),
            );
        }

        if let Some((alias, record)) =
            visibility.and_then(|visibility| visibility.unique_namespace_with_value_member(name))
        {
            let package_path = record.authored_clause_path;
            names_declarations::unknown_value_name_with_namespace(
                name,
                Some(alias),
                package_path,
                Some(span),
            )
        } else {
            names_declarations::unknown_value_name(name, Some(span))
        }
    }

    /// WHAT: accepts body-local constants recorded during scope growth plus top-level
    /// module constants from either seeded header contexts or completed module lookups.
    /// WHY: fixed-capacity type syntax must reject foldable runtime bindings while still
    /// allowing visible explicit constants before and after the final lookup package exists.
    pub(crate) fn is_explicit_compile_time_constant(&self, declaration: &Declaration) -> bool {
        if self
            .arena
            .borrow()
            .is_explicit_compile_time_constant(self.current_frame_id, declaration)
        {
            return true;
        }

        let Some(declaration_id) = self
            .shared
            .top_level_declarations
            .declaration_id_by_path(&declaration.id)
        else {
            return false;
        };
        if let Some(constants) = &self.shared.resolved_module_constants_override {
            return constants.contains(declaration_id);
        }
        self.shared
            .lookups
            .as_ref()
            .is_some_and(|lookups| lookups.resolved_module_constants.contains(declaration_id))
    }

    /// Whether a declaration is a top-level constant header whose folded value is still pending.
    ///
    /// WHAT: delegates to the shared top-level table, which owns the constant header role.
    /// WHY: deferred struct-shell and constant-context checks must recognise pending constants
    ///     by header role, not by declared type.
    pub(crate) fn is_unresolved_constant_placeholder(&self, declaration: &Declaration) -> bool {
        self.shared
            .top_level_declarations
            .is_unresolved_constant_placeholder(declaration)
    }

    pub(crate) fn lookup_generic_function_template(
        &self,
        function_path: &PathId,
    ) -> Option<&GenericFunctionTemplate> {
        self.shared
            .lookups
            .as_ref()?
            .generic_function_templates_by_path
            .get(function_path)
    }

    /// Resolve a source declaration's callable contract and execution classification.
    ///
    /// WHAT: reads the one resolved row that owns both facts, canonical signature table first and
    ///       the live pre-signature-pass table second.
    /// WHY: callers need both facts together; reading them separately lets a found signature pair
    ///      with a defaulted classification. Canonical rows stay borrowed; a row seen through the
    ///      live early table is cloned because the map is behind a `RefCell`. Only the one row is
    ///      copied per lookup, never the map.
    pub(crate) fn source_callable_contract<'a>(
        &'a self,
        declaration: &Declaration,
    ) -> Option<(Cow<'a, FunctionSignature>, CallableEvaluation)> {
        if let Some(lookups) = self.lookups.as_ref()
            && let Some(resolved) = lookups
                .resolved_function_signatures_by_path
                .get(&declaration.id)
        {
            return Some((Cow::Borrowed(&resolved.signature), resolved.evaluation));
        }
        self.shared
            .early_const_function_signatures
            .as_ref()
            .and_then(|signatures| {
                signatures
                    .borrow()
                    .signatures
                    .get(&declaration.id)
                    .map(|resolved| (Cow::Owned(resolved.signature.clone()), resolved.evaluation))
            })
    }

    /// The function type and contract of a callback binding.
    pub(crate) fn callback(&self, binding: &PathId) -> Option<(TypeId, Arc<CallbackContract>)> {
        self.arena.borrow().callback(binding).cloned()
    }

    /// Only local private no-slot calls may contribute inferred failure to an outer expression.
    ///
    /// Visibility permits the lane but never proves failure. A completed body's proof can close
    /// it; numeric work, private-call candidates and unparsed/recursive bodies stay conservative.
    /// Donor-private helpers and concrete instances retain the declaring module's private lane.
    pub(crate) fn source_call_has_private_failure_lane(&self, path: PathId) -> bool {
        let Some(lookups) = self.lookups.as_ref() else {
            return false;
        };
        let known_infallible = |path| {
            self.known_infallible_functions
                .as_ref()
                .is_some_and(|functions| functions.borrow().contains(&path))
        };
        if known_infallible(path) {
            return false;
        }
        if let Some((_, contract)) = self.callback(&path) {
            return !contract.constraints.contains(ExecutionConstraint::NotFail);
        }
        if lookups.exported_callable_paths.contains(&path) {
            return false;
        }
        if let Some(contract) = lookups.imported_functions_by_local_path.get(&path) {
            return match &contract.target {
                SourceFunctionTarget::Local(local_path) => {
                    !lookups.exported_callable_paths.contains(local_path)
                        && !known_infallible(*local_path)
                }
                SourceFunctionTarget::ModulePrivate { .. } => true,
                SourceFunctionTarget::Generated { identity, .. } => {
                    matches!(
                        identity.declaration(),
                        GeneratedDeclarationIdentity::ModulePrivate(_)
                    )
                }
                SourceFunctionTarget::Imported { .. } => false,
            };
        }
        if let Some(template) = lookups.generic_function_templates_by_path.get(&path) {
            return match &template.declaration_identity {
                Some(GeneratedDeclarationIdentity::ModulePrivate(_)) => true,
                Some(GeneratedDeclarationIdentity::Public(_)) => false,
                None => template.body_tokens.is_some(),
            };
        }

        // Ordinary top-level targets have header-owned source membership. Body-local functions
        // have no header signature row and are necessarily private to their enclosing body.
        if let Some(source) = lookups
            .module_symbols
            .canonical_source_by_symbol_path
            .get(&path)
        {
            return lookups.module_symbols.module_file_paths.contains(source);
        }
        !lookups
            .resolved_function_signatures_by_path
            .contains_key(&path)
            && !lookups.module_symbols.module_file_paths.is_empty()
    }

    /// Only source projections use this check. Layout, copying and comparison keep all fields.
    pub(crate) fn can_access_field(&self, types: &TypeEnvironment, field: PathId) -> bool {
        match types.private_field_owner(field) {
            None => true,
            Some(PrivateFieldOwner::Source(owner)) => {
                let Some(source) = self.source_file_scope else {
                    return false;
                };
                source == owner
                    || self
                        .receiver_methods
                        .authored_access
                        .sources_share_owner(source, owner)
                    || self
                        .early_const_function_signatures
                        .as_ref()
                        .is_some_and(|early| {
                            early
                                .borrow()
                                .authored_receiver_access
                                .sources_share_owner(source, owner)
                        })
            }
            Some(PrivateFieldOwner::Projected(owner)) => {
                // Retained const and generated bodies use the provider's author domain.
                // Never substitute the requester's executable origin for ordinary source.
                let author = if let Some(ConstBody::Retained(author)) = &self.shared.const_body {
                    let Some(author) = author.as_deref() else {
                        return false;
                    };
                    author
                } else if let Some(LiteralDomain::Generated(identity)) = self
                    .file_value_resolution
                    .as_ref()
                    .and_then(|services| services.literal_domain.as_ref())
                {
                    identity.declaration().module_origin()
                } else {
                    return false;
                };
                let module = match types.canonical_identity_for_type_id(owner) {
                    Some(CanonicalTypeIdentity::SourceNominal(origin)) => origin.module_origin(),
                    Some(CanonicalTypeIdentity::ModulePrivateNominal(origin)) => {
                        origin.module_origin()
                    }
                    _ => return false,
                };
                author.is_same_structural_module(module)
            }
        }
    }

    /// Select a value-carried method in the author's scope, regardless of which name, if any,
    /// the file has for the receiver type.
    pub(crate) fn lookup_receiver_method(
        &self,
        receiver: &ReceiverKey,
        method_name: StringId,
    ) -> Option<&ReceiverMethodEntry> {
        self.receiver_methods.value_carried_from(
            receiver,
            method_name,
            Some(self.source_file_scope?),
        )
    }

    /// Diagnose only an exact failed lookup. Reached roots can still be scheduling the
    /// signature, whereas a provider has already discarded its private callable contracts.
    pub(crate) fn unselected_method_site(
        &self,
        receiver_path: PathId,
        name: StringId,
    ) -> Option<(SourceSpan, Option<FrozenIdentityHandle>)> {
        let early = self
            .early_const_function_signatures
            .as_ref()
            .map(|early| early.borrow());
        let access = early
            .as_ref()
            .map_or(&self.receiver_methods.authored_access, |early| {
                &early.authored_receiver_access
            });
        if let Some((span, owner)) = access.imported_unselected_sites.get(&(receiver_path, name)) {
            return Some((*span, Some(owner.clone())));
        }
        let key = ReceiverKey::Custom(receiver_path);
        let hidden =
            |owner| !access.allows_source_method(self.source_file_scope, owner, &key, name);
        if let Some(method) = self.receiver_methods.value_carried(&key, name)
            && hidden(method.source_file)
        {
            return Some((method.declaration_span?, None));
        }
        early
            .as_ref()?
            .pending_receivers
            .get(&(key.clone(), name))?
            .iter()
            .filter(|method| hidden(method.source_file))
            .filter_map(|method| method.declaration_span)
            .min()
            .map(|span| (span, None))
    }

    /// A pending signature is a candidate, not a callable row. Selection considers these
    /// declarations together with ready signatures before choosing any wait.
    pub(crate) fn pending_receiver_methods(
        &self,
        receiver: &ReceiverKey,
        method_name: StringId,
    ) -> Option<Ref<'_, PendingReceiverMethods>> {
        let preparation = self.early_const_function_signatures.as_ref()?.borrow();
        Ref::filter_map(preparation, |preparation| {
            preparation
                .pending_receivers
                .get(&(receiver.clone(), method_name))
        })
        .ok()
    }

    /// Diagnose call syntax after an ordinary function lookup fails. A method on a foreign
    /// nominal is relevant only if the file actually binds that receiver, not merely because
    /// another file or a factory result caused the method contract to be projected.
    pub(crate) fn lookup_visible_receiver_method_by_name(
        &self,
        method_name: StringId,
    ) -> Option<&ReceiverMethodEntry> {
        let source = self.source_file_scope?;
        let methods = self.receiver_methods.by_method_name.get(&method_name)?;
        methods.iter().find(|method| {
            if !method.value_carried
                || !self
                    .receiver_methods
                    .allows_method_from(method, method_name, Some(source))
            {
                return false;
            }

            let binding_path = if method.imported_origin.is_some() {
                // Imported catalogue rows are projected at the child of the binding path.
                method.source_file
            } else if self
                .receiver_methods
                .authored_access
                .shares_method_scope(source, method.source_file)
            {
                return true;
            } else if let ReceiverKey::Custom(path) = method.receiver {
                // A reached facade in a standalone compilation keeps authored paths.
                path
            } else {
                return false;
            };

            self.file_visibility.as_ref().is_some_and(|visibility| {
                visibility
                    .visible_source_names
                    .values()
                    .any(|target| *target.local_path() == binding_path)
                    || visibility.visible_namespace_records.values().any(|record| {
                        // Source-provider namespaces are shallow. Recursive binding-package
                        // namespaces cannot contain source declarations.
                        record.type_members.values().any(|member| {
                            matches!(member, NamespaceTypeMember::SourceDeclaration(target)
                                if *target.local_path() == binding_path)
                        })
                    })
            })
        })
    }

    /// Look up a visible external function by its source-level name.
    pub(crate) fn lookup_visible_external_function(
        &self,
        name: StringId,
    ) -> Option<(ExternalFunctionId, &ExternalFunctionDef)> {
        let file_visibility = self.file_visibility.as_ref()?;
        let symbol_id = *file_visibility.visible_external_symbols.get(&name)?;
        let ExternalSymbolId::Function(function_id) = symbol_id else {
            return None;
        };
        let definition = self
            .external_package_registry
            .get_function_by_id(function_id)?;

        Some((function_id, definition))
    }

    /// Look up a visible external type by its source-level name.
    pub(crate) fn lookup_visible_external_type(
        &self,
        name: StringId,
    ) -> Option<(ExternalTypeId, &ExternalTypeDef)> {
        let file_visibility = self.file_visibility.as_ref()?;
        let symbol_id = *file_visibility.visible_external_symbols.get(&name)?;
        let ExternalSymbolId::Type(type_id) = symbol_id else {
            return None;
        };
        self.external_package_registry
            .get_type_by_id(type_id)
            .map(|definition| (type_id, definition))
    }

    /// Look up a visible external constant by its source-level name.
    pub(crate) fn lookup_visible_external_constant(
        &self,
        name: StringId,
    ) -> Option<(ExternalConstantId, &ExternalConstantDef)> {
        let file_visibility = self.file_visibility.as_ref()?;
        let symbol_id = *file_visibility.visible_external_symbols.get(&name)?;
        let ExternalSymbolId::Constant(constant_id) = symbol_id else {
            return None;
        };
        self.external_package_registry
            .get_constant_by_id(constant_id)
            .map(|definition| (constant_id, definition))
    }

    /// Check whether a name is a visible type alias, regardless of whether its target
    /// has been resolved yet.
    ///
    /// WHAT: used by expression parsing to give a precise diagnostic when a type alias
    /// is mistakenly used in value position.
    fn is_visible_type_alias_name(&self, name: StringId, string_table: &StringTable) -> bool {
        string_table.resolve(name) == STRING_TYPE_SPELLING
            || self
                .shared
                .file_visibility
                .as_ref()
                .is_some_and(|file_visibility| {
                    file_visibility.visible_type_alias_names.contains_key(&name)
                })
    }
}
