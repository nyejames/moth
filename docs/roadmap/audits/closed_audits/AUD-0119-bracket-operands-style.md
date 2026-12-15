# AUD-0119: Immediate bracket operands - style

- State: `complete`
- Kind: `Style`
- Area: `frontend.ast.immediate_bracket_operands` - ordinary concrete receivers, grouped bases and bracket-local diagnostics through their immediate consumers and controls
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ecff322e4..05aa643c60` on `feature/wiring-official-handoff`. 1,388 filtered Rust tests, 21 HTML and three HTML-Wasm selections, formatting, Clippy and documentation gates passed. Not integration or release qualification.

## What was inspected

Under `src/compiler_frontend/`: `ast/expressions/{call_arguments,parse_expression,parse_expression_dispatch,parse_expression_input,parse_expression_places}.rs`, `ast/field_access/{parse_chain,retained_postfix}.rs`, `ast/statements/{body_symbol,collections}.rs`, `utilities/token_scan.rs` and `compiler_messages/diagnostics/families/token_lexical.rs`. `ast/expressions/tests/function_call_tests.rs`, `ast/statements/tests/collections_tests.rs`, `ast/tests/parser_error_recovery_tests.rs`, `headers/tests/parse_file_headers_closer_label_tests.rs` and `utilities/tests/token_scan_tests.rs`. Context: module declarations in `ast/mod.rs`, `ast/field_access/mod.rs`, `ast/templates/tir/mod.rs`, `utilities/mod.rs` and `compiler_messages/diagnostics/families/mod.rs`, plus `ast/cursor.rs` and the two Phase 4 source fixtures.

## Authorities read

Audit guide and Style checklist, `AGENTS.md`, style guide, testing and validation routes. Surface S10, unified bracket B2-3, B17-18, B25 and B33, compiler Stage 4 and source and diagnostic ownership in the data-layout design.

## Existing findings and active plans checked

The approved syntax migration plan through Phase 4, `docs/bug-reports.md`, `audit-log.md`, `open-audit-findings.md` and `completed_audits_log.md`. The earlier structural and construction coverage does not verify this receiver path. Named-key comparison and ordinary folded maps remain in Phase 7. Checked the prior Phase 3 style closeout AUD-0111. Its HIR capture issues have different owners.

## Findings

None.

## Checked and clean

The normal path separates the expected construction type from cast and numeric evidence. Group markers and the closing-position guard make unsupported suboperands fall back to inference. The retained input keeps access and value mode together. Statement, place and chain callers no longer fabricate a result expectation. A separate parser for empty literals or a new receiver context would add ownership without expressing another state.

The failure path keeps the token family, compact role and owning delimiter separate. The opener scan is local to one view and reports a token, not a parser decision. Its stacks use one coordinate domain. The fixture harness gives the interner its actual environment. The owned result tuple contains distinct types and has only two full destructuring consumers, so replacing it with another fixture hierarchy is not justified.

## Limitations

Reviewed changed responsibilities and their immediate callers, not the organisation of every pre-existing expression or template parser branch.
