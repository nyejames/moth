# AUD-0131: Ordinary template staging - diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.required_template_calls` - Phase 5 delta: mandatory operands, ordinary staging, selected replay, typed numeric and runtime handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `4929e206f6..bf0e29db3f` on `feature/wiring-official-handoff`. 2,269 scoped Rust tests passed, 467 CLI inputs (218 valid, 249 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy` and docs check and release build (95 files). Integrated qualification not run.

## What was inspected

Reviewed 4929e206f6..bf0e29db3f, reusing AUD-0124 unchanged coverage. Read requested diff and relevant contexts under `src/compiler_frontend/ast/`: `ast_nodes`, `numeric_construction`, `const_values/{binding,resolver,const_execution/rewrite}`, `expressions/{eval_expression/evaluator,function_calls,parse_expression,parse_expression_templates}`, `field_access/{parse_chain,receiver_calls/source_methods}`, `module_ast/{scope_context,emission/emitter,environment/{constant_resolution,function_signatures}}`, `statements/{collections,declarations,functions,loop_headers,never_call,numeric_body_completion,tests/{loop_parsing_tests,never_call_tests}}`, `templates/{create_template_node,template_body_parser,template_head_parser/{head_parser,child_decorators,core_directives,directive_args},template_slots/runtime_plan/sources,tests/{ordered_construction_tests,template_tests},tir/{capacity_proof,expression_constness,expression_overlays,fold/reducer,handoff_materialization,mod,numeric_intake,preparation,public_const_rebuild,slot_composition/{head_receiver,helpers},summary,view,tests/{fold_view_tests,hir_handoff_tests,preparation_tests,wrapper_context_fold_tests}}}`, `tests/numeric_construction_tests` (all `.rs`); `compiler_messages/{diagnostics/{families/{choices_control_flow,calls_data},reason_keys,reasons},render/templates}.rs`; both changed integration cases’ inputs and expectations.

## Authorities read

`AGENTS.md`, audit guide, Diagnostics checklist and recording rules. AGENTS, review skill, audit guide/kind indices/Diagnostics/report template, audit-log, open findings, AUD-0124, bug queue, roadmap, syntax Phase 5/exit, post-syntax Tasks 1–2, progress, compiler overview/invariants/diagnostics and routed Stage 4 sections, data-layout spans/drafts/failure lanes, build invariants/budgets, B11/B19–26, S10, cheatsheet, language overview and routed template, constant, call/default, loop, map and fixed-capacity clauses; relevant style/testing/validation sections.

## Existing findings and active plans checked

Syntax migration Phase 5, [AUD-0124](../closed_audits/AUD-0124-template-completion-diagnostics.md), the coverage log and bug queue. Prior coverage through `4929e206f6` stands outside this delta. The local-initializer and mandatory operand restrictions remain separate until post-syntax preparation.

## Findings

### AUD-0131-F01: Prefer the mandatory directive reason inside local constants

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

`expressions/function_calls.rs:743–746`. Inside a const function, `items #String = [$before label():[:z]]` with `label #{-> String: return "K"}` sets both flags. The validator chooses `ConstCallInConstBodyLocal` first. Its suggestion to remove `#` leaves the mandatory directive illegal. `statements/declarations.rs:739–751` marks the local initializer without retaining declaration calls inside a const body. `module_ast/scope_context.rs:745–755,1403,1413–1418,1476` preserves that flag and adds the required-declaration policy for the directive. `templates/template_head_parser/{child_decorators.rs:317,core_directives.rs:519,directive_args.rs:168–187}` forwards that context. `compiler_messages/render/templates.rs:240–249,354–362,407–422` selects guidance solely by reason. This is a static trace, not an independently executed probe. The saved ordinary counterpart `p55-79c5141073/body_free_early_before/@entry.moth` passed in `body0.tsv`; `result9.tsv:112` now rejects it with MOTH-RULE-0053 at 2:35.

#### Counter-explanation tested

Both restrictions apply, and moving the entire constant outside the function may work. However, the alternative explicitly offered by the local reason no longer works for a mandatory directive. The defect is disproved by showing that the nested directive clears the local flag, that another reason supersedes this draft, or that the ordinary-local rewrite succeeds. The inspected paths establish the opposite.

#### Violated contract or cost

The source refusal is correct but offers an invalid repair.

#### Root owner

`ast/expressions/function_calls.rs::validate_const_call_arguments`.

#### Suggested correction

Prefer the mandatory directive reason in the overlapping context.

#### Fix scope and preserved invariants

Keep the local reason for direct calls, the callee span, one refusal and interpreted-call support.

#### Required validation

Add nested `$slot`, `$before` and `$after`, ordinary and local constant, free and method variants. Check reason, callee span, multiplicity and guidance. Literal and completed operands pass.

#### Linked findings

None.

## Triage

Accepted against `bf0e29db3f`. Reproduced in all twelve explicit-local cases: removing `#` still rejects the same free or method call in each directive. Prefer the specific mandatory reason only in the overlap.

## Resolution

Accepted, fixed and independently checked against `9561ad5789`. Twenty-four overlapping cases point once at the callee with the directive reason. Removing `#` is no longer suggested there. Direct local calls retain the local reason and the literal and completed-value controls pass. Independent verification of the declaration and consumer witnesses included 102 serial CLI replays: 28 accepted, 74 expected single source refusals.

Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## Checked and clean

- AUD-0124-F01 remains fixed. Static proof and selected fold use `TirView::receiver_span`; independent nested values reset attribution. `result9.tsv:103–106,115–120` reports one MOTH-SYNTAX-0016, 3 > 2, at direct 3:15/5:15, forwarded 5:16/7:16, guard 4:16/6:16 and independent inner I32/Char 4:24/6:24 and 4:23/6:23. Tests distinguish fitting applications and assert one-byte opening spans.
- New directive reason has unit 30, stable key, typed operation and explicit rendering. Earlier/later free and method witnesses consistently name `label`; ordinary/interpreted controls pass. Existing local and module-opener identities remain 28/29. The nonconstant-argument constructor preserves the available previous-declaration label. Terse receipts do not independently establish rendered related labels.
- Mandatory prerequisites precede argument execution; named, receiver, Never/catch, numeric and first-entry controls preserve authored first failure. `extra9.tsv` catch/flip and loop-order/flip alternate overflow at 2:44 and divide at 1:33, shifted two lines with methods. Skipped validation retains conditional-loop, argument, cast and typed-element diagnostics. Selected zero steps report MOTH-SYNTAX-0029 at their authored expressions, including numeric 6:30/8:30. Staged text keys retain MOTH-SYNTAX-0033 at 5:33/7:33; named-reference asymmetry remains the recorded Phase 7.3 exclusion.
- `emit7.tsv` false-call assertions and `extra8.tsv` nested text/ordered omission panics are superseded by passing gate-9 counterparts. The occurrence fact is published only by the immediate ordinary interpolation consumer, not during the borrowed declaration fold. No new operational or compiler-bug channel found for these inputs.

## Limitations

`p56-f5b9288c1f/{delta-audit.md,ledger.md,commands.log,result9.tsv,extra8.tsv,extra9.tsv,keys9.tsv,emit7.tsv,test_{map_staged,map_text,zero_numeric,numeric_selected}_plain/@entry.moth}` and preceding body controls above. Gate 9 records 2,269 filtered Rust passes, 467 CLI inputs (218 valid/249 source refusals), 21 HTML and two HTML-Wasm outcomes, formatting, Clippy, docs check and release build. No independent execution or integrated qualification; no general readiness, portable publication, whole-map or unrelated backend audit. No separate out-of-kind lead.
