//! Tests for AST template normalization at the HIR boundary.

use super::super::template_helpers::{
    FinalizedTemplateValue, TemplateValueFinalizationInputs, finalize_template_value,
};
use super::*;
use crate::compiler_frontend::ast::const_values::binding::{
    const_template_value_from_projection, project_const_template_value,
};
use crate::compiler_frontend::ast::const_values::store::ConstStringPiece;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstTemplateValue, ConstValuePayload, ConstValueStore, ConstValueStoreError,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstRecordState;
use crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::values::{
    FoldedValueMaterialiser, materialize_public_folded_value,
};
use crate::compiler_frontend::ast::templates::template::TemplateConstValueKind;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::tir::SlotOccurrenceId;
use crate::compiler_frontend::ast::templates::tir::TirExpressionOverlayId;
use crate::compiler_frontend::ast::templates::tir::refs::TemplateTirChildReference;
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIr, TemplateIrBuilder, TemplateIrNode, TemplateIrNodeKind, TemplateIrStore,
    TemplateIrSummary, TemplateLoopHeaderExpressionSites, TemplateSlotPlan, TemplateTirPhase,
    TemplateTirReference, TirView,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplatePreparationMode, TemplatePreparationOutcome, prepare_tir_view,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplateViewContext, TirExpressionOverlay, TirSlotResolution, TirSlotResolutionOverlay,
};
use crate::compiler_frontend::ast::templates::{
    OwnedRuntimeTemplateBody, OwnedRuntimeTemplateHandoff, OwnedRuntimeTemplateNode,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::{
    families::templates::{InvalidTemplateStructureCode, InvalidTemplateStructureView},
    test_support::compact_bag_for_test,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, OwnedFoldedStringPiece, PublicConstTemplatePiece, PublicFoldedValue,
};
use crate::compiler_frontend::module_compilation::DEFAULT_TEMPLATE_CONST_LOOP_ITERATIONS;
use crate::compiler_frontend::paths::module_resources::{ModuleResourceTable, ResourceId};
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
};
use crate::compiler_frontend::value_mode::ValueMode;
use std::path::Path;

/// Consumer-local materializer used to verify that projected const-template values import through
/// the live folded-value path and keep their structural pieces intact.
struct ConstTemplateProjectionMaterializer {
    type_environment: TypeEnvironment,
    module_resources: ModuleResourceTable,
    path_fork: PathInternerFork,
}
impl ConstTemplateProjectionMaterializer {
    fn new() -> Self {
        Self {
            type_environment: TypeEnvironment::new(),
            module_resources: ModuleResourceTable::new(),
            path_fork: PathInternerFork::empty(),
        }
    }
}
impl FoldedValueMaterialiser for ConstTemplateProjectionMaterializer {
    fn path_fork(&mut self) -> &mut PathInternerFork {
        &mut self.path_fork
    }
    fn intern_resource_origin(
        &mut self,
        origin: &StableResourceOriginId,
        span: Option<SourceSpan>,
    ) -> Result<ResourceId, InfrastructureFailure> {
        Ok(self.module_resources.intern_origin(origin.clone(), span))
    }

    fn intern_canonical_type(
        &mut self,
        _identity: &crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity,
        _string_table: &mut StringTable,
    ) -> Result<crate::compiler_frontend::datatypes::ids::TypeId, ConstValueStoreError> {
        Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "const-template structural-string test materializer does not intern canonical types",
        )
        .into())
    }

    fn type_environment(&self) -> &TypeEnvironment {
        &self.type_environment
    }
}
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::ast_counters::{
    reset_ast_counters, test_read_ast_counter,
};
use std::cell::RefCell;
use std::rc::Rc;

fn finalized_folded(value: FinalizedTemplateValue) -> StringId {
    // This helper owns text-only assertions; provenance is covered by the focused fold tests.
    let FinalizedTemplateValue::Folded(Some(ConstStringValue::Text(value)), _) = value else {
        panic!("test expected a folded text finalization value");
    };
    value
}

/// Constructs a `Template` directly from a real module-local TIR reference.
fn template_with_reference(reference: TemplateTirReference, span: Option<SourceSpan>) -> Template {
    Template {
        tir_reference: reference,
        span,
        body_only_directive_span: None,
    }
}

/// Builds a `Template` carrying a registered TIR root with a single text node,
/// matching the production shape parser-created const text templates carry
/// before finalization normalizes their enclosing payload.
fn registered_text_template(
    text: crate::compiler_frontend::symbols::string_interning::StringId,
    context: TemplateViewContext,
    template_ir_store: &Rc<RefCell<TemplateIrStore>>,
    string_table: &StringTable,
) -> Template {
    let byte_len = string_table.resolve(text).len();
    let template_id = {
        let mut store = template_ir_store.borrow_mut();
        let mut builder = TemplateIrBuilder::new(&mut store);
        let text_node = builder.push_text_node(text, byte_len, TemplateSegmentOrigin::Body, None);
        let root = builder.push_sequence_node(vec![text_node], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    template_with_reference(
        TemplateTirReference {
            root: template_id,
            phase: TemplateTirPhase::Composed,
            context,
        },
        None,
    )
}

#[path = "normalize_ast_finalization_tests.rs"]
mod normalize_ast_finalization_tests;

#[path = "normalize_ast_runtime_tests.rs"]
mod normalize_ast_runtime_tests;

#[path = "normalize_ast_synchronize_tests.rs"]
mod normalize_ast_synchronize_tests;

#[path = "normalize_ast_slot_tests.rs"]
mod normalize_ast_slot_tests;
