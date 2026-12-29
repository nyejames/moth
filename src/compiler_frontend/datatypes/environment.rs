//! `TypeEnvironment` — table-backed owner of resolved frontend semantic type identity.
//!
//! WHAT: stores all type definitions and guarantees canonical identity through interning.
//! WHY: AST nodes retain authored `ParsedTypeRef` syntax and refer to resolved types through
//!      compact `TypeId`s.
//!
//! Boundaries:
//! - Authored `ParsedTypeRef` syntax stays with declarations and signatures; AST type resolution
//!   interns each resolved semantic type here.
//! - Backend layout, ABI, drop strategy, and runtime representation do NOT belong here.
//! - Type compatibility POLICY does NOT belong here (see `type_coercion`).

use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeIdentity, ExternalOpaqueTypeIdentity, builtin_key_for_canonical_builtin,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::external_packages::ExternalTypeId;
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, add_frontend_counter, increment_frontend_counter,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathIdRemap};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap};
use crate::compiler_frontend::traits::ids::TraitId;

use rustc_hash::FxHashMap;
use std::sync::Arc;

use super::callable_returns::FunctionReturnContract;
use super::definitions::{
    BuiltinTypeDefinition, ConstructedTypeDefinition, CustomTypeDefinition,
    CustomVariantDefinition, ExternalTypeDefinition, FieldDefinition, FunctionParameterDefinition,
    FunctionTypeDefinition, GenericInstanceDefinition, GenericParameterDefinition, TypeDefinition,
};
use super::generic_bindings::{BindingConflict, GenericTypeBindings};
use super::generic_parameters::{GenericLimit, NumericFamily, TypeParameterId};
use super::ids::{
    BuiltinTypeConstructor, BuiltinTypeKey, ConstructedTypeKey, FunctionTypeKey,
    GenericInstanceKey, GenericParameterId, GenericParameterListId, NominalTypeId, TypeConstructor,
    TypeId, builtin_type_ids,
};
use super::{BuiltinScalarReceiver, ReceiverKey};
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

// -----------------------------------------------------------
//  Supporting Types
// -----------------------------------------------------------

/// Field paths survive substitution and are available even on provisional member shells.
/// Projected fields use the local handle for their canonical declaring type, never a donor path.
#[derive(Debug, Clone, Copy)]
pub(crate) enum PrivateFieldOwner {
    Source(PathId),
    Projected(TypeId),
}

/// The resolved shape of a collection type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CollectionShape {
    pub(crate) element_type: TypeId,
    pub(crate) fixed_capacity: Option<usize>,
}

/// The resolved shape of an ordered map type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MapShape {
    pub(crate) key_type: TypeId,
    pub(crate) value_type: TypeId,
}

/// Compact handles for all builtin types seeded in a fresh `TypeEnvironment`.
///
/// `Dec` types have no seeded handle: their scale identities intern lazily through
/// `TypeEnvironment::intern_number`.
#[derive(Debug, Clone, Copy)]
pub struct BuiltinTypes {
    pub bool: TypeId,
    pub string: TypeId,
    pub char: TypeId,
    pub range: TypeId,
    pub none: TypeId,
}

// -----------------------------------------------------------
//  Type Environment
// -----------------------------------------------------------

/// Substituted common fields and variant payloads for one generic instance.
///
/// Both slices are always stored. A field-only instance has an empty variant slice and a
/// variant-only instance has an empty common-field slice. The cache keeps canonical instance
/// `TypeId`s stable when a nominal shell is completed.
#[derive(Debug, Clone)]
struct GenericInstanceMembers {
    fields: Box<[FieldDefinition]>,
    variants: Box<[CustomVariantDefinition]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NominalOrigin {
    Named,
    Inline,
    Literal,
}

#[derive(Debug, Clone, Copy)]
struct NominalRegistration {
    type_id: TypeId,
    // An unresolved shell is not a completed empty type. A choice can own variant
    // identities before consumers may interpret empty payloads as bare variants.
    members_published: bool,
    origin: NominalOrigin,
    diagnostic_origin: Option<crate::compiler_frontend::source::SourceSpan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyRestriction {
    MissingCopyGuarantee,
    NonCopyableType,
}

/// Owns resolved frontend semantic type identity.
#[derive(Debug, Clone)]
pub struct TypeEnvironment {
    /// Immutable requester environment inherited by generated-local forks.
    ///
    /// Root module environments have no base. A generated fork keeps only types and indexes
    /// interned by that sidecar, while every inherited `TypeId` remains valid through this shared
    /// prefix.
    base: Option<Arc<TypeEnvironment>>,

    // Sequential storage: index == TypeId.0
    types: Vec<TypeDefinition>,

    // Canonical key -> TypeId maps for interning.
    builtin_ids: FxHashMap<BuiltinTypeKey, TypeId>,
    constructed_ids: FxHashMap<ConstructedTypeKey, TypeId>,
    function_ids: FxHashMap<FunctionTypeKey, TypeId>,
    external_ids: FxHashMap<ExternalTypeId, TypeId>,
    generic_instance_ids: FxHashMap<GenericInstanceKey, TypeId>,
    canonical_type_ids: FxHashMap<CanonicalTypeIdentity, TypeId>,
    canonical_identities: FxHashMap<TypeId, CanonicalTypeIdentity>,

    // Nominal definition storage.
    // `NominalTypeId.0 - inherited_nominal_count()` indexes the local registrations.
    // The pointed-to `TypeId` owns the single canonical custom payload in `types`.
    nominal_registrations: Vec<NominalRegistration>,

    // Generic parameter list storage (indexed by GenericParameterListId.0).
    generic_parameter_lists: Vec<GenericParameterList>,
    /// Only allocated for valid scalar instantiations without a target mapping. Keeping
    /// these local makes a failed module or specialisation discard all provisional rows.
    pub(crate) unmapped_scalars:
        Option<Box<crate::compiler_frontend::external_packages::UnmappedScalarInstances>>,

    generic_parameter_ids: FxHashMap<GenericParameterId, TypeId>,

    // A receiver may rename its nominal's slots, but only the owner defines their limits.
    parameter_owners: FxHashMap<GenericParameterId, (GenericParameterListId, u32)>,

    nominal_by_path: FxHashMap<PathId, NominalTypeId>,

    private_fields: FxHashMap<PathId, PrivateFieldOwner>,

    /// Provider field sites are separate from local field definitions and their substitutions.
    imported_field_sites: FxHashMap<PathId, (SourceSpan, FrozenIdentityHandle)>,

    // ID counters.
    next_generic_parameter_id: u32,
    next_generic_parameter_list_id: u32,

    // Seeded builtins.
    builtins: BuiltinTypes,

    // Cached substituted members for generic instances.
    // WHAT: eagerly computed when a generic instance is interned so that
    //       fields_for/variants_for can return substituted views without &mut self.
    // WHY: many AST call sites hold &TypeEnvironment; lazy substitution with
    //      interning would require &mut self or interior mutability.
    generic_instance_members: FxHashMap<TypeId, GenericInstanceMembers>,

    // Reuses recursive generic substitutions within one module-local environment.
    // WHAT: maps a source TypeId plus a deterministic parameter mapping to the
    //       canonical substituted TypeId.
    // WHY: generic instance fields, variants, and function templates often ask
    //      for the same nested substitution shape repeatedly.
    substitution_cache: FxHashMap<TypeSubstitutionKey, TypeId>,
}

/// Shared inherited-snapshot remaps for one publication boundary.
///
/// Generated siblings and nested sidecars may point at the same immutable requester snapshot.
/// The boundary keeps one remapped `Arc` per original snapshot so remapping preserves that sharing
/// instead of flattening or cloning the inherited type prefix into every sidecar.
#[derive(Default)]
pub(crate) struct TypeEnvironmentRemapCache {
    inherited_snapshots: FxHashMap<*const TypeEnvironment, Arc<TypeEnvironment>>,
}

/// A list of generic parameters for a nominal or function definition.
#[derive(Debug, Clone, Default)]
pub struct GenericParameterList {
    pub parameters: Vec<GenericParameter>,
}

/// A single generic parameter descriptor.
#[derive(Debug, Clone)]
pub struct GenericParameter {
    pub id: GenericParameterId,
    pub name: StringId,
    pub(crate) limit: GenericLimit<TraitId>,
}

/// Result of registering a declaration-local generic parameter list.
///
/// WHAT: gives callers both the canonical list ID and the declaration-local to
/// canonical parameter mapping.
/// WHY: parser-local `TypeParameterId`s restart at zero for every declaration;
/// semantic generic parameter identity must be unique in this `TypeEnvironment`.
#[derive(Debug, Clone)]
pub struct RegisteredGenericParameterList {
    pub list_id: GenericParameterListId,
    pub canonical_by_local: FxHashMap<TypeParameterId, GenericParameterId>,
}

/// Cache key for substituting one type under one concrete generic mapping.
///
/// WHAT: keeps the unordered `FxHashMap` mapping stable by storing sorted
/// parameter/replacement pairs.
/// WHY: cache hits must be deterministic and independent of hash iteration order.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TypeSubstitutionKey {
    source_type_id: TypeId,
    mapping: Box<[TypeSubstitutionPair]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TypeSubstitutionPair {
    parameter_id: GenericParameterId,
    replacement_type_id: TypeId,
}

impl TypeSubstitutionKey {
    fn new(source_type_id: TypeId, mapping: &FxHashMap<GenericParameterId, TypeId>) -> Self {
        increment_frontend_counter(FrontendCounter::GenericSubstitutionKeyBuilds);
        add_frontend_counter(
            FrontendCounter::GenericSubstitutionKeySortedPairs,
            mapping.len(),
        );

        let mut mapping_pairs: Vec<TypeSubstitutionPair> = mapping
            .iter()
            .map(|(parameter_id, replacement_type_id)| TypeSubstitutionPair {
                parameter_id: *parameter_id,
                replacement_type_id: *replacement_type_id,
            })
            .collect();

        mapping_pairs.sort_by_key(|pair| pair.parameter_id.0);

        Self {
            source_type_id,
            mapping: mapping_pairs.into_boxed_slice(),
        }
    }
}

/// Minimal data copied out before recursive substitution mutates the environment.
///
/// WHAT: carries only compact `TypeId`s and small canonical keys.
/// WHY: this avoids cloning full `TypeDefinition` payloads just to satisfy the
/// borrow checker while recursive calls intern derived types.
#[derive(Debug)]
enum TypeSubstitutionSource {
    Constructed {
        constructor: TypeConstructor,
        arguments: Box<[TypeId]>,
    },
    Function {
        parameters: Box<[TypeId]>,
        return_contract: FunctionReturnContract,
    },
    GenericInstance {
        base: NominalTypeId,
        arguments: Box<[TypeId]>,
    },
}

impl Default for TypeEnvironment {
    fn default() -> Self {
        Self::new()
    }
}

impl TypeEnvironment {
    // -----------------
    //  Initialization
    // -----------------

    /// Creates a new environment with all builtin types seeded.
    pub fn new() -> Self {
        let mut env = Self {
            base: None,
            unmapped_scalars: None,
            types: Vec::new(),
            builtin_ids: FxHashMap::default(),
            constructed_ids: FxHashMap::default(),
            function_ids: FxHashMap::default(),
            external_ids: FxHashMap::default(),
            generic_instance_ids: FxHashMap::default(),
            canonical_type_ids: FxHashMap::default(),
            canonical_identities: FxHashMap::default(),
            nominal_registrations: Vec::new(),
            generic_parameter_lists: Vec::new(),
            generic_parameter_ids: FxHashMap::default(),
            parameter_owners: FxHashMap::default(),
            nominal_by_path: FxHashMap::default(),
            private_fields: FxHashMap::default(),
            imported_field_sites: FxHashMap::default(),
            next_generic_parameter_id: 0,
            next_generic_parameter_list_id: 0,
            builtins: BuiltinTypes {
                bool: TypeId(0),
                string: TypeId(0),
                char: TypeId(0),
                range: TypeId(0),
                none: TypeId(0),
            },
            generic_instance_members: FxHashMap::default(),
            substitution_cache: FxHashMap::default(),
        };

        // Seed builtins. The order here is arbitrary but deterministic.
        let bool_id = env.intern_builtin_key(BuiltinTypeKey::Bool);
        let char_id = env.intern_builtin_key(BuiltinTypeKey::Char);
        let range_id = env.intern_builtin_key(BuiltinTypeKey::Range);
        let none_id = env.intern_builtin_key(BuiltinTypeKey::None);

        // Explicit-width scalars are the only bounded numeric identities, so they are seeded
        // once with the other builtins immediately after `None`; `builtin_type_ids::fixed_scalar`
        // mirrors this sequence and the invariant check below fails loudly if the two ever drift
        // apart. `Dec` scales are deliberately absent: they intern lazily through `intern_number`
        // with no seeded ids.
        for scalar in FixedScalar::ALL {
            let fixed_scalar_id = env.intern_builtin_key(BuiltinTypeKey::FixedScalar(scalar));
            debug_assert_eq!(
                fixed_scalar_id,
                builtin_type_ids::fixed_scalar(scalar),
                "fixed scalar seeding order must match builtin_type_ids::fixed_scalar"
            );
        }

        let string_id = env.intern_collection(char_id, None);
        debug_assert_eq!(bool_id, builtin_type_ids::BOOL);
        debug_assert_eq!(char_id, builtin_type_ids::CHAR);
        debug_assert_eq!(range_id, builtin_type_ids::RANGE);
        debug_assert_eq!(none_id, builtin_type_ids::NONE);
        debug_assert_eq!(string_id, builtin_type_ids::STRING);

        env.builtins = BuiltinTypes {
            bool: bool_id,
            string: string_id,
            char: char_id,
            range: range_id,
            none: none_id,
        };

        env
    }

    /// Returns handles for all seeded builtin types.
    pub fn builtins(&self) -> &BuiltinTypes {
        &self.builtins
    }

    /// Fork a generated-local environment from this completed requester environment.
    ///
    /// The requester is snapshotted once by the preparation owner. Later clones of the fork share
    /// that immutable snapshot and copy only their generated-local overlay.
    pub(crate) fn fork_for_generated(&self) -> Self {
        Self {
            base: Some(Arc::new(self.clone())),
            unmapped_scalars: self.unmapped_scalars.clone(),
            types: Vec::new(),
            builtin_ids: FxHashMap::default(),
            constructed_ids: FxHashMap::default(),
            function_ids: FxHashMap::default(),
            external_ids: FxHashMap::default(),
            generic_instance_ids: FxHashMap::default(),
            canonical_type_ids: FxHashMap::default(),
            canonical_identities: FxHashMap::default(),
            nominal_registrations: Vec::new(),
            generic_parameter_lists: Vec::new(),
            generic_parameter_ids: FxHashMap::default(),
            parameter_owners: FxHashMap::default(),
            nominal_by_path: FxHashMap::default(),
            private_fields: FxHashMap::default(),
            imported_field_sites: FxHashMap::default(),
            next_generic_parameter_id: self.next_generic_parameter_id,
            next_generic_parameter_list_id: self.next_generic_parameter_list_id,
            builtins: self.builtins,
            generic_instance_members: FxHashMap::default(),
            substitution_cache: FxHashMap::default(),
        }
    }

    fn inherited_type_count(&self) -> usize {
        self.base.as_ref().map_or(0, |base| base.type_count())
    }

    pub(crate) fn type_count(&self) -> usize {
        self.inherited_type_count() + self.types.len()
    }

    fn inherited_nominal_count(&self) -> usize {
        self.base.as_ref().map_or(0, |base| base.nominal_count())
    }

    fn nominal_count(&self) -> usize {
        self.inherited_nominal_count() + self.nominal_registrations.len()
    }

    fn inherited_generic_parameter_list_count(&self) -> usize {
        self.base
            .as_ref()
            .map_or(0, |base| base.generic_parameter_list_count())
    }

    fn generic_parameter_list_count(&self) -> usize {
        self.inherited_generic_parameter_list_count() + self.generic_parameter_lists.len()
    }

    // -----------------
    //  Maintenance
    // -----------------

    /// Remaps all interned string handles while reusing remapped snapshots.
    ///
    /// WHAT: updates nominal paths, field names, variant names, generic parameter names,
    /// function parameter names, and cached generic instance views.
    /// WHY: module compilation merges local `StringTable`s into the build table and shares
    /// inherited snapshots across related environments.
    pub(crate) fn remap_string_ids_with_cache(
        &mut self,
        remap: &StringIdRemap,
        cache: &mut TypeEnvironmentRemapCache,
    ) {
        if let Some(inherited) = self.base.take() {
            let original_identity = Arc::as_ptr(&inherited);
            let remapped = if let Some(remapped) = cache.inherited_snapshots.get(&original_identity)
            {
                Arc::clone(remapped)
            } else {
                let mut remapped = inherited.as_ref().clone();
                remapped.remap_string_ids_with_cache(remap, cache);
                let remapped = Arc::new(remapped);
                cache
                    .inherited_snapshots
                    .insert(original_identity, Arc::clone(&remapped));
                remapped
            };
            self.base = Some(remapped);
        }

        for definition in &mut self.types {
            Self::remap_type_definition(definition, remap);
        }

        for list in &mut self.generic_parameter_lists {
            for parameter in &mut list.parameters {
                parameter.name = remap.get(parameter.name);
            }
        }

        for members in self.generic_instance_members.values_mut() {
            Self::remap_variants(&mut members.variants, remap);
        }
    }

    // -----------------
    //  Generic Parameters
    // -----------------

    /// Returns the generic parameter list for a given ID, if it exists.
    pub fn generic_parameters(&self, id: GenericParameterListId) -> Option<&GenericParameterList> {
        let index = id.0 as usize;
        let inherited_count = self.inherited_generic_parameter_list_count();
        if index < inherited_count {
            return self.base.as_ref()?.generic_parameters(id);
        }
        self.generic_parameter_lists.get(index - inherited_count)
    }

    pub(crate) fn generic_parameter_limit(
        &self,
        id: GenericParameterId,
    ) -> Option<&GenericLimit<TraitId>> {
        let Some(&(owner, position)) = self.parameter_owners.get(&id) else {
            return self.base.as_ref()?.generic_parameter_limit(id);
        };
        Some(
            &self
                .generic_parameters(owner)?
                .parameters
                .get(position as usize)?
                .limit,
        )
    }

    /// The closed family of an open operand, not the family of a concrete value.
    pub(crate) fn numeric_parameter_family(&self, type_id: TypeId) -> Option<NumericFamily> {
        let parameter = self.bare_generic_parameter(type_id)?;
        match self.generic_parameter_limit(parameter)? {
            GenericLimit::Numeric(family) => Some(*family),
            _ => None,
        }
    }

    /// Decimal bases take an I32 exponent, including before scale selection.
    pub(crate) fn is_decimal_domain(&self, id: TypeId) -> bool {
        self.number_scale(id).is_some()
            || self.numeric_parameter_family(id) == Some(NumericFamily::Dec)
    }

    pub(crate) fn trait_bounds_for_generic_parameter(
        &self,
        id: GenericParameterId,
    ) -> Option<&[TraitId]> {
        self.generic_parameter_limit(id).map(GenericLimit::traits)
    }

    /// Registers a generic parameter list and returns its canonical semantic IDs.
    pub(crate) fn register_generic_parameter_list(
        &mut self,
        parameters: impl ExactSizeIterator<Item = (TypeParameterId, StringId)>,
        resolved_bounds_by_local: &FxHashMap<TypeParameterId, GenericLimit<TraitId>>,
    ) -> RegisteredGenericParameterList {
        let id = GenericParameterListId(self.next_generic_parameter_list_id);
        self.next_generic_parameter_list_id += 1;

        let mut canonical_parameters = Vec::with_capacity(parameters.len());
        let mut canonical_by_local = FxHashMap::default();
        for (local_id, name) in parameters {
            let canonical_id = self.allocate_generic_parameter_id();
            canonical_by_local.insert(local_id, canonical_id);

            // Registering the list also interns each parameter as a type so later
            // resolution can query a stable TypeId without re-promoting local IDs.
            self.intern_generic_parameter(canonical_id, name);
            self.parameter_owners
                .insert(canonical_id, (id, canonical_parameters.len() as u32));
            canonical_parameters.push(GenericParameter {
                id: canonical_id,
                name,
                limit: resolved_bounds_by_local
                    .get(&local_id)
                    .copied()
                    .unwrap_or_default(),
            });
        }

        self.generic_parameter_lists.push(GenericParameterList {
            parameters: canonical_parameters,
        });

        RegisteredGenericParameterList {
            list_id: id,
            canonical_by_local,
        }
    }

    /// Preserve the callable's source spellings over its owner's canonical positional slots.
    pub(crate) fn register_generic_parameter_contract(
        &mut self,
        parameter_owner: GenericParameterListId,
        parameters: impl ExactSizeIterator<Item = (TypeParameterId, StringId)>,
        resolved_bounds_by_local: &FxHashMap<TypeParameterId, GenericLimit<TraitId>>,
    ) -> Option<RegisteredGenericParameterList> {
        let owner = self.generic_parameters(parameter_owner)?;
        if owner.parameters.len() != parameters.len() {
            return None;
        }
        let mut canonical_parameters = Vec::with_capacity(parameters.len());
        let mut canonical_by_local = FxHashMap::default();
        for ((local_id, name), parameter) in parameters.zip(&owner.parameters) {
            let limit = resolved_bounds_by_local
                .get(&local_id)
                .copied()
                .unwrap_or_default();
            if limit != parameter.limit {
                return None;
            }
            let id = parameter.id;
            canonical_by_local.insert(local_id, id);
            canonical_parameters.push(GenericParameter { id, name, limit });
        }
        let list_id = GenericParameterListId(self.next_generic_parameter_list_id);
        self.next_generic_parameter_list_id += 1;
        self.generic_parameter_lists.push(GenericParameterList {
            parameters: canonical_parameters,
        });
        Some(RegisteredGenericParameterList {
            list_id,
            canonical_by_local,
        })
    }

    /// Updates canonical bounds after trait definitions become available.
    ///
    /// WHAT: nominal structs/choices are registered before trait declarations are resolved so
    /// trait requirement signatures can refer to those nominal types. Their generic lists are
    /// patched once the trait environment has stable `TraitId`s.
    /// WHY: field/variant type resolution needs canonical generic parameter IDs early, while
    /// later instantiation checks need the declaration-site bounds on the same canonical list.
    pub(crate) fn update_generic_parameter_bounds(
        &mut self,
        list_id: GenericParameterListId,
        resolved_bounds_by_local: &FxHashMap<TypeParameterId, GenericLimit<TraitId>>,
        canonical_by_local: &FxHashMap<TypeParameterId, GenericParameterId>,
    ) {
        let index = list_id.0 as usize;
        let inherited_count = self.inherited_generic_parameter_list_count();
        if index < inherited_count {
            debug_assert!(
                false,
                "generated type-environment forks cannot patch inherited generic bounds"
            );
            return;
        }
        let Some(list) = self
            .generic_parameter_lists
            .get_mut(index - inherited_count)
        else {
            return;
        };

        for (local_id, canonical_id) in canonical_by_local {
            let Some(parameter) = list
                .parameters
                .iter_mut()
                .find(|parameter| parameter.id == *canonical_id)
            else {
                continue;
            };

            parameter.limit = resolved_bounds_by_local
                .get(local_id)
                .copied()
                .unwrap_or_default();
        }
    }

    /// Registers one compiler-owned placeholder type parameter outside a parsed generic list.
    ///
    /// WHAT: creates a canonical `TypeId` for internal type variables such as trait `This`.
    /// WHY: trait requirement signatures need semantic `TypeId`s before any concrete implementor
    /// exists. Keeping the placeholder inside `TypeEnvironment` preserves the normal TypeId-first
    /// contract without representing trait declarations themselves as datatypes.
    pub(crate) fn register_synthetic_generic_parameter(&mut self, name: StringId) -> TypeId {
        let canonical_id = self.allocate_generic_parameter_id();
        self.intern_generic_parameter(canonical_id, name)
    }

    /// Returns the generic parameter list ID associated with a type, if any.
    ///
    /// WHAT: resolves custom and generic instance types to their parameter list.
    /// WHY: generic substitution needs to know which parameters the instance arguments replace.
    pub fn generic_parameter_list_id_for_type(
        &self,
        type_id: TypeId,
    ) -> Option<GenericParameterListId> {
        match self.get(type_id)? {
            TypeDefinition::Custom(definition) => definition.generic_parameters,
            TypeDefinition::GenericInstance(instance) => self
                .custom_type_definition(instance.base)
                .and_then(|definition| definition.generic_parameters),
            _ => None,
        }
    }

    /// Returns canonical parameters in declaration order, including through nominal path aliases.
    /// Semantic arity and parameter names come from registration rather than parsed header copies.
    pub(crate) fn canonical_parameters_for_nominal(
        &self,
        nominal_path: &PathId,
    ) -> Option<&[GenericParameter]> {
        let nominal_id = self.nominal_id_for_path(nominal_path)?;
        let nominal_type_id = self.type_id_for_nominal_id(nominal_id)?;
        let parameter_list_id = self.generic_parameter_list_id_for_type(nominal_type_id)?;
        let parameter_list = self.generic_parameters(parameter_list_id)?;
        Some(parameter_list.parameters.as_slice())
    }

    // -----------------
    //  Substitution
    // -----------------

    /// Builds a mapping from generic parameter IDs to concrete argument TypeIds.
    ///
    /// Returns `None` when the parameter list is unknown or the argument count differs.
    pub(crate) fn build_parameter_mapping(
        &self,
        param_list_id: GenericParameterListId,
        arguments: &[TypeId],
    ) -> Option<FxHashMap<GenericParameterId, TypeId>> {
        let param_list = self.generic_parameters(param_list_id)?;
        if param_list.parameters.len() != arguments.len() {
            return None;
        }
        let mut mapping = FxHashMap::default();
        for (param, arg) in param_list.parameters.iter().zip(arguments.iter()) {
            mapping.insert(param.id, *arg);
        }
        Some(mapping)
    }

    /// Substitutes generic parameters inside a type using the given mapping.
    ///
    /// WHAT: recursively walks the type structure and replaces `GenericParameter` types
    ///       with their concrete arguments. Re-interns constructed/function/generic-instance
    ///       types so canonical identity is preserved.
    ///
    /// WHY: lazy field/variant substitution for generic instances needs concrete types.
    pub fn substitute_type_id(
        &mut self,
        type_id: TypeId,
        mapping: &FxHashMap<GenericParameterId, TypeId>,
    ) -> TypeId {
        increment_frontend_counter(FrontendCounter::TypeEnvironmentSubstituteTypeIdCalls);

        if mapping.is_empty() {
            return type_id;
        }

        let Some(definition) = self.get(type_id) else {
            return type_id;
        };

        if let TypeDefinition::GenericParameter(param) = definition {
            return mapping.get(&param.id).copied().unwrap_or(type_id);
        }

        if !matches!(
            definition,
            TypeDefinition::Constructed(..)
                | TypeDefinition::Function(..)
                | TypeDefinition::GenericInstance(..)
        ) {
            return type_id;
        }

        let cache_key = TypeSubstitutionKey::new(type_id, mapping);
        increment_frontend_counter(FrontendCounter::TypeEnvironmentSubstitutionCacheLookups);
        if let Some(substituted_type_id) = self.substitution_cache_get(&cache_key) {
            increment_frontend_counter(FrontendCounter::TypeEnvironmentSubstitutionCacheHits);
            return *substituted_type_id;
        }

        increment_frontend_counter(FrontendCounter::TypeEnvironmentSubstitutionCacheMisses);
        let source = match definition {
            TypeDefinition::Constructed(constructed) => TypeSubstitutionSource::Constructed {
                constructor: constructed.constructor.clone(),
                arguments: constructed.arguments.clone(),
            },

            TypeDefinition::Function(function) => {
                let parameters: Box<[TypeId]> = function
                    .parameters
                    .iter()
                    .map(|parameter| parameter.type_id)
                    .collect();

                TypeSubstitutionSource::Function {
                    parameters,
                    return_contract: function.return_contract.clone(),
                }
            }

            TypeDefinition::GenericInstance(instance) => TypeSubstitutionSource::GenericInstance {
                base: instance.base,
                arguments: instance.arguments.clone(),
            },

            TypeDefinition::Builtin(..)
            | TypeDefinition::Custom(..)
            | TypeDefinition::External(..)
            | TypeDefinition::GenericParameter(..) => crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "non-substitutable type definitions return before building a substitution source"
            ),
        };

        let substituted_type_id = match source {
            TypeSubstitutionSource::Constructed {
                constructor,
                arguments,
            } => self.substitute_constructed_type(constructor, &arguments, mapping),

            TypeSubstitutionSource::Function {
                parameters,
                return_contract,
            } => self.substitute_function_type(&parameters, &return_contract, mapping),

            TypeSubstitutionSource::GenericInstance { base, arguments } => {
                self.substitute_generic_instance_type(base, &arguments, mapping)
            }
        };

        self.substitution_cache
            .insert(cache_key, substituted_type_id);

        substituted_type_id
    }

    fn substitute_constructed_type(
        &mut self,
        constructor: TypeConstructor,
        arguments: &[TypeId],
        mapping: &FxHashMap<GenericParameterId, TypeId>,
    ) -> TypeId {
        let substituted_arguments: Box<[TypeId]> = arguments
            .iter()
            .map(|argument| self.substitute_type_id(*argument, mapping))
            .collect();

        self.intern_constructed(constructor, substituted_arguments)
    }

    fn substitute_function_type(
        &mut self,
        parameters: &[TypeId],
        return_contract: &FunctionReturnContract,
        mapping: &FxHashMap<GenericParameterId, TypeId>,
    ) -> TypeId {
        let substituted_parameters: Box<[TypeId]> = parameters
            .iter()
            .map(|parameter_type_id| self.substitute_type_id(*parameter_type_id, mapping))
            .collect();

        let substituted_return_contract = return_contract
            .map_type_ids(|return_type_id| self.substitute_type_id(return_type_id, mapping));

        self.intern_function(FunctionTypeKey {
            parameters: substituted_parameters,
            return_contract: substituted_return_contract,
        })
    }

    fn substitute_generic_instance_type(
        &mut self,
        base: NominalTypeId,
        arguments: &[TypeId],
        mapping: &FxHashMap<GenericParameterId, TypeId>,
    ) -> TypeId {
        let substituted_arguments: Box<[TypeId]> = arguments
            .iter()
            .map(|argument| self.substitute_type_id(*argument, mapping))
            .collect();

        self.intern_generic_instance(base, substituted_arguments)
    }

    /// Eagerly computes and caches substituted members for a generic instance.
    ///
    /// WHAT: called automatically when a generic instance is interned. Substitutes common fields
    ///       and every payload field so later queries can use `&self` only.
    fn populate_generic_instance_members(
        &mut self,
        instance_type_id: TypeId,
        base: NominalTypeId,
        arguments: &[TypeId],
    ) {
        let Some(definition) = self.custom_type_definition(base) else {
            return;
        };
        let Some(parameter_list_id) = definition.generic_parameters else {
            return;
        };
        let Some(mapping) = self.build_parameter_mapping(parameter_list_id, arguments) else {
            return;
        };
        if !self.nominal_members_published(base) {
            self.generic_instance_members.insert(
                instance_type_id,
                GenericInstanceMembers {
                    fields: Box::new([]),
                    variants: Box::new([]),
                },
            );
            return;
        }

        // Substitution can intern types and grow the definition table. Copy the owned member
        // slices once, then substitute in place in the same storage the cache will hold.
        let mut fields = definition.fields.clone();
        let mut variants = definition.variants.clone();
        for field in &mut fields {
            field.type_id = self.substitute_type_id(field.type_id, &mapping);
        }
        for variant in &mut variants {
            for field in &mut variant.payload {
                field.type_id = self.substitute_type_id(field.type_id, &mapping);
            }
        }
        self.generic_instance_members.insert(
            instance_type_id,
            GenericInstanceMembers { fields, variants },
        );
    }

    /// Refreshes cached substituted members for every instance of one nominal type.
    ///
    /// WHAT: recomputes the one member cache after a nominal shell is completed.
    /// WHY: instances may be interned while headers still carry unresolved shell data, and the
    /// cached substituted view must track the final canonical definition without re-interning
    /// the instance `TypeId`.
    fn refresh_generic_instance_substitutions_for_nominal(&mut self, base: NominalTypeId) {
        // Nominal completion can change the substituted member views that generic instances
        // expose. The substituted TypeId usually stays the same, but clearing keeps the cache
        // contract tied to current nominal definitions.
        self.substitution_cache.clear();

        let instances: Vec<(TypeId, Box<[TypeId]>)> = self
            .generic_instance_ids
            .iter()
            .filter(|(key, _)| key.base == base)
            .map(|(key, type_id)| (*type_id, key.arguments.clone()))
            .collect();

        for (instance_type_id, arguments) in instances {
            self.generic_instance_members.remove(&instance_type_id);
            self.populate_generic_instance_members(instance_type_id, base, &arguments);
        }
    }

    // --------------------------------------------------------
    //  Interning
    // --------------------------------------------------------

    /// Interns a constructed type, reusing an existing `TypeId` if the same
    /// constructor and arguments were already registered.
    pub fn intern_constructed(
        &mut self,
        constructor: TypeConstructor,
        arguments: Box<[TypeId]>,
    ) -> TypeId {
        let key = ConstructedTypeKey {
            constructor,
            arguments,
        };

        if let Some(existing) = self.constructed_ids.get(&key).copied().or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.constructed_type_id(&key))
        }) {
            return existing;
        }

        let id = self.insert_definition(TypeDefinition::Constructed(ConstructedTypeDefinition {
            constructor: key.constructor.clone(),
            arguments: key.arguments.clone(),
        }));

        self.constructed_ids.insert(key, id);
        id
    }

    /// Interns a function type.
    pub fn intern_function(&mut self, key: FunctionTypeKey) -> TypeId {
        if let Some(existing) = self.function_ids.get(&key).copied().or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.function_type_id(&key))
        }) {
            return existing;
        }

        let parameters: Box<[FunctionParameterDefinition]> = key
            .parameters
            .iter()
            .map(|&type_id| FunctionParameterDefinition {
                name: None,
                type_id,
            })
            .collect();

        let id = self.insert_definition(TypeDefinition::Function(FunctionTypeDefinition {
            parameters,
            return_contract: key.return_contract.clone(),
        }));

        self.function_ids.insert(key, id);
        id
    }

    #[cfg(test)]
    pub(crate) fn insert_function_type_for_test(
        &mut self,
        definition: FunctionTypeDefinition,
    ) -> TypeId {
        self.insert_definition(TypeDefinition::Function(definition))
    }

    /// Interns an opaque external type exposed by a backend package.
    ///
    /// WHAT: interns opaque platform types so their semantic identity remains available
    ///      through `TypeEnvironment` rather than being reduced to an unsupported spelling.
    /// WHY: external types are opaque but still semantically distinct type identities.
    pub fn intern_external(&mut self, external_type_id: ExternalTypeId) -> TypeId {
        if let Some(existing) = self
            .external_ids
            .get(&external_type_id)
            .copied()
            .or_else(|| {
                self.base
                    .as_ref()
                    .and_then(|base| base.external_type_id(external_type_id))
            })
        {
            return existing;
        }

        let id = self.insert_definition(TypeDefinition::External(ExternalTypeDefinition {
            type_id: external_type_id,
        }));

        self.external_ids.insert(external_type_id, id);
        id
    }

    /// Interns a generic nominal instance (e.g. `Box of I32`).
    pub fn intern_generic_instance(
        &mut self,
        base: NominalTypeId,
        arguments: Box<[TypeId]>,
    ) -> TypeId {
        let key = GenericInstanceKey { base, arguments };

        if let Some(existing) = self.generic_instance_ids.get(&key).copied().or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.generic_instance_type_id(&key))
        }) {
            return existing;
        }

        // Register the definition and key before population: substituted members may
        // re-enter with this same key (self-referencing nominals) and must hit.
        let id =
            self.insert_definition(TypeDefinition::GenericInstance(GenericInstanceDefinition {
                base,
                arguments: key.arguments.clone(),
            }));
        self.generic_instance_ids.insert(key.clone(), id);

        // Eagerly compute substituted members so that later queries can use &self only.
        self.populate_generic_instance_members(id, base, &key.arguments);

        id
    }

    /// Interns a keyed builtin type, reusing its existing `TypeId` when present.
    ///
    /// WHAT: seeded and lazily resolved builtins reuse one local handle per key.
    /// WHY: canonical imports and Dec scale resolution must share seeding's type identity.
    pub(crate) fn intern_builtin_key(&mut self, key: BuiltinTypeKey) -> TypeId {
        if let Some(existing) = self.builtin_type_id_for_key(key) {
            return existing;
        }

        let id = self.insert_definition(TypeDefinition::Builtin(BuiltinTypeDefinition { key }));
        self.builtin_ids.insert(key, id);
        id
    }

    /// Interns one canonical `Dec` scale identity.
    ///
    /// WHAT: returns the consumer-local `TypeId` for the scale, reusing an already interned
    ///       scale and interning on first use otherwise.
    /// WHY: `Dec`'s 257 scale identities must not be seeded, so every consumer (source
    ///      resolution, import projection, generated materialisation) lazily interns through
    ///      this single entry point and repeated uses of one scale share one `TypeId`.
    pub fn intern_number(&mut self, scale: NumberScale) -> TypeId {
        self.intern_builtin_key(BuiltinTypeKey::Number(scale))
    }

    /// Returns the canonical scale when the type is exactly one `Dec` identity.
    ///
    /// WHAT: direct scale lookup over the environment-owned builtin definition, with the
    ///       inherited fork prefix covered through the builtin key map.
    /// WHY: arithmetic, literal and backend consumers classify Dec identities by scale
    ///      without going back through diagnostic spellings.
    pub fn number_scale(&self, id: TypeId) -> Option<NumberScale> {
        match self.get(id) {
            Some(TypeDefinition::Builtin(builtin)) => match builtin.key {
                BuiltinTypeKey::Number(scale) => Some(scale),
                _ => None,
            },
            _ => None,
        }
    }

    /// Looks up the `TypeId` of a keyed builtin, including the inherited fork prefix.
    fn builtin_type_id_for_key(&self, key: BuiltinTypeKey) -> Option<TypeId> {
        self.builtin_ids.get(&key).copied().or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.builtin_type_id_for_key(key))
        })
    }

    // --------------------------------------------------------
    //  Nominal Registration
    // --------------------------------------------------------

    /// Registers a complete custom type, including a genuinely empty type.
    pub fn register_nominal_custom(
        &mut self,
        definition: CustomTypeDefinition,
    ) -> (NominalTypeId, TypeId) {
        self.register_custom(definition, true, NominalOrigin::Named)
    }

    /// Literal sites have ordinary fields but no independent source type binding.
    pub(crate) fn register_literal_type(
        &mut self,
        definition: CustomTypeDefinition,
        span: crate::compiler_frontend::source::SourceSpan,
    ) -> TypeId {
        let (nominal, type_id) = self.register_custom(definition, true, NominalOrigin::Literal);
        let local_index = nominal.0 as usize - self.inherited_nominal_count();
        self.nominal_registrations[local_index].diagnostic_origin = Some(span);
        type_id
    }

    /// Local authored origins are diagnostic metadata, not nominal identity.
    pub(crate) fn anonymous_diagnostic_origin(
        &self,
        type_id: TypeId,
    ) -> Option<crate::compiler_frontend::source::SourceSpan> {
        if self.base.is_some() || !self.is_anonymous_custom_type(type_id) {
            return None;
        }
        let nominal = self.custom_type_for(type_id)?.id;
        // An inherited fork can use a different source-id domain from its base. A matching
        // numeric SourceId alone does not make an inherited span local to the diagnostic.
        let local_index = (nominal.0 as usize).checked_sub(self.inherited_nominal_count())?;
        self.nominal_registrations
            .get(local_index)?
            .diagnostic_origin
    }

    pub(crate) fn register_inline_shell(
        &mut self,
        definition: CustomTypeDefinition,
        span: Option<crate::compiler_frontend::source::SourceSpan>,
    ) -> (NominalTypeId, TypeId) {
        let (nominal, type_id) = self.register_custom(definition, false, NominalOrigin::Inline);
        let local_index = nominal.0 as usize - self.inherited_nominal_count();
        self.nominal_registrations[local_index].diagnostic_origin = span;
        (nominal, type_id)
    }

    /// Register a complete declaration-owned anonymous type.
    pub(crate) fn register_inline_custom(&mut self, definition: CustomTypeDefinition) -> TypeId {
        self.register_custom(definition, true, NominalOrigin::Inline)
            .1
    }

    fn nominal_origin(&self, id: TypeId) -> Option<NominalOrigin> {
        let registration = self.nominal_registration(self.custom_type_for(id)?.id)?;
        if registration.origin != NominalOrigin::Named {
            return Some(registration.origin);
        }
        // Imported and generated definitions have canonical rather than authored ownership.
        Some(
            match self.canonical_identity_for_type_id(registration.type_id) {
                Some(CanonicalTypeIdentity::SourceNominal(origin))
                    if origin.const_site().is_some() =>
                {
                    NominalOrigin::Literal
                }
                Some(CanonicalTypeIdentity::SourceNominal(origin))
                    if !origin.member_route().is_empty() =>
                {
                    NominalOrigin::Inline
                }
                Some(CanonicalTypeIdentity::ModulePrivateNominal(origin))
                    if !origin.member_route().is_empty() =>
                {
                    NominalOrigin::Inline
                }
                _ => NominalOrigin::Named,
            },
        )
    }

    pub(crate) fn is_const_site_type(&self, id: TypeId) -> bool {
        self.nominal_origin(id) == Some(NominalOrigin::Literal)
    }

    /// Registers identity and variant names before payloads are available.
    pub(crate) fn register_nominal_shell(
        &mut self,
        definition: CustomTypeDefinition,
    ) -> (NominalTypeId, TypeId) {
        self.register_custom(definition, false, NominalOrigin::Named)
    }

    fn register_custom(
        &mut self,
        mut definition: CustomTypeDefinition,
        members_published: bool,
        origin: NominalOrigin,
    ) -> (NominalTypeId, TypeId) {
        let nominal_id = NominalTypeId(self.nominal_count() as u32);
        definition.id = nominal_id;
        let canonical_path = definition.path;
        let type_id = self.insert_definition(TypeDefinition::Custom(definition));
        self.nominal_registrations.push(NominalRegistration {
            type_id,
            members_published,
            origin,
            diagnostic_origin: None,
        });
        self.nominal_by_path.insert(canonical_path, nominal_id);
        (nominal_id, type_id)
    }

    /// Replaces the common fields and closed variants of an already-registered custom type.
    ///
    /// WHAT: writes the final member slices for a type registered with only its identity and
    /// generic metadata, then refreshes substituted instance views.
    /// WHY: early registration must make recursive and generic names visible before member shells
    /// resolve. An inherited generated fork cannot patch the immutable prefix.
    pub fn update_nominal_members(
        &mut self,
        type_id: TypeId,
        fields: Box<[FieldDefinition]>,
        variants: Box<[CustomVariantDefinition]>,
    ) {
        let nominal_id = match self.get(type_id) {
            Some(TypeDefinition::Custom(definition)) => definition.id,
            _ => return,
        };
        if (nominal_id.0 as usize) < self.inherited_nominal_count() {
            debug_assert!(
                false,
                "generated type-environment forks cannot patch inherited nominal members"
            );
            return;
        }
        let expected_type_id = match self.type_id_for_nominal_id(nominal_id) {
            Some(expected_type_id) if expected_type_id == type_id => expected_type_id,
            _ => return,
        };
        let Some(TypeDefinition::Custom(cached)) = self.get_mut_local(expected_type_id) else {
            return;
        };
        if cached.id != nominal_id {
            return;
        }
        cached.fields = fields;
        cached.variants = variants;
        let local_index = nominal_id.0 as usize - self.inherited_nominal_count();
        self.nominal_registrations[local_index].members_published = true;
        self.refresh_generic_instance_substitutions_for_nominal(nominal_id);
    }

    // --------------------------------------------------------
    //  Lookup
    // --------------------------------------------------------

    /// Returns the definition for a given `TypeId`, if it exists.
    pub fn get(&self, id: TypeId) -> Option<&TypeDefinition> {
        let index = id.0 as usize;
        let inherited_count = self.inherited_type_count();
        if index < inherited_count {
            return self.base.as_ref()?.get(id);
        }
        self.types.get(index - inherited_count)
    }

    fn get_mut_local(&mut self, id: TypeId) -> Option<&mut TypeDefinition> {
        let inherited_count = self.inherited_type_count();
        let index = id.0 as usize;
        if index < inherited_count {
            return None;
        }
        self.types.get_mut(index - inherited_count)
    }

    /// Returns the nominal path registered for a `NominalTypeId`, if any.
    pub fn nominal_path_by_id(&self, id: NominalTypeId) -> Option<&PathId> {
        self.custom_type_definition(id)
            .map(|definition| &definition.path)
    }

    /// Returns the `NominalTypeId` for a path, if registered.
    pub fn nominal_id_for_path(&self, path: &PathId) -> Option<NominalTypeId> {
        self.nominal_by_path.get(path).copied().or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.nominal_id_for_path(path))
        })
    }

    /// Enumerate registered nominal lookup spellings, including inherited aliases.
    ///
    /// Detached generic preparation preserves these bindings as canonical inputs rather than
    /// retaining a live requester environment for generated publication.
    pub(crate) fn nominal_path_bindings(&self) -> impl Iterator<Item = (PathId, TypeId)> + '_ {
        std::iter::successors(Some(self), |environment| environment.base.as_deref())
            .flat_map(|environment| environment.nominal_by_path.iter())
            .filter_map(|(path, nominal_id)| {
                self.type_id_for_nominal_id(*nominal_id)
                    .map(|type_id| (*path, type_id))
            })
    }

    /// Register an additional consumer-local lookup spelling for an existing nominal type.
    ///
    /// Imported declarations use a collision-free internal canonical path while source generic
    /// instantiation starts from the file-local imported spelling. Both paths must resolve to the
    /// same nominal identity; the alias is a lookup fact and does not create another type.
    pub(crate) fn register_nominal_path_alias(
        &mut self,
        path: PathId,
        type_id: TypeId,
    ) -> Result<(), InfrastructureFailure> {
        let nominal_id = match self.get(type_id) {
            Some(TypeDefinition::Custom(definition)) => definition.id,
            _ => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Nominal path alias target is not a registered custom type",
                ));
            }
        };

        if let Some(existing) = self.nominal_id_for_path(&path)
            && existing != nominal_id
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Nominal path alias collides with a different registered nominal type",
            ));
        }

        self.nominal_by_path.insert(path, nominal_id);
        Ok(())
    }

    /// Returns the `TypeId` for a nominal, if registered.
    pub fn type_id_for_nominal_id(&self, id: NominalTypeId) -> Option<TypeId> {
        self.nominal_registration(id)
            .map(|registration| registration.type_id)
    }

    /// Whether strict completion has published this Custom Type's members.
    ///
    /// Shells already carry variant identities, so shape queries work early. Field and payload
    /// views stay unpublished until completion, because an unresolved shell is not a completed type.
    pub(crate) fn custom_members_published(&self, id: TypeId) -> bool {
        self.custom_type_for(id)
            .is_some_and(|definition| self.nominal_members_published(definition.id))
    }

    fn nominal_members_published(&self, id: NominalTypeId) -> bool {
        self.nominal_registration(id)
            .is_some_and(|registration| registration.members_published)
    }

    fn nominal_registration(&self, id: NominalTypeId) -> Option<&NominalRegistration> {
        let index = id.0 as usize;
        let inherited_count = self.inherited_nominal_count();
        if index < inherited_count {
            return self.base.as_ref()?.nominal_registration(id);
        }
        self.nominal_registrations.get(index - inherited_count)
    }

    /// Registers one exact stable identity for a consumer-local type handle.
    pub(crate) fn register_canonical_identity(
        &mut self,
        identity: CanonicalTypeIdentity,
        type_id: TypeId,
    ) -> Result<(), InfrastructureFailure> {
        if let Some(existing_type_id) = self.type_id_for_canonical_identity(&identity)
            && existing_type_id != type_id
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "Canonical type identity {identity:?} was assigned to both TypeId({}) and TypeId({})",
                    existing_type_id.0, type_id.0
                ),
            ));
        }
        if let Some(existing_identity) = self.canonical_identity_for_type_id(type_id)
            && existing_identity != &identity
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "TypeId({}) was assigned conflicting canonical identities {existing_identity:?} and {identity:?}",
                    type_id.0
                ),
            ));
        }

        self.canonical_type_ids.insert(identity.clone(), type_id);
        self.canonical_identities.insert(type_id, identity);
        Ok(())
    }

    /// Recover a requester's existing evidence key from an admitted canonical
    /// demand. Applied and constructed types need not appear in the nominal
    /// reverse index. Walk only this key, never expand unrelated local type DAGs.
    pub(crate) fn lookup_canonical_application(
        &self,
        identity: &CanonicalTypeIdentity,
        external: &impl Fn(&ExternalOpaqueTypeIdentity) -> Option<ExternalTypeId>,
    ) -> Option<TypeId> {
        let lookup =
            |part: &CanonicalTypeIdentity| self.lookup_canonical_application(part, external);
        let constructed = |constructor, arguments: Box<[TypeId]>| {
            self.constructed_type_id(&ConstructedTypeKey {
                constructor: TypeConstructor::Builtin(constructor),
                arguments,
            })
        };
        let application = |base, arguments: &[CanonicalTypeIdentity]| {
            let TypeDefinition::Custom(nominal) =
                self.get(self.type_id_for_canonical_identity(&base)?)?
            else {
                return None;
            };
            self.generic_instance_type_id(&GenericInstanceKey {
                base: nominal.id,
                arguments: arguments.iter().map(lookup).collect::<Option<_>>()?,
            })
        };
        match identity {
            CanonicalTypeIdentity::GenericInstance { base, arguments } => application(
                CanonicalTypeIdentity::SourceNominal(base.clone()),
                arguments,
            ),
            CanonicalTypeIdentity::ModulePrivateGenericInstance { base, arguments } => application(
                CanonicalTypeIdentity::ModulePrivateNominal(base.clone()),
                arguments,
            ),
            CanonicalTypeIdentity::Collection {
                element,
                fixed_capacity,
            } => constructed(
                BuiltinTypeConstructor::Collection {
                    fixed_capacity: *fixed_capacity,
                },
                Box::new([lookup(element)?]),
            ),
            CanonicalTypeIdentity::Option(inner) => {
                constructed(BuiltinTypeConstructor::Option, Box::new([lookup(inner)?]))
            }
            CanonicalTypeIdentity::OrderedMap { key, value } => constructed(
                BuiltinTypeConstructor::OrderedMap,
                Box::new([lookup(key)?, lookup(value)?]),
            ),
            CanonicalTypeIdentity::Function(function) => {
                self.function_type_id(&function.intern_key(|part| lookup(part).ok_or(())).ok()?)
            }
            CanonicalTypeIdentity::ExternalOpaque(origin) => {
                self.external_type_id(external(origin)?)
            }
            _ => self.type_id_for_canonical_identity(identity),
        }
    }

    pub(crate) fn type_id_for_canonical_identity(
        &self,
        identity: &CanonicalTypeIdentity,
    ) -> Option<TypeId> {
        self.canonical_type_ids
            .get(identity)
            .copied()
            .or_else(|| {
                self.base
                    .as_ref()
                    .and_then(|base| base.type_id_for_canonical_identity(identity))
            })
            .or_else(|| {
                // Keyed builtins resolve through the builtin id map, including a Dec
                // scale already interned by this environment or its inherited fork prefix.
                let CanonicalTypeIdentity::Builtin(builtin) = identity else {
                    return None;
                };
                let key = builtin_key_for_canonical_builtin(*builtin)?;
                self.builtin_type_id_for_key(key)
            })
    }

    pub(crate) fn canonical_identity_for_type_id(
        &self,
        type_id: TypeId,
    ) -> Option<&CanonicalTypeIdentity> {
        self.canonical_identities.get(&type_id).or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.canonical_identity_for_type_id(type_id))
        })
    }

    /// Iterate every exact stable identity paired with its environment-local handle.
    ///
    /// Materialisation blueprint extraction uses this canonical index rather than the
    /// source-spelling table, because interface closure may retain hidden imported nominals that
    /// deliberately have no consumer-local path.
    pub(crate) fn canonical_type_identities(
        &self,
    ) -> Box<dyn Iterator<Item = (&CanonicalTypeIdentity, TypeId)> + '_> {
        let inherited = self
            .base
            .iter()
            .flat_map(|base| base.canonical_type_identities());
        Box::new(
            inherited.chain(
                self.canonical_type_ids
                    .iter()
                    .map(|(identity, type_id)| (identity, *type_id)),
            ),
        )
    }

    /// Returns the custom definition for a nominal ID, if one is registered.
    pub fn custom_type_definition(&self, id: NominalTypeId) -> Option<&CustomTypeDefinition> {
        let type_id = self.type_id_for_nominal_id(id)?;
        match self.get(type_id)? {
            TypeDefinition::Custom(definition) => Some(definition),
            _ => None,
        }
    }

    // --------------------------------------------------------
    //  Queries
    // --------------------------------------------------------

    /// Returns true if the type is a collection.
    pub fn is_collection(&self, id: TypeId) -> bool {
        self.collection_shape(id).is_some()
    }

    /// Returns the element type of a collection, if any.
    pub fn collection_element_type(&self, id: TypeId) -> Option<TypeId> {
        self.collection_shape(id).map(|shape| shape.element_type)
    }

    /// Returns the full shape of a collection type, if this type is a collection.
    pub(crate) fn collection_shape(&self, id: TypeId) -> Option<CollectionShape> {
        match self.get(id) {
            Some(TypeDefinition::Constructed(constructed)) => match &constructed.constructor {
                TypeConstructor::Builtin(BuiltinTypeConstructor::Collection { fixed_capacity }) => {
                    Some(CollectionShape {
                        element_type: *constructed.arguments.first()?,
                        fixed_capacity: *fixed_capacity,
                    })
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Returns the fixed capacity of a collection, if this type is a fixed collection.
    pub(crate) fn collection_fixed_capacity(&self, id: TypeId) -> Option<usize> {
        self.collection_shape(id)
            .and_then(|shape| shape.fixed_capacity)
    }

    /// Returns true when a type mentions a declared generic parameter in any nested position.
    ///
    /// WHAT: walks constructed, nominal generic-instance, and function type arguments.
    /// WHY: numeric origin linking and call-slot routing must see parameters inside nominal
    ///      instances and function signatures before the call's exact argument types are known.
    pub(crate) fn contains_generic_parameter(&self, id: TypeId) -> bool {
        self.any_generic_parameter(id, &mut |_| true)
    }

    /// Stop at the first matching occurrence. Waiting calls only need to know whether a
    /// slot still depends on any unbound parameter, not the set of parameters it mentions.
    pub(crate) fn any_generic_parameter(
        &self,
        id: TypeId,
        matches: &mut impl FnMut(GenericParameterId) -> bool,
    ) -> bool {
        match self.get(id) {
            Some(TypeDefinition::GenericParameter(parameter)) => matches(parameter.id),
            Some(TypeDefinition::Constructed(constructed)) => constructed
                .arguments
                .iter()
                .any(|argument| self.any_generic_parameter(*argument, matches)),
            Some(TypeDefinition::GenericInstance(instance)) => instance
                .arguments
                .iter()
                .any(|argument| self.any_generic_parameter(*argument, matches)),
            Some(TypeDefinition::Function(function)) => {
                function
                    .parameters
                    .iter()
                    .any(|parameter| self.any_generic_parameter(parameter.type_id, matches))
                    || function.return_contract.ordinary().is_some_and(|returns| {
                        returns
                            .success()
                            .iter()
                            .any(|returned| self.any_generic_parameter(*returned, matches))
                            || returns
                                .error()
                                .is_some_and(|error| self.any_generic_parameter(error, matches))
                    })
            }
            _ => false,
        }
    }

    /// Appends each generic parameter a type mentions, once, in first-seen order.
    ///
    /// WHAT: walks the same positions as `contains_generic_parameter`.
    /// WHY: a declared substitution binds exactly the parameters its declared type mentions,
    ///      so template parameters the declared type never names stay out of its range.
    pub(crate) fn collect_generic_parameters(&self, id: TypeId, out: &mut Vec<GenericParameterId>) {
        match self.get(id) {
            Some(TypeDefinition::GenericParameter(parameter)) => {
                if !out.contains(&parameter.id) {
                    out.push(parameter.id);
                }
            }
            Some(TypeDefinition::Constructed(constructed)) => {
                for argument in constructed.arguments.iter() {
                    self.collect_generic_parameters(*argument, out);
                }
            }
            Some(TypeDefinition::GenericInstance(instance)) => {
                for argument in instance.arguments.iter() {
                    self.collect_generic_parameters(*argument, out);
                }
            }
            Some(TypeDefinition::Function(function)) => {
                for parameter in function.parameters.iter() {
                    self.collect_generic_parameters(parameter.type_id, out);
                }
                if let Some(returns) = function.return_contract.ordinary() {
                    for returned in returns.success() {
                        self.collect_generic_parameters(*returned, out);
                    }
                    if let Some(error) = returns.error() {
                        self.collect_generic_parameters(error, out);
                    }
                }
            }
            _ => {}
        }
    }

    /// Returns the generic parameter a type is exactly, when the type is a bare parameter.
    pub(crate) fn bare_generic_parameter(&self, id: TypeId) -> Option<GenericParameterId> {
        match self.get(id) {
            Some(TypeDefinition::GenericParameter(parameter)) => Some(parameter.id),
            _ => None,
        }
    }

    /// Interns the canonical built-in collection type for an element semantic type.
    ///
    /// WHAT: gives collection construction a named owner in `TypeEnvironment`.
    /// WHY: parsed collection syntax resolves directly to this semantic `TypeId` identity;
    ///      authored `ParsedTypeRef` syntax remains separate from the environment's canonical
    ///      representation.
    pub fn intern_collection(
        &mut self,
        element_type: TypeId,
        fixed_capacity: Option<usize>,
    ) -> TypeId {
        self.intern_constructed(
            TypeConstructor::Builtin(BuiltinTypeConstructor::Collection { fixed_capacity }),
            Box::new([element_type]),
        )
    }

    /// Interns the canonical ordered map type for key and value semantic types.
    ///
    /// WHAT: gives map construction a named owner in `TypeEnvironment`.
    /// WHY: parsed map syntax resolves directly to these semantic `TypeId`s; the authored
    ///      `ParsedTypeRef` remains separate from the environment's canonical representation.
    pub fn intern_map(&mut self, key_type: TypeId, value_type: TypeId) -> TypeId {
        self.intern_constructed(
            TypeConstructor::Builtin(BuiltinTypeConstructor::OrderedMap),
            Box::new([key_type, value_type]),
        )
    }

    /// Returns true if the type is an ordered map.
    pub fn is_map_type(&self, id: TypeId) -> bool {
        self.map_shape(id).is_some()
    }

    /// Returns the full shape of a map type, if this type is a map.
    pub(crate) fn map_shape(&self, id: TypeId) -> Option<MapShape> {
        match self.get(id) {
            Some(TypeDefinition::Constructed(constructed)) => match &constructed.constructor {
                TypeConstructor::Builtin(BuiltinTypeConstructor::OrderedMap) => {
                    if let [key_type, value_type] = constructed.arguments.as_ref() {
                        Some(MapShape {
                            key_type: *key_type,
                            value_type: *value_type,
                        })
                    } else {
                        None
                    }
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Interns the canonical built-in option type for an inner semantic type.
    ///
    /// WHAT: gives option construction a named owner in `TypeEnvironment`.
    /// WHY: parsed option syntax resolves directly to this semantic `TypeId`; the authored
    ///      `ParsedTypeRef` remains separate from the environment's canonical representation.
    pub fn intern_option(&mut self, inner: TypeId) -> TypeId {
        self.intern_constructed(
            TypeConstructor::Builtin(BuiltinTypeConstructor::Option),
            Box::new([inner]),
        )
    }

    /// Returns true if the type is an option.
    pub fn is_option(&self, id: TypeId) -> bool {
        self.option_inner_type(id).is_some()
    }

    /// Returns the inner type of an option, if any.
    pub fn option_inner_type(&self, id: TypeId) -> Option<TypeId> {
        match self.get(id) {
            Some(TypeDefinition::Constructed(constructed)) => match &constructed.constructor {
                TypeConstructor::Builtin(BuiltinTypeConstructor::Option) => {
                    constructed.arguments.first().copied()
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Returns the fixed scalar when the type is exactly one, without unwrapping options.
    ///
    /// WHAT: direct scalar identity for operator, pattern and validation classification.
    /// WHY: optional scalars must never be classified as plain numeric operands.
    pub(crate) fn fixed_scalar(&self, id: TypeId) -> Option<FixedScalar> {
        match self.get(id) {
            Some(TypeDefinition::Builtin(builtin)) => match builtin.key {
                BuiltinTypeKey::FixedScalar(scalar) => Some(scalar),
                _ => None,
            },
            _ => None,
        }
    }

    /// Copy eligibility is a property of the complete type, including inactive payloads.
    pub(crate) fn check_explicit_copy(&self, id: TypeId) -> Result<(), CopyRestriction> {
        let mut pending = vec![id];
        let mut seen = rustc_hash::FxHashSet::default();
        while let Some(current) = pending.pop() {
            if !seen.insert(current) {
                continue;
            }
            match self.get(current) {
                Some(TypeDefinition::Builtin(_)) => {}
                Some(TypeDefinition::Constructed(constructed)) => {
                    pending.extend(constructed.arguments.iter().copied());
                }
                Some(TypeDefinition::Custom(_) | TypeDefinition::GenericInstance(_)) => {
                    if !self.custom_members_published(current) {
                        return Err(CopyRestriction::NonCopyableType);
                    }
                    pending.extend(self.all_custom_fields(current).map(|field| field.type_id));
                }
                Some(TypeDefinition::GenericParameter(_)) => {
                    return Err(CopyRestriction::MissingCopyGuarantee);
                }
                _ => return Err(CopyRestriction::NonCopyableType),
            }
        }
        Ok(())
    }

    /// Static equality covers all possible payloads, not just the currently active one.
    /// The explicit walk rejects recursive shapes and visits shared nominal subtrees once.
    pub fn supports_runtime_equality(&self, id: TypeId) -> bool {
        let mut pending = Vec::new();
        let mut seen = FxHashMap::default();
        let mut next = Some((id, false));
        while let Some((mut ty, leaving)) = next {
            if leaving {
                seen.insert(ty, true);
            } else {
                while let Some(inner) = self.option_inner_type(ty) {
                    ty = inner;
                }
                if ty != self.builtins.string
                    && self.fixed_scalar(ty).is_none()
                    && self.numeric_parameter_family(ty).is_none()
                {
                    match self.get(ty) {
                        Some(TypeDefinition::Builtin(builtin))
                            if matches!(
                                builtin.key,
                                BuiltinTypeKey::Bool
                                    | BuiltinTypeKey::Char
                                    | BuiltinTypeKey::Number(_)
                            ) => {}
                        Some(TypeDefinition::Custom(_) | TypeDefinition::GenericInstance(_)) => {
                            match seen.get(&ty) {
                                Some(false) => return false,
                                Some(true) => {}
                                None => {
                                    if !self.custom_members_published(ty) {
                                        return false;
                                    }
                                    seen.insert(ty, false);
                                    pending.push((ty, true));
                                    pending.extend(
                                        self.all_custom_fields(ty)
                                            .map(|field| (field.type_id, false)),
                                    );
                                }
                            }
                        }
                        _ => return false,
                    }
                }
            }
            next = pending.pop();
        }
        true
    }

    pub(crate) fn is_anonymous_custom_type(&self, id: TypeId) -> bool {
        matches!(
            self.nominal_origin(id),
            Some(NominalOrigin::Inline | NominalOrigin::Literal)
        )
    }

    /// Constructed containers do not give their contents a name. A named Custom Type does:
    /// its hidden descendants may cross the boundary as part of that value.
    pub(crate) fn exposes_anonymous_type(&self, id: TypeId) -> bool {
        match self.get(id) {
            Some(TypeDefinition::Constructed(container)) => container
                .arguments
                .iter()
                .any(|&child| self.exposes_anonymous_type(child)),
            _ => self.is_anonymous_custom_type(id),
        }
    }

    pub(crate) fn all_custom_fields(&self, id: TypeId) -> impl Iterator<Item = &FieldDefinition> {
        self.fields_for(id).into_iter().flatten().chain(
            self.variants_for(id)
                .into_iter()
                .flatten()
                .flat_map(|variant| variant.payload.iter()),
        )
    }

    /// Returns the `TypeId` for a generic parameter, if already registered.
    pub fn type_id_for_generic_parameter(&self, id: GenericParameterId) -> Option<TypeId> {
        self.generic_parameter_ids.get(&id).copied().or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.type_id_for_generic_parameter(id))
        })
    }

    /// Interns a generic parameter as a type identity.
    pub fn intern_generic_parameter(&mut self, id: GenericParameterId, name: StringId) -> TypeId {
        if let Some(existing) = self.type_id_for_generic_parameter(id) {
            return existing;
        }
        let type_id = self.insert_definition(TypeDefinition::GenericParameter(
            GenericParameterDefinition { id, name },
        ));
        self.generic_parameter_ids.insert(id, type_id);
        type_id
    }

    fn allocate_generic_parameter_id(&mut self) -> GenericParameterId {
        let id = GenericParameterId(self.next_generic_parameter_id);
        self.next_generic_parameter_id += 1;
        id
    }

    // --------------------------------------------------------
    //  Nominal Definition Queries
    // --------------------------------------------------------

    /// Returns the canonical custom definition for a `TypeId`.
    ///
    /// A generic instance resolves to its base definition so shape queries see whether the closed
    /// variant set is present. Substituted member types stay on `fields_for` and `variants_for`.
    pub fn custom_type_for(&self, id: TypeId) -> Option<&CustomTypeDefinition> {
        match self.get(id)? {
            TypeDefinition::Custom(definition) => Some(definition),
            TypeDefinition::GenericInstance(instance) => self.custom_type_definition(instance.base),
            _ => None,
        }
    }

    /// Returns the borrowed common fields of a custom type or generic instance.
    ///
    /// Variant-only types return an empty slice. Non-custom types return `None`.
    pub fn fields_for(&self, id: TypeId) -> Option<&[FieldDefinition]> {
        increment_frontend_counter(FrontendCounter::TypeEnvironmentFieldsForQueries);

        if let Some(cached) = self.generic_instance_members_for(id) {
            add_frontend_counter(
                FrontendCounter::TypeEnvironmentFieldsReturned,
                cached.fields.len(),
            );
            return Some(&cached.fields);
        }

        let fields = match self.get(id) {
            Some(TypeDefinition::Custom(definition)) => {
                Some(if self.nominal_members_published(definition.id) {
                    definition.fields.as_ref()
                } else {
                    &[]
                })
            }
            _ => None,
        };

        if let Some(fields) = fields {
            add_frontend_counter(FrontendCounter::TypeEnvironmentFieldsReturned, fields.len());
        }

        fields
    }

    /// Returns one borrowed field definition by source-level field name.
    ///
    /// WHAT: this is the direct lookup path for member access and constructor
    /// inference. It keeps lookup ownership inside `TypeEnvironment` instead of
    /// making callers clone field lists and search them locally.
    pub fn field_for(
        &self,
        type_id: TypeId,
        field_name: StringId,
        path_fork: &PathInternerFork,
    ) -> Option<&FieldDefinition> {
        self.fields_for(type_id)?
            .iter()
            .find(|field| path_fork.component(field.name) == Some(field_name))
    }

    pub(crate) fn register_authored_field(&mut self, field: PathId, name: &str, source: PathId) {
        if name.starts_with('_') {
            self.private_fields
                .insert(field, PrivateFieldOwner::Source(source));
        }
    }

    pub(crate) fn register_projected_private_field(&mut self, field: PathId, owner: TypeId) {
        self.private_fields
            .insert(field, PrivateFieldOwner::Projected(owner));
    }

    pub(crate) fn private_field_owner(&self, field: PathId) -> Option<PrivateFieldOwner> {
        self.private_fields.get(&field).copied().or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.private_field_owner(field))
        })
    }

    pub(crate) fn is_private_field(&self, field: PathId) -> bool {
        self.private_field_owner(field).is_some()
    }

    pub(crate) fn register_imported_field_site(
        &mut self,
        field: PathId,
        span: SourceSpan,
        owner: FrozenIdentityHandle,
    ) {
        self.imported_field_sites.insert(field, (span, owner));
    }

    pub(crate) fn imported_field_site(
        &self,
        field: PathId,
    ) -> Option<&(SourceSpan, FrozenIdentityHandle)> {
        self.imported_field_sites.get(&field).or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.imported_field_site(field))
        })
    }

    /// Returns the borrowed variants of a custom type or generic instance.
    ///
    /// Field-only types return an empty slice. Non-custom types return `None`.
    pub fn variants_for(&self, id: TypeId) -> Option<&[CustomVariantDefinition]> {
        increment_frontend_counter(FrontendCounter::TypeEnvironmentVariantsForQueries);

        if let Some(cached) = self.generic_instance_members_for(id) {
            add_frontend_counter(
                FrontendCounter::TypeEnvironmentVariantsReturned,
                cached.variants.len(),
            );
            return Some(&cached.variants);
        }

        let variants = match self.get(id) {
            Some(TypeDefinition::Custom(definition)) => {
                Some(if self.nominal_members_published(definition.id) {
                    definition.variants.as_ref()
                } else {
                    &[]
                })
            }
            _ => None,
        };

        if let Some(variants) = variants {
            add_frontend_counter(
                FrontendCounter::TypeEnvironmentVariantsReturned,
                variants.len(),
            );
        }

        variants
    }

    /// Returns the nominal path for a custom type or generic instance, if it has one.
    pub fn nominal_path(&self, id: TypeId) -> Option<&PathId> {
        match self.get(id)? {
            TypeDefinition::Custom(definition) => Some(&definition.path),
            TypeDefinition::GenericInstance(definition) => self.nominal_path_by_id(definition.base),
            _ => None,
        }
    }

    /// Returns the receiver-method lookup key for a canonical frontend type.
    ///
    /// WHAT: derives receiver keys from `TypeId` and the environment-owned type definition.
    /// WHY: AST member lookup groups generic nominal instances under their base constructor so
    ///       one declaration-site method serves every concrete instance.
    pub fn receiver_key_for_type_id(&self, id: TypeId) -> Option<ReceiverKey> {
        match self.get(id)? {
            TypeDefinition::Builtin(builtin) => match builtin.key {
                BuiltinTypeKey::Bool => {
                    Some(ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::Bool))
                }
                BuiltinTypeKey::Char => {
                    Some(ReceiverKey::BuiltinScalar(BuiltinScalarReceiver::Char))
                }
                BuiltinTypeKey::Number(_)
                | BuiltinTypeKey::Range
                | BuiltinTypeKey::FixedScalar(_)
                | BuiltinTypeKey::None => None,
            },

            TypeDefinition::Custom(definition) => Some(ReceiverKey::Custom(definition.path)),

            TypeDefinition::GenericInstance(instance) => {
                let base = self.custom_type_definition(instance.base)?;
                Some(ReceiverKey::Custom(base.path))
            }

            TypeDefinition::External(definition) => Some(ReceiverKey::External(definition.type_id)),

            TypeDefinition::Constructed(..)
            | TypeDefinition::Function(..)
            | TypeDefinition::GenericParameter(..) => None,
        }
    }

    /// Unifies a template type (containing generic parameters) with a concrete type,
    /// collecting parameter-to-argument bindings.
    ///
    /// WHAT: recursively walks two `TypeId` trees and records which concrete `TypeId`
    ///       each generic parameter must map to, preserving binding-conflict facts.
    /// WHY: generic function and nominal constructor inference need to distinguish
    ///      structural mismatches from a repeated `T` being inferred as two different
    ///      concrete types.
    pub(crate) fn try_collect_type_parameter_bindings_typeid(
        &self,
        template_type_id: TypeId,
        concrete_type_id: TypeId,
        bindings: &mut GenericTypeBindings,
    ) -> Result<bool, BindingConflict> {
        // One structural walk owns the new bindings until it succeeds. A mismatch or conflict
        // rolls back only those bindings, preserving evidence from all earlier walks.
        let before = bindings.binding_count();
        let result = self.collect_type_parameter_bindings_inner(
            template_type_id,
            concrete_type_id,
            bindings,
        );
        if !matches!(result, Ok(true)) {
            bindings.rollback_to(before);
        }
        result
    }

    /// Recursive structural walker that matches one template position against one concrete type.
    ///
    /// WHAT: applies at every structural position. A declared `T?` whose payload mentions a
    ///       parameter takes one present, non-optional concrete type as that payload, so one
    ///       contextual wrap is consumed here. The payload is then matched by
    ///       `collect_type_parameter_bindings_layer`, which never peels an optional layer again.
    /// WHY: one present value fills one declared optional layer per structural position, so a
    ///      nested `T??` never wraps the same value twice. Child positions reached through a
    ///      matched constructor, generic instance, or function type open their own position and
    ///      re-enter this function.
    fn collect_type_parameter_bindings_inner(
        &self,
        template_type_id: TypeId,
        concrete_type_id: TypeId,
        staged: &mut GenericTypeBindings,
    ) -> Result<bool, BindingConflict> {
        if let Some(payload) = self.present_payload_template(template_type_id, concrete_type_id) {
            return self.collect_type_parameter_bindings_layer(payload, concrete_type_id, staged);
        }
        self.collect_type_parameter_bindings_layer(template_type_id, concrete_type_id, staged)
    }

    /// The payload layer one present concrete type fills, when the declared type is optional.
    ///
    /// WHAT: returns the payload only when the declared type is `Option<payload>`, the payload
    ///       mentions a generic parameter, and the concrete type is neither `none` nor optional.
    /// WHY: an optional concrete type matches its own layer structurally, and `none` is absent, so
    ///      neither may fill a declared layer by wrapping.
    fn present_payload_template(
        &self,
        template_type_id: TypeId,
        concrete_type_id: TypeId,
    ) -> Option<TypeId> {
        let payload = self.option_inner_type(template_type_id)?;
        (self.contains_generic_parameter(payload)
            && concrete_type_id != self.builtins().none
            && self.option_inner_type(concrete_type_id).is_none())
        .then_some(payload)
    }

    /// Matches one template layer whose optional wrap, if any, has already been consumed.
    ///
    /// WHAT: records a generic-parameter binding, accepts an identical pair, or walks matching
    ///       constructed, generic-instance and function structure. Every child position reads
    ///       through `collect_type_parameter_bindings_inner`.
    /// WHY: keeping recursion on private helpers means nested arguments share one staged
    ///      transaction, so a deep mismatch rolls back the whole walk atomically. Layer matching
    ///      never peels again, so one present value fills one declared optional layer.
    fn collect_type_parameter_bindings_layer(
        &self,
        template_type_id: TypeId,
        concrete_type_id: TypeId,
        staged: &mut GenericTypeBindings,
    ) -> Result<bool, BindingConflict> {
        // If template is a generic parameter, record the binding.
        if let Some(TypeDefinition::GenericParameter(param)) = self.get(template_type_id) {
            if concrete_type_id == self.builtins().none {
                return Ok(false); // Inferred/unknown — don't bind
            }
            return staged
                .insert_consistent(param.id, concrete_type_id)
                .map(|()| true);
        }

        // Aligned receiver methods share their nominal's symbolic arguments. Even an
        // identical open shape must contribute those arguments to the callee's bindings.
        if template_type_id == concrete_type_id
            && !self.contains_generic_parameter(template_type_id)
        {
            return Ok(true);
        }

        let matched = match (self.get(template_type_id), self.get(concrete_type_id)) {
            (
                Some(TypeDefinition::Constructed(template_def)),
                Some(TypeDefinition::Constructed(concrete_def)),
            ) if template_def.constructor == concrete_def.constructor
                && template_def.arguments.len() == concrete_def.arguments.len() =>
            {
                for (template_argument, concrete_argument) in template_def
                    .arguments
                    .iter()
                    .zip(concrete_def.arguments.iter())
                {
                    if !self.collect_type_parameter_bindings_inner(
                        *template_argument,
                        *concrete_argument,
                        staged,
                    )? {
                        return Ok(false);
                    }
                }

                true
            }
            (
                Some(TypeDefinition::GenericInstance(template_inst)),
                Some(TypeDefinition::GenericInstance(concrete_inst)),
            ) if template_inst.base == concrete_inst.base
                && template_inst.arguments.len() == concrete_inst.arguments.len() =>
            {
                for (template_argument, concrete_argument) in template_inst
                    .arguments
                    .iter()
                    .zip(concrete_inst.arguments.iter())
                {
                    if !self.collect_type_parameter_bindings_inner(
                        *template_argument,
                        *concrete_argument,
                        staged,
                    )? {
                        return Ok(false);
                    }
                }

                true
            }
            (
                Some(TypeDefinition::Function(template_function)),
                Some(TypeDefinition::Function(concrete_function)),
            ) if template_function.parameters.len() == concrete_function.parameters.len() => {
                for (template_parameter, concrete_parameter) in template_function
                    .parameters
                    .iter()
                    .zip(concrete_function.parameters.iter())
                {
                    if !self.collect_type_parameter_bindings_inner(
                        template_parameter.type_id,
                        concrete_parameter.type_id,
                        staged,
                    )? {
                        return Ok(false);
                    }
                }
                match (
                    template_function.return_contract.ordinary(),
                    concrete_function.return_contract.ordinary(),
                ) {
                    (Some(template_returns), Some(concrete_returns))
                        if template_returns.success().len() == concrete_returns.success().len()
                            && template_returns.is_fallible() == concrete_returns.is_fallible() =>
                    {
                        for (template_return, concrete_return) in template_returns
                            .success()
                            .iter()
                            .zip(concrete_returns.success())
                        {
                            if !self.collect_type_parameter_bindings_inner(
                                *template_return,
                                *concrete_return,
                                staged,
                            )? {
                                return Ok(false);
                            }
                        }
                        if let (Some(template_error), Some(concrete_error)) =
                            (template_returns.error(), concrete_returns.error())
                            && !self.collect_type_parameter_bindings_inner(
                                template_error,
                                concrete_error,
                                staged,
                            )?
                        {
                            return Ok(false);
                        }
                    }
                    (None, None) => {}
                    _ => return Ok(false),
                }

                true
            }
            _ => false,
        };

        Ok(matched)
    }

    // --------------------------------------------------------
    //  Private Helpers
    // --------------------------------------------------------

    fn constructed_type_id(&self, key: &ConstructedTypeKey) -> Option<TypeId> {
        self.constructed_ids.get(key).copied().or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.constructed_type_id(key))
        })
    }

    fn substitution_cache_get(&self, key: &TypeSubstitutionKey) -> Option<&TypeId> {
        self.substitution_cache.get(key).or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.substitution_cache_get(key))
        })
    }

    fn function_type_id(&self, key: &FunctionTypeKey) -> Option<TypeId> {
        self.function_ids.get(key).copied().or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.function_type_id(key))
        })
    }

    fn external_type_id(&self, external_type_id: ExternalTypeId) -> Option<TypeId> {
        self.external_ids
            .get(&external_type_id)
            .copied()
            .or_else(|| {
                self.base
                    .as_ref()
                    .and_then(|base| base.external_type_id(external_type_id))
            })
    }

    fn generic_instance_type_id(&self, key: &GenericInstanceKey) -> Option<TypeId> {
        self.generic_instance_ids.get(key).copied().or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.generic_instance_type_id(key))
        })
    }

    fn generic_instance_members_for(&self, id: TypeId) -> Option<&GenericInstanceMembers> {
        self.generic_instance_members.get(&id).or_else(|| {
            self.base
                .as_ref()
                .and_then(|base| base.generic_instance_members_for(id))
        })
    }

    fn insert_definition(&mut self, definition: TypeDefinition) -> TypeId {
        let id = TypeId(self.type_count() as u32);
        self.types.push(definition);
        id
    }

    fn remap_type_definition(definition: &mut TypeDefinition, remap: &StringIdRemap) {
        match definition {
            TypeDefinition::Custom(definition) => {
                Self::remap_variants(definition.variants.as_mut(), remap);
            }
            TypeDefinition::Function(definition) => {
                for parameter in &mut definition.parameters {
                    if let Some(name) = &mut parameter.name {
                        *name = remap.get(*name);
                    }
                }
            }
            TypeDefinition::GenericParameter(definition) => {
                definition.name = remap.get(definition.name);
            }

            TypeDefinition::Builtin(..)
            | TypeDefinition::Constructed(..)
            | TypeDefinition::External(..)
            | TypeDefinition::GenericInstance(..) => {}
        }
    }

    fn remap_variants(variants: &mut [CustomVariantDefinition], remap: &StringIdRemap) {
        for variant in variants {
            variant.name = remap.get(variant.name);
        }
    }

    /// Remap every path identity through a merged module path table.
    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        if remap.is_identity() {
            return;
        }
        if let Some(base) = &mut self.base {
            Arc::make_mut(base).remap_path_ids(remap);
        }
        for definition in &mut self.types {
            if let TypeDefinition::Custom(definition) = definition {
                definition.path = remap.get(definition.path);
                Self::remap_path_fields(definition.fields.as_mut(), remap);
                Self::remap_variant_path_fields(definition.variants.as_mut(), remap);
            }
        }
        for members in self.generic_instance_members.values_mut() {
            Self::remap_path_fields(&mut members.fields, remap);
            Self::remap_variant_path_fields(&mut members.variants, remap);
        }
        let previous = std::mem::take(&mut self.nominal_by_path);
        self.nominal_by_path = previous
            .into_iter()
            .map(|(path, nominal_id)| (remap.get(path), nominal_id))
            .collect();
        self.private_fields = std::mem::take(&mut self.private_fields)
            .into_iter()
            .map(|(path, mut owner)| {
                if let PrivateFieldOwner::Source(source) = &mut owner {
                    *source = remap.get(*source);
                }
                (remap.get(path), owner)
            })
            .collect();
        self.imported_field_sites = std::mem::take(&mut self.imported_field_sites)
            .into_iter()
            .map(|(path, site)| (remap.get(path), site))
            .collect();
    }

    fn remap_path_fields(fields: &mut [FieldDefinition], remap: &PathIdRemap) {
        for field in fields {
            field.name = remap.get(field.name);
        }
    }

    fn remap_variant_path_fields(variants: &mut [CustomVariantDefinition], remap: &PathIdRemap) {
        for variant in variants {
            Self::remap_path_fields(variant.payload.as_mut(), remap);
        }
    }
}
