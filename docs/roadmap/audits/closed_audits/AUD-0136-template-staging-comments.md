# AUD-0136: Ordinary template staging - comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.ast.required_template_calls` - Phase 5 delta: mandatory operands, ordinary staging, selected replay, typed numeric and runtime handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `4929e206f6..bf0e29db3f` on `feature/wiring-official-handoff`. 2,269 scoped Rust tests passed, 467 CLI inputs (218 valid, 249 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy` and docs check and release build (95 files). Integrated qualification not run.

## What was inspected

Read the prescribed 58-file delta, including changed tests and both integration case pairs. Under `src/compiler_frontend/ast/`, inspected `mod`, `ast_nodes`, `numeric_construction`, `const_values/{mod,binding,resolver,const_execution/{mod,rewrite}}`, `expressions/{eval_expression/evaluator,function_calls,parse_expression,parse_expression_templates}`, `field_access/parse_chain`, `module_ast/{mod,scope_context,emission/emitter,environment/{constant_resolution,function_signatures}}`, `statements/{collections,declarations,functions,loop_headers,never_call,numeric_body_completion,tests/{loop_parsing_tests,never_call_tests}}`, `templates/{mod,create_template_node,template_body_parser,template_head_parser/directive_args,template_slots/runtime_plan/sources,tests/{ordered_construction_tests,template_tests}}`, `templates/tir/{mod,capacity_proof,expression_constness,expression_overlays,fold/reducer,handoff_materialization,numeric_intake,preparation,public_const_rebuild,slot_composition/{head_receiver,helpers,schema},summary,view,tests/{fold_view_tests,hir_handoff_tests,preparation_tests,wrapper_context_fold_tests}}`, `tests/numeric_construction_tests` (`.rs`). Additional frontend context: `folded_value.rs`, `compiler_messages/{diagnostics/{families/choices_control_flow,reason_keys,reasons},render/templates}.rs`. Cases: `tests/cases/{cast_user_same_file_string_success,const_function_does_not_fold_runtime_templates_success}/{input/@entry.moth,expect.toml}`.

## Authorities read

`AGENTS.md`, audit guide, Comments checklist and recording rules. AGENTS, code-review skill, audit guide/kind index/Comments/report schema, audit-log, open findings, completed log, AUD-0129, bug queue, roadmap, syntax Phase 5/exit and preparation Tasks 1–2, compiler invariants and specified Stage 4 sections, data-layout identity/representation sections, B11/B19–26, S10, style/testing/validation, language overview, cheatsheet, progress and relevant canonical template, constant, caller/default and loop references. Existing output-policy and freeze-comment queue entries concern different owners.

## Existing findings and active plans checked

Syntax migration Phase 5, [AUD-0129](../closed_audits/AUD-0129-template-completion-comments.md), the coverage log and bug queue. Prior coverage through `4929e206f6` stands outside this delta.

## Findings

### AUD-0136-F01: Distinguish portable unresolved slots from local slot identities

- State: `closed`
- Kind: `Comments`

#### Evidence

`src/compiler_frontend/ast/templates/tir/public_const_rebuild.rs:1–5`. The revised module header says “Local ordered runs and unresolved slots never cross that boundary.” Unresolved text slots do cross it, as owned projection records. `const_values/binding.rs:674–685,716–736` rejects `LocalSlot` but publishes `Slot` as `PublicConstTemplatePiece::Slot`. `folded_value.rs:312–347` explicitly defines unresolved portable slots, and `public_const_rebuild.rs:474–480` reconstructs their placeholders.

#### Counter-explanation tested

The strongest alternative reading is that “local” qualifies both nouns. That distinction is precisely what the wording obscures: unresolved status does not establish whether a slot is portable. The reducer's corrected distinction at `fold/reducer.rs:187–205` is accurate but not available at this module's entry. A reader could incorrectly exclude portable open text wrappers.

#### Violated contract or cost

Unresolved status does not distinguish portable slots from local identities.

#### Root owner

`tir/public_const_rebuild.rs` header.

#### Suggested correction

Rebuild module header. State that ordered runs and donor-local slot identities remain local, while unresolved text slots cross as owned projections. Linked to AUD-0129-F03, not a request to reopen typed publication. Disproved if the portable projection rejects unresolved text slots; the producer and consumer demonstrate otherwise.

#### Fix scope and preserved invariants

Comment only; no changes to the typed publication boundary.

#### Required validation

Comment-only change. Trace both projection variants and the consumer's fresh placeholder construction. Preserve local reconstruction, per-occurrence defaults, guard bodies, occupancy and current typed-publication refusal.

#### Linked findings

AUD-0129-F03.

### AUD-0136-F02: Describe both consumers of deferred const validation

- State: `closed`
- Kind: `Comments`

#### Evidence

`src/compiler_frontend/ast/templates/tir/preparation.rs:74–76`. `needs_const_validation` promises an obligation “checked only in `ConstRequired`”. That is true for the known-true conditional-loop branch at 1493–1504, but not for the other producer. At 635–650, presence-only payloads are checked in `Value` mode too when prepared executables are supplied. `const_values/resolver.rs:314–336,343–369` supplies that registry for ordinary eager argument classification. A runtime payload can therefore make the argument `NonConst` before any second `ConstRequired` preparation.

#### Counter-explanation tested

The counter-explanation that the marker always requests a later `ConstRequired` pass fails because the ordinary eligibility pass can consume the obligation and leave the marker clear. Treating this as an unconditional mode requirement risks moving the nonconstant-argument diagnostic behind selection or conflating it with a structural const diagnostic.

#### Violated contract or cost

The mode claim obscures the eligibility obligation before execution.

#### Root owner

`TemplatePreparationFacts::needs_const_validation`.

#### Suggested correction

`TemplatePreparationFacts::needs_const_validation`. Explain that early folding would erase evidence needed by a potential const consumer, including discarded payload eligibility and const-only loop restrictions. Do not claim one exclusive validation mode. Disproved if `Value` preparation cannot receive executable evidence or never walks discarded payloads; both paths are explicit.

#### Fix scope and preserved invariants

Comment only; no mode, order or diagnostics changes.

#### Required validation

Comment-only. Trace `discarded_calls_validate_arguments_without_executing_siblings` and `ordinary_text_defaults_check_guard_only_payloads_before_folding`, including their distinct diagnostic reasons and execution-count controls. Preserve eligibility before execution, skipped-body validation and runtime siblings.

#### Linked findings

None.

## Triage

Accepted against `bf0e29db3f`. Correct only the two inaccurate local claims. Preserve the boundary and eligibility checks.

## Resolution

Accepted, fixed and independently checked against `9561ad5789`. Rebuild distinguishes owned unresolved text slots from local identities; preparation explains both discarded-argument eligibility and const-only loop checks. No policy changes. Independent static verification traced the cited owners and immediate consumers against the original evidence.

Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## Checked and clean

- AUD-0129-F01/F02/F04 corrections match executable evidence, authored evaluation versus resolved replacement slots, and delimiter ownership. F03's reducer distinction and fresh local occurrence construction are correct apart from the new header wording above.
- Ordinary completion and numeric replay explain delaying calls until mandatory operands are ready, preserving already-proven effective capacity and handling Never receivers and named arguments without an enclosing expression row.
- Selector scheduling, first-entry capture, zero-trip handoff, forwarded receiver attribution, runtime casts and staged-key duplicate checking have actionable local explanations. The unresolved guard no-op agrees with composition replacing selected guards and handoff treating surviving guards as absent.
- The occurrence-only skip fact and direct-interpolation publication comments agree with the immutable fold boundary. Saved `emit7.tsv` shows the original failing false-selector pair; `extra8.tsv` fixes it but records the nested text/ordered borrow failures; `extra9.tsv` records all those controls succeeding in both schedules.
- No separate Documentation, Style or out-of-kind lead.

## Limitations

Packet `delta-audit.md`, `ledger.md`, `commands.log`, `emit7.tsv`, `extra8.tsv`, `extra9.tsv`. Gate 9 reports 2,269 scoped Rust tests, 467 CLI inputs (218 valid, 249 expected refusals), 21 HTML and two HTML-Wasm outcomes, formatting, Clippy and documentation checks/build. Read-only evidence review; no independent execution, integrated qualification or performance claim. Excludes general readiness, folded maps, typed helper publication and system-wide Phase 6 cleanup.
