//! HIR expression, pattern, and place validation for the HIR validator.
//!
//! WHAT: validates expression-ID graphs, typed side payloads, patterns, variant indexing, and
//! place type resolution after HIR lowering.
//! WHY: expression and place invariants are shared by borrow validation and every backend. Keeping
//! them together makes graph validation flow explicit.

use super::HirValidator;
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastFallibility, BuiltinCastPolicyId, is_folded_collection_capacity_erasure,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::numeric_operators::comparison_supported;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::hir::expression_store::HirProjection;
use crate::compiler_frontend::hir::expressions::{
    HirExpression, HirExpressionKind, HirVariantCarrier, ValueKind,
};
use crate::compiler_frontend::hir::hir_side_table::HirLocation;
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId};
use crate::compiler_frontend::hir::operators::{HirBinOp, HirUnaryOp};
use crate::compiler_frontend::hir::patterns::{HirMatchArm, HirPattern};
use crate::compiler_frontend::hir::places::HirPlace;

/// One step of the explicit expression walk driven by `HirValidator::validate_expression`.
///
/// WHY: `Enter` checks a row and queues its children. `Exit` runs the checks that need those
/// children validated, then clears the row's active mark. A work list bounds validation depth by
/// heap memory rather than the native stack.
pub(super) enum ExpressionFrame {
    Enter(HirValueId),
    Exit(HirValueId),
}

impl<'a> HirValidator<'a> {
    // -------------------------
    //  Expression & Pattern Validation
    // -------------------------

    pub(super) fn expression_row(
        &self,
        expression_id: HirValueId,
    ) -> Result<&crate::compiler_frontend::hir::expressions::HirExpression, InfrastructureFailure>
    {
        self.module
            .expressions
            .get_expression(expression_id)
            .ok_or_else(|| self.error_with_hir(format!("Invalid expression id {expression_id:?}")))
    }

    pub(super) fn value_ids(
        &self,
        range: crate::compiler_frontend::hir::expression_store::HirValueRange,
    ) -> Result<&[HirValueId], InfrastructureFailure> {
        self.module
            .expressions
            .get_values(range)
            .ok_or_else(|| self.error_with_hir("Invalid HIR expression-value range"))
    }

    pub(super) fn struct_fields(
        &self,
        range: crate::compiler_frontend::hir::expression_store::HirStructFieldRange,
    ) -> Result<&[(crate::compiler_frontend::hir::ids::FieldId, HirValueId)], InfrastructureFailure>
    {
        self.module
            .expressions
            .get_struct_fields(range)
            .ok_or_else(|| self.error_with_hir("Invalid HIR struct-field range"))
    }

    pub(super) fn variant_fields(
        &self,
        range: crate::compiler_frontend::hir::expression_store::HirVariantFieldRange,
    ) -> Result<&[crate::compiler_frontend::hir::expressions::HirVariantField], InfrastructureFailure>
    {
        self.module
            .expressions
            .get_variant_fields(range)
            .ok_or_else(|| self.error_with_hir("Invalid HIR variant-field range"))
    }

    pub(super) fn map_entries(
        &self,
        range: crate::compiler_frontend::hir::expression_store::HirMapEntryRange,
    ) -> Result<&[crate::compiler_frontend::hir::expressions::HirMapEntry], InfrastructureFailure>
    {
        self.module
            .expressions
            .get_map_entries(range)
            .ok_or_else(|| self.error_with_hir("Invalid HIR map-entry range"))
    }

    pub(super) fn string_pieces(
        &self,
        range: crate::compiler_frontend::hir::expression_store::HirStringPieceRange,
    ) -> Result<
        &[crate::compiler_frontend::ast::const_values::store::ConstStringPiece],
        InfrastructureFailure,
    > {
        self.module
            .expressions
            .get_string_pieces(range)
            .ok_or_else(|| self.error_with_hir("Invalid HIR structural-string piece range"))
    }

    pub(super) fn projections(
        &self,
        range: crate::compiler_frontend::hir::expression_store::HirProjectionRange,
    ) -> Result<&[HirProjection], InfrastructureFailure> {
        self.module
            .expressions
            .get_projections(range)
            .ok_or_else(|| self.error_with_hir("Invalid HIR place-projection range"))
    }

    pub(super) fn validate_match_arm(
        &self,
        source_block_id: BlockId,
        arm: &HirMatchArm,
        pattern_subject_type_id: TypeId,
        anchor: Option<HirLocation>,
    ) -> Result<(), InfrastructureFailure> {
        self.validate_pattern(&arm.pattern, pattern_subject_type_id, anchor)?;

        self.require_block_id(arm.body)?;
        self.require_same_function_cfg_owner(source_block_id, arm.body)?;
        Ok(())
    }

    pub(super) fn validate_pattern(
        &self,
        pattern: &HirPattern,
        pattern_subject_type_id: TypeId,
        anchor: Option<HirLocation>,
    ) -> Result<(), InfrastructureFailure> {
        match pattern {
            HirPattern::Literal(value) => {
                self.validate_literal_pattern_expression(*value, pattern_subject_type_id, anchor)?;
            }

            HirPattern::OptionNone => {}

            HirPattern::OptionValue { value } => {
                self.validate_literal_pattern_expression(*value, pattern_subject_type_id, anchor)?;
            }

            HirPattern::OptionRelational { value, .. } => {
                self.validate_literal_pattern_expression(*value, pattern_subject_type_id, anchor)?;
                self.validate_relational_pattern_expression(*value)?;
            }

            HirPattern::Wildcard => {}

            HirPattern::Relational { value, .. } => {
                self.validate_literal_pattern_expression(*value, pattern_subject_type_id, anchor)?;
                self.validate_relational_pattern_expression(*value)?;
            }

            HirPattern::ChoiceVariant { choice_id, .. } => {
                if self.module.choices.get(choice_id.0 as usize).is_none() {
                    return Err(
                        self.error_with_hir(format!("Invalid ChoiceId {choice_id:?} in pattern"))
                    );
                }
            }

            HirPattern::OptionPresent => {
                // Present-capture patterns have no embedded expression to validate.
            }
        }

        Ok(())
    }

    /// WHAT: checks that a relational pattern's inner expression is an ordered literal
    ///       (int, float, fixed scalar, Dec, or char).
    /// WHY: relational patterns compare against compile-time constants; only ordered literal
    ///      kinds are valid comparison targets.
    pub(super) fn validate_relational_pattern_expression(
        &self,
        expression_id: HirValueId,
    ) -> Result<(), InfrastructureFailure> {
        let expression = self.expression_row(expression_id)?;
        if !matches!(
            expression.kind,
            HirExpressionKind::FixedScalar(_)
                | HirExpressionKind::Number(_)
                | HirExpressionKind::Char(_)
        ) {
            return Err(self.error_with_hir(
                "Match relational pattern must be int/float/fixed-scalar/dec/char",
            ));
        }

        Ok(())
    }

    /// WHAT: checks that a literal pattern's inner expression is const-valued
    ///       and is one of the allowed literal kinds (including fixed scalars and Dec values).
    /// WHY: match arms destructure against compile-time constants; non-const or
    ///      structurally complex expressions are not valid pattern targets.
    pub(super) fn validate_literal_pattern_expression(
        &self,
        expression_id: HirValueId,
        pattern_subject_type_id: TypeId,
        anchor: Option<HirLocation>,
    ) -> Result<(), InfrastructureFailure> {
        self.validate_expression(expression_id, anchor)?;
        let expression = self.expression_row(expression_id)?;

        if expression.value_kind != ValueKind::Const {
            return Err(self.error_with_hir("Match literal pattern must have ValueKind::Const"));
        }

        if !matches!(
            expression.kind,
            HirExpressionKind::FixedScalar(_)
                | HirExpressionKind::Number(_)
                | HirExpressionKind::Bool(_)
                | HirExpressionKind::Char(_)
                | HirExpressionKind::StringLiteral(_)
        ) {
            return Err(self.error_with_hir(
                "Match literal pattern must be int/float/fixed-scalar/number/bool/char/string",
            ));
        }
        if expression.ty != pattern_subject_type_id {
            return Err(self.error_with_hir(
                "Match pattern value type does not match the direct scrutinee type",
            ));
        }

        if let HirExpressionKind::FixedScalar(value) = &expression.kind
            && self.type_environment.fixed_scalar(pattern_subject_type_id) != Some(value.scalar())
        {
            return Err(self.error_with_hir(
                "HIR fixed-scalar pattern value does not match its direct scrutinee type",
            ));
        }

        Ok(())
    }

    /// WHAT: validates an expression row and every row reachable through its typed store edges.
    /// WHY: an explicit work list replaces recursion. Active marks still reject cycles, and error
    /// paths clear them so a retry reports the same diagnostic.
    pub(super) fn validate_expression(
        &self,
        expression_id: HirValueId,
        anchor: Option<HirLocation>,
    ) -> Result<(), InfrastructureFailure> {
        self.reject_stored_closure(expression_id)?;
        self.validate_call_operand(expression_id, anchor)
    }

    /// Only the receiving call holds a closure's captures, so a closure can't be stored first.
    fn reject_stored_closure(
        &self,
        expression_id: HirValueId,
    ) -> Result<(), InfrastructureFailure> {
        match self.expression_row(expression_id)?.kind {
            HirExpressionKind::Closure { .. } => {
                Err(self.error_with_hir("Closure is not a direct call operand"))
            }
            _ => Ok(()),
        }
    }

    pub(super) fn validate_call_operand(
        &self,
        expression_id: HirValueId,
        anchor: Option<HirLocation>,
    ) -> Result<(), InfrastructureFailure> {
        // Taking the buffer leaves an empty Vec behind. Putting it back keeps its capacity, so
        // leaf and single-child rows allocate nothing after the first walk.
        let mut frames = self.expression_frames.take();
        frames.push(ExpressionFrame::Enter(expression_id));
        let result = self.run_expression_frames(&mut frames, anchor);

        // Exit frames still queued name rows this walk marked and has not left. Enter frames
        // were never marked, so they need no reset.
        for frame in frames.drain(..) {
            if let ExpressionFrame::Exit(row) = frame {
                self.active_expression_rows[row.0 as usize].set(false);
            }
        }
        self.expression_frames.set(frames);
        result
    }

    /// Drains the work list until it is empty or a check fails.
    fn run_expression_frames(
        &self,
        frames: &mut Vec<ExpressionFrame>,
        anchor: Option<HirLocation>,
    ) -> Result<(), InfrastructureFailure> {
        while let Some(frame) = frames.pop() {
            match frame {
                ExpressionFrame::Enter(expression_id) => {
                    self.enter_expression(expression_id, anchor, frames)?;
                }
                ExpressionFrame::Exit(expression_id) => {
                    self.exit_expression(expression_id)?;
                }
            }
        }
        Ok(())
    }

    /// Checks one row before its children, then queues the row's exit and its children.
    fn enter_expression(
        &self,
        expression_id: HirValueId,
        anchor: Option<HirLocation>,
        frames: &mut Vec<ExpressionFrame>,
    ) -> Result<(), InfrastructureFailure> {
        let expression = self.expression_row(expression_id)?;
        let expression_index = expression_id.0 as usize;
        if self.active_expression_rows[expression_index].replace(true) {
            return Err(self.error_with_hir(format!(
                "HIR expression graph contains a cycle at {expression_id:?}"
            )));
        }
        let is_nested = !frames.is_empty();
        // Queued before any fallible check, so an error in this row still clears its mark.
        frames.push(ExpressionFrame::Exit(expression_id));
        if is_nested {
            self.reject_stored_closure(expression_id)?;
        }
        self.validate_expression_contents(expression_id, expression, anchor)?;

        match &expression.kind {
            // Index children pop outermost first, matching the former recursive place walk.
            HirExpressionKind::Load(place) | HirExpressionKind::Copy(place) => {
                for index in self.module.expressions.place_index_values(*place) {
                    frames.push(ExpressionFrame::Enter(index));
                }
            }
            _ => {
                if let Some(first_child) =
                    self.module.expressions.push_child_values_in_source_order(
                        expression_id,
                        frames,
                        ExpressionFrame::Enter,
                    )
                {
                    frames.push(first_child);
                }
            }
        }
        Ok(())
    }

    /// Clears one row's active mark, then runs the checks that read its validated children.
    fn exit_expression(&self, expression_id: HirValueId) -> Result<(), InfrastructureFailure> {
        // The exit frame is already popped, so an error below would not unwind this mark.
        // Clear it first.
        self.active_expression_rows[expression_id.0 as usize].set(false);
        let expression = self.expression_row(expression_id)?;
        self.validate_expression_after_children(expression)
    }

    /// Runs the checks for one row that precede its children.
    ///
    /// WHY: a row's own diagnostics come before any child's, so reports follow pre-order.
    /// Checks that need validated children live in `validate_expression_after_children`.
    fn validate_expression_contents(
        &self,
        expression_id: HirValueId,
        expression: &HirExpression,
        anchor: Option<HirLocation>,
    ) -> Result<(), InfrastructureFailure> {
        // A value's source span lives on its row; the side table maps only AST spans.
        let value_location = HirLocation::Value(expression_id);
        if expression.span.is_some()
            && self
                .module
                .side_table
                .ast_span_for_hir(value_location)
                .is_none()
        {
            return Err(self.error_with_hir(format!(
                "Value {} is missing AST->HIR side-table mapping",
                expression_id
            )));
        }

        self.require_type_id(expression.ty)?;
        self.require_region_id(expression.region)?;

        if expression.value_kind == ValueKind::Place
            && !matches!(&expression.kind, HirExpressionKind::Load(_))
        {
            return Err(self.error_with_hir(
                "ValueKind::Place is only valid for a direct HirExpressionKind::Load",
            ));
        }

        match &expression.kind {
            HirExpressionKind::Number(value) => {
                if self.type_environment.number_scale(expression.ty) != Some(value.scale()) {
                    return Err(self.error_with_hir(format!(
                        "HIR Dec literal scale {} does not match expression type {:?}",
                        value.scale(),
                        expression.ty
                    )));
                }
            }

            // Leaf literals carry no sub-expressions; no further validation needed. The fixed
            // scalar carrier guarantees finite binary floats and exact-bit payloads at
            // construction, so HIR never consumes an invalid numeric value.
            HirExpressionKind::FixedScalar(_)
            | HirExpressionKind::Bool(_)
            | HirExpressionKind::Char(_)
            | HirExpressionKind::StringLiteral(_) => {}

            HirExpressionKind::StructuralString { pieces } => {
                let _ = self.string_pieces(*pieces)?;
            }

            HirExpressionKind::VariantConstruct {
                carrier,
                variant_index,
                fields: field_range,
            } => {
                let fields = self.variant_fields(*field_range)?;
                // Validate variant-index bounds and field arity per carrier kind.
                match carrier {
                    HirVariantCarrier::Choice { choice_id } => {
                        let Some(choice) = self.module.choices.get(choice_id.0 as usize) else {
                            return Err(self.error_with_hir(format!(
                                "Invalid ChoiceId {choice_id:?} in VariantConstruct"
                            )));
                        };
                        if *variant_index >= choice.variants.len() {
                            return Err(self.error_with_hir(
                                format!(
                                    "Variant index {variant_index} out of range for choice {choice_id:?} with {} variants",
                                    choice.variants.len()
                                ),
                            ));
                        }
                        if expression.ty != choice.frontend_type_id {
                            return Err(self.error_with_hir(
                                "VariantConstruct type does not match its choice owner",
                            ));
                        }
                        let variant = &choice.variants[*variant_index];
                        let common_count = choice.common_fields.len();
                        if fields.len() != common_count + variant.fields.len() {
                            return Err(self.error_with_hir(
                                format!(
                                    "VariantConstruct field count {} does not match choice variant field count {}",
                                    fields.len(),
                                    common_count + variant.fields.len()
                                ),
                            ));
                        }
                        for (actual, expected) in fields.iter().zip(&choice.common_fields) {
                            if actual.name != Some(expected.name) {
                                return Err(self.error_with_hir(
                                    "VariantConstruct common field name does not match its declaration",
                                ));
                            }
                            if self.expression_row(actual.value)?.ty != expected.ty {
                                return Err(self.error_with_hir(
                                    "VariantConstruct common field type mismatch",
                                ));
                            }
                        }
                        for (actual, expected) in
                            fields[common_count..].iter().zip(variant.fields.iter())
                        {
                            if actual.name != Some(expected.name) {
                                return Err(self.error_with_hir(
                                    format!(
                                        "VariantConstruct field name {:?} does not match declared name {:?}",
                                        actual.name, expected.name
                                    ),
                                ));
                            }
                            let actual_value = self.expression_row(actual.value)?;
                            if actual_value.ty != expected.ty {
                                return Err(self.error_with_hir(format!(
                                    "VariantConstruct field type mismatch for field {:?}",
                                    expected.name
                                )));
                            }
                        }
                    }
                    HirVariantCarrier::Option => {
                        if *variant_index > 1 {
                            return Err(self.error_with_hir(
                                format!(
                                    "VariantConstruct(Option) variant index {variant_index} out of range (valid: 0..=1)"
                                ),
                            ));
                        }
                        let expected = if *variant_index == 0 { 0 } else { 1 };
                        if fields.len() != expected {
                            return Err(self.error_with_hir(
                                format!(
                                    "VariantConstruct(Option) field count {} does not match expected {} for variant index {}",
                                    fields.len(), expected, variant_index
                                ),
                            ));
                        }
                        if *variant_index == 1 {
                            let Some(inner_type) =
                                self.type_environment.option_inner_type(expression.ty)
                            else {
                                return Err(self.error_with_hir(
                                    "VariantConstruct(Option) expression type is not an option",
                                ));
                            };
                            let some_value = self.expression_row(fields[0].value)?;
                            if some_value.ty != inner_type {
                                return Err(self.error_with_hir(
                                    "VariantConstruct(Option) some-value type does not match option inner type",
                                ));
                            }
                        }
                    }
                }
            }

            // Reads the root and projection list before the walk queues index children, so a
            // malformed place fails here. The type resolves after the indexes validate.
            HirExpressionKind::Load(place) | HirExpressionKind::Copy(place) => {
                self.require_local_for_anchor(place.root, anchor)?;
                let _ = self.projections(place.projections)?;
            }

            HirExpressionKind::BinOp { op, left, right } => {
                let is_comparison = matches!(
                    op,
                    HirBinOp::Eq
                        | HirBinOp::Ne
                        | HirBinOp::Lt
                        | HirBinOp::Le
                        | HirBinOp::Gt
                        | HirBinOp::Ge
                );
                if is_comparison {
                    let left_expression = self.expression_row(*left)?;
                    let right_expression = self.expression_row(*right)?;
                    let left_scalar =
                        NumericScalar::from_type_id(left_expression.ty, self.type_environment);
                    let right_scalar =
                        NumericScalar::from_type_id(right_expression.ty, self.type_environment);
                    let number_involved = matches!(left_scalar, Some(NumericScalar::Number(_)))
                        || matches!(right_scalar, Some(NumericScalar::Number(_)));

                    if number_involved
                        && !matches!(
                            (left_scalar, right_scalar),
                            (
                                Some(NumericScalar::Number(_)),
                                Some(NumericScalar::Number(_))
                            )
                        )
                    {
                        return Err(self.error_with_hir(
                            "Dec comparison integer operands must be explicitly converted to the same Dec scale",
                        ));
                    }

                    if let (Some(left_scalar), Some(right_scalar)) = (left_scalar, right_scalar)
                        && !comparison_supported(left_scalar, right_scalar)
                    {
                        return Err(self.error_with_hir(
                            "HirBinOp comparison operands have incompatible types",
                        ));
                    }

                    if expression.ty != self.type_environment.builtins().bool {
                        return Err(self.error_with_hir("HirBinOp comparison must produce Bool"));
                    }
                }

                if *op == HirBinOp::StringAppend {
                    let types = self.type_environment.builtins();
                    if expression.ty != types.string
                        || ![types.string, types.char].contains(&self.expression_row(*left)?.ty)
                    {
                        return Err(self.error_with_hir(
                            "HirBinOp::StringAppend must produce String with String or Char on the left",
                        ));
                    }
                }
            }

            HirExpressionKind::StructConstruct {
                struct_id,
                fields: field_range,
            } => {
                // Validate struct existence and field ownership, then field sub-expressions.
                self.require_struct_id(*struct_id)?;
                for (field_id, _) in self.struct_fields(*field_range)? {
                    self.require_field_owned_by(*field_id, *struct_id)?;
                }
            }

            // Collection literals: validate type is a collection and validate each element.
            HirExpressionKind::Collection(element_range) => {
                if self
                    .type_environment
                    .collection_shape(expression.ty)
                    .is_none()
                {
                    return Err(self.error_with_hir(
                        "HirExpressionKind::Collection expression type is not a collection type",
                    ));
                }
                // The checked range read reports a malformed range before the listing reads it.
                self.value_ids(*element_range)?;
            }

            HirExpressionKind::Closure {
                body,
                captures,
                exclusive,
                edits_text,
            } => {
                let Some(TypeDefinition::Function(slot)) = self.type_environment.get(expression.ty)
                else {
                    return Err(self.error_with_hir(
                        "HirExpressionKind::Closure expression type is not a function type",
                    ));
                };
                let function = self
                    .module
                    .functions
                    .get(body.0 as usize)
                    .filter(|function| function.id == *body)
                    .ok_or_else(|| {
                        self.error_with_hir(format!("Unknown HIR function id {body:?}"))
                    })?;
                let captures = self.value_ids(*captures)?;
                if edits_text > exclusive || *exclusive as usize > captures.len() {
                    return Err(self.error_with_hir(format!(
                        "Closure counts {edits_text} text edits, {exclusive} writes and {} captures",
                        captures.len()
                    )));
                }
                let mut inputs = Vec::with_capacity(function.params.len());
                for capture in captures {
                    let capture = self.expression_row(*capture)?;
                    // The body does its own projecting and copying, once per invocation.
                    if !matches!(&capture.kind, HirExpressionKind::Load(place) if place.projections.is_empty())
                    {
                        return Err(self.error_with_hir("Closure capture is not a whole binding"));
                    }
                    inputs.push(capture.ty);
                }
                inputs.extend(slot.parameters.iter().map(|parameter| parameter.type_id));
                // Every closure body gets a private error lane that its slot's type may not
                // declare, so only the success results are compared.
                let slot_results = slot.return_contract.ordinary();
                let body_results = function.return_contract.ordinary();
                if inputs.len() != function.params.len()
                    || inputs
                        .iter()
                        .zip(&function.params)
                        .any(|(input, parameter)| Some(input) != self.local_types.get(parameter))
                    || slot_results.map(CallableReturnShape::success)
                        != body_results.map(CallableReturnShape::success)
                {
                    return Err(self.error_with_hir(
                        "Closure captures and slot do not match its body's signature",
                    ));
                }
            }

            // Map literals: validate type is a map and validate key/value sub-expressions.
            HirExpressionKind::MapLiteral(entry_range) => {
                if self.type_environment.map_shape(expression.ty).is_none() {
                    return Err(self.error_with_hir(
                        "HirExpressionKind::MapLiteral expression type is not a map type",
                    ));
                }
                // The checked range read reports a malformed range before the listing reads it.
                self.map_entries(*entry_range)?;
            }

            // Unary, payload and cast checks can read validated sources after the walk.
            HirExpressionKind::Range { .. }
            | HirExpressionKind::UnaryOp { .. }
            | HirExpressionKind::OptionPayloadGet { .. }
            | HirExpressionKind::Cast { .. } => {}
        }
        Ok(())
    }

    /// Runs the checks that read a row's validated children.
    ///
    /// WHY: a place's type resolves from its validated indexes, and a payload read or cast reads
    /// its source row, so these checks run only after the walk has validated those children.
    fn validate_expression_after_children(
        &self,
        expression: &HirExpression,
    ) -> Result<(), InfrastructureFailure> {
        match &expression.kind {
            HirExpressionKind::Load(place) => {
                let place_type = self.resolve_place_type(place)?;
                if expression.ty != place_type {
                    return Err(
                        self.error_with_hir("Load expression type does not match its place type")
                    );
                }
            }

            HirExpressionKind::Copy(place) => {
                let place_type = self.resolve_place_type(place)?;
                if expression.ty != place_type {
                    return Err(
                        self.error_with_hir("Copy expression type does not match its place type")
                    );
                }
            }

            HirExpressionKind::UnaryOp {
                op: HirUnaryOp::EscapeHtml,
                operand,
            } => {
                let string_type = self.type_environment.builtins().string;
                if expression.ty != string_type || self.expression_row(*operand)?.ty != string_type
                {
                    return Err(
                        self.error_with_hir("EscapeHtml requires a String operand and result")
                    );
                }
            }

            // Validate the source first so malformed child expressions retain diagnostic order.
            HirExpressionKind::OptionPayloadGet { source } => {
                let source_type = self.expression_row(*source)?.ty;
                if self.type_environment.option_inner_type(source_type) != Some(expression.ty) {
                    return Err(self.error_with_hir(
                        "OptionPayloadGet source must be an option of the result type",
                    ));
                }
            }

            HirExpressionKind::Cast {
                source,
                policy: BuiltinCastPolicyId::FoldedCollectionCapacityErasure,
            } => {
                if !is_folded_collection_capacity_erasure(
                    self.type_environment,
                    self.expression_row(*source)?.ty,
                    expression.ty,
                ) {
                    return Err(self.error_with_hir(
                        "Folded collection capacity erasure requires a fixed-to-growable view of the same element type",
                    ));
                }
            }

            HirExpressionKind::Cast { source, policy } => {
                if let Some(policy_target_type) =
                    self.validate_numeric_cast_source_type(*policy, *source)?
                    && expression.ty != policy_target_type
                {
                    return Err(self.error_with_hir(
                        "Cast expression type does not match the policy target type",
                    ));
                }
                self.validate_number_cast_policy(*policy, BuiltinCastFallibility::Infallible)?;
            }

            _ => {}
        }

        Ok(())
    }

    // -------------------------
    //  Place Validation
    // -------------------------

    pub(super) fn validate_place(
        &self,
        place: &HirPlace,
        anchor: Option<HirLocation>,
    ) -> Result<TypeId, InfrastructureFailure> {
        self.require_local_for_anchor(place.root, anchor)?;
        // Flat projections are stored root-outward. Validate index expressions in reverse to
        // preserve the former outermost-first diagnostic order, then resolve types root-outward.
        let projections = self.projections(place.projections)?;
        for projection in projections.iter().rev() {
            if let HirProjection::Index(index) = projection {
                self.validate_expression(*index, anchor)?;
            }
        }
        self.resolve_place_type(place)
    }

    /// Resolves a place's type root-outward from its root local.
    ///
    /// WHY: a Load or Copy validates its index children during the walk, then resolves the type.
    /// Keeping the type chain separate lets the walk and `validate_place` share it.
    fn resolve_place_type(&self, place: &HirPlace) -> Result<TypeId, InfrastructureFailure> {
        let projections = self.projections(place.projections)?;

        let mut current_type = self
            .local_types
            .get(&place.root)
            .copied()
            .ok_or_else(|| self.error_with_hir(format!("Unknown local id {:?}", place.root)))?;
        for projection in projections {
            self.require_type_id(current_type)?;
            current_type = match projection {
                HirProjection::Field(field) => {
                    if let Some(owner_type) = self.choice_field_owner.get(field) {
                        if current_type != *owner_type {
                            return Err(self.error_with_hir(format!(
                                "Field {field:?} owner type {owner_type:?} does not match place base type {current_type:?}"
                            )));
                        }
                        self.field_types.get(field).copied().ok_or_else(|| {
                            self.error_with_hir(format!("Unknown field id {field:?}"))
                        })?
                    } else {
                        if !self.is_struct_type(current_type) {
                            return Err(self.error_with_hir(
                                "Field place base does not resolve to struct type",
                            ));
                        }
                        let owner_struct_id =
                            self.field_owner.get(field).copied().ok_or_else(|| {
                                self.error_with_hir(format!("Unknown field id {field:?}"))
                            })?;
                        self.require_field_owned_by(*field, owner_struct_id)?;
                        let owner_type = self
                            .struct_types
                            .get(&owner_struct_id)
                            .copied()
                            .ok_or_else(|| {
                                self.error_with_hir(format!(
                                    "Field {field:?} has no owning struct type in HIR metadata"
                                ))
                            })?;
                        if current_type != owner_type {
                            return Err(self.error_with_hir(format!(
                                "Field {field:?} owner type {owner_type:?} does not match place base type {current_type:?}"
                            )));
                        }
                        self.field_types.get(field).copied().ok_or_else(|| {
                            self.error_with_hir(format!("Unknown field id {field:?}"))
                        })?
                    }
                }
                HirProjection::Payload {
                    choice,
                    variant,
                    field,
                } => {
                    let choice_layout =
                        self.module.choices.get(choice.0 as usize).ok_or_else(|| {
                            self.error_with_hir(format!("Unknown choice id {choice:?} in place"))
                        })?;
                    if current_type != choice_layout.frontend_type_id {
                        return Err(self.error_with_hir(format!(
                            "Payload choice {choice:?} does not match place base type {current_type:?}"
                        )));
                    }
                    let variant_layout = choice_layout.variants.get(*variant).ok_or_else(|| {
                        self.error_with_hir(format!(
                            "Unknown variant {variant} for choice {choice:?}"
                        ))
                    })?;
                    variant_layout.fields.get(*field).ok_or_else(|| {
                        self.error_with_hir(format!(
                            "Unknown payload field {field} for variant {variant} of choice {choice:?}"
                        ))
                    })?.ty
                }
                HirProjection::OptionInner => self
                    .type_environment
                    .option_inner_type(current_type)
                    .ok_or_else(|| {
                        self.error_with_hir("Option inner place base is not an option")
                    })?,
                HirProjection::Index(_) => self
                    .type_environment
                    .collection_element_type(current_type)
                    .ok_or_else(|| {
                        self.error_with_hir("Index place base does not resolve to collection type")
                    })?,
            };
        }

        Ok(current_type)
    }

    /// Whether `type_id` resolves to a field-only custom type, including generic instances.
    pub(super) fn is_struct_type(&self, type_id: TypeId) -> bool {
        self.type_environment
            .custom_type_for(type_id)
            .is_some_and(|definition| definition.is_field_only())
    }
}
