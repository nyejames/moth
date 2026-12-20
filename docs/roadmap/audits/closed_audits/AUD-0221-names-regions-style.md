# AUD-0221: Naming and regions — Style

- State: `closed`
- Kind: `Style`
- Area: `contract.naming_regions_entry` - Phase 12 classified naming and aliases, lexical inventory and Math, JS annotations, source-directive attachment, region refusals, runtime entry fragments and migrated callers.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `16b23cbd97` against `267b4f6d75`. `just validate` passed (10,359 Rust tests, 4,452 project checks, docs). 375 focused Rust checks and `target/debug/moth tests --case generic_fn_imported_generic_body_call_success --terse` passed. MON and lexical doc suites and 33 syntax parity tests passed.

## What was inspected

AUD-0221, Style, `contract.naming_regions_entry`, `267b4f6d75..16b23cbd97`. Reviewed the changed naming policy, declaration and binding callers, lexical inventory, highlighter, Core Math, JS annotation parser/provider, directive registry and capture, dependency scanning, header and statement dispatch, HIR fragment consumer and representative migrated tests. Applied AGENTS, the code-review skill, audit and Style guides, implementation style guide, language cheatsheet, naming, directive, constraint, declared-region and entry contracts, compiler/build ownership and source-layout authorities. Checked the roadmap, Phase 12 plan, progress matrix, audit records and bug queue. Read-only review; no independent checks run. Excluded region activation, retained executable `type` and Phase 13 corpus reconciliation.

## Authorities read

Root rules, audit guide, Style checklist, recording schema and style guide. Phase 12, canonical naming, directive, constraint, declared-region and entry-fragment contracts, compiler/build ownership, JS annotation and MON lexical rules. Region activation and Phase 13 learning-page reconciliation excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0221-F01: Make runtime fragment selection explicit at header dispatch

- State: `closed`
- Kind: `Style`

- **Evidence / priority:** P3, `src/compiler_frontend/headers/file_parser.rs:545–554` and `649–660`. `parse_headers_in_file_inner` computes whether a run contains `$runtime`, embeds that fact in a negated eligibility predicate, then discards it. Roughly 100 lines later, `if let Some(runtime) = pending_source_directive.take()` selects runtime lowering solely from the presence of a generic `PendingSourceDirectiveRun`. The reader must reconstruct the earlier rejection rule to establish why any pending run is necessarily runtime.
- **Witness:** Compare `$todo "note"` before `[3]` with `$todo "note"` followed by `$runtime` and `[3]`. Both have a pending run; only the latter can enter runtime capture. The existing `runtime_directive_attaches_across_comments_but_not_blank_lines` and `todo_before_a_top_level_runtime_fragment_is_accepted` exercise the accepted path.
- **Counter-explanation tested:** Separating target validation from item dispatch is an established pattern here and current routing is correct. However, unlike the adjacent `export_mode_for` operation, the fragment branch does not carry or explicitly derive the selection it acts on. The misleading equivalence between “pending” and “runtime” is specific to this new handoff.
- **Remedy:** Keep ownership in the file parser. Validate and select the fragment lane together at the direct-bracket dispatch, with an explicit check for `$runtime` and a positive eligibility predicate for companion modifiers. Preserve the first invalid annotation’s span, the complete run’s start index, bare-fragment const requirements, ordering and common line-end check.
- **Validation required:** Run focused entry-header and statement-directive tests covering bare output, `$todo` alone, both modifier orders with `$runtime`, constraints, wrong targets, duplicates and mixed fragment insertion order.

## Checked and clean

Resolved declaration categories and explicit naming kinds make alias validation readable across source, provider and external registrations. JS name diagnostics preserve the distinction between authored and host identifiers. The shared lexical inventory drives `into` recognition and highlighting without disturbing callback retention. Region labels have a distinct operand and statement role, separate from numeric constraint inheritance and expression-reference collection. Runtime AST nodes have an explicit HIR consumer. The removal of warning plumbing reaches the affected callers. **Result: findings.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `c40c09102e`. The bracket owner validates the runtime marker and eligible companions together before recording the entry range.

`cargo test -p moth --lib` with affected filters passed 1,375 tests. `just validate` passed 10,361 Rust and 4,452 project outcomes plus docs. `just test-honesty-audit` reported no open hard or integrity findings. `moth build docs --release` produced 95 files; the rendered progress row names `$runtime`.
