//! Type resolution for constants and nominal declarations.
//!
//! WHAT: parses constant values and resolves struct field types in header dependency order.
//! WHY: most constants consume the Stage 3 order directly. Typed const receiver calls can reveal
//! a further dependency, so their declaration walk retains the initializer through publication.

use super::builder::{
    AstModuleEnvironmentBuilder, DeclarationPassLanes, DeferredReceiverProbe,
    field_definitions_from_declarations,
};
use super::const_declaration_schedule::{ConstDeclarationSchedule, DeclarationStep, DefaultSlot};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{
    AstNode, Declaration, DeclarationShell, DeclarationValue, NodeKind,
};
use crate::compiler_frontend::ast::ast_nodes::{ChoiceVariant, ChoiceVariantPayload};
use crate::compiler_frontend::ast::const_values::const_execution::{
    ConstBodyPreparationError, ConstBodyReferenceScope, const_body_rejection_diagnostic,
    executable_for_const_declaration,
};
use crate::compiler_frontend::ast::const_values::required_calls::required_const_dependencies;
use crate::compiler_frontend::ast::const_values::store::{ConstValueField, ConstValueMetadata};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::function_body_to_ast;
use crate::compiler_frontend::ast::generic_bounds::{
    GenericBoundEvidenceContext, validate_instance_bounds, validate_nominal_generic_bound_evidence,
};
use crate::compiler_frontend::ast::generic_functions::GenericFunctionBody;
use crate::compiler_frontend::ast::module_ast::emission::emitter::enclosing_callable_contract;
use crate::compiler_frontend::ast::module_ast::environment::constant_resolution::{
    ConstantHeaderInput, ConstantResolutionSession, ConstantResolutionSessionInput,
    ResolvedConstantHeader,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ConstBody, ContextKind, EnclosingCallableOwner,
};
use crate::compiler_frontend::ast::statements::functions::{
    SignatureDefaultMode, SignatureTypeFallbackPolicy, fold_signature_default,
    parse_signature_default_expression, signature_member_error_with_span,
    signature_member_to_declaration,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::type_resolution::{
    StructFieldResolutionError, collect_type_parameter_ids_from_type, resolve_struct_field_types,
    validate_generic_parameters_used, validate_no_non_generic_payload_self_reference,
    validate_no_recursive_custom_types, validate_no_recursive_generic_type,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, PublicGenericOwnerKind, TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::definitions::{
    CustomTypeDefinition, CustomVariantDefinition,
};
use crate::compiler_frontend::datatypes::ids::{NominalTypeId, TypeId};
use crate::compiler_frontend::declaration_syntax::signature_members::{
    SignatureMemberKind, SignatureMemberSyntax,
};
use crate::compiler_frontend::headers::RequiredDependency;
use crate::compiler_frontend::headers::module_symbols::DeclarationId;
use std::sync::Arc;

use crate::compiler_frontend::ast::ReceiverMethodCatalog;
use crate::compiler_frontend::ast::generic_bounds::BoundLookup;
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::traits::definitions::TraitRequirementKind;
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::evidence::TraitEvidenceEnvironment;
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use crate::compiler_frontend::value_mode::ValueMode;
use crate::timing_scope_attributed_opt;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MemberPass {
    Shape,
    Publish,
}

struct NominalBoundSurfaceValidationContext<'a> {
    parameters: Option<crate::compiler_frontend::datatypes::ids::GenericParameterListId>,
    source_file: Option<PathId>,
    trait_environment: &'a TraitEnvironment,
    trait_evidence_environment: &'a TraitEvidenceEnvironment,
    receiver_methods: &'a ReceiverMethodCatalog,
    strings: &'a StringTable,
}

impl<'context, 'services> AstModuleEnvironmentBuilder<'context, 'services> {
    /// Register local struct and choice identities before alias targets may name them.
    ///
    /// WHAT: creates canonical `TypeId`s, generic parameter list identity, path maps, and
    /// identity-bearing declaration rows with empty members.
    /// WHY: local aliases such as `TaskList as {Task}` need the nominal identity, while
    /// fields such as `id TaskId` still need resolved aliases before member shells.
    ///
    /// ```text
    /// nominal identity -> local aliases may target the nominal
    /// resolved aliases -> nominal members may use aliases
    /// ```
    pub(in crate::compiler_frontend::ast) fn register_nominal_identities(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        strings: &StringTable,
    ) -> Result<(), InfrastructureFailure> {
        for &declaration_id in &declaration_lanes.nominals {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            // The early const-body receiver catalog needs every source nominal's owning file.
            // The later strict member pass rewrites these rows; registering them with the
            // identity pass keeps catalog validation honest during constant preparation instead
            // of deferring a valid const body or masking an invalid receiver declaration.
            let source_file = self
                .module_symbols
                .source_path_for_header(header)
                .expect("header body range has no prepared source-path identity");
            let HeaderKind::Custom {
                generic_parameters,
                members,
            } = &header.kind
            else {
                continue;
            };
            Rc::make_mut(&mut self.nominal_source_by_path)
                .insert(header.declaration_path, source_file);
            let shell = DeclarationShell::Custom;

            let generic_param_list_id = if generic_parameters.is_empty() {
                None
            } else {
                let registered = self.type_environment.register_generic_parameter_list(
                    generic_parameters
                        .parameters
                        .iter()
                        .map(|parameter| (parameter.id, parameter.name)),
                    &FxHashMap::default(),
                );
                let list_id = registered.list_id;
                self.generic_parameter_lists_by_path
                    .insert(header.declaration_path, registered);
                Some(list_id)
            };

            members.visit_definitions(
                header.declaration_path,
                None,
                &mut |path, syntax, origin| {
                    // Defaults and early const bodies can select fields before strict completion.
                    for field in syntax.all_fields() {
                        let name = self.path_fork.component(field.id).ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "Custom Type field has no declaration name",
                            )
                        })?;
                        self.type_environment.register_authored_field(
                            field.id,
                            strings.resolve(name),
                            source_file,
                        );
                    }
                    let definition = CustomTypeDefinition {
                        id: NominalTypeId(0),
                        path,
                        generic_parameters: generic_param_list_id,
                        fields: Box::new([]),
                        variants: syntax
                            .variants
                            .iter()
                            .enumerate()
                            .map(|(tag, variant)| CustomVariantDefinition {
                                name: variant.id,
                                tag,
                                payload: Box::new([]),
                                span: variant.span,
                            })
                            .collect(),
                    };
                    let (nominal, base) = if path == header.declaration_path {
                        self.type_environment.register_nominal_shell(definition)
                    } else {
                        self.type_environment
                            .register_inline_shell(definition, origin)
                    };
                    let type_id = if path != header.declaration_path
                        && let Some(list_id) = generic_param_list_id
                    {
                        // Hidden identities include *all* enclosing arguments, even those unused
                        // in this child. Generic-use checks below examine the actual leaves only.
                        let parameters = self
                            .type_environment
                            .generic_parameters(list_id)
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::AstConstruction,
                                    "missing enclosing generic parameter list",
                                )
                            })?;
                        let arguments = parameters
                            .parameters
                            .iter()
                            .map(|parameter| {
                                self.type_environment
                                    .type_id_for_generic_parameter(parameter.id)
                                    .ok_or_else(|| {
                                        InfrastructureFailure::internal(
                                            CompilerStage::AstConstruction,
                                            "missing enclosing generic parameter type",
                                        )
                                    })
                            })
                            .collect::<Result<Box<[_]>, _>>()?;
                        self.type_environment
                            .intern_generic_instance(nominal, arguments)
                    } else {
                        base
                    };
                    Rc::make_mut(&mut self.nominal_type_ids_by_path).insert(path, type_id);
                    Ok::<_, InfrastructureFailure>(())
                },
            )?;
            let type_id = self.nominal_type_ids_by_path[&header.declaration_path];

            self.replace_declaration(
                declaration_id,
                Declaration {
                    id: header.declaration_path,
                    type_id,
                    type_syntax: None,
                    value_mode: ValueMode::ImmutableReference,
                    value: DeclarationValue::Shell(shell),
                    binding_span: header.name_span,
                    config_contract: None,
                },
            )?;
        }

        Ok(())
    }

    /// Build common and payload shells after alias resolution, before constant capacities are
    /// known. The declaration schedule publishes each default after its own dependencies.
    pub(in crate::compiler_frontend::ast) fn prepare_nominal_member_shells(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        for &declaration_id in &declaration_lanes.nominals {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            self.complete_custom_members(header, None, MemberPass::Shape, string_table)?;
        }
        Ok(())
    }

    /// Resolves constants and nominal member types in header dependency order.
    ///
    /// WHY: headers are already dependency-sorted; constants are parsed in that order.
    /// Struct defaults require constant-context parsing and dependency visibility gates.
    /// Trait metadata is available so trait names on fields, payloads, and constant declarations
    /// are rejected as static contracts instead of falling through to an unknown-type diagnostic.
    pub(in crate::compiler_frontend::ast) fn resolve_nominal_members_and_constants(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        trait_environment: &TraitEnvironment,
        aliases_waiting_for_constants: &FxHashSet<PathId>,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        {
            timing_scope_attributed_opt!(
                _constant_header_guard,
                self.context
                    .timing_metric_family
                    .constant_header_resolution(),
                self.context.timing_context
            );
            // Without a declaration schedule, constants and parameter defaults can
            // still attempt a private method on a reached facade. Record identities
            // alone; these must not become callable contracts or wait targets.
            if declaration_lanes.const_declaration_prerequisites.is_none()
                && !self.module_symbols.receiver_method_paths.is_empty()
                && self
                    .early_const_function_signatures
                    .borrow()
                    .authored_receiver_access
                    .flattened
                && (!declaration_lanes.constants.is_empty()
                    || sorted_headers.iter().any(|header| match &header.kind {
                        HeaderKind::Function { signature, .. } => signature.has_defaults,
                        HeaderKind::Trait { declaration } => declaration
                            .requirements
                            .iter()
                            .filter_map(|member| member.method())
                            .any(|signature| signature.has_defaults),
                        _ => false,
                    }))
            {
                for &id in &declaration_lanes.functions {
                    let header = declaration_lanes.header(id, sorted_headers)?;
                    if let HeaderKind::Function { signature, .. } = &header.kind {
                        self.record_pending_receiver(
                            header,
                            signature,
                            trait_environment,
                            string_table,
                        )?;
                    }
                }
            }
            self.walk_stage_three_declarations(
                declaration_lanes,
                sorted_headers,
                &declaration_lanes.ordered,
                true,
                trait_environment,
                aliases_waiting_for_constants,
                string_table,
            )?;
        }

        validate_no_recursive_custom_types(&self.type_environment, self.path_fork)?;

        Ok(())
    }

    /// Resolve declaration-site trait bounds for nominal generic structs and choices.
    ///
    /// WHAT: patches the already-registered canonical generic parameter lists with resolved
    /// `TraitId`s once trait definitions exist.
    /// WHY: nominal identity must be registered before trait signatures resolve, but concrete
    /// generic instantiation later needs the bounds stored on the canonical TypeEnvironment list.
    pub(in crate::compiler_frontend::ast) fn resolve_nominal_generic_bounds(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        trait_environment: &TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        for &declaration_id in &declaration_lanes.nominals {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            let HeaderKind::Custom {
                generic_parameters, ..
            } = &header.kind
            else {
                continue;
            };
            let owner_kind = PublicGenericOwnerKind::Custom;

            if generic_parameters.is_empty() {
                continue;
            }

            let visibility = self.header_visibility(header)?;
            let resolved_bounds_by_local = self.resolve_generic_parameter_bounds(
                generic_parameters,
                &visibility,
                trait_environment,
                string_table,
            )?;

            // The module root's surface decides which nominals are public, so a nominal
            // re-exported from another file is checked against every surface that exports it.
            for public_root_file in self.public_export_roots_for_header(header) {
                self.validate_public_generic_bounds(
                    header,
                    &public_root_file,
                    owner_kind,
                    generic_parameters,
                    |id| resolved_bounds_by_local.get(&id).copied(),
                    trait_environment,
                )?;
            }

            if let Some(registered) = self
                .generic_parameter_lists_by_path
                .get(&header.declaration_path)
            {
                self.type_environment.update_generic_parameter_bounds(
                    registered.list_id,
                    &resolved_bounds_by_local,
                    &registered.canonical_by_local,
                );
            }
        }

        Ok(())
    }

    /// Validate concrete bounded generic instances on declaration surfaces.
    ///
    /// Checks declaration expressions, aliases, nominal members and callable signatures after the
    /// receiver catalog and conversion evidence have been completed. Their types are resolved
    /// earlier for declaration dependencies, but a provisional surface cannot prove a bound.
    pub(in crate::compiler_frontend::ast) fn validate_nominal_generic_bound_surfaces(
        &self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        trait_environment: &TraitEnvironment,
        trait_evidence_environment: &TraitEvidenceEnvironment,
        receiver_methods: &ReceiverMethodCatalog,
        strings: &StringTable,
    ) -> Result<(), ExpressionParseError> {
        let deferred = std::mem::take(
            &mut self
                .early_const_function_signatures
                .borrow_mut()
                .deferred_nominal_bounds,
        );
        for application in deferred {
            let validation_context = NominalBoundSurfaceValidationContext {
                parameters: None,
                source_file: application.source_file,
                trait_environment,
                trait_evidence_environment,
                receiver_methods,
                strings,
            };
            let mut deferred_evidence = self.nominal_bound_evidence_context(&validation_context);
            // Declaration-time expressions validate signatures, not runtime invocation proofs.
            deferred_evidence.lookup = deferred_evidence.lookup.map(BoundLookup::signature_only);
            validate_nominal_generic_bound_evidence(
                application.type_id,
                application.instance_name,
                application.span,
                &deferred_evidence,
            )?;
        }

        for &declaration_id in &declaration_lanes.ordered {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            let validation_context = NominalBoundSurfaceValidationContext {
                source_file: Some(self.header_source_path(header)),
                parameters: self
                    .generic_function_templates_by_path
                    .get(&header.declaration_path)
                    .map(|template| template.generic_parameter_list_id),
                trait_environment,
                trait_evidence_environment,
                receiver_methods,
                strings,
            };

            match &header.kind {
                HeaderKind::Trait { .. } => {
                    let Some(definition) = trait_environment
                        .id_for_path(&header.declaration_path)
                        .and_then(|id| trait_environment.get(id))
                    else {
                        continue;
                    };
                    for requirement in &definition.requirements {
                        let validate = |id| {
                            self.validate_nominal_generic_bound_type_id(
                                id,
                                requirement.span,
                                &validation_context,
                            )
                        };
                        match &requirement.kind {
                            TraitRequirementKind::Field(id) => validate(*id)?,
                            TraitRequirementKind::Method(method) => {
                                for parameter in &method.parameters {
                                    validate(parameter.type_id)?;
                                }
                                if let Some(returns) = method.return_contract.ordinary() {
                                    for id in
                                        returns.success().iter().copied().chain(returns.error())
                                    {
                                        validate(id)?;
                                    }
                                }
                            }
                        }
                    }
                }
                HeaderKind::TypeAlias { .. } => {
                    let Some(alias) = self
                        .resolved_type_aliases_by_path
                        .get(&header.declaration_path)
                    else {
                        continue;
                    };
                    let type_id = alias.target_type_id;

                    self.validate_nominal_generic_bound_type_id(
                        type_id,
                        header.name_span,
                        &validation_context,
                    )?;
                }

                HeaderKind::Constant { .. } => {
                    let Some(declaration) = self.declaration_table.get_by_id(declaration_id) else {
                        continue;
                    };
                    self.validate_nominal_generic_bound_type_id(
                        declaration.type_id,
                        declaration.binding_span,
                        &validation_context,
                    )?;
                }

                HeaderKind::Custom { members, .. } => {
                    members.visit_definitions(
                        header.declaration_path,
                        None,
                        &mut |path, _, _| {
                            for field in self.custom_fields(&path) {
                                self.validate_nominal_generic_bound_type_id(
                                    field.type_id,
                                    field.binding_span,
                                    &validation_context,
                                )?;
                            }
                            Ok::<_, ExpressionParseError>(())
                        },
                    )?;
                }

                HeaderKind::Function { .. } => {
                    let Some(resolved_signature) = self
                        .resolved_function_signatures_by_path
                        .get(&header.declaration_path)
                        .cloned()
                    else {
                        continue;
                    };

                    for (index, parameter) in
                        resolved_signature.signature.parameters.iter().enumerate()
                    {
                        if index == 0
                            && validation_context.parameters.is_some()
                            && receiver_methods
                                .by_function_path
                                .contains_key(&header.declaration_path)
                        {
                            let name = self
                                .type_environment
                                .nominal_path(parameter.type_id)
                                .and_then(|path| self.path_fork.component(*path));
                            validate_instance_bounds(
                                parameter.type_id,
                                name,
                                parameter.binding_span,
                                &self.nominal_bound_evidence_context(&validation_context),
                            )?;
                            continue;
                        }
                        self.validate_nominal_generic_bound_type_id(
                            parameter.type_id,
                            parameter.binding_span,
                            &validation_context,
                        )?;
                    }

                    if let Some(returns) = resolved_signature.signature.return_contract.ordinary() {
                        for return_type_id in returns.success() {
                            self.validate_nominal_generic_bound_type_id(
                                *return_type_id,
                                header.name_span,
                                &validation_context,
                            )?;
                        }
                        if let Some(return_type_id) = returns.error() {
                            self.validate_nominal_generic_bound_type_id(
                                return_type_id,
                                header.name_span,
                                &validation_context,
                            )?;
                        }
                    }
                }

                _ => {}
            }
        }

        Ok(())
    }

    fn validate_nominal_generic_bound_type_id(
        &self,
        type_id: TypeId,
        span: Option<SourceSpan>,
        validation_context: &NominalBoundSurfaceValidationContext<'_>,
    ) -> Result<(), ExpressionParseError> {
        let instance_name = self
            .type_environment
            .nominal_path(type_id)
            .and_then(|path| self.path_fork.component(*path));
        validate_nominal_generic_bound_evidence(
            type_id,
            instance_name,
            span,
            &self.nominal_bound_evidence_context(validation_context),
        )?;
        Ok(())
    }

    fn nominal_bound_evidence_context<'a>(
        &'a self,
        validation: &NominalBoundSurfaceValidationContext<'a>,
    ) -> GenericBoundEvidenceContext<'a> {
        GenericBoundEvidenceContext {
            type_environment: &self.type_environment,
            trait_environment: Some(validation.trait_environment),
            lookup: Some(
                BoundLookup::declarations(
                    validation.trait_evidence_environment,
                    validation.receiver_methods,
                    self.path_fork,
                    &self.generic_function_templates_by_path,
                    validation.parameters,
                )
                .with_source(validation.source_file),
            ),
            strings: validation.strings,
        }
    }

    /// Complete capacity prerequisites before resolving trait requirements.
    ///
    /// A requirement can name a capacity directly or through an alias. Resolve only those
    /// prerequisites and waiting aliases here; the main constant pass reuses completed facts.
    pub(super) fn resolve_pre_trait_constant_dependencies(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        core_traits: &TraitEnvironment,
        aliases_waiting_for_constants: &FxHashSet<PathId>,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let mut roots = Vec::with_capacity(aliases_waiting_for_constants.len());
        if !aliases_waiting_for_constants.is_empty() {
            for &id in &declaration_lanes.aliases {
                let header = declaration_lanes.header(id, sorted_headers)?;
                if aliases_waiting_for_constants.contains(&header.declaration_path) {
                    roots.push(id);
                }
            }
        }
        for &id in &declaration_lanes.traits {
            let header = declaration_lanes.header(id, sorted_headers)?;
            if !header.capacity_references.is_empty() {
                roots.push(id);
            }
        }
        if roots.is_empty() {
            return Ok(());
        }
        roots.sort_unstable_by_key(|id| id.index());

        self.walk_stage_three_declarations(
            declaration_lanes,
            sorted_headers,
            &roots,
            false,
            core_traits,
            aliases_waiting_for_constants,
            string_table,
        )
    }

    /// Drive one [`ConstantResolutionSession`] over the supplied Stage 3 declaration roots.
    ///
    /// WHAT: publishes waiting aliases, resolves required nominal member shapes and default slots,
    /// and commits each folded constant through the shared declaration scheduler.
    /// WHY: Stage 3 already orders a capacity constant before `Items as [capacity T]` and that
    /// alias before a constant typed by it. Running the pre-trait barrier from only the waiting
    /// alias roots avoids validating unrelated declarations before user traits exist, while the
    /// full-module walk covers every remaining declaration and validation checkpoint. Constants,
    /// aliases, prepared const bodies and completed defaults are reused across both walks.
    /// When full trait metadata is available and a nominal has no defaults, its shape pass already
    /// performs full publication so the later declaration visit does not rebuild it.
    #[allow(clippy::too_many_arguments)]
    fn walk_stage_three_declarations(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        roots: &[DeclarationId],
        traits_complete: bool,
        trait_environment: &TraitEnvironment,
        aliases_waiting_for_constants: &FxHashSet<PathId>,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let mut module_has_const_functions = false;
        for &declaration_id in &declaration_lanes.ordered {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            if matches!(
                &header.kind,
                HeaderKind::Function { signature, .. }
                    if signature.evaluation == CallableEvaluation::Const
            ) {
                module_has_const_functions = true;
                break;
            }
        }
        self.has_const_functions |= module_has_const_functions;
        if declaration_lanes.constants.is_empty()
            && aliases_waiting_for_constants.is_empty()
            && !module_has_const_functions
            && declaration_lanes.const_declaration_prerequisites.is_none()
        {
            for &id in &declaration_lanes.nominals {
                self.complete_custom_members(
                    declaration_lanes.header(id, sorted_headers)?,
                    Some(trait_environment),
                    MemberPass::Publish,
                    string_table,
                )?;
            }
            return Ok(());
        }

        let mut session = ConstantResolutionSession::new(ConstantResolutionSessionInput {
            generic_declarations_by_path: Rc::clone(&self.generic_declarations_by_path),
            nominal_type_ids_by_path: Rc::clone(&self.nominal_type_ids_by_path),
            trait_environment: Rc::new(trait_environment.clone()),
            external_package_registry: Arc::clone(&self.context.external_package_registry),
            style_directives: self.context.style_directives.clone(),
            file_value_resolution: self.context.file_value_resolution.clone(),
            config_resolution: self.context.config_resolution.clone(),
            build_config_values: Arc::clone(&self.context.build_config_values),
            source_build_config_contract_names: Arc::clone(
                &self.context.source_build_config_contract_names,
            ),
            template_const_loop_iteration_limit: self.context.template_const_loop_iteration_limit,
            template_ir_store: Rc::clone(&self.context.template_ir_store),
            source_token_owners: self.source_token_owners.clone(),
            early_const_function_signatures: Rc::clone(&self.early_const_function_signatures),
            const_function_executables: Rc::clone(&self.const_function_executables),
            has_const_functions: self.has_const_functions,
        });

        let early_signatures = Rc::clone(&self.early_const_function_signatures);
        let mut schedule = ConstDeclarationSchedule::new(
            declaration_lanes,
            sorted_headers,
            roots,
            &early_signatures,
        )?;
        let mut pending_constants = FxHashMap::default();
        let mut directive_waits = FxHashMap::default();
        if schedule.enabled() {
            self.prepare_const_signature_shapes(
                traits_complete,
                declaration_lanes,
                sorted_headers,
                trait_environment,
                string_table,
            )?;
        }
        while let Some((declaration_id, step)) = schedule.next()? {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            match &header.kind {
                HeaderKind::TypeAlias { .. }
                    if aliases_waiting_for_constants.contains(&header.declaration_path) =>
                {
                    if !self
                        .resolved_type_aliases_by_path
                        .contains_key(&header.declaration_path)
                    {
                        self.resolve_one_type_alias(header, string_table)?;
                    }
                }
                HeaderKind::Custom { members, .. } => {
                    if let DeclarationStep::ResolveField(path)
                    | DeclarationStep::PublishField(path) = step
                    {
                        let slot = schedule.field(path);
                        let field = match slot.variant {
                            Some(tag) => &self.choice_variant_shells_by_path[&slot.owner][tag]
                                .fields()[slot.index],
                            None => &self.resolved_struct_fields_by_path[&slot.owner][slot.index],
                        };
                        if matches!(
                            field.value,
                            DeclarationValue::Absent | DeclarationValue::Default(_)
                        ) {
                            continue;
                        }
                        let scope = self
                            .environment_header_scope(header, string_table)
                            .with_file_visibility(self.header_visibility(header)?)
                            .with_resolved_module_constants(Rc::clone(
                                &self.resolved_module_constants,
                            ))
                            .with_choice_variant_shells_by_path(Rc::clone(
                                &self.choice_variant_shells_by_path,
                            ));
                        if step == DeclarationStep::ResolveField(path) {
                            let dependencies = match field.value.initializer() {
                                Some(root) => required_const_dependencies(
                                    root,
                                    &self.context.expression_builder,
                                    &scope,
                                    self.path_fork,
                                )?,
                                None => self.resolved_struct_fields_by_path[&path]
                                    .iter()
                                    .map(|child| RequiredDependency {
                                        path: child.id,
                                        site: slot.member.span,
                                    })
                                    .collect(),
                            };
                            schedule.resume_after(
                                declaration_id,
                                DeclarationStep::PublishField(path),
                                &dependencies,
                            );
                        } else {
                            let metadata = ConstValueMetadata::resolved(
                                field.type_id,
                                slot.member.span,
                                field.value_mode,
                            );
                            let value = if let Some(root) = field.value.initializer() {
                                match self.fold_custom_default(
                                    root,
                                    slot.member,
                                    &scope,
                                    string_table,
                                ) {
                                    Ok(value) => value,
                                    Err(error) => {
                                        return Err(match slot.variant {
                                            Some(tag) => self.label_choice_payload_failure(
                                                error,
                                                self.choice_variant_shells_by_path[&slot.owner]
                                                    [tag]
                                                    .span,
                                            ),
                                            None => error,
                                        });
                                    }
                                }
                            } else {
                                // Only field-only children with defaults for every member qualify.
                                // ResolveField scheduled those members before this publication.
                                let entries = self.resolved_struct_fields_by_path[&path]
                                    .iter()
                                    .map(|child| ConstValueField {
                                        name: child.id,
                                        value: child
                                            .value
                                            .default()
                                            .expect("scheduled child default"),
                                    });
                                self.context
                                    .const_values
                                    .derive_record_default(metadata, entries)?
                            };
                            drop(scope);
                            // The schedule and typed shells retain the same owner and source-list
                            // order. Publication changes a slot's value, never its position.
                            let fields = match slot.variant {
                                None => Rc::make_mut(&mut self.resolved_struct_fields_by_path)
                                    .get_mut(&slot.owner)
                                    .unwrap(),
                                Some(tag) => {
                                    let variants =
                                        Rc::make_mut(&mut self.choice_variant_shells_by_path)
                                            .get_mut(&slot.owner)
                                            .unwrap();
                                    let ChoiceVariantPayload::Record { fields } =
                                        &mut variants[tag].payload
                                    else {
                                        return Err(InfrastructureFailure::internal(
                                            CompilerStage::AstConstruction,
                                            "scheduled default belongs to a unit variant",
                                        )
                                        .into());
                                    };
                                    fields
                                }
                            };
                            fields[slot.index].value = DeclarationValue::Default(value);
                        }
                        continue;
                    }
                    if let DeclarationStep::PrepareFields(path) = step {
                        let directive_resume = directive_waits.remove(&path);
                        #[cfg(test)]
                        self.record_directive_parser_reentry(directive_resume.as_deref());
                        let result = self.prepare_scheduled_custom_field(
                            header,
                            schedule.field(path),
                            string_table,
                            directive_resume,
                        );
                        match result {
                            Err(ExpressionParseError::DirectiveOperand(wait)) => {
                                schedule.resume_after_wait(
                                    declaration_id,
                                    step,
                                    &wait.requirements,
                                )?;
                                directive_waits.insert(path, wait);
                                continue;
                            }
                            result => result?,
                        }
                    } else if step == DeclarationStep::ResolveShape {
                        let pass = if traits_complete && !members.has_field_defaults() {
                            MemberPass::Publish
                        } else {
                            MemberPass::Shape
                        };
                        self.complete_custom_members(
                            header,
                            Some(trait_environment),
                            pass,
                            string_table,
                        )?;
                    } else if step != DeclarationStep::FinishDefaults
                        && members.has_field_defaults()
                    {
                        if step == DeclarationStep::Resolve {
                            // An omitted slot may have been demanded early. The declaration root
                            // still visits every default, even on unconstructed variants.
                            let mut defaults = Vec::new();
                            members.visit_definitions(
                                header.declaration_path,
                                None,
                                &mut |_, syntax, _| {
                                    defaults.extend(
                                        syntax
                                            .all_fields()
                                            .filter(|field| {
                                                field.default.is_some()
                                                    || matches!(
                                                        field.kind,
                                                        SignatureMemberKind::Inline(_)
                                                    )
                                            })
                                            .map(|field| RequiredDependency {
                                                path: field.id,
                                                site: field.span,
                                            }),
                                    );
                                    Ok::<_, InfrastructureFailure>(())
                                },
                            )?;
                            schedule.resume_after(
                                declaration_id,
                                DeclarationStep::FinishDefaults,
                                &defaults,
                            );
                        }
                    } else if step == DeclarationStep::FinishDefaults
                        || !traits_complete
                        || !schedule.shape_complete(declaration_id)
                    {
                        self.complete_custom_members(
                            header,
                            Some(trait_environment),
                            MemberPass::Publish,
                            string_table,
                        )?;
                        if traits_complete && !members.has_field_defaults() {
                            schedule.mark_shape_complete(declaration_id);
                        }
                    }
                }
                HeaderKind::Function { signature, .. } => {
                    match step {
                        DeclarationStep::RequireContract => {
                            if !self
                                .resolved_function_signatures_by_path
                                .contains_key(&header.declaration_path)
                            {
                                let prerequisites =
                                    self.unresolved_const_signature_type_dependencies(header)?;
                                schedule.require_contract_prerequisites(&prerequisites)?;
                            }
                            continue;
                        }
                        DeclarationStep::ResolveContract => {
                            if !self
                                .resolved_function_signatures_by_path
                                .contains_key(&header.declaration_path)
                            {
                                match self.resolve_signature_contract(
                                    declaration_id,
                                    header,
                                    trait_environment,
                                    string_table,
                                    SignatureDefaultMode::DeferParameterDefaults,
                                ) {
                                    Err(ExpressionParseError::DirectiveOperand(wait))
                                        if signature.evaluation == CallableEvaluation::Runtime =>
                                    {
                                        schedule.resume_after_wait(
                                            declaration_id,
                                            step,
                                            &wait.requirements,
                                        )?;
                                        continue;
                                    }
                                    result => result?,
                                }
                                self.const_body_receiver_catalog(sorted_headers, string_table)?;
                            }
                            continue;
                        }
                        DeclarationStep::ResolveParameter(index)
                            if signature.evaluation == CallableEvaluation::Const =>
                        {
                            let path = signature.parameters[index].id;
                            let directive_resume = directive_waits.remove(&path);
                            #[cfg(test)]
                            self.record_directive_parser_reentry(directive_resume.as_deref());
                            let dependencies = match self.prepare_const_parameter_default(
                                header,
                                index,
                                string_table,
                                directive_resume,
                            ) {
                                Err(ExpressionParseError::DirectiveOperand(wait)) => {
                                    schedule.resume_after_wait(
                                        declaration_id,
                                        step,
                                        &wait.requirements,
                                    )?;
                                    directive_waits.insert(path, wait);
                                    continue;
                                }
                                result => result?,
                            };
                            schedule.resume_after(
                                declaration_id,
                                DeclarationStep::PublishParameter(index),
                                &dependencies,
                            );
                            continue;
                        }
                        DeclarationStep::PublishParameter(index)
                            if signature.evaluation == CallableEvaluation::Const =>
                        {
                            self.publish_const_parameter_default(header, index, string_table)?;
                            continue;
                        }
                        _ if signature.evaluation == CallableEvaluation::Runtime => continue,
                        _ => {}
                    }
                    if !self
                        .resolved_function_signatures_by_path
                        .contains_key(&header.declaration_path)
                    {
                        self.resolve_signature_contract(
                            declaration_id,
                            header,
                            trait_environment,
                            string_table,
                            SignatureDefaultMode::DeferParameterDefaults,
                        )?;
                    }
                    self.resolve_receiver_method_signatures(
                        traits_complete,
                        declaration_lanes,
                        sorted_headers,
                        trait_environment,
                        string_table,
                    )?;
                    let directive_resume = directive_waits.remove(&header.declaration_path);
                    #[cfg(test)]
                    self.record_directive_parser_reentry(directive_resume.as_deref());
                    let dependencies = match self.prepare_const_function_body(
                        header,
                        sorted_headers,
                        string_table,
                        directive_resume,
                    ) {
                        Err(ExpressionParseError::DirectiveOperand(wait)) if schedule.enabled() => {
                            schedule.resume_after_wait(declaration_id, step, &wait.requirements)?;
                            directive_waits.insert(header.declaration_path, wait);
                            continue;
                        }
                        result => result?,
                    };
                    schedule.require(&dependencies);
                }
                HeaderKind::Constant { .. }
                    if !self.resolved_module_constants.contains(declaration_id) =>
                {
                    let source_file_scope = self
                        .module_symbols
                        .source_path_for_header(header)
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "header body range has no prepared source-path identity",
                            )
                        })?;
                    let visibility = self.header_visibility(header)?;

                    // Scheduled constants can run without local const functions (for example,
                    // from a Custom Type field default) and still need the cached readiness
                    // catalogue so resumed receiver lookups see published contracts.
                    let receiver_methods = if self.has_const_functions || schedule.enabled() {
                        Some(self.const_body_receiver_catalog(sorted_headers, string_table)?)
                    } else {
                        None
                    };
                    let directive_resume = directive_waits.remove(&header.declaration_path);
                    #[cfg(test)]
                    self.record_directive_parser_reentry(directive_resume.as_deref());
                    let resolved = session.resolve_constant_header(
                        header,
                        ConstantHeaderInput {
                            top_level_declarations: Rc::clone(&self.declaration_table),
                            resolved_constants: Rc::clone(&self.resolved_module_constants),
                            resolved_type_aliases: Rc::clone(&self.resolved_type_aliases_by_path),
                            resolved_struct_fields_by_path: Rc::clone(
                                &self.resolved_struct_fields_by_path,
                            ),
                            choice_variant_shells_by_path: Rc::clone(
                                &self.choice_variant_shells_by_path,
                            ),
                            receiver_methods,
                            schedule_const_calls: schedule.enabled(),
                            directive_resume,
                            file_visibility: &visibility,
                            source_file_scope,
                            type_environment: &mut self.type_environment,
                            expression_builder: &mut self.context.expression_builder,
                            const_values: &mut self.context.const_values,
                            warnings: &mut self.warnings,
                            path_fork: self.path_fork,
                        },
                        pending_constants.remove(&declaration_id),
                        string_table,
                    );

                    let resolved = match resolved {
                        Err(ExpressionParseError::DirectiveOperand(wait)) => {
                            schedule.resume_after_wait(declaration_id, step, &wait.requirements)?;
                            directive_waits.insert(header.declaration_path, wait);
                            continue;
                        }
                        result => result?,
                    };
                    match resolved {
                        ResolvedConstantHeader::Ready(declaration) => {
                            self.replace_declaration(declaration_id, declaration)?;
                            self.publish_resolved_module_constant(declaration_id);
                        }
                        ResolvedConstantHeader::Pending {
                            declaration,
                            dependencies,
                        } => {
                            pending_constants.insert(declaration_id, declaration);
                            schedule.resume_after(
                                declaration_id,
                                DeclarationStep::PublishConstant,
                                &dependencies,
                            );
                        }
                    }
                }
                _ => {}
            }
        }

        Ok(())
    }

    /// Publish only the selected slot. Sibling defaults may themselves depend on its caller.
    fn fold_custom_default(
        &mut self,
        root: crate::compiler_frontend::ast::expressions::expression_store::ExprId,
        field: &SignatureMemberSyntax,
        scope: &ScopeContext,
        strings: &mut StringTable,
    ) -> Result<crate::compiler_frontend::ast::const_values::ConstValueId, ExpressionParseError>
    {
        let mut cache = TypeCompatibilityCache::new();
        let types = AstTypeInterner::new(&mut self.type_environment, &mut cache);
        let expression = self.context.expression_builder.own(root);

        crate::compiler_frontend::ast::const_values::required_calls::validate_default_references(
            expression.id(),
            &self.context.expression_builder,
            scope,
            &self.context.const_values,
            types.environment(),
        )?;
        let expression = crate::compiler_frontend::ast::expressions::eval_expression::complete_required_const_calls(
                    scope,
                    expression,
                    types.environment(),
                    &mut self.context.expression_builder,
                    &mut self.context.const_values,
                    strings,
                    self.path_fork,
                )
                .map_err(|error| signature_member_error_with_span(error.into(), field))?;
        fold_signature_default(
            expression,
            scope,
            &types,
            &mut self.context.expression_builder,
            &mut self.context.const_values,
            strings,
        )
        .map_err(|error| signature_member_error_with_span(error, field))
    }

    /// Resolve receiver-method signatures needed to classify const-body receiver calls.
    ///
    /// WHY: the whole-module receiver catalog is built after ordinary signatures, but const bodies
    ///      prepare earlier. A method default can depend on a constant still waiting for its
    ///      ordered position, so its signature is retried after that constant publishes.
    ///
    /// The function lane is scanned once per module. Later const bodies retry only the deferred
    /// rows, because every other receiver signature is already resolvable.
    pub(super) fn resolve_receiver_method_signatures(
        &mut self,
        traits_complete: bool,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        trait_environment: &TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        if !self.receiver_methods_scanned {
            self.scan_receiver_method_lane(declaration_lanes, sorted_headers)?;
        }

        // A method whose default read a constant that has since published may now resolve. Only
        // these deferred rows are retried, so each later const body does not rescan every
        // declaration in the module.
        let mut still_deferred = Vec::new();
        for mut probe in std::mem::take(&mut self.deferred_receiver_methods) {
            let header = declaration_lanes.header(probe.declaration_id, sorted_headers)?;
            // Pre-trait capacity resolution sees only provisional nominal slots. Caching
            // a generic receiver now would skip its exact limit check in the late pass.
            if !traits_complete
                && let HeaderKind::Function {
                    generic_parameters,
                    signature,
                } = &header.kind
                && !generic_parameters.is_empty()
            {
                if !probe.pending_receiver_registered {
                    probe.pending_receiver_registered = self.record_pending_receiver(
                        header,
                        signature,
                        trait_environment,
                        string_table,
                    )?;
                }
                still_deferred.push(probe);
                continue;
            }
            match self.resolve_signature_contract(
                probe.declaration_id,
                header,
                trait_environment,
                string_table,
                SignatureDefaultMode::DeferParameterDefaults,
            ) {
                Ok(()) => {}
                Err(ExpressionParseError::DirectiveOperand(_))
                | Err(ExpressionParseError::Diagnostic(_)) => {
                    // Preserve the declared receiver identity for const-body classification.
                    // Its contract remains unready and the ordinary late pass retries the authored
                    // declaration at its sorted position.
                    let HeaderKind::Function { signature, .. } = &header.kind else {
                        still_deferred.push(probe);
                        continue;
                    };
                    if !probe.pending_receiver_registered {
                        match self.record_pending_receiver(
                            header,
                            signature,
                            trait_environment,
                            string_table,
                        ) {
                            Ok(registered) => probe.pending_receiver_registered = registered,
                            Err(error) => {
                                self.deferred_receiver_methods = still_deferred;
                                return Err(error);
                            }
                        }
                    }
                    still_deferred.push(probe);
                }
                Err(error) => {
                    self.deferred_receiver_methods = still_deferred;
                    return Err(error);
                }
            }
        }
        self.deferred_receiver_methods = still_deferred;
        Ok(())
    }

    /// Perform the module's one-time scan of the function lane for receiver-method declarations.
    ///
    /// WHAT: queues runtime receiver candidates identified during header preparation.
    /// WHY: const-body preparation retries only these rows afterwards, so the lane is scanned once
    ///      per module instead of once per const body.
    fn scan_receiver_method_lane(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
    ) -> Result<(), ExpressionParseError> {
        self.receiver_methods_scanned = true;
        for &declaration_id in &declaration_lanes.functions {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            let HeaderKind::Function { signature, .. } = &header.kind else {
                continue;
            };
            if signature.evaluation == CallableEvaluation::Runtime
                && self
                    .module_symbols
                    .receiver_method_paths
                    .contains(&header.declaration_path)
            {
                self.deferred_receiver_methods.push(DeferredReceiverProbe {
                    declaration_id,
                    pending_receiver_registered: false,
                });
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn record_directive_parser_reentry(
        &self,
        wait: Option<&crate::compiler_frontend::ast::directive_wait::DirectiveWait>,
    ) {
        if wait.is_some() {
            self.context
                .const_values
                .execution_meter()
                .borrow_mut()
                .declaration_wait_resumptions += 1;
        }
    }

    /// Parse one const function body once, in Stage 3 dependency order.
    ///
    /// WHAT: resolves the canonical signature, publishes its callable row to environment-time
    ///       scopes, parses the body through the ordinary function-body entry, and retains the
    ///       typed node in the compiler-only preparation owner.
    /// WHY: a constant initializer may call this function as soon as the graph orders it here.
    ///      Reparsing during runtime emission would duplicate declaration work and could not make
    ///      an executable available to the constant that already folded.
    fn prepare_const_function_body(
        &mut self,
        header: &Header,
        sorted_headers: &[Header],
        string_table: &mut StringTable,
        directive_resume: Option<Box<crate::compiler_frontend::ast::directive_wait::DirectiveWait>>,
    ) -> Result<Vec<RequiredDependency>, ExpressionParseError> {
        self.has_const_functions = true;
        if self
            .prepared_const_function_bodies
            .local_prepared_const_body_index(
                header.declaration_path,
                &self.const_function_executables,
            )
            .is_some()
        {
            return Ok(Vec::new());
        }

        let Some(resolved_signature) = self
            .resolved_function_signatures_by_path
            .get(&header.declaration_path)
            .cloned()
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "const function body prepared before its signature resolved.",
            )
            .into());
        };
        self.early_const_function_signatures
            .borrow_mut()
            .signatures
            .insert(
                header.declaration_path.to_owned(),
                resolved_signature.clone(),
            );

        let visibility = self.header_visibility(header)?;
        let source_file_scope = self
            .module_symbols
            .source_path_for_header(header)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "const function header has no prepared source-path identity",
                )
            })?;
        // The whole-module receiver catalog is built after every signature resolves. A const
        // body prepared here still needs the methods whose signatures are already known.
        // Source nominal files and the receiver signatures needed for classification are
        // registered before this walk, so a catalog diagnostic here is an authored declaration
        // error. Reporting it now preserves the true source diagnostic instead of turning a
        // dependent constant into a missing-executable failure. The catalogue is reused across
        // const bodies and refreshed only when a new receiver signature resolves.
        let receiver_methods = self.const_body_receiver_catalog(sorted_headers, string_table)?;
        let mut context = self
            .environment_header_scope(header, string_table)
            .with_file_visibility(visibility)
            .with_early_const_function_signatures(Rc::clone(&self.early_const_function_signatures))
            .with_resolved_module_constants(Rc::clone(&self.resolved_module_constants))
            .with_const_function_executables(Rc::clone(&self.const_function_executables))
            .with_receiver_methods(receiver_methods)
            .with_choice_variant_shells_by_path(Rc::clone(&self.choice_variant_shells_by_path))
            .with_source_file_scope(source_file_scope)
            .with_const_body(ConstBody::Authored(header.name_span));
        let resuming = directive_resume.is_some();
        if let Some(wait) = directive_resume {
            context.resume_directive(*wait)?;
        } else {
            context.declaration_const_callees = Some(Rc::new(std::cell::RefCell::new(Vec::new())));
        }
        context.kind = ContextKind::Function;
        context.enclosing_callable = Some(enclosing_callable_contract(
            &resolved_signature.signature,
            EnclosingCallableOwner::Function,
        ));
        if !resuming {
            context
                .install_parameters(
                    &resolved_signature.signature.parameters,
                    &*self.path_fork,
                    string_table,
                )
                .map_err(ExpressionParseError::Diagnostic)?;
        }

        let body_cursor = {
            let Some(owner) = self.source_token_owners.get(&header.tokens.source()) else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "const function body has no canonical source token owner",
                )
                .into());
            };
            let body_tokens = GenericFunctionBody::source(
                Arc::clone(owner.tokens()),
                header.tokens,
                header.token_sequence,
                header.declaration_path,
            )?;
            self.const_function_body_tokens
                .insert(header.declaration_path, body_tokens);
            match header.token_sequence {
                Some(sequence) => AstCursor::from_source_sequence(owner.tokens(), sequence),
                None => AstCursor::from_source_tokens(owner.tokens(), header.tokens),
            }
            .map_err(|error| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "const function body range is outside its canonical source owner: {error:?}"
                    ),
                )
            })?
        };

        let mut compatibility_cache = TypeCompatibilityCache::new();
        let mut type_interner =
            AstTypeInterner::new(&mut self.type_environment, &mut compatibility_cache);
        let mut body_cursor = body_cursor;
        // Canonical typed-body entry, not a second parser. HIR does not exist while Stage 3
        // folds constants; the compiler-only executable row is the handoff the bounded typed-AST
        // executor consumes.
        //
        // Validation needs the same declaration scope after the body parse consumes it. The clone
        // shares the module tables and allocates one sibling frame, so the body's own locals never
        // leak into the reference check.
        let reference_scope = context.clone();
        let node = match function_body_to_ast(
            &mut body_cursor,
            context,
            None,
            &mut type_interner,
            &mut self.context.expression_builder,
            &mut self.context.const_values,
            &mut self.warnings,
            string_table,
            &mut *self.path_fork,
        ) {
            Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                wait.scope = Some(reference_scope.suspend());
                return Err(ExpressionParseError::DirectiveOperand(wait));
            }
            result => result?,
        }
        .expect_complete_nodes("a source function body")?;
        let mut executable = match executable_for_const_declaration(
            &resolved_signature.signature,
            &node,
            &self.context.expression_builder,
            ConstBodyReferenceScope {
                scope: &reference_scope,
                path_fork: &*self.path_fork,
                constants: &self.context.const_values,
            },
        ) {
            Ok(executable) => executable,
            Err(ConstBodyPreparationError::Unsupported(rejection)) => {
                return Err(ExpressionParseError::Diagnostic(
                    const_body_rejection_diagnostic(&rejection, header.name_span, string_table),
                ));
            }
            Err(ConstBodyPreparationError::Diagnostic(diagnostic)) => {
                return Err(ExpressionParseError::Diagnostic(diagnostic));
            }
            Err(ConstBodyPreparationError::Infrastructure(error)) => {
                return Err(ExpressionParseError::Infrastructure(error));
            }
        };
        let dependencies = std::mem::take(&mut executable.pending_dependencies);
        if let Some(callees) = &reference_scope.declaration_const_callees {
            executable.declaration_callees = std::mem::take(&mut *callees.borrow_mut());
        }
        executable.preparation_order = self.prepared_const_function_bodies.nodes.len();
        self.const_function_executables
            .borrow_mut()
            .insert(header.declaration_path, executable);
        let node = AstNode {
            kind: NodeKind::Function(header.declaration_path, resolved_signature.signature, node),
            span: header.name_span,
            scope: header.declaration_path,
        };
        self.prepared_const_function_bodies.nodes.push(node);
        increment_ast_counter(AstCounter::ConstFunctionBodiesPrepared);
        Ok(dependencies)
    }

    /// Shape dependencies never demand a field's value. Type authored defaults once,
    /// then publish their frozen graphs when the scheduler has completed their prerequisites.
    fn complete_custom_members(
        &mut self,
        header: &Header,
        traits: Option<&TraitEnvironment>,
        pass: MemberPass,
        strings: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let publishing = pass == MemberPass::Publish;
        let HeaderKind::Custom {
            generic_parameters,
            members,
        } = &header.kind
        else {
            return Ok(());
        };
        let visibility = self.header_visibility(header)?;
        let parameters = if traits.is_some() {
            self.generic_parameter_scope_for_header(
                header,
                generic_parameters,
                &visibility,
                strings,
            )?
        } else {
            None
        };
        let owner = self.token_owner(header.tokens.source()).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Custom Type has no prepared source",
            )
        })?;
        let range = owner.full_range().map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("invalid Custom Type source range: {error:?}"),
            )
        })?;
        let source = AstCursor::from_source_tokens(&owner, range)?;
        let mut used = FxHashSet::default();
        members.visit_definitions(header.declaration_path, None, &mut |path, syntax, _| {
            // Drop the shared scope before writing the member maps to avoid an Rc clone
            // of every earlier declaration on each insertion.
            let (fields, variants) = {
                let scope = self
                    .environment_header_scope(header, strings)
                    .with_file_visibility(Arc::clone(&visibility))
                    .with_resolved_module_constants(Rc::clone(&self.resolved_module_constants))
                    .with_choice_variant_shells_by_path(Rc::clone(
                        &self.choice_variant_shells_by_path,
                    ));
                let mut resolve =
                    |fields: &[SignatureMemberSyntax],
                     variant: Option<usize>|
                     -> Result<Vec<Declaration>, ExpressionParseError> {
                        if fields.is_empty() {
                            return Ok(Vec::new());
                        }
                        // The retained syntax and each publication have the same declaration
                        // order. Borrow the earlier slots rather than cloning them into a map.
                        let previous = match variant {
                            Some(index) => scope.choice_variant_shells_by_path.as_ref()
                                .and_then(|rows| rows.get(&path))
                                .and_then(|rows| rows.get(index)).map(ChoiceVariant::fields),
                            None => scope.resolved_struct_fields_by_path.as_ref()
                                .and_then(|rows| rows.get(&path)).map(Vec::as_slice),
                        }.unwrap_or_default();
                        let mut declarations = self.custom_member_declarations(
                            fields,
                            &source,
                            &scope,
                            strings,
                            traits.is_some(),
                        )?;
                        if variant.is_some() && generic_parameters.is_empty() {
                            for field in &declarations {
                                validate_no_non_generic_payload_self_reference(
                                    &header.declaration_path,
                                    field.type_id,
                                    &self.type_environment,
                                    field.binding_span,
                                )?;
                            }
                        }
                        if let Some(traits) = traits {
                            let (mut context, paths) = self.type_resolution_context_with_path_fork(
                                &visibility,
                                parameters.as_ref(),
                                Some(traits),
                            );
                            let parent = if variant.is_some() {
                                paths.parent(fields[0].id).ok_or_else(|| {
                                    InfrastructureFailure::internal(
                                        CompilerStage::AstConstruction,
                                        "payload field has no owner",
                                    )
                                })?
                            } else {
                                path
                            };
                            resolve_struct_field_types(
                                &parent,
                                &mut declarations,
                                &mut context,
                                strings,
                                paths,
                                Some(&scope),
                            )
                            .map_err(|error| match error {
                                StructFieldResolutionError::Diagnostic(diagnostic) => {
                                    ExpressionParseError::Diagnostic(diagnostic)
                                }
                                StructFieldResolutionError::Infrastructure(error) => {
                                    ExpressionParseError::from(*error)
                                }
                            })?;
                            // A later shape pass must not discard a default completed in
                            // the alias prefix or charge its execution a second time.
                            for (declaration, old) in declarations.iter_mut().zip(previous) {
                                if matches!(declaration.value, DeclarationValue::PendingDefault)
                                    && matches!(old.value, DeclarationValue::Initializer(_) | DeclarationValue::Default(_)) {
                                    declaration.value = old.value.clone();
                                }
                            }
                            if pass != MemberPass::Shape {
                                self.prepare_custom_field_defaults(
                                    fields,
                                    &mut declarations,
                                    &source,
                                    &scope,
                                    strings,
                                )?;
                            }
                            if publishing {
                                let (context, _) = self.type_resolution_context_with_path_fork(
                                    &visibility,
                                    parameters.as_ref(),
                                    Some(traits),
                                );
                                crate::compiler_frontend::ast::type_resolution::validate_struct_field_defaults(
                                    &declarations,
                                    &context,
                                )
                                .map_err(|error| match error {
                                    StructFieldResolutionError::Diagnostic(diagnostic) => {
                                        ExpressionParseError::Diagnostic(diagnostic)
                                    }
                                    StructFieldResolutionError::Infrastructure(error) => {
                                        ExpressionParseError::from(*error)
                                    }
                                })?;
                            }
                            if let Some(registered) = self
                                .generic_parameter_lists_by_path
                                .get(&header.declaration_path)
                            {
                                for (field, syntax) in declarations.iter().zip(fields) {
                                    if matches!(syntax.kind, SignatureMemberKind::Inline(_)) {
                                        continue;
                                    }
                                    collect_type_parameter_ids_from_type(
                                        field.type_id,
                                        &registered.canonical_by_local,
                                        &self.type_environment,
                                        &mut used,
                                    );
                                    validate_no_recursive_generic_type(
                                        &header.declaration_path,
                                        field.type_id,
                                        &self.type_environment,
                                        field.binding_span,
                                    )?;
                                    if field.value.default().is_some()
                                        && self
                                            .type_environment
                                            .contains_generic_parameter(field.type_id)
                                    {
                                        return Err(
                                            names_declarations::invalid_struct_default_value(
                                                field.binding_span,
                                            )
                                            .into(),
                                        );
                                    }
                                }
                            }
                        }
                        Ok(declarations)
                    };
                let fields = resolve(&syntax.fields, None)?;
                let mut variants = Vec::with_capacity(syntax.variants.len());
                for (index, variant) in syntax.variants.iter().enumerate() {
                    let payload = if variant.fields.is_empty() {
                        ChoiceVariantPayload::Unit
                    } else {
                        let fields = match resolve(&variant.fields, Some(index)) {
                            Ok(fields) => fields,
                            Err(error) => {
                                return Err(self.label_choice_payload_failure(error, variant.span));
                            }
                        };
                        ChoiceVariantPayload::Record { fields }
                    };
                    variants.push(ChoiceVariant {
                        id: variant.id,
                        span: variant.span,
                        payload,
                    });
                }
                if traits.is_none() || publishing {
                    self.warnings.extend(scope.take_emitted_warnings());
                }
                (fields, variants)
            };
            if traits.is_some() {
                let base = self
                    .type_environment
                    .nominal_id_for_path(&path)
                    .and_then(|id| self.type_environment.type_id_for_nominal_id(id))
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "missing registered Custom Type",
                        )
                    })?;
                let definitions = variants
                    .iter()
                    .enumerate()
                    .map(|(tag, variant)| CustomVariantDefinition {
                        name: variant.id,
                        tag,
                        span: variant.span,
                        payload: field_definitions_from_declarations(variant.fields()),
                    })
                    .collect();
                self.type_environment.update_nominal_members(
                    base,
                    field_definitions_from_declarations(&fields),
                    definitions,
                );
            }
            Rc::make_mut(&mut self.resolved_struct_fields_by_path).insert(path, fields);
            if !variants.is_empty() {
                Rc::make_mut(&mut self.choice_variant_shells_by_path).insert(path, variants);
            }
            Ok::<_, ExpressionParseError>(())
        })?;
        if traits.is_some() {
            validate_generic_parameters_used(generic_parameters, &used, header.name_span)?;
        }
        Ok(())
    }

    fn custom_member_declarations(
        &mut self,
        fields: &[SignatureMemberSyntax],
        source: &AstCursor,
        scope: &ScopeContext,
        strings: &mut StringTable,
        strict: bool,
    ) -> Result<Vec<Declaration>, ExpressionParseError> {
        let fallback = if strict {
            SignatureTypeFallbackPolicy::StrictCapacity
        } else {
            SignatureTypeFallbackPolicy::AllowUnresolvedCapacity
        };
        // Shells expose field types before callable contracts exist. Authored defaults are
        // parsed once in the ordered member pass, after those contracts have been prepared.
        let defaults = SignatureDefaultMode::DeferParameterDefaults;
        let mut cache = TypeCompatibilityCache::new();
        let mut types = AstTypeInterner::new(&mut self.type_environment, &mut cache);
        let mut declarations = Vec::with_capacity(fields.len());
        for field in fields {
            if let SignatureMemberKind::Inline(child) = &field.kind {
                let type_id = self.nominal_type_ids_by_path[&field.id];
                let mut value = DeclarationValue::Absent;
                if child.variants.is_empty() {
                    let children = &self.resolved_struct_fields_by_path[&field.id];
                    if children.iter().all(|child| {
                        matches!(
                            child.value,
                            DeclarationValue::Default(_)
                                | DeclarationValue::Initializer(_)
                                | DeclarationValue::PendingDefault
                        )
                    }) {
                        value = DeclarationValue::PendingDefault;
                    }
                }
                declarations.push(Declaration {
                    id: field.id,
                    type_id,
                    type_syntax: None,
                    value_mode: field.value_mode,
                    value,
                    binding_span: field.span,
                    config_contract: None,
                });
                continue;
            }
            let mut declaration = signature_member_to_declaration(
                field,
                source,
                scope,
                &mut types,
                &mut self.context.expression_builder,
                &mut self.context.const_values,
                strings,
                fallback,
                defaults,
                self.path_fork,
                TypeMismatchContext::StructFieldDefault,
            )
            .map_err(|error| match error {
                ExpressionParseError::NonConstantReferenceInConstant(diagnostic) => {
                    ExpressionParseError::Diagnostic(
                        names_declarations::invalid_struct_default_value(diagnostic.primary_span()),
                    )
                }
                error => match error
                    .at_boundary_without_numeric_retention("the module environment type resolution")
                {
                    Ok(diagnostic) => ExpressionParseError::Diagnostic(diagnostic),
                    Err(error) => error,
                },
            })?;
            if field.default.is_some() {
                declaration.value = DeclarationValue::PendingDefault;
            }
            declarations.push(declaration);
        }
        Ok(declarations)
    }

    fn prepare_scheduled_custom_field(
        &mut self,
        header: &Header,
        slot: DefaultSlot<'_>,
        strings: &mut StringTable,
        directive_resume: Option<Box<crate::compiler_frontend::ast::directive_wait::DirectiveWait>>,
    ) -> Result<(), ExpressionParseError> {
        let mut declaration = match slot.variant {
            Some(tag) => {
                self.choice_variant_shells_by_path[&slot.owner][tag].fields()[slot.index].clone()
            }
            None => self.resolved_struct_fields_by_path[&slot.owner][slot.index].clone(),
        };
        let owner = self.token_owner(header.tokens.source()).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Custom Type has no prepared source",
            )
        })?;
        let range = owner.full_range().map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("invalid Custom Type source range: {error:?}"),
            )
        })?;
        let source = AstCursor::from_source_tokens(&owner, range)?;
        let mut scope = self
            .environment_header_scope(header, strings)
            .with_file_visibility(self.header_visibility(header)?)
            .with_resolved_module_constants(Rc::clone(&self.resolved_module_constants))
            .with_choice_variant_shells_by_path(Rc::clone(&self.choice_variant_shells_by_path));
        if let Some(wait) = directive_resume {
            scope.resume_directive(*wait)?;
        }
        let result = self.prepare_custom_field_defaults(
            std::slice::from_ref(slot.member),
            std::slice::from_mut(&mut declaration),
            &source,
            &scope,
            strings,
        );
        match result {
            Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                for warning in scope.take_emitted_warnings() {
                    self.warnings.push(warning);
                }
                wait.scope = Some(scope.suspend());
                return Err(ExpressionParseError::DirectiveOperand(wait));
            }
            Err(error) => {
                drop(scope);
                return Err(match slot.variant {
                    Some(tag) => self.label_choice_payload_failure(
                        error,
                        self.choice_variant_shells_by_path[&slot.owner][tag].span,
                    ),
                    None => error,
                });
            }
            Ok(()) => drop(scope),
        }
        let fields = match slot.variant {
            None => Rc::make_mut(&mut self.resolved_struct_fields_by_path)
                .get_mut(&slot.owner)
                .unwrap(),
            Some(tag) => {
                let variants = Rc::make_mut(&mut self.choice_variant_shells_by_path)
                    .get_mut(&slot.owner)
                    .unwrap();
                let ChoiceVariantPayload::Record { fields } = &mut variants[tag].payload else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "scheduled default belongs to a unit variant",
                    )
                    .into());
                };
                fields
            }
        };
        fields[slot.index].value = declaration.value;
        Ok(())
    }

    /// Type authored defaults once, only after their member types and callable shapes exist.
    fn prepare_custom_field_defaults(
        &mut self,
        fields: &[SignatureMemberSyntax],
        declarations: &mut [Declaration],
        source: &AstCursor,
        scope: &ScopeContext,
        strings: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let mut cache = TypeCompatibilityCache::new();
        let mut types = AstTypeInterner::new(&mut self.type_environment, &mut cache);
        for (field, declaration) in fields.iter().zip(declarations) {
            if field.default.is_none() || matches!(field.kind, SignatureMemberKind::Inline(_)) {
                continue;
            }
            if !matches!(declaration.value, DeclarationValue::PendingDefault) {
                continue;
            }
            let expression = {
                let mut authored_scope = scope.to_owned();
                authored_scope.retain_declaration_calls();
                parse_signature_default_expression(
                    field,
                    source,
                    declaration.type_id,
                    Some(TypeMismatchContext::StructFieldDefault),
                    &authored_scope,
                    &mut types,
                    &mut self.context.expression_builder,
                    &mut self.context.const_values,
                    strings,
                    self.path_fork,
                )
                .map_err(|error| match error {
                    ExpressionParseError::NonConstantReferenceInConstant(diagnostic) => {
                        names_declarations::invalid_struct_default_value(diagnostic.primary_span())
                            .into()
                    }
                    error => signature_member_error_with_span(error, field),
                })?
            };
            declaration.value = DeclarationValue::Initializer(expression.id());
        }
        Ok(())
    }

    /// Label one choice payload failure at its variant span.
    ///
    /// WHAT: adds a secondary label at `variant_span` to the failing diagnostic and to every
    /// warning already collected, skipping any diagnostic that already has that label.
    /// WHY: a payload failure is reported against the variant that owns it, so the variant is
    /// named even when the offending field sits elsewhere in the source.
    fn label_choice_payload_failure(
        &mut self,
        error: ExpressionParseError,
        variant_span: Option<SourceSpan>,
    ) -> ExpressionParseError {
        let mut failure = match error {
            ExpressionParseError::Diagnostic(diagnostic) => diagnostic,
            other => return other,
        };

        let warnings = self
            .warnings
            .take_diagnostics()
            .into_iter()
            .map(|warning| {
                if warning.has_label_at(variant_span) {
                    warning
                } else {
                    warning.with_label(variant_span, None)
                }
            })
            .collect::<Vec<_>>();
        if !failure.has_label_at(variant_span) {
            failure = failure.with_label(variant_span, None);
        }
        self.warnings = DiagnosticBag::from_diagnostics(warnings);

        ExpressionParseError::Diagnostic(failure)
    }
}
