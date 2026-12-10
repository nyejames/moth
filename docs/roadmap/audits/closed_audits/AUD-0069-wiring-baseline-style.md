# AUD-0069: Wiring baseline style

- State: `complete`
- Kind: `Style`
- Area: `feature.wiring_retirement_baseline` - maintainability of the retirement owner map and usefulness and structure of the grouped disposition ledger.
- Coverage: `partial`
- Reviewed: 2026-12
- Baseline: `8733287c0cdcce49cdb9fbe12489db56bcac1426`; 102/102 Wiring target expectations on the live pre-removal compiler.

## What was inspected

The complete grouped ledger and owner map, sampled fixture and Rust consumer paths, and the navigation from the roadmap and plan to the runnable evidence.

## Authorities and current work

[Style checklist](../../audit-kinds/style.md), [style guide](../../../developer-docs/style-guide/style-guide.mtf), [removal plan](../../plans/remove-wiring.md) and [baseline](../../evidence/wiring-removal-baseline.md).

## Findings

### AUD-0069-F01: Make generated and signature coverage actionable

- State: `closed`
- Evidence: the old grouped language hid the target-control gap and conflated local generic, unused imported, generated private-signature and public-privacy claims. The earlier publication witnesses are not the formation/evaluation timing witnesses.
- Owner and correction: distinguish the four signature checks and the imported generated target pair in the one ledger. Keep the historical publication row as the anchor for deferred callback cases. See also [AUD-0068](./AUD-0068-wiring-baseline-tests.md).

### AUD-0069-F02: Say highlighting is already ordinary

- State: `closed`
- Evidence: the old action wording implied a scanner rewrite. The current scanner falls back to ordinary nominal highlighting and its Rust test asserts both names explicitly.
- Owner and correction: preserve that assertion and leave the scanner alone if no special path remains.

## Checked and clean

Using a suffix within each mutually exclusive group makes the table navigable without duplicating all 97 exact fixture contracts.

Independent QA and Slice review confirmed the revised groups distinguish the four signature assertions and the generated Wasm case from ordinary reachability. The existing nominal highlighting assertion remains an unchanged control.

## Limitations

Not a style audit of production implementations or the later cutover.
