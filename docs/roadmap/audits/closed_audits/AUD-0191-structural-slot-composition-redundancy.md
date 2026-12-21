# AUD-0191: Structural slot composition redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.ast.structural_slot_composition` - Phase 8B slot keyword grammar, slot loop V1 enforcement and the removal of child decoration across parsing, TIR, runtime plans, handoff, HIR and publication, with migrated packages, docs, editors and corpus.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `951aaebf9`. `just validate` passed with 8,947 library tests, 4,389/4,389 integration cases and a clean docs check. `just test-honesty-audit` passed. Clippy reports only two pre-existing lints in header tests. VS Code tokenization tests fail on the pinned VS Code version in this environment.

## What was inspected

`git diff 9dcc0cff7 951aaebf9` scoped to the changed composition owners, with baseline symbol searches and current caller and test traces. Paths below are relative to `src/compiler_frontend/` unless rooted elsewhere. Inspection covered the changed responsibilities, not whole files unrelated to the cutover.

- Grammar and recognition: `crates/moth-lexical/src/words.rs`, `keywords.rs`, `tokenizer/{lexer,schema}.rs`, `utilities/token_scan.rs`, `style_directives/{builtins,compatibility,specs}.rs`, the retired-directive mapping in `compiler_messages/diagnostics/{reasons,families/templates}.rs` and `compiler_messages/render/mod.rs`. Compared `ast/cursor.rs` with `ast/templates/template_head_parser/{mod,head_parser,core_directives,control_flow_suffix}.rs` and `tir/construction_output.rs`.
- Under `ast/templates/`: `mod.rs`, `pending_declarations.rs`, `create_template_node.rs` and `template_render_units.rs` call sites, `tir/{mod,node,construction_context,contribution_shape,slot_layout,slot_plan,store,store/control_flow,summary,copy_state,subtree_copy,preparation,capacity_proof,fold/wrappers,handoff_materialization,public_const_rebuild}.rs`, `tir/slot_composition/{mod,head_receiver,contributions,schema}.rs`, `template_slots/runtime_plan/{mod,types,sources,sites}.rs` and `runtime_handoff.rs`. Traced deleted wrapper-set, child-wrapper and child-decorator paths through the surviving data.
- Consumers: `hir/hir_expression/templates/{ordered,render_append,slot_application}.rs`, `ast/const_values/binding.rs`, `folded_template.rs`, `folded_value.rs`, `public_interface/direct_projection.rs` and `ast/module_ast/environment/builder/import_projection/values.rs`. Compared local rebuild, portable pattern, runtime capture and replay rather than treating their similarly shaped records as interchangeable.
- Tests read for consumers and retained obligations: `ast/templates/tir/tests/{store_tests,summary_tests}.rs`, `template_slots/runtime_plan/tests/{sources_tests,sites_tests}.rs` under `ast/templates/`, `ast/templates/tests/create_template_node/{control_flow_tests,head_tests,parser_tir_tests}.rs` and `tests/cases/{slot_loop_table,slot_loop_ordering,slot_loop_runtime_wasm_rejected}/expect.toml`. Checked retired spellings in the rejection cases, editor negative corpus and migrated sources.
- Migration consumers: `packages/{core/html,core/css,builder/web/site}/@package.moth`, `crates/moth-cli/src/scaffold/start_page_scaffolding.rs`, `docs/docs/templates/@entry.moth`, the changed highlighter and adversarial template benchmark examples, `editors/tree-sitter-moth/common/{lexical.js,scanner.h,templates.js}`, its Moth `test/corpus/constructions.txt`, `editors/vscode/{src/structure.ts,tests/tokenization.test.cjs}` and `editors/highlighting.md`. These are clients or independent syntax tools, not additional compiler authorities.

## Authorities read

- `AGENTS.md`, the code-review skill, `docs/developer-docs/style-guide/{style-guide,testing}.mtf` and the scope, documentation and reporting rules in `validation.mtf`.
- `docs/roadmap/{audit-guide.md,audit-kinds/README.md,audit-kinds/redundancy.md,audits/README.md}`.
- `docs/docs/cheatsheet/moth-language-cheatsheet.mtf`, `docs/developer-docs/language/overview.mtf`, `docs/docs/templates/{template-slots,slot-loops}.mtf`, `docs/docs/template-directives/{slots,slot-loops}.mtf`, ordinary collection bindings in `docs/docs/loops/collection-loops.mtf` and the template and structural-loop rows in `docs/docs/progress/@entry.moth`.
- `docs/unified-bracket-construction-design.md` B10-12, B19-22 and B25, `docs/compiler-design-overview.md` invariants, public interfaces, Templates and TIR and HIR ownership, `docs/build-system-design.md` invariants and builder slots, plus the representation and span rules in `docs/compiler-data-layout-design.md`.

## Existing findings and active plans checked

Checked `docs/roadmap/{roadmap,audit-log,open-audit-findings,completed_audits_log}.md`, prior receiver/replay and publication Redundancy reports AUD-0170 and AUD-0184, `docs/bug-reports.md`, the syntax implementation plan's working rules, 8B and Phase 9 boundary and `docs/roadmap/evidence/structural-slot-loops.md`. No existing tracked correction covers the ownership below. The queued const-call, whitespace-only aggregate, imported text-insert, donor-site and borrow issues are not new redundancy findings. Future ordinary-loop grammar work does not require a compatibility path for decorators.

## Findings

### AUD-0191-F01: Remove the runtime marker classifier left after conditional child wrapping

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Delete the runtime marker classifier, draft source form and summary bit.
- Kind: `Redundancy`
- Severity: medium

#### Evidence

At `9dcc0cff7`, `ast/templates/tir/slot_composition/schema.rs:583` used `tir_node_is_control_flow_root` to select conditional wrapping. In the candidate `expand_slot_node_inner` instead replays routed nodes directly. No routing decision reads this classification. The surviving production path under `ast/templates/` is:

1. `template_slots/runtime_plan/sources.rs:86-96` classifies every copied source. `tir/contribution_shape.rs:18-52` can enter `tir/store/control_flow.rs:24-131`, which allocates a cycle path and searches sequences and forwarding children.
2. `template_slots/runtime_plan/types.rs:32-35` wraps the actual plan in `RuntimeSlotContributionSourceDraft` just for that bit. `sites.rs:53-63` puts it on every matching marker through `tir/slot_plan.rs:123-137`. The planner in `runtime_plan/mod.rs` strips the draft to commit the source plans.
3. `tir/node.rs:395` stores it and `tir/subtree_copy.rs:340-347` forwards it. Reads either feed the same classifier again or set `TemplateIrSummary.has_control_flow` in `tir/summary.rs:334-342`. The summary flag is read by tests, not by a production decision. `tir/copy_state.rs` exports text counts and depth to counters, not this flag. The similarly named local in `create_template_node.rs:1650` comes from `construction_context.control_flow_node_id()`, not the summary.

#### Counter-explanation tested

Conditional emission is still essential. But `tir/preparation.rs` validates marker ownership and indices, `tir/handoff_materialization.rs:782-807` sends only source identity and span and HIR uses the actual capture and output state in `ordered.rs`, `render_append.rs` and `slot_application.rs`. No conditional marker bit reaches those decisions. `tir/tests/store_tests.rs:516-640` constructs synthetic markers and checks the lookup itself. It does not show a production consumer. A real post-routing selection, validation or instrumentation consumer of the bit or summary flag would disprove this finding. The remaining lookup's malformed-tree tests are not a reason to drop equivalent live structural checks.

#### Violated contract or cost

B19-20 and 8B.3 call for deletion of decorator-only classification. A recursive query, intermediate draft, marker payload and summary maintenance remain coupled to a decision that disappeared. This is a structural cost, not a measured speed claim.

#### Root owner

AST runtime slot source planning and its TIR marker representation.

#### Suggested correction

Delete the classification and pass the planned sources directly to site construction and commit. Remove the draft, marker bit, classifier module and re-export, redundant summary flag and recording calls. Remove the lookup from production once its last consumer is gone. Keep store body mutation. Where parser tests need to locate actual controls, inspect the relevant structure in test code rather than retaining a production classifier.

#### Fix scope and preserved invariants

Preserve plan-qualified IDs, ordered sources, per-occurrence defaults, neutral empty sources, guard resolution, capture remaps, real control nodes, aggregate activation and malformed-plan or cycle detection. Separate obsolete marker assertions from tests that also check real guard, loop, source and site behaviour.

#### Required validation

Trace all former readers including counter-enabled builds. Run focused runtime-plan, TIR store, summary, subtree-copy, preparation, handoff and HIR slot tests, then `slot_loop_ordering`, `slot_loop_table`, `slot_loop_publication` and `slot_loop_runtime_wasm_rejected`. Check selected empty versus absent output, repeated effects, first failure and both backend expectations. Preserve invalid-tree coverage at the surviving validation owners.

#### Linked findings

F02 concerns a different field with no remaining producer and is independently removable.

### AUD-0191-F02: Delete the always-zero child wrapper count

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Remove the child wrapper count and its consumers.
- Kind: `Redundancy`
- Severity: low

#### Evidence

At the baseline `ast/templates/tir/slot_composition/schema.rs:1570,1659-1665,1680-1682` populated `wrapper_count` from wrapper sets. Those producers disappeared. In the candidate `tir/summary.rs:57,77` declares and zeroes it. `tir/store.rs:525-526` copies it from the source summary into each derived template. The only remaining explicit assertion, `tir/tests/summary_tests.rs:29`, checks the initial zero. Neither summarisation nor another constructor supplies a nonzero value.

#### Counter-explanation tested

Receiving and aggregate wrappers still exist, but neither increments this count nor consumes it. The adjacent `head_node_count` does have a writer in `tir/construction_context.rs` and a reader in `tir/formatter_view.rs`. A count computed from a supported live wrapper or an external layout or counter contract requiring this field would disprove the finding. No such producer or contract was found.

#### Violated contract or cost

8B.3 retires wrapper sets and derived decorator metadata. The stale field and copy imply a derived-template invariant that no longer exists.

#### Root owner

`TemplateIrSummary` and `TemplateIrStore::derived_template`.

#### Suggested correction

Delete the field, zero initialiser, propagation and zero-only assertion. Do not replace the field with a count of a different kind of wrapper.

#### Fix scope and preserved invariants

Leave the head boundary, real slot counts, receiving output, fixed bounds and aggregate behaviour unchanged.

#### Required validation

Check the field has no surviving references. Run the focused TIR summary, derived-publication and formatter tests and a shared-head aggregate case.

#### Linked findings

F01 shares the summary file but not the producer or removal boundary.

### AUD-0191-F03: Stop distinguishing guards from reads in receiver lookahead that treats them identically

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Share receiver lookahead for reads and guards.
- Kind: `Redundancy`
- Severity: low

#### Evidence

In `ast/templates/tir/construction_output.rs:837-941`, `find_head_structural_keyword` recognises `if`, skips newlines, recognises `from` and advances over the pair to distinguish `PresenceGuard` from `SlotDeclaration`. All three callers collapse the distinction: `inline_template_opens_receiver` at 627 and `body_receiver_evidence` at 676 accept both, and `named_insert_head_target` at 869 accepts neither. Both forms already contain the same top-level `FROM` token. The finder returns the `if` position for a guard, but the two receiver clients ask only for `is_some()`. Only the insert client uses a returned position.

#### Counter-explanation tested

The parser must distinguish `if from` from ordinary `if` to enforce placement, cover the two-keyword span and avoid consuming a suffix. Likewise `head_items_share_receiver` checks only item starts and cannot wait for the next token. The finder instead walks every top-level token until the body, skipping nested brackets. Ignoring `IF` there still visits its `FROM` and cannot turn it into `IN`. A caller requiring a guard's start position or treating reads and guards differently would invalidate this reduction. None exists.

#### Violated contract or cost

Receiver preselection maintains an extra copy of the guard grammar and a three-way classification where only `FROM` versus `IN` affects any result.

#### Root owner

`ast/templates/tir/construction_output.rs` structural head lookahead.

#### Suggested correction

Match only the needed top-level token tags in this finder. Remove the guard-specific skip and redundant classification rather than adding another grammar helper. Keep true item-start lookahead separate, using `AstCursor::after_newlines` where its existing bounds apply.

#### Fix scope and preserved invariants

Preserve the head boundary, nesting, direct versus conditional evidence, insert target position, guard-only receiver evidence and actual parser diagnostics. Do not change dependency scanning or editor parsing.

#### Required validation

Run the receiver evidence and ordered-construction cases plus `parser_tir_tests` guard and formatter controls. Compare direct and nested `if from` with newlines, an ordinary `if`, a slot-loop source and a named insert after another operand.

#### Linked findings

None.

### AUD-0191-F04: Drop the unreachable key-span fallback from resolved slot loop headers

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Retain the authored key span directly.
- Kind: `Redundancy`
- Severity: low

#### Evidence

`ast/templates/template_head_parser/control_flow_suffix.rs:496-501,618-644` computes `key_span` and carries it in `SlotLoopSourceSyntax` alongside `type_syntax`. `parse_slot_loop_header` returns immediately on a missing type. On success it obtains `authored_type_span` with `unwrap_or(loop_span)` and constructs `type_span` with `.or(Some(authored_type_span))`. Thus `type_span` is always `Some` when line 869 evaluates `type_span.or(key_span).or(Some(loop_span))`. Neither fallback can be selected.

#### Counter-explanation tested

A long or non-inline range can defeat `inline_token_range_span`. That is precisely where the existing opening-token fallback already supplies a span. The local key site can still matter while constructing a **missing** type error at lines 627 and 637. A successful type path with no opening or loop span, or a later independent key-site consumer, would disprove the finding. The parser accepts a non-optional `loop_span` and has neither path.

#### Violated contract or cost

The detection-to-resolution record carries a diagnostic fact past its final use and suggests a resolved receiving contract can fall back to its key. The 8A donor-site correction specifically names the type.

#### Root owner

`SlotLoopSourceSyntax` and `parse_slot_loop_header` in the template loop suffix parser.

#### Suggested correction

Keep the key span local to missing-type detection. Remove it from the returned record and use the established type span directly for the placeholder.

#### Fix scope and preserved invariants

Keep the exact type range when representable, the opening-token fallback and the existing missing-type and piped-key diagnostic precedence. Do not change source type resolution or binding syntax.

#### Required validation

Run `control_flow_suffix_slot_loop_diagnostics_have_expected_reasons_and_spans`, the piped-key rejection and named imported source mismatch controls. Check the receiving label still points at the type and a missing named type still points at the source.

#### Linked findings

None.

## Checked and clean

- One shared key parser handles reads, named-only inserts, guards and slot loops. Retired names reach typed rejection and replacement text, not formatter registration. The dependency scanner skips static names but preserves capacity references. That is not a second type resolver. The pre-body bare-`from` check handles a missing body delimiter before normal suffix parsing can run.
- `PendingDeclarations` keeps diagnostics and deferred operands in authored order across suspension. `HeadDeclarations` carries outer queue references and receiving contexts, not a second copy of those declarations. Preparation checks typed capture uses before selection. Its capture stack is not the ordinary loop's binding parser.
- Schema keys, guard presence, value consumption and occurrence defaults serve different decisions. A runtime source represents authored work, a site represents replay. A closed fallback cannot accept another fill. The copy and conversion stages preserve separately owned nested plans. The neutral handoff excludes TIR identity.
- `InsertChild`, `Member`, `Group` and `SlotLoop` survive for direct child routing, element membership, capacity and lexical replay respectively. Pattern leaves change identity domains on export and import. Source sites are not a second schema. Aggregate wrappers are still needed for a shared head and are not per-child decorators.
- Core `table`, `th` and `td` use ordinary slots and loops. CSS uses named inserts. The scaffold and executable template page use direct `in`. Negative corpus examples deliberately retain retired spellings. Editor grammar and highlighting serve syntax tooling, not compiler routing. Deferred steps, character sources, capture operations and runtime HTML-Wasm collection lowering were not treated as missing implementations.

## Limitations

Static Redundancy audit of the changed 8B owners and their immediate handoffs at `951aaebf9`, not a correctness, performance or test-pruning audit. Inspected migration consumers by source family and retired-symbol searches, not every mechanically changed literal or generated parser table. Did not audit unrelated legacy IR fields, independent borrow analysis or later syntax phases. Baseline results above were supplied for this revision. No builds, test runs, benchmark runs or editor executions were performed for this report. The proposed corrections require separate triage and verification.

## Resolution and verification

VerifyReplayExit checked runtime consumers through HIR and receiver-lookahead boundaries. VerifySlotGrammar checked key spans, malformed keys and omission diagnostics. Final integration: `c2e9ce55b8`. See the [completed audits log](../../completed_audits_log.md) for gate results and exclusions.
