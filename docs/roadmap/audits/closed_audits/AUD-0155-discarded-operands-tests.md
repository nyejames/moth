# AUD-0155: Discarded operands - tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.required_template_calls` - discarded validation, static non-entry proof and expression depth and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `a1b06e7d99..57dda1eb78` on `feature/wiring-official-handoff`. 865 focused Rust tests, 12 HTML/HTML-Wasm outcomes across eight primaries, 278 CLI checks (108 accepted, 170 expected refusals including two malformed positional-arity controls), `just fmt-check`, `just clippy`, `target/debug/moth check docs --terse` and `target/debug/moth build docs --release` (95 files). All passed serially. No integrated qualification.

## What was inspected

Changed owners under `src/compiler_frontend/ast/`: `templates/template_control_flow/validation.rs`, `templates/tir/preparation.rs`, `templates/template_folding.rs`, `templates/tir/capacity_proof.rs`, `templates/tir/store.rs`, `templates/tir/expression_overlays.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/tir/expression_constness.rs`. All 18 delta paths; adjacent AST expression store, scope, call/template intake, control-flow fold and parser helpers; manifest, ordered and supplied/cast fixtures, runner comparisons, saved paired/depth/header evidence and historical inventory.

## Authorities read

`AGENTS.md`, audit guide, kind index, Tests checklist, recording rules. AGENTS, audit and Tests routes, testing/style/validation, compiler Stage 4, B11/19–26/33, S10, routed language references, progress and Phase 5 plan.

## Existing findings and active plans checked

[Prior AUD-0148](../closed_audits/AUD-0148-template-boundaries-tests.md), open findings, audit log and bug queue. Phase 5.9 and the exit controls in the syntax migration plan. Retain existing coverage outside the affected delta.

## Findings

### AUD-0155-F01: Check the first failing sibling inside one discarded call

- State: `closed`
- Kind: `Tests`

#### Evidence

The new deep argument test contains only one failing template. Removing `pending[first..].reverse()` in `template_control_flow/validation.rs:360–363` would inspect the second argument first, still report the expected `[frame:` diagnostic and still accept the bounded twin. `expression_store.rs:1428–1436` supplies call arguments in authored order, and `tir/capacity_proof.rs:316–326` propagates the first failure. Reversing traversal therefore changes the reported source when two independent receivers fail.

#### Counter-explanation tested

Existing numeric-order tests use separate declarations; `template_supplied_const_payload_rejected/input/two_payloads` checks separate routed payloads, not siblings within one expression. Neither protects this traversal. An existing sibling-span assertion would disprove this gap.

#### Violated contract or cost

Deleting the child-order reversal could silently reorder the primary diagnostic.

#### Root owner

`templates/tests/ordered_construction_tests.rs` skipped initializer controls.

#### Suggested correction

Use a false outer selector with a call containing two independent unbounded receivers.

#### Fix scope and preserved invariants

Tests only. Use required intake so selection defers the bound instead of refusing while parsing.

#### Required validation

Check one unproven-capacity diagnostic at the first receiver, then make it fit and require the second site. Repeat both schedules.

#### Linked findings

None.

## Triage

Accept. The early-exit walker must inspect the first independent receiver before its sibling. Matched probes fail at column 36 with both unbounded and 54 with only the second unbounded. Fitting both succeeds. Extend the existing initializer test owner.

## Resolution

Accepted, fixed and independently verified at `45bade7668`. The first unbounded argument wins at column 36. Making only that receiver fit selects its sibling at column 54 in both schedules.

All 193 ordered-construction tests passed. Formatting, docs check and docs release build passed. No production behaviour changed.

## Checked and clean

Both accepted findings are resolved. Nested condition/range tests enforce unknown, fitting and oversized declared bounds, exact receiver span, single diagnostic, 2/3 facts and zero fitting-twin entries. Saved active twins fail at the assertion instead. Repeated selection checks `xa` and five entries. HTML exact output adds `(yes)`; existing guard traps and required-cast refusals independently protect laziness and eligibility.

## Limitations

Affected handoffs only. Read-only inspection and saved evidence. No integrated qualification or Phase 6 system-wide review.
