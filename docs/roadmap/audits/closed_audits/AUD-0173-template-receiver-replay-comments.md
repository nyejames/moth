# AUD-0173: Template receiver and replay comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.ast.template_receiver_replay` - Phase 6 changes from bracket and decorator intake through pending and applied receivers, immediate insert routing, slot layout and projection, formatting, TIR preparation, overlay normalisation and owned runtime handoff. Includes changed scheduling, capacity, diagnostics, tests and immediate HIR consumers. Excludes portable publication, folded maps, borrow convergence and independent splice aliasing.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `267827cb9a..a20017b1e8`. `just validate` passed on the audited tree with both accepted fixes (10,361 Rust tests and 4,351 project outcomes), as did formatting, Clippy, all 553 template outcomes, the documentation check and build and `just test-honesty-audit`. Serial debug checks, not release qualification.

## What was inspected

The cumulative packet `267827cb9a..a20017b1e8` in full: parser, TIR, checks, examples and specification changes. Current owners were read at each changed site, including `create_template_node.rs`, `template_body_parser.rs`, `template_head_parser/{child_decorators,head_expressions,head_parser}.rs`, `tir/{construction_context,handoff_materialization,slot_layout,store,wrapper_sets}.rs`, `tir/slot_composition/` and `template_slots/runtime_plan/sites.rs`. Unchanged coverage from the previous report was reused.

## Authorities read

Audit guide, the kind checklist and audit README. Syntax plan Phase 6 including 6.5. Compiler overview opening text, invariants and Stage 4 templates and TIR. Child wrappers, template slots and B11 in the unified bracket design. Style guide, cheatsheet, testing and validation routes.

## Existing findings and active plans checked

Phase 6 of the syntax plan, the bug queue, open findings and the coverage log. [AUD-0166](./AUD-0166-template-receiver-replay-comments.md) supplies unchanged coverage from `e58c867264` to `267827cb9a`. This review covers the later corrections and the approved rule that a loose fill inside a selected child does not receive the parent's decorator a second time.

## Findings

### AUD-0173-F01: Remove the stale equivalence claim from the wrapper-set module

- State: `closed`
- Kind: `Comments`
- Disposition: Candidate accepted. Fixed and independently verified. The module header lists only decorator composites, conditional slot-wrapper composition and overlay construction.

#### Evidence

`tir/wrapper_sets.rs:3` said the module owns wrapper-set equivalence after `wrapper_sets_are_equivalent` was deleted. Reuse now compares `existing.wrappers == wrappers` in `TemplateIrStore::push_or_reuse_wrapper_set`.

#### Counter-explanation tested

The module still composes and merges sets, so equivalence could be read loosely. It no longer implements or documents that rule.

#### Violated contract or cost

A reader looking for the reuse rule is sent to a module that does not contain it.

#### Root owner

The `tir/wrapper_sets.rs` module header.

#### Suggested correction

Drop the equivalence claim.

#### Fix scope and preserved invariants

Comment only.

#### Required validation

Compare the header with the module functions and `push_or_reuse_wrapper_set`.

#### Linked findings

None.

## Checked and clean

Runtime-plan cache comments match the plan-wide resolved set map and per-occurrence render roots. The 6.5 comments on slot placeholder wrapper edges, forwarding into the applied child set, conditional sets for contributions, contribution shapes, insert edges and the direct-child rule in `body_wrappers` match behaviour. Earlier AUD-0166 fixes remain accurate. No provisional wrapper, stored-member boundary or AST slot carrier descriptions remain.

## Limitations

Read-only review. Supplied validation was reused, not rerun by the auditor. Changed fixtures run on HTML only and HTML-Wasm prefix coverage is limited to the stored insert case. No release qualification.
