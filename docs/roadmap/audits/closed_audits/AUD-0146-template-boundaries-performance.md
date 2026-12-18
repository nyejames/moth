# AUD-0146: Template boundaries - performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.ast.required_template_calls` - structural capacity, call publication and loop capture and immediate consumers (Phase 5 exit delta)
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `d7d3b8b9d7..aa633530c6` on `feature/wiring-official-handoff`. Gate 5: 2,538 scoped Rust tests passed, 1,101 distinct CLI controls (488 successes, 613 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## What was inspected

Changed Rust paths under `src/compiler_frontend/ast/`: `templates/tir/capacity_proof.rs`, `templates/tir/mod.rs`, `numeric_construction.rs`, `templates/create_template_node.rs`, `statements/numeric_body_completion.rs`, `const_values/binding.rs`, `const_values/const_execution/rewrite.rs`, `templates/tests/ordered_construction_tests.rs`, `templates/template_body_parser.rs`, `templates/template_control_flow/mod.rs`, `templates/template_control_flow/validation.rs`, `templates/tir/expression_overlays.rs`, `templates/tir/fold/control_flow.rs`, `templates/tir/preparation.rs`.

Read all 27 changed paths through the full diff, including the 14 Rust paths, both `template_loop_head_source_capture` fixture files and all 11 documentation/report/index paths. Additional implementation context under `src/compiler_frontend/ast/`: `const_values/{required_calls,const_execution/eligibility}.rs`, `expressions/{expression_store,eval_expression/evaluator,tests/failure_facts_tests}.rs`, `module_ast/scope_context.rs`, `templates/{template_folding,template_slots/runtime_plan/mod,tir/{store,summary,expression_sites,expression_constness,handoff_materialization,fold/reducer,slot_composition/{helpers,contributions}}}.rs`; `src/compiler_frontend/hir/hir_expression/templates/render_append.rs`.

## Authorities read

`AGENTS.md`, audit guide, Performance checklist and recording instructions. `AGENTS.md`, audit guide, kind index, Performance checklist and reporting rules; compiler overview and storage invariants, data layout, B11/B19–26, S10, syntax plan Phase 5/exit and post-syntax preparation Tasks 1–2; style, testing, validation, language and memory overview, cheatsheet, progress, canonical templates, slot/child directives, constants, calls, fixed collections and three loop references; `benchmarks/README.md`, `justfile`. Checked roadmap, audit log, open findings, completed log AUD-0124–0144, AUD-0132/0139, accepted AUD-0140/0142/0144, current reservation, bug queue and Phase 5.8 audit packet/ledger.

## Existing findings and active plans checked

[Prior AUD-0139](../closed_audits/AUD-0139-template-corrections-performance.md), open findings, audit log and bug queue. Phase 5.8 of the syntax plan and its exit rules. Reuse earlier coverage outside the delta. Leave general readiness with post-syntax preparation.

## Findings

### AUD-0146-F01: Avoid reproving the same inactive subtree on every outer iteration

- State: `closed`
- Kind: `Performance`

#### Evidence

`src/compiler_frontend/ast/templates/tir/fold/control_flow.rs:425–430`

A required initializer such as `off #{-> Bool: return false}` followed by `result #String = [loop 0 to 4:[if off():long inactive text]]` enters the same inactive subtree proof four times. The outer cursor invokes `fold_tir_loop_iteration` with the same `fold_input`; `fold/reducer.rs:1883–1896` dispatches each conditional to the new skipped-body call. `capacity_proof.rs:73–96` constructs a fresh proof and walks the body, including counting literal Unicode scalars at lines 439–448, then discards the resulting bound. The corresponding absent-option and unentered nested-loop branches have the same issue.

#### Counter-explanation tested

Selectors and selected calls genuinely can depend on iteration bindings. This static proof, however, receives neither the bindings nor the selected emission; it uses the same immutable view, default input and declared bounds. A changed effective view or binding-dependent proof result would invalidate reuse. The existing iteration ceiling bounds repetitions but does not eliminate them.

#### Violated contract or cost

Work grows with the product of entries and inactive subtree size, even for one stable proof.

#### Root owner

`templates/tir/fold/control_flow.rs` initializer non-entry and `capacity_proof.rs` static validation.

#### Suggested correction

Separate the once-per-authored-view inactive capacity obligation from repeated selector execution.

#### Fix scope and preserved invariants

Preserve first-failure order, independent nested receivers, unentered head validation, selected iterations and all source-call counts. Do not introduce a general fold cache. Require matched non-recording evidence before accepting additional retained indexing or specialization.

#### Required validation

Compare proof entries and visited nodes for outer counts 1/4/16 with false, absent-option and empty-loop bodies, including bounded and unbounded nested receivers, changing selectors and adjacent failing calls. Preserve both schedules and existing ordered-construction regressions.

#### Linked findings

None.

### AUD-0146-F02: Keep skipped operand traversal off the native expression stack

- State: `closed`
- Kind: `Performance`

#### Evidence

`src/compiler_frontend/ast/templates/tir/capacity_proof.rs:307–316`

The new `skipped_operand` path invokes `find_in_expression_templates` for every unevaluated non-template operand. `template_control_flow/validation.rs:348–366` recursively visits each child through `expression_store.rs:1383–1420,1525–1530`. A guard-only positional payload containing a long runtime arithmetic chain, e.g. `guard #String = [:[$supplied 1:Y]]` and `return [guard:[n + n + n + n]]` extended with more operands, consequently consumes native frames proportional to expression depth even when it contains no nested template. The new ordinary presence-only preparation at `preparation.rs:635–652` also enters recursive classification through `expression_constness.rs:280–359`, despite discarding the classification when `check_const` is false.

#### Counter-explanation tested

Checking nested template arguments and retained numeric evidence is mandatory. It does not require recursive completed-expression descent. The former escaped-insert check was gated on escaped helpers or retained insert intake; the new paths reach ordinary discarded values without either. `required_calls.rs:74–115` demonstrates the existing heap-worklist pattern. The compiler storage authority explicitly requires heap-backed completed-expression traversal. A proven bounded expression depth or an existing iterative dispatch on these paths would disprove the concern; neither was present. No stack overflow was experimentally claimed.

#### Violated contract or cost

Source expression depth consumes native frames on a newly reachable path. This also overlaps the correctness lead.

#### Root owner

`templates/template_control_flow/validation.rs` and ordinary presence-only preparation.

#### Suggested correction

Use ordered heap-backed expression traversal at the newly exposed boundary, preserving early termination for escaped-insert callers, effective nested-value contexts and validation of numeric intake.

#### Fix scope and preserved invariants

Avoid computing unused ordinary guard constness where the same retained facts can be obtained directly. Keep required/executable-aware classification distinct.

#### Required validation

Exercise deep discarded arithmetic and skipped call arguments with and without nested fixed receivers, following `expressions/tests/failure_facts_tests.rs:1577–1645`’s bounded-stack precedent. Verify exact capacity diagnostics, unchanged guard effects and selected-call twins.

#### Linked findings

None.

## Triage

Accept both. The inner non-entry proof consults the exact view, body and optional head, never iteration bindings. Keep selection and error order in the fold. The new operand caller also violates the heap-depth invariant. Use matched serial evidence before retaining any extra indexing.

## Resolution

Accepted, fixed and independently verified at `57dda1eb78`. Only static non-entry proof is shared within one initializer, keyed by exact view, body and head. A changing selector executes four times and calls the selected value once. Matched debug checks with repeated inactive receivers support retaining the narrow index, not a throughput claim. Ordinary guard-only operands bypass const-only work. Operand discovery and shared header eligibility keep expression depth off the native stack.

Independent Rust and disposition review traced exact proof keys and first refusals. A separate reviewer identified the remaining range/step binding walk; final verification checked both its removal from discarded headers and the iterative intake path. Replays matched 102 new cases and then 16 header controls with exact first spans. The latter include 4,096-operation range and collection-step chains.

Five warm debug CLI trials per case, one job and all thread limits one, compared inactive bodies with 48 fixed applications at 1, 4, 16 and 160 outer iterations. The isolated index change separated the 160-iteration runs from baseline for false, absent and empty-loop controls. Tiny controls overlapped. A subsequent header-change batch was noisy even on the tiny control. No allocation or overall compiler speed claim.

865 focused Rust tests, 12 HTML/HTML-Wasm outcomes across eight primaries, 278 CLI checks (108 accepted, 170 expected refusals including two malformed positional-arity controls), `just fmt-check`, `just clippy`, `target/debug/moth check docs --terse` and `target/debug/moth build docs --release` (95 files). All passed serially. No integrated qualification.

## Checked and clean

- Structural child placement, retained-expression migration and exact-reference retirement preserve independent pending roots and registration-order drain. Selected growable roots discharge their original obligations without retaining superseded structural queue entries.
- Application source traversal borrows structural and runtime-plan roots. Capture bounds live only during the application proof; replay contributes each occurrence without recomputing the captured subtree. Presence-only payloads remain outside execution and runtime capture.
- Unchanged ordinary overlays reuse the original expression; required arguments still materialise. The outer evaluator bypasses unchanged-root refolding. The extracted numeric predicate preserves changed-child and Dec-power distinctions.
- First-entry capture is distinct from first emission. Runtime handoff and HIR consume only the retained source prefix. The changed HTML fixture distinguishes zero/entered guard-only and value-consuming cases.
- No additional out-of-kind leads. The pre-existing nested ordinary-call prefix concern remains separately queued.

## Limitations

Read-only delta review with saved gate evidence. No integrated qualification, throughput claim, Phase 6 system-wide review, map or typed-helper publication. No timing comparisons. The repeated static proof is a structural cost finding.
