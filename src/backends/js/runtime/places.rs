//! Computed-place helpers for the JS runtime.
//!
//! WHAT: closures capturing the base storage + key for field/index access.
//! WHY: struct field and collection index mutations must route through the same
//! reference layer as slot bindings — returning a composable computed ref achieves
//! this uniformly, and capturing the base storage keeps a projected alias rooted in
//! the allocation the base held when the alias was bound.

use crate::backends::js::JsEmitter;

impl<'hir> JsEmitter<'hir> {
    /// Emits computed-place helpers for field and index access.
    ///
    /// WHAT: `__moth_field` and `__moth_index` each return a computed-place record that captures the
    /// object its base reference held when the record was constructed, plus the field or index key.
    /// The record implements `__moth_get`/`__moth_set` so it composes correctly with
    /// `__moth_read` and `__moth_write`.
    /// WHY: a projected alias must stay rooted in the allocation family its containing object
    /// belonged to at binding time. Re-resolving the base reference on every access would make a
    /// later rebinding of the base slot retarget reads and writes through the alias. Capturing the
    /// storage once keeps write-through aimed at the original field or element and lets other
    /// observers of that allocation see the change.
    pub(crate) fn emit_runtime_computed_place_helpers(&mut self) {
        self.emit_line("function __moth_field(baseRef, field) {");
        self.with_indent(|emitter| {
            emitter.emit_line("const base = __moth_read(baseRef);");
            emitter.emit_line("return {");
            emitter.with_indent(|em| {
                em.emit_line("__moth_ref: true,");
                em.emit_line("__moth_kind: \"computed\",");
                em.emit_line("__moth_get() {");
                em.with_indent(|inner| inner.emit_line("return base[field];"));
                em.emit_line("},");
                em.emit_line("__moth_set(value) {");
                em.with_indent(|inner| {
                    inner.emit_line("base[field] = __moth_replace_edge(base[field], value);")
                });
                em.emit_line("}");
            });
            emitter.emit_line("};");
        });
        self.emit_line("}");
        self.emit_line("");

        // Capture actual item storage (behind a wrapper for fixed collections) so rebinding
        // the base slot cannot retarget this place. I32 indices already use JS Number.
        self.emit_line("function __moth_index(baseRef, index) {");
        self.with_indent(|emitter| {
            emitter.emit_line("const collection = __moth_read(baseRef);");
            emitter.emit_line("if (typeof collection === \"string\") {");
            emitter.with_indent(|inner| {
                inner.emit_line("let offset = baseRef.__moth_scalar_cursor_offset ?? 0;");
                inner.emit_line("let position = baseRef.__moth_scalar_cursor_index ?? 0;");
                inner.emit_line("if (baseRef.__moth_scalar_cursor_value !== collection) { offset = 0; position = 0; }");
                inner.emit_line("while (position < index) { offset += collection.codePointAt(offset) > 0xffff ? 2 : 1; position += 1; }");
                inner.emit_line("while (position > index) {");
                inner.with_indent(|seek| {
                    seek.emit_line("offset -= 1;");
                    seek.emit_line("const unit = collection.charCodeAt(offset);");
                    seek.emit_line("if (unit >= 0xdc00 && unit <= 0xdfff && offset > 0) {");
                    seek.with_indent(|prev| {
                        prev.emit_line("const high = collection.charCodeAt(offset - 1);");
                        prev.emit_line("if (high >= 0xd800 && high <= 0xdbff) offset -= 1;");
                    });
                    seek.emit_line("}");
                    seek.emit_line("position -= 1;");
                });
                inner.emit_line("}");
                inner.emit_line("baseRef.__moth_scalar_cursor_value = collection;");
                inner.emit_line("baseRef.__moth_scalar_cursor_index = index;");
                inner.emit_line("baseRef.__moth_scalar_cursor_offset = offset;");
                inner.emit_line("const scalar = String.fromCodePoint(collection.codePointAt(offset));");
                inner.emit_line("return { __moth_ref: true, __moth_kind: \"computed\", __moth_get() { return scalar; } };");
            });
            emitter.emit_line("}");
            emitter.emit_line("const base = __moth_collection_items(collection);");
            emitter.emit_line("return {");
            emitter.with_indent(|em| {
                em.emit_line("__moth_ref: true,");
                em.emit_line("__moth_kind: \"computed\",");
                em.emit_line("__moth_get() {");
                em.with_indent(|inner| inner.emit_line("return base[index];"));
                em.emit_line("},");
                em.emit_line("__moth_set(value) {");
                em.with_indent(|inner| inner.emit_line("base[index] = __moth_replace_edge(base[index], value);"));
                em.emit_line("}");
            });
            emitter.emit_line("};");
        });
        self.emit_line("}");
        self.emit_line("");
    }
}
