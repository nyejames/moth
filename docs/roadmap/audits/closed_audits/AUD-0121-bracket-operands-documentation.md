# AUD-0121: Immediate bracket operands - documentation

- State: `complete`
- Kind: `Documentation`
- Area: `frontend.ast.immediate_bracket_operands` - ordinary concrete receivers, grouped bases and bracket-local diagnostics through their immediate consumers and controls
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `ecff322e4..05aa643c60` on `feature/wiring-official-handoff`. 1,388 filtered Rust tests, 21 HTML and three HTML-Wasm selections, formatting, Clippy and documentation gates passed. Not integration or release qualification.

## What was inspected

`docs/docs/progress/@entry.moth` (Collections and Constants), rendered `docs/_release/docs/progress/index.html`, `docs/roadmap/roadmap.md` and `docs/roadmap/plans/moth-new-syntax-implementation-plan.md` (status, evidence and Phase 4). `tests/cases/manifest.toml` and `input/@entry.moth` and `expect.toml` under `aggregate_parameter_projection_receivers_runtime` and `constant_local_mutated_text_head_rejected`. Context: `index.md` value brackets and expressions, expectations for `generic_empty_collection_constructor_ambiguity`, `fixed_width_aggregate_byte_runtime`, `hashmap_nested_values` and `hashmap_wasm_unreachable_ignored`. Under `src/compiler_frontend/`: `ast/expressions/{call_arguments,parse_expression,parse_expression_dispatch,parse_expression_input,parse_expression_places}.rs`, `ast/field_access/{parse_chain,retained_postfix}.rs`, `ast/statements/{body_symbol,collections}.rs`, `utilities/token_scan.rs` and `compiler_messages/diagnostics/families/token_lexical.rs`.

## Authorities read

Audit guide and Documentation checklist, `AGENTS.md`, style guide, testing and validation routes. Surface S10, unified bracket B2-3, B17-18, B25 and B33, compiler Stage 4 and source and diagnostic ownership in the data-layout design. Language overview, `collections/{collection-literals,fixed-collections,hash-maps}.mtf`, `functions/{calls-and-access,parameters-and-defaults}.mtf`, `constants/constant-bindings.mtf` and numeric literal and option references.

## Existing findings and active plans checked

The approved syntax migration plan through Phase 4, `docs/bug-reports.md`, `audit-log.md`, `open-audit-findings.md` and `completed_audits_log.md`. The earlier structural and construction coverage does not verify this receiver path. Named-key comparison and ordinary folded maps remain in Phase 7. Compared AUD-0106. The queued float-key wording predates this change and concerns the separate map status row.

## Findings

None.

## Checked and clean

Previously, typed bindings and returns succeeded while exact parameter shapes failed. The updated support row now corresponds to actual call, field and optional output, not a count of passing rejection fixtures. The collection reference excludes reinterpreting `[]` as a map. The status correctly keeps present empty arguments distinct from `none`. This is not a promise of general Wasm lowering: two reached fixed-width controls still reject and the unreachable map control succeeds.

The mutation assertion names a non-constant reference at 4:25 and the constants row names that specific coverage. The stray closer and interrupted call are checked with real declarations and a later independent body, not the unresolved-name variant. The built page includes the collection text and renders `none` as code. The roadmap delegates current slice status to the plan and separates local completion, folded maps and portable templates. Existing code locators still name the responsible owners.

## Limitations

Checked local generated content and relevant destinations, not all website links, fenced snippets, browser presentation or unimplemented future syntax. The approved deferred map and control-flow changes are not support claims.
