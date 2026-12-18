# AUD-0105: Syntax Phase 2 comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.ast.literal-template-construction`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `4d95c9090c58dfbda1654fc7d0ae3064ff3417b6` plus the Phase 2 candidate on `feature/wiring-official-handoff`. [Phase 2 evidence](../../evidence/syntax-phase-2-construction.md) records scoped validation and limitations.

## What was inspected

Intent comments near capacity/shorthand validation, ready and retained keys, the positional whitespace rule and exact root/overlay preparation.

## Authorities read

Comments checklist, style guide and Stage 4 contracts.

## Existing findings and active plans checked

Syntax Phase 2 and its Phase 0 owner traces, relevant audit-log coverage, open findings and bug reports. No existing formal finding covers this candidate boundary; Phase 3/4 work remains separately ordered.

## Findings

### AUD-0105-F01: Explain validation before numeric completion

- State: `closed`
- `LiteralSide` documented when numeric shapes are retained, not why the later builder assumes count checks are done. Added the reason at the common collection finish: after checking the closer, the count is fixed; deferred completion resolves element types and builds the typed value without repeating the count checks. Independent verification traced both consumers and replayed the nearest two capacity failures without moving the validation.

## Checked and clean

Key validation remains with entry completion or exact deferred materialisation. Existing comments accurately put formatting-whitespace filtering before advancing, and attach wrapper overlays only after composition establishes occurrence IDs.

## Limitations

Intent around the changed owners, not a broad comment/style audit.
