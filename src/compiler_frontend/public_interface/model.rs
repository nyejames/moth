//! Semantic value types and phase types for the pre-HIR public-semantic handoff.
//!
//! WHAT: owns every `Public*` semantic leaf type, the declaration-centric record model, the
//! pre-HIR [`PublicInterfaceDraft`] aggregate and the completed [`LocalPublicInterface`] phase.
//! These types carry only owned stable values: no donor-local `TypeId`, `NominalTypeId`,
//! `GenericParameterId`, `TraitId`, `PathId` or `StringId` crosses this boundary.
//!
//! WHY: distinct draft and completed types separate pre-HIR declaration facts from concrete
//!      summaries produced after borrow validation. Local finalization creates the completed
//!      type once, and this module gives projection and finalization one vocabulary owner.

use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTraitIdentity, CanonicalTypeIdentity, ExportedGenericParameterIdentity,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::generic_parameters::GenericLimit;
use crate::compiler_frontend::execution_constraints::{
    ConstraintSet, ExecutionConstraint, RequiredConstraints,
};
use crate::compiler_frontend::external_packages::CanonicalBindingSymbolIdentity;
use crate::compiler_frontend::folded_template::PublicTemplateSites;
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor;
use crate::compiler_frontend::public_call_summary::{PublicCallParameterAccess, PublicCallSummary};
use crate::compiler_frontend::semantic_identity::{
    ExportBinding, OriginDeclarationId, OriginFunctionId, PublicExportRoute,
    StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

// ===========================================================================
//  Public semantic leaf vocabulary
// ===========================================================================

/// One parameter slot in a public function or receiver-method semantic record.
///
/// WHAT: a draft/public semantic leaf type that crosses the draft boundary inside
/// [`PublicFunctionSemantics`] and [`PublicReceiverMethodSemantics`]. `name` is the owned
/// authored parameter name, or `None` when the source signature omits it.
#[derive(Clone, Debug)]
pub(crate) struct PublicParameterTypeSlot {
    pub(crate) default_sites: crate::compiler_frontend::folded_value::FoldedSites,
    pub(crate) name: Option<String>,
    pub(crate) type_identity: CanonicalTypeIdentity,
    /// Source-level access selected by the resolved signature.
    ///
    /// WHAT: retains shared or mutable parameter access before HIR and borrow validation. This
    /// remains distinct from mutation and optional transfer.
    /// WHY: generic declarations have no base concrete summary, while every consumer still needs
    /// the declaration-stable access contract.
    pub(crate) access: PublicCallParameterAccess,
    /// The owned folded default value, or `None` when the parameter has no default.
    ///
    /// WHAT: retains the compile-time default expression as an owned backend-neutral
    /// [`PublicFoldedValue`]. Constant references are resolved and inlined by the
    /// established function-signature and struct-default owners before finalization;
    /// finalization normalizes template payloads and synchronizes emitted declarations
    /// into the retained root table and receiver catalog. The receiver parameter itself
    /// normally has no default and remains `None`.
    pub(crate) folded_default: Option<PublicFoldedValue>,
    /// What the callback parameter asks of the closures it receives.
    ///
    /// Present exactly when `type_identity` is a function type.
    pub(crate) callback: Option<Box<PublicCallbackContract>>,
}

// Default expression locations, like field locations, do not affect the signature.
impl PartialEq for PublicParameterTypeSlot {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.type_identity == other.type_identity
            && self.access == other.access
            && self.folded_default == other.folded_default
            && self.callback == other.callback
    }
}

impl Eq for PublicParameterTypeSlot {}

/// The parts of a callback parameter's contract that its function type doesn't carry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicCallbackContract {
    pub(crate) parameters: Vec<PublicParameterTypeSlot>,
    pub(crate) constraints: ConstraintSet,
}

impl PublicParameterTypeSlot {
    /// Visit this parameter's default and the default of every callback input inside it.
    pub(crate) fn visit_defaults(&self, visitor: &mut impl FnMut(&PublicFoldedValue)) {
        if let Some(default) = &self.folded_default {
            visitor(default);
        }
        if let Some(callback) = &self.callback {
            for input in &callback.parameters {
                input.visit_defaults(visitor);
            }
        }
    }

    /// Visit every type this parameter names, including the types inside its defaults.
    pub(crate) fn visit_type_identities(&self, visitor: &mut impl FnMut(&CanonicalTypeIdentity)) {
        self.type_identity.visit(visitor);
        self.visit_defaults(&mut |default| default.visit_type_identities(visitor));
    }
}

/// One return slot in a public function or receiver-method semantic record.
///
/// WHAT: a draft/public semantic leaf type that crosses the draft boundary inside
/// [`PublicFunctionSemantics`] and [`PublicReceiverMethodSemantics`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PublicReturnTypeSlot {
    pub(crate) type_identity: CanonicalTypeIdentity,
}

/// Whole return contract of one public function or receiver method.
///
/// WHAT: either the ordered success slots plus the independent error channel, as canonical
///       identities, or a declared Never contract with no slot identity at all.
/// WHY: canonical identities are not `TypeId`s, so this owner keeps its own local shape instead
///      of borrowing the frontend's `CallableReturnShape`. A Never contract must stay
///      distinguishable from an ordinary no-value contract across the public boundary; the enum
///      makes the difference part of interface equality and hashing.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PublicCallableReturnContract {
    Returns {
        success: Vec<PublicReturnTypeSlot>,
        error: Option<CanonicalTypeIdentity>,
    },
    Never,
}

/// One owner-local generic slot and its resolved V1 limit, independent of any reusable declaration.
#[derive(Clone, Debug)]
pub(crate) struct PublicGenericParameterSurface {
    pub(crate) identity: ExportedGenericParameterIdentity,
    pub(crate) limit: GenericLimit<CanonicalTraitIdentity>,
}

impl PublicGenericParameterSurface {
    fn semantic_limit(&self) -> GenericLimit<&CanonicalTraitIdentity> {
        match &self.limit {
            GenericLimit::Unrestricted => GenericLimit::Unrestricted,
            GenericLimit::Numeric(family) => GenericLimit::Numeric(*family),
            // The signature's canonical slots already encode its relationships. A direct input
            // and a named trait-limited parameter with the same relationship promise the same API.
            GenericLimit::Trait { identity, .. } => GenericLimit::Trait {
                identity,
                direct: false,
            },
        }
    }
}

impl PartialEq for PublicGenericParameterSurface {
    fn eq(&self, other: &Self) -> bool {
        self.identity == other.identity && self.semantic_limit() == other.semantic_limit()
    }
}

impl Eq for PublicGenericParameterSurface {}

impl Hash for PublicGenericParameterSurface {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.identity.hash(state);
        self.semantic_limit().hash(state);
    }
}

/// One common field or variant payload field in a public Custom Type.
#[derive(Clone, Debug)]
pub(crate) struct PublicFieldTypeSlot {
    pub(crate) private: bool,
    pub(crate) default_sites: crate::compiler_frontend::folded_value::FoldedSites,
    /// Diagnostic sites in the defining type's source domain, never part of its contract.
    pub(crate) binding_span: Option<SourceSpan>,
    pub(crate) name: String,
    pub(crate) type_identity: CanonicalTypeIdentity,
    /// The owned folded default value, or `None` when the field has no default.
    ///
    /// WHAT: retains the compile-time default expression as an owned backend-neutral
    /// [`PublicFoldedValue`]. Constant references are resolved and inlined by the
    /// established function-signature and struct-default owners before finalization;
    /// finalization normalizes template payloads and synchronizes emitted declarations
    /// into the retained root table and receiver catalog.
    pub(crate) folded_default: Option<PublicFoldedValue>,
}

impl PartialEq for PublicFieldTypeSlot {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.private == other.private
            && self.type_identity == other.type_identity
            && self.folded_default == other.folded_default
    }
}

impl Eq for PublicFieldTypeSlot {}

/// One variant in a public Custom Type semantic record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicChoiceVariantSurface {
    pub(crate) name: String,
    pub(crate) payload_fields: Vec<PublicFieldTypeSlot>,
}

// ===========================================================================
//  Trait surface value types
// ===========================================================================

/// Trait-local vocabulary for one type identity in a trait requirement signature.
///
/// WHAT: a trait requirement parameter or return type is either the trait self type
/// (`SelfType`), an ordinary projected canonical type (`Concrete`) or a callback. The self marker is
/// trait-local: it never enters the unscoped [`CanonicalTypeIdentity`] vocabulary, so an
/// unrelated local `TypeId` cannot be misclassified as trait self.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TraitSurfaceTypeIdentity {
    SelfType,
    Concrete(Box<CanonicalTypeIdentity>),
    /// A callback parameter, whose inputs and results may name the trait self.
    Callback(Box<PublicTraitCallback>),
}

/// The contract a trait requirement gives one callback parameter.
///
/// WHY: only the selected method invokes the callback, through its own slot, so the defaults of
///      the callback's inputs aren't part of the requirement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicTraitCallback {
    pub(crate) parameters: Vec<PublicTraitRequirementParameter>,
    pub(crate) return_contract: PublicTraitReturnContract,
    pub(crate) constraints: ConstraintSet,
}

/// Required receiver access for one trait method, stored separately from the self type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PublicTraitReceiverAccess {
    Immutable,
    Mutable,
}

/// One non-receiver parameter in a trait requirement surface.
///
/// `name` is the owned authored parameter name, or `None` when the source signature omits it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicTraitRequirementParameter {
    pub(crate) name: Option<String>,
    pub(crate) value_mode: ValueMode,
    pub(crate) type_identity: TraitSurfaceTypeIdentity,
}

/// Whole return contract of one trait requirement surface.
///
/// WHAT: either the ordered success identities plus the independent error identity, or a
///       declared Never contract. Trait `This` stays a separate
///       [`TraitSurfaceTypeIdentity`] variant inside the ordinary shape.
/// WHY: a trait-surface slot is not a `CanonicalTypeIdentity`, so the public trait layer keeps
///      its own local shape. A Never requirement carries no fake self or concrete identity, and
///      exact conformance matching must be able to tell it apart from an ordinary no-value
///      requirement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PublicTraitReturnContract {
    Returns {
        success: Vec<TraitSurfaceTypeIdentity>,
        error: Option<TraitSurfaceTypeIdentity>,
    },
    Never,
}

/// One named requirement in a trait surface, in authored order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicTraitRequirementSurface {
    pub(crate) name: String,
    pub(crate) kind: PublicTraitRequirementKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PublicTraitRequirementKind {
    Field(CanonicalTypeIdentity),
    Method(PublicTraitMethodRequirement),
}

/// A required method's canonical callable contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicTraitMethodRequirement {
    pub(crate) receiver_access: PublicTraitReceiverAccess,
    pub(crate) parameters: Vec<PublicTraitRequirementParameter>,
    pub(crate) return_contract: PublicTraitReturnContract,
    /// The guarantees every selected method must prove, from the trait and this requirement.
    pub(crate) constraints: ConstraintSet,
}

// ===========================================================================
//  Declaration-centric record value types
// ===========================================================================

/// The closed semantic category for one public declaration record.
///
/// WHAT: a distinct variant per directly-defined public declaration category. Each variant
/// carries only the semantic facts available for that declaration; folded constant
/// values are owned by the constant variant. The free-function variant carries an explicit
/// callable category that distinguishes directly-defined concrete-local functions from
/// generic-template declarations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PublicDeclarationSemantics {
    Function(PublicFunctionSemantics),
    Custom(PublicCustomSemantics),
    TransparentAlias(PublicAliasSemantics),
    Constant(PublicConstantSemantics),
    Trait(PublicTraitSemantics),
}

/// The explicit generic-template descriptor for one exported generic free function or generic
/// receiver method.
///
/// Owns the ordered canonical parameter identities and limits needed for generic inference,
/// plus selected symbolic guarantee dependencies.
/// It is present only on generic free-function and generic receiver-method
/// records: a non-generic callable carries no descriptor. The enclosing
/// [`PublicDeclarationRecord`] remains the stable declaration-origin owner and the enclosing
/// callable semantics ([`PublicFunctionSemantics`] or [`PublicReceiverMethodSemantics`]) remain
/// the canonical parameter and return contract owner, so the descriptor does not duplicate
/// origin or signature types. Diagnostic sites retain their original source domain. No raw tokens
/// or donor-local semantic handles enter this descriptor.
///
/// WHY: consumer-visible generic identity is separate from the declaring module's retained
///      template body and compilation context. This descriptor carries the consumer-visible
///      contract; compiler metadata retains the body artefact and materialisation context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicGenericTemplateDescriptor {
    pub(crate) generic_parameters: Vec<PublicGenericParameterSurface>,
    pub(crate) symbolic_guarantee_dependencies: Arc<[PublicSymbolicGuaranteeDependency]>,
}

/// A selected symbolic call that cannot prove one guarantee when this slot is forwarded.
/// The witness may come from a private helper; this does not expose that helper or its trait.
#[derive(Clone, Debug)]
pub(crate) struct PublicSymbolicGuaranteeDependency {
    pub(crate) parameter: usize,
    pub(crate) constraint: ExecutionConstraint,
    pub(crate) witness: Arc<PublicSymbolicGuaranteeWitness>,
}

impl PartialEq for PublicSymbolicGuaranteeDependency {
    fn eq(&self, other: &Self) -> bool {
        self.parameter == other.parameter && self.constraint == other.constraint
    }
}

impl Eq for PublicSymbolicGuaranteeDependency {}

#[derive(Debug)]
pub(crate) struct PublicSymbolicGuaranteeWitness {
    pub(crate) trait_name: Box<str>,
    pub(crate) method_name: Box<str>,
    pub(crate) call: PublicSymbolicGuaranteeSite,
    pub(crate) requirement: Option<PublicSymbolicGuaranteeSite>,
}

#[derive(Debug)]
pub(crate) struct PublicSymbolicGuaranteeSite {
    pub(crate) span: SourceSpan,
    pub(crate) package: Arc<StablePackageIdentity>,
}

/// The explicit callable category for one exported free function.
///
/// WHAT: distinguishes a directly-defined concrete-local callable, which receives exactly one
/// concrete summary after borrow validation, from a generic-template declaration, which is a
/// consumer-visible contract whose generated concrete summaries belong to sidecars. The
/// generic-template variant carries the stable generic parameter identities and bounds a
/// cross-module consumer needs for inference, so a malformed concrete/declaration combination
/// is unrepresentable: a concrete-local function cannot carry a descriptor and a generic
/// declaration cannot be paired with a concrete summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PublicFunctionCategory {
    /// A directly defined non-generic free function. Receives exactly one concrete summary after
    /// borrow validation, retained in [`LocalPublicInterface::concrete_call_summaries`].
    ConcreteLocal,
    /// A generic-template declaration. Never receives a base concrete summary; generated summaries
    /// remain sidecar-owned.
    GenericTemplate(PublicGenericTemplateDescriptor),
}

/// The semantic facts for one exported free function: callable category, parameter types and
/// return contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicFunctionSemantics {
    /// The callable category: concrete-local or generic-template. Concrete-local callables
    /// receive exactly one summary after borrow validation; generic declarations do not.
    pub(crate) category: PublicFunctionCategory,
    /// Whether every call is required compile-time evaluation.
    pub(crate) evaluation: CallableEvaluation,
    pub(crate) parameters: Vec<PublicParameterTypeSlot>,
    pub(crate) return_contract: PublicCallableReturnContract,
    /// The guarantees the function's own head states.
    pub(crate) constraints: ConstraintSet,
}

/// The explicit callable category for one exported receiver method.
///
/// WHAT: distinguishes a directly defined non-generic method, whose runtime body receives exactly
/// one concrete summary after borrow validation, from a generic-template receiver method, which
/// is a declaration contract whose generated concrete summaries belong to sidecars. The generic
/// variant carries the method's own generic parameter surfaces and bounds, as a generic free
/// function's descriptor does.
///
/// WHY: the enclosing nominal's generic parameters carry no method bounds, so a cross-module
/// consumer could not check the method's bounds or select its generated evidence from the
/// nominal alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PublicReceiverMethodCategory {
    /// A directly defined non-generic receiver method. Only runtime methods have a borrow summary.
    ConcreteLocal,
    /// A generic-template receiver method. Never receives a base concrete summary.
    GenericTemplate(PublicGenericTemplateDescriptor),
}

/// The semantic facts for one exported receiver method, attached to its owning struct or choice
/// declaration record. The receiver origin is the parent record's origin and is not repeated here.
#[derive(Clone, Debug)]
pub(crate) struct PublicReceiverMethodSemantics {
    pub(crate) method_origin: OriginFunctionId,
    /// Diagnostic-only source site in `method_origin`'s package, never the importing package.
    pub(crate) declaration_span: Option<SourceSpan>,
    /// The callable category: concrete-local or generic-template.
    pub(crate) category: PublicReceiverMethodCategory,
    pub(crate) evaluation: CallableEvaluation,
    pub(crate) parameters: Vec<PublicParameterTypeSlot>,
    pub(crate) return_contract: PublicCallableReturnContract,
    /// Only the method's declared guarantees. A consumer checks its own requirements
    /// against this method's settled summary without changing the provider surface.
    pub(crate) constraints: ConstraintSet,
}

impl PartialEq for PublicReceiverMethodSemantics {
    fn eq(&self, other: &Self) -> bool {
        self.method_origin == other.method_origin
            && self.category == other.category
            && self.evaluation == other.evaluation
            && self.parameters == other.parameters
            && self.return_contract == other.return_contract
            && self.constraints == other.constraints
    }
}

impl Eq for PublicReceiverMethodSemantics {}

impl PublicReceiverMethodSemantics {
    /// Concrete runtime methods have both a local HIR body and a published borrow summary.
    pub(crate) fn has_concrete_runtime_body(&self) -> bool {
        self.evaluation.has_runtime_body()
            && matches!(self.category, PublicReceiverMethodCategory::ConcreteLocal)
    }
}

/// The semantic facts for one exported nominal Custom Type.
#[derive(Clone, Debug)]
pub(crate) struct PublicCustomSemantics {
    pub(crate) generic_parameters: Vec<PublicGenericParameterSurface>,
    pub(crate) fields: Vec<PublicFieldTypeSlot>,
    pub(crate) variants: Vec<PublicChoiceVariantSurface>,
    pub(crate) receiver_methods: Vec<PublicReceiverMethodSemantics>,
    /// Diagnostic provenance in the declaring package. Neither dispatch nor interface
    /// comparison sees the owner's unselected methods.
    pub(crate) unselected_method_sites: Box<[(Box<str>, SourceSpan)]>,
}

impl PartialEq for PublicCustomSemantics {
    fn eq(&self, other: &Self) -> bool {
        self.generic_parameters == other.generic_parameters
            && self.fields == other.fields
            && self.variants == other.variants
            && self.receiver_methods == other.receiver_methods
    }
}

impl Eq for PublicCustomSemantics {}

/// The semantic facts for one exported transparent alias: the resolved target type identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicAliasSemantics {
    pub(crate) target_type_identity: CanonicalTypeIdentity,
}

/// The semantic facts for one exported constant: the canonical type identity and the owned
/// fully folded value.
#[derive(Clone, Debug)]
pub(crate) struct PublicConstantSemantics {
    pub(crate) sites: crate::compiler_frontend::folded_value::FoldedSites,
    pub(crate) type_identity: CanonicalTypeIdentity,
    pub(crate) folded_value: PublicFoldedValue,
    /// Diagnostic sites of each template in `folded_value`, in import order. They do not change
    /// the semantic contract, so equality and fingerprints exclude them.
    pub(crate) template_sites: Vec<PublicTemplateSites>,
}

impl PartialEq for PublicConstantSemantics {
    fn eq(&self, other: &Self) -> bool {
        self.type_identity == other.type_identity && self.folded_value == other.folded_value
    }
}

impl Eq for PublicConstantSemantics {}

/// The ordered field and method requirements of one exported trait.
#[derive(Clone, Debug)]
pub(crate) struct PublicTraitSemantics {
    pub(crate) requirements: Vec<PublicTraitRequirementSurface>,
    /// Diagnostic-only side table in requirement order, in the defining trait's package.
    pub(crate) requirement_sites: Box<[PublicTraitRequirementSites]>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PublicTraitRequirementSites {
    pub(crate) span: Option<SourceSpan>,
    pub(crate) constraints: RequiredConstraints,
}

impl PartialEq for PublicTraitSemantics {
    fn eq(&self, other: &Self) -> bool {
        self.requirements == other.requirements
    }
}

impl Eq for PublicTraitSemantics {}

impl PublicTraitSemantics {
    /// Visit every concrete canonical identity a trait requirement names, in authored order.
    ///
    /// WHAT: walks field types and method parameter and return identities, including those inside
    ///       a callback. It skips `Self`, which names no nominal.
    /// WHY: the interface closure retains these identities and consumer nominal projection must
    ///      declare the nominals they name, so both read the trait surface through this one walk.
    pub(crate) fn visit_concrete_type_identities(
        &self,
        visitor: &mut impl FnMut(&CanonicalTypeIdentity),
    ) {
        for requirement in &self.requirements {
            match &requirement.kind {
                PublicTraitRequirementKind::Field(identity) => visitor(identity),
                PublicTraitRequirementKind::Method(method) => {
                    visit_trait_callable_identities(
                        &method.parameters,
                        &method.return_contract,
                        visitor,
                    );
                }
            }
        }
    }
}

fn visit_trait_callable_identities(
    parameters: &[PublicTraitRequirementParameter],
    return_contract: &PublicTraitReturnContract,
    visitor: &mut impl FnMut(&CanonicalTypeIdentity),
) {
    let (success, error) = match return_contract {
        PublicTraitReturnContract::Returns { success, error } => {
            (success.as_slice(), error.as_ref())
        }
        PublicTraitReturnContract::Never => (&[][..], None),
    };
    for identity in parameters
        .iter()
        .map(|parameter| &parameter.type_identity)
        .chain(success)
        .chain(error)
    {
        match identity {
            TraitSurfaceTypeIdentity::Concrete(identity) => visitor(identity),
            TraitSurfaceTypeIdentity::Callback(callback) => visit_trait_callable_identities(
                &callback.parameters,
                &callback.return_contract,
                visitor,
            ),
            TraitSurfaceTypeIdentity::SelfType => {}
        }
    }
}

/// One declaration-centric record in the public interface draft.
///
/// WHAT: carries exactly one stable [`OriginDeclarationId`], the aggregate
/// [`SyntheticInterfaceProvenance`] of all public semantic values owned by that declaration and
/// its closed [`PublicDeclarationSemantics`]. The builder produces one record per stable origin in
/// deterministic export-binding order, with receiver methods attached to their owning struct or
/// choice record. Closure sorts the completed interface by declaration origin.
///
/// Empty provenance means the declaration is portable. Provenance is a separate semantic fact from
/// declaration/source identity: it is cloned unchanged when an imported declaration record is
/// retained through interface closure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicDeclarationRecord {
    pub(crate) origin: OriginDeclarationId,
    pub(crate) synthetic_interface_provenance: SyntheticInterfaceProvenance,
    pub(crate) semantics: PublicDeclarationSemantics,
}

/// The one aggregate pre-HIR public-semantic handoff for one compiled module.
///
/// WHAT: owns the owning [`StableModuleOriginIdentity`] (even when the module exports nothing),
/// the deterministic [`ExportBinding`] values distinct from declaration records, one
/// [`PublicDeclarationRecord`] per stable [`OriginDeclarationId`]. It carries only owned
/// stable values: no donor-local `TypeId`, `NominalTypeId`, `GenericParameterId`,
/// `TraitId`, `PathId` or `StringId` crosses this boundary.
///
/// The draft is not the final `PublicSemanticInterface`. Generic template bodies live in compiler
/// metadata, and cross-module call lowering belongs to executable compilation. Exported-name
/// diagnostic spans and donor-owned re-export origins are retained here.
/// Each constant declaration record owns its folded value. Concrete callable borrow summaries
/// never enter the draft: [`finalize_after_borrow_validation_with_allowed_origins`](Self::finalize_after_borrow_validation_with_allowed_origins)
/// consumes the draft and returns the completed [`LocalPublicInterface`] phase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicInterfaceDraft {
    pub(crate) module_origin: StableModuleOriginIdentity,
    pub(crate) export_bindings: Vec<ExportBinding>,
    pub(crate) export_diagnostic_provenance: Vec<PublicExportDiagnosticProvenance>,
    pub(crate) binding_exports: Vec<PublicBindingExport>,
    pub(crate) declarations: Vec<PublicDeclarationRecord>,
}

/// One binding-backed symbol re-exported by a source module.
///
/// WHAT: owns the public route and source-facing public name plus the canonical binding package
/// identity, structured symbol path and declaration category including callable evidence.
/// WHY: build-local `ExternalSymbolId` values cannot cross a source-module interface. A consumer
/// resolves this stable identity through the binding package registry supplied to its own build.
/// The route is part of the published surface and therefore participates in interface equality.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicBindingExport {
    pub(crate) exporting_module: StableModuleOriginIdentity,
    pub(crate) route: PublicExportRoute,
    pub(crate) public_name: String,
    pub(crate) target: CanonicalBindingSymbolIdentity,
}

/// Exact source span retained for diagnostics on a completed provider interface.
///
/// Authored declaration spans retain their original [`SourceSpan`] source identity and byte range;
/// synthetic/generated declarations use `None`. Semantic identity remains independent from this
/// diagnostic metadata, while consumers can attach the span directly to collision diagnostics.
/// The route keys provenance by the same published identity as its export binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicExportDiagnosticProvenance {
    pub(crate) route: PublicExportRoute,
    pub(crate) public_name: String,
    pub(crate) span: Option<SourceSpan>,
}

/// One completed concrete-local summary record, retained in stable-origin order.
///
/// WHAT: pairs a stable [`OriginFunctionId`] with its complete [`PublicCallSummary`] after borrow
/// validation. Only concrete-local callables receive a record; generic-template declarations never
/// do. The records are contiguous and ordered by stable origin so the completed phase stores no
/// durable hash map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConcreteCallSummaryRecord {
    pub(crate) origin: OriginFunctionId,
    pub(crate) summary: PublicCallSummary,
}

/// The completed direct public interface for one compiled module.
///
/// WHAT: owns the pre-HIR [`PublicInterfaceDraft`] plus the deterministic concrete-local summary
/// records produced after borrow validation. It is the sole completed direct-interface handoff
/// for one compiled module. The summary records are contiguous and
/// ordered by stable origin; construction may use transient lookup maps or sets, but none survive
/// past this boundary.
///
/// WHY: separating the pre-HIR draft from the completed phase removes same-type temporal mutation:
/// the draft is built before borrow validation and carries only direct declaration facts, while
/// this type is produced exactly once by [`PublicInterfaceDraft::finalize_after_borrow_validation_with_allowed_origins`]
/// and carries exactly one summary record per concrete-local callable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalPublicInterface {
    pub(crate) draft: PublicInterfaceDraft,
    /// Exactly one record per concrete-local public callable, in stable-origin order. Generic
    /// declarations and private callables never appear here.
    pub(crate) concrete_call_summaries: Vec<ConcreteCallSummaryRecord>,
    pub(crate) ordered_call_descriptors: Vec<OrderedCallDescriptorRecord>,
}

/// Immutable semantic surface published to modules in later graph waves.
///
/// WHAT: owns the stable export bindings, declaration records and concrete
/// callable summaries that a consumer may observe. Construction consumes the completed local
/// interface so an incomplete pre-borrow draft cannot enter the provider store.
/// WHY: graph scheduling needs a phase-distinct success value. Keeping provider lookup on this
/// closed owned surface prevents consumers from opening provider headers, AST, HIR or local type
/// environments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicSemanticInterface {
    pub(crate) module_origin: StableModuleOriginIdentity,
    pub(crate) export_bindings: Vec<ExportBinding>,
    pub(crate) export_diagnostic_provenance: Vec<PublicExportDiagnosticProvenance>,
    pub(crate) binding_exports: Vec<PublicBindingExport>,
    /// Sorted by declaration origin; `declaration` uses binary search.
    pub(crate) declarations: Vec<PublicDeclarationRecord>,
    /// Sorted by callable origin.
    pub(crate) concrete_call_summaries: Vec<ConcreteCallSummaryRecord>,
    /// Qualified-only structural publications, sorted by callable origin for binary search.
    pub(crate) ordered_call_descriptors: Vec<OrderedCallDescriptorRecord>,
}

pub(crate) type OrderedCallDescriptorRecord = (OriginFunctionId, Arc<OrderedDescriptor>);

impl PublicSemanticInterface {
    pub(crate) fn ordered_call_descriptor(
        &self,
        origin: &OriginFunctionId,
    ) -> Option<&Arc<OrderedDescriptor>> {
        self.ordered_call_descriptors
            .binary_search_by(|(key, _)| key.cmp(origin))
            .ok()
            .map(|index| &self.ordered_call_descriptors[index].1)
    }

    pub(crate) fn declaration(
        &self,
        origin: &OriginDeclarationId,
    ) -> Option<&PublicDeclarationRecord> {
        self.declarations
            .binary_search_by(|declaration| declaration.origin.cmp(origin))
            .ok()
            .map(|index| &self.declarations[index])
    }
}
