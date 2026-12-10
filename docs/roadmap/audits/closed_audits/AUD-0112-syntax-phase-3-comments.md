# AUD-0112: Syntax Phase 3 comments

- State: `complete`
- Kind: `Comments`
- Area: `feature.syntax_publication_and_operands`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `8815322b8fdbfc23a041a71d86ad37540854440a` plus the Phase 3 candidate on `feature/wiring-official-handoff`. See [evidence and checks](../../evidence/syntax-phase-3-publication-and-operands.md).

## What was inspected

Intent at ordering barriers, pure guard lowering, pin permission and executed retention.

## Authorities read

Comments checklist, current HIR and borrow ownership, canonical access and failure ordering.

## Existing findings and active plans checked

Syntax Phases 0–3, relevant prior audit coverage, open findings and bug reports. Phase 4 and the post-cutover frontend work remain separate.

## Findings

### AUD-0112-F01: identify the uncaptured suffix

- State: `closed`
- Explain the pending suffix in terms of a later prelude or permutation overtaking work. Pure guard comments describe the neutral definition route, not just folded graphs.

### AUD-0112-F02: describe the synthetic pin

- State: `closed`
- The comment distinguishes masking the holder from changing the route's permission. The executed retention comment explains why a staged local's roots do not describe nested storage.

## Checked and clean

Earlier const-freeze and TIR output-policy comment leads are separate bug-queue entries, not changes to these owners.

## Limitations

Only the named fixture, owner and handoff paths were reviewed. No full integration, platform, syntax-cutover or merge-readiness claim.
