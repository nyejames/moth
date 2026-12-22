# AUD-0235: Syntax qualification — Style

- State: `closed`
- Kind: `Style`
- Area: `contract.syntax_qualification` - Phase 14 deferred numeric receivers and catch validation, template diagnostics and Markdown, generic capture, projected allocation and borrow facts, editor grammar, consumer rebuilds and closure evidence.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `93cfe2c5f8` against `ca5acd5799`. `just validate` passed 10,393 Rust and 4,460 project outcomes plus docs. 775 focused tests, 66 outcomes per profile and 12 watcher generations per profile passed. `just clippy-features`, `just boracle` (513), `just test-honesty-audit` (339 advisory, zero hard or integrity findings), `just ci-gate-docs` and editor `npm run validate` with deterministic regeneration passed.

## What was inspected

AUD-0235 · Style · `contract.syntax_qualification` · `ca5acd5799..93cfe2c5f8`. Reviewed the changed handwritten frontend, borrow checker, generic materialisation, formatter, diagnostic and editor grammar handoffs and their regression witnesses.

## Authorities read

Root rules, audit guide, Style checklist, recording schema and style guide. Applied the qualification contracts for syntax and Custom Types, the integrated corpus ledger and relevant numeric, catch, template, generic, identity and borrow references. Generated parser C and separately sequenced work excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0235-F01: Keep formatter anchor identity typed through slot classification

- State: `closed`
- Kind: `Style`

- **Priority:** P2 · Candidate.
- **Evidence:** `src/compiler_frontend/ast/templates/template.rs:181–186` returns `Vec<usize>` from `inline_slot_anchors`. `styles/markdown/inline.rs:359–367` strips `FormatterAnchorId` to `.0`, `styles/markdown/mod.rs:84–89` compares raw numbers, and `tir/formatter_view.rs:805–812` indexes `inline_slots` directly. The classification pass issues IDs from absolute child positions at line 836, whereas normal formatting issues dense opaque-only IDs at lines 989–993. A reader must recover which numbering applies from the distant producer. Normal formatter reconstruction instead retains the typed ID until its checked side-table lookup at lines 1147–1155.
- **Counterargument:** Both passes currently preserve their own numbering and Markdown returns only IDs received from the compiler. That explains why the cases pass, but not why the classification API discards the existing identity type or accepts arbitrary offsets indistinguishable from atom positions. No current source-triggered crash is claimed.
- **Root and correction:** The formatter classification contract should carry `FormatterAnchorId` through Markdown's accumulator, comparisons and return value. Unwrap only at the TIR-owned lookup, using the established checked internal-failure path. Preserve absolute classification positions, dense final-run numbering, structural barriers and authored order. No new ID type or formatter pass is needed.
- **Witness and validation:** The existing repeated-slot heading and link-boundary cases in `ast/templates/tests/create_template_node/markdown_tests.rs` contain text and multiple opaque occurrences, so child positions and opaque ordinals differ. Run those cases, the stored-empty-insert control and formatter adapter tests; preserve exact rendered output and diagnostic spans.

## Checked and clean

Numeric retention and failure summaries now use named states rather than lossy booleans and positional tuples. Catch diagnostics share a constructor and preserve producer order. Projected-only evidence remains distinguishable from incomplete address coverage at overlap dispatch. Imported constant reuse is keyed by declaration origin, and diagnostic sites are excluded from semantic equality. Editor binding and signature variants share recursive grammar construction. Consumer fixtures distinguish hidden-default changes, routed allocation identity and private helper resolution. Read-only review; supplied validation was not rerun. Generated parsers, untouched systems and separately sequenced work excluded. **Complete for the assigned handoffs; one Style candidate.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `eba1b30d72`. Classification carries FormatterAnchorId to the checked TIR lookup; nested list instances are matched by ID, not traversal order.

Independent correction review plus 334 affected Rust tests, 66 project outcomes and 12 watcher generations per profile, `just clippy`, `just source-audit` (zero findings) and `just ci-gate-docs` passed.
