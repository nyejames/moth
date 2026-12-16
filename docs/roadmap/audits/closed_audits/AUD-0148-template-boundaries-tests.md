# AUD-0148: Template boundaries - tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.required_template_calls` - structural capacity, call publication and loop capture and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `d7d3b8b9d7..aa633530c6` on `feature/wiring-official-handoff`. Gate 5: 2,538 scoped Rust tests passed, 1,101 distinct CLI controls (488 successes, 613 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

Changed Rust paths under `src/compiler_frontend/ast/`: `templates/tir/capacity_proof.rs`, `templates/tir/mod.rs`, `numeric_construction.rs`, `templates/create_template_node.rs`, `statements/numeric_body_completion.rs`, `const_values/binding.rs`, `const_values/const_execution/rewrite.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/template_body_parser.rs`, `templates/template_control_flow/mod.rs`, `templates/template_control_flow/validation.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/fold/control_flow.rs`, `templates/tir/preparation.rs`.

All 27 changed paths via the specified diff, with focused owner and consumer context. Additional paths: `src/compiler_frontend/tests/parse_support.rs`, `src/compiler_tests/integration_test_runner/{expectations.rs,assertions/{mod,rendered_output}.rs}`, `tests/cases/manifest.toml`, `template_loop_head_source_capture/input/data.moth`, `ordered_{named_slot_replay,child_decorator_grouping}/{input/@entry.moth,expect.toml}`, `typed_slot_control_relays/input/@entry.moth`, `target/test-reports/integration_suite_inventory.json`. Packet directory: audit packet, ledger, commands, both `verification-Validate*58.md`, Rust and capture receipts, selected gate-5 TSV rows and `cross_dormant_nested_bounded_plain`, `contract_literal_wide_plain`, `head_computed_prefix_unbounded_plain`, `head_active_nested_unbounded_plain` sources.

## Authorities read

`AGENTS.md`, audit guide, Tests checklist and recording instructions. AGENTS, review skill, audit guide/kind/report routes, full testing/style guides and cheatsheet, validation routes, compiler and data-layout invariants, B8/11–12/19–26/33, S10, language overview, canonical fixed collections, template control/slots, constants, calls and loop references, progress, Phase 5 and post-syntax Tasks 1–2. Checked audit-log row, open findings, bug queue, AUD-0141 and accepted AUD-0140/142/144 dispositions.

## Existing findings and active plans checked

[Prior AUD-0141](../closed_audits/AUD-0141-template-corrections-tests.md), open findings, audit log and bug queue. Phase 5.8 of the syntax plan and its exit rules. Reuse earlier coverage outside the delta. Leave general readiness with post-syntax preparation.

## Findings

### AUD-0148-F01: Exercise fixed receivers inside unevaluated control operands

- State: `closed`
- Kind: `Tests`

#### Evidence

The new initializer tests put independent receivers in the skipped **body**, directly or under `echo`. The skipped-head tests put them in a prefix or receiver argument. Neither exercises a receiver inside a nested selector or loop-header operand, which `tir/capacity_proof.rs:547-552,583-588` explicitly visits through separate branches. Removing those visits would leave the new assertions intact. The saved `head_active_nested_unbounded_plain` witness also places the receiver in a positional argument, not the range bound.

#### Counter-explanation tested

A receiver in a head argument is not a receiver in the expression selecting the head. The supplied control witnesses would survive deletion of both expression walks. An existing equivalent nested control-operand assertion would disprove this gap; none was found.

#### Violated contract or cost

The skipped selector and loop-header traversal paths lack regression coverage.

#### Root owner

`templates/tests/ordered_construction_tests.rs` skipped-initializer cases.

#### Suggested correction

Extend the initializer owner with an outer false selector containing an inner condition or range bound whose const function takes `[frame:[label()]]`.

#### Fix scope and preserved invariants

Test-only changes. Keep both schedules, the zero-execution bound and active controls.

#### Required validation

Use inner condition and range operands. Require the original receiver span, unproven bound and zero entries for a bounded twin.

#### Linked findings

None.

### AUD-0148-F02: Distinguish an oversized declared bound from an unknown bound

- State: `closed`
- Kind: `Tests`

#### Evidence

`assert_unproven_skipped_call` distinguishes unbounded `String` from fitting `[1 Char]`, but never tests a known bound that exceeds the available space. Treating any statically bounded skipped call as contributing zero would satisfy both assertions. Existing wide selected calls use their actual result, discarded numeric controls use scalar formatting width, and the saved `contract_literal_wide_plain` still declares `String`. None establishes that the skipped call’s declared **magnitude** is used.

#### Counter-explanation tested

A fixed type alone is insufficient. Existing wide calls are selected or unbounded, and numeric controls use formatting bounds. A current skipped-call overflow witness using its declared fixed return bound would disprove this gap.

#### Violated contract or cost

Dropping the magnitude of a known fixed result would pass both existing twins.

#### Root owner

`templates/tests/ordered_construction_tests.rs` skipped-initializer cases.

#### Suggested correction

Extend one existing skipped-receiver pair with `label` returning `[2 Char]` while retaining `assert(false)` and `return "a"`: prefix `x` makes the proven maximum three against capacity two.

#### Fix scope and preserved invariants

Test-only changes. Keep both schedules, the zero-execution bound and active controls.

#### Required validation

Assert the overflow reason, capacity two, bound three and authored span without executing the skipped call.

#### Linked findings

None.

## Triage

Accept both. Existing positives only show that a fixed return type fits. Selector and loop-header operands are distinct call sites; neither is a loop prefix. Add exact upper-bound and skipped-operand controls to the existing owner.

## Resolution

Accepted, fixed and independently verified at `57dda1eb78`. Both selector and range expressions now contain independent fixed applications. Fitting twins enter no calls. Unknown and oversized returns give one diagnostic at the opening bracket. The latter must report capacity two and bound three, not the literal result.

Independent Rust and disposition review traced exact proof keys and first refusals. A separate reviewer identified the remaining range/step binding walk; final verification checked both its removal from discarded headers and the iterative intake path. Replays matched 102 new cases and then 16 header controls with exact first spans. The latter include 4,096-operation range and collection-step chains.

865 focused Rust tests, 12 HTML/HTML-Wasm outcomes across eight primaries, 278 CLI checks (108 accepted, 170 expected refusals including two malformed positional-arity controls), `just fmt-check`, `just clippy`, `target/debug/moth check docs --terse` and `target/debug/moth build docs --release` (95 files). All passed serially. No integrated qualification.

## Checked and clean

- Selected structural children, hidden consumed arguments and named/positional fills have fitting and overflowing controls, exact diagnostic identity/location and execution-meter assertions. The prior growable-root cases remain represented.
- The changed HTML primary `template_loop_head_source_capture` retains all previous output and adds exact `#;;#Yxx;posxx;pos/`. This catches guard execution, missing or repeated value capture, incorrect aggregate output and zero-entry effects. Manifest selection and Node exact-comparison dispatch are intact.
- Adjacent ordered controls distinguish grouped omission from selected empty, repeated-slot membership, guard-only validation, owning-loop execution and independent numeric proof order. No Phase 6 organisation finding.
- Saved gate-5 evidence reports 2,538 Rust passes, zero ignored and 1/1 for the changed HTML case. The existing inventory is from `b96bea6c`, not the reviewed revision; it corroborates metadata only.

## Limitations

Read-only delta review with saved gate evidence. No integrated qualification, throughput claim, Phase 6 system-wide review, map or typed-helper publication.
