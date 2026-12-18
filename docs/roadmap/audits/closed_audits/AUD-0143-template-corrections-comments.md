# AUD-0143: Template corrections - comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.ast.required_template_calls` - ordinary staging corrections and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `bf0e29db3f..9561ad5789` on `feature/wiring-official-handoff`. Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

All 20 changed Rust paths under `src/compiler_frontend/ast/`: `const_values/const_execution/rewrite.rs`, `expressions/function_calls.rs`, `expressions/parse_expression_templates.rs`, `expressions/tests/function_call_tests.rs`, `field_access/parse_chain.rs`, `statements/body_dispatch.rs`, `statements/collections.rs`, `statements/loop_headers.rs`, `statements/never_call.rs`, `statements/numeric_body_completion.rs`, `statements/tests/declaration_tests.rs`, `statements/tests/loop_parsing_tests.rs`, `templates/create_template_node.rs`, `templates/tests/create_template_node/mod.rs`, `templates/tests/create_template_node/parser_tir_tests.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/preparation.rs`, `templates/tir/public_const_rebuild.rs`, `numeric_construction.rs`.

`tests/cases/const_function_does_not_fold_runtime_templates_success/{input/@entry.moth,expect.toml}`. Extra source context under `src/compiler_frontend/`: `folded_value.rs`, `ast/{mod,module_ast/scope_context,const_values/{binding,resolver,const_execution/{mod,execute}},expressions/eval_expression/evaluator,templates/{mod,tir/{mod,refs,capacity_proof}}}.rs`. Also inspected packet-local `test_queue_{mixed_4_plain,first_wide_method,first_unknown_method}/@entry.moth` and AUD-0129 closeout.

## Authorities read

`AGENTS.md`, audit guide, Comments checklist and recording instructions. Style, testing and validation routes, compiler overview (Stage 4), data layout, B11 and B19–26, S10, progress, cheatsheet and applicable canonical templates, calls, constants and loops.

## Existing findings and active plans checked

[Prior AUD-0136](../closed_audits/AUD-0136-template-staging-comments.md), open findings, audit log and bug queue. Syntax Phase 5 and exit criteria; post-syntax preparation stays separate. Phase 5 ordinary staging corrections and direct consumers. The coverage through `bf0e29db3f` stands outside this delta.

## Findings

None.

## Checked and clean

- **AUD-0136-F01 resolved.** The rebuild header now distinguishes portable unresolved text slots from donor-local identities and ordered runs. Projection rejects local variants, publishes owned slot records and reconstructs fresh occurrences with their own defaults and wrapper sets.
- **AUD-0136-F02 resolved.** The validation marker now explains both obligations. Executable-aware `Value` preparation checks discarded payload eligibility; known-true conditional loops retain a distinct const-only restriction. The resolver’s conditional second preparation agrees with that distinction.

- The indexed capacity queue explains its separate diagnostic-order and membership responsibilities. Retirement uses the exact pre-overlay reference only after successful selected-tree proof. Growable roots need retirement despite storing no bound. A retirement attempt can miss an unrelated queued view; the comment explains why membership is needed, not that every removal succeeds. Drain filters registration order rather than iterating the hash set. Reversed pending-order witnesses preserve the first authored failure in both schedules.
- Construction comments distinguish immediate same-view preparation reuse from required-mode and post-overlay preparation. Typed replay belongs to expression consumers; standalone placement and entry dispatch consume the parsed root directly.
- Directive precedence, widened signed-zero checks, structural fallback versus inherited overlays, evaluator-owned root folding after provenance and Dec exclusions match their consumers. The arithmetic-prefix comment makes no general claim about nested runtime calls.
- Saved witness transitions support all three correctness corrections and the directive-specific refusal. No new incidental lead.

## Limitations

Read-only delta inspection and retained validation evidence. No new execution, timing claim, global Phase 6 simplification, map or typed-helper publication or integrated qualification.
