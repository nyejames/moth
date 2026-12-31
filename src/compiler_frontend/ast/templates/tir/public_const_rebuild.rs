//! Rebuilds selected local patterns in their original TIR store and stored const-template
//! patterns in the consumer's store. Local slots get fresh occurrences.
//!
//! An imported constant arrives as a pattern already materialised into the consumer's leaf
//! identities, so rebuild never sees donor-local slot, type or constant identities.
//! WHY: head composition and slot routing attach their semantics only to
//!      `ExpressionOperationView::Template` values. A bare `Constant` reference would drop the
//!      slot and insert structure, so the reference has to be a template again.

use super::construction_output::{ITEM_BINDING, PRESENT_BINDING};
use super::slot_layout::TemplateSite;
use super::{ConstructionOutput, FoldedConstTemplatePiece, collect_tir_slot_schema};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    BindingTest, LocalBindingTest,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use std::num::NonZeroI64;
use std::rc::Rc;

use super::ids::{SlotOccurrenceId, TemplateIrId, TemplateIrNodeId};
use super::node::{
    TemplateIr, TemplateIrNode, TemplateIrNodeKind, TirSlotLoopSource, TirSlotPlaceholder,
};
use super::overlays::TemplateViewContext;
use super::refs::{TemplateTirChildReference, TemplateTirReference};
use super::store::TemplateIrStore;
use super::summary::{summarize_existing_root, summarize_with_completed_children};
use super::view::TemplateTirPhase;
use crate::compiler_frontend::ast::ast_nodes::{
    Declaration, DeclarationValue, LoopBindings, RangeEndKind, RangeLoopSpec,
};
use crate::compiler_frontend::ast::const_values::store::{ConstStringValue, StoredConstTemplate};
use crate::compiler_frontend::ast::const_values::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView, OwnedExpr,
};
use crate::compiler_frontend::ast::file_value_resolution::structural_string;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, SlotParameter, StoredTemplateKind, Style, Template, TemplateSegmentOrigin,
    TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::tir::node::InsertRouteSource;
use crate::compiler_frontend::ast::templates::tir::slot_layout::TirSlotReceivingType;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::folded_template::{
    BindingRead, ConstTemplatePattern, LocalBindingField, LocalLeaves, LocalTemplateSites,
    SlotDefaultKind, SlotReceiver, TemplatePatternKind, TemplatePiece, TemplateSlot,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use rustc_hash::FxHashSet;

/// One value occurrence that selection folded away and rebuild must restore without rendering.
///
/// `chain` is outermost-first guard ancestry; an empty chain is an unconditional occurrence.
struct InertOccurrence {
    chain: Vec<SlotKey>,
    key: SlotKey,
}

/// The typed values a pattern's receivers declare, for the reads its pieces rebuild.
struct RebuiltParameter {
    key: SlotKey,
    parameter: SlotParameter,
    default: Option<ConstValueId>,
}

fn slot_parameters(
    store: &mut TemplateIrStore,
    receivers: &[SlotReceiver<LocalLeaves>],
) -> Vec<RebuiltParameter> {
    receivers
        .iter()
        .filter_map(|receiver| {
            let value = receiver.value.as_ref()?;
            let kind = value.default.as_ref().map(|d| &d.kind);
            let parameter = SlotParameter {
                type_id: value.type_id,
                lane: ConstructionOutput::from_pattern_output(&receiver.output),
                body: value
                    .body
                    .as_ref()
                    .map(ConstructionOutput::from_pattern_output),
                implied_default: matches!(kind, Some(SlotDefaultKind::Implied)),
                default_author: match kind {
                    Some(SlotDefaultKind::Authored(origin)) => {
                        Some(store.intern_default_author(origin.clone()))
                    }
                    _ => None,
                },
                implied_type: false,
            };
            Some(RebuiltParameter {
                key: receiver.key,
                parameter,
                default: value.default.as_ref().map(|d| d.value),
            })
        })
        .collect()
}

/// Finds receiver value occurrences whose authored TIR slot did not survive selection.
///
/// WHAT: checks each receiver's replay chains against the selected pattern pieces and records
///       a missing occurrence at its exact guard path, or at the root for an unconditional one.
/// WHY: an inert conditional occurrence restores the authored schema and routing without causing
///      the value to render. A surviving occurrence needs no replacement.
fn missing_inert_occurrences(pattern: &ConstTemplatePattern<LocalLeaves>) -> Vec<InertOccurrence> {
    let mut missing = Vec::new();
    for receiver in &pattern.receivers {
        if !receiver.consumes_value {
            continue;
        }
        match receiver.replay_condition.as_deref() {
            Some(chains) => {
                for chain in chains {
                    if slot_occurrence_exists(&pattern.pieces, chain, receiver.key) {
                        continue;
                    }
                    missing.push(InertOccurrence {
                        chain: chain.clone(),
                        key: receiver.key,
                    });
                }
            }
            None => {
                if !slot_occurrence_exists(&pattern.pieces, &[], receiver.key) {
                    missing.push(InertOccurrence {
                        chain: Vec::new(),
                        key: receiver.key,
                    });
                }
            }
        }
    }
    missing
}

fn slot_occurrence_exists(
    pieces: &[TemplatePiece<LocalLeaves>],
    chain: &[SlotKey],
    key: SlotKey,
) -> bool {
    let Some((first, rest)) = chain.split_first() else {
        return pieces.iter().any(|piece| match piece {
            TemplatePiece::Slot(slot) => slot.key == key,
            TemplatePiece::SlotLoop {
                source: first,
                body: second,
                ..
            }
            | TemplatePiece::LoopHead {
                aggregate: first,
                wrapper: second,
                ..
            } => {
                slot_occurrence_exists(first, &[], key) || slot_occurrence_exists(second, &[], key)
            }
            TemplatePiece::InsertChild { body, .. }
            | TemplatePiece::InsertControl { body }
            | TemplatePiece::Member { body, .. }
            | TemplatePiece::BindingTest { body, .. }
            | TemplatePiece::Group { body, .. } => slot_occurrence_exists(body, &[], key),
            _ => false,
        });
    };
    pieces.iter().any(|piece| match piece {
        TemplatePiece::SuppliedGuard { key: guard, body } if *guard == *first => {
            slot_occurrence_exists(body, rest, key)
        }
        TemplatePiece::SlotLoop {
            source: first,
            body: second,
            ..
        }
        | TemplatePiece::LoopHead {
            aggregate: first,
            wrapper: second,
            ..
        } => {
            slot_occurrence_exists(first, chain, key) || slot_occurrence_exists(second, chain, key)
        }
        TemplatePiece::InsertChild { body, .. }
        | TemplatePiece::InsertControl { body }
        | TemplatePiece::Member { body, .. }
        | TemplatePiece::BindingTest { body, .. }
        | TemplatePiece::Group { body, .. } => slot_occurrence_exists(body, chain, key),
        _ => false,
    })
}

fn missing_local_inert_occurrences(
    store: &TemplateIrStore,
    pieces: &[FoldedConstTemplatePiece],
    receivers: &[crate::compiler_frontend::folded_template::SlotReceiver<LocalLeaves>],
) -> Vec<InertOccurrence> {
    let mut missing = Vec::new();
    for receiver in receivers {
        if !receiver.consumes_value {
            continue;
        }
        match receiver.replay_condition.as_deref() {
            Some(chains) => {
                for chain in chains {
                    if local_slot_occurrence_exists(store, pieces, chain, receiver.key) {
                        continue;
                    }
                    missing.push(InertOccurrence {
                        chain: chain.clone(),
                        key: receiver.key,
                    });
                }
            }
            None => {
                if !local_slot_occurrence_exists(store, pieces, &[], receiver.key) {
                    missing.push(InertOccurrence {
                        chain: Vec::new(),
                        key: receiver.key,
                    });
                }
            }
        }
    }
    missing
}

fn local_slot_occurrence_exists(
    store: &TemplateIrStore,
    pieces: &[FoldedConstTemplatePiece],
    chain: &[SlotKey],
    key: SlotKey,
) -> bool {
    let Some((first, rest)) = chain.split_first() else {
        return pieces.iter().any(|piece| match piece {
            FoldedConstTemplatePiece::Slot { source, .. } => {
                store.get_node(*source).is_some_and(|node| {
                    matches!(
                        &node.kind,
                        TemplateIrNodeKind::Slot { placeholder } if placeholder.key == key
                    )
                })
            }
            FoldedConstTemplatePiece::SlotLoop {
                source: first,
                body: second,
                ..
            }
            | FoldedConstTemplatePiece::LoopHead {
                aggregate: first,
                wrapper: second,
                ..
            } => {
                local_slot_occurrence_exists(store, first, &[], key)
                    || local_slot_occurrence_exists(store, second, &[], key)
            }
            FoldedConstTemplatePiece::Member { body, .. }
            | FoldedConstTemplatePiece::Group { body, .. }
            | FoldedConstTemplatePiece::BindingTest { body, .. }
            | FoldedConstTemplatePiece::InsertChild { body, .. } => {
                local_slot_occurrence_exists(store, body, &[], key)
            }
            _ => false,
        });
    };
    pieces.iter().any(|piece| match piece {
        FoldedConstTemplatePiece::SuppliedGuard {
            key: guard, body, ..
        } if *guard == *first => local_slot_occurrence_exists(store, body, rest, key),
        FoldedConstTemplatePiece::SlotLoop {
            source: first,
            body: second,
            ..
        }
        | FoldedConstTemplatePiece::LoopHead {
            aggregate: first,
            wrapper: second,
            ..
        } => {
            local_slot_occurrence_exists(store, first, chain, key)
                || local_slot_occurrence_exists(store, second, chain, key)
        }
        FoldedConstTemplatePiece::Member { body, .. }
        | FoldedConstTemplatePiece::Group { body, .. }
        | FoldedConstTemplatePiece::BindingTest { body, .. }
        | FoldedConstTemplatePiece::InsertChild { body, .. } => {
            local_slot_occurrence_exists(store, body, chain, key)
        }
        _ => false,
    })
}

/// Builds the `Template` expression payload for one imported const-template constant.
///
/// Returns `Ok(None)` when `value` is not a `Template` payload, so callers can keep the plain
/// constant path for every other payload.
///
/// WHAT: rebuilds the public projection once per `ConstValueId` per module, then reuses the
///       memoised TIR root for every later reference.
/// WHY: all references to one constant must share one TIR root, matching the single authored
///      initializer that imported references inline.
#[allow(
    clippy::too_many_arguments,
    reason = "the published value, template store and AST owners are independent inputs."
)]
pub(crate) fn rebuild_const_template_reference(
    value: ConstValueId,
    store: &mut TemplateIrStore,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    type_environment: &TypeEnvironment,
    span: Option<SourceSpan>,
) -> Result<Option<Template>, ExpressionParseError> {
    if let Some(ConstValuePayload::Template {
        template:
            stored @ StoredConstTemplate::Local {
                authored,
                output,
                schema,
                ..
            },
        ..
    }) = const_values.payload(value)
    {
        let kind = stored.kind();
        let authored = expression_builder.view(*authored)?;
        let ExpressionOperationView::Template(template) = authored.operation() else {
            return Err(InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                "Local wrapper content lost its authored construction.",
            )
            .into());
        };
        debug_assert_eq!(authored.value_type_id()?, output.result_type());
        debug_assert!(schema.has_any_slots() || matches!(kind, StoredTemplateKind::Insert));
        let mut template = template.clone();
        template.span = span.or(template.span);
        store.remember_completed_slot_schema(template.tir_reference, std::rc::Rc::clone(schema));
        store.remember_stored_template_kind(template.tir_reference, kind);
        if !stored.pattern().checks.is_empty() {
            store.remember_insert_contract(template.tir_reference.root, value);
        }
        return Ok(Some(template));
    }
    let root = match store.rebuilt_const_template_root(value) {
        Some(root) => root,
        None => {
            let Some(ConstValuePayload::Template {
                template:
                    StoredConstTemplate::Portable {
                        pattern,
                        authored_insert,
                        sites,
                    },
                ..
            }) = const_values.payload(value)
            else {
                return Ok(None);
            };
            let local_source = if let Some(authored) = authored_insert {
                let authored = expression_builder.view(*authored)?;
                let ExpressionOperationView::Template(template) = authored.operation() else {
                    return Err(InfrastructureFailure::internal(
                        crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                        "Portable insert lost its authored construction.",
                    )
                    .into());
                };
                let authored = template.tir_reference.root;
                let source = store
                    .get_template(authored)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                    crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                    "Portable insert lost its authored TIR root.",
                )
                    })?
                    .insert_route_source;
                Some(match source {
                    InsertRouteSource::Authored => InsertRouteSource::LocalProjection { authored },
                    projection => projection,
                })
            } else {
                None
            };

            let pattern = pattern.clone();
            let sites = sites.clone();
            let root = Rebuild {
                store: &mut *store,
                expression_builder: &mut *expression_builder,
                const_values: &mut *const_values,
                string_table: &mut *string_table,
                paths: RebuildPaths::Consumer(path_fork),
                type_environment,
                insert: matches!(pattern.kind, TemplatePatternKind::SlotInsert(_)),
                authored_body: matches!(pattern.kind, TemplatePatternKind::SlotInsert(_))
                    && !pattern.formatted_insert,
                span,
                inert_occurrences: Vec::new(),
                parameters: Vec::new(),
                guard_path: Vec::new(),
                pending_local_extras: Vec::new(),
                loop_bindings: Vec::new(),
                loop_markers: Vec::new(),
            }
            .template(&pattern, sites.as_deref())?;
            if let Some(source) = local_source {
                store.template_mut(root)?.insert_route_source = source;
            }
            if !pattern.checks.is_empty() {
                store.remember_insert_contract(root, value);
            }
            store.remember_rebuilt_const_template_root(value, root);
            root
        }
    };

    let tir_reference = TemplateTirReference {
        root,
        phase: TemplateTirPhase::Finalized,
        context: TemplateViewContext::default(),
    };
    if let Some(kind) = const_values.structural_template_kind(value) {
        store.remember_stored_template_kind(tir_reference, kind);
    }
    Ok(Some(Template {
        tir_reference,
        span,
        body_only_directive_span: None,
    }))
}

enum LocalChild {
    Guard,
    Member { inline: bool },
    Group,
}

#[derive(Clone, Copy)]
struct LoopBindingContext {
    item: Option<(PathId, TypeId)>,
    index: Option<(PathId, TypeId)>,
}

/// An index read has no field chain.
fn index_read(level: u32, coerced: Option<TypeId>) -> BindingRead<LocalLeaves> {
    BindingRead {
        level,
        fields: Box::default(),
        coerced,
    }
}

/// The path interner a rebuild reads field names from. Only a consumer rebuild of a published
/// pattern interns fresh binding paths in it.
enum RebuildPaths<'a> {
    Consumer(&'a mut PathInternerFork),
    Local(&'a PathInternerFork),
}

impl RebuildPaths<'_> {
    fn get(&self) -> &PathInternerFork {
        match self {
            Self::Consumer(paths) => paths,
            Self::Local(paths) => paths,
        }
    }
}

/// Borrowed services for one rebuild pass.
struct Rebuild<'a> {
    store: &'a mut TemplateIrStore,
    expression_builder: &'a mut AstExpressionBuilder,
    const_values: &'a mut ConstValueStore,
    string_table: &'a mut StringTable,
    paths: RebuildPaths<'a>,
    type_environment: &'a TypeEnvironment,
    insert: bool,
    /// Set for an insert whose pieces are its authored body, so their text is body layout.
    authored_body: bool,
    span: Option<SourceSpan>,
    inert_occurrences: Vec<InertOccurrence>,
    parameters: Vec<RebuiltParameter>,
    guard_path: Vec<SlotKey>,
    pending_local_extras: Vec<TemplateIrNodeId>,
    loop_bindings: Vec<LoopBindingContext>,
    /// The aggregate node of every loop head whose wrapper encloses the current piece.
    loop_markers: Vec<TemplateIrNodeId>,
}

/// Local folded pieces and their published receiver contract for one local rebuild.
pub(crate) struct LocalPatternRebuild<'a> {
    pub(crate) pieces: Vec<FoldedConstTemplatePiece>,
    pub(crate) receivers: &'a [SlotReceiver<LocalLeaves>],
    pub(crate) published_runs: Vec<ConstValueId>,
    pub(crate) type_environment: &'a TypeEnvironment,
    pub(crate) path_fork: &'a PathInternerFork,
}

/// Install the selected local declaration once, before the constant binder
/// retains its expression. Do not inherit source capture lists or overlays:
/// their effective values are already represented in the pattern.
pub(crate) fn rebuild_local_pattern(
    store: &mut TemplateIrStore,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    template: &Template,
    input: LocalPatternRebuild<'_>,
) -> Result<TemplateTirReference, TemplateError> {
    let mut ir = store
        .get_template(template.tir_reference.root)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Missing local pattern source.",
            )
        })?
        .clone();
    let LocalPatternRebuild {
        pieces,
        receivers,
        published_runs,
        type_environment,
        path_fork,
    } = input;
    let mut completed = FxHashSet::default();
    let mut published_runs = published_runs.into_iter();
    let inert_occurrences = missing_local_inert_occurrences(store, &pieces, receivers);
    let parameters = slot_parameters(store, receivers);
    let mut rebuild = Rebuild {
        store,
        expression_builder,
        const_values,
        string_table,
        paths: RebuildPaths::Local(path_fork),
        type_environment,
        insert: false,
        authored_body: false,
        span: template.span,
        inert_occurrences,
        parameters,
        guard_path: Vec::new(),
        pending_local_extras: Vec::new(),
        loop_bindings: Vec::new(),
        loop_markers: Vec::new(),
    };
    let output = ir.output;
    let mut root = rebuild.local_root(pieces, output, &mut completed, &mut published_runs)?;
    root = rebuild.append_root_inert_occurrences(root, output)?;
    for occurrence in std::mem::take(&mut rebuild.inert_occurrences) {
        if occurrence.chain.is_empty() {
            continue;
        }
        let guard = rebuild.inert_guarded_chain(&occurrence.chain, occurrence.key, output)?;
        root = rebuild.append_sequence_children(root, vec![guard])?;
    }
    ir.root = root;
    ir.summary = summarize_with_completed_children(store, ir.root, &mut completed)?;
    Ok(TemplateTirReference {
        root: store.push_template(ir),
        phase: TemplateTirPhase::Finalized,
        context: TemplateViewContext::default(),
    })
}

impl Rebuild<'_> {
    fn local_root(
        &mut self,
        pieces: Vec<FoldedConstTemplatePiece>,
        output: ConstructionOutput,
        completed: &mut FxHashSet<TemplateIrId>,
        published_runs: &mut std::vec::IntoIter<ConstValueId>,
    ) -> Result<TemplateIrNodeId, TemplateError> {
        use FoldedConstTemplatePiece as Piece;
        let mut children = Vec::with_capacity(pieces.len());
        for piece in pieces {
            let node = match piece {
                Piece::Text(text) => self.text_node(&text),
                Piece::Provenance(provenance) => self.store.push_node(TemplateIrNode::new(
                    TemplateIrNodeKind::Provenance(provenance),
                    self.span,
                )),
                Piece::Members(_) => {
                    let value = published_runs.next().ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "Local pattern rebuild lost its published ordered run.",
                        )
                    })?;
                    let ty = output.result_type();
                    let expression = self.expression_builder.constant(
                        value,
                        ty,
                        self.span,
                        ValueMode::ImmutableOwned,
                    )?;
                    let mut node = TemplateIrNode::new(
                        TemplateIrNodeKind::DynamicExpression {
                            expression: expression.id(),
                            origin: TemplateSegmentOrigin::Head,
                            site_id: self.store.next_expression_site_id(),
                        },
                        self.span,
                    );
                    node.ordered_role = Some(OrderedContributionRole::SpliceElements);
                    self.store.push_node(node)
                }
                Piece::Slot { source, .. } => {
                    let mut node = self
                        .store
                        .get_node(source)
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "Missing selected slot occurrence.",
                            )
                        })?
                        .clone();
                    let TemplateIrNodeKind::Slot { placeholder } = &mut node.kind else {
                        crate::compiler_bug!(
                            CompilerStage::AstConstruction,
                            "The local slot projection did not retain its source slot node"
                        );
                    };
                    placeholder.occurrence_id = self.store.next_slot_occurrence_id();
                    self.store.push_node(node)
                }
                Piece::Member {
                    output,
                    body,
                    span,
                    inline,
                } => self.local_child(
                    body,
                    output,
                    span,
                    LocalChild::Member { inline },
                    completed,
                    published_runs,
                )?,
                Piece::Group {
                    body,
                    output,
                    escape_html: true,
                    ..
                } => {
                    let root = self.local_root(body, output, completed, published_runs)?;
                    self.store.node_mut(root)?.escape_html = true;
                    root
                }
                Piece::Group {
                    body,
                    output,
                    span,
                    escape_html: false,
                } => self.local_child(
                    body,
                    output,
                    span.or(self.span),
                    LocalChild::Group,
                    completed,
                    published_runs,
                )?,
                Piece::SlotLoop {
                    key,
                    output: loop_output,
                    source: source_pieces,
                    item_path,
                    index_path,
                    value_lane,
                    step,
                    body,
                    span,
                } => {
                    let ConstructionOutput::Ordered {
                        collection_type,
                        element_type,
                    } = loop_output
                    else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "Local slot loop projection lost its ordered source output.",
                        )
                        .into());
                    };
                    let span = span.or(self.span);
                    let source_output = loop_output.slot_loop_source(value_lane);
                    let source_root =
                        self.local_root(source_pieces, source_output, completed, published_runs)?;
                    let source = self.push_slot_source_child(source_root, source_output, span)?;
                    let item = item_path.map(|path| (path, element_type));
                    let index = index_path
                        .map(|path| (path, builtin_type_ids::fixed_scalar(FixedScalar::I32)));
                    self.loop_bindings.push(LoopBindingContext { item, index });
                    let body_result = self.local_root(body, output, completed, published_runs);
                    self.loop_bindings.pop();
                    let body = body_result?;
                    self.slot_loop_node(
                        key,
                        collection_type,
                        element_type,
                        source,
                        item,
                        index,
                        value_lane,
                        step,
                        body,
                        span,
                    )?
                }
                Piece::BindingTest {
                    read,
                    test,
                    body,
                    span,
                } => {
                    let span = span.or(self.span);
                    self.push_capture_binding(&test);
                    let body_result = self.local_root(body, output, completed, published_runs);
                    self.pop_capture_binding(&test);
                    let body = body_result?;
                    self.binding_test_node(&read, test, body, span)?
                }
                Piece::LoopHead {
                    output: aggregate_output,
                    aggregate,
                    wrapper,
                    span,
                } => {
                    let span = span.or(self.span);
                    let aggregate =
                        self.local_root(aggregate, aggregate_output, completed, published_runs)?;
                    let marker = self.enter_loop_wrapper();
                    let receiver = self.local_child(
                        wrapper,
                        output,
                        span,
                        LocalChild::Group,
                        completed,
                        published_runs,
                    );
                    self.loop_markers.pop();
                    self.loop_head_node(aggregate, aggregate_output, receiver?, marker, span)?
                }
                Piece::LoopAggregate => self.loop_aggregate()?,
                Piece::LoopItem { role, read } => {
                    self.loop_binding_read(false, &read, output, role)?
                }
                Piece::LoopIndex {
                    role,
                    level,
                    coerced,
                } => self.loop_binding_read(true, &index_read(level, coerced), output, role)?,
                Piece::SuppliedGuard { key, body, span } => {
                    self.guard_path.push(key);
                    let path = self.guard_path.clone();
                    let inert = self.take_matching_inert_occurrences(&path);
                    let mut extras = Vec::with_capacity(inert.len());
                    for slot_key in inert {
                        extras.push(self.inert_conditional_slot(slot_key, output)?);
                    }
                    self.pending_local_extras = extras;
                    let body = self.local_child(
                        body,
                        output,
                        span,
                        LocalChild::Guard,
                        completed,
                        published_runs,
                    )?;
                    self.guard_path.pop();
                    self.store.push_node(TemplateIrNode::new(
                        TemplateIrNodeKind::SuppliedGuard { key, body },
                        span,
                    ))
                }
                Piece::Anchor(anchor) => {
                    let expression = structural_string(
                        self.expression_builder,
                        self.const_values,
                        vec![anchor],
                        self.span,
                        &ValueMode::ImmutableReference,
                    )?;
                    let site_id = self.store.next_expression_site_id();
                    self.store.push_node(TemplateIrNode::new(
                        TemplateIrNodeKind::DynamicExpression {
                            expression: expression.id(),
                            origin: TemplateSegmentOrigin::Head,
                            site_id,
                        },
                        self.span,
                    ))
                }
                Piece::InsertChild { .. }
                | Piece::InsertControl { .. }
                | Piece::InsertValue { .. } => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Insert child in a local wrapper pattern.",
                    )
                    .into());
                }
            };
            children.push(node);
        }
        super::render_unit::prepare_rebuilt_slot_loop_aggregate_wrapper(
            self.store,
            &mut children,
            output,
        )?;
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence { children },
            self.span,
        )))
    }

    fn local_child(
        &mut self,
        pieces: Vec<FoldedConstTemplatePiece>,
        output: ConstructionOutput,
        span: Option<SourceSpan>,
        role: LocalChild,
        completed: &mut FxHashSet<TemplateIrId>,
        published_runs: &mut std::vec::IntoIter<ConstValueId>,
    ) -> Result<TemplateIrNodeId, TemplateError> {
        let extras = std::mem::take(&mut self.pending_local_extras);
        let root = self.local_root(pieces, output, completed, published_runs)?;
        let root = self.append_sequence_children(root, extras)?;
        let summary = summarize_with_completed_children(self.store, root, completed)?;
        Ok(self.child_edge(root, summary, output, span, role, Some(completed)))
    }

    /// Pushes one member, group or guard body as a child construction of `output`.
    fn child_edge(
        &mut self,
        root: TemplateIrNodeId,
        summary: super::summary::TemplateIrSummary,
        output: ConstructionOutput,
        span: Option<SourceSpan>,
        role: LocalChild,
        completed: Option<&mut FxHashSet<TemplateIrId>>,
    ) -> TemplateIrNodeId {
        let mut child =
            TemplateIr::new(root, Style::default(), TemplateType::String, summary, span);
        child.output = output;
        if let LocalChild::Member { inline } = role {
            child.is_receiver_application = inline;
        }
        let child = self.store.push_template(child);
        if let Some(completed) = completed {
            completed.insert(child);
        }
        let reference = TemplateTirChildReference::new(
            child,
            TemplateTirPhase::Finalized,
            TemplateViewContext::default(),
        );
        let mut edge = TemplateIrNode::new(TemplateIrNodeKind::ChildTemplate { reference }, span);
        if matches!(role, LocalChild::Member { .. }) {
            edge.ordered_role = Some(OrderedContributionRole::StoreOne);
        } else {
            edge.inherits_slot_contract = true;
            // Groups exist to retain a fixed receiver. A later fill may again
            // need its own selected membership proof.
            edge.is_head_receiver_application = matches!(role, LocalChild::Group);
        }
        self.store.push_node(edge)
    }

    /// Rebuilds one stored root. Its declaration and receivers keep the stored `sites`. A root
    /// without sites came from a frozen capture and claims no declaration site.
    fn template(
        &mut self,
        pattern: &ConstTemplatePattern<LocalLeaves>,
        sites: Option<&LocalTemplateSites>,
    ) -> Result<TemplateIrId, ExpressionParseError> {
        let output = ConstructionOutput::from_pattern_output(&pattern.output);
        let previous_inert = std::mem::take(&mut self.inert_occurrences);
        let previous_path = std::mem::take(&mut self.guard_path);
        self.inert_occurrences = missing_inert_occurrences(pattern);
        let previous_parameters = std::mem::replace(
            &mut self.parameters,
            slot_parameters(self.store, &pattern.receivers),
        );
        let root = self.pieces_root(&pattern.pieces, output)?;
        let mut root = self.append_root_inert_occurrences(root, output)?;
        let unmatched = std::mem::replace(&mut self.inert_occurrences, previous_inert);
        self.guard_path = previous_path;
        for occurrence in unmatched {
            if occurrence.chain.is_empty() {
                continue;
            }
            let guard = self.inert_guarded_chain(&occurrence.chain, occurrence.key, output)?;
            root = self.append_sequence_children(root, vec![guard])?;
        }
        let template = self.finish_template(root, pattern, sites)?;
        self.parameters = previous_parameters;
        Ok(template)
    }

    fn append_root_inert_occurrences(
        &mut self,
        root: TemplateIrNodeId,
        output: ConstructionOutput,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let mut keys = Vec::new();
        let mut index = 0;
        while index < self.inert_occurrences.len() {
            if self.inert_occurrences[index].chain.is_empty() {
                keys.push(self.inert_occurrences.remove(index).key);
            } else {
                index += 1;
            }
        }
        let mut extras = Vec::with_capacity(keys.len());
        for key in keys {
            extras.push(self.inert_conditional_slot(key, output)?);
        }
        self.append_sequence_children(root, extras)
    }

    fn take_matching_inert_occurrences(&mut self, path: &[SlotKey]) -> Vec<SlotKey> {
        let mut keys = Vec::new();
        let mut index = 0;
        while index < self.inert_occurrences.len() {
            if self.inert_occurrences[index].chain == path {
                keys.push(self.inert_occurrences.remove(index).key);
            } else {
                index += 1;
            }
        }
        keys
    }

    fn append_sequence_children(
        &mut self,
        root: TemplateIrNodeId,
        extras: Vec<TemplateIrNodeId>,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        if extras.is_empty() {
            return Ok(root);
        }
        let node = self.store.node_mut(root)?;
        let TemplateIrNodeKind::Sequence { children } = &mut node.kind else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Const-template rebuild expected a sequence root for an inert occurrence.",
            )
            .into());
        };
        children.extend(extras);
        Ok(root)
    }

    /// Builds an authored value occurrence that never renders: `[if false:[from key]]`.
    ///
    /// WHAT: a boolean `false` selector around a fresh slot occurrence of `key`.
    /// WHY: local authored TIR retains this shape when selection skips it, so slot routing,
    ///      forwarded nested slots, receiver replay and loose-content checks see the same
    ///      occurrence while rendering produces nothing.
    fn inert_conditional_slot(
        &mut self,
        key: SlotKey,
        _output: ConstructionOutput,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let condition = self.expression_builder.bool(
            self.const_values,
            false,
            self.span,
            ValueMode::ImmutableOwned,
        )?;
        let selector_site_id = self.store.next_expression_site_id();
        let placeholder = self.slot(&TemplateSlot { key, default: None });
        let slot_node = self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Slot { placeholder },
            self.span,
        ));
        let body = self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: vec![slot_node],
            },
            self.span,
        ));
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Conditional {
                selector: Box::new(TemplateBranchSelector::Bool(condition.id())),
                selector_site_id,
                body,
            },
            self.span,
        )))
    }

    fn inert_guarded_chain(
        &mut self,
        chain: &[SlotKey],
        key: SlotKey,
        output: ConstructionOutput,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let mut current = self.inert_conditional_slot(key, output)?;
        for guard in chain.iter().rev() {
            let body = self.store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::Sequence {
                    children: vec![current],
                },
                self.span,
            ));
            let summary = summarize_existing_root(self.store, body)?;
            let body_edge =
                self.child_edge(body, summary, output, self.span, LocalChild::Guard, None);
            current = self.store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::SuppliedGuard {
                    key: *guard,
                    body: body_edge,
                },
                self.span,
            ));
        }
        Ok(current)
    }

    fn finish_template(
        &mut self,
        root: TemplateIrNodeId,
        pattern: &ConstTemplatePattern<LocalLeaves>,
        sites: Option<&LocalTemplateSites>,
    ) -> Result<TemplateIrId, ExpressionParseError> {
        let kind = match pattern.kind {
            TemplatePatternKind::Wrapper => TemplateType::String,
            TemplatePatternKind::SlotInsert(key) => TemplateType::SlotInsert(key),
        };
        let summary = summarize_existing_root(self.store, root)?;
        let mut template_ir = TemplateIr::new(root, Style::default(), kind, summary, self.span);
        template_ir.output = ConstructionOutput::from_pattern_output(&pattern.output);
        if matches!(pattern.kind, TemplatePatternKind::SlotInsert(_)) {
            // Published operands rebuild as constant nodes, so they route locally. A
            // formatted body has only its folded text.
            if pattern
                .pieces
                .iter()
                .any(|piece| matches!(piece, TemplatePiece::InsertValue { whole: true, .. }))
            {
                template_ir.insert_route_source = InsertRouteSource::WholeOperand;
            } else if pattern.formatted_insert {
                template_ir.insert_route_source = InsertRouteSource::ImportedText;
            }
        }

        let declaration_owner = sites
            .and_then(|sites| sites.owner.as_ref())
            .map(|owner| self.store.site_owners().register(owner));
        template_ir.declaration_site = Some(TemplateSite {
            span: sites.and_then(|sites| sites.declaration),
            owner: declaration_owner,
        });

        let template = self.store.push_template(template_ir);
        self.complete_schema(template, pattern, sites)?;
        Ok(template)
    }

    /// Restore the authored layout before running the normal schema walk. Selected
    /// nodes still own execution, including inert reads, but not declaration order.
    fn complete_schema(
        &mut self,
        template: TemplateIrId,
        pattern: &ConstTemplatePattern<LocalLeaves>,
        sites: Option<&LocalTemplateSites>,
    ) -> Result<(), ExpressionParseError> {
        let context = TemplateViewContext::default();
        use super::TirSlotDeclaration as Authored;
        use crate::compiler_frontend::folded_template::SlotDeclaration;
        let mut contracts = Vec::with_capacity(pattern.receivers.len());
        let mut parameters = self.parameters.iter();
        for (index, receiver) in pattern.receivers.iter().enumerate() {
            let site = sites.and_then(|sites| sites.receivers.get(index));
            let owner = site
                .and_then(|site| site.owner.as_ref())
                .map(|owner| self.store.site_owners().register(owner));
            let declaration = TemplateSite {
                span: site.and_then(|site| site.span),
                owner,
            };
            let output = ConstructionOutput::from_pattern_output(&receiver.output);
            let restored = if receiver.value.is_some() {
                let value = parameters.next().expect("one parameter per typed receiver");
                debug_assert_eq!(value.key, receiver.key);
                let mut restored = TirSlotReceivingType::for_value(
                    output,
                    value.parameter,
                    value.default,
                    declaration,
                );
                if let Some(default) = site.and_then(|site| site.default.as_ref()) {
                    restored.restore_default_site(TemplateSite {
                        span: default.span,
                        owner: default
                            .owner
                            .as_ref()
                            .map(|owner| self.store.site_owners().register(owner)),
                    });
                }
                restored
            } else {
                TirSlotReceivingType::new(output, declaration, receiver.consumes_value)
            };
            contracts.push((receiver.key, restored));
        }
        if !pattern.declarations.is_empty() {
            let mut events = Vec::with_capacity(pattern.declarations.len());
            for (index, event) in pattern.declarations.iter().enumerate() {
                let location = sites.and_then(|sites| sites.declarations.get(index));
                let site = TemplateSite {
                    span: location.and_then(|s| s.span),
                    owner: location
                        .and_then(|s| s.owner.as_ref())
                        .map(|o| self.store.site_owners().register(o)),
                };
                events.push(match event {
                    SlotDeclaration::Guard { receiver, fixed } => {
                        let (key, _) = contracts[*receiver];
                        let output = ConstructionOutput::from_pattern_output(
                            fixed.as_ref().unwrap_or(&pattern.output),
                        );
                        Authored::Guard {
                            key,
                            receiver: TirSlotReceivingType::new(output, site, false),
                            inherited: fixed.is_none(),
                        }
                    }
                    SlotDeclaration::Read {
                        fallback,
                        receiver,
                        inherited,
                        declares_default,
                    } => {
                        let (key, contract) = contracts[*receiver];
                        Authored::Read {
                            fallback: fallback
                                .as_ref()
                                .map(ConstructionOutput::from_pattern_output),
                            key,
                            receiver: contract.at_read(site, *declares_default),
                            inherited: *inherited,
                        }
                    }
                    SlotDeclaration::EndGuard => Authored::EndGuard,
                });
            }
            self.store.set_slot_declarations(template, events);
        }
        let schema = collect_tir_slot_schema(self.store, template)?;
        // Like authored inserts, rebuilt inserts need their completed schema
        // for re-projection even when the body declares no open key.
        if schema.has_any_slots() || matches!(pattern.kind, TemplatePatternKind::SlotInsert(_)) {
            self.store.remember_completed_slot_schema(
                TemplateTirReference {
                    root: template,
                    phase: TemplateTirPhase::Finalized,
                    context,
                },
                Rc::new(schema),
            );
        }
        Ok(())
    }

    /// Rebuilds one pattern piece list as a sequence root in this module's TIR.
    fn pieces_root(
        &mut self,
        pieces: &[TemplatePiece<LocalLeaves>],
        output: ConstructionOutput,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let mut children = Vec::with_capacity(pieces.len());
        for piece in pieces {
            children.push(match piece {
                // An insert's text is its authored body, whose layout routing discards.
                TemplatePiece::Text(ConstStringValue::Text(text)) if self.authored_body => {
                    self.text_id_node(*text, TemplateSegmentOrigin::Body)
                }
                _ => self.piece(piece, output)?,
            });
        }
        super::render_unit::prepare_rebuilt_slot_loop_aggregate_wrapper(
            self.store,
            &mut children,
            output,
        )?;
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence { children },
            self.span,
        )))
    }

    fn piece(
        &mut self,
        piece: &TemplatePiece<LocalLeaves>,
        output: ConstructionOutput,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        match piece {
            TemplatePiece::Text(value) => self.text(value),
            TemplatePiece::Provenance(provenance) => Ok(self.store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::Provenance(provenance.clone()),
                self.span,
            ))),
            TemplatePiece::Slot(slot) => {
                let mut placeholder = self.slot(slot);
                // An insert's optional read is still direct: its receiver decides whether to
                // take the option or its present payload.
                let mut present_payload_binding = None;
                if self.insert
                    && placeholder
                        .parameter
                        .is_some_and(|parameter| self.type_environment.is_option(parameter.type_id))
                {
                    present_payload_binding = self.interpolation_path(PRESENT_BINDING)?;
                    placeholder.read_item = self.interpolation_path(ITEM_BINDING)?;
                }
                let mut node =
                    TemplateIrNode::new(TemplateIrNodeKind::Slot { placeholder }, self.span);
                node.present_payload_binding = present_payload_binding;
                Ok(self.store.push_node(node))
            }
            TemplatePiece::InsertValue { value, whole } => {
                // A body's only child stays a direct interpolation for the importer's receiver.
                let present_payload_binding = if *whole {
                    None
                } else {
                    self.interpolation_path(PRESENT_BINDING)?
                };
                // Routing stamps the store or splice role for the receiver.
                let expression = self.expression_builder.constant(
                    value.value,
                    value.type_id,
                    self.span,
                    ValueMode::ImmutableOwned,
                )?;
                let mut node = TemplateIrNode::new(
                    TemplateIrNodeKind::DynamicExpression {
                        expression: expression.id(),
                        origin: TemplateSegmentOrigin::Head,
                        site_id: self.store.next_expression_site_id(),
                    },
                    self.span,
                );
                node.present_payload_binding = present_payload_binding;
                Ok(self.store.push_node(node))
            }
            TemplatePiece::InsertChild { body } => self.child(body, output),
            TemplatePiece::InsertControl { body } => self.control(body, output),
            TemplatePiece::SuppliedGuard { key, body } => {
                self.guard_path.push(*key);
                let path = self.guard_path.clone();
                let inert = self.take_matching_inert_occurrences(&path);
                let mut extras = Vec::with_capacity(inert.len());
                for slot_key in inert {
                    extras.push(self.inert_conditional_slot(slot_key, output)?);
                }
                let body_edge = match body.as_slice() {
                    [child @ TemplatePiece::InsertChild { .. }] if extras.is_empty() => {
                        self.piece(child, output)?
                    }
                    _ => {
                        let root = self.pieces_root(body, output)?;
                        let root = self.append_sequence_children(root, extras)?;
                        let summary = summarize_existing_root(self.store, root)?;
                        self.child_edge(root, summary, output, self.span, LocalChild::Guard, None)
                    }
                };
                self.guard_path.pop();
                Ok(self.store.push_node(TemplateIrNode::new(
                    TemplateIrNodeKind::SuppliedGuard {
                        key: *key,
                        body: body_edge,
                    },
                    self.span,
                )))
            }
            TemplatePiece::Splice(value) => {
                let expression = self.expression_builder.constant(
                    *value,
                    output.result_type(),
                    self.span,
                    ValueMode::ImmutableOwned,
                )?;
                let mut node = TemplateIrNode::new(
                    TemplateIrNodeKind::DynamicExpression {
                        expression: expression.id(),
                        origin: TemplateSegmentOrigin::Head,
                        site_id: self.store.next_expression_site_id(),
                    },
                    self.span,
                );
                node.ordered_role = Some(OrderedContributionRole::SpliceElements);
                Ok(self.store.push_node(node))
            }
            TemplatePiece::Member {
                output,
                inline,
                body,
            } => {
                let output = ConstructionOutput::from_pattern_output(output);
                let root = self.pieces_root(body, output)?;
                let summary = summarize_existing_root(self.store, root)?;
                Ok(self.child_edge(
                    root,
                    summary,
                    output,
                    self.span,
                    LocalChild::Member { inline: *inline },
                    None,
                ))
            }
            TemplatePiece::Group {
                output,
                body,
                escape_html,
            } => {
                let output = ConstructionOutput::from_pattern_output(output);
                let root = self.pieces_root(body, output)?;
                if *escape_html {
                    self.store.node_mut(root)?.escape_html = true;
                    return Ok(root);
                }
                let summary = summarize_existing_root(self.store, root)?;
                Ok(self.child_edge(root, summary, output, self.span, LocalChild::Group, None))
            }
            TemplatePiece::SlotLoop {
                key,
                output: loop_output,
                source,
                bindings,
                value_lane,
                step,
                body,
            } => {
                let loop_output = ConstructionOutput::from_pattern_output(loop_output);
                let ConstructionOutput::Ordered {
                    collection_type,
                    element_type,
                } = loop_output
                else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Published slot loop pattern lost its ordered source output.",
                    )
                    .into());
                };
                let source_output = loop_output.slot_loop_source(*value_lane);
                let source_root = self.pieces_root(source, source_output)?;
                let source = self.push_slot_source_child(source_root, source_output, self.span)?;
                let occurrence = self.store.next_slot_occurrence_id();
                let item = if bindings.item {
                    Some((self.loop_binding_path("item", occurrence)?, element_type))
                } else {
                    None
                };
                let index = if bindings.index {
                    Some((
                        self.loop_binding_path("index", occurrence)?,
                        builtin_type_ids::fixed_scalar(FixedScalar::I32),
                    ))
                } else {
                    None
                };
                self.loop_bindings.push(LoopBindingContext { item, index });
                let body_result = self.pieces_root(body, output);
                self.loop_bindings.pop();
                let body = body_result?;
                self.slot_loop_node(
                    *key,
                    collection_type,
                    element_type,
                    source,
                    item,
                    index,
                    *value_lane,
                    *step,
                    body,
                    self.span,
                )
            }
            TemplatePiece::BindingTest { read, test, body } => {
                let test = test.try_map(
                    |&type_id| {
                        let occurrence = self.store.next_slot_occurrence_id();
                        self.loop_binding_path("capture", occurrence)
                            .map(|path| (path, type_id))
                    },
                    |constant| Ok(constant.clone()),
                    |&tag| Ok(tag),
                )?;
                self.push_capture_binding(&test);
                let body_result = self.pieces_root(body, output);
                self.pop_capture_binding(&test);
                let body = body_result?;
                self.binding_test_node(read, test, body, self.span)
            }
            TemplatePiece::LoopHead {
                output: aggregate_output,
                aggregate,
                wrapper,
            } => {
                let aggregate_output = ConstructionOutput::from_pattern_output(aggregate_output);
                let aggregate = self.pieces_root(aggregate, aggregate_output)?;
                let marker = self.enter_loop_wrapper();
                let root = self.pieces_root(wrapper, output);
                self.loop_markers.pop();
                let root = root?;
                let summary = summarize_existing_root(self.store, root)?;
                let receiver =
                    self.child_edge(root, summary, output, self.span, LocalChild::Group, None);
                self.loop_head_node(aggregate, aggregate_output, receiver, marker, self.span)
            }
            TemplatePiece::LoopAggregate => Ok(self.loop_aggregate()?),
            TemplatePiece::LoopItem { role, read } => {
                self.loop_binding_read(false, read, output, *role)
            }
            TemplatePiece::LoopIndex {
                role,
                level,
                coerced,
            } => self.loop_binding_read(true, &index_read(*level, *coerced), output, *role),
        }
    }

    /// A guard or insert child is a distinct contribution even when it emits
    /// no bytes. Rebuild the selected pieces, never the donor's expressions.
    fn child(
        &mut self,
        pieces: &[TemplatePiece<LocalLeaves>],
        output: ConstructionOutput,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let root = self.pieces_root(pieces, output)?;
        let summary = summarize_existing_root(self.store, root)?;
        let template = self.store.push_template(TemplateIr::new(
            root,
            Style::default(),
            TemplateType::String,
            summary,
            self.span,
        ));
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::ChildTemplate {
                reference: TemplateTirChildReference::new(
                    template,
                    TemplateTirPhase::Finalized,
                    TemplateViewContext::default(),
                ),
            },
            self.span,
        )))
    }

    /// Rebuilds what an insert's authored control selected as a control body again, so
    /// routing treats it as it treats a local one.
    fn control(
        &mut self,
        pieces: &[TemplatePiece<LocalLeaves>],
        output: ConstructionOutput,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let body = self.pieces_root(pieces, output)?;
        let selected = self.expression_builder.bool(
            self.const_values,
            true,
            self.span,
            ValueMode::ImmutableOwned,
        )?;
        let selector_site_id = self.store.next_expression_site_id();
        let root = self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Conditional {
                selector: Box::new(TemplateBranchSelector::Bool(selected.id())),
                selector_site_id,
                body,
            },
            self.span,
        ));
        let summary = summarize_existing_root(self.store, root)?;
        Ok(self.child_edge(root, summary, output, self.span, LocalChild::Guard, None))
    }

    fn push_slot_source_child(
        &mut self,
        root: TemplateIrNodeId,
        output: ConstructionOutput,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let summary = summarize_existing_root(self.store, root)?;
        let mut template =
            TemplateIr::new(root, Style::default(), TemplateType::String, summary, span);
        template.output = output;
        let template_id = self.store.push_template(template);
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::ChildTemplate {
                reference: TemplateTirChildReference::new(
                    template_id,
                    TemplateTirPhase::Parsed,
                    TemplateViewContext::default(),
                ),
            },
            span,
        )))
    }

    /// A hidden name of one direct interpolation. Only a consumer rebuild interns names, since
    /// a local insert keeps its authored template.
    fn interpolation_path(&mut self, name: &str) -> Result<Option<PathId>, ExpressionParseError> {
        let RebuildPaths::Consumer(path_fork) = &mut self.paths else {
            return Ok(None);
        };
        let path = path_fork
            .try_intern_child(PathId::ROOT, self.string_table.intern(name))
            .ok_or_else(token_lexical::logical_path_capacity)?;
        Ok(Some(path))
    }

    fn loop_binding_path(
        &mut self,
        role: &str,
        occurrence: SlotOccurrenceId,
    ) -> Result<PathId, ExpressionParseError> {
        let component = self
            .string_table
            .intern(&format!("$slot_loop_{role}_{}", occurrence.index()));
        let RebuildPaths::Consumer(path_fork) = &mut self.paths else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Published slot loop rebuild has no consumer path interner.",
            )
            .into());
        };
        Ok(path_fork
            .try_intern_child(PathId::ROOT, component)
            .ok_or_else(token_lexical::logical_path_capacity)?)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the loop key, source types, source occurrence, bindings and body are distinct authored facts"
    )]
    fn slot_loop_node(
        &mut self,
        key: SlotKey,
        collection_type: TypeId,
        element_type: TypeId,
        source: TemplateIrNodeId,
        item: Option<(PathId, TypeId)>,
        index: Option<(PathId, TypeId)>,
        value_lane: bool,
        step: NonZeroI64,
        body: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let declaration = |(id, type_id): (PathId, TypeId)| Declaration {
            id,
            type_id,
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: span,
            config_contract: None,
        };
        let header = TemplateLoopHeader::SlotCollection {
            bindings: Box::new(LoopBindings {
                item: item.map(declaration),
                index: index.map(declaration),
            }),
        };
        let header_sites = self.store.allocate_loop_header_expression_sites(&header);
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Loop {
                header,
                header_sites,
                body,
                aggregate_wrapper: None,
                slot_source: Some(Box::new(TirSlotLoopSource {
                    key,
                    source,
                    collection_type,
                    element_type,
                    value_lane,
                    step,
                    // The pattern positions the dependencies beside the loop, as its own piece.
                    step_provenance: SyntheticInterfaceProvenance::empty(),
                })),
            },
            span,
        )))
    }

    /// Opens a loop head's wrapper. Every read of its aggregate shares the returned marker.
    fn enter_loop_wrapper(&mut self) -> TemplateIrNodeId {
        let marker = self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::AggregateOutput,
            None,
        ));
        self.loop_markers.push(marker);
        marker
    }

    fn loop_aggregate(&self) -> Result<TemplateIrNodeId, InfrastructureFailure> {
        self.loop_markers.last().copied().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A stored aggregate marker sits outside every loop head.",
            )
        })
    }

    /// Rebuilds a loop head around its stored iterations.
    ///
    /// WHAT: a loop of one trip, whose body is every contribution the iterations made.
    /// WHY: publication already ran the iterations. What remains is that the head renders once
    ///      and only for output, which is how folding and lowering treat any loop head.
    fn loop_head_node(
        &mut self,
        aggregate: TemplateIrNodeId,
        aggregate_output: ConstructionOutput,
        receiver: TemplateIrNodeId,
        marker: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let TemplateIrNodeKind::ChildTemplate { reference } = &self.store.node_mut(receiver)?.kind
        else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "A rebuilt loop head was not a child template"
            );
        };
        let head = reference.root;
        self.store
            .record_loop_head(head, marker, aggregate_output, 0);
        let wrapper = self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: vec![receiver],
            },
            span,
        ));
        let mut bound = |value| {
            let value = FixedScalarValue::signed(FixedScalar::I32, value)
                .expect("a one-trip loop bound fits I32");
            self.expression_builder
                .fixed_scalar(self.const_values, value, span, ValueMode::ImmutableOwned)
                .map(|bound| bound.id())
        };
        let header = TemplateLoopHeader::Range {
            bindings: Box::new(LoopBindings {
                item: None,
                index: None,
            }),
            range: Box::new(RangeLoopSpec {
                start: bound(0)?,
                end: bound(1)?,
                end_kind: RangeEndKind::Exclusive,
                step: None,
                domain: NumericScalar::Fixed(FixedScalar::I32),
                fast_math: false,
            }),
        };
        let header_sites = self.store.allocate_loop_header_expression_sites(&header);
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Loop {
                header,
                header_sites,
                body: aggregate,
                aggregate_wrapper: Some(wrapper),
                slot_source: None,
            },
            span,
        )))
    }

    /// A present capture is the next lexical binding its body can read by level.
    fn push_capture_binding(&mut self, test: &LocalBindingTest) {
        if let BindingTest::Present(capture) = test {
            self.loop_bindings.push(LoopBindingContext {
                item: Some(*capture),
                index: None,
            });
        }
    }

    fn pop_capture_binding(&mut self, test: &LocalBindingTest) {
        if matches!(test, BindingTest::Present(_)) {
            self.loop_bindings.pop();
        }
    }

    fn binding_test_node(
        &mut self,
        read: &BindingRead<LocalLeaves>,
        test: LocalBindingTest,
        body: TemplateIrNodeId,
        span: Option<SourceSpan>,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let (subject, subject_type) =
            self.binding_value(false, read, span, ValueMode::ImmutableReference)?;
        let selector = TemplateBranchSelector::for_binding_test(
            test,
            subject,
            subject_type,
            span,
            self.expression_builder,
            self.const_values,
        )?;
        let selector_site_id = self.store.next_expression_site_id();
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Conditional {
                selector: Box::new(selector),
                selector_site_id,
                body,
            },
            span,
        )))
    }

    /// The expression a read denotes, built over its lexical binding with ordinary typed field
    /// accesses, and that expression's type.
    fn binding_value(
        &mut self,
        index: bool,
        read: &BindingRead<LocalLeaves>,
        span: Option<SourceSpan>,
        value_mode: ValueMode,
    ) -> Result<(OwnedExpr, TypeId), ExpressionParseError> {
        let broken = |message: &'static str| {
            InfrastructureFailure::internal(CompilerStage::AstConstruction, message)
        };
        let context = self
            .loop_bindings
            .get(read.level as usize)
            .ok_or_else(|| broken("Slot read reached rebuild without a lexical binding."))?;
        let (path, mut type_id) = if index { context.index } else { context.item }
            .ok_or_else(|| broken("Slot read reached rebuild without its declared binding."))?;
        let mut expression = self
            .expression_builder
            .reference_with_type_id(path, type_id, span, value_mode)?;
        for &selector in &read.fields {
            let (name, common_index, result) = match selector {
                LocalBindingField::Common(index) => {
                    let field = self
                        .type_environment
                        .fields_for(type_id)
                        .and_then(|fields| fields.get(index as usize))
                        .ok_or_else(|| {
                            broken("Slot field read lost its field in the owner type.")
                        })?;
                    let name = self
                        .paths
                        .get()
                        .component(field.name)
                        .ok_or_else(|| broken("Slot field read lost its field name."))?;
                    (name, Some(index), field.type_id)
                }
                LocalBindingField::Promised { name, type_id } => (name, None, type_id),
            };
            type_id = result;
            expression = self.expression_builder.field_access(
                expression,
                name,
                common_index,
                type_id,
                span,
                value_mode,
            )?;
        }
        if let Some(coerced) = read.coerced {
            expression = self.expression_builder.coerced(expression, coerced)?;
            type_id = coerced;
        }
        Ok((expression, type_id))
    }

    fn loop_binding_read(
        &mut self,
        index: bool,
        read: &BindingRead<LocalLeaves>,
        output: ConstructionOutput,
        role: Option<OrderedContributionRole>,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let (expression, ty) =
            self.binding_value(index, read, self.span, ValueMode::ImmutableOwned)?;
        let mut node = TemplateIrNode::new(
            TemplateIrNodeKind::DynamicExpression {
                expression: expression.id(),
                origin: TemplateSegmentOrigin::Head,
                site_id: self.store.next_expression_site_id(),
            },
            self.span,
        );
        if self.authored_body && self.type_environment.is_option(ty) {
            node.present_payload_binding = self.interpolation_path(PRESENT_BINDING)?;
        }
        // A role only places a value in an ordered output.
        node.ordered_role = output
            .is_ordered()
            .then(|| role.unwrap_or(OrderedContributionRole::StoreOne));
        Ok(self.store.push_node(node))
    }

    fn text(&mut self, value: &ConstStringValue) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let pieces = match value {
            ConstStringValue::Text(text) => {
                return Ok(self.text_id_node(*text, TemplateSegmentOrigin::Head));
            }
            ConstStringValue::Pieces(pieces) => pieces,
        };
        let expression = structural_string(
            self.expression_builder,
            self.const_values,
            pieces.clone(),
            self.span,
            &ValueMode::ImmutableReference,
        )?;
        let site_id = self.store.next_expression_site_id();
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::DynamicExpression {
                expression: expression.id(),
                origin: TemplateSegmentOrigin::Head,
                site_id,
            },
            self.span,
        )))
    }

    fn text_node(&mut self, text: &str) -> TemplateIrNodeId {
        let text_id = self.string_table.intern(text);
        self.text_id_node(text_id, TemplateSegmentOrigin::Head)
    }

    fn text_id_node(&mut self, text: StringId, origin: TemplateSegmentOrigin) -> TemplateIrNodeId {
        let byte_len = self.string_table.resolve(text).len();
        self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Text {
                text,
                byte_len,
                origin,
            },
            self.span,
        ))
    }

    fn slot(&mut self, slot: &TemplateSlot<LocalLeaves>) -> TirSlotPlaceholder {
        let mut placeholder = TirSlotPlaceholder::new(
            slot.key,
            self.store.next_slot_occurrence_id(),
            slot.default.as_ref().map(|default| default.value),
        );
        if let Some(value) = self.parameters.iter().find(|v| v.key == slot.key) {
            placeholder.parameter = Some(value.parameter);
            placeholder.default = value.default;
        }
        placeholder
    }
}
