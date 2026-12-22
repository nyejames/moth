# AUD-0140: Template corrections - redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.ast.required_template_calls` - ordinary staging corrections and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `bf0e29db3f..9561ad5789` on `feature/wiring-official-handoff`. Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

All 20 changed Rust paths under `src/compiler_frontend/ast/`: `const_values/const_execution/rewrite.rs`, `expressions/function_calls.rs`, `expressions/parse_expression_templates.rs`, `expressions/tests/function_call_tests.rs`, `field_access/parse_chain.rs`, `statements/body_dispatch.rs`, `statements/collections.rs`, `statements/loop_headers.rs`, `statements/never_call.rs`, `statements/numeric_body_completion.rs`, `statements/tests/declaration_tests.rs`, `statements/tests/loop_parsing_tests.rs`, `templates/create_template_node.rs`, `templates/tests/create_template_node/mod.rs`, `templates/tests/create_template_node/parser_tir_tests.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/preparation.rs`, `templates/tir/public_const_rebuild.rs`, `numeric_construction.rs`.

`tests/cases/const_function_does_not_fold_runtime_templates_success/{input/@entry.moth,expect.toml}`. Extra AST context: `mod`, `const_eval/mod`, `const_values/{required_calls,resolver,const_execution/execute}`, `expressions/{expression_rewrite,parse_expression,eval_expression/evaluator}`, `field_access/receiver_calls/source_methods`, `module_ast/{scope_context,finalization/normalize_ast}`, `templates/{mod,template_body_parser,template_head_parser/control_flow_suffix,tests/create_template_node/control_flow_tests,tir/{mod,refs,view,construction_context,capacity_proof,expression_sites,expression_constness,fold/reducer,handoff_materialization}}`.

## Authorities read

`AGENTS.md`, audit guide, Redundancy checklist and recording instructions. Style, testing and validation routes, compiler overview (Stage 4), data layout, B11 and B19–26, S10, progress, cheatsheet and applicable canonical templates, calls, constants and loops.

## Existing findings and active plans checked

[Prior AUD-0133](../closed_audits/AUD-0133-template-staging-redundancy.md), open findings, audit log and bug queue. Syntax Phase 5 and exit criteria; post-syntax preparation stays separate. Phase 5 ordinary staging corrections and direct consumers. The coverage through `bf0e29db3f` stands outside this delta.

## Findings

### AUD-0140-F01: Reuse ordinary expressions when selection leaves the same context

- State: `closed`
- Kind: `Redundancy`

#### Evidence

`src/compiler_frontend/ast/const_values/const_execution/rewrite.rs:701–706`, `templates/tir/expression_overlays.rs:202–207`.

With `divide #{n I32 -> I32: return 6 // n}` and `read {n I32 -> [I32]: return [:[n][if false:[divide(0)]]]}`, the structural dependency walk visits the inactive body. The ordinary schedule retains `n` and `false` unchanged and skips `divide`. The new site filter therefore publishes no replacements; `replace_expression_overlay_entries` returns the original context. Nevertheless `finish_ordinary_template` equates schedule presence with change. Runtime `n` prevents folding, so lines 752–760 promote an identical template into a new expression row. `expression_rewrite.rs:10–70` copies occurrence and failure facts and appends a new candidate; `evaluator.rs:146–166` consequently re-enters opportunistic folding. Before this delta the identity overrides actually changed the context.

#### Counter-explanation tested

Selection, eligibility, effective capacity proof and retirement remain necessary. None requires duplicating an unchanged ordinary expression after unsuccessful publication. A distinct occurrence obligation, nonempty effective delta or changed metadata would disprove this trace.

#### Violated contract or cost

Unchanged expressions get new rows, metadata copies and a redundant evaluator visit.

#### Root owner

`RewriteWalk::finish_ordinary_template`.

#### Suggested correction

Compare the installed context to the original after scheduling.

#### Fix scope and preserved invariants

Keep successful publication, required arguments, inherited overlays, eligibility, proof and retirement.

#### Required validation

Compare skipped-only mixed text and ordered cases against selected, inherited, numeric and required-argument twins under both schedules.

#### Linked findings

AUD-0132-F02.

## Triage

Accepted. A schedule with no effective change still requires validation, proof and possible folding, but not a fresh expression row. A required argument must still materialise the original occurrence.

## Resolution

Accepted, fixed and independently verified at `aa633530c6`. `finish_ordinary_template` tests the installed context against the intake, still validates capacity and tries folding. An unchanged runtime view keeps its expression. A required argument still goes through materialisation; both schedules preserve the skipped call, and the selected twin diagnoses division by zero. Independent replays covered 140 controls (70 schedule pairs), including first failures and authored spans.

Gate 5: 2,538 scoped Rust tests passed, 1,101 distinct CLI controls (488 successes, 613 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## Checked and clean

AUD-0133-F01/F02 are corrected: immediate identical `Value` preparation is reused; ordinary roots fold once after provenance. Required content, executable-aware eligibility, live bindings, Dec exponents and changed nested operators retain separate duties. Typed replay and inference drafts remain distinct. The queue's lazy exact-reference membership and ordered drain serve different operations; saved witnesses preserve independent first failures and corrected catch, signed-zero and capacity outcomes. Nested runtime-call prefix work remains separately queued.

## Limitations

Read-only delta inspection and retained validation evidence. No new execution, timing claim, global Phase 6 simplification, map or typed-helper publication or integrated qualification.
