//! Field/member-name parsing and field-access AST construction.
//!
//! WHAT: owns member token parsing and field access node construction.
//! WHY: field reads and inlined const-field reads should not be mixed with builtin or method policy.

use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use super::parse_chain::{
    StoredTemplateUse, expression_template_escape, with_stored_insert_declaration,
};
use super::{MemberStepContext, private_field_error};
use crate::compiler_frontend::ast::ast_nodes::{AstNode, Declaration, NodeKind};
use crate::compiler_frontend::ast::const_values::resolver::classify_template_from_effective_tir;
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionConstructionFailure, ExpressionOp,
    ExpressionOperationView, ExpressionView, OwnedExpr, PlaceProjectionView, SuccessShape,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{ScopeContext, ScopeDeclarationRef};
use crate::compiler_frontend::ast::templates::tir::TemplateIrStore;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{
    InvalidFieldAccessReason, InvalidTemplateStructureReason,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterId, TypeId};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::source::SourceSpan;
use moth_lexical::numeric::grammar::NumericLiteralKind;

use crate::compiler_frontend::compiler_messages::trait_keyword_diagnostics::{
    reserved_trait_keyword_error, reserved_trait_keyword_or_dispatch_mismatch_for_tag,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::traits::definitions::TraitRequirementKind;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;

#[cfg(test)]
mod tests;

// --------------------------
//  Types
// --------------------------

pub(super) struct ResolvedFieldMember {
    pub(super) field_name: StringId,
    pub(super) common_index: Option<u32>,
    pub(super) type_id: TypeId,
    pub(super) value_mode: ValueMode,
    pub(super) const_inline_value: Option<ExprId>,
}

struct FieldMemberResolution<'a> {
    /// The receiver's authored value, when one exists. A pending receiver (a retained call's
    /// result) has none, so only the type-level field facts apply and no constant projection
    /// is possible.
    receiver_value: Option<ExprId>,
    preserve_place: bool,
    receiver_type_id: TypeId,
    field_name: StringId,
    type_environment: &'a TypeEnvironment,
    resolved_struct_fields_by_path: Option<&'a FxHashMap<PathId, Vec<Declaration>>>,
    template_ir_store: Option<&'a Rc<RefCell<TemplateIrStore>>>,
    scope_context: Option<&'a ScopeContext>,
    path_fork: &'a PathInternerFork,
    expression_builder: &'a mut AstExpressionBuilder,
    const_values: &'a ConstValueStore,
    /// Points to the selected member, not the record that can legally retain a helper.
    member_span: Option<SourceSpan>,
    stored_template_use: StoredTemplateUse,
}

// --------------------------
//  Helpers
// --------------------------

fn expression_is_compile_time_constant(
    expression: ExpressionView<'_>,
    template_ir_store: &Rc<RefCell<TemplateIrStore>>,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    external_package_registry: Option<&ExternalPackageRegistry>,
) -> Result<bool, ExpressionParseError> {
    Ok(expression
        .const_value_kind_with_template_classifier(const_values, &mut |template| {
            classify_template_from_effective_tir(
                template,
                template_ir_store,
                expression_builder,
                const_values,
                external_package_registry,
            )
        })?
        .is_compile_time_value())
}

#[derive(Clone, Copy)]
enum ProjectedField {
    Expression(ExprId),
    Constant {
        owner: ConstValueId,
        id: ConstValueId,
    },
}

impl ProjectedField {
    fn materialise(
        self,
        expression_builder: &mut AstExpressionBuilder,
        const_values: &ConstValueStore,
        span: Option<crate::compiler_frontend::source::SourceSpan>,
    ) -> Result<OwnedExpr, ExpressionConstructionFailure> {
        match self {
            Self::Expression(id) => {
                let mut input = expression_builder
                    .view(id)?
                    .to_completed_input(expression_builder)?;
                input.value_mode = ValueMode::ImmutableOwned;
                input.span = span.or(input.span);
                expression_builder.commit_replacement(input)
            }
            Self::Constant { owner, id } => {
                let metadata = const_values.metadata(id).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "projected field constant outside owner",
                    )
                })?;
                let mut input = expression_builder.completed_input(
                    ExpressionOp::Constant(id),
                    SuccessShape::One(metadata.type_id),
                    span.or(metadata.span),
                    ValueMode::ImmutableOwned,
                )?;
                input.classification.contains_regular_division = metadata.contains_regular_division;
                // Configuration and import provenance may be attached to the enclosing
                // constant even when the selected leaf carries no origin of its own.
                let root = const_values.metadata(owner).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "constant projection outside owner",
                    )
                })?;
                let provenance = const_values
                    .folded_string_provenance(id)
                    .unwrap_or(Cow::Borrowed(&metadata.synthetic_interface_provenance))
                    .union(&root.synthetic_interface_provenance);
                if !provenance.is_empty() {
                    input.occurrence = Some(crate::compiler_frontend::ast::expressions::expression_store::OccurrenceFacts {
                        provenance,
                        diagnostic_spelling: None,
                    });
                }
                expression_builder.commit_replacement(input)
            }
        }
    }
}

fn with_constant_declaration<T>(
    path: &PathId,
    scope_context: Option<&ScopeContext>,
    path_fork: &PathInternerFork,
    visit: impl FnOnce(&Declaration) -> Option<T>,
) -> Option<T> {
    let scope = scope_context?;
    if let Some(declaration) = scope.top_level_declarations.get_by_path(path) {
        return visit(declaration);
    }
    let name = path_fork.component(*path)?;
    match scope.get_reference(&name)? {
        ScopeDeclarationRef::Local { declaration, .. } => visit(&declaration),
        ScopeDeclarationRef::Shared(declaration) => visit(declaration),
        ScopeDeclarationRef::PendingNumeric { .. } => None,
    }
}

fn constant_root_and_field_path(
    receiver_value: ExpressionView<'_>,
    field_name: StringId,
) -> (ExpressionView<'_>, Vec<StringId>) {
    let mut fields = vec![field_name];
    let mut current = receiver_value;
    while let ExpressionOperationView::FieldAccess { base, field, .. } = current.operation() {
        fields.push(field);
        current = base;
    }
    fields.reverse();
    (current, fields)
}

fn project_constant_fields(
    mut current: ConstValueId,
    fields: &[StringId],
    const_values: &ConstValueStore,
    path_fork: &PathInternerFork,
) -> Option<ConstValueId> {
    for name in fields {
        current = const_values.field_value(current, *name, path_fork)?;
    }
    Some(current)
}

fn project_constant_expression_fields(
    current: ExpressionView<'_>,
    fields: &[StringId],
    scope_context: Option<&ScopeContext>,
    path_fork: &PathInternerFork,
    const_values: &ConstValueStore,
) -> Result<Option<ProjectedField>, InfrastructureFailure> {
    if fields.is_empty() && !matches!(current.operation(), ExpressionOperationView::Reference(_)) {
        return Ok(Some(ProjectedField::Expression(current.id())));
    }
    match current.operation() {
        ExpressionOperationView::Struct {
            fields: record_fields,
        }
        | ExpressionOperationView::Choice {
            fields: record_fields,
            ..
        } => {
            let Some(field) = record_fields
                .iter()
                .find(|field| path_fork.component(field.name()) == Some(fields[0]))
            else {
                return Ok(None);
            };
            project_constant_expression_fields(
                field.value(),
                &fields[1..],
                scope_context,
                path_fork,
                const_values,
            )
        }
        ExpressionOperationView::Constant(id) => {
            Ok(
                project_constant_fields(id, fields, const_values, path_fork).map(|field| {
                    ProjectedField::Constant {
                        owner: id,
                        id: field,
                    }
                }),
            )
        }
        ExpressionOperationView::Reference(path) => {
            if let Some(value) = scope_context
                .and_then(|scope| scope.explicit_constant_value(&path, path_fork, const_values))
            {
                return Ok(
                    project_constant_fields(value, fields, const_values, path_fork)
                        .map(|id| ProjectedField::Constant { owner: value, id }),
                );
            }
            let Some(value) =
                with_constant_declaration(&path, scope_context, path_fork, |declaration| {
                    if declaration.id != path
                        || !scope_context?.is_explicit_compile_time_constant(declaration)
                    {
                        return None;
                    }
                    declaration
                        .value
                        .default()
                        .map(|id| ProjectedField::Constant { owner: id, id })
                        .or_else(|| {
                            declaration
                                .value
                                .initializer()
                                .map(ProjectedField::Expression)
                        })
                })
            else {
                return Ok(None);
            };
            if fields.is_empty() {
                return Ok(Some(value));
            }
            match value {
                ProjectedField::Constant { id, .. } => {
                    Ok(
                        project_constant_fields(id, fields, const_values, path_fork).map(|field| {
                            ProjectedField::Constant {
                                owner: id,
                                id: field,
                            }
                        }),
                    )
                }
                ProjectedField::Expression(id) => project_constant_expression_fields(
                    current.bind(id)?,
                    fields,
                    scope_context,
                    path_fork,
                    const_values,
                ),
            }
        }
        _ => Ok(None),
    }
}

fn inline_projected_field(
    field: ProjectedField,
    span: Option<SourceSpan>,
    template_ir_store: &Rc<RefCell<TemplateIrStore>>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &ConstValueStore,
    external_package_registry: Option<&ExternalPackageRegistry>,
) -> Result<Option<ExprId>, ExpressionParseError> {
    let is_constant = match field {
        ProjectedField::Expression(id) => expression_is_compile_time_constant(
            expression_builder.view(id)?,
            template_ir_store,
            expression_builder,
            const_values,
            external_package_registry,
        )?,
        ProjectedField::Constant { id, .. } => const_values
            .metadata(id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "projected field constant outside owner",
                )
            })?
            .value_kind
            .is_compile_time_value(),
    };
    if !is_constant {
        return Ok(None);
    }
    Ok(Some(
        field
            .materialise(expression_builder, const_values, span)?
            .id(),
    ))
}

fn receiver_value_expression(receiver_node: &AstNode) -> Option<ExprId> {
    match &receiver_node.kind {
        NodeKind::ExpressionStatement(expression) => Some(*expression),
        NodeKind::VariableDeclaration(declaration) => declaration.value.initializer(),
        _ => None,
    }
}

struct ProjectedFieldFacts {
    type_id: TypeId,
}

fn projected_field_template_escape(
    field: ProjectedField,
    scope_context: &ScopeContext,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    include_record_members: bool,
) -> Result<Option<InvalidTemplateStructureReason>, ExpressionParseError> {
    match field {
        ProjectedField::Expression(id) => expression_template_escape(
            id,
            scope_context,
            expression_builder,
            const_values,
            include_record_members,
        ),
        ProjectedField::Constant { id, .. } => {
            Ok(const_values.stored_template_escape(id, include_record_members))
        }
    }
}

fn projected_field_facts(
    field: ProjectedField,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
) -> Result<ProjectedFieldFacts, ExpressionParseError> {
    match field {
        ProjectedField::Expression(id) => {
            let view = expression_builder.view(id)?;
            Ok(ProjectedFieldFacts {
                type_id: view.value_type_id()?,
            })
        }
        ProjectedField::Constant { id, .. } => {
            let metadata = const_values.metadata(id).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "projected field constant outside owner",
                )
            })?;
            Ok(ProjectedFieldFacts {
                type_id: metadata.type_id,
            })
        }
    }
}

/// Project a field of an explicit constant without materialising its siblings.
pub(crate) fn project_explicit_const_record_field(
    expression: OwnedExpr,
    scope_context: &ScopeContext,
    path_fork: &PathInternerFork,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &ConstValueStore,
) -> Result<Option<OwnedExpr>, ExpressionConstructionFailure> {
    let view = expression_builder.view_owned(expression)?;
    let (root_path, fields) = match view.operation() {
        ExpressionOperationView::FieldAccess { base, field, .. } => {
            let (root, fields) = constant_root_and_field_path(base, field);
            let ExpressionOperationView::Reference(path) = root.operation() else {
                return Ok(None);
            };
            (path, fields)
        }
        ExpressionOperationView::Copy(place) => {
            let mut fields = Vec::new();
            for projection in place.projections() {
                let PlaceProjectionView::Field { field, .. } = projection else {
                    return Ok(None);
                };
                fields.push(field);
            }
            if fields.is_empty() {
                return Ok(None);
            }
            (place.metadata().root, fields)
        }
        _ => return Ok(None),
    };
    let Some(constant) = scope_context.explicit_constant_value(&root_path, path_fork, const_values)
    else {
        return Ok(None);
    };
    let Some(projected) = project_constant_fields(constant, &fields, const_values, path_fork)
    else {
        return Ok(None);
    };
    let Some(metadata) = const_values.metadata(projected) else {
        return Ok(None);
    };
    if view.success_types() != [metadata.type_id] {
        return Ok(None);
    }
    Ok(Some(
        ProjectedField::Constant {
            owner: constant,
            id: projected,
        }
        .materialise(expression_builder, const_values, None)?,
    ))
}

fn resolved_projected_field(
    field_name: StringId,
    common_index: Option<u32>,
    field_type_id: TypeId,
    const_inline_value: Option<ExprId>,
) -> ResolvedFieldMember {
    ResolvedFieldMember {
        field_name,
        common_index,
        type_id: field_type_id,
        value_mode: ValueMode::ImmutableOwned,
        const_inline_value,
    }
}

/// Resolve a field from exactly one declared bound without assuming a concrete storage slot.
/// Materialisation checks the concrete bounds before replay, so ordinary field lookup can then
/// select that receiver's storage by name without a retained donor-local slot.
fn resolve_bound_field(
    context: &ScopeContext,
    environment: &TypeEnvironment,
    parameter_id: GenericParameterId,
    receiver: TypeId,
    name: StringId,
    span: Option<SourceSpan>,
) -> Result<Option<ResolvedFieldMember>, ExpressionParseError> {
    let Some(parameter) = context
        .active_generic_type_context()
        .and_then(|active| environment.generic_parameters(active.parameter_list_id))
        .and_then(|list| {
            list.parameters
                .iter()
                .find(|parameter| parameter.id == parameter_id)
        })
    else {
        return Ok(None);
    };

    let traits = context.trait_environment();
    let mut selected = None;
    for &bound in parameter.limit.traits() {
        if !context.trait_id_is_visible(bound) {
            continue;
        }
        let Some(field_type) = traits.get(bound).and_then(|definition| {
            definition
                .requirements
                .iter()
                .find_map(|requirement| match &requirement.kind {
                    TraitRequirementKind::Field(type_id) if requirement.name == name => {
                        Some(*type_id)
                    }
                    _ => None,
                })
        }) else {
            continue;
        };
        if selected.replace(field_type).is_some() {
            return Err(calls_data::invalid_field_access(
                InvalidFieldAccessReason::AmbiguousGenericBoundField,
                Some(name),
                Some(receiver),
                Vec::new(),
                span,
            )
            .into());
        }
    }
    Ok(selected.map(|type_id| resolved_projected_field(name, None, type_id, None)))
}

fn resolve_field_member(
    input: FieldMemberResolution<'_>,
) -> Result<Option<ResolvedFieldMember>, ExpressionParseError> {
    let FieldMemberResolution {
        receiver_value,
        preserve_place,
        receiver_type_id,
        field_name,
        type_environment,
        resolved_struct_fields_by_path,
        template_ir_store,
        scope_context,
        path_fork,
        expression_builder,
        const_values,
        member_span,
        stored_template_use,
    } = input;

    if let Some(context) = scope_context
        && context.generic_template_validation
        && let Some(parameter_id) = type_environment.bare_generic_parameter(receiver_type_id)
    {
        return resolve_bound_field(
            context,
            type_environment,
            parameter_id,
            receiver_type_id,
            field_name,
            member_span,
        );
    }

    // Resolve the declaration slot before consulting a folded value: its selected payload
    // is stored alongside common fields but does not become accessible through a dot.
    let common_field = type_environment
        .fields_for(receiver_type_id)
        .and_then(|fields| {
            fields
                .iter()
                .enumerate()
                .find(|(_, field)| path_fork.component(field.name) == Some(field_name))
                .map(|(index, field)| (index, field.name, field.span, field.type_id))
        })
        .or_else(|| {
            if type_environment.custom_members_published(receiver_type_id) {
                return None;
            }
            let nominal_path = type_environment.nominal_path(receiver_type_id)?;
            resolved_struct_fields_by_path?
                .get(nominal_path)?
                .iter()
                .enumerate()
                .find(|(_, field)| path_fork.component(field.id) == Some(field_name))
                .map(|(index, field)| (index, field.id, field.binding_span, field.type_id))
        });
    if type_environment.custom_type_for(receiver_type_id).is_some() && common_field.is_none() {
        return Ok(None);
    }
    if let Some((_, field, declaration, _)) = common_field
        && scope_context.is_some_and(|scope| !scope.can_access_field(type_environment, field))
    {
        return Err(private_field_error(
            type_environment,
            field,
            declaration,
            member_span,
            InvalidFieldAccessReason::PrivateField,
        )
        .into());
    }
    let common_field = common_field
        .map(|(index, _, _, type_id)| u32::try_from(index).map(|index| (index, type_id)))
        .transpose()
        .map_err(|_| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "field index exceeds expression capacity",
            )
        })?;
    let common_index = common_field.map(|(index, _)| index);

    let projected_field = if let Some(receiver) = receiver_value {
        let view = expression_builder.view(receiver)?;
        let (root, fields) = constant_root_and_field_path(view, field_name);
        let safe_to_project = match root.operation() {
            ExpressionOperationView::Reference(_) | ExpressionOperationView::Constant(_) => true,
            ExpressionOperationView::Struct { .. } | ExpressionOperationView::Choice { .. } => {
                if let Some(store) = template_ir_store {
                    expression_is_compile_time_constant(
                        root,
                        store,
                        expression_builder,
                        const_values,
                        scope_context.map(|scope| scope.external_package_registry.as_ref()),
                    )?
                } else {
                    false
                }
            }
            _ => false,
        };
        if safe_to_project {
            project_constant_expression_fields(
                root,
                &fields,
                scope_context,
                path_fork,
                const_values,
            )?
        } else {
            None
        }
    } else {
        None
    };
    let pending_receiver = if projected_field.is_some()
        && let (Some(receiver), Some(scope)) = (receiver_value, scope_context)
    {
        crate::compiler_frontend::ast::const_values::required_calls::has_deferred_required_call(
            receiver,
            expression_builder,
            scope,
        )?
    } else {
        false
    };
    // Validate the selected value even at runtime, before an aggregate receiver can hide
    // a structural template. Composition is allowed to consume that value.
    if let (Some(field), Some(scope)) = (projected_field, scope_context) {
        let classify = |include_record_members| {
            projected_field_template_escape(
                field,
                scope,
                expression_builder,
                const_values,
                include_record_members,
            )
        };
        let stored_structure = classify(stored_template_use.reports_record_escape())?;
        if let Err(error) =
            stored_template_use.validate(stored_structure, member_span, || classify(false))
        {
            let value = match field {
                ProjectedField::Constant { id, .. } => Some(id),
                ProjectedField::Expression(id) => match expression_builder.view(id)?.operation() {
                    ExpressionOperationView::Constant(id) => Some(id),
                    _ => None,
                },
            };
            return Err(with_stored_insert_declaration(
                error,
                stored_structure,
                value,
                const_values,
                member_span,
            ));
        }
        if !pending_receiver
            && stored_template_use == StoredTemplateUse::TEMPLATE_HEAD
            && stored_structure.is_some()
        {
            let facts = projected_field_facts(field, expression_builder, const_values)?;
            let expression = field.materialise(expression_builder, const_values, member_span)?;
            return Ok(Some(resolved_projected_field(
                field_name,
                common_index,
                facts.type_id,
                Some(expression.id()),
            )));
        }
    }
    let projected_facts = projected_field
        .map(|field| projected_field_facts(field, expression_builder, const_values))
        .transpose()?;
    let const_inline_value = if preserve_place || pending_receiver {
        None
    } else if let Some(template_ir_store) = template_ir_store {
        match projected_field {
            Some(field) => inline_projected_field(
                field,
                member_span,
                template_ir_store,
                expression_builder,
                const_values,
                scope_context.map(|scope| scope.external_package_registry.as_ref()),
            )?,
            None => None,
        }
    } else if let Some(field @ ProjectedField::Constant { id, .. }) = projected_field
        && matches!(
            const_values.payload(id),
            Some(
                ConstValuePayload::Number(_)
                    | ConstValuePayload::FixedScalar(_)
                    | ConstValuePayload::Bool(_)
                    | ConstValuePayload::Char(_)
                    | ConstValuePayload::String(_)
            )
        )
    {
        Some(
            field
                .materialise(expression_builder, const_values, member_span)?
                .id(),
        )
    } else {
        None
    };

    if let Some(inlined_expression) = const_inline_value {
        return Ok(Some(resolved_projected_field(
            field_name,
            common_index,
            expression_builder
                .view(inlined_expression)?
                .value_type_id()?,
            Some(inlined_expression),
        )));
    }

    if let (Some(field_facts), Some(common_index)) = (projected_facts, common_index) {
        return Ok(Some(resolved_projected_field(
            field_name,
            Some(common_index),
            field_facts.type_id,
            None,
        )));
    }

    let Some((common_index, field_type_id)) = common_field else {
        return Ok(None);
    };
    Ok(Some(resolved_projected_field(
        field_name,
        Some(common_index),
        field_type_id,
        None,
    )))
}
/// Replay the normal field lookup for a retained operand whose receiver type is already known.
/// Without a receiver value, there is no const-record projection to inline.
#[allow(
    clippy::too_many_arguments,
    reason = "field lookup shares the ordinary field-resolution inputs"
)]
pub(super) fn resolve_field_member_for_known_receiver(
    receiver_type_id: TypeId,
    field_name: StringId,
    member_span: Option<SourceSpan>,
    scope_context: &ScopeContext,
    type_interner: &AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &ConstValueStore,
    path_fork: &PathInternerFork,
) -> Result<Option<ResolvedFieldMember>, ExpressionParseError> {
    resolve_field_member(FieldMemberResolution {
        receiver_value: None,
        preserve_place: false,
        receiver_type_id,
        field_name,
        type_environment: type_interner.environment(),
        resolved_struct_fields_by_path: scope_context.resolved_struct_fields_by_path.as_deref(),
        template_ir_store: None,
        scope_context: Some(scope_context),
        path_fork,
        expression_builder,
        const_values,
        member_span,
        stored_template_use: StoredTemplateUse::ORDINARY,
    })
}

pub(super) fn parse_member_name_typed(
    token_stream: &AstCursor<'_>,
    string_table: &mut StringTable,
) -> Result<StringId, ExpressionParseError> {
    match token_stream.current_tag() {
        TokenTag::SYMBOL => Ok(token_stream
            .current_string_id_in(string_table)?
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "member symbol token had no string payload",
                )
            })?),
        TokenTag::NUMERIC_LITERAL => {
            let token = token_stream
                .current_numeric_literal_in(string_table)?
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "member numeric token had no payload",
                    )
                })?;
            if token.kind == NumericLiteralKind::WholeNumber {
                Ok(token.normalized_text)
            } else {
                Err(calls_data::invalid_field_access(
                    InvalidFieldAccessReason::ExpectedNameAfterDot,
                    None,
                    None,
                    Vec::new(),
                    Some(token_stream.current_span()),
                )
                .into())
            }
        }
        TokenTag::MUST | TokenTag::TRAIT_THIS => {
            let keyword = reserved_trait_keyword_or_dispatch_mismatch_for_tag(
                token_stream.current_tag(),
                CompilerStage::AstConstruction,
                "postfix/member parsing",
            )?;

            Err(reserved_trait_keyword_error(keyword, Some(token_stream.current_span())).into())
        }

        _ => Err(calls_data::invalid_field_access(
            InvalidFieldAccessReason::ExpectedNameAfterDot,
            None,
            None,
            Vec::new(),
            Some(token_stream.current_span()),
        )
        .into()),
    }
}

/// Consume a resolved field's name, checking for a pending colliding method before diagnosing `()`.
pub(super) fn consume_field_member(
    token_stream: &mut AstCursor<'_>,
    scope_context: &ScopeContext,
    receiver_type_id: TypeId,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
) -> Result<(), ExpressionParseError> {
    token_stream.advance();
    if token_stream.current_tag() == TokenTag::OPEN_PARENTHESIS {
        let _ = super::receiver_calls::lookup_receiver_method(
            scope_context,
            receiver_type_id,
            member_name,
            member_span,
            type_environment,
            path_fork,
        )?;
        return Err(calls_data::invalid_field_access(
            InvalidFieldAccessReason::FieldNotMethod,
            Some(member_name),
            Some(receiver_type_id),
            Vec::new(),
            member_span,
        )
        .into());
    }
    Ok(())
}

pub(super) fn parse_field_member_access_typed(
    token_stream: &mut AstCursor<'_>,
    context: MemberStepContext<'_>,
    stored_template_use: StoredTemplateUse,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &ConstValueStore,
    path_fork: &PathInternerFork,
) -> Result<Option<AstNode>, ExpressionParseError> {
    let MemberStepContext {
        receiver_node,
        receiver_type_id,
        member_name,
        member_span,
        scope_context,
        ..
    } = context;
    let receiver_value = receiver_value_expression(receiver_node);
    let field = {
        let template_ir_store = scope_context
            .kind
            .is_constant_context()
            .then_some(&scope_context.template_ir_store);
        resolve_field_member(FieldMemberResolution {
            receiver_value,
            preserve_place: context.preserve_place,
            receiver_type_id,
            field_name: member_name,
            type_environment: type_interner.environment(),
            resolved_struct_fields_by_path: scope_context.resolved_struct_fields_by_path.as_deref(),
            template_ir_store,
            scope_context: Some(scope_context),
            path_fork,
            expression_builder,
            const_values,
            member_span,
            stored_template_use,
        })?
    };

    let Some(field) = field else {
        // A dot-call consumes the entire receiver only after ruling out a field selection.
        // Until then an inaccessible field takes precedence over a stored wrapper escape.
        if token_stream.peek_next_tag() == Some(TokenTag::OPEN_PARENTHESIS)
            && let Some(receiver) = receiver_value
        {
            let view = expression_builder.view(receiver)?;
            let (root, path) = match view.operation() {
                ExpressionOperationView::FieldAccess { base, field, .. } => {
                    constant_root_and_field_path(base, field)
                }
                _ => (view, Vec::new()),
            };
            if let Some(value) = project_constant_expression_fields(
                root,
                &path,
                Some(scope_context),
                path_fork,
                const_values,
            )? {
                let classify = |include_members| {
                    projected_field_template_escape(
                        value,
                        scope_context,
                        expression_builder,
                        const_values,
                        include_members,
                    )
                };
                StoredTemplateUse::ORDINARY.validate(
                    classify(true)?,
                    receiver_node.span,
                    || classify(false),
                )?;
            }
        }
        return Ok(None);
    };

    consume_field_member(
        token_stream,
        scope_context,
        receiver_type_id,
        member_name,
        member_span,
        type_interner.environment(),
        path_fork,
    )?;

    let result_expression = if let Some(inlined_expression) = field.const_inline_value {
        expression_builder.own(inlined_expression)
    } else {
        let Some(base_expression) = receiver_value else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "field receiver had no expression initializer",
            );
        };
        expression_builder.field_access(
            expression_builder.own(base_expression),
            field.field_name,
            field.common_index,
            field.type_id,
            member_span,
            field.value_mode,
        )?
    };

    Ok(Some(AstNode {
        kind: NodeKind::ExpressionStatement(result_expression.id()),
        scope: scope_context.scope.to_owned(),
        span: member_span,
    }))
}
