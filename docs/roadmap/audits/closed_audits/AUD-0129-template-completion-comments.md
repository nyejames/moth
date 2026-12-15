# AUD-0129: Local template call completion - comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.ast.required_template_calls` - scheduled declaration operands, local template selection, replay and effective handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `2fb443b62f..4929e206f6` on `feature/wiring-official-handoff`. The latest correction passed 1,256 filtered Rust tests, 76 paired CLI inputs, ten HTML and one HTML-Wasm outcomes, formatting, Clippy and documentation gates. No integrated qualification.

## What was inspected

Changed surfaces and immediate context, grouped under `src/compiler_frontend/ast/` (`.rs`):

- `mod`, `directive_wait`, `numeric_construction`, `const_eval/mod`, `const_values/{mod,binding,resolver,store,required_calls,const_execution/{mod,rewrite,execute}}`.
- `expressions/{anonymous_const_record,call_arguments,error,function_calls,parse_expression,parse_expression_dispatch,parse_expression_templates,expression_rewrite,eval_expression/evaluator}`, `field_access/{field_member,parse_chain}`.
- `module_ast/{scope_context,scope_context/required_services,emission/emitter,environment/{mod,builder,constant_resolution,function_signatures,type_resolution},finalization/normalize_ast}`.
- `statements/{body_dispatch,collections,declarations,functions,loop_headers,loops,numeric_body_completion}`.
- `templates/{mod,create_template_node,error,template_body_parser,template_folding,template_control_flow/{mod,const_folding,types},template_head_parser/{mod,child_decorators,control_flow_suffix,core_directives,directive_args,head_parser}}`.
- `templates/tir/{mod,capacity_proof,construction_context,expression_constness,handoff_materialization,numeric_intake,preparation,public_const_rebuild,fold/{mod,control_flow,reducer,wrappers},slot_composition/{contributions,head_receiver}}`.
- `expressions/tests/function_call_tests`, `statements/match_patterns/tests/literal_tests`, `tests/{fast_use_witness_tests,numeric_construction_tests}`, `templates/{tests/{create_template_node/mod,ordered_construction_tests},tir/{fold/tests/reducer_tests,tests/{hir_handoff_tests,numeric_intake_tests}}}`.

Additional context under `src/compiler_frontend/`: `compiler_messages/{diagnostics/{families/choices_control_flow,reason_keys,reasons},render/templates}.rs`, `hir/hir_expression/templates/{ordered,render_append,slot_application}.rs`. Case diffs: `tests/cases/manifest.toml`, `{const_function_does_not_fold_runtime_templates_success,const_function_nested_template_call_success,const_receiver_template_sites}/{input/@entry.moth,expect.toml}` and `template_hidden_slot_capture_export_rejected/{expect.toml,input/{@config,@entry,@package,client/@mod}.moth}`.

## Authorities read

Audit guide, Comments checklist, `AGENTS.md` and applicable style, testing and validation routes. Read `AGENTS.md`, code-review skill, audit guide, kind index and Comments checklist, report schema, relevant audit-log/open-findings/completed-log and bug-queue entries, closed AUD-0105 and AUD-0120. Existing AST output-policy and const-freeze comment leads concern other owners and do not duplicate these candidates. Checked roadmap and syntax plan Phase 5/exit, post-syntax preparation Tasks 1–2, compiler invariants and specified Stage 4 sections, data-layout source/token/diagnostic sections, B11/B19–26, S10, language overview, cheatsheet, progress, style/testing/validation, and relevant canonical template, constant, caller/default and loop contracts.

## Existing findings and active plans checked

Syntax migration Phase 5 and its exit criteria, post-syntax frontend preparation, bug queue, progress, coverage log and open reports. AUD-0105 and AUD-0120. Existing AST output policy and freeze comments concern different statements.

## Findings

Triage after `79c5141073`: accepted all findings in this report. Align contracts with the registry, replacement order, projection and suspension owners. Keep implementation changes under the separately accepted findings.

### AUD-0129-F01: Correct the executable evidence contract

- State: `closed`
- Kind: `Comments`

#### Evidence

`templates/tir/preparation.rs:401–408` says only the executor owns the registry. `const_values/resolver.rs:335–344` also supplies it for eager arguments.

#### Counter-explanation tested

Deferred declaration and discarded validation admit typed calls without membership. Only live execution is exclusive to the executor.

#### Violated contract or cost

The shared contract misstates when a source call is eligible.

#### Root owner

TIR preparation with source bindings.

#### Suggested correction

Distinguish live bindings, eager registry evidence and deferred validation.

#### Fix scope and preserved invariants

Documentation only. Preserve selected execution and runtime classification.

#### Required validation

Trace `const_execution/execute.rs:1477`, resolver and `eager_const_arguments_keep_inactive_template_calls_unevaluated`.

#### Linked findings

None.

### AUD-0129-F02: Distinguish execution order from replacement order

- State: `closed`
- Kind: `Comments`

#### Evidence

`const_values/const_execution/rewrite.rs:138–143` promises source order at completion. Lines 375–386 restore resolved slots for `Pair(second = divide(3), first = divide(2))`.

#### Counter-explanation tested

The permutation applies to replacement rows, not just the separate live stack.

#### Violated contract or cost

A maintainer could read the first slot as the first argument evaluated.

#### Root owner

`RewriteWalk.results`.

#### Suggested correction

Describe authored execution, parent order and slice lifetime.

#### Fix scope and preserved invariants

Documentation only. Preserve permutation, provenance and first failure.

#### Required validation

Check `declaration_fields_complete_before_projection_in_authored_order` and `expressions/expression_rewrite.rs`.

#### Linked findings

None.

### AUD-0129-F03: Describe local and portable projection consumers

- State: `closed`
- Kind: `Comments`

#### Evidence

`templates/tir/fold/reducer.rs:186–216` and `public_const_rebuild.rs:1–8` describe public text and imported templates. `Members`, `LocalSlot`, `Group` and `Member` only enter local pattern reconstruction.

#### Counter-explanation tested

`const_values/binding.rs:668–680` refuses these pieces at the portable boundary; individual variant comments do not describe both consumers.

#### Violated contract or cost

The shared type suggests a portable representation for module-local identities.

#### Root owner

Folded piece type and rebuild module header.

#### Suggested correction

Name both destinations and the local-only pieces.

#### Fix scope and preserved invariants

Documentation only. Preserve fresh occurrences, occupancy, grouped absence, replay charges and portable refusal.

#### Required validation

Trace `open_declaration_reuses_selected_calls_across_applications`, `projected_inline_rows_distinguish_absence_from_empty_members` and the portable refusal.

#### Linked findings

None.

### AUD-0129-F04: Identify the delimiter-checked operand on resumption

- State: `closed`
- Kind: `Comments`

#### Evidence

`templates/template_head_parser/directive_args.rs:160–169` attributes the delimiter check to enclosing frames. The helper checks after its parser returns and then creates `Operand`.

#### Counter-explanation tested

A nested wait exits the outer closure before the outer check. Only the matching frame owns a checked end position.

#### Violated contract or cost

The comment invites bypassing validation or replaying the completed operand.

#### Root owner

`declaration_operand`.

#### Suggested correction

Distinguish the completed typed operand from its unfinished enclosing parsers.

#### Fix scope and preserved invariants

Documentation only. Preserve one typed parse, delimiter diagnostics and nested demand order.

#### Required validation

Check resumed decorators, completed method receivers and successive parameter waits.

#### Linked findings

None.

## Resolution

Fixed at `f5b9288c1f` after acceptance at `79c5141073`. Registry readiness, operand scheduling and slot restoration, local versus portable projection and delimiter ownership now agree with their implementation.

Independent verification compared the original evidence with the corrected owners, consumers and assertions. The projection review traced saved diagnostics and test receipts; the declaration review also replayed 96 CLI inputs (49 valid, 47 expected rejections). The scoped gate passed 1,261 Rust tests, 134 CLI probes, 14 HTML and one HTML-Wasm outcomes, formatting, Clippy and both documentation commands. This closes the findings, not the subsequent ordinary-expression staging work or integrated validation.

## Checked and clean

- `directive_wait.rs`, scope detachment and schedule dispatch correctly explain preserving lexical frames and numeric domains while releasing declaration tables. Both constant headers and parameter defaults resume against fresh authority. Loop-prefix comments correctly distinguish bounded cursor positions and prevent a failed probe from consuming a resumed operand.
- `NumericPolicy`, `NumericPolicyScope`, retained intake and body completion explain restoring the authored policy rather than making inactive calls executable. The changed tests exercise nested overrides, later siblings and deferred empty-loop controls. No additional per-field narration is necessary.
- `EagerValue` and its guard-payload and true-loop branches explain why optional folding must retain const-only obligations. `argument_depth` explains constructor descendants and sibling isolation. Required completion subsequently checks structural restrictions before selection. The retained paired evidence rejects hidden true loops, accepts inactive calls and rejects mixed runtime arguments.
- Preparation’s consumed-source comments distinguish unconditional eligibility from surviving open-slot facts. Capture/replay comments distinguish hidden value reads from guard-only presence, guard-owned reads, owned transfer and charged repeated expansion. Immediate receiver, fixed-bound preservation and selected-empty versus structural absence are supported by adjacent implementation and assertions.
- Effective selector/header handoff removes only unreachable executable children. The owning entry and aggregate survive; text and ordered HIR consumers still dispatch the enclosing control. The overlay test independently asserts the authored true body and effective false empty sequence.
- Module-constant opener rejection and explicit local `#` refusal inside const bodies explain the missing execution/readiness owner without asserting that ordinary bindings or interpreted const functions are unsupported.

## Limitations

Read-only inspection and retained evidence. No integrated or release qualification, typed helper publication, folded maps, general signature readiness, other grammar or system-wide Phase 6 review.
