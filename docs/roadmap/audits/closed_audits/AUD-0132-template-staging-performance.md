# AUD-0132: Ordinary template staging - performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.ast.required_template_calls` - Phase 5 delta: mandatory operands, ordinary staging, selected replay, typed numeric and runtime handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `4929e206f6..bf0e29db3f` on `feature/wiring-official-handoff`. 2,269 scoped Rust tests passed, 467 CLI inputs (218 valid, 249 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy` and docs check and release build (95 files). Integrated qualification not run.

## What was inspected

Files inspected, relative to `src/compiler_frontend/ast/`: `ast_nodes.rs`, `numeric_construction.rs`, `const_eval/mod.rs`, `const_values/{binding,required_calls,resolver,const_execution/{rewrite,values}}.rs`, `expressions/{eval_expression/evaluator,function_calls,parse_expression,parse_expression_templates}.rs`, `field_access/parse_chain.rs`, `module_ast/{scope_context,emission/emitter,environment/{constant_resolution,function_signatures},finalization/normalize_ast}.rs`, `statements/{collections,declarations,functions,loop_headers,never_call,numeric_body_completion,tests/{loop_parsing_tests,never_call_tests}}.rs`, `templates/{create_template_node,template_body_parser,template_head_parser/directive_args,template_slots/runtime_plan/sources,tests/{ordered_construction_tests,template_tests}}.rs`, `templates/tir/{capacity_proof,expression_constness,expression_overlays,expression_sites,fold/reducer,handoff_materialization,mod,numeric_intake,overlays,preparation,public_const_rebuild,slot_composition/{head_receiver,helpers},store/overlays,summary,view,tests/{fold_view_tests,hir_handoff_tests,preparation_tests,wrapper_context_fold_tests}}.rs`, `tests/numeric_construction_tests.rs`. Adjacent `src/compiler_frontend/{hir/hir_expression/templates/{ordered,render_append},compiler_messages/{diagnostics/{families/choices_control_flow,reason_keys,reasons},render/templates}}.rs`; `tests/cases/{cast_user_same_file_string_success,const_function_does_not_fold_runtime_templates_success}/{expect.toml,input/@entry.moth}`.

## Authorities read

`AGENTS.md`, audit guide, Performance checklist and recording rules. `AGENTS.md`; `docs/roadmap/{audit-guide,audit-log,open-audit-findings,completed_audits_log,roadmap,audit-kinds/{README,performance},audits/README,plans/{moth-new-syntax-implementation-plan,frontend-preparation-after-syntax-plan}}.md`, AUD-0125 and AUD-0132 reservation, `docs/{bug-reports,compiler-design-overview,compiler-data-layout-design,unified-bracket-construction-design,moth-surface-syntax-design}.md`; `docs/developer-docs/{style-guide/{style-guide,testing,validation},language/overview,memory-management/overview}.mtf`; progress, cheatsheet, canonical `templates/{template-basics,template-slots,template-control-flow,child-wrappers}`, `template-directives/{slots,child-wrapping}`, `constants/{constant-bindings,constant-folding,const-templates}`, `functions/{calls-and-access,parameters-and-defaults}`, `loops/{collection-loops,range-loops}`. Packet `delta-audit.md`, `ledger.md`, `commands.log`, named comparison receipts and preceding `p55-79c5141073/ledger.md`.

## Existing findings and active plans checked

Syntax migration Phase 5, [AUD-0125](../closed_audits/AUD-0125-template-completion-performance.md), the coverage log and bug queue. Prior coverage through `4929e206f6` stands outside this delta.

## Findings

### AUD-0132-F01: Avoid rewalking completed runtime subtrees at each changed ancestor

- State: `closed`
- Kind: `Performance`

#### Evidence

`src/compiler_frontend/ast/const_values/const_execution/rewrite.rs:1166–1175`. Ordinary `n + one() + n + n`, with runtime `n I32` and `one #{-> I32: return 1}`, rewrites the call once. Each enclosing addition consequently gets a changed child ID. `complete` invokes opportunistic `constant_fold` on each rebuilt ancestor. `const_eval/mod.rs:527–575,692–736,1939–1964,2445–2491` starts a fresh staged walk, descends both operands and returns nonconstant for the runtime reference. The three additions therefore traverse successively larger already-completed prefixes. `expressions/eval_expression/evaluator.rs:146–166` then folds the changed root again. The added ordinary branch previously applied only to retained-required expressions.

#### Counter-explanation tested

Folding newly decidable operators before later siblings is necessary for diagnostics and short-circuiting. Reconsidering the unchanged runtime prefix is not: the walk has already completed those operands under the same policy. A child-result shortcut in `constant_fold`, or evidence that these parents are not rebuilt, would disprove this trace; neither exists. The existing `fold_completed_content` at `const_eval/mod.rs:2206` demonstrates a completed-child boundary but uses required content semantics and cannot simply replace opportunistic folding.

#### Violated contract or cost

Growing mixed prefixes incur repeated subtree visits for a single rewritten call.

#### Root owner

Ordinary rewrite completion and its outer evaluator.

#### Suggested correction

Reuse settled child outcomes for ordinary operator completion, avoiding redundant root re-entry where the same policy already settled it. Keep distinct content, runtime, cast, Dec exponent and multi-result policy; no global cache. Start with removing the duplicate same-policy root attempt if wider changes require measurement.

#### Fix scope and preserved invariants

Only equivalent opportunistic policies. Preserve required-content refusal and evaluation order.

#### Required validation

Compare fold entries and visited operands for progressively longer mixed runtime/const arithmetic chains, nested runtime calls, and fully constant controls. Preserve first-error order, short-circuit omissions, required argument failures, user-cast acceptance, provenance and numeric failure evidence. Use the existing constant-folding, expression, ordered-construction and runtime cast cases. Any more complex optimization needs matched measurement before acceptance.

#### Linked findings

None.

### AUD-0132-F02: Keep unchanged ordinary operands out of published expression overrides

- State: `closed`
- Kind: `Performance`

#### Evidence

`src/compiler_frontend/ast/templates/tir/expression_overlays.rs:180–188`. For `read {n I32 -> String: return [:[n][n][n][one()]]}`, the staged call activates `OrdinaryTemplateCalls::collect`. Each dynamic site is scheduled, including each runtime reference. `rewrite.rs:436–464,1090–1110,1528–1540` leaves an ordinary parameter unchanged. Nevertheless `complete_operand` inserts each identity replacement, as does the repeated-ID branch at `expression_overlays.rs:118`. `install` publishes the entire map at 191–196. `replace_expression_overlay_entries:1002–1050` rebuilds keys and entries, merges and sorts them, and `store/overlays.rs:18–32,99–126` checks keys and retains the resulting vector. `overlays.rs:184–190` scans this vector linearly per effective read, including preparation (`preparation.rs:1036–1040`) and handoff (`handoff_materialization.rs:709–714`). A widening unchanged runtime prefix thus creates additional retained entries and repeated comparisons for one changed call. Final normalization separately publishes its own effective view.

#### Counter-explanation tested

Selection needs resolved selector/header IDs and repeated occurrences need the completed-expression map. Those scratch obligations do not require publishing unchanged ordinary dynamic sites: `view.rs:591–605` and the consumers explicitly fall back to structural IDs. Inherited overlay precedence is a legitimate exception. Disprove by showing that an unchanged, unoverlaid dynamic site needs an explicit identity override, or that its original structural fallback differs. Neither applies to the flat witness.

#### Violated contract or cost

An unchanged flat prefix increases retained overlay size and linearly searched lookup work.

#### Root owner

`OrdinaryTemplateCalls` completion/install.

#### Suggested correction

Retain selection scratch and repeated-call reuse, but publish only effective differences from the existing root view; preserve descendant-only overlay values when needed. Avoid creating a replacement view for an empty effective delta where possible. Do not change shared overlay representation or add a lookup cache without evidence.

#### Fix scope and preserved invariants

Preserve inherited and selected overrides without changing overlay representation.

#### Required validation

Compare published entries and lookup comparisons for flat mixed templates of several widths, one versus many selected calls, skipped-only calls, repeated and hidden sources, inherited-overlay controls and effective loop headers. Preserve authored order, first-entry capture, eligibility, grouped no-output, capacity, provenance, both declaration schedules and exact text/ordered outputs.

#### Linked findings

None.

## Triage

Accepted against `bf0e29db3f`. Remove repeated same-policy work, not the earlier operand check. Limit publication to actual replacements while preserving inherited overlay authority. Count entries on matched mixed witnesses. No global cache, operator policy redesign or speed claim.

## Resolution

Accepted, fixed and independently checked against `9561ad5789`. The ordinary runtime arithmetic chain has two rather than four post-rewrite fold walks (10 versus 22 expression visits by trace); the four-site flat template adds one override rather than four. The late pending-proof index replaces scans per construction. Structural counts only, not throughput. Wider nested-call opportunities are tracked separately in the bug queue. Independent static verification traced the cited owners and immediate consumers against the original evidence.

Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## Checked and clean

- AUD-0125-F01–F03 remain corrected: local immutable child validation is shared, arbitrary roots retain independent validation, constructor ordering is decided once and constant roots bypass registry borrowing and rewrite setup.
- Typed numeric replay transfers pending positions and resolves bound headers before selection; the completed replay returns its existing expression. Effective capacity proof is not overwritten by later numeric intake.
- Selection’s completed-expression map serves repeated captured sites; the branch jump avoids executing proven-inactive bodies. Mandatory directive completion, discarded argument validation and the distinct required/value preparations have real semantic obligations.
- Application-span propagation, skipped-emission transfer and inactive aggregate omission do not require a second source parse. Text and ordered HIR dispatch retain the header without first-entry captures for omitted aggregates.
- No additional in-kind or out-of-kind leads. Existing repeated runtime slot handoff validation, broad preparation/layout costs, named-map-key asymmetry and post-syntax readiness remain separately tracked.

## Limitations

Reviewed `4929e206f6..bf0e29db3f`, reusing unchanged AUD-0125 coverage. Read the full scoped diff and relevant adjacent implementations. Saved Gate 9 ledger records 2,269 scoped Rust passes, 467 CLI inputs (218 valid, 249 expected refusals), 21 HTML and two HTML-Wasm outcomes, formatting, Clippy and documentation gates. Compared `emit7.tsv` and `extra8.tsv`/`extra9.tsv`: checked grouped argument controls pass in both schedules; nested text and ordered omissions changed from Gate 8 panics to successful Gate 9 outcomes. No commands executed beyond read-only diff/file queries; no benchmarks, integrated qualification, broad Phase 6 profiling or target qualification.
