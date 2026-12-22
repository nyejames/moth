# AUD-0107: Syntax Phase 3 diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `feature.syntax_publication_and_operands`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `8815322b8fdbfc23a041a71d86ad37540854440a` plus the Phase 3 candidate on `feature/wiring-official-handoff`. See [evidence and checks](../../evidence/syntax-phase-3-publication-and-operands.md).

## What was inspected

Structured aggregate read/write conflicts, failure propagation and reached versus dormant target refusal.

## Authorities read

Diagnostics checklist, source/diagnostic layout, construction, access, failure recovery and target validation authorities.

## Existing findings and active plans checked

Syntax Phases 0–3, relevant prior audit coverage, open findings and bug reports. Phase 4 and the post-cutover frontend work remain separate.

## Findings

### AUD-0107-F01: show the live writer's acquisition

- State: `closed`
- A staged read still rejects at its authored access, but the shared/mutable conflict omitted the known writer's acquisition. The existing conflicting-access label now receives the writer's source span. The copy witness requires `MOTH-BORROW-0003` at `11:22` and a secondary label on line 10, both profiles. A direct last-use witness changes from accepted to `11:24` with a `10:5` label; reading after last use still builds. The headline uses the available root name; no synthetic name or new field-display path is introduced.

## Checked and clean

The reverse overlap remains `MOTH-BORROW-0007` at `11:40`; readonly child, guard, failure, const and reached/dormant target diagnoses retain distinct producers.

## Limitations

Only the named fixture, owner and handoff paths were reviewed. No full integration, platform, syntax-cutover or merge-readiness claim.
