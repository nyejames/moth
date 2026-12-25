# AUD-0240: Constrained closures — Diagnostics

- State: `closed`
- Kind: `Diagnostics`
- Area: `contract.constrained_closures` - call-bounded callback parameters and closure literals across parsing, numeric completion, generic and imported calls, traits, HIR formation and contracts, constraint and borrow analysis, public summaries, JavaScript and HTML-Wasm lowering, with their fixtures and references.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `56a493d28` against `6ba6bbbca`. The library tests passed 9,020 outcomes and the project suite 4,640.

## What was inspected

AUD-0240 · Diagnostics · `contract.constrained_closures` · `6ba6bbbca..56a493d28`. Reviewed the closure, callback, constraint and borrow messages, their renderers, reason keys and producers.

## Authorities read

Root rules, audit guide, the Diagnostics checklist, style guide, [closure reference](../../../docs/closures/closures.mtf), compiler design overview and the constrained closures plan.

## Existing findings and active plans checked

Checked the earlier phase reviews on this branch, open findings and the bug queue. Retained callback storage was excluded, because the memory safety foundations own it.

## Findings

### AUD-0240-F01: A guaranteed function is told about `<callback>`

- State: `closed`
- Kind: `Diagnostics`

- **Priority:** P2.
- **Evidence:** `hir/constraint_verification.rs` stored a callback that may fail or use fast arithmetic under the literal name `<callback>`. The message told the author to replace a callable that the program never names, and no text gave the fix.

### AUD-0240-F02: The suspension message cites a constraint nobody wrote

- State: `closed`
- Kind: `Diagnostics`

- **Priority:** P2.
- **Evidence:** every closure owes `NOT_SUSPEND`, so an unregistered JavaScript import in a closure was refused with a message about `must NOT_SUSPEND` and advice about the function.

### AUD-0240-F03: A callback used as a value expects `(`

- State: `closed`
- Kind: `Diagnostics`

- **Priority:** P3.
- **Evidence:** `kept = action` reported a missing `(` at the `=` and not the rule that a callback can only be called or passed on.

### AUD-0240-F04: A forwarded callback does not name the missing guarantee

- State: `closed`
- Kind: `Diagnostics`

- **Priority:** P3.
- **Evidence:** imported parameters carry no source site, so the message named neither the guarantee nor the place to declare it.

### AUD-0240-F05: The input count message has an unexplained highlight

- State: `closed`
- Kind: `Diagnostics`

- **Priority:** P3.
- **Evidence:** the related label for an unnamed input had no text.

### AUD-0240-F06: The escaping result advice leads to a second error

- State: `closed`
- Kind: `Diagnostics`

- **Priority:** P3.
- **Evidence:** the advice could be read as `copy pick(...)`, which copy rules reject.

## Checked and clean

A closure without a callback parameter, trait mismatch order, retained inputs, imported spans, newlines and unclosed closures.

## Limitations

Static inspection. One reviewer covered this kind together with Correctness, so it was a combined review with separate findings.

## Resolution and verification

Corrected at `dec929355`. Callback guarantees name the parameter and the constraint to declare. Suspension messages state the closure rule. A bare callback, a forwarded guarantee and an unnamed input each report their own cause.

Independent reviews checked the corrections at `dec929355`. They found no unresolved item of this kind. The Slice review, the reviews of its fixes and the remaining Correctness coverage led to further corrections at `61fcaa9d3`, `ed490426e`, `bd7877a06` and `9544f297d`. The final tree passed `just validate-full`.
