# AUD-0190: Structural slot composition performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.ast.structural_slot_composition` - Phase 8B slot keyword grammar, slot loop V1 enforcement and the removal of child decoration across parsing, TIR, runtime plans, handoff, HIR and publication, with migrated packages, docs, editors and corpus.
- Coverage: `complete` for the changed compiler work and its immediate consumers, by structural inspection. Not a timing qualification.
- Reviewed: `2026-12`
- Baseline: `951aaebf9`. `just validate` passed with 8,947 library tests, 4,389/4,389 integration cases and a clean docs check. `just test-honesty-audit` passed. Clippy reports only two pre-existing lints in header tests. VS Code tokenization tests fail on the pinned VS Code version in this environment.

## What was inspected

Question: after the removal of child decoration, what work does the compiler still perform per structural head, application, routed key, placeholder and source? Compared `git diff 9dcc0cff7 951aaebf9` by owner. Inspected the following production surfaces, with paths relative to `src/compiler_frontend/` unless qualified:

- `crates/moth-lexical/src/words.rs`, `keywords.rs`, `tokenizer/{lexer,schema}.rs`, `utilities/token_scan.rs`, `headers/{const_fragments,constant_dependencies,moth_template_prepare}.rs`, `declaration_syntax/mod.rs`, `style_directives/{builtins,compatibility,mod,specs}.rs`, `source/span.rs` and the changed `compiler_messages/render/{mod,syntax,templates}.rs` diagnostic paths. Checked tag lookup, retained ranges, key lookahead, source covers and rejection work.
- `ast/expressions/parse_expression_{dispatch,templates}.rs`, `ast/field_access/{field_member,mod,parse_chain}.rs`, `ast/statements/{body_dispatch,diagnostics}.rs`, `ast/module_ast/emission/emitter.rs` and `ast/templates/`: `create_template_node.rs`, `pending_declarations.rs`, `template.rs`, `template_{body_parser,build_state,folding,render_units}.rs`, `template_control_flow/validation.rs` and `template_head_parser/{head_parser,core_directives,control_flow_suffix}.rs` against the removed `child_decorators.rs`. Traced delayed receiver work and the slot source created by the header.
- Within `ast/templates/tir/`: `slot_composition/{mod,head_receiver,contributions,helpers,schema}.rs`, `slot_layout.rs`, `preparation.rs`, `construction_{context,output}.rs`, `contribution_shape.rs`, `node.rs`, `store.rs`, `store/{control_flow,overlays}.rs`, `refs.rs`, `view.rs`, `overlays.rs`, `expression_{overlays,sites}.rs`, `subtree_copy.rs`, `summary.rs`, `capacity_proof.rs`, `fold/{control_flow,mod,reducer,wrappers}.rs`, `public_const_rebuild.rs` and `handoff_materialization.rs`. Compared wrapper-set and child-wrapper deletion with surviving replay, guard, capture and copy paths. Consulted `tir/tests/slot_composition_tests.rs` as behavioural evidence.
- `ast/templates/{template_slots/runtime_plan/{mod,sources,sites,types},runtime_handoff}.rs`, `hir/hir_expression/templates/{aggregate,ordered,render_append,slot_application}.rs`, `hir/hir_statement/loop_lowering.rs`, `ast/const_values/binding.rs`, `folded_{template,value}.rs`, `public_interface/direct_projection.rs`, `ast/module_ast/environment/builder/import_projection/values.rs`, `src/build_system/resource_unions.rs` and `instrumentation/ast_counters.rs`. Checked plan ownership, once-only staging, projection, reconstruction and counter removal.
- Workload context: Core HTML and CSS package entries, `tests/cases/slot_loop_table/input/@entry.moth`, `benchmarks/{speed-test,template-stress,adversarial/template-render-plan-churn}.moth`, CLI start-page scaffolding and the phase's documentation probes. Reviewed the changed hand-written Tree-sitter common lexical, scanner, type and template rules, MTF grammar, guest classification and Emacs, Neovim, VS Code and Zed consumers as separate tooling paths, not compiler passes.

## Authorities read

Root `AGENTS.md`, audit guide, kind index, Performance checklist and report schema. Style guide, language cheatsheet, testing guidance on performance evidence, validation gates, `justfile` and `benchmarks/README.md` measurement identity and instrumentation. Compiler and build invariants, compiler storage, retained token and header ownership, Templates and TIR, HIR ownership, data-layout token rules and memory routing. Language overview, template slots and loop references, directive slots and slot loops, unified bracket construction B10-12, B19-22 and B25-26. Progress matrix structural slots and post-TIR deferrals.

## Existing findings and active plans checked

Syntax implementation plan working rules and Phase 8B, [structural slot loop evidence](../../evidence/structural-slot-loops.md), roadmap, coverage log, open findings and bug queue. [AUD-0169](../closed_audits/AUD-0169-template-receiver-replay-performance.md) covered replay with child decoration still active. [AUD-0183](../closed_audits/AUD-0183-typed-template-publication-performance.md) covered publication charges, ordered runs and const row size. Neither addresses the obsolete empty-key index or the discarded expansion sequences below. Queued wide runtime-template reads, borrow convergence, const classification and capture issues have different owners. Deferred loop fusion, steps, character sources and runtime HTML-Wasm collection support are not findings.

## Findings

### AUD-0190-F01: Stop indexing empty named keys in structural replay

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Read presence from routing. Only nonempty replay groups need indexing.
- Kind: `Performance`
- Severity: low, unmeasured structural cleanup

#### Evidence

`tir/slot_composition/helpers.rs:216-290` discards guard-only payloads while retaining their presence, then calls `TirSlotContributions::replay_buckets` for structural expansion. `contributions.rs:180-204` scans the entire presence map and inserts an empty vector for every named empty key before grouping the actual authored nodes. This includes explicit `[in title:]` and named payloads removed because only a guard consumes them. A wrapper supplied only an empty named key therefore populates a second map even though it has no node to replay.

On `9dcc0cff7`, `schema.rs` passed `&replay.named_nodes` into expansion and `SlotExpansionScope::NamedOnly` distinguished a missing entry from a present empty one. That consumer was deleted. On `951aaebf9`, `TirSlotReplay::nodes_for_slot` (`contributions.rs:505-513`) returns the same empty slice for either state. The remaining production reads in `schema.rs:224-270` consult `replay.routes.slot_has_routed_presence` independently for guards and defaults. No production consumer enumerates the empty map entries.

#### Counter-explanation tested

An explicit empty fill must suppress a fallback and select a guard. It does, through the original presence map. Runtime planning does require a neutral source for an empty key, but `template_slots/runtime_plan/sources.rs:100-122` reads `slot_is_routed_empty` on the routes, not the replay index. A production consumer distinguishing missing from empty via `named_nodes` would disprove this finding.

#### Violated contract or cost

An extra presence traversal per structural application and map entries without payloads. Timing and memory impact are unmeasured. The empty `Vec` itself need not allocate a buffer.

#### Root owner

`ast/templates/tir/slot_composition/contributions.rs`, `TirSlotContributions::replay_buckets`.

#### Suggested correction

Delete the presence pre-pass. Populate replay buckets only from authored nodes. Keep routed presence and the runtime neutral-source path intact.

#### Fix scope and preserved invariants

Local to the structural replay index. Preserve key identity, caller order, validation of discarded payloads, guard selection and per-occurrence defaults. No new cache or change to the published schema.

#### Required validation

Run the existing `explicit_empty_named_contribution_replaces_occurrence_default`, `expansion_keeps_defaulted_occurrence_without_routed_content`, `supplied_guard_discards_presence_only_payloads` and `supplied_guard_resolves_on_runtime_plan_path_by_routed_presence` unit controls and `slot_loop_ordering` for local/imported effect order. Check that empty and absent still differ and guard-only work remains unexecuted.

#### Linked findings

None. F02 concerns populated replay buckets after lookup, not presence.

### AUD-0190-F02: Avoid storing a replay sequence solely to splice it into its parent

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Splice borrowed routes directly into parent sequences. Keep standalone roots and captured replacements intact.
- Kind: `Performance`
- Severity: medium, unmeasured structural cleanup

#### Evidence

`template_head_parser/control_flow_suffix.rs:862-897` creates a slot-loop source as a child template whose root is a sequence containing a slot. `tir/public_const_rebuild.rs:912-950` also rebuilds lists of pieces with direct slot children. For a concrete local example, `tests/cases/slot_loop_table/input/@entry.moth` applies `pick_local` to `[1][2]` in a constant. The ordered source captures attach to the routed operands, not to the source placeholder.

`apply_head_receiver` calls `compose_wrapper_application`, which holds the replay buckets across `expand_tir_slot_placeholders_into`. In `tir/slot_composition/schema.rs:241-281` each open, supplied slot copies the bucket with `to_vec()` into a newly pushed `Sequence`. For a direct, uncaptured slot child, `rewrite_slot_sequence` (`147-190`, called at `211`) immediately copies that sequence's children into the replacement parent with `extend_from_slice`. Only the contribution IDs enter the parent. The intervening sequence ID is neither retained by the parent nor entered in `capture_remaps` (`114-141`). `TemplateIrStore::push_node` (`tir/store.rs:636-640`) appends the node and its owned vector to the module store. Returning from expansion does not drop that vector. A repeated slot does this again against the same bucket. `repeated_slot_replays_same_contributions` confirms that the result contains the original IDs, not the intermediate sequence.

#### Counter-explanation tested

The borrowed replay slice cannot escape the application. The **final** parent must own its children. A root slot or a capture can also need its own identity, and an absent defaulted occurrence must remain a closed placeholder. None requires a second owned copy where the existing parent already flattens an uncaptured replacement. The baseline could transform each child with decoration before splicing. The revised branch just copies IDs. Evidence that the temporary sequence ID escapes through a side table, carries a required capture or supplies a diagnostic site after flattening would invalidate the proposed removal for that path.

#### Violated contract or cost

For each such occurrence the compiler stores an otherwise unused TIR node and copies the routed IDs into a vector before copying them into their final owner. The number of copied IDs depends on routed width and repeated uses, not on the number of elements produced at runtime. Timing and memory benefits are unmeasured. This is not a claim of regression against the decorator implementation.

#### Root owner

`ast/templates/tir/slot_composition/schema.rs`, the boundary between slot replacement and parent sequence rewriting.

#### Suggested correction

Let the sequence rewrite consume the routed slice directly when the existing expansion decision yields an uncaptured splice. Keep one decision for closed, absent, defaulted and supplied occurrences. Materialise a standalone node only where an ID is required. The sequence rewriter has one caller, so prefer simplifying that local interface over introducing a second slot resolver or general-purpose fast path.

#### Fix scope and preserved invariants

Keep the authored store immutable apart from appends, retain the unchanged-prefix optimisation, preserve capture remapping, child grouping, ordered roles, occurrence defaults, guard-only mode, source spans and runtime-plan boundaries. Never flatten the routed nodes themselves or duplicate their evaluation.

#### Required validation

Run the slot-composition replay, shared-child, nested and default tests plus `slot_loop_local`, `slot_loop_publication`, `slot_loop_table` and `slot_loop_ordering`. Compare matched before/after TIR node counts and allocation observations for repeated slots, wide fills and styled cells with the same data-layout probe and inputs. Include a root slot, an ordered capture and an absent guard as controls. Reject a more complex specialisation without repeatable evidence on representative projects.

#### Linked findings

None. The publication limits in AUD-0183 apply to retained const data, not AST-local expansion scratch.

## Checked and clean

- Shared static keyword tags let retained dependency scans distinguish keys from references without resolving `from` as a symbol. The scan keeps its capacity-reference state. Bare-source lookahead handles the early diagnostic, not a second type resolution. Deferred operands share queues and release the mutable borrow before a suspended parse can resume.
- Preparation checks the effective selector, header and expression under the current capture stack. Direct references return before building a child worklist. A separate operation check is justified because ordinary const classification may skip discarded payloads. Moving validation after selection would skip required diagnostics.
- Layout routes loop sources under the ordered input contract. Guard-free runtime applications avoid a guard rewrite. Runtime sources remain in authored order and sites reference plan-qualified source IDs. Site replay is not evidence of repeated argument execution. HIR stages operands before rendering the wrapper and preserves the conditions for delaying a splice. No new per-element public body, decorator cache, worker queue or timing hook was introduced.
- The [8B results](../../evidence/structural-slot-loops.md#phase-8b-results) report same-host release CLI `moth check` medians over nine runs against `9dcc0cff7`: at 1,024 applications, styled cells 42.2 to 38.4 ms, imported wrappers 64.1 to 62.4 ms and plain control 20.8 to 21.2 ms. The separate debug memory probe reports 34,185 to 30,049 TIR nodes for cells and 424,152 to 343,552 pattern bytes for 1,024 wrappers. These are historical observations, not measurements of either recommendation. Neither changed documentation nor rewritten benchmark fixtures provide an identical-input timing comparison.

## Limitations

Read-only source audit. The validation baseline was supplied, not rerun. No new compiler build, benchmark, profile, test, editor run or full gate. The phase evidence does not identify a candidate hash, run spread, toolchain, thread count or cache state for the release medians. It cannot establish an exact-revision speed claim or isolate a cost in the two findings. No claim about generated editor tables, interactive editor latency, backend execution speed, downstream borrow convergence or unchanged compilation paths. The scope is changed compiler work, not a separate audit of every migrated source, generated file or test assertion.

## Resolution and verification

The [matched replay measurements](../../evidence/structural-slot-loops.md#replay-correction) cover six shapes, including repeated positions, captured loops and empty named contributions. VerifyReplayExit ran 54 focused controls and reviewed marker and occurrence identity. Final integration: `c2e9ce55b8`. See the [completed audits log](../../completed_audits_log.md) for gate results and exclusions.
