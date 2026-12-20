# AUD-0222: Naming and regions — Comments

- State: `closed`
- Kind: `Comments`
- Area: `contract.naming_regions_entry` - Phase 12 classified naming and aliases, lexical inventory and Math, JS annotations, source-directive attachment, region refusals, runtime entry fragments and migrated callers.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `16b23cbd97` against `267b4f6d75`. `just validate` passed (10,359 Rust tests, 4,452 project checks, docs). 375 focused Rust checks and `target/debug/moth tests --case generic_fn_imported_generic_body_call_success --terse` passed. MON and lexical doc suites and 33 syntax parity tests passed.

## What was inspected

AUD-0222 · Comments · `contract.naming_regions_entry` · `267b4f6d75..16b23cbd97`. Inspected the changed naming policy, declaration and binding owners, lexical inventory, Math registration, highlighting, JS annotation extraction and diagnostic conversion, directive specifications and capture, dependency scanning, header classification, statement dispatch and migrated witnesses. Applied the Comments checklist, style guide, Phase 12 plan, naming, directives, constraints, declared-region and entry-fragment authorities. Checked existing findings and current support boundaries. Read-only inspection; no independent execution. Region activation and Phase 13 corpus reconciliation excluded.

## Authorities read

Root rules, audit guide, Comments checklist, recording schema and style guide. Phase 12, canonical naming, directive, constraint, declared-region and entry-fragment contracts, compiler/build ownership, JS annotation and MON lexical rules. Region activation and Phase 13 learning-page reconciliation excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0222-F01: Explain runtime fragments’ same-iteration dispatch

- State: `closed`
- Kind: `Comments`

**Evidence:** `src/compiler_frontend/ast/statements/body_dispatch.rs:543-545,593-624` says the iteration after attachment parses the annotated statement. `style_directives/source.rs:657-663` likewise says the caller re-enters ordinary dispatch. The new runtime branch instead parses and pushes the fragment immediately, deliberately leaving `directive_just_attached` false. `headers/top_level_classifier.rs:16-17` also describes `DirectBracketFragment` as bare although `headers/file_parser.rs:543-558,648-665` now routes both forms through it.

**Priority:** P2. The stale explanation obscures the constraint-restoration boundary. Following it when simplifying the flag would extend a runtime fragment’s constraint into the next statement.

**Counter-explanation tested:** Ordinary statements still follow the documented sequence, but runtime fragments do not. The role enum explains non-inheritance, not why the dispatch iteration differs.

**Remedy:** Correct the classifier and attachment comments to distinguish structural bracket classification from evaluation role. At the flag assignment, explain that runtime fragments are consumed immediately, so the next iteration must restore enclosing constraints. Preserve dispatch, fragment ordering, diagnostics and constraint boundaries unchanged.

**Witness and validation:** `ast/statements/tests/declaration_tests.rs:1929-1958` attaches `$runtime $safe_math` to a fragment followed by `$infallible` on a separate binding and asserts independent boundaries. Verify the revised explanation against both dispatch paths and this existing witness; no new test is needed.

## Checked and clean

Naming comments no longer promise warnings or uppercase constants. The scanner explains contextual trait highlighting, label exclusion from value dependencies and donor-local initializer ranges. Directive roles distinguish non-inherited labels from lexical constraints. Runtime capture explains source-order insertion and retention of the complete attachment. JS name validation distinguishes authored Moth names from host exports. **Result: findings.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `c40c09102e`. Dispatch now explains immediate fragment emission, ordinary re-entry and the corresponding constraint boundary.

`cargo test -p moth --lib` with affected filters passed 1,375 tests. `just validate` passed 10,361 Rust and 4,452 project outcomes plus docs. `just test-honesty-audit` reported no open hard or integrity findings. `moth build docs --release` produced 95 files; the rendered progress row names `$runtime`.
