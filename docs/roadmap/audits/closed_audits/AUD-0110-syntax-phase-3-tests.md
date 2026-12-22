# AUD-0110: Syntax Phase 3 tests

- State: `complete`
- Kind: `Tests`
- Area: `feature.syntax_publication_and_operands`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `8815322b8fdbfc23a041a71d86ad37540854440a` plus the Phase 3 candidate on `feature/wiring-official-handoff`. See [evidence and checks](../../evidence/syntax-phase-3-publication-and-operands.md).

## What was inspected

Six permanent case pairs, const publication and H1/H3 overlays, profile handoff and target controls.

## Authorities read

Tests checklist, testing and validation guides, construction, access, propagation and canonical runtime-memory handoff.

## Existing findings and active plans checked

Syntax Phases 0–3, relevant prior audit coverage, open findings and bug reports. Phase 4 and the post-cutover frontend work remain separate.

## Findings

### AUD-0110-F01: distinguish aliases from copies

- State: `closed`
- The positive capture fixture mutates the staged path, then reads the change from an independently supplied peer of the same referent. An implicit copy would yield `3/2`, not `3/3`.

### AUD-0110-F02: validate the source read before an explicit copy

- State: `closed`
- A later effect forces capture of an earlier explicit copy while an overlapping writer is live. Asserts the single borrow code and exact authored read/writer sites in both profiles. The opposite conflict and readonly-child tests remain separate.

## Checked and clean

Six exact expectations passed in both profiles. The terminating-call owner test separately checks public `may_retain` and optional-transfer facts for inline, staged and copied heap/scalar values. Retained controls replayed; inventory counts are not executions.

## Limitations

Only the named fixture, owner and handoff paths were reviewed. No full integration, platform, syntax-cutover or merge-readiness claim.
