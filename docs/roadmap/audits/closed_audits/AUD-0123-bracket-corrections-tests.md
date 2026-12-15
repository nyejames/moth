# AUD-0123: Immediate bracket corrections - tests

- State: `complete`
- Kind: `Tests`
- Area: `frontend.ast.immediate_bracket_operands` - Phase 4 exit refresh of changed evidence only
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `9c94d074e4..1352790f7a` on `feature/wiring-official-handoff`. 902 filtered Rust tests, four HTML selections, formatting and Clippy passed. Prior Phase 4 evidence remains applicable outside this correction.

## What was inspected

Under `src/compiler_frontend/`: `ast/expressions/{call_arguments,parse_expression,parse_expression_dispatch,function_calls}.rs`, `ast/{cursor,statements/collections}.rs`, `tokenizer/{storage,lexer}.rs`, `utilities/token_scan.rs`, `compiler_messages/diagnostics/{families/token_lexical,labels,compaction}.rs`, `compiler_messages/render/context.rs`, `tests/parse_support.rs`, `ast/expressions/tests/function_call_tests.rs`, `ast/statements/tests/collections_tests.rs`, `ast/tests/parser_error_recovery_tests.rs`, `headers/tests/parse_file_headers_closer_label_tests.rs` and `utilities/tests/token_scan_tests.rs`. `tests/cases/manifest.toml` and `input/@entry.moth` and `expect.toml` under `aggregate_parameter_projection_receivers_runtime` and `constant_local_mutated_text_head_rejected`. Context: the integration test runner’s selection, execution and rendered-output assertions, `fixed_width_aggregate_byte_runtime` and the original registration.

## Authorities read

Audit guide and Tests checklist, `AGENTS.md`, style, testing and validation routes. Surface S10, unified bracket B2-3, B17-18, B25 and B33, compiler Stage 4 and source and diagnostic ownership in the data-layout design. Canonical collections, calls, numeric, constant and template references.

## Existing findings and active plans checked

Phase 4 and Slice review, bug queue, coverage ledger, open findings, AUD-0115, AUD-0117, AUD-0118 and AUD-0120. Other changes remain covered by their original reports.

## Findings

### AUD-0123-F01: Exercise a line break after the access marker

- State: `closed`
- Kind: `Tests`

#### Evidence

The marker row in `runtime_bracket_owns_its_operand_delimiter_error` uses `f(~]`. `call_arguments.rs` now consumes newlines after `~` before checking for a missing value. Removing that skip would leave all permanent marker rows green.

#### Counter-explanation tested

The later-closer row crosses a newline in a bounded item, not in a direct call prefix. `v = [1 = f(~` followed by an indented `]` currently reports 3:5 and correctly labels 2:11 in the CLI.

#### Violated contract or cost

A real malformed multiline call could bypass the owner without being detected.

#### Root owner

`ast/statements/tests/collections_tests.rs` marker row.

#### Suggested correction

Move its `]` to the next line. Keep typed token, multiplicity, exact spans and opener role.

#### Fix scope and preserved invariants

Keep ordinary receiver ownership, stable diagnostic codes and all existing distinct controls. Limit changes to the named owner and affected tests.

#### Required validation

Run the delimiter table and independently compare the direct multiline and same-line CLI inputs.

#### Linked findings

None.

## Triage, correction and verification

Accepted after the test audit. The marker row now breaks the line before `]`, exercising the newline skip and the same direct missing-value branch. A separate verifier traced lexer, cursor and call parser and replayed the same-line and multiline sources. Both gave exactly one `MOTH-SYNTAX-0002`, at 2:13 and 3:5 respectively, with the opener at 2:11. Both focused Rust tests and `just fmt-check` passed.

## Checked and clean

AUD-0117-F01 and AUD-0118-F01 now cover both the bounded prescan and the direct argument path. Map values, unlike items and keys, reach the call owner. The direct rows check one typed token, exact locations and either the unclosed role or no label. The later closer and nested errors have independent controls. AUD-0118-F02 now requires `1=255/2=1/1=0/1=0/2=0` from actual `get` projections. The older comparison case instead casts its input. Both test-owner notes in AUD-0120-F01 describe the relevant harnesses and locate the actual integration consumer.

## Limitations

Independent static refresh plus saved gate evidence; a separate verifier executed the HTML case. Historical inventories are not current suite evidence.
