# AUD-0144: Template corrections - documentation

- State: `complete`
- Kind: `Documentation`
- Area: `frontend.ast.required_template_calls` - ordinary staging corrections and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `bf0e29db3f..9561ad5789` on `feature/wiring-official-handoff`. Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

All 20 changed Rust paths under `src/compiler_frontend/ast/`: `const_values/const_execution/rewrite.rs`, `expressions/function_calls.rs`, `expressions/parse_expression_templates.rs`, `expressions/tests/function_call_tests.rs`, `field_access/parse_chain.rs`, `statements/body_dispatch.rs`, `statements/collections.rs`, `statements/loop_headers.rs`, `statements/never_call.rs`, `statements/numeric_body_completion.rs`, `statements/tests/declaration_tests.rs`, `statements/tests/loop_parsing_tests.rs`, `templates/create_template_node.rs`, `templates/tests/create_template_node/mod.rs`, `templates/tests/create_template_node/parser_tir_tests.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/preparation.rs`, `templates/tir/public_const_rebuild.rs`, `numeric_construction.rs`.

`tests/cases/const_function_does_not_fold_runtime_templates_success/{input/@entry.moth,expect.toml}`. `templates/{template_body_parser,tir/{refs,capacity_proof,expression_constness,render_unit,slot_layout,handoff_materialization,fold/control_flow,slot_composition/{head_receiver,helpers,contributions}}}.rs`, HIR `templates/render_append.rs`, positional guard fixtures and capture primary.

## Authorities read

`AGENTS.md`, audit guide, Documentation checklist and recording instructions. Style, testing and validation routes, compiler overview (Stage 4), data layout, B11 and B19–26, S10, progress, cheatsheet and applicable canonical templates, calls, constants and loops. B10, slot directives, compiled documentation and corresponding progress page.

## Existing findings and active plans checked

[Prior AUD-0137](../closed_audits/AUD-0137-template-staging-documentation.md), open findings, audit log and bug queue. Syntax Phase 5 and exit criteria; post-syntax preparation stays separate. Phase 5 ordinary staging corrections and direct consumers. The coverage through `bf0e29db3f` stands outside this delta.

## Findings

### AUD-0144-F01: Limit loop capture to value-consuming head arguments

- State: `closed`
- Kind: `Documentation`

#### Evidence

The new paragraph says the loop captures **any other argument** in its head and still evaluates those arguments when the body emits nothing. A positional argument targeting a guard-only key is an exception. For example, with `guard #String = [:[$supplied 1:Y][$slot]]`, `[guard, trace(~seen, "pos"), loop 0 to 1:x]` routes `trace` to positional key 1 and the aggregate to the default slot. The argument validates but its runtime effect must not execute.

**Trace:** `slot_layout.rs:243–255,351–392` includes positional guard keys in loose routing. `slot_composition/head_receiver.rs:254–279` routes the arguments and aggregate together. `contributions.rs:190–216` removes payloads without value consumers before `helpers.rs:263–280` chooses runtime planning. HIR `render_append.rs:658–710` captures only surviving sources.

#### Counter-explanation tested

The surrounding guard-only `$in` paragraph covers a loop *inside* a discarded insert, not a discarded positional argument alongside an owning loop. `template-slots.mtf:188–210`, the slot directive reference and B10 establish the broader exception. Evidence that positional guards require value consumption or cannot coexist with a loop would disprove this trace.

#### Violated contract or cost

A guard-only key guarantees presence, never evaluation of its payload. Unqualified capture promises the wrong effect.

#### Root owner

`docs/docs/templates/template-control-flow.mtf:116–120` and corresponding design and progress descriptions.

#### Suggested correction

Limit first-entry capture to retained value arguments. Guard-only payloads validate but do not run.

#### Fix scope and preserved invariants

Keep owning-loop effects, mandatory declarations, header-first order, zero trips and aggregate-only wrappers.

#### Required validation

Compare a positional guard with a value-slot twin. Inspect rendered pages and retained loop witnesses.

#### Linked findings

AUD-0137-F01.

## Triage

Accepted. Both schedules of the positional guard normal and zero-trip twins skip the division; a consumed argument fails on entry. Qualify only the capture set. Verify with the runtime effect case.

## Resolution

Accepted, fixed and independently verified at `aa633530c6`. The canonical control-flow page, progress and compiler design now distinguish entry capture from checking a presence-only positional. The exact HTML fixture adds `#;;#Yxx;posxx;pos/`: neither source runs at zero, only the value-consuming source runs on entry. Both schedules pass the guard-only case and reject the consumed division on entry. Independent replays covered 140 controls (70 schedule pairs), including first failures and authored spans.

Gate 5: 2,538 scoped Rust tests passed, 1,101 distinct CLI controls (488 successes, 613 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## Checked and clean

AUD-0137-F01’s original ordering defect is corrected across design, progress, canonical reference and rendered pages. Header failure precedes capture; entered non-emitting loops capture retained arguments; proven zero trips skip them. The three correctness corrections, directive-specific overlap guidance, named routing and exact grouped output agree with recorded outcomes. Exact-view retirement and registration-order draining preserve independent pending diagnostics in both schedules. The nested-call queue lead correctly remains unmeasured.

## Limitations

Read-only delta inspection and retained validation evidence. No new execution, timing claim, global Phase 6 simplification, map or typed-helper publication or integrated qualification.
