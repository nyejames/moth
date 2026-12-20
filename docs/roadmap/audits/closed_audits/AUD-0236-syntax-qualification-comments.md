# AUD-0236: Syntax qualification — Comments

- State: `closed`
- Kind: `Comments`
- Area: `contract.syntax_qualification` - Phase 14 deferred numeric receivers and catch validation, template diagnostics and Markdown, generic capture, projected allocation and borrow facts, editor grammar, consumer rebuilds and closure evidence.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `93cfe2c5f8` against `ca5acd5799`. `just validate` passed 10,393 Rust and 4,460 project outcomes plus docs. 775 focused tests, 66 outcomes per profile and 12 watcher generations per profile passed. `just clippy-features`, `just boracle` (513), `just test-honesty-audit` (339 advisory, zero hard or integrity findings), `just ci-gate-docs` and editor `npm run validate` with deterministic regeneration passed.

## What was inspected

AUD-0236 · Comments · `contract.syntax_qualification` · Complete for changed handwritten handoffs in `ca5acd5799..93cfe2c5f8`. Reviewed expression and numeric construction, fallible handling, template preparation and replay, Markdown and TIR formatting, constant projection and provenance, generic capture and materialisation, allocation-layer overlap, signature diagnostics, editor grammar, rebuild tests and project fixtures.

## Authorities read

Root rules, audit guide, Comments checklist, recording schema and style guide. Applied the qualification contracts for syntax and Custom Types, the integrated corpus ledger and relevant numeric, catch, template, generic, identity and borrow references. Generated parser C and separately sequenced work excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0236-F01: Correct the retained catch producer-order explanation

- State: `closed`
- Kind: `Comments`

- **Priority:** P2 · Confidence 0.98.
- **Evidence:** `src/compiler_frontend/ast/expressions/parse_expression.rs:950–955` describes typed producers in authored order. The revised `collect_call` at 1268–1290 records receiver and argument failures before the call's own error. The nearby catch-entry explanation at 659–667 still identifies a trailing fallible call or builtin `Error` as the source of handler facts. The patch deletes the former explanation of nested producer ownership.
- **Counter-explanation:** Authored order might mean evaluation order, but `outer(inner(n))` puts the outer token first and the inner producer first. The trailing-call description also cannot explain a collection carrying a custom error. The success contract and error binding are explicitly independent at 706–719.
- **Root and remedy:** Update the retained fragment summary and catch-entry comments to distinguish evaluation-order typed producers from postfix classification and terminal success shape. Explain that nested producers determine the error binding even without a fallible terminal call. Preserve all parsing, precedence and diagnostic behavior.
- **Witness and validation:** Compare `deferred_catch_labels_nested_producers_in_evaluation_order`, `deferred_collection_catch_preserves_nested_typed_producer` and `retained_postfix_validation_precedes_catch_conflicts` in `src/compiler_frontend/tests/frontend_pipeline_tests.rs` against the revised wording. No test changes needed.

### AUD-0236-F02: Document the slot-classification anchor ID domain

- State: `closed`
- Kind: `Comments`

- **Priority:** P2 · Confidence 0.95.
- **Evidence:** `src/compiler_frontend/ast/templates/template.rs:180–187` returns untyped `Vec<usize>` from `inline_slot_anchors` without specifying the index domain. `tir/formatter_view.rs:804–836` indexes the entire sequence's `inline_slots` directly using returned IDs, although each classification input can exclude a head prefix and begin after a structural barrier. Ordinary formatting instead assigns dense run-local anchor IDs at 973–990. Markdown currently returns the supplied ID unchanged at `styles/markdown/inline.rs:365`.
- **Counter-explanation:** `FormatterAnchorId` and `SlotBoundary` describe opaque identity and classification-only use, but neither explains why an input-piece ordinal or ordinary run-local anchor index is invalid here. A formatter implementing the trait from its declaration could classify a different child after a barrier.
- **Root and remedy:** Specify at the trait that the result contains only unchanged IDs of input `SlotBoundary` anchors, not input positions or dense anchor ordinals. Explain at the indexing operation that these IDs originate from the full sequence's child enumeration. Preserve the existing opaque-content boundary and ordinary run-local mapping.
- **Witness and validation:** Trace the head-skipping and structural-split paths against `markdown_keeps_slot_boundaries_outside_complete_code_spans` and `markdown_preserves_inline_code_across_named_slot_occurrences` in `ast/templates/tests/create_template_node/markdown_tests.rs`. Verify the wording against both ID constructors and the Markdown consumer; no behavior or test changes required.

## Checked and clean

Projection comments distinguish declaration identity from public routes and diagnostic sites from semantic equality. The projected-only proof explains why unknown allocation identity does not imply local-slot overlap. Generic capture distinguishes declaring-context executables from imported providers. Markdown explains line-local code recognition, opaque boundaries and diagnostic suppression during classification. Editor and rebuild witnesses identify their intended distinctions. Static inspection only; supplied validation evidence was not rerun. Generated files, separately sequenced work and untouched systems excluded. **Findings: two Comments candidates; no runtime defect asserted.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `eba1b30d72`. The catch owner distinguishes producer evaluation order, success shape and enclosing exits. The formatter contract names the unchanged input IDs and the TIR lookup explains their absolute child positions.

Independent correction review plus 334 affected Rust tests, 66 project outcomes and 12 watcher generations per profile, `just clippy`, `just source-audit` (zero findings) and `just ci-gate-docs` passed.
