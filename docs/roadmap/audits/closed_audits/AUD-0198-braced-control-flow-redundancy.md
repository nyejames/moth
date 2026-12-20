# AUD-0198: Braced control flow — Redundancy

- State: `closed`
- Kind: `Redundancy`
- Area: `frontend.braced_control_flow` - Braced signatures, decisions, iteration, scopes and catches, channel syntax, constant evaluation and source migration.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `8978f348b7` against `d0664b8289`. `just validate` passed with 10,252 Rust outcomes, 4,409 project outcomes and clean docs. `just test-honesty-audit` found no hard violations.

## What was inspected

Control predicate, retained match, arm recovery, readiness, scope and continuation owners through statement and value consumers. Frontend paths below are relative to `src/compiler_frontend/`. The review followed the changed control-flow boundary, not all behaviour of each consumer.

## Authorities read

AGENTS, the audit guide and Redundancy checklist, report schema, style, testing and validation guidance, language cheatsheet, compiler invariants, Phase 9 of the syntax plan, progress and the routed language references for the inspected controls.

## Existing findings and active plans checked

Compared the open findings and bug queue, the audit log and prior Phase 8B Redundancy audit AUD-0191. Phase 10 owns unified fields and Phase 12 the remaining names. Neither supersedes these findings.

## Findings

### AUD-0198-F01: Share decision publication

- State: `closed`
- Kind: `Redundancy`
- Evidence and cost: ast/statements/branching.rs:345,1485 and value_production/receiver/full_match.rs:109. Ordered and binary decisions duplicate ready and pending publication.
- Counter-explanation tested: Reverse false-edge assembly differs. After assembly the predicate, branches and request ranges have the same meaning.
- Root owner and correction: Publish the assembled binary representation once per host.
- Validation: Exercise immediate and pending operands, generic requests, pattern cases and runtime traces.

### AUD-0198-F02: Remove fallback position tracking

- State: `closed`
- Kind: `Redundancy`
- Evidence and cost: ast/statements/branching.rs:944,1119,1239. All producers set the fallback position to the final arm count.
- Counter-explanation tested: Arms after a fallback once affected warnings, but now fail before completion.
- Root owner and correction: Remove the redundant numeric_construction.rs field, comparison and enumeration.
- Validation: Check pattern_after_else_rejected, duplicate warnings and pending matches.

### AUD-0198-F03: Use one readiness binding owner

- State: `closed`
- Kind: `Redundancy`
- Evidence and cost: ast/statements/channels.rs:252. The empty MatchArm context and lexical vectors disagree about nested branch and declaration visibility.
- Counter-explanation tested: Endpoint typing is deferred. Initializer order, sibling cuts and capture visibility are not.
- Root owner and correction: Use the arm and declaration boundaries for lexical validation. Drop the empty child and keep guard and body scopes distinct.
- Validation: Exercise sibling reads, typed declarations, updates, nested captures, aliases and nearest-loop checks.

### AUD-0198-F04: Drop the predicate forwarding entry

- State: `closed`
- Kind: `Redundancy`
- Evidence and cost: ast/statements/if_headers.rs:162. The wrapper fixes Ordinary and forwards every other argument.
- Counter-explanation tested: There is no additional invariant or lifetime boundary.
- Root owner and correction: Use parse_predicate with the receiver supplied by loops and ordered statements.
- Validation: Run repeated, ordered, template and closed receiver tests.

## Checked and clean

Callable capture and initializer scans share retained delimiters. Old fat-arrow lookahead and scoped feature forwarding are gone. Slot spans still have a TIR consumer.

## Limitations

Static inspection of the changed boundary and selected callers, not an exhaustive corpus audit, runtime Channels, future Custom Types or full target qualification.

## Resolution and verification

Share binary and ordered publication, remove the fallback index and ordinary predicate wrapper, and give lexical readiness checks one binding stack. Checked the single arm scanner, nested inline and catch lifetime cuts, retired guard purity state and capture projection publication through the existing HIR owner.

Proof9Branch, Proof9Channels and FinalScanProof reviewed the relevant correction paths. Cover9Code completed supplemental inspection on the expanded boundary. Accepted findings were fixed and verified at `e1bdf6f9bd`. See the [completed audits log](../../completed_audits_log.md) for integration checks and exclusions.
