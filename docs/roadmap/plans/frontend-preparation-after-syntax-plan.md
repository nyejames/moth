# Frontend preparation after the syntax cutover

> **For agentic workers:** Use `superpowers:subagent-driven-development` or `superpowers:executing-plans` when available. Implement one complete consumer change at a time. Read both sides of each handoff, delete the replaced path and finish each task with the Slice review.

**Goal:** Complete exact types and selected dependencies without conflating their readiness with full declaration validation, then remove repeated preparation work on the delivered syntax.

**Architecture:** Extend the existing declaration scheduler, canonical type/signature/default owners and typed semantic construction. A request names the particular required fact and authored use. Its owner either supplies a completed fact, suspends the consumer on real prerequisites or returns the existing failure lane. Required declaration validation remains explicit before publication.

**Tech stack:** Rust, source-owned tokens and retained declarations, `TypeEnvironment`, typed expressions, TIR, the existing const executor and repository test/performance tools.

**Spec:** [Declaration readiness and validation order](../../compiler-design-overview.md#declaration-readiness-and-validation-order), the canonical language references routed by [the language overview](../../developer-docs/language/overview.mtf) and the owner's five decisions recorded in [the preparation findings](../evidence/frontend-preparation-findings.md#accepted-direction-and-sequencing).

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Task 1 partially complete | D2, parameter readiness and explicit body-local `#` calls | A slot operand can first suspend inside numeric replay, after its statement frame has gone | Decide how to retain numeric completion across a declaration wait before lifting the slot refusal |

## Prerequisites and completion boundary

Required capabilities are the delivered coordinated syntax and Custom Type construction/publication surface, retained bound-header facts, profile-independent semantic compilation, bounded const graph publication, production access/provenance and hard Wire/Route removal. Verify them on the activation tree. Branch ancestry alone is insufficient evidence.

The syntax migration's own retained-head and bracket construction work is a prerequisite input. This plan does not rerun that migration. Closure execution, Channels, physical memory delivery, resource-only roots and optional stepped const loops are not prerequisites.

Tasks 1-5 are required semantic completion and consolidation. Task 6 requires an evidence-based decision about both parked syntax experiments, not adoption of either. A rejected optimisation cannot hold required const work indefinitely. Task 7 closes the integrated result and hands remaining const obligations back through the roadmap.

## Global constraints

- Preserve meaningful dependency and local validation order. Deliberate historical phase-order changes need concrete before/after witnesses and a documented owning checkpoint, not emulation of every old first error.
- Keep one owner for each type, signature, default, body and value. Extend the existing explicit heap scheduler and semantic stores. Add no general query engine, event bus, second evaluator, duplicate type graph or module-wide diagnostic sorting/replay system.
- Retain source-owned token ranges and typed roots. A wait must not restart a body, reroute arguments or parse against a growable/NONE substitute for an exact type.
- Preserve same-file constant forward-read restrictions, local activation after initialisation, file-wide name reservation and structural provider/file dependencies.
- Preserve required validation of every authored declaration/default and every const body's static eligibility, even when unused. Required runtime access/lifetime rules and const dynamic access rules keep their separate owners.
- Keep imported origins and donor contexts intact. No donor-local `TypeId`, `ExprId` or scheduler key crosses a module boundary.
- Preserve authored operand order, named-slot routing, access checks, numeric receiving context, TIR exact views, required budgets and atomic publication.
- A ready contract is not a successful declaration or module. Pending, failed and provisional facts never reach HIR, public interfaces or generated caches.
- Add no future-only enum variants or scheduler states. Every new record must serve a live migrated consumer and replace named work in the same slice.

## Review focus

1. A declaration re-entered for a different fact must not create a false cycle, while an actual omitted-default or selected-capacity cycle still fails.
2. A successfully completed capacity must not skip a validation checkpoint or silently mark an unrelated declaration validated.
3. A nested signature wait must resume the same consumer before operand typing without duplicating earlier work or using stale scopes.
4. An early constructor must consume the same exact field contract as a later constructor, with supplied and omitted defaults distinguished.
5. Imported, generic, numeric and TIR consumers must preserve context, graph identity and finalisation without caching provisional facts.

Tasks 1-5 and the acceptance matrix below assign coverage for each risk.

## Current owner map

Paths are relative to `src/compiler_frontend/`. These are inspected owners before the cutover, not instructions to recreate files the migration has removed. Task 0 maps their responsibilities to the landed code.

| Responsibility | Inspected owner and reuse decision |
|---|---|
| Bound type/capacity occurrences | `datatypes/parsed.rs`, `headers/dependency_canonicalization.rs` and `headers/constant_dependencies.rs`. The binding environment supplies visibility. Retain Task 2.1 binding and original spelling/span. Identity is not readiness. |
| Structural local edges and declaration order | `headers/constant_dependencies.rs` and `module_dependencies.rs`. Preserve body/default reasons before the collector merges them and Stage 3 deduplicates by target. Keep binding/source-order rules. |
| Completion driver | `ast/module_ast/environment/const_declaration_schedule.rs`. Extend the explicit stack and existing declaration identities. Whole-declaration Active/Complete is insufficient for separate facts. |
| Alias/member/constant construction | `ast/module_ast/environment/{type_resolution,constant_resolution,type_aliases}.rs`. Publish through existing writers. |
| Callable contracts, defaults and bodies | `ast/module_ast/environment/function_signatures.rs`, `ast/module_ast/scope_context.rs` and its modules. Preserve retained typed roots and affected-consumer wakeups. |
| Selected receiver admission | `ast/field_access/receiver_calls/{mod,source_methods,shared}.rs`, `ast/module_ast/scope_context/lookup.rs`. Reuse exact nominal/member selection and existing catalogue. |
| Required typed call edges | `ast/const_values/required_calls.rs`. Preserve the call occurrence and demand reason instead of reducing everything to a callee path. |
| Slot routing and pending omission | `ast/expressions/{call_arguments,call_validation,struct_instance}.rs`. Keep one authored-to-slot mapping and complete field positions. |
| Body/numeric/TIR continuation | Existing statement/expression construction, `ast/statements/numeric_body_completion.rs` and `ast/templates/tir/numeric_intake.rs`. Reuse their ownership, without pretending numeric deferral already handles missing signatures. |
| Donor and concrete contexts | `ast/generic_functions/materialisation/`, generic validation/emission and public-interface projection. Share only context-independent facts. |

### Required fact distinctions

These describe semantic distinctions, not new global passes or parallel readiness registries.

| Requested fact | What is sufficient | What is not implied |
|---|---|---|
| Nominal identity | Canonical declaration origin and registered nominal identity | Complete fields, defaults or validation |
| Exact type or slot contract | Resolved aliases, required positive I32 capacity and applicable concrete type evidence | Unused defaults, unrelated receiver methods or successful body validation |
| Callable body | Typed and statically eligible executable body with its actual required call facts | Completion of every parameter default |
| One default | Its declaring context, exact receiving type and completed declared or derived value | A caller that supplied the slot needs this value |
| Constant value | Successful required evaluation and ordinary source-order legality | Completion of unrelated declarations traversed by an old phase |
| Declaration validation | Every mandatory authored check and owned default completed | Permission to publish a partially valid module |

An actual request carries its existing semantic identity, fact kind, slot/member identity where needed and authored source witness. Reuse owner-local pending tables and the scheduler stack. Do not mirror all successful facts in a new readiness database.

At a fail-fast owner, a failed required request returns immediately through the existing diagnostic or infrastructure lane. Add a persistent failed state only if an existing recovery consumer needs it, with a proven lifetime and suppression rule. A generic failed-fact cache is not part of this design.

## Task 0: Reconcile the delivered syntax and establish the baseline

**Consumes:** The integrated syntax tree, migration ledger, canonical contracts and recorded preparation witnesses.

**Produces:** A compact working inventory of current owners, existing primary tests, measured repeated operations and the exact expected semantic outcomes for this execution.

- [x] Read AGENTS.md and all routed authorities. Establish the actual revision, toolchain, targets, features and worker counts in working notes, not a speculative baseline in this queued plan.
- [x] Trace one alias/capacity, early nominal constructor, ordinary default, derived inline default, selected const receiver and imported callable through their current owners. Identify which old paths the syntax migration already deleted.
- [x] Migrate the recorded witnesses by semantic intent. Re-derive fixed/bracket receiving expectations from the new canonical rules. Do not copy the old growable-literal rejection merely because the old compiler produced it.
- [x] Verify the retained binding slice and existing foundation gates. Record remaining D1, D2, exact-field and selected-signature gaps without calling them syntax failures or declaring the entire const programme complete.
- [x] Establish counts at actual parser entries, signature attempts, nominal completion and prefix visits. Keep grammar visits separate from typed semantic parses and necessary per-context materialisation.
- [x] Run the focused baseline cases and mixed-error controls. Record counts selected, primary/related sites and successful values. Keep raw inputs, profiles and logs under `tmp`.

**Exit:** Every required task has a current producer, consumer, deletion target and regression owner. No redesign based solely on obsolete curly or pipe grammar.

Activation evidence: [current owners, diagnostic sites and operation counts](../evidence/frontend-preparation-findings.md#post-syntax-activation-at-73e4af1dc).

## Task 1: Separate required facts and implement the supplied-default rule

**Owners:** The local dependency collector, declaration scheduler, signature/default/body completion and required-call collector.

**Interfaces:** Existing declaration/default/member identity plus a required fact and occurrence enters the scheduler. Completed canonical facts leave through their current owner. The scheduler retains continuation order, not duplicate semantic values.

- [x] Extend the existing supplied-default scenario and add the missing function-default D2 pair to the appropriate existing contract family. The supplied call through `make_default` must complete as `1`. Omitting that argument must report the real default cycle.
- [x] Distinguish callable contract, body and individual default completion at their existing owners. Introduce only the fact keys needed by these consumers. A request for an already ready contract must not enter the declaration's unfinished default work.
- [ ] Preserve body/default/slot reasons in `headers/constant_dependencies.rs` before its collectors merge references. Separate Stage 3 edges that are genuine type/value prerequisites from default-only or body-related prerequisites. Preserve structural provider/file edges, binding rules and same-file constant source order. Classify before target deduplication when one declaration occurs in both a capacity and a default.
- [x] Have typed call production retain call occurrence and omitted-slot demand. Replace path-only dependency collection where it loses necessary distinctions. Keep static const-body recursion checks, including uncalled bodies, separate from omission-dependent completion cycles.
- [ ] Extend the current heap stack so required children finish or fail before a parent resumes. Cycle detection keys the active required fact, not just its enclosing declaration. Use stable authored order for the witness and report one cause per failed dependency group.
- [x] Preserve validation of unused defaults and uncalled bodies at their owning checkpoint. Completing the supplied D2 path does not waive the default that was not used by that call.
- [x] Complete required source calls in explicit body-local `#` bindings inside const functions before binding, including nested templates. Suspend the typed statement owner for missing executable prerequisites without restarting the body. Replace `const_call_in_const_body_local` only when earlier and later methods, unused declarations, real cycles and parameter rejection are covered.
- [ ] Use the same body readiness for slot defaults inside const functions. Cover required defaults in a slot loop with no iterations. Retire decorator-only obligations with the structural cutover. Replace `const_call_in_const_body_directive` only after preserving mandatory completion, including nested and unused declarations, for free functions and methods in both orders. Keep interpreted calls separate.
- [ ] Delete superseded whole-declaration assumptions and duplicated dependency storage in the migrated path. Run genuine self/mutual/body/default-cycle controls and independent-error checks.

**Partial checkpoint — numeric replay.** With the slot refusal lifted, `value ~= 1` followed by `output = [[:[value][from = [number()]]]:]` in a const function can first demand `number` after numeric output selection. The pending operand survives but its caller does not: template replay has consumed the intake, numeric binding completion owns the recipe and expression prefix on the stack, and leaving the domain releases them. Resuming at the statement boundary loses that state. Keep `const_call_in_const_body_directive` until this is resolved. The regression `numeric_receiver_keeps_the_const_body_directive_diagnostic` covers direct and nested-catch cases.

Proposed boundary: retain the existing numeric completion domain, exact selected output, template intake and unfinished expression frames on a wait. Resume through those owners before releasing the domain. Do not restart a body, guess a receiver or introduce another body representation. Review the lifetime and cost of this extension before proceeding. This is not the handoff to remaining const-function work.

**Exit:** D2 is implemented through the shared owners. A required child cannot be parked as completed, and a failed fact never produces an unknown-name or not-constant cascade from every consumer.

## Task 2: Complete the selected receiver contract before typing operands

**Owners:** Selected receiver lookup, signature/type resolution, typed body construction and the existing scheduler.

**Interfaces:** Receiver selection returns the selected callable identity and either its ready contract or the exact contract prerequisite with the authored call site. A suspended semantic consumer resumes at that same call before arguments are typed.

- [ ] Establish the migrated acyclic capacity witness: `capacity_a -> calculate -> Point.size_b signature -> capacity_b` renders `2`. Changing only the call to `size_a` rejects the genuine cycle through `capacity_a`.
- [ ] Inventory the live parser state at the missing-signature point. Reuse landed continuations where available. Retain only the frames, scopes, token positions, receiver expression and semantic scratch required by this consumer. Numeric deferral alone is insufficient because it already assumes a resolved signature.
- [ ] Add the suspension/resumption boundary in the existing typed construction path. Release active mutable borrows before the scheduler runs. Resume the same consumer without restarting a body, reparsing prior operands, recursively invoking the declaration driver or parsing against an approximate signature.
- [ ] Demand only the selected signature's exact type dependencies. Resolve a bound alias/capacity through its existing semantic owner. A nominal element's identity must not demand unrelated members or defaults. Keep lookup failure, readiness wait and diagnosed failure distinct.
- [ ] Cover nesting in a return, default, template, constructor and numeric-dependent caller. Assert the receiver and authored operands are consumed once, slot routing is unchanged and earlier access witnesses remain valid after resumption.
- [ ] Remove eager all-signature prerequisite queuing once its migrated callers use selected requests. Replace the pending-signature diagnostic traversal where it substitutes an error for schedulable work. Preserve catalogue caching and affected-consumer wakeups while they have live consumers.
- [ ] Verify all unselected declarations still receive ordinary validation before publication. The selected call need not await an unrelated signature, but an invalid unused method is not silently accepted.

**Exit:** The acyclic witness succeeds, real cycles retain precise evidence and no second parser or call evaluator exists. If the landed parser cannot retain the needed frames within this boundary, stop with the concrete state/lifetime conflict and a replacement proposal. Do not silently promote this task into whole-body syntax extraction.

## Task 3: Complete exact fields and consolidate defaults

**Owners:** Canonical nominal/alias resolution, Custom Type member/default construction, call-slot routing, typed expression/TIR completion and folded-value publication.

**Interfaces:** A constructor receives exact field contracts. Supplied slots retain their authored operands. Omitted slots retain a typed dependency on the canonical default until its value is ready. The final constructor has every field in declaration position.

- [ ] Reproduce early/late constructor controls with pretyped fixed-capacity operands. Both positions must receive the same exact contract. Use the new bracket contract for raw literals and capacity bounds.
- [ ] Resolve only the type prerequisites of the required field or alias. Replace growable/NONE stand-ins with explicit pending readiness before any consumer can interpret them as final types. Prevent concrete generic caches from publishing provisional members.
- [ ] Give each authored default one semantic parse per required context. Retain its typed root across actual waits and complete it through the existing default/value owner. Reuse the syntax migration's derived-default representation rather than inventing an authored expression for an implicit default.
- [ ] Use one omission contract for parameters and fields where their meaning matches. Preserve distinct routing policies. A pending field occupies its real field slot and retains its omission site. Do not drop it from a vector later zipped with all fields or encode it as an ordinary constant-reference declaration.
- [ ] Follow nested defaults through constructors and TIR using existing walkers. Preserve complete fields even when the caller only projects another field. A supplied slot contributes no default demand, while global validation still completes every authored default.
- [ ] Preserve declaring scope, supplied `none`, no deep merge, child-to-parent derived completion and named-child restrictions from Custom Types. Materialise each applied default as a fresh graph while preserving sharing within that graph and readonly referents.
- [ ] Delete obsolete authored-default splicing, repeated shell conversions and strict reparse/fold calls after their consumers use the retained owner. Keep semantic checks previously hidden in those passes at explicit validation checkpoints.
- [ ] Verify the unpublished capacity-alias witness and both independent-error controls. The receiving type must display the exact alias target, not `None`. Preparing that type must not demand an unrelated nominal default.

**Exit:** Exact early and late construction agree, repeated successful default parsing is removed and the completed AST contains no pending omission. The original three-to-one parser count is historical motivation, not a required post-syntax count or speedup claim.

## Task 4: Consolidate the pre-trait prefix without dropping validation

**Owners:** Environment orchestration, alias completion, nominal completion and declaration validation.

**Interfaces:** The trait consumer receives exact alias targets and complete required evidence. Validation checkpoints consume ready facts without reconstructing them or marking unchecked declarations complete.

- [ ] Inventory every operation in the current pre-trait prefix and later full walk. Classify each as fact production, mandatory validation or genuinely different trait-aware work. Record which readiness operations Tasks 1-3 made redundant.
- [ ] Keep the barrier that prevents trait requirements from consuming unavailable aliases. Preserve trait-specific rejection in ordinary type positions. Core-only metadata is not proof that a later user-trait validation already ran.
- [ ] Replace the readiness-only ordinary prefix with completion of the alias targets required by the existing all-alias completeness barrier. Keep that bounded barrier initially rather than adding selective trait-request tracking. Reuse completed constants and canonical member facts.
- [ ] Preserve each validation obligation at its semantic owner. Declaration/default checks still run in the deterministic ordinary validation traversal before successful publication. An earlier validation that genuinely protects a consumer stays before that consumer. Unrelated prefix work retained only for historical first-error priority can disappear.
- [ ] Reuse the same completion state across alias preparation and remaining declarations. Delete repeated nominal readiness/scaffold work and repeated successful signature/default resolution. Remove `ConstantWalkScope::UntilAliasesPublished` and its prefix bookkeeping when no required consumer remains.
- [ ] Keep mandatory validation of every remaining declaration/default before publication. Do not substitute a module-width bitset, cloned environment or additional validation pass when the existing ordered owner can record completion.
- [ ] Record any other deliberate historical phase-order change with its real dependency/checkpoint justification and exact before/after diagnostic. Do not preserve an inaccurate provisional-type message merely to match a baseline.

**Exit:** The necessary alias barrier and validation obligations remain visible, with named repeated readiness operations removed. In the recorded successful-capacity mixed-error witness, the trait's unknown type may now precede the unrelated invalid constant. This is an allowed phase-order change. Repairing the trait must still expose that constant's type error. No diagnostic queue or redundant prefix survives solely to restore the previous winner.

Tasks 3 and 4 may be one retained implementation slice if their producers and consumers cannot be replaced independently. Avoid a committed transitional path whose only purpose is waiting for the next task.

## Task 5: Close consumer, diagnostic and publication boundaries

**Owners:** Ordinary and generic AST construction, imported const materialisation, type/default publication, source identity and existing diagnostic families.

- [ ] Exercise ordinary calls, constructor defaults, generic validation, distinct concrete instances and imported/private-provider bodies through the same completion contracts. Different substitutions or consumer-local identities remain legitimate separate semantic contexts.
- [ ] Preserve donor token/source ownership and translate local identities through the existing materialisation path. Share syntax only where it is context-independent. Freeze only after the last producer and reader has completed.
- [ ] Assert finalisation rejects pending signatures, provisional members, unfinished defaults and unresolved continuations before HIR or public projection. Failed module/generated work publishes nothing.
- [ ] Preserve deterministic diagnostics across legal source/provider creation orders and worker counts. Keep one primary error per failing ordinary body and the current recovery allowance/work guard. Do not create declaration-level recovery or global diagnostic buffering for this refactor.
- [ ] Complete D1 explanations using proven binding, activation and scope facts from the actual owner. Preserve earlier-child/later-parent reuse and file reservation. Where no retained fact proves a local relationship, keep the normal unknown-name diagnostic rather than guessing from spelling or adding a diagnostic-only body scan.
- [ ] Keep the cause and bounded authored chain for default/capacity/body cycles. Preserve independent errors within existing recovery boundaries and remove dependent duplicates. Update old repeated-cycle expectations deliberately.
- [ ] Review public compatibility, exact types, structural resources, project/config provenance, access permissions and debug/release semantic parity.

**Exit:** All supported consumers and failure lanes use the completed facts correctly. Document any genuinely separate capability limit rather than concealing it behind parser rejection.

## Acceptance matrix

Use the existing primary owners where they survive migration. Establish the listed missing boundaries in their owning task. Assert values or stable codes/reasons with exact authored primary and relevant ordered secondary sites.

| Case family | Required observation | Owning task |
|---|---|---|
| D2 function pair | Supplied call completes default as `1`, omitted call reports the real default cycle | 1 |
| Body recursion | Direct, mutual and uncalled const executable recursion still reject | 1 |
| Supplied field default | Existing `struct_default_supplied_const_body_success` remains valid, omitted dependency cycle remains invalid | 1, 3 |
| Unused bad defaults | All supplied calls cannot hide an invalid authored parameter or field default | 1, 3 |
| Shared target reasons | The same declaration used in a capacity and unused default retains the capacity edge | 1, 3 |
| Selected signature | Acyclic `size_b` renders `2`, selected `size_a` retains the real cycle | 2 |
| Receiver selection | Existing `const_receiver_same_name_order`, forward-dependency and carried-import scenarios keep their values | 2 |
| Selected dependency failure | Failed capacity diagnoses its own authored cause and never resumes the caller against a placeholder | 2 |
| Unselected method | Its type/default is not demanded by this call, but final validation still catches an invalid unused declaration | 2 |
| Early/late exact field | A pretyped fixed collection is accepted equally at both positions, wrong capacity/type rejects with the exact expected type | 3 |
| Nested omissions | Two-level constructor and TIR defaults finish, all required slots survive even when only one field is read | 3 |
| Slot and operand order | Named out-of-order fields retain correct output and stale-access failure at the written operand | 2, 3 |
| Default graph freshness | Mutating one construction leaves another independent, while internal sharing remains observable | 3, 5 |
| Custom Type defaults | Derived inline children, supplied none, named children and variant restrictions follow the landed contract | 3 |
| Unpublished alias | Exact alias target is available without validating unrelated element defaults as prerequisites | 3 |
| Own versus independent errors | A failed own type prerequisite precedes dependent validation, while an earlier independently checkable field error is not skipped | 3, 4 |
| Successful capacity plus bad trait | The trait error may precede the unrelated constant under the new phase order, and repairing either failure exposes the other | 4 |
| Source visibility | Same-file constant forward reads reject, earlier-child/later-parent reuse succeeds and visible-parent/file collisions reject | 1, 5 |
| Donor/generic contexts | Private provider references, re-exports, generic numeric receivers and exact source labels survive remapping | 5 |
| Publication | No pending/failed fact or donor-local identity enters a completed AST, HIR, interface or generated cache | 5 |
| Typed syntax near misses | Reassess map/sequence and argument-label faults under delivered grammar without premature RHS semantic visits | 6 |

Existing families include `const_function_default_call_success`, `struct_default_pending_constructor_success`, `struct_default_forward_constant_reference_success`, `const_receiver_signature_cycle`, `const_receiver_named_order_rejected`, `const_receiver_uncalled_runtime_operation_rejected`, `const_receiver_template_sites`, `numeric_known_shape_shared_pair_runtime`, `scope_semantics` and the current cycle/recovery fixtures. Do not add parallel tests merely to preserve these names.

## Task 6: Reassess both deferred syntax experiments

This task starts only after the coordinated syntax cutover and required semantic completion above.

- [ ] Inspect whether the new bracket/operand owners still perform the old collection-item/map-key boundary prewalk. If the migration removed it, record that result and add no replacement experiment.
- [ ] If repeated grammar remains, compare a complete AST-local operand-and-endpoint producer with the current path. It must remove both the old prewalk and grammar replay for an adopted consumer. A raw range, argument-head cache or second grammar is insufficient.
- [ ] Reproduce type-directed malformed entries, label-before-operand checks, nested catches, numeric deferral and unconsumed trailing tokens in the new grammar. Separate early syntax work from actual typed consumption.
- [ ] Reassess whole-body fragments only against a complete producer/consumer inventory. Require a real deletion, bounded lifetime and measured benefit across ordinary, generic and imported consumers. Do not retain a fragment solely to help one dependency scan.
- [ ] Decide to retain, revise or reject each candidate. If rejected, keep the current parser and record the evidence. Remove all probe switches, dead records and temporary instrumentation from production.

**Exit:** Both deferred questions have an explicit outcome. There is no requirement to create a whole-body IR and no open-ended preparation project blocking remaining const work.

## Task 7: Measure, review and retire

- [ ] Compare actual parser entries, contract attempts, wakeups, prefix visits and successful publications. Each folded value and default completes once per legitimate context. Count work at the operation, not from use counters.
- [ ] Measure new retained bytes/capacity, allocations, token/AST overlap, remap visits and release boundaries with the existing memory probe. Avoid copying full module state, retaining duplicate edge maps or creating a new allocator/measurement framework.
- [ ] Use matched representative docs, nominal/default-heavy, generic/import and diagnosed-source workloads. Keep toolchain, features, compiler profile, cache treatment and worker count fixed. Use five independent runs and medians where the data-layout authority requires them. Treat greater than 5% median regression under that authority as a gate, with any tradeoff explicitly justified.
- [ ] Compare one and four workers only where the changed owner actually participates in parallel preparation. Earlier stage placement alone is not parallel speedup.
- [ ] Perform an independent correctness/architecture and code-quality review over the cumulative diff. Check actual deletion, required validation, exact types, continuations, scopes, cycle causes and publication. Resolve findings and repeat invalidated targeted gates.
- [ ] Transfer settled durable contracts to their canonical owners. Update actual progress and affected audit staleness under AGENTS.md, without claiming a formal audit from this Slice review.
- [ ] Complete the applicable integration/merge gates and remove this plan and its roadmap entry in the completing commit. Preserve concise evidence and resume remaining const work through the roadmap.

## Commands and evidence policy

Use exact existing or migrated case IDs, singleton case selectors and intersected tags. A zero-test run establishes nothing.

~~~sh
cargo run --quiet -p moth-cli --bin moth -- tests --list --tag const --tag receivers
cargo run --quiet -p moth-cli --bin moth -- tests --tag const --tag receivers --backend html --terse
cargo run --quiet -p moth-cli --bin moth -- tests --case struct_default_supplied_const_body_success --backend html --terse
cargo run --quiet -p moth-cli --bin moth -- tests --case const_function_folded_graph_import_success --backend html --terse
cargo run --quiet -p moth-cli --bin moth -- check docs --terse
cargo run --quiet -p moth-cli --bin moth -- build docs --release
~~~

Use owner-local Rust tests for scheduler invariants, exact diagnostic facts and freeze boundaries. Use real Moth cases for semantic output and public behaviour. Keep one primary owner per contract and extend existing controls before adding cases.

Reuse `just bench-frontend-check`, `just bench-data-layout-check`, `just bench-scaling` and `data_layout_memory_probe` as appropriate. The frontend suite does not replace the diagnosed-source memory lane. The published diagnostic report's lifetime does not measure the live frontend's peak.

Targeted checks close ordinary slices. `just validate` serves important integration boundaries. `just validate-full` serves the final integrated tree preparing to land on main. A plan's existence or a historical experiment never supplies passing evidence for new implementation.

## Slice review

- [ ] Each changed fact has one producer, one canonical owner and justified consumers/lifetime.
- [ ] Every retained addition removes named duplicate work or enforces a currently required invariant.
- [ ] Type readiness never implies full validation. Required checkpoints cannot be skipped by successful demand.
- [ ] Required children finish or fail before resumption. Cycle keys and witnesses describe the actual fact, not an incidental declaration visit.
- [ ] Supplied/omitted slots, exact receiving types, authored order and all declaration checks remain explicit.
- [ ] Structural provider/file dependencies, source binding, semantic prerequisites and executable recursion keep their distinct meanings.
- [ ] Parser progress, source identity, numeric/TIR domains and donor remapping survive every wait and finalisation.
- [ ] Obsolete scans, caches, path-only edge reductions, provisional fallbacks and duplicate tests are deleted in their owning slice.
- [ ] Verification matches the changed tree and reports unrun gates candidly.
