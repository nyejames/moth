# AUD-0135: Ordinary template staging - style

- State: `complete`
- Kind: `Style`
- Area: `frontend.ast.required_template_calls` - Phase 5 delta: mandatory operands, ordinary staging, selected replay, typed numeric and runtime handoff
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `4929e206f6..bf0e29db3f` on `feature/wiring-official-handoff`. 2,269 scoped Rust tests passed, 467 CLI inputs (218 valid, 249 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy` and docs check and release build (95 files). Integrated qualification not run.

## What was inspected

All 58 scoped diff paths read, with relevant surrounding owners and consumers. Under `src/compiler_frontend/ast/`, `.rs` implied:

- `mod`, `ast_nodes`, `numeric_construction`, `const_values/{binding,resolver,const_execution/rewrite}`, `expressions/{eval_expression/evaluator,function_calls,parse_expression,parse_expression_templates}`, `field_access/parse_chain`, `module_ast/{scope_context,emission/emitter,environment/{constant_resolution,function_signatures}}`.
- `statements/{collections,declarations,functions,loop_headers,never_call,numeric_body_completion,tests/{loop_parsing_tests,never_call_tests}}`, `tests/numeric_construction_tests`.
- `templates/{mod,create_template_node,template_body_parser,template_head_parser/directive_args,template_slots/runtime_plan/sources,tests/{ordered_construction_tests,template_tests}}`.
- `templates/tir/{mod,capacity_proof,expression_constness,expression_overlays,fold/reducer,handoff_materialization,numeric_intake,preparation,public_const_rebuild,slot_composition/{head_receiver,helpers},store,summary,view,tests/{fold_view_tests,hir_handoff_tests,preparation_tests,wrapper_context_fold_tests}}`.

Adjacent `src/compiler_frontend/`: `compiler_messages/{compiler_bug,diagnostics/{families/choices_control_flow,reason_keys,reasons},render/templates}.rs`, `hir/hir_expression/templates/{ordered,render_append,slot_application}.rs`. Fixtures `tests/cases/{cast_user_same_file_string_success,const_function_does_not_fold_runtime_templates_success}/{expect.toml,input/@entry.moth}`.

## Authorities read

`AGENTS.md`, audit guide, Style checklist and recording rules. `AGENTS.md`, code-review skill; `docs/roadmap/{audit-guide,audit-log,open-audit-findings,completed_audits_log,roadmap,audit-kinds/{README,style},audits/README,audits/closed_audits/AUD-0128-template-completion-style,plans/{moth-new-syntax-implementation-plan,frontend-preparation-after-syntax-plan}}.md`; `docs/{bug-reports,compiler-design-overview,compiler-data-layout-design,unified-bracket-construction-design,moth-surface-syntax-design}.md`; `docs/developer-docs/{style-guide/{style-guide,testing,validation},language/overview}.mtf`; `docs/docs/progress/@entry.moth`; `docs/docs/{cheatsheet/moth-language-cheatsheet,templates/{template-basics,template-slots,child-wrappers,template-control-flow},constants/{constant-bindings,constant-folding,const-templates},functions/{calls-and-access,parameters-and-defaults},loops/{conditional-loops,collection-loops,range-loops}}.mtf`. Prior and current packet material under `tmp/syntax-phase4-9e725c70/{p5exit-c36204da83/audit-packet.md,p55-79c5141073/ledger.md,p56-f5b9288c1f/{delta-audit.md,ledger.md,emit7.tsv,extra8.tsv,extra9.tsv}}`.

## Existing findings and active plans checked

Syntax migration Phase 5, [AUD-0128](../closed_audits/AUD-0128-template-completion-style.md), the coverage log and bug queue. Prior coverage through `4929e206f6` stands outside this delta.

## Findings

### AUD-0135-F01: Report a lost ordinary-call schedule through the compiler-bug lane

- State: `closed`
- Kind: `Style`

#### Evidence

`src/compiler_frontend/ast/templates/tir/expression_overlays.rs:95–100`. `OrdinaryTemplateCalls::collect` sets `collector.calls = Some(Self::default())`, successfully collects the template, then extracts the schedule with `expect`. The collector only borrows the schedule to append steps; it never removes it. Therefore absence is a proved compiler invariant, not a source or operational failure. The neighbouring missing-control, missing-selector and wrong-continuation branches at lines 122, 137, 166 and 182 already use `compiler_bug!`. The host hook in `compiler_messages/compiler_bug.rs:21–38` delegates an ordinary panic instead of presenting a structured report.

#### Counter-explanation tested

The `expect` is locally safe today. That proves the appropriate failure lane rather than exempting it from the explicit diagnostic rule. No current source-triggered panic is alleged. A host conversion of ordinary panic strings into structured reports, or removal of the optional extraction, would disprove the concern.

#### Violated contract or cost

A proven invariant bypasses structured compiler-bug reporting.

#### Root owner

`OrdinaryTemplateCalls::collect`.

#### Suggested correction

At the overlay collector, eliminate the impossible extraction or use `compiler_bug!` with `CompilerStage::AstConstruction` and the schedule-establishment invariant. Preserve the shared overlay traversal, source order, selected-site overrides and heap continuation.

#### Fix scope and preserved invariants

No change to the traversal or failure channels for authored input.

#### Required validation

the ordinary-call controls and compiler-bug payload tests, formatting and Clippy. Related precedent: closed AUD-0128-F01, distinct new site.

#### Linked findings

AUD-0128-F01 (distinct site).

### AUD-0135-F02: Import staging dependencies instead of embedding full paths in calls

- State: `closed`
- Kind: `Style`

#### Evidence

`src/compiler_frontend/ast/statements/never_call.rs:77–85`, also line 90. Five of six service parameters repeat full crate paths. The completion closure repeats the entire evaluator path and compresses seven arguments onto one line. The same new pattern appears in `field_access/parse_chain.rs:1062–1063`, `const_values/const_execution/rewrite.rs:724–727,797,1128`, `expressions/parse_expression_templates.rs:295–303`, `templates/create_template_node.rs:1146–1148`, `templates/tir/expression_overlays.rs:109,162` and `statements/collections.rs:2050,2090`. The latter already imports `DiagnosticDraft` at line 42. In contrast, `expressions/parse_expression.rs:9–11,179–187` imports the same completion function and exposes each service separately. Comparing the ordinary, terminating and replay boundaries currently requires reading through long module prefixes to identify the actual operation and argument order.

#### Counter-explanation tested

Qualification can distinguish owners, but these names have no demonstrated collision; `never_call.rs` already imports adjacent path and string identities. The guide explicitly requires module imports even for signature-only types. A genuine conflicting binding or deliberately distinct same-named type would justify a short qualification at that site.

#### Violated contract or cost

Repeated full paths obscure the operation and service order; the style guide requires imports for signature types too.

#### Root owner

The listed frontend call sites.

#### Suggested correction

Import the affected types and operations in their owning files and use straightforward multiline calls. No service container, new wrapper, module move or API redesign. Preserve borrow boundaries, argument order and all failure propagation.

#### Fix scope and preserved invariants

No new service containers, wrappers or module moves.

#### Required validation

focused compilation, formatting, Clippy and the Never/catch, numeric replay and ordinary staging tests. No duplicate open finding identified.

#### Linked findings

None.

## Triage

Accepted against `bf0e29db3f`. Use the structured invariant path and import the listed staging dependencies without changing signatures or introducing service bundles.

## Resolution

Accepted, fixed and independently checked against `9561ad5789`. Lost call scheduling uses a structured compiler invariant at AST construction. The cited callers import staging types and operations rather than hiding argument order in repeated module paths. Independent static verification traced the cited owners and immediate consumers against the original evidence.

Gate 2: 2,532 scoped Rust tests passed, 559 CLI checks (254 successes, including six with naming warnings, 305 expected source refusals), 21 HTML and two HTML-Wasm outcomes, `just fmt-check`, `just clippy`, docs check and release build (95 files). No integrated qualification or throughput claim.

## Checked and clean

- AUD-0128-F01’s two original sites now use structured invariant reports. F02’s declaration policy now names `Ordinary`, `Local` and `Scheduled`, with payload discard and numeric staging independently restored. No old `defer_required_const_calls` or `EagerValue` production reference found.
- Traced mandatory directive completion and suspension through scope policy, expression parsing, replay and rewrite; the const-body refusal has explicit reason, stable key, family code, rendered message and suggestion.
- `TemplateReplay::Typed` distinguishes settled composition awaiting numeric installation from an unresolved draft. `RewriteStep::TemplateOperand` resumes the same walk, and `SiteStep` distinguishes operands from selection boundaries. The two AST visitors and Never completion share authored-slot ordering. The deliberate receiver-first and slot-restoration paths are readable.
- Effective expression identity controls skipped inline emission; structural identity still controls inline role. Immutable projection returns the occurrence fact, and the immediate TIR consumer records it. The fold, capacity, handoff and HIR consumers distinguish absence from selected or materialised empty output. Saved `emit7.tsv` shows both initial false-selector failures; `extra8.tsv` resolves these but records both nested text and ordered panic pairs; `extra9.tsv` accepts all corresponding pairs.
- The shared receiver-span transition distinguishes transparent guards, forwarded applications and independent nested values. Local summary reuse is scoped to immutable rebuilds. The changed test tables identify concrete output, failure, span and execution-count differences.
- **Not findings:** file size, splitting the ordered-construction tests, general parser/reducer/overlay reorganisation and repeated fixture setup belong to Phase 6. The small projection tuple has named destructuring at its sole consumer; no separate redesign justified. No incidental out-of-kind lead.

## Limitations

Read-only source trace and retained gate 9 evidence: 2,269 scoped Rust tests, 467 CLI inputs, 21 HTML and two HTML-Wasm outcomes, formatting, Clippy and documentation checks/release build passed per packet. No independent execution or integrated qualification. Excludes general readiness, portable typed publication, map policy, target qualification and Phase 6 broad simplification.
