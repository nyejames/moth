# AUD-0120: Immediate bracket operands - comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.ast.immediate_bracket_operands` - ordinary concrete receivers, grouped bases and bracket-local diagnostics through their immediate consumers and controls
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ecff322e4..05aa643c60` on `feature/wiring-official-handoff`. 1,388 filtered Rust tests, 21 HTML and three HTML-Wasm selections, formatting, Clippy and documentation gates passed. Not integration or release qualification.

## What was inspected

Under `src/compiler_frontend/`: `ast/expressions/{call_arguments,parse_expression,parse_expression_dispatch,parse_expression_input,parse_expression_places}.rs`, `ast/field_access/{parse_chain,retained_postfix}.rs`, `ast/statements/{body_symbol,collections}.rs`, `utilities/token_scan.rs` and `compiler_messages/diagnostics/families/token_lexical.rs`. `ast/expressions/tests/function_call_tests.rs`, `ast/statements/tests/collections_tests.rs`, `ast/tests/parser_error_recovery_tests.rs`, `headers/tests/parse_file_headers_closer_label_tests.rs` and `utilities/tests/token_scan_tests.rs`. Context: module headers in `ast/mod.rs`, `ast/field_access/mod.rs`, `utilities/mod.rs`, `compiler_messages/diagnostics/families/mod.rs`, `ast/expressions/parse_expression_literals.rs` and `ast/cursor.rs`.

## Authorities read

Audit guide and Comments checklist, `AGENTS.md`, style guide, testing and validation routes. Surface S10, unified bracket B2-3, B17-18, B25 and B33, compiler Stage 4 and source and diagnostic ownership in the data-layout design.

## Existing findings and active plans checked

The approved syntax migration plan through Phase 4, `docs/bug-reports.md`, `audit-log.md`, `open-audit-findings.md` and `completed_audits_log.md`. The earlier structural and construction coverage does not verify this receiver path. Named-key comparison and ordinary folded maps remain in Phase 7. AUD-0098 and AUD-0105 addressed other invariants.

## Findings

### AUD-0120-F01: State the diagnostic test boundaries

- State: `closed`
- Kind: `Comments`

#### Evidence

`utilities/tests/token_scan_tests.rs:1` starts with imports. `ast/expressions/tests/function_call_tests.rs:6` directs whole-source rejection coverage exclusively to `tests/cases/function_call_*`. The new tests use whole source to isolate the precise untyped operand span and the executable control is `aggregate_parameter_projection_receivers_runtime`.

#### Counter-explanation tested

The production scanner header describes shared mechanics, not why the test fabricates token ranges. The call-test header correctly distinguishes internal assertions from end-to-end behaviour, but its directory pattern no longer identifies the actual integration owner.

#### Violated contract or cost

The style guide requires a concise header on handwritten Rust files. A reader following the existing pattern would miss the permanent receiver control.

#### Root owner

The two test module headers.

#### Suggested correction

Explain which scanner facts are tested without parsing. Identify what the Rust call tests observe that a rendered case cannot, without tying all integration coverage to a filename prefix.

#### Fix scope and preserved invariants

Header comments only. Preserve all sources, assertions and diagnostic identities.

#### Required validation

Independent comparison against both harnesses, then formatting and the same focused tests.

#### Linked findings

None.

## Triage, correction and verification

Accepted both test-owner notes. `1352790f7a` removed the misleading path restriction and documented synthetic token coverage. AUD-0123 checked both headers against their harness and registered consumer. Formatting and the focused Rust gate passed.

## Checked and clean

The dispatch note specifies why markers alone may precede the literal. The retained member input, eager close and suffix-only completion comments distinguish result expectations from receiver access. The scanner's nested example distinguishes trapped groups from a stray closer. Keeping the call, compiler diagnostic and header roles separate agrees with their callers.

## Limitations

Local intent in the changed paths, not a general audit of the containing modules.
