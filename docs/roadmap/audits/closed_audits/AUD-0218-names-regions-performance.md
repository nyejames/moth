# AUD-0218: Naming and regions — Performance

- State: `closed`
- Kind: `Performance`
- Area: `contract.naming_regions_entry` - Phase 12 classified naming and aliases, lexical inventory and Math, JS annotations, source-directive attachment, region refusals, runtime entry fragments and migrated callers.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `16b23cbd97` against `267b4f6d75`. `just validate` passed (10,359 Rust tests, 4,452 project checks, docs). 375 focused Rust checks and `target/debug/moth tests --case generic_fn_imported_generic_body_call_success --terse` passed. MON and lexical doc suites and 33 syntax parity tests passed.

## What was inspected

AUD-0218, Performance, `267b4f6d75..16b23cbd97`. Reviewed changed lexical, Math, naming, declaration, binding, JS annotation, directive, dependency-scan and entry-fragment owners through AST and HIR dispatch, their focused tests and migrated benchmark inputs. Applied Phase 12, compiler preparation and entry contracts, build roles, token layout, naming, directives, constraints, declared regions and the Performance checklist. Checked prior audit records and open findings.

## Authorities read

Root rules, audit guide, Performance checklist, recording schema and style guide. Phase 12, canonical naming, directive, constraint, declared-region and entry-fragment contracts, compiler/build ownership, JS annotation and MON lexical rules. Region activation and Phase 13 learning-page reconciliation excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0218-F01: Reuse prepared runtime fragment directive runs

- State: `closed`
- Kind: `Performance`

- **Evidence:** `src/compiler_frontend/headers/file_parser.rs:648–657` passes only the run's start index to `handle_runtime_bracket_fragment`. Preparation has already collected typed annotations and validated their attachment, but `file_state.rs:248–265` retains only the token sequence for the start body. `ast/statements/body_dispatch.rs:558–577` calls `parse_statement_source_directive_run`, which reconstructs the annotation vector, resolves directive names again and rescans any `$todo` expression through `style_directives/source.rs:907–946`.
- **Priority:** P2, structural efficiency, unmeasured. Confidence 0.96.
- **Witness:** `todo_before_a_top_level_runtime_fragment_is_accepted` in `ast/statements/tests/declaration_tests.rs:1494–1501` exercises both captures. Each migrated `$runtime` fragment incurs repeated recognition and annotation construction; stacked nested `$todo` operands additionally repeat the balanced operand walk.
- **Counter-explanation tested:** Stage 4 must fold `$todo` and apply statement constraints, but neither requires rediscovering the already captured operand range or directive identity. The previous tilde-marker path did not reconstruct a directive run for each runtime fragment. The Stage 2 contract explicitly assigns direct-fragment attachment to preparation.
- **Remedy:** Carry the prepared run and target through the dormant entry handoff for consumption by the existing statement attachment owner. Retain ordinary capture for unprepared executable-body runs. Preserve source remapping, diagnostic sites, suspension/resumption, constraint boundaries, fragment ordering and named-slot rejection.
- **Validation:** Exercise mixed static/runtime fragments, stacked `$todo` and constraints, malformed attachment and mandatory operand suspension. Compare capture work and retained storage on `benchmarks/speed-test.moth` and a repeated stacked-fragment workload before accepting any additional representation complexity. No speedup claimed.

## Checked and clean

Classified aliases use existing resolved identities. Region labels avoid expression folding and dependency publication. Registry construction shares immutable specifications. Local initializers no longer collect unused dependency hints. Runtime fragment counts and HIR pushes preserve source order. Structural inspection only; supplied validation baseline accepted, no independent measurements or builds. Region activation and Phase 13 corpus reconciliation excluded. **Complete — one candidate finding.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `c40c09102e`. Entry headers retain and move typed runs rather than recapturing their operands. Static comparison: 3 runtime runs on speed-test and 96 three-modifier runs on the stacked input eliminate 3 and 288 repeated captures respectively; they retain that many prepared annotations until consumption, plus one range per run. Three debug CLI checks per input gave median peak RSS 487,997,440 → 488,161,280 and 36,700,160 → 36,732,928 bytes respectively. Process RSS is not an isolated allocation metric. No speed claim.

`cargo test -p moth --lib` with affected filters passed 1,375 tests. `just validate` passed 10,361 Rust and 4,452 project outcomes plus docs. `just test-honesty-audit` reported no open hard or integrity findings. `moth build docs --release` produced 95 files; the rendered progress row names `$runtime`.
