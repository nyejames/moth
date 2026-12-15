# AUD-0127: Local template call completion - tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.required_template_calls` - scheduled declaration operands, local template selection, replay and effective handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `2fb443b62f..4929e206f6` on `feature/wiring-official-handoff`. The latest correction passed 1,256 filtered Rust tests, 76 paired CLI inputs, ten HTML and one HTML-Wasm outcomes, formatting, Clippy and documentation gates. No integrated qualification.

## What was inspected

- `src/compiler_frontend/ast/`: `directive_wait.rs`, `const_values/{binding,resolver,store,const_execution/{rewrite,budget}}.rs`, `expressions/{call_arguments,function_calls,parse_expression_templates,tests/function_call_tests}.rs`, `field_access/receiver_calls/source_methods.rs`, `module_ast/{scope_context,emission/emitter,environment/{constant_resolution,function_signatures,type_resolution}}.rs`, `statements/{declarations,loop_headers,numeric_body_completion,match_patterns/tests/literal_tests}.rs`, `tests/{numeric_construction_tests,fast_use_witness_tests}.rs`.
- Under that `templates/`: `create_template_node.rs`, `template_head_parser/{directive_args,child_decorators,control_flow_suffix,head_parser}.rs`, `template_slots/runtime_plan/tests/sites_tests.rs`, `tests/{ordered_construction_tests,create_template_node/{mod,handler_runtime_tests}}.rs`, `tir/{expression_constness,preparation,handoff_materialization,numeric_intake,public_const_rebuild,fold/{reducer,wrappers,tests/reducer_tests},tests/{mod,hir_handoff_tests,numeric_intake_tests,preparation_tests}}.rs`.
- `src/compiler_frontend/{tests/parse_support,compiler_messages/{diagnostics/{families/choices_control_flow,reason_keys,reasons},render/templates}}.rs`; `src/compiler_tests/integration_test_runner/{fixture,runner,assertions/{mod,artifacts,diagnostics,rendered_output}}.rs`.
- `tests/cases/manifest.toml`; changed four case directories above, including receiver config and hidden capture package/client sources. Neighboring inputs and/or expectations: `const_function_parameter_default_forward_dependency_success`, `const_receiver_{initializer_cycle,named_order_rejected}`, `receiverless_construction_ordered_replay_parity`, `template_{if_option_present_capture,const_loop_option_absent_empty,const_if_inactive_runtime_branch_rejected,control_flow_runtime_laziness,supplied_presence_only_laziness,conditional_loop_head_wraps_aggregate_once,head_receiver_routing,loop_collection_runtime}`.

## Authorities read

Audit guide, Tests checklist, `AGENTS.md` and applicable style, testing and validation routes. `AGENTS.md`; `docs/roadmap/{audit-guide,audit-log,open-audit-findings,completed_audits_log,roadmap,audit-kinds/{README,tests},audits/README}.md`, closed AUD-0103/0110/0118/0123; syntax plan Phase 5 and exit criteria, post-syntax preparation Tasks 1–2; `docs/{bug-reports,compiler-design-overview,compiler-data-layout-design,unified-bracket-construction-design,moth-surface-syntax-design}.md`; style, testing, validation and language routing, cheatsheet, progress, canonical template basics/slots/control/child wrappers, constant bindings/folding/templates, calls/parameters and conditional/collection/range loops. No duplicate open finding identified. No separate out-of-kind lead.

## Existing findings and active plans checked

Syntax migration Phase 5 and its exit criteria, post-syntax frontend preparation, bug queue, progress, coverage log and open reports. AUD-0103, AUD-0110, AUD-0118 and AUD-0123. Earlier receipts remain scoped to their own revisions, not the historical inventory.

## Findings

Triage after `79c5141073`: accepted all findings in this report. Require actual membership, paired option states, mandatory operands inside a discarded runtime body and an inferred match. The original bare I32 head is not a valid String default: use explicit body interpolation and a closed application to discriminate execution from type or open-wrapper refusal.

### AUD-0127-F01: Distinguish resumed parameters by their actual values

- State: `closed`
- Kind: `Tests`

#### Evidence

`nested_default_resumes_each_parameter_once` uses `[1,4]` and `[2,5]`, but asserts only the sum of lengths and three calls.

#### Counter-explanation tested

Named-routing sums and separate single-default functions would not detect swapping or duplicating completed values.

#### Violated contract or cost

Restoring the wrong member in `function_signatures.rs:651–725,746–804` could pass.

#### Root owner

`ast/templates/tests/ordered_construction_tests.rs` 1240–1249.

#### Suggested correction

Assert the four values in order.

#### Fix scope and preserved invariants

Preserve the three-call assertion.

#### Required validation

Run `ordered_construction_tests::` and independently check the paired CLI witnesses under both declaration schedules.

#### Linked findings

None.

### AUD-0127-F02: Protect absent-option suppression in ordinary templates

- State: `closed`
- Kind: `Tests`

#### Evidence

The runtime table covers Bool and ranges but not `expression_constness.rs:46–69`. A named `maybe #I32? = none` skips `divide(0)`; `1` must fail.

#### Counter-explanation tested

The static absent case and runtime present capture have no required source call. Direct TIR tests bypass ordinary intake.

#### Violated contract or cost

Losing named lookup or treating coercion as absence could change execution.

#### Root owner

`ast/templates/tests/ordered_construction_tests.rs` 1762–1771.

#### Suggested correction

Add absent/present controls from the runtime handoff ledger.

#### Fix scope and preserved invariants

Assert count on success and typed reason and source on presence.

#### Required validation

Run `ordered_construction_tests::` and independently check the paired CLI witnesses under both declaration schedules.

#### Linked findings

None.

### AUD-0127-F03: Exercise mandatory operands inside inactive ordinary bodies

- State: `closed`
- Kind: `Tests`

#### Evidence

The decorator in the existing no-output test surrounds the false condition. The saved mandatory slot and decorator cases put the declaration inside it.

#### Counter-explanation tested

The module constant guard test does not use ordinary eager intake.

#### Violated contract or cost

Dropping the scope reset for ordinary discarded payloads could pass.

#### Root owner

`ast/templates/tests/ordered_construction_tests.rs` 1252–1261 and ordinary runtime table.

#### Suggested correction

Cover the distinct slot division and decorator assertion failures with valid twins.

#### Fix scope and preserved invariants

Check typed reasons, source sites and ordinary call suppression.

#### Required validation

Run `ordered_construction_tests::` and independently check the paired CLI witnesses under both declaration schedules.

#### Linked findings

None.

### AUD-0127-F04: Cover inferred full-match opener refusal

- State: `closed`
- Kind: `Tests`

#### Evidence

All module refusal rows use `#String` and inline `if`. The inferred full match gives the same typed error at 3:8 or 5:8.

#### Counter-explanation tested

A shared guard today does not detect future narrowing to annotated receivers or binary conditions.

#### Violated contract or cost

A rejected module match could again reach arm resumption.

#### Root owner

`ast/templates/tests/ordered_construction_tests.rs` 1635–1644.

#### Suggested correction

Add an inferred full match with exactly one opener refusal at `if`.

#### Fix scope and preserved invariants

Keep ordinary and interpreted forms valid. This tests the current restriction, not later admission.

#### Required validation

Run `ordered_construction_tests::` and independently check the paired CLI witnesses under both declaration schedules.

#### Linked findings

None.

## Resolution

Fixed at `f5b9288c1f` after acceptance at `79c5141073`. Membership [1,4,2,5] and three entries distinguish the two defaults. Absent and present captures, mandatory discarded declarations, and exactly one opener rejection on inferred match distinguish the failure paths. An I32 head cannot stand for Char: the corrected String slot uses content interpolation and a closed application, with a success twin and exact execution count.

Independent verification compared the original evidence with the corrected owners, consumers and assertions. The projection review traced saved diagnostics and test receipts; the declaration review also replayed 96 CLI inputs (49 valid, 47 expected rejections). The scoped gate passed 1,261 Rust tests, 134 CLI probes, 14 HTML and one HTML-Wasm outcomes, formatting, Clippy and both documentation commands. This closes the findings, not the subsequent ordinary-expression staging work or integrated validation.

## Checked and clean

- The new tests are registered in `create_template_node.rs` and `tir/fold/reducer.rs`; the relevant filters select those modules. `entered_calls` increments at interpreter entry, not during argument traversal. Ordered-membership helpers check both length and exact typed payloads.
- Both scheduling paths, later methods, cycles, nested bounds and steps, first-failure reversal, hidden consumed arguments, repeated replay, suppressed defaults, selected casts, forwarded fixed capacities and grouped absence versus empty membership have meaningful assertions. Replay budget tests distinguish transfer from repeated copies. The conditional handoff test preserves the original active-body assertion and separately checks the effective false selector and empty executable body.
- The QA additions genuinely distinguish inactive from selected calls, reject runtime references even in inactive required arguments, preserve constructor descendants, and diagnose `loop true` under inactive and guard-only payloads with and without a source call. The positive guard control asserts `"Y"`. These exercise the `EagerValue`/required preparation distinction and argument-depth completion rather than just acceptance.
- All four changed integration cases are manifest primaries. `const_receiver_template_sites` preserves its original exact rendered prefix and bounded project configuration while adding `946/9 ok`. `const_function_does_not_fold_runtime_templates_success` preserves the dynamic `1;2;3;` output and asserts the added `ok`. `const_function_nested_template_call_success` retains the former ordered fragments and adds named/header/entry output on HTML and HTML-Wasm; this is static artefact evidence, not execution-count evidence. `template_hidden_slot_capture_export_rejected` requires exactly `MOTH-RULE-0086`, `project_context_escape.exported_declaration`, `input/client/@mod.moth:8:1` on both backends. All forbid warnings. No removed case, backend block or weakened prior assertion found.
- Runner inspection confirms exact ID selection, per-backend expansion, separate rendered-output and artefact dispatch, exact default diagnostic multiset and structured reason/site matching. Existing `assert_ast_diagnostic` checks the first diagnosed error, not multiplicity; no claim of exact multiplicity from that helper alone.

## Limitations

Read-only inspection and retained evidence. No integrated or release qualification, typed helper publication, folded maps, general signature readiness, other grammar or system-wide Phase 6 review.
