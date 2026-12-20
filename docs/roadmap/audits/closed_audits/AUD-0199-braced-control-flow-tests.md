# AUD-0199: Braced control flow — Tests

- State: `closed`
- Kind: `Tests`
- Area: `frontend.braced_control_flow` - Braced signatures, decisions, iteration, scopes and catches, channel syntax, constant evaluation and source migration.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `8978f348b7` against `d0664b8289`. `just validate` passed with 10,252 Rust outcomes, 4,409 project outcomes and clean docs. `just test-honesty-audit` found no hard violations.

## What was inspected

Braced cases and direct callers, migration ledgers, branch and header tests, nested constant progress, actual result checks and rejected channels. Frontend paths below are relative to `src/compiler_frontend/`. The review followed the changed control-flow boundary, not all behaviour of each consumer.

## Authorities read

AGENTS, the audit guide and Tests checklist, report schema, style, testing and validation guidance, language cheatsheet, compiler invariants, Phase 9 of the syntax plan, progress and the routed language references for the inspected controls.

## Existing findings and active plans checked

Compared the open findings and bug queue, the audit log and prior Phase 8B Tests audit AUD-0192. Phase 10 owns unified fields and Phase 12 the remaining names. Neither supersedes these findings.

## Findings

### AUD-0199-F01: Observe ordered predicate effects

- State: `closed`
- Kind: `Tests`
- Evidence and cost: tests/cases/braced_ordered_const_and_scope checked only one runtime predicate.
- Counter-explanation tested: The const selection tests do not cover runtime CFG order. The new witness exposed HIR rejection of ordinary effectful guards.
- Root owner and correction: Assert each visited predicate, a failed guard, a later skipped call and the winning body.
- Validation: Require traces 1234 and 12356, successful graph and fallible sibling guards, and rejected selection replacement.

### AUD-0199-F02: Assert mandatory fallback

- State: `closed`
- Kind: `Tests`
- Evidence and cost: ast/statements/tests/branching_tests.rs:140 omits an otherwise complete `case true:` with no fallback.
- Counter-explanation tested: An empty-arm diagnostic does not test totality.
- Root owner and correction: Check statement and value decisions.
- Validation: Assert ordered_decision_missing_else at the closing brace.

### AUD-0199-F03: Check closure capability in a bracket

- State: `closed`
- Kind: `Tests`
- Evidence and cost: headers/tests/parse_file_headers_tests.rs:1049 checks the callable terminator, not the bracket host diagnostic.
- Counter-explanation tested: A header can survive while a closure colon is later taken by the bracket.
- Root owner and correction: Extend closure_in_condition_capability to both hosts.
- Validation: Require both callback_slot diagnostics at their exact authored sites.

### AUD-0199-F04: Keep invalid readiness hosts executable

- State: `closed`
- Kind: `Tests`
- Evidence and cost: ast/statements/body_dispatch.rs:642,796. Existing mixed-mode and subject tests omit loop and angle hosts.
- Counter-explanation tested: Temporary source probes will not detect regression to deferred capability refusal.
- Root owner and correction: Cover `loop when`, direct loop offers and `if <>`.
- Validation: Verify the earlier grammar rejection and authored location in channel fixtures.

### AUD-0199-F05: Exercise inferred guard-call splitting

- State: `closed`
- Kind: `Tests`
- Evidence and cost: hir/private_failure_lane.rs. The previous guard tests exercised explicit failure or a single unsplit block.
- Counter-explanation tested: Neither case loses protection if an implicit call split forgets to move it.
- Root owner and correction: Install the real private lane and assert the selected subject remains on success only.
- Validation: Check private_call_split_preserves_selection_only_on_guard_success_continuation alongside direct replacement refusal.

## Checked and clean

Nested option output covers 10/7/20/30. Recovery keeps UTF-8 sites. Required evaluation checks the selected return, entered calls and inactive typing. Yield reaches its deferred capability.

## Limitations

Static inspection of the changed boundary and selected callers, not an exhaustive corpus audit, runtime Channels, future Custom Types or full target qualification.

## Resolution and verification

Require ordered runtime effects, mandatory fallback, both closure hosts and forbidden readiness hosts. Admit independent guard effects and reject replacement through an alias. The retired purity failures now check actual effects, graph values and error ordering. Both sides of the 64-predicate budget and the 4,096-case bounded-stack input have permanent checks.

Proof9Branch, Proof9Channels, Proof9Guard, FinalScanProof and FinalGuardProof reviewed the relevant correction paths. Cover9Surface completed supplemental inspection on the expanded boundary. Accepted findings were fixed and verified at `e1bdf6f9bd`. See the [completed audits log](../../completed_audits_log.md) for integration checks and exclusions.
