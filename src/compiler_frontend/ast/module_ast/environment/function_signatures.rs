//! Function signature resolution and receiver method catalog construction.
//!
//! WHAT: resolves function parameter/return types after nominal declarations are registered,
//! then builds an indexed receiver-method catalog from the resolved signatures.
//! WHY: late resolution lets signatures use named struct types and receiver syntax
//! without adding a second nominal-type system just for headers.

use super::builder::{AstModuleEnvironmentBuilder, CachedReceiverCatalog, DeclarationPassLanes};
use crate::compiler_frontend::ast::ast_nodes::{DeclarationShell, DeclarationValue, NodeKind};
use crate::compiler_frontend::ast::const_values::required_calls::required_const_dependencies;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::DirectiveWait;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::eval_expression::complete_required_const_calls;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::TypeMismatchContext;
use crate::compiler_frontend::headers::RequiredDependency;
use std::sync::Arc;

use crate::compiler_frontend::ast::generic_functions::{
    GenericFunctionBody, GenericFunctionTemplate,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{
    PendingReceiverKey, PendingReceiverMethod, ReceiverMethodCatalog, ScopeContext,
};
use crate::compiler_frontend::ast::receiver_methods::{
    BuildReceiverMethodCatalogInput, ReceiverMethodCatalogError, ReceiverMethodEntry,
    build_receiver_method_catalog, validate_source_receiver_method_declaration,
};
use crate::compiler_frontend::ast::statements::functions::{
    FunctionParameter, FunctionSignature, SignatureDefaultMode, SignatureTypeFallbackPolicy,
    fold_signature_default, function_signature_from_syntax_with_unresolved_types,
    parse_signature_default_expression, signature_member_error_with_span,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::type_resolution::{
    ResolvedFunctionSignature, TypeResolutionFailureKind, collect_type_parameter_ids_from_type,
    intern_resolved_function_signature, receiver_key_for_resolved_parameter,
    resolve_function_signature, resolve_generic_base_type, resolve_parsed_type_annotation,
    validate_generic_parameters_used,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    generics_traits_api, names_declarations,
};
use crate::compiler_frontend::compiler_messages::{
    InvalidDeclarationReason, InvalidReceiverDeclarationReason, InvalidSignatureMemberReason,
    PublicGenericOwnerKind,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::ReceiverKey;
use crate::compiler_frontend::datatypes::environment::{
    RegisteredGenericParameterList, TypeEnvironment,
};
use crate::compiler_frontend::datatypes::generic_parameters::{
    GenericLimit, GenericParameterList, TypeParameterId,
};
use crate::compiler_frontend::datatypes::ids::{
    GenericParameterId, GenericParameterListId, TypeId, builtin_type_ids,
};
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    FunctionReturnContractSyntax, FunctionSignatureSyntax, SignatureDependency,
    SignatureMemberKind, SignatureMemberSyntax,
};
use crate::compiler_frontend::declaration_syntax::type_syntax::{
    ParsedNamedTypeReference, collect_capacity_references_in_parsed_ref,
    for_each_named_type_in_parsed_ref,
};
use crate::compiler_frontend::headers::binding_environment::{
    FileVisibility, ReceiverMethodVisibility,
};
use crate::compiler_frontend::headers::module_symbols::DeclarationId;
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::headers::{
    VisibleNamedTypeResolution, resolve_visible_named_type_path,
};
use crate::compiler_frontend::instrumentation::{AstCounter, add_ast_counter};
use crate::compiler_frontend::public_interface::PublicDeclarationSemantics;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::SourceTokens;
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::ids::TraitId;
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;

use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;

/// All parameter-default ranges are bounded within the header's one canonical source owner.
fn signature_cursor(owner: &Arc<SourceTokens>) -> Result<AstCursor<'_>, InfrastructureFailure> {
    let range = owner.full_range().map_err(|error| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!("Invalid function signature source range: {error:?}"),
        )
    })?;
    AstCursor::from_source_tokens(owner, range)
}

impl<'context, 'services> AstModuleEnvironmentBuilder<'context, 'services> {
    /// Resolves function signatures after struct declarations are available.
    ///
    /// WHY: late resolution lets signatures use named struct types and receiver syntax
    /// without adding a second nominal-type system just for headers.
    pub(in crate::compiler_frontend::ast) fn resolve_function_signatures(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        trait_environment: &TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        // Runtime receiver contracts publish without their defaults. Refresh every contract that
        // the completed Stage 3 facts now permit before the ordinary signature walk, using a
        // readiness catalogue that leaves declaration validation at its final position.
        if self.receiver_methods_scanned {
            loop {
                let previous = self.resolved_function_signatures_by_path.len();
                self.resolve_receiver_method_signatures(
                    true,
                    declaration_lanes,
                    sorted_headers,
                    trait_environment,
                    string_table,
                )?;
                if self.resolved_function_signatures_by_path.len() == previous {
                    break;
                }
                self.const_body_receiver_catalog(sorted_headers, string_table)?;
            }
            if self.resolved_receiver_signature_count > 0 {
                self.const_body_receiver_catalog(sorted_headers, string_table)?;
            }
        }
        self.early_const_function_signatures
            .borrow_mut()
            .pending_receivers
            .clear();
        for &declaration_id in &declaration_lanes.functions {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            self.resolve_one_function_signature(
                declaration_id,
                header,
                trait_environment,
                string_table,
            )?;
        }

        Ok(())
    }

    /// Resolve one function header's signature and publish its declaration shell.
    ///
    /// WHY: an environment pass that must prepare a const function before its dependent
    ///      constants needs the same canonical signature path as the later whole-module pass.
    ///      Resolved rows are skipped, so the full pass stays idempotent.
    pub(in crate::compiler_frontend::ast) fn resolve_one_function_signature(
        &mut self,
        declaration_id: DeclarationId,
        header: &Header,
        trait_environment: &TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        if self
            .resolved_function_signatures_by_path
            .contains_key(&header.declaration_path)
        {
            if let HeaderKind::Function { signature, .. } = &header.kind
                && signature.evaluation == CallableEvaluation::Runtime
                && signature.has_defaults
            {
                self.complete_runtime_parameter_defaults(header, string_table)?;
            }
            return Ok(());
        }
        self.resolve_signature_contract(
            declaration_id,
            header,
            trait_environment,
            string_table,
            SignatureDefaultMode::FoldNow,
        )
    }

    /// Fold a runtime receiver's pending parameter defaults at its ordinary late-pass position.
    ///
    /// WHAT: parses and folds each authored default through the same constant-expression path a
    ///       `FoldNow` signature resolution uses, then publishes the slot to the resolved contract,
    ///       the environment-time signature view and any generic template.
    /// WHY: receiver contracts publish early without defaults so argument routing and ready-path
    ///      compile-time rejection never depend on default completion.
    fn complete_runtime_parameter_defaults(
        &mut self,
        header: &Header,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let HeaderKind::Function { signature, .. } = &header.kind else {
            return Ok(());
        };
        let mut pending = Vec::new();
        if let Some(resolved) = self
            .resolved_function_signatures_by_path
            .get(&header.declaration_path)
        {
            let early = self.early_const_function_signatures.borrow();
            for (index, (member, parameter)) in signature
                .parameters
                .iter()
                .zip(&resolved.signature.parameters)
                .enumerate()
            {
                if member.default.is_some() && early.pending_defaults.contains_key(&member.id) {
                    pending.push((vec![index], member, parameter.type_id));
                }
                pending_callback_defaults(member, parameter, &[index], &mut pending);
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
        let visibility = self.header_visibility(header)?;
        let scope = self
            .environment_header_scope(header, string_table)
            .with_file_visibility(Arc::clone(&visibility))
            .with_resolved_module_constants(Rc::clone(&self.resolved_module_constants))
            .with_choice_variant_shells_by_path(Rc::clone(&self.choice_variant_shells_by_path));
        let owner_tokens = self.token_owner(header.tokens.source()).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Runtime parameter default has no prepared source token owner.",
            )
        })?;
        let source_owner = signature_cursor(&owner_tokens)?;
        let mut folded_defaults = Vec::with_capacity(pending.len());
        {
            let mut compatibility = TypeCompatibilityCache::new();
            let mut type_interner =
                AstTypeInterner::new(&mut self.type_environment, &mut compatibility);
            for (position, member, type_id) in pending {
                let parsed = parse_signature_default_expression(
                    member,
                    &source_owner,
                    type_id,
                    (type_id != builtin_type_ids::NONE).then_some(TypeMismatchContext::Declaration),
                    &scope,
                    &mut type_interner,
                    &mut self.context.expression_builder,
                    &mut self.context.const_values,
                    string_table,
                    self.path_fork,
                )?;
                let default = fold_signature_default(
                    parsed,
                    &scope,
                    &type_interner,
                    &mut self.context.expression_builder,
                    &mut self.context.const_values,
                    string_table,
                )
                .map_err(|error| signature_member_error_with_span(error, member))?;
                folded_defaults.push((position, member.id, default));
            }
        }
        for warning in scope.take_emitted_warnings() {
            self.warnings.push(warning);
        }
        for (position, parameter_id, default) in folded_defaults {
            self.publish_resolved_parameter_default(
                header.declaration_path,
                &position,
                parameter_id,
                default,
            );
        }
        Ok(())
    }

    /// Publish one folded parameter default to every resolved contract that carries it.
    fn publish_resolved_parameter_default(
        &mut self,
        declaration_path: PathId,
        position: &[usize],
        parameter_id: PathId,
        default: crate::compiler_frontend::ast::const_values::store::ConstValueId,
    ) {
        if let Some(resolved) = self
            .resolved_function_signatures_by_path
            .get_mut(&declaration_path)
            && let Some(parameter) = parameter_at(&mut resolved.signature, position)
        {
            parameter.default = Some(default);
        }
        {
            let mut early = self.early_const_function_signatures.borrow_mut();
            if let Some(signature) = early.signatures.get_mut(&declaration_path)
                && let Some(parameter) = parameter_at(&mut signature.signature, position)
            {
                parameter.default = Some(default);
            }
            early.pending_defaults.remove(&parameter_id);
        }
        if let Some(template) = self
            .generic_function_templates_by_path
            .get_mut(&declaration_path)
            && let Some(parameter) = parameter_at(&mut template.signature, position)
        {
            parameter.default = Some(default);
        }
    }

    pub(super) fn resolve_signature_contract(
        &mut self,
        declaration_id: DeclarationId,
        header: &Header,
        trait_environment: &TraitEnvironment,
        string_table: &mut StringTable,
        default_mode: SignatureDefaultMode,
    ) -> Result<(), ExpressionParseError> {
        if self
            .resolved_function_signatures_by_path
            .contains_key(&header.declaration_path)
        {
            return Ok(());
        }
        let HeaderKind::Function {
            generic_parameters,
            signature,
        } = &header.kind
        else {
            return Ok(());
        };

        if signature.evaluation == CallableEvaluation::Const && !generic_parameters.is_empty() {
            return Err(names_declarations::invalid_declaration(
                InvalidDeclarationReason::ConstFunctionCannotBeGeneric,
                self.path_fork.component(header.declaration_path),
                header.name_span,
            )
            .into());
        }

        let visibility = self.header_visibility(header)?;

        let resolved_bounds_by_local = self.resolve_generic_parameter_bounds(
            generic_parameters,
            &visibility,
            trait_environment,
            string_table,
        )?;
        // The module root's surface decides which functions are public, so a function
        // re-exported from another file is checked too. Receiver methods are never exported;
        // the receiver gate below checks their bounds once the receiver type is known.
        if !generic_parameters.is_empty() {
            for public_root_file in self.public_export_roots_for_header(header) {
                self.validate_public_generic_bounds(
                    header,
                    &public_root_file,
                    PublicGenericOwnerKind::Function,
                    generic_parameters,
                    &resolved_bounds_by_local,
                    trait_environment,
                )?;
            }
        }

        self.register_signature_generic_parameters(
            header,
            signature,
            generic_parameters,
            &resolved_bounds_by_local,
            &visibility,
            string_table,
        )?;
        let registered_generic_parameters = self
            .generic_parameter_lists_by_path
            .get(&header.declaration_path);
        let generic_parameter_scope = self.generic_parameter_scope(
            generic_parameters,
            registered_generic_parameters.map(|registered| &registered.canonical_by_local),
            Some(header.tokens.source()),
            &visibility,
            string_table,
        )?;

        // ---------------------------------
        //  Parse unresolved signature
        // ---------------------------------

        let signature_context = self
            .environment_header_scope(header, string_table)
            .with_file_visibility(Arc::clone(&visibility))
            .with_resolved_module_constants(Rc::clone(&self.resolved_module_constants))
            .with_choice_variant_shells_by_path(Rc::clone(&self.choice_variant_shells_by_path));
        let unresolved_signature = {
            let owner_tokens = self.token_owner(header.tokens.source()).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "function header has no prepared source token owner",
                )
            })?;
            let source_owner = signature_cursor(&owner_tokens)?;
            let mut compatibility_cache = TypeCompatibilityCache::new();
            let mut type_interner =
                AstTypeInterner::new(&mut self.type_environment, &mut compatibility_cache);
            let signature = function_signature_from_syntax_with_unresolved_types(
                signature,
                generic_parameter_scope.as_ref(),
                &source_owner,
                &signature_context,
                &mut type_interner,
                &mut self.context.expression_builder,
                &mut self.context.const_values,
                string_table,
                SignatureTypeFallbackPolicy::StrictCapacity,
                default_mode,
                self.path_fork,
            )?;
            for warning in signature_context.take_emitted_warnings() {
                self.warnings.push(warning);
            }
            signature
        };
        // -------------------------------
        //  Resolve and validate signature
        // -------------------------------

        let generic_parameter_list_id =
            registered_generic_parameters.map(|registered| registered.list_id);
        let (mut type_resolution_context, path_fork) = self.type_resolution_context_with_path_fork(
            &visibility,
            generic_parameter_scope.as_ref(),
            Some(trait_environment),
        );
        let resolved_signature = resolve_function_signature(
            &header.declaration_path,
            &unresolved_signature,
            generic_parameter_list_id,
            &mut type_resolution_context,
            path_fork,
            string_table,
            Some(&signature_context),
        )?;
        // Release the scope's declaration-table `Rc` before the builder mutates it below.
        drop(signature_context);

        // A const function is a compile-time callable, not a runtime function with a flag.
        // Reject declaration forms whose execution the const executor cannot represent
        // before any body or call can depend on them.
        if resolved_signature.evaluation == CallableEvaluation::Const {
            validate_const_function_declaration(
                header,
                signature,
                &resolved_signature,
                self.path_fork,
            )?;
        }
        if !generic_parameters.is_empty() && signature.has_defaults {
            let owner_tokens = self.token_owner(header.tokens.source()).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "function header has no prepared source token owner",
                )
            })?;
            reject_generic_parameter_defaults(
                &signature.parameters,
                &resolved_signature.signature.parameters,
                &self.type_environment,
                &signature_cursor(&owner_tokens)?,
            )?;
        }
        // Receiver methods are never exported, so the export gate above never reaches them.
        // Their bounds still project onto a public nominal, so a public receiver checks them
        // here, before any projection can publish them.
        if let Some(ReceiverKey::Custom(receiver_path)) = &resolved_signature.receiver {
            let header_source = self.header_source_path(header);
            let receiver_roots = self.public_export_roots_for_path(receiver_path, header_source);
            if receiver_roots.is_empty() {
                // An imported receiver can be public through its provider interface without a
                // local exporting root; preserve the provider-root check for that path.
                if self.source_path_is_public_from_root_file(receiver_path, &header_source) {
                    self.validate_public_generic_bounds(
                        header,
                        &header_source,
                        PublicGenericOwnerKind::ReceiverMethod,
                        generic_parameters,
                        &resolved_bounds_by_local,
                        trait_environment,
                    )?;
                }
            } else {
                for public_root_file in receiver_roots {
                    self.validate_public_generic_bounds(
                        header,
                        &public_root_file,
                        PublicGenericOwnerKind::ReceiverMethod,
                        generic_parameters,
                        &resolved_bounds_by_local,
                        trait_environment,
                    )?;
                }
            }
        }

        let mut used_generic_parameters = FxHashSet::default();
        if let Some(registered_generic_parameters) = self
            .generic_parameter_lists_by_path
            .get(&header.declaration_path)
        {
            collect_type_parameter_ids_from_signature_type_ids(
                &resolved_signature.signature,
                &self.type_environment,
                &registered_generic_parameters.canonical_by_local,
                &mut used_generic_parameters,
            );
        }
        validate_generic_parameters_used(
            generic_parameters,
            &used_generic_parameters,
            header.name_span,
        )?;

        // ---------------------------------
        //  Update declaration table
        // ---------------------------------

        let function_type_id = intern_resolved_function_signature(
            &resolved_signature.signature,
            &mut self.type_environment,
        );
        let update_result = match Self::unique_declaration_table_mut(&mut self.declaration_table) {
            Ok(declaration_table) => {
                if let Some(function_declaration) = declaration_table.get_mut_by_id(declaration_id)
                {
                    // Free-call lookup reads the shell's receiver fact before a body exists.
                    function_declaration.value =
                        DeclarationValue::Shell(DeclarationShell::Function {
                            receiver: resolved_signature.receiver.clone(),
                        });
                    function_declaration.type_id = function_type_id;
                    Ok(())
                } else {
                    Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Function declaration was not registered before AST signature resolution.",
                    ))
                }
            }
            Err(error) => Err(error),
        };

        update_result?;

        if !generic_parameters.is_empty() {
            let Some(generic_parameter_list_id) = generic_parameter_list_id else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Generic function parameters were not registered before template construction.",
                )
                .into());
            };
            let canonical_owner = self.token_owner(header.tokens.source()).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "generic function header has no prepared source token owner",
                )
            })?;
            let body = GenericFunctionBody::source(
                canonical_owner,
                header.tokens,
                header.token_sequence,
                header.declaration_path,
            )?;
            let template = build_generic_function_template(
                header,
                generic_parameters,
                &resolved_signature.signature,
                generic_parameter_list_id,
                self.header_source_path(header),
                body,
            );
            self.generic_function_templates_by_path
                .insert(header.declaration_path.to_owned(), template);
        }

        if resolved_signature.receiver.is_some() {
            self.resolved_receiver_signature_count += 1;
        }
        if default_mode == SignatureDefaultMode::DeferParameterDefaults
            || resolved_signature.receiver.is_some()
        {
            let mut early = self.early_const_function_signatures.borrow_mut();
            if let Some(receiver) = resolved_signature.receiver.as_ref()
                && let Some(name) = self.path_fork.component(header.declaration_path)
            {
                early.pending_receivers.remove(&(receiver.clone(), name));
            }
            if default_mode == SignatureDefaultMode::DeferParameterDefaults {
                if signature.has_defaults {
                    for parameter in &signature.parameters {
                        if parameter.default.is_some() {
                            early.pending_defaults.insert(parameter.id, None);
                        }
                    }
                }
                early
                    .signatures
                    .insert(header.declaration_path, resolved_signature.clone());
            }
        }
        self.resolved_function_signatures_by_path
            .insert(header.declaration_path.to_owned(), resolved_signature);

        Ok(())
    }

    /// Register the declared contract once. Receiver methods keep their own contract row for
    /// body work but reuse the owning nominal's canonical parameter identities.
    fn register_signature_generic_parameters(
        &mut self,
        header: &Header,
        signature: &FunctionSignatureSyntax,
        generic_parameters: &GenericParameterList,
        limits: &FxHashMap<TypeParameterId, GenericLimit<TraitId>>,
        visibility: &FileVisibility,
        strings: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        if generic_parameters.is_empty()
            || self
                .generic_parameter_lists_by_path
                .contains_key(&header.declaration_path)
        {
            return Ok(());
        }

        let this_name = strings.intern("this");
        let registered = if let Some(receiver) = signature
            .parameters
            .first()
            .filter(|parameter| self.path_fork.component(parameter.id) == Some(this_name))
        {
            self.register_aligned_receiver_parameters(
                header,
                receiver,
                generic_parameters,
                limits,
                visibility,
                strings,
            )?
        } else {
            let parameters = generic_parameters
                .parameters
                .iter()
                .map(|parameter| (parameter.id, parameter.name));
            self.type_environment
                .register_generic_parameter_list(parameters, limits)
        };
        self.generic_parameter_lists_by_path
            .insert(header.declaration_path, registered);
        Ok(())
    }

    fn register_aligned_receiver_parameters(
        &mut self,
        header: &Header,
        receiver: &SignatureMemberSyntax,
        generic_parameters: &GenericParameterList,
        limits: &FxHashMap<TypeParameterId, GenericLimit<TraitId>>,
        visibility: &FileVisibility,
        strings: &StringTable,
    ) -> Result<RegisteredGenericParameterList, ExpressionParseError> {
        let SignatureMemberKind::DeclaredType(ParsedTypeRef::Applied {
            base,
            arguments,
            span,
        }) = &receiver.kind
        else {
            return Err(generics_traits_api::invalid_receiver_declaration(
                InvalidReceiverDeclarationReason::GenericOwnerAlignment,
                receiver.span,
            )
            .into());
        };
        let ParsedTypeRef::Named { name, .. } = base.as_ref() else {
            return Err(generics_traits_api::invalid_receiver_declaration(
                InvalidReceiverDeclarationReason::GenericOwnerAlignment,
                span.or(receiver.span),
            )
            .into());
        };

        let context = self.type_resolution_context_for(visibility, None);
        let base_path = resolve_generic_base_type(
            *name,
            arguments.len(),
            span.or(receiver.span),
            &context,
            strings,
            &mut TypeResolutionFailureKind::Other,
        )?;
        validate_source_receiver_method_declaration(
            &ReceiverKey::Custom(base_path),
            &self.header_source_path(header),
            &self.nominal_source_by_path,
            receiver.span,
        )?;
        let owner = self
            .generic_parameter_lists_by_path
            .get(&base_path)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Generic receiver base has no registered parameter list.",
                )
            })?
            .list_id;
        let nominal_parameters = &self
            .type_environment
            .generic_parameters(owner)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Generic receiver's registered parameter list is missing.",
                )
            })?
            .parameters;

        let alignment_error = |span: Option<SourceSpan>| {
            generics_traits_api::invalid_receiver_declaration(
                InvalidReceiverDeclarationReason::GenericParameterAlignment,
                span.or(receiver.span),
            )
        };
        if let Some(extra) = generic_parameters.parameters.get(nominal_parameters.len()) {
            return Err(alignment_error(extra.span).into());
        }
        if generic_parameters.parameters.len() != nominal_parameters.len() {
            return Err(alignment_error(*span).into());
        }
        let mut nominal_names = None;
        for ((argument, nominal), method) in arguments
            .iter()
            .zip(nominal_parameters)
            .zip(&generic_parameters.parameters)
        {
            let ParsedTypeRef::Named { name, span, .. } = argument else {
                return Err(alignment_error(*span).into());
            };
            if *name != method.name {
                return Err(alignment_error(*span).into());
            }
            // A different reusable name can describe this position, but an authored
            // nominal parameter still refers to its own position, not another one.
            if *name != nominal.name
                && nominal_names
                    .get_or_insert_with(|| {
                        nominal_parameters
                            .iter()
                            .map(|parameter| parameter.name)
                            .collect::<FxHashSet<_>>()
                    })
                    .contains(name)
            {
                return Err(alignment_error(*span).into());
            }
        }
        // The environment reuses canonical IDs only when the resolved limits match exactly.
        // An early pre-trait probe can leave this contract pending until nominal limits resolve.
        self.type_environment
            .register_generic_parameter_contract(
                owner,
                generic_parameters
                    .parameters
                    .iter()
                    .map(|parameter| (parameter.id, parameter.name)),
                limits,
            )
            .ok_or_else(|| alignment_error(*span).into())
    }

    /// Resolve eager const signature contracts and record pending receiver identities.
    /// Pending signatures are completed only when their authored call site selects them.
    pub(super) fn prepare_const_signature_shapes(
        &mut self,
        traits_complete: bool,
        lanes: &DeclarationPassLanes,
        headers: &[Header],
        traits: &TraitEnvironment,
        strings: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        for &id in &lanes.functions {
            let header = lanes.header(id, headers)?;
            let HeaderKind::Function { signature, .. } = &header.kind else {
                continue;
            };
            if signature.evaluation != CallableEvaluation::Const
                || self
                    .resolved_function_signatures_by_path
                    .contains_key(&header.declaration_path)
            {
                continue;
            }
            let dependencies = self.unresolved_const_signature_type_dependencies(header)?;
            if dependencies.is_empty() {
                self.resolve_signature_contract(
                    id,
                    header,
                    traits,
                    strings,
                    SignatureDefaultMode::DeferParameterDefaults,
                )?;
            } else {
                let _ = self.record_pending_receiver(header, signature, traits, strings)?;
            }
        }
        // Publish runtime receiver contracts without their defaults so compile-time consumers see
        // exact receiver, parameter and access shapes before argument routing.
        self.resolve_receiver_method_signatures(traits_complete, lanes, headers, traits, strings)?;
        self.const_body_receiver_catalog(headers, strings)?;
        Ok(())
    }

    /// Resolve only the receiver identity while the rest of the signature awaits type
    /// prerequisites or a default that suspended during an early probe. Reuse normal
    /// nominal/type-alias resolution and the same-file check.
    pub(super) fn record_pending_receiver(
        &mut self,
        header: &Header,
        signature: &FunctionSignatureSyntax,
        traits: &TraitEnvironment,
        strings: &mut StringTable,
    ) -> Result<Option<PendingReceiverKey>, ExpressionParseError> {
        if !self
            .module_symbols
            .receiver_method_paths
            .contains(&header.declaration_path)
        {
            return Ok(None);
        }
        let HeaderKind::Function {
            generic_parameters, ..
        } = &header.kind
        else {
            return Ok(None);
        };
        let Some(parameter) = signature.parameters.first() else {
            return Ok(None);
        };
        let annotation = match &parameter.kind {
            SignatureMemberKind::DeclaredType(annotation) => annotation,
            SignatureMemberKind::Callback(_) | SignatureMemberKind::Inline(_) => return Ok(None),
        };
        let is_const_contract = signature.evaluation == CallableEvaluation::Const;
        if is_const_contract
            && (!generic_parameters.is_empty()
                || parameter.value_mode.is_mutable()
                || !matches!(
                    annotation,
                    ParsedTypeRef::Named { .. } | ParsedTypeRef::Qualified { .. }
                ))
        {
            return Ok(None);
        }
        let visibility = self.header_visibility(header)?;
        let function_name = match self.path_fork.component(header.declaration_path) {
            Some(name) => name,
            None => strings.intern("<function>"),
        };
        // A generic runtime method needs only its owner identity for early lookup.
        // Its nominal's final limits may not exist until after the capacity walk.
        let receiver = if !generic_parameters.is_empty() {
            let ParsedTypeRef::Applied {
                base,
                arguments,
                span,
            } = annotation
            else {
                return Ok(None);
            };
            let ParsedTypeRef::Named { name, .. } = base.as_ref() else {
                return Ok(None);
            };
            resolve_generic_base_type(
                *name,
                arguments.len(),
                span.or(parameter.span),
                &self.type_resolution_context_for(&visibility, None),
                strings,
                &mut TypeResolutionFailureKind::Other,
            )
            .ok()
            .map(ReceiverKey::Custom)
        } else {
            let (mut context, _) =
                self.type_resolution_context_with_path_fork(&visibility, None, Some(traits));
            // An unresolved or invalid receiver still belongs to ordinary signature validation.
            resolve_parsed_type_annotation(annotation, parameter.span, &mut context, strings, None)
                .ok()
                .and_then(|annotation| annotation.type_id)
                .and_then(|ty| {
                    receiver_key_for_resolved_parameter(
                        function_name,
                        ty,
                        None,
                        context.type_environment,
                        parameter.span,
                    )
                    .ok()
                })
        };
        let Some(receiver) = receiver else {
            return Ok(None);
        };
        let Some(name) = self.path_fork.component(header.declaration_path) else {
            return Ok(None);
        };
        let key = (receiver.clone(), name);
        let source_file = self.header_source_path(header);
        let mut early = self.early_const_function_signatures.borrow_mut();
        // Preserve a legal same-file pending method if an invalid declaration shares its key.
        let preserve_existing = early.pending_receivers.get(&key).is_some_and(|existing| {
            matches!(&receiver, ReceiverKey::Custom(path)
                if early
                    .nominal_source_by_path
                    .as_deref()
                    .and_then(|sources| sources.get(path))
                    == Some(&existing.source_file))
        });
        if !preserve_existing {
            early.pending_receivers.insert(
                key.clone(),
                PendingReceiverMethod {
                    generic: !generic_parameters.is_empty(),
                    evaluation: signature.evaluation,
                    path: header.declaration_path,
                    source_file,
                    declaration_span: header.name_span,
                },
            );
        }
        Ok(Some(key))
    }

    pub(super) fn unresolved_const_signature_type_dependencies(
        &self,
        header: &Header,
    ) -> Result<Vec<RequiredDependency>, ExpressionParseError> {
        let visibility = self.header_visibility(header)?;
        let HeaderKind::Function { signature, .. } = &header.kind else {
            return Ok(Vec::new());
        };
        let mut dependencies = Vec::new();
        let mut collect_annotation = |annotation: &ParsedTypeRef| {
            let mut capacities = Vec::new();
            collect_capacity_references_in_parsed_ref(annotation, &mut capacities);
            for reference in capacities {
                if let Some(path) = visibility
                    .visible_source_names
                    .get(&reference.name)
                    .map(|binding| *binding.local_path())
                    && self.context.const_values.value_for_path(&path).is_none()
                    && self
                        .declaration_table
                        .get_by_path(&path)
                        .is_some_and(|declaration| {
                            matches!(declaration.value, DeclarationValue::PendingConstant)
                        })
                {
                    dependencies.push(RequiredDependency {
                        path,
                        site: reference.span,
                    });
                }
            }
            for_each_named_type_in_parsed_ref(annotation, &mut |reference| {
                let path = reference.local_binding().or_else(|| {
                    match resolve_visible_named_type_path(reference, &visibility) {
                        VisibleNamedTypeResolution::Declaration(target) => {
                            Some(*target.local_path())
                        }
                        VisibleNamedTypeResolution::External
                        | VisibleNamedTypeResolution::Unresolved => None,
                    }
                });
                let site = match reference {
                    ParsedNamedTypeReference::Bare { span, .. }
                    | ParsedNamedTypeReference::Qualified { span, .. } => span,
                };
                if let Some(path) = path
                    && self.module_symbols.type_alias_paths.contains(&path)
                    && !self.resolved_type_aliases_by_path.contains_key(&path)
                {
                    dependencies.push(RequiredDependency { path, site });
                }
            });
        };
        for parameter in &signature.parameters {
            parameter.visit_dependencies(&mut |dependency| {
                if let SignatureDependency::Type(annotation) = dependency {
                    collect_annotation(annotation);
                }
                Ok::<_, InfrastructureFailure>(())
            })?;
        }
        if let FunctionReturnContractSyntax::Returns(slots) = &signature.return_contract {
            for slot in slots {
                collect_annotation(&slot.value.type_annotation);
            }
        }
        if dependencies.len() > 1 {
            dependencies.sort_by_key(|dependency| {
                dependency.site.map_or((u32::MAX, u32::MAX), |span| {
                    crate::compiler_frontend::headers::hint_span_order_range(span)
                })
            });
            let mut seen = FxHashSet::default();
            dependencies.retain(|dependency| seen.insert(dependency.path));
        }
        Ok(dependencies)
    }

    fn const_parameter_default_scope(
        &self,
        header: &Header,
        strings: &mut StringTable,
    ) -> Result<ScopeContext, ExpressionParseError> {
        let visibility = self.header_visibility(header)?;
        let mut scope = self
            .environment_header_scope(header, strings)
            .with_file_visibility(visibility)
            .with_resolved_module_constants(Rc::clone(&self.resolved_module_constants))
            .with_choice_variant_shells_by_path(Rc::clone(&self.choice_variant_shells_by_path));
        scope.schedule_declaration_calls();
        Ok(scope)
    }

    /// Retain one authored default's typed root across waits for its required callees.
    pub(super) fn prepare_const_parameter_default(
        &mut self,
        header: &Header,
        index: usize,
        strings: &mut StringTable,
        directive_resume: Option<Box<DirectiveWait>>,
    ) -> Result<Vec<RequiredDependency>, ExpressionParseError> {
        let HeaderKind::Function { signature, .. } = &header.kind else {
            return Ok(Vec::new());
        };
        let member = &signature.parameters[index];
        let mut scope = self.const_parameter_default_scope(header, strings)?;
        if let Some(wait) = directive_resume {
            scope.resume_directive(*wait)?;
        }
        let pending = self
            .early_const_function_signatures
            .borrow()
            .pending_defaults
            .get(&member.id)
            .copied();
        let Some(pending) = pending else {
            return Ok(Vec::new());
        };
        let expression = if let Some(root) = pending {
            root
        } else {
            let owner = self.token_owner(header.tokens.source()).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Const parameter default has no source token owner.",
                )
            })?;
            let cursor = signature_cursor(&owner)?;
            let mut compatibility = TypeCompatibilityCache::new();
            let mut interner = AstTypeInterner::new(&mut self.type_environment, &mut compatibility);
            let parameter = &self.resolved_function_signatures_by_path[&header.declaration_path]
                .signature
                .parameters[index];
            let root = match parse_signature_default_expression(
                member,
                &cursor,
                parameter.type_id,
                Some(TypeMismatchContext::Declaration),
                &scope,
                &mut interner,
                &mut self.context.expression_builder,
                &mut self.context.const_values,
                strings,
                self.path_fork,
            ) {
                Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                    for warning in scope.take_emitted_warnings() {
                        self.warnings.push(warning);
                    }
                    wait.scope = Some(scope.suspend());
                    return Err(ExpressionParseError::DirectiveOperand(wait));
                }
                result => result?.id(),
            };
            self.early_const_function_signatures
                .borrow_mut()
                .pending_defaults
                .insert(member.id, Some(root));
            root
        };
        let dependencies = required_const_dependencies(
            expression,
            &self.context.expression_builder,
            &scope,
            self.path_fork,
        )?;
        for warning in scope.take_emitted_warnings() {
            self.warnings.push(warning);
        }
        Ok(dependencies)
    }

    /// Fold and publish one default in its declaring scope without replacing other slots.
    pub(super) fn publish_const_parameter_default(
        &mut self,
        header: &Header,
        index: usize,
        strings: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let HeaderKind::Function { signature, .. } = &header.kind else {
            return Ok(());
        };
        let member = &signature.parameters[index];
        let root = self
            .early_const_function_signatures
            .borrow()
            .pending_defaults
            .get(&member.id)
            .copied()
            .flatten()
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Const parameter default has not been typed.",
                )
            })?;
        let scope = self.const_parameter_default_scope(header, strings)?;
        let mut compatibility = TypeCompatibilityCache::new();
        let interner = AstTypeInterner::new(&mut self.type_environment, &mut compatibility);
        let typed = self.context.expression_builder.own(root);
        let folded = complete_required_const_calls(
            &scope,
            typed,
            interner.environment(),
            &mut self.context.expression_builder,
            &mut self.context.const_values,
            strings,
            self.path_fork,
        )
        .map_err(|error| signature_member_error_with_span(error.into(), member))?;
        let default = fold_signature_default(
            folded,
            &scope,
            &interner,
            &mut self.context.expression_builder,
            &mut self.context.const_values,
            strings,
        )
        .map_err(|error| signature_member_error_with_span(error, member))?;

        self.publish_resolved_parameter_default(
            header.declaration_path,
            &[index],
            member.id,
            default,
        );

        let body_index = self
            .prepared_const_function_bodies
            .local_prepared_const_body_index(
                header.declaration_path,
                &self.const_function_executables,
            );
        if let Some(executable) = self
            .const_function_executables
            .borrow_mut()
            .get_mut(&header.declaration_path)
        {
            executable.set_parameter_default(index, default);
        }
        if let Some(body_index) = body_index
            && let NodeKind::Function(_, signature, _) =
                &mut self.prepared_const_function_bodies.nodes[body_index].kind
        {
            signature.parameters[index].default = Some(default);
        }
        Ok(())
    }

    /// Receiver catalogue for const-body preparation, rebuilt only after a new receiver
    /// signature resolved.
    ///
    /// The first call resolves every deferred receiver-method signature (a one-time scan of the
    /// function lane); later calls retry only rows a not-yet-published constant deferred.
    ///
    /// WHY: const body typing needs the resolved method rows to distinguish const and runtime dispatch.
    ///      Rebuilding the whole catalogue per const body repeats a scan of all headers and a
    ///      signature clone per method, which dominates const-heavy modules with many methods.
    ///      A receiver signature is the only input that can add a row after the catalogue is
    ///      built, so its resolution count is the complete invalidation key.
    pub(super) fn const_body_receiver_catalog(
        &mut self,
        sorted_headers: &[Header],
        string_table: &mut StringTable,
    ) -> Result<Rc<ReceiverMethodCatalog>, ExpressionParseError> {
        if let Some(cached) = &self.const_body_receiver_catalog
            && cached.receiver_signature_count == self.resolved_receiver_signature_count
        {
            return Ok(Rc::clone(&cached.catalog));
        }

        let catalog = self.build_receiver_catalog(sorted_headers, string_table, false)?;
        self.const_body_receiver_catalog = Some(CachedReceiverCatalog {
            receiver_signature_count: self.resolved_receiver_signature_count,
            catalog: Rc::clone(&catalog),
        });
        Ok(catalog)
    }

    /// Builds the receiver method catalog from resolved function signatures.
    ///
    /// WHY: receiver methods are indexed by canonical receiver type after all signatures are
    /// resolved, so that later body emission can perform receiver-call lookup without
    /// re-resolving types.
    pub(in crate::compiler_frontend::ast) fn build_receiver_catalog(
        &self,
        sorted_headers: &[Header],
        string_table: &mut StringTable,
        validate_declarations: bool,
    ) -> Result<Rc<ReceiverMethodCatalog>, ExpressionParseError> {
        add_ast_counter(
            AstCounter::ReceiverCatalogHeadersScanned,
            sorted_headers.len(),
        );

        let mut catalog = build_receiver_method_catalog(BuildReceiverMethodCatalogInput {
            sorted_headers,
            resolved_function_signatures_by_path: &self.resolved_function_signatures_by_path,
            type_environment: &self.type_environment,
            nominal_source_by_path: &self.nominal_source_by_path,
            source_file_by_symbol_path: &self.module_symbols.canonical_source_by_symbol_path,
            path_fork: &*self.path_fork,
            string_table,
            validate_declarations,
        })
        .map_err(|error| match error {
            ReceiverMethodCatalogError::Diagnostic(diagnostic) => {
                ExpressionParseError::from(diagnostic)
            }
            ReceiverMethodCatalogError::Infrastructure(error) => ExpressionParseError::from(*error),
        })?;

        for (function_path, origin) in &self.projected_imported_receiver_methods_by_local_path {
            let Some(resolved) = self.resolved_function_signatures_by_path.get(function_path)
            else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!("Imported callable path {function_path:?} has no resolved signature"),
                )
                .into());
            };
            let Some(receiver) = resolved.receiver.as_ref() else {
                continue;
            };
            let Some(method_name) = self.path_fork.component(*function_path) else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Imported receiver method path has no final method-name component",
                )
                .into());
            };
            let entry = ReceiverMethodEntry {
                function_path: *function_path,
                receiver: receiver.clone(),
                source_file: self
                    .path_fork
                    .parent(*function_path)
                    .unwrap_or(PathId::ROOT),
                declaration_span: None,
                receiver_mutable: resolved
                    .signature
                    .parameters
                    .first()
                    .is_some_and(|parameter| parameter.value_mode.is_mutable()),
                evaluation: resolved.evaluation,
                imported_origin: Some(origin.clone()),
                value_carried: true,
                signature: resolved.signature.clone(),
            };

            if !catalog.insert_unique(method_name, entry) {
                return Err(
                    InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                        "Imported receiver method path {function_path:?} collides with an existing receiver method"
                    ))
                    .into(),
                );
            }
        }

        if !self.imported_receiver_method_paths_by_origin.is_empty() {
            for record in self
                .binding_environment
                .imported_declarations_by_origin
                .values()
            {
                let PublicDeclarationSemantics::Custom(custom) = &record.semantics else {
                    continue;
                };
                for method in &custom.receiver_methods {
                    if let Some(span) = method.declaration_span
                        && let Some(path) = self
                            .imported_receiver_method_paths_by_origin
                            .get(&method.method_origin)
                    {
                        let owner =
                            crate::compiler_frontend::source::FrozenIdentityHandle::for_domain(
                                method.method_origin.module_origin().package().clone(),
                            );
                        catalog.imported_method_sites.insert(*path, (span, owner));
                    }
                }
            }
        }

        for entries in catalog.by_method_name.values_mut() {
            entries.sort_by(|left, right| {
                self.path_fork
                    .render_portable(left.function_path, string_table, &mut Vec::new())
                    .cmp(&self.path_fork.render_portable(
                        right.function_path,
                        string_table,
                        &mut Vec::new(),
                    ))
            });
        }
        add_ast_counter(
            AstCounter::ReceiverMethodsRegistered,
            catalog.by_function_path.len(),
        );

        Ok(Rc::new(catalog))
    }

    /// Validate source receiver-method visibility against the resolved receiver catalog.
    ///
    /// WHAT: catches impossible duplicate visible methods for the same receiver and method name.
    /// WHY: source methods travel with receiver type visibility, so this is a defensive
    /// Stage 4 check over the Stage 2 visibility package rather than a dependency-alias validator.
    pub(in crate::compiler_frontend::ast) fn validate_receiver_method_visibility_invariants(
        &self,
        receiver_methods: &ReceiverMethodCatalog,
    ) -> Result<(), ExpressionParseError> {
        for file_visibility in self.binding_environment.file_visibility_by_source.values() {
            validate_visible_receiver_methods(
                &file_visibility.visible_receiver_methods,
                receiver_methods,
            )?;
        }

        Ok(())
    }
}

/// Validate one file's visible receiver methods against the resolved receiver catalog.
///
/// WHAT: rejects a visible name that binds two different declarations on the same receiver.
/// WHY: one imported declaration can be visible through several consumer-local aliases. Those
///      aliases share a stable origin and are not a collision; only different declarations are.
pub(in crate::compiler_frontend::ast) fn validate_visible_receiver_methods(
    visible_receiver_methods: &FxHashMap<StringId, Vec<ReceiverMethodVisibility>>,
    receiver_methods: &ReceiverMethodCatalog,
) -> Result<(), ExpressionParseError> {
    for visible_methods in visible_receiver_methods.values() {
        for visible_method in visible_methods {
            // A generated materialisation validates the restored file visibility before
            // `install_closed_environment` registers the captured methods, so a visible entry can
            // lack its catalogue row here. A missing row carries no receiver fact for the
            // duplicate guard, so keep checking the others.
            let Some(method_entry) = receiver_methods
                .by_function_path
                .get(visible_method.target.local_path())
            else {
                continue;
            };

            // Two different methods for the same receiver key were made visible under the same
            // local name. This should not happen for source methods because they travel with
            // their type, but we keep the guard.
            if visible_methods.iter().any(|other| {
                !other
                    .target
                    .same_function_declaration(&visible_method.target)
                    && receiver_methods
                        .by_function_path
                        .get(other.target.local_path())
                        .is_some_and(|entry| entry.receiver == method_entry.receiver)
            }) {
                let diagnostic = generics_traits_api::invalid_receiver_declaration(
                    InvalidReceiverDeclarationReason::DuplicateVisibleMethod,
                    visible_method.span,
                );
                return Err(diagnostic.into());
            }
        }
    }

    Ok(())
}

/// Constructs a generic function template from a resolved header and signature.
///
/// WHY: generic function templates carry the unresolved body tokens and generic parameter
fn build_generic_function_template(
    header: &Header,
    generic_parameters: &GenericParameterList,
    signature: &FunctionSignature,
    generic_parameter_list_id: GenericParameterListId,
    source_file: PathId,
    body: GenericFunctionBody,
) -> GenericFunctionTemplate {
    debug_assert!(
        !generic_parameters.is_empty(),
        "generic function template construction requires generic parameters"
    );

    GenericFunctionTemplate {
        external_binding: None,
        function_path: header.declaration_path.to_owned(),
        source_file,
        declaration_identity: None,
        generic_parameter_owner: None,
        generic_parameter_list_id,
        signature: signature.clone(),
        fast_math: header.selects_fast_math(),
        required_constraints: header.required_constraints().into(),
        symbolic_guarantee_dependencies: Default::default(),
        declaration_span: header.name_span,
        body_tokens: Some(body),
    }
}

fn collect_type_parameter_ids_from_signature_type_ids(
    signature: &FunctionSignature,
    type_environment: &TypeEnvironment,
    canonical_by_local: &FxHashMap<TypeParameterId, GenericParameterId>,
    used_parameters: &mut FxHashSet<TypeParameterId>,
) {
    for parameter in &signature.parameters {
        collect_type_parameter_ids_from_type(
            parameter.type_id,
            canonical_by_local,
            type_environment,
            used_parameters,
        );
    }

    if let Some(returns) = signature.return_contract.ordinary() {
        for type_id in returns.success().iter().copied().chain(returns.error()) {
            collect_type_parameter_ids_from_type(
                type_id,
                canonical_by_local,
                type_environment,
                used_parameters,
            );
        }
    }
}

/// Reject const declaration forms the compiler-only executor cannot represent.
///
/// WHY: a const function executes during compilation, so unsupported generics, receivers,
///      parameters and return contracts must fail before any body or caller depends on them.
fn validate_const_function_declaration(
    header: &Header,
    signature: &FunctionSignatureSyntax,
    resolved_signature: &ResolvedFunctionSignature,
    path_fork: &PathInternerFork,
) -> Result<(), ExpressionParseError> {
    let function_name = path_fork.component(header.declaration_path);

    for (index, parameter) in resolved_signature.signature.parameters.iter().enumerate() {
        if !parameter.value_mode.is_mutable() {
            continue;
        }
        let Some(parameter_name) = signature
            .parameters
            .get(index)
            .and_then(|parameter| path_fork.component(parameter.id))
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "const function parameter has no resolvable source name",
            )
            .into());
        };
        return Err(names_declarations::invalid_declaration(
            InvalidDeclarationReason::ConstFunctionUnsupportedParameter { parameter_name },
            function_name,
            signature.parameters[index].span.or(header.name_span),
        )
        .into());
    }

    if resolved_signature
        .signature
        .return_contract
        .error_slot()
        .is_some()
    {
        return Err(names_declarations::invalid_declaration(
            InvalidDeclarationReason::ConstFunctionCannotReturnError,
            function_name,
            header.name_span,
        )
        .into());
    }

    if resolved_signature
        .signature
        .return_contract
        .ordinary()
        .is_none()
    {
        return Err(names_declarations::invalid_declaration(
            InvalidDeclarationReason::ConstFunctionCannotReturnNever,
            function_name,
            header.name_span,
        )
        .into());
    }

    Ok(())
}

/// Refuse a default whose declared type a call still has to infer, including a callback's inputs.
fn reject_generic_parameter_defaults(
    members: &[SignatureMemberSyntax],
    parameters: &[FunctionParameter],
    type_environment: &TypeEnvironment,
    source_owner: &AstCursor,
) -> Result<(), ExpressionParseError> {
    for (member, parameter) in members.iter().zip(parameters) {
        if let Some(default) = member.default
            && type_environment.contains_generic_parameter(parameter.type_id)
        {
            let default = source_owner.signature_default_cursor(default)?;
            let diagnostic = names_declarations::invalid_signature_member(
                InvalidSignatureMemberReason::GenericDefaultValue,
                Some(default.current_span()),
            );
            return Err(signature_member_error_with_span(diagnostic.into(), member));
        }
        if let (SignatureMemberKind::Callback(slot), Some(contract)) =
            (&member.kind, &parameter.callback)
        {
            reject_generic_parameter_defaults(
                &slot.parameters,
                &contract.signature.parameters,
                type_environment,
                source_owner,
            )?;
        }
    }
    Ok(())
}

/// Collect the defaults that a deferred signature left out of a callback's own inputs.
fn pending_callback_defaults<'syntax>(
    member: &'syntax SignatureMemberSyntax,
    parameter: &FunctionParameter,
    position: &[usize],
    pending: &mut Vec<(Vec<usize>, &'syntax SignatureMemberSyntax, TypeId)>,
) {
    let (SignatureMemberKind::Callback(slot), Some(contract)) = (&member.kind, &parameter.callback)
    else {
        return;
    };
    for (index, (input, resolved)) in slot
        .parameters
        .iter()
        .zip(&contract.signature.parameters)
        .enumerate()
    {
        let position = [position, &[index]].concat();
        if input.default.is_some() && resolved.default.is_none() {
            pending.push((position.clone(), input, resolved.type_id));
        }
        pending_callback_defaults(input, resolved, &position, pending);
    }
}

/// The parameter at a position, where each further index names an input of a callback parameter.
fn parameter_at<'signature>(
    signature: &'signature mut FunctionSignature,
    position: &[usize],
) -> Option<&'signature mut FunctionParameter> {
    let (index, nested) = position.split_first()?;
    let parameter = signature.parameters.get_mut(*index)?;
    if nested.is_empty() {
        return Some(parameter);
    }
    let contract = Arc::make_mut(parameter.callback.as_mut()?);
    parameter_at(&mut contract.signature, nested)
}
