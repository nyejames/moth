//! Map helpers for the JS runtime.
//!
//! WHAT: runtime contracts for ordered hashmaps.
//! WHY: fallible map operations return structured carriers, while infallible operations
//! stay plain JS helpers so the backend surface matches the language semantics.
//!
//! Map representation:
//! - Maps are branded `{ __moth_kind: "ordered_map", map: new Map() }` wrappers.
//!
//! Semantic policy:
//! - `get`, `set`, and `remove` return `{ tag: "ok", value: ... }` or `{ tag: "err", value: ... }`.
//! - `contains`, `clear`, and `length` are infallible helpers matching language semantics.
//! - `get` missing key → `BuiltinErrorCode::MapKeyNotFound`.
//! - `remove` missing key → `BuiltinErrorCode::MapKeyNotFound`.
//! - Invalid receivers for fallible helpers → `BuiltinErrorCode::MapExpectedOrderedMap`.
//! - Error messages are deterministic and do not render arbitrary keys.

use super::error_result_source;
use crate::backends::js::JsEmitter;
use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;

impl<'hir> JsEmitter<'hir> {
    pub(crate) fn emit_runtime_map_helpers(&mut self) {
        let invalid_map = error_result_source(BuiltinErrorCode::MapExpectedOrderedMap);
        let key_not_found = error_result_source(BuiltinErrorCode::MapKeyNotFound);

        // Map lengths are exactly I32, whose JS carrier is the exact Number carrier.
        let length_value = "map.map.size";

        // Branded wrapper so runtime helpers can distinguish maps from arbitrary objects.
        self.emit_line("function __moth_map_new(entries) {");
        self.with_indent(|emitter| {
            emitter.emit_line("const map = new Map();");
            emitter.emit_line("if (Array.isArray(entries)) {");
            emitter.with_indent(|em| {
                em.emit_line("for (const entry of entries) {");
                em.with_indent(|inner| {
                    inner.emit_line("if (Array.isArray(entry) && entry.length === 2) {");
                    inner.with_indent(|deepest| {
                        deepest.emit_line("map.set(entry[0], entry[1]);");
                    });
                    inner.emit_line("}");
                });
                em.emit_line("}");
            });
            emitter.emit_line("}");
            emitter.emit_line("return { __moth_kind: \"ordered_map\", map: map };");
        });
        self.emit_line("}");
        self.emit_line("");

        // Validation gate shared by all fallible map operations.
        self.emit_line("function __moth_map_is_valid(value) {");
        self.with_indent(|emitter| {
            emitter.emit_line(
                "return value !== null && typeof value === \"object\" && value.__moth_kind === \"ordered_map\" && value.map instanceof Map;",
            );
        });
        self.emit_line("}");
        self.emit_line("");

        // Fallible accessor: invalid receiver -> MapExpectedOrderedMap, missing key -> MapKeyNotFound.
        self.emit_line("function __moth_map_get(map, key) {");
        self.with_indent(|emitter| {
            emitter.emit_line("if (!__moth_map_is_valid(map)) {");
            emitter.with_indent(|em| {
                em.emit_line(&format!("return {invalid_map};"));
            });
            emitter.emit_line("}");
            emitter.emit_line("if (!map.map.has(key)) {");
            emitter.with_indent(|em| {
                em.emit_line(&format!("return {key_not_found};"));
            });
            emitter.emit_line("}");
            emitter.emit_line("return { tag: \"ok\", value: map.map.get(key) };");
        });
        self.emit_line("}");
        self.emit_line("");

        // Infallible helpers do not validate the receiver or return error carriers.
        self.emit_line("function __moth_map_contains(map, key) {");
        self.with_indent(|emitter| {
            emitter.emit_line("return map.map.has(key);");
        });
        self.emit_line("}");
        self.emit_line("");

        // Fallible mutation: only validates the receiver; the key is always inserted.
        self.emit_line("function __moth_map_set(map, key, value) {");
        self.with_indent(|emitter| {
            emitter.emit_line("if (!__moth_map_is_valid(map)) {");
            emitter.with_indent(|em| {
                em.emit_line(&format!("return {invalid_map};"));
            });
            emitter.emit_line("}");
            emitter.emit_line("if (map.map.size >= 2147483647 && !map.map.has(key)) throw new RangeError(\"Map length exceeds the I32 length carrier\");");
            emitter.emit_line("map.map.set(key, value);");
            emitter.emit_line("return { tag: \"ok\", value: null };");
        });
        self.emit_line("}");
        self.emit_line("");

        // Fallible mutation: missing key -> MapKeyNotFound.
        self.emit_line("function __moth_map_remove(map, key) {");
        self.with_indent(|emitter| {
            emitter.emit_line("if (!__moth_map_is_valid(map)) {");
            emitter.with_indent(|em| {
                em.emit_line(&format!("return {invalid_map};"));
            });
            emitter.emit_line("}");
            emitter.emit_line("if (!map.map.has(key)) {");
            emitter.with_indent(|em| {
                em.emit_line(&format!("return {key_not_found};"));
            });
            emitter.emit_line("}");
            emitter.emit_line("const removed = map.map.get(key);");
            emitter.emit_line("map.map.delete(key);");
            emitter.emit_line("return { tag: \"ok\", value: removed };");
        });
        self.emit_line("}");
        self.emit_line("");

        // Infallible mutation: clears every entry without returning an error carrier.
        self.emit_line("function __moth_map_clear(map) {");
        self.with_indent(|emitter| {
            emitter.emit_line("map.map.clear();");
        });
        self.emit_line("}");
        self.emit_line("");

        // Infallible query: returns the entry count.
        self.emit_line("function __moth_map_length(map) {");
        self.with_indent(|emitter| {
            emitter.emit_line(&format!("return {length_value};"));
        });
        self.emit_line("}");
        self.emit_line("");
    }
}
