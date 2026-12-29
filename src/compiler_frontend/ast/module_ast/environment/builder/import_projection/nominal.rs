//! Reachability-driven nominal shell and member projection.

use super::*;
use crate::compiler_frontend::ast::ast_nodes::ChoiceVariantPayload;
use crate::compiler_frontend::ast::receiver_methods::AuthoredReceiverAccess;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::datatypes::definitions::CustomVariantDefinition;
use crate::compiler_frontend::declaration_syntax::custom_type::VARIANT_NAMESPACE;
use crate::compiler_frontend::public_interface::{
    PublicCallableReturnContract, PublicFieldTypeSlot,
};
use crate::compiler_frontend::semantic_identity::{
    CustomTypeMemberRouteSegment, StablePackageIdentity,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};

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
        PublicDeclarationSemantics::Custom(custom) => {
            for field in custom.fields.iter().chain(
                custom
                    .variants
                    .iter()
                    .flat_map(|variant| &variant.payload_fields),
            ) {
                collect_canonical_type_origins(&field.type_identity, origins);
                if let Some(default) = &field.folded_default {
                    collect_folded_type_origins(default, origins);
                }
            }
            for method in &custom.receiver_methods {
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
        PublicDeclarationSemantics::Trait(semantics) => {
            semantics.visit_concrete_type_identities(&mut |identity| {
                collect_canonical_type_origins(identity, origins);
            });
        }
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

/// Collect the nominal origins named by a public parameter type and its folded default.
///
/// Even an uncalled import needs local type identities for its signature, independently of
/// whether the source can name those types.
fn collect_parameter_type_origins(
    parameter: &crate::compiler_frontend::public_interface::PublicParameterTypeSlot,
    origins: &mut FxHashSet<OriginTypeId>,
) {
    parameter.visit_type_identities(&mut |visited| insert_nominal_origin(visited, origins));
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
///      Builtins, private nominals, opaque externals and generic parameters do not.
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
        | CanonicalTypeIdentity::Collection { .. }
        | CanonicalTypeIdentity::OrderedMap { .. }
        | CanonicalTypeIdentity::Function(_)
        | CanonicalTypeIdentity::Option(_) => {}
    }
}

impl<'context, 'services> AstModuleEnvironmentBuilder<'context, 'services> {
    pub(in crate::compiler_frontend::ast::module_ast::environment::builder) fn project_imported_nominal_declarations(
        &mut self,
        string_table: &mut StringTable,
        receiver_access: &mut AuthoredReceiverAccess,
    ) -> Result<(), ExpressionParseError> {
        let (reachable_origins, consumer_spans) = self.reachable_imported_type_origins();
        self.imported_nominal_consumer_spans = consumer_spans;
        let mut imported_nominals = self
            .binding_environment
            .imported_declarations_by_origin
            .values()
            .filter_map(|record| match &record.origin {
                OriginDeclarationId::Type(origin) if reachable_origins.contains(origin) => {
                    match &record.semantics {
                        PublicDeclarationSemantics::Custom(_) => {
                            Some((origin.clone(), record.clone()))
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        imported_nominals.sort_by(|left, right| left.0.cmp(&right.0));

        // Synthetic literal paths never become bindings. Only the canonical site, not its
        // compact local index, crosses a generated or imported environment boundary.
        let mut const_site_paths = FxHashMap::default();
        for (origin, record) in &imported_nominals {
            let nominal_path = if let Some(site) = origin.const_site() {
                let root_path = if let Some(path) = const_site_paths.get(site) {
                    *path
                } else {
                    let namespace = self
                        .path_fork
                        .try_intern_child(
                            PathId::ROOT,
                            string_table.intern("<imported-const-site>"),
                        )
                        .ok_or_else(token_lexical::logical_path_capacity)?;
                    let site_key = const_site_paths.len().to_string();
                    let path = self
                        .path_fork
                        .try_intern_child(namespace, string_table.intern(&site_key))
                        .ok_or_else(token_lexical::logical_path_capacity)?;
                    const_site_paths.insert(site.clone(), path);
                    path
                };
                append_member_route(
                    root_path,
                    origin.member_route(),
                    string_table,
                    self.path_fork,
                )?
            } else {
                imported_nominal_path(origin, string_table, self.path_fork)?
            };
            let (generic_parameters, variants) = match &record.semantics {
                PublicDeclarationSemantics::Custom(semantics) => {
                    let mut owner = None;
                    for (name, span) in &semantics.unselected_method_sites {
                        // All source tokens have already been interned. Do not introduce
                        // a provider-private spelling into an unrelated consumer.
                        if let Some(name) = string_table.existing(name) {
                            let owner = owner.get_or_insert_with(|| {
                                FrozenIdentityHandle::for_domain(
                                    origin.module_origin().package().clone(),
                                )
                            });
                            receiver_access
                                .imported_unselected_sites
                                .insert((nominal_path, name), (*span, owner.clone()));
                        }
                    }
                    (
                        &semantics.generic_parameters,
                        semantics
                            .variants
                            .iter()
                            .enumerate()
                            .map(|(tag, variant)| CustomVariantDefinition {
                                name: string_table.intern(&variant.name),
                                tag,
                                payload: Box::new([]),
                                span: None,
                            })
                            .collect(),
                    )
                }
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

            let (_, type_id) = self
                .type_environment
                .register_nominal_shell(CustomTypeDefinition {
                    id: NominalTypeId(0),
                    path: nominal_path,
                    generic_parameters: generic_parameter_list_id,
                    fields: Box::new([]),
                    variants,
                });

            self.imported_type_ids_by_origin
                .insert(origin.clone(), type_id);
            self.type_environment.register_canonical_identity(
                CanonicalTypeIdentity::SourceNominal(origin.clone()),
                type_id,
            )?;
        }

        for (origin, record) in &imported_nominals {
            let type_id = self.imported_type_ids_by_origin[origin];
            let PublicDeclarationSemantics::Custom(semantics) = &record.semantics else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Imported nominal member projection received a non-nominal declaration",
                )
                .into());
            };
            self.project_imported_custom_members(
                type_id,
                semantics,
                origin.module_origin().package(),
                string_table,
            )?;
        }

        // Folded defaults may contain any other imported nominal, so all members must be
        // complete before materialising even the first default.
        for (origin, record) in &imported_nominals {
            let PublicDeclarationSemantics::Custom(semantics) = &record.semantics else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Imported nominal default projection received a non-nominal declaration",
                )
                .into());
            };
            self.project_imported_custom_defaults(
                self.imported_type_ids_by_origin[origin],
                origin.module_origin().package(),
                semantics,
                string_table,
                self.imported_nominal_consumer_spans
                    .get(origin)
                    .copied()
                    .or(self.binding_environment.imported_projection_request_span),
            )?;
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

            let PublicDeclarationSemantics::Custom(semantics) = &record.semantics else {
                continue;
            };
            let generic_parameters = &semantics.generic_parameters;
            let kind = GenericDeclarationKind::Custom;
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

                let fields = self
                    .resolved_struct_fields_by_path
                    .get(&internal_path)
                    .cloned()
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "Imported generic Custom Type has no projected field template",
                        )
                    })?;
                Rc::make_mut(&mut self.resolved_struct_fields_by_path).insert(local_path, fields);
                if let Some(variants) = self
                    .choice_variant_shells_by_path
                    .get(&internal_path)
                    .cloned()
                {
                    Rc::make_mut(&mut self.choice_variant_shells_by_path)
                        .insert(local_path, variants);
                }
            }
            Self::unique_declaration_table_mut(&mut self.declaration_table)?
                .append_for_construction(
                    Declaration {
                        id: local_path,
                        type_id,
                        type_syntax: None,
                        value_mode: ValueMode::ImmutableReference,
                        value: DeclarationValue::Shell(DeclarationShell::Custom),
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

    /// Walk each reachable nominal once, retaining the earliest authored root as its witness.
    fn reachable_imported_type_origins(
        &self,
    ) -> (FxHashSet<OriginTypeId>, FxHashMap<OriginTypeId, SourceSpan>) {
        let bindings = &self.binding_environment;
        let mut roots = bindings
            .imported_declarations_by_local_path
            .iter()
            .map(|(path, origin)| {
                (
                    bindings
                        .imported_declaration_spans_by_local_path
                        .get(path)
                        .copied(),
                    origin,
                )
            })
            .collect::<Vec<_>>();
        roots.sort_by_key(|(span, _)| (span.is_none(), *span));
        let mut reachable = FxHashSet::default();
        let mut spans = FxHashMap::default();
        let mut visited_bindings = FxHashSet::default();
        let mut pending = Vec::new();
        let mut walk = |pending: &mut Vec<OriginTypeId>, span: Option<SourceSpan>| {
            while let Some(origin) = pending.pop() {
                if !reachable.insert(origin.clone()) {
                    continue;
                }
                if let Some(span) = span {
                    spans.insert(origin.clone(), span);
                }
                if let Some(record) = bindings
                    .imported_declarations_by_origin
                    .get(&OriginDeclarationId::Type(origin))
                {
                    let mut nested = FxHashSet::default();
                    collect_semantic_type_origins(&record.semantics, &mut nested);
                    pending.extend(nested);
                }
            }
        };

        for (span, origin) in roots {
            if !visited_bindings.insert(origin) {
                continue;
            }
            let mut discovered = FxHashSet::default();
            if let OriginDeclarationId::Type(origin) = origin {
                discovered.insert(origin.clone());
            } else if let Some(record) = bindings.imported_declarations_by_origin.get(origin) {
                collect_semantic_type_origins(&record.semantics, &mut discovered);
            }
            pending.extend(discovered);
            walk(&mut pending, span);
        }
        pending.extend(bindings.retained_nominal_projection_roots.iter().cloned());
        walk(&mut pending, None);

        // Prefer a visible declaration. For closure-only members follow the actual provider
        // root, not a different import of a declaration in the same defining module.
        let mut extra = Vec::new();
        let mut discovered = FxHashSet::default();
        for record in bindings.imported_declarations_by_origin.values() {
            if matches!(&record.semantics, PublicDeclarationSemantics::Trait(_))
                && !visited_bindings.contains(&record.origin)
            {
                collect_semantic_type_origins(&record.semantics, &mut discovered);
                let span = bindings.imported_trait_spans.get(&record.origin).copied();
                extra.extend(discovered.drain().map(|origin| (span, origin)));
            }
        }
        extra.sort_unstable_by_key(|(span, _)| (span.is_none(), *span));
        for (span, origin) in extra {
            pending.push(origin);
            walk(&mut pending, span);
        }
        (reachable, spans)
    }

    pub(in crate::compiler_frontend::ast::module_ast::environment::builder) fn register_imported_generic_parameters(
        &mut self,
        parameters: &[crate::compiler_frontend::public_interface::PublicGenericParameterSurface],
        string_table: &mut StringTable,
    ) -> Result<
        Option<crate::compiler_frontend::datatypes::ids::GenericParameterListId>,
        InfrastructureFailure,
    > {
        let Some(first) = parameters.first() else {
            return Ok(None);
        };
        let owner = first.identity.declaration_origin();
        if !parameters.iter().enumerate().all(|(position, parameter)| {
            parameter.identity.position() as usize == position
                && parameter.identity.declaration_origin() == owner
        }) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Imported generic parameter list does not describe one ordered owner.",
            ));
        }

        if let Some(existing) = self
            .imported_generic_parameter_registrations
            .iter()
            .find(|registration| registration.surfaces[0].identity.declaration_origin() == owner)
        {
            if existing.surfaces.as_slice() == parameters {
                return Ok(Some(existing.list_id));
            }
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Imported declarations disagree on the canonical generic parameter contract.",
            ));
        }

        let registered = self.type_environment.register_generic_parameter_list(
            parameters.iter().map(|parameter| {
                (
                    TypeParameterId(parameter.identity.position()),
                    string_table.intern(parameter.identity.authored_name()),
                )
            }),
            &FxHashMap::default(),
        );
        for parameter in parameters {
            let local_id = registered
                .canonical_by_local
                .get(&TypeParameterId(parameter.identity.position()))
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
                canonical_by_local: registered.canonical_by_local,
            });

        Ok(Some(registered.list_id))
    }

    /// Complete all nominal shapes before any default value is materialised.
    fn project_imported_custom_members(
        &mut self,
        type_id: TypeId,
        semantics: &PublicCustomSemantics,
        package: &StablePackageIdentity,
        string_table: &mut StringTable,
    ) -> Result<(), ExpressionParseError> {
        let nominal_path = self
            .type_environment
            .custom_type_for(type_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Imported Custom Type shell was unavailable during member projection",
                )
            })?
            .path;
        let fields = self.project_imported_field_definitions(
            nominal_path,
            &semantics.fields,
            type_id,
            package,
            string_table,
        )?;
        let mut variants = Vec::with_capacity(semantics.variants.len());
        for (tag, variant) in semantics.variants.iter().enumerate() {
            let name = string_table.intern(&variant.name);
            let variant_namespace = self
                .path_fork
                .try_intern_child(nominal_path, string_table.intern(VARIANT_NAMESPACE))
                .ok_or_else(token_lexical::logical_path_capacity)?;
            let variant_path = self
                .path_fork
                .try_intern_child(variant_namespace, name)
                .ok_or_else(token_lexical::logical_path_capacity)?;
            let payload = self.project_imported_field_definitions(
                variant_path,
                &variant.payload_fields,
                type_id,
                package,
                string_table,
            )?;
            variants.push(CustomVariantDefinition {
                name,
                tag,
                payload: payload.into_boxed_slice(),
                span: None,
            });
        }
        self.type_environment.update_nominal_members(
            type_id,
            fields.into_boxed_slice(),
            variants.into_boxed_slice(),
        );
        Ok(())
    }

    fn project_imported_field_definitions(
        &mut self,
        parent_path: PathId,
        fields: &[PublicFieldTypeSlot],
        owner_type: TypeId,
        package: &StablePackageIdentity,
        string_table: &mut StringTable,
    ) -> Result<Vec<FieldDefinition>, ExpressionParseError> {
        let mut source_owner = None;
        let mut definitions = Vec::with_capacity(fields.len());
        for field in fields {
            let name = self
                .path_fork
                .try_intern_child(parent_path, string_table.intern(&field.name))
                .ok_or_else(token_lexical::logical_path_capacity)?;
            let type_id = self.intern_imported_canonical_type(&field.type_identity)?;
            if field.private {
                self.type_environment
                    .register_projected_private_field(name, owner_type);
            }
            if let Some(span) = field.binding_span {
                let owner = source_owner
                    .get_or_insert_with(|| FrozenIdentityHandle::for_domain(package.clone()));
                self.type_environment
                    .register_imported_field_site(name, span, owner.clone());
            }
            definitions.push(FieldDefinition {
                name,
                type_id,
                span: None,
            });
        }
        Ok(definitions)
    }

    /// Rebuild AST default handles only after the complete imported type closure exists.
    fn project_imported_custom_defaults(
        &mut self,
        type_id: TypeId,
        owner: &StablePackageIdentity,
        semantics: &PublicCustomSemantics,
        string_table: &mut StringTable,
        span: Option<SourceSpan>,
    ) -> Result<(), ExpressionParseError> {
        let definition = self
            .type_environment
            .custom_type_for(type_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Imported Custom Type disappeared before default projection",
                )
            })?;
        let nominal_path = definition.path;
        if definition.variants.len() != semantics.variants.len() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Imported variant count changed before default projection",
            )
            .into());
        }
        let fields = self.project_imported_field_declarations(
            type_id,
            owner,
            None,
            &semantics.fields,
            string_table,
            span,
        )?;
        Rc::make_mut(&mut self.resolved_struct_fields_by_path).insert(nominal_path, fields);

        let mut variants = Vec::with_capacity(semantics.variants.len());
        for (index, variant) in semantics.variants.iter().enumerate() {
            let name = self
                .type_environment
                .custom_type_for(type_id)
                .expect("the imported shape remains installed")
                .variants[index]
                .name;
            let fields = self.project_imported_field_declarations(
                type_id,
                owner,
                Some(index),
                &variant.payload_fields,
                string_table,
                span,
            )?;
            let payload = if fields.is_empty() {
                ChoiceVariantPayload::Unit
            } else {
                ChoiceVariantPayload::Record { fields }
            };
            variants.push(ChoiceVariant {
                id: name,
                payload,
                span: None,
            });
        }
        if !variants.is_empty() {
            Rc::make_mut(&mut self.choice_variant_shells_by_path).insert(nominal_path, variants);
        }

        if semantics.generic_parameters.is_empty() {
            if semantics.variants.is_empty() {
                self.imported_struct_definitions
                    .push(AstImportedStructDefinition { nominal_path });
            } else {
                self.imported_choice_definitions
                    .push(AstChoiceDefinition { nominal_path });
            }
        } else {
            let kind = GenericDeclarationKind::Custom;
            Rc::make_mut(&mut self.generic_declarations_by_path).insert(nominal_path, kind);
        }
        Ok(())
    }

    fn project_imported_field_declarations(
        &mut self,
        type_id: TypeId,
        owner: &StablePackageIdentity,
        variant: Option<usize>,
        fields: &[PublicFieldTypeSlot],
        string_table: &mut StringTable,
        span: Option<SourceSpan>,
    ) -> Result<Vec<Declaration>, ExpressionParseError> {
        let definition = self
            .type_environment
            .custom_type_for(type_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Imported Custom Type disappeared during default projection",
                )
            })?;
        let definitions = match variant {
            Some(index) => &definition.variants[index].payload,
            None => &definition.fields,
        };
        if definitions.len() != fields.len() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Imported field count changed before default projection",
            )
            .into());
        }
        let mut declarations = Vec::with_capacity(fields.len());
        for (index, field) in fields.iter().enumerate() {
            let definition = self
                .type_environment
                .custom_type_for(type_id)
                .expect("the imported shape remains installed");
            let definition = match variant {
                Some(variant) => &definition.variants[variant].payload[index],
                None => &definition.fields[index],
            };
            let field_type_id = definition.type_id;
            let id = definition.name;
            let value = match &field.folded_default {
                Some(default) => DeclarationValue::Default(self.project_imported_folded_value(
                    default,
                    Some((&field.default_sites, owner)),
                    field_type_id,
                    string_table,
                    span,
                )?),
                None => DeclarationValue::Absent,
            };
            declarations.push(Declaration {
                id,
                type_id: field_type_id,
                type_syntax: None,
                value_mode: ValueMode::ImmutableReference,
                value,
                binding_span: None,
                config_contract: None,
            });
        }
        Ok(declarations)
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
        .chain(
            origin
                .private_source()
                .into_iter()
                .flat_map(|source| ["<private-source>", source.relative_source_path()]),
        )
        .chain(["<type>", origin.defining_name()])
    {
        if !component.is_empty() {
            path = path_fork
                .try_intern_child(path, string_table.intern(component))
                .ok_or_else(token_lexical::logical_path_capacity)?;
        }
    }
    append_member_route(path, origin.member_route(), string_table, path_fork)
}

pub(in crate::compiler_frontend::ast) fn append_member_route(
    mut path: PathId,
    route: &[CustomTypeMemberRouteSegment],
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<PathId, DiagnosticDraft> {
    for segment in route {
        match segment {
            CustomTypeMemberRouteSegment::CommonField(field) => {
                path = path_fork
                    .try_intern_child(path, string_table.intern(field))
                    .ok_or_else(token_lexical::logical_path_capacity)?;
            }
            CustomTypeMemberRouteSegment::VariantField { variant, field } => {
                for component in [VARIANT_NAMESPACE, variant.as_str(), field.as_str()] {
                    path = path_fork
                        .try_intern_child(path, string_table.intern(component))
                        .ok_or_else(token_lexical::logical_path_capacity)?;
                }
            }
        }
    }
    Ok(path)
}
