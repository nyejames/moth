# AUD-0115: Immediate bracket operands - diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.immediate_bracket_operands` - ordinary concrete receivers, grouped bases and bracket-local diagnostics through their immediate consumers and controls
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ecff322e4..05aa643c60` on `feature/wiring-official-handoff`. 1,388 filtered Rust tests, 21 HTML and three HTML-Wasm selections, formatting, Clippy and documentation gates passed. Not integration or release qualification.

## What was inspected

Under `src/compiler_frontend/`: `ast/expressions/{call_arguments,parse_expression,parse_expression_dispatch,parse_expression_input,parse_expression_places}.rs`, `ast/field_access/{parse_chain,retained_postfix}.rs`, `ast/statements/{body_symbol,collections}.rs`, `utilities/token_scan.rs` and `compiler_messages/diagnostics/families/token_lexical.rs`. `ast/expressions/tests/function_call_tests.rs`, `ast/statements/tests/collections_tests.rs`, `ast/tests/parser_error_recovery_tests.rs`, `headers/tests/parse_file_headers_closer_label_tests.rs` and `utilities/tests/token_scan_tests.rs`. `tests/cases/manifest.toml` and `input/@entry.moth` and `expect.toml` under `aggregate_parameter_projection_receivers_runtime` and `constant_local_mutated_text_head_rejected`. Context: `ast/{cursor,expressions/parse_expression_literals,expressions/parse_expression_identifiers,expressions/function_calls,expressions/struct_instance,expressions/error,templates/template_head_parser/head_parser,module_ast/emission/emitter}.rs`, `headers/{header_dispatch,start_capture,const_fragments}.rs`, `declaration_syntax/signature_members.rs`, `style_directives/source.rs`, `tokenizer/{lexer,storage}.rs`, `type_coercion/parse_context.rs`, `compiler_messages/diagnostics/{draft,labels,schema,compaction,families/types_borrows_targets}.rs`, `compiler_messages/{prepared_batch,render/context,render/payload,render/templates}.rs` and `src/build_system/create_project_modules/discovery_identity_rebind.rs`.

## Authorities read

Audit guide and Diagnostics checklist, `AGENTS.md`, style guide, testing and validation routes. Surface S10, unified bracket B2-3, B17-18, B25 and B33, compiler Stage 4 and source and diagnostic ownership in the data-layout design. Build outcomes, collection, call, template, cast, option and constant references.

## Existing findings and active plans checked

The approved syntax migration plan through Phase 4, `docs/bug-reports.md`, `audit-log.md`, `open-audit-findings.md` and `completed_audits_log.md`. The earlier structural and construction coverage does not verify this receiver path. Named-key comparison and ordinary folded maps remain in Phase 7. Checked AUD-0017 to AUD-0019 and AUD-0093, AUD-0100 and AUD-0107.

## Findings

### AUD-0115-F01: Match the opener to the failing window

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

`v = [([(1]]` reports `MOTH-SYNTAX-0002` at 1:11 and labels 1:8. The primary is the outer `]`, the secondary the child `(`.

#### Counter-explanation tested

The latest trapped group is useful at EOF. An actual enclosing closer instead ends a window that skipped the complete child, so its label must be at 1:6.

#### Violated contract or cost

The primary and label describe different bracket depths.

#### Root owner

`ast/expressions/parse_expression.rs::create_expression_until_with_policy` and `utilities/token_scan.rs::innermost_unclosed_opener`.

#### Suggested correction

Respect the same retained child boundaries when recovering the opener as when locating the expression window. Keep trapped groups visible at EOF.

#### Fix scope and preserved invariants

Keep ordinary receiver ownership, stable diagnostic codes and all existing distinct controls. Limit changes to the named owner and affected tests.

#### Required validation

Repeat with `target/debug/moth check <project>` and assert code, exact primary and related sites, role, multiplicity and later body recovery in the owning Rust tests.

#### Linked findings

None.

### AUD-0115-F02: Do not mark balanced calls as unclosed

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

After `f {n I32 -> I32: return n}`, `v = f(1])`, `v = f(])` and `v = f(1, ])` report the stray `]` at 2:8, 2:7 and 2:10 with an unclosed-call label at 2:6.

#### Counter-explanation tested

An actual bracket boundary prevents a later parenthesis from closing a child call. No bracket owns these closers. `v = f(1)` passes.

#### Violated contract or cost

The new label claims a missing delimiter that is present.

#### Root owner

`ast/expressions/call_arguments.rs` at argument and separator intake.

#### Suggested correction

Use retained bracket pairing before naming a call opener. Keep the unmatched token primary.

#### Fix scope and preserved invariants

Keep ordinary receiver ownership, stable diagnostic codes and all existing distinct controls. Limit changes to the named owner and affected tests.

#### Required validation

Repeat with `target/debug/moth check <project>` and assert code, exact primary and related sites, role, multiplicity and later body recovery in the owning Rust tests.

#### Linked findings

None.

### AUD-0115-F03: Retain opener context after argument prefixes

- State: `closed`
- Kind: `Diagnostics`

#### Evidence

With the same `f`, `v = [1 = f(n = ]` and `v = [1 = f(~]` report a bare unexpected `]` at 2:16 and 2:13, unlike `v = [1 = f(1]` which labels 2:11.

#### Counter-explanation tested

The prefixed argument is incomplete, but its call and enclosing map still establish the opener. `v = [1 = f(n = 1)]` passes.

#### Violated contract or cost

The caller loses available related-site context before expression dispatch.

#### Root owner

`ast/expressions/call_arguments.rs` missing-value check.

#### Suggested correction

Check the terminator at value intake after named and access markers too.

#### Fix scope and preserved invariants

Keep ordinary receiver ownership, stable diagnostic codes and all existing distinct controls. Limit changes to the named owner and affected tests.

#### Required validation

Repeat with `target/debug/moth check <project>` and assert code, exact primary and related sites, role, multiplicity and later body recovery in the owning Rust tests.

#### Linked findings

None.

## Triage, correction and verification

The three incorrectly attributed labels reproduced in the CLI. Accepted at the window selector and direct argument owner. Corrected in `1352790f7a` and independently replayed by AUD-0122: the outer pair now agrees, strays retain only their primary and both prefixes keep their call opener. EOF and independent later errors survive.

## Checked and clean

Concrete shape stays separate from cast and numeric hints. Unrelated operands and unresolved generics stay independent. Single malformed children, header EOF and the later independent body retained the expected primary and related sites. The typed role is declared, compacted, remapped and rendered. The static bracket tag needs no donor string. All three findings below were reproduced via the dev CLI on the audited revision. Each primary read “Unexpected token `]`.” with no guidance. The older wrong-kind and mutation advice is separate from these new label differences.

## Limitations

Independent static trace plus focused CLI reproductions. No new remapping path, output format or cross-platform qualification.
