# moth-mon

`moth-mon` provides a standalone Rust codec for literal-only Moth Object Notation (MON). Consumers supply complete UTF-8 text, raw bytes or owned `Value` trees and an explicit schema. The codec returns owned values or encoded text without file I/O, project discovery, compilation or expression evaluation.

Prepare a `Schema` once and reuse its immutable `PreparedSchema` for decoding and encoding. Preparation validates field names, defaults, numeric destinations and receiver limits. Successful values outlive the input. Failures publish no partial result. `MonError` implements `Display` and `std::error::Error` and retains its structured code, path, original-input byte span and detail without holding the input.

`type` and `ANY` can name schema fields. Both are ordinary, case-sensitive identifiers, with no special decoding rule.

Fixed-width integers (`I8`, `I16`, `I32`, `I64`, `U8`, `U16`, `U32`, `U64`), `F16`, `F32`, `F64` and `Byte` each name one exact scalar identity. `SchemaType::U64` and `Value::U64(u64)` carry the full `u64` payload with whole-number spelling. `SchemaType::Integer` retains arbitrary-precision whole-number text and `SchemaType::Decimal { scale }` retains exact decimal text at a declared scale from 0 through 256. These Rust data families add no Moth source types or arithmetic runtime.

Numeric schemas require no profile selection or source inference. Fixed integer and `Byte` schemas require whole-number spelling and check their exact ranges. Unsigned schemas reject negative spelling, including `-0`. Decimal schemas reject inexact scale fitting rather than rounding. Binary-float literals round directly to the declared precision using nearest, ties-to-even and reject non-finite results, while preserving subnormals and signed zero.

Programmatic values and defaults must match their schema variants without implicit conversion. `Value::I32(1)` cannot satisfy `SchemaType::I64`. The float variants use `f64` carriers, and validation rounds a matching carrier at that variant's precision. The carrier never selects the schema's type. The [MON reference](../../docs/docs/mon/mon-format.mtf) owns the literal-data contract and the [numeric reference](../../docs/docs/numbers/numeric-types.mtf) owns Moth source numeric identities.

The codec depends only on `moth-lexical` within the workspace. Use `moth_mon` for independent Rust applications. Compiler clients may use the deliberate `moth::mon` convenience re-export with the same API and Rust types. Shared name rules reject reserved labels, qualifiers and schema names, including leading-underscore and ASCII-case variants.

Use `SchemaType::Custom` for a named or anonymous receiver. With no variants it accepts record data. Otherwise select a variant, supplying common fields first and then that variant's fields. For example, `event = ::Resized(800)` can supply a required width and inherit a height of 720. Use `name: None` for receivers that allow only contextual constructors. Defaults apply on omission, never over an explicit `none`.

Write maps as `scores = ["Priya" -> 10]` and empty maps as `scores = [->]`.
Record fields still use `=`. An empty sequence is `[]` and empty text is `""`.

**Breaking format change:** Before replacing the reader, decode stored data with
its known schema and the old reader, then re-encode the values with the new
writer. Alternatively, edit only the actual map separators in the stored data,
changing `["Priya" = 10]` to `["Priya" -> 10]` and `[=]` to `[->]`. Leave
quoted text, comments, record fields and application version fields unchanged.
Recheck the migrated data with the new reader. It never retries the old grammar.

The crate-level Rust documentation contains the complete, executable schema and round-trip example. Run it with `cargo test -p moth-mon --doc`.

A text schema uses `SchemaType::String` and `Value::String`. A schema for a
sequence of `Char` values expects separate character literals. The receiver
chooses the format, including for empty values. `encode_document` and
`encode_value` produce compact output.

See the [progress matrix](../../docs/docs/progress/@entry.moth) for the
codec's grammar coverage and Moth integration.
