# AUD-0142: Template corrections - style

- State: `complete`
- Kind: `Style`
- Area: `frontend.ast.required_template_calls` - ordinary staging corrections and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `bf0e29db3f..9561ad5789` on `feature/wiring-official-handoff`. Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

All 20 changed Rust paths under `src/compiler_frontend/ast/`: `const_values/const_execution/rewrite.rs`, `expressions/function_calls.rs`, `expressions/parse_expression_templates.rs`, `expressions/tests/function_call_tests.rs`, `field_access/parse_chain.rs`, `statements/body_dispatch.rs`, `statements/collections.rs`, `statements/loop_headers.rs`, `statements/never_call.rs`, `statements/numeric_body_completion.rs`, `statements/tests/declaration_tests.rs`, `statements/tests/loop_parsing_tests.rs`, `templates/create_template_node.rs`, `templates/tests/create_template_node/mod.rs`, `templates/tests/create_template_node/parser_tir_tests.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/preparation.rs`, `templates/tir/public_const_rebuild.rs`, `numeric_construction.rs`.

`tests/cases/const_function_does_not_fold_runtime_templates_success/{input/@entry.moth,expect.toml}`. Additional AST files (`.rs`): `mod`, `const_eval/mod`, `expressions/{parse_expression,eval_expression/evaluator}`, `field_access/receiver_calls/source_methods`, `templates/{mod,tests/create_template_node/control_flow_tests,tir/{mod,refs,capacity_proof,expression_constness,fold/reducer}}`.

## Authorities read

`AGENTS.md`, audit guide, Style checklist and recording instructions. Style, testing and validation routes, compiler overview (Stage 4), data layout, B11 and B19–26, S10, progress, cheatsheet and applicable canonical templates, calls, constants and loops.

## Existing findings and active plans checked

[Prior AUD-0135](../closed_audits/AUD-0135-template-staging-style.md), open findings, audit log and bug queue. Syntax Phase 5 and exit criteria; post-syntax preparation stays separate. Phase 5 ordinary staging corrections and direct consumers. The coverage through `bf0e29db3f` stands outside this delta.

## Findings

### AUD-0142-F01: Separate root ownership from the binary operand test

- State: `closed`
- Kind: `Style`

#### Evidence

`RewriteWalk::complete` combines two distinct reasons to skip opportunistic folding in a single `else if`: the outer evaluator owns root folding, whereas a non-root numeric binary or comparison can avoid revisiting a changed, still-dynamic operand. The latter embeds a guarded alternative pattern, Dec exclusion, positional zip, ID comparison and nested operation match in one expression.

For `n + one() + n + n`, the inner addition still needs an attempt because `one()` becomes constant; the next addition can skip because its changed left operand remains dynamic; the root skips independently. A maintainer must reconstruct all three cases from the compressed predicate. Checking merely whether either operand is dynamic would lose the changed-child distinction.

#### Counter-explanation tested

Keeping this decision alongside the fold branches is appropriate, and the explanatory comment is useful. Neither requires packing the positional invariant and policy into the same macro guard. A named existing equivalent predicate would disprove the need for another local step; none was identified.

#### Violated contract or cost

The combined guard makes it hard to distinguish changing a child from finding an arbitrary dynamic operand.

#### Root owner

`ast/const_values/const_execution/rewrite.rs:1184–1189`, `RewriteWalk::complete`.

#### Suggested correction

Keep root ownership explicit. Name the non-root predicate without adding a parallel operator policy.

#### Fix scope and preserved invariants

Retain required-content checks, Dec exponent handling, failure order and provenance.

#### Required validation

Exercise mixed and constant chains, comparisons, Dec and authored failure pairs; inspect final root handoff.

#### Linked findings

AUD-0132-F01, AUD-0133-F02.

## Triage

Accepted. Make the changed-runtime-operand condition readable separately from root ownership, preserving the same positions and exponent check.

## Resolution

Accepted, fixed and independently verified at `aa633530c6`. The numeric eligibility predicate compares the two changed positions separately from root ownership. Required content retains priority and Dec power still owns exponent validation. Independent static inspection confirmed the unchanged fold boundary. Independent replays covered 140 controls (70 schedule pairs), including first failures and authored spans.

Gate 5: 2,538 scoped Rust tests passed, 1,101 distinct CLI controls (488 successes, 613 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## Checked and clean

- AUD-0135-F01/F02 corrected: structured schedule invariant and imports at every cited staging site.
- Expression-only replay, statement placement, widening through both coercion representations and declaration-specific refusal are explicit. The three Correctness witnesses agree across retained before/after receipts.
- Exact-reference retirement separates keyed membership from deterministic drainage. The independent reversed-order controls retain the first authored error. Overlay inheritance and repeated-site completion remain distinct.
- Phase 6 file splitting and the queued nested-call efficiency lead are not new Style findings.

## Limitations

Read-only delta inspection and retained validation evidence. No new execution, timing claim, global Phase 6 simplification, map or typed-helper publication or integrated qualification.
