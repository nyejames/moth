# AUD-0124: Local template call completion - diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.required_template_calls` - scheduled declaration operands, local template selection, replay and effective handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `2fb443b62f..4929e206f6` on `feature/wiring-official-handoff`. The latest correction passed 1,256 filtered Rust tests, 76 paired CLI inputs, ten HTML and one HTML-Wasm outcomes, formatting, Clippy and documentation gates. No integrated qualification.

## What was inspected

Under `src/compiler_frontend/ast/`: `directive_wait.rs`, `fixed_capacity.rs`, `numeric_construction.rs`; `const_eval/mod.rs`; `const_values/{binding,resolver,required_calls,store,const_execution/rewrite}.rs`; `expressions/{call_arguments,error,function_calls,parse_expression,parse_expression_dispatch,parse_expression_templates}.rs`; `field_access/{parse_chain,receiver_calls/source_methods}.rs`; `module_ast/{scope_context,emission/emitter,environment/{builder,const_declaration_schedule,constant_resolution,function_signatures,type_resolution},finalization/normalize_ast}.rs`; `statements/{collections,declarations,loop_headers,numeric_body_completion}.rs`; `templates/{create_template_node,error,template_body_parser,template_head_parser/{child_decorators,control_flow_suffix,core_directives,directive_args,head_parser},tir/{capacity_proof,expression_constness,handoff_materialization,numeric_intake,preparation,public_const_rebuild,fold/reducer,slot_composition/head_receiver},tests/ordered_construction_tests}.rs`. Under `src/compiler_frontend/compiler_messages/`: `diagnostics/{families/{choices_control_flow,calls_data,project_config},reason_keys,reasons}.rs`, `render/{mod,payload,templates}.rs`. Changed `tests/cases/manifest.toml`, inputs and expectations for `const_function_does_not_fold_runtime_templates_success`, `const_function_nested_template_call_success`, `const_receiver_template_sites`, `template_hidden_slot_capture_export_rejected`; nearby expectations `template_const_if_inactive_runtime_branch_rejected`, `const_receiver_initializer_cycle`.

## Authorities read

Audit guide, Diagnostics checklist, `AGENTS.md` and applicable style, testing and validation routes. `AGENTS.md`; `docs/{compiler-design-overview,compiler-data-layout-design,build-system-design,unified-bracket-construction-design,moth-surface-syntax-design,bug-reports}.md`; `docs/roadmap/{audit-guide,audit-kinds/{README,diagnostics},audits/README,audit-log,open-audit-findings,roadmap,plans/{moth-new-syntax-implementation-plan,frontend-preparation-after-syntax-plan,const-functions-evaluation-foundation-and-semantics-plan}}.md`; prior diagnostics AUD-0100/0107/0115/0122. `docs/developer-docs/{language/overview,style-guide/{style-guide,testing,validation}}.mtf`; `docs/docs/progress/@entry.moth`, cheatsheet, canonical templates, constants, functions/defaults/calls, value-producing if and conditional/collection/range loop references.

## Existing findings and active plans checked

Syntax migration Phase 5 and its exit criteria, post-syntax frontend preparation, bug queue, progress, coverage log and open reports. Prior diagnostics AUD-0100, AUD-0107, AUD-0115 and AUD-0122. No duplicate found.

## Findings

Triage after `79c5141073`: accepted all findings in this report. The fitting and overflowing fills share a declaration. Attribute both selected and static proofs to the application, including transparent guard and independent nested-value transitions.

### AUD-0124-F01: Attribute selected fixed-capacity failure to the application

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

The new selected-membership proof reports an overflowing wrapper application at the valid wrapper definition, without identifying the application that supplied the excess elements. `target/debug/moth check <probe> --terse`, saved `p53-3e102096ba/near14.tsv` and `fwd13_items_call_plain-near14.log`: `prefix` returns `[9]`, `pair` returns `[1,2]`, `frame #[2 I32] = [:[$slot]]`, `relay #[5 I32] = [frame:[prefix()][$slot]]`, `out #[5 I32] = [relay:[pair()]]`. The only diagnostic is `MOTH-SYNTAX-0016` at **3:18**, “Collection construction has an upper bound of 3 elements, exceeding fixed capacity 2.” That is the opening bracket of `frame`, not the failing application on line 5. The method twin reports 5:18 instead of line 7. Replacing only `pair()` with `prefix()` passes. Direct `grow12_char_call_plain` similarly points to 2:19 rather than the application on line 3. No related labels or guidance are produced.

#### Counter-explanation tested

The declaration establishes the capacity and is useful related context, but is valid independently and shared by fitting and overflowing applications. It cannot identify which invocation needs attention. The older literal path exhibits similar attribution; the new selected-call proof independently introduces this behavior for cases previously accepted (`forward13.tsv`, `near12.tsv`). A report identifying the failing application or fill would disprove the finding.

#### Violated contract or cost

A valid shared declaration does not identify which fill must change.

#### Root owner

`ast/templates/tir/{fold/reducer.rs:1333–1342,1692–1695,public_const_rebuild.rs:372–404,capacity_proof.rs:328–345}`. The proof uses the child definition before receiver attribution.

#### Suggested correction

Carry the application or fill witness through the direct proof and projected fixed groups. Use the failing site as primary, keeping capacity context where useful.

#### Fix scope and preserved invariants

Preserve MOTH-SYNTAX-0016, `invalid_collection_type.initializer_exceeds_fixed_capacity`, exact bounds, selected order, single execution and declaration-only failure sites.

#### Required validation

Direct and forwarded I32 and Char twins, both schedules. Two applications with only the second overflowing. Assert primary, multiplicity and any related role.

#### Linked findings

None.

## Resolution

Fixed at `f5b9288c1f` after acceptance at `79c5141073`. Static and selected capacity diagnostics moved to the receiver. Ten paired direct, forwarded, guard and nested witnesses retain the same 3 > 2 proof and one MOTH-SYNTAX-0016; fitting and exact opening spans have regression coverage.

Independent verification compared the original evidence with the corrected owners, consumers and assertions. The projection review traced saved diagnostics and test receipts; the declaration review also replayed 96 CLI inputs (49 valid, 47 expected rejections). The scoped gate passed 1,261 Rust tests, 134 CLI probes, 14 HTML and one HTML-Wasm outcomes, formatting, Clippy and both documentation commands. This closes the findings, not the subsequent ordinary-expression staging work or integrated validation.

## Checked and clean

- The two new `MOTH-RULE-0053` reasons have explicit unit codes 28/29, stable keys, typed operation names, matching renderer branches and supported suggestions. Immediate and numeric-retained free and receiver calls use the shared validator. Saved `selection probes: result3.tsv`: early/late method local refusals name `number` at 4:28/3:28; parameter references instead identify `x` at 4:25/3:25. Ordinary local and interpreted controls pass.
- The module `#` refusal precedes value-block descent. `exit probes: values1.tsv` previously showed infrastructure on method invalid-arm controls; `result4.tsv` now reports one opener error at 2:15/4:15 for invalid arms and conditions, 3:8/5:8 for inferred matches. Ordinary and interpreted matches pass. The Rust assertion checks the exact two-byte `if`.
- `d_control7.tsv` versus `post14.tsv`: earlier infrastructure failures become successful forward and independent waits, one `MOTH-RULE-0033` at 2:1 for `d_cycle`, and one divide-by-zero at 3:39 for bad forward defaults, including unknown-key competition. The scheduler stops on failed prerequisites and labels cycle participants; no consumer cascade. General fact/occurrence-level cycle witnesses remain assigned to post-syntax Task 1.
- `select14.tsv`, `consumers14.tsv`, `edges14.tsv` and selection `result3.tsv` preserve inactive type/self/forward errors, mandatory default priority, reversed divide/overflow order, hidden consumed values and guard-only laziness. Runtime `result3.tsv` distinguishes selected and dynamic failures from skipped empty, false and pending numeric controls; zero-step remains a source error.
- Exit `elig3.tsv` versus `result4.tsv` and `consumer4.tsv`: previously erased invalid loops now report `MOTH-SYNTAX-0022` at `true`, including 4:72/6:72 guard twins and 6:51/8:51 method-argument twins. `echo_typed` reports expected I32/found Bool at 3:59/5:59. All 38 final pairs agree after offsets: 22 successes, 54 source rejections, no infrastructure. Hidden project capture retains `MOTH-RULE-0086`, `client/@mod.moth:8:1`, with both backend contracts.

## Limitations

Read-only inspection and retained evidence. No integrated or release qualification, typed helper publication, folded maps, general signature readiness, other grammar or system-wide Phase 6 review.
