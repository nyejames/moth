# AUD-0104: Syntax Phase 2 style

- State: `complete`
- Kind: `Style`
- Area: `frontend.ast.literal-template-construction`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `4d95c9090c58dfbda1654fc7d0ae3064ff3417b6` plus the Phase 2 candidate on `feature/wiring-official-handoff`. [Phase 2 evidence](../../evidence/syntax-phase-2-construction.md) records scoped validation and limitations.

## What was inspected

Curly assembler arguments and result types across explicit, inferred and shorthand parser exits; remaining entry/type/data owners and the borrowed positional iterator.

## Authorities read

Style checklist, style guide, Stage 4 boundary and collection/slot language contracts.

## Existing findings and active plans checked

Syntax Phase 2 and its Phase 0 owner traces, relevant audit-log coverage, open findings and bug reports. No existing formal finding covers this candidate boundary; Phase 3/4 work remains separately ordered.

## Findings

### AUD-0104-F01: Require an opening span at curly literal completion

- State: `closed`
- Completion is parser-only and every caller owns the opening token. Optional locations are still correct for the downstream builder and diagnostic APIs, not here. A private `LiteralSite` carries the required opener, enclosing mismatch context and value mode to both finishers; no public API changes. Independent verification checked every caller and replayed the two capacity failures at `2:17` and `2:21`, as well as ready/retained construction.

## Checked and clean

Separate scope, type and expression owners remain visible. Receiver contexts do not need another wrapper, and neither finisher clones the entries. Both next-position routing and ordered-key enumeration borrow the existing set directly.

## Limitations

Changed production boundary and immediate consumers, not general collection/template code style.
