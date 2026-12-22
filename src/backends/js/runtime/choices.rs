//! Choice helpers for the JS runtime.
//!
//! Structural equality for custom values and their nested option and custom fields.

use crate::backends::js::JsEmitter;

impl<'hir> JsEmitter<'hir> {
    /// Compares the active graph after the frontend has checked equality eligibility.
    pub(crate) fn emit_runtime_choice_helpers(&mut self) {
        self.emit_line("function __moth_choice_eq(a, b, seen = new WeakMap()) {");
        self.with_indent(|emitter| {
            emitter.emit_line("a = __moth_unwrap_text(a);");
            emitter.emit_line("b = __moth_unwrap_text(b);");
            emitter.emit_line("if (a === null || b === null || typeof a !== \"object\" || typeof b !== \"object\") return a === b;");
            // Never short-circuit identical objects: a reachable NaN is unequal to itself.
            emitter.emit_line("let partners = seen.get(a);");
            emitter.emit_line("if (partners && partners.has(b)) return true;");
            emitter.emit_line("if (!partners) { partners = new WeakSet(); seen.set(a, partners); }");
            emitter.emit_line("partners.add(b);");
            emitter.emit_line("const keys = Object.keys(a);");
            emitter.emit_line("if (keys.length !== Object.keys(b).length) return false;");
            emitter.emit_line("for (const key of keys) {");
            emitter.with_indent(|inner| {
                inner.emit_line("if (!Object.hasOwn(b, key) || !__moth_choice_eq(a[key], b[key], seen)) return false;");
            });
            emitter.emit_line("}");
            emitter.emit_line("return true;");
        });
        self.emit_line("}");
        self.emit_line("");
    }
}
