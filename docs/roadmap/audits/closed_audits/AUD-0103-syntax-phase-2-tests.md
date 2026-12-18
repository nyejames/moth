# AUD-0103: Syntax Phase 2 tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.literal-template-construction`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `4d95c9090c58dfbda1654fc7d0ae3064ff3417b6` plus the Phase 2 candidate on `feature/wiring-official-handoff`. [Phase 2 evidence](../../evidence/syntax-phase-2-construction.md) records scoped validation and limitations.

## What was inspected

`collections_tests`, `slot_composition_tests` and `slot_layout_tests`; the mandated late-U64, nested receiver, repeated/default and guard-only fixtures, plus capacity, Float16, optional, explicit whitespace and inactive const cases. Traced their assertions against numerical completion, ordered HIR lowering and per-occurrence runtime slot planning.

## Authorities read

Tests checklist, testing and validation guides, collection/map/option and template-slot references, Alpha progress.

## Existing findings and active plans checked

Syntax Phase 2 and its Phase 0 owner traces, relevant audit-log coverage, open findings and bug reports. No existing formal finding covers this candidate boundary; Phase 3/4 work remains separately ordered.

## Findings

### AUD-0103-F01: Assert sparse positional routing

- State: `closed`
- Schema enumeration with reversed sparse keys was not testing the independently exercised routing loop; contiguous IDs would pass with a dense index. Strengthened the existing routing test to declare positions `3, 1` and assert first-to-`1` then second-to-`3`. Existing tests still own default fallback and overflow diagnostics. Independent verification found both children reach the intended keys and checked the passing filtered owner receipt.

### AUD-0103-F02: Observe retained map operand order

- State: `closed`
- Lookups cannot detect a reversed aggregate; ready duplicate-key replacement and prebuilt HIR order cover different paths. Strengthened the existing fixture without replacing the late exact receiver: a second map starts with a pending raw entry and then observes ready key/value effects `1234`. Independent verification caught that an inferred trace binding also deferred call arguments; explicitly typing it `~I32` keeps these four operands ready while the map stays retained. Both saved compilers independently passed the final exact output.

## Checked and clean

The exact map output detects loss of key precision or wrong membership; the separate order trace detects key/value or entry reversal. Dual HTML/Wasm cases pin nested receiver ownership and presence-only laziness. Empty and bare inserts suppress fallback while omissions preserve it. Existing cases still pin positional children/default order, owned separator whitespace and inactive const validation. No case or target block was removed.

## Limitations

Focused registered cases, not the whole execution inventory. Benchmarks supply cost/output comparisons, not correctness coverage.
