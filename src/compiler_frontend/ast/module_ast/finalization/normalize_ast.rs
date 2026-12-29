//! Normalizes ID-backed AST roots before HIR consumption.
//!
//! Templates fold into constant content or materialize neutral runtime handoffs from the exact
//! prepared TIR view. Changed rows promote through scratch; unchanged rows retain their IDs.
//! TIR overlays receive only committed IDs and remain readable until the final-reader barrier.

use super::finalizer::AstFinalizer;
use super::template_helpers::{
    FinalizedTemplateValue, TemplateValueFinalizationInputs, finalize_template_value,
};
use crate::compiler_frontend::ast::ast_nodes::{AstNode, Declaration, LoopBindings, NodeKind};
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValueId, ConstValuePayload, ConstValueStore, ConstValueStoreError,
};
use crate::compiler_frontend::ast::expressions::assertion_message_effects::{
    assert_message_escape_diagnostic, assertion_condition_is_statically_true,
};
use crate::compiler_frontend::ast::expressions::expression::FallibleHandling;
use crate::compiler_frontend::ast::expressions::expression_rewrite::{
    promote_replacement, replacement_input, rewrite_expression_children, rewrite_place_indices,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, CompletedOperation, ExprId, ExpressionConstructionFailure,
    ExpressionOperationView, ExpressionView, OccurrenceFacts, OwnedCompletedExpressionInput,
    PlaceProjectionView,
};
use crate::compiler_frontend::ast::expressions::failure_classification::collect_expression_failure_facts;
use crate::compiler_frontend::ast::expressions::failure_facts::ImplicitFailureSource;
use crate::compiler_frontend::ast::module_ast::environment::ResolvedPublicTypeRootKind;
use crate::compiler_frontend::ast::module_ast::scope_context::ReceiverMethodEntry;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::statements::match_patterns::{MatchPattern, PatternValueKind};
use crate::compiler_frontend::ast::statements::value_production::types::ValueBlock;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::Template;
use crate::compiler_frontend::ast::templates::tir::{
    ExpressionSiteId, PreparedRuntimeHandoff, RuntimeTemplateReason, TemplateIrStore,
    TemplatePreparation, TemplatePreparationMode, TemplatePreparationOutcome, TemplateTirReference,
    TirView, collect_effective_tir_expression_overlay_payloads, finalized_tir_view_for_template,
    owned_runtime_handoff_for_prepared_view, replace_expression_overlay_entries,
};
use crate::compiler_frontend::compiler_errors::{InfrastructureErrors, InfrastructureFailure};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    names_declarations, templates,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticDraft, InvalidTemplateSlotReason, InvalidTemplateStructureReason,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::rc::Rc;

struct TemplateNormalizationContext<'strings> {
    template_const_loop_iteration_limit: usize,
    expression_builder: &'strings mut AstExpressionBuilder,
    const_values: &'strings mut ConstValueStore,
    string_table: &'strings mut StringTable,
    template_ir_store: Rc<RefCell<TemplateIrStore>>,
    external_package_registry: Option<&'strings ExternalPackageRegistry>,
    types: &'strings TypeEnvironment,
    module_resources:
        Option<Rc<RefCell<crate::compiler_frontend::paths::module_resources::ModuleResourceTable>>>,
    expression_pending: Vec<NormalizationFrame>,
    expression_results: Vec<(ExprId, ExprId)>,
}

enum NormalizationFrame {
    Visit(ExprId),
    Finish {
        expression: ExprId,
        child_count: usize,
    },
}

impl AstFinalizer<'_, '_> {
    /// Normalizes all templates in the AST for HIR consumption.
    ///
    /// WHAT: Traverses all AST nodes and normalizes embedded templates by
    /// folding constants and materializing runtime handoffs.
    ///
    /// WHY: Ensures HIR receives semantically complete templates without
    /// needing to understand template composition or folding rules.
    pub(super) fn normalize_ast_templates_for_hir(
        &mut self,
        ast: &mut [AstNode],
        string_table: &mut StringTable,
    ) -> Result<(), TemplateNormalizationError> {
        let mut normalization_context = TemplateNormalizationContext {
            template_const_loop_iteration_limit: self.context.template_const_loop_iteration_limit,
            string_table,
            expression_builder: &mut self.context.expression_builder,
            const_values: &mut self.context.const_values,
            template_ir_store: Rc::clone(&self.context.template_ir_store),
            external_package_registry: Some(self.context.external_package_registry.as_ref()),
            types: &self.environment.type_environment,
            module_resources: self
                .context
                .file_value_resolution
                .as_ref()
                .map(|services| Rc::clone(&services.module_resources)),
            expression_pending: Vec::new(),
            expression_results: Vec::new(),
        };
        for node in ast {
            normalize_ast_node_templates(node, &mut normalization_context)?;
        }

        Ok(())
    }

    /// Joins once-normalized emitted declarations into retained public roots.
    ///
    /// Defaults already name folded constant content. Generic declarations therefore need
    /// authoritative declaration-identity checks here, not a second fold.
    pub(super) fn synchronize_normalized_public_defaults(
        &mut self,
        emitted_ast: &[AstNode],
    ) -> Result<(), TemplateNormalizationError> {
        let EmittedDeclarationDefaults {
            function_signatures_by_path: normalized_function_signatures_by_path,
            struct_fields_by_path: normalized_struct_fields_by_path,
        } = collect_emitted_declaration_defaults(emitted_ast)?;

        let generic_function_templates_by_path =
            &self.environment.lookups.generic_function_templates_by_path;
        let type_environment = &self.environment.type_environment;

        // Ordinary emitted declarations provide the one normalized root copy. Generic
        // declarations retain canonical default handles from their declaration boundary.
        let mut root_table = std::mem::take(&mut self.environment.resolved_public_type_roots);
        for root in &mut root_table.roots {
            match &mut root.kind {
                ResolvedPublicTypeRootKind::Function {
                    signature,
                    generic_parameter_list_id,
                    evaluation,
                } => {
                    if let Some(root_generic_parameter_list_id) = generic_parameter_list_id.as_ref()
                    {
                        // Generic free function: must have no emitted node.
                        if normalized_function_signatures_by_path.contains_key(&root.path) {
                            return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                                "public default synchronization: a generic free-function root at {:?} has an emitted declaration node; generic functions must not emit an ordinary declaration",
                                root.path
                            ))
                            .into());
                        }
                        let template = generic_function_templates_by_path
                            .get(&root.path)
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                                    "public default synchronization: a generic free-function root at {:?} has no retained generic-template metadata; every generic function must carry its source file",
                                    root.path
                                ))
                            })?;
                        if template.generic_parameter_list_id != *root_generic_parameter_list_id {
                            return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                                "public default synchronization: a generic free-function root at {:?} has a generic-parameter-list mismatch: root GenericParameterListId({}) vs retained template GenericParameterListId({})",
                                root.path,
                                root_generic_parameter_list_id.0,
                                template.generic_parameter_list_id.0
                            ))
                            .into());
                        }
                    } else if *evaluation == CallableEvaluation::Const {
                        // Const functions have no runtime declaration node. Their signature was
                        // resolved and published before body preparation, so there is nothing to
                        // synchronize from runtime emission.
                        if normalized_function_signatures_by_path.contains_key(&root.path) {
                            return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                                "public default synchronization: a const free-function root at {:?} has a runtime declaration node; const functions must not emit runtime bodies",
                                root.path
                            ))
                            .into());
                        }
                    } else {
                        // Non-generic free function: must have exactly one emitted signature.
                        let normalized = normalized_function_signatures_by_path
                            .get(&root.path)
                            .copied()
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                                    "public default synchronization: a non-generic free-function root at {:?} has no emitted declaration node; only generic functions may omit an emitted node",
                                    root.path
                                ))
                            })?;
                        *signature = normalized.clone();
                    }
                }
                ResolvedPublicTypeRootKind::Custom { type_id } => {
                    let definition = type_environment.get(*type_id).ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                            "public default synchronization: a struct root at {:?} references TypeId({}) which has no type definition in the type environment",
                            root.path,
                            type_id.0
                        ))
                    })?;
                    let struct_definition = match definition {
                        TypeDefinition::Custom(definition) if definition.has_variants() => continue,
                        TypeDefinition::Custom(definition) => definition,
                        _ => {
                            return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                                "public default synchronization: a struct root at {:?} references TypeId({}) which is not a struct definition",
                                root.path,
                                type_id.0
                            ))
                            .into());
                        }
                    };
                    if struct_definition.generic_parameters.is_some() {
                        // Generic struct: must have no emitted node.
                        if normalized_struct_fields_by_path.contains_key(&root.path) {
                            return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                                "public default synchronization: a generic struct root at {:?} (TypeId({})) has an emitted declaration node; generic structs must not emit an ordinary declaration",
                                root.path,
                                type_id.0
                            ))
                            .into());
                        }
                    } else {
                        // Non-generic struct: must have exactly one emitted declaration.
                        let _normalized = normalized_struct_fields_by_path
                            .get(&root.path)
                            .copied()
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                                    "public default synchronization: a non-generic struct root at {:?} (TypeId({})) has no emitted declaration node; only generic structs may omit an emitted node",
                                    root.path,
                                    type_id.0
                                ))
                            })?;
                        // Strict completion already published folded defaults in the shared field table.
                    }
                }
                _ => {}
            }
        }

        // Collect the root receiver path set once: a duplicate is an internal invariant
        // violation, and the set classifies catalog signatures that join no root entry.
        let root_receiver_paths = unique_root_receiver_paths(&root_table.receiver_methods)?;

        // Imported, const and generic signatures retain the defaults folded at their
        // declaration boundary. Local const and generic declarations also own no runtime node.
        let uses_retained_defaults =
            |entry: &ReceiverMethodEntry| -> Result<bool, InfrastructureFailure> {
                let path = entry.function_path;
                if entry.imported_origin.is_some()
                    || self
                        .environment
                        .lookups
                        .imported_functions_by_local_path
                        .contains_key(&path)
                {
                    return Ok(true);
                }
                if entry.evaluation != CallableEvaluation::Const
                    && !generic_function_templates_by_path.contains_key(&path)
                {
                    return Ok(false);
                }
                if normalized_function_signatures_by_path.contains_key(&path) {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        format!(
                            "public default synchronization: a const or generic receiver method at {path:?} has an emitted runtime declaration"
                        ),
                    ));
                }
                Ok(true)
            };

        for entry in &mut root_table.receiver_methods {
            if !uses_retained_defaults(entry)? {
                let normalized = normalized_function_signatures_by_path
                    .get(&entry.function_path)
                    .copied()
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::AstConstruction, format!(
                            "public default synchronization: a concrete runtime receiver method at {:?} has no emitted declaration",
                            entry.function_path
                        ))
                    })?;
                entry.signature = normalized.clone();
            }
        }
        for entry in self
            .environment
            .lookups
            .receiver_methods
            .by_function_path
            .values()
        {
            if !root_receiver_paths.contains(&entry.function_path) {
                uses_retained_defaults(entry)?;
            }
        }

        self.environment.resolved_public_type_roots = root_table;

        Ok(())
    }
}

/// Borrowed normalized declaration facts indexed for the public-root synchronization join.
///
/// Retained roots copy normalized emitted signatures and fields.
struct EmittedDeclarationDefaults<'ast> {
    function_signatures_by_path: FxHashMap<PathId, &'ast FunctionSignature>,
    struct_fields_by_path: FxHashMap<PathId, &'ast [Declaration]>,
}

/// Collect normalized function signatures and struct fields from the once-normalized emitted
/// AST into total lookup maps keyed by declaration path.
///
/// WHY: a duplicate emitted path is an internal invariant violation, not a silent overwrite.
/// Extracting the collection makes that invariant independently testable and keeps the
/// synchronization orchestration focused on its joins.
fn collect_emitted_declaration_defaults(
    emitted_ast: &[AstNode],
) -> Result<EmittedDeclarationDefaults<'_>, InfrastructureFailure> {
    let mut normalized_function_signatures_by_path: FxHashMap<PathId, &FunctionSignature> =
        FxHashMap::default();
    let mut normalized_struct_fields_by_path: FxHashMap<PathId, &[Declaration]> =
        FxHashMap::default();

    for node in emitted_ast {
        if let NodeKind::Function(path, signature, _) = &node.kind {
            match normalized_function_signatures_by_path.entry(path.to_owned()) {
                std::collections::hash_map::Entry::Occupied(_) => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        format!(
                            "public default synchronization: duplicate emitted function declaration at path {:?}; the emitted AST must not contain two nodes with the same path",
                            path
                        ),
                    ));
                }
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(signature);
                }
            }
        } else if let NodeKind::StructDefinition(path, fields) = &node.kind {
            match normalized_struct_fields_by_path.entry(path.to_owned()) {
                std::collections::hash_map::Entry::Occupied(_) => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        format!(
                            "public default synchronization: duplicate emitted struct declaration at path {:?}; the emitted AST must not contain two nodes with the same path",
                            path
                        ),
                    ));
                }
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(fields.as_slice());
                }
            }
        }
    }

    Ok(EmittedDeclarationDefaults {
        function_signatures_by_path: normalized_function_signatures_by_path,
        struct_fields_by_path: normalized_struct_fields_by_path,
    })
}

/// Collect receiver-root paths, rejecting duplicates before joining normalized defaults.
///
/// The set also distinguishes private catalog entries from already-normalized roots.
fn unique_root_receiver_paths(
    receiver_methods: &[ReceiverMethodEntry],
) -> Result<FxHashSet<PathId>, InfrastructureFailure> {
    let mut seen_paths: FxHashSet<PathId> = FxHashSet::default();
    for entry in receiver_methods {
        if !seen_paths.insert(entry.function_path) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "public default synchronization: a root table receiver method at {:?} is duplicated; each root receiver method must join exactly one catalog entry",
                    entry.function_path
                ),
            ));
        }
    }
    Ok(seen_paths)
}

/// Normalizes templates in an AST node by routing to category-specific handlers.
///
/// WHAT: Dispatcher function that routes AST nodes to specialized normalization
/// functions based on node category (control flow, declarations, calls, etc.).
///
/// WHY: Keeps the main normalization logic organized by node category while
/// providing a single entry point for recursive traversal.
fn normalize_ast_node_templates(
    node: &mut AstNode,
    context: &mut TemplateNormalizationContext<'_>,
) -> Result<(), TemplateNormalizationError> {
    let mut place_result = Ok(());
    node.visit_place_ids_mut(&mut |place| {
        if place_result.is_err() {
            return;
        }
        place_result = (|| -> Result<(), TemplateNormalizationError> {
            let indices: Vec<_> = context
                .expression_builder
                .place(*place)?
                .projections()
                .filter_map(|projection| match projection {
                    PlaceProjectionView::Index { index, .. } => Some(index.id()),
                    PlaceProjectionView::Field { .. } => None,
                })
                .collect();
            let mut replacements = Vec::with_capacity(indices.len());
            for index in indices {
                let mut replacement = index;
                normalize_expression_templates(&mut replacement, context)?;
                replacements.push((index, replacement));
            }
            let replacements = context.expression_builder.own_slice(&replacements);
            *place = rewrite_place_indices(context.expression_builder, *place, replacements)?;
            Ok(())
        })();
    });
    place_result?;
    increment_ast_counter(AstCounter::TemplateNormalizationNodesVisited);

    match &mut node.kind {
        NodeKind::If(..)
        | NodeKind::Match { .. }
        | NodeKind::LexicalScope { .. }
        | NodeKind::RangeLoop { .. }
        | NodeKind::CollectionLoop { .. }
        | NodeKind::WhileLoop(_, _) => normalize_control_flow_templates(node, context),

        NodeKind::VariableDeclaration(_)
        | NodeKind::Assignment { .. }
        | NodeKind::StructDefinition(_, _) => normalize_declaration_templates(node, context),

        NodeKind::MultiBind { value, .. } | NodeKind::ExpressionStatement(value) => {
            normalize_expression_templates(value, context)
        }

        NodeKind::Function(_, _, body) | NodeKind::EntryStart(_, body) => {
            normalize_nodes(body, context)
        }

        NodeKind::Return(values) => normalize_expressions(values, context),

        NodeKind::ReturnError(value) => normalize_expression_templates(value, context),

        NodeKind::NeverCall(call) => {
            if let Some((receiver, _)) = &mut call.receiver {
                normalize_expression_templates(receiver, context)?;
            }
            for argument in &mut call.arguments {
                normalize_expression_templates(&mut argument.value, context)?;
            }
            Ok(())
        }

        // Runtime fragment push — normalize the template expression it carries.
        NodeKind::PushStartRuntimeFragment(expression) => {
            normalize_expression_templates(expression, context)
        }

        NodeKind::Assert { condition, message } => {
            normalize_expression_templates(condition, context)?;

            {
                let store = context.template_ir_store.borrow();
                if let Some(diagnostic) = assert_message_escape_diagnostic(
                    context.expression_builder.view(*message)?,
                    &store,
                    &*context.expression_builder,
                )? {
                    return Err(diagnostic.into());
                }
            }

            // The message still needs the ordinary AST normalization path so its nested
            // templates reach the finalized boundary and retain their frontend diagnostics.
            normalize_expression_templates(message, context)?;

            let store = context.template_ir_store.borrow();
            if let Some(diagnostic) = assert_message_escape_diagnostic(
                context.expression_builder.view(*message)?,
                &store,
                &*context.expression_builder,
            )? {
                return Err(diagnostic.into());
            }

            Ok(())
        }

        // Terminal nodes (no templates to normalize)
        NodeKind::Break | NodeKind::Continue => Ok(()),
        NodeKind::ThenValue(produced_values) => {
            for expression in &mut produced_values.expressions {
                normalize_expression_templates_with_context(
                    expression,
                    context,
                    HelperArtifactPolicy::RejectFinalHelperValue,
                )?;
            }
            Ok(())
        }
    }
}

/// Normalizes templates in control flow nodes (if, match, loops).
///
/// WHAT: Handles normalization for if statements, match expressions, and all
/// loop types (range, collection, while) by recursively normalizing conditions
/// and body statements.
///
/// WHY: Control flow nodes have similar structure (condition + body) and can
/// be handled together to avoid duplication.
fn normalize_control_flow_templates(
    node: &mut AstNode,
    context: &mut TemplateNormalizationContext<'_>,
) -> Result<(), TemplateNormalizationError> {
    match &mut node.kind {
        NodeKind::If(condition, then_body, else_body, _) => {
            normalize_expression_templates(condition, context)?;
            normalize_nodes(then_body, context)?;

            if let Some(else_body) = else_body {
                normalize_nodes(else_body, context)?;
            }

            Ok(())
        }

        NodeKind::Match {
            scrutinee,
            arms,
            default,
            exhaustiveness: _,
        } => {
            normalize_expression_templates(scrutinee, context)?;

            for arm in arms {
                if let Some(guard) = &mut arm.guard {
                    normalize_expression_templates(guard, context)?;
                }

                normalize_nodes(&mut arm.body, context)?;
            }

            if let Some(default_body) = default {
                normalize_nodes(default_body, context)?;
            }

            Ok(())
        }

        NodeKind::LexicalScope { body, .. } => normalize_nodes(body, context),

        NodeKind::RangeLoop {
            bindings,
            range,
            body,
        } => {
            normalize_loop_bindings(bindings, context)?;
            normalize_expression_templates(&mut range.start, context)?;
            normalize_expression_templates(&mut range.end, context)?;

            if let Some(step) = &mut range.step {
                normalize_expression_templates(step, context)?;
            }

            normalize_nodes(body, context)
        }

        NodeKind::CollectionLoop {
            bindings,
            iterable,
            step,
            body,
        } => {
            normalize_loop_bindings(bindings, context)?;
            normalize_expression_templates(iterable, context)?;
            if let Some(step) = step {
                normalize_expression_templates(step, context)?;
            }
            normalize_nodes(body, context)
        }

        NodeKind::WhileLoop(condition, body) => {
            normalize_expression_templates(condition, context)?;
            normalize_nodes(body, context)
        }

        _ => crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "normalize_control_flow_templates called with non-control-flow node"
        ),
    }
}

/// Normalizes templates in declaration and assignment nodes.
///
/// WHAT: handles variable declarations, assignments and struct definitions by normalising
/// value expressions and fields through the completed-expression walker.
///
/// WHY: Declaration nodes have similar structure (identifier + value) and can
/// be handled together to avoid duplication.
fn normalize_declaration_templates(
    node: &mut AstNode,
    context: &mut TemplateNormalizationContext<'_>,
) -> Result<(), TemplateNormalizationError> {
    match &mut node.kind {
        NodeKind::VariableDeclaration(declaration) => {
            let helper_policy = if is_stored_template_declaration(declaration, context.const_values)
            {
                HelperArtifactPolicy::AllowNestedHelperContent
            } else {
                HelperArtifactPolicy::RejectFinalHelperValue
            };
            if let Some(initializer) = declaration.value.initializer_mut() {
                normalize_expression_templates_with_context(initializer, context, helper_policy)?;
            }
            Ok(())
        }

        NodeKind::Assignment { value, .. } => normalize_expression_templates(value, context),

        NodeKind::StructDefinition(_, fields) => {
            for field in fields {
                if let Some(initializer) = field.value.initializer_mut() {
                    normalize_expression_templates_with_context(
                        initializer,
                        context,
                        HelperArtifactPolicy::AllowNestedHelperContent,
                    )?;
                }
            }
            Ok(())
        }

        _ => crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "normalize_declaration_templates called with non-declaration node"
        ),
    }
}

/// Normalizes templates in fallible handling constructs.
///
/// WHAT: Handles normalization for fallible handling by recursively normalizing handler bodies.
///
/// WHY: Fallible handlers can contain templates that must be normalized for HIR.
fn normalize_fallible_handling_templates(
    handling: &mut FallibleHandling,
    context: &mut TemplateNormalizationContext<'_>,
    _helper_artifact_policy: HelperArtifactPolicy,
) -> Result<(), TemplateNormalizationError> {
    match handling {
        FallibleHandling::Handler { body, .. } => normalize_nodes(body, context),
        FallibleHandling::Propagate => Ok(()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HelperArtifactPolicy {
    RejectFinalHelperValue,
    AllowNestedHelperContent,
}

fn normalize_nodes(
    nodes: &mut [AstNode],
    context: &mut TemplateNormalizationContext<'_>,
) -> Result<(), TemplateNormalizationError> {
    for node in nodes {
        normalize_ast_node_templates(node, context)?;
    }

    Ok(())
}

fn normalize_expressions(
    expressions: &mut [ExprId],
    context: &mut TemplateNormalizationContext<'_>,
) -> Result<(), TemplateNormalizationError> {
    for expression in expressions {
        normalize_expression_templates(expression, context)?;
    }

    Ok(())
}

fn normalize_loop_bindings(
    bindings: &mut LoopBindings,
    context: &mut TemplateNormalizationContext<'_>,
) -> Result<(), TemplateNormalizationError> {
    if let Some(item_binding) = &mut bindings.item
        && let Some(initializer) = item_binding.value.initializer_mut()
    {
        normalize_expression_templates(initializer, context)?;
    }

    if let Some(index_binding) = &mut bindings.index
        && let Some(initializer) = index_binding.value.initializer_mut()
    {
        normalize_expression_templates(initializer, context)?;
    }

    Ok(())
}

struct ArtifactDiscardScratch<'a> {
    path_fork: &'a PathInternerFork,
    string_table: &'a mut StringTable,
    stored_template_artifacts: FxHashMap<ConstValueId, InvalidTemplateStructureReason>,
    pending: Vec<ArtifactDiscardFrame>,
    results: Vec<(ExprId, ExprId)>,
    #[cfg(test)]
    visited_reads: Option<Vec<ExprId>>,
}

impl<'a> ArtifactDiscardScratch<'a> {
    fn new(
        constants: &ConstValueStore,
        path_fork: &'a PathInternerFork,
        string_table: &'a mut StringTable,
    ) -> Self {
        Self {
            path_fork,
            string_table,
            stored_template_artifacts: constants.stored_template_artifacts(),
            pending: Vec::new(),
            results: Vec::new(),
            #[cfg(test)]
            visited_reads: None,
        }
    }

    /// A surviving folded read needs ordinary values. An exact constant selection consumes
    /// the field without materialising its record, so the caller can skip traversing its base.
    fn validate_folded_read(
        &mut self,
        expression: ExpressionView<'_>,
        constants: &ConstValueStore,
    ) -> Result<bool, TemplateNormalizationError> {
        #[cfg(test)]
        if let Some(visited) = &mut self.visited_reads {
            visited.push(expression.id());
        }
        if self.stored_template_artifacts.is_empty() {
            return Ok(false);
        }
        let operation = expression.operation();
        let value = match operation {
            ExpressionOperationView::Constant(id) => Some(id),
            ExpressionOperationView::Reference(path) => constants.value_for_path(&path),
            ExpressionOperationView::Copy(place) => {
                let mut selected = constants.value_for_path(&place.metadata().root);
                for projection in place.projections() {
                    selected = match (selected, projection) {
                        (Some(id), PlaceProjectionView::Field { field, .. }) => {
                            constants.field_value(id, field, self.path_fork)
                        }
                        _ => None,
                    };
                }
                selected
            }
            ExpressionOperationView::FieldAccess { .. } => {
                constants.selected_const_record_field(expression, self.path_fork)
            }
            _ => None,
        };
        if let Some(value) = value {
            if self.stored_template_artifacts.contains_key(&value)
                && let Some(path) = self.unsupported_member_path(value, constants)
            {
                return Err(names_declarations::unsupported_runtime_member(
                    path,
                    expression.span(),
                )
                .into());
            }
            validate_executable_constant(
                value,
                expression.span(),
                &self.stored_template_artifacts,
            )?;
        }
        Ok(value.is_some() && matches!(operation, ExpressionOperationView::FieldAccess { .. }))
    }

    /// Follow only branches already classified as containing a non-executable helper.
    /// The stored graph is acyclic and child verdicts let this find one path without
    /// expanding shared subgraphs or inspecting unrelated siblings.
    fn unsupported_member_path(
        &mut self,
        mut value: ConstValueId,
        constants: &ConstValueStore,
    ) -> Option<StringId> {
        let mut names = Vec::new();
        while constants.stored_template_escape(value, false).is_none() {
            let (child, name) = match constants.payload(value)? {
                ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } => {
                    let field = fields
                        .iter()
                        .find(|field| self.stored_template_artifacts.contains_key(&field.value))?;
                    (field.value, self.path_fork.component(field.name))
                }
                ConstValuePayload::Collection(values) => (
                    *values
                        .iter()
                        .find(|id| self.stored_template_artifacts.contains_key(id))?,
                    None,
                ),
                ConstValuePayload::Map(entries) => {
                    let child = entries
                        .iter()
                        .flat_map(|entry| [entry.key, entry.value])
                        .find(|id| self.stored_template_artifacts.contains_key(id))?;
                    (child, None)
                }
                ConstValuePayload::Range { start, end } => {
                    let child = [*start, *end]
                        .into_iter()
                        .find(|id| self.stored_template_artifacts.contains_key(id))?;
                    (child, None)
                }
                ConstValuePayload::Coerced(child) | ConstValuePayload::OptionSome(child) => {
                    (*child, None)
                }
                _ => return None,
            };
            if let Some(name) = name {
                names.push(name);
            }
            value = child;
        }
        if names.is_empty() {
            return None;
        }
        let path = names
            .into_iter()
            .map(|name| self.string_table.resolve(name))
            .collect::<Vec<_>>()
            .join(".");
        Some(self.string_table.intern(&path))
    }
}

fn validate_executable_constant(
    value: ConstValueId,
    span: Option<SourceSpan>,
    artifacts: &FxHashMap<ConstValueId, InvalidTemplateStructureReason>,
) -> Result<(), TemplateNormalizationError> {
    if let Some(reason) = artifacts.get(&value) {
        return Err(templates::invalid_template_structure(*reason, span).into());
    }
    Ok(())
}

fn validate_executable_pattern(
    pattern: &MatchPattern,
    artifacts: &FxHashMap<ConstValueId, InvalidTemplateStructureReason>,
) -> Result<(), TemplateNormalizationError> {
    if let MatchPattern::Literal(value)
    | MatchPattern::OptionValue { value, .. }
    | MatchPattern::Relational { value, .. } = pattern
        && let PatternValueKind::Constant(id) = value.kind
    {
        validate_executable_constant(id, value.span, artifacts)?;
    }
    Ok(())
}

enum ArtifactDiscardFrame {
    Visit(ExprId),
    Finish {
        original: ExprId,
        child_count: usize,
    },
    FinishValueBlock {
        original: ExprId,
        block: Box<ValueBlock>,
        changed: bool,
        child_count: usize,
    },
}

fn is_stored_template_declaration(declaration: &Declaration, constants: &ConstValueStore) -> bool {
    constants
        .value_for_path(&declaration.id)
        .is_some_and(|value| constants.stored_template_escape(value, false).is_some())
}

fn retain_executable_nodes(
    nodes: &mut Vec<AstNode>,
    constants: &ConstValueStore,
    stored_template_artifacts: &FxHashMap<ConstValueId, InvalidTemplateStructureReason>,
) -> bool {
    if stored_template_artifacts.is_empty() {
        return false;
    }
    let original_len = nodes.len();
    nodes.retain(|node| {
        !matches!(
            &node.kind,
            NodeKind::VariableDeclaration(declaration)
                if constants.value_for_path(&declaration.id)
                    .is_some_and(|value| stored_template_artifacts.contains_key(&value))
        )
    });
    nodes.len() != original_len
}

/// Discards compile-time-only declarations and inactive assertion messages after validation.
///
/// Stored helpers may contribute to slot routing but remain in the constant store.
/// They and their containing constants keep their authored nodes until static selection and type
/// validation finish. The executable tree then rejects any surviving runtime read of them. An
/// inactive assertion message is replaced with the canonical typed `none` expression.
/// WHY: normalized authored messages must remain visible to the authoritative finalized-TIR and
///       TypeId validation pass. This AST-owned cleanup runs after that pass and before const
///       facts, HIR, generated requests, link facts, target facts, or backend work can observe
///       the completed AST.
pub(super) fn discard_nonexecutable_template_artifacts(
    ast: &mut Vec<AstNode>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    path_fork: &PathInternerFork,
    string_table: &mut StringTable,
) -> Result<(), TemplateNormalizationError> {
    let mut scratch = ArtifactDiscardScratch::new(const_values, path_fork, string_table);
    discard_nonexecutable_template_artifacts_in_nodes(
        ast,
        expression_builder,
        const_values,
        &mut scratch,
    )?;
    Ok(())
}

fn discard_nonexecutable_template_artifacts_in_nodes(
    ast: &mut Vec<AstNode>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    scratch: &mut ArtifactDiscardScratch<'_>,
) -> Result<bool, TemplateNormalizationError> {
    let mut changed =
        retain_executable_nodes(ast, const_values, &scratch.stored_template_artifacts);
    for node in ast {
        changed |= discard_statement_artifacts(
            node,
            expression_builder,
            const_values,
            &scratch.stored_template_artifacts,
        )?;
        if matches!(node.kind, NodeKind::StructDefinition(..)) {
            // Field defaults are instantiated at construction; the declaration is not a read.
            continue;
        }
        let mut result = Ok(());
        node.visit_expression_ids_mut(&mut |expression| {
            if result.is_ok() {
                let original = *expression;
                result = discard_nonexecutable_template_artifacts_in_expression(
                    expression,
                    expression_builder,
                    const_values,
                    scratch,
                );
                changed |= *expression != original;
            }
        });
        result?;
        let mut place_result = Ok(());
        node.visit_place_ids_mut(&mut |place| {
            if place_result.is_err() {
                return;
            }
            place_result = (|| -> Result<(), TemplateNormalizationError> {
                let indices: Vec<_> = expression_builder
                    .place(*place)?
                    .projections()
                    .filter_map(|projection| match projection {
                        PlaceProjectionView::Index { index, .. } => Some(index.id()),
                        PlaceProjectionView::Field { .. } => None,
                    })
                    .collect();
                let mut replacements = Vec::with_capacity(indices.len());
                for index in indices {
                    let mut replacement = index;
                    discard_nonexecutable_template_artifacts_in_expression(
                        &mut replacement,
                        expression_builder,
                        const_values,
                        scratch,
                    )?;
                    replacements.push((index, replacement));
                }
                let replacements = expression_builder.own_slice(&replacements);
                let replacement = rewrite_place_indices(expression_builder, *place, replacements)?;
                changed |= replacement != *place;
                *place = replacement;
                Ok(())
            })();
        });
        place_result?;
    }
    Ok(changed)
}

fn discard_statement_artifacts(
    node: &mut AstNode,
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    stored_template_artifacts: &FxHashMap<ConstValueId, InvalidTemplateStructureReason>,
) -> Result<bool, TemplateNormalizationError> {
    let mut changed = false;
    if let NodeKind::Assert { condition, message } = &mut node.kind
        && assertion_condition_is_statically_true(expressions.view(*condition)?, constants)
    {
        let original = *message;
        replace_inactive_assertion_message(message, expressions, constants)?;
        changed = *message != original;
    }
    let mut visit_body = |body: &mut Vec<AstNode>| -> Result<(), TemplateNormalizationError> {
        changed |= retain_executable_nodes(body, constants, stored_template_artifacts);
        for node in body {
            changed |= discard_statement_artifacts(
                node,
                expressions,
                constants,
                stored_template_artifacts,
            )?;
        }
        Ok(())
    };
    match &mut node.kind {
        NodeKind::Function(_, _, body)
        | NodeKind::EntryStart(_, body)
        | NodeKind::LexicalScope { body, .. }
        | NodeKind::RangeLoop { body, .. }
        | NodeKind::CollectionLoop { body, .. }
        | NodeKind::WhileLoop(_, body) => visit_body(body)?,
        NodeKind::If(_, then_body, else_body, _) => {
            visit_body(then_body)?;
            if let Some(body) = else_body {
                visit_body(body)?;
            }
        }
        NodeKind::Match { arms, default, .. } => {
            for arm in arms {
                validate_executable_pattern(&arm.pattern, stored_template_artifacts)?;
                visit_body(&mut arm.body)?;
            }
            if let Some(body) = default {
                visit_body(body)?;
            }
        }
        _ => {}
    }
    Ok(changed)
}

fn discard_nonexecutable_template_artifacts_in_expression(
    expression: &mut ExprId,
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    scratch: &mut ArtifactDiscardScratch<'_>,
) -> Result<(), TemplateNormalizationError> {
    // Value-body walks reuse scratch without consuming the enclosing expression's prefix.
    let pending_base = scratch.pending.len();
    let root = expressions.view(*expression)?;
    match root.operation() {
        ExpressionOperationView::Constant(_) | ExpressionOperationView::Reference(_) => {
            scratch.validate_folded_read(root, constants)?;
            return Ok(());
        }
        ExpressionOperationView::Copy(_) => {
            scratch.validate_folded_read(root, constants)?;
            root.visit_children(|child| {
                scratch
                    .pending
                    .push(ArtifactDiscardFrame::Visit(child.id()));
            });
            let child_count = scratch.pending.len() - pending_base;
            if child_count == 0 {
                return Ok(());
            }
            scratch.pending.push(ArtifactDiscardFrame::Finish {
                original: *expression,
                child_count,
            });
            scratch.pending[pending_base..].reverse();
        }
        _ => scratch
            .pending
            .push(ArtifactDiscardFrame::Visit(*expression)),
    }
    while scratch.pending.len() > pending_base {
        let frame = scratch
            .pending
            .pop()
            .expect("active scratch suffix is non-empty");
        match frame {
            ArtifactDiscardFrame::Visit(original) => {
                let view = expressions.view(original)?;
                if scratch.validate_folded_read(view, constants)? {
                    scratch.results.push((original, original));
                    continue;
                }
                match view.operation() {
                    ExpressionOperationView::Constant(_)
                    | ExpressionOperationView::Reference(_) => {
                        scratch.results.push((original, original));
                        continue;
                    }
                    ExpressionOperationView::ValueBlock(block) => {
                        let mut block = Box::new(block.clone());
                        let changed = discard_value_block_body_artifacts(
                            &mut block,
                            expressions,
                            constants,
                            scratch,
                        )?;
                        // The statement walk owns body roots and assignment indices. The
                        // expression stack visits only the controlling edges after those bodies.
                        let start = scratch.pending.len();
                        visit_value_block_controlling_expressions_mut(&mut block, |id| {
                            scratch.pending.push(ArtifactDiscardFrame::Visit(*id));
                        });
                        let child_count = scratch.pending.len() - start;
                        scratch
                            .pending
                            .push(ArtifactDiscardFrame::FinishValueBlock {
                                original,
                                block,
                                changed,
                                child_count,
                            });
                        scratch.pending[start..].reverse();
                        continue;
                    }
                    _ => {}
                }
                let pending = &mut scratch.pending;
                let start = pending.len();
                view.visit_children(|child| pending.push(ArtifactDiscardFrame::Visit(child.id())));
                let child_count = pending.len() - start;
                if child_count == 0 {
                    scratch.results.push((original, original));
                    continue;
                }
                pending.push(ArtifactDiscardFrame::Finish {
                    original,
                    child_count,
                });
                pending[start..].reverse();
            }
            ArtifactDiscardFrame::Finish {
                original,
                child_count,
            } => {
                let start = scratch.results.len() - child_count;
                let owned = expressions.own(original);
                let replacements = expressions.own_slice(&scratch.results[start..]);
                let replacement = rewrite_expression_children(expressions, owned, replacements)?;
                scratch.results.truncate(start);
                scratch.results.push((original, replacement.id()));
            }
            ArtifactDiscardFrame::FinishValueBlock {
                original,
                mut block,
                mut changed,
                child_count,
            } => {
                let start = scratch.results.len() - child_count;
                let mut replacements = scratch.results.drain(start..);
                visit_value_block_controlling_expressions_mut(&mut block, |id| {
                    let (_, replacement) = replacements
                        .next()
                        .expect("each controlling edge schedules one expression result");
                    changed |= *id != replacement;
                    *id = replacement;
                });
                drop(replacements);
                let replacement = if changed {
                    let input = replacement_input(
                        expressions.view(original)?,
                        CompletedOperation::ValueBlock(*block),
                    );
                    promote_replacement(expressions, input)?.id()
                } else {
                    original
                };
                scratch.results.push((original, replacement));
            }
        }
    }
    if let Some((_, replacement)) = scratch.results.pop() {
        *expression = replacement;
    }
    Ok(())
}

fn discard_value_block_body_artifacts(
    block: &mut ValueBlock,
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    scratch: &mut ArtifactDiscardScratch<'_>,
) -> Result<bool, TemplateNormalizationError> {
    if let ValueBlock::Match(value) = &*block {
        for arm in &value.arms {
            validate_executable_pattern(&arm.pattern, &scratch.stored_template_artifacts)?;
        }
    }
    let mut changed = false;
    let mut discard_body = |nodes: &mut Vec<AstNode>| -> Result<(), TemplateNormalizationError> {
        changed |= discard_nonexecutable_template_artifacts_in_nodes(
            nodes,
            expressions,
            constants,
            scratch,
        )?;
        Ok(())
    };
    match block {
        ValueBlock::If(value) => {
            discard_body(&mut value.then_body)?;
            discard_body(&mut value.else_body)?;
        }
        ValueBlock::LexicalScope(value) => discard_body(&mut value.body)?,
        ValueBlock::Match(value) => {
            for arm in &mut value.arms {
                discard_body(&mut arm.body)?;
            }
            if let Some(body) = &mut value.default {
                discard_body(body)?;
            }
        }
        ValueBlock::Catch(value) => match &mut value.handler {
            FallibleHandling::Handler { body, .. } => discard_body(body)?,
            FallibleHandling::Propagate => {}
        },
    }
    Ok(changed)
}

fn visit_value_block_controlling_expressions_mut(
    block: &mut ValueBlock,
    mut visit: impl FnMut(&mut ExprId),
) {
    match block {
        ValueBlock::If(value) => visit(&mut value.condition),
        ValueBlock::LexicalScope(_) => {}
        ValueBlock::Match(value) => {
            visit(&mut value.scrutinee);
            for arm in &mut value.arms {
                arm.pattern.visit_expression_ids_mut(&mut visit);
                if let Some(guard) = &mut arm.guard {
                    visit(guard);
                }
            }
        }
        ValueBlock::Catch(value) => visit(&mut value.handled_value),
    }
}

fn replace_inactive_assertion_message(
    message: &mut ExprId,
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
) -> Result<(), TemplateNormalizationError> {
    let view = expressions.view(*message)?;
    if let ExpressionOperationView::Constant(value) = view.operation()
        && matches!(
            constants
                .payload(value)
                .ok_or_else(|| InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "assertion message constant ID is outside its owner"
                ))?,
            ConstValuePayload::OptionNone
        )
    {
        return Ok(());
    }
    let pending = collect_expression_failure_facts(view, &TemplateIrStore::new(), &*expressions)?;
    let type_id = view.value_type_id()?;
    let none = constants.insert_resolved(type_id, ConstValuePayload::OptionNone, view.span())?;
    let mut classification = view.classification();
    classification.contains_regular_division = false;
    let mut input = OwnedCompletedExpressionInput {
        operation: CompletedOperation::Constant(none),
        success: view.success_shape(),
        error_type: None,
        span: view.span(),
        value_mode: ValueMode::ImmutableOwned,
        classification,
        occurrence: None,
        failure: None,
    };
    for contributor in pending.implicit {
        if matches!(contributor.source, ImplicitFailureSource::PrivateCall(_)) {
            input
                .failure
                .get_or_insert_with(Default::default)
                .record_implicit(contributor);
        }
    }
    *message = promote_replacement(expressions, input)?.id();
    Ok(())
}

#[derive(Debug)]
pub(in crate::compiler_frontend::ast) enum TemplateNormalizationError {
    Diagnostic(DiagnosticDraft),
    Infrastructure(Box<InfrastructureErrors>),
}

impl From<DiagnosticDraft> for TemplateNormalizationError {
    fn from(diagnostic: DiagnosticDraft) -> Self {
        TemplateNormalizationError::Diagnostic(diagnostic)
    }
}

impl From<InfrastructureFailure> for TemplateNormalizationError {
    fn from(error: InfrastructureFailure) -> Self {
        TemplateNormalizationError::Infrastructure(error.into())
    }
}

impl From<Box<InfrastructureErrors>> for TemplateNormalizationError {
    fn from(errors: Box<InfrastructureErrors>) -> Self {
        Self::Infrastructure(errors)
    }
}

impl From<TemplateError> for TemplateNormalizationError {
    fn from(error: TemplateError) -> Self {
        match error {
            TemplateError::Diagnostic(diagnostic)
            | TemplateError::NonConstantReferenceInConstant(diagnostic) => {
                TemplateNormalizationError::Diagnostic(diagnostic)
            }
            TemplateError::Diagnostics(_) => {
                TemplateError::unlowered_statement_diagnostics().into()
            }
            TemplateError::Budget(exhaustion) => {
                TemplateNormalizationError::Diagnostic(exhaustion.into_diagnostic())
            }
            TemplateError::DeferredConstruction(_) | TemplateError::DirectiveOperand(_) => {
                TemplateError::unlowered_construction().into()
            }
            TemplateError::Infrastructure(error) => {
                TemplateNormalizationError::Infrastructure(error)
            }
        }
    }
}

impl From<ExpressionConstructionFailure> for TemplateNormalizationError {
    fn from(error: ExpressionConstructionFailure) -> Self {
        match error {
            ExpressionConstructionFailure::Diagnostic(error) => error.into(),
            ExpressionConstructionFailure::Invariant(error) => error.into(),
        }
    }
}

impl From<ConstValueStoreError> for TemplateNormalizationError {
    fn from(error: ConstValueStoreError) -> Self {
        match error {
            ConstValueStoreError::Diagnostic(error) => error.into(),
            ConstValueStoreError::Infrastructure(error) => {
                TemplateNormalizationError::Infrastructure(error)
            }
        }
    }
}

/// Normalizes templates in expressions.
///
/// WHAT: normalises templates embedded in expressions by folding compile-time constants
/// and materialising runtime handoffs where needed.
///
/// WHY: Expressions can contain templates at any level of nesting, so an explicit
/// work stack visits the completed expression DAG without nesting thread frames.
fn normalize_expression_templates(
    expression: &mut ExprId,
    context: &mut TemplateNormalizationContext<'_>,
) -> Result<(), TemplateNormalizationError> {
    normalize_expression_templates_with_context(
        expression,
        context,
        HelperArtifactPolicy::RejectFinalHelperValue,
    )
}

fn normalize_expression_templates_with_context(
    expression: &mut ExprId,
    context: &mut TemplateNormalizationContext<'_>,
    helper_artifact_policy: HelperArtifactPolicy,
) -> Result<(), TemplateNormalizationError> {
    // Nested template and value-body calls use only their own suffix of the shared scratch.
    let pending_base = context.expression_pending.len();
    let root = context.expression_builder.view(*expression)?;
    match root.operation() {
        ExpressionOperationView::Constant(_) | ExpressionOperationView::Reference(_) => {
            return Ok(());
        }
        ExpressionOperationView::Copy(_) => {
            root.visit_children(|child| {
                context
                    .expression_pending
                    .push(NormalizationFrame::Visit(child.id()));
            });
            let child_count = context.expression_pending.len() - pending_base;
            if child_count == 0 {
                return Ok(());
            }
            context.expression_pending.push(NormalizationFrame::Finish {
                expression: *expression,
                child_count,
            });
            context.expression_pending[pending_base..].reverse();
        }
        _ => context
            .expression_pending
            .push(NormalizationFrame::Visit(*expression)),
    }
    while context.expression_pending.len() > pending_base {
        let frame = context
            .expression_pending
            .pop()
            .expect("active scratch suffix is non-empty");
        match frame {
            NormalizationFrame::Visit(original) => {
                let needs_normalization =
                    match context.expression_builder.view(original)?.operation() {
                        ExpressionOperationView::Constant(_)
                        | ExpressionOperationView::Reference(_) => {
                            context.expression_results.push((original, original));
                            continue;
                        }
                        ExpressionOperationView::Copy(_) => false,
                        _ => true,
                    };
                let mut normalized = original;
                if needs_normalization
                    && normalize_expression_template_node(
                        &mut normalized,
                        context,
                        helper_artifact_policy,
                        false,
                    )?
                {
                    context.expression_results.push((original, normalized));
                    continue;
                }
                let pending = &mut context.expression_pending;
                let children_start = pending.len();
                context
                    .expression_builder
                    .view(original)?
                    .visit_children(|child| {
                        pending.push(NormalizationFrame::Visit(child.id()));
                    });
                let child_count = pending.len() - children_start;
                if child_count == 0 {
                    if matches!(
                        context.expression_builder.view(original)?.operation(),
                        ExpressionOperationView::RuntimeTemplate(_)
                            | ExpressionOperationView::RuntimeSlotApplication(_),
                    ) {
                        increment_ast_counter(AstCounter::RuntimeTemplateHandoffsRefreshedForHir);
                    }
                    context.expression_results.push((original, original));
                    continue;
                }
                pending.push(NormalizationFrame::Finish {
                    expression: original,
                    child_count,
                });
                pending[children_start..].reverse();
            }
            NormalizationFrame::Finish {
                expression: original,
                child_count,
            } => {
                let start = context.expression_results.len() - child_count;
                let original = context.expression_builder.own(original);
                let replacements = context
                    .expression_builder
                    .own_slice(&context.expression_results[start..]);
                let normalized = rewrite_expression_children(
                    context.expression_builder,
                    original,
                    replacements,
                )?;
                context.expression_results.truncate(start);
                if matches!(
                    context
                        .expression_builder
                        .view_owned(normalized)?
                        .operation(),
                    ExpressionOperationView::RuntimeTemplate(_)
                        | ExpressionOperationView::RuntimeSlotApplication(_),
                ) {
                    increment_ast_counter(AstCounter::RuntimeTemplateHandoffsRefreshedForHir);
                }
                context
                    .expression_results
                    .push((original.id(), normalized.id()));
            }
        }
    }
    if let Some((_, normalized)) = context.expression_results.pop() {
        *expression = normalized;
    }
    Ok(())
}

/// Replaces a folded template with its constant value, keeping the template's provenance.
fn folded_replacement(
    view: ExpressionView<'_>,
    value: ConstValueId,
    provenance: &SyntheticInterfaceProvenance,
) -> OwnedCompletedExpressionInput {
    let mut input = replacement_input(view, CompletedOperation::Constant(value));
    let occurrence = input.occurrence.get_or_insert_with(|| OccurrenceFacts {
        provenance: SyntheticInterfaceProvenance::default(),
        diagnostic_spelling: None,
    });
    occurrence.provenance = occurrence.provenance.union(provenance);
    input.value_mode = ValueMode::ImmutableOwned;
    input
}

/// Normalise template and statement-bearing nodes before ordinary expression children.
fn normalize_expression_template_node(
    expression: &mut ExprId,
    context: &mut TemplateNormalizationContext<'_>,
    helper_artifact_policy: HelperArtifactPolicy,
    preserve_emission: bool,
) -> Result<bool, TemplateNormalizationError> {
    let template = match context.expression_builder.view(*expression)?.operation() {
        ExpressionOperationView::Template(template) => Some(template.clone()),
        _ => None,
    };
    if let Some(mut template) = template {
        let authored_reference = template.tir_reference;
        normalize_template_for_hir(&mut template, context)?;
        let finalized = finalize_template_value(
            &template,
            TemplateValueFinalizationInputs {
                string_table: context.string_table,
                expression_builder: context.expression_builder,
                const_values: context.const_values,
                template_const_loop_iteration_limit: context.template_const_loop_iteration_limit,
                template_ir_store: &context.template_ir_store,
                external_package_registry: context.external_package_registry,
                types: context.types,
            },
            TemplatePreparationMode::Value,
        )?;
        if let FinalizedTemplateValue::Structural(reason) = finalized
            && helper_artifact_policy == HelperArtifactPolicy::RejectFinalHelperValue
        {
            let helper_span = if reason == InvalidTemplateStructureReason::HelperOutsideWrapperSlot
            {
                let store = context.template_ir_store.borrow();
                template.slot_insert_diagnostic_span(&store)
            } else {
                template.span
            };
            return Err(templates::invalid_template_structure(reason, helper_span).into());
        }
        let replacement = match finalized {
            FinalizedTemplateValue::Folded(None, _) if preserve_emission => None,
            FinalizedTemplateValue::Folded(value, provenance) => {
                let value = value
                    .unwrap_or_else(|| ConstStringValue::Text(context.string_table.intern("")));
                let view = context.expression_builder.view(*expression)?;
                let value = context.const_values.insert_resolved(
                    view.value_type_id()?,
                    ConstValuePayload::String(value),
                    view.span(),
                )?;
                Some(folded_replacement(view, value, &provenance))
            }
            FinalizedTemplateValue::FoldedCollection(value, provenance) => {
                Some(folded_replacement(
                    context.expression_builder.view(*expression)?,
                    value,
                    &provenance,
                ))
            }
            FinalizedTemplateValue::Runtime(prepared) => {
                let handoff =
                    materialize_runtime_template_handoff_for_hir(&template, context, &prepared)?;
                let mut normalization = Ok(());
                let mut normalize_expression = |expression: &mut ExprId| {
                    if normalization.is_ok() {
                        normalization = normalize_expression_templates_with_context(
                            expression,
                            context,
                            HelperArtifactPolicy::RejectFinalHelperValue,
                        );
                    }
                };
                let operation = match handoff {
                    PreparedRuntimeHandoff::RuntimeTemplate(mut handoff) => {
                        handoff.visit_expression_ids_mut(&mut normalize_expression);
                        CompletedOperation::RuntimeTemplate(handoff)
                    }
                    PreparedRuntimeHandoff::RuntimeSlotApplication(mut handoff) => {
                        handoff.visit_expression_ids_mut(&mut normalize_expression);
                        CompletedOperation::RuntimeSlotApplication(handoff)
                    }
                };
                normalization?;
                Some(replacement_input(
                    context.expression_builder.view(*expression)?,
                    operation,
                ))
            }
            FinalizedTemplateValue::Structural(_) => None,
        };
        let Some(input) = replacement else {
            // A direct interpolation still contributes a template emission. Other
            // retained structural artefacts need their validated view for the authored check.
            if template.tir_reference != authored_reference {
                let input = replacement_input(
                    context.expression_builder.view(*expression)?,
                    CompletedOperation::Template(template),
                );
                *expression = promote_replacement(context.expression_builder, input)?.id();
            }
            return Ok(true);
        };
        *expression = promote_replacement(context.expression_builder, input)?.id();
        return Ok(true);
    }

    let block = match context.expression_builder.view(*expression)?.operation() {
        ExpressionOperationView::ValueBlock(block) => Some(block.clone()),
        _ => None,
    };
    if let Some(mut block) = block {
        let mut original_ids = Vec::new();
        block.visit_expression_ids(&mut |id| original_ids.push(id));
        let mut original_places = Vec::new();
        block.visit_place_ids(&mut |id| original_places.push(id));
        match &mut block {
            ValueBlock::If(value) => {
                normalize_expression_templates_with_context(
                    &mut value.condition,
                    context,
                    helper_artifact_policy,
                )?;
                normalize_nodes(&mut value.then_body, context)?;
                normalize_nodes(&mut value.else_body, context)?;
            }
            ValueBlock::LexicalScope(value) => normalize_nodes(&mut value.body, context)?,
            ValueBlock::Match(value) => {
                normalize_expression_templates_with_context(
                    &mut value.scrutinee,
                    context,
                    helper_artifact_policy,
                )?;
                for arm in &mut value.arms {
                    if let Some(guard) = &mut arm.guard {
                        normalize_expression_templates_with_context(
                            guard,
                            context,
                            helper_artifact_policy,
                        )?;
                    }
                    normalize_nodes(&mut arm.body, context)?;
                }
                if let Some(body) = &mut value.default {
                    normalize_nodes(body, context)?;
                }
            }
            ValueBlock::Catch(value) => {
                normalize_expression_templates_with_context(
                    &mut value.handled_value,
                    context,
                    helper_artifact_policy,
                )?;
                normalize_fallible_handling_templates(
                    &mut value.handler,
                    context,
                    helper_artifact_policy,
                )?;
            }
        }
        let mut normalized_ids = Vec::new();
        block.visit_expression_ids(&mut |id| normalized_ids.push(id));
        let mut normalized_places = Vec::new();
        block.visit_place_ids(&mut |id| normalized_places.push(id));
        if original_ids != normalized_ids || original_places != normalized_places {
            let input = replacement_input(
                context.expression_builder.view(*expression)?,
                CompletedOperation::ValueBlock(block),
            );
            *expression = promote_replacement(context.expression_builder, input)?.id();
        }
        return Ok(true);
    }

    Ok(false)
}

/// Normalizes a template for HIR consumption.
///
/// WHAT: normalizes every expression payload reachable from the template's root
///       TIR reference, including control-flow selectors and loop headers.
///
/// WHY:
/// - Runtime templates may contain compile-time child templates after wrapper/head
///   composition. We fold those pieces now so HIR sees finalized chunks.
/// - AST may fold compile-time subtemplates inside a runtime template, but must preserve
///   the enclosing runtime template whenever any runtime chunk remains.
/// - Only escaped helper artifacts are invalid after AST composition.
/// - The enclosing expression replacement builds the owned runtime handoff from
///   the normalized template so HIR receives a neutral payload without depending
///   on AST template internals.
fn normalize_template_for_hir(
    template: &mut Template,
    context: &mut TemplateNormalizationContext<'_>,
) -> Result<(), TemplateNormalizationError> {
    // Keep normalized payloads in the shared view context consumed
    // by the finalized effective view and runtime handoff materializer. This
    // preserves shared TIR nodes while covering dynamic expressions, selectors,
    // loop headers, and every reachable control-flow body from one root pass.
    let reference = template.tir_reference;
    // All TIR references are local to this module store, so overlay payloads are
    // collected from the same store. Phase promotion to Finalized follows the shared
    // composed-phase rule on the handle; parsed references may receive normalized overlays
    // without becoming finalized views.
    let mut expression_payloads = collect_expression_overlay_payloads(&reference, context)?;
    if expression_payloads.is_empty() && reference.context.expression_overlay.is_none() {
        template.mark_reference_finalized();
        return Ok(());
    }

    // Retain the collector's site order and reuse its buffer for the finalized overlay.
    for (_, expression) in &mut expression_payloads {
        if matches!(
            context.expression_builder.view(*expression)?.operation(),
            ExpressionOperationView::Template(_)
        ) {
            normalize_expression_template_node(
                expression,
                context,
                HelperArtifactPolicy::AllowNestedHelperContent,
                true,
            )?;
        } else {
            normalize_expression_templates_with_context(
                expression,
                context,
                HelperArtifactPolicy::AllowNestedHelperContent,
            )?;
        }
    }

    let mut store = context.template_ir_store.borrow_mut();
    template.tir_reference.context =
        replace_expression_overlay_entries(&mut store, reference.context, expression_payloads)?;
    template.mark_reference_finalized();

    Ok(())
}

fn collect_expression_overlay_payloads(
    reference: &TemplateTirReference,
    context: &TemplateNormalizationContext<'_>,
) -> Result<Vec<(ExpressionSiteId, ExprId)>, TemplateNormalizationError> {
    let store = context.template_ir_store.borrow();
    let view = TirView::new(&store, reference.root, reference.phase, reference.context)?;
    let expression_payloads =
        collect_effective_tir_expression_overlay_payloads(&view, context.expression_builder)?;

    Ok(expression_payloads)
}

/// Materializes the neutral AST-to-HIR payload from one prepared runtime view.
///
/// WHAT: passes the module string and resource authorities into the TIR handoff so owned nodes
///       carry stable structural string pieces beyond donor-store lifetime.
/// WHY: runtime handoff is a carry boundary. AST/TIR prepares the typed output, resources and
///      site roots; HIR renders or rejects only that prepared output.
fn materialize_runtime_template_handoff_for_hir(
    template: &Template,
    context: &TemplateNormalizationContext<'_>,
    prepared: &TemplatePreparation,
) -> Result<PreparedRuntimeHandoff, TemplateNormalizationError> {
    let store = context.template_ir_store.borrow();
    let view = finalized_tir_view_for_template(template, &store)?;
    let module_resources = context
        .module_resources
        .as_ref()
        .map(|resources| resources.borrow());

    if matches!(
        prepared.outcome,
        TemplatePreparationOutcome::Runtime(RuntimeTemplateReason::SlotContribution,)
    ) {
        return Err(templates::invalid_template_slot(
            InvalidTemplateSlotReason::InsertOutsideParentSlot,
            None,
            None,
            template.span,
        )
        .into());
    }

    let handoff = owned_runtime_handoff_for_prepared_view(
        prepared,
        view,
        context.expression_builder,
        context.const_values,
        context.string_table,
        module_resources.as_deref(),
    )?;

    increment_ast_counter(AstCounter::RuntimeTemplateHandoffsMaterialized);
    Ok(handoff)
}

#[cfg(test)]
#[path = "tests/normalize_ast_tests.rs"]
mod normalize_ast_tests;

#[cfg(test)]
#[path = "tests/normalize_ast_stack_tests.rs"]
mod stack_tests;
