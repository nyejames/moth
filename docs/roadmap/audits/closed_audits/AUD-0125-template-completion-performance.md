# AUD-0125: Local template call completion - performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.ast.required_template_calls` - scheduled declaration operands, local template selection, replay and effective handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `2fb443b62f..4929e206f6` on `feature/wiring-official-handoff`. The latest correction passed 1,256 filtered Rust tests, 76 paired CLI inputs, ten HTML and one HTML-Wasm outcomes, formatting, Clippy and documentation gates. No integrated qualification.

## What was inspected

Under `src/compiler_frontend/ast/`:

- `directive_wait.rs`, `numeric_construction.rs`, `const_eval/mod.rs`, `const_values/{binding,required_calls,resolver,store,const_execution/{mod,budget,rewrite,values}}.rs`
- `expressions/{anonymous_const_record,call_arguments,function_calls,parse_expression,parse_expression_dispatch,parse_expression_templates,eval_expression/evaluator}.rs`, `field_access/{field_member,parse_chain}.rs`, `statements/{collections,declarations,functions,loop_headers,numeric_body_completion}.rs`
- `module_ast/{scope_context,emission/emitter,environment/{builder,const_declaration_schedule,constant_resolution,function_signatures,type_resolution}}.rs`
- `templates/{create_template_node,template_body_parser,template_folding,template_control_flow/{const_folding,types},template_head_parser/{child_decorators,control_flow_suffix,core_directives,directive_args,head_parser},tests/ordered_construction_tests}.rs`
- `templates/tir/{capacity_proof,expression_constness,handoff_materialization,numeric_intake,preparation,public_const_rebuild,summary,fold/{control_flow,reducer,wrappers,tests/reducer_tests},slot_composition/{contributions,head_receiver},tests/hir_handoff_tests}.rs`
- Adjacent `src/compiler_frontend/hir/hir_expression/templates/{ordered,render_append,slot_application}.rs`; `tests/cases/manifest.toml` and changed inputs/expectations for `const_function_does_not_fold_runtime_templates_success`, `const_function_nested_template_call_success`, `const_receiver_template_sites`, `template_hidden_slot_capture_export_rejected` including its config/package/client inputs.

## Authorities read

Audit guide, Performance checklist, `AGENTS.md` and applicable style, testing and validation routes. `AGENTS.md`; `docs/roadmap/{audit-guide,audit-log,open-audit-findings,completed_audits_log,roadmap}.md`, `audit-kinds/{README,performance}.md`, `audits/README.md`, closed AUD-0108 and AUD-0116, `plans/{moth-new-syntax-implementation-plan,frontend-preparation-after-syntax-plan}.md`; `docs/{bug-reports,compiler-design-overview,compiler-data-layout-design,moth-surface-syntax-design,unified-bracket-construction-design}.md`; relevant `docs/developer-docs/{style-guide/{style-guide,testing,validation},language/overview,memory-management/{overview,access-and-aliasing/access-and-aliasing}}.mtf`; `docs/docs/{cheatsheet/moth-language-cheatsheet,templates/{template-basics,template-slots,child-wrappers,template-control-flow},template-directives/{slots,child-wrapping},constants/{constant-bindings,constant-folding,constant-custom-values,const-templates},functions/{calls-and-access,parameters-and-defaults},loops/{conditional-loops,collection-loops,range-loops}}.mtf`, progress `@entry.moth`; `benchmarks/README.md` and `justfile`. No existing tracker identified for the three precise operations above.

## Existing findings and active plans checked

Syntax migration Phase 5 and its exit criteria, post-syntax frontend preparation, bug queue, progress, coverage log and open reports. AUD-0108 and AUD-0116. These are unmeasured structural costs; no timing or allocation improvement is claimed.

## Findings

Triage after `79c5141073`: accepted all findings in this report. Reuse completed child validation within the immutable rebuild, perform one permutation decision and bypass the rewrite for constant roots. Preserve scratch charging and all user-facing outcomes. No speedup claim.

### AUD-0125-F01: Share completed child validation within local reconstruction

- State: `closed`
- Kind: `Performance`

#### Evidence

`templates/tir/public_const_rebuild.rs:227,375–378` summarizes each finished child and its parent with fresh state. `summary.rs:201–218,330–344,446–493` descends again before reading the stored child summary. A group containing a member and guard therefore repeatedly visits its leaves.

#### Counter-explanation tested

Parents need distinct summaries, not revalidation of children just completed without intervening mutation, new back-edges or different views.

#### Violated contract or cost

Repeated traversal and scratch allocation. No measurement of elapsed time.

#### Root owner

Local rebuild and the existing TIR summary owner.

#### Suggested correction

Reuse completed validation within one bottom-up rebuild, never a cross-view cache.

#### Fix scope and preserved invariants

Keep arbitrary-root missing-child and cycle detection, wrapper flags, depth, fresh occurrences and fixed capacity.

#### Required validation

Compare nested and flat visit counts, guarded and fixed-forwarded results, and malformed summary controls.

#### Linked findings

None.

### AUD-0125-F02: Check constructor operand ordering once

- State: `closed`
- Kind: `Performance`

#### Evidence

`const_values/const_execution/rewrite.rs:809–818,1256–1259` scans ordinals twice before permuting `Pair(second = divide(3), first = divide(2))`.

#### Counter-explanation tested

Avoiding allocation for sorted inputs does not require a second scan of a known disordered sequence. No fields change between checks.

#### Violated contract or cost

Unmeasured redundant work on the ordinary replacement path.

#### Root owner

`schedule_authored_operands` and constructor dispatch.

#### Suggested correction

Give the scheduler the ordering decision.

#### Fix scope and preserved invariants

Preserve the ordinary in-order walk, receiver acquisition, live and replacement slots, omitted defaults and metered scratch refunds.

#### Required validation

Exercise reordered and natural fields, first-error reversals, projection and omission controls.

#### Linked findings

None.

### AUD-0125-F03: Skip the required rewrite for completed constant operands

- State: `closed`
- Kind: `Performance`

#### Evidence

`template_head_parser/directive_args.rs:209–218` sends a literal through required execution with a free const function but no scheduled method. The scheduled path already exits on no callees. `forwarded_sibling_preserves_hidden_calls_and_its_own_defaults` includes such a literal.

#### Counter-explanation tested

The retention flag governs nested operands. A constant root has no remaining substitution, projection or child to rewrite.

#### Violated contract or cost

Unnecessary attempt counters and walk storage per literal (`const_execution/{budget.rs:210–218,rewrite.rs:48–61,194–225,414–465,915–970,values.rs:1157–1176}`).

#### Root owner

Required expression completion.

#### Suggested correction

Return the completed constant without a graph scan.

#### Fix scope and preserved invariants

Keep nested declarations and transitive readiness checks.

#### Required validation

Compare rewrite entries, results and call counts under both schedules for literal, stored and nested defaults and decorators.

#### Linked findings

None.

## Resolution

Fixed at `f5b9288c1f` after acceptance at `79c5141073`. A rebuild shares child summaries only within its immutable input. Arbitrary roots still validate. Ordered operands choose one schedule and restore slot order. Constant rows bypass registry and rewrite setup. No timing claim.

Independent verification compared the original evidence with the corrected owners, consumers and assertions. The projection review traced saved diagnostics and test receipts; the declaration review also replayed 96 CLI inputs (49 valid, 47 expected rejections). The scoped gate passed 1,261 Rust tests, 134 CLI probes, 14 HTML and one HTML-Wasm outcomes, formatting, Clippy and both documentation commands. This closes the findings, not the subsequent ordinary-expression staging work or integrated validation.

## Checked and clean

- Suspension stores typed operands, argument router and occupancy, expression/group state, postfix receiver, collection builder and loop prefix. `resume_after` uses the existing scheduler stack and filters complete prerequisites. Signature resumption retains its parameter index and preceding dependencies. No second declaration driver or replay of completed argument prefixes found.
- `EagerValue` deliberately retains guard-only payloads and known-true conditional loops until required argument eligibility is known. `ConstRequired`, executable-aware value classification and ordinary runtime preparation do not have interchangeable obligations. The retained pre/post probes show why dropping those visits is invalid: formerly accepted inactive/guard-only true loops now diagnose `MOTH-SYNTAX-0022`, while positive and ordinary runtime controls remain accepted.
- Captured values are folded before replay, with occurrence reuse and distinct loop executions. Hidden consumed sources retain provenance; guard-only contents are not executed. Owned projection transfer moves child lists, borrowed replay checks nested pieces before copying, and shared membership takes the unique-owner move path when available. Group creation, repeated expansion and zero-output iteration accounting have separate purposes. No evidence supports removing these charges.
- Effective handoff retains the selector, header and aggregate owner, but uses empty sequences for proven inactive bodies. The text and ordered HIR dispatchers consume those sequences without lowering discarded body expressions. Empty sequence checks use stored length or the text cursor rather than counting the entire string; range emptiness does not execute iterations. Numeric completion restores the authored policy.
- Phase 6 retains the broader preparation/layout and repeated runtime slot-validation investigation, wide-template emission measurements, deep/wide comparison and general representation cleanup. No proposed global cache, interpreter redesign or removal of mandatory validation. No separate out-of-kind lead.

## Limitations

Read-only inspection and retained evidence. No integrated or release qualification, typed helper publication, folded maps, general signature readiness, other grammar or system-wide Phase 6 review.
