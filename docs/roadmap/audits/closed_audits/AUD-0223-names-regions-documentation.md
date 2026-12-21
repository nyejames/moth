# AUD-0223: Naming and regions — Documentation

- State: `closed`
- Kind: `Documentation`
- Area: `contract.naming_regions_entry` - Phase 12 classified naming and aliases, lexical inventory and Math, JS annotations, source-directive attachment, region refusals, runtime entry fragments and migrated callers.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `16b23cbd97` against `267b4f6d75`. `just validate` passed (10,359 Rust tests, 4,452 project checks, docs). 375 focused Rust checks and `target/debug/moth tests --case generic_fn_imported_generic_body_call_success --terse` passed. MON and lexical doc suites and 33 syntax parity tests passed.

## What was inspected

AUD-0223, Documentation, `contract.naming_regions_entry`, `267b4f6d75..16b23cbd97`. Reviewed the changed progress matrix, compiler design, index and bug-queue removal against Phase 12, the documentation checklist, style guide, language cheatsheet, canonical naming, MON, package aliases, Core Math, foreign bindings, directives, constraints, declared regions, entry fragments and compiler/build ownership references. Traced lexical classification, identifier and alias validation, JavaScript annotation handling, directive attachment, entry dispatch, AST finalisation and HIR fragment lowering. Checked associated Rust witnesses, integration expectations and existing rendered progress output. No builds or edits. Excludes Phase 13 corpus and learning-page reconciliation, region activation and future release of `type`.

## Authorities read

Root rules, audit guide, Documentation checklist, recording schema and style guide. Phase 12, canonical naming, directive, constraint, declared-region and entry-fragment contracts, compiler/build ownership, JS annotation and MON lexical rules. Region activation and Phase 13 learning-page reconciliation excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0223-F01: Remove retired tilde syntax from current fragment support

- State: `closed`
- Kind: `Documentation`

**Evidence:** `docs/docs/progress/@entry.moth:25-35` now describes the `$runtime` migration without the earlier-grammar qualification, but the Supported “Source directives” row at line 657 still says “explicit tilde-marked templates are runtime fragments.” The existing rendered `docs/_release/docs/progress/index.html:1170` displays this instruction. Phase 12.5 and `docs/docs/project-structure/entry-runtime-and-fragments.mtf:52-72` require the preceding parameterless `$runtime` directive.

**Priority:** P2. Readers following the current-support row receive a hard diagnostic rather than runtime output.

**Witness:** `src/compiler_frontend/headers/tests/parse_file_headers_entry_runtime_tests.rs:27-45` asserts one runtime fragment for `$runtime` followed by `[3]`, whereas `~[:text]` produces `MOTH-RULE-0047`. `headers/file_parser.rs:543-561,647-668` and `ast/statements/body_dispatch.rs:593-629` implement the new routing. The migrated `template_control_flow_top_level_runtime_fragment_order` fixture checks ordered output.

**Counter-explanation tested:** This was formerly an accurate Alpha distinction, not an end-state disagreement. The integrated cutover removes that distinction and explicitly tests rejection. Phase 13’s broader reconciliation does not make the current Supported row true. The removed bug-queue entry concerned a separate compiler-design paragraph, now corrected.

**Remedy:** Update the progress matrix’s source-directive target description and final fragment sentence to name preceding-line `$runtime` on one direct entry body fragment. Preserve bare const-required output, named builder restrictions and the deferred region boundary. Rebuild documentation through Moth and inspect the rendered row against the existing positive and retired-prefix witnesses. No compiler or fixture change is needed.

## Checked and clean

The revised naming and lexical inventory agrees with category-based validation, MON parity and the executable `type` exception. Core Math preserves all six F64 values under lowercase names. Foreign annotation names remain distinct from host exports. Region status accurately distinguishes label and target checks from deferred activation. The revised compiler-design paragraph and directive registry locator agree with their implementation owners. **Findings: one, P2.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `c40c09102e`. The support matrix and generated progress page describe preceding-line `$runtime` instead of the removed tilde prefix.

`cargo test -p moth --lib` with affected filters passed 1,375 tests. `just validate` passed 10,361 Rust and 4,452 project outcomes plus docs. `just test-honesty-audit` reported no open hard or integrity findings. `moth build docs --release` produced 95 files; the rendered progress row names `$runtime`.
