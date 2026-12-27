//! Reference and place-lowering helpers for HIR expressions.
//!
//! WHAT: lowers AST nodes that identify storage locations, field paths, and module constants.
//! WHY: HIR must distinguish assignable places from value expressions before later alias and
//! mutation analysis can reason about them.

use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;

use crate::compiler_frontend::ast::const_values::store::ConstValuePayload;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExpressionView, PlaceProjectionView, PlaceView,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::ids::TypeId as FrontendTypeId;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::ids::{FieldId, FunctionId, StructId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;

use super::LoweredExpression;

impl<'a> HirBuilder<'a> {
    /// Projects a bound AST place into HIR without retaining its expression domain.
    pub(crate) fn lower_place_expression_to_hir_place(
        &mut self,
        place: PlaceView<'_>,
    ) -> Result<(Vec<HirStatement>, HirPlace), HirConstructionFailure> {
        let metadata = place.metadata();
        let (mut prelude, mut hir_place, mut current_type) =
            if let Some(local) = self.local_for(&metadata.root)? {
                let ty = self.local_type_id_or_error(local)?;
                (Vec::new(), HirPlace::local(local), ty)
            } else {
                let value_id = self
                    .module_const_values
                    .value_for_path(&metadata.root)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::HirConstruction,
                            "Place root has no local or constant binding",
                        )
                    })?;
                let LoweredExpression { mut prelude, value } =
                    self.lower_const_store_expression(value_id, &metadata.span)?;
                let ty = self.module.expressions.expression(value).ty;
                let local = self.allocate_temp_local(ty, None)?;
                let statement = HirStatement {
                    id: self.allocate_node_id(),
                    kind: HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(local),
                        value,
                    },
                    span: None,
                };
                self.side_table.map_statement(metadata.span, &statement);
                prelude.push(statement);
                (prelude, HirPlace::local(local), ty)
            };
        for projection in place.projections() {
            match projection {
                PlaceProjectionView::Field {
                    field,
                    common_index: Some(common_index),
                    result_type,
                } => {
                    let field_id = self.common_field_id_for_selector(
                        current_type,
                        common_index,
                        field,
                        result_type,
                    )?;
                    hir_place = hir_place.with_field(
                        field_id,
                        &mut self.module.expressions,
                        metadata.span,
                    )?;
                    current_type = result_type;
                }
                PlaceProjectionView::Field {
                    common_index: None, ..
                } => {
                    return Err(InfrastructureFailure::hir_transformation(
                        "Unresolved common field place reached HIR construction",
                    )
                    .into());
                }
                PlaceProjectionView::Index { index, result_type } => {
                    let value = self.lower_child_expression_for_parent(&mut prelude, index)?;
                    hir_place =
                        hir_place.with_index(value, &mut self.module.expressions, metadata.span)?;
                    current_type = result_type;
                }
            }
        }
        Ok((prelude, hir_place))
    }

    // A folded aggregate follows the same materialisation and projection path as a runtime value.
    pub(crate) fn lower_field_access_expression(
        &mut self,
        base: ExpressionView<'_>,
        field: StringId,
        common_index: u32,
        result_type_id: FrontendTypeId,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        let region = self.current_region_or_error()?;
        let (prelude, place) =
            self.lower_expression_to_place(base, field, common_index, result_type_id, span)?;
        let ty = self.lower_type_id(result_type_id)?;

        Ok(LoweredExpression {
            prelude,
            value: self.make_expression(
                span,
                HirExpressionKind::Load(place),
                ty,
                ValueKind::Place,
                region,
            )?,
        })
    }

    // WHAT: lowers a value expression to a HIR place for field projection.
    // WHY: field access requires a place; if the base is not already a place it is materialized
    //      into a temporary local.
    fn lower_expression_to_place(
        &mut self,
        base: ExpressionView<'_>,
        field: StringId,
        common_index: u32,
        result_type_id: TypeId,
        span: &Option<SourceSpan>,
    ) -> Result<(Vec<HirStatement>, HirPlace), HirConstructionFailure> {
        let lowered = self.lower_expression(base)?;

        let (base_place, base_type) = {
            let row = self.module.expressions.expression(lowered.value);
            let place = match &row.kind {
                HirExpressionKind::Load(place) => Some(*place),
                _ => None,
            };
            (place, row.ty)
        };
        if let Some(base_place) = base_place {
            let field_id =
                self.common_field_id_for_selector(base_type, common_index, field, result_type_id)?;
            return Ok((
                lowered.prelude,
                base_place.with_field(field_id, &mut self.module.expressions, *span)?,
            ));
        }

        let temp_local = self.allocate_temp_local(base_type, None)?;
        let assign_statement = HirStatement {
            id: self.allocate_node_id(),
            kind: HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(temp_local),
                value: lowered.value,
            },
            span: None,
        };
        self.side_table.map_statement(*span, &assign_statement);

        let mut prelude = lowered.prelude;
        prelude.push(assign_statement);

        let root_place = HirPlace::local(temp_local);
        let field_id =
            self.common_field_id_for_selector(base_type, common_index, field, result_type_id)?;

        Ok((
            prelude,
            root_place.with_field(field_id, &mut self.module.expressions, *span)?,
        ))
    }

    pub(super) fn lower_reference_expression(
        &mut self,
        name: &PathId,
        type_id: FrontendTypeId,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        let region = self.current_region_or_error()?;
        let ty = self.lower_type_id(type_id)?;

        if let Some(local_id) = self.local_for(name)? {
            return Ok(LoweredExpression {
                prelude: vec![],
                value: self.make_expression(
                    span,
                    HirExpressionKind::Load(HirPlace::local(local_id)),
                    ty,
                    ValueKind::Place,
                    region,
                )?,
            });
        }

        if let Some(mut lowered) = self.try_lower_module_constant_reference(name, span)? {
            // Preserve the type expected by the AST reference expression while reusing
            // the constant's lowered value shape.
            lowered.value =
                self.replace_expression_metadata(lowered.value, span, Some(ty), Some(region))?;
            return Ok(lowered);
        }

        Err(InfrastructureFailure::hir_transformation(format!(
            "Unresolved local '{}' during HIR expression lowering",
            self.symbol_name_for_diagnostics(name)
        ))
        .into())
    }

    fn try_lower_module_constant_reference(
        &mut self,
        name: &PathId,
        span: &Option<SourceSpan>,
    ) -> Result<Option<LoweredExpression>, HirConstructionFailure> {
        let Some(value_id) = self.module_const_values.value_for_path(name) else {
            return Ok(None);
        };

        // INVARIANT: helper-only templates are excluded before HIR. A wrapper may retain a
        // public template payload, but its store row also carries the folded string used here.
        if matches!(
            self.module_const_values.payload(value_id),
            Some(ConstValuePayload::Template { folded: None, .. })
        ) {
            return Err(InfrastructureFailure::hir_transformation(format!(
                    "HIR invariant: non-renderable template constant '{}' reached HIR expression lowering",
                    self.symbol_name_for_diagnostics(name)
                )).into());
        }

        self.lower_const_store_expression(value_id, span).map(Some)
    }

    // WHAT: resolves a function path through the HIR declaration table.
    // WHY: expression lowering should fail with a structured HIR error instead of assuming AST
    //      declaration registration stayed in sync.
    pub(crate) fn resolve_function_id_or_error(
        &self,
        name: &PathId,
    ) -> Result<FunctionId, HirConstructionFailure> {
        let Some(function_id) = self.functions_by_name.get(name).copied() else {
            return Err(InfrastructureFailure::hir_transformation(format!(
                "Unresolved function '{}' during HIR expression lowering",
                self.symbol_name_for_diagnostics(name)
            ))
            .into());
        };

        Ok(function_id)
    }

    pub(crate) fn resolve_call_target_or_error(
        &self,
        name: &PathId,
    ) -> Result<crate::compiler_frontend::external_packages::CallTarget, HirConstructionFailure>
    {
        use crate::compiler_frontend::external_packages::CallTarget;
        use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;

        if let Some(function_id) = self.functions_by_name.get(name).copied() {
            return Ok(CallTarget::Local(function_id));
        }
        if let Some(contract) = self.callbacks_by_name.get(name).copied() {
            return Ok(CallTarget::Callback(contract));
        }
        if let Some(contract) = self.imported_functions_by_name.get(name) {
            return match &contract.target {
                SourceFunctionTarget::Imported { origin, .. } => {
                    Ok(CallTarget::CrossModule(origin.clone()))
                }
                SourceFunctionTarget::Generated { identity, .. } => {
                    Ok(CallTarget::Generated(Box::new(identity.clone())))
                }
                SourceFunctionTarget::ModulePrivate { identity, .. } => {
                    Ok(CallTarget::ModulePrivate(identity.clone()))
                }
                SourceFunctionTarget::Local(_) => Err(InfrastructureFailure::internal(
                    CompilerStage::HirConstruction,
                    "Imported function contract carried a local function target",
                )
                .into()),
            };
        }

        Err(InfrastructureFailure::hir_transformation(format!(
            "Unresolved function '{}' during HIR expression lowering",
            self.symbol_name_for_diagnostics(name)
        ))
        .into())
    }

    // WHAT: resolves a field path within one nominal struct declaration.
    // WHY: field access lowering must use declaration-time IDs so later passes can reason about
    //      fields without path scans.
    pub(crate) fn resolve_field_id_or_error(
        &self,
        struct_id: StructId,
        field_name: &PathId,
    ) -> Result<FieldId, HirConstructionFailure> {
        let Some(field_id) = self
            .fields_by_struct_and_name
            .get(&(struct_id, field_name.to_owned()))
            .copied()
        else {
            return Err(InfrastructureFailure::hir_transformation(format!(
                "Field '{}' is not registered for struct {:?}",
                self.symbol_name_for_diagnostics(field_name),
                struct_id
            ))
            .into());
        };

        Ok(field_id)
    }
}
