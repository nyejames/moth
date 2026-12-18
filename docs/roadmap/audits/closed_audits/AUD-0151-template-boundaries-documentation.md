# AUD-0151: Template boundaries - documentation

- State: `complete`
- Kind: `Documentation`
- Area: `frontend.ast.required_template_calls` - structural capacity, call publication and loop capture and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `d7d3b8b9d7..aa633530c6` on `feature/wiring-official-handoff`. Gate 5: 2,538 scoped Rust tests passed, 1,101 distinct CLI controls (488 successes, 613 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

Changed Rust paths under `src/compiler_frontend/ast/`: `templates/tir/capacity_proof.rs`, `templates/tir/mod.rs`, `numeric_construction.rs`, `templates/create_template_node.rs`, `statements/numeric_body_completion.rs`, `const_values/binding.rs`, `const_values/const_execution/rewrite.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/template_body_parser.rs`, `templates/template_control_flow/mod.rs`, `templates/template_control_flow/validation.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/fold/control_flow.rs`, `templates/tir/preparation.rs`.

All 27 changed paths inspected through the delta, including all 14 AST Rust paths listed in the audit packet, both `template_loop_head_source_capture` fixture files and all 11 documentation paths. Additional implementation context: `src/compiler_frontend/ast/templates/tir/{slot_layout,slot_composition/{head_receiver,contributions,helpers}}.rs`, `src/compiler_frontend/hir/hir_expression/templates/render_append.rs`, `tests/cases/manifest.toml` and `index.md`.

## Authorities read

`AGENTS.md`, audit guide, Documentation checklist and recording instructions. `AGENTS.md`; audit guide, kind index, Documentation checklist and report rules; style, testing and validation guides; language overview and cheatsheet; compiler and data-layout designs; B8, B10–12, B19–26 and S10; canonical template slots, child wrappers, slot directives, const templates, caller and loop references; roadmap, Phase 5 and exit rules, post-syntax preparation Tasks 1–2; audit log, open findings, bug queue and AUD-0137/0140/0142/0144. Generated `docs/_release/docs/{templates,collections,progress,constants,template-directives}/index.html` inspected. Local evidence: audit packet, ledger, command log, Replay58 report, selected `contract5`, `head5`, `guard5`, `presence5` receipts, HTML primary and docs-build logs.

## Existing findings and active plans checked

[Prior AUD-0144](../closed_audits/AUD-0144-template-corrections-documentation.md), open findings, audit log and bug queue. Phase 5.8 of the syntax plan and its exit rules. Reuse earlier coverage outside the delta. Leave general readiness with post-syntax preparation.

## Findings

None.

## Checked and clean

- AUD-0144-F01 is corrected in the canonical template reference, compiler design and progress matrix. Header-first selection, first-entry capture of value-consuming arguments, zero trips and presence-only validation agree with routing, folding and HIR. The saved HTML primary passes with the distinguishing suffix `#;;#Yxx;posxx;pos/`. The owning loop still executes when only its aggregate is discarded.
- The fixed-collection reference and compiler design distinguish independent static proof from a skipped contribution's zero bound. The latter does not exempt nested fixed constructions, unentered head arguments or presence-only payloads. Saved bounded/unbounded controls and diagnostic assertions support this distinction without executing skipped calls.
- The completed parent owns structural-child proofs, including consumed sources hidden from replay. Independent expression obligations remain separate. The revised plan and progress statements do not claim general readiness or portable typed publication.
- Rendered template, collection and progress passages match their sources. The fixed `[1 Char]` example renders correctly, and the relevant slot and const-template links resolve.

## Limitations

Read-only delta review with saved gate evidence. No integrated qualification, throughput claim, Phase 6 system-wide review, map or typed-helper publication.
