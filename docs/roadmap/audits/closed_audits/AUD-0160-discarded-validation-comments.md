# AUD-0160: Discarded validation - comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.ast.required_template_calls` - sibling first-error oracle and presence-only accessor contract (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `0272cfb3ec..45bade7668` on `feature/wiring-official-handoff`. All 193 ordered-construction tests passed. Formatting, docs check and docs release build passed. No production behaviour changed.

## What was inspected

`templates/tir/{store,preparation,capacity_proof,expression_constness,slot_composition/{helpers,contributions}}.rs`, `const_values/resolver.rs`, derived-store assertions, discarded numeric and required-cast controls, `ordered_named_slot_replay` including `cast_presence`.

## Authorities read

Agent rules, Comments audit and recording routes, Phase 5 and the prior comments report.

## Existing findings and active plans checked

[AUD-0157-F01](../closed_audits/AUD-0157-discarded-operands-comments.md), audit coverage and open findings. Phase 5.9 of the syntax plan. Only the test and accessor description changed. Retain the unaffected evidence at `57dda1eb78`.

## Findings

None.

## Checked and clean

The field now carries the qualified contract. Ordinary preparation retains numeric positions. Required and prepared-executable consumers check casts. Unevaluated capacity proof checks independent receivers. Derived versions preserve inherited ordering; none of these consumers executes a guard-only argument. Removing the getter description leaves no unqualified eligibility promise there.

## Limitations

Static inspection of the affected comment and its direct consumers. No integrated qualification.
