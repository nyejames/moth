# AUD-0137: Ordinary template staging - documentation

- State: `complete`
- Kind: `Documentation`
- Area: `frontend.ast.required_template_calls` - Phase 5 delta: mandatory operands, ordinary staging, selected replay, typed numeric and runtime handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `4929e206f6..bf0e29db3f` on `feature/wiring-official-handoff`. 2,269 scoped Rust tests passed, 467 CLI inputs (218 valid, 249 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy` and docs check and release build (95 files). Integrated qualification not run.

## What was inspected

Scoped patch and relevant AST sections in `src/compiler_frontend/ast/{ast_nodes,const_values/{binding,resolver,const_execution/rewrite},expressions/{eval_expression/evaluator,function_calls,parse_expression,parse_expression_templates},field_access/parse_chain,module_ast/scope_context,numeric_construction,statements/{collections,never_call,numeric_body_completion},templates/{template_head_parser/directive_args,template_slots/runtime_plan/sources,tir/{expression_overlays,preparation,fold/reducer,handoff_materialization},tests/ordered_construction_tests}}.rs`; `compiler_messages/{diagnostics/{families/choices_control_flow,reason_keys,reasons},render/templates}.rs`; `tests/cases/manifest.toml` and `{cast_user_same_file_string_success,const_function_does_not_fold_runtime_templates_success,template_loop_head_source_capture}/{input/@entry.moth,expect.toml}`.

**Retained evidence:** Under `tmp/syntax-phase4-9e725c70/`, `p5exit-c36204da83/{audit-packet.md,ledger.md,order0.tsv}`, `p55-79c5141073/{ledger.md,result3.tsv}`, `p56-f5b9288c1f/{delta-audit.md,ledger.md,commands.log,result9.tsv,extra8.tsv,extra9.tsv,emit7.tsv,keys9.tsv,docs-build9.log,gate9-const_function_does_not_fold_runtime_templates_success.log}` and the `test_loop_{header,omitted,zero}_plain`, `key_named_isolated`, `test_map_staged_plain` source probes.

## Authorities read

`AGENTS.md`, audit guide, Documentation checklist and recording rules. `AGENTS.md`, `index.md`, `docs/{compiler-design-overview,compiler-data-layout-design,unified-bracket-construction-design,moth-surface-syntax-design,bug-reports}.md`; `docs/developer-docs/{language/overview,style-guide/{style-guide,testing,validation}}.mtf`; `docs/docs/{cheatsheet/moth-language-cheatsheet,templates/{template-basics,template-slots,child-wrappers,template-control-flow},template-directives/{slots,child-wrapping,template-directives},constants/{constant-bindings,constant-folding,const-templates},functions/{calls-and-access,parameters-and-defaults},loops/{conditional-loops,collection-loops,range-loops},collections/hash-maps}.mtf`; progress source and generated progress page. `docs/roadmap/{audit-guide,audit-log,open-audit-findings,completed_audits_log,roadmap,audit-kinds/{README,documentation},audits/README,audits/{closed_audits/AUD-0130-template-completion-documentation,open_audits/AUD-0137-template-staging-documentation},plans/{moth-new-syntax-implementation,frontend-preparation-after-syntax}-plan}.md`.

## Existing findings and active plans checked

Syntax migration Phase 5, [AUD-0130](../closed_audits/AUD-0130-template-completion-documentation.md), the coverage log and bug queue. Prior coverage through `4929e206f6` stands outside this delta.

## Findings

### AUD-0137-F01: Qualify written-order execution for template loop heads

- State: `closed`
- Kind: `Documentation`

#### Evidence

`docs/docs/progress/@entry.moth:257`, `docs/compiler-design-overview.md:659-663`.

The new prose promises that selected calls execute once in written order, explicitly including templates. A same-head loop has an important exception: its header determines entry **before** earlier-written head arguments execute. On entry those arguments run once before the body, even if every iteration produces structural no-output. A proven zero trip skips them entirely.

`test_loop_header_plain/@entry.moth` contains `[frame, divide(0), loop 0 to overflow(1):ok]`. Gate 9 `extra9.tsv:56,204` reports integer overflow, not the earlier-written division. `test_loop_omitted_plain/@entry.moth` changes the range to `0 to 1` and body to `[if false:x]`; `extra9.tsv:59,207` reports division by zero despite no emitted aggregate. Both declaration schedules agree. `expression_overlays.rs:1335-1352,1408-1416` collects the header before selection, captures the head on entry and then visits the body. `ordinary_loop_captures_follow_header_and_precede_body_only_on_entry` and `const_head_effects_begin_on_entry_even_without_emission` enforce the distinction.

#### Counter-explanation tested

“Selected” could implicitly mean after the controlling header, and the existing control reference describes header evaluation before iteration. However, neither the new general promise nor `template-control-flow.mtf:108-131` explains the ordering of earlier-written head arguments relative to that header or distinguishes their capture from output-conditioned wrapper application. A reader following written order predicts the wrong first diagnostic. An existing explicit first-entry rule covering these operands or opposite accepted owner decision would disprove this finding; neither was found.

#### Violated contract or cost

Written order alone predicts the wrong first error for a same-head loop.

#### Root owner

`template-control-flow.mtf`, compiler design and progress.

#### Suggested correction

Make the header and first-entry capture order explicit.

#### Fix scope and preserved invariants

Keep named argument order, mandatory operands, guard-only laziness, dynamic completion and zero trip semantics. No policy change.

#### Required validation

Check header, omitted-output and zero-trip controls, the integration loop capture primary and rendered docs.

#### Linked findings

AUD-0134-F03.

## Triage

Accepted against `bf0e29db3f`. Explain first-entry order and zero trips in the reference and qualify the two overbroad claims. This records established behaviour, not a new exception.

## Resolution

Accepted, fixed and independently checked against `9561ad5789`. The control reference, compiler design and progress distinguish loop header evaluation from first-entry capture and first output. Both declaration schedules and the loop integration primary agree. Independent verification of the declaration and consumer witnesses included 102 serial CLI replays: 28 accepted, 74 expected single source refusals.

Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## Checked and clean

- AUD-0130 had no unresolved documentation findings. Its separate ordinary-expression precedence lead is corrected: `order0.tsv` shows overflow winning incorrectly; all 32 Gate 9 precedence controls distinguish failing defaults from valid defaults followed by overflow.
- Mandatory operands, discarded argument validation, runtime-only cast siblings and named-argument routing agree with the revised design and progress. Const-body source-call refusals are temporary, separately diagnosed and assigned to post-syntax Task 1. Task 2 retains selected-signature readiness. Direct module `#` value blocks remain Phase 9.2 work.
- Gate 7’s skipped const-argument assertion failure and Gate 8’s nested text/ordered ingestion panics are corrected in both Gate 9 schedules. The changed HTML assertion distinguishes structural omission, bound empty and selected empty, including const arguments.
- Named literal keys remain a separate Phase 7.3 issue: `key_named_isolated` and the four named controls pass; staged `[ :[word()] ]` keys still produce `MOTH-SYNTAX-0033` in both schedules. No claim of complete folded-map or portable typed-helper support was introduced.
- Rendered progress contains the revised declarations, skipped-validation and ordering text. Prior formal reports AUD-0124–0129 have recorded independent verification. No duplicate open first-entry documentation finding located.

## Limitations

Read-only; no independent execution. Gate 9 records 2,269 Rust tests, 467 CLI inputs, 21 HTML and two HTML-Wasm outcomes, formatting, Clippy and documentation checks/build (95 files). No integrated qualification, performance or broader grammar review. No new out-of-kind leads.
