# Final memory implementation plan

| Status | Current slice | Blockers | Next action |
| --- | --- | --- | --- |
| Plan and [Channels compatibility brief](#channels-compatibility-brief) accepted by Nye. Slice A started | A1 accepted at `a81ba8e35` and A2 at `053569a40`. Char escapes and the first Core HTML/CSS slice are integrated on top. A3 lands with C2, its first reader | The combined tree and A2's callback proof haven't been compiled or tested | Qualify the combined tree, then close gate A |

**Goal**

Prove one legal lifetime owner for every runtime allocation family, then account for its storage and cleanup
through every supported compiler and runtime path before general Wasm work.

**Architecture**

Rust compiler services publish immutable facts alongside validated HIR. One compiler planner produces a
validated plan per physical variant. HTML-JS and the supported Wasm subset realise that plan. Channels extends
the same facts. Boracle remains independent research.

Read the [roadmap](../roadmap.md) for order, [progress matrix](../../docs/progress/@entry.moth) for support,
[compiler](../../compiler-design-overview.md), [data layout](../../compiler-data-layout-design.md) and
[build](../../build-system-design.md) for ownership and
[memory references](../../developer-docs/memory-management/overview.mtf) for semantics. The
[borrow](../../developer-docs/compiler-design/borrow-validation-and-drops/borrow-validation-and-drops.mtf) and
[GC](../../developer-docs/compiler-design/memory-management-and-gc/memory-management-and-gc.mtf) walkthroughs
explain the separation. [Closures](../../docs/closures/closures.mtf) and
[Channels](../../docs/async/channels.mtf) govern observable behaviour.

## Approved starting policy

Nye approved a conservative first implementation. Use established findings now. Where the evidence is
ambiguous, keep the smallest safe scope and require a separate demonstration before widening it. Preserve
existing source contracts, including supported legal programs. The approval covers this direction, D4's
limited early Wasm work with its temporary [reuse limit](#experimental-wasm-slice), F's initial endpoint and
transfer boundaries and starting slice A once validation is available. Later slices keep their gates. It does
not approve a particular runtime encoding or establish production checker coverage. No safety proof and no part
of the eventual collector-free guarantee is relaxed.

- Require positive proof for access, escape, topology and mandatory transfers. Diagnose an invalid operation
  or an unproved obligation at its source under K. If the compiler lacks a required producer, hold the cutover.
- For optional precision, continue borrowing, retain to the proven owner or keep the family intact. A lost
  optimisation alone never rejects a program. Keep the existing exclusive access rules even when a capability
  appears unused. Leave proposed elisions and new cycle construction syntax outside this work.
- Record each local semantic effect once per site and outcome. Publish its externally relevant consequences
  through the existing callable summary. Wrapper composition, topology, JS logical release and Wasm
  verification consume those facts. Derive physical transitions in one planner and independently check
  coverage against the semantic obligations. Avoid separate cleanup schedules in the checker, Channels
  runtime and backends.

This plan is the only memory work item. It replaces the former numbered phases and the separate Retained Edge
Counting (REC) plan. The [borrow tracker](./production-borrow-checker.md) keeps live checker status, performance
decisions and research follow-ups. Record an activation baseline in working notes only.

## Sequence and review focus

1. **Before Channels** deliver A–E in order. The checker owner delivers A's production access contract. Retained
   callbacks (E) start only after the foundation gate that closes D.
2. **Channels V1** owns F. Review the delivered runtime and portable requirements again before G. Keep the
   deferred region diagnostic until G.
3. **After Channels** complete G–K. Apply J's boundary checks at their indicated earlier phases and K's
   validation throughout. Splitting is implemented late but still runs *before* final strategy selection. Finish
   the progress and documentation checkpoints and re-review mixed Wasm before activating it. Native package
   embedding follows separately.

The planner owns Custom Type layout. A source `$layout` directive is deferred and blocks nothing here. Semantic
analysis describes field paths without deciding byte offsets. Trait composition is deferred and isn't an input.

Five cases deserve explicit review at every affected cutover. A shared HIR value can occur on different edges
(A). An error can follow a committed store (B). Scope exit can release a writer needed to unblock a join (F). An
arena can retain an external counted object (G–I). Two replaced slots can refer to the same runtime family (I).
Each needs an observable assertion or a plan invariant below.

## Channels compatibility brief

Nye accepted this brief. It fixes what the foundations must deliver, what waits and what Channels may rely on. It
selects no runtime encoding and doesn't activate Channels. The
[Channels reference](../../docs/async/channels.mtf) and memory references own the rules.

### Readiness

These are source and fixture readings. No test, build or oracle ran for this brief.

| Channels needs | State | Gap to close |
| --- | --- | --- |
| Ordered operand capture | Delivered by `hir/hir_expression/calls.rs::lower_operand_sequence` with the `runtime_call_shared_*` fixtures | An [unconfirmed guard trace](../../bug-reports.md#a-choice-guard-may-read-a-copied-field-after-the-right-hand-call) suggests one constructor path reads a copy late. Settle it before dispatch or `when` guards reuse capture. |
| Repeated `is` loops | Delivered. `custom_type_pattern_hosts` covers optional and variant captures with side-effecting producers and `continue` | Direct `break`, return, propagation and last-use controls remain in [Before activating Channels](#before-activating-channels). |
| `when` grammar and deferral | Delivered. The `channel_*_capability` fixtures pin syntax and diagnostics, not a published arm representation | None before F. |
| Success and error effects per callable | Delivered for allocation. `TypedCallAllocationFacts` has a lane for each exit, with whole-family replacement and occurrence bounds | B extends these facts with lifetime effects, detached results and complete cardinality. F adds send history. |
| Suspension summary | Delivered for external contracts and reachable calls, including imports | F adds channel waits, host waits and implicit joins. Dispatch alone isn't a suspension. |
| Use facts for each execution edge | Partial. `value_facts` merges every context of one `HirValueId` | A, tracked as `BC-07`. |
| Lifetime owner, outlives and topology | Absent | B and C. |
| Real lifecycle roots | Absent from the compiler. The builder knows its entries | C1. |
| Validated memory plan in `check` and build | Absent | D. |
| Retained callbacks | Deferred with a diagnostic | E. |
| Independent evidence | The reference solver has a known [shared-alias gap](./production-borrow-checker.md) (`BR-01`). Replay is inconclusive for `BR-06` and `BR-08` | Reviewed coverage under A before reliance. Neither solver models tasks. |

**Verdict** A is approved and can start when validation is available. Channels can't start: B–E have no
implementation. `BC-06` performance follow-ups and Boracle research stay separate and don't block A.

### Early and late split

| Concern | Before Channels (A–E) | With Channels (F) | After Channels (G–K) |
| --- | --- | --- | --- |
| Access and last use | Facts per operation, exit and edge | Task, wait and commit events | Final-iteration precision that only saves memory |
| Effects | Retained paths, detachment, cardinality and kills per exit | Send commitment per input and exit | Collection `clear()` and further frontiers |
| Topology | Local and linked proof with actual roots | Task, queue, registration and frame owners | Declared regions and their cycles |
| Plan | One mandatory planner. HostGC on JavaScript and activation regions on experimental HTML-Wasm | Logical release and suspension-live storage requirements | Affine, inferred and declared regions in general, REC, splitting and coalescing |
| Artefact guarantee | Live bytes return to baseline when a region closes in the Wasm subset | Compiled HTML-JS traces and authored Wasm resumption fixtures | Collector-free verification |

A missing mandatory fact holds the cutover in every slice, including G's hard region rules. Authored topology
which can't be proved gets a diagnostic. Only missing optional precision keeps storage longer without rejecting
source.

### Facts handed to Channels

| Fact | Producer | Rule Channels may rely on |
| --- | --- | --- |
| Exit identity | A, B | Effects are keyed by reachable success or error exit. F adds send history to the same keys, not a second summary. |
| Independent graph | B, C | Every family reachable from the message has no surviving outside alias, no projection root and no declared owner. Internal sharing is allowed. |
| Owner chain | C | A child invocation ends inside its parent through the join. Widening follows that chain and never crosses siblings. |
| Message owner | C rules, F proof | A graph's lifetime owner is fixed before the send and outlives every holder, including a queue which outlives the sending child. The send moves cleanup responsibility only. C supplies the outlives check. F must run it against the actual task and queue lifetimes. |
| Borrow across suspension | A, C | A task-local loan survives a wait if its owner does and neither its own task nor another reachable task can make a conflicting access. |
| Logical release | D | Each release happens once and is observable even when HostGC does no work. |
| Teardown | C, D | Every activation has a complete exit set, including cancellation once F adds that edge. |

F validates these owners. Each obligation has one holder at a time and moves only where shown.

| Obligation | Holder | Moves or ends |
| --- | --- | --- |
| Child graph argument | Dispatching invocation | Moves to the child when dispatch commits. A preparation failure moves nothing into a child and disposes of fresh temporaries once. Commits made by earlier operands stand. |
| Endpoint lease | Invocation granted the endpoint | Dispatch gives the child its own lease and leaves the caller's in place. Each ends at explicit close or source-scope exit, never at last use. |
| Pending send | Sending invocation | Moves to the queue or receiver at commit. Loss, failure or cancellation before commit leaves it with the sender. |
| Queued message | Channel, bounded by the invocation that constructed the channel | Moves to the receiver. Closing the last reader or teardown releases it. |
| Received message | Receiving invocation | Follows ordinary ownership, including in a selected arm. |
| Staged return | Returning invocation | Moves to the caller after a successful join. Failure or cancellation discards it. |
| Host registration | Registering invocation or builder lifecycle | Withdrawn once on completion, cancellation or teardown. A late event finds a stale token. |

Reuse of a sent graph is decided at each caller exit. If any path to that exit can have committed, the caller
can't reuse the graph there. An unreachable exit imposes nothing. A trapped or cancelled path is never treated
as an uncommitted return.

F doesn't inherit a permission from any of these: endpoint aliases, one endpoint granted to two formals,
scoped loans to a child, shared mutable access between tasks and independent transfer of declared storage all
stay rejected or deferred.

### Experimental Wasm slice

Nye accepted the temporary limit below, so waiting for reuse inside an activation doesn't trigger D4's stop
condition. Keeping the advertised subset working needs no general lowering. Stop and return to Nye if this slice
can't meet its safety, cleanup or compatibility duties within that limit.

Its heap values are text buffers, finished and converted text, the entry fragment vector and its backing, empty
`[String]` values and callback environments. `backend_feature_validation.rs` rejects mutable parameters,
place-backed mutable aliases, aggregates, `Error`, projected assignment and linked or generated calls. A callee
therefore can't store a new reference in its caller's storage. New storage leaves a function only in its result.

- Give each activation of a function one inferred region if no result type holds a heap handle. Record the heap
  top on entry and restore it on every return edge after computing the scalar results.
- A function whose result holds a heap handle opens no region. Its storage belongs to the nearest enclosing
  activation that has one. Temporary text lives longer there, which the starting policy allows.
- Only source activations open regions. Runtime helpers that grow a buffer or vector allocate for the object
  passed to them and never reset the heap.
- The entry invocation is the outermost region. `moth_release` on the fragment vector closes it once, after a
  normal mount or a mount failure. The assertion import decodes its text and releases nothing, because the
  failure invalidates the instance.
- The planner emits these placements and exits. The backend never infers them from a type.
- This is the first plan-driven Wasm slice. Remove `insert_advisory_drops`, `DropIfOwned`, `RetainHandle` and
  the no-op release bodies in the same change. No other production code reads the advisory sites. Remove them
  too and move useful test coverage to the replacement facts.

**Accepted temporary limit** Storage isn't reused inside a running activation. A loop that replaces a text
accumulator, as in `callback_scalar_captures_runtime`, keeps every old value until its region closes. That may be
a caller's region, because a function returning text opens none. Nothing is freed today, so the same allocations
never retain more than they do now, but one long loop can still exhaust memory. Nested scalar calls do reuse
their own storage. H must add reuse within an activation and remove this limit. No Wasm output can claim
collector-free support while it remains.

Test a text result that aliases a parameter, a push that grows local text, nested callbacks, early returns and
recursion. The heap top must return to its starting value whenever a region closes. A call returning fresh text
must not reset it, and the entry region closes at host release. Page count must stop growing across repeated
calls to a scalar function that allocates internally. Record peak bytes for the accumulator loop as a known
limit. A push through a result aliasing shared input must fail Stage 6.

If a later change admits stores into caller storage before H, this slice is no longer sound. Keep that feature
gated or return the sequencing to Nye. Callback fields from E are aggregates, so HTML-Wasm continues to reject
them.

### Gates

| Gate | Evidence | Owner |
| --- | --- | --- |
| Brief | Passed. Independently reviewed, then accepted by Nye with the temporary Wasm limit | Nye |
| A | A1 and A2 before B. A3 before C2. Independent review of coverage. Admission record for any Boracle comparison used | Checker owner |
| B | Direct, imported, recursive and generated twins agree. Store-then-fail and fail-before-store differ | Compiler |
| C | Game and server graphs below, accepted and rejected. Check, debug and release publish equal requirements | Compiler |
| D | Check and build plan digests match. Negative plan rows fail. The Wasm slice returns to baseline | Compiler and builder |
| Foundation | Architecture, correctness and integration review, `just validate-full` and unresolved evidence listed | Nye |
| E | Independent safety review and the pre-Channels checks | Nye |

### Decisions outside this brief

Channels Phase 0 still owns yield points and fairness, host ingress bounds and overflow, continuation frames and
public timer, event and request names. None changes A–E.

## Verified foundation state

Unless otherwise qualified, frontend paths start at `src/compiler_frontend/`. Short backend and builder paths
continue from the directory named in their row. These are source and fixture observations, not execution
results. Recheck them at activation.

| Boundary | Delivered evidence | Consequence |
| --- | --- | --- |
| Syntax and HIR | `src/compiler_frontend/style_directives/source.rs` parses statement attachment. `ast/statements/body_dispatch.rs` reports `DeclaredRegion` after checking the head. `ast/statements/channels.rs` has the Channels deferral. `hir/regions.rs::HirRegion` holds a lexical ID and parent. `hir/statements.rs::HirWriteTarget` distinguishes definition and update. `hir/terminators.rs` carries native continuations. | Keep the coordinated grammar, dense places, ordered results and separate failure edges. A lexical parent proves neither hard membership nor allocation lifetime. |
| Production checker | Under `src/compiler_frontend/`, `module_compilation/service.rs` seeds summaries and runs generated convergence. `module_compilation/stages.rs::check_borrows` invokes `check_hir_borrows`. `analysis/borrow_checker/types.rs::BorrowAnalysis` has statement, terminator and merged value facts, `OptionalTransferStatus` and block-indexed advisory sites. | Mandatory Alpha checking includes the accepted BC-06 B2 typed allocation work. Neither the debug snapshots nor unioned value rows certify edge-specific cleanup. |
| Call contracts | `public_call_summary.rs` uses `FunctionReturnAliasSummary::{Pending, Known}`, result slots and field/payload/element/map-key selectors. `public_call_summary/typed.rs::TypedCallAllocationFacts` has ports, success/error lanes, may-retain and permissions. Parameter rows currently carry access and mutation. `PublicCallSummary` also carries failure, trap, fast and suspension facts. | Older descriptions of a single Fresh/AliasParams/Unknown result or a parameter MayConsume field are stale. Typed postconditions are useful inputs. They do not certify full lifetime, detachment, cardinality, domain kills or mandatory send history. |
| Publication | `module_compilation/generated/convergence.rs` settles allocation and failure dependencies, installs private lanes and checks effects. `public_interface/local_finalization.rs` joins summaries to declarations. `module_compilation/artefact.rs::ModuleExecutable` pairs HIR, types, resources, borrow report, numeric proofs and paths. `module_compilation/generated/artefacts.rs::GeneratedFunctionSidecar` holds a Module, stable identity and declaring source owner. | Publish the new local facts in the same successful transaction. No completed local/link topology service or `ValidatedMemoryPlan` is present. |
| Builtins and JS | `builtins/mod.rs::CollectionBuiltinOp` has distinct growable/fixed push, internal append, get, set, remove, length and byte-encoding operations. `builtins/maps.rs` includes clear. `src/backends/js/value_use.rs::collect_text_storage` propagates cell needs using HIR and call facts. `runtime/bindings.rs` and `runtime/cloning.rs` preserve sharing and memoised graph copy. | Fixed/growable clear is undelivered. Preserve JS value behaviour while moving physical choices to the planner. Host GC supplies storage only. |
| Entry and target | `src/build_system/build.rs` assembles entry and package reachability. `src/projects/check.rs` selects site checks or facade validation. `src/projects/html_project/html_project_builder.rs` calls feature, external and linked-target checks on the build path. `js_path.rs` and `wasm/artifacts.rs` supply borrow facts. | Check and build need the same applicable link, target and plan services. No plan can be inferred from a successful site check. |
| Experimental Wasm | `src/backends/wasm/runtime/memory.rs` supplies scalar layout and a page/static/heap-base `WasmMemoryPlan`. `hir_to_lir/ownership.rs::insert_advisory_drops` emits block-local `DropIfOwned`. `emit/helpers.rs` bumps the heap and returns from Release/DropIfOwned without freeing. `emit/instructions.rs` emits nothing for RetainHandle and aligns closure environments after allocation. `emit/functions.rs` uses a dispatcher. | Real allocations exist. There is no general reclaiming allocator or collector-free guarantee. A scalar execution, an exported release name or a valid binary proves none of these. |
| Host | `src/builder/host_conversion.rs` and `host_requirements.rs` project restricted signatures and requirements. `compiled_project.rs::BuildContext::compile_wasm` returns UnsupportedCapability. Host requirements derive from selected facade roots, but the projection is not wired to a native emitter. Lappet has [fixture-level adapter work](../../../crates/lappet/docs/host-abi.md). | A descriptor or authored Wasm fixture does not establish compiler-emitted native interoperability. |

The current [support matrix](../../docs/progress/@entry.moth) records HTML-JS as the Alpha path. Experimental
HTML-Wasm includes selected scalars, compact text operations, empty `[String]` via VecNew and read-only,
same-module `must NOT_FAIL` or Never callbacks. It gates fallible Invoke, mutable parameters and local aliases,
generated calls, general collections, maps, Error, Dec, ordinary foreign calls and aggregate operations.
Registered scalar projections do not imply those capabilities.

## Agreed boundaries

- Access is shared by default. `~` requests exclusive access. An existing place passed to a mutable parameter or
  used as a mutable receiver needs it. A fresh ordinary mutable argument can use a hidden local. A temporary
  cannot be a mutable receiver. A mutable alias such as `writer ~= original` writes through. Preserve whole
  mutable reservation at the written argument and activation at dispatch, projected exclusivity from capture,
  readonly guards and success-only mutable capture. Distinct fields can still share a referent. Re-entered
  definitions retire old dynamic bindings.
- `copy` requires an eligible place and duplicates reachable storage once per graph, preserving repeated
  children. A fresh outer wrapper can still retain an older child. Frozen defaults materialise independently per
  receiving occurrence. Static eligibility covers inactive alternatives too. Runtime edges cover common fields
  and the active payload only. Required const execution stays in the bounded Stage 4 interpreter with dynamic
  generational validation. No interpreter handle or generation crosses into runtime HIR.
- Separate the source binding cell, storage provenance, lifetime owner, access duration and cleanup obligation.
  Aliases can outlast names. A projection keeps its family base. The fixed lifetime owner need not carry the one
  movable affine obligation. A final read can end a conflict without freeing anything. Only a justified plan can
  discharge responsibility. Explicit close, lease release and teardown are observable even under GC.
- One stable semantic summary per callable. One local analysis per final executable. One shared topology for
  identical semantic inputs and actual roots. One physical plan per target/profile variant. Keep source, type
  and diagnostic identities alive through their last reader. No new numbered frontend stage, hidden lifetime
  type, source GC switch or tracing fallback on capable release targets.

## A. Accept the Stage 6 handoff, independently of solver choice

A changes facts, not source rules. Paths below are relative to
`src/compiler_frontend/analysis/borrow_checker/`. Finish one checkpoint before starting the next. If a source
verdict changes, find out why before updating a test.

### A1. Keep each value fact with its use

`ValueFactBuffer::finish_use` already completes one statement or terminator at a time. `merge_value_facts` then
unions every use of a `HirValueId` across blocks and functions. Move the completed rows into the
`StatementBorrowFact` or `TerminatorBorrowFact` for that site. The existing `HirNodeId` or `BlockId` is the key,
so this needs no new ID or map.

- [x] Let `finish_use` return the completed rows sorted by `HirValueId`. Attach them in `transfer.rs`. A
      terminator's rows are complete only after its aggregate operands run, which is after its fact is created.
- [x] Delete `BorrowAnalysis::value_facts`, `merge_value_facts`, `final_value_facts_by_block`,
      `drain_serialized` and the buffer's completed-use state. Replace all of a block's site facts on each visit,
      including sites a later visit no longer reaches. Keep one scratch buffer and bound the capacity it retains.
- [x] In `merge_entry_facts`, merge rows only when both entry alternatives executed the site. Keep the current
      loss of `Transfer` when one of them lacks the row. A site executed by one alternative keeps its own rows.
- [x] Give both production readers the site they already visit. `metadata.rs` passes the call or map operation.
      `src/backends/js/value_use.rs::return_slots` passes the returning block. In `metadata.rs` a missing row
      stays an internal error, even if another site has that value. The JS reader silently accepts one today. Check
      whether a return can lack a row before making that an error too.
- [x] Update the counts in `engine.rs` and `module_compilation/service.rs`. Compare site rows in the existing
      cold, refreshed, generated and package equality tests.

One value used twice by the same operation keeps one row, because both occurrences see the same input state.
Argument position still comes from HIR. A2 must stop repeated operands from both claiming a transfer.

A site fact shows that the checker validated an operation, not that the operation runs. The checker still
validates code after a call inferred not to return.

This can remove a false parameter write from a published summary when a shared row gained roots at another site.
It can also remove an unneeded JS text cell. Explain each such difference with a paired fixture. Neither may
remove a real write or cell.

| Existing test | Required result |
| --- | --- |
| `earlier_nonconsuming_read_of_a_shared_row_downgrades_later_transfer` | The read reports no transfer attempt. The later `set` reports `Transfer`. |
| `retained_result_and_transfer_calls_share_one_actual_row_in_either_statement_order` | `retain` always borrows. `inspect` borrows when it runs first. When it runs last it can transfer only if `retained` no longer observes the value. |
| `sibling_root_and_transfer_calls_share_one_actual_row_in_both_argument_positions` | `pair` borrows its repeated input. `inspect` follows its own later uses. |
| `retained_result_and_transfer_observations_merge_across_final_cfg_contexts` | Each branch keeps its own result in either successor order. |
| `actual_cfg_transfer_and_ordinary_definition_merge_conservatively` | The call and the definition report separately. |
| `shared_expression_row_merges_branch_roots_in_either_successor_order` | A read after the join still contains both roots. |
| `alternative_without_transfer_proof_declines_transfer` | Unchanged at a site both alternatives executed. Add a site only one executed. |
| Both `value_fact_buffer_tests` | Replace them with one use that merges evidence and two uses that stay separate. |

Rename tests whose names describe the old merge. Add one row shared by two functions, and one read before and
after a loop's back edge.

Accepted on 1 January 2027 after two independent reviews. Every checkpoint command passed on the accepted tree.
Feature Clippy and the CLI's Boracle Clippy ran on macOS. Boracle Clippy for `moth`, the full unit suite,
integration and docs ran in [hosted Linux run 53130015819](https://github.com/nyejames/moth/actions/runs/53130015819).
Borrow counters, generated docs and integration verdicts matched the baseline.

### A2. Pin access and transfer at each use

- [x] Settle the false transfers. Assigned values and literal children were checked only for later uses of the
      source binding. Every transfer now goes through `conflicts.rs::is_exclusive_for_transfer`, the call
      check's exclusivity rule, which also covers storage owners and loans held by lookup or callback results.
      Gate A's review found more, because the rule followed only what each side could edit. A transfer now
      counts everything that either side can read. Parts of one value can share storage, so a part never
      transfers without its whole, and a whole doesn't transfer while a part taken out of it can still be read.
      Parts that were built as separate values are the proof that allows a transfer. A call result with no proof
      of what else holds it never transfers. Nothing in production reads `Transfer` today. Native `push` takes a
      shared borrow, so it never attempts a transfer. A parameter's value counts as whole inside
      the function. It also needs the caller to have handed it over, and a caller never hands over a part.
      Nye accepted this at `053569a40` with one recorded gap.
      [Hosted run 53279769689](https://github.com/nyejames/moth/actions/runs/53279769689) passed on Linux and
      macOS, and Windows had only its 14 known failures. Its
      [control](https://github.com/nyejames/moth/actions/runs/53283820537) failed 12 of the 13 predicted tests.
- [ ] Prove the rule for call results with no proof of what else holds them. The 13th control test passed because
      a hidden call temporary declines that transfer by itself.
      `a_stored_callback_result_borrows_after_its_temporary_is_gone` is meant to isolate the rule. It must pass, and
      must fail when only the `is_unproven_result` check in `graph.rs` is removed.
- [x] Use these controls. Each `Borrow` below is required.

| Control | Required result |
| --- | --- |
| Bind `other` to `text`, build `[text]`, then read `other` | `Borrow` |
| Build `[text, text]` with no later use, with distinct loads | No more than one `Transfer` |
| The same collection with one repeated row | `Borrow` |
| Assign the result of a value-producing `if` that returns `text` to a new mutable binding, then read `other` | `Borrow` |
| Assign `text` directly to a new mutable binding, then read `other` | Existing source rejection, unchanged |
| Bind fresh text to a local, then build `[text]` with no alias or later use | `Transfer` |

- [x] Give B evidence of which operations run and which outcomes this call can reach. For the executed part of a
      block, reuse the walk in `metadata.rs` that stops at a call which can't return. That walk asks only what the
      callee can ever do. For each call also publish the reachable outcomes already found by matching its actual
      arguments, in `transfer/access/call.rs` and the edge checks in `engine.rs`. B can't publish retention or a
      commit for an outcome this call can't reach. `RuledOutOutcomes` on each statement and terminator fact
      carries this. It covers calls only, and where paths join it doesn't say which path each outcome came from.
- [x] Pin both parts. In `convergence_tests.rs` the push after a non-returning call has a site fact but
      publishes no write. In `return_alias/tests/support.rs` the `same` and `disjoint` calls reach different
      outcomes of one guarded callee.
- [x] Require resolved places, overlap, origin and projection evidence, cell versus referent, validated
      shared/exclusive liveness, ordered accesses, mutation and external effects, preliminary result aliases,
      path-sensitive future use, optional transfer candidates, temporary-borrow protection, capable-source death
      and path/epoch evidence for coexistence. Query these at semantic sites. Lifetime analysis owns actual
      edges, owners and frontiers. Preserve source spans for conflicts.
      Record which existing test covers each item. Add only the missing ones. Source death and coexistence are
      pinned only where they change transfer advice. C2 and C3 own the general proofs.
- [x] Pin both immutable and mutable final-use calls, argument capture before later side effects, stores,
      returns, disjoint siblings, repeated child aliases, guarded captures, success/error paths and loop exits.
      A call using an input that is read again stays borrowed. A final call in only one branch can transfer
      there. A merged uncertain call borrows. Never issues its effects and has no successor or result. Zero-trip
      loops clean up at the real exit. Known finite final iterations may optimise without re-evaluating the
      header. A conditional loop with unknown finality keeps storage. No synthetic exit for divergence. The tests
      pin transfer advice, not cleanup. Nothing optimises a known final iteration yet.
- [x] Test direct, forwarded, imported and recursive calls in `borrow_checker_optional_transfer_tests.rs` and
      specialised calls in the generated convergence tests. Pair each `Transfer` with the smallest `Borrow`. The
      guarded capture, storage owner and `if` cases have only the `Borrow` side.

### A3. Record what ends on each edge

- [ ] Key an edge by its source block and successor position, not its target. Two match arms can share a target.
      Cover jump, both `if` sides, invoke success and failure, every match arm, `break` and `continue`. Return,
      error return, Never, assertion and runtime failure are exits with no successor.
- [ ] Record which bindings are no longer used after the edge, which storage a surviving alias can still reach
      and which locals the edge defines. A binding going out of use never ends its storage while another observer
      remains.
- [ ] Capture this while `engine.rs` crosses the edge, before states join at the successor. Invoke retires both
      old result sets before it installs the selected one. Jump retires old destinations after reading its
      sources. The final state alone can't show that the same local held an earlier value. Test a repeated invoke
      whose old result survives through another alias, and a jump which swaps two locals.
- [ ] Cover a zero-trip loop, a back edge, nested `break`, an invoke whose error side skips its result, two match
      arms with one target and a branch where only one side uses the value again. Static edges don't distinguish
      loop iterations. C owns that proof.
- [ ] Land the edge fact with C2, its first production reader. The fact types are private to the crate, so
      landing it sooner would need a dead-code exception. B doesn't use it. Keep advisory drop sites unchanged
      until D4 removes them.

### A4. Close the gate

- [ ] Block B's production cutover until A1 and A2 pass. Block C2 until A3 passes. Missing optional
      evidence keeps a borrow or wider proven interval. Missing proof of legal source access or lifetime requires
      a typed diagnostic. Missing compiler metadata follows the failure contract below.

### Validation order for A

Source and test design can continue without the native validation slot. Run nothing below until it is assigned.
Then run one Cargo command at a time.

1. **Documentation candidate** `cargo run --quiet -p moth-cli --bin moth -- check docs --terse`, then
   `cargo run --quiet -p moth-cli --bin moth -- build docs --release`. Inspect changed routes, links, tables,
   examples and generated output. The branch gate doesn't replace `just validate-full` before `main`.
2. **Baseline before editing Rust** `cargo test -p moth --lib borrow_checker -- --format terse`. Then run
   `cargo run --quiet -p moth-cli --features detailed_timers,benchmark_counters --bin moth -- check` on
   `benchmarks/adversarial/collection-map-borrow-churn.moth` and `benchmarks/borrow-stress.moth`. Save borrow
   time with counters off. Repeat with `MOTH_COUNTERS=summary` and save `borrow_value_fact_count`. Keep the
   generated docs site from step 1 as the HTML-JS baseline. Record all of this in working notes.
3. **A1 while editing** `cargo test -p moth --lib value_fact -- --format terse`, then the borrow-checker filter,
   `cargo test -p moth --lib convergence -- --format terse`,
   `cargo test -p moth --lib package_materialisation -- --format terse` and
   `cargo test -p moth --lib value_use -- --format terse`.
4. **A1 checkpoint** `just clippy`, `just clippy-features` and `just ci-gate-integration`. Compile Boracle's use
   of these types with `cargo clippy -p moth --all-targets --features boracle` and
   `cargo clippy -p moth-cli --all-targets --features boracle`. These run no research. Repeat step 2's
   measurements and docs build with the same settings, then compare them. Row counts rise where one value has
   several sites. Investigate any other increase, slower checking or changed JS before continuing.
5. **A2** Run the controls alone against the A1 tree first, to record whether the false transfers are real. Fix
   them, then run the borrow-checker filter and `just ci-gate-integration`.
6. **A3** Run the filters `borrow_checker_jump_tests`, `borrow_checker_loop_tests`,
   `borrow_checker_never_call_tests` and `borrow_checker_fact_tests`, then the borrow-checker filter. Check that
   each selects tests.
7. **Gate A** `just validate` and an independent safety review. `just validate-full` is required before landing.

### Parallel evidence contract

Use existing findings to design production regressions now. Pair a direct operation with a forwarding helper
and compare access permissions, committed effects and the failing operand on each exit. Reuse reduced
counterexamples as inputs. Establish expected results from the language and memory contracts. Keep unresolved
verdict differences with the checker owner and block reliance on the disputed case.

Run the [reference](../../developer-docs/memory-management/boracle/boracle-reference-solver.mtf) and
[operational](../../developer-docs/memory-management/boracle/boracle-operational-oracle.mtf) lanes only when
separately commissioned. `analysis/borrow_checker/mod.rs` gates Boracle by feature and problem/last-use code by
feature or tests. `module_compilation/service.rs` has a distinct source service. For the Boracle request it
collects link facts, freezes the expression store and returns HIR before `seed_call_summaries`, generated
materialisation, convergence, private-lane installation and Alpha acceptance. Verify that the compared
operations and edges match. A missing final lane is a comparison gap.

| Evidence | Admission rule |
| --- | --- |
| Input | Pin source, semantic inputs, target-independent HIR revision, normalised BorrowProblem and mapping back to authored sites. Check definitions, assignments, evaluation order, places, static identities versus generations, call contracts, branch/jump arguments, return slots, error-only definitions, Never and scope exits. Explain any producer difference before comparing verdicts. |
| Outputs | Record production acceptance or typed rejection and required facts separately. Record reference conflicts, origins, overlap, loan/liveness and last-use witnesses, named experiments separately and bounded oracle outcome with bounds, trace and replay. The differential runner compares Boracle variants against the oracle. It does not establish a production verdict. |
| Readiness | Replay accepted and rejected real-source pairs, fixed-seed generated cases and reduced counterexamples. Classify extraction defects, unsupported shapes, disagreement, exhausted bounds and semantic questions. Preserve classifications during reduction. An opaque call store or inconclusive cycle is no safety evidence. A bounded safe run cannot certify unbounded execution. Keep the operational executor independent of static answers. Resolve safety disagreements and require reviewed independent coverage of unsupported required cases before reliance. |
| Channels addition | Only when separately commissioned, agree the normalised event contract. Then extend extraction from delivered HIR and define bounded concrete scheduling traces before extending the operational executor. Distinguish dynamic task, channel, wait and iteration occurrences, registration, prepare/commit/loss, cancellation, release and join. F still requires new positive and negative production source evidence before runtime activation. The oracle does not execute these events today. Bounded traces cannot prove general deadlock freedom. |

Use `analysis/borrow_checker/boracle/tests/differential.rs` as a calibration check. Its shared-alias definition
write-through pins `StaticAcceptedRuntimeConflict` for the reference lane. Establish production behaviour
separately. The operational replay record shows why input review matters. An omitted scalar cell retarget once
appeared safe and now returns `Inconclusive(OpaqueCallStores)`. Historical replay of an immutable aggregate
parameter also looked safe despite a forbidden mutation. Check permissions and the intended conflict site before
counting even agreement as evidence. Never feed production verdicts into the normalised problem.

The accepted BC-06 B2 checkpoint leaves generated-relay targets unmet and ordered width-12/16 work deferred.
Preserve existing limits and disagreements. Request an explicit owner decision for any unmet gate. No algorithm
replacement, experiment promotion, runtime dependency or production integration is implied. Neither solver
certifies topology, counters or generated cleanup.

## B. Produce local lifetime and retention facts

Proposed location for the new lifetime analysis is a focused `src/compiler_frontend/analysis/lifetime/` owner
called by `module_compilation/service.rs` inside the existing base/generated transaction. Names here describe
contracts for review. Add each type with its first consumer.

- [ ] **B1** Build local families and retention domains from validated HIR plus A and the paired types and
      registry. Include hidden temporaries, frozen materialisations, forwarded calls, closure environments,
      return destinations, collections and maps. Record direct semantic edges, exits, source witnesses and
      escape constraints. Give each projection the correct parent. Test two equal allocations versus two
      references to one allocation and a result retaining a local's child.
- [ ] **B2** Represent a retention effect by operation, outcome, affected domain, removed and created direct
      paths, cardinality (none, one, fixed N, runtime-many), kill strength, detached output and required
      outlives relations. Distinguish a successful semantic commit from operand effects and earlier commits. Use
      the existing builtin identities and `builtins/member_rules.rs`. Compose through ordinary wrappers
      regardless of name.

| Operation | Successful effect | Failure or control |
| --- | --- | --- |
| Read, length, contains, get | Temporary access only. A live lookup protects storage. | Missing lookup has no returned live element. No count change for either read. |
| Growable push, proven append, fixed push | Add the stored value's edges once. Growth moves backing storage without duplicating obligations. | Fixed capacity failure keeps old contents. Growable push has no recoverable capacity failure. |
| Set or whole replacement | Evaluate RHS first. Replace old and new edges in one commit. Map replacement retains the stored key. Possible insertion protects the incoming key and value. | Invalid index or failed insertion commits no new edges. No retention of a failed incoming key. Earlier successful subexpressions stand. |
| Remove | Detach the existing stored value. End any stored key edge. Preserve result aliasing and other holders. | No edge loss on failure. A lookup key stays borrowed. A detachment neither extracts declared storage nor separates an interior field. |
| Clear, final destruction or complete overwrite | Kill that domain's old contents. A wrapper earns this fact only on proven exits. | A partial loop, a single set/remove or a method merely named clear supplies no whole-domain proof. |

- [ ] **B3** Compose through `public_call_summary.rs`, `public_call_summary/typed/`,
      `module_compilation/generated/convergence.rs`, `module_compilation/generated/artefacts.rs` and `public_interface/`. Reuse
      paths, native slot positions and guards. For each reachable success/error exit publish fresh root,
      parameter/receiver or projection alias, detached stored value, other-result alias or independent graph as
      applicable, plus retained paths, cardinality, kills, enabling effects, external constraints and outlives
      requirements. Preserve divergence effects without creating a result. Two success slots can share one
      family. No concrete frontiers, local IDs, layout choices or REC flags cross modules.
- [ ] **B4** Specify and test a finite widening order before recursion. Accumulate possible origins and effects,
      weaken guarantees across alternative returning paths, distinguish unreachable from unknown and keep
      pending seeds private. A may-store never proves overwrite. Reject narrowing or malformed summaries. Keep
      the small common summary and its layout assertions under review. Measure the cost of sparse additional
      payloads on ordinary calls. Recompute affected facts after lane installation or handler pruning, retain
      the unchanged fast path and freeze only after convergence. Keep topology-relevant uncertainty out of
      completed public summaries. Diagnose an unprovable authored relationship at its origin. Never misreport a
      missing producer as a user error.
- [ ] **Exit** Compare direct, imported, re-exported, recursive and generated twins, including a callee which
      stores then fails and another which fails before storage. Change only a retained result to force interface
      invalidation. A body-only edit preserving public effects should keep semantic consumers reusable but
      refresh affected link/plan work. Assert stable order under provider permutation and no partial sidecar
      publication on error.

### A trace to carry from B through K

Start with `tests/cases/fixed_collection_push_overflow_catch`. Its HTML expectation keeps length 1 and first
value 1 after a failed second push. That scalar control cannot expose lost graph ownership. Extend with a
one-slot collection of copyable graphs and independently observable inputs.

1. Bind the first graph, fill the slot and offer a second graph through a wrapper. On overflow read the
   second graph in the caller's handler. A sees a future use on failure and keeps the ordinary argument
   borrowed. B reports no committed insertion on that edge. Require unchanged first value and intact second.
2. Run with space available. The success edge creates the second graph's stored obligations exactly once.
   Have the wrapper fail after that store. The caller's error path must observe the new entry. Check the
   same exit effects through a generated wrapper and a package import.
3. Remove the handler read and all other later uses. Transfer is now a candidate. Force both eligible
   transfer and conservative-borrow plans in planner tests. On overflow only the transferred path discharges
   the incoming obligation there. On success the storage plan accounts for it. Require equal source results
   and exactly one eventual cleanup on both paths. Static bounded cardinality alone never forces REC.

## C. Validate local and linked topology

- [ ] **C1** Check local contradictions in every required runtime body before publication, including dormant
      work. Retain unresolved caller constraints as explicit quantified effects. Have a compiler service
      instantiate these against `hir/reachability.rs` link facts, exact entry, package, generated and tooling
      roots and real builder lifecycle inputs via `src/build_system/build.rs`. No provider body reopening. Give
      each family one owner from the narrowest legal interval. Widen only to the nearest existing ancestor on
      one ordered chain. For each stored edge require the target to live at least as long as the retaining
      storage. Reject lateral promotion, invented roots and unowned escapes.
- [ ] **C2** Check direct self-edges and strongly connected components against reachable committed states.
      Remove and add atomically. Mutually exclusive arms or distinct epochs can exclude coexistence. A union of
      old and new edges alone cannot establish an actual cycle. Reject proven illegal cycles separately from
      inability to exclude coexistence. Allow a real cycle only wholly inside one declared region when G is
      available. Exercise both orders of a replacement that reverses an edge, real simultaneous edges and failed
      replacement preserving the old graph.
- [ ] **C3** Complete path-specific intervals, frontiers and repeated population epochs. Require every relevant
      incoming edge gone, no usable local or projection, no capable source for recreation, no retaining host or
      lifecycle and no surviving aggregate able to retain again. If optional proof fails retain through the
      proven owner. A live get may already prohibit mutation in A. Use a separate independent surviving holder
      to test a *legal* clear with delayed reclamation.
- [ ] **C4** Publish immutable backend-neutral requirements with families, owners, edges, multiplicities,
      domains, intervals, frontiers, epochs, complete exit obligations, transfer candidates, destination
      constraints, potential REC eligibility and lifecycle/external requirements. No physical transition or
      arena in these facts. Assert identical requirements before partition in check, debug and release. Builders
      supply roots and store validated outputs.

### Two lifecycle checks

These are test graphs, not new builder APIs. Start with call-bounded callbacks and concrete types. Repeat with
retained handlers only in E.

| Scenario | Legal execution and teardown | Nearest rejection |
| --- | --- | --- |
| Game | A game-owned `Rules` holds shared text. Two `Panel` owners under that game read it through a synchronous callback. Lend mutable frame state only per invocation. Replace one panel after its last result view dies. The other still sees the original rules. Retire callbacks and their outgoing edges before ending the game. | Retain frame state in a panel, replace a backing panel while a result view is live or share a panel-local child across independently ending siblings without a common owner. |
| Server | A service-owned `Config` serves two independent `Request` roots. A call-bounded formatter reads configuration and request text. Copy an eligible result into the response destination before teardown. After a failed request retire its registrations and state. A subsequent request sees configuration alone. | Cache a view into request one in service state or hand it to request two. A host context cannot be the common owner. Repeat with an independent copy as control. |

## D. Make the conservative plan mandatory

- [ ] **D1** Share the build/check validation route. After C obtain build-owned deterministic assignment and
      compiler target and cross-edge validation using `src/backends/backend_feature_validation.rs` and existing
      external checks. Preserve specific callee diagnostics. Include supported facade-only, synthetic
      single-file, linked, generated and selected SDK roots. A tooling request with no physical variant still
      validates its required semantics. Never skip a selected variant because no output will be written.
- [ ] **D2** Proposed compiler service `plan_memory` accepts validated topology, requirements, the validated
      candidate, profile and capabilities. It returns a `ValidatedMemoryPlan` or typed infrastructure failure. Keep the owner outside
      builders and lowerers. Start with identity refinement and no coalescing. Require complete coverage for the
      supported subset at each cutover. Include one plan per reachable family, layout and base recovery, hidden
      destination, per-edge affine, retention, cleanup and destruction operations, logical exits and teardown
      even where physical work erases. Validate against the
      [full publication invariants](../../developer-docs/memory-management/runtime-and-backend-lowering/runtime-and-backend-lowering.mtf)
      before handing out any plan.
- [ ] **D3** For HTML-JS use HostGC where appropriate. Debug may also use a supported collector. Every profile
      runs the same mandatory checks. Move the cell/value decisions that affect sharing into plan facts, reusing
      the existing text propagation rules. Leave binding emission, memoised cloning and syntax in JS. Replace
      optional borrow-based storage discovery at every real JS entry and linked-module call. Check text passed
      through a map, an alias and an imported result, fresh materialisation, `tag` as user data and safe special
      keys. No finaliser determines observable close.
- [ ] **D4** Validate the current experimental Wasm subset too. For supported storage require explicit
      placement, real lifetime bounds and cleanup coverage, including returned text read by the host, vector
      backing and callback environments. Use the same planner. Before Channels deliver only the
      [frozen slice](#experimental-wasm-slice), including its removal of the advisory drop path. If it proves
      insufficient, stop and return sequencing to Nye. General machinery
      stays in H–I and a collector-free claim waits for K. Compare repeated allocation, host extraction and
      live bytes before and after teardown against the activation baseline. A bump pointer alone cannot
      discharge storage.
      Exercise the host reader in `src/projects/html_project/wasm/js_bootstrap.rs`. It
      reads fragment children through `moth_vec_get` and releases the vector even on mount failure. With real
      cleanup, prove that decoded text survives and each child obligation ends once. Extend the existing
      missing-mount scenario in `src/projects/html_project/wasm/tests/js_bootstrap_tests.rs` with repeated
      children and pair the stub trace with actual emitted bytes. Also test standalone host string consumption
      separately from vector element reads. Unsupported reachable features keep their existing target
      diagnostics. No downgrade of valid source because planning failed.
- [ ] **Exit** Build a normalised plan identity after validation, then combine it with assembly, selected
      functions, assignment, ABI/layout, capabilities, profile, backend settings and validated structural URL
      context for variant reuse. Check stops here. Compare check and build plan digests. Verify distinct
      profiles can share semantic facts but cannot accidentally reuse incompatible layouts. Reject omitted,
      duplicate, out-of-scope or stale plan rows in negative unit tests.

**Foundation gate**

Review the production suite with independent coverage from A, including any commissioned Boracle records. Require
architecture, correctness and integration review and foundation approval before E. Preserve missing or
inconclusive evidence explicitly. Repeat the review with the added callback surface before Channels.

## E. Close callback lifetimes before Channels

- [ ] Extend the existing closure type, AST capture, HIR effect and summary owners to common, payload and
      anonymous fields and legal `into this`, `into owner` and `into return` destinations. Check every
      forwarding path and everything reachable from each shared capture. Keep retained exclusive captures
      invalid. Inner callback slots remain call-bounded unless independently authorised.
- [ ] Replace whole-capture result rejection with the actual per-slot outlives proof. Accept a caller value
      returned through a temporary wrapper. Reject a nested closure hiding an expired local, including error or
      stored results. Require guarded access before mutable activation, reject independent retained field
      extraction and reject copying a type with an inactive callback field while allowing eligible data-only
      projections.
- [ ] Exercise installation, invocation twice with exact message IDs and text, replacement, post-store failure,
      outstanding result views and owner teardown. Pair absence of an optional holder with a required handler
      returning an optional result. Reject `none` for a required handler. For a rejected copy name the callback
      field's path and label its declaration when available. Repeat D4's Wasm baseline check for supported
      callbacks, because the result proof changes here. Leave unsupported operations target-gated. Require an
      independent safety and integration review before F.

### Before activating Channels

- [ ] In Stage 5 verify ordinary and fallible calls where a later argument changes a two-item holder to three.
      An earlier copy still observes two. Diagnose an overlapping live shared operand at its written site and
      accept the disjoint sibling control. Repair lost ordering in the producer. Stage 6 cannot reconstruct it.
- [ ] Run a side-effecting ordinary optional producer through the repeated statement predicate. Assert one
      evaluation per attempt, fresh capture per successful iteration, correct last use and nearest-loop control
      for continue, break, return and propagation.
- [ ] Repeat writable retention through a helper, store-before-error and independent copied siblings after
      callback changes. Review A–E together. Unproved mandatory facts block the runtime even when JS can execute
      the example.

## F. Consume and extend the proof in Channels V1

### Approved initial scope

- Start with constructor locals and scoped directional parameters. Ordinary forwarding to a helper or child
  grants that invocation its own scoped lease. A helper may close its writer and the caller may still send.
  Reject unsupported local aliases and ambiguous grants of one endpoint to two formals. Show the
  originating binding and both grant sites where applicable. Do not guess how many releases to emit.
  Returning, storing in aggregates, retaining in callbacks and sending endpoints remain forbidden.
- Dispatch initially admits scalars, scoped endpoints and proven independent whole graphs. Diagnose a scoped
  immutable cross-task loan as deferred, marking the loan and dispatch sites. Keep loans within a task valid
  across suspension where proven. Exclude cross-task mutable sharing and independent transfer of declared
  storage. For a failed graph transfer proof identify the surviving alias or unproved dependency. Suggest a
  fresh graph or an eligible copy only when that resolves the conflict.

### Evidence before dependent Channels work

The Channels owner records the following results before enabling the affected paths. The approval sets the
safety boundaries. Measurements and contract review still determine the details.

- Inventory actual eligible message shapes against delivered type and layout support. Pair each allowed shape
  with a forbidden or unsupported neighbour, including an optional payload inside a nominal wrapper versus
  a direct optional message. Keep endpoint grants separate from message transfer.
- Preserve fair atomic selection. Trace two continuously ready arms and tasks, a host turn, cancellation
  racing commitment and failure during join. Specify yield points, the fairness policy, bounded ingress and
  overflow behaviour. Review observable choices with the language and runtime owners.
- Compare explicit frames and scheduler-driven JS generators for nested calls, deep stacks, synchronous
  cost, retained bytes and cancellation teardown. Test portable resumption with authored Wasm. Record the
  versioned host protocol, encoding and target limits before adopting either implementation.

### Compatibility checks

- [ ] Use the coordinated multi-bind grammar to produce ordered reader and writer endpoints. Omitted or zero
      capacity means rendezvous. Require non-negative compile-time I32 capacity. Reject negative, runtime or
      unconverted U32 input. Reject a direct optional message and accept an eligible Custom Type wrapping it,
      keeping a present message containing none distinct from EOF.
- [ ] Dispatch evaluates once in source order and acquires child obligations only on successful preparation.
      Require zero ordinary success slots and reject a Never target. Map custom errors before dispatch. Track
      child, pending operands, queue, selected temporaries, staged return, frame, registration and wait
      identities. Validate bounded ownership at creation through receipt, withdrawal, cancellation or teardown.
      Suspension preserves task-local loans and grants no access. Carry suspension through transitive calls,
      host waits and implicit joins into `must NOT_SUSPEND`.
- [ ] Separate mandatory commitment history per input path and reachable callable exit from ordinary optional
      affine transfer. Record both sends and graphs moved into a child at dispatch. A wrapper that dispatches a
      graph then fails at join forbids caller reuse. One that fails while preparing a later argument permits it,
      unless an earlier operand already committed that graph. Propagate through aliases, packages, generated
      code and wrapper calls. Model possible histories as uncommitted, committed or both, with unreachable separate.
      Reuse requires *all* paths to this exit uncommitted. A helper which sends then fails at join forbids caller reuse on that failure. A helper which
      only catches a failed send and returns without committing permits reuse there. A mixed success blocks it.
- [ ] Commit an independent whole graph exactly once from sender to queue or receiver with the semantic lifetime
      owner fixed. Preserve internal sharing. Reject surviving outside aliases, shared mutable task access,
      escaping declared storage and detaching a projection. Scalars keep value semantics. A failed send or
      losing offer leaves the named graph usable. Dispose of unused fresh temporaries once. Capacity zero
      rendezvous and bounded FIFO share this rule. With two ready arms check one fair winner, no self-match, no
      duplicated completion and no lost wake. Visit arms in authored order, evaluating each guard then its
      enabled operands once. Preparation cannot suspend. Earlier effects persist and a selected failed send
      enters no success body. With no ready offer take an available fallback immediately, otherwise wait.
- [ ] Track scoped endpoint leases separately. Fail a later argument after an earlier endpoint capture.
      Assert no child grant, no leaked lease and a usable caller endpoint. Reject a conflicting later close
      of a staged endpoint and distinguish use after close from reading to exhaustion. Release each lease
      on explicit close or source-scope exit once, never at last use. Last writer permits draining then repeated
      absence. Last reader releases queued values and fails blocked senders with payload intact. Cancellation
      cannot undo a commit or masquerade as EOF.
- [ ] The owning invocation stages return, retires unneeded endpoints before waiting, preserves child-visible
      storage and joins even on optional early return. On escaping failure wake blocked ancestors, latch first
      observed error, cancel and join before delivery, discard staged success and publish no fragments. No
      implicit join in a plain scope or declared body. A cancelled wait withdraws exactly once. Keep a live host
      wake distinct from global deadlock. Reject stale generation tokens and guest re-entry.
- [ ] **Exit** Review independent accepted and rejected source cases for delivered task events. Require compiled
      HTML-JS traces for success, failed preparation, child failure, join, losing select and cancellation on both
      sides of commit. Hand off versioned resume identities, destinations, suspension-live storage and validated
      release facts for frames, queues, leases and registrations. Exercise authored core Wasm suspension fixtures
      with no live host borrow, ticket, guard or call context across yield. These fixtures qualify the mechanism
      only. Keep synchronous entries scheduler-free.

## G. Complete frontiers and hard declared lifetimes after Channels

- [ ] Review delivered frame, waiter, queue, host and join facts against C–F first. Complete fixed/growable
      collection `clear()` through existing member, AST, HIR, effect and JS owners together. Keep map clear and
      forbid equivalent-by-name assumptions. Assert zero length after clear and reuse of capacity without
      retaining expired element epochs. Compare a complete wrapper with one leaving a second retaining field and
      one failing before its final clear. A proven whole-domain kill can enable an earlier interval end. It
      cannot invalidate a surviving alias.
- [ ] Consume [declared-region](../../developer-docs/memory-management/declared-regions/declared-regions.mtf)
      attachment once in the existing body dispatcher. Check labels in each body including captures, reject
      visible collisions, allow non-overlapping reuse. Replace deferral as one supported cutover with HIR,
      topology, exit proof and JS. Runtime standalone scopes, loops and statement conditionals including
      readiness arms only. Reject direct attachment to callable, individual arm, catch, expression and const
      bodies even when statically unselected.
- [ ] Associate a distinct static ID with each directly owned body. Enter only after successful header, guard,
      capture or offer commit. Create one dynamic activation per entered iteration, none on zero trips, a losing
      arm or failed send. Preserve header backing. No inherited region, wrapper scope or new join. Emit exactly
      one warning per wholly unused directive using valid authored placements, independent of reachability.
- [ ] Validate declaration placement and destination visibility at AST level, discharge result freshness and
      retained-edge constraints with B–C. For example `rows ~[I32] into scratch = []` in that body can pass.
      `other into scratch = rows` aliases storage and fails. A fresh wrapper still fails if it retains a shorter
      child. Allow straight-line descent through plain and nested declared scopes to target an ancestor. Reject
      intervening conditionals including static true, loops and closures. Check definite initialisation and
      destination collisions. Reassignment has no placement syntax and permits valid fresh, independent or
      proven final-use same-region values only.
- [ ] Prove child-to-parent retention, reject reverse and sibling edges, projection escape, cross-iteration
      access, independent send and child retention beyond exit. No adoption or extraction. Verify a same-region
      cycle and sharing-preserving cyclic copy into one declared destination with graph-level tests when
      construction syntax cannot express them. Do not add recursive types or a new construction surface. Reject
      the same graph inferred or spanning regions.
- [ ] Record exactly one close for every entered activation on each exiting fallthrough, branch, continue,
      break, return, absence, error, recovery and cancellation path. Close inside-out before the next step or
      header. A handler still inside the region does not close it. Re-enter only after the previous activation
      has closed. No individual early discharge or REC on owned targets. Release remaining outgoing obligations
      to external families before bulk reclaim. Test clear before exit to exclude double release.

## H. Lower a validated full-control plan for the supported surface

- [ ] **H1** Extend D in place. Model Stack, Inline, Affine, InferredRegion, DeclaredRegion, REC and permitted
      HostGC. Distinguish storage placement from reclamation. Require a complete conservative region alternative
      where individual cleanup cannot be established. An early individual discharge needs validated topology, an
      owned obligation, individual releasability and no observable dependent alias. An REC root can discharge
      while stored obligations keep that family alive. Plan hidden caller destinations only for legal fresh
      roots, preserve aliased returns and ensure partial construction cleans only initialised storage. Validate
      plans before emission. No transition may depend on inspecting solver snapshots. First prove the acyclic
      conservative baseline without REC or splitting. Use the same fallback to cross-check later precision work.
- [ ] **H2** Use compiler-owned aggregate layouts for tag, common fields, payloads, padding and offsets.
      Preserve natural scalar alignment and stride (1/2/4/8 bytes), signed reloads, Byte identity and F16
      operation rounding in an F32 carrier. Check address, alignment and byte-product overflow independently of
      source I32 counts. For example 300 million I64 elements require 2.4 billion payload bytes before headers.
      Check target limits before allocation. Exercise adjacent slots, zero size, alignment, bad offsets and
      exhaustion.
- [ ] **H3** In `src/backends/wasm/backend.rs`, `hir_to_lir/{context,ownership,function,stmt,terminator}.rs`,
      `lir/instructions.rs`, `runtime/` and `emit/`, thread the validated variant and operation identities into
      allocation, hidden destination, transfer, conditional discharge, bulk close and destruction. Lower
      edge-local actions on the actual successor path. Preserve jump argument snapshots and stage returned
      handles before closing source storage. No discharge just because control joins. Verify reuse of released
      storage, live-byte high-water marks and balanced resets for repeated epochs, including early exits.
- [ ] **H4** Require a single mixed calling convention. On taggable family bases aligned to at least four bytes,
      bit 0 carries affine responsibility and bit 1 describes REC layout. `00` borrowed, `01` individually
      owned, `10` REC borrow or counted stored edge, `11` REC root. Preserve the base plus projection offset,
      never mask an arbitrary interior pointer. Immediates need no tags. One helper owns masking and base
      recovery, with debug assertions for invalid tag combinations. Where every reachable value has a known
      representation, emit the direct operation or none. Test the tag only at mixed operations. Do not clone
      every function per strategy.
- [ ] **Cutover** Extend D4's plan-driven path. Use planned `discharge_if_owned` semantics. A borrowed handle
      does nothing. An individually releasable owned family transfers or discharges exactly once. A region owns
      bulk cleanup. Preserve conditional ownership at mixed joins. An immutable final-use callee may discharge
      but cannot mutate. Distinguish moving an obligation, discharging it, destroying one family and reclaiming a
      region. Replace backend-chosen closure sizes/alignment, string and vector ownership guesses with validated
      layout inputs. Keep scalar encoding helpers and page configuration in their legitimate roles. Ensure
      test-only lowerers cannot exercise an unplanned production route.

## I. Resolve physical edges, count only when necessary

- [ ] **I1** At each candidate variant start with the valid unsplit topology. Try static/affine or inferred
      cleanup for no dynamic multiplicity and known cardinality. Honour hard declared ownership throughout. Try
      a proven common frontier or epoch before counting. Where a small retained field pins a large parent,
      establish independent layout and cleanup *before escape*, rebuild direct edges and recheck outlives,
      coexisting cycles, mutation, copy and base recovery. Rerun selection on accepted splits. If proof fails
      keep the unsplit family. No source repair or partial move. Preserve hard region ends.
- [ ] **I2** Prefer a cheap bounded fallback only with evidence for size, repetition, cardinality, lifecycle
      breadth and distance to cleanup. Select
      [REC](../../developer-docs/memory-management/retained-edge-counting/retained-edge-counting.mtf) only for
      acyclic runtime-many persistent edges disappearing independently with materially excessive fallback
      retention. Keep the proven fallback owner. No runtime switching. Emit development-only structured
      decisions for considered sites, selected or elided, behind compile-time and per-invocation controls.
      Include family, source, fallback, frontier, reason and estimated cost. Keep report order deterministic.
      Test every reason by its structured value, not its rendered text.
- [ ] **I3** First realise direct edges in growable/fixed collections and maps including clear, destruction,
      key/value sharing and detach. Before mixed Wasm use planner tests and controlled executable fixtures
      invoking the same runtime operations for target-gated shapes. General source collection and map lowering
      remains with mixed Wasm. Do not mark unsupported source rows complete from these fixtures. Test
      composition through generic, imported and package wrappers in one body with counted and uncounted inputs.
      Preserve value-shaped summaries. A separate Holder retaining Blob adds collection → Holder and Holder →
      Blob. An inline Holder storing two Blob handles contributes two direct edges. Never count transitive
      reachability twice.
- [ ] **I4** For every successful semantic commit the planner normalises by actual target family, including
      possible aliasing between dynamic old and incoming handles. Where static identity is uncertain plan the
      runtime base comparison and its fused alternatives. The backend encodes these steps. No collection scan to
      prove uniqueness. Include the affine root in the count exactly when present.

```text
count = live counted direct edges + root       root in {0, 1}
delta = created - removed + root_after - root_before
```

| Transition for one REC family | Expected count behaviour |
| --- | --- |
| Fresh owner, borrow, final-use call | Start at 1. A borrowed call passes 10 and caller keeps 11. Moving 11 changes no count. |
| One root into two direct edges | 1 → 2. Only one edge can replace the root. Direct hidden construction into one edge can start at 1. |
| Replace last edge with same family | 1 → 1. Never reach transient zero. |
| Map key and value refer to same family, remove into sole new root | 2 → 1. Two edges end, one root begins. With another existing root, no second root can be created. |
| Get, temporary projection, read-only call | No traffic even with tag 10. Stored-edge context supplies the obligation. |
| Failed insertion | No change to stored obligations. If failure reuses input, pass borrowed. Otherwise separately account for any transferred root. |
| Region releases its last external edge | Release once before bulk reclaim. Destroy the external target only at total zero. |

- [ ] **I5** One inline unsigned target word only on selected families (`u32` on Wasm32), non-atomic under
      cooperative ownership. Trap on underflow or overflow. Use checked net updates and test zero after fusion.
      Queue exactly-once destruction iteratively, process outgoing obligations once and reclaim only after that
      work is safe. Trap on a double enqueue or double free. Stress a deep acyclic chain, a diamond whose shared
      child dies at its last obligation and mixed region exits. No recursive target-stack walk,
      universal header, alias registry, collector or foreign retain API.
- [ ] **I6** After selection try straight-line grouped drops or arenas only under one proven enclosing lifetime,
      without intervening calls, effects or expensive work. Compare saved operations with extra bytes. Do not
      move logical events, change owners or shorten hard lifetimes. Validate and fingerprint after coalescing.
      Recheck actual page/mount teardown, callbacks, pending waits, task frames, queues and host cancellation
      against this final plan. Require an independent memory and async review of that result.

## J. Fix the foreign and Wasm handoff boundaries

- [ ] **At B–D** classify every reachable external boundary using the issuing registry, including unused result
      and failure paths. WIT V1 is non-consuming value conversion into private component memory and independent
      lifting. Restricted host inputs permit no retained Moth reference. Mutable opaque access concerns foreign
      identity only. No REC obligation crosses either. A compiler-owned scalar adapter can preserve selected
      input provenance, including Dec backing. A new result binding need not own fresh backing. Test that
      distinction against independent text lifting.
- [ ] **Before general Wasm** include physical plan requirements for scratch spans, result storage, boundary
      copies, scoped resources and cleanup. Check capacity and fault handling with layout tests and narrow
      fixtures. Freeze a lowerer input contract with selected HIR and type environments, numeric proofs, stable
      targets, assigned capabilities, link/import/export facts, boundary profiles, lifecycle, layout, URL
      context and validated plan. Keep borrow facts as validation context only.
- [ ] **Later mixed backend** refresh the stale target inventory. Use JS-owned entry, backwards propagation of
      JS requirements, no Wasm-to-JS Moth call, validated JS-to-Wasm wrappers, one page-local runtime and
      imported memory per entry bundle, separate WIT memory, derived structured HIR and structured backend LIR.
      Replace whole-module mode, dispatcher, per-module memory, `moth_start` and helper-export booleans there.
      Reuse the plan and verifier. Require compiled parity for aggregates, failures, callbacks, collection/map
      operations and actual suspended Moth programs as capabilities land. Never turn an unsupported edge into
      silent JS fallback.
- [ ] **Later native embedding** apply the
      [native host ABI](../../developer-docs/memory-management/native-host-abi/native-host-abi.mtf) to selected synchronous
      exports and reachable imports only. Emit matching immutable host manifest and bytes, including exact
      signatures, helpers, capabilities, memory, frames, plan identity and compatibility fingerprint. Compare to
      actual module and host implementations before execution. Do not substitute the output manifest. Keep
      `compile_wasm` refusal until real production delivery.

Native V1 uses checked Wasm32 spans and caller-zeroed little-endian frames with 4/8-byte carrier fields.
Preserve ordered successes, one supported option layer and builtin error. Status 0/1 selects success/error only.
Support at most one ordinary import result, ordered export slots and opaque i64 resource parameters. Reject
unapproved aggregate shapes, custom errors, F16, Dec, resource results, callbacks, re-entry and async crossings.
Reconcile context and token registration before enabling them. Validate import arguments before Rust runs once.
For a raw host-import float result use the resolved HIR precision guard. A non-finite result becomes builtin
error 304 through a declared builtin error channel and otherwise halts. The adapter itself does not fault for
this result. Take staged text, including error messages, before another ordinary import or entry return. Export
host opens one scope, reserves storage, calls once, copies validated spans then closes on either ordinary
outcome. Trap or boundary fault discards partial results, forbids further guest calls including close and
quarantines the instance. Host teardown clears tickets and guards. Test stale token, outstanding ticket, invalid
range/alignment/status and fault after staging. Never reinterpret a fault as status 1 or roll back earlier IO.
No reuse of status codes for suspension.

## K. Verify the cutover

### Exit accounting

| Path | Required assertion |
| --- | --- |
| Fallthrough, break, continue, return, optional early return | End only exited obligations in order. Read all jump sources before any destination write. Stage escaping results first. Preserve parent observations and close each entered activation exactly once. |
| Invoke, catch, propagation, return with error | Retire both Invoke destination sets, define only the selected channel and alternate success and error across loop iterations to expose stale obligations. Retain earlier successful commits. Drop initialised but abandoned temporaries exactly once. Never read inactive slots. Test failure at each operand and a handler that itself fails. |
| Divergence, assertion, fatal trap | NeverCall evaluates arguments once, has no post-call cleanup edge and retains defensive unreachable if it returns. No fictional normal exit or guaranteed source unwind for a fatal fault. Invalidate the affected runtime under its fault contract. |
| Suspend, retry, loss, cancellation and teardown | Preserve live frame storage, withdraw pending offers once, release losing temporaries, respect committed ownership, retire registrations and join children before delivery. Repeated wake or cancellation cannot release twice. |

For source errors use typed `DiagnosticDraft` and diagnosed outcomes. Distinguish invalid from unproved topology
with stable reasons, exact origin and retaining sites, path, failed lifetime relation and owning region. Rank
applicable remedies in order of direct destination, common declared owner, eligible copy, shorter edge and
package metadata repair. Do not recommend unavailable features. Unsupported reachable target operations get
capability diagnostics after semantic proof. Missing required compiler inputs at any stage produce
`InfrastructureFailure` in ordered `InfrastructureErrors`. So does a missing physical strategy or missing
verification evidence after legal topology. Reserve
`compiler_bug!` for a proven impossible invariant, such as a validated handoff losing required data inside its
consumer. Freeze report context using issuing source handles before releasing workers. Test delayed rendering
after a failed generated worker is discarded.

### Diagnostics and extension gate

For a deferred capability, identify the unsupported form and its span without declaring it inherently unsafe.
For a failed mandatory proof, identify the required relation, the conflicting or unresolved sites and the
affected exit. For a graph, distinguish a definite committed send from a wrapper whose failure can follow
either history. Both prevent reuse at that exit. A failed send known never to have committed is the control.
Keep source reasons stable across profiles and targets. A missing producer or a failed physical plan must
never be presented as an unsupported source form.

Before extending any conservative boundary, record the reason for the limit and the smallest case that
needs the extension. Require the owning contract, paired accepted and rejected cases, a production witness
for every affected exit and independent review. Replay A where relevant and account explicitly for its
coverage gaps. Apply the parity, teardown and scaling checks below to the changed cases. Keep the previous
safe boundary if evidence is incomplete. A change to accepted semantics needs separate approval.

- For endpoint aliases or duplicate grants, trace forwarding, partial preparation, both close orders,
  cancellation and scope exit. Establish which invocation owns every lease and who can still use it.
- For a scoped immutable cross-task loan require a concrete use case and production proof that all borrowers,
  including retained descendants, finish before storage expires across success, failure, cancellation and
  join. A successful bounded trace cannot supply that proof.
- For earlier discharge, splitting or REC, compare against the proven conservative plan on the same inputs.
  Measure excess retention and work saved. Counter packing, worklist capacity, local tag folding and
  coalescing thresholds remain engineering choices within the accepted invariants.

### Evidence required at implementation time

- [ ] At each slice inspect existing owners first, add the smallest distinguishing regression, record the
      expected pre-change failure, verify the correction, review adjacent producers and consumers and commit
      that coherent change. No parallel legacy route or implicit approval for a bridge. If an interface needs an
      exception, obtain explicit approval for a named internal bridge with an exact deletion slice first.
- [ ] Use `tests/cases/<id>/input/` and `expect.toml` for observable output, exact diagnostic reason, site and
      multiplicity. Existing HTML controls specify `borrow_identity_lookup_last_use` → `0`,
      `borrow_identity_lookup_live` → `MOTH-BORROW-0007` at 10:9 and `copy_preserves_shared_children_runtime` →
      `copied=2 original=1`. Preserve `declared_region_deferred` and `channel_send_capability` as deferred
      controls until their respective replacements. Adapt the latter to valid typed endpoints at activation.
      `native_four_mixed_results_runtime` checks scalar result order on both HTML targets only.
- [ ] Keep structural assertions near their owners. Extend `src/build_system/tests/build_assembly_tests.rs`,
      `src/backends/tests/backend_feature_validation_tests.rs`,
      `src/backends/wasm/tests/lowering/lowering_tests.rs` and `src/backends/wasm/tests/emit/emit_tests.rs`. Use
      `src/compiler_tests/` for cross-boundary harnesses. Inspect actual compiled bytes and runtime
      observations, not just LIR spelling.
- [ ] Give every declared-region and topology diagnostic a stable code and a test. Extend the development-only
      reports with last-use and transfer decisions, intervals and frontiers, selected strategies with owner and
      release point, coalescing and accepted or rejected splits. Add each with its first producer.
- [ ] At closeout review every memory reference, the compiler and build handoffs, the README and the cheatsheet
      against the delivered behaviour. Update each progress row from evidence for that row, never one general
      memory status. Remove collector-fallback and single-tag wording only when the matching path is gone.
      Interior projection detachment and allocator reuse inside a declared region stay outside this plan. Each
      needs its own accepted design. Detachment must first define partially moved aggregates, alias
      invalidation, joins, remaining-field destruction, captures and parity across targets.
- [ ] For capable release builds verify complete plan-to-artefact coverage, all region and lifecycle exits,
      validated family bases and counters, real helper bodies and dependencies. Inspect linked imports,
      functions, data and runtime objects against the allowed dependency set, reject tracing or reachability
      fallback even if renamed. Inject missing cleanup, a no-op release, missing counter layout, orphaned frame,
      illegal HostGC and a tracing dependency. Fail before artefact publication. Demonstrate that repeated
      allocation/reset plateaus and teardown returns live obligations to baseline. Absence of a collector import
      alone is insufficient.
- [ ] Compare identical inputs across check, debug/release, HTML-JS and every supported Wasm case. Require equal
      semantic summaries, diagnostics and observable results, including ordered errors and logical releases.
      Unsupported targets require the specific rejection. Compare schedules with controlled ready sets and
      replayable choices. Do not require identical physical addresses, counts across strategies or GC timing.
      Preserve a separate pending matrix for final Wasm and native execution.
- [ ] Permute module creation, registration and worker completion order, then compare clean and incremental
      runs. Require stable canonical summaries, reasons, plan fingerprints and identical artefacts for identical
      variant inputs. Demonstrate actual warm semantic and physical cache hits before claiming invalidation.
      Neither a cold rebuild nor an unchanged output write proves reuse. Perturb a provider effect, generated
      sidecar, entry outcome, root, ABI, profile and layout separately. Verify only the appropriate semantic,
      link and physical consumers invalidate.
- [ ] Establish a fresh baseline at activation. Use fixed workloads at N, 2N, 4N and 8N for independent
      functions, repeated sidecars, branching retention, shared fan-out, deep destruction, population/clear,
      independent cache eviction, small field pinning a large parent, repeated callback replacement, region
      cycles and queue cancellation. Record rows visited, summary invalidations, frontier and split reasons,
      peak/total bytes, allocation and discharge counts, resets, REC selections and increments/decrements, live
      waits, frontier elisions, field splits, code size, compile time and throughput. Include mixed package calls
      and mixed counted and uncounted operations. Compare their code size with an unmixed control and compile
      time with REC reporting compiled out. Require zero count traffic on pure reads, one destruction
      per dead family, bounded stack and no growth in live obligations after equal teardown cycles. Flag work
      growing with unrelated siblings or whole-graph rescans per removal.
- [ ] Follow [benchmark policy](../../../benchmarks/README.md). Keep identical toolchain, machine, flags, hashes
      and workload shapes. Separate instrumented counts from quiet timings. Use Basic metrics and predeclared
      complexity budgets for scaling series. Treat `UNMEASURABLE` as a failed scaling gate. Report noise and
      rerun under matched conditions. Compare saved work and excess retention before accepting optimisations.
      Keep raw data local and existing checker budgets unchanged.

These are **future** commands. Confirm nonzero selection and inspect the expected assertions in the output.

```sh
cargo test -p moth borrow_checker_fact_tests
cargo run --quiet -p moth-cli --bin moth -- tests --case borrow_identity_lookup_live --backend html
cargo run --quiet -p moth-cli --bin moth -- tests --case native_four_mixed_results_runtime
```

Use `just boracle` and the separate `just boracle-campaign` for authorised research evidence.
Use `just validate` at integration boundaries, applicable feature lanes and `just validate-full` on the final merge tree.
Use `just bench-check` and `just bench-scaling` for commissioned performance evidence. At documentation
completion run `moth build docs --release` using the repository compiler. Update progress for actual support changes, refresh stale audit rows and remove completed
work with its roadmap entry under the [validation policy](../../developer-docs/style-guide/validation.mtf) and
roadmap rules.
