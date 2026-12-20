# AUD-0196: Braced control flow — Diagnostics

- State: `closed`
- Kind: `Diagnostics`
- Area: `frontend.braced_control_flow` - Braced signatures, decisions, iteration, scopes and catches, channel syntax, constant evaluation and source migration.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `8978f348b7` against `d0664b8289`. `just validate` passed with 10,252 Rust outcomes, 4,409 project outcomes and clean docs. `just test-honesty-audit` found no hard violations.

## What was inspected

Body, arm, loop and trait boundaries through diagnostic reason codecs, renderers and exact-site cases. Frontend paths below are relative to `src/compiler_frontend/`. The review followed the changed control-flow boundary, not all behaviour of each consumer.

## Authorities read

AGENTS, the audit guide and Diagnostics checklist, report schema, style, testing and validation guidance, language cheatsheet, compiler invariants, Phase 9 of the syntax plan, progress and the routed language references for the inspected controls.

## Existing findings and active plans checked

Compared the open findings and bug queue, the audit log and prior Phase 8B Diagnostics audit AUD-0189. Phase 10 owns unified fields and Phase 12 the remaining names. Neither supersedes these findings.

## Findings

### AUD-0196-F01: Distinguish body semicolons

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: ast/statements/body_dispatch.rs:1016. Function and match bodies report top level at the semicolon.
- Counter-explanation tested: The root case is valid only for Module. Braced bodies have their own owner.
- Root owner and correction: Select by context and keep the root, template and expression reasons distinct.
- Validation: Check callable_stray_semicolon_rejected, diagnostic_match_semicolon_between_arms, diagnostic_statement_semicolon_before_return_rejected and diagnostic_top_level_stray_scope_close.

### AUD-0196-F02: Keep guarded loop labels

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: utilities/token_scan.rs:1225. The guard keyword replaces LoopBlock with IfBlock before the opening brace.
- Counter-explanation tested: The guard belongs to the repeated predicate, not a nested statement. The same applies across its continued condition.
- Root owner and correction: Keep the loop until its body opens.
- Validation: Check ordinary, continued and CRLF guarded loop EOF and brace labels.

### AUD-0196-F03: Explain malformed channel operations

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: ast/statements/channels.rs:385. A bare `>> worker` recommends a readiness offer.
- Counter-explanation tested: A standalone dispatch requires a call, not a `when` arm. Sends and receives need an endpoint.
- Root owner and correction: Distinguish the two missing operands before capability refusal.
- Validation: Check malformed_standalone_operations_have_operation_specific_reasons and channel_missing_endpoint_rejected.

### AUD-0196-F04: Name a shared head boundary

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: declaration_syntax/signature_members.rs:769. `wrong {This I32}` identifies a callback parameter.
- Counter-explanation tested: The delimiters coincide, but the member can be a trait receiver.
- Root owner and correction: Give both contexts neutral parameter or receiver guidance.
- Validation: Verify the trait receiver and a nested callback missing a comma at the second type.

### AUD-0196-F05: Point at missing body boundaries

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: ast/statements/branching.rs:246. `if true` followed by a new line and brace highlights `true`.
- Counter-explanation tested: The condition is valid. The logical break, not the first operand, ends the header.
- Root owner and correction: Return the actual boundary to the caller.
- Validation: Assert the span on newline, continued condition and retired colon controls.

### AUD-0196-F06: Name the guard selection conflict

- State: `closed`
- Kind: `Diagnostics`
- Evidence and cost: analysis/borrow_checker/transfer/access/conflicts.rs. A direct mutable argument received future alias guidance even without such an alias.
- Counter-explanation tested: Selection protection has an end on each guard edge and does not require a later read.
- Root owner and correction: Pass GuardSelection through the shared conflict codec and keep the two sites.
- Validation: Assert direct and alias guard wording in match_guard_subject_replacement_rejected.

## Checked and clean

Nested opener labels, malformed arm-colon recovery, subjectless dispatch and type checking still distinguish source and operational failures.

## Limitations

Static inspection of the changed boundary and selected callers, not an exhaustive corpus audit, runtime Channels, future Custom Types or full target qualification.

## Resolution and verification

Separate executable semicolons, retain loop ownership through guards, distinguish channel operands, use a neutral head boundary and label the stopping token. Checked body context, conditional stop tokens and the new guard-access diagnostic through compact storage and rendering.

Proof9Resume, Proof9Scan, Proof9Branch, Proof9Channels, FinalScanProof reviewed the relevant correction paths. Cover9Surface completed supplemental inspection on the expanded boundary. Accepted findings were fixed and verified at `e1bdf6f9bd`. See the [completed audits log](../../completed_audits_log.md) for integration checks and exclusions.
