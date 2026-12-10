# AUD-0071: Wiring baseline documentation

- State: `complete`
- Kind: `Documentation`
- Area: `feature.wiring_retirement_baseline` - status versus design, historical provenance, supported scopes, phase handoff and cross-links.
- Coverage: `partial`
- Reviewed: 2026-12
- Baseline: `8733287c0cdcce49cdb9fbe12489db56bcac1426`; 102/102 Wiring target expectations on the live pre-removal compiler.

## What was inspected

Historical evidence and fixture revision, current baseline commands and runnable claims, plan and roadmap status, language/progress authorities, Wasm generated and ordinary cases, host ABI and highlighter evidence.

## Authorities and current work

[Documentation checklist](../../audit-kinds/documentation.md), [roadmap](../../roadmap.md), [removal plan](../../plans/remove-wiring.md), [syntax plan](../../plans/moth-new-syntax-implementation-plan.md) and [baseline](../../evidence/wiring-removal-baseline.md).

## Findings

### AUD-0071-F01: Pin the actual reproduction commands and generated control

- State: `closed`
- Evidence: the previous text left the execution date, repo-root CLI identity and two host filters implicit. The target-control description could imply a generated callable had been tested by a generic-type case.
- Owner and correction: pin the run date, worktree revision, locked toolchain and command forms, list each Rust filter and distinguish the separately checked generated body and scratch attribution pair. Preserve the original pinned historical tree and qualify the empty fixture diff to `tests/cases/wiring_*`; it does not apply to other fixtures.

## Checked and clean

The evidence is pre-removal only. It changes neither accepted closure design nor compiler availability. The next slice remains hard removal, not syntax activation or an editor gate.

Independent QA and Slice review confirmed the scoped historical fixture comparison, reproducible command identities and separation of executed scratch probes from required Phase 1 assertions.

## Limitations

Scope is retirement baseline and plan handoff. No general documentation, editor runtime or post-removal support claim.
