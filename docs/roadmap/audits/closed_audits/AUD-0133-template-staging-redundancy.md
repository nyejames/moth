# AUD-0133: Ordinary template staging - redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.ast.required_template_calls` - Phase 5 delta: mandatory operands, ordinary staging, selected replay, typed numeric and runtime handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `4929e206f6..bf0e29db3f` on `feature/wiring-official-handoff`. 2,269 scoped Rust tests passed, 467 CLI inputs (218 valid, 249 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy` and docs check and release build (95 files). Integrated qualification not run.

## What was inspected

Read all 58 scoped diff files, including production, tests, fixtures and plan/status hunks. Additional surrounding context under `src/compiler_frontend/ast/` (omit `.rs`): `mod`, `const_eval/mod`, `const_values/{binding,resolver,required_calls,store,const_execution/{rewrite,values,tests,tests/result_accounting}}`, `expressions/{expression,parse_expression,parse_expression_templates,eval_expression/evaluator}`, `field_access/parse_chain`, `module_ast/{scope_context,emission/emitter,finalization/normalize_ast}`, `statements/{body_dispatch,numeric_body_completion}`, `templates/{mod,create_template_node,template_body_parser,template_build_state,template_head_parser/directive_args,template_slots/runtime_plan/sources}`, `templates/tir/{mod,capacity_proof,construction_context,expression_overlays,expression_sites,numeric_intake,preparation,slot_composition/{contributions,helpers}}`; adjacent `src/compiler_frontend/hir/hir_expression/templates/{ordered,render_append}.rs`.

## Authorities read

`AGENTS.md`, audit guide, Redundancy checklist and recording rules. repository AGENTS, review skill, audit guide/kind/index/report routes, coverage and open/completed indices, bug queue, AUD-0126 and AUD-0125 resolutions, active syntax Phase 5/exit and Phase 6 exclusions, post-syntax preparation Tasks 1–2, compiler opening/invariants and routed Stage 4 sections, data layout, B11/B19–26, S10, progress, style, testing, validation, cheatsheet, language overview, template basics/slots/control/child wrappers, constant folding/const templates, calls/defaults and collection/range loop references.

## Existing findings and active plans checked

Syntax migration Phase 5, [AUD-0126](../closed_audits/AUD-0126-template-completion-redundancy.md), the coverage log and bug queue. Prior coverage through `4929e206f6` stands outside this delta.

## Findings

### AUD-0133-F01: Reuse ordinary construction’s exact Value preparation

- State: `closed`
- Kind: `Redundancy`

#### Evidence

`src/compiler_frontend/ast/expressions/parse_expression_templates.rs:313–319`. `Template::new_with_type_interner` selects `runtime_capable()` (`template_body_parser.rs:316–324`). `finish_prepared_template` prepares that final composed view in `Value` mode with the expression builder, constants and template scope (`create_template_node.rs:1509–1532`), and returns `PreparedTemplateConstruction`. The ordinary constructor discards the preparation at `:331`. `parse_template_expression:224` immediately calls `try_fold_template_expression`, which reconstructs the same view and repeats the same `Value` preparation. Previously, eager callers requested the distinct `EagerValue` policy; the delta replaced that policy with `needs_const_validation`, already returned by the first walk.

#### Counter-explanation tested

The ordinary presence-only application `result [I32] = [named:[$in ready:[divide(0)]]]` has a completed receiver and no pending numeric intake. The first preparation already reports the obligation to preserve argument evidence; the second discovers it again. Generic kind refresh changes `StringFunction` to `String`, but preparation distinguishes structural helper kinds, not these two generic kinds (`tir/preparation.rs:122–141,481–501,661–670`). Recording the receiver marker and capacity does not supply new preparation inputs. This would be disproved by a changed effective view, source scope, binding evidence, or validation mode between the two walks.

#### Violated contract or cost

The immediate publication path duplicates an identical preparation walk.

#### Root owner

Construction-to-expression handoff.

#### Suggested correction

Pass the immediate ordinary preparation into publication instead of discarding and recomputing it. Keep the distinct `ConstRequired` → `Value` transition, delayed post-overlay preparation, numeric replay and executable-aware argument classification. No persistent cache or global preparation redesign.

#### Fix scope and preserved invariants

Reuse only for identical mode, view and evidence.

#### Required validation

Compare preparation entries for immediate ordinary text, ordered and guard-only constructions with and without the unrelated method. Preserve `ordinary_presence_only_applications_publish_their_ordered_value`, `discarded_calls_validate_arguments_without_executing_siblings`, runtime cast eligibility, skipped-loop diagnostics, and selected-call counts.

#### Linked findings

None.

### AUD-0133-F02: Give changed ordinary roots one opportunistic fold owner

- State: `closed`
- Kind: `Redundancy`

#### Evidence

`src/compiler_frontend/ast/const_values/const_execution/rewrite.rs:1166–1174`. `RewriteWalk::complete` now folds each changed ordinary expression opportunistically, including the root. Its sole production caller, `complete_required_const_calls` (`expressions/eval_expression/evaluator.rs:136–171`), still performs the previous whole-root opportunistic fold whenever the ID changed. Both use the same scope, registry, string table and requirement. `const_eval/mod.rs:1939–1969,2316–2384,2447–2464` shows both invoke the same fold walk, not separate validation APIs.

#### Counter-explanation tested

With `one #{-> I32: return 1}` and `read {n I32 -> I32: return n + one()}`, the inner completion rewrites the call to a constant, then the binary root remains `NotConstant` because `n` is runtime. With empty synthetic provenance, `inherit_replaced_provenance` preserves that rewritten ID (`rewrite.rs:1528–1559`, `expressions/expression.rs:1037–1056`), so the evaluator walks the identical runtime binary again. This is not a second source-call execution. The previous outer pass was necessary before the delta because ordinary changed operators were not folded inside the walk.

#### Violated contract or cost

A single settled ordinary root has two post-call fold owners.

#### Root owner

Ordinary required-expression completion.

#### Suggested correction

Leave ordinary root opportunistic folding to one owner, for example by limiting the new inner opportunistic fold to non-root operands while retaining the evaluator’s final root fold. Preserve child folding before later operands, logical short circuit, required content folding, Dec exponent handling and final provenance attachment. Do not blindly delete all final folding: changed constant occurrence provenance can affect storage, and direct call/template publication bypasses generic `complete`. A distinct folding obligation for the unchanged runtime binary after provenance inheritance would disprove this candidate.

#### Fix scope and preserved invariants

Preserve nested eager failure order and publication-specific obligations.

#### Required validation

Compare fold-entry counts on the mixed binary witness; preserve the constant-result counterpart, the two authored failure orders, `cast_user_same_file_string_success`, logical controls, Dec power diagnostics, multi-result publication and synthetic provenance tests. No measured speed claim.

#### Linked findings

AUD-0132-F01 (common root case).

## Triage

Accepted against `bf0e29db3f`. Carry the existing Value preparation only across immediate identical inputs. Give the ordinary root one opportunistic owner, together with AUD-0132-F01. Keep all distinct required, executable and post-overlay uses.

## Resolution

Accepted, fixed and independently checked against `9561ad5789`. Immediate ordinary publication reuses its exact Value preparation. Required-to-value transitions, effective overlay changes and executable-aware preparation still run separately. The outer evaluator now owns the mixed root fold after provenance attachment. Independent static verification traced the cited owners and immediate consumers against the original evidence.

Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## Checked and clean

- AUD-0126-F01/F02 corrections survive: no saved post-style explicit flag, no second inference output copy, and resumed range ends reuse the accepted `by` marker.
- Declaration retention, scheduled dependencies, discarded selection and ordinary staging have distinct consumers. Mandatory operands explicitly restore declaration policy. No obsolete `EagerValue` branch remains.
- Typed numeric replay owns already-composed positions; pending inference still owns contributions, shape inference and unfinished construction. Their visitors treat nested materialised expressions differently. Shared intake transfer and installation already exist.
- `OrdinaryTemplateCalls.completed` deduplicates source expression execution; `overrides` supplies occurrence-specific effective site lookup. Neither replaces the other. Execution order differs legitimately from structural overlay collection and resolved parameter delivery.
- Initializer publication, eager publication, local pattern reconstruction and immutable emission reporting need distinct metadata, validation and ownership. The saved gate-8 nested text/ordered borrow failures and gate-9 successful pairs support keeping occurrence mutation outside immutable binding projection.
- Capacity proof and actual folded membership checks have different inputs; both use the shared receiver attribution. Effective selection suppresses entry captures and bodies on zero trips while preserving header evaluation. Ordered and text HIR consumers handle the no-wrapper branch. The pre-existing repeated runtime handoff validation remains queued for Phase 6, not a new candidate.
- No duplicate test cluster or separate out-of-kind lead established.

## Limitations

Packet `delta-audit.md`, `ledger.md`, `commands.log`, `emit7.tsv`, `extra8.tsv`, `extra9.tsv`: gate 9 records 2,269 scoped Rust passes, 467 CLI verdicts (218 valid, 249 expected refusals), 21 HTML and two HTML-Wasm outcomes, formatting, Clippy and both docs gates. Gate 7’s grouped false-argument failures and gate 8’s nested mutable-borrow failures are successful in both gate-9 schedules. No integrated qualification, benchmarking, system-wide Phase 6 cleanup, general readiness, typed helper or whole-map publication review.
