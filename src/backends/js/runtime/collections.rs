//! Collection helpers for the JS runtime.
//!
//! WHAT: runtime contracts for ordered collections, including fixed-capacity collections.
//! WHY: operations with recoverable `Error!` paths return structured carriers, while operations
//! without that source-visible path stay plain JS helpers so the backend surface matches the
//! language semantics.
//!
//! Collection representations:
//! - Growable collections are plain JS arrays.
//! - Growable character collections use primitive JS strings.
//! - Fixed collections are branded `{ __moth_kind, items, fixedCapacity }` wrappers created by
//!   `__moth_fixed_collection`.
//!
//! Semantic policy:
//! - `get`, `set`, and `remove` return `{ tag: "ok", value: ... }` or `{ tag: "err", value: ... }`.
//! - Growable `push` has no recoverable source-visible `Error!` path and mutates the array
//!   directly with no result carrier; allocation exhaustion may still trap or abort.
//! - Fixed `push` has a recoverable source-visible `Error!` path at capacity and returns
//!   `{ tag: "ok", value: null }` on success.
//! - `length` has no recoverable source-visible `Error!` path and returns logical item count.
//! - `get`, `set`, and `remove` validate receivers with
//!   `BuiltinErrorCode::CollectionExpectedOrderedCollection`; fixed `push` rejects growable
//!   arrays with the same error through a strict branded-wrapper check.
//! - Invalid index or out-of-bounds (get, set, remove) → `BuiltinErrorCode::CollectionIndexOutOfBounds`.
//!   This includes non-integer indices, negative indices, and `index >= length`.
//! - Fixed-capacity push when full → `BuiltinErrorCode::CollectionFixedCapacityExceeded`.
//!
//! These helpers are the compiler-owned JavaScript implementation of `@core/collections`.
//! Emission and first-party dependency validation consume the same source from
//! [`collection_javascript_helpers`].

use crate::backends::js::JsEmitter;
use crate::backends::js::runtime::error_result_source;
use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;

/// One emitted JavaScript helper implementing the compiler-owned `@core/collections` package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CollectionJsHelper {
    pub(crate) name: &'static str,
    pub(crate) source: String,
}

/// Returns the complete `@core/collections` JavaScript source.
///
/// WHY: collection lengths, capacities and positional indices are exactly I32, whose JS carrier is
///      the exact Number carrier, so every helper validates and reads Number indices directly.
pub(crate) fn collection_javascript_helpers() -> Vec<CollectionJsHelper> {
    let invalid_collection_error =
        error_result_source(BuiltinErrorCode::CollectionExpectedOrderedCollection);
    let out_of_bounds_error = error_result_source(BuiltinErrorCode::CollectionIndexOutOfBounds);
    let capacity_exceeded_error =
        error_result_source(BuiltinErrorCode::CollectionFixedCapacityExceeded);

    vec![
        CollectionJsHelper {
            name: "__moth_fixed_collection",
            source: r#"function __moth_fixed_collection(items, fixedCapacity) {
    return {
        __moth_kind: "fixed_collection",
        items: items,
        fixedCapacity: fixedCapacity,
    };
}"#
            .to_owned(),
        },
        CollectionJsHelper {
            name: "__moth_collection_items",
            source: r#"function __moth_collection_items(collection) {
    if (Array.isArray(collection)) {
        return collection;
    }
    return collection.items;
}"#
            .to_owned(),
        },
        CollectionJsHelper {
            name: "__moth_collection_is_valid",
            source: r#"function __moth_collection_is_valid(collection) {
    if (Array.isArray(collection)) {
        return true;
    }
    if (collection === null || typeof collection !== "object") {
        return false;
    }
    if (collection.__moth_kind !== "fixed_collection") {
        return false;
    }
    if (!Array.isArray(collection.items)) {
        return false;
    }
    return (
        Number.isInteger(collection.fixedCapacity)
        && collection.fixedCapacity > 0
        && collection.items.length <= collection.fixedCapacity
    );
}"#
            .to_owned(),
        },
        CollectionJsHelper {
            name: "__moth_collection_index_is_valid",
            source: r#"function __moth_collection_index_is_valid(collection, index) {
    const items = __moth_collection_items(collection);
    return Number.isInteger(index) && index >= 0 && index < items.length;
}"#
            .to_owned(),
        },
        CollectionJsHelper {
            name: "__moth_char_collection_offset",
            source: r#"function __moth_char_collection_offset(text, index) {
    if (index < 0 || !Number.isInteger(index)) return -1;
    for (let offset = 0; offset < text.length;) {
        if (index === 0) return offset;
        offset += text.codePointAt(offset) > 0xffff ? 2 : 1;
        index -= 1;
    }
    return -1;
}"#.to_owned(),
        },
        CollectionJsHelper {
            name: "__moth_char_collection_push",
            source: r#"function __moth_char_collection_push(place, value) {
    __moth_rewrite_text(place, __moth_read(place) + value);
}"#.to_owned(),
        },
        CollectionJsHelper {
            name: "__moth_char_collection_set",
            source: format!(r#"function __moth_char_collection_set(place, index, value) {{
    const text = __moth_read(place);
    const start = __moth_char_collection_offset(text, index);
    if (start < 0) return {out_of_bounds_error};
    const previous = text.codePointAt(start);
    const end = start + (previous > 0xffff ? 2 : 1);
    const replacement = previous === value.codePointAt(0) ? text : text.slice(0, start) + value + text.slice(end);
    __moth_rewrite_text(place, replacement);
    return {{ tag: "ok", value: null }};
}}"#),
        },
        CollectionJsHelper {
            name: "__moth_char_collection_remove",
            source: format!(r#"function __moth_char_collection_remove(place, index) {{
    const text = __moth_read(place);
    const start = __moth_char_collection_offset(text, index);
    if (start < 0) return {out_of_bounds_error};
    const end = start + (text.codePointAt(start) > 0xffff ? 2 : 1);
    __moth_rewrite_text(place, text.slice(0, start) + text.slice(end));
    return {{ tag: "ok", value: text.slice(start, end) }};
}}"#),
        },
        CollectionJsHelper {
            name: "__moth_char_collection_get",
            source: format!(r#"function __moth_char_collection_get(text, index) {{
    const offset = __moth_char_collection_offset(text, index);
    if (offset < 0) return {out_of_bounds_error};
    return {{ tag: "ok", value: String.fromCodePoint(text.codePointAt(offset)) }};
}}"#),
        },
        CollectionJsHelper {
            name: "__moth_collection_get",
            source: format!(
                r#"function __moth_collection_get(collection, index) {{
    if (!__moth_collection_is_valid(collection)) {{
        return {invalid_collection_error};
    }}
    if (!__moth_collection_index_is_valid(collection, index)) {{
        return {out_of_bounds_error};
    }}
    const items = __moth_collection_items(collection);
    return {{ tag: "ok", value: items[index] }};
}}"#,
            ),
        },
        CollectionJsHelper {
            name: "__moth_collection_set",
            source: format!(
                r#"function __moth_collection_set(collection, index, value) {{
    if (!__moth_collection_is_valid(collection)) {{
        return {invalid_collection_error};
    }}
    if (!__moth_collection_index_is_valid(collection, index)) {{
        return {out_of_bounds_error};
    }}
    const items = __moth_collection_items(collection);
    items[index] = value;
    return {{ tag: "ok", value: null }};
}}"#,
            ),
        },
        CollectionJsHelper {
            name: "__moth_collection_push_growable",
            source: r#"function __moth_collection_push_growable(collection, value) {
    if (collection.length >= 2147483647) throw new RangeError("Collection length exceeds the I32 length carrier");
    collection.push(value);
}"#
            .to_owned(),
        },
        CollectionJsHelper {
            name: "__moth_collection_append_proven",
            source: r#"function __moth_collection_append_proven(collection, value) {
    collection.items.push(value);
}"#
            .to_owned(),
        },
        CollectionJsHelper {
            name: "__moth_collection_push_fixed",
            source: format!(
                r#"function __moth_collection_push_fixed(collection, value) {{
    if (Array.isArray(collection) || !__moth_collection_is_valid(collection)) {{
        return {invalid_collection_error};
    }}
    const items = __moth_collection_items(collection);
    if (items.length >= collection.fixedCapacity) {{
        return {capacity_exceeded_error};
    }}
    items.push(value);
    return {{ tag: "ok", value: null }};
}}"#,
            ),
        },
        CollectionJsHelper {
            name: "__moth_collection_remove",
            source: format!(
                r#"function __moth_collection_remove(collection, index) {{
    if (!__moth_collection_is_valid(collection)) {{
        return {invalid_collection_error};
    }}
    if (!__moth_collection_index_is_valid(collection, index)) {{
        return {out_of_bounds_error};
    }}
    const items = __moth_collection_items(collection);
    const removed = items.splice(index, 1)[0];
    return {{ tag: "ok", value: removed }};
}}"#,
            ),
        },
        CollectionJsHelper {
            name: "__moth_collection_length",
            source: r#"function __moth_collection_length(collection) {
    const items = __moth_collection_items(collection);
    return items.length;
}"#
            .to_owned(),
        },
    ]
}

impl<'hir> JsEmitter<'hir> {
    pub(crate) fn emit_runtime_collection_helpers(&mut self) {
        for helper in collection_javascript_helpers() {
            self.emit_javascript_source(&helper.source);
            self.emit_line("");
        }
    }
}
