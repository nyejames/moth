# Frontend preparation before the syntax cutover

> **For agentic workers:** Complete this bounded closeout through the existing owners. Use the repository phase procedure and Slice review. This plan authorises verification and handoff, not another preparation experiment.

**Goal:** Preserve the useful preparation work and hand a verified foundation to the coordinated syntax migration.

**Architecture:** Keep the retained bound-header implementation and current semantic owners. Record the accepted separation of exact fact readiness from complete declaration validation, then implement that separation after the syntax cutover. The existing compiler continues to own diagnostics, required evaluation and atomic publication.

**Tech stack:** Rust, retained declaration syntax, typed AST, the existing declaration scheduler and repository validation tools.

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Active, bounded closeout | Retained-work verification and syntax handoff | Any retained-slice defect or incomplete verification/handoff evidence | Verify the retained slice, preserve the open witnesses and assign the syntax activation checks |

## Scope and authorities

The owner accepted these decisions on 9 December 2026:

1. Preserve meaningful dependency and local validation order while allowing deliberate changes to historical phase precedence.
2. Make exact semantic readiness independent of complete declaration validation through the existing scheduler and semantic owners.
3. Retain necessary validation checkpoints and remove redundant readiness work.
4. Complete only the selected const receiver signature's prerequisites.
5. Defer both whole-body syntax fragments and the smaller collection-item/map-key handoff until the syntax redesign lands.

The [compiler authority](../../compiler-design-overview.md#declaration-readiness-and-validation-order) owns the durable contract. The [roadmap](../roadmap.md) owns sequencing. The [findings](../evidence/frontend-preparation-findings.md) and [semantic catalogue](../evidence/frontend-preparation-semantic-rules.md) retain the observations, witnesses and D1/D2 obligations.

Read AGENTS.md and its routed compiler, build, data-layout, language, testing and validation authorities before execution. The accepted syntax branch owns the new grammar and Custom Type semantics. Keep implementation status separate from accepted design.

### The hard boundary

Task 2.1's bound type/capacity references are retained. Task 1's default-completion prototypes and Task 2.2's capacity-demand prototype were reverted. Neither whole-body fragments nor the proposed operand handoff were implemented.

Close this plan without introducing:

- new readiness states, scheduler keys or parser continuations
- selected-signature or exact member/default completion changes
- removal or replacement of the ordered pre-trait prefix
- another syntax representation, operand handoff or grammar extractor
- speculative generic/provider reuse, parallel scheduling or small-copy cleanups

A defect introduced by the retained slice must be corrected before its handoff.
A genuine missing publication/access prerequisite stays with its existing owner
and blocks the dependent cutover, not this closeout once the gap and owner are
recorded. Neither case authorises reopening the parked preparation programme.

The selected-signature failure remains an explicit accepted-implementation gap. Correcting it before syntax would need a suspension point inside the current synchronous typed body parser. The numeric continuation path already requires a resolved signature, so it cannot supply that missing boundary.

## Work disposition

| Existing work | Disposition |
|---|---|
| Task 2.1 bound local alias/member type and capacity occurrences | Keep and verify |
| Exact field types, unpublished capacity aliases and one-time default completion | Required post-syntax resumption |
| Selected const receiver signature demand and its acyclic/cyclic pair | Required post-syntax resumption, with remaining const Phase 5 obligations |
| D2 supplied-default legality, real cycle witnesses and duplicate-cause removal | Required post-syntax resumption |
| D1 lexical diagnostic evidence | Preserve semantics during migration and finish missing evidence after syntax |
| Pre-trait prefix readiness replay | Preserve current implementation through cutover, then consolidate without dropping validation |
| Whole-body fragments and item/key operand handoff | Reassess both after syntax, with no commitment to retain either representation |
| Generic/provider syntax reuse, lifetimes and parallel benefit | Investigate only against the delivered syntax and a concrete remaining cost |
| Const stepped-loop investigation and wider package/performance closeout | Later const work, not syntax activation requirements |

## Task 1: Verify and freeze the retained preparation slice

**Owners:** `datatypes/parsed.rs`, `headers/dependency_canonicalization.rs`, `headers/constant_dependencies.rs`, `module_dependencies.rs` and `ast/module_ast/environment/type_resolution.rs`, under `src/compiler_frontend/`. The existing binding environment supplies visibility to the retained-leaf writers.

**Consumes:** Bound file visibility, existing declaration identities and retained `ParsedTypeRef` leaves.

**Produces:** The same exact semantic inputs and source provenance as the retained Task 2.1 path, with its measured lookup reduction preserved.

- [ ] Record the actual revision, clean/dirty state, toolchain and effective configuration in working notes. Read the cumulative retained diff and distinguish it from archived experiments.
- [ ] Verify bindings still refer to the original source-order-checked constant and selected type declaration. They supply identity, not proof that a value or exact capacity is ready. Keep source spelling and spans.
- [ ] Run existing local/imported alias, fixed-capacity, same-file forward-reference and receiver controls. Extend an existing test only for a concrete retained-slice gap. Use the selection protocol below.
- [ ] Verify the rejected probes added no production switches, alternate scheduler or dormant syntax owner. Preserve existing catalogue caching, affected-consumer wakeups and canonical type interning.
- [ ] Record the supported result and open limitations. Reuse the recorded Task 2.1 measurements unless integration changed the relevant implementation. A lower lookup count is not a compile-time speedup claim.

**Exit:** A reviewable retained slice with no prototype machinery and no new preparation feature.

## Task 2: Assign the syntax integration handoff

This task records the activation checklist and assigns each check to the syntax
coordinator or the existing foundation/removal owner. Record available evidence
and anything still unverified. Completing these integrations is a syntax
activation gate, not a condition for retiring this preparation closeout. This
plan does not implement them or require every phase of the const programme.

- [ ] Assign verification of integrated hard Wire/Route removal and surviving ordinary calls, constructors, target checks and diagnostic controls.
- [ ] Assign verification of profile-independent semantic compilation and bounded required const execution, including unchanged work/memory limits, live access checks and graph-preserving publication.
- [ ] Assign production provenance/access controls through calls, joins, shared children, disjoint children, replacement and last use. Invalid shared access stays rejected in both profiles.
- [ ] Assign supported imported/re-exported const callables returning named aggregates, consumer-local evaluation and sharing-aware runtime materialisation. Separately assign public folded-graph transport controls through supported exported collection values.
- [ ] Assign whole exported nominal constant transport to the coordinated Custom Type delivery, with direct-import and re-export coverage before cutover closes. A callable result does not prove that separate donor-side transport path. This is a cutover output, not an activation or closeout prerequisite.
- [ ] Record compact typed expressions, numeric-origin completion and ordinary nominal construction as activation inputs. Assign the primary-development-branch switch to the syntax coordinator before executable source conversion.
- [ ] Carry D1, D2, the selected-capacity witness, exact-field cases and mixed-error controls into the syntax migration ledger. Preserve each semantic purpose and expected owning stage. An old spelling rejected by the new parser is not evidence that its semantic gap is fixed.
- [ ] Confirm the roadmap resumes required preparation immediately after the coordinated syntax, bracket, Custom Type and MON cutover, before remaining const work and unrelated features.
- [ ] Preserve the assigned activation checks, available evidence and outstanding verification in the existing findings or another surviving evidence record. The syntax coordinator must be able to recover this handoff after this plan is deleted.

**Exit:** Retained-work verification is complete and the activation checklist,
available evidence, missing verification and migrated witness obligations have
named owners. No missing safety prerequisite is replaced by a branch name or a
historical passing count. Later integration proceeds through those owners.

## Verification

Use existing case owners first:

- `fixed_collection_alias_success`, `fixed_collection_same_file_forward_capacity_rejected` and `trait_requirement_capacity_alias_success`
- `type_alias_cycle_rejected` and `constant_same_file_forward_reference_rejected`
- `const_receiver_signature_cycle`, `const_receiver_same_name_order` and `const_receiver_carried_import_success`
- `const_function_folded_graph_import_success` and the existing C4/C5 publication/access controls

The current graph-import fixture observes supported collection graphs inside const execution. The carried-method fixture proves another part of nominal import. Neither alone proves the combined named-aggregate re-export/runtime handoff, so verify that boundary explicitly.

~~~sh
cargo run --quiet -p moth-cli --bin moth -- tests --case fixed_collection_alias_success --backend html --terse
cargo run --quiet -p moth-cli --bin moth -- tests --case fixed_collection_same_file_forward_capacity_rejected --backend html --terse
cargo run --quiet -p moth-cli --bin moth -- tests --list --tag const --tag receivers
cargo run --quiet -p moth-cli --bin moth -- tests --tag const --tag receivers --backend html --terse
~~~

A case selector is exact and singleton. Repeated tags intersect. Record selected counts, exact output or diagnostic facts and unrun checks. Use targeted checks for this branch checkpoint, routine validation at integration and `just validate-full` for the final tree landing on main under the validation authority. Do not repeat the full gate for every documentation or intermediate feature commit.

## Slice review and retirement

- [ ] The retained compiler diff contains only justified working paths. Every extra field has a live consumer and preserves its identity/remap owner.
- [ ] The five decisions are in the permanent authority and the post-syntax roadmap entry names every unfinished required obligation.
- [ ] Syntax integration preserves its existing audit, corpus, bug-closure and final semantic gates. Its necessary bracket parser consolidation remains in scope despite deferring the separate preparation experiments.
- [ ] Recorded failures remain visible as implementation gaps. No plan or progress page claims a reverted experiment passed as production implementation.
- [ ] An independent reviewer checks the scope boundary, prerequisite evidence and migration ledger. Resolve in-scope findings and rerun invalidated checks.
- [ ] On verified closeout, preserve the concrete handoff status in surviving evidence, then delete this plan and its roadmap entry in the same commit. Keep the required post-syntax entry. This retirement ends pre-syntax investigation, not the remaining semantic work.
