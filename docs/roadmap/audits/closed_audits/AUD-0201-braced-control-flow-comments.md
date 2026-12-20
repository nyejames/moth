# AUD-0201: Braced control flow — Comments

- State: `closed`
- Kind: `Comments`
- Area: `frontend.braced_control_flow` - Braced signatures, decisions, iteration, scopes and catches, channel syntax, constant evaluation and source migration.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `8978f348b7` against `d0664b8289`. `just validate` passed with 10,252 Rust outcomes, 4,409 project outcomes and clean docs. `just test-honesty-audit` found no hard violations.

## What was inspected

Changed production landmarks and directly affected examples in the receiver, declaration, pattern, arm, preparation and header tests. Frontend paths below are relative to `src/compiler_frontend/`. The review followed the changed control-flow boundary, not all behaviour of each consumer.

## Authorities read

AGENTS, the audit guide and Comments checklist, report schema, style, testing and validation guidance, language cheatsheet, compiler invariants, Phase 9 of the syntax plan, progress and the routed language references for the inspected controls.

## Existing findings and active plans checked

Compared the open findings and bug queue, the audit log and prior Phase 8B Comments audit AUD-0194. Phase 10 owns unified fields and Phase 12 the remaining names. Neither supersedes these findings.

## Findings

### AUD-0201-F01: Explain declaration waits

- State: `closed`
- Kind: `Comments`
- Evidence and cost: ast/directive_wait.rs:1 and statements/declarations.rs:798 describe only mandatory directives or local retention.
- Counter-explanation tested: Ordinary local constants can suspend and independent initializer domains release their own numeric state.
- Root owner and correction: Document the actual retention, completion and release owners.
- Validation: Trace directive and declaration resume and four-call progress.

### AUD-0201-F02: Describe receiver completion

- State: `closed`
- Kind: `Comments`
- Evidence and cost: ast/statements/value_production/receiver/block_if.rs:1 describes a deleted colon parser. Related examples retain displaced arm notation.
- Counter-explanation tested: This finisher has no cursor. Braced dispatch and full_match.rs parse the bodies.
- Root owner and correction: Explain retention and result inference. Correct types, pattern and exhaustiveness examples.
- Validation: Compare receiver and match pattern owners with braced grammar and fixture results.

### AUD-0201-F03: Separate declaration closers from executable braces

- State: `closed`
- Kind: `Comments`
- Evidence and cost: declaration_syntax/signature_members.rs:480, header trait and choice tests, scalar_retained_nested_catch_receiver_runtime describe old callable or handler punctuation.
- Counter-explanation tested: Outer declaration shells retain semicolons here, unlike the callable and handler.
- Root owner and correction: Correct the descriptions without moving fixture sites.
- Validation: Check trait, choice, multiline callable and nested catch tests.

### AUD-0201-F04: Explain when guards read captures

- State: `closed`
- Kind: `Comments`
- Evidence and cost: hir/hir_statement/match_captures.rs described all assignments as arm-body operations.
- Counter-explanation tested: Inline guards substitute projections, but CFG guards define bindings on a pattern hit before effects.
- Root owner and correction: Describe both routes and remove obsolete arm example notation.
- Validation: Compare inline and CFG lowering with the HIR capture tests.

## Checked and clean

Callable and bracket capture, arm recovery and template operand retention describe the source of the retained facts.

## Limitations

Static inspection of the changed boundary and selected callers, not an exhaustive corpus audit, runtime Channels, future Custom Types or full target qualification.

## Resolution and verification

Correct wait ownership, receiver completion and declaration punctuation guidance. Checked the capture landmark against both guard paths and the neutral receiver description against the trait and callback parsers.

Proof9Resume, Proof9Branch and Proof9Scan reviewed the relevant correction paths. Cover9Surface completed supplemental inspection on the expanded boundary. Accepted findings were fixed and verified at `e1bdf6f9bd`. See the [completed audits log](../../completed_audits_log.md) for integration checks and exclusions.
