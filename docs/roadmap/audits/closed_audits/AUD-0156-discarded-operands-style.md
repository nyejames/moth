# AUD-0156: Discarded operands - style

- State: `complete`
- Kind: `Style`
- Area: `frontend.ast.required_template_calls` - discarded validation, static non-entry proof and expression depth and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `a1b06e7d99..57dda1eb78` on `feature/wiring-official-handoff`. 865 focused Rust tests, 12 HTML/HTML-Wasm outcomes across eight primaries, 278 CLI checks (108 accepted, 170 expected refusals including two malformed positional-arity controls), `just fmt-check`, `just clippy`, `target/debug/moth check docs --terse` and `target/debug/moth build docs --release` (95 files). All passed serially. No integrated qualification.

## What was inspected

Under `src/compiler_frontend/ast/`, `templates/{mod,template_folding,template_control_flow/validation,tests/ordered_construction_tests}.rs`, `templates/tir/{mod,capacity_proof,construction_context,expression_constness,expression_overlays,fold/control_flow,overlays,preparation,store,view}.rs`, `const_values/binding.rs`, `module_ast/emission/emitter.rs`, `expressions/expression_store.rs`; `tests/cases/ordered_named_slot_replay/{input/@entry.moth,expect.toml}` and all eight changed documentation/record paths.

## Authorities read

`AGENTS.md`, audit guide, kind index, Style checklist, recording rules. AGENTS, review skill, audit guide/Style checklist/report rules, style/testing/validation, cheatsheet and routed language references, compiler Stage 4/storage, B11/B19–26, S10, progress, roadmap and Phase 5/exit. Checked audit log, open findings, bug queue, AUD-0146/0148/0149/0150 and four predecessor audit notes.

## Existing findings and active plans checked

[Prior AUD-0149](../closed_audits/AUD-0149-template-boundaries-style.md), open findings, audit log and bug queue. Phase 5.9 and the exit controls in the syntax migration plan. Retain existing coverage outside the affected delta.

## Findings

None.

## Checked and clean

- `TirCallExecution::Initializer` owns a fresh `checked_skips` set per fold. The single insertion site explicitly combines complete view identity, body and optional aggregate head. All four non-entry branches propagate proof failures; selected iterations still resolve bindings and execute independently. This is static obligation tracking, not a fold-result cache. A separate key abstraction would add indirection without resolving positional ambiguity.
- The expression worklists preserve their distinct contracts. Template discovery and const classification reverse only newly appended children, preserving authored order. Discovery retains early success/error termination; classification carries policy per edge and continues after runtime-dependent siblings. Constant-path collection needs membership only. A shared generic walker would obscure these differences.
- `checks_const_payloads` expresses the required/prepared distinction consistently. Ordinary discarded headers bypass constant lookup without bypassing body or aggregate traversal. Storage and overlay descriptions identify both preparation and independent proof consumers.
- Focused tests distinguish unknown, fitting and oversized bounds, changing selections, deep arithmetic with later receivers and discarded range/collection headers. The existing integration primary adds an exact observable `(yes)` result without weakening earlier assertions.

## Limitations

Affected handoffs only. Read-only inspection and saved evidence. No integrated qualification or Phase 6 system-wide review.
