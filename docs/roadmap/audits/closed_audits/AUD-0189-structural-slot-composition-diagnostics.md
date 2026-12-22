# AUD-0189: Structural slot composition diagnostics

- State: `complete`
- Kind: `Diagnostics`
- Area: `frontend.ast.structural_slot_composition` - Phase 8B slot keyword grammar, slot loop V1 enforcement and the removal of child decoration across parsing, TIR, runtime plans, handoff, HIR and publication, with migrated packages, docs, editors and corpus.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `951aaebf9`. `just validate` passed with 8,947 library tests, 4,389/4,389 integration cases and a clean docs check. `just test-honesty-audit` passed. Clippy reports only two pre-existing lints in header tests. VS Code tokenization tests fail on the pinned VS Code version in this environment.

## What was inspected

Diagnostics-bearing changes in `git diff 9dcc0cff7 951aaebf9`, with focused reads of their producers and consumers. Paths below are relative to `src/compiler_frontend/` unless qualified.

- Reservation, token projection and retired spellings: `crates/moth-lexical/src/words.rs`, `keywords.rs`, `tokenizer/{schema,lexer}.rs`, `utilities/token_scan.rs`, `headers/{const_fragments,constant_dependencies,moth_template_prepare}.rs` and `source/span.rs`.
- Structural intake, placement, compatibility, ordering and escape: `ast/expressions/parse_expression_dispatch.rs`, `ast/statements/{diagnostics,loop_headers}.rs`, `ast/field_access/{field_member,parse_chain}.rs`, `ast/module_ast/emission/emitter.rs`, `style_directives/compatibility.rs`, `builder_root_slots.rs`, `ast/templates/{template_body_parser,pending_declarations,top_level_templates}.rs` and `ast/templates/template_head_parser/{head_parser,head_expressions,core_directives,control_flow_suffix}.rs`.
- V1 and sites: `ast/templates/tir/{preparation,slot_layout,public_const_rebuild,handoff_materialization}.rs`, `tir/slot_composition/{contributions,schema}.rs` under that template owner, `ast/templates/template_slots/runtime_plan/{mod,sources,sites,types}.rs`, `ast/const_values/binding.rs`, `folded_{template,value}.rs`, `ast/module_ast/environment/builder/import_projection/values.rs`, `public_interface/direct_projection.rs`, `hir/hir_expression/templates/{aggregate,append_context,ordered,render_append,slot_application}.rs` and `hir/hir_statement/loop_lowering.rs`. Adjacent expression facts: `ast/expressions/{expression_rpn,expression_scratch_operations,expression_store,expression_store_view}.rs`.
- `compiler_messages/diagnostics/{families/{templates,choices_control_flow,token_lexical},reasons,reason_keys,test_support,tests/codec_tests}.rs` and `compiler_messages/render/{mod,syntax,templates,terse}.rs`. The terse protocol and expression store are context, not independent audit areas.
- Migrated consumers for context: `packages/core/{html,css}/@package.moth`, `crates/moth-cli/src/scaffold/start_page_scaffolding.rs` and the template references below. Read fixture inputs, assertions or diagnostics as applicable for `tests/cases/{slot_loop_operations_rejected,slot_loop_missing_type_rejected,template_slot_keywords_piped_keys_rejected,typed_slot_composed_donor_label,slot_loop_runtime_wasm_rejected}`.

## Authorities read

Root `AGENTS.md`, audit guide, kind index and Diagnostics checklist, audits README, style guide, testing, validation routes and language cheatsheet. Language overview, `docs/docs/template-directives/{slots,slot-loops}.mtf`, `docs/docs/templates/{slot-loops,template-control-flow}.mtf`, progress matrix (reservation, recovery and structural templates), unified bracket construction §§10-12, 19-22 and 25. Compiler overview opening and invariants, diagnostics and deterministic identity, Stage 4 recovery and template preparation, data-layout design on exact spans, token projection, diagnostic storage, schema and failure lanes, build design opening, invariants, graph outcomes, budgets and check policy.

## Existing findings and active plans checked

Syntax implementation plan working rules, Phase 8B and adjacent sequencing, structural-slot-loops evidence and roadmap deferrals. Checked the coverage ledger, formal open findings, completed log, prior AUD-0168 and AUD-0182 and `docs/bug-reports.md`. No earlier coverage row for this exact area. Previous donor-label findings, queued captured/signature-default sites, const call reaching lowering and whitespace-only output are distinct. The missing collection type after `from` with bindings was already corrected. No finding below asks for richer V1 bodies, steps, character iteration or a new backend capability.

## Findings

For each one-file witness save the source as `tmp/slot-diags-0189/probe.moth` and run `target/debug/moth check tmp/slot-diags-0189/probe.moth` from the repository root. `--terse` is an additional run where stated. Locations are one-based. These are source errors, not infrastructure failures.

### AUD-0189-F01: Slot loop operation errors can highlight an unrelated literal

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Use the outer operator span and label the owning header.
- Kind: `Diagnostics`
- Severity: medium

#### Evidence

```moth
w #String = [loop from [I32] |a|:
    [1000 + a]
]
```

One `MOTH-SYNTAX-0022`, `invalid_template_structure.slot_loop_unsupported_operation`, at **2:6**, highlighting only `1000`. The secondary is just `info: 1:14` at `loop`, with no role text. Message: “A slot loop cannot perform arithmetic on its item or index yet. Prepare the values in an ordinary loop first, for example `prices [String] = [loop products |product|:[:[product.price] GBP]]`, then supply `[cells:[prices]]`.” No separate guidance. Breaking the line after `+` still highlights only the literal on line 2. `[if 0 < a:yes]` marks `0` and `[loop 0 to 4 by 1 + a |n|:[n]]` marks `1`, with the respective condition and step messages. A statically false enclosing guard does not change the bad attribution. For `[a + 1]` the highlight follows the left operand instead.

#### Counter-explanation tested

A first-token anchor can identify a simple reference, field or call. Here `1000` is legal, is neither the operator nor the capture and can occupy a different line from the capture. A range covering the expression or a mark on `+` would disprove the problem. The displayed range ends before the operator. For nested loops an outer-only capture correctly relates to the outer header, so this is not a request to change scope resolution.

#### Violated contract or cost

B12 and 8B.2 require the unsupported operation to be marked and the slot loop labelled. An unrelated constant is not the operation. The uncaptioned location also fails to explain why a distant header matters.

#### Root owner

`ast/templates/tir/preparation.rs:1013-1060` classifies the outer operation, follows children to find a capture and uses `operation.span()` and `.with_label(*header, None)`. `ExpressionOperationView::{NumericBinary,Compare}` expose `ResolvedOperation` facts separately from the expression anchor. `compiler_messages/diagnostics/families/templates.rs` owns `INVALID_TEMPLATE_STRUCTURE`, its label roles and operation codec. `render/templates.rs` receives the correct reason, not a choice of source sites.

#### Suggested correction

Select the authored operator site from resolved facts where available or cover the unsupported expression at its producer. Give the secondary a role such as “slot loop starts here”. Keep the outer call primary for `format_price(product.price)` and the binding itself for a direct condition. Do not rescan source at rendering.

#### Fix scope and preserved invariants

V1 site selection and the existing family’s related label. Keep the typed operation, one error per expression, lexical owner, ordinary-loop remedy, validation before selection and unrelated error precedence. No change to legal operations.

#### Required validation

Extend `slot_loop_operations_rejected` or the local typed-draft checks with a right-hand capture, multiline arithmetic and a comparison or computed step. Assert the exact operator or expression bytes, family, reason, one primary and the correct labelled outer loop through nesting. Keep direct item and index placements valid and the existing call-over-field control.

#### Linked findings

F02 concerns presentation of the remedy, not provenance.

### AUD-0189-F02: Terse slot loop remedies contain invalid slash bindings

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Show a valid capture suffix in terse help.
- Kind: `Diagnostics`
- Severity: medium

#### Evidence

Run the one-file command with and without `--terse` for `w #String = [$before:hi]`. `MOTH-SYNTAX-0021` at 1:14 covers `$before`, without related labels or separate guidance. The terse message is “Retired directive `$before`. Child decorators were removed. Write the markup in the wrapper body, or loop over the supplied items with `[loop from [String] /item/:...]`.” `$after` gives the corresponding message at 1:14. Terminal output instead uses `|item|`. Checking `w #String = [loop from [String] /item/:...]` gives `MOTH-SYNTAX-0031` at 1:33, “Binary operator '/' requires whitespace after it.” The pipe version checks cleanly.

For `w #String = [loop from [I32] |a|:[1000 + a]]`, terse `MOTH-SYNTAX-0022` at 1:35 gives F01's message with `prices [String] = [loop products /product/:[:[product.price] GBP]]` instead. The terminal header note is not a field in this format. `SlotLoopSharedHead` also embeds a pipe-binding example in the shared message.

#### Counter-explanation tested

The five-field protocol deliberately sanitises delimiters. That justifies excluding raw pipes but not presenting division signs as valid binding syntax. The emitted string is a final diagnostic message, not reversible quoting. A valid example after sanitisation, a supported slash spelling or a prose remedy without misleading code would disprove this finding. The direct check rejects the example.

#### Violated contract or cost

The Diagnostics checklist requires trustworthy corrections and meaningful parity across formats. The migration and V1 remedies in 8B.1-2 should not instruct a developer to introduce a second syntax error.

#### Root owner

`tokenizer/lexer.rs::tokenize_style_directive` and TIR preparation supply the right typed facts to the two template families. The affected examples are in `compiler_messages/render/mod.rs::invalid_template_directive_message` and `render/templates.rs::invalid_template_structure_message`. `render/terse.rs::format_terse_diagnostic_view` passes the resulting message to `sanitize_terse_field`, which replaces every `|` with `/`.

#### Suggested correction

Keep an actionable, delimiter-safe description in the shared message. Put pipe-bearing examples in human-readable guidance when the protocol omits that guidance, or supply an equivalent safe terse explanation from the same facts. For example, tell the user to prepare a collection with an ordinary loop and supply it to the wrapper. Do not parse already rendered prose to recognise these cases.

#### Fix scope and preserved invariants

Only the affected template remedies and their presentation. Keep stable codes, typed reasons, five fields, sanitisation of untrusted text, useful terminal examples and the limitation itself. No general protocol migration.

#### Required validation

Compare the terminal and terse payloads for `$before`, `$after`, a shared head and an unsupported item operation. Check exactly five fields, source and code, a specific supported alternative and no slash-binding suggestion. Check the suggested loop against a valid collection and wrapper, not just a string snapshot.

#### Linked findings

F01 shares one producer. The same display defect occurs before TIR on retired directives.

### AUD-0189-F03: Missing slot operands and invalid loop keys get the wrong repair context

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Distinguish missing bindings, invalid keys and missing operands in the repair.
- Kind: `Diagnostics`
- Severity: low

#### Evidence

Each line below is a separate one-file input. Each gives one `MOTH-SYNTAX-0021` without related labels or further guidance.

- `w #String = [:[in:x]]` at 1:18 (`:`): “Template directive 'in' is missing a required argument.” `[in]` gives the same message at `]`. The required operand is the bare destination name, not a payload.
- `w #String = [:[from title =]]` at 1:28 (`]`): “Template directive 'from' is missing a required argument.” `[from =]` gives the same result at 1:22. `from` itself does not require an argument. Only the `=` requires a completed default. `[from title = "ok"]` checks cleanly.
- `w #String = [loop from 0 [I32] |a|:[a]]` at 1:24 (`0`): “`from` accepts no target, a name or a positive whole-number position. Use `[from]`, `[from title]` or `[from 1]`.” A quoted key gives the same advice. These are slot reads, not repaired loop heads. Replacing only `0` with `1` checks cleanly.

#### Counter-explanation tested

Sharing the key grammar and the `MissingArgument` and `InvalidSlotTarget` reasons is sensible. It does not require sharing the fallback prose: the frozen family retains the name. `in 1` already says that `in` requires a slot name, `if from 0` gives a guard-specific example and a piped loop key gets a loop example. The reported cases would be clean if the payload lacked reliable form information or already supplied matching examples. Neither is true.

#### Violated contract or cost

The checklist requires naming the known missing requirement and giving a supported correction for the actual construct. B10 and B12 distinguish a read, an insert and a loop source. An optional read target is not a missing required parameter, and replacing an iteration with a read is not a key correction.

#### Root owner

`ast/templates/template_head_parser/core_directives.rs::parse_slot_key` and `parse_slot_default` pass `MissingArgument` with the keyword. `SlotKeyForm::invalid_target_reason` shares `InvalidSlotTarget` between reads and loops. `control_flow_suffix.rs::detect_slot_loop_source` explicitly supplies `loop from`. `compiler_messages/diagnostics/families/templates.rs::invalid_template_directive` retains the reason and name but `render/mod.rs::invalid_template_directive_message` falls back for missing operands and always gives read examples for `InvalidSlotTarget`.

#### Suggested correction

Use the existing name and reason to explain the missing `in` name, the value after `=` (or remove the assignment) and the optional bare name or positive position before the required loop type. Show a loop-shaped correction for the last case. Keep examples safe for terse presentation.

#### Fix scope and preserved invariants

Specialise the existing template renderer where those facts suffice. Preserve the current spans, stable identities, binding-pipe distinction, typed versus text defaults and unrelated directive arguments. No grammar expansion or new family.

#### Required validation

Exercise `in` before `:` and `]`, named and default reads ending in `=`, zero and quoted loop keys, and valid named, omitted and positional keys. Assert code, reason, token, relevant message fragments and a single diagnosis. Keep missing collection types and piped keys on their distinct reasons.

#### Linked findings

None. This is not the earlier missing-type-after-`from` defect.

## Checked and clean

- The lexer recognises six distinct retired spellings, reports `MOTH-SYNTAX-0021` at each whole directive and offers the corresponding terminal migration. The four piped-key probes stop at the opening pipe. Default, named and positional missing source types instead produce `MOTH-SYNTAX-0022` on the source with a `[String]` example.
- A root `[if from foo:y]` highlights both keywords. A trailing `$html` after a guard names the two items and labels the earlier guard. Repeated `in` reports the incoming keyword and earlier item. Two independent ordinary bodies containing `x = from` and an `in` statement produce `MOTH-SYNTAX-0023` and `MOTH-SYNTAX-0030` respectively, once each in source order. Missing names inside operations still report `MOTH-RULE-0034` rather than inventing a V1 failure.
- `target/debug/moth check tests/cases/slot_loop_operations_rejected/input` returned eight independent source errors, including a call rather than its nested field, inactive and hidden operations, nested source and step. `target/debug/moth check tests/cases/typed_slot_composed_donor_label/input` retained `MOTH-RULE-0052` at `@entry.moth:4:28`, expected `[8 Char]`, found `String`, with `facade/@mod.moth:4:34` as the previous declaration. A local text read conflicting with a `[String]` loop source marks the collection annotation and relates the earlier declaration. The piped-key and missing-type comparisons used the same command on their respective `input` directories.
- Pending declarations retain source errors in authored order and resume suspended operands at the front. Decoration deletion removes wrapper-only failure branches rather than converting those failures into new source errors. No new command-specific diagnostic store, warning flow, scheduling, budget or remapping policy in the changed paths. The runtime Wasm fixture separately expects `MOTH-RULE-0064` at the consumer, not an unsupported V1 operation.

## Limitations

Complete for the changed diagnostic owners and their handoffs, not a re-audit of all compiler messages or all migrated source files. Used the existing debug CLI for the focused checks above and the supplied baseline for integration. No builds, broad suites, dev-server session, editor execution, release qualification, capacity exhaustion or independent Wasm execution. No changed dev-server escaping, scheduler or warning-finalisation implementation to exercise. Standalone MON errors, editor highlighting, legality, test quality and pre-existing bug-queue issues are not additional Diagnostics findings. Temporary probe sources were removed.

## Resolution and verification

VerifySlotGrammar and VerifySlotArgsR2 checked the sites, terse remedies, invalid keys and loop labels. ExitSlotIntegration verified the copied-argument correction. Fourteen operation probes cover active and discarded operands, including copied and nested call arguments. The parser and renderer checks cover the omitted suffix and show a usable ordinary-loop alternative. Final integration: `c2e9ce55b8`. See the [completed audits log](../../completed_audits_log.md) for gate results and exclusions.
