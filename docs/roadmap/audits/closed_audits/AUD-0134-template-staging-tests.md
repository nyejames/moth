# AUD-0134: Ordinary template staging - tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.required_template_calls` - Phase 5 delta: mandatory operands, ordinary staging, selected replay, typed numeric and runtime handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `4929e206f6..bf0e29db3f` on `feature/wiring-official-handoff`. 2,269 scoped Rust tests passed, 467 CLI inputs (218 valid, 249 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy` and docs check and release build (95 files). Integrated qualification not run.

## What was inspected

Read the scoped 58-file diff and relevant consumers. Under `src/compiler_frontend/ast/`: `ast_nodes`, `const_values/{binding,resolver,const_execution/{rewrite,budget}}`, `expressions/{eval_expression/evaluator,function_calls,parse_expression,parse_expression_templates,tests/function_call_tests}`, `field_access/parse_chain`, `module_ast/{scope_context,emission/emitter,environment/{constant_resolution,function_signatures}}`, `numeric_construction`, `statements/{collections,declarations,functions,loop_headers,never_call,numeric_body_completion,tests/{loop_parsing_tests,never_call_tests}}`, `tests/numeric_construction_tests`; `templates/{create_template_node,template_body_parser,template_head_parser/directive_args,template_slots/runtime_plan/sources,tests/{ordered_construction_tests,template_tests},tir/{capacity_proof,expression_constness,expression_overlays,fold/reducer,handoff_materialization,mod,numeric_intake,preparation,public_const_rebuild,slot_composition/{head_receiver,helpers},summary,view,tests/{fold_view_tests,hir_handoff_tests,preparation_tests,wrapper_context_fold_tests}}}`. Also frontend `tests/parse_support`, diagnostic family/reason keys/reasons and render templates.

`tests/cases/manifest.toml`; changed inputs and expectations above, neighboring `const_{function_named_operand_order_rejected,receiver_named_order_rejected,function_nested_template_call_success}`, `runtime_call_copy_operand_order`, `template_loop_head_source_capture`, `ordered_{named_slot_replay,child_decorator_grouping}`, `typed_slot_control_relays` and related inventory searches. Reused unchanged runner dispatch inspection from AUD-0127.

delta instructions, `ledger.md`, `commands.log:100–126`, `rust9.log`, gate9/regression9/retained9 outcomes, `result9.tsv`, `extra8.tsv`, `extra9.tsv`, `keys9.tsv`, `emit7.tsv`, named source probes above, Clippy/docs logs and prior p55/p5exit ledger context. Gate 9 records 2,269 passed, 0 failed/ignored, 6,634 filtered; 467 CLI inputs (218 valid, 249 source refusals); 21 HTML and two HTML-Wasm outcomes, formatting, Clippy and documentation check/build (95 files). Rust 1.99.0, five serial caps at one per packet. Counts do not imply every probe exercised its intended semantic boundary; malformed exploratory controls were distinguished from their replacements.

## Authorities read

`AGENTS.md`, audit guide, Tests checklist and recording rules. AGENTS, audit guides/indices and AUD-0127, bug queue, roadmap and both routed plans, progress, compiler overview and data-layout invariants, B11/B19–26, S10, style/testing/validation, language overview and cheatsheet, canonical template/slot/child/control, constants, calls/defaults and loop references. No duplicate unresolved finding found.

## Existing findings and active plans checked

Syntax migration Phase 5, [AUD-0127](../closed_audits/AUD-0127-template-completion-tests.md), the coverage log and bug queue. Prior coverage through `4929e206f6` stands outside this delta.

## Findings

### AUD-0134-F01: Protect ordinary named-call evaluation and slot restoration

- State: `closed`
- Kind: `Tests`

#### Evidence

`src/compiler_frontend/ast/const_values/const_execution/rewrite.rs:945–954`. Ordinary calls and methods now schedule replacements separately from const calls, restoring resolved argument positions after authored execution. The new Never/catch test exercises a different visitor; `const_function_named_operand_order_rejected` and `const_receiver_named_order_rejected` enter the const-call path, and `runtime_call_copy_operand_order` uses runtime effects. None detects removing the ordinary permutation or restoring reversed results to the wrong parameters. `extra9.tsv:73–79,221–227` confirms the saved ordinary free/method, receiver-first and deferred-numeric failure witnesses under both schedules.

#### Counter-explanation tested

An existing ordinary staged-call test checking those facts would disprove this gap.

#### Violated contract or cost

Ordinary named execution and slot restoration can regress independently of required-call tests.

#### Root owner

Expression call tests.

#### Suggested correction

Extend the existing call tests with those competing failures, plus a successful asymmetric result distinguishing receiver and parameter positions; verify reason, site, result and entry count.

#### Fix scope and preserved invariants

Tests only; preserve the caller, diagnostics and separate required versus ordinary paths.

#### Required validation

focused `cargo test --locked -p moth --lib` filters `ordered_construction_tests::`, `function_call_tests::`, `never_call_tests::` as applicable; replay the cited CLI witnesses with and without the unrelated immutable const method. Run the affected manifest primary if extended. Keep each negative’s typed reason and authored site, and validate successful values independently of call counts. No production change is implied.

#### Linked findings

None.

### AUD-0134-F02: Protect hidden and reordered ordinary value-slot captures

- State: `closed`
- Kind: `Tests`

#### Evidence

`src/compiler_frontend/ast/templates/tir/expression_overlays.rs:1241–1245`. The ordinary collector now visits retained argument sources before visible replay; the runtime-plan path likewise collects source roots before the wrapper. Dropping hidden sources or visiting visible slots first would escape the new repeated-visible-slot tests. Existing hidden and reversed tests at `ordered_construction_tests.rs:330–415,1609–1680,2427–2479` use required declarations, not ordinary staging. The new HTML scenario exercises guard-only suppression, not a hidden value obligation. `extra9.tsv:119–120,129,267–268,277` confirms both `test_slot_hidden[_live]` and `test_slot_reversed` reject for division first.

#### Counter-explanation tested

A tracked ordinary hidden/reversed test asserting the same execution distinction would disprove this finding.

#### Violated contract or cost

Dropping hidden value sources is observable even when visible output does not change.

#### Root owner

Ordinary slot capture cases.

#### Suggested correction

Extend the ordinary slot table with these, a successful hidden metered call producing only `X`, and a reversed-failure control. Preserve zero executions for genuinely presence-only inserts.

#### Fix scope and preserved invariants

Tests only; preserve the caller, diagnostics and separate required versus ordinary paths.

#### Required validation

focused `cargo test --locked -p moth --lib` filters `ordered_construction_tests::`, `function_call_tests::`, `never_call_tests::` as applicable; replay the cited CLI witnesses with and without the unrelated immutable const method. Run the affected manifest primary if extended. Keep each negative’s typed reason and authored site, and validate successful values independently of call counts. No production change is implied.

#### Linked findings

None.

### AUD-0134-F03: Distinguish ordinary loop entry from emission and guard-only payloads

- State: `closed`
- Kind: `Tests`

#### Evidence

`src/compiler_frontend/ast/templates/tests/ordered_construction_tests.rs:2117–2126`. The ordinary first-entry test distinguishes header, capture and body failures and a zero trip, but every entered body attempts output. Delaying head capture until emission when the body is statically non-emitting, or suppressing an owning loop because its aggregate is only presence-tested, could pass. The analogous tests at 4589–4628 execute interpreted const bodies; `template_loop_head_source_capture` uses runtime effects. `extra9.tsv:54–55,59,202–203,207` confirms ordinary `test_loop_omitted`, `test_loop_guard` divide, while `test_loop_guard_zero` succeeds.

#### Counter-explanation tested

An equivalent ordinary staged no-emission and owning-guard pair would disprove the gap.

#### Violated contract or cost

First entry, not first emission, owns capture.

#### Root owner

Ordinary loop entry cases.

#### Suggested correction

Extend the ordinary table with these witnesses, keeping the entirely guard-only insert and zero-trip success/count controls.

#### Fix scope and preserved invariants

Tests only; preserve the caller, diagnostics and separate required versus ordinary paths.

#### Required validation

focused `cargo test --locked -p moth --lib` filters `ordered_construction_tests::`, `function_call_tests::`, `never_call_tests::` as applicable; replay the cited CLI witnesses with and without the unrelated immutable const method. Run the affected manifest primary if extended. Keep each negative’s typed reason and authored site, and validate successful values independently of call counts. No production change is implied.

#### Linked findings

None.

### AUD-0134-F04: Assert repeated staged fixed-character results and the tight bound

- State: `closed`
- Kind: `Tests`

#### Evidence

`src/compiler_frontend/ast/templates/tests/ordered_construction_tests.rs:2046–2055`. The new `String`, `[2 Char]` and `[22 Char]` table checks only two entries. A fixed-character replacement dropping one replay or accounting for only one formatted occurrence would pass. Existing required-declaration `33` assertions use a different path; the exact HTML `11` checks growable text, and existing fixed-width proofs address literals or non-staged operands. `extra9.tsv:22,24,170,172` confirms `[22 Char]` fits and `[21 Char]` fails with upper bound 22 at the application.

#### Counter-explanation tested

A tracked staged fixed replay value and tight-bound assertion would disprove this gap.

#### Violated contract or cost

A meter alone cannot prove replay multiplicity or capacity.

#### Root owner

Staged fixed-character replay cases.

#### Suggested correction

Assert actual `33`/two `Char('3')` payloads and the adjacent 21/22 typed capacity failure, preserving both named/positional variants and the meter.

#### Fix scope and preserved invariants

Tests only; preserve the caller, diagnostics and separate required versus ordinary paths.

#### Required validation

focused `cargo test --locked -p moth --lib` filters `ordered_construction_tests::`, `function_call_tests::`, `never_call_tests::` as applicable; replay the cited CLI witnesses with and without the unrelated immutable const method. Run the affected manifest primary if extended. Keep each negative’s typed reason and authored site, and validate successful values independently of call counts. No production change is implied.

#### Linked findings

None.

### AUD-0134-F05: Assert ordered grouped no-output inside an ordinary const-call argument

- State: `closed`
- Kind: `Tests`

#### Evidence

`src/compiler_frontend/ast/const_values/binding.rs:484–491`. Ordered publication now returns `!emitted_output` separately from text projection. Losing just this bit would add a decorator to a skipped grouped ordered child. The new nested required-fold test checks materialized empty arguments, not decorated inline children, and the exact HTML suffix tests text. `ordered_child_decorator_grouping` uses literal or runtime selectors for this distinction. `test_ordered_call_plain` and `test_ordered_empty_plain` in `extra9.tsv:106–107,254–255` merely pass `check`; their `size` results are printed, not asserted or executed by that command.

#### Counter-explanation tested

An equivalent tracked ordered staged argument result assertion would disprove the gap.

#### Violated contract or cost

A check-only success cannot distinguish the decorated ordered values.

#### Root owner

Ordered argument publication tests.

#### Suggested correction

Extend the existing ordered test with the saved staged `off()` pair: `$before 7` and final `[2]` must yield `[7,2]` versus `[7,7,2]` for selected empty, with two call entries. Preserve the existing nested materialization and text assertions.

#### Fix scope and preserved invariants

Tests only; preserve the caller, diagnostics and separate required versus ordinary paths.

#### Required validation

focused `cargo test --locked -p moth --lib` filters `ordered_construction_tests::`, `function_call_tests::`, `never_call_tests::` as applicable; replay the cited CLI witnesses with and without the unrelated immutable const method. Run the affected manifest primary if extended. Keep each negative’s typed reason and authored site, and validate successful values independently of call counts. No production change is implied.

#### Linked findings

None.

## Triage

Accepted against `bf0e29db3f`. Saved outcomes demonstrate the gaps; add focused tracked value, order, attribution and count checks in the existing owners. Do not reorganise the wider inventory before Phase 6.

## Resolution

Accepted, fixed and independently checked against `9561ad5789`. Competing named, method and deferred failures, metered calls and exact HTML `123` distinguish execution from delivery. Hidden arguments produce `X` with one call. Entry, omission and guard-only controls distinguish zero from non-emitting iterations. Repeated `33` values, 21/22 capacity proofs and `[7,2]` versus `[7,7,2]` are asserted. Independent verification of the declaration and consumer witnesses included 102 serial CLI replays: 28 accepted, 74 expected single source refusals.

Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## Checked and clean

- AUD-0127 F01–F04 remain fixed: `[1,4,2,5]` and three entries; absent/present option with zero entries versus division and span; mandatory discarded slot/decorator failures and successful twins with one entry; inferred full-match one-error opener refusal. `result9.tsv:147–150` confirms both inferred schedules and ordinary controls.
- All 32 precedence outcomes in `result9.tsv:1–32` distinguish mandatory division from earlier overflow after repair. Discarded argument validation, dynamic selectors, zero-step rejection, numeric effective capacity, standalone `$supplied`, staged text-key duplicates, fixed application attribution, and const-body directive refusal have substantive assertions. The latter checks both declaration orders, free/method calls, nested decorators, exact count/site and completed `PKZ`.
- Changed manifest primaries retain substantive HTML assertions and forbid warnings: `cast_user_same_file_string_success` checks `hello1/true`; `const_function_does_not_fold_runtime_templates_success` checks exact dynamic items, repeated and selected calls, guarded default, grouped skipped/bound/selected empties and `(A)/(A)()`.
- `emit7.tsv` records the previous grouped text assertion failure; `extra8.tsv` corrects that but records both nested text and ordered panics in both schedules. `extra9.tsv` clears all these specific witnesses. The new required-fold test additionally asserts zero argument length and two entries.
- No finding for the large ordered test file: splitting is explicitly Phase 6.4. No demand for named-reference duplicate-key symmetry (7.3), general body/signature readiness, portable typed helpers, later grammar or full backend qualification.

## Limitations

read-only retained evidence, no independent execution or inventory regeneration, no integrated qualification or performance claim. No separate out-of-kind lead.
