# AUD-0154: Discarded operands - redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.ast.required_template_calls` - discarded validation, static non-entry proof and expression depth and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `a1b06e7d99..57dda1eb78` on `feature/wiring-official-handoff`. 865 focused Rust tests, 12 HTML/HTML-Wasm outcomes across eight primaries, 278 CLI checks (108 accepted, 170 expected refusals including two malformed positional-arity controls), `just fmt-check`, `just clippy`, `target/debug/moth check docs --terse` and `target/debug/moth build docs --release` (95 files). All passed serially. No integrated qualification.

## What was inspected

Changed owners under `src/compiler_frontend/ast/`: `templates/template_control_flow/validation.rs`, `templates/tir/preparation.rs`, `templates/template_folding.rs`, `templates/tir/capacity_proof.rs`, `templates/tir/store.rs`, `templates/tir/expression_overlays.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/tir/expression_constness.rs`. All 18 changed paths via diff. Additional context under `src/compiler_frontend/ast/`: `templates/{mod,tir/{mod,view,construction_context,fold/control_flow,slot_composition/{helpers,contributions}}}.rs`, `expressions/expression_store.rs`, `const_values/{binding,const_execution/execute}.rs`, `module_ast/emission/emitter.rs`; `tests/cases/manifest.toml`.

## Authorities read

`AGENTS.md`, audit guide, kind index, Redundancy checklist, recording rules. AGENTS, review skill, audit guide/kind/report routes, AUD-0154 reservation, AUD-0147, AUD-0146/0148/0150 dispositions, audit log, open findings, bug queue, roadmap, Phase 5/exit, compiler Stage 4 and storage invariants, B11/B19–26, S10, language overview/cheatsheet and relevant canonical references, progress, style/testing/validation. Cross-checked all four predecessor reports and saved `review59/{commands.log,rust3.log,pairs3.tsv,depth3.tsv,headers3.tsv}` evidence.

## Existing findings and active plans checked

[Prior AUD-0147](../closed_audits/AUD-0147-template-boundaries-redundancy.md), open findings, audit log and bug queue. Phase 5.9 and the exit controls in the syntax migration plan. Retain existing coverage outside the affected delta.

## Findings

None.

## Checked and clean

- `PreparationWalk::checks_const_payloads` owns eligibility. The two early exits protect different entry points: completed-expression classification and loop-header constant-path collection before classification. Removing either would expose ordinary discarded operands to unnecessary work. Structural body, aggregate-head and retained numeric validation remain necessary.
- The recursive preparation collector and expression walkers were replaced, not preserved behind adapters. Template discovery supports authored-order early termination; const classification propagates per-edge eligibility and continues after runtime-dependent siblings; header collection computes restricted membership only. The selected fold’s similarly named collector instead supports numeric substitution and provenance. These are not interchangeable.
- Presence-only storage remains shared by preparation and independent capacity proof. Composition removes discarded payloads before runtime planning. The shared header visitor accepts structural or effective expressions according to its caller.
- `checked_skips` belongs to one initializer fold, keyed by exact view, body and optional head. It neither replaces active traversal guards nor caches selection, bindings, emissions or live executor state. All four non-entry branches consume it. The changing-selector regression distinguishes proof reuse from execution reuse.
- The added diagnostic, depth and HTML controls exercise distinct failure paths rather than reproducing existing skipped-body and loop-prefix assertions.

## Limitations

Affected handoffs only. Read-only inspection and saved evidence. No integrated qualification or Phase 6 system-wide review.
