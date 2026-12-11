# AUD-0109: Syntax Phase 3 redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `feature.syntax_publication_and_operands`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `8815322b8fdbfc23a041a71d86ad37540854440a` plus the Phase 3 candidate on `feature/wiring-official-handoff`. See [evidence and checks](../../evidence/syntax-phase-3-publication-and-operands.md).

## What was inspected

HIR construction and ordinary calls, AST/TIR runtime template handoff, const projection and allocation-identity consumers.

## Authorities read

Redundancy checklist, compiler Stages 4–6, AST/TIR ownership, construction and calls contracts.

## Existing findings and active plans checked

Syntax Phases 0–3, relevant prior audit coverage, open findings and bug reports. Phase 4 and the post-cutover frontend work remain separate.

## Findings

No in-scope correction required.

## Checked and clean

One aggregate sequencing helper feeds record, payload, list and map lowering; HIR reuses operand definitions, not call reservation machinery. No alternate lowering, legacy grammar or imported value store was added. The redundant pre-existing slot/general runtime handoff validation walk is separately recorded in the bug queue and was not edited.

## Limitations

Only the named fixture, owner and handoff paths were reviewed. No full integration, platform, syntax-cutover or merge-readiness claim.
