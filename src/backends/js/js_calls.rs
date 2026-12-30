//! Call-target and call-statement lowering for the JavaScript backend.
//!
//! WHAT: owns call-target resolution, inline-expression substitution, and call-statement emission.
//! WHY: call-target lowering (user function, runtime helper, inline expression, or external
//! module export with generated glue) is a distinct concern from general statement orchestration.

use crate::backends::js::value_use::JsValueUse;
use crate::backends::js::{JsEmitter, NEVER_RETURNED_MESSAGE};
use crate::compiler_frontend::builtins::{CollectionBuiltinOp, byte_encoding_width};
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, compiler_errors::InfrastructureFailure,
};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::external_packages::{
    CallTarget, ExternalFunctionId, ExternalJsLowering,
};
use crate::compiler_frontend::hir::expression_store::HirValueRange;
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId};
use crate::compiler_frontend::hir::statements::HirLocalDestination;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

/// Result of lowering a call target for the JS backend.
///
/// WHAT: distinguishes between a regular function call (emit as `name(args)`) and an inline
/// expression (emit as a substituted expression template without call wrapping).
pub(crate) enum LoweredCallTarget {
    FunctionName(String),
    InlineExpression {
        template: String,
    },
    /// The callee is the first argument.
    FirstArgument,
}

impl<'hir> JsEmitter<'hir> {
    /// Lower a HIR call target into the JS name or inline template to emit.
    pub(crate) fn lower_call_target(
        &mut self,
        target: &CallTarget,
    ) -> Result<LoweredCallTarget, InfrastructureFailure> {
        match target {
            CallTarget::Local(function_id) => Ok(LoweredCallTarget::FunctionName(
                self.function_name(*function_id)?.to_owned(),
            )),
            CallTarget::CrossModule(origin) => self
                .config
                .source_function_names
                .get(origin)
                .cloned()
                .map(LoweredCallTarget::FunctionName)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::BackendLowering, format!(
                        "JavaScript backend received unresolved cross-module function target {origin:?}"
                    ))
                }),
            CallTarget::ModulePrivate(identity) => self
                .config
                .module_private_function_names
                .get(identity)
                .cloned()
                .map(LoweredCallTarget::FunctionName)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::BackendLowering, format!(
                        "JavaScript backend received unresolved module-private function target {identity:?}"
                    ))
                }),
            CallTarget::Generated(identity) => self
                .config
                .generated_function_names
                .get(identity.as_ref())
                .cloned()
                .map(LoweredCallTarget::FunctionName)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::BackendLowering, format!(
                        "JavaScript backend received unresolved generated function target {identity:?}"
                    ))
                }),
            CallTarget::Callback(_) => Ok(LoweredCallTarget::FirstArgument),
            CallTarget::External(id) => {
                self.referenced_external_functions.insert(*id);
                let function_def = self
                    .config
                    .external_package_registry
                    .get_function_by_id(*id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::BackendLowering, format!(
                            "JavaScript backend: unknown external function '{}'",
                            id.name()
                        ))
                    })?;
                let lowering = function_def.lowerings.js.as_ref().ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::BackendLowering, format!(
                        "JavaScript backend: no JS lowering registered for external function '{}'",
                        id.name()
                    ))
                })?;
                match lowering {
                    ExternalJsLowering::RuntimeFunction(name) => {
                        if self.config.external_module_export_glue_enabled
                            && let Some(asset) = self.config.external_package_registry.scalar_wat_adapter(*id)
                        {
                            return Ok(LoweredCallTarget::FunctionName(asset.wrapper_name()));
                        }
                        Ok(LoweredCallTarget::FunctionName(name.clone()))
                    }
                    ExternalJsLowering::InlineExpression(template) => {
                        Ok(LoweredCallTarget::InlineExpression {
                            template: template.clone(),
                        })
                    }
                    ExternalJsLowering::ExternalModuleExport { export_name } => {
                        if self.config.external_module_export_glue_enabled {
                            let glue_name =
                                crate::backends::js::external_module_export_glue_function_name(*id);
                            Ok(LoweredCallTarget::FunctionName(glue_name))
                        } else {
                            Err(InfrastructureFailure::internal(CompilerStage::BackendLowering, format!(
                                "JavaScript backend: external module export '{}' requires generated HTML glue before lowering.",
                                export_name
                            )))
                        }
                    }
                }
            }
        }
    }

    /// Emit a complete `HirStatementKind::Call` as JS source lines.
    ///
    /// WHAT: lowers the target, lowers each argument with the correct value-use context,
    /// builds the call expression, and emits the result assignment if present.
    pub(crate) fn emit_call_statement(
        &mut self,
        target: &CallTarget,
        args: HirValueRange,
        results: &[HirLocalDestination],
    ) -> Result<(), InfrastructureFailure> {
        let mut call = self.lower_call_expression(target, args, None)?;
        if matches!(target, CallTarget::Callback(_)) && !results.is_empty() {
            // Only a callback that can't fail is called without a failure edge. It still returns
            // the carrier that its function type promises.
            call.push_str(".value");
        }
        match results {
            [] => self.emit_line(&format!("{call};")),
            [result] => self.emit_value_destination(*result, &call)?,
            _ => {
                // Capture every ABI slot before updates can alter aliased destinations.
                let returned = self.next_temp_identifier("__call_results");
                self.emit_line(&format!("const {returned} = {call};"));
                let mut captured = Vec::with_capacity(results.len());
                for index in 0..results.len() {
                    let slot = self.next_temp_identifier("__call_slot");
                    self.emit_line(&format!("const {slot} = {returned}[{index}];"));
                    captured.push(slot);
                }
                for (result, slot) in results.iter().zip(captured) {
                    self.emit_value_destination(*result, &slot)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn lower_call_expression(
        &mut self,
        target: &CallTarget,
        args: HirValueRange,
        success_destination: Option<LocalId>,
    ) -> Result<String, InfrastructureFailure> {
        let hir = self.hir;
        let args = hir.expressions.values(args);
        // Byte-encoding helpers receive the scalar and width selected by validated HIR. A
        // write's scalar comes from its exact value operand type; a read's scalar comes from its
        // success destination type. The resolved ExternalFunctionId already carries byte order.
        let byte_encoding = match target {
            CallTarget::External(id) => CollectionBuiltinOp::from_external_function_id(*id)
                .filter(|operation| operation.is_byte_encoding())
                .map(|operation| {
                    self.byte_encoding_scalar_for_call(operation, args, success_destination)
                })
                .transpose()?,
            _ => None,
        };
        let text_call = match (target, args.first()) {
            (CallTarget::External(id), Some(receiver))
                if hir.expressions.expression(*receiver).ty == builtin_type_ids::STRING =>
            {
                match id {
                    ExternalFunctionId::CollectionLength => {
                        self.used_collection_text_length = true;
                        Some(("__moth_text_length", false))
                    }
                    ExternalFunctionId::CollectionGet => {
                        Some(("__moth_char_collection_get", false))
                    }
                    ExternalFunctionId::CollectionPushGrowable => {
                        Some(("__moth_char_collection_push", true))
                    }
                    ExternalFunctionId::CollectionSet => Some(("__moth_char_collection_set", true)),
                    ExternalFunctionId::CollectionRemove => {
                        Some(("__moth_char_collection_remove", true))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let lowered_target = match text_call {
            Some((name, _)) => LoweredCallTarget::FunctionName(name.to_owned()),
            None => self.lower_call_target(target)?,
        };
        let mut args = args
            .iter()
            .enumerate()
            .map(|(index, arg)| {
                if text_call.is_none()
                    && matches!(
                        (target, index),
                        (CallTarget::External(ExternalFunctionId::CollectionSet), 2)
                            | (
                                CallTarget::External(
                                    ExternalFunctionId::CollectionPushGrowable
                                        | ExternalFunctionId::CollectionPushFixed
                                        | ExternalFunctionId::CollectionAppendProven
                                ),
                                1
                            )
                    )
                {
                    return self.lower_retained_edge(*arg);
                }
                // The callee is read as the function value itself, never as a passed binding.
                if index == 0 && matches!(target, CallTarget::Callback(_)) {
                    return self.lower_expr(*arg);
                }
                let use_context = if !matches!(target, CallTarget::External(_))
                    || (index == 0 && text_call.is_some_and(|(_, needs_place)| needs_place))
                {
                    JsValueUse::MothCallArgument
                } else {
                    JsValueUse::HostCallArgument
                };
                self.lower_expression_for_use(*arg, use_context)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if let Some((scalar, width)) = byte_encoding {
            args.push(format!("\"{}\"", scalar.name()));
            args.push(width.to_string());
        }

        let call = match &lowered_target {
            LoweredCallTarget::FunctionName(name) => {
                format!("{name}({})", args.join(", "))
            }
            LoweredCallTarget::FirstArgument => {
                let (callee, args) = args.split_first().ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::BackendLowering,
                        "JavaScript backend received a callback invocation without its callee",
                    )
                })?;
                format!("({callee})({})", args.join(", "))
            }
            LoweredCallTarget::InlineExpression { template } => {
                substitute_inline_expression(template, &args)?
            }
        };

        Ok(call)
    }

    /// Return the exact byte-encoding scalar and byte width selected by validated HIR for one
    /// call.
    ///
    /// WHAT: reads a write's scalar from its value operand type and a read's scalar from its
    ///       success destination type.
    /// WHY: the erased collection ABI carries no scalar or width; a backend must not infer a
    ///      width from the runtime value, bytes or offsets. The resolved external ID already
    ///      fixes byte order, and HIR validation admitted only eligible fixed scalars.
    fn byte_encoding_scalar_for_call(
        &self,
        operation: CollectionBuiltinOp,
        arguments: &[HirValueId],
        success_destination: Option<LocalId>,
    ) -> Result<(FixedScalar, u32), InfrastructureFailure> {
        let type_id = match operation.byte_value_slot() {
            Some(slot) => {
                let argument = arguments.get(slot + 1).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::BackendLowering,
                        format!(
                            "JavaScript backend: byte encoding call {} is missing its value argument",
                            operation.source_name()
                        ),
                    )
                })?;
                self.hir.expressions.expression(*argument).ty
            }
            None => {
                let result = success_destination.ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::BackendLowering,
                        format!(
                            "JavaScript backend: byte decoding call {} is missing its success destination",
                            operation.source_name()
                        ),
                    )
                })?;
                self.local_type(result)?
            }
        };
        self.type_environment
            .fixed_scalar(type_id)
            .and_then(|scalar| byte_encoding_width(scalar).map(|width| (scalar, width)))
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::BackendLowering,
                    format!(
                        "JavaScript backend: byte encoding call {} has ineligible scalar type {type_id:?}",
                        operation.source_name()
                    ),
                )
            })
    }

    /// Emit a `HirTerminator::NeverCall` as one ordinary call followed by the defensive stop.
    ///
    /// WHAT: evaluates and emits the declared target exactly once, then throws the
    ///       compiler-owned violated-contract error.
    /// WHY: a `-> !` callee has no success continuation. Argument evaluation, mutation and
    ///      parameter-capability effects must happen in ordinary call order, but control must
    ///      never continue into code the frontend proved unreachable if a foreign or generated
    ///      implementation returns anyway.
    pub(crate) fn emit_never_call_terminator(
        &mut self,
        target: &CallTarget,
        args: HirValueRange,
    ) -> Result<(), InfrastructureFailure> {
        self.emit_call_statement(target, args, &[])?;
        self.emit_runtime_failure_terminator(NEVER_RETURNED_MESSAGE);
        Ok(())
    }
}

/// Substitute lowered argument expressions into an inline expression template.
///
/// WHAT: replaces positional placeholders `#0`, `#1`, ... in the template with the corresponding
/// lowered argument string.
/// WHY: inline expressions are raw JS snippets; arguments are spliced in positionally so the
/// backend emits a single expression instead of a helper call.
pub(super) fn substitute_inline_expression(
    template: &str,
    args: &[String],
) -> Result<String, InfrastructureFailure> {
    let mut result = String::new();
    let mut seen_placeholders = vec![0usize; args.len()];
    let mut last_copied_byte = 0usize;
    let mut chars = template.char_indices().peekable();

    while let Some((start_byte, character)) = chars.next() {
        if character != '#' {
            continue;
        }

        let digit_start_byte = start_byte + character.len_utf8();
        let mut digit_end_byte = digit_start_byte;
        while let Some(&(next_byte, next_character)) = chars.peek() {
            if !next_character.is_ascii_digit() {
                break;
            }

            digit_end_byte = next_byte + next_character.len_utf8();
            chars.next();
        }

        if digit_end_byte == digit_start_byte {
            continue;
        }

        let placeholder = &template[start_byte..digit_end_byte];
        let argument_index = template[digit_start_byte..digit_end_byte]
            .parse::<usize>()
            .map_err(|_| {
                InfrastructureFailure::internal(CompilerStage::BackendLowering, format!(
                    "JavaScript backend: inline expression template contains invalid placeholder '{placeholder}'"
                ))
            })?;

        let Some(argument) = args.get(argument_index) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::BackendLowering,
                format!(
                    "JavaScript backend: inline expression template contains placeholder '{placeholder}' but only {} argument(s) were provided.",
                    args.len()
                ),
            ));
        };

        seen_placeholders[argument_index] += 1;
        if seen_placeholders[argument_index] > 1 {
            return Err(InfrastructureFailure::internal(
                CompilerStage::BackendLowering,
                format!(
                    "JavaScript backend: inline expression template contains duplicate placeholder '{placeholder}'. Each argument must be referenced at most once."
                ),
            ));
        }

        result.push_str(&template[last_copied_byte..start_byte]);
        result.push_str(argument);
        last_copied_byte = digit_end_byte;
    }

    result.push_str(&template[last_copied_byte..]);

    for (index, count) in seen_placeholders.iter().enumerate() {
        if *count == 0 {
            let placeholder = format!("#{index}");
            return Err(InfrastructureFailure::internal(
                CompilerStage::BackendLowering,
                format!(
                    "JavaScript backend: inline expression template is missing placeholder '{placeholder}'"
                ),
            ));
        }
    }

    Ok(result)
}
