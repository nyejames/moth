# AUD-0122: Immediate bracket corrections - diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.immediate_bracket_operands` - Phase 4 exit refresh of changed evidence only
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `9c94d074e4..1352790f7a` on `feature/wiring-official-handoff`. 902 filtered Rust tests, four HTML selections, formatting and Clippy passed. Prior Phase 4 evidence remains applicable outside this correction.

## What was inspected

Under `src/compiler_frontend/`: `ast/expressions/{call_arguments,parse_expression,parse_expression_dispatch,function_calls}.rs`, `ast/{cursor,statements/collections}.rs`, `tokenizer/{storage,lexer}.rs`, `utilities/token_scan.rs`, `compiler_messages/diagnostics/{families/token_lexical,labels,compaction}.rs`, `compiler_messages/render/context.rs`, `tests/parse_support.rs`, `ast/expressions/tests/function_call_tests.rs`, `ast/statements/tests/collections_tests.rs`, `ast/tests/parser_error_recovery_tests.rs`, `headers/tests/parse_file_headers_closer_label_tests.rs` and `utilities/tests/token_scan_tests.rs`. `tests/cases/manifest.toml` and `input/@entry.moth` and `expect.toml` under `aggregate_parameter_projection_receivers_runtime` and `constant_local_mutated_text_head_rejected`. Context: `compiler_messages/diagnostics/facts.rs`, `ast/expressions/{struct_instance,error}.rs`, `ast/field_access/retained_postfix.rs` and header capture.

## Authorities read

Audit guide and Diagnostics checklist, `AGENTS.md`, style, testing and validation routes. Surface S10, unified bracket B2-3, B17-18, B25 and B33, compiler Stage 4 and source and diagnostic ownership in the data-layout design. Canonical collections, calls, numeric, constant and template references.

## Existing findings and active plans checked

Phase 4 and Slice review, bug queue, coverage ledger, open findings, AUD-0115, AUD-0117, AUD-0118 and AUD-0120. Other changes remain covered by their original reports.

## Findings

None.

## Checked and clean

A different verifier ran `target/debug/moth check <project>` serially on 15 controls. For `v = [([(1]]` the outer `]` at 1:11 labels 1:6, not the child 1:8. Three unmatched closers lost their false unclosed-call labels. Empty, completed, post-comma, named and mutable arguments in map values retained their shared 2:11 opener. Two balanced controls passed. The standalone closer labelled only 1:5. EOF expected `)` and labelled 1:6. Two failing bodies retained their own opener and a later independent name error. All 13 failures were source errors. The selected aggregate HTML case independently passed 1/1.

`DelimiterBoundary` excludes trapped groups only for an actual window end. The call uses the retained canonical pair table on error, not a second tokenizer or a second stored index. Its parser-coordinate opener remains distinct from the canonical closer. Typed token, secondary role, remap and durable rendering agree. No prior unconditional label path survives. This verifies all three AUD-0115 corrections.

## Limitations

Diagnostics delta only. No new integration, target or full-suite run.
