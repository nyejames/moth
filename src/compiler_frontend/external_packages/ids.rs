//! Stable identifiers for external symbols across all compiler stages and backends.
//!
//! WHAT: defines the ID types that represent external functions, types, constants, packages,
//! and call targets in HIR and backend lowering. These IDs must remain stable across frontend,
//! analysis, and backend passes.
//! WHY: backends and the borrow checker need to reference external symbols without
//! repeating package-scoped name resolution.

use std::sync::Arc;

use crate::compiler_frontend::builtins::ByteOrder;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, OriginFunctionId,
    StablePackageIdentity,
};

use super::{
    ExternalNumericContract, ExternalSuspension, ExternalSymbolPath, ScalarBindingContract,
};

pub const CORE_IO_PACKAGE_PATH: &str = "@core/io";
pub const IO_NAMESPACE_NAME: &str = "io";
pub const COLLECTION_GET_HOST_NAME: &str = "__moth_collection_get";
pub const COLLECTION_SET_HOST_NAME: &str = "__moth_collection_set";
pub const COLLECTION_PUSH_GROWABLE_HOST_NAME: &str = "__moth_collection_push_growable";
pub const COLLECTION_PUSH_FIXED_HOST_NAME: &str = "__moth_collection_push_fixed";
pub const COLLECTION_APPEND_PROVEN_HOST_NAME: &str = "__moth_collection_append_proven";
pub const COLLECTION_REMOVE_HOST_NAME: &str = "__moth_collection_remove";
pub const COLLECTION_LENGTH_HOST_NAME: &str = "__moth_collection_length";

/// Stable identifier for an external package within one build.
///
/// WHAT: replaces `&'static str` as the canonical package key so dynamic provider results
/// and built-in packages share the same identity model.
/// WHY: project-local JS imports and future providers need owned, stable identities that
/// are not constrained by compile-time string literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExternalPackageId(pub u32);

/// Stable identifier for an external function across all compiler stages and backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternalFunctionId {
    IoPrint,
    IoLine,
    IoDebug,
    IoWarn,
    IoError,
    IoTaskYield,
    IoInputNew,
    IoInputUpdate,
    IoInputClose,
    IoInputKeyDown,
    IoInputKeyPressed,
    IoInputKeyReleased,
    IoInputPointerX,
    IoInputPointerY,
    IoInputPointerDown,
    IoInputPointerPressed,
    IoInputPointerReleased,
    IoInputLastKeyPressed,
    IoInputLastKeyReleased,
    IoInputLastPointerPressed,
    IoInputLastPointerReleased,
    CollectionGet,
    CollectionSet,
    CollectionPushGrowable,
    CollectionPushFixed,
    /// Internal fixed construction only; no source member or host ABI exposes it.
    CollectionAppendProven,
    CollectionRemove,
    CollectionLength,
    CollectionByteGet(ByteOrder),
    CollectionByteSet(ByteOrder),
    CollectionBytePushGrowable(ByteOrder),
    CollectionBytePushFixed(ByteOrder),
    /// Registry-local ID for dynamically registered declarations and private scalar tuples.
    Synthetic(u32),
    /// One concrete member of a registered unary numeric family. Keep exact scales
    /// in the key without reserving hundreds of synthetic IDs per declaration.
    NumericInstance(NumericInstanceId),
    /// Exact module-local semantic instance with no registered physical implementation.
    UnmappedScalar(UnmappedScalarId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnmappedScalarId {
    pub(super) declaration: u32,
    pub(super) index: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NumericInstanceId {
    pub(super) declaration: u32,
    pub(super) scalar: NumericScalar,
}

impl NumericInstanceId {
    pub(crate) fn scalar(self) -> NumericScalar {
        self.scalar
    }
}

impl ExternalFunctionId {
    pub(crate) fn registry_id(self) -> Self {
        match self {
            Self::UnmappedScalar(id) => Self::Synthetic(id.declaration),
            Self::NumericInstance(id) => Self::Synthetic(id.declaration),
            id => id,
        }
    }
    /// Stable JS/helper-facing name for diagnostics and HIR display.
    pub fn name(&self) -> &'static str {
        match self {
            Self::IoPrint => "__moth_io_print",
            Self::IoLine => "__moth_io_line",
            Self::IoDebug => "__moth_io_debug",
            Self::IoWarn => "__moth_io_warn",
            Self::IoError => "__moth_io_error",
            Self::IoTaskYield => "__moth_io_task_yield",
            Self::IoInputNew => "__moth_io_input_new",
            Self::IoInputUpdate => "__moth_io_input_update",
            Self::IoInputClose => "__moth_io_input_close",
            Self::IoInputKeyDown => "__moth_io_input_key_down",
            Self::IoInputKeyPressed => "__moth_io_input_key_pressed",
            Self::IoInputKeyReleased => "__moth_io_input_key_released",
            Self::IoInputPointerX => "__moth_io_input_pointer_x",
            Self::IoInputPointerY => "__moth_io_input_pointer_y",
            Self::IoInputPointerDown => "__moth_io_input_pointer_down",
            Self::IoInputPointerPressed => "__moth_io_input_pointer_pressed",
            Self::IoInputPointerReleased => "__moth_io_input_pointer_released",
            Self::IoInputLastKeyPressed => "__moth_io_input_last_key_pressed",
            Self::IoInputLastKeyReleased => "__moth_io_input_last_key_released",
            Self::IoInputLastPointerPressed => "__moth_io_input_last_pointer_pressed",
            Self::IoInputLastPointerReleased => "__moth_io_input_last_pointer_released",
            Self::CollectionGet => COLLECTION_GET_HOST_NAME,
            Self::CollectionSet => COLLECTION_SET_HOST_NAME,
            Self::CollectionPushGrowable => COLLECTION_PUSH_GROWABLE_HOST_NAME,
            Self::CollectionPushFixed => COLLECTION_PUSH_FIXED_HOST_NAME,
            Self::CollectionAppendProven => COLLECTION_APPEND_PROVEN_HOST_NAME,
            Self::CollectionRemove => COLLECTION_REMOVE_HOST_NAME,
            Self::CollectionLength => COLLECTION_LENGTH_HOST_NAME,
            Self::CollectionByteGet(ByteOrder::Little) => "__moth_collection_get_le",
            Self::CollectionByteGet(ByteOrder::Big) => "__moth_collection_get_be",
            Self::CollectionByteSet(ByteOrder::Little) => "__moth_collection_set_le",
            Self::CollectionByteSet(ByteOrder::Big) => "__moth_collection_set_be",
            Self::CollectionBytePushGrowable(ByteOrder::Little) => {
                "__moth_collection_push_growable_le"
            }
            Self::CollectionBytePushGrowable(ByteOrder::Big) => {
                "__moth_collection_push_growable_be"
            }
            Self::CollectionBytePushFixed(ByteOrder::Little) => "__moth_collection_push_fixed_le",
            Self::CollectionBytePushFixed(ByteOrder::Big) => "__moth_collection_push_fixed_be",
            Self::Synthetic(_) | Self::UnmappedScalar(_) | Self::NumericInstance(_) => {
                "<synthetic>"
            }
        }
    }
}

/// Stable identifier for an external type across all compiler stages and backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExternalTypeId(pub u32);

/// Stable identifier for the `io.input.Input` opaque external handle type.
///
/// WHAT: names the single external type used by the core IO input surface so that
///       registry, frontend, HIR, and backend references use one constant value.
/// WHY: prevents raw `ExternalTypeId(...)` values from scattering across the codebase.
pub const IO_INPUT_EXTERNAL_TYPE_ID: ExternalTypeId = ExternalTypeId(1);

/// Stable identifier for an external constant across all compiler stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExternalConstantId(pub u32);

/// Unified identifier for an external symbol visible from a single file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternalSymbolId {
    Function(ExternalFunctionId),
    Type(ExternalTypeId),
    Constant(ExternalConstantId),
}

/// Stable declaration category for an external package symbol.
///
/// WHAT: identifies the namespace lane of a binding-backed symbol without retaining its
/// build-local `ExternalSymbolId`.
/// WHY: source-module interfaces re-export binding-backed symbols by owned package and symbol
/// path. They still need the declaration category so publication can validate the surface and
/// consumers can resolve the symbol through their own registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternalSymbolCategory {
    /// A direct re-export or frozen generic binding has no Moth body to summarise.
    /// Preserve its exact evidence in interface equality and require a match on rebinding.
    Function {
        numeric_contract: ExternalNumericContract,
        suspension: ExternalSuspension,
    },
    Type,
    Constant,
}

/// Canonical cross-build identity of one binding-backed package symbol.
///
/// WHAT: owns the stable package origin/path, structured package-local symbol path and
/// declaration category without retaining a registry-local symbol or package ID.
/// WHY: source interfaces and generated artefacts must resolve binding targets against an
/// independently constructed registry while rejecting a same-spelling package from another
/// origin.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CanonicalBindingSymbolIdentity {
    pub(crate) package: StablePackageIdentity,
    pub(crate) symbol_path: ExternalSymbolPath,
    pub(crate) category: ExternalSymbolCategory,
    pub(crate) scalar_contract: Option<Arc<ScalarBindingContract>>,
}

/// Semantic work identity for a selected tuple. A target adapter is a separate choice.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CanonicalScalarBindingInstanceIdentity {
    pub(super) declaration: Arc<CanonicalBindingSymbolIdentity>,
    pub(super) arguments: Arc<[NumericScalar]>,
}

/// Module-local identity of a callback parameter's contract or of a closure's effect on its
/// captures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CallbackContractId(pub u32);

/// Call target for a function invocation in HIR.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CallTarget {
    Local(FunctionId),
    CrossModule(OriginFunctionId),
    ModulePrivate(ModulePrivateExecutableIdentity),
    /// Keep the large stable key out of every call and Invoke's inline payload.
    Generated(Box<GeneratedFunctionIdentity>),
    External(ExternalFunctionId),
    /// A call to the callback passed as the first argument. For a contract in
    /// `HirModule::closure_effects`, the arguments are captures and nothing runs.
    Callback(CallbackContractId),
}
