# Core Bytes

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Four source utilities delivered | None | Wasm needs the shared runtime capabilities used by reachable operations | Reuse the packet fixture when those capabilities are available |

## Role and authority

The [Core bytes reference](../../../docs/packages/core/bytes/bytes.mtf) owns the
four runtime contracts. The [Basic page](../../../docs/packages/core/bytes/bytes-basic.mtf)
defines the packet example used by the integration scenario. The
[source facade](../../../../packages/core/bytes/@package.moth) is a mandatory
shipped Core root and adds no prelude, binding or compiler feature. The
[package gate](./first-party-package-programme.md#mandatory-phase-gate) governs
later work. This serial slice did not resume the programme.

## Implementation rationale

- `read` checks the range before adding the end offset or allocating. A fresh
  result and explicit byte copies leave no access to the input. Commit the
  cursor only after the copy. A mutable `I32` keeps the position explicit
  without a reader object that retains the buffer.
- `append` copies elements through ordinary growable pushes. Use ordinary
  access validation rather than a runtime alias check or an implicit snapshot.
- `align_up` computes only the extra bytes and uses checked addition. `pad_to`
  validates the final length before its first push. Writers use the buffer's
  current length rather than a separately maintained cursor.
- The language owns fixed-width methods and byte order. Keep this package on
  growable buffers, without builtin forwarding, fixed-buffer coercions,
  schemas or retained views.

## Coverage and next work

The [integration cases](../../../../tests/cases/) own the packet, import,
access and target boundaries. The packet checks the written bytes independently
before reading. The [installed-layout tests](../../../../crates/moth-cli/tests/installed_layout.rs)
own relocated package resolution and a missing facade. The first-party
dependency guard remains shared.

HTML-JS is the execution path. Reuse the same inputs for Wasm once cross-module
calls, runtime byte collections, typed failure and fixed-width encoding are
supported. No other helper is scheduled. Reopen extensions only when a real caller shows repeated
work that ordinary Moth and the existing methods do not cover.
