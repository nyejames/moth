# AUD-0193: Structural slot composition style

- State: `complete`
- Kind: `Style`
- Area: `frontend.ast.structural_slot_composition` - Phase 8B slot keyword grammar, slot loop V1 enforcement and the removal of child decoration across parsing, TIR, runtime plans, handoff, HIR and publication, with migrated packages, docs, editors and corpus.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `951aaebf9`. `just validate` passed with 8,947 library tests, 4,389/4,389 integration cases and a clean docs check. `just test-honesty-audit` passed. Clippy reports only two pre-existing lints in header tests. VS Code tokenization tests fail on the pinned VS Code version in this environment.

## What was inspected

Rust Style review of the changed Phase 8B owners and their handoffs, `git diff 9dcc0cff7 951aaebf9`. Paths below are relative to `src/compiler_frontend/` unless stated otherwise. The review follows the surviving operations, not the internal style of deleted code.

- Word recognition through retained scans: `crates/moth-lexical/src/words.rs`, `keywords.rs`, `tokenizer/{schema,lexer}.rs`, `style_directives/{mod,builtins,specs,compatibility}.rs`, `utilities/token_scan.rs`, `headers/{const_fragments,constant_dependencies,moth_template_prepare}.rs` and `declaration_syntax/mod.rs`. Traced structural forms versus ordinary expressions, static keys versus dependencies and retirement diagnostics.
- AST intake: `ast/templates/{mod,create_template_node,template,template_build_state,template_body_parser,pending_declarations,template_render_units,template_folding,top_level_templates}.rs`, `template_head_parser/{mod,head_parser,head_expressions,core_directives,directive_args,control_flow_suffix}.rs` and `template_control_flow/{validation,const_folding}.rs`. Followed `if from` versus `if`, optional loop key, missing collection type, shared-head refusal and suspension of a retained operand. Compared the removed `child_decorators` entry points with the remaining declaration queue.
- Adjacent AST callers: `ast/{directive_wait,expressions/{parse_expression_dispatch,parse_expression_templates,failure_classification},field_access/{mod,field_member,parse_chain},statements/{body_dispatch,diagnostics},module_ast/{scope_context,scope_context/required_services,emission/emitter,finalization/validate_types}}.rs`. Checked the distinction between a root insert, a body-only guard and ordinary stored values. Followed the changed diagnostic types and labels through `source/span.rs`, `compiler_messages/diagnostics/{reasons,reason_keys,test_support,families/{choices_control_flow,templates,token_lexical}}.rs` and `compiler_messages/render/{mod,syntax,templates}.rs`.
- Within `ast/templates/tir/`: `mod`, `construction_context`, `construction_output`, `node`, `ids`, `refs`, `overlays`, `store`, `store/{control_flow,overlays}`, `view`, `summary`, `copy_state`, `subtree_copy`, `expression_{sites,constness,overlays}`, `formatter_view`, `capacity_proof`, `contribution_shape`, `preparation`, `slot_layout`, `slot_composition/{mod,head_receiver,contributions,helpers,schema}`, `fold/{mod,reducer,control_flow,wrappers}`, `slot_plan`, `handoff_materialization` and `public_const_rebuild`. Followed the selected receiver through guard resolution, capture remapping, open and closed occurrences, nested loop binding checks and fold versus runtime materialisation. Checked removal of `child_wrappers`, `wrapper_sets` and the corresponding `instrumentation/ast_counters.rs` entries.
- Runtime plan to HIR: `ast/templates/{template_slots/runtime_plan/{mod,sources,sites,types},runtime_handoff}.rs`, `hir/hir_expression/templates/{aggregate,append_context,ordered,render_append,slot_application}.rs` and `hir/hir_statement/loop_lowering.rs`. Followed plan-qualified source markers, occurrence defaults, first-entry capture and output-gated aggregate replay.
- Publication and immediate consumers: `ast/const_values/binding.rs`, `folded_template.rs`, `folded_value.rs`, `public_interface/direct_projection.rs`, `ast/module_ast/environment/builder/import_projection/values.rs`, `builder_root_slots.rs`, `src/build_system/{resource_unions,project_config/validation}.rs`, `src/builder_surface/definition.rs` and `crates/moth-cli/src/scaffold/start_page_scaffolding.rs`. Compared group, member and direct insert-child forms across the changed matches.
- Test API and naming context under `ast/templates/`: changed Rust fixture and test names, especially `tests/create_template_node/{mod,control_flow_tests,parser_tir_malformed_tests,parser_tir_tests,template_head_tests,wrapper_tests}.rs`, `tests/ordered_construction/{mod,decorators,declarations,selection,replay}.rs`, `tir/tests/{slot_layout_tests,slot_composition_tests,preparation_tests}.rs` and `template_slots/runtime_plan/tests/sites_tests.rs`. Tests served as examples of the contracts a maintainer needs to locate, not a coverage audit.

## Authorities read

Root `AGENTS.md`, audit guide, kind index, Style checklist and audit report schema. Developer style guide, testing standards, scoped validation guidance and language cheatsheet. Language overview routes to `templates/{template-slots,slot-loops}.mtf` and `template-directives/{slots,slot-loops}.mtf`. Unified bracket construction B10-12, B19-22 and B25. Compiler and build design openings and invariants, tokenisation, header preparation, public semantic interfaces, Stage 4 Templates and TIR, Stage 5 HIR and the HTML builder boundary. Data-layout guidance on spans, retained tokens and diagnostic drafts. Progress matrix, structural slots and collection loops.

## Existing findings and active plans checked

Checked the roadmap, syntax implementation plan working rules and Phase 8B, `evidence/structural-slot-loops.md`, audit log, open findings and bug queue. Earlier Style resolutions AUD-0172-F01 (handoff layer decisions) and AUD-0186-F01 (public payload and site harvesting) do not cover these issues. Neither finding concerns the queued const-call lowering or whitespace-only aggregate discrepancies. Nested slot loops are supported. Steps, character sources, executable operations on captures and the runtime HTML-Wasm limitation are not Style defects. Phase 9's loop-header work does not require a new grammar here.

## Findings

### AUD-0193-F01: Make the slot-loop type boundary independent of cursor movement

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Detect the collection type before cursor movement.
- Kind: `Style`
- Severity: Low

#### Evidence

`ast/templates/template_head_parser/control_flow_suffix.rs:587-645`, `detect_slot_loop_source`, already has the parsed `SlotKey`. It uses `key_is_default` to locate the key span, then uses a different test, `after_key == after_from`, to decide how to find `[`. The second branch shadows `after_key` with the first non-newline position. Both branches test for `TEMPLATE_HEAD` and compute the same missing-type span. A reader has to reconstruct which successful arms of `core_directives.rs:240-297` move the cursor to see that the type rule never varies.

`parse_loop_suffix` calls this on a bounded header, checks for a shared head and only then passes the result to `parse_slot_loop_header` (`294-326`, `667-681`). The distinction that matters to the caller is a type opening versus a missing-type site, not whether the key advanced the cursor.

#### Counter-explanation tested

A default source leaves the cursor on `[` or the binding pipe. A named or positional source consumes one token and can leave newlines before `[`. This would justify distinct paths if a default could point outside the header or if skipping a newline changed the diagnostic anchor. But `after_from` is already the first non-newline position inside the window and `first_near_token` includes its start (`534-541`). On a default it returns that same position. The error span still ends at `after_from`, not at the candidate type. The separate early check for bare `from` before body discovery serves a different error precedence and should stay.

#### Violated contract or cost

The style guide's readable Rust and control-flow rules favour naming the decision directly. Updating one of two apparently different type searches could change only one spelling's diagnostic or newline handling.

#### Root owner

`detect_slot_loop_source` in `template_head_parser/control_flow_suffix.rs`, after `parse_slot_key` returns.

#### Suggested correction

Use one bounded `first_near_token` starting at `token_stream.position()` and name the result `type_start`. Match the bracket there once, retaining the current `inline_token_range_span(..., first, after_from).or(key_span)` on failure. The `after_open` check immediately below in `parse_slot_loop_header` already uses a bounded candidate followed by a tag check. No new parser or shared cursor abstraction is needed.

#### Fix scope and preserved invariants

Keep the ordinary loop path, cursor position, key parser, binding-pipe versus piped-key distinction, shared-head precedence, span fallbacks and single type parse unchanged. Do not move missing-type reporting into the detector.

#### Required validation

Run `cargo test -p moth --lib control_flow_suffix_slot_loop` and `cargo test -p moth --lib control_flow_suffix_loop_from`. Check default, named and positional sources, newlines before the type, bare `from`, missing `[T]` before bindings and the exact piped-key site.

#### Linked findings

None.

### AUD-0193-F02: Remove the retired decorator name from the ordered-construction test module

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Move the five remaining tests to the declaration and selection owners.
- Kind: `Style`
- Severity: Low

#### Evidence

`ast/templates/tests/ordered_construction/mod.rs:35-41` still registers `mod decorators`. The entire surviving `decorators.rs` now checks projected and ordinary cast ordering, deferred local visibility, nested default completion and an unresolved guard crossing a skipped aggregate wrapper. None of its five tests exercises a decorator or a retired spelling. As a result, filtering by `ordered_construction::declarations` misses the cast/default scheduling witnesses, while `ordered_construction::decorators` selects unrelated current-language behaviour.

#### Counter-explanation tested

Keeping a migration group would make sense for rejections of the old surface or an external runner that selected the old module path. The retired-directive span test instead lives in `tests/create_template_node/parser_tir_malformed_tests.rs`. No active path or test-filter reference to `ordered_construction::decorators` turned up outside the module registration. A release or test selector requiring that path, or an actual decorator contract among the surviving tests, would change the assessment. Historical origin alone does not explain the module's current responsibility.

#### Violated contract or cost

The Style checklist requires module names to match the current responsibility after a move. A maintainer looking for declaration scheduling or skipped-wrapper regressions has to know the deleted feature's history to find these tests.

#### Root owner

`ast/templates/tests/ordered_construction/` module organisation.

#### Suggested correction

Place the cast, local visibility and nested default tests alongside the existing declaration schedule and projection cases in `declarations.rs`. Put the skipped aggregate guard alongside the control-selection tests in `selection.rs`. Remove the empty module and its registration. Both siblings already use the parent fixtures.

#### Fix scope and preserved invariants

Move tests only. Keep every source, schedule variant, reason, span, folded result and execution-count assertion. Do not merge or retire cases or move the lexer rejection tests.

#### Required validation

Run `cargo test -p moth --lib ordered_construction::declarations` and `cargo test -p moth --lib ordered_construction::selection`. Confirm the five existing test names execute under the intended modules and no active selector relies on the old path.

#### Linked findings

None.

## Checked and clean

- `SlotKeyForm` makes the distinct target and piped-key errors visible at the shared parser. The compatibility check precedes registration of the incoming head item. `SourceSpanCover` keeps a two-token guard distinct from a single-token directive without changing the conflict ordering.
- `PendingDeclarations::complete` releases the queue borrow before completing an operand. The directive suspension path puts the same item back at the front. A retained source error and an infrastructure failure do not share a retry path.
- `PreparationWalk` adds only the new slot-loop bindings for the body and restores the outer capture list before the aggregate wrapper. `validate_slot_operation` keeps the outer action separate from the inner capture search. A direct reference and a condition using that reference have visibly different rules.
- `SlotExpansionScope::GuardsOnly` leaves placeholders for site planning. Full expansion uses capture remaps. The runtime planner names the order of guard resolution, scratch copy, source and site construction, conversion and commit. The two products of the layout walk are distinguishable at the public entry points: intake needs unique contracts and runtime sites need ordered occurrences.
- The handoff's direct-plan path excludes fixed text explicitly. Fixed text wraps an owned render node and checks the outer capacity proof. The ordered-prefix `expect` in HIR is backed by the same function's construction of every present prefix with an emitted flag. The remaining aggregate wrapper is not a child decorator.
- Publication distinguishes an insert child, a fixed group and a member. The rebuilt placeholder's `published_receiver` exposes the donor contract lookup at the layout decision, rather than making the build consumer recover it.

## Limitations

Complete for the changed Rust Style boundary above. Unchanged subsystems, the internals of deleted implementations, non-Rust package and editor content, prose quality, fixture inventory, target execution and performance measurement are outside this kind. Validation in the baseline was supplied, not rerun. No build, test suite, CLI probe or merge gate ran in this review. The proposed checks are for separately authorised corrections.

## Resolution and verification

VerifySlotGrammar checked the suffix parser. Ten focused Rust tests passed for parser and render changes. VerifyCasesExit ran the moved declaration and selection tests with `ordered_construction_tests::declarations` and `ordered_construction_tests::selection`. Final integration: `c2e9ce55b8`. See the [completed audits log](../../completed_audits_log.md) for gate results and exclusions.
