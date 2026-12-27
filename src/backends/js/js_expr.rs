//! Expression lowering helpers for the JavaScript backend.
//!
//! These routines map HIR expressions into JS source strings while preserving the backend's
//! binding and alias helper conventions.

use crate::backends::js::JsEmitter;
use crate::backends::js::numeric_carrier::{
    JsNumericCarrier, JsNumericConversion, binary_float_precision_bits,
};
use crate::backends::js::symbols::build_field_symbol_raw;
use crate::backends::js::value_use::JsValueUse;
use crate::compiler_frontend::ast::const_values::store::ConstStringPiece;
use crate::compiler_frontend::ast::templates::styles::escape_html::push_html_text_at_depth;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::hir::expression_store::{
    HirMapEntryRange, HirProjection, HirVariantFieldRange,
};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirVariantCarrier};
use crate::compiler_frontend::hir::ids::{ChoiceId, HirValueId};
use crate::compiler_frontend::hir::operators::{HirBinOp, HirUnaryOp};
use crate::compiler_frontend::hir::places::HirPlace;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
#[derive(Clone, Copy)]
enum OptionComparisonSide {
    Option { inner_type: TypeId },
    NoneLiteral,
    Other { type_id: TypeId },
}

impl<'hir> JsEmitter<'hir> {
    pub(crate) fn lower_expr(
        &mut self,
        expression_id: HirValueId,
    ) -> Result<String, InfrastructureFailure> {
        let hir = self.hir;
        let expression = hir.expressions.expression(expression_id);
        // WHAT: dispatch lowering by the fully resolved HIR expression shape.
        // WHY: HIR has already linearized side effects, so expression lowering can stay a direct
        //      semantic mapping from each variant to the exact JS runtime helper sequence it needs.
        match &expression.kind {
            HirExpressionKind::FixedScalar(value) => JsNumericCarrier::fixed_literal(*value)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::BackendLowering,
                        format!("JS backend cannot format fixed scalar literal {value}"),
                    )
                }),
            HirExpressionKind::Number(value) => Ok(JsNumericCarrier::number_literal(value)),
            HirExpressionKind::VariantConstruct {
                carrier,
                variant_index,
                fields,
            } => self.lower_variant_construct(carrier, *variant_index, *fields),

            HirExpressionKind::Bool(value) => Ok(value.to_string()),
            HirExpressionKind::Char(value) => Ok(escape_js_char(*value)),
            HirExpressionKind::StringLiteral(value) => Ok(escape_js_string(value)),
            HirExpressionKind::StructuralString { pieces } => {
                self.lower_structural_string(hir.expressions.string_pieces(*pieces))
            }

            HirExpressionKind::Load(_) | HirExpressionKind::Copy(_) => {
                self.lower_expression_for_use(expression_id, JsValueUse::PlainExpression)
            }

            HirExpressionKind::BinOp { left, op, right } => self.lower_bin_op(*left, *op, *right),
            HirExpressionKind::UnaryOp { op, operand } => self.lower_unary_op(*op, *operand),

            HirExpressionKind::StructConstruct { fields, .. } => {
                let fields = hir.expressions.struct_fields(*fields);
                let mut pairs = Vec::with_capacity(fields.len());
                for (field_id, value) in fields {
                    let field_name = self.field_name(*field_id)?.to_owned();
                    let field_value = self.lower_retained_edge(*value)?;
                    pairs.push(format!("{field_name}: {field_value}"));
                }

                Ok(format!("{{ {} }}", pairs.join(", ")))
            }

            HirExpressionKind::Collection(elements) => {
                let lowered = hir
                    .expressions
                    .values(*elements)
                    .iter()
                    .map(|element| self.lower_retained_edge(*element))
                    .collect::<Result<Vec<_>, _>>()?;

                let items = format!("[{}]", lowered.join(", "));

                let Some(collection_shape) = self.type_environment.collection_shape(expression.ty)
                else {
                    crate::compiler_bug!(
                        CompilerStage::BackendLowering,
                        "JS backend lowered a collection expression whose type is not a collection"
                    );
                };

                if let Some(fixed_capacity) = collection_shape.fixed_capacity {
                    let capacity = i32::try_from(fixed_capacity).map_err(|_| {
                        InfrastructureFailure::internal(
                            CompilerStage::BackendLowering,
                            "JS fixed collection capacity exceeds the I32 capacity carrier",
                        )
                    })?;
                    // A checked i32 always fits the signed I32 scalar and the JS Number carrier.
                    let Some(capacity_literal) =
                        FixedScalarValue::signed(FixedScalar::I32, i64::from(capacity))
                            .and_then(JsNumericCarrier::fixed_literal)
                    else {
                        crate::compiler_bug!(
                            CompilerStage::BackendLowering,
                            "JS backend cannot format a checked I32 collection capacity"
                        );
                    };
                    Ok(format!(
                        "__moth_fixed_collection({items}, {capacity_literal})"
                    ))
                } else {
                    Ok(items)
                }
            }

            // `bind` evaluates the captures now and needs no runtime helper.
            HirExpressionKind::Closure { body, captures, .. } => {
                let mut bound = String::from("null");
                for capture in self.hir.expressions.values(*captures) {
                    bound.push_str(", ");
                    bound.push_str(
                        &self.lower_expression_for_use(*capture, JsValueUse::MothCallArgument)?,
                    );
                }
                Ok(format!("{}.bind({bound})", self.function_name(*body)?))
            }

            HirExpressionKind::MapLiteral(entries) => {
                self.lower_map_literal(expression.ty, *entries)
            }

            HirExpressionKind::Range { start, end } => {
                let start = self.lower_expr(*start)?;
                let end = self.lower_expr(*end)?;
                Ok(format!("{{ start: {start}, end: {end} }}"))
            }

            HirExpressionKind::Cast { source, policy } => {
                let lowered_source = self.lower_expr(*source)?;
                js_cast_expression_for_policy(*policy, &lowered_source)
            }

            HirExpressionKind::OptionPayloadGet { source, .. } => {
                let field = self.lower_option_payload_get(*source, false)?;
                if expression.ty == self.type_environment.builtins().string {
                    Ok(format!("__moth_unwrap_text({field})"))
                } else {
                    Ok(field)
                }
            }
        }
    }

    fn lower_structural_string(
        &self,
        pieces: &[ConstStringPiece],
    ) -> Result<String, InfrastructureFailure> {
        let Some(url_map) = self.config.structural_string_urls.as_ref() else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::BackendLowering,
                "JavaScript lowering received a structural string without a builder URL map",
            ));
        };

        let mut rendered = String::new();
        for piece in pieces {
            match piece {
                ConstStringPiece::Text(text) => rendered.push_str(self.string_table.resolve(*text)),
                ConstStringPiece::Resource(resource_id, depth) => {
                    let Some(url) = url_map.resource_urls.get(resource_id) else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::BackendLowering,
                            format!(
                                "JavaScript lowering has no rendered URL for structural resource {resource_id:?}"
                            ),
                        ));
                    };
                    push_html_text_at_depth(&mut rendered, url, *depth);
                }
                ConstStringPiece::SiteRoot(depth) => {
                    let Some(url) = url_map.site_root_url.as_deref() else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::BackendLowering,
                            "JavaScript lowering has no rendered URL for a structural site root",
                        ));
                    };
                    push_html_text_at_depth(&mut rendered, url, *depth);
                }
                ConstStringPiece::GeneratedLink(target, depth) => {
                    let Some(url) = url_map.generated_urls.get(target) else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::BackendLowering,
                            "JavaScript lowering has no rendered URL for a generated link",
                        ));
                    };
                    push_html_text_at_depth(&mut rendered, url, *depth);
                }
            }
        }

        Ok(escape_js_string(&rendered))
    }

    // ------------------
    //  Place lowering
    // ------------------

    /// Lower an HIR place expression to a JS runtime field/index access expression.
    ///
    /// WHAT: maps `HirPlace` variants (local, field, index) to the corresponding JS runtime
    /// helper calls (`__moth_field`, `__moth_index`) or a direct local name.
    /// WHY: the JS backend uses runtime helpers for field and index access to preserve its
    /// reference and aliasing semantics. Each helper captures the object its base held when it was
    /// constructed, so a nested `a.b.c` chain roots in the innermost containing object (`a.b`)
    /// rather than re-resolving the outer binding on every access.
    pub(crate) fn lower_place(
        &mut self,
        place: &HirPlace,
    ) -> Result<String, InfrastructureFailure> {
        let hir = self.hir;
        let mut lowered = self.local_name(place.root)?.to_owned();
        for projection in hir.expressions.projections(place.projections) {
            match *projection {
                HirProjection::Field(field_id) => {
                    let field = escape_js_string(self.field_name(field_id)?);
                    lowered = format!("__moth_field({lowered}, {field})");
                }
                HirProjection::Payload {
                    choice,
                    variant,
                    field,
                } => {
                    let field_name = self.choice_payload_field_name(choice, variant, field)?;
                    lowered = format!("__moth_field({lowered}, {field_name})");
                }
                HirProjection::OptionInner => {
                    lowered = format!("__moth_field({lowered}, \"value\")");
                }
                HirProjection::Index(index_id) => {
                    let index = self.lower_expr(index_id)?;
                    lowered = format!("__moth_index({lowered}, {index})");
                }
            }
        }
        Ok(lowered)
    }

    // ------------------------
    //  Variant construction
    // ------------------------

    fn choice_payload_field_name(
        &self,
        choice_id: ChoiceId,
        variant_index: usize,
        field_index: usize,
    ) -> Result<String, InfrastructureFailure> {
        let field = self
            .hir
            .choices
            .get(choice_id.0 as usize)
            .and_then(|choice| choice.variants.get(variant_index))
            .and_then(|variant| variant.fields.get(field_index))
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::BackendLowering,
                    format!(
                        "Invalid payload projection {choice_id:?}, {variant_index}, {field_index}"
                    ),
                )
            })?;
        let name = self.string_table.resolve(field.name);
        Ok(escape_js_string(&build_field_symbol_raw(
            name,
            !self.config.pretty,
        )))
    }

    // WHAT: lowers a variant construction into a JS object literal.
    // WHY: centralises tag policy and field-key escaping in one place.
    fn lower_variant_construct(
        &mut self,
        carrier: &HirVariantCarrier,
        variant_index: usize,
        fields: HirVariantFieldRange,
    ) -> Result<String, InfrastructureFailure> {
        let hir = self.hir;
        let mut entries = vec![];
        for field in hir.expressions.variant_fields(fields) {
            let js_value = self.lower_retained_edge(field.value)?;
            if let Some(name) = field.name {
                let name = self.string_table.resolve(name);
                let key = match carrier {
                    HirVariantCarrier::Choice { .. } => {
                        build_field_symbol_raw(name, !self.config.pretty)
                    }
                    HirVariantCarrier::Option => name.to_owned(),
                };
                let js_name = escape_js_string(&key);
                entries.push(format!("{js_name}: {js_value}"));
            } else {
                entries.push(js_value);
            }
        }

        let tag_entry = match carrier {
            HirVariantCarrier::Choice { .. } => format!("tag: {variant_index}"),
            HirVariantCarrier::Option => {
                let tag = if variant_index == 0 { "none" } else { "some" };
                format!("tag: \"{tag}\"")
            }
        };

        let mut all_entries = vec![tag_entry];
        all_entries.extend(entries);
        Ok(format!("{{ {} }}", all_entries.join(", ")))
    }

    // Preserve retained text transport when extracting the present option value.
    pub(super) fn lower_option_payload_get(
        &mut self,
        source: HirValueId,
        retain: bool,
    ) -> Result<String, InfrastructureFailure> {
        let source_js = self.lower_expr(source)?;
        if retain {
            Ok(format!(
                "__moth_retain_text_payload({source_js}, \"value\")"
            ))
        } else {
            Ok(format!("({source_js})[\"value\"]"))
        }
    }

    /// Custom values compare their fields, whether or not they have variants.
    fn is_custom_type_id(&self, type_id: TypeId) -> bool {
        self.type_environment.custom_type_for(type_id).is_some()
    }

    // ----------------------------
    //  Binary operator lowering
    // ----------------------------

    fn lower_bin_op(
        &mut self,
        left: HirValueId,
        operator: HirBinOp,
        right: HirValueId,
    ) -> Result<String, InfrastructureFailure> {
        let hir = self.hir;
        let left_type = hir.expressions.expression(left).ty;
        let right_type = hir.expressions.expression(right).ty;
        let option_equality = if matches!(operator, HirBinOp::Eq | HirBinOp::Ne) {
            self.option_equality_sides(left_type, right_type)
        } else {
            None
        };

        let left = self.lower_expr(left)?;
        let right = self.lower_expr(right)?;

        if let Some((left_side, right_side)) = option_equality {
            return self.lower_option_equality(left, left_side, operator, right, right_side);
        }

        if matches!(operator, HirBinOp::Eq | HirBinOp::Ne) {
            let equality = self.lower_typed_equality(left, left_type, right, right_type);
            return match operator {
                HirBinOp::Eq => Ok(equality),
                HirBinOp::Ne => Ok(format!("(!{equality})")),
                _ => crate::compiler_bug!(
                    CompilerStage::BackendLowering,
                    "JS equality dispatch already restricted this arm to HirBinOp::Eq or HirBinOp::Ne"
                ),
            };
        }

        // Relational Number/BigInt operators compare exact integer values directly without
        // coercing either carrier to the other. StringAppend remains ordinary JS concatenation.
        let js_operator = match operator {
            HirBinOp::StringAppend => "+",
            HirBinOp::Eq | HirBinOp::Ne => crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "JS equality/inequality already returned at the Eq/Ne dispatch above this relational match"
            ),
            HirBinOp::Lt => "<",
            HirBinOp::Le => "<=",
            HirBinOp::Gt => ">",
            HirBinOp::Ge => ">=",
            // Short-circuit runtime semantics are guaranteed by HIR CFG lowering:
            // `and`/`or` may arrive here as plain BinOp only when both operands are side-effect
            // free at expression level. Branch-gated RHS evaluation is lowered earlier.
            HirBinOp::And => "&&",
            HirBinOp::Or => "||",
        };

        if matches!(
            operator,
            HirBinOp::Lt | HirBinOp::Le | HirBinOp::Gt | HirBinOp::Ge
        ) {
            return Ok(self.lower_ordered_comparison(&left, &right, left_type, js_operator));
        }
        Ok(format!("({left} {js_operator} {right})"))
    }

    pub(crate) fn lower_ordered_comparison(
        &self,
        left: &str,
        right: &str,
        compared_type: TypeId,
        operator: &str,
    ) -> String {
        if compared_type == self.type_environment.builtins().char {
            // JS string ordering uses UTF-16 units. Moth Char orders Unicode scalar values.
            format!("(({left}).codePointAt(0) {operator} ({right}).codePointAt(0))")
        } else {
            format!("({left} {operator} {right})")
        }
    }

    fn option_equality_sides(
        &self,
        left_type: TypeId,
        right_type: TypeId,
    ) -> Option<(OptionComparisonSide, OptionComparisonSide)> {
        let left_side = self.classify_option_comparison_side(left_type);
        let right_side = self.classify_option_comparison_side(right_type);

        if matches!(left_side, OptionComparisonSide::Option { .. })
            || matches!(right_side, OptionComparisonSide::Option { .. })
        {
            Some((left_side, right_side))
        } else {
            None
        }
    }

    fn classify_option_comparison_side(&self, type_id: TypeId) -> OptionComparisonSide {
        let Some(inner_type) = self.type_environment.option_inner_type(type_id) else {
            return OptionComparisonSide::Other { type_id };
        };

        if inner_type == self.type_environment.builtins().none {
            return OptionComparisonSide::NoneLiteral;
        }

        OptionComparisonSide::Option { inner_type }
    }

    fn lower_option_equality(
        &mut self,
        left: String,
        left_side: OptionComparisonSide,
        operator: HirBinOp,
        right: String,
        right_side: OptionComparisonSide,
    ) -> Result<String, InfrastructureFailure> {
        let equality = match (left_side, right_side) {
            (OptionComparisonSide::Option { .. }, OptionComparisonSide::NoneLiteral) => {
                format!("(({left}).tag === \"none\")")
            }

            (OptionComparisonSide::NoneLiteral, OptionComparisonSide::Option { .. }) => {
                format!("(({right}).tag === \"none\")")
            }

            (
                OptionComparisonSide::Option {
                    inner_type: left_type,
                },
                OptionComparisonSide::Option {
                    inner_type: right_type,
                },
            ) => {
                let inner_equality = self.lower_typed_equality(
                    self.lower_comparable_payload(&left, left_type),
                    left_type,
                    self.lower_comparable_payload(&right, right_type),
                    right_type,
                );
                format!(
                    "((({left}).tag === ({right}).tag) && ((({left}).tag === \"none\") || {inner_equality}))"
                )
            }

            (
                OptionComparisonSide::Option { inner_type },
                OptionComparisonSide::Other { type_id },
            ) => {
                let inner_equality = self.lower_typed_equality(
                    self.lower_comparable_payload(&left, inner_type),
                    inner_type,
                    right,
                    type_id,
                );
                format!("((({left}).tag === \"some\") && {inner_equality})")
            }

            (
                OptionComparisonSide::Other { type_id },
                OptionComparisonSide::Option { inner_type },
            ) => {
                let inner_equality = self.lower_typed_equality(
                    left,
                    type_id,
                    self.lower_comparable_payload(&right, inner_type),
                    inner_type,
                );
                format!("((({right}).tag === \"some\") && {inner_equality})")
            }

            _ => crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "JavaScript backend received option equality without an option operand"
            ),
        };

        match operator {
            HirBinOp::Eq => Ok(equality),
            HirBinOp::Ne => Ok(format!("(!{equality})")),
            _ => crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "JavaScript backend received non-equality option comparison"
            ),
        }
    }

    fn numeric_type_uses_bigint_carrier(&self, type_id: TypeId) -> Option<bool> {
        if self.type_environment.fixed_scalar(type_id) == Some(FixedScalar::Byte) {
            return Some(false);
        }

        let scalar = NumericScalar::from_type_id(type_id, self.type_environment)?;
        let carrier = JsNumericCarrier::for_scalar(scalar)?;
        Some(matches!(
            carrier,
            JsNumericCarrier::BigInteger { .. } | JsNumericCarrier::ScaledInteger { .. }
        ))
    }

    pub(crate) fn lower_comparable_payload(&self, carrier: &str, payload_type: TypeId) -> String {
        let value = format!("({carrier}).value");
        if payload_type == self.type_environment.builtins().string {
            format!("__moth_unwrap_text({value})")
        } else {
            value
        }
    }

    /// Lower equality according to the semantic types of both operands.
    ///
    /// WHAT: selects language equality for String and choice carriers and loosens only numeric
    ///       equality whose JS carriers differ, preserving exact Number/BigInt comparisons.
    /// WHY: option equality can compare an inner numeric value with a different fixed-width type,
    ///      so carrier identity must be checked at the actual value boundary.
    pub(crate) fn lower_typed_equality(
        &mut self,
        left: String,
        left_type: TypeId,
        right: String,
        right_type: TypeId,
    ) -> String {
        if self.is_custom_type_id(left_type) && self.is_custom_type_id(right_type) {
            self.used_choice_equality = true;
            return format!("__moth_choice_eq({left}, {right})");
        }

        let numeric_carriers_differ = match (
            self.numeric_type_uses_bigint_carrier(left_type),
            self.numeric_type_uses_bigint_carrier(right_type),
        ) {
            (Some(left_bigint), Some(right_bigint)) => left_bigint != right_bigint,
            _ => false,
        };
        let equality = if numeric_carriers_differ { "==" } else { "===" };

        format!("({left} {equality} {right})")
    }

    // ---------------------------
    //  Unary operator lowering
    // ---------------------------

    /// Lower consecutive unary operators without recursive lowering or repeated child copies.
    ///
    /// Each operator keeps its parenthesized layer. Other expression kinds remain owned by
    /// `lower_expr`, so their conversions, precedence and lowering effects are unchanged.
    fn lower_unary_op(
        &mut self,
        mut operator: HirUnaryOp,
        mut operand: HirValueId,
    ) -> Result<String, InfrastructureFailure> {
        let mut rendered = String::new();
        let mut closing_parentheses = 0;

        loop {
            rendered.push_str(match operator {
                HirUnaryOp::Not => "(!",
                HirUnaryOp::EscapeHtml => {
                    self.used_escape_html = true;
                    "__moth_escape_html("
                }
            });
            closing_parentheses += 1;

            let expression = self.hir.expressions.expression(operand);
            let HirExpressionKind::UnaryOp {
                op,
                operand: next_operand,
            } = &expression.kind
            else {
                break;
            };
            operator = *op;
            operand = *next_operand;
        }

        let terminal_operand = self.lower_expr(operand)?;
        rendered.reserve(terminal_operand.len() + closing_parentheses);
        rendered.push_str(&terminal_operand);
        for _ in 0..closing_parentheses {
            rendered.push(')');
        }

        Ok(rendered)
    }

    // -----------------------
    //  Map literal lowering
    // -----------------------

    /// Lower a map literal expression into a `__moth_map_new` call.
    ///
    /// WHAT: converts each `HirMapEntry` into a `[key, value]` pair and wraps the array in
    /// `__moth_map_new` so the runtime constructs a branded ordered-map wrapper.
    /// WHY: map literals are first-class compiler-owned values; the backend must not emit
    ///      raw JS `Map` constructors because the runtime helper layer owns the branded shape.
    fn lower_map_literal(
        &mut self,
        type_id: TypeId,
        entries: HirMapEntryRange,
    ) -> Result<String, InfrastructureFailure> {
        let Some(_map_shape) = self.type_environment.map_shape(type_id) else {
            crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "JS backend lowered a map literal whose type is not a map"
            );
        };

        let hir = self.hir;
        let entries = hir.expressions.map_entries(entries);
        let mut lowered_entries = Vec::with_capacity(entries.len());
        for entry in entries {
            let key = self.lower_expr(entry.key)?;
            let value = self.lower_retained_edge(entry.value)?;
            lowered_entries.push(format!("[{key}, {value}]"));
        }

        Ok(format!("__moth_map_new([{}])", lowered_entries.join(", ")))
    }
}

// -----------------
//  Escape helpers
// -----------------

pub(crate) fn escape_js_string(value: &str) -> String {
    let mut escaped = String::from("\"");

    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            control if control.is_control() => {
                escaped.push_str(&format!("\\u{:04X}", control as u32));
            }
            normal => escaped.push(normal),
        }
    }
    escaped.push('"');
    escaped
}

/// Returns the JavaScript expression implementing one builtin cast policy.
pub(super) fn js_cast_expression_for_policy(
    policy: BuiltinCastPolicyId,
    value: &str,
) -> Result<String, InfrastructureFailure> {
    match policy {
        BuiltinCastPolicyId::NumericConversion { source, target } => {
            JsNumericConversion::classify(source, target)
                .map(|conversion| conversion.expression(value, source, target))
        }
        BuiltinCastPolicyId::ByteToU8 | BuiltinCastPolicyId::U8ToByte => Ok(value.to_owned()),
        // The fixed carrier owns this array. Selecting it preserves sharing across views.
        BuiltinCastPolicyId::FoldedCollectionCapacityErasure => Ok(format!("({value}).items")),
        BuiltinCastPolicyId::StringToGeneratedLink(_) => Err(InfrastructureFailure::internal(
            CompilerStage::BackendLowering,
            "a computed generated link reached JavaScript lowering",
        )),
        BuiltinCastPolicyId::NumericToString(NumericScalar::Number(scale)) => {
            Ok(format!("__moth_format_number({value}, {})", scale.get()))
        }
        BuiltinCastPolicyId::NumericToString(scalar) if scalar.is_integer() => {
            Ok(format!("__moth_cast_int_to_string({value})"))
        }
        BuiltinCastPolicyId::NumericToString(scalar) => {
            let precision = scalar.binary_float_precision().unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::BackendLowering,
                    "JS backend received a non-numeric string formatting policy for {scalar}"
                )
            });
            Ok(format!(
                "__moth_cast_float_to_string({value}, {}, \"{scalar}\")",
                binary_float_precision_bits(precision),
            ))
        }
        BuiltinCastPolicyId::BoolToString => Ok(format!("__moth_cast_bool_to_string({value})")),
        BuiltinCastPolicyId::CharToString => Ok(format!("__moth_cast_char_to_string({value})")),
        BuiltinCastPolicyId::CharToInt => Ok(format!("__moth_cast_char_to_int({value})")),
        BuiltinCastPolicyId::StringToError => Ok(format!("__moth_cast_string_to_error({value})")),
        BuiltinCastPolicyId::ErrorToString => Ok(format!("__moth_cast_error_to_string({value})")),
        BuiltinCastPolicyId::IntToChar => Ok(format!("__moth_cast_int_to_char({value})")),
        BuiltinCastPolicyId::StringToNumeric(scalar @ NumericScalar::Number(scale)) => Ok(format!(
            "__moth_cast_number({value}, {}, \"{scalar}\")",
            scale.get()
        )),
        BuiltinCastPolicyId::StringToNumeric(scalar) if scalar.is_integer() => {
            let carrier = JsNumericCarrier::for_scalar(scalar).unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::BackendLowering,
                    "JS backend has no integer carrier for {scalar}"
                )
            });
            let (minimum, maximum) = carrier.integer_bounds_js().unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::BackendLowering,
                    "JS backend has no integer bounds for {scalar}"
                )
            });
            Ok(format!(
                "__moth_cast_int({value}, {minimum}, {maximum}, \"{scalar}\")",
            ))
        }
        BuiltinCastPolicyId::StringToNumeric(scalar) => {
            let precision = scalar.binary_float_precision().unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::BackendLowering,
                    "JS backend received a non-numeric parse policy for {scalar}"
                )
            });
            Ok(format!(
                "__moth_cast_float({value}, {}, \"{scalar}\")",
                binary_float_precision_bits(precision),
            ))
        }
        BuiltinCastPolicyId::StringToBool => Ok(format!("__moth_cast_string_to_bool({value})")),
        BuiltinCastPolicyId::StringToChar => Ok(format!("__moth_cast_string_to_char({value})")),
    }
}

fn escape_js_char(value: char) -> String {
    if value == '\0' {
        // The closing quote immediately follows the NUL escape in a Char literal.
        return "\"\\0\"".to_owned();
    }

    escape_js_string(value.encode_utf8(&mut [0; 4]))
}
