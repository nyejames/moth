//! Rebuilds selected local patterns in their original TIR store and imported
//! text projections in the consumer's store. Local slots get fresh occurrences.
//!
//! Imported constants carry unresolved text slots as owned `PublicConstTemplate`
//! projections. Ordered runs and donor-local slot identities never cross that boundary.
//! WHY: head composition, child wrappers and slot routing attach their semantics only to
//!      `ExpressionOperationView::Template` values. A bare `Constant` reference would drop the
//!      wrapper and insert structure, so the reference has to be a template again.

use super::{ConstructionOutput, FoldedConstTemplatePiece};
use crate::compiler_frontend::ast::const_values::const_execution::{
    publish_eager_ordered, reserve_ordered_members,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template_folding::FoldedOrderedMembers;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use std::cell::RefCell;
use std::rc::Rc;

use super::ids::{TemplateIrId, TemplateIrNodeId};
use super::node::{TemplateIr, TemplateIrNode, TemplateIrNodeKind, TirSlotPlaceholder};
use super::overlays::TemplateViewContext;
use super::refs::{TemplateTirChildReference, TemplateTirReference, TemplateWrapperReference};
use super::store::TemplateIrStore;
use super::summary::{summarize_existing_root, summarize_with_completed_children};
use super::view::TemplateTirPhase;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValueMetadata, StoredConstTemplate,
};
use crate::compiler_frontend::ast::const_values::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView,
};
use crate::compiler_frontend::ast::expressions::expression_types::ConstValueKind;
use crate::compiler_frontend::ast::file_value_resolution::structural_string;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, Template, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::tir::node::InsertRouteSource;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, OwnedFoldedStringPiece, PublicConstTemplate, PublicConstTemplateKind,
    PublicConstTemplatePiece, PublicConstTemplateSlot, PublicTemplateSlotKey,
};
use crate::compiler_frontend::paths::module_resources::{ModuleResourceTable, ResourceId};
use crate::compiler_frontend::paths::resource_identity::StableResourceOriginId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashSet;

/// Builds the `Template` expression payload for one imported const-template constant.
///
/// Returns `Ok(None)` when `value` is not a `Template` payload, so callers can keep the plain
/// constant path for every other payload.
///
/// WHAT: rebuilds the public projection once per `ConstValueId` per module, then reuses the
///       memoised TIR root for every later reference.
/// WHY: all references to one constant must share one TIR root, matching the single authored
///      initializer that imported references inline.
pub(crate) fn rebuild_const_template_reference(
    value: ConstValueId,
    store: &mut TemplateIrStore,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    module_resources: Option<&RefCell<ModuleResourceTable>>,
    string_table: &mut StringTable,
    span: Option<SourceSpan>,
) -> Result<Option<Template>, ExpressionParseError> {
    if let Some(ConstValuePayload::Template {
        template:
            StoredConstTemplate::Local {
                authored,
                output,
                schema,
                kind,
            },
        ..
    }) = const_values.payload(value)
    {
        let authored = expression_builder.view(*authored)?;
        let ExpressionOperationView::Template(template) = authored.operation() else {
            return Err(InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                "Local wrapper content lost its authored construction.",
            )
            .into());
        };
        debug_assert_eq!(authored.value_type_id()?, output.result_type());
        debug_assert!(schema.has_any_slots() || matches!(kind, ConstValueKind::SlotInsertTemplate));
        let mut template = template.clone();
        template.span = span.or(template.span);
        store.remember_completed_slot_schema(template.tir_reference, std::rc::Rc::clone(schema));
        store.remember_stored_template_kind(
            template.tir_reference,
            if matches!(kind, ConstValueKind::SlotInsertTemplate) {
                crate::compiler_frontend::ast::templates::template::StoredTemplateKind::Insert
            } else {
                crate::compiler_frontend::ast::templates::template::StoredTemplateKind::OpenWrapper
            },
        );
        return Ok(Some(template));
    }
    let root = match store.rebuilt_const_template_root(value) {
        Some(root) => root,
        None => {
            let Some(ConstValuePayload::Template {
                template:
                    StoredConstTemplate::Portable {
                        projection,
                        authored_insert,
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
            let template = projection.clone();
            let root = Rebuild {
                store: &mut *store,
                expression_builder: &mut *expression_builder,
                const_values: &mut *const_values,
                module_resources,
                string_table: &mut *string_table,
                span,
            }
            .template(&template)?;
            if let Some(source) = local_source {
                store.template_mut(root)?.insert_route_source = source;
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
    Group(Option<super::ids::TemplateWrapperSetId>),
}

/// Borrowed services for one rebuild pass.
struct Rebuild<'a> {
    store: &'a mut TemplateIrStore,
    expression_builder: &'a mut AstExpressionBuilder,
    const_values: &'a mut ConstValueStore,
    module_resources: Option<&'a RefCell<ModuleResourceTable>>,
    string_table: &'a mut StringTable,
    span: Option<SourceSpan>,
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
    pieces: Vec<FoldedConstTemplatePiece>,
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
    let mut completed = FxHashSet::default();
    ir.root = Rebuild {
        store,
        expression_builder,
        const_values,
        module_resources: None,
        string_table,
        span: template.span,
    }
    .local_root(pieces, ir.output, &mut completed)?;
    ir.summary = summarize_with_completed_children(store, ir.root, &mut completed)?;
    ir.conditional_child_wrapper_set = None;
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
                Piece::Members(run) => {
                    let members = match Rc::try_unwrap(run) {
                        Ok(members) => members,
                        Err(shared) => {
                            let mut members = FoldedOrderedMembers {
                                work: shared.work.clone(),
                                ..Default::default()
                            };
                            reserve_ordered_members(&mut members, shared.values.len())?;
                            members.values.extend_from_slice(&shared.values);
                            members
                        }
                    };
                    let ty = output.result_type();
                    let value = publish_eager_ordered(
                        self.const_values,
                        self.string_table,
                        ConstValueMetadata::resolved(ty, self.span, ValueMode::ImmutableOwned),
                        members,
                    )?;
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
                Piece::LocalSlot(source) => {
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
                } => {
                    self.local_child(body, output, span, LocalChild::Member { inline }, completed)?
                }
                Piece::Group {
                    body,
                    output,
                    wrappers,
                    span,
                } => self.local_child(
                    body,
                    output,
                    span.or(self.span),
                    LocalChild::Group(wrappers),
                    completed,
                )?,
                Piece::SuppliedGuard { key, body, span } => {
                    let body =
                        self.local_child(body, output, span, LocalChild::Guard, completed)?;
                    self.store.push_node(TemplateIrNode::new(
                        TemplateIrNodeKind::SuppliedGuard { key, body },
                        span,
                    ))
                }
                Piece::Resource(_) | Piece::SiteRoot => {
                    let anchor = if let Piece::Resource(resource) = piece {
                        ConstStringPiece::Resource(resource)
                    } else {
                        ConstStringPiece::SiteRoot
                    };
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
                Piece::Slot { .. } | Piece::InsertChild { .. } => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Portable slot in a local collection pattern.",
                    )
                    .into());
                }
            };
            children.push(node);
        }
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
    ) -> Result<TemplateIrNodeId, TemplateError> {
        let root = self.local_root(pieces, output, completed)?;
        let summary = summarize_with_completed_children(self.store, root, completed)?;
        let mut child =
            TemplateIr::new(root, Style::default(), TemplateType::String, summary, span);
        child.output = output;
        match role {
            LocalChild::Member { inline } => child.is_receiver_application = inline,
            LocalChild::Group(wrappers) => child.conditional_child_wrapper_set = wrappers,
            LocalChild::Guard => {}
        }
        let child = self.store.push_template(child);
        completed.insert(child);
        let reference = TemplateTirChildReference::new(
            child,
            TemplateTirPhase::Finalized,
            TemplateViewContext::default(),
        );
        let mut edge = TemplateIrNode::new(
            TemplateIrNodeKind::ChildTemplate {
                reference,
                occurrence_id: self.store.next_child_template_occurrence_id(),
            },
            span,
        );
        if matches!(role, LocalChild::Member { .. }) {
            edge.ordered_role = Some(OrderedContributionRole::StoreOne);
        } else {
            edge.inherits_slot_contract = true;
            // Undecorated groups exist to retain a fixed receiver. A later
            // fill may again need its own selected membership proof.
            edge.is_head_receiver_application = matches!(role, LocalChild::Group(None));
        }
        Ok(self.store.push_node(edge))
    }

    fn template(
        &mut self,
        template: &PublicConstTemplate,
    ) -> Result<TemplateIrId, ExpressionParseError> {
        let root = self.pieces_root(&template.pieces)?;
        let kind = match &template.kind {
            PublicConstTemplateKind::Wrapper => TemplateType::String,
            PublicConstTemplateKind::SlotInsert(key) => {
                TemplateType::SlotInsert(slot_key(key, self.string_table))
            }
        };
        let summary = summarize_existing_root(self.store, root)?;
        let mut template_ir = TemplateIr::new(root, Style::default(), kind, summary, self.span);
        if matches!(template.kind, PublicConstTemplateKind::SlotInsert(_)) {
            template_ir.insert_route_source = InsertRouteSource::ImportedText;
        }

        let conditional_wrappers = self.wrappers(&template.conditional_child_wrappers)?;
        if !conditional_wrappers.is_empty() {
            template_ir.conditional_child_wrapper_set =
                Some(self.store.push_or_reuse_wrapper_set(&conditional_wrappers));
        }

        Ok(self.store.push_template(template_ir))
    }

    /// Rebuilds one public piece list as a sequence root in this module's TIR.
    fn pieces_root(
        &mut self,
        pieces: &[PublicConstTemplatePiece],
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let mut children = Vec::with_capacity(pieces.len());
        for piece in pieces {
            children.push(self.piece(piece)?);
        }
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence { children },
            self.span,
        )))
    }

    fn piece(
        &mut self,
        piece: &PublicConstTemplatePiece,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        match piece {
            PublicConstTemplatePiece::Text(value) => self.text(value),
            PublicConstTemplatePiece::Provenance(provenance) => {
                Ok(self.store.push_node(TemplateIrNode::new(
                    TemplateIrNodeKind::Provenance(provenance.clone()),
                    self.span,
                )))
            }
            PublicConstTemplatePiece::Slot(slot) => {
                let placeholder = self.slot(slot)?;
                Ok(self.store.push_node(TemplateIrNode::new(
                    TemplateIrNodeKind::Slot { placeholder },
                    self.span,
                )))
            }
            PublicConstTemplatePiece::InsertChild {
                skip_parent_child_wrappers,
                body,
            } => self.child(body, *skip_parent_child_wrappers),
            PublicConstTemplatePiece::SuppliedGuard { key, body } => {
                let body_edge = match body.as_slice() {
                    [child @ PublicConstTemplatePiece::InsertChild { .. }] => self.piece(child)?,
                    _ => self.child(body, false)?,
                };
                Ok(self.store.push_node(TemplateIrNode::new(
                    TemplateIrNodeKind::SuppliedGuard {
                        key: slot_key(key, self.string_table),
                        body: body_edge,
                    },
                    self.span,
                )))
            }
        }
    }

    /// A guard or insert child is a distinct contribution even when it emits
    /// no bytes. Rebuild the selected pieces, never the donor's expressions.
    fn child(
        &mut self,
        pieces: &[PublicConstTemplatePiece],
        skip_parent_child_wrappers: bool,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let root = self.pieces_root(pieces)?;
        let summary = summarize_existing_root(self.store, root)?;
        let mut style = Style::default();
        style.skip_parent_child_wrappers = skip_parent_child_wrappers;
        let template = self.store.push_template(TemplateIr::new(
            root,
            style,
            TemplateType::String,
            summary,
            self.span,
        ));
        let occurrence_id = self.store.next_child_template_occurrence_id();
        Ok(self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::ChildTemplate {
                reference: TemplateTirChildReference::new(
                    template,
                    TemplateTirPhase::Finalized,
                    TemplateViewContext::default(),
                ),
                occurrence_id,
            },
            self.span,
        )))
    }

    fn text(
        &mut self,
        value: &OwnedFoldedString,
    ) -> Result<TemplateIrNodeId, ExpressionParseError> {
        let pieces = match value {
            OwnedFoldedString::Text(text) => return Ok(self.text_node(text)),
            OwnedFoldedString::Pieces(pieces) => pieces,
        };

        // WHY: runs without resource or site-root anchors fold back to plain text, so only
        //      structural runs pay for a dynamic constant splice.
        if pieces
            .iter()
            .all(|piece| matches!(piece, OwnedFoldedStringPiece::Text(_)))
        {
            let mut text = String::new();
            for piece in pieces {
                if let OwnedFoldedStringPiece::Text(part) = piece {
                    text.push_str(part);
                }
            }
            return Ok(self.text_node(&text));
        }

        let mut projected = Vec::with_capacity(pieces.len());
        for piece in pieces {
            projected.push(match piece {
                OwnedFoldedStringPiece::Text(text) => {
                    ConstStringPiece::Text(self.string_table.intern(text))
                }
                OwnedFoldedStringPiece::Resource(origin) => {
                    ConstStringPiece::Resource(self.resource(origin)?)
                }
                OwnedFoldedStringPiece::SiteRoot => ConstStringPiece::SiteRoot,
            });
        }

        let expression = structural_string(
            self.expression_builder,
            self.const_values,
            projected,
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
        self.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Text {
                text: text_id,
                byte_len: text.len(),
                origin: TemplateSegmentOrigin::Head,
            },
            self.span,
        ))
    }

    fn slot(
        &mut self,
        slot: &PublicConstTemplateSlot,
    ) -> Result<TirSlotPlaceholder, ExpressionParseError> {
        let applied = self.wrappers(&slot.applied_child_wrappers)?;
        let child = self.wrappers(&slot.child_wrappers)?;
        let applied_set =
            (!applied.is_empty()).then(|| self.store.push_or_reuse_wrapper_set(&applied));
        let child_set = (!child.is_empty()).then(|| self.store.push_or_reuse_wrapper_set(&child));
        let default = slot
            .default
            .as_ref()
            .map(|default| self.default(default, &slot.default_provenance))
            .transpose()?;

        Ok(TirSlotPlaceholder::with_wrapper_sets(
            slot_key(&slot.key, self.string_table),
            self.store.next_slot_occurrence_id(),
            default,
            applied_set,
            child_set,
            slot.skip_parent_child_wrappers,
        ))
    }

    /// Rebuilds one imported occurrence default as a local constant String.
    ///
    /// WHAT: interns owned text and resource origins into this module's tables, then inserts the
    /// resolved `String` value into the local constant store with the donor default's
    /// synthetic-interface provenance.
    /// WHY: `TIR` keeps module-local `ConstValueId`s for its fallback path, while the
    /// public projection crosses modules with owned text/pieces and stable provenance member
    /// identities. Rebuilding the value here restores the one TIR representation without
    /// exporting donor IDs, and retaining provenance keeps the fresh local constant from
    /// reporting fewer synthetic-interface dependencies than the donor constant it replaces.
    fn default(
        &mut self,
        default: &OwnedFoldedString,
        provenance: &SyntheticInterfaceProvenance,
    ) -> Result<ConstValueId, ExpressionParseError> {
        let value = match default {
            OwnedFoldedString::Text(text) => ConstStringValue::Text(self.string_table.intern(text)),
            OwnedFoldedString::Pieces(pieces) => {
                let mut projected = Vec::with_capacity(pieces.len());
                for piece in pieces {
                    projected.push(match piece {
                        OwnedFoldedStringPiece::Text(text) => {
                            ConstStringPiece::Text(self.string_table.intern(text))
                        }
                        OwnedFoldedStringPiece::Resource(origin) => {
                            ConstStringPiece::Resource(self.resource(origin)?)
                        }
                        OwnedFoldedStringPiece::SiteRoot => ConstStringPiece::SiteRoot,
                    });
                }
                ConstStringValue::Pieces(projected)
            }
        };

        let mut metadata = ConstValueMetadata::resolved(
            builtin_type_ids::STRING,
            self.span,
            ValueMode::ImmutableOwned,
        );
        metadata.synthetic_interface_provenance = provenance.clone();
        self.const_values
            .insert_value(metadata, ConstValuePayload::String(value))
            .map_err(ExpressionParseError::from)
    }

    fn wrappers(
        &mut self,
        wrappers: &[PublicConstTemplate],
    ) -> Result<Vec<TemplateWrapperReference>, ExpressionParseError> {
        let mut references = Vec::with_capacity(wrappers.len());
        for wrapper in wrappers {
            let root = self.template(wrapper)?;
            references.push(TemplateWrapperReference::new(
                root,
                TemplateTirPhase::Finalized,
                TemplateViewContext::default(),
            ));
        }
        Ok(references)
    }

    fn resource(
        &mut self,
        origin: &StableResourceOriginId,
    ) -> Result<ResourceId, ExpressionParseError> {
        let resources = self.module_resources.ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::AstConstruction,
                "Imported structural string reference requires module file-value resolution services",
            )
        })?;
        Ok(resources
            .borrow_mut()
            .intern_origin(origin.clone(), self.span))
    }
}

fn slot_key(key: &PublicTemplateSlotKey, string_table: &mut StringTable) -> SlotKey {
    match key {
        PublicTemplateSlotKey::Default => SlotKey::Default,
        PublicTemplateSlotKey::Named(name) => SlotKey::Named(string_table.intern(name)),
        PublicTemplateSlotKey::Positional(position) => SlotKey::Positional(*position),
    }
}
