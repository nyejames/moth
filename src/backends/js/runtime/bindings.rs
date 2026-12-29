//! Binding helpers for the JS runtime.
//!
//! WHAT: reference record construction, parameter normalisation, slot read/write,
//! and alias-chain resolution.
//! WHY: every local and parameter in emitted JS flows through this layer so
//! higher-level emission code can assume uniform binding semantics.

use crate::backends::js::JsEmitter;

impl<'hir> JsEmitter<'hir> {
    /// Emits the core binding and slot read/write helpers.
    ///
    /// WHAT: `__moth_is_ref` identifies reference records; `__moth_binding` and
    /// `__moth_alias_binding` construct fresh slot and alias bindings; `__moth_param_binding`
    /// normalises call arguments from plain JS values or alias refs;
    /// `__moth_resolve` walks alias chains; `__moth_read`/`__moth_write` perform guarded slot or
    /// computed-place reads and writes.
    /// WHY: every local and parameter in emitted JS flows through this layer so higher-level
    /// emission code can assume uniform binding semantics.
    pub(crate) fn emit_runtime_binding_helpers(&mut self) {
        self.emit_line("function __moth_is_ref(value) {");
        self.with_indent(|emitter| {
            emitter.emit_line(
                "return value !== null && typeof value === \"object\" && value.__moth_ref === true;",
            );
        });
        self.emit_line("}");
        self.emit_line("");

        self.emit_line("function __moth_binding(value) {");
        self.with_indent(|emitter| {
            emitter.emit_line(
                "return { __moth_ref: true, __moth_kind: \"binding\", __moth_mode: \"slot\", __moth_slot: { value }, __moth_target: null };",
            );
        });
        self.emit_line("}");
        self.emit_line("");

        self.emit_line("function __moth_alias_binding(ref) {");
        self.with_indent(|emitter| {
            // Alias updates always write through. A later definition replaces the wrapper,
            // so this binding never needs an unused value slot of its own.
            emitter.emit_line(
                "return { __moth_ref: true, __moth_kind: \"binding\", __moth_mode: \"alias\", __moth_slot: null, __moth_target: ref };",
            );
        });
        self.emit_line("}");
        self.emit_line("");

        self.emit_line("function __moth_param_binding(value) {");
        self.with_indent(|emitter| {
            // Calls from JS hosts can pass plain values; Moth-to-Moth calls pass
            // reference records. Normalise both so function bodies only deal with bindings.
            emitter.emit_line("if (!__moth_is_ref(value)) {");
            emitter.with_indent(|em| em.emit_line("return __moth_binding(value);"));
            emitter.emit_line("}");
            emitter.emit_line("if (value.__moth_kind === \"binding\") {");
            emitter.with_indent(|em| em.emit_line("return value;"));
            emitter.emit_line("}");
            // Computed-place ref: wrap in an alias binding so callers get a uniform handle.
            emitter.emit_line("return __moth_alias_binding(value);");
        });
        self.emit_line("}");
        self.emit_line("");

        self.emit_line("function __moth_resolve(ref) {");
        self.with_indent(|emitter| {
            // Walk alias chains until a slot binding or computed-place ref is reached.
            emitter.emit_line(
                "while (ref.__moth_kind === \"binding\" && ref.__moth_mode === \"alias\") {",
            );
            emitter.with_indent(|em| em.emit_line("ref = ref.__moth_target;"));
            emitter.emit_line("}");
            emitter.emit_line("return ref;");
        });
        self.emit_line("}");
        self.emit_line("");

        self.emit_line("function __moth_read_storage(ref) {");
        self.with_indent(|emitter| {
            emitter.emit_line("const resolved = __moth_resolve(ref);");
            emitter.emit_line(
                "return resolved.__moth_kind === \"binding\" ? resolved.__moth_slot.value : resolved.__moth_get();",
            );
        });
        self.emit_line("}");
        self.emit_line("");
        // Only extra identity-carrying bindings and retained places need a shared text cell.
        if !self.config.shared_runtime_prelude {
            self.emit_javascript_source(super::super::JS_TEXT_CELL_SET);
        }
        self.emit_javascript_source(
            r#"function __moth_is_text_cell(value) {
    return __moth_retained_text_cells.has(value);
}
function __moth_retained_text(value) {
    if (__moth_is_text_cell(value)) return value;
    const cell = { value };
    __moth_retained_text_cells.add(cell);
    return cell;
}
function __moth_retained_text_binding(value) {
    const binding = __moth_binding(__moth_retained_text(value));
    binding.__moth_slot.retains_text = true;
    return binding;
}
function __moth_retain_text_parameter(argument) {
    if (!__moth_is_ref(argument)) return __moth_retained_text_binding(argument);
    const value = __moth_read_retained_place(argument);
    return __moth_is_text_cell(value) ? __moth_param_binding(argument) : __moth_retained_text_binding(value);
}
function __moth_cell_parameter(argument) {
    const binding = __moth_param_binding(argument);
    const resolved = __moth_resolve(binding);
    if (resolved.__moth_kind === "binding") {
        const slot = resolved.__moth_slot;
        slot.retains_text = true;
        slot.value = __moth_retained_text(slot.value);
    }
    return binding;
}
function __moth_unwrap_text(value) {
    return __moth_is_text_cell(value) ? value.value : value;
}
function __moth_read(ref) {
    return __moth_unwrap_text(__moth_read_storage(ref));
}
function __moth_retain_text_place(ref) {
    return __moth_retained_text(__moth_read_retained_place(ref));
}
function __moth_read_retained_place(ref) {
    const place = __moth_resolve(ref);
    if (place.__moth_kind === "binding") return place.__moth_slot.value;
    const value = place.__moth_get();
    if (__moth_is_text_cell(value)) return value;
    const retained = __moth_retained_text(value);
    place.__moth_set(retained);
    return retained;
}
function __moth_retain_text_payload(carrier, field) {
    const value = carrier[field];
    if (__moth_is_text_cell(value)) return value;
    return carrier[field] = __moth_retained_text(value);
}
function __moth_rewrite_text(ref, replacement) {
    const value = __moth_read_storage(ref);
    if (__moth_is_text_cell(value)) value.value = replacement;
    else __moth_write(ref, replacement);
}
function __moth_replace_edge(previous, value) {
    return __moth_is_text_cell(previous) ? __moth_retained_text(value) : value;
}"#,
        );
        self.emit_line("");

        self.emit_line("function __moth_write(ref, value) {");
        self.with_indent(|emitter| {
            emitter.emit_line("const resolved = __moth_resolve(ref);");
            emitter.emit_line("if (resolved.__moth_kind === \"binding\") {");
            emitter.with_indent(|em| {
                em.emit_line("const slot = resolved.__moth_slot;");
                em.emit_line(
                    "slot.value = slot.retains_text ? __moth_retained_text(value) : value;",
                );
            });
            emitter.emit_line("} else {");
            emitter.with_indent(|em| em.emit_line("resolved.__moth_set(value);"));
            emitter.emit_line("}");
            emitter.emit_line("return value;");
        });
        self.emit_line("}");
        self.emit_line("");
    }
}
