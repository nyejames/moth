//! Reachability-driven nominal shell and member projection.

use super::*;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::public_interface::PublicCallableReturnContract;

fn collect_semantic_type_origins(
    semantics: &PublicDeclarationSemantics,
    origins: &mut FxHashSet<OriginTypeId>,
) {
    match semantics {
        PublicDeclarationSemantics::Function(function) => {
            for parameter in &function.parameters {
                collect_parameter_type_origins(parameter, origins);
            }
            collect_return_contract_type_origins(&function.return_contract, origins);
        }
        PublicDeclarationSemantics::Struct(structure) => {
            for field in &structure.fields {
                collect_canonical_type_origins(&field.type_identity, origins);
                if let Some(default) = &field.folded_default {
                    collect_folded_type_origins(default, origins);
                }
            }
            for method in &structure.receiver_methods {
                collect_receiver_method_type_origins(method, origins);
            }
        }
        PublicDeclarationSemantics::Choice(choice) => {
            for variant in &choice.variants {
                for field in &variant.payload_fields {
                    collect_canonical_type_origins(&field.type_identity, origins);
                }
            }
            for method in &choice.receiver_methods {
                collect_receiver_method_type_origins(method, origins);
            }
        }
        PublicDeclarationSemantics::TransparentAlias(alias) => {
            collect_canonical_type_origins(&alias.target_type_identity, origins);
        }
        PublicDeclarationSemantics::Constant(constant) => {
            collect_canonical_type_origins(&constant.type_identity, origins);
            collect_folded_type_origins(&constant.folded_value, origins);
        }
        // Trait requirements are not walked here. `reachable_imported_type_origins` seeds them
        // for every retained trait, because trait projection covers the whole closure.
        PublicDeclarationSemantics::Trait(_) => {}
    }
}

fn collect_receiver_method_type_origins(
    method: &crate::compiler_frontend::public_interface::PublicReceiverMethodSemantics,
    origins: &mut FxHashSet<OriginTypeId>,
) {
    for parameter in &method.parameters {
        collect_parameter_type_origins(parameter, origins);
    }
    collect_return_contract_type_origins(&method.return_contract, origins);
}

/// Collect every canonical type origin named by one public return contract.
///
/// WHAT: walks the ordinary success slots and error channel, and visits nothing for a declared
///       Never contract, which names no type identity at all.
/// WHY: both function and receiver-method projection need the same walk; matching the contract
///      keeps Never explicit instead of reading it through an ordinary-slots accessor.
fn collect_return_contract_type_origins(
    contract: &PublicCallableReturnContract,
    origins: &mut FxHashSet<OriginTypeId>,
) {
    let PublicCallableReturnContract::Returns { success, error } = contract else {
        return;
    };

    for returned in success {
        collect_canonical_type_origins(&returned.type_identity, origins);
    }

    if let Some(error) = error {
        collect_canonical_type_origins(error, origins);
    }
}

/// Collect the origins of one public parameter slot, including its contract-owned type.
///
/// WHAT: walks the slot's own identity and any `Route` input through the slot's traversal owner,
///       then its folded default.
/// WHY: a projected imported callable must declare a consumer-local nominal for every type its
///      signature names, and the Route input is part of that signature.
fn collect_parameter_type_origins(
    parameter: &crate::compiler_frontend::public_interface::PublicParameterTypeSlot,
    origins: &mut FxHashSet<OriginTypeId>,
) {
    for identity in parameter.semantic_type_identities() {
        collect_canonical_type_origins(identity, origins);
    }
    if let Some(default) = &parameter.folded_default {
        collect_folded_type_origins(default, origins);
    }
}

/// Collect the source nominal origins named by one canonical identity and everything it contains.
///
/// WHY: the recursion over option, collection, map and generic-instance arguments belongs to
///      `CanonicalTypeIdentity::visit`, so this module only decides which visited identities name
///      an imported nominal.
fn collect_canonical_type_origins(
    identity: &CanonicalTypeIdentity,
    origins: &mut FxHashSet<OriginTypeId>,
) {
    identity.visit(&mut |visited| insert_nominal_origin(visited, origins));
}

/// Collect the source nominal origins retained by one folded value.
///
/// WHY: `PublicFoldedValue::visit_type_identities` owns the walk through records, choices, ranges
///      and options, so folded and canonical collection share one origin filter.
fn collect_folded_type_origins(value: &PublicFoldedValue, origins: &mut FxHashSet<OriginTypeId>) {
    value.visit_type_identities(&mut |visited| insert_nominal_origin(visited, origins));
}

/// Insert the origin of one visited identity when it names an imported nominal.
///
/// WHY: only source nominals and generic-instance bases need a consumer-local declaration.
///      Builtins, private nominals, opaque externals, generic parameters and anonymous const
///      records never do, so every variant is listed rather than hidden behind a wildcard.
fn insert_nominal_origin(identity: &CanonicalTypeIdentity, origins: &mut FxHashSet<OriginTypeId>) {
    match identity {
        CanonicalTypeIdentity::SourceNominal(origin)
        | CanonicalTypeIdentity::GenericInstance { base: origin, .. } => {
            origins.insert(origin.clone());
        }
        CanonicalTypeIdentity::Builtin(_)
        | CanonicalTypeIdentity::ModulePrivateNominal(_)
        | CanonicalTypeIdentity::ModulePrivateGenericInstance { .. }
        | CanonicalTypeIdentity::ExternalOpaque(_)
        | CanonicalTypeIdentity::GenericParameter(_)
        | CanonicalTypeIdentity::AnonymousConstRecord
        | CanonicalTypeIdentity::Collection { .. }
        | CanonicalTypeIdentity::OrderedMap { .. }
        | CanonicalTypeIdentity::Option(_) => {}
    }
}

impl<'context, 'services> AstModuleEnvironmentBuilder<'context, 'services> {
    pub(in crate::compiler_frontend::ast::module_ast::environment::builder) fn project_imported_nominal_declarations(
        &mut self,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let reachable_origins = self.reachable_imported_type_origins();
        let mut imported_nominals = self
            .binding_environment
            .imported_declarations_by_origin
            .values()
            .filter_map(|record| match &record.origin {
                OriginDeclarationId::Type(origin) if reachable_origins.contains(origin) => {
                    match &record.semantics {
                        PublicDeclarationSemantics::Struct(_)
                        | PublicDeclarationSemantics::Choice(_) => {
                            Some((origin.clone(), record.clone()))
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        imported_nominals.sort_by(|left, right| left.0.cmp(&right.0));

        for (origin, record) in &imported_nominals {
            let nominal_path = imported_nominal_path(origin, string_table, self.path_fork)?;
            let generic_parameters = match &record.semantics {
                PublicDeclarationSemantics::Struct(semantics) => &semantics.generic_parameters,
                PublicDeclarationSemantics::Choice(semantics) => &semantics.generic_parameters,
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported nominal projection received a non-nominal declaration",
                    )
                    .into());
                }
            };
            let generic_parameter_list_id =
                self.register_imported_generic_parameters(generic_parameters, string_table)?;

            let type_id = match &record.semantics {
                PublicDeclarationSemantics::Struct(_) => {
                    self.type_environment
                        .register_nominal_struct(StructTypeDefinition {
                            id: NominalTypeId(0),
                            path: nominal_path,
                            fields: Box::new([]),
                            generic_parameters: generic_parameter_list_id,
                            const_record: false,
                        })
                        .1
                }
                PublicDeclarationSemantics::Choice(_) => {
                    self.type_environment
                        .register_nominal_choice(ChoiceTypeDefinition {
                            id: NominalTypeId(0),
                            path: nominal_path,
                            variants: Box::new([]),
                            generic_parameters: generic_parameter_list_id,
                        })
                        .1
                }
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported nominal projection received a non-nominal declaration",
                    )
                    .into());
                }
            };

            self.imported_type_ids_by_origin
                .insert(origin.clone(), type_id);
            self.type_environment.register_canonical_identity(
                CanonicalTypeIdentity::SourceNominal(origin.clone()),
                type_id,
            )?;
        }

        for (origin, record) in &imported_nominals {
            let type_id = self.imported_type_ids_by_origin[origin];
            match &record.semantics {
                PublicDeclarationSemantics::Struct(semantics) => {
                    self.project_imported_struct_members(type_id, semantics, string_table)?;
                }
                PublicDeclarationSemantics::Choice(semantics) => {
                    self.project_imported_choice_members(type_id, semantics, string_table)?;
                }
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported nominal member projection received a non-nominal declaration",
                    )
                    .into());
                }
            }
        }

        for (local_path, origin) in self
            .binding_environment
            .imported_declarations_by_local_path
            .clone()
        {
            let OriginDeclarationId::Type(origin_type) = &origin else {
                continue;
            };
            let Some(record) = self
                .binding_environment
                .imported_declarations_by_origin
                .get(&origin)
            else {
                continue;
            };
            let Some(type_id) = self.imported_type_ids_by_origin.get(origin_type).copied() else {
                continue;
            };

            Rc::make_mut(&mut self.nominal_type_ids_by_path).insert(local_path, type_id);
            self.type_environment
                .register_nominal_path_alias(local_path, type_id)?;

            let (generic_parameters, kind) = match &record.semantics {
                PublicDeclarationSemantics::Struct(semantics) => (
                    &semantics.generic_parameters,
                    crate::compiler_frontend::headers::module_symbols::GenericDeclarationKind::Struct,
                ),
                PublicDeclarationSemantics::Choice(semantics) => (
                    &semantics.generic_parameters,
                    crate::compiler_frontend::headers::module_symbols::GenericDeclarationKind::Choice,
                ),
                _ => continue,
            };
            if !generic_parameters.is_empty() {
                Rc::make_mut(&mut self.generic_declarations_by_path)
                    .insert(local_path, kind.clone());

                let internal_path = self
                    .type_environment
                    .nominal_path(type_id)
                    .cloned()
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "Imported generic nominal has no canonical local path",
                        )
                    })?;
                Rc::make_mut(&mut self.generic_declarations_by_path).insert(internal_path, kind);

                if let PublicDeclarationSemantics::Struct(_) = &record.semantics {
                    let fields = self
                        .resolved_struct_fields_by_path
                        .get(&internal_path)
                        .cloned()
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "Imported generic struct has no projected field template",
                            )
                        })?;
                    Rc::make_mut(&mut self.resolved_struct_fields_by_path)
                        .insert(local_path, fields);
                }
            }
            Self::unique_declaration_table_mut(&mut self.declaration_table)?
                .append_for_construction(
                    Declaration {
                        id: local_path,
                        type_id,
                        type_syntax: None,
                        value_mode: ValueMode::ImmutableReference,
                        value: DeclarationValue::Shell(match &record.semantics {
                            PublicDeclarationSemantics::Struct(_) => DeclarationShell::Struct,
                            PublicDeclarationSemantics::Choice(_) => DeclarationShell::Choice,
                            _ => crate::compiler_bug!(
                                CompilerStage::AstConstruction,
                                "only nominal declarations reach shell projection"
                            ),
                        }),
                        binding_span: None,
                        config_contract: None,
                    },
                    self.path_fork,
                )
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported nominal declaration path was registered more than once",
                    )
                })?;
        }

        Ok(())
    }

    /// Computes the nominal declaration closure required by directly imported declarations and by
    /// every retained trait's requirement signatures.
    fn reachable_imported_type_origins(&self) -> FxHashSet<OriginTypeId> {
        let mut reachable = FxHashSet::default();
        for evidence in self
            .binding_environment
            .imported_evidence_by_identity
            .values()
        {
            // Reusable evidence carries a canonical target that may be a generic nominal
            // instance even when the generated body never names that type directly. Its target
            // declaration is therefore part of the imported nominal closure before evidence is
            // projected into consumer-local TypeIds.
            collect_canonical_type_origins(
                evidence.identity.target_type_identity(),
                &mut reachable,
            );
        }
        for origin in self
            .binding_environment
            .imported_declarations_by_local_path
            .values()
        {
            if let OriginDeclarationId::Type(type_origin) = origin {
                reachable.insert(type_origin.clone());
            }
            if let Some(record) = self
                .binding_environment
                .imported_declarations_by_origin
                .get(origin)
            {
                collect_semantic_type_origins(&record.semantics, &mut reachable);
            }
        }
        // Trait projection covers every retained trait, not only the traits the consumer imports
        // directly. The nominals their requirements name must be declared before traits resolve,
        // otherwise trait projection cannot intern those requirement types.
        for record in self
            .binding_environment
            .imported_declarations_by_origin
            .values()
        {
            if let PublicDeclarationSemantics::Trait(semantics) = &record.semantics {
                for identity in semantics.concrete_type_identities() {
                    collect_canonical_type_origins(identity, &mut reachable);
                }
            }
        }

        let mut pending = reachable.iter().cloned().collect::<Vec<_>>();
        let mut next = 0;
        while let Some(origin) = pending.get(next).cloned() {
            next += 1;
            let Some(record) = self
                .binding_environment
                .imported_declarations_by_origin
                .get(&OriginDeclarationId::Type(origin))
            else {
                continue;
            };
            let mut discovered_origins = FxHashSet::default();
            collect_semantic_type_origins(&record.semantics, &mut discovered_origins);
            for discovered in discovered_origins {
                if reachable.insert(discovered.clone()) {
                    pending.push(discovered);
                }
            }
        }
        reachable
    }

    pub(in crate::compiler_frontend::ast::module_ast::environment::builder) fn register_imported_generic_parameters(
        &mut self,
        parameters: &[crate::compiler_frontend::public_interface::PublicGenericParameterSurface],
        string_table: &mut StringTable,
    ) -> Result<
        Option<crate::compiler_frontend::datatypes::ids::GenericParameterListId>,
        InfrastructureFailure,
    > {
        if parameters.is_empty() {
            return Ok(None);
        }

        if let Some(existing) = self
            .imported_generic_parameter_registrations
            .iter()
            .find(|registration| registration.surfaces.as_slice() == parameters)
        {
            return Ok(Some(existing.list_id));
        }

        let registered = self.type_environment.register_generic_parameter_list(
            parameters.iter().enumerate().map(|(index, parameter)| {
                (
                    TypeParameterId(index as u32),
                    string_table.intern(parameter.identity.authored_name()),
                )
            }),
            &FxHashMap::default(),
        );
        for (index, parameter) in parameters.iter().enumerate() {
            let local_id = registered
                .canonical_by_local
                .get(&TypeParameterId(index as u32))
                .copied()
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported generic parameter registration omitted a local parameter",
                    )
                })?;
            let type_id = self
                .type_environment
                .type_id_for_generic_parameter(local_id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported generic parameter registration omitted its canonical type",
                    )
                })?;
            self.imported_generic_parameter_type_ids
                .insert(parameter.identity.clone(), type_id);
        }

        self.imported_generic_parameter_registrations
            .push(ImportedGenericParameterRegistration {
                surfaces: parameters.to_vec(),
                list_id: registered.list_id,
                canonical_by_local: registered.canonical_by_local.clone(),
            });

        Ok(Some(registered.list_id))
    }

    fn project_imported_struct_members(
        &mut self,
        type_id: TypeId,
        semantics: &PublicStructSemantics,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let nominal_path = self
            .type_environment
            .struct_definition_for(type_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Imported struct shell was unavailable during member projection",
                )
            })?
            .path;
        let mut fields = Vec::with_capacity(semantics.fields.len());
        let mut field_declarations = Vec::with_capacity(semantics.fields.len());

        for field in &semantics.fields {
            let field_type_id = self.intern_imported_canonical_type(&field.type_identity)?;
            let field_path = self
                .path_fork
                .try_intern_child(nominal_path, string_table.intern(&field.name))
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Imported field path table exhausted",
                    )
                })?;
            fields.push(FieldDefinition {
                name: field_path,
                type_id: field_type_id,
                span: None,
            });
            let default_value = match &field.folded_default {
                Some(value) => DeclarationValue::Default(self.project_imported_folded_value(
                    value,
                    field_type_id,
                    string_table,
                )?),
                None => DeclarationValue::Absent,
            };
            field_declarations.push(Declaration {
                id: field_path,
                type_id: field_type_id,
                type_syntax: None,
                value_mode: ValueMode::ImmutableReference,
                value: default_value,
                binding_span: None,
                config_contract: None,
            });
        }

        self.type_environment
            .update_struct_fields(type_id, fields.into_boxed_slice());
        Rc::make_mut(&mut self.resolved_struct_fields_by_path)
            .insert(nominal_path, field_declarations.clone());
        if semantics.generic_parameters.is_empty() {
            self.imported_struct_definitions
                .push(AstImportedStructDefinition { nominal_path });
        }
        Ok(())
    }

    fn project_imported_choice_members(
        &mut self,
        type_id: TypeId,
        semantics: &PublicChoiceSemantics,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let nominal_path = self
            .type_environment
            .choice_definition_for(type_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Imported choice shell was unavailable during member projection",
                )
            })?
            .path;
        let mut variants = Vec::with_capacity(semantics.variants.len());

        for (tag, variant) in semantics.variants.iter().enumerate() {
            let payload = if variant.payload_fields.is_empty() {
                ChoiceVariantPayloadDefinition::Unit
            } else {
                let mut fields = Vec::with_capacity(variant.payload_fields.len());
                for field in &variant.payload_fields {
                    let field_type_id =
                        self.intern_imported_canonical_type(&field.type_identity)?;
                    fields.push(FieldDefinition {
                        name: self
                            .path_fork
                            .try_intern_child(nominal_path, string_table.intern(&field.name))
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::AstConstruction,
                                    "Imported field path table exhausted",
                                )
                            })?,
                        type_id: field_type_id,
                        span: None,
                    });
                }
                ChoiceVariantPayloadDefinition::Record {
                    fields: fields.into_boxed_slice(),
                }
            };
            variants.push(ChoiceVariantDefinition {
                name: string_table.intern(&variant.name),
                tag,
                payload,
                span: None,
            });
        }

        self.type_environment
            .update_choice_variants(type_id, variants.into_boxed_slice());
        if semantics.generic_parameters.is_empty() {
            self.imported_choice_definitions
                .push(AstChoiceDefinition { nominal_path });
        }
        Ok(())
    }
}

/// Builds the consumer-local lookup path for one stable imported nominal identity.
///
/// The path is not semantic identity. It is a collision-free local index whose components retain
/// every stable origin discriminator; `TypeEnvironment` separately owns the exact canonical map.
pub(crate) fn imported_nominal_path(
    origin: &OriginTypeId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<PathId, DiagnosticDraft> {
    // Angle brackets cannot occur in a source identifier, so this namespace is structurally
    // disjoint from every authored nominal path rather than relying on a reserved spelling.
    let package_origin = match origin.module_origin().package().origin() {
        crate::builder_surface::PackageOrigin::Core => "core",
        crate::builder_surface::PackageOrigin::Builder => "builder",
        crate::builder_surface::PackageOrigin::ProjectLocal => "project",
        crate::builder_surface::PackageOrigin::Dependency => "dependency",
    };
    let root_role = match origin.module_origin().role() {
        crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal => "normal",
        crate::compiler_frontend::semantic_identity::ModuleRootRole::Support => "support",
        crate::compiler_frontend::semantic_identity::ModuleRootRole::Entry => "entry",
        crate::compiler_frontend::semantic_identity::ModuleRootRole::Shared => "shared",
        crate::compiler_frontend::semantic_identity::ModuleRootRole::SyntheticProjectContext => {
            "facade"
        }
    };
    let package_key = origin.module_origin().package().source_package_key();
    let mut path = PathId::ROOT;
    for component in std::iter::once("<imported>")
        .chain(std::iter::once(package_origin))
        .chain(std::iter::once(package_key.as_ref()))
        .chain(std::iter::once(root_role))
        .chain(origin.module_origin().logical_module_path().split('/'))
        .chain(std::iter::once(origin.defining_name()))
    {
        if !component.is_empty() {
            path = path_fork
                .try_intern_child(path, string_table.intern(component))
                .ok_or_else(token_lexical::logical_path_capacity)?;
        }
    }
    Ok(path)
}
