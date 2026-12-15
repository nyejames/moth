# AUD-0116: Immediate bracket operands - performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.ast.immediate_bracket_operands` - ordinary concrete receivers, grouped bases and bracket-local diagnostics through their immediate consumers and controls
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ecff322e4..05aa643c60` on `feature/wiring-official-handoff`. 1,388 filtered Rust tests, 21 HTML and three HTML-Wasm selections, formatting, Clippy and documentation gates passed. Not integration or release qualification.

## What was inspected

Under `src/compiler_frontend/`: `ast/expressions/{call_arguments,parse_expression,parse_expression_dispatch,parse_expression_input,parse_expression_places}.rs`, `ast/field_access/{parse_chain,retained_postfix}.rs`, `ast/statements/{body_symbol,collections}.rs`, `utilities/token_scan.rs` and `compiler_messages/diagnostics/families/token_lexical.rs`. Context: `ast/cursor.rs`, `tokenizer/cursor.rs`, `ast/expressions/parse_expression_literals.rs`, `ast/statements/match_arm_boundaries.rs`, `ast/templates/tir/store{.rs,/slot_plans.rs}`, `ast/expressions/tests/function_call_tests.rs` and the `optional_present_defaults` and `aggregate_parameter_projection_receivers_runtime` inputs and outputs.

## Authorities read

Audit guide and Performance checklist, `AGENTS.md`, style guide, testing and validation routes. Surface S10, unified bracket B2-3, B17-18, B25 and B33, compiler Stage 4 and source and diagnostic ownership in the data-layout design. `benchmarks/README.md` and non-recording `justfile` entries.

## Existing findings and active plans checked

The approved syntax migration plan through Phase 4, `docs/bug-reports.md`, `audit-log.md`, `open-audit-findings.md` and `completed_audits_log.md`. The earlier structural and construction coverage does not verify this receiver path. Named-key comparison and ordinary folded maps remain in Phase 7. Compared AUD-0094 and AUD-0101. Earlier runtime slot and borrow measurements do not measure this parser path.

## Findings

None.

## Checked and clean

Question: does a concrete parameter force a template walk, another slot router or extra retained receiver state? The parser reuses the retained closer and selected parameter. The ordinary path reaches the collection or map builder without template construction. `cargo test --locked -p moth --lib flat_bracket_arguments_do_not_allocate_template_nodes_or_slot_plans` (included in the filtered gate) checks actual types, zero nodes and the first available slot-plan ID after both empty and populated arguments. Empty calls return before the parameter-name map and occupancy vector. Retained member access no longer carries a result expectation into the base.

The earlier absence of labels is not a valid cheaper alternative. The bounded expression scan reconstructs unmatched groups only on error. Its indexed reads can cross segments, but the normal window still advances a live cursor. The three transient group stacks replace three stacks and a later kind selection on EOF. The opener and closer are not copied into successful expressions.

Matched smoke controls: same Darwin arm64 host, Rust 1.99.0, all five job limits one, dev `target/debug/moth check <project> --terse` on identical typed empty-map binding and return projects. Both succeeded before and after receiver delivery. The initial CLI samples were 23.93 and 24.23 ms and the 4.2 samples were 23.48 and 23.44 ms. These are single command observations, not stage timings or evidence of improvement. Formerly failing arguments perform additional necessary validation and are not timing comparators.

## Limitations

Structural review and fixed-input smoke evidence only. No throughput, scaling, resident memory or total allocation claim. No full benchmark, release build or parallel workload. The allocation assertion inspects the AST store, not system allocator calls.
