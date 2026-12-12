//! String helpers for the JS runtime.
//!
//! WHAT: generic display conversion for `@core/io` console output via `__moth_io_write`.
//! WHY: absent values render as empty text and maps use a placeholder instead of JavaScript
//!      object text.

use crate::backends::js::JsEmitter;

impl<'hir> JsEmitter<'hir> {
    pub(crate) fn emit_runtime_string_helpers(&mut self, emitted_code_uses_maps: bool) {
        self.emit_line("function __moth_value_to_string(value) {");
        self.with_indent(|emitter| {
            emitter.emit_line("value = __moth_unwrap_text(value);");
            emitter.emit_line("if (value === undefined || value === null) {");
            emitter.with_indent(|em| em.emit_line("return \"\";"));
            emitter.emit_line("}");

            if emitted_code_uses_maps {
                emitter.emit_line("if (__moth_map_is_valid(value)) {");
                emitter.with_indent(|em| {
                    em.emit_line("return \"[map display unavailable]\";");
                });
                emitter.emit_line("}");
            }

            emitter.emit_line("return String(value);");
        });
        self.emit_line("}");
        self.emit_line("");
    }
}
