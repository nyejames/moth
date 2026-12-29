//! Builds a frozen type-display snapshot from a live `TypeEnvironment`.
//!
//! WHAT: encodes each requested `TypeId` as a snapshot record and returns its `TypeDisplayId`.
//! Arguments of functions, collections, maps, options and generic instances are encoded first.
//! WHY: diagnostics render type spellings after the live environment is gone. The snapshot stores
//! the same spelling facts the live formatter reads, so both render identically.
//! OWNERSHIP: the builder borrows the environment for the build. It owns the snapshot under
//! construction, one memo that distinguishes encoded types from unresolved roots, and a scratch
//! stack of child ids. `finish` consumes the builder, so the memo and scratch stack cannot outlive
//! the build.
//! EXCLUSIONS: string and path ids are copied as they are. The builder never remaps or merges them,
//! and it does not deduplicate distinct `TypeId`s that share a spelling. Custom records hold their
//! path, and a variant-bearing record also holds its variant names, but never member types. Recursive
//! definitions therefore stay finite.
//! FAILURE: `display_id` returns `TypeDisplayCapacityError` when an arena or the id space exceeds
//! `u32`. Discard the builder after any error, because the snapshot may hold a half-encoded record.

use super::type_display_snapshot::{
    CUSTOM_VARIANTS_FLAG, CallableSummary, ChildRange, ChoiceSummary, CollectionSummary,
    DiagnosticTypeRecord, DiagnosticTypeTag, GenericInstanceSummary, NEVER_RETURN_FLAG,
    TypeDisplaySnapshot, encode_path, push_range, push_summary,
};
use super::{TypeDisplayCapacityError, TypeDisplayId};
use crate::compiler_frontend::datatypes::display::{
    TypeDisplayFunctionReturn, TypeDisplayShape, TypeDisplayView,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use rustc_hash::FxHashMap;

const ORIGIN_PART_LIMIT: usize = 96;
const ORIGIN_MEMBER_LIMIT: usize = 12;
const ORIGIN_TYPE_BUDGET: usize = 32;

fn bounded_origin_part(text: &str) -> String {
    let mut characters = text.chars();
    let mut result: String = characters.by_ref().take(ORIGIN_PART_LIMIT).collect();
    if characters.next().is_some() {
        result.push('…');
    }
    result
}

fn canonical_nominal_name(
    module: &crate::compiler_frontend::semantic_identity::StableModuleOriginIdentity,
    name: &str,
    route: &[crate::compiler_frontend::semantic_identity::CustomTypeMemberRouteSegment],
) -> String {
    use crate::compiler_frontend::semantic_identity::CustomTypeMemberRouteSegment;
    let mut text = format!(
        "{}:{}:{} ({:?})::{}",
        module.package().origin_tag(),
        bounded_origin_part(&module.package().source_package_key()),
        bounded_origin_part(module.logical_module_path()),
        module.role(),
        bounded_origin_part(name),
    );
    for member in route.iter().take(ORIGIN_MEMBER_LIMIT) {
        match member {
            CustomTypeMemberRouteSegment::CommonField(field) => {
                text.push('.');
                text.push_str(&bounded_origin_part(field));
            }
            CustomTypeMemberRouteSegment::VariantField { variant, field } => {
                text.push_str("::");
                text.push_str(&bounded_origin_part(variant));
                text.push('.');
                text.push_str(&bounded_origin_part(field));
            }
        }
    }
    if route.len() > ORIGIN_MEMBER_LIMIT {
        text.push('…');
    }
    text
}

fn canonical_arguments_text(
    arguments: &[crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity],
    budget: &mut usize,
    depth: usize,
) -> String {
    let mut parts = arguments
        .iter()
        .take(ORIGIN_MEMBER_LIMIT)
        .map(|argument| canonical_argument_text(argument, budget, depth))
        .collect::<Vec<_>>();
    if arguments.len() > ORIGIN_MEMBER_LIMIT {
        parts.push("…".to_owned());
    }
    parts.join(", ")
}

/// Render canonical arguments even when no consumer-local TypeId was materialised.
fn canonical_argument_text(
    identity: &crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity,
    budget: &mut usize,
    depth: usize,
) -> String {
    if *budget == 0 || depth == 8 {
        return "…".to_owned();
    }
    *budget -= 1;
    use crate::compiler_frontend::canonical_type_identity::{
        CanonicalBuiltinType, CanonicalTypeIdentity,
    };
    match identity {
        CanonicalTypeIdentity::Builtin(builtin) => match builtin {
            CanonicalBuiltinType::Bool => "Bool".to_owned(),
            CanonicalBuiltinType::Char => "Char".to_owned(),
            CanonicalBuiltinType::Range => "Range".to_owned(),
            CanonicalBuiltinType::None => "None".to_owned(),
            CanonicalBuiltinType::Error => "Error".to_owned(),
            CanonicalBuiltinType::File => "File".to_owned(),
            CanonicalBuiltinType::FileMetadata => "File.metadata".to_owned(),
            CanonicalBuiltinType::FixedScalar(scalar) => scalar.name().to_owned(),
            CanonicalBuiltinType::Number(scale) => scale.to_string(),
        },
        CanonicalTypeIdentity::SourceNominal(origin)
        | CanonicalTypeIdentity::GenericInstance { base: origin, .. }
            if origin.private_source().is_some() =>
        {
            "<private type>".to_owned()
        }
        CanonicalTypeIdentity::SourceNominal(origin) => {
            let mut text = canonical_nominal_name(
                origin.module_origin(),
                origin.defining_name(),
                origin.member_route(),
            );
            if let Some(site) = origin.const_site() {
                text.push_str(&format!(" (literal {})", u64::from(site.ordinal) + 1));
            }
            text
        }
        CanonicalTypeIdentity::ModulePrivateNominal(origin) => canonical_nominal_name(
            origin.module_origin(),
            origin.defining_path(),
            origin.member_route(),
        ),
        CanonicalTypeIdentity::ExternalOpaque(origin) => format!(
            "{}::{}",
            bounded_origin_part(&origin.package().source_package_key()),
            origin
                .symbol_path()
                .components()
                .iter()
                .take(ORIGIN_MEMBER_LIMIT)
                .map(|part| bounded_origin_part(part))
                .collect::<Vec<_>>()
                .join("."),
        ),
        CanonicalTypeIdentity::Collection {
            element,
            fixed_capacity,
        } => match fixed_capacity {
            Some(capacity) => format!(
                "[{capacity} {}]",
                canonical_argument_text(element, budget, depth + 1)
            ),
            None => format!("[{}]", canonical_argument_text(element, budget, depth + 1)),
        },
        CanonicalTypeIdentity::OrderedMap { key, value } => format!(
            "[{} -> {}]",
            canonical_argument_text(key, budget, depth + 1),
            canonical_argument_text(value, budget, depth + 1),
        ),
        CanonicalTypeIdentity::Option(inner) => {
            format!("{}?", canonical_argument_text(inner, budget, depth + 1))
        }
        CanonicalTypeIdentity::GenericInstance { base, arguments } => format!(
            "{} of {}",
            canonical_nominal_name(
                base.module_origin(),
                base.defining_name(),
                base.member_route()
            ),
            canonical_arguments_text(arguments, budget, depth + 1),
        ),
        CanonicalTypeIdentity::ModulePrivateGenericInstance { base, arguments } => format!(
            "{} of {}",
            canonical_nominal_name(
                base.module_origin(),
                base.defining_path(),
                base.member_route()
            ),
            canonical_arguments_text(arguments, budget, depth + 1),
        ),
        CanonicalTypeIdentity::GenericParameter(parameter) => {
            bounded_origin_part(parameter.authored_name())
        }
        // A nominal's own arguments can't be callbacks, so no route reaches one here.
        CanonicalTypeIdentity::Function(_) => "Function".to_owned(),
    }
}

/// Describe the stable declaration route without exposing synthetic local paths.
fn anonymous_origin_description(environment: &TypeEnvironment, type_id: TypeId) -> Option<String> {
    use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
    use crate::compiler_frontend::semantic_identity::ConstSiteOwner;

    let identity = environment
        .canonical_identity_for_type_id(type_id)
        .or_else(|| {
            let crate::compiler_frontend::datatypes::definitions::TypeDefinition::GenericInstance(
                instance,
            ) = environment.get(type_id)?
            else {
                return None;
            };
            let base = environment.type_id_for_nominal_id(instance.base)?;
            environment.canonical_identity_for_type_id(base)
        })?;
    let (module, name, route, site) = match identity {
        CanonicalTypeIdentity::SourceNominal(origin)
        | CanonicalTypeIdentity::GenericInstance { base: origin, .. }
            if origin.private_source().is_some() =>
        {
            return Some("<private type>".to_owned());
        }
        CanonicalTypeIdentity::SourceNominal(origin)
        | CanonicalTypeIdentity::GenericInstance { base: origin, .. } => (
            origin.module_origin(),
            origin.defining_name(),
            origin.member_route(),
            origin.const_site(),
        ),
        CanonicalTypeIdentity::ModulePrivateNominal(origin)
        | CanonicalTypeIdentity::ModulePrivateGenericInstance { base: origin, .. } => (
            origin.module_origin(),
            origin.defining_path(),
            origin.member_route(),
            None,
        ),
        _ => return None,
    };
    let mut result = canonical_nominal_name(module, name, route);
    let mut needs_identity_suffix = false;
    if let Some(site) = site {
        match &site.owner {
            ConstSiteOwner::PrivateConstant { source, .. } => {
                result.push_str(" in ");
                result.push_str(&bounded_origin_part(source.relative_source_path()));
            }
            ConstSiteOwner::GeneratedFunction(owner) => {
                needs_identity_suffix = true;
                use crate::compiler_frontend::semantic_identity::{
                    FunctionOriginKind, GeneratedDeclarationIdentity,
                };
                match owner.declaration() {
                    GeneratedDeclarationIdentity::Public(function) => {
                        if let FunctionOriginKind::Receiver(receiver) = function.kind() {
                            result.push_str(" on ");
                            result.push_str(&canonical_nominal_name(
                                receiver.module_origin(),
                                receiver.defining_name(),
                                receiver.member_route(),
                            ));
                        }
                    }
                    GeneratedDeclarationIdentity::ModulePrivate(function) => {
                        result.push_str(" in ");
                        result.push_str(&bounded_origin_part(function.declaring_source()));
                        if let Some(receiver) = function.receiver_path() {
                            result.push_str(" on ");
                            result.push_str(&bounded_origin_part(receiver));
                        }
                    }
                }
                if !owner.type_arguments().is_empty() {
                    let mut budget = ORIGIN_TYPE_BUDGET;
                    let arguments =
                        canonical_arguments_text(owner.type_arguments(), &mut budget, 0);
                    result.push_str(&format!(" specialised with {arguments}"));
                }
            }
            _ => {}
        }
        result.push_str(&format!(" (literal {})", u64::from(site.ordinal) + 1));
    }
    // A bounded description can omit distinguishing details, including generated evidence.
    // The fingerprint is diagnostic context, never semantic identity.
    if needs_identity_suffix || result.contains('…') {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        identity.hash(&mut hasher);
        result.push_str(&format!(" [origin {:016x}]", hasher.finish()));
    }
    Some(result)
}

#[cfg(test)]
thread_local! {
    /// Test-only: while set on this thread, every top-level capture reports capacity exhaustion.
    static FORCED_TYPE_DISPLAY_EXHAUSTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Test-only guard that forces top-level type-display capture to fail on this thread until dropped.
#[cfg(test)]
pub(crate) struct ForcedTypeDisplayExhaustionGuard;

#[cfg(test)]
impl ForcedTypeDisplayExhaustionGuard {
    pub(crate) fn new() -> Self {
        FORCED_TYPE_DISPLAY_EXHAUSTION.with(|forced| forced.set(true));
        Self
    }
}

#[cfg(test)]
impl Drop for ForcedTypeDisplayExhaustionGuard {
    fn drop(&mut self) {
        FORCED_TYPE_DISPLAY_EXHAUSTION.with(|forced| forced.set(false));
    }
}

/// Identifies an encoded type record or an unresolved root in the builder's shared memo.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum TypeDisplayMemoKey {
    Encoded(TypeId),
    UnresolvedRoot(TypeId),
}

pub(crate) struct TypeDisplaySnapshotBuilder<'environment> {
    environment: Option<&'environment TypeEnvironment>,
    snapshot: TypeDisplaySnapshot,
    /// Distinct keys preserve the different records for unresolved roots and unknown children.
    memo: FxHashMap<TypeDisplayMemoKey, TypeDisplayId>,
    /// Display ids of the child frames being collected, innermost frame last.
    scratch: Vec<TypeDisplayId>,
}

impl<'environment> TypeDisplaySnapshotBuilder<'environment> {
    /// Starts an empty snapshot. Without an environment every top-level type becomes an unresolved root.
    pub(crate) fn new(environment: Option<&'environment TypeEnvironment>) -> Self {
        Self {
            environment,
            snapshot: TypeDisplaySnapshot::default(),
            memo: FxHashMap::default(),
            scratch: Vec::new(),
        }
    }

    /// Resolve all arguments before installing aliases so substitutions are simultaneous,
    /// including when a symbolic caller permutes the method's own parameters.
    pub(crate) fn bind_parameters(
        &mut self,
        bindings: &[(TypeId, TypeId)],
    ) -> Result<(), TypeDisplayCapacityError> {
        let start = self.scratch.len();
        for &(_, argument) in bindings {
            let display = self.display_id(argument)?;
            self.scratch.push(display);
        }
        // A signature subtree can itself be an argument. Its unsubstituted snapshot
        // remains reachable through the aliases, but is not the applied subtree.
        self.memo.clear();
        for (&(parameter, _), display) in bindings.iter().zip(self.scratch.drain(start..)) {
            self.memo
                .insert(TypeDisplayMemoKey::Encoded(parameter), display);
        }
        Ok(())
    }

    /// Returns the id of `type_id`, encoding it and its arguments on first request.
    ///
    /// The same `TypeId` always returns the same id. Distinct `TypeId`s get distinct ids even when
    /// their spellings are equal.
    pub(crate) fn display_id(
        &mut self,
        type_id: TypeId,
    ) -> Result<TypeDisplayId, TypeDisplayCapacityError> {
        let memo_key = TypeDisplayMemoKey::Encoded(type_id);
        if let Some(existing) = self.memo.get(&memo_key) {
            return Ok(*existing);
        }

        let id = TypeDisplayId::from_index(self.snapshot.records.len())?;
        self.snapshot
            .records
            .push(DiagnosticTypeRecord::new(DiagnosticTypeTag::Unknown, 0, 0));
        // Record the id before encoding arguments, so a cyclic argument graph reuses this id.
        self.memo.insert(memo_key, id);
        let record = self.encode(type_id)?;
        let slot = self
            .snapshot
            .records
            .get_mut(id.index())
            .expect("the placeholder record was pushed above");
        *slot = record;
        if let Some(environment) = self.environment
            && environment.is_anonymous_custom_type(type_id)
            && let Some(origin) = anonymous_origin_description(environment, type_id)
        {
            self.snapshot.anonymous_origins.push((id, origin));
        }
        Ok(id)
    }

    /// Returns the id of a top-level type. An absent definition or environment gets an unresolved
    /// root that preserves its raw `TypeId` spelling for diagnostics.
    pub(crate) fn display_top_level(
        &mut self,
        type_id: TypeId,
    ) -> Result<TypeDisplayId, TypeDisplayCapacityError> {
        #[cfg(test)]
        if FORCED_TYPE_DISPLAY_EXHAUSTION.with(std::cell::Cell::get) {
            return Err(TypeDisplayCapacityError);
        }
        match self.environment {
            Some(environment) if environment.get(type_id).is_some() => self.display_id(type_id),
            _ => self.push_unresolved(type_id),
        }
    }

    /// Pushes or reuses an unresolved root, distinct from an encoded unknown child record.
    fn push_unresolved(
        &mut self,
        type_id: TypeId,
    ) -> Result<TypeDisplayId, TypeDisplayCapacityError> {
        let memo_key = TypeDisplayMemoKey::UnresolvedRoot(type_id);
        if let Some(existing) = self.memo.get(&memo_key) {
            return Ok(*existing);
        }

        let id = TypeDisplayId::from_index(self.snapshot.records.len())?;
        self.snapshot.records.push(DiagnosticTypeRecord::new(
            DiagnosticTypeTag::UnresolvedTypeId,
            type_id.0,
            0,
        ));
        self.memo.insert(memo_key, id);
        Ok(id)
    }

    /// Encodes the record for `type_id`. Argument ids are resolved before the record is returned.
    fn encode(
        &mut self,
        type_id: TypeId,
    ) -> Result<DiagnosticTypeRecord, TypeDisplayCapacityError> {
        let environment = self
            .environment
            .expect("nested types are encoded only from a resolved environment");
        let leaf = |tag| DiagnosticTypeRecord::new(tag, 0, 0);
        let record = match environment.shape(type_id) {
            TypeDisplayShape::Unknown => leaf(DiagnosticTypeTag::Unknown),
            TypeDisplayShape::Bool => leaf(DiagnosticTypeTag::Bool),
            TypeDisplayShape::Char => leaf(DiagnosticTypeTag::Char),
            TypeDisplayShape::Range => leaf(DiagnosticTypeTag::Range),
            TypeDisplayShape::NoneType => leaf(DiagnosticTypeTag::NoneType),
            TypeDisplayShape::Number(scale) => {
                DiagnosticTypeRecord::new(DiagnosticTypeTag::Number, u32::from(scale.get()), 0)
            }
            TypeDisplayShape::FixedScalar(scalar) => {
                DiagnosticTypeRecord::new(DiagnosticTypeTag::FixedScalar, scalar as u32, 0)
            }
            TypeDisplayShape::Custom { path, has_variants } => {
                if !has_variants {
                    DiagnosticTypeRecord::new(DiagnosticTypeTag::Custom, encode_path(path), 0)
                } else {
                    let variants = push_range(
                        &mut self.snapshot.variants,
                        environment.custom_variants(type_id),
                    )?;
                    let index =
                        push_summary(&mut self.snapshot.choices, ChoiceSummary { path, variants })?;
                    let mut record = DiagnosticTypeRecord::new(DiagnosticTypeTag::Custom, index, 0);
                    record.flags = CUSTOM_VARIANTS_FLAG;
                    record
                }
            }
            TypeDisplayShape::Collection { fixed_capacity } => {
                let arguments =
                    self.child_range(environment.argument_ids(type_id).iter().copied())?;
                let index = push_summary(
                    &mut self.snapshot.collections,
                    CollectionSummary {
                        fixed_capacity,
                        arguments,
                    },
                )?;
                DiagnosticTypeRecord::new(DiagnosticTypeTag::Collection, index, 0)
            }
            TypeDisplayShape::OrderedMap => self.inline_arguments(
                DiagnosticTypeTag::OrderedMap,
                environment.argument_ids(type_id),
            )?,
            TypeDisplayShape::OptionType => self.inline_arguments(
                DiagnosticTypeTag::OptionType,
                environment.argument_ids(type_id),
            )?,
            TypeDisplayShape::Function { return_contract } => {
                let parameters = self.child_range(environment.function_parameter_ids(type_id))?;
                let returns = self.child_range(environment.function_return_ids(type_id))?;
                let (error_return, is_never) = match return_contract {
                    TypeDisplayFunctionReturn::Returns { error_return } => (
                        error_return
                            .map(|error| self.display_id(error))
                            .transpose()?,
                        false,
                    ),
                    TypeDisplayFunctionReturn::Never => (None, true),
                };
                let index = push_summary(
                    &mut self.snapshot.callables,
                    CallableSummary {
                        parameters,
                        returns,
                        error_return,
                    },
                )?;
                let mut record = DiagnosticTypeRecord::new(DiagnosticTypeTag::Function, index, 0);
                if is_never {
                    record.flags = NEVER_RETURN_FLAG;
                }
                record
            }
            TypeDisplayShape::External(external) => {
                DiagnosticTypeRecord::new(DiagnosticTypeTag::External, external, 0)
            }
            TypeDisplayShape::GenericParameter { name } => {
                DiagnosticTypeRecord::new(DiagnosticTypeTag::GenericParameter, name.index(), 0)
            }
            TypeDisplayShape::GenericInstance { base_path } => {
                let arguments =
                    self.child_range(environment.argument_ids(type_id).iter().copied())?;
                let index = push_summary(
                    &mut self.snapshot.generic_instances,
                    GenericInstanceSummary {
                        base_path,
                        arguments,
                    },
                )?;
                DiagnosticTypeRecord::new(DiagnosticTypeTag::GenericInstance, index, 0)
            }
            TypeDisplayShape::AnonymousCustomType => leaf(DiagnosticTypeTag::AnonymousCustomType),
        };
        Ok(record)
    }

    /// Encodes `arguments` into the `type_ids` arena. The record holds the range they occupy.
    fn inline_arguments(
        &mut self,
        tag: DiagnosticTypeTag,
        arguments: &[TypeId],
    ) -> Result<DiagnosticTypeRecord, TypeDisplayCapacityError> {
        let range = self.child_range(arguments.iter().copied())?;
        Ok(DiagnosticTypeRecord::new(tag, range.start, range.len))
    }

    /// Encodes `type_ids` as one contiguous range of the `type_ids` arena and returns that range.
    ///
    /// Each child id is pushed onto `scratch` above this frame's start. A nested frame releases
    /// its own ids before it returns, so the ids of this frame stay contiguous. The frame is
    /// released on error too, so a failed build leaves no ids behind on `scratch`.
    fn child_range(
        &mut self,
        type_ids: impl IntoIterator<Item = TypeId>,
    ) -> Result<ChildRange, TypeDisplayCapacityError> {
        let frame_start = self.scratch.len();
        let range = match self.push_child_ids(type_ids) {
            Ok(()) => push_range(
                &mut self.snapshot.type_ids,
                self.scratch[frame_start..].iter().copied(),
            ),
            Err(error) => Err(error),
        };
        self.scratch.truncate(frame_start);
        range
    }

    /// Encodes each type in order and pushes its display id onto `scratch`.
    fn push_child_ids(
        &mut self,
        type_ids: impl IntoIterator<Item = TypeId>,
    ) -> Result<(), TypeDisplayCapacityError> {
        for type_id in type_ids {
            let display_id = self.display_id(type_id)?;
            self.scratch.push(display_id);
        }
        Ok(())
    }

    /// Returns the completed snapshot. The memo is dropped with the builder.
    pub(crate) fn finish(self) -> TypeDisplaySnapshot {
        self.snapshot
    }
}
