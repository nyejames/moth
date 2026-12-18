# Boracle call summaries and projected reservation research

Status: proposed, inactive

Current slice: not started

Prerequisites: typed provenance relations, conflict-directed refinement, the bounded operational oracle and the dense HIR/native result extraction checkpoint must be delivered; no current implementation owner is active

Next action: if approved, create a current owning plan from this note, re-anchor it against the active repository, then inventory current local, generated, cross-module and external call-summary producers and every HIR multiple-result representation

Repository path:

```text
docs/roadmap/plans/boracle-next-research-plans/boracle-call-summary-and-deferred-exclusive-access-plan.md
```

Canonical authorities:

- `docs/compiler-design-overview.md`
- `docs/build-system-design.md`
- `docs/developer-docs/memory-management/overview.mtf`
- `docs/developer-docs/memory-management/borrow-validation/borrow-validation.mtf`
- `docs/developer-docs/memory-management/boracle/boracle-reference-solver.mtf`
- `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/developer-docs/style-guide/testing.mtf`
- `docs/developer-docs/style-guide/validation.mtf`

## Purpose

Investigate a richer borrow-level call boundary for Boracle.

This experiment targets statically resolved calls, including concrete generic instances. For an opaque callback invocation, account conservatively for aliases reachable through both the invocation arguments and the captured environment. A zero-argument callback can return borrowed data. If the normalized problem cannot represent those sources, record the case as unsupported in the experiment. [Closures V1](../../../docs/closures/closures.mtf)

This package explores:

- per-result provenance
- projection results
- result-to-result relationships
- success and error outcome effects
- recursive summary fixed points
- replay of accepted call-access timing and research into projected two-phase reservation

The work remains borrow-level. Complete retention, detached stored results, outlives constraints and public lifetime summaries belong to lifetime analysis.

## Prerequisites

The active repository must already provide:

- typed origin relationships and uncertainty
- composable experiments
- conflict-directed path refinement
- bounded operational checking
- exact call-argument and call-effect events
- compiler-owned local and generated semantic convergence
- stable call targets and provider summaries
- merged dense HIR and native result-channel extraction, including exact success/error slot availability
- normal build-system isolation from semantic stage sequencing

The compiler foundation owns mechanical extraction changes. This proposal owns the later
algorithmic improvement to per-result provenance and outcome-sensitive summaries. Delivery of the
representation checkpoint does not activate this research or prove independent storage for two
result positions. Consume the checkpoint directly without waiting for unrelated foundation polish.

### Native-result investigation matrix

Preserve the transferred native-result follow-up when this proposal activates.
Compare independent results and aliases of the same or different inputs, including
projections, copies, unknown and joined origins. Exercise partial result use,
different last uses, overwrite/rebinding, loops, recursion, catch and cross-module
or generated calls. Compare named precision experiments against the bounded
operational oracle while keeping reference mode conservative. Native slot order
does not prove freshness or disjointness, and lifetime topology remains owned by
lifetime analysis. This matrix records deferred investigation, not activation.

## Locked decisions

1. Call summaries are compiler-owned semantic facts.
2. The build system may schedule modules and provide immutable published summaries. It must not solve call summaries or rerun borrow analysis.
3. Borrow-level result provenance remains preliminary. Lifetime analysis owns complete exported result and retention summaries.
4. Donor-local HIR, origin, region and allocation-family IDs never cross module interfaces.
5. The first richer summary is Boracle-owned and experimental. It does not immediately change `PublicSemanticInterface`.
6. Multiple results are represented per result slot. One function-wide alias union is not accepted as the final model.
7. Outcome-sensitive effects use explicit HIR exits. They do not invent exception semantics.
8. Model the accepted runtime timing from authored argument and dispatch events, not from an inferred first mutation inside the callee.
9. Keep any projected two-phase reservation candidate separate from accepted call-access timing.
10. Unknown or external boundaries stay conservative under their closed metadata.
11. Optional transfer remains a separate later decision.
12. Recursive solving uses a small monotone finite lattice and deterministic SCC convergence.
13. No arbitrary Boolean or arithmetic predicate solver is added.
14. This plan is deleted with its roadmap entry in the completion commit.

## Target summary vocabulary

Exact names may change after the HIR inventory.

```rust
pub(crate) struct BorrowCallSummary {
    pub(crate) parameters: Box<[ParameterBorrowEffect]>,
    pub(crate) results: Box<[ResultBorrowProvenance]>,
    pub(crate) outcomes: Box<[OutcomeBorrowEffect]>,
}

pub(crate) struct ParameterBorrowEffect {
    pub(crate) access: AccessKind,
    pub(crate) may_mutate: bool,
}

pub(crate) enum ResultSource {
    Fresh,
    Parameter {
        index: u32,
        projection: Option<ProjectionPath>,
    },
    OtherResult {
        index: u32,
        projection: Option<ProjectionPath>,
    },
    Unknown(UnknownSummaryReason),
}
```

Argument form and authored call events determine access timing. Don't encode
it as a per-parameter choice in the summary.

Outcome keys should use semantic exits already present in HIR:

```rust
pub(crate) enum BorrowOutcome {
    Return,
    Success,
    Error,
    RuntimeFailure,
}
```

Do not add option or choice predicates until current HIR proves they need separate summary outcomes.

## In scope

- current summary-owner inventory
- per-result preliminary provenance
- projection and result-to-result relations
- outcome-sensitive borrow effects
- local and generated recursive SCC reference solving
- replay of accepted access timing and separate investigation of projected reservations
- same-call overlap rules
- source and normalized fixtures
- operational-oracle comparison
- future production-summary recommendations

## Out of scope

- complete lifetime summaries
- retention cardinality
- detached stored-result lifetime ownership
- public ABI migration before review
- dynamic dispatch
- arbitrary value guards
- callee-body inlining into callers
- source annotations
- mandatory move parameters
- backend lowering
- build-system summary solving

## Phase 0: inventory current call and result representation

### Summary and reasoning

Do not design a new result table until the current HIR and summary lanes are mapped end to end.

### Work

- [ ] Re-anchor the branch and record the working baseline in untracked notes.
- [ ] Inventory call-summary producers for:
  - [ ] local source functions
  - [ ] generated functions
  - [ ] cross-module public calls
  - [ ] module-private calls
  - [ ] binding-backed external calls
  - [ ] WIT or closed host boundaries
- [ ] Inventory call-summary consumers in:
  - [ ] current Alpha checker
  - [ ] `BorrowProblem` builder
  - [ ] Boracle origin solver
  - [ ] Boracle loan solver
  - [ ] public-interface projection
  - [ ] generated summary convergence
- [ ] Map how HIR represents:
  - [ ] one result
  - [ ] multiple returns
  - [ ] multi-bind
  - [ ] fallible success and error values
  - [ ] compiler temporaries
- [ ] Identify every function-wide alias union.
- [ ] Classify current unknown summaries by reason.
- [ ] Add reduced fixtures for current over-approximation.
- [ ] Confirm compiler-owned convergence stays inside module compilation.
- [ ] Record the minimum Boracle-only vocabulary required before any public interface change.

### Phase gate

- [ ] Audit the map against compiler and build-system ownership docs.
- [ ] Review every proposed ID for stable versus donor-local scope.
- [ ] Run `just boracle`.
- [ ] Commit the inventory and regression corpus.

## Phase 1: add per-result borrow provenance

### Summary and reasoning

Add precise provenance to the already separated native result positions before adding recursion
or outcome sensitivity. Do not repeat the compiler foundation's representation migration.

### Work

- [ ] Reuse the normalized result-event identity and its mapping to native semantic result positions. Add an analysis-local identity only if the current owner cannot express a required relation, with one explicit owner-domain boundary.
- [ ] Extend normalized call effects with per-result provenance without changing the delivered slot layout, evaluation order or success/error availability.
- [ ] Preserve exact result-write event order.
- [ ] Add result provenance for:
  - [ ] fresh
  - [ ] alias parameter
  - [ ] alias parameter projection
  - [ ] alias another result
  - [ ] unknown
- [ ] Add positive result-to-result disjointness where supplied.
- [ ] Keep complete retained relationships out of this vocabulary.
- [ ] Update origin propagation, provenance loans and reports.
- [ ] Ensure one result's alias source does not contaminate another result.
- [ ] Add validation for invalid result cycles and missing result slots.
- [ ] Keep public interfaces unchanged in this phase.

### Required tests

- [ ] result 0 fresh, result 1 aliases parameter 0
- [ ] two independent fresh results
- [ ] result 1 aliases result 0
- [ ] result aliases a fixed field projection
- [ ] unknown one result does not make every result unknown
- [ ] result-write ordering remains exact
- [ ] malformed result relationships fail as `CompilerError`

### Phase gate

- [ ] Audit borrow-level versus lifetime-level result facts.
- [ ] Review normalized event changes and test ownership.
- [ ] Run focused call-result tests.
- [ ] Run `just boracle`.
- [ ] Run `just validate`.
- [ ] Commit per-result provenance.

## Phase 2: add outcome-sensitive borrow effects

### Summary and reasoning

Fallible control flow already has separate success and error edges. Borrow summaries should not union effects that cannot occur on the same outcome.

### Work

- [ ] Add outcome-keyed preliminary borrow effects.
- [ ] Support current HIR exits:
  - [ ] ordinary return
  - [ ] success
  - [ ] error
  - [ ] unrecoverable failure where relevant
- [ ] Attach result provenance and parameter mutation to the outcome that performs them.
- [ ] Instantiate outcome effects on the caller's exact continuation edge.
- [ ] Ensure a success-only alias does not keep a loan live on the error edge.
- [ ] Ensure an error-only mutation does not contaminate the success edge.
- [ ] Add edge-sensitive last-use observations for call outcomes.
- [ ] Keep lifetime retention effects separate.
- [ ] Reject incomplete outcome tables as internal errors when the callee contract promised them.
- [ ] Keep unknown outcomes conservative.

### Required tests

- [ ] success aliases parameter, error returns fresh
- [ ] success mutates, error does not
- [ ] error mutates, success does not
- [ ] catch path drops success-only alias
- [ ] early return from error path
- [ ] outcome-specific final-use candidate
- [ ] unknown outcome preserves conservative result

### Phase gate

- [ ] Audit every outcome against HIR CFG edges.
- [ ] Review that no effect is inferred from source text.
- [ ] Compare bounded call traces with the oracle.
- [ ] Run `just boracle`.
- [ ] Commit outcome-sensitive effects.

## Phase 3: solve recursive call-summary SCCs

### Summary and reasoning

Statically resolved calls identify the edges for recursive summary convergence. Use a small finite lattice before exposing any new cross-module contract.

### Work

- [ ] Build a compiler-owned call graph for the functions in the Boracle source solve.
- [ ] Include generated functions only through the existing compiler-owned generated convergence boundary.
- [ ] Decompose the graph into deterministic SCCs.
- [ ] Define a monotone lattice:
  - [ ] possible parameter accesses grow
  - [ ] possible mutations grow
  - [ ] possible result alias sources grow
  - [ ] possible outcomes grow
  - [ ] unknown reason is retained
- [ ] Start recursive SCCs from the least sound summary that cannot under-approximate effects.
- [ ] Iterate to a fixed point.
- [ ] Retain derivation and widening reasons.
- [ ] Do not expose donor-local IDs across module boundaries.
- [ ] Do not ask Stage 0 to reschedule a module.
- [ ] Add mutual recursion and generated recursion cases.
- [ ] Keep this as a Boracle reference experiment until architecture review accepts the summary surface.

### Phase gate

- [ ] Audit monotonicity and termination.
- [ ] Audit compiler/build ownership.
- [ ] Review unknown fallback behaviour.
- [ ] Run recursive summary tests.
- [ ] Run `just boracle`.
- [ ] Run `just validate`.
- [ ] Commit SCC solving.

## Phase 4: inactive research goal: projected two-phase reservation

The [accepted runtime language rule](../../../developer-docs/memory-management/access-and-aliasing/access-and-aliasing.mtf#calls-and-receiver-methods)
uses two-phase reservation for whole mutable arguments and receivers. They
reserve against competing mutation at their written positions and activate
exclusive access at dispatch. Projected mutable arguments and receivers hold
their captured cells exclusively from their written positions. Reproduce
this baseline in future Boracle replay before comparing alternatives.

**Question:** Can whole and projected places use the same reservation rule
for direct calls with known argument order and effects? BC-06 does not
implement projected two-phase reservation. An opaque callback supplies no
direct-callee proof for this experiment. Boracle implementation remains inactive.

Any candidate must preserve captured location identity, mutation permissions,
receiver stability and authored evaluation order. Evaluate the base and
selector once at the written position. Don't let activation resolve a
projection again or grant permission the captured place lacked. If later
argument evaluation abandons the call, cancel the reservation without
activating it. Keep mutable alias declarations outside calls under their
ordinary rules.

### Cases to compare

- Overlapping writes and competing reservations, including writes inside nested calls.
- Parent replacement and structural edits that could remove or move the captured cell.
- Distinct fields or elements that reach the same shared child.
- Equal, distinct or changing dynamic indices.
- Whole and projected mutable receivers, including compiler-known methods.
- Later temporary reads that end before dispatch versus shared access that survives into the call.
- Later argument failure that abandons the call, and unknown external effects.

Compare candidates with the accepted baseline. Measure compile-time cost
and diagnostic quality, including whether an error points to the competing
access or the dispatch that activates it. Use independent operational replay
where supported. Feed the results into
[exclusive access when exercised](#related-exploration-universal-runtime-access)
and the companion
[stability investigation](./group-aware-place-and-stability-effects-research.md#projected-two-phase-reservation).

## Related exploration: universal runtime access

The owner approved this inquiry, not a change to ordinary Moth. Keep it
inactive until BC-06, const publication and the Boracle representations
for cells, projections and ordered effects stabilise. Phase 4 asks about
reservation within one call. The broader question asks whether Moth could
require exclusivity when code exercises a mutable capability rather than
throughout the capability's lifetime.

Start with non-escaping local storage. Test whether a mutable alias can
stay dormant, then activate exclusively at a known access without an
overlapping conflicting use. Generalise only on evidence. Ask what happens
if suspension, re-entry or callbacks let other code run before activation
or while access stays active. Treat escaping references, concurrency and
calls with unknown effects conservatively unless the analysis can prove
the necessary isolation and compatibility.

Separate better proofs under today's rules from programs that need a new
access contract. Prefer one consistent rule over context-dependent
borrowing modes or new directives. Keep ordinary reference rules unchanged
and test alternatives as named Boracle experiments. The operational oracle
must model each experimental contract independently of the static solver.
Bounded runs can find counterexamples but can't prove universal safety.
The [group-aware stability research](./group-aware-place-and-stability-effects-research.md#8-universal-runtime-access-and-stability)
owns the related questions about invalidation, isolation and evaluation.

## Phase 5: public-boundary review, documentation and closeout

### Summary and reasoning

Finish with a clear decision about which borrow summary facts belong in the future public semantic interface.

### Work

- [ ] Produce a summary-shape review covering:
  - [ ] per-result provenance
  - [ ] projection results
  - [ ] result-to-result relations
  - [ ] outcome-sensitive borrow effects
  - [ ] recursion convergence
  - [ ] accepted call-access replay and findings on projected reservation
- [ ] Compare the borrow-level facts with the accepted complete lifetime-summary contract.
- [ ] Decide which facts should later cross modules through stable semantic identities.
- [ ] Do not migrate public interfaces unless the architecture review explicitly accepts the shape.
- [ ] Promote accepted reference rules and keep unsettled rules as experiments.
- [ ] Update Boracle and borrow-validation docs.
- [ ] Review the progress matrix without advertising Boracle experiments as Alpha support.
- [ ] Run final scoped audits:
  - [ ] call evaluation and same-call conflicts
  - [ ] recursive summary soundness
  - [ ] compiler/build ownership
  - [ ] public identity and interface leakage
  - [ ] test honesty
  - [ ] documentation contradictions
- [ ] Resolve findings and run a fresh final audit.
- [ ] Remove this plan and roadmap entry in the completion commit.

### Final validation

- [ ] `cargo fmt --all`
- [ ] `just boracle`
- [ ] `just validate`
- [ ] `cargo run --quiet -- build docs --release`
- [ ] `git diff --check`

## Completion criteria

This package is complete only when:

- Boracle can model result slots independently
- outcome-specific borrow effects stay on their exact CFG edges
- recursive local and generated summaries converge deterministically
- replay distinguishes accepted whole reservations from immediate projected exclusivity, and projected reservation candidates don't change ordinary reference rules
- the build system never owns summary solving
- borrow facts remain separate from complete lifetime summaries
- every acceptance delta has operational evidence
- public-interface migration has an explicit reviewed decision
- the plan and roadmap entry are removed in the completion commit
