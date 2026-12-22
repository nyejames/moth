# AUD-0130: Local template call completion - documentation

- State: `complete`
- Kind: `Documentation`
- Area: `frontend.ast.required_template_calls` - scheduled declaration operands, local template selection, replay and effective handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `2fb443b62f..4929e206f6` on `feature/wiring-official-handoff`. The latest correction passed 1,256 filtered Rust tests, 76 paired CLI inputs, ten HTML and one HTML-Wasm outcomes, formatting, Clippy and documentation gates. No integrated qualification.

## What was inspected

- `src/compiler_frontend/ast/{directive_wait,const_values/{required_calls,const_execution/rewrite},expressions/{function_calls,call_arguments,parse_expression,eval_expression/evaluator},module_ast/{scope_context,emission/emitter,environment/{constant_resolution,const_declaration_schedule,function_signatures,type_resolution}},statements/{declarations,numeric_body_completion},templates/{template_head_parser/{directive_args,core_directives,child_decorators,control_flow_suffix},tir/{preparation,expression_constness,numeric_intake,fold/reducer,handoff_materialization,public_const_rebuild},tests/ordered_construction_tests}}.rs`; `src/compiler_frontend/compiler_messages/{diagnostics/{reason_keys,reasons,families/choices_control_flow},render/templates}.rs`.
- `tests/cases/manifest.toml`, `{const_function_does_not_fold_runtime_templates_success,const_function_nested_template_call_success,const_receiver_template_sites,template_hidden_slot_capture_export_rejected}/{input/@entry.moth,expect.toml}`, hidden-capture `input/{@config.moth,@package.moth,client/@mod.moth}`, `typed_slot_decorator_export/expect.toml`.

## Authorities read

Audit guide, Documentation checklist, `AGENTS.md` and applicable style, testing and validation routes. - `AGENTS.md`, `index.md`; `docs/{bug-reports,compiler-design-overview,compiler-data-layout-design,unified-bracket-construction-design,moth-surface-syntax-design}.md`; `docs/developer-docs/{language/overview,style-guide/{style-guide,testing,validation}}.mtf`.
- `docs/docs/{cheatsheet/moth-language-cheatsheet,templates/{template-basics,template-slots,child-wrappers,template-control-flow},template-directives/{slots,child-wrapping},constants/{constant-bindings,constant-folding,const-templates},functions/{calls-and-access,parameters-and-defaults},loops/{conditional-loops,collection-loops,range-loops}}.mtf`, `docs/docs/progress/@entry.moth`, `docs/_release/docs/{templates,progress}/index.html`.
- `docs/roadmap/{audit-guide,audit-log,open-audit-findings,completed_audits_log,roadmap,audit-kinds/{README,documentation},audits/README,audits/closed_audits/AUD-0121-bracket-operands-documentation,plans/{moth-new-syntax-implementation,frontend-preparation-after-syntax}-plan}.md`. Checked adjacent stale construction coverage, Phase 4 documentation closeout, open findings and queued publication, donor-label, inline-loop and receiver-dependent limitations.

## Existing findings and active plans checked

Syntax migration Phase 5 and its exit criteria, post-syntax frontend preparation, bug queue, progress, coverage log and open reports. Adjacent stale construction coverage, AUD-0121, queued publication, donor labels, inline loops and receiver-dependent operands. An ordinary call precedence lead was reproduced separately and routed to the bug queue.

## Findings

None.

## Checked and clean

- The slot and decorator references agree with compiler Stage 4: mandatory operands complete once before enclosing argument execution, including unused or inactive payloads. The scheduled path retains typed operands and lexical/parser frames, demands exact callees and resumes through the existing scheduler. The index points to the actual continuation owner.
- Canonical routing distinguishes hidden consumed arguments from guard-only payloads, owning loops from discarded inserts, structural no-output from selected empty values, and occupancy from rendering. The reducer captures in authored order and preserves hidden provenance. The integration assertions distinguish repeated defaults and explicit empty suppression (`946/9 ok`) and require the hidden project dependency diagnostic at `client/@mod.moth:8:1` on both targets.
- Static selection does not waive validation. Ordinary intake and effective runtime materialisation use the same skip predicate, retaining headers and aggregate wrappers. Required argument preparation checks executable availability and structural eligibility before selection. The final paired probes distinguish inactive successful calls, dynamic/selected division failures, runtime-argument rejection, invalid operand types and invalid `loop true` inside discarded payloads.
- The direct module `#` value-block refusal is a current restriction, not a permanent language prohibition. Declaration dispatch diagnoses the opening `if` before value-block descent. The recorded paired full-match, inferred, option, invalid-condition and invalid-arm probes corroborate `MOTH-RULE-0053`; ordinary and interpreted const-function controls succeed. Phase 9.2 retains branch scopes, statement progress and selected execution as admission requirements. Explicit const-body local `#` calls have a separate typed refusal and post-syntax Task 1 replacement obligation. Task 2 retains general selected-signature readiness.
- Local retained projections do not imply portable typed helper support. Progress, the existing typed-export refusal, B22 and Phase 8 distinguish ordinary completed publication from future portable wrapper/insertion contracts. The removed bug entries have corresponding fixes or explicit bounded deferrals. The new prose appears in the rendered progress and template pages.

## Limitations

Read-only inspection and retained evidence. No integrated or release qualification, typed helper publication, folded maps, general signature readiness, other grammar or system-wide Phase 6 review.
