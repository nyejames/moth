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
use crate::compiler_frontend::ast::type_resolution::resolve_function_signature;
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
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    generics_traits_api, names_declarations,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidConstraintUseReason, InvalidTraitIncompatibilityReason,
};
use crate::compiler_frontend::datatypes::generic_parameters::{
    GenericParameter, GenericParameterList, GenericParameterScope, TypeParameterId,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    FunctionReturnContractSyntax, FunctionReturnSyntax, FunctionSignatureSyntax, ReturnSlotSyntax,
    SignatureMemberSyntax,
};
use crate::compiler_frontend::execution_constraints::misplaced_constraint_name;
use crate::compiler_frontend::headers::binding_environment::FileVisibility;
use crate::compiler_frontend::headers::parse_file_headers::{Header, HeaderKind};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitReceiverRequirement, TraitVisibility,
};
use crate::compiler_frontend::traits::environment::{
    CoreTraitKind, TraitEnvironment, trait_this_name,
};
use crate::compiler_frontend::traits::evidence::TraitEvidenceEnvironment;
use crate::compiler_frontend::traits::ids::{TraitId, TraitRequirementId};
use crate::compiler_frontend::traits::syntax::{
    TraitDeclarationSyntax, TraitReferenceSyntax, TraitRequirementSyntax,
};
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;
use std::sync::Arc;

struct TraitRequirementResolutionInput<'a> {
    header: &'a Header,
    declaration: &'a TraitDeclarationSyntax,
    requirement: &'a TraitRequirementSyntax,
    this_name: StringId,
    this_type: TypeId,
    requirement_id: TraitRequirementId,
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
        let mut source_order_by_trait_id = FxHashMap::default();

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
            let definition_id = definition.id;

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

            source_order_by_trait_id.insert(definition_id, declaration.source_order);
        }

        self.validate_trait_conformance_references(
            sorted_headers,
            &trait_environment,
            string_table,
        )?;

        self.resolve_trait_incompatibilities(
            sorted_headers,
            &source_order_by_trait_id,
            &mut trait_environment,
            string_table,
        )?;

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

        Self::register_core_cast_trait_incompatibility_pairs(trait_environment);

        Ok(())
    }

    /// Registers the automatic incompatibility pairs for core cast traits.
    ///
    /// WHAT: after all thirty core cast traits are registered, groups their `TraitId`s by
    ///      builtin target and records each infallible/fallible pair as incompatible.
    /// WHY: the trait table is the single source of truth; deriving the fifteen pairs from
    ///      these rows avoids a parallel hand-written list and keeps registration consistent.
    fn register_core_cast_trait_incompatibility_pairs(trait_environment: &mut TraitEnvironment) {
        #[derive(Default)]
        struct CoreCastTraitPair {
            infallible: Option<TraitId>,
            fallible: Option<TraitId>,
        }

        let mut trait_ids_by_target: FxHashMap<BuiltinCastTarget, CoreCastTraitPair> =
            FxHashMap::default();

        for metadata in BUILTIN_CAST_TRAIT_ROWS {
            let Some(trait_id) =
                trait_environment.core_trait_id_for_static_name(metadata.trait_name)
            else {
                continue;
            };

            let pair = trait_ids_by_target.entry(metadata.target).or_default();
            match metadata.fallibility {
                BuiltinCastFallibility::Infallible => pair.infallible = Some(trait_id),
                BuiltinCastFallibility::Fallible => pair.fallible = Some(trait_id),
            }
        }

        for pair in trait_ids_by_target.values() {
            if let (Some(infallible), Some(fallible)) = (pair.infallible, pair.fallible) {
                trait_environment.record_incompatible_traits(infallible, fallible);
            }
        }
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
                source_file: crate::compiler_frontend::symbols::path_interner::PathId::ROOT,
                declaration_span: None,
                requirements: Vec::new(),
            };
            trait_evidence_environment.insert_builtin(declaration);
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
        let mut requirement_spans_by_name = FxHashMap::default();
        let mut next_requirement_id = trait_environment.next_requirement_id();

        for requirement in &declaration.requirements {
            if let Some(first_span) =
                requirement_spans_by_name.insert(requirement.name, requirement.span)
            {
                let diagnostic = generics_traits_api::duplicate_trait_requirement(
                    declaration.name,
                    requirement.name,
                    Some(first_span),
                    Some(requirement.span),
                );
                return Err(diagnostic.into());
            }

            let resolved_requirement = self.resolve_trait_requirement(
                TraitRequirementResolutionInput {
                    header,
                    declaration,
                    requirement,
                    this_name,
                    this_type,
                    requirement_id: next_requirement_id,
                    generic_parameter_scope: generic_parameter_scope.as_ref(),
                },
                string_table,
            )?;
            requirements.push(resolved_requirement);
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

    fn resolve_trait_requirement(
        &mut self,
        input: TraitRequirementResolutionInput<'_>,
        string_table: &mut StringTable,
    ) -> Result<ResolvedTraitRequirement, ExpressionParseError> {
        let TraitRequirementResolutionInput {
            header,
            declaration,
            requirement,
            this_name,
            this_type,
            requirement_id,
            generic_parameter_scope,
        } = input;

        let visibility = self.header_visibility(header)?;
        let requirement_span = Some(requirement.span);
        let signature_syntax =
            signature_with_trait_this_as_parameter(&requirement.signature, this_name);
        let (unresolved_signature, signature_context) = self
            .unresolved_trait_requirement_signature(
                header,
                declaration,
                &signature_syntax,
                &visibility,
                SignatureDefaultMode::DeferParameterDefaults,
                string_table,
            )?;

        let (mut type_resolution_context, path_fork) =
            self.type_resolution_context_with_path_fork(&visibility, generic_parameter_scope, None);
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
        let Some(first_parameter) = parameters.first() else {
            let diagnostic = generics_traits_api::unsupported_trait_feature(
                declaration.name,
                string_table.intern("missing This receiver"),
                requirement_span,
            );
            return Err(diagnostic.into());
        };

        let receiver = if first_parameter.value_mode.is_mutable() {
            TraitReceiverRequirement::Mutable { this_type }
        } else {
            TraitReceiverRequirement::Immutable { this_type }
        };
        parameters.remove(0);

        let mut constraint_sites = requirement.signature.constraints;
        constraint_sites.merge_absent(&declaration.constraints);

        Ok(ResolvedTraitRequirement {
            id: requirement_id,
            name: requirement.name,
            receiver,
            parameters,
            return_contract,
            constraints: constraint_sites.set(),
            constraint_sites,
            span: requirement_span,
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
            for requirement in &declaration.requirements {
                if !requirement.signature.has_defaults {
                    continue;
                }
                let visibility = self.header_visibility(header)?;
                self.unresolved_trait_requirement_signature(
                    header,
                    declaration,
                    &requirement.signature,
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
        declaration: &TraitDeclarationSyntax,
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

        if signature.parameters.is_empty() {
            let diagnostic = generics_traits_api::unsupported_trait_feature(
                declaration.name,
                string_table.intern("marker requirement"),
                Some(declaration.name_span),
            );
            return Err(diagnostic.into());
        }

        Ok((signature, signature_context))
    }

    fn validate_trait_conformance_references(
        &self,
        sorted_headers: &[Header],
        trait_environment: &TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        for header in sorted_headers {
            let HeaderKind::TraitConformance { conformance } = &header.kind else {
                continue;
            };

            let visibility = self.header_visibility(header)?;

            for trait_ref in &conformance.traits {
                trait_environment.resolve_visible_trait(
                    trait_ref.name,
                    Some(trait_ref.span),
                    &visibility,
                    string_table,
                )?;
            }
        }

        Ok(())
    }

    fn resolve_trait_incompatibilities(
        &self,
        sorted_headers: &[Header],
        source_order_by_trait_id: &FxHashMap<TraitId, usize>,
        trait_environment: &mut TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let mut recorded_source_pairs: FxHashSet<(TraitId, TraitId)> = FxHashSet::default();

        for header in sorted_headers {
            let HeaderKind::TraitIncompatibility { incompatibility } = &header.kind else {
                continue;
            };

            let visibility = self.header_visibility(header)?;

            let subject_id = self.resolve_trait_incompatibility_reference(
                &incompatibility.subject,
                &incompatibility.subject,
                &visibility,
                trait_environment,
                string_table,
            )?;
            if trait_reference_is_forward(
                self.header_source_path(header),
                subject_id,
                incompatibility.source_order,
                source_order_by_trait_id,
                trait_environment,
            ) {
                let diagnostic = generics_traits_api::invalid_trait_incompatibility(
                    incompatibility.subject.name,
                    Some(incompatibility.subject.name),
                    InvalidTraitIncompatibilityReason::UnknownTrait,
                    Some(incompatibility.subject.span),
                );
                return Err(diagnostic.into());
            }

            for incompatible_trait in &incompatibility.incompatible_traits {
                let incompatible_id = self.resolve_trait_incompatibility_reference(
                    &incompatibility.subject,
                    incompatible_trait,
                    &visibility,
                    trait_environment,
                    string_table,
                )?;
                if trait_reference_is_forward(
                    self.header_source_path(header),
                    incompatible_id,
                    incompatibility.source_order,
                    source_order_by_trait_id,
                    trait_environment,
                ) {
                    let diagnostic = generics_traits_api::invalid_trait_incompatibility(
                        incompatibility.subject.name,
                        Some(incompatible_trait.name),
                        InvalidTraitIncompatibilityReason::UnknownTrait,
                        Some(incompatible_trait.span),
                    );
                    return Err(diagnostic.into());
                }

                if subject_id == incompatible_id {
                    let diagnostic = generics_traits_api::invalid_trait_incompatibility(
                        incompatibility.subject.name,
                        Some(incompatible_trait.name),
                        InvalidTraitIncompatibilityReason::SelfIncompatible,
                        Some(incompatible_trait.span),
                    );
                    return Err(diagnostic.into());
                }

                let normalized_pair = if subject_id.0 < incompatible_id.0 {
                    (subject_id, incompatible_id)
                } else {
                    (incompatible_id, subject_id)
                };

                if !recorded_source_pairs.insert(normalized_pair) {
                    let diagnostic = generics_traits_api::invalid_trait_incompatibility(
                        incompatibility.subject.name,
                        Some(incompatible_trait.name),
                        InvalidTraitIncompatibilityReason::DuplicateRelation,
                        Some(incompatible_trait.span),
                    );
                    return Err(diagnostic.into());
                }

                trait_environment.record_incompatible_traits(subject_id, incompatible_id);

                // Retain the resolved public visibility once, at the same time the
                // symmetric relation is resolved, so the public-interface draft can later
                // attach incompatibilities to direct public trait records without reparsing
                // headers. Only an explicitly public `TRAIT must not TRAIT` header in an
                // export-capable root contributes public-interface metadata; a private
                // relation never enters the draft even when both traits are public.
                if header.file_role.is_export_capable() && header.export_mode.is_public() {
                    trait_environment
                        .record_public_incompatible_traits(subject_id, incompatible_id);
                }
            }
        }

        Ok(())
    }

    fn resolve_trait_incompatibility_reference(
        &self,
        subject: &TraitReferenceSyntax,
        trait_ref: &TraitReferenceSyntax,
        visibility: &FileVisibility,
        trait_environment: &TraitEnvironment,
        string_table: &mut StringTable,
    ) -> Result<TraitId, ExpressionParseError> {
        let trait_id = if let Some(path) = visibility.visible_trait_names.get(&trait_ref.name) {
            trait_environment.id_for_path(path)
        } else {
            trait_environment.core_trait_id_for_name(trait_ref.name, string_table)
        };

        let Some(trait_id) = trait_id else {
            let diagnostic = misplaced_constraint_name(
                InvalidConstraintUseReason::NameUsedAsTrait,
                trait_ref.name,
                Some(trait_ref.span),
                string_table,
            )
            .unwrap_or_else(|| {
                generics_traits_api::invalid_trait_incompatibility(
                    subject.name,
                    Some(trait_ref.name),
                    InvalidTraitIncompatibilityReason::UnknownTrait,
                    Some(trait_ref.span),
                )
            });
            return Err(diagnostic.into());
        };

        Ok(trait_id)
    }

    fn validate_exported_trait_surface(
        &mut self,
        trait_name: StringId,
        requirements: &[ResolvedTraitRequirement],
        public_root_file: &PathId,
        trait_environment: &TraitEnvironment,
    ) -> Result<(), ExpressionParseError> {
        for requirement in requirements {
            for parameter in &requirement.parameters {
                self.validate_public_trait_type(
                    trait_name,
                    parameter.type_id,
                    public_root_file,
                    parameter.binding_span,
                    trait_environment,
                )?;
            }

            if let Some(returns) = requirement.return_contract.ordinary() {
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
fn trait_reference_is_forward(
    header_source_path: PathId,
    trait_id: TraitId,
    relation_source_order: usize,
    source_order_by_trait_id: &FxHashMap<TraitId, usize>,
    trait_environment: &TraitEnvironment,
) -> bool {
    let Some(definition) = trait_environment.get(trait_id) else {
        return false;
    };

    definition.source_file == header_source_path
        && source_order_by_trait_id
            .get(&trait_id)
            .is_some_and(|order| *order > relation_source_order)
}

fn trait_this_parameter_list(this_name: StringId, span: SourceSpan) -> GenericParameterList {
    GenericParameterList {
        parameters: vec![GenericParameter {
            id: TypeParameterId(0),
            name: this_name,
            span: Some(span),
            trait_bounds: Vec::new(),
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
