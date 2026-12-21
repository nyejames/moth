# AUD-0200: Braced control flow — Style

- State: `closed`
- Kind: `Style`
- Area: `frontend.braced_control_flow` - Braced signatures, decisions, iteration, scopes and catches, channel syntax, constant evaluation and source migration.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `8978f348b7` against `d0664b8289`. `just validate` passed with 10,252 Rust outcomes, 4,409 project outcomes and clean docs. `just test-honesty-audit` found no hard violations.

## What was inspected

Parser publication, lexical controls, deferred operations, declaration scheduling, Core task registration and adjacent ownership APIs. Frontend paths below are relative to `src/compiler_frontend/`. The review followed the changed control-flow boundary, not all behaviour of each consumer.

## Authorities read

AGENTS, the audit guide and Style checklist, report schema, style, testing and validation guidance, language cheatsheet, compiler invariants, Phase 9 of the syntax plan, progress and the routed language references for the inspected controls.

## Existing findings and active plans checked

Compared the open findings and bug queue, the audit log and prior Phase 8B Style audit AUD-0193. Phase 10 owns unified fields and Phase 12 the remaining names. Neither supersedes these findings.

## Findings

### AUD-0200-F01: Make initializer completion explicit

- State: `closed`
- Kind: `Style`
- Evidence and cost: ast/module_ast/environment/constant_resolution.rs:257. A fresh block carries false while a resumed block carries true. Execution ignores either flag.
- Counter-explanation tested: Completion and execution are mutually exclusive actions, not independent flags.
- Root owner and correction: Represent completed, ordinary-call completion and executable block separately.
- Validation: Retain four entered calls, result 4, warning order, dependency scheduling and inactive validation.

### AUD-0200-F02: Name the shared arm transition

- State: `closed`
- Kind: `Style`
- Evidence and cost: ast/statements/match_arm_boundaries.rs:52. A recovery-only name hides that valid channel bodies use the same boundary.
- Counter-explanation tested: Both callers need the same unconsumed marker and bracket ownership.
- Root owner and correction: Use advance_to_arm_boundary and describe both uses.
- Validation: Verify missing-colon recovery and normal readiness body extent.

## Checked and clean

Keyword classification, retained head delimiters, explicit branch alternatives and the Core yield arity check have clear owners.

## Limitations

Static inspection of the changed boundary and selected callers, not an exhaustive corpus audit, runtime Channels, future Custom Types or full target qualification.

## Resolution and verification

Represent one scheduled initializer operation and use a common name for ordinary and recovery arm scans. Checked the cumulative budget, explicit initializer operation and recovery naming. Scope resumption derives the depth from its completed prefix.

Proof9Resume, Proof9Channels and FinalScanProof reviewed the relevant correction paths. Cover9Code completed supplemental inspection on the expanded boundary. Accepted findings were fixed and verified at `e1bdf6f9bd`. See the [completed audits log](../../completed_audits_log.md) for integration checks and exclusions.
