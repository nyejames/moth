# AUD-0111: Syntax Phase 3 style

- State: `complete`
- Kind: `Style`
- Area: `feature.syntax_publication_and_operands`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `8815322b8fdbfc23a041a71d86ad37540854440a` plus the Phase 3 candidate on `feature/wiring-official-handoff`. See [evidence and checks](../../evidence/syntax-phase-3-publication-and-operands.md).

## What was inspected

Shared HIR operand primitives, aggregate staging cursor and readonly pin publication.

## Authorities read

Style checklist, Rust style guide and HIR/access owner contracts.

## Existing findings and active plans checked

Syntax Phases 0–3, relevant prior audit coverage, open findings and bug reports. Phase 4 and the post-cutover frontend work remain separate.

## Findings

### AUD-0111-F01: keep generic capture primitives with HIR expression lowering

- State: `closed`
- Neutral option, pin and temporary mechanics are in the parent expression lowering owner. Ordinary calls retain only their own ledger and scope paths. The neutral infrastructure message no longer calls an aggregate a call.

### AUD-0111-F02: derive the pending position

- State: `closed`
- List and field positions come from their output lengths, and each map entry supplies separate key/value positions. No additional maintained count.

### AUD-0111-F03: distinguish acquisition from forwarded permission

- State: `closed`
- Separate exclusive acquisition from the permission propagated through an aggregate pin. The synthetic holder never grants authority omitted by the source route.

## Checked and clean

Focused HIR, JS, borrow and target owners pass.

## Limitations

Only the named fixture, owner and handoff paths were reviewed. No full integration, platform, syntax-cutover or merge-readiness claim.
