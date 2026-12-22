//! Error helpers for the JS runtime.
//!
//! Backend-created errors use the same lowered fields as source-authored `Error(...)`. The
//! result carrier gives lowering and runtime helpers one way to return a built-in failure.

use crate::backends::js::{
    JsEmitter, builtin_error_code_js_field_name, builtin_error_message_js_field_name,
    escape_js_string,
};
use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;

/// Formats a `__moth_error_result(message, code)` call for one builtin error.
///
/// WHY: generated helper sources embed `Error.code` from `BuiltinErrorCode`, its single Rust
/// owner, so collection and Core package helpers never hard-code a number in JavaScript.
pub(crate) fn error_result_source(error: BuiltinErrorCode) -> String {
    format!(
        "__moth_error_result({}, {})",
        escape_js_string(error.default_message()),
        error.as_u32()
    )
}

impl<'hir> JsEmitter<'hir> {
    /// Assertion identity is structural so hosts never infer it from application text.
    pub(crate) fn emit_runtime_assertion_helper(&mut self) {
        self.emit_line("function __moth_assertion_error(message) {");
        self.with_indent(|emitter| {
            emitter.emit_line("const error = new Error(__moth_unwrap_text(message));");
            emitter
                .emit_line("Object.defineProperty(error, \"__moth_assertion\", { value: true });");
            emitter.emit_line("return error;");
        });
        self.emit_line("}");
        self.emit_line("");
    }

    /// Emits the built-in `Error` constructor, result carrier and field accessors used by
    /// lowered code and runtime helpers. Accessors and the constructor use the field names
    /// selected for the output profile.
    pub(crate) fn emit_runtime_error_helpers(&mut self) {
        let release_build = !self.config.pretty;
        let message_field = builtin_error_message_js_field_name(release_build);
        let code_field = builtin_error_code_js_field_name(release_build);
        let message_field_literal = format!("{message_field:?}");
        let code_field_literal = format!("{code_field:?}");

        self.emit_line("function __moth_make_error(message, code) {");
        self.with_indent(|emitter| {
            emitter.emit_line("return {");
            emitter.with_indent(|em| {
                em.emit_line(&format!("{message_field}: message,"));
                em.emit_line(&format!("{code_field}: code,"));
            });
            emitter.emit_line("};");
        });
        self.emit_line("}");
        self.emit_line("");

        self.emit_line("function __moth_error_result(message, code) {");
        self.with_indent(|emitter| {
            emitter.emit_line("return { tag: \"err\", value: __moth_make_error(message, code) };");
        });
        self.emit_line("}");
        self.emit_line("");

        self.emit_line("function __moth_error_message(error) {");
        self.with_indent(|emitter| {
            emitter.emit_line(&format!(
                "const message = __moth_unwrap_text(error && error[{message_field_literal}] !== undefined ? error[{message_field_literal}] : error && error.message);",
            ));
            emitter.emit_line("return typeof message === \"string\" ? message : String(message ?? \"Unknown error\");");
        });
        self.emit_line("}");
        self.emit_line("");

        self.emit_line("function __moth_error_code(error) {");
        self.with_indent(|emitter| {
            emitter.emit_line(&format!(
                "const code = error && error[{code_field_literal}] !== undefined ? error[{code_field_literal}] : error && error.code;",
            ));
            // Error.code is the canonical unsigned code, so it always rides
            // the exact JS Number carrier; unknown shapes fall back to the plain zero code.
            emitter.emit_line("return typeof code === \"number\" ? code : 0;");
        });
        self.emit_line("}");
        self.emit_line("");
    }
}
