# AUD-0126: Local template call completion - redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.ast.required_template_calls` - scheduled declaration operands, local template selection, replay and effective handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `2fb443b62f..4929e206f6` on `feature/wiring-official-handoff`. The latest correction passed 1,256 filtered Rust tests, 76 paired CLI inputs, ten HTML and one HTML-Wasm outcomes, formatting, Clippy and documentation gates. No integrated qualification.

## What was inspected

Read committed production and test hunks, relevant surrounding owners and adjacent consumers under `src/compiler_frontend/ast/` (Rust paths below omit `.rs`):

- `mod`, `directive_wait`, `numeric_construction`, `const_eval/mod`, `const_values/{binding,resolver,store,required_calls,const_execution/{rewrite,execute}}`.
- `expressions/{anonymous_const_record,call_arguments,error,function_calls,parse_expression,parse_expression_dispatch,parse_expression_templates,eval_expression/evaluator,tests/function_call_tests}`, `field_access/{field_member,parse_chain}`.
- `module_ast/{environment/{builder,constant_resolution,const_declaration_schedule,function_signatures,type_resolution},scope_context,scope_context/required_services,emission/emitter,finalization/normalize_ast}`.
- `statements/{body_dispatch,collections,declarations,functions,loop_headers,loops,numeric_body_completion,match_patterns/tests/literal_tests}`, `tests/{fast_use_witness_tests,numeric_construction_tests}`.
- `templates/{mod,create_template_node,error,template_body_parser,template_folding,template_control_flow/{mod,const_folding,types},template_head_parser/{mod,child_decorators,control_flow_suffix,core_directives,directive_args,head_parser},template_slots/runtime_plan/tests/sites_tests,tests/{create_template_node/mod,ordered_construction_tests}}`.
- `templates/tir/{mod,capacity_proof,construction_context,expression_constness,expression_sites,handoff_materialization,numeric_intake,preparation,public_const_rebuild,fold/{control_flow,reducer,wrappers,tests/reducer_tests},slot_composition/{contributions,head_receiver,helpers},tests/{hir_handoff_tests,numeric_intake_tests}}`.

Adjacent `src/compiler_frontend/{compiler_messages/{diagnostics/{families/choices_control_flow,reason_keys,reasons},render/templates},hir/hir_expression/templates/{ordered,render_append}}.rs`; `tests/cases/manifest.toml` and input/expectation changes for `const_function_does_not_fold_runtime_templates_success`, `const_function_nested_template_call_success`, `const_receiver_template_sites`, `template_hidden_slot_capture_export_rejected`, including the latter's project and client inputs.

## Authorities read

Audit guide, Redundancy checklist, `AGENTS.md` and applicable style, testing and validation routes. `AGENTS.md`; `docs/roadmap/{audit-guide.md,audit-kinds/{README,redundancy}.md,audits/README.md,audit-log.md,open-audit-findings.md,completed_audits_log.md,roadmap.md,plans/{moth-new-syntax-implementation-plan,frontend-preparation-after-syntax-plan}.md}`; closed Redundancy audits AUD-0102, AUD-0109 and AUD-0117; `docs/{bug-reports,compiler-design-overview,compiler-data-layout-design,moth-surface-syntax-design,unified-bracket-construction-design}.md`; routed language, memory, access/aliasing, style, testing and validation authorities; `docs/docs/progress/@entry.moth`, cheatsheet and canonical template, constant, call/default and loop references.

## Existing findings and active plans checked

Syntax migration Phase 5 and its exit criteria, post-syntax frontend preparation, bug queue, progress, coverage log and open reports. AUD-0102, AUD-0109 and AUD-0117. The existing runtime boundary walk is already queued.

## Findings

Triage after `79c5141073`: accepted all findings in this report. Drop completed style and output copies. Reuse the accepted step split without changing malformed-header rejection or delimiter ownership.

### AUD-0126-F01: Drop completed facts from template continuations

- State: `closed`
- Kind: `Redundancy`

#### Evidence

`create_template_node.rs:753–759` carries the explicit-directive flag after default style selection. `template_body_parser.rs:160–178,261–273` retains the output alongside the restored construction context.

#### Counter-explanation tested

Style selection is not re-entered. The receiver and construction context have the same lifetime and cross the wait together.

#### Violated contract or cost

Suspension and restoration maintain facts with no independent consumer.

#### Root owner

Template decorator and inference frames.

#### Suggested correction

Drop the flag after selection and use the output on the restored context.

#### Fix scope and preserved invariants

Keep the cursor, body mode, style and end policy, pending defaults and known versus inferred receivers.

#### Required validation

Verify implicit Markdown, successive decorators, missing inference, `nested_default_resumes_deferred_decorator_before_its_body` and `typed_slot_defaults_complete_once_before_application`.

#### Linked findings

None.

### AUD-0126-F02: Reuse the accepted range-step marker

- State: `closed`
- Kind: `Redundancy`

#### Evidence

`statements/loop_headers.rs:1107–1115,1206–1213` saves a completed end and the by position but searches that window again on resumption.

#### Counter-explanation tested

The end can be saved only after accepting that marker. Repeating the discovery validates no different input.

#### Violated contract or cost

Two owners of the same split and an unnecessary token walk.

#### Root owner

Range header step continuation.

#### Suggested correction

Use the saved marker after completing the end. Discover the marker only on first entry.

#### Fix scope and preserved invariants

Keep malformed and repeated-marker errors, step typing, spans and order.

#### Required validation

Run `nested_default_resumes_range_bounds_and_collection_steps`, including four-call `[0]` and two-call `[0,2,4]`, and the `loop_by`/literal pair.

#### Linked findings

None.

## Resolution

Fixed at `f5b9288c1f` after acceptance at `79c5141073`. Removed duplicate state in style completion, the inference output copy and the second step search. Cursor and completed construction facts survive suspension. Resumed collection and range results remain covered.

Independent verification compared the original evidence with the corrected owners, consumers and assertions. The projection review traced saved diagnostics and test receipts; the declaration review also replayed 96 CLI inputs (49 valid, 47 expected rejections). The scoped gate passed 1,261 Rust tests, 134 CLI probes, 14 HTML and one HTML-Wasm outcomes, formatting, Clippy and both documentation commands. This closes the findings, not the subsequent ordinary-expression staging work or integrated validation.

## Checked and clean

- **Preparation and folding:** Eager preparation protects pending calls before simplification; argument eligibility, required structural validation and final runtime preparation answer different questions. Root inserts, structured helper projections, eager values and live execution share the reducer but require different admission, output, budget and transfer behavior. No competing evaluator established.
- **Demand and scheduling:** Dependency discovery versus early-exit presence queries, declaration readiness versus lexical selection, and argument occupancy versus retained expression values have distinct consumers. Suspended scopes restore current services without rebuilding a dependency graph. The old speculative range parse is removed.
- **Capture and replay:** Guard-only payload validation cannot replace execution of hidden consumed arguments. Authored capture, surviving occurrence replay and hidden provenance are distinct. Same-head loops still own execution when their aggregate is discarded. Fresh occurrence identities and live versus stored operands justify separate state.
- **Numeric and handoff:** Independent numeric roots versus enclosing-body completion, direct versus forwarded capacity checks and temporary discarded-payload policy restoration all have distinct owners. Eager ordered type access also exists without initializer execution; removing either capability wholesale is unjustified. The normalized runtime slot versus general handoff paths have distinct outputs. The repeated runtime boundary walk is the pre-existing AUD-0109/bug-queue item, not a new Phase 5 finding.
- **Controls:** The retained exit probes distinguish inactive from selected failures, mixed runtime arguments from type mismatches, and opener rejection for direct module constant `if`/match under both schedules from admission in ordinary and interpreted contexts. No obsolete compatibility path or removable test cluster established.

## Limitations

Read-only inspection and retained evidence. No integrated or release qualification, typed helper publication, folded maps, general signature readiness, other grammar or system-wide Phase 6 review.
