//! Imported concrete callable signature and carrier projection.
//!
//! Rebase imported free functions and receiver methods into consumer-local signatures and
//! dispatch contracts. Receiver methods keep their defining origins even when the nominal type
//! travels through a value without a local name binding.

use super::*;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;

use crate::compiler_frontend::ast::generic_functions::{
    ConstFunctionMaterialisationTarget, ModuleMaterialisationContext,
    materialise_imported_const_function, materialise_retained_const_function,
};
use crate::compiler_frontend::ast::module_ast::environment::RetainedConstCallable;
use crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::nominal::imported_nominal_path;
use crate::compiler_frontend::ast::statements::functions::{
    CallbackContract, FunctionParameter, FunctionSignature, MaterialisedFunctionSignature,
};
use crate::compiler_frontend::ast::type_resolution::{
    ResolvedFunctionSignature, intern_resolved_function_signature,
};
use crate::compiler_frontend::canonical_type_identity::GenericDeclarationOrigin;
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::execution_constraints::{ConstraintObligations, RequiredConstraints};
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::public_interface::PublicCallableReturnContract;
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, OriginFunctionId, StablePackageIdentity,
};
use crate::compiler_frontend::source::SourceSpan;

use crate::compiler_frontend::symbols::path_interner::PathId;

impl<'context, 'services> AstModuleEnvironmentBuilder<'context, 'services> {
    pub(in crate::compiler_frontend::ast::module_ast::environment::builder) fn project_imported_function_declarations(
        &mut self,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let imported = self
            .binding_environment
            .imported_declarations_by_local_path
            .clone();

        for (local_path, origin) in imported {
            let function = {
                let Some(record) = self
                    .binding_environment
                    .imported_declarations_by_origin
                    .get(&origin)
                else {
                    continue;
                };
                let PublicDeclarationSemantics::Function(function) = &record.semantics else {
                    continue;
                };
                function.clone()
            };
            let generic_parameter_list_id = match &function.category {
                PublicFunctionCategory::ConcreteLocal => None,
                PublicFunctionCategory::GenericTemplate(descriptor) => self
                    .register_imported_generic_parameters(
                        &descriptor.generic_parameters,
                        string_table,
                    )?,
            };

            let MaterialisedFunctionSignature {
                signature,
                function_type_id,
            } = self.project_imported_callable_signature(
                &local_path,
                origin.module_origin().package(),
                &function.parameters,
                &function.return_contract,
                string_table,
                self.binding_environment
                    .imported_declaration_spans_by_local_path
                    .get(&local_path)
                    .copied()
                    .or(self.binding_environment.imported_projection_request_span),
            )?;
            let declaration = Declaration {
                id: local_path,
                type_id: function_type_id,
                type_syntax: None,
                value_mode: ValueMode::ImmutableReference,
                value: DeclarationValue::Shell(DeclarationShell::Function { receiver: None }),
                binding_span: self
                    .binding_environment
                    .imported_declaration_spans_by_local_path
                    .get(&local_path)
                    .copied(),
                config_contract: None,
            };
            Self::unique_declaration_table_mut(&mut self.declaration_table)?
                .append_for_construction(declaration, self.path_fork)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported function declaration path was registered more than once",
                    )
                })?;
            self.resolved_function_signatures_by_path.insert(
                local_path,
                ResolvedFunctionSignature {
                    receiver: None,
                    signature: signature.clone(),
                    evaluation: function.evaluation,
                },
            );

            if let PublicFunctionCategory::GenericTemplate(descriptor) = &function.category {
                let OriginDeclarationId::Function(origin) = origin else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported generic function declaration has no function origin",
                    )
                    .into());
                };
                let generic_parameter_list_id = generic_parameter_list_id.ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported generic function declaration has no projected parameter list",
                    )
                })?;
                let generic_parameter_owner =
                    GenericDeclarationOrigin::free_function(origin.clone())?;

                self.generic_function_templates_by_path.insert(
                    local_path,
                    GenericFunctionTemplate {
                        external_binding: None,
                        function_path: local_path,
                        source_file: PathId::ROOT,
                        declaration_identity: Some(
                            crate::compiler_frontend::semantic_identity::GeneratedDeclarationIdentity::Public(origin),
                        ),
                        generic_parameter_owner: Some(generic_parameter_owner),
                        generic_parameter_list_id,
                        signature: signature.clone(),
                        // This template has no body, so nothing verifies it here. The provider's
                        // artefact carries the mode and constraints its materialised body needs.
                        fast_math: false,
                        required_constraints: ConstraintObligations::default(),
                        symbolic_guarantee_dependencies: descriptor
                            .symbolic_guarantee_dependencies
                            .clone(),
                        body_tokens: None,
                        declaration_span: None,
                    },
                );
                continue;
            }

            // Const imports carry a signature and evaluation fact, but no runtime call contract.
            // Their executable closure is published separately and every call is folded.
            if function.evaluation == CallableEvaluation::Const {
                // Constant initializers in this module can parse before the whole-module lookup
                // table exists, so imported const callables also need the early signature row.
                self.early_const_function_signatures
                    .borrow_mut()
                    .signatures
                    .insert(
                        local_path,
                        ResolvedFunctionSignature {
                            receiver: None,
                            signature: signature.clone(),
                            evaluation: function.evaluation,
                        },
                    );
                let OriginDeclarationId::Function(const_origin) = &origin else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported const callable has no stable function origin",
                    )
                    .into());
                };
                let budget_span = self
                    .binding_environment
                    .imported_declaration_spans_by_local_path
                    .get(&local_path)
                    .copied()
                    .or(self.binding_environment.imported_projection_request_span);
                self.materialise_projected_const_function(
                    const_origin,
                    local_path,
                    string_table,
                    budget_span,
                )?;
                continue;
            }

            let header_contract = self
                .binding_environment
                .imported_functions_by_local_path
                .get(&local_path)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported concrete function declaration has no header-stage call contract",
                    )
                })?;
            self.projected_imported_functions_by_local_path.insert(
                local_path,
                AstImportedFunctionContract {
                    target: header_contract.target.clone(),
                    summary: self
                        .binding_environment
                        .imported_call_summaries_by_origin
                        .get(summary_origin(header_contract)?)
                        .cloned()
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "Imported concrete function has no shared call summary",
                            )
                        })?,
                    ordered_descriptor: self
                        .binding_environment
                        .imported_ordered_descriptors
                        .get(summary_origin(header_contract)?)
                        .cloned(),
                    function_type_id: Some(function_type_id),
                    return_contract: signature.return_contract.clone(),
                },
            );
        }

        Ok(())
    }

    fn const_materialisation_target<'a>(
        &'a mut self,
        string_table: &'a mut StringTable,
        budget_span: Option<SourceSpan>,
    ) -> ConstFunctionMaterialisationTarget<'a> {
        ConstFunctionMaterialisationTarget {
            declaration_table: &mut self.declaration_table,
            resolved_constants: &mut self.resolved_module_constants,
            early_const_function_signatures: &self.early_const_function_signatures,
            const_function_executables: &self.const_function_executables,
            type_environment: &mut self.type_environment,
            expression_builder: &mut self.context.expression_builder,
            const_values: &mut self.context.const_values,
            string_table,
            path_fork: self.path_fork,
            external_package_registry: &self.context.external_package_registry,
            style_directives: self.context.style_directives,
            file_value_resolution: self.context.file_value_resolution.as_ref(),
            template_ir_store: &self.context.template_ir_store,
            provider_materialisations: self.context.provider_materialisations,
            materialised_const_provider_origins: &mut self.materialised_const_provider_origins,
            materialised_const_function_paths: &mut self.materialised_const_function_paths,
            materialised_const_constant_paths: &mut self.materialised_const_constant_paths,
            budget_span,
            budget_owner: self
                .binding_environment
                .imported_projection_request_owner
                .clone(),
        }
    }

    pub(in crate::compiler_frontend::ast::module_ast::environment) fn materialise_declaring_const_callables(
        &mut self,
        declaring: &ModuleMaterialisationContext,
        callables: &[RetainedConstCallable],
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let budget_span = self.binding_environment.imported_projection_request_span;
        for callable in callables {
            let path = callable.local_path;
            self.has_const_functions = true;
            materialise_retained_const_function(
                declaring,
                callable.row_index,
                false,
                path,
                &mut self.const_materialisation_target(string_table, budget_span),
            )?;
            let resolved = self
                .early_const_function_signatures
                .borrow()
                .signatures
                .get(&path)
                .cloned()
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Materialised const method has no installed signature",
                    )
                })?;
            self.resolved_function_signatures_by_path
                .insert(path, resolved);
        }
        Ok(())
    }

    fn materialise_projected_const_function(
        &mut self,
        origin: &OriginFunctionId,
        local_path: PathId,
        string_table: &mut StringTable,
        budget_span: Option<SourceSpan>,
    ) -> Result<(), ExpressionParseError> {
        // The registry is present for canonical module compilation. Generated and
        // config-only AST builds import no source const callables, so absence here stays
        // the pre-existing signature-only path.
        if let Some(registry) = self.context.provider_materialisations {
            self.has_const_functions = true;
            let mut target = self.const_materialisation_target(string_table, budget_span);
            materialise_imported_const_function(origin, local_path, registry, &mut target)?;
        }
        Ok(())
    }

    pub(in crate::compiler_frontend::ast::module_ast::environment::builder) fn project_imported_receiver_method_declarations(
        &mut self,
        retained_provider_methods: Option<&FxHashSet<&OriginFunctionId>>,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let imported = self
            .binding_environment
            .imported_declarations_by_local_path
            .clone();
        let mut imported = imported.into_iter().collect::<Vec<_>>();
        let mut bound_type_origins = imported
            .iter()
            .filter_map(|(_, origin)| match origin {
                OriginDeclarationId::Type(origin) => Some(origin.clone()),
                _ => None,
            })
            .collect::<FxHashSet<_>>();
        for (origin, record) in &self.binding_environment.imported_declarations_by_origin {
            let OriginDeclarationId::Type(type_origin) = origin else {
                continue;
            };
            if !self.imported_type_ids_by_origin.contains_key(type_origin)
                || !matches!(
                    &record.semantics,
                    PublicDeclarationSemantics::Custom(custom) if !custom.receiver_methods.is_empty()
                )
                || !bound_type_origins.insert(type_origin.clone())
            {
                continue;
            }
            // A value can carry a receiver surface without introducing a type name. Use the
            // canonical nominal's synthetic path to project those methods without a binding.
            imported.push((
                imported_nominal_path(type_origin, string_table, self.path_fork)?,
                origin.clone(),
            ));
        }

        for (imported_type_path, origin) in imported {
            let OriginDeclarationId::Type(receiver_origin) = &origin else {
                continue;
            };
            let Some(record) = self
                .binding_environment
                .imported_declarations_by_origin
                .get(&origin)
                .cloned()
            else {
                continue;
            };
            let (methods, generic_parameter_surfaces) = match &record.semantics {
                PublicDeclarationSemantics::Custom(custom) => {
                    (&custom.receiver_methods, &custom.generic_parameters)
                }
                _ => continue,
            };
            let Some(receiver_type_id) = self
                .imported_type_ids_by_origin
                .get(receiver_origin)
                .copied()
            else {
                continue;
            };
            let receiver_definition = self
                .type_environment
                .custom_type_for(receiver_type_id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported receiver nominal has no registered custom definition",
                    )
                })?;
            let receiver =
                crate::compiler_frontend::datatypes::ReceiverKey::Custom(receiver_definition.path);
            let receiver_generic_parameter_list_id = receiver_definition.generic_parameters;

            let receiver_span = self
                .binding_environment
                .imported_declaration_spans_by_local_path
                .get(&imported_type_path)
                .copied()
                .or_else(|| {
                    self.imported_nominal_consumer_spans
                        .get(receiver_origin)
                        .copied()
                })
                .or(self.binding_environment.imported_projection_request_span);
            for method in methods {
                // A retained nominal can describe a selected const method whose body belongs
                // to this compilation. Only the replay template's retained provider references
                // are imported here. Its declaring methods use the selected local const rows.
                if method.evaluation == CallableEvaluation::Const
                    && retained_provider_methods
                        .is_some_and(|methods| !methods.contains(&method.method_origin))
                {
                    continue;
                }

                let method_name = string_table.intern(method.method_origin.defining_name());
                let method_path = self
                    .path_fork
                    .try_intern_child(imported_type_path, method_name)
                    .ok_or_else(token_lexical::logical_path_capacity)?;
                let MaterialisedFunctionSignature {
                    signature,
                    function_type_id,
                } = self.project_imported_callable_signature(
                    &method_path,
                    method.method_origin.module_origin().package(),
                    &method.parameters,
                    &method.return_contract,
                    string_table,
                    receiver_span,
                )?;
                self.resolved_function_signatures_by_path.insert(
                    method_path,
                    ResolvedFunctionSignature {
                        receiver: Some(receiver.clone()),
                        signature: signature.clone(),
                        evaluation: method.evaluation,
                    },
                );

                if method.evaluation == CallableEvaluation::Const {
                    self.register_projected_receiver_method(
                        &method.method_origin,
                        method_path,
                        string_table,
                    )?;
                    self.materialise_projected_const_function(
                        &method.method_origin,
                        method_path,
                        string_table,
                        receiver_span,
                    )?;
                    continue;
                }

                if let PublicReceiverMethodCategory::GenericTemplate(descriptor) = &method.category
                {
                    let generic_parameter_list_id =
                        receiver_generic_parameter_list_id.ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "Imported generic receiver method has no receiver generic parameter list",
                            )
                        })?;
                    if descriptor.generic_parameters.as_slice()
                        != generic_parameter_surfaces.as_slice()
                        || descriptor
                            .generic_parameters
                            .iter()
                            .any(|slot| slot.limit.is_direct())
                    {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "Imported method contract disagrees with its owner parameter list.",
                        )
                        .into());
                    }

                    self.register_projected_receiver_method(
                        &method.method_origin,
                        method_path,
                        string_table,
                    )?;
                    // Replay resolves body spellings in the donor, not through this consumer list.
                    let generic_parameter_owner =
                        GenericDeclarationOrigin::nominal_type(receiver_origin.clone())?;
                    self.generic_function_templates_by_path.insert(
                        method_path,
                        GenericFunctionTemplate {
                            external_binding: None,
                            function_path: method_path,
                            source_file: PathId::ROOT,
                            declaration_identity: Some(GeneratedDeclarationIdentity::Public(
                                method.method_origin.clone(),
                            )),
                            generic_parameter_owner: Some(generic_parameter_owner),
                            generic_parameter_list_id,
                            signature,
                            fast_math: false,
                            required_constraints: ConstraintObligations::default(),
                            symbolic_guarantee_dependencies: descriptor
                                .symbolic_guarantee_dependencies
                                .clone(),
                            body_tokens: None,
                            declaration_span: None,
                        },
                    );
                    continue;
                }

                // An explicit type import binds a receiver method path in headers. A value-carried
                // method without that binding dispatches through the published summary for its origin.
                let header_bound = self
                    .binding_environment
                    .imported_functions_by_local_path
                    .contains_key(&method_path);
                let summary_published = self
                    .binding_environment
                    .imported_call_summaries_by_origin
                    .contains_key(&method.method_origin);
                if !header_bound && !summary_published {
                    // A retained nominal surface can describe a method without retaining its
                    // executable. Do not expose it as callable in this environment.
                    continue;
                }

                let contract = self.projected_imported_receiver_method_contract(
                    method_path,
                    &method.method_origin,
                    function_type_id,
                    signature.return_contract.clone(),
                )?;
                self.register_projected_receiver_method(
                    &method.method_origin,
                    method_path,
                    string_table,
                )?;
                self.projected_imported_functions_by_local_path
                    .insert(method_path, contract);
            }
        }

        Ok(())
    }

    /// Build the contract the callable projection installs for one concrete imported receiver
    /// method.
    ///
    /// WHAT: keeps a header contract's own target and summary origin, and names the method's
    ///       stable origin at the projection path when only the provider's published summary
    ///       backs the projection.
    /// WHY: both cases dispatch the same provider executable, so the contract always carries a
    ///      real stable target and the provider's published summary; a missing summary stays an
    ///      internal failure rather than a fabricated one.
    fn projected_imported_receiver_method_contract(
        &self,
        method_path: PathId,
        method_origin: &OriginFunctionId,
        function_type_id: TypeId,
        return_contract: FunctionReturnContract,
    ) -> Result<AstImportedFunctionContract, InfrastructureFailure> {
        let header_contract = self
            .binding_environment
            .imported_functions_by_local_path
            .get(&method_path);
        let (target, summary_key) = match header_contract {
            Some(contract) => (contract.target.clone(), summary_origin(contract)?),
            None => (
                SourceFunctionTarget::Imported {
                    origin: method_origin.clone(),
                    local_path: method_path,
                },
                method_origin,
            ),
        };
        let summary = self
            .binding_environment
            .imported_call_summaries_by_origin
            .get(summary_key)
            .cloned()
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Imported receiver method has no shared call summary",
                )
            })?;
        Ok(AstImportedFunctionContract {
            target,
            summary,
            ordered_descriptor: self
                .binding_environment
                .imported_ordered_descriptors
                .get(summary_key)
                .cloned(),
            function_type_id: Some(function_type_id),
            return_contract,
        })
    }

    fn register_projected_receiver_method(
        &mut self,
        method_origin: &OriginFunctionId,
        method_path: PathId,
        string_table: &StringTable,
    ) -> Result<(), InfrastructureFailure> {
        if self
            .projected_imported_receiver_methods_by_local_path
            .insert(method_path, method_origin.clone())
            .is_some()
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Imported receiver method path was projected more than once",
            ));
        }
        let replace = self
            .imported_receiver_method_paths_by_origin
            .get(method_origin)
            .is_none_or(|existing| {
                self.path_fork
                    .render_portable(method_path, string_table, &mut Vec::new())
                    < self
                        .path_fork
                        .render_portable(*existing, string_table, &mut Vec::new())
            });
        if replace {
            self.imported_receiver_method_paths_by_origin
                .insert(method_origin.clone(), method_path);
        }
        Ok(())
    }

    fn project_imported_callable_signature(
        &mut self,
        function_path: &PathId,
        owner: &StablePackageIdentity,
        parameter_surfaces: &[PublicParameterTypeSlot],
        return_surfaces: &PublicCallableReturnContract,
        string_table: &mut StringTable,
        span: Option<SourceSpan>,
    ) -> Result<MaterialisedFunctionSignature, ExpressionParseError> {
        let parameters = self.project_imported_parameters(
            function_path,
            owner,
            parameter_surfaces,
            string_table,
            span,
        )?;

        let return_contract = match return_surfaces {
            PublicCallableReturnContract::Returns { success, error } => {
                let success_type_ids = success
                    .iter()
                    .map(|returned| self.intern_imported_canonical_type(&returned.type_identity))
                    .collect::<Result<Vec<_>, _>>()?;

                let error_return = error
                    .as_ref()
                    .map(|error_identity| self.intern_imported_canonical_type(error_identity))
                    .transpose()?;

                FunctionReturnContract::from_slots(success_type_ids, error_return)
            }
            // A provider Never contract crosses the interface as a whole contract without
            // donor-local state.
            PublicCallableReturnContract::Never => FunctionReturnContract::Never,
        };

        let signature = FunctionSignature {
            parameters,
            return_contract,
        };
        let function_type_id =
            intern_resolved_function_signature(&signature, &mut self.type_environment);
        Ok(MaterialisedFunctionSignature {
            signature,
            function_type_id,
        })
    }

    /// Rebuild the parameters below one callable, and the inputs of every callback they receive.
    fn project_imported_parameters(
        &mut self,
        callable_path: &PathId,
        owner: &StablePackageIdentity,
        surfaces: &[PublicParameterTypeSlot],
        string_table: &mut StringTable,
        span: Option<SourceSpan>,
    ) -> Result<Vec<FunctionParameter>, ExpressionParseError> {
        let mut parameters = Vec::with_capacity(surfaces.len());
        for (index, parameter) in surfaces.iter().enumerate() {
            let type_id = self.intern_imported_canonical_type(&parameter.type_identity)?;
            let name = parameter
                .name
                .as_deref()
                .map(|name| string_table.intern(name))
                .unwrap_or_else(|| string_table.get_or_intern(format!("parameter_{index}")));
            let id = self
                .path_fork
                .try_intern_child(*callable_path, name)
                .ok_or_else(token_lexical::logical_path_capacity)?;
            let value_mode = match parameter.access {
                PublicCallParameterAccess::Shared => ValueMode::ImmutableReference,
                PublicCallParameterAccess::Mutable => ValueMode::MutableReference,
            };
            let default = match &parameter.folded_default {
                Some(default) => Some(self.project_imported_folded_value(
                    default,
                    Some((&parameter.default_sites, owner)),
                    type_id,
                    string_table,
                    span,
                )?),
                None => None,
            };
            let callback = match &parameter.callback {
                Some(contract) => {
                    let parameters = self.project_imported_parameters(
                        &id,
                        owner,
                        &contract.parameters,
                        string_table,
                        span,
                    )?;
                    let Some(TypeDefinition::Function(function)) =
                        self.type_environment.get(type_id)
                    else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "Imported callback parameter has no function type",
                        )
                        .into());
                    };
                    Some(Arc::new(CallbackContract {
                        signature: FunctionSignature {
                            parameters,
                            return_contract: function.return_contract.clone(),
                        },
                        constraints: contract.constraints,
                        constraint_sites: RequiredConstraints::default(),
                    }))
                }
                None => None,
            };
            parameters.push(FunctionParameter {
                id,
                type_id,
                value_mode,
                default,
                binding_span: None,
                callback,
            });
        }
        Ok(parameters)
    }
}

/// The stable function origin whose shared call summary a header-stage contract references.
fn summary_origin(
    contract: &crate::compiler_frontend::headers::binding_environment::ImportedFunctionContract,
) -> Result<&OriginFunctionId, InfrastructureFailure> {
    match &contract.target {
        crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget::Imported {
            origin,
            ..
        } => Ok(origin),
        _ => Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
            "Header-stage imported function contract must target an imported origin",
        )),
    }
}
