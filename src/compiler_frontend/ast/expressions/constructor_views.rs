//! AST-owned constructor parameter semantic views.
//!
//! Common fields and the selected payload remain borrowed until a parser or numeric
//! retention boundary needs independent slot facts.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{
    ChoiceVariantPayload, Declaration, DeclarationValue,
};
use crate::compiler_frontend::ast::expressions::call_validation::ParameterDefault;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::OwnedExpr;
use crate::compiler_frontend::datatypes::definitions::FieldDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;

/// A unified constructor either finishes here or resumes its retained numeric operand at the body root.
pub(crate) enum ParsedConstructorExpression {
    Value(OwnedExpr),
    RetainedOperand(ExpressionRpnItem),
}

/// One constructor slot's type, identity and optional declaration-owned default.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ConstructorField {
    pub name: PathId,
    pub type_id: TypeId,
    pub default_value: Option<ParameterDefault>,
}

/// The ordered common and selected payload slices. Declaration defaults accompany substituted
/// semantic types when both representations have the same shape.
pub(crate) struct ConstructorFieldViews<'a> {
    common: ConstructorFieldSlice<'a>,
    payload: ConstructorFieldSlice<'a>,
}

struct ConstructorFieldSlice<'a> {
    declarations: Option<&'a [Declaration]>,
    definitions: &'a [FieldDefinition],
}

impl<'a> ConstructorFieldViews<'a> {
    pub(crate) fn new(
        context: &'a ScopeContext,
        environment: &'a TypeEnvironment,
        nominal_path: PathId,
        type_id: TypeId,
        variant: Option<usize>,
    ) -> Self {
        let declarations = context
            .resolved_struct_fields_by_path
            .as_ref()
            .and_then(|all| all.get(&nominal_path))
            .map(|fields| fields.as_slice());
        let definitions = environment.fields_for(type_id).unwrap_or(&[]);
        let shell = variant
            .and_then(|index| {
                context
                    .choice_variant_shells_by_path
                    .as_ref()
                    .and_then(|all| all.get(&nominal_path))
                    .and_then(|variants| variants.get(index))
            })
            .and_then(|variant| match &variant.payload {
                ChoiceVariantPayload::Unit => None,
                ChoiceVariantPayload::Record { fields } => Some(fields.as_slice()),
            });
        let payload = variant
            .and_then(|index| {
                environment
                    .variants_for(type_id)
                    .and_then(|variants| variants.get(index))
            })
            .map(|variant| variant.payload.as_ref())
            .unwrap_or(&[]);
        Self {
            common: ConstructorFieldSlice {
                declarations,
                definitions,
            },
            payload: ConstructorFieldSlice {
                declarations: shell,
                definitions: payload,
            },
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.common.len() + self.payload.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True when the local member shell exists before strict `update_nominal_members` has
    /// published exact field types into `TypeEnvironment`.
    pub(crate) fn has_provisional_types(&self) -> bool {
        self.common.has_provisional_types() || self.payload.has_provisional_types()
    }

    /// A constructor writes every effective field, even one supplied by a default.
    pub(crate) fn first_inaccessible_field(
        &self,
        context: &ScopeContext,
        environment: &TypeEnvironment,
    ) -> Option<(PathId, Option<SourceSpan>)> {
        [&self.common, &self.payload]
            .into_iter()
            .find_map(|fields| {
                if let Some(declarations) = fields.declarations {
                    declarations
                        .iter()
                        .find(|field| !context.can_access_field(environment, field.id))
                        .map(|field| (field.id, field.binding_span))
                } else {
                    fields
                        .definitions
                        .iter()
                        .find(|field| !context.can_access_field(environment, field.name))
                        .map(|field| (field.name, field.span))
                }
            })
    }

    pub(crate) fn get(&self, slot: usize) -> Option<ConstructorField> {
        let (fields, slot) = self.field_slice(slot);
        fields.get(slot)
    }

    /// Use the authored binding token, not a reconstructed span from a substituted field.
    pub(crate) fn declaration_name_span(&self, slot: usize) -> Option<SourceSpan> {
        let (fields, slot) = self.field_slice(slot);
        fields.declarations?.get(slot)?.binding_span
    }

    fn field_slice(&self, slot: usize) -> (&ConstructorFieldSlice<'a>, usize) {
        let common_len = self.common.len();
        if slot < common_len {
            (&self.common, slot)
        } else {
            (&self.payload, slot - common_len)
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = ConstructorField> + '_ {
        (0..self.len()).map(|slot| self.get(slot).expect("slot is bounded by the view length"))
    }

    pub(crate) fn record_views(&self) {
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(
            FrontendCounter::CensusConstructorFieldViewsCreated,
            self.len(),
        );
    }
}

impl ConstructorFieldSlice<'_> {
    fn has_provisional_types(&self) -> bool {
        self.declarations
            .is_some_and(|fields| !fields.is_empty() && fields.len() != self.definitions.len())
    }

    fn len(&self) -> usize {
        self.declarations
            .map_or(self.definitions.len(), |fields| fields.len())
    }

    fn get(&self, slot: usize) -> Option<ConstructorField> {
        if let Some(declarations) = self.declarations {
            let declaration = declarations.get(slot)?;
            let type_id = if declarations.len() == self.definitions.len() {
                self.definitions[slot].type_id
            } else {
                declaration.type_id
            };
            let default_value = match &declaration.value {
                DeclarationValue::Default(value) => Some(ParameterDefault::Folded(*value)),
                DeclarationValue::PendingDefault | DeclarationValue::Initializer(_) => {
                    Some(ParameterDefault::PendingField(declaration.id))
                }
                DeclarationValue::Absent
                | DeclarationValue::PendingConstant
                | DeclarationValue::Shell(_) => None,
            };
            Some(ConstructorField {
                name: declaration.id,
                type_id,
                default_value,
            })
        } else {
            self.definitions.get(slot).map(|field| ConstructorField {
                name: field.name,
                type_id: field.type_id,
                default_value: None,
            })
        }
    }
}
