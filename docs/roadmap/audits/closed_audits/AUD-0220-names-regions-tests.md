# AUD-0220: Naming and regions — Tests

- State: `closed`
- Kind: `Tests`
- Area: `contract.naming_regions_entry` - Phase 12 classified naming and aliases, lexical inventory and Math, JS annotations, source-directive attachment, region refusals, runtime entry fragments and migrated callers.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `16b23cbd97` against `267b4f6d75`. `just validate` passed (10,359 Rust tests, 4,452 project checks, docs). 375 focused Rust checks and `target/debug/moth tests --case generic_fn_imported_generic_body_call_success --terse` passed. MON and lexical doc suites and 33 syntax parity tests passed.

## What was inspected

AUD-0220 · Tests · `267b4f6d75..16b23cbd97`. Reviewed classified naming and alias tests, lexical/MON parity, Core Math, JS annotations, header and statement directive routing, region refusals, entry-fragment tests and affected manifest expectations.

## Authorities read

Root rules, audit guide, Tests checklist, recording schema and style guide. Phase 12, canonical naming, directive, constraint, declared-region and entry-fragment contracts, compiler/build ownership, JS annotation and MON lexical rules. Region activation and Phase 13 learning-page reconciliation excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0220-F01: Exercise region rejection through actual declaration headers

- State: `closed`
- Kind: `Tests`

**Evidence:** `src/compiler_frontend/ast/statements/tests/declared_regions_tests.rs:76–84` embeds callable, type and trait targets inside `run_test`. These reach statement dispatch, not `headers/file_parser.rs:339` and `:883–890`, where declaration attachment is independently rejected. `TRAIT trait {}` is not the accepted trait declaration syntax. The integration region cases cover scopes and anonymous labels, not declaration attachment.

**Priority:** P2. A regression allowing a region annotation on a real callable, type or trait header could pass these tests. Existing facade and runtime tests exercise different directive kinds.

**Remedy and witness:** Extend header directive tests with `$region scratch` followed independently by `run {:}`, `Shape = (value I32)` and `DISPLAY = {}`. Assert the wrong-target reason and directive span. Preserve eligible statement deferral and ordinary declaration parsing. Validate the focused header directive and declared-region suites.

### AUD-0220-F02: Test anonymous placement in a declaration rather than standalone syntax

- State: `closed`
- Kind: `Tests`

**Evidence:** `src/compiler_frontend/ast/statements/tests/declared_regions_tests.rs:102–106` tests `into _` as an entire loop-body statement. The declared-region contract defines placement inside a binding declaration. The standalone token reaches generic unexpected-statement rejection regardless of whether declaration parsing improperly accepts anonymous placement. The anonymous integration fixture instead tests `$region _`.

**Priority:** P2. The explicit Phase 12 anonymous-placement refusal lacks protection at its actual syntax boundary.

**Remedy and witness:** Replace the standalone placement row with `loop { value String into _ = "text" }` and assert the authored placement rejection at the relevant token, independently of labelled exits. Preserve deferred named placement and callback retention syntax. Validate the focused declaration, declared-region and callback-signature tests.

## Checked and clean

Naming diagnostics cover category-specific failures, Unicode, authored spans and resolved aliases. Math coverage verifies all six F64 constants, absence of uppercase aliases and runtime values. JS tests distinguish authored names from host exports. Mixed fragment tests verify static slot order and exactly-once runtime output, including foldable content. Region tests distinguish deferred eligibility from malformed operands and inactive const contexts. **Findings:** two uncovered refusal paths.

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `c40c09102e`. Root declaration targets and both authored placement spellings now exercise their intended rejection sites.

`cargo test -p moth --lib` with affected filters passed 1,375 tests. `just validate` passed 10,361 Rust and 4,452 project outcomes plus docs. `just test-honesty-audit` reported no open hard or integrity findings. `moth build docs --release` produced 95 files; the rendered progress row names `$runtime`.
