# Fixed-width byte encoding

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Queued | None | None for the frontend and HTML-JS | Trace an ordinary collection call and establish the first byte fixtures |

Give a program control over the bytes it writes without fixing the memory
layout of its values. Deliver the language operations, required const
execution and HTML-JS. Keep reachable unsupported Wasm operations gated
until collection and error lowering can execute them. The next Core slice
uses the resulting language contract.

Start from the delivered [collection rules](../../docs/collections/collection-operations.mtf),
[numeric identities](../../docs/numbers/numeric-types.mtf),
[generic inference](../../docs/generics/generic-inference.mtf) and
[access rules](../../developer-docs/memory-management/access-and-aliasing/access-and-aliasing.mtf).
Keep the ordinary `Byte` and `U8` casts. This work adds no storage type,
bitwise operators, record derivation, layout directive or host ABI.

## Source contract

A header can put a two-byte count immediately after a one-byte kind.
Callers choose byte order at each operation. No padding is implicit.

```moth
Header = (kind U8, count U16)

append_header {
    data ~[Byte], header Header
:
    ~data.push(cast header.kind)
    ~data.push_le(header.count)
}

read_header {
    data [Byte] -> Header, Error!
:
    kind U8 = cast data.get(0)!
    count U16 = data.get_le(1)!
    return Header(kind, count)
}

replace_count {
    data ~[Byte], count U16 -> Error!
:
    ~data.set_le(1, count)!
}
```

`Header(7, 513)` produces `[7, 1, 2]`. Replacing its count with 1024
gives `[7, 0, 4]`. Using big-endian throughout gives `[7, 2, 1]` then
`[7, 4, 0]`. The original header and previously decoded values stay intact.

### Methods

Only `[Byte]` and `[N Byte]` supply these builtin methods. Keep existing
collection operations unchanged. Members take positional arguments.
Each suffix fixes the order, little-endian for `_le` and big-endian for
`_be`. Offsets are zero-based `I32` byte counts. Here `T` denotes one
eligible scalar at the call, with no new source-level limit.

| Methods | Receiver | Arguments | Success | Failure |
|---|---|---|---|---|
| `get_le`, `get_be` | Shared | `offset I32` | Independent `T` | `Error!` for range or non-finite data |
| `set_le`, `set_be` | Exclusive | `offset I32, value T` | Replace existing bytes | `Error!` for range |
| `push_le`, `push_be` | Exclusive, growable | `value T` | Append | No error slot |
| `push_le`, `push_be` | Exclusive, fixed | `value T` | Append | `Error!` for capacity |

Use `~` on writes. Require ordinary `!` or `catch` on fallible calls.
No setter or append returns a success value. Read results are values,
never writable places. A fixed capacity limits membership and supplies
no readable bytes beyond the current length.

### Width and inference

- Accept the eight fixed integer types and `F16`, `F32`, `F64`. Preserve
  transparent aliases. One-byte integer methods are valid in either
  order so an integer generic works at every width. Use ordinary `get`,
  `set` and `push` for raw `Byte`. Reject `Dec`, `Bool`, `Char`, records,
  options and other ineligible types. A `[U8]` receiver has no such member.
- Read from an immediate expected success type, including a return,
  typed binding, concrete parameter or field through propagation or
  recovery. Reject `x = data.get_le(0)!` without independent evidence.
  Suggest `x U16 = data.get_le(0)!` as an example. Never use the available
  bytes, offset, value range or a later use of an untyped read to guess.
- A write uses its argument's exact type, without numeric coercion.
  Require independent width evidence before ordinary fallback defaulting
  of an unresolved numeric origin used for encoding. Reject
  `~data.push_le(42)` and a named origin with only that use. Suggest
  `n U16 = 42` followed by `~data.push_le(n)`. Honour eligible constraints
  elsewhere in the body, including later exact uses. Keep already typed
  arithmetic results and ordinary defaults outside this boundary unchanged.
  Record this narrow rule in the numeric literal authority.
- A symbolic parameter qualifies if every member of its existing limit
  qualifies. Accept `INTEGER`, `FLOAT` and their eligible subsets. Reject
  `NUMERIC` because it includes decimals. Check the generic body before
  specialisation, even when unused. Apply ordinary structural member
  matching to concrete required signatures using the same method rules.
  Keep user methods of the same name independent.

### Bytes and failures

Use unsigned binary, two's complement and IEEE-754 binary16, binary32
or binary64 at the selected width. Preserve signed zero and subnormals.
No alignment restriction, native byte order or intermediate numeric
conversion applies. `$fast_math` changes none of these checks.

1. Evaluate receiver and arguments once in source order under normal
   reservation rules. Use the selected scalar's width in bytes.
2. For a read or replacement reject a negative offset or
   `offset > length - width` with `CollectionIndexOutOfBounds` (101).
   Check before adding. For fixed append reject insufficient remaining
   capacity with `CollectionFixedCapacityExceeded` (102). Growable append
   checks the entire increase against the length limit before writing.
   Length exhaustion and allocation failure follow growable push traps.
3. After range validation reject encoded NaN and either infinity through
   a new `BuiltinErrorCode::ByteDecodeNonFinite` (103, currently free).
   Keep this an explicit collection failure. The external float boundary
   and implicit arithmetic errors describe different operations.
4. Commit a whole scalar or leave length and contents unchanged on error.
   Earlier calls and argument effects stand. A sequence of fields has no
   automatic rollback. Check physical addresses independently of `I32`
   source counts. Access never promises a stable address.

## Delivery order

### 1. Resolve and validate one operation

- [ ] Start with a failing unaligned `U16` header case, a short fixed
  append and an untyped read. Inspect `fixed_width_aggregate_byte_runtime`,
  `collection_get_out_of_bounds` and fixed collection cases for reuse.
  Update the canonical collection, literal, generic and error references
  with the source contract. Keep implementation status in the matrix.
- [ ] In `src/compiler_frontend/builtins/`, extend the collection owner
  and `member_rules.rs`. Ordinary rules currently take only element and
  index types. Represent operation, order and selected scalar once.
  Derive width from `FixedScalar::bit_width()` after eligibility checks.
  Avoid an operation per width and a parallel signature registry.
- [ ] Route through `ast/field_access/collection_builtin.rs`, shared call
  arguments and retained postfix completion. Preserve the expected success
  type across `!` and `catch`. Resolve pending write origins before fallback
  using the body numeric owner. Report typed diagnostics on the offending
  receiver, call or argument. Test missing `~`, arity, wrong element,
  default-only width, conflicting uses and unsupported generic limits.

### 2. Carry effects through HIR and target validation

- [ ] Follow existing collection identities through external IDs, implicit
  collection registration and call lowering. Keep resolved scalar facts
  on the semantic call or its typed operands and result. Check
  `hir/validation/{call_operands,channels}.rs` against the shared rules.
  Use the regular fallible call path. Cover malformed HIR, fixed/growable
  disagreement, constraints, imported generic bodies and reuse when only
  order or scalar identity changes. Do not put a target choice in HIR.
- [ ] In `analysis/borrow_checker/transfer/access/collection.rs` and public
  summaries, distinguish a fresh decoded result from ordinary aliasing
  `get`, and a byte write from retaining its input. Preserve unrelated
  stored references and live overlap checks. Exercise a read kept across
  mutation, an ordinary live element borrow, writes through projections
  and argument evaluation that fails before dispatch.
- [ ] Gate unsupported reachable operations through compiler target
  validation before lowering. Exercise reachable, unreachable and
  statically removed calls. Preserve checked byte ranges, exclusive
  access and failure edges for later memory planning and Wasm lowering.
  No backend may choose a new type or silently substitute JavaScript.

### 3. Execute and qualify

- [ ] Extend `ast/const_values/const_execution/places.rs` for operations
  within eligible const functions. Use existing scalar bit conversions,
  work and allocation budgets, catch handling and dynamic access checks.
  Validate before changing storage. Invalidate affected witnesses only
  on a committed write. Keep const signature and recovery restrictions.
  Do not add an ordinary-function evaluator.
- [ ] In `src/backends/js/`, trace `js_calls.rs`, `value_use.rs` and
  `runtime/collections.rs`. Support both existing collection shapes.
  Use exact 64-bit integer carriers, finite checks and exact half bits.
  Bound scratch space to one scalar. Avoid copying a collection or
  allocating a buffer per access. Emit helpers only where used.
- [ ] Use independent expected bytes and separately supplied decode inputs
  in `tests/cases/`. Cover all widths and orders, including `I16` -2 as
  `[254, 255]` little-endian, `U64` 9007199254740993 as
  `[0, 32, 0, 0, 0, 0, 0, 1]` big-endian and `F16` negative zero as
  `[0, 128]` little-endian. Check signed extrema, maximum unsigned,
  subnormals, finite limits, NaN and infinities at each float width.
  Compare folded and executed values. Verify zero signs by re-encoding.
- [ ] Assert exact failures and untouched sentinel bytes at negative,
  last valid, truncated and maximum offsets. Exercise spare fixed capacity,
  one byte short, growth, mixed orders and replacement without resizing.
  Use focused helper tests for limits that would require huge buffers.

### 4. Close the language slice

- [ ] Check the header in debug and release HTML-JS and the structured
  HTML-Wasm rejection with the shared fixture. Check unsupported calls in
  folded-away branches still receive frontend validation. Update the
  cheatsheet, teaching pages, exact references and compiler progress.
  Record the pending Wasm cases alongside the target gate.
- [ ] Review the diff against the stage owners, remove duplication, update
  `index.md` and audit freshness where required. Follow the repository
  validation authority for focused checks, `just validate` at integration
  and `just validate-full` for merge readiness. Rebuild generated docs.
  Retire this plan and its roadmap entry together. Core utilities have
  their own acceptance criteria and can proceed without Wasm parity.
