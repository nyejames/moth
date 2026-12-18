# AUD-0086: Syntax activation Phase 0 diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `feature.syntax_activation_baseline` - exact source causes and labels on actual-tree refusal controls.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `c62a51bbd71ae63bf8848949d01a93bb9cc2b57c`; official Darwin arm64, Rust 1.99.0, Node 24.21.0. The confirmed Wire/Route handoff is accepted. Phase 0 focused tests and matched baselines ran before inspection. No grammar or capability was enabled.

## Reviewed boundary

Stage 2 header capture, retained delimiters and rendering; Stage 3 declared dependency edges; Stage 4 required const and field uses; reached generated Wasm target validation. `MOTH-SYNTAX-0042` stays at `6:2` with sites `2:18` and `6:1`; the balanced malformed operand reaches `MOTH-SYNTAX-0024` at `2:50`. The generated Decimal refusal remains at `input/helper/@mod.moth:3:5`, not at the consumer.

## Findings

- `AUD-0086-F01`: Grouped EOF in the call and collection fixtures arises in Stage 2 header capture. Both retain `MOTH-SYNTAX-0017` at `3:2` and opener `2:12`. The ledger now names that owner instead of the unentered Stage 4 parser.
- `AUD-0086-F02`: Retained immutable const receiver mutation arises in Stage 4 required evaluation. The ledger now names that owner. The shared `MOTH-BORROW` prefix does not imply production runtime analysis.

The acyclic selected capacity, true cycle, D1 visibility and D2 dependency contrast stay with the [preparation handoff](../../evidence/frontend-preparation-findings.md#witnesses-for-the-syntax-migration-ledger). Failing on obsolete syntax is not preservation. No final-grammar or exhaustive diagnostic coverage.

Independent verification inspected both corrected owners and reran the grouped-EOF control (1/1).

See the [Phase 0 baseline](../../evidence/syntax-activation-baseline.md).
