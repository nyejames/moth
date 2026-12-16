# AUD-0158: Discarded operands - documentation

- State: `complete`
- Kind: `Documentation`
- Area: `frontend.ast.required_template_calls` - discarded validation, static non-entry proof and expression depth and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `a1b06e7d99..57dda1eb78` on `feature/wiring-official-handoff`. 865 focused Rust tests, 12 HTML/HTML-Wasm outcomes across eight primaries, 278 CLI checks (108 accepted, 170 expected refusals including two malformed positional-arity controls), `just fmt-check`, `just clippy`, `target/debug/moth check docs --terse` and `target/debug/moth build docs --release` (95 files). All passed serially. No integrated qualification.

## What was inspected

`docs/docs/progress/@entry.moth:257`, rendered `docs/_release/docs/progress/index.html:1254`, Phase 5 status and 5.9 in `docs/roadmap/plans/moth-new-syntax-implementation-plan.md`, `docs/bug-reports.md`, roadmap, audit log, open findings and AUD-0146/0148/0150 dispositions.

Implementation context under `src/compiler_frontend/ast/`: `const_eval/mod.rs`, `expressions/expression_store.rs`, `templates/{template_control_flow/validation,template_folding,tests/ordered_construction_tests,tir/{preparation,expression_constness,capacity_proof,store,expression_overlays,fold/control_flow}}.rs`. Also builtin cast policy, `tests/cases/manifest.toml` and `ordered_named_slot_replay/{input/@entry.moth,expect.toml}`.

## Authorities read

`AGENTS.md`, audit guide, kind index, Documentation checklist, recording rules. AGENTS, audit guide, Documentation checklist and recording routes, language overview and cheatsheet, canonical casts, constant folding/templates, slots and fixed collections, compiler invariants and Stage 4, B11/B19–26, S10, style/testing/validation routes. Checked predecessor Correct/Perf/Tests/Comments reports and supplied paired/depth evidence.

## Existing findings and active plans checked

[Prior AUD-0151](../closed_audits/AUD-0151-template-boundaries-documentation.md), open findings, audit log and bug queue. Phase 5.9 and the exit controls in the syntax migration plan. Retain existing coverage outside the affected delta.

## Findings

None.

## Checked and clean

Presence-only payloads remain subject to validation, but ordinary discarded expressions do not require const-foldable casts. Required arguments and initializers retain strict eligibility: both schedules accept the ordinary `Error → String` witness and reject the required cast controls with `MOTH-RULE-0083`. The HTML primary expects `(yes)`. The progress correction accurately distinguishes runtime arguments without promising required-cast or additional backend support. The malformed numeric controls are not supporting evidence.

The plan correctly distinguishes static non-entry proof reuse from selector execution and emitted values. Ordered expression discovery and required classification retain diagnostic order. The separate constant-path membership walk does not select or execute operands.

## Limitations

Affected handoffs only. Read-only inspection and saved evidence. No integrated qualification or Phase 6 system-wide review.
