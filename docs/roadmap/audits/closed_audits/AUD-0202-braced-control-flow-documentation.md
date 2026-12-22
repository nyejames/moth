# AUD-0202: Braced control flow — Documentation

- State: `closed`
- Kind: `Documentation`
- Area: `frontend.braced_control_flow` - Braced signatures, decisions, iteration, scopes and catches, channel syntax, constant evaluation and source migration.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `8978f348b7` against `d0664b8289`. `just validate` passed with 10,252 Rust outcomes, 4,409 project outcomes and clean docs. `just test-honesty-audit` found no hard violations.

## What was inspected

Authored progress rows, testing and validation lanes, index and support claims, checked against the lexical, highlighting, semantic and fixture owners. Frontend paths below are relative to `src/compiler_frontend/`. The review followed the changed control-flow boundary, not all behaviour of each consumer.

## Authorities read

AGENTS, the audit guide and Documentation checklist, report schema, style, testing and validation guidance, language cheatsheet, compiler invariants, Phase 9 of the syntax plan, progress and the routed language references for the inspected controls.

## Existing findings and active plans checked

Compared the open findings and bug queue, the audit log and prior Phase 8B Documentation audit AUD-0195. Phase 10 owns unified fields and Phase 12 the remaining names. Neither supersedes these findings.

## Findings

### AUD-0202-F01: Align scope and closer status

- State: `closed`
- Kind: `Documentation`
- Evidence and cost: docs/docs/progress/@entry.moth:180,186 disallows plain scopes and requires entry semicolons.
- Counter-explanation tested: The same braced grammar is exercised at entry and in functions.
- Root owner and correction: Separate logical-line rules from formatting, preserving the no-label restriction.
- Validation: Verify entry errors, nested scope output and semicolon rejection.

### AUD-0202-F02: Remove obsolete module constant refusal

- State: `closed`
- Kind: `Documentation`
- Evidence and cost: docs/docs/progress/@entry.moth:256 contradicts the Constants row.
- Counter-explanation tested: Template-valued decisions also complete through the required evaluator.
- Root owner and correction: Keep one status owner without relaxing local constant restrictions.
- Validation: Check inactive arm typing, selected values and directive waits.

### AUD-0202-F03: Align highlighting and reserved words

- State: `closed`
- Kind: `Documentation`
- Evidence and cost: docs/docs/progress/@entry.moth:246 misclassifies when, select, async and checked.
- Counter-explanation tested: The later naming phase still owns other words but these lexical changes have landed.
- Root owner and correction: Correct the highlighter and compiler status and remove stale validation lane prose.
- Validation: Check lexical and highlighter tests, html_code_highlighting and rebuilt Progress.

## Checked and clean

The locator names the actual branch, catch and readiness owners. The Channels execution boundary stays deferred. The testing guide matches the removed feature.

## Limitations

Static inspection of the changed boundary and selected callers, not an exhaustive corpus audit, runtime Channels, future Custom Types or full target qualification.

## Resolution and verification

Align executable scopes, constant decisions, highlighted words and feature lane claims with current support. Reviewed `docs/docs/progress/@entry.moth`, `docs/developer-docs/style-guide/{testing,validation}.mtf` and `index.md` against changed implementations.

Proof9Resume and Proof9Scan reviewed the relevant correction paths. Cover9Surface completed supplemental inspection on the expanded boundary. Accepted findings were fixed and verified at `e1bdf6f9bd`. See the [completed audits log](../../completed_audits_log.md) for integration checks and exclusions.
