# AUD-0117: Immediate bracket operands - redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.ast.immediate_bracket_operands` - ordinary concrete receivers, grouped bases and bracket-local diagnostics through their immediate consumers and controls
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ecff322e4..05aa643c60` on `feature/wiring-official-handoff`. 1,388 filtered Rust tests, 21 HTML and three HTML-Wasm selections, formatting, Clippy and documentation gates passed. Not integration or release qualification.

## What was inspected

Under `src/compiler_frontend/`: `ast/expressions/{call_arguments,parse_expression,parse_expression_dispatch,parse_expression_input,parse_expression_places}.rs`, `ast/field_access/{parse_chain,retained_postfix}.rs`, `ast/statements/{body_symbol,collections}.rs`, `utilities/token_scan.rs` and `compiler_messages/diagnostics/families/token_lexical.rs`. `ast/expressions/tests/function_call_tests.rs`, `ast/statements/tests/collections_tests.rs`, `ast/tests/parser_error_recovery_tests.rs`, `headers/tests/parse_file_headers_closer_label_tests.rs` and `utilities/tests/token_scan_tests.rs`. `tests/cases/manifest.toml` and `input/@entry.moth` and `expect.toml` under `aggregate_parameter_projection_receivers_runtime` and `constant_local_mutated_text_head_rejected`. Context: `ast/{mod,cursor,expressions/function_calls,expressions/struct_instance,expressions/parse_expression_literals,field_access/mod,statements/body_dispatch,statements/match_arm_boundaries,statements/numeric_body_completion,module_ast/emission/emitter,templates/template_body_parser,templates/template_head_parser/head_parser,templates/tir/store,templates/tir/store/slot_plans}.rs`, `headers/{mod,const_fragments,header_dispatch,start_capture}.rs`, `type_coercion/parse_context.rs`, `declaration_syntax/signature_members.rs`, `style_directives/source.rs`, `utilities/mod.rs`, `tests/parse_support.rs`, diagnostic labels and rendering, neighbouring constant and empty collection controls.

## Authorities read

Audit guide and Redundancy checklist, `AGENTS.md`, style guide, testing and validation routes. Surface S10, unified bracket B2-3, B17-18, B25 and B33, compiler Stage 4 and source and diagnostic ownership in the data-layout design. Collection, option, generic, call, literal and template references.

## Existing findings and active plans checked

The approved syntax migration plan through Phase 4, `docs/bug-reports.md`, `audit-log.md`, `open-audit-findings.md` and `completed_audits_log.md`. The earlier structural and construction coverage does not verify this receiver path. Named-key comparison and ordinary folded maps remain in Phase 7. Compared AUD-0017 to AUD-0019, AUD-0095, AUD-0102 and AUD-0109.

## Findings

### AUD-0117-F01: Retarget redundant bounded cases

- State: `closed`
- Kind: `Redundancy`

#### Evidence

`runtime_bracket_owns_its_operand_delimiter_error` adds `(]` and `(1, ]` tails to `~[f`. The item scan sees an unmatched `(` in all three cases before call parsing.

#### Counter-explanation tested

Comma and arguments distinguish call states only after the bounded scan. The later `)` suffix does test a distinct boundary.

#### Violated contract or cost

Repeated frontend work does not cover the direct parser.

#### Root owner

`ast/statements/tests/collections_tests.rs` and `ast/expressions/call_arguments.rs`.

#### Suggested correction

Keep the bounded and later-closer controls. Place new direct cases in map values where `EntryEnd::Value` does not prescan the argument.

#### Fix scope and preserved invariants

Keep ordinary receiver ownership, stable diagnostic codes and all existing distinct controls. Limit changes to the named owner and affected tests.

#### Required validation

Repeat with `target/debug/moth check <project>` and assert code, exact primary and related sites, role, multiplicity and later body recovery in the owning Rust tests.

#### Linked findings

AUD-0118-F01 covers the same gap.

## Triage, correction and verification

Accepted with AUD-0118-F01 as one coverage correction. The redundant bounded tails were replaced in `1352790f7a`. AUD-0123 independently traced the separate value path, intake and separator branches and the surviving bounded controls. AUD-0122 replayed each case.

## Checked and clean

The whole-expression check cannot be replaced by the ordered spread or nested literal predicates. The latter retain incomplete children or route structural positions. Ready and retained member paths have different timing. The result input is gone from all member callers, while handling-only suffixes retain it. The empty call fast path avoids routing, the loop handles trailing commas and the EOF adapter alone distinguishes structural brackets. No competing literal builder or delimiter-kind taxonomy remains.

## Limitations

Static boundary trace and retained gate evidence, not a general review of template routing.
