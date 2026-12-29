//! Trait definition resolution during AST environment construction.
//!
//! WHAT: converts header-stage trait shells into resolved trait metadata with stable IDs and
//! semantic requirement `TypeId`s.
//! WHY: AST owns type resolution, so trait requirement signatures are resolved here while the
//! trait subsystem owns the resulting compile-time metadata.

use super::builder::{AstModuleEnvironmentBuilder, DeclarationPassLanes};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::statements::functions::SignatureDefaultMode;
use crate::compiler_frontend::ast::statements::functions::{
    SignatureTypeFallbackPolicy, UnresolvedFunctionSignature,
    function_signature_from_syntax_with_unresolved_types,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::type_resolution::{
    resolve_function_signature, resolve_parsed_type_annotation,
};
use crate::compiler_frontend::builtins::casts::evidence::{
    builtin_evidence_rows, type_id_for_builtin_target,
};
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastFallibility, BuiltinCastTarget,
};
use crate::compiler_frontend::builtins::casts::traits::{
    BUILTIN_CAST_TRAIT_ROWS, builtin_cast_trait_name, core_cast_trait_for_target_and_fallibility,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    generics_traits_api, names_declarations,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::datatypes::generic_parameters::{
    GenericLimit, GenericParameter, GenericParameterList, GenericParameterScope, TypeParameterId,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    FunctionReturnContractSyntax, FunctionReturnSyntax, FunctionSignatureSyntax, ReturnSlotSyntax,
    SignatureMemberSyntax,
};
use crate::compiler_frontend::headers::binding_environment::FileVisibility;
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitMethodRequirement,
    TraitReceiverRequirement, TraitRequirementKind, TraitVisibility,
};
use crate::compiler_frontend::traits::environment::{
    CoreTraitKind, TraitEnvironment, trait_this_name,
};
use crate::compiler_frontend::traits::evidence::TraitEvidenceEnvironment;
use crate::compiler_frontend::traits::syntax::{
    TraitDeclarationSyntax, TraitRequirementSyntaxKind,
};
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;
use std::sync::Arc;

struct TraitMethodResolutionInput<'a> {
    header: &'a Header,
    visibility: &'a Arc<FileVisibility>,
    declaration: &'a TraitDeclarationSyntax,
    signature: &'a FunctionSignatureSyntax,
    this_name: StringId,
    this_type: TypeId,
    generic_parameter_scope: Option<&'a GenericParameterScope>,
}

impl<'context, 'services> AstModuleEnvironmentBuilder<'context, 'services> {
    /// Register the compiler-owned core traits for this module.
    ///
    /// WHAT: returns a trait environment holding `DISPLAYABLE` and the core cast traits.
    /// WHY: passes that run before user trait declarations resolve still need core trait names
    /// so an ordinary type annotation naming one is rejected as a static contract instead of
    /// falling through to an unknown-type diagnostic. Registration happens once because each
    /// core trait interns a synthetic `This` parameter in the module type environment.
    pub(in crate::compiler_frontend::ast) fn register_core_traits(
        &mut self,
        string_table: &mut StringTable,
    ) -> Result<TraitEnvironment, InfrastructureFailure> {
        let mut trait_environment = TraitEnvironment::new();
        trait_environment.register_core_displayable(&mut self.type_environment, string_table);
        Self::register_core_cast_traits(
            &mut trait_environment,
            &mut self.type_environment,
            string_table,
            self.path_fork,
        )?;

        Ok(trait_environment)
    }

    pub(in crate::compiler_frontend::ast) fn resolve_trait_definitions(
        &mut self,
        declaration_lanes: &DeclarationPassLanes,
        sorted_headers: &[Header],
        mut trait_environment: TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<TraitEnvironment, ExpressionParseError> {
        self.project_imported_trait_declarations(&mut trait_environment, string_table)?;

        for &declaration_id in &declaration_lanes.traits {
            let header = declaration_lanes.header(declaration_id, sorted_headers)?;
            let HeaderKind::Trait { declaration } = &header.kind else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Trait declaration lane contained a different header kind.",
                )
                .into());
            };

            let definition = self.resolve_trait_definition(
                header,
                declaration,
                &trait_environment,
                string_table,
            )?;
            if let Some(existing_id) = trait_environment.insert(definition) {
                let Some(existing_definition) = trait_environment.get(existing_id) else {
                    continue;
                };

                let diagnostic = names_declarations::duplicate_declaration(
                    declaration.name,
                    Some(declaration.name_span),
                );
                let diagnostic = if let Some(previous_span) = existing_definition.declaration_span {
                    diagnostic.with_label(
                        Some(previous_span),
                        Some(LabelDraftMessage::PreviousDeclaration),
                    )
                } else {
                    diagnostic
                };
                return Err(diagnostic.into());
            }
        }

        Ok(trait_environment)
    }

    /// Registers the compiler-owned core cast trait definitions.
    ///
    /// WHAT: iterates the static core cast trait table and registers one
    ///      `ResolvedTraitDefinition` per variant with the trait environment,
    ///      then records a `CoreTraitKind::Castable` classifier so the AST
    ///      environment builder can map trait ids to their builtin target
    ///      and fallibility during evidence registration.
    /// WHY: `cast` requires all thirty `CASTABLE_TO_*` and `TRY_CASTABLE_TO_*`
    ///      trait names to resolve without dependency clauses; sharing one registration
    ///      path with `DISPLAYABLE` keeps the trait environment table-driven
    ///      and prevents drift between the catalogue, the trait definitions,
    ///      and the builtin evidence rows.
    pub(in crate::compiler_frontend::ast) fn register_core_cast_traits(
        trait_environment: &mut TraitEnvironment,
        type_environment: &mut crate::compiler_frontend::datatypes::environment::TypeEnvironment,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        for metadata in BUILTIN_CAST_TRAIT_ROWS {
            let Some(success_type) = type_id_for_builtin_target(
                metadata.target,
                type_environment,
                string_table,
                path_fork,
            ) else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Core cast trait target type was not registered before trait metadata.",
                ));
            };

            let fallible = metadata.fallibility == BuiltinCastFallibility::Fallible;
            let error_return_type = if fallible {
                let Some(error_type) = type_id_for_builtin_target(
                    BuiltinCastTarget::Error,
                    type_environment,
                    string_table,
                    path_fork,
                ) else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Builtin Error type was not registered before fallible core cast traits.",
                    ));
                };
                Some(error_type)
            } else {
                None
            };
            let trait_id = trait_environment.register_core_trait(
                type_environment,
                string_table,
                metadata.trait_name,
                metadata.requirement_name,
                success_type,
                error_return_type,
            );
            trait_environment.record_core_trait_kind(
                trait_id,
                CoreTraitKind::Castable {
                    target: metadata.target,
                    fallibility: metadata.fallibility,
                },
            );
        }

        Ok(())
    }

    /// Registers the compiler-owned builtin evidence rows for every core
    /// cast trait row.
    ///
    /// WHAT: walks builtin evidence rows for registered cast targets and inserts
    ///      one `TraitEvidenceDefinition` with `TraitEvidenceKind::Builtin` for each supported
    ///      (source, target) pair. Missing trait metadata indicates an ordering invariant failure.
    /// WHY: builtin evidence must satisfy static generic-bound checks via `builtin_for`.
    pub(in crate::compiler_frontend::ast) fn register_builtin_cast_evidence(
        trait_environment: &TraitEnvironment,
        trait_evidence_environment: &mut TraitEvidenceEnvironment,
        type_environment: &crate::compiler_frontend::datatypes::environment::TypeEnvironment,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        use crate::compiler_frontend::traits::evidence::environment::{
            TraitEvidenceDefinition, TraitEvidenceKind,
        };

        for row in builtin_evidence_rows() {
            let source = row.source;
            let Some(trait_kind) =
                core_cast_trait_for_target_and_fallibility(row.target, row.fallibility)
            else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Builtin cast evidence row did not map to a registered core cast trait.",
                ));
            };
            let trait_name = builtin_cast_trait_name(trait_kind);
            let Some(trait_id) = trait_environment.core_trait_id_for_static_name(trait_name) else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Core cast trait was not registered before builtin evidence.",
                ));
            };
            let Some(source_type_id) =
                type_id_for_builtin_target(source, type_environment, string_table, path_fork)
            else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Builtin cast evidence source type was not registered.",
                ));
            };

            // Builtin evidence is compiler-owned metadata, not a user declaration.
            let declaration = TraitEvidenceDefinition {
                id: crate::compiler_frontend::traits::ids::TraitEvidenceId(0),
                kind: TraitEvidenceKind::Builtin,
                target_type_id: source_type_id,
                trait_id,
                requirements: Vec::new(),
            };
            trait_evidence_environment.insert(declaration);
        }
        Ok(())
    }

    fn resolve_trait_definition(
        &mut self,
        header: &Header,
        declaration: &TraitDeclarationSyntax,
        trait_environment: &TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<ResolvedTraitDefinition, ExpressionParseError> {
        let visibility = self.header_visibility(header)?;

        let this_name = trait_this_name(string_table);
        let this_parameters = trait_this_parameter_list(this_name, declaration.name_span);
        let registered_this = self.type_environment.register_generic_parameter_list(
            this_parameters
                .parameters
                .iter()
                .map(|parameter| (parameter.id, parameter.name)),
            &FxHashMap::default(),
        );
        let Some(this_canonical_id) = registered_this
            .canonical_by_local
            .get(&TypeParameterId(0))
            .copied()
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Trait `This` synthetic type parameter was not registered.",
            )
            .into());
        };
        let this_type = self
            .type_environment
            .intern_generic_parameter(this_canonical_id, this_name);

        let generic_parameter_scope = self.generic_parameter_scope(
            &this_parameters,
            Some(&registered_this.canonical_by_local),
            Some(header.tokens.source()),
            &visibility,
            string_table,
        )?;

        let mut requirements = Vec::with_capacity(declaration.requirements.len());
        let mut next_requirement_id = trait_environment.next_requirement_id();
        let mut field_scope = None;

        for requirement in &declaration.requirements {
            let span = Some(requirement.span);
            let kind = match &requirement.kind {
                TraitRequirementSyntaxKind::Field(annotation) => {
                    let scope = field_scope.get_or_insert_with(|| {
                        self.environment_header_scope(header, string_table)
                            .with_file_visibility(Arc::clone(&visibility))
                            .with_resolved_module_constants(Rc::clone(
                                &self.resolved_module_constants,
                            ))
                    });
                    let mut resolution_context = self.type_resolution_context_for_with_traits(
                        &visibility,
                        None,
                        Some(trait_environment),
                    );
                    let resolved = resolve_parsed_type_annotation(
                        annotation,
                        span,
                        &mut resolution_context,
                        string_table,
                        Some(scope),
                    )?;
                    let type_id = resolved.type_id.ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "explicit trait field annotation did not resolve to a type",
                        )
                    })?;
                    TraitRequirementKind::Field(type_id)
                }
                TraitRequirementSyntaxKind::Method(signature) => {
                    let method = self.resolve_trait_method(
                        TraitMethodResolutionInput {
                            header,
                            visibility: &visibility,
                            declaration,
                            signature,
                            this_name,
                            this_type,
                            generic_parameter_scope: generic_parameter_scope.as_ref(),
                        },
                        string_table,
                    )?;
                    TraitRequirementKind::Method(method)
                }
            };
            requirements.push(ResolvedTraitRequirement {
                id: next_requirement_id,
                name: requirement.name,
                span,
                kind,
            });
            next_requirement_id.0 += 1;
        }

        for public_root_file in self.public_export_roots_for_header(header) {
            self.validate_exported_trait_surface(
                declaration.name,
                &requirements,
                &public_root_file,
                trait_environment,
            )?;
        }

        Ok(ResolvedTraitDefinition {
            id: trait_environment.next_trait_id(),
            name: declaration.name,
            canonical_path: header.declaration_path.to_owned(),
            source_file: self.header_source_path(header),
            this_type,
            requirements,
            declaration_span: Some(declaration.name_span),
            visibility: TraitVisibility::Source {
                exported: header.export_mode.is_public(),
            },
        })
    }

    fn resolve_trait_method(
        &mut self,
        input: TraitMethodResolutionInput<'_>,
        string_table: &mut StringTable,
    ) -> Result<TraitMethodRequirement, ExpressionParseError> {
        let TraitMethodResolutionInput {
            header,
            visibility,
            declaration,
            signature,
            this_name,
            this_type,
            generic_parameter_scope,
        } = input;

        let signature_syntax = signature_with_trait_this_as_parameter(signature, this_name);
        let (unresolved_signature, signature_context) = self
            .unresolved_trait_requirement_signature(
                header,
                &signature_syntax,
                visibility,
                SignatureDefaultMode::DeferParameterDefaults,
                string_table,
            )?;

        let (mut type_resolution_context, path_fork) =
            self.type_resolution_context_with_path_fork(visibility, generic_parameter_scope, None);
        let resolved_signature = resolve_function_signature(
            &header.declaration_path,
            &unresolved_signature,
            None,
            &mut type_resolution_context,
            path_fork,
            string_table,
            Some(&signature_context),
        )?;

        let FunctionSignature {
            mut parameters,
            return_contract,
        } = resolved_signature.signature;
        // Header parsing already required a first parameter that is `This` or `~This`.
        let receiver = if parameters.remove(0).value_mode.is_mutable() {
            TraitReceiverRequirement::Mutable { this_type }
        } else {
            TraitReceiverRequirement::Immutable { this_type }
        };

        let mut constraint_sites = signature.constraints;
        constraint_sites.merge_absent(&declaration.constraints);

        Ok(TraitMethodRequirement {
            receiver,
            parameters,
            return_contract,
            constraints: constraint_sites.set(),
            constraint_sites,
        })
    }

    /// Check the defaults that trait requirements give to callback inputs.
    ///
    /// WHY: only the selected method calls the callback, so no contract keeps these values. They
    ///      can name module constants, which resolve after the traits themselves.
    pub(super) fn check_trait_requirement_defaults(
        &mut self,
        sorted_headers: &[Header],
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        for header in sorted_headers {
            let HeaderKind::Trait { declaration } = &header.kind else {
                continue;
            };
            for signature in declaration
                .requirements
                .iter()
                .filter_map(|member| member.method())
            {
                if !signature.has_defaults {
                    continue;
                }
                let visibility = self.header_visibility(header)?;
                self.unresolved_trait_requirement_signature(
                    header,
                    signature,
                    &visibility,
                    SignatureDefaultMode::FoldNow,
                    string_table,
                )?;
            }
        }
        Ok(())
    }

    fn unresolved_trait_requirement_signature(
        &mut self,
        header: &Header,
        signature_syntax: &FunctionSignatureSyntax,
        visibility: &Arc<FileVisibility>,
        default_mode: SignatureDefaultMode,
        string_table: &mut StringTable,
    ) -> Result<(UnresolvedFunctionSignature, ScopeContext), ExpressionParseError> {
        // This parse is deliberately the permissive half of a two-step resolution: the caller
        // resolves retained syntax again with the generic parameter scope and trait environment.
        // Keep the same scope for constant-dependent capacities and file visibility.
        let signature_context = self
            .environment_header_scope(header, string_table)
            .with_file_visibility(Arc::clone(visibility))
            .with_resolved_module_constants(Rc::clone(&self.resolved_module_constants))
            .with_choice_variant_shells_by_path(Rc::clone(&self.choice_variant_shells_by_path));

        let owner_tokens = self.token_owner(header.tokens.source()).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "trait requirement header has no prepared source token owner",
            )
        })?;
        // Live parser state stays on the canonical source owner. The transient
        // cursor spans the full canonical source so nested default ranges stay
        // inside its bounds for this signature parse only. `from_source_tokens`
        // retains the canonical owner for later bounded expression handoffs.
        let full = owner_tokens.full_range().map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("trait requirement source range could not be constructed: {error:?}"),
            )
        })?;
        let source_owner = AstCursor::from_source_tokens(&owner_tokens, full).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("trait requirement source range is outside its source owner: {error:?}"),
            )
        })?;
        let mut compatibility_cache = TypeCompatibilityCache::new();
        let mut type_interner =
            AstTypeInterner::new(&mut self.type_environment, &mut compatibility_cache);
        let signature = function_signature_from_syntax_with_unresolved_types(
            signature_syntax,
            None,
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

        Ok((signature, signature_context))
    }

    fn validate_exported_trait_surface(
        &mut self,
        trait_name: StringId,
        requirements: &[ResolvedTraitRequirement],
        public_root_file: &PathId,
        trait_environment: &TraitEnvironment,
    ) -> Result<(), ExpressionParseError> {
        for requirement in requirements {
            let method = match &requirement.kind {
                TraitRequirementKind::Field(type_id) => {
                    self.validate_public_trait_type(
                        trait_name,
                        *type_id,
                        public_root_file,
                        requirement.span,
                        trait_environment,
                    )?;
                    continue;
                }
                TraitRequirementKind::Method(method) => method,
            };

            for parameter in &method.parameters {
                self.validate_public_trait_type(
                    trait_name,
                    parameter.type_id,
                    public_root_file,
                    parameter.binding_span,
                    trait_environment,
                )?;
            }

            if let Some(returns) = method.return_contract.ordinary() {
                for type_id in returns.success() {
                    self.validate_public_trait_type(
                        trait_name,
                        *type_id,
                        public_root_file,
                        requirement.span,
                        trait_environment,
                    )?;
                }
                if let Some(error_type_id) = returns.error() {
                    self.validate_public_trait_type(
                        trait_name,
                        error_type_id,
                        public_root_file,
                        requirement.span,
                        trait_environment,
                    )?;
                }
            }
        }

        Ok(())
    }

    fn validate_public_trait_type(
        &self,
        trait_name: StringId,
        type_id: TypeId,
        public_root_file: &PathId,
        span: Option<SourceSpan>,
        trait_environment: &TraitEnvironment,
    ) -> Result<(), ExpressionParseError> {
        let mut visited_types = FxHashSet::default();
        if self.public_type_id_is_nameable(
            type_id,
            public_root_file,
            trait_environment,
            &mut visited_types,
        ) {
            return Ok(());
        }

        Err(generics_traits_api::trait_private_surface_leak(trait_name, type_id, span).into())
    }
}

fn trait_this_parameter_list(this_name: StringId, span: SourceSpan) -> GenericParameterList {
    GenericParameterList {
        parameters: vec![GenericParameter {
            id: TypeParameterId(0),
            name: this_name,
            span: Some(span),
            limit: GenericLimit::Unrestricted,
            limit_span: None,
        }],
    }
}

fn signature_with_trait_this_as_parameter(
    signature: &FunctionSignatureSyntax,
    this_name: StringId,
) -> FunctionSignatureSyntax {
    FunctionSignatureSyntax {
        parameters: signature
            .parameters
            .iter()
            .map(|parameter| signature_member_with_trait_this(parameter, this_name))
            .collect(),
        return_contract: match &signature.return_contract {
            FunctionReturnContractSyntax::Returns(return_slots) => {
                FunctionReturnContractSyntax::Returns(
                    return_slots
                        .iter()
                        .map(|return_slot| return_slot_with_trait_this(return_slot, this_name))
                        .collect(),
                )
            }
            FunctionReturnContractSyntax::Never => FunctionReturnContractSyntax::Never,
        },
        constraints: signature.constraints,
        evaluation: signature.evaluation,
        has_defaults: signature.has_defaults,
    }
}

fn signature_member_with_trait_this(
    member: &SignatureMemberSyntax,
    this_name: StringId,
) -> SignatureMemberSyntax {
    let mut member = member.clone();
    member.visit_type_annotations_mut(&mut |annotation| {
        *annotation = parsed_type_with_trait_this(annotation, this_name);
    });
    member
}

fn return_slot_with_trait_this(
    return_slot: &ReturnSlotSyntax,
    this_name: StringId,
) -> ReturnSlotSyntax {
    ReturnSlotSyntax {
        value: FunctionReturnSyntax {
            type_annotation: parsed_type_with_trait_this(
                &return_slot.value.type_annotation,
                this_name,
            ),
            span: return_slot.value.span,
        },
        channel: return_slot.channel,
    }
}

fn parsed_type_with_trait_this(parsed_type: &ParsedTypeRef, this_name: StringId) -> ParsedTypeRef {
    match parsed_type {
        ParsedTypeRef::This { span } => ParsedTypeRef::Named {
            name: this_name,
            span: *span,
            local_binding: None,
        },

        ParsedTypeRef::Applied {
            base,
            arguments,
            span,
        } => ParsedTypeRef::Applied {
            base: Box::new(parsed_type_with_trait_this(base, this_name)),
            arguments: arguments
                .iter()
                .map(|argument| parsed_type_with_trait_this(argument, this_name))
                .collect(),
            span: *span,
        },
        ParsedTypeRef::Collection {
            element,
            span,
            fixed_capacity,
        } => ParsedTypeRef::Collection {
            element: Box::new(parsed_type_with_trait_this(element, this_name)),
            span: *span,
            fixed_capacity: fixed_capacity.clone(),
        },

        ParsedTypeRef::Optional { inner, span } => ParsedTypeRef::Optional {
            inner: Box::new(parsed_type_with_trait_this(inner, this_name)),
            span: *span,
        },

        _ => parsed_type.clone(),
    }
}

#[cfg(test)]
#[path = "traits_tests.rs"]
mod traits_tests;
