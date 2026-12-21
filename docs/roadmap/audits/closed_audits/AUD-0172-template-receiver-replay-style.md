# AUD-0172: Template receiver and replay style

- State: `complete`
- Kind: `Style`
- Area: `frontend.ast.template_receiver_replay` - Phase 6 changes from bracket and decorator intake through pending and applied receivers, immediate insert routing, slot layout and projection, formatting, TIR preparation, overlay normalisation and owned runtime handoff. Includes changed scheduling, capacity, diagnostics, tests and immediate HIR consumers. Excludes portable publication, folded maps, borrow convergence and independent splice aliasing.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `267827cb9a..a20017b1e8`. `just validate` passed on the audited tree with both accepted fixes (10,361 Rust tests and 4,351 project outcomes), as did formatting, Clippy, all 553 template outcomes, the documentation check and build and `just test-honesty-audit`. Serial debug checks, not release qualification.

## What was inspected

The cumulative packet `267827cb9a..a20017b1e8` in full: parser, TIR, checks, examples and specification changes. Current owners were read at each changed site, including `create_template_node.rs`, `template_body_parser.rs`, `template_head_parser/{child_decorators,head_expressions,head_parser}.rs`, `tir/{construction_context,handoff_materialization,slot_layout,store,wrapper_sets}.rs`, `tir/slot_composition/` and `template_slots/runtime_plan/sites.rs`. Unchanged coverage from the previous report was reused.

## Authorities read

Audit guide, the kind checklist and audit README. Syntax plan Phase 6 including 6.5. Compiler overview opening text, invariants and Stage 4 templates and TIR. Child wrappers, template slots and B11 in the unified bracket design. Style guide, cheatsheet, testing and validation routes.

## Existing findings and active plans checked

Phase 6 of the syntax plan, the bug queue, open findings and the coverage log. [AUD-0165](./AUD-0165-template-receiver-replay-style.md) supplies unchanged coverage from `e58c867264` to `267827cb9a`. This review covers the later corrections and the approved rule that a loose fill inside a selected child does not receive the parent's decorator a second time.

## Findings

### AUD-0172-F01: Name the two outer-layer decisions in runtime handoff

- State: `closed`
- Kind: `Style`
- Disposition: Candidate accepted. Fixed and independently verified. The early return names whether the ordered body already owns its wrapper and whether an outer layer is needed. Behaviour is unchanged.

#### Evidence

`tir/handoff_materialization.rs:301-305` returned early on an unparenthesised `&&` and `||` expression split across lines, so the last `&&` read as binding the whole condition.

#### Counter-explanation tested

Rust precedence is defined and the comment below explains that text wrappers and fixed bounds wrap the whole application. Neither makes the grouping local to the branch.

#### Violated contract or cost

A misread grouping could skip a fixed-text or conditional wrapper or wrap an ordered application twice.

#### Root owner

`RuntimeHandoffMaterializer::materialize_template_body`.

#### Suggested correction

Name both facts and return on `ordered_body_owns_wrapper || !needs_outer_layer`.

#### Fix scope and preserved invariants

No change to the body construction or wrapper order.

#### Required validation

Runtime handoff tests for ordered output with and without a runtime plan, text with ordered capture sources and fixed text bounds.

#### Linked findings

None.

## Checked and clean

The 6.5 removals leave no stale wrapper or stored-member names. Intake root entries, replay operands and values, inspected edges and pending declaration fields make ownership and failure lanes explicit. Capture and loop naming, shared wrapper-set resolution, slot forwarding, insert-edge naming and test ownership are consistent.

## Limitations

Read-only review. Supplied validation was reused, not rerun by the auditor. Changed fixtures run on HTML only and HTML-Wasm prefix coverage is limited to the stored insert case. No release qualification.
