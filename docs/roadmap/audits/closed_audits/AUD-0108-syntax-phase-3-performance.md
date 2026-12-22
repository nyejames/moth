# AUD-0108: Syntax Phase 3 performance

- State: `complete`
- Kind: `Performance`
- Area: `feature.syntax_publication_and_operands`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `8815322b8fdbfc23a041a71d86ad37540854440a` plus the Phase 3 candidate on `feature/wiring-official-handoff`. See [evidence and checks](../../evidence/syntax-phase-3-publication-and-operands.md).

## What was inspected

Constructor, list and map lowering; ordinary call capture reuse; replay of stored aggregate provenance.

## Authorities read

Performance checklist, HIR construction, access and validation standards.

## Existing findings and active plans checked

Syntax Phases 0–3, relevant prior audit coverage, open findings and bug reports. Phase 4 and the post-cutover frontend work remain separate.

## Findings

### AUD-0108-F01: do not stage inert and unaffected operands

- State: `closed`
- The ordered path does not allocate a permutation for omitted completed defaults. The reordered path uses the same HIR deferred-work classification to find inversions and to emit captures. It scans the residual suffix backward and captures only through the last operand that would be overtaken; literal/default/stable inputs do not create false inversions. The readonly-place permission path does not clone values.

## Checked and clean

Matched orders and results across both HTML profiles. This is a structural cost check, not a wall-time or workload regression claim. No changes to the template router or its reserved work.

## Limitations

Only the named fixture, owner and handoff paths were reviewed. No full integration, platform, syntax-cutover or merge-readiness claim.
