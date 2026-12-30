//! Collection helpers for the JS runtime.
//!
//! WHAT: runtime contracts for ordered collections, including fixed-capacity collections and
//!       fixed-width byte encoding.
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
//! Fixed-width byte encoding:
//! - `get_le`/`get_be` return an independent scalar value; `set_le`/`set_be` replace existing
//!   bytes without resizing; `push_le`/`push_be` append one scalar's bytes.
//! - The byte order comes from the resolved helper name, while the exact fixed scalar and its
//!   width come from typed HIR as helper arguments; the helper never guesses width from values.
//! - One shared eight-byte scratch area holds a single scalar during encoding or decoding. No
//!   collection is copied and no buffer is allocated per access; ordinary result/error carriers
//!   remain the only per-call allocations.
//! - Range checks reject a negative offset or `offset > length - width` before writing.
//!   Fixed append checks the whole scalar against remaining fixed capacity; growable append
//!   checks the whole increase against the I32 length limit before writing.
//! - Float reads reject encoded NaN and either infinity after range validation with
//!   `BuiltinErrorCode::ByteDecodeNonFinite`. Writes encode two's-complement integers and
//!   IEEE-754 binary16/binary32/binary64 bits exactly, preserving signed zero and subnormals.
//! - Failed writes leave length and contents unchanged, and every byte write commits a whole
//!   scalar.
//!
//! These helpers are the compiler-owned JavaScript implementation of `@core/collections`.
//! Emission and first-party dependency validation consume the same source from
//! [`collection_javascript_helpers`]. Base helpers are emitted in the runtime prelude; byte
//! helpers are emitted after function lowering only when reachable code references them.

use crate::backends::js::JsEmitter;
use crate::backends::js::runtime::error_result_source;
use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;
use crate::compiler_frontend::builtins::{ByteOrder, CollectionBuiltinOp};

/// One emitted JavaScript helper implementing the compiler-owned `@core/collections` package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CollectionJsHelper {
    pub(crate) name: &'static str,
    pub(crate) source: String,
}

/// Returns every `@core/collections` JavaScript helper body for first-party inventory.
pub(crate) fn collection_javascript_helpers() -> Vec<CollectionJsHelper> {
    let mut helpers = base_collection_javascript_helpers();
    helpers.extend(byte_collection_javascript_helpers(|_| true));
    helpers
}

/// Base ordered-collection helpers always emitted with the runtime prelude.
fn base_collection_javascript_helpers() -> Vec<CollectionJsHelper> {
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

/// Fixed-width byte collection helpers, shared codec first, operation helpers after it.
///
/// WHAT: one shared eight-byte scratch buffer plus bounds and scalar codec helpers, then the
///       eight order-specific collection operations.
/// WHY: every helper must share one codec and one scratch area so emission and first-party
///      inventory read the same bodies, while references decide which operation helpers appear.
fn byte_collection_javascript_helpers(
    needs: impl Fn(CollectionBuiltinOp) -> bool,
) -> Vec<CollectionJsHelper> {
    use CollectionBuiltinOp::{ByteGet, BytePushFixed, BytePushGrowable, ByteSet};

    let operations = [ByteOrder::Little, ByteOrder::Big].map(|order| {
        [
            (ByteGet(order), order, BYTE_GET_TEMPLATE),
            (ByteSet(order), order, BYTE_SET_TEMPLATE),
            (BytePushGrowable(order), order, BYTE_PUSH_GROWABLE_TEMPLATE),
            (BytePushFixed(order), order, BYTE_PUSH_FIXED_TEMPLATE),
        ]
    });
    let selected = operations.iter().flatten().filter(|(op, ..)| needs(*op));
    let mut reads = false;
    let mut sets = false;
    let mut appends = false;
    for (op, ..) in selected.clone() {
        match op {
            ByteGet(_) => reads = true,
            ByteSet(_) => sets = true,
            _ => appends = true,
        }
    }
    if !reads && !sets && !appends {
        return Vec::new();
    }

    let mut helpers = vec![CollectionJsHelper {
        name: "__moth_byte_scratch",
        source: r#"const __moth_byte_scratch = new ArrayBuffer(8);
const __moth_byte_view = new DataView(__moth_byte_scratch);
const __moth_byte_bytes = new Uint8Array(__moth_byte_scratch);"#
            .to_owned(),
    }];
    if reads || sets {
        helpers.push(CollectionJsHelper {
            name: "__moth_byte_offset_in_range",
            source: r#"function __moth_byte_offset_in_range(offset, length, width) {
    return Number.isInteger(offset) && offset >= 0 && offset <= length - width;
}"#
            .to_owned(),
        });
    }
    if sets || appends {
        helpers.push(CollectionJsHelper {
            name: "__moth_byte_write_bytes",
            source: r#"function __moth_byte_write_bytes(items, offset, value, scalar, width, littleEndian) {
    switch (scalar) {
        case "I8":
        case "U8":
            __moth_byte_view.setUint8(0, value);
            break;
        case "I16":
        case "U16":
            __moth_byte_view.setUint16(0, value, true);
            break;
        case "I32":
        case "U32":
            __moth_byte_view.setUint32(0, value, true);
            break;
        case "I64":
        case "U64":
            __moth_byte_view.setBigUint64(0, value, true);
            break;
        case "F16": {
            __moth_byte_view.setFloat64(0, value, true);
            // The input is already an exact finite binary16 value. Its normal fraction
            // occupies the top 10 bits of the binary64 fraction. Subnormals count 2^-24.
            const highWord = __moth_byte_view.getUint32(4, true);
            const sign = (highWord >>> 16) & 0x8000;
            const exponent = ((highWord >>> 20) & 0x7ff) - 1023;
            const raw = exponent >= -14
                ? sign | ((exponent + 15) << 10) | ((highWord >>> 10) & 0x3ff)
                : sign | (Math.abs(value) * 16777216);
            __moth_byte_view.setUint16(0, raw, true);
            break;
        }
        case "F32":
            __moth_byte_view.setFloat32(0, value, true);
            break;
        case "F64":
            __moth_byte_view.setFloat64(0, value, true);
            break;
        default:
            throw new Error("Unknown byte encoding scalar: " + scalar);
    }
    for (let i = 0; i < width; i++) {
        items[offset + i] = littleEndian
            ? __moth_byte_bytes[i]
            : __moth_byte_bytes[width - 1 - i];
    }
}"#
            .to_owned(),
        });
    }
    if reads {
        let non_finite_error = error_result_source(BuiltinErrorCode::ByteDecodeNonFinite);
        helpers.push(CollectionJsHelper {
            name: "__moth_byte_read_scalar",
            source:
                r#"function __moth_byte_read_scalar(items, offset, scalar, width, littleEndian) {
    for (let i = 0; i < width; i++) {
        __moth_byte_bytes[littleEndian ? i : width - 1 - i] = items[offset + i];
    }
    switch (scalar) {
        case "I8":
            return { tag: "ok", value: __moth_byte_view.getInt8(0) };
        case "U8":
            return { tag: "ok", value: __moth_byte_view.getUint8(0) };
        case "I16":
            return { tag: "ok", value: __moth_byte_view.getInt16(0, true) };
        case "U16":
            return { tag: "ok", value: __moth_byte_view.getUint16(0, true) };
        case "I32":
            return { tag: "ok", value: __moth_byte_view.getInt32(0, true) };
        case "U32":
            return { tag: "ok", value: __moth_byte_view.getUint32(0, true) };
        case "I64":
            return { tag: "ok", value: __moth_byte_view.getBigInt64(0, true) };
        case "U64":
            return { tag: "ok", value: __moth_byte_view.getBigUint64(0, true) };
        case "F16": {
            const raw = __moth_byte_view.getUint16(0, true);
            const exponent = (raw >>> 10) & 0x1f;
            if (exponent === 0x1f) return __MOTH_BYTE_NON_FINITE__;
            const sign = (raw & 0x8000) !== 0;
            const fraction = raw & 0x3ff;
            const magnitude = exponent === 0
                ? fraction / 16777216
                : (1024 + fraction) * Math.pow(2, exponent - 25);
            return { tag: "ok", value: sign ? -magnitude : magnitude };
        }
        case "F32": {
            const value = __moth_byte_view.getFloat32(0, true);
            if (!Number.isFinite(value)) return __MOTH_BYTE_NON_FINITE__;
            return { tag: "ok", value: value };
        }
        case "F64": {
            const value = __moth_byte_view.getFloat64(0, true);
            if (!Number.isFinite(value)) return __MOTH_BYTE_NON_FINITE__;
            return { tag: "ok", value: value };
        }
        default:
            throw new Error("Unknown byte encoding scalar: " + scalar);
    }
}"#
                .replace("__MOTH_BYTE_NON_FINITE__", non_finite_error.as_str()),
        });
    }

    for &(op, order, template) in selected {
        let name = op.external_function_id().name();
        let little_endian = if order == ByteOrder::Little {
            "true"
        } else {
            "false"
        };
        let mut source = template
            .replace("__MOTH_NAME__", name)
            .replace("__MOTH_ORDER__", little_endian);
        if !matches!(op, BytePushGrowable(_)) {
            let (placeholder, error) = match op {
                BytePushFixed(_) => (
                    "__MOTH_CAPACITY__",
                    BuiltinErrorCode::CollectionFixedCapacityExceeded,
                ),
                _ => (
                    "__MOTH_OUT_OF_BOUNDS__",
                    BuiltinErrorCode::CollectionIndexOutOfBounds,
                ),
            };
            source = source
                .replace(
                    "__MOTH_INVALID__",
                    &error_result_source(BuiltinErrorCode::CollectionExpectedOrderedCollection),
                )
                .replace(placeholder, &error_result_source(error));
        }
        helpers.push(CollectionJsHelper { name, source });
    }
    helpers
}

const BYTE_GET_TEMPLATE: &str = r#"function __MOTH_NAME__(collection, offset, scalar, width) {
    if (!__moth_collection_is_valid(collection)) {
        return __MOTH_INVALID__;
    }
    const items = __moth_collection_items(collection);
    if (!__moth_byte_offset_in_range(offset, items.length, width)) {
        return __MOTH_OUT_OF_BOUNDS__;
    }
    return __moth_byte_read_scalar(items, offset, scalar, width, __MOTH_ORDER__);
}"#;

const BYTE_SET_TEMPLATE: &str = r#"function __MOTH_NAME__(collection, offset, value, scalar, width) {
    if (!__moth_collection_is_valid(collection)) {
        return __MOTH_INVALID__;
    }
    const items = __moth_collection_items(collection);
    if (!__moth_byte_offset_in_range(offset, items.length, width)) {
        return __MOTH_OUT_OF_BOUNDS__;
    }
    __moth_byte_write_bytes(items, offset, value, scalar, width, __MOTH_ORDER__);
    return { tag: "ok", value: null };
}"#;

const BYTE_PUSH_GROWABLE_TEMPLATE: &str = r#"function __MOTH_NAME__(collection, value, scalar, width) {
    if (collection.length > 2147483647 - width) {
        throw new RangeError("Collection length exceeds the I32 length carrier");
    }
    __moth_byte_write_bytes(collection, collection.length, value, scalar, width, __MOTH_ORDER__);
}"#;

const BYTE_PUSH_FIXED_TEMPLATE: &str = r#"function __MOTH_NAME__(collection, value, scalar, width) {
    if (Array.isArray(collection) || !__moth_collection_is_valid(collection)) {
        return __MOTH_INVALID__;
    }
    const items = __moth_collection_items(collection);
    if (items.length > collection.fixedCapacity - width) {
        return __MOTH_CAPACITY__;
    }
    __moth_byte_write_bytes(items, items.length, value, scalar, width, __MOTH_ORDER__);
    return { tag: "ok", value: null };
}"#;

impl<'hir> JsEmitter<'hir> {
    pub(crate) fn emit_runtime_collection_helpers(&mut self) {
        for helper in base_collection_javascript_helpers() {
            self.emit_javascript_source(&helper.source);
            self.emit_line("");
        }
    }

    /// Emit byte-encoding collection helpers only for referenced operations.
    ///
    /// WHAT: emits the shared scratch and only the codec helpers selected operations call, then
    ///       each operation helper whose registered runtime function was referenced.
    /// WHY: helpers are package-facing JavaScript with one first-party inventory source, but an
    ///      ordinary collection module carries no byte-encoding code.
    pub(crate) fn emit_referenced_collection_byte_helpers(&mut self) {
        let helpers = byte_collection_javascript_helpers(|op| {
            self.referenced_external_functions
                .contains(&op.external_function_id())
        });
        for helper in helpers {
            self.emit_javascript_source(&helper.source);
            self.emit_line("");
        }
    }
}
