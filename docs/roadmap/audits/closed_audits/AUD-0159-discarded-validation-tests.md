# AUD-0159: Discarded validation - tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.required_template_calls` - sibling first-error oracle and presence-only accessor contract (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `0272cfb3ec..45bade7668` on `feature/wiring-official-handoff`. All 193 ordered-construction tests passed. Formatting, docs check and docs release build passed. No production behaviour changed.

## What was inspected

`templates/tests/ordered_construction_tests.rs`, `templates/template_control_flow/validation.rs`, `expressions/expression_store.rs`, `templates/tir/capacity_proof.rs` and `tests/parse_support.rs`. Checked saved paired probes and ordered suite result.

## Authorities read

Agent rules, Tests audit and recording routes, Phase 5 and the prior tests report.

## Existing findings and active plans checked

[AUD-0155-F01](../closed_audits/AUD-0155-discarded-operands-tests.md), audit coverage and open findings. Phase 5.9 of the syntax plan. Only the test and accessor description changed. Retain the unaffected evidence at `57dda1eb78`.

## Findings

None.

## Checked and clean

Both schedules check one `MOTH-SYNTAX-0016`, the unproven reason and the one-byte receiver span. Removing sibling reversal would report the right marker instead of the required left marker when both fail. Bounding only the left requires the right diagnostic. The ordered owner retains bounded twins and execution-meter assertions. Separate replay reproduced columns 36 and 54 and both-fitting success in both schedules.

## Limitations

Static audit; no mutation run. Separate execution verification covers the six source cases.
