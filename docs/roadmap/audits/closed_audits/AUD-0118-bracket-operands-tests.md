# AUD-0118: Immediate bracket operands - tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.immediate_bracket_operands` - ordinary concrete receivers, grouped bases and bracket-local diagnostics through their immediate consumers and controls
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ecff322e4..05aa643c60` on `feature/wiring-official-handoff`. 1,388 filtered Rust tests, 21 HTML and three HTML-Wasm selections, formatting, Clippy and documentation gates passed. Not integration or release qualification.

## What was inspected

Under `src/compiler_frontend/`: `ast/expressions/{call_arguments,parse_expression,parse_expression_dispatch,parse_expression_input,parse_expression_places}.rs`, `ast/field_access/{parse_chain,retained_postfix}.rs`, `ast/statements/{body_symbol,collections}.rs`, `utilities/token_scan.rs` and `compiler_messages/diagnostics/families/token_lexical.rs`. `ast/expressions/tests/function_call_tests.rs`, `ast/statements/tests/collections_tests.rs`, `ast/tests/parser_error_recovery_tests.rs`, `headers/tests/parse_file_headers_closer_label_tests.rs` and `utilities/tests/token_scan_tests.rs`. `tests/cases/manifest.toml` and `input/@entry.moth` and `expect.toml` under `aggregate_parameter_projection_receivers_runtime` and `constant_local_mutated_text_head_rejected`. Context: `ast/{statements/declarations,statements/tests/declaration_tests,statements/numeric_body_completion,expressions/tests/bounded_expression_tests,templates/tests/ordered_construction_tests,templates/tir/store,templates/tir/store/slot_plans}.rs`, `tests/parse_support.rs`, diagnostic compaction, `src/compiler_tests/integration_test_runner/{runner,execution,assertions/mod,assertions/diagnostics,assertions/rendered_output}.rs`, fixed-width Byte, nested and unreachable map and adjacent constant fixtures. The S19.4 inventory and receipts were compared with the Phase 4 probes and command logs.

## Authorities read

Audit guide and Tests checklist, `AGENTS.md`, style guide, testing and validation routes. Surface S10, unified bracket B2-3, B17-18, B25 and B33, compiler Stage 4 and source and diagnostic ownership in the data-layout design. Canonical collections, casts, options, calls and constants.

## Existing findings and active plans checked

The approved syntax migration plan through Phase 4, `docs/bug-reports.md`, `audit-log.md`, `open-audit-findings.md` and `completed_audits_log.md`. The earlier structural and construction coverage does not verify this receiver path. Named-key comparison and ordinary folded maps remain in Phase 7. Compared AUD-0089, AUD-0096, AUD-0103 and AUD-0110.

## Findings

### AUD-0118-F01: Cover the call-owned bracket diagnostic

- State: `closed`
- Kind: `Tests`

#### Evidence

Both new call-list branches can lose their opener without failing the bounded `~[f…]` controls. The direct `f(]` probe is temporary.

#### Counter-explanation tested

The existing recovery witness uses a bounded child too. A bare stray closer does not establish a real bracket boundary.

#### Violated contract or cost

Coverage does not distinguish a generic separator error from a bracket truncating a call.

#### Root owner

`ast/expressions/call_arguments.rs` and `ast/statements/tests/collections_tests.rs`.

#### Suggested correction

Exercise actual map-value calls before and after an argument, checking the unexpected token and opener role. Contrast a stray close.

#### Fix scope and preserved invariants

Keep ordinary receiver ownership, stable diagnostic codes and all existing distinct controls. Limit changes to the named owner and affected tests.

#### Required validation

Repeat with `target/debug/moth check <project>` and assert code, exact primary and related sites, role, multiplicity and later body recovery in the owning Rust tests.

#### Linked findings

AUD-0117-F01, AUD-0115-F02 and AUD-0115-F03.

### AUD-0118-F02: Observe the fixed Byte payload

- State: `closed`
- Kind: `Tests`

#### Evidence

`read_board` observes the length of `[2 Byte]` but not the element produced by `[255]`.

#### Counter-explanation tested

`fixed_width_aggregate_byte_runtime` casts the original parameter. The folded structural control observes cardinality and type, not the ordinary call payload. The U64 projection already reads its own value.

#### Violated contract or cost

A zero element with the correct length would satisfy the output despite B33 Gate A.

#### Root owner

`tests/cases/aggregate_parameter_projection_receivers_runtime` input and expectation.

#### Suggested correction

Read the first fixed Byte via `get`, convert to U8 and observe 255 in the exact output without sacrificing size or presence assertions.

#### Fix scope and preserved invariants

Keep ordinary receiver ownership, stable diagnostic codes and all existing distinct controls. Limit changes to the named owner and affected tests.

#### Required validation

Run the selected HTML case, including actual JS execution.

#### Linked findings

None.

## Triage, correction and verification

Accepted both gaps. `1352790f7a` uses actual map values for direct diagnostics and reads the first fixed Byte before casting it. AUD-0123 checked the producers and assertions. The AUD-0122 verifier replayed the malformed calls and the exact HTML output including `1=255`.

## Checked and clean

Actual Node output distinguishes named, grouped, projected, binding, return, nested and optional cases. Typed tests observe the real store and exact argument success types, both sibling orders and inadequate evidence. The mutation fixture asserts one specific reason on `text` rather than an earlier syntax error. The old 25+2 selections are historical receipts, not candidate executions. The three candidate Wasm selections mean two fixed-width refusals and one unreachable success.

## Limitations

Static review plus retained execution results. No new integration or release run. No historical honesty report counted as current.
