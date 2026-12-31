//! Typed destinations of one module's direct root inserts.
//!
//! WHAT: resolves the builder's destination mapping to real receivers once per module, supplies
//!       each direct root `[in name: ...]` or `[in name, value]` through the same intake a wrapper
//!       application uses, and routes the completed insert to its single folded contribution.
//! WHY: a root destination is an ordinary receiving slot without a wrapper body. Numeric literal
//!      types, collection elements, optional values and whole or body construction all come from
//!      the slot rules, never from a second copy here.

use std::rc::Rc;

use rustc_hash::FxHashMap;

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::const_execution::publish_eager_ordered;
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValueMetadata, ConstValueStore,
};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{SlotKey, Style, TemplateType};
use crate::compiler_frontend::ast::templates::template_folding::{
    OrderedTemplateItems, TemplateEmission, TemplateFoldResult,
};
use crate::compiler_frontend::ast::templates::template_head_parser::core_directives::value_slot_parameter;
use crate::compiler_frontend::ast::templates::top_level_templates::ConstFragmentValue;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::builder_root_slots::{
    BuilderRootSlotSchema, PackageTypeExport, RootSlotSupply,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::headers::parse_file_headers::TopLevelConstFragment;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::utilities::token_scan::BracketHead;
use crate::compiler_frontend::value_mode::ValueMode;

use super::node::{TemplateIr, TemplateIrNode, TemplateIrNodeKind};
use super::slot_composition::{SlotIntakeCursor, route_root_insert};
use super::slot_layout::{TemplateSite, TirSlotReceivingType, TirSlotSchema};
use super::summary::summarize_existing_root;
use super::{ConstructionOutput, StructuralInsertOperand, TemplateIrId, TemplateIrStore};

/// The destination receivers of one module and the single values already supplied to them.
pub(crate) struct RootDestinations {
    schema: Rc<TirSlotSchema>,
    supplied: FxHashMap<SlotKey, Option<SourceSpan>>,
}

/// One routed root insert, ready to fold into its destination's constant.
pub(crate) struct RootSupply {
    /// The template which builds the contribution through the destination's lane.
    pub(crate) root: TemplateIrId,
    /// The type of the published constant: the value type, or the collected collection.
    declared: TypeId,
    /// Where the authored value starts, absent for an empty body.
    pub(crate) value_span: Option<SourceSpan>,
}

impl RootDestinations {
    /// Build one receiver per distinct direct insert key. Two destinations can demand
    /// the same export but wrap it differently, so a bound export alone isn't a demand.
    pub(crate) fn new(
        slots: &BuilderRootSlotSchema,
        fragments: &[TopLevelConstFragment],
        exported: &[(PackageTypeExport, TypeId)],
        type_interner: &mut AstTypeInterner<'_>,
        strings: &StringTable,
    ) -> Result<Self, InfrastructureFailure> {
        // Destinations are declared by the builder, so they have no authored site.
        let site = TemplateSite {
            span: None,
            owner: None,
        };
        let mut schema = TirSlotSchema::default();
        for insert in fragments.iter().filter_map(|fragment| fragment.root_insert) {
            let key = SlotKey::named(insert.name);
            if schema.receiving_type(&key).is_some() {
                continue;
            }
            let Some((name, contract)) = slots.resolve(strings.resolve(insert.name)) else {
                // Unknown keys are diagnosed at the authored insert during emission.
                continue;
            };
            let environment = type_interner.environment_mut_for_derived_types();
            let Some(type_id) = contract.received.type_id(name, environment, exported)? else {
                continue;
            };
            let receiver = match contract.supply {
                RootSlotSupply::Collect => TirSlotReceivingType::new(
                    ConstructionOutput::for_parameter(type_id, environment),
                    site,
                    true,
                ),
                RootSlotSupply::Value => {
                    let parameter = value_slot_parameter(type_id, type_interner);
                    TirSlotReceivingType::for_value(parameter.lane, parameter, None, site)
                }
            };
            schema.record_receiver(&key, receiver);
        }

        Ok(Self {
            schema: Rc::new(schema),
            supplied: FxHashMap::default(),
        })
    }

    /// The intake of a direct root insert whose key names a destination.
    ///
    /// Any other head supplies nothing, so its ordinary diagnostic applies.
    pub(crate) fn receive(
        &self,
        head: &BracketHead,
        cursor: &AstCursor<'_>,
        strings: &mut StringTable,
    ) -> Result<Option<(SlotIntakeCursor, StructuralInsertOperand)>, InfrastructureFailure> {
        let Some(target) = head.insert_key(|index| cursor.token_ref_at(index)) else {
            return Ok(None);
        };
        let Some(name): Option<StringId> = cursor.token_string_id_at_in(target, strings)? else {
            return Ok(None);
        };
        let key = SlotKey::named(name);
        if self.schema.routed_argument(key).is_none() {
            return Ok(None);
        }
        Ok(Some((
            SlotIntakeCursor::ready(Rc::clone(&self.schema)),
            StructuralInsertOperand::Inline {
                opening: cursor.position(),
                key,
            },
        )))
    }

    /// Routes a completed direct root insert to its destination.
    #[allow(
        clippy::too_many_arguments,
        reason = "root routing borrows the same disjoint typing owners as a head application"
    )]
    pub(crate) fn route(
        &mut self,
        store: &mut TemplateIrStore,
        insert: TemplateIrId,
        expressions: &mut AstExpressionBuilder,
        environment: &mut TypeEnvironment,
        constants: &ConstValueStore,
        scope: &ScopeContext,
        strings: &StringTable,
    ) -> Result<RootSupply, TemplateError> {
        let Some((TemplateType::SlotInsert(key), span)) = store
            .get_template(insert)
            .map(|template| (&template.kind, template.span))
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Root destination routing received a template which is not an insert.",
            )
            .into());
        };
        let Some(receiver) = self.schema.receiving_type(key) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Root destination routing received an unregistered key.",
            )
            .into());
        };
        let (children, value_span, carrying_lane) = route_root_insert(
            store,
            insert,
            &self.schema,
            &mut self.supplied,
            expressions,
            environment,
            constants,
            scope,
            strings,
        )?;

        let content = store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence { children },
            span,
        ));
        let summary = summarize_existing_root(store, content)?;
        let mut template = TemplateIr::new(
            content,
            Style::default(),
            TemplateType::String,
            summary,
            span,
        );
        template.output = carrying_lane.unwrap_or(receiver.output);

        Ok(RootSupply {
            root: store.push_template(template),
            declared: receiver.value_type(),
            value_span,
        })
    }
}

impl RootSupply {
    /// Turns the folded lane into the constant this destination receives.
    ///
    /// Text keeps its structural string. A lane that only carries the value publishes that member
    /// unchanged, including the producer site of an empty or nonempty whole collection.
    pub(crate) fn publish(
        self,
        result: TemplateFoldResult,
        span: Option<SourceSpan>,
        const_values: &mut ConstValueStore,
        strings: &mut StringTable,
    ) -> Result<ConstFragmentValue, TemplateError> {
        let lane_mismatch = || {
            TemplateError::from(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A root destination fold did not produce its declared value.",
            ))
        };
        let is_text = self.declared == builtin_type_ids::STRING;
        let value: ConstValueId = match result.emission {
            TemplateEmission::Output(value) if is_text => {
                return Ok(ConstFragmentValue::Text(value));
            }
            TemplateEmission::NoOutput if is_text => {
                return Ok(ConstFragmentValue::empty_text(strings));
            }
            TemplateEmission::Collection {
                items: OrderedTemplateItems::Folded(items),
                collection_type,
                ..
            } => {
                if collection_type == self.declared {
                    let mut metadata = ConstValueMetadata::resolved(
                        self.declared,
                        span,
                        ValueMode::ImmutableOwned,
                    );
                    metadata.synthetic_interface_provenance = result.provenance;
                    publish_eager_ordered(const_values, strings, metadata, items)?
                } else {
                    let [member] = items.values[..] else {
                        return Err(lane_mismatch());
                    };
                    member
                }
            }
            _ => return Err(lane_mismatch()),
        };

        Ok(ConstFragmentValue::Typed {
            value,
            type_id: self.declared,
        })
    }
}
