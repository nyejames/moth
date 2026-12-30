# Core Bytes

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Queued for the serial byte work | None | Fixed-width byte methods for the complete packet scenario | Publish and exercise the four source functions |

## Role and authority

`@core/bytes` provides sequential reads of byte ranges, appending and
explicit padding. The language owns endian methods on byte collections.
The package uses [ordinary Moth source](../../../docs/packages/package-origins-and-backing.mtf).
The main roadmap sequences this slice separately from the paused package
programme. Follow its [package gate](./first-party-package-programme.md#mandatory-phase-gate)
and the current repository validation authority.

## Current surface

No package ships yet. Publish these four runtime functions through
`packages/core/bytes/@package.moth`. In the table, arguments appear in
declaration order. The function names and parameter names are public.

| Function | Parameters | Results | Behaviour |
|---|---|---|---|
| `read` | `data [Byte], offset ~I32, count I32` | `[Byte], Error!` | Copy exactly `count` bytes starting at `offset`, then advance it by `count` |
| `append` | `destination ~[Byte], source [Byte]` | None | Append independent bytes in source order |
| `align_up` | `offset I32, alignment I32` | `I32, Error!` | Return the least multiple of `alignment` at or above `offset` |
| `pad_to` | `data ~[Byte], alignment I32` | `Error!` | Append zeroes until the length reaches the aligned offset |

### Example

This packet uses a little-endian two-byte length followed by its payload.
Padding belongs to the packet, outside the length. The caller handles
conversion failure before changing the destination.

```moth
@core/bytes as bytes

write_packet {
    data ~[Byte], payload [Byte] -> Error!
:
    size U16 = cast payload.length()
    ~data.push_le(size)
    bytes.append(~data, payload)
    bytes.pad_to(~data, 4)!
}

read_payload {
    data [Byte] -> [Byte], Error!
:
    size U16 = data.get_le(0)!
    count I32 = cast size
    offset ~= 2
    return bytes.read(data, ~offset, count)!
}
```

Starting empty with payload `[7, 8, 9]` gives `[3, 0, 7, 8, 9, 0, 0, 0]`.
Reading returns three bytes. A packet writer appending to an existing
stream aligns the total length. This reader starts at byte zero. It
neither consumes nor validates trailing padding.

## Implementation notes

- `read` rejects negative offsets or counts before testing
  `offset > data.length() - count`. Allow an empty read at the end.
  Check before allocating or adding. Use a fresh result and copy each
  byte from a named binding. Commit the cursor after the whole read
  succeeds, using `~offset = copy end` for an immutable local end position.
  Report `Error("Invalid byte range")` with the ordinary default code.
- `append` loops over the source and pushes `copy item`. Normal borrow
  rules reject overlapping source and destination. Callers can request
  a snapshot with `copy`. Keep growable push exhaustion behaviour.
- `align_up` rejects a negative offset or non-positive alignment with
  `Error("Invalid alignment")`. Allow every positive alignment, including
  one and non-powers of two. Compute the extra length as
  `(alignment - offset % alignment) % alignment`. Use checked addition
  for the result and propagate overflow through `Error!`.
- `pad_to` calls `align_up` before the first push. An invalid alignment
  or overflow leaves the input unchanged. Already aligned lengths add
  nothing, including zero length. Separate calls never roll each other back.

## Design rationale

An ordinary mutable `I32` keeps the cursor visible and commits only
on success. Writers use the destination's length. These choices avoid
retaining a mutable collection in another object. Keep byte order on
each scalar call. Do not add forwarding functions for builtin methods.
Growable and fixed collections have distinct types. Keep the utilities
on growable buffers and use the language methods directly on fixed ones.

## Current work

1. [ ] Implement the source facade. Use `$export` on each function and
   ordinary calls within the package. No host binding, prelude injection,
   compiler special case or added external collection ABI.
2. [ ] Register `core/bytes` alongside the Core source roots in
   `src/builder_surface/definition.rs`. Trace source package discovery,
   reserved-path collisions, package inventories and installed distribution
   checks. Include the facade beside the executable. Verify resolution
   from an extracted installation outside the checkout and a useful
   missing-file failure. Keep production and development roots coherent.
3. [ ] Publish the paired Core Bytes pages under `docs/docs/packages/core/`,
   route both levels and update the language index, package backing table,
   build authority's shipped roots and packages progress matrix. Use the
   same public packet example in documentation and executable coverage.
4. [ ] Run the package gate. Update the programme tracker, remove the
   serial roadmap entry and compress completed work here. Retain this
   living package companion. Keep other paused work paused.

## Known gaps and next extensions

HTML-JS is the first execution target. Check reachable Wasm use against
the actual collection and failure capabilities. Keep the shared inputs
for eventual execution. No Wasm, host upload or zero-copy prerequisite.

## Longer-term candidates

None scheduled. Reopen a helper only when a repeated caller needs it.
Packed views remain in deferred roadmap design.

## Previous blockers and rejected approaches

An ordinary source package cannot attach methods to builtin collections.
Avoid a second family of width-specific functions, an encoded record
schema and separate reader or writer types in v1.

## Validation and integration coverage

- [ ] Use `tests/cases/` for namespace and direct imports, including a
  consumer in another module. Check an unknown export and a conflicting
  source package path. Exercise the installed package through the release
  smoke test and retain the first-party dependency guard.
- [ ] Execute the packet in debug and release. Check bytes independently
  before reading. Cover empty and oversized payloads, a truncated payload,
  repeated reads, exact end, negative arguments, maximum `I32` and a
  failed read followed by a valid retry at the original offset.
- [ ] Prove independence by mutating the source after reading or appending
  and checking the result. Exercise empty and repeated appends, alias
  rejection and an explicit independent copy. Verify alignment 1, 3 and 4,
  an already aligned length, invalid alignment and near-limit arithmetic
  without a huge allocation. Assert unchanged bytes on recoverable failure.

## History

No released version.
