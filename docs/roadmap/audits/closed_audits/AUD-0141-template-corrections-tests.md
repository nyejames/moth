# AUD-0141: Template corrections - tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.required_template_calls` - ordinary staging corrections and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `bf0e29db3f..9561ad5789` on `feature/wiring-official-handoff`. Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

All 20 changed Rust paths under `src/compiler_frontend/ast/`: `const_values/const_execution/rewrite.rs`, `expressions/function_calls.rs`, `expressions/parse_expression_templates.rs`, `expressions/tests/function_call_tests.rs`, `field_access/parse_chain.rs`, `statements/body_dispatch.rs`, `statements/collections.rs`, `statements/loop_headers.rs`, `statements/never_call.rs`, `statements/numeric_body_completion.rs`, `statements/tests/declaration_tests.rs`, `statements/tests/loop_parsing_tests.rs`, `templates/create_template_node.rs`, `templates/tests/create_template_node/mod.rs`, `templates/tests/create_template_node/parser_tir_tests.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/preparation.rs`, `templates/tir/public_const_rebuild.rs`, `numeric_construction.rs`.

`tests/cases/const_function_does_not_fold_runtime_templates_success/{input/@entry.moth,expect.toml}`. `src/compiler_frontend/tests/parse_support.rs`, `tests/cases/manifest.toml`; packet `rust2.log`, `verify2.log`, changed-case gate receipt, selected `result2.tsv`/`extra2.tsv` rows and `test_queue_{first_unknown_method,first_wide_plain,mixed_4_plain,all_4_method}/@entry.moth`.

## Authorities read

`AGENTS.md`, audit guide, Tests checklist and recording instructions. Style, testing and validation routes, compiler overview (Stage 4), data layout, B11 and B19–26, S10, progress, cheatsheet and applicable canonical templates, calls, constants and loops.

## Existing findings and active plans checked

[Prior AUD-0134](../closed_audits/AUD-0134-template-staging-tests.md), open findings, audit log and bug queue. Syntax Phase 5 and exit criteria; post-syntax preparation stays separate. Phase 5 ordinary staging corrections and direct consumers. The coverage through `bf0e29db3f` stands outside this delta.

## Findings

None.

## Checked and clean

- **F01:** Competing failures distinguish free calls, methods, receiver-first acquisition and deferred numeric arguments. Three entered calls and exact HTML `123` independently protect evaluation count and restored parameter positions.
- **F02:** Hidden and live-hidden sources retain division failures. Reversing authored fills reverses the first failure despite unchanged wrapper order. Successful hidden capture yields exactly `X` with one entry.
- **F03:** Non-emitting entered bodies and owning guard loops still execute required work. Zero-trip and entirely guard-only inserts retain zero-entry controls.
- **F04:** Both named and positional applications assert `33` or two `Char('3')` values, two entries and the adjacent 21/22 capacity boundary with receiver attribution.
- **F05:** Ordered grouped omission versus selected empty asserts `[7,2]` versus `[7,7,2]`, each with two entries. CLI acceptance alone was not counted as result coverage.

**Other checked-clean evidence:** Compared witness0/1/2 across both schedules. The catch regression asserts the authored standalone-template diagnostic rather than infrastructure failure. Widened signed zeros reject at the step while nonzero and dynamic controls succeed. Growable-root tests separate fitting, omitted and selected-overflow children. Directive overlap retains exact reason, site and multiplicity. Independent queue controls reverse unproven versus oversized receivers around a retired selected root; the first diagnostic follows authored order under both schedules. Mixed/all-retired growth receipts support correctness, not throughput claims.

## Limitations

Read-only delta inspection and retained validation evidence. No new execution, timing claim, global Phase 6 simplification, map or typed-helper publication or integrated qualification. No inventory regeneration or broader test split.
