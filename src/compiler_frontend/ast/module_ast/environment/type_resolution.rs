//! Type resolution for constants and nominal declarations.
//!
//! WHAT: parses constant values and resolves struct field types in header dependency order.
//! WHY: most constants consume the Stage 3 order directly. Typed const receiver calls can reveal
//! a further dependency, so their declaration walk retains the initializer through publication.

use super::builder::{
    AstModuleEnvironmentBuilder, DeclarationPassLanes, field_definitions_from_declarations,
};
use super::const_declaration_schedule::{ConstDeclarationSchedule, DeclarationStep};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{
    AstNode, Declaration, DeclarationShell, DeclarationValue, NodeKind,
};
use crate::compiler_frontend::ast::const_values::const_execution::{
    ConstBodyPreparationError, ConstBodyReferenceScope, const_body_rejection_diagnostic,
    executable_for_const_declaration,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::function_body_to_ast;
use crate::compiler_frontend::ast::generic_bounds::{
    GenericBoundEvidenceContext, validate_nominal_generic_bound_evidence,
};
use crate::compiler_frontend::ast::generic_functions::GenericFunctionBody;
use crate::compiler_frontend::ast::module_ast::emission::emitter::enclosing_callable_contract;
use crate::compiler_frontend::ast::module_ast::environment::constant_resolution::{
    ConstantHeaderInput, ConstantResolutionSession, ConstantResolutionSessionInput,
    ResolvedConstantHeader,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ContextKind, EnclosingCallableOwner,
};
use crate::compiler_frontend::ast::statements::functions::{
    FunctionParameter, SignatureDefaultMode, SignatureTypeFallbackPolicy,
    signature_member_to_declaration,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::type_resolution::{
    StructFieldResolutionError, collect_type_parameter_ids_from_choice_variants,
    collect_type_parameter_ids_from_declarations, resolve_choice_variant_payload_types,
    resolve_struct_constructor_shell_types, resolve_struct_field_types,
    validate_generic_parameters_used, validate_no_recursive_generic_type,
    validate_no_recursive_runtime_structs,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, PublicGenericOwnerKind, TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::definitions::{
    ChoiceTypeDefinition, ChoiceVariantDefinition, ChoiceVariantPayloadDefinition,
    StructTypeDefinition,
};
use crate::compiler_frontend::datatypes::ids::{NominalTypeId, TypeId};
use crate::compiler_frontend::declaration_syntax::choice::{
    ChoiceVariant, ChoiceVariantPayload, ChoiceVariantPayloadSyntax, ChoiceVariantSyntax,
};
use crate::compiler_frontend::declaration_syntax::signature_members::SignatureMemberSyntax;
use std::sync::Arc;

use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::evidence::TraitEvidenceEnvironment;
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use crate::compiler_frontend::value_mode::ValueMode;
use crate::timing_scope_attributed_opt;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;

#[derive(Clone, Copy)]
enum MemberShellSemanticContext {
    StructField,
    ChoicePayloadField,
}

/// How far one Stage 3 constant walk runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConstantWalkScope {
    /// Stop once every constant-dependent alias is published, before trait metadata exists.
    UntilAliasesPublished,
    /// Cover the whole ordered sequence with trait metadata available.
    WholeModule,
}

struct NominalBoundSurfaceValidationContext<'a> {
    trait_environment: &'a TraitEnvironment,
    trait_evidence_environment: &'a TraitEvidenceEnvironment,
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
            match &header.kind {
                HeaderKind::Struct {
                    generic_parameters, ..
                } => {
                    self.struct_source_by_path
                        .insert(header.declaration_path, source_file);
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

                    let struct_def = StructTypeDefinition {
                        id: NominalTypeId(0),
                        path: header.declaration_path,
                        fields: Box::new([]),
                        generic_parameters: generic_param_list_id,
                        const_record: false,
                    };
                    let (_, struct_type_id) =
                        self.type_environment.register_nominal_struct(struct_def);
                    Rc::make_mut(&mut self.nominal_type_ids_by_path)
                        .insert(header.declaration_path, struct_type_id);

                    self.replace_declaration(
                        declaration_id,
                        Declaration {
                            id: header.declaration_path.to_owned(),
                            type_id: struct_type_id,
                            type_syntax: None,
                            value_mode: ValueMode::ImmutableReference,
                            value: DeclarationValue::Shell(DeclarationShell::Struct),
                            binding_span: header.name_span,
                            config_contract: None,
                        },
                    )?;
                }
                HeaderKind::Choice {
                    generic_parameters, ..
                } => {
                    self.choice_source_by_path
                        .insert(header.declaration_path, source_file);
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

                    let choice_def = ChoiceTypeDefinition {
                        id: NominalTypeId(0),
                        path: header.declaration_path,
                        variants: Box::new([]),
                        generic_parameters: generic_param_list_id,
                    };
                    let (_, choice_type_id) =
                        self.type_environment.register_nominal_choice(choice_def);
                    Rc::make_mut(&mut self.nominal_type_ids_by_path)
                        .insert(header.declaration_path, choice_type_id);

                    self.replace_declaration(
                        declaration_id,
                        Declaration {
                            id: header.declaration_path.to_owned(),
                            type_id: choice_type_id,
                            type_syntax: None,
                            value_mode: ValueMode::ImmutableReference,
                            value: DeclarationValue::Shell(DeclarationShell::Choice),
                            binding_span: header.name_span,
                            config_contract: None,
                        },
                    )?;
                }
                _ => {}
            }
        }

        Ok(())
    }

    /// Build unresolved member shells after local aliases are available.
    ///
    /// WHAT: stores unresolved struct field and choice payload shells used as constructor
    /// scaffold. Final TypeIds still come from the later constant-aware member pass.
    /// WHY: member types may name same-module aliases, so this must follow alias resolution
    /// without waiting for folded constant capacities.
    /// Struct defaults stay unfolded here; the strict member pass folds them once constants publish.
    pub(in crate::compiler_frontend::ast) fn prepare_nominal_member_shells(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        for &declaration_id in &declaration_lanes.nominals {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            self.prepare_nominal_member_shell(
                header,
                SignatureDefaultMode::KeepAuthored,
                string_table,
            )?;
        }

        Ok(())
    }

    /// Build the unresolved member shells for one nominal declaration.
    ///
    /// WHY: the Stage 3 constant walk repeats this for a nominal once its member aliases and
    /// capacity constants are published, so the constructor scaffold it feeds is never built
    /// from a provisional alias target. The shell passes keep struct defaults unfolded, because the
    /// module constants they name may not be published yet. Shell passes never report member
    /// warnings: the strict member pass folds every default and reports those warnings once.
    fn prepare_nominal_member_shell(
        &mut self,
        header: &Header,
        default_mode: SignatureDefaultMode,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        match &header.kind {
            HeaderKind::Struct { fields, .. } => {
                let (unresolved_fields, _) = self.unresolved_member_syntax_to_declarations(
                    header,
                    fields,
                    MemberShellSemanticContext::StructField,
                    string_table,
                    SignatureTypeFallbackPolicy::AllowUnresolvedCapacity,
                    default_mode,
                    false,
                )?;
                Rc::make_mut(&mut self.resolved_struct_fields_by_path)
                    .insert(header.declaration_path.to_owned(), unresolved_fields);
            }
            HeaderKind::Choice { variants, .. } => {
                let (unresolved_variants, _) = self.unresolved_choice_variants_for_header(
                    header,
                    variants,
                    string_table,
                    SignatureTypeFallbackPolicy::AllowUnresolvedCapacity,
                    default_mode,
                    false,
                )?;
                Rc::make_mut(&mut self.choice_variant_shells_by_path)
                    .insert(header.declaration_path.to_owned(), unresolved_variants);
            }
            _ => {}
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
        // Constructor scaffolds are built inside the Stage 3 walk below, so each nominal's
        // shells follow the aliases and capacity constants its members use.

        // -------------------
        //  Resolve constants
        // -------------------
        // The guard is scoped to the constant pass alone. Left at function scope it would drop at
        // the end of this function and bill the struct-field and choice-variant loops below to a
        // metric named for constant resolution.
        {
            timing_scope_attributed_opt!(
                _constant_header_guard,
                self.context
                    .timing_metric_family
                    .constant_header_resolution(),
                self.context.timing_context
            );
            self.walk_stage_three_declarations(
                declaration_lanes,
                sorted_headers,
                ConstantWalkScope::WholeModule,
                trait_environment,
                aliases_waiting_for_constants,
                string_table,
            )?;
        }

        // ----------------------------
        //  Resolve struct field types
        // ----------------------------
        for &declaration_id in &declaration_lanes.structs {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            let HeaderKind::Struct {
                generic_parameters,
                fields,
            } = &header.kind
            else {
                continue;
            };

            let visibility = self.header_visibility(header)?;

            let source_file_scope = self.header_source_path(header);
            let generic_parameter_scope = self.generic_parameter_scope_for_header(
                header,
                generic_parameters,
                &visibility,
                string_table,
            )?;
            // Rebuild member shells after constants are available so fixed-capacity
            // expressions in field types fold into final canonical TypeIds. The
            // earlier shell table is intentionally only a constructor-parsing scaffold.
            let resolved_fields = {
                let (unresolved_fields, field_context) = self
                    .unresolved_member_syntax_to_declarations(
                        header,
                        fields,
                        MemberShellSemanticContext::StructField,
                        string_table,
                        SignatureTypeFallbackPolicy::StrictCapacity,
                        SignatureDefaultMode::FoldNow,
                        true,
                    )?;
                let (mut type_resolution_context, path_fork) = self
                    .type_resolution_context_with_path_fork(
                        &visibility,
                        generic_parameter_scope.as_ref(),
                        Some(trait_environment),
                    );

                resolve_struct_field_types(
                    &header.declaration_path,
                    &unresolved_fields,
                    &mut type_resolution_context,
                    string_table,
                    path_fork,
                    Some(&field_context),
                )
                .map_err(|error| match error {
                    StructFieldResolutionError::Diagnostic(diagnostic) => {
                        ExpressionParseError::Diagnostic(diagnostic)
                    }
                    StructFieldResolutionError::Infrastructure(error) => {
                        ExpressionParseError::from(*error)
                    }
                })?
            };

            // Write final canonical struct field definitions into the identity-only
            // TypeEnvironment registration.
            let field_definitions = field_definitions_from_declarations(&resolved_fields);

            if let Some(&type_id) = self.nominal_type_ids_by_path.get(&header.declaration_path) {
                self.type_environment
                    .update_struct_fields(type_id, field_definitions);
            }

            // Update the AST-owned shell table with resolved fields so later stages
            // (including constant parsing) see canonical member metadata.
            Rc::make_mut(&mut self.resolved_struct_fields_by_path).insert(
                header.declaration_path.to_owned(),
                resolved_fields.to_owned(),
            );

            // Every generic parameter declared on the struct must appear in at least one
            // field type; unused parameters indicate a declaration error.
            let mut used_parameters = FxHashSet::default();
            let empty_canonical_by_local = FxHashMap::default();
            let canonical_by_local = self
                .generic_parameter_lists_by_path
                .get(&header.declaration_path)
                .map(|registered| &registered.canonical_by_local)
                .unwrap_or(&empty_canonical_by_local);
            collect_type_parameter_ids_from_declarations(
                &resolved_fields,
                canonical_by_local,
                &self.type_environment,
                &mut used_parameters,
            );
            validate_generic_parameters_used(
                generic_parameters,
                &used_parameters,
                &header.declaration_path,
                header.name_span,
            )?;

            // Generic structs must not contain recursive field types that reference
            // the struct itself through generic parameters.
            if !generic_parameters.is_empty() {
                for field in &resolved_fields {
                    validate_no_recursive_generic_type(
                        &header.declaration_path,
                        field.type_id,
                        &self.type_environment,
                        field.binding_span,
                    )?;
                }
            }

            // Record the source file that owns this struct for later diagnostic rendering.
            self.struct_source_by_path.insert(
                header.declaration_path.to_owned(),
                source_file_scope.to_owned(),
            );
        }

        // --------------------------------------
        //  Resolve choice variant payload types
        // --------------------------------------
        for &declaration_id in &declaration_lanes.choices {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            let HeaderKind::Choice {
                generic_parameters,
                variants,
            } = &header.kind
            else {
                continue;
            };

            let source_file_scope = self.header_source_path(header);
            let visibility = self.header_visibility(header)?;

            let generic_parameter_scope = self.generic_parameter_scope_for_header(
                header,
                generic_parameters,
                &visibility,
                string_table,
            )?;
            // Rebuild payload shells after constants for the same reason as struct
            // fields: final semantic member types must preserve folded fixed capacities.
            let resolved_variants = {
                let (unresolved_variants, payload_context) = self
                    .unresolved_choice_variants_for_header(
                        header,
                        variants,
                        string_table,
                        SignatureTypeFallbackPolicy::StrictCapacity,
                        SignatureDefaultMode::FoldNow,
                        true,
                    )?;
                let mut type_resolution_context = self.type_resolution_context_for_with_traits(
                    &visibility,
                    generic_parameter_scope.as_ref(),
                    Some(trait_environment),
                );

                resolve_choice_variant_payload_types(
                    &unresolved_variants,
                    &mut type_resolution_context,
                    string_table,
                    payload_context.as_ref(),
                )?
            };

            // Every generic parameter declared on the choice must appear in at least one
            // variant payload type; unused parameters indicate a declaration error.
            let mut used_parameters = FxHashSet::default();
            let empty_canonical_by_local = FxHashMap::default();
            let canonical_by_local = self
                .generic_parameter_lists_by_path
                .get(&header.declaration_path)
                .map(|registered| &registered.canonical_by_local)
                .unwrap_or(&empty_canonical_by_local);
            collect_type_parameter_ids_from_choice_variants(
                &resolved_variants,
                canonical_by_local,
                &self.type_environment,
                &mut used_parameters,
            );
            validate_generic_parameters_used(
                generic_parameters,
                &used_parameters,
                &header.declaration_path,
                header.name_span,
            )?;

            // Generic choices must not contain recursive payload types that reference
            // the choice itself through generic parameters.
            if !generic_parameters.is_empty() {
                for variant in &resolved_variants {
                    if let ChoiceVariantPayload::Record { fields } = &variant.payload {
                        for field in fields {
                            validate_no_recursive_generic_type(
                                &header.declaration_path,
                                field.type_id,
                                &self.type_environment,
                                field.binding_span,
                            )?;
                        }
                    }
                }
            }

            // Write final canonical choice variant definitions into the identity-only
            // TypeEnvironment registration.
            let mut variant_definitions = Vec::with_capacity(resolved_variants.len());
            for (tag, variant) in resolved_variants.iter().enumerate() {
                let payload = match &variant.payload {
                    ChoiceVariantPayload::Unit => ChoiceVariantPayloadDefinition::Unit,
                    ChoiceVariantPayload::Record { fields } => {
                        let field_definitions = field_definitions_from_declarations(fields);
                        ChoiceVariantPayloadDefinition::Record {
                            fields: field_definitions,
                        }
                    }
                };

                variant_definitions.push(ChoiceVariantDefinition {
                    name: variant.id,
                    tag,
                    payload,
                    span: variant.span,
                });
            }

            let Some(&choice_type_id) = self.nominal_type_ids_by_path.get(&header.declaration_path)
            else {
                let error = InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "Choice '{}' was not registered before resolved variant update",
                        self.path_fork.render_portable(
                            header.declaration_path,
                            string_table,
                            &mut Vec::new(),
                        )
                    ),
                );
                return Err(error.into());
            };

            self.type_environment
                .update_choice_variants(choice_type_id, variant_definitions.into_boxed_slice());

            // Update the AST-owned shell table with resolved variants for later
            // constant constructor parsing and body emission.
            Rc::make_mut(&mut self.choice_variant_shells_by_path).insert(
                header.declaration_path.to_owned(),
                resolved_variants.to_owned(),
            );
            self.choice_source_by_path.insert(
                header.declaration_path.to_owned(),
                source_file_scope.to_owned(),
            );

            // Replace the placeholder declaration with the resolved choice type.
            self.replace_declaration(
                declaration_id,
                Declaration {
                    id: header.declaration_path.to_owned(),
                    type_id: choice_type_id,
                    type_syntax: None,
                    value_mode: ValueMode::ImmutableReference,
                    value: DeclarationValue::Shell(DeclarationShell::Choice),
                    binding_span: header.name_span,
                    config_contract: None,
                },
            )?;
        }

        // ----------------------------
        //  Validate no recursive runtime structs
        // ----------------------------
        // Ensure no runtime struct contains itself as a field type, directly or indirectly.
        // This check runs after all field types are resolved so the full graph is visible.
        validate_no_recursive_runtime_structs(
            &self.resolved_struct_fields_by_path,
            &self.type_environment,
            &*self.path_fork,
        )?;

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
            let (generic_parameters, owner_kind) = match &header.kind {
                HeaderKind::Struct {
                    generic_parameters, ..
                } => (generic_parameters, PublicGenericOwnerKind::Struct),
                HeaderKind::Choice {
                    generic_parameters, ..
                } => (generic_parameters, PublicGenericOwnerKind::Choice),

                _ => continue,
            };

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
                    &resolved_bounds_by_local,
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
    /// WHAT: checks aliases, nominal member types, and function signatures after trait evidence
    /// has been validated.
    /// WHY: those surfaces are resolved before receiver methods and conformance evidence exist,
    /// but each concrete `Box of T` still needs reusable evidence at its declaration site.
    pub(in crate::compiler_frontend::ast) fn validate_nominal_generic_bound_surfaces(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        trait_environment: &TraitEnvironment,
        trait_evidence_environment: &TraitEvidenceEnvironment,
    ) -> Result<(), ExpressionParseError> {
        for &declaration_id in &declaration_lanes.ordered {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            let validation_context = NominalBoundSurfaceValidationContext {
                trait_environment,
                trait_evidence_environment,
            };

            match &header.kind {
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

                HeaderKind::Struct { .. } => {
                    let Some(fields) = self
                        .resolved_struct_fields_by_path
                        .get(&header.declaration_path)
                    else {
                        continue;
                    };
                    for field in fields.clone() {
                        self.validate_nominal_generic_bound_type_id(
                            field.type_id,
                            field.binding_span,
                            &validation_context,
                        )?;
                    }
                }

                HeaderKind::Choice { .. } => {
                    let Some(variants) = self
                        .choice_variant_shells_by_path
                        .get(&header.declaration_path)
                    else {
                        continue;
                    };
                    for variant in variants.clone() {
                        if let ChoiceVariantPayload::Record { fields } = variant.payload {
                            for field in fields {
                                self.validate_nominal_generic_bound_type_id(
                                    field.type_id,
                                    field.binding_span,
                                    &validation_context,
                                )?;
                            }
                        }
                    }
                }

                HeaderKind::Function { .. } => {
                    let Some(resolved_signature) = self
                        .resolved_function_signatures_by_path
                        .get(&header.declaration_path)
                        .cloned()
                    else {
                        continue;
                    };

                    for parameter in &resolved_signature.signature.parameters {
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
        let evidence_context = GenericBoundEvidenceContext {
            type_environment: &self.type_environment,
            trait_environment: Some(validation_context.trait_environment),
            trait_evidence_environment: Some(validation_context.trait_evidence_environment),
        };

        let instance_name = self
            .type_environment
            .nominal_path(type_id)
            .and_then(|path| self.path_fork.component(*path));
        validate_nominal_generic_bound_evidence(type_id, instance_name, span, &evidence_context)
            .map_err(ExpressionParseError::from)
    }

    /// Resolve struct field and choice variant types needed for constant constructor parsing.
    ///
    /// WHAT: resolves one nominal's member shells into constructor scaffold types.
    /// WHY: constant initializers may contain struct or choice constructors; those constructors
    /// need resolved member types to validate arity and field compatibility at parse time. The
    /// Stage 3 constant walk calls this at the nominal's own position, after its member aliases
    /// and capacity constants exist.
    fn resolve_constructor_shell_for_nominal(
        &mut self,
        header: &Header,
        trait_environment: &TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        {
            match &header.kind {
                HeaderKind::Struct {
                    generic_parameters, ..
                } => {
                    let visibility = self.header_visibility(header)?;

                    let generic_parameter_scope = self.generic_parameter_scope_for_header(
                        header,
                        generic_parameters,
                        &visibility,
                        string_table,
                    )?;

                    let unresolved_fields = self
                        .resolved_struct_fields_by_path
                        .get(&header.declaration_path)
                        .cloned()
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(CompilerStage::AstConstruction,
                                "Struct constructor shells were not registered before constant resolution.",
                            )
                        })?;
                    let resolved_fields = {
                        // The scope holds shared handles to the shell tables.
                        // It must end before the write below, or Rc::make_mut
                        // clones the whole table once per nominal.
                        let scope_context = self
                            .environment_header_scope(header, string_table)
                            .with_file_visibility(Arc::clone(&visibility))
                            .with_resolved_module_constants(Rc::clone(
                                &self.resolved_module_constants,
                            ))
                            .with_choice_variant_shells_by_path(Rc::clone(
                                &self.choice_variant_shells_by_path,
                            ));
                        let (mut type_resolution_context, path_fork) = self
                            .type_resolution_context_with_path_fork(
                                &visibility,
                                generic_parameter_scope.as_ref(),
                                Some(trait_environment),
                            );
                        resolve_struct_constructor_shell_types(
                            &header.declaration_path,
                            &unresolved_fields,
                            &mut type_resolution_context,
                            string_table,
                            path_fork,
                            Some(&scope_context),
                        )
                    }
                    .map_err(|error| match error {
                        StructFieldResolutionError::Diagnostic(diagnostic) => {
                            ExpressionParseError::Diagnostic(diagnostic)
                        }
                        StructFieldResolutionError::Infrastructure(error) => {
                            ExpressionParseError::from(*error)
                        }
                    })?;

                    // Publish the completed constructor field signature to the canonical
                    // nominal definition before any constant initializer can intern a generic
                    // instance.  Generic instances eagerly cache substituted fields; leaving
                    // this base definition empty makes an instance created by an earlier type
                    // annotation retain a zero-parameter constructor view forever.
                    if let Some(&struct_type_id) =
                        self.nominal_type_ids_by_path.get(&header.declaration_path)
                    {
                        let field_definitions =
                            field_definitions_from_declarations(&resolved_fields);
                        self.type_environment
                            .update_struct_fields(struct_type_id, field_definitions);
                    }

                    // Store resolved constructor shell types for constant parsing.
                    Rc::make_mut(&mut self.resolved_struct_fields_by_path)
                        .insert(header.declaration_path.to_owned(), resolved_fields);
                }

                HeaderKind::Choice {
                    generic_parameters, ..
                } => {
                    let visibility = self.header_visibility(header)?;

                    let generic_parameter_scope = self.generic_parameter_scope_for_header(
                        header,
                        generic_parameters,
                        &visibility,
                        string_table,
                    )?;

                    let unresolved_variants = self
                        .choice_variant_shells_by_path
                        .get(&header.declaration_path)
                        .cloned()
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(CompilerStage::AstConstruction,
                                "Choice variant shells were not registered before constant resolution.",
                            )
                        })?;
                    let resolved_variants = {
                        // The scope holds shared handles to the shell tables.
                        // It must end before the write below, or Rc::make_mut
                        // clones the whole table once per nominal.
                        let scope_context = self
                            .environment_header_scope(header, string_table)
                            .with_file_visibility(Arc::clone(&visibility))
                            .with_resolved_module_constants(Rc::clone(
                                &self.resolved_module_constants,
                            ))
                            .with_choice_variant_shells_by_path(Rc::clone(
                                &self.choice_variant_shells_by_path,
                            ));
                        let mut type_resolution_context = self
                            .type_resolution_context_for_with_traits(
                                &visibility,
                                generic_parameter_scope.as_ref(),
                                Some(trait_environment),
                            );
                        resolve_choice_variant_payload_types(
                            &unresolved_variants,
                            &mut type_resolution_context,
                            string_table,
                            Some(&scope_context),
                        )
                    }?;

                    // Publish the completed payload signature before a constant annotation can
                    // intern a generic choice instance.  As with structs, the canonical
                    // environment owns the eager substituted-instance cache, so updating the
                    // base definition is what refreshes any instance created from its shell.
                    if let Some(&choice_type_id) =
                        self.nominal_type_ids_by_path.get(&header.declaration_path)
                    {
                        let mut variant_definitions = Vec::with_capacity(resolved_variants.len());
                        for (tag, variant) in resolved_variants.iter().enumerate() {
                            let payload = match &variant.payload {
                                ChoiceVariantPayload::Unit => ChoiceVariantPayloadDefinition::Unit,
                                ChoiceVariantPayload::Record { fields } => {
                                    let field_definitions =
                                        field_definitions_from_declarations(fields);
                                    ChoiceVariantPayloadDefinition::Record {
                                        fields: field_definitions,
                                    }
                                }
                            };
                            variant_definitions.push(ChoiceVariantDefinition {
                                name: variant.id,
                                tag,
                                payload,
                                span: variant.span,
                            });
                        }
                        self.type_environment.update_choice_variants(
                            choice_type_id,
                            variant_definitions.into_boxed_slice(),
                        );
                    }

                    // Store resolved constructor shell types for constant parsing.
                    Rc::make_mut(&mut self.choice_variant_shells_by_path)
                        .insert(header.declaration_path.to_owned(), resolved_variants);
                }

                _ => {}
            }
        }

        Ok(())
    }

    /// Publish constant-dependent aliases before user trait definitions resolve.
    ///
    /// WHAT: walks the Stage 3 sequence only as far as the last alias waiting for a constant,
    /// folding the constants it passes so every alias target is complete.
    /// WHY: a trait requirement may name such an alias (`names |This| -> Names`), and trait
    /// resolution runs before the main constant pass. Without this prefix walk that requirement
    /// would see no completed alias and report an unknown type name for legal source. Core traits
    /// are already registered, so member shells resolved here keep their trait-name diagnostics.
    pub(in crate::compiler_frontend::ast) fn resolve_constant_dependent_aliases(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        core_traits: &TraitEnvironment,
        aliases_waiting_for_constants: &FxHashSet<PathId>,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        if aliases_waiting_for_constants.is_empty() {
            return Ok(());
        }

        self.walk_stage_three_declarations(
            declaration_lanes,
            sorted_headers,
            ConstantWalkScope::UntilAliasesPublished,
            core_traits,
            aliases_waiting_for_constants,
            string_table,
        )
    }

    /// Walk the ordered Stage 3 declaration sequence for one scope.
    ///
    /// WHAT: drives one [`ConstantResolutionSession`] across the ordered declaration sequence,
    /// publishing each waiting alias, rebuilding each nominal's member shells and constructor
    /// scaffold, and committing each folded constant at its own position.
    /// WHY: Stage 3 already orders a capacity constant before `Items as {capacity T}` and that
    /// alias before a constant typed by it. Walking one sequence honours both edges, so no
    /// consumer sees a provisional alias target. The session owns the module view the pass reads,
    /// so const-heavy modules prepare their side tables a fixed number of times.
    ///
    /// A module with constant-dependent aliases runs this walk twice: the bounded prefix walk
    /// with core traits only, then the whole-module walk with full trait metadata. Constants the
    /// prefix already committed are skipped, and a nominal reached by both walks has its member
    /// shells rebuilt in each, with warnings emitted only by the initial shell pass. Shell
    /// preparation is idempotent. Later declarations inside the prefix walk do consume the
    /// prefix scaffold, and the full walk then rebuilds it with complete trait metadata before
    /// whole-module consumers proceed.
    fn walk_stage_three_declarations(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        scope: ConstantWalkScope,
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
        {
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

        let mut aliases_left = aliases_waiting_for_constants.len();

        let early_signatures = Rc::clone(&self.early_const_function_signatures);
        let mut schedule =
            ConstDeclarationSchedule::new(declaration_lanes, sorted_headers, &early_signatures)?;
        let mut pending_constants = FxHashMap::default();
        if schedule.enabled() {
            let type_prerequisites = self.prepare_const_signature_shapes(
                declaration_lanes,
                sorted_headers,
                trait_environment,
                string_table,
            )?;
            schedule.require(&type_prerequisites);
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

                    if schedule.enabled() {
                        self.publish_const_signature_shapes_after(
                            header.declaration_path,
                            declaration_lanes,
                            sorted_headers,
                            trait_environment,
                            string_table,
                        )?;
                    }
                    aliases_left -= 1;
                    if scope == ConstantWalkScope::UntilAliasesPublished && aliases_left == 0 {
                        break;
                    }
                }
                HeaderKind::Struct { .. } | HeaderKind::Choice { .. } => {
                    // Rebuild this nominal's constructor scaffold now that every alias and
                    // capacity constant it depends on is published.
                    self.prepare_nominal_member_shell(
                        header,
                        SignatureDefaultMode::KeepAuthored,
                        string_table,
                    )?;
                    self.resolve_constructor_shell_for_nominal(
                        header,
                        trait_environment,
                        string_table,
                    )?;
                }
                HeaderKind::Function { signature, .. }
                    if signature.evaluation == CallableEvaluation::Const =>
                {
                    if schedule.enabled() {
                        if step == DeclarationStep::Resolve {
                            let dependencies = self.prepare_const_parameter_defaults(
                                declaration_id,
                                header,
                                trait_environment,
                                string_table,
                            )?;
                            schedule.resume_after(
                                declaration_id,
                                DeclarationStep::FinishDefaults,
                                &dependencies,
                            );
                            continue;
                        }
                        self.publish_const_parameter_defaults(header, string_table)?;
                    } else {
                        self.resolve_one_function_signature(
                            declaration_id,
                            header,
                            trait_environment,
                            string_table,
                        )?;
                    }
                    self.resolve_receiver_method_signatures(
                        declaration_lanes,
                        sorted_headers,
                        trait_environment,
                        string_table,
                    )?;
                    self.prepare_const_function_body(header, sorted_headers, string_table)?;
                    if schedule.enabled() {
                        let executables = self.const_function_executables.borrow();
                        let executable =
                            executables.get(&header.declaration_path).ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::AstConstruction,
                                    "Prepared const declaration has no executable.",
                                )
                            })?;
                        schedule.require(&executable.callees);
                    }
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

                    let receiver_methods = if self.has_const_functions {
                        Some(self.const_body_receiver_catalog(sorted_headers, string_table)?)
                    } else {
                        None
                    };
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
                            defer_const_calls: schedule.enabled(),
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
                    )?;

                    match resolved {
                        ResolvedConstantHeader::Ready(declaration) => {
                            self.replace_declaration(declaration_id, declaration)?;
                            self.publish_resolved_module_constant(declaration_id);
                            if schedule.enabled() {
                                self.publish_const_signature_shapes_after(
                                    header.declaration_path,
                                    declaration_lanes,
                                    sorted_headers,
                                    trait_environment,
                                    string_table,
                                )?;
                            }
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

    /// Resolve receiver-method signatures needed to classify const-body receiver calls.
    ///
    /// WHY: the whole-module receiver catalog is built after ordinary signatures, but const bodies
    ///      prepare earlier. A method default can depend on a constant still waiting for its
    ///      ordered position, so its signature is retried after that constant publishes.
    ///
    /// The function lane is scanned once per module. Later const bodies retry only the deferred
    /// rows, because every other receiver signature is already resolvable.
    fn resolve_receiver_method_signatures(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        trait_environment: &TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        if !self.receiver_methods_scanned {
            self.scan_receiver_method_lane(declaration_lanes, sorted_headers, string_table)?;
        }

        // A method whose default read a constant that has since published may now resolve. Only
        // these deferred rows are retried, so each later const body does not rescan every
        // declaration in the module.
        let mut still_deferred = Vec::new();
        for declaration_id in std::mem::take(&mut self.deferred_receiver_methods) {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            match self.resolve_one_function_signature(
                declaration_id,
                header,
                trait_environment,
                string_table,
            ) {
                Ok(()) => {}
                Err(ExpressionParseError::Diagnostic(_)) => still_deferred.push(declaration_id),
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
    /// WHAT: records every function whose first parameter is named `this` as a deferred receiver
    ///       row and marks the lane scanned.
    /// WHY: const-body preparation retries only these rows afterwards, so the lane is scanned once
    ///      per module instead of once per const body.
    fn scan_receiver_method_lane(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let receiver_name = string_table.intern("this");
        self.receiver_methods_scanned = true;
        for &declaration_id in &declaration_lanes.functions {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            let HeaderKind::Function { signature, .. } = &header.kind else {
                continue;
            };
            if signature.evaluation == CallableEvaluation::Runtime
                && signature.parameters.first().is_some_and(|parameter| {
                    self.path_fork.component(parameter.id) == Some(receiver_name)
                })
            {
                self.deferred_receiver_methods.push(declaration_id);
            }
        }
        Ok(())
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
    ) -> Result<(), ExpressionParseError> {
        self.has_const_functions = true;
        if self
            .prepared_const_function_paths
            .contains(&header.declaration_path)
        {
            return Ok(());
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
            .with_source_file_scope(source_file_scope)
            .with_const_body(header.name_span);
        context.kind = ContextKind::Function;
        context.enclosing_callable = Some(enclosing_callable_contract(
            &resolved_signature.signature,
            EnclosingCallableOwner::Function,
        ));
        context
            .set_local_declarations(
                resolved_signature
                    .signature
                    .parameters
                    .iter()
                    .map(FunctionParameter::to_local_declaration)
                    .collect(),
                &*self.path_fork,
                string_table,
            )
            .map_err(ExpressionParseError::Diagnostic)?;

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
        let node = function_body_to_ast(
            &mut body_cursor,
            context,
            None,
            &mut type_interner,
            &mut self.context.expression_builder,
            &mut self.context.const_values,
            &mut self.warnings,
            string_table,
            &mut *self.path_fork,
        )?
        .expect_complete_nodes("a source function body")?;
        let executable = match executable_for_const_declaration(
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
        self.const_function_executables
            .borrow_mut()
            .insert(header.declaration_path, executable);
        let node = AstNode {
            kind: NodeKind::Function(header.declaration_path, resolved_signature.signature, node),
            span: header.name_span,
            scope: header.declaration_path,
        };
        self.prepared_const_function_paths
            .insert(header.declaration_path);
        self.prepared_const_function_bodies.push(node);
        increment_ast_counter(AstCounter::ConstFunctionBodiesPrepared);
        Ok(())
    }

    /// Convert parsed signature member syntax into unresolved `Declaration` shells.
    ///
    /// WHAT: produces `Declaration` values for struct fields or choice payload fields
    /// from the shared signature-member parser.
    /// WHY: struct and choice declarations use the same surface syntax for members,
    /// but struct defaults require different diagnostics when they reference non-constant values.
    #[allow(
        clippy::too_many_arguments,
        reason = "member resolution keeps the mutable environment builder, header, fields, context, policies, flags and mutable string table as separate inputs"
    )]
    fn unresolved_member_syntax_to_declarations(
        &mut self,
        header: &Header,
        fields: &[SignatureMemberSyntax],
        member_context: MemberShellSemanticContext,
        string_table: &mut StringTable,
        fallback_policy: SignatureTypeFallbackPolicy,
        default_mode: SignatureDefaultMode,
        emit_warnings: bool,
    ) -> Result<(Vec<Declaration>, ScopeContext), ExpressionParseError> {
        let visibility = self.header_visibility(header)?;

        let field_context = self
            .environment_header_scope(header, string_table)
            .with_file_visibility(Arc::clone(&visibility))
            .with_resolved_module_constants(Rc::clone(&self.resolved_module_constants))
            .with_choice_variant_shells_by_path(Rc::clone(&self.choice_variant_shells_by_path));

        // Parse each field inside a temporary scope so that type-resolution errors
        // can be remapped to the appropriate diagnostic for struct defaults vs choice payloads.
        let conversion_result = (|| -> Result<Vec<Declaration>, ExpressionParseError> {
            let owner_tokens = self.token_owner(header.tokens.source()).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "member-bearing header has no prepared source token owner",
                )
            })?;
            // Live parser state stays on the canonical source owner. The transient
            // cursor spans the full canonical source so nested default ranges stay
            // inside its bounds for this member-shell parse only. `from_source_tokens`
            // retains the canonical owner for later bounded expression handoffs.
            let full = owner_tokens.full_range().map_err(|error| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "member-bearing header source range could not be constructed: {error:?}"
                    ),
                )
            })?;
            let source_owner =
                AstCursor::from_source_tokens(&owner_tokens, full).map_err(|error| {
                    InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                        "member-bearing header source range is outside its source owner: {error:?}"
                    ))
                })?;
            let mut compatibility_cache = TypeCompatibilityCache::new();
            let mut type_interner =
                AstTypeInterner::new(&mut self.type_environment, &mut compatibility_cache);

            let mut declarations = Vec::with_capacity(fields.len());
            for field in fields {
                let declaration = signature_member_to_declaration(
                    field,
                    &source_owner,
                    &field_context,
                    &mut type_interner,
                    &mut self.context.expression_builder,
                    &mut self.context.const_values,
                    string_table,
                    fallback_policy,
                    default_mode,
                    self.path_fork,
                    match member_context {
                        MemberShellSemanticContext::StructField => {
                            TypeMismatchContext::StructFieldDefault
                        }
                        MemberShellSemanticContext::ChoicePayloadField => {
                            TypeMismatchContext::Declaration
                        }
                    },
                )
                .map_err(|error| match error {
                    ExpressionParseError::NonConstantReferenceInConstant(diagnostic) => {
                        let diagnostic = match member_context {
                            MemberShellSemanticContext::StructField => {
                                names_declarations::invalid_struct_default_value(
                                    diagnostic.primary_span(),
                                )
                            }
                            MemberShellSemanticContext::ChoicePayloadField => diagnostic,
                        };
                        ExpressionParseError::Diagnostic(diagnostic)
                    }
                    error => match error.at_boundary_without_numeric_retention(
                        "the module environment type resolution",
                    ) {
                        Ok(diagnostic) => ExpressionParseError::Diagnostic(diagnostic),
                        Err(error) => error,
                    },
                })?;
                declarations.push(declaration);
            }

            Ok(declarations)
        })();

        let declarations = conversion_result?;

        if emit_warnings {
            for warning in field_context.take_emitted_warnings() {
                self.warnings.push(warning);
            }
        }

        Ok((declarations, field_context))
    }

    /// Convert parsed choice variant syntax into `ChoiceVariant` shells with unresolved payloads.
    ///
    /// WHAT: builds `ChoiceVariant` values from header-parsed syntax, keeping payload
    /// field types as unresolved `Declaration` shells.
    /// WHY: choice variants must record their shape early so constructor parsing can
    /// check tag names and arity, while payload type resolution happens later.
    fn unresolved_choice_variants_for_header(
        &mut self,
        header: &Header,
        variants: &[ChoiceVariantSyntax],
        string_table: &mut StringTable,
        fallback_policy: SignatureTypeFallbackPolicy,
        default_mode: SignatureDefaultMode,
        emit_warnings: bool,
    ) -> Result<(Vec<ChoiceVariant>, Option<ScopeContext>), ExpressionParseError> {
        let mut resolved_variants = Vec::with_capacity(variants.len());
        let mut type_resolution_scope = None;

        for variant in variants {
            let payload = match &variant.payload {
                ChoiceVariantPayloadSyntax::Unit => ChoiceVariantPayload::Unit,

                ChoiceVariantPayloadSyntax::Record { fields } => {
                    let (declarations, field_context) = self
                        .unresolved_member_syntax_to_declarations(
                            header,
                            fields,
                            MemberShellSemanticContext::ChoicePayloadField,
                            string_table,
                            fallback_policy,
                            default_mode,
                            emit_warnings,
                        )
                        .map_err(|error| self.label_choice_payload_failure(error, variant.span))?;
                    if type_resolution_scope.is_none() {
                        type_resolution_scope = Some(field_context);
                    }
                    ChoiceVariantPayload::Record {
                        fields: declarations,
                    }
                }
            };

            resolved_variants.push(ChoiceVariant {
                id: variant.id,
                payload,
                span: variant.span,
            });
        }

        Ok((resolved_variants, type_resolution_scope))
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
