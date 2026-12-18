# AUD-0128: Local template call completion - style

- State: `complete`
- Kind: `Style`
- Area: `frontend.ast.required_template_calls` - scheduled declaration operands, local template selection, replay and effective handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `2fb443b62f..4929e206f6` on `feature/wiring-official-handoff`. The latest correction passed 1,256 filtered Rust tests, 76 paired CLI inputs, ten HTML and one HTML-Wasm outcomes, formatting, Clippy and documentation gates. No integrated qualification.

## What was inspected

Under `src/compiler_frontend/ast/` (Rust suffix `.rs`):

- `mod`, `directive_wait`, `numeric_construction`, `const_eval/mod`, `const_values/{binding,resolver,store,required_calls,const_execution/rewrite}`
- `module_ast/{scope_context,emission/emitter,environment/{builder,constant_resolution,function_signatures,type_resolution},finalization/normalize_ast}`
- `expressions/{anonymous_const_record,call_arguments,error,function_calls,parse_expression,parse_expression_dispatch,parse_expression_templates,eval_expression/evaluator,tests/function_call_tests}`, `field_access/{field_member,parse_chain}`
- `statements/{body_dispatch,collections,declarations,functions,loop_headers,loops,numeric_body_completion,match_patterns/tests/literal_tests}`, `tests/{fast_use_witness_tests,numeric_construction_tests}`
- `templates/{mod,create_template_node,error,template_body_parser,template_folding,template_control_flow/{mod,const_folding,types},template_head_parser/{mod,child_decorators,control_flow_suffix,core_directives,directive_args,head_parser},template_slots/runtime_plan/tests/sites_tests,tests/{create_template_node/mod,ordered_construction_tests}}`
- `templates/tir/{mod,capacity_proof,construction_context,expression_constness,handoff_materialization,numeric_intake,preparation,public_const_rebuild,fold/{mod,control_flow,reducer,wrappers,tests/reducer_tests},slot_composition/{contributions,head_receiver},tests/{hir_handoff_tests,numeric_intake_tests}}`

Adjacent `src/compiler_frontend/` Rust: `compiler_messages/{compiler_bug,diagnostics/{families/choices_control_flow,reason_keys,reasons},render/templates,tests/compiler_bug_tests}`, `hir/hir_expression/templates/{ordered,render_append,slot_application}`.

`tests/cases/manifest.toml`; `tests/cases/{const_function_does_not_fold_runtime_templates_success,const_function_nested_template_call_success,const_receiver_template_sites,template_hidden_slot_capture_export_rejected}/{expect.toml,input/@entry.moth}` and the last case’s `input/{@config.moth,@package.moth,client/@mod.moth}`.

## Authorities read

Audit guide, Style checklist, `AGENTS.md` and applicable style, testing and validation routes. `AGENTS.md`; review skill; `docs/roadmap/{audit-guide.md,audit-kinds/{README,style}.md,audits/README.md,audit-log.md,open-audit-findings.md,completed_audits_log.md,roadmap.md,plans/{moth-new-syntax-implementation-plan,frontend-preparation-after-syntax-plan}.md}`; prior closed Style reports AUD-0104, AUD-0111 and AUD-0119; `docs/bug-reports.md`. No duplicate active finding identified.

`docs/{compiler-design-overview,compiler-data-layout-design,moth-formatter,moth-surface-syntax-design,unified-bracket-construction-design}.md`; `docs/developer-docs/{style-guide/{style-guide,testing,validation},language/overview}.mtf`; `docs/docs/progress/@entry.moth`; `docs/docs/{cheatsheet/moth-language-cheatsheet,templates/{template-basics,template-slots,child-wrappers,template-control-flow},constants/{constant-bindings,constant-folding,const-templates},functions/{calls-and-access,parameters-and-defaults},loops/{conditional-loops,collection-loops,range-loops}}.mtf`.

## Existing findings and active plans checked

Syntax migration Phase 5 and its exit criteria, post-syntax frontend preparation, bug queue, progress, coverage log and open reports. Prior Style reports AUD-0104, AUD-0111 and AUD-0119. No duplicate identified.

## Findings

Triage after `79c5141073`: accepted all findings in this report. Use the structured bug channel at the two established invariants and name declaration policies separately from discarded payloads.

### AUD-0128-F01: Use structured reports at proved invariant failures

- State: `closed`
- Kind: `Style`

#### Evidence

`ast/expressions/parse_expression.rs:1377` and `templates/tir/public_const_rebuild.rs:299–301` use `unreachable!` for an already handled group close and a local slot produced only by the slot arm.

#### Counter-explanation tested

Impossibility selects the compiler-bug lane. The host hook in `compiler_messages/compiler_bug.rs:21–38` delegates unstructured panic payloads rather than converting them.

#### Violated contract or cost

An invariant failure loses the stage, version and host presentation.

#### Root owner

Expression dispatch and local slot reconstruction.

#### Suggested correction

Remove the impossible state or call `compiler_bug!` for AstConstruction naming the establishing guard.

#### Fix scope and preserved invariants

No change to source recovery, frame order or local projection.

#### Required validation

Exercise grouped expressions, typed waits, ordered projections and compiler bug payloads. Check formatting and Clippy.

#### Linked findings

None.

### AUD-0128-F02: Name declaration retention separately from scheduling

- State: `closed`
- Kind: `Style`

#### Evidence

`scope_context.rs:707–718,831–836`: `defer_required_const_calls(false)` enables retention in emitter, local declarations and parameter defaults. Signatures pass true; header resolution passes its scheduler flag.

#### Counter-explanation tested

The two choices differ. Required-call queries block eager evaluation; directive completion alone consults scheduler selection. No producer enables scheduling without retention.

#### Violated contract or cost

A Boolean reads as disabling retention and two Booleans admit an invalid combination.

#### Root owner

Scope declaration policy and its five producers.

#### Suggested correction

Name ordinary, local and scheduled completion explicitly.

#### Fix scope and preserved invariants

Keep payload discard independent, with the existing numeric restoration, eager and interpreted paths and mandatory operand override.

#### Required validation

Check paired order, defaults, entry fragments, explicit locals, inactive and guard-only bodies and numeric continuations.

#### Linked findings

None.

## Resolution

Fixed at `f5b9288c1f` after acceptance at `79c5141073`. The two invariants now use the structured compiler bug channel. Required declaration ownership and discarded selection are separate. The previous Boolean policy and EagerValue path have no remaining callers.

Independent verification compared the original evidence with the corrected owners, consumers and assertions. The projection review traced saved diagnostics and test receipts; the declaration review also replayed 96 CLI inputs (49 valid, 47 expected rejections). The scoped gate passed 1,261 Rust tests, 134 CLI probes, 14 HTML and one HTML-Wasm outcomes, formatting, Clippy and both documentation commands. This closes the findings, not the subsequent ordinary-expression staging work or integrated validation.

## Checked and clean

- Typed waits flow through expression/template error conversion, lexical table detachment, parameter/header scheduling and matching frame restoration. The saved router, current argument, grouped expression, postfix receiver, literal cursor, loop prefix, template stages and inference queue encode real differences. Heap boxing and scope mapping are justified by suspension and fresh declaration authorities.
- `EagerValue` preserves guard-only payloads and true conditional loops until the consumer is known. Required classification consults prepared executable evidence; rewrite depth covers constructor descendants and ends at `CompleteCall`. Ordinary siblings retain runtime eligibility. The module `#` opener refusal precedes arm descent, with separate typed reasons, keys and renderer branches.
- Local projection separates member runs, grouped insertion, local slots and replay; owned transfer and borrowed replay have different charging/lifetime requirements. Effective selector/header removal of inactive bodies retains the enclosing control and loop wrapper. HIR text, ordered and slot dispatch explicitly consume the resulting empty sequences.
- Moth fixtures retain meaningful exact output, ordered artifacts and project-escape reason/site assertions. Existing transitional grammar is not a Phase 5 style defect. Rust tests expose paired schedules, call counts, first failures, capacity facts, occupancy and numeric restoration. File size, repeated setup and wider parser/reducer organisation belong to the explicit Phase 6 review, not independent findings here.

## Limitations

Read-only inspection and retained evidence. No integrated or release qualification, typed helper publication, folded maps, general signature readiness, other grammar or system-wide Phase 6 review.
