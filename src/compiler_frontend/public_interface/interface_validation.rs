//! Publication-time validation for completed public semantic interfaces.
//!
//! WHAT: closes a post-borrow [`LocalPublicInterface`] into one immutable
//! [`PublicSemanticInterface`] and validates the declaration, binding, receiver and
//! concrete-call-summary joins before the build system publishes the interface to another wave.
//! WHY: a successful provider slot is compiler-owned trusted input. Missing or contradictory
//! facts must fail at publication as [`InfrastructureFailure`] rather than becoming consumer source
//! diagnostics or silently disappearing during dependency projection.

use super::model::{
    PublicCallableReturnContract, PublicDeclarationSemantics, PublicFunctionCategory,
    PublicGenericParameterSurface, PublicParameterTypeSlot, PublicReceiverMethodCategory,
    PublicReceiverMethodSemantics, PublicSemanticInterface,
};
use crate::compiler_frontend::builtins::record_types::builtin_record_fields;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTraitIdentity, CanonicalTypeIdentity, GenericDeclarationOrigin,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::hir::expressions::OPTION_SOME_VARIANT_INDEX;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::public_call_summary::typed::lane::{
    OrderedDescriptor, OrderedProvider,
};
use crate::compiler_frontend::public_call_summary::typed::validation::{Layout, OrderedLookup};
use crate::compiler_frontend::public_call_summary::{
    CallAllocationAdmission, CallEndpoint, CallField, CallPathType, PublicCallParameterAccess,
    PublicCallSummary, allocation_error, validate_public_call_parameter_contract,
};
use crate::compiler_frontend::semantic_identity::{
    FunctionOriginKind, OriginDeclarationId, OriginFunctionId, OriginTypeCategory, OriginTypeId,
    StableModuleOriginIdentity,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::sync::Arc;

impl PublicSemanticInterface {
    /// Validate locally produced declaration and summary facts before provider closure.
    /// Cross-provider bindings are intentionally validated only after closure supplies them.
    pub(super) fn validate_closure_input(&self) -> Result<(), InfrastructureFailure> {
        self.validate_no_private_type_identities()?;

        let mut declarations_by_origin = FxHashMap::default();
        for declaration in &self.declarations {
            if declarations_by_origin
                .insert(&declaration.origin, &declaration.semantics)
                .is_some()
            {
                return Err(publication_error(format!(
                    "duplicate declaration origin {:?}",
                    declaration.origin
                )));
            }
            validate_declaration_category(&declaration.origin, &declaration.semantics)?;
        }
        self.validate_concrete_call_summaries(&declarations_by_origin, Some(&self.module_origin))
    }

    /// Validate the total closed semantic surface owned by one successful provider interface.
    pub(crate) fn validate_for_publication(&self) -> Result<(), InfrastructureFailure> {
        self.validate_no_private_type_identities()?;

        let declarations_by_origin = self.validate_declarations_and_bindings()?;
        self.validate_generic_trait_closure()?;
        self.validate_concrete_call_summaries(&declarations_by_origin, None)
    }

    /// Validate every stable binding target against the registry for this compilation boundary.
    ///
    /// Provider interfaces may cross boundaries whose registries assign different local IDs, so
    /// validation resolves the canonical package, path, origin and category instead of comparing
    /// donor-local handles. A missing target makes the successful interface untrustworthy.
    pub(crate) fn validate_binding_targets(
        &self,
        external_registry: &ExternalPackageRegistry,
    ) -> Result<(), InfrastructureFailure> {
        for binding in &self.binding_exports {
            if external_registry
                .resolve_canonical_symbol(&binding.target)
                .is_none()
            {
                return Err(publication_error(format!(
                    "binding export '{}' references unresolved canonical target {:?}",
                    binding.public_name, binding.target
                )));
            }
        }

        for declaration in &self.declarations {
            let mut invalid_identity = None;
            visit_declaration_type_identities(declaration, &mut |identity| {
                if invalid_identity.is_none()
                    && let CanonicalTypeIdentity::ExternalOpaque(external) = identity
                    && external_registry
                        .resolve_canonical_package_type_by_path(
                            external.package(),
                            external.symbol_path(),
                        )
                        .is_none()
                {
                    invalid_identity = Some(external.clone());
                }
            });
            if let Some(identity) = invalid_identity {
                return Err(publication_error(format!(
                    "public semantic surface references unresolved canonical external type {:?}",
                    identity
                )));
            }
        }

        Ok(())
    }

    /// Reject artefact-private nominal identities in the declaration surface.
    fn validate_no_private_type_identities(&self) -> Result<(), InfrastructureFailure> {
        let mut invalid_identity = None;
        let mut inspect = |identity: &CanonicalTypeIdentity| {
            if invalid_identity.is_none()
                && matches!(
                    identity,
                    CanonicalTypeIdentity::ModulePrivateNominal(_)
                        | CanonicalTypeIdentity::ModulePrivateGenericInstance { .. }
                )
            {
                invalid_identity = Some(identity.clone());
            }
        };

        for declaration in &self.declarations {
            visit_declaration_type_identities(declaration, &mut inspect);
        }

        if let Some(identity) = invalid_identity {
            return Err(publication_error(format!(
                "public semantic surface references artefact-private type identity {:?}",
                identity
            )));
        }

        Ok(())
    }

    fn validate_generic_trait_closure(&self) -> Result<(), InfrastructureFailure> {
        let traits = self
            .declarations
            .iter()
            .filter_map(|record| match &record.origin {
                OriginDeclarationId::Trait(origin) => Some(origin),
                _ => None,
            })
            .collect::<FxHashSet<_>>();

        for declaration in &self.declarations {
            let parameters = match &declaration.semantics {
                PublicDeclarationSemantics::Function(function) => match &function.category {
                    PublicFunctionCategory::GenericTemplate(template) => {
                        &template.generic_parameters
                    }
                    PublicFunctionCategory::ConcreteLocal => continue,
                },
                PublicDeclarationSemantics::Custom(custom) => &custom.generic_parameters,
                _ => continue,
            };
            // Aligned receiver descriptors must match their nominal, so the nominal list covers
            // their limits too.
            for parameter in parameters {
                for identity in parameter.limit.traits() {
                    if let CanonicalTraitIdentity::Source(origin) = identity
                        && !traits.contains(origin)
                    {
                        return Err(publication_error(format!(
                            "generic limit references trait {origin:?} missing from the interface closure"
                        )));
                    }
                }
            }
        }

        Ok(())
    }

    fn validate_declarations_and_bindings(
        &self,
    ) -> Result<FxHashMap<&OriginDeclarationId, &PublicDeclarationSemantics>, InfrastructureFailure>
    {
        let mut declarations_by_origin = FxHashMap::default();
        for declaration in &self.declarations {
            if declarations_by_origin
                .insert(&declaration.origin, &declaration.semantics)
                .is_some()
            {
                return Err(publication_error(format!(
                    "duplicate declaration origin {:?}",
                    declaration.origin
                )));
            }
            validate_declaration_category(&declaration.origin, &declaration.semantics)?;
        }

        let mut public_names = FxHashSet::default();
        for binding in &self.export_bindings {
            if binding.exporting_module() != &self.module_origin {
                return Err(publication_error(format!(
                    "export binding '{}' belongs to module {:?}, not publishing module {:?}",
                    binding.public_name(),
                    binding.exporting_module(),
                    self.module_origin
                )));
            }
            if !public_names.insert((binding.route(), binding.public_name())) {
                return Err(publication_error(format!(
                    "duplicate public export '{}' in route '{}'",
                    binding.public_name(),
                    binding.route().as_str()
                )));
            }
            if matches!(binding.origin(), OriginDeclarationId::Type(origin) if origin.is_hidden()) {
                return Err(publication_error(format!(
                    "export binding '{}' targets a hidden type",
                    binding.public_name()
                )));
            }
            if !declarations_by_origin.contains_key(binding.origin()) {
                return Err(publication_error(format!(
                    "export binding '{}' references missing declaration origin {:?}",
                    binding.public_name(),
                    binding.origin()
                )));
            }
        }

        for binding in &self.binding_exports {
            if binding.exporting_module != self.module_origin {
                return Err(publication_error(format!(
                    "binding export '{}' belongs to module {:?}, not publishing module {:?}",
                    binding.public_name, binding.exporting_module, self.module_origin
                )));
            }
            if !public_names.insert((&binding.route, binding.public_name.as_str())) {
                return Err(publication_error(format!(
                    "duplicate public export '{}' in route '{}'",
                    binding.public_name,
                    binding.route.as_str()
                )));
            }
            if binding.target.package.name().is_empty()
                || binding.target.symbol_path.components().is_empty()
            {
                return Err(publication_error(format!(
                    "binding export '{}' has an incomplete canonical identity",
                    binding.public_name
                )));
            }
        }

        Ok(declarations_by_origin)
    }

    fn validate_concrete_call_summaries(
        &self,
        declarations_by_origin: &FxHashMap<&OriginDeclarationId, &PublicDeclarationSemantics>,
        defer_provider_layouts: Option<&StableModuleOriginIdentity>,
    ) -> Result<(), InfrastructureFailure> {
        let mut expected = FxHashMap::default();
        for (origin, semantics) in declarations_by_origin {
            collect_expected_callable_summaries(origin, semantics, &mut expected)?;
        }
        let layouts = call_path_layouts(&self.declarations);
        if !self
            .ordered_call_descriptors
            .windows(2)
            .all(|pair| pair[0].0 < pair[1].0)
        {
            return Err(publication_error(
                "unordered or duplicate ordered call descriptors".to_owned(),
            ));
        }

        let mut seen = FxHashSet::default();
        for record in &self.concrete_call_summaries {
            if !seen.insert(&record.origin) {
                return Err(publication_error(format!(
                    "duplicate concrete call summary for {:?}",
                    record.origin
                )));
            }
            let Some(signature) = expected.remove(&record.origin) else {
                return Err(publication_error(format!(
                    "unexpected concrete call summary for {:?}",
                    record.origin
                )));
            };
            let ordered = self.ordered_call_descriptor(&record.origin);
            if ordered.is_some_and(|descriptor| {
                !matches!(&descriptor.provider, OrderedProvider::Public(origin) if origin == &record.origin)
            }) {
                return Err(publication_error(format!("ordered call descriptor belongs to another provider: {:?}", record.origin)));
            }
            signature
                .validate_summary(&layouts, &record.summary, ordered, defer_provider_layouts)
                .map_err(|error| {
                    publication_error(format!(
                        "invalid concrete call summary for {:?}: {}",
                        record.origin, error.message
                    ))
                })?;
        }
        if let Some((origin, _)) = self
            .ordered_call_descriptors
            .iter()
            .find(|(key, _)| !seen.contains(key))
        {
            return Err(publication_error(format!(
                "ordered descriptor has no concrete summary for {origin:?}"
            )));
        }

        if let Some((origin, _)) = expected
            .into_iter()
            .min_by(|left, right| left.0.cmp(right.0))
        {
            return Err(publication_error(format!(
                "missing concrete call summary for {:?}",
                origin
            )));
        }

        Ok(())
    }
}

fn validate_declaration_category(
    origin: &OriginDeclarationId,
    semantics: &PublicDeclarationSemantics,
) -> Result<(), InfrastructureFailure> {
    let matches = matches!(
        (origin, semantics),
        (
            OriginDeclarationId::Function(_),
            PublicDeclarationSemantics::Function(_)
        ) | (
            OriginDeclarationId::Type(_),
            PublicDeclarationSemantics::Custom(_) | PublicDeclarationSemantics::TransparentAlias(_)
        ) | (
            OriginDeclarationId::Constant(_),
            PublicDeclarationSemantics::Constant(_)
        ) | (
            OriginDeclarationId::Trait(_),
            PublicDeclarationSemantics::Trait(_)
        )
    );
    if !matches {
        return Err(publication_error(format!(
            "declaration origin {:?} disagrees with semantic category {:?}",
            origin, semantics
        )));
    }

    if let (OriginDeclarationId::Type(origin), semantics) = (origin, semantics) {
        let category_matches = matches!(
            (origin.category(), semantics),
            (
                OriginTypeCategory::Custom,
                PublicDeclarationSemantics::Custom(_)
            ) | (
                OriginTypeCategory::TransparentAlias,
                PublicDeclarationSemantics::TransparentAlias(_)
            )
        );
        if !category_matches {
            return Err(publication_error(format!(
                "type origin {:?} disagrees with semantic category {:?}",
                origin, semantics
            )));
        }
    }

    Ok(())
}

fn collect_expected_callable_summaries<'a>(
    origin: &'a OriginDeclarationId,
    semantics: &'a PublicDeclarationSemantics,
    expected: &mut FxHashMap<&'a OriginFunctionId, CallSignature<'a>>,
) -> Result<(), InfrastructureFailure> {
    match semantics {
        PublicDeclarationSemantics::Function(function) => {
            let OriginDeclarationId::Function(origin) = origin else {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "declaration category was validated before callable collection"
                );
            };
            if !matches!(origin.kind(), FunctionOriginKind::Free) {
                return Err(publication_error(format!(
                    "free-function record uses receiver origin {:?}",
                    origin
                )));
            }
            if let PublicFunctionCategory::GenericTemplate(template) = &function.category {
                validate_generic_function(origin, function, &template.generic_parameters)?;
            }
            // Const callables carry their evaluation facts in the const executable contract.
            if !function.evaluation.has_runtime_body() {
                return Ok(());
            }
            if matches!(function.category, PublicFunctionCategory::ConcreteLocal) {
                insert_expected_summary(
                    origin,
                    CallSignature {
                        parameters: &function.parameters,
                        returns: &function.return_contract,
                    },
                    expected,
                )?;
            }
        }
        PublicDeclarationSemantics::Custom(structure) => {
            let OriginDeclarationId::Type(receiver_origin) = origin else {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "declaration category was validated before callable collection"
                );
            };
            let nominal_parameters = &structure.generic_parameters;
            if !nominal_parameters.is_empty() {
                // A declaration-owned anonymous child can carry the enclosing list, never an
                // independent parameter owner.
                let owner = GenericDeclarationOrigin::nominal_type(receiver_origin.named_owner())?;
                validate_generic_parameter_list(&owner, nominal_parameters, false)?;
            }
            validate_receiver_methods_and_collect_summaries(
                receiver_origin,
                &structure.receiver_methods,
                nominal_parameters,
                expected,
            )?;
        }
        PublicDeclarationSemantics::TransparentAlias(_)
        | PublicDeclarationSemantics::Constant(_)
        | PublicDeclarationSemantics::Trait(_) => {}
    }
    Ok(())
}

fn validate_generic_parameter_list(
    owner: &GenericDeclarationOrigin,
    parameters: &[PublicGenericParameterSurface],
    allow_direct: bool,
) -> Result<(), InfrastructureFailure> {
    for (position, parameter) in parameters.iter().enumerate() {
        if parameter.identity.declaration_origin() != owner
            || parameter.identity.position() as usize != position
        {
            return Err(publication_error(format!(
                "generic parameter {:?} does not describe slot {position} of {owner:?}",
                parameter.identity,
            )));
        }
        if !allow_direct && parameter.limit.is_direct() {
            return Err(publication_error(format!(
                "generic parameter {:?} has a direct trait limit outside an ordinary free function",
                parameter.identity,
            )));
        }
        if matches!(
            parameter.limit.traits(),
            [CanonicalTraitIdentity::ModulePrivate(_)]
        ) {
            return Err(publication_error(format!(
                "generic parameter {:?} exposes an artefact-private trait limit",
                parameter.identity,
            )));
        }
    }

    Ok(())
}

fn validate_generic_function(
    origin: &OriginFunctionId,
    function: &super::model::PublicFunctionSemantics,
    parameters: &[PublicGenericParameterSurface],
) -> Result<(), InfrastructureFailure> {
    if parameters.is_empty() || !function.evaluation.has_runtime_body() {
        return Err(publication_error(format!(
            "function {origin:?} has no valid generic template contract"
        )));
    }
    let owner = GenericDeclarationOrigin::free_function(origin.clone())?;
    validate_generic_parameter_list(&owner, parameters, true)?;

    // A direct slot may occur only once and only as the whole type of a required input.
    let mut next_position = 0;
    let mut invalid_slot = None;
    let mut inspect = |identity: &CanonicalTypeIdentity, direct_input: bool| {
        if invalid_slot.is_some() {
            return;
        }
        let CanonicalTypeIdentity::GenericParameter(identity) = identity else {
            return;
        };
        let position = identity.position() as usize;
        let Some(parameter) = parameters
            .get(position)
            .filter(|slot| &slot.identity == identity)
        else {
            invalid_slot = Some(position);
            return;
        };
        if position > next_position
            || parameter.limit.is_direct() && (!direct_input || position < next_position)
        {
            invalid_slot = Some(position);
        } else if position == next_position {
            next_position += 1;
        }
    };

    for input in &function.parameters {
        if matches!(
            input.type_identity,
            CanonicalTypeIdentity::GenericParameter(_)
        ) {
            inspect(&input.type_identity, input.folded_default.is_none());
        } else {
            input
                .type_identity
                .visit(&mut |identity| inspect(identity, false));
        }
    }
    if let PublicCallableReturnContract::Returns { success, error } = &function.return_contract {
        for identity in success.iter().map(|slot| &slot.type_identity).chain(error) {
            identity.visit(&mut |identity| inspect(identity, false));
        }
    }
    if let Some(position) = invalid_slot {
        return Err(publication_error(format!(
            "function {origin:?} uses invalid generic slot {position} in its signature"
        )));
    }
    if next_position != parameters.len() {
        return Err(publication_error(format!(
            "function {origin:?} has generic slots absent from its signature"
        )));
    }

    Ok(())
}

fn validate_receiver_methods_and_collect_summaries<'a>(
    receiver_origin: &OriginTypeId,
    methods: &'a [PublicReceiverMethodSemantics],
    nominal_parameters: &[PublicGenericParameterSurface],
    expected: &mut FxHashMap<&'a OriginFunctionId, CallSignature<'a>>,
) -> Result<(), InfrastructureFailure> {
    let mut origins = FxHashSet::default();
    for method in methods {
        if methods.len() > 1 && !origins.insert(&method.method_origin) {
            return Err(publication_error(format!(
                "duplicate receiver method origin {:?}",
                method.method_origin
            )));
        }
        if method.method_origin.receiver() != Some(receiver_origin)
            || method.method_origin.module_origin() != receiver_origin.module_origin()
        {
            return Err(publication_error(format!(
                "receiver method {:?} is attached to incompatible receiver {:?}",
                method.method_origin, receiver_origin
            )));
        }
        if !method.evaluation.has_runtime_body() {
            validate_const_receiver_contract(
                receiver_origin,
                method,
                !nominal_parameters.is_empty(),
            )?;
        } else if let PublicReceiverMethodCategory::GenericTemplate(template) = &method.category {
            let aligned_receiver = matches!(
                method.parameters.first().map(|parameter| &parameter.type_identity),
                Some(CanonicalTypeIdentity::GenericInstance { base, arguments })
                    if base == receiver_origin && arguments.len() == nominal_parameters.len()
                        && arguments.iter().zip(nominal_parameters).all(|(argument, parameter)| {
                            matches!(argument, CanonicalTypeIdentity::GenericParameter(identity)
                                if identity == &parameter.identity)
                        })
            );
            if !aligned_receiver
                || nominal_parameters.is_empty()
                || template.generic_parameters.as_slice() != nominal_parameters
                || template
                    .generic_parameters
                    .iter()
                    .any(|slot| slot.limit.is_direct())
            {
                return Err(publication_error(format!(
                    "generic receiver method {:?} disagrees with its nominal parameter contract",
                    method.method_origin,
                )));
            }
            let mut unresolved_parameter = false;
            visit_callable_type_identities(
                &method.parameters,
                &method.return_contract,
                &mut |identity| {
                    if let CanonicalTypeIdentity::GenericParameter(identity) = identity {
                        unresolved_parameter |= !nominal_parameters
                            .get(identity.position() as usize)
                            .is_some_and(|parameter| &parameter.identity == identity);
                    }
                },
            );
            if unresolved_parameter {
                return Err(publication_error(format!(
                    "generic receiver method {:?} references a parameter outside its nominal",
                    method.method_origin,
                )));
            }
        } else if method.has_concrete_runtime_body() {
            if !nominal_parameters.is_empty() {
                return Err(publication_error(format!(
                    "concrete receiver method {:?} cannot specialise a generic nominal",
                    method.method_origin,
                )));
            }
            insert_expected_summary(
                &method.method_origin,
                CallSignature {
                    parameters: &method.parameters,
                    returns: &method.return_contract,
                },
                expected,
            )?;
        }
    }
    Ok(())
}

fn validate_const_receiver_contract(
    receiver_origin: &OriginTypeId,
    method: &PublicReceiverMethodSemantics,
    generic_receiver: bool,
) -> Result<(), InfrastructureFailure> {
    if generic_receiver
        || matches!(
            method.category,
            PublicReceiverMethodCategory::GenericTemplate(_)
        )
    {
        return Err(publication_error(format!(
            "generic const receiver method {:?}",
            method.method_origin
        )));
    }
    if !matches!(method.parameters.first().map(|parameter| &parameter.type_identity),
        Some(CanonicalTypeIdentity::SourceNominal(origin)) if origin == receiver_origin)
    {
        return Err(publication_error(format!(
            "const method {:?} requires its nominal receiver parameter at slot zero",
            method.method_origin
        )));
    }
    if !method
        .parameters
        .iter()
        .all(|parameter| parameter.access == PublicCallParameterAccess::Shared)
    {
        return Err(publication_error(format!(
            "const method {:?} requires shared value parameters",
            method.method_origin
        )));
    }
    if !matches!(&method.return_contract, PublicCallableReturnContract::Returns { success, error: None } if !success.is_empty())
    {
        return Err(publication_error(format!(
            "const method {:?} requires one or more success results and no error channel",
            method.method_origin
        )));
    }
    Ok(())
}

fn insert_expected_summary<'a>(
    origin: &'a OriginFunctionId,
    signature: CallSignature<'a>,
    expected: &mut FxHashMap<&'a OriginFunctionId, CallSignature<'a>>,
) -> Result<(), InfrastructureFailure> {
    if expected.insert(origin, signature).is_some() {
        return Err(publication_error(format!(
            "duplicate concrete callable origin {:?}",
            origin
        )));
    }
    Ok(())
}

type CallPathLayouts<'a> = FxHashMap<&'a OriginTypeId, &'a PublicDeclarationSemantics>;

fn call_path_layouts(
    declarations: &[super::model::PublicDeclarationRecord],
) -> CallPathLayouts<'_> {
    declarations
        .iter()
        .filter_map(|declaration| match &declaration.origin {
            OriginDeclarationId::Type(origin) => Some((origin, &declaration.semantics)),
            _ => None,
        })
        .collect()
}

struct CallSignature<'a> {
    parameters: &'a [PublicParameterTypeSlot],
    returns: &'a PublicCallableReturnContract,
}

struct TypedSignatureLayout<'a, 'decl, F> {
    signature: &'a CallSignature<'decl>,
    layouts: &'a CallPathLayouts<'decl>,
    builtin_error: bool,
    private_layout: F,
    unavailable: &'a std::cell::Cell<bool>,
    defer_provider_layouts: Option<&'a StableModuleOriginIdentity>,
}

type StableChildren<'a> = &'a [(CallField, CanonicalTypeIdentity)];

fn unavailable_ordered_layout<T>(
    origin: &OriginTypeId,
    direct_module: Option<&StableModuleOriginIdentity>,
) -> OrderedLookup<T> {
    if direct_module.is_some_and(|module| module != origin.module_origin()) {
        OrderedLookup::MissingProvider
    } else {
        OrderedLookup::Invalid
    }
}

impl<'a, 'decl, F> Layout for TypedSignatureLayout<'a, 'decl, F>
where
    F: Fn(&CanonicalTypeIdentity) -> Option<StableChildren<'decl>>,
{
    type Type = CanonicalTypeIdentity;

    fn parameter(&self, index: usize) -> Option<CallEndpoint<Self::Type>> {
        self.stable(&self.signature.parameters.get(index)?.type_identity)
    }

    fn result(&self, error_lane: bool, slot: usize) -> Option<CallEndpoint<Self::Type>> {
        let PublicCallableReturnContract::Returns { success, error } = self.signature.returns
        else {
            return None;
        };
        if error_lane {
            (slot == 0).then_some(())?;
            if let Some(error) = error {
                self.stable(error)
            } else {
                self.builtin_error.then(|| {
                    known_endpoint(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error))
                })
            }
        } else {
            self.stable(&success.get(slot)?.type_identity)
        }
    }

    fn child(&self, ty: &Self::Type, selector: CallField) -> Option<CallEndpoint<Self::Type>> {
        if matches!(
            ty,
            CanonicalTypeIdentity::ModulePrivateNominal(_)
                | CanonicalTypeIdentity::ModulePrivateGenericInstance { .. }
        ) {
            let rows = (self.private_layout)(ty)?;
            return self.stable(&rows.iter().find(|(field, _)| *field == selector)?.1);
        }
        match canonical_path_type(ty, &mut std::iter::once(&selector), self.layouts, None)? {
            CallPathType::Known(child) => self.stable(&child),
            CallPathType::Unavailable => {
                self.unavailable.set(true);
                None
            }
        }
    }

    fn stable(&self, ty: &Self::Type) -> Option<CallEndpoint<Self::Type>> {
        if matches!(
            ty,
            CanonicalTypeIdentity::ModulePrivateNominal(_)
                | CanonicalTypeIdentity::ModulePrivateGenericInstance { .. }
        ) {
            (self.private_layout)(ty)?;
        }
        Some(known_endpoint(ty.clone()))
    }

    fn matches_identity(&self, ty: &Self::Type, identity: &CanonicalTypeIdentity) -> bool {
        ty == identity
    }

    fn ordered_child(
        &self,
        ty: &Self::Type,
        selector: CallField,
    ) -> OrderedLookup<CallEndpoint<Self::Type>> {
        match canonical_path_type(ty, &mut std::iter::once(&selector), self.layouts, None) {
            Some(CallPathType::Known(child)) => {
                OrderedLookup::Found(known_endpoint(child.into_owned()))
            }
            Some(CallPathType::Unavailable) => match ty {
                CanonicalTypeIdentity::SourceNominal(origin)
                | CanonicalTypeIdentity::GenericInstance { base: origin, .. } => {
                    unavailable_ordered_layout(origin, self.defer_provider_layouts)
                }
                _ => OrderedLookup::Invalid,
            },
            _ => OrderedLookup::Invalid,
        }
    }

    fn ordered_struct_field_count(&self, ty: &Self::Type) -> OrderedLookup<usize> {
        let (origin, arity) = match ty {
            CanonicalTypeIdentity::SourceNominal(origin) => (origin, 0),
            CanonicalTypeIdentity::GenericInstance { base, arguments } => {
                let mut concrete = true;
                for argument in arguments.iter() {
                    argument.visit(&mut |ty| {
                        concrete &= !matches!(ty, CanonicalTypeIdentity::GenericParameter(_));
                    });
                }
                if !concrete {
                    return OrderedLookup::Invalid;
                }
                (base, arguments.len())
            }
            CanonicalTypeIdentity::Builtin(builtin) => {
                return builtin_record_fields(*builtin).map_or(OrderedLookup::Invalid, |fields| {
                    OrderedLookup::Found(fields.len())
                });
            }
            _ => return OrderedLookup::Invalid,
        };
        if origin.category() != OriginTypeCategory::Custom {
            return OrderedLookup::Invalid;
        }
        match self.layouts.get(origin) {
            Some(PublicDeclarationSemantics::Custom(structure))
                if structure.generic_parameters.len() == arity && structure.variants.is_empty() =>
            {
                OrderedLookup::Found(structure.fields.len())
            }
            None => unavailable_ordered_layout(origin, self.defer_provider_layouts),
            _ => OrderedLookup::Invalid,
        }
    }

    fn children(&self, ty: &Self::Type, visit: &mut dyn FnMut(CallEndpoint<Self::Type>)) {
        let mut emit = |selector| {
            if let Some(child) = self.child(ty, selector) {
                visit(child);
            }
        };
        match ty {
            CanonicalTypeIdentity::Collection { .. } => emit(CallField::Elem),
            CanonicalTypeIdentity::OrderedMap { .. } => {
                emit(CallField::MapKey);
                emit(CallField::Elem);
            }
            CanonicalTypeIdentity::Option(_) => emit(CallField::Payload {
                variant: OPTION_SOME_VARIANT_INDEX as u32,
                field: 0,
            }),
            CanonicalTypeIdentity::Builtin(builtin) => {
                for ordinal in 0..builtin_record_fields(*builtin).map_or(0, <[_]>::len) {
                    emit(CallField::Field(ordinal as u32));
                }
            }
            CanonicalTypeIdentity::SourceNominal(origin)
            | CanonicalTypeIdentity::GenericInstance { base: origin, .. } => {
                if let Some(PublicDeclarationSemantics::Custom(custom)) = self.layouts.get(origin) {
                    for ordinal in 0..custom.fields.len() {
                        emit(CallField::Field(ordinal as u32));
                    }
                    for (variant, layout) in custom.variants.iter().enumerate() {
                        for field in 0..layout.payload_fields.len() {
                            emit(CallField::Payload {
                                variant: variant as u32,
                                field: field as u32,
                            });
                        }
                    }
                }
            }
            CanonicalTypeIdentity::ModulePrivateNominal(_)
            | CanonicalTypeIdentity::ModulePrivateGenericInstance { .. } => {
                if let Some(rows) = (self.private_layout)(ty) {
                    for (selector, _) in rows {
                        emit(*selector);
                    }
                }
            }
            _ => {}
        }
    }
}

fn known_endpoint(ty: CanonicalTypeIdentity) -> CallEndpoint<CanonicalTypeIdentity> {
    CallEndpoint {
        allocation: has_canonical_allocation_surface(&ty),
        ty,
    }
}

#[cfg(test)]
#[test]
fn typed_signature_resolves_a_private_field_only_with_its_stable_layout() {
    use crate::compiler_frontend::canonical_type_identity::ModulePrivateNominalIdentity;
    use crate::compiler_frontend::semantic_identity::{
        ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
    };
    let private = CanonicalTypeIdentity::ModulePrivateNominal(ModulePrivateNominalIdentity::new(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("typed-layout"),
            "entry".to_owned(),
            ModuleRootRole::Normal,
        ),
        "InternalTerminal".to_owned(),
        OriginTypeCategory::Custom,
    ));
    let signature = CallSignature {
        parameters: &[],
        returns: &PublicCallableReturnContract::Never,
    };
    let layouts = CallPathLayouts::default();
    let ty = CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool);
    let rows = [(CallField::Field(0), ty.clone())];
    let unavailable = std::cell::Cell::new(false);
    let with_private = TypedSignatureLayout {
        signature: &signature,
        layouts: &layouts,
        builtin_error: false,
        unavailable: &unavailable,
        defer_provider_layouts: None,
        private_layout: |identity: &CanonicalTypeIdentity| {
            (identity == &private).then_some(rows.as_slice())
        },
    };
    let without_private = TypedSignatureLayout {
        signature: &signature,
        layouts: &layouts,
        builtin_error: false,
        unavailable: &unavailable,
        defer_provider_layouts: None,
        private_layout: |_: &CanonicalTypeIdentity| None,
    };
    assert!(
        without_private
            .child(&private, CallField::Field(0))
            .is_none()
    );
    let field = with_private.child(&private, CallField::Field(0)).unwrap();
    assert_eq!(field.ty, ty);
    assert!(!field.allocation);
    assert!(with_private.child(&private, CallField::Elem).is_none());
}

impl CallSignature<'_> {
    fn validate_summary(
        &self,
        layouts: &CallPathLayouts<'_>,
        summary: &PublicCallSummary,
        expected: Option<&Arc<OrderedDescriptor>>,
        defer_provider_layouts: Option<&StableModuleOriginIdentity>,
    ) -> Result<(), InfrastructureFailure> {
        validate_public_call_parameter_contract(
            self.parameters.iter().map(|parameter| parameter.access),
            summary,
        )?;
        let (success, error) = match self.returns {
            PublicCallableReturnContract::Never => (None, false),
            PublicCallableReturnContract::Returns { success, error } => (
                Some(success.len()),
                error.is_some() || summary.escapes_builtin_failure,
            ),
        };

        increment_frontend_counter(FrontendCounter::BorrowAllocationPreflights);
        let facts = summary
            .return_alias
            .facts()
            .ok_or_else(|| allocation_error("completed callable still has pending facts"))?;
        CallAllocationAdmission::new_with_ordered(
            &summary.parameters,
            Some(facts),
            Some((success, error)),
            expected,
        )?;
        let unavailable = std::cell::Cell::new(false);
        let result = facts.validate_layout_after_shape(&TypedSignatureLayout {
            signature: self,
            layouts,
            builtin_error: summary.escapes_builtin_failure,
            private_layout: |_: &CanonicalTypeIdentity| None,
            unavailable: &unavailable,
            defer_provider_layouts,
        });
        // The ordinary layout visitor retains its existing draft policy.
        // Ordered admission defers only the individual unavailable lookups.
        if expected.is_none() && defer_provider_layouts.is_some() && unavailable.get() {
            Ok(())
        } else {
            result
        }
    }
}

/// A generic instance's arguments were authored in the enclosing layout's parameter scope.
/// Keep that scope when following a selected field's parameter back to its argument.
struct LayoutArguments<'types, 'frame> {
    parameters: &'types [PublicGenericParameterSurface],
    arguments: &'types [CanonicalTypeIdentity],
    outer: Option<&'frame LayoutArguments<'types, 'frame>>,
}

fn canonical_path_type<'a, 'path>(
    ty: &'a CanonicalTypeIdentity,
    path: &mut impl Iterator<Item = &'path CallField>,
    layouts: &CallPathLayouts<'a>,
    arguments: Option<&LayoutArguments<'a, '_>>,
) -> Option<CallPathType<Cow<'a, CanonicalTypeIdentity>>> {
    let (ty, arguments) = resolve_layout_argument(ty, arguments)?;
    let Some(&selector) = path.next() else {
        return instantiate_path_type(ty, arguments).map(CallPathType::Known);
    };

    match (ty, selector) {
        (CanonicalTypeIdentity::Option(inner), CallField::Payload { variant, field: 0 })
            if variant as usize == OPTION_SOME_VARIANT_INDEX =>
        {
            canonical_path_type(inner, path, layouts, arguments)
        }
        (CanonicalTypeIdentity::Collection { element, .. }, CallField::Elem) => {
            canonical_path_type(element, path, layouts, arguments)
        }
        (CanonicalTypeIdentity::OrderedMap { value, .. }, CallField::Elem)
        | (CanonicalTypeIdentity::OrderedMap { key: value, .. }, CallField::MapKey) => {
            canonical_path_type(value, path, layouts, arguments)
        }
        (CanonicalTypeIdentity::Builtin(builtin), CallField::Field(ordinal)) => {
            let field = builtin_record_fields(*builtin)?.get(ordinal as usize)?;
            canonical_path_type(&field.ty, path, layouts, arguments)
        }
        (CanonicalTypeIdentity::SourceNominal(origin), _) => {
            nominal_path_type(origin, &[], selector, path, layouts, arguments)
        }
        (
            CanonicalTypeIdentity::GenericInstance {
                base,
                arguments: instance,
            },
            _,
        ) => nominal_path_type(base, instance, selector, path, layouts, arguments),
        _ => None,
    }
}

fn nominal_path_type<'a, 'path>(
    origin: &OriginTypeId,
    instance: &'a [CanonicalTypeIdentity],
    selector: CallField,
    path: &mut impl Iterator<Item = &'path CallField>,
    layouts: &CallPathLayouts<'a>,
    arguments: Option<&LayoutArguments<'a, '_>>,
) -> Option<CallPathType<Cow<'a, CanonicalTypeIdentity>>> {
    let kind_matches = matches!(
        (origin.category(), selector),
        (
            OriginTypeCategory::Custom,
            CallField::Field(_) | CallField::Payload { .. }
        )
    );
    if !kind_matches {
        return None;
    }
    let Some(declaration) = layouts.get(origin).copied() else {
        return Some(CallPathType::Unavailable);
    };
    let (child, parameters) = match (declaration, selector) {
        (PublicDeclarationSemantics::Custom(structure), CallField::Field(ordinal)) => (
            &structure.fields.get(ordinal as usize)?.type_identity,
            structure.generic_parameters.as_slice(),
        ),
        (PublicDeclarationSemantics::Custom(choice), CallField::Payload { variant, field }) => (
            &choice
                .variants
                .get(variant as usize)?
                .payload_fields
                .get(field as usize)?
                .type_identity,
            choice.generic_parameters.as_slice(),
        ),
        _ => return None,
    };
    if parameters.len() != instance.len() {
        return None;
    }
    if parameters.is_empty() {
        return canonical_path_type(child, path, layouts, arguments);
    }
    let arguments = LayoutArguments {
        parameters,
        arguments: instance,
        outer: arguments,
    };
    canonical_path_type(child, path, layouts, Some(&arguments))
}

fn resolve_layout_argument<'types, 'frame>(
    mut ty: &'types CanonicalTypeIdentity,
    mut arguments: Option<&'frame LayoutArguments<'types, 'frame>>,
) -> Option<(
    &'types CanonicalTypeIdentity,
    Option<&'frame LayoutArguments<'types, 'frame>>,
)> {
    while let CanonicalTypeIdentity::GenericParameter(identity) = ty {
        let mut frame = arguments;
        loop {
            let bindings = frame?;
            if let Some(index) = bindings
                .parameters
                .iter()
                .position(|parameter| &parameter.identity == identity)
            {
                ty = bindings.arguments.get(index)?;
                arguments = bindings.outer;
                break;
            }
            frame = bindings.outer;
        }
    }
    Some((ty, arguments))
}

/// Materialize only the compound portions that actually contain a substituted parameter.
fn instantiate_path_type<'a>(
    ty: &'a CanonicalTypeIdentity,
    arguments: Option<&LayoutArguments<'a, '_>>,
) -> Option<Cow<'a, CanonicalTypeIdentity>> {
    use CanonicalTypeIdentity::{Collection, GenericInstance, Option as OptionType, OrderedMap};

    let (ty, arguments) = resolve_layout_argument(ty, arguments)?;
    let result = match ty {
        OptionType(inner) => {
            let resolved = instantiate_path_type(inner, arguments)?;
            if std::ptr::eq(resolved.as_ref(), inner.as_ref()) {
                return Some(Cow::Borrowed(ty));
            }
            OptionType(Box::new(resolved.into_owned()))
        }
        Collection {
            element,
            fixed_capacity,
        } => {
            let resolved = instantiate_path_type(element, arguments)?;
            if std::ptr::eq(resolved.as_ref(), element.as_ref()) {
                return Some(Cow::Borrowed(ty));
            }
            Collection {
                element: Box::new(resolved.into_owned()),
                fixed_capacity: *fixed_capacity,
            }
        }
        OrderedMap { key, value } => {
            let resolved_key = instantiate_path_type(key, arguments)?;
            let resolved_value = instantiate_path_type(value, arguments)?;
            if std::ptr::eq(resolved_key.as_ref(), key.as_ref())
                && std::ptr::eq(resolved_value.as_ref(), value.as_ref())
            {
                return Some(Cow::Borrowed(ty));
            }
            OrderedMap {
                key: Box::new(resolved_key.into_owned()),
                value: Box::new(resolved_value.into_owned()),
            }
        }
        GenericInstance {
            base,
            arguments: instance,
        } => {
            let mut resolved: Option<Vec<CanonicalTypeIdentity>> = None;
            for (index, original) in instance.iter().enumerate() {
                let argument = instantiate_path_type(original, arguments)?;
                if let Some(output) = &mut resolved {
                    output.push(argument.into_owned());
                } else if !std::ptr::eq(argument.as_ref(), original) {
                    let mut output = Vec::with_capacity(instance.len());
                    output.extend_from_slice(&instance[..index]);
                    output.push(argument.into_owned());
                    resolved = Some(output);
                }
            }
            let Some(resolved) = resolved else {
                return Some(Cow::Borrowed(ty));
            };
            GenericInstance {
                base: base.clone(),
                arguments: resolved.into_boxed_slice(),
            }
        }
        _ => return Some(Cow::Borrowed(ty)),
    };
    Some(Cow::Owned(result))
}

/// Canonical counterpart of HIR's `has_in_place_mutation_surface`. The builtin Error
/// identity denotes a compiler-owned record, not a scalar, as do the File identities.
fn has_canonical_allocation_surface(ty: &CanonicalTypeIdentity) -> bool {
    match ty {
        CanonicalTypeIdentity::Builtin(builtin) => match builtin {
            CanonicalBuiltinType::Bool
            | CanonicalBuiltinType::Char
            | CanonicalBuiltinType::None
            | CanonicalBuiltinType::FixedScalar(_)
            | CanonicalBuiltinType::Number(_) => false,
            CanonicalBuiltinType::Range
            | CanonicalBuiltinType::Error
            | CanonicalBuiltinType::File
            | CanonicalBuiltinType::FileMetadata => true,
        },
        CanonicalTypeIdentity::GenericParameter(_) | CanonicalTypeIdentity::Function(_) => false,
        CanonicalTypeIdentity::SourceNominal(_)
        | CanonicalTypeIdentity::ModulePrivateNominal(_)
        | CanonicalTypeIdentity::ExternalOpaque(_)
        | CanonicalTypeIdentity::Collection { .. }
        | CanonicalTypeIdentity::OrderedMap { .. }
        | CanonicalTypeIdentity::Option(_)
        | CanonicalTypeIdentity::GenericInstance { .. }
        | CanonicalTypeIdentity::ModulePrivateGenericInstance { .. } => true,
    }
}

pub(super) fn visit_declaration_type_identities(
    declaration: &super::model::PublicDeclarationRecord,
    visitor: &mut impl FnMut(&CanonicalTypeIdentity),
) {
    match &declaration.semantics {
        PublicDeclarationSemantics::Function(function) => {
            visit_callable_type_identities(
                &function.parameters,
                &function.return_contract,
                visitor,
            );
        }
        PublicDeclarationSemantics::Custom(custom) => {
            for field in custom.fields.iter().chain(
                custom
                    .variants
                    .iter()
                    .flat_map(|variant| variant.payload_fields.iter()),
            ) {
                field.type_identity.visit(visitor);
                if let Some(default) = &field.folded_default {
                    default.visit_type_identities(visitor);
                }
            }
            for method in &custom.receiver_methods {
                visit_callable_type_identities(
                    &method.parameters,
                    &method.return_contract,
                    visitor,
                );
            }
        }
        PublicDeclarationSemantics::TransparentAlias(alias) => {
            alias.target_type_identity.visit(visitor);
        }
        PublicDeclarationSemantics::Constant(constant) => {
            constant.type_identity.visit(visitor);
            constant.folded_value.visit_type_identities(visitor);
        }
        PublicDeclarationSemantics::Trait(trait_semantics) => {
            trait_semantics.visit_concrete_type_identities(&mut |identity| identity.visit(visitor));
        }
    }
}

fn visit_callable_type_identities(
    parameters: &[super::model::PublicParameterTypeSlot],
    return_contract: &super::model::PublicCallableReturnContract,
    visitor: &mut impl FnMut(&CanonicalTypeIdentity),
) {
    for parameter in parameters {
        parameter.visit_type_identities(visitor);
    }
    let PublicCallableReturnContract::Returns { success, error } = return_contract else {
        return;
    };
    for returned in success {
        returned.type_identity.visit(visitor);
    }
    if let Some(error_return) = error {
        error_return.visit(visitor);
    }
}

fn publication_error(message: String) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!("public semantic interface publication invariant failed: {message}"),
    )
}
