# AUD-0163: Template receiver and replay redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.ast.template_receiver_replay` - Phase 6 changes from bracket and decorator intake through pending and applied receivers, immediate insert routing, slot layout and projection, formatting, TIR preparation, overlay normalisation and owned runtime handoff. Includes changed scheduling, capacity, diagnostics, tests and immediate HIR consumers. Excludes portable publication, folded maps, borrow convergence and independent splice aliasing.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `e58c867264..267827cb9a`. `just validate` passed (9,052 Moth library tests and 4,351 project outcomes), as did 931 focused tests with `benchmark_counters`, 553 template outcomes and `just test-honesty-audit`. Serial debug checks, not release qualification.

## What was inspected

Reviewed changed production in `src/compiler_frontend/ast` (expressions, cursor, field access, scopes, numeric shapes and statements, binding, templates and TIR), `compiler_messages`, `type_coercion/parse_context.rs`, `folded_value.rs`, `utilities/token_scan.rs`, `src/build_system/resource_unions.rs` and the relocated ordered test helper boundaries. Traced head receiver application, pending queues, control roots, wrapper sets, schemas, plan sources, formatter inputs and normalisation into their callers.

## Authorities read

Style guide, cheatsheet, compiler architecture and unified brackets B19–26.

## Existing findings and active plans checked

The Phase 6 plan, audit guide and kind checklist apply. The coverage log marks the adjacent Phase 4 and 5 scopes stale. The open findings, completed reports and bug queue were checked against this boundary. Earlier receiver reviews and the queue concern broader operand drafting and publication, not obsolete paths here.

## Findings

None.

## Checked and clean

One retained operand now serves declarations and delayed positions. A reserved node is filled once, not parsed twice. `control_roots` replaces independent control walks. The three wrapper walks differ at intake, iteration and aggregate application. Provisional schema versus completed projection and per-application layout differ in timing and path guarantees. Suspended source scopes keep the numeric domain, directive scopes must adopt it later. No duplicate old handoff probes or empty-child adapters remain. The ordered tests share schedule and overflow assertions without losing local controls.

## Limitations

Checked ownership across the delta, not identical-looking expressions across the whole compiler. Separate conditional-set lifetime finding in AUD-0162 does not imply sharing all wrapper markers.
