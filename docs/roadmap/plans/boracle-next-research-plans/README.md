# Recommended research sequence

This directory preserves the Boracle research sequence and completed reference/oracle handoffs. Live production checker status, shared-branch activation, evidence-backed implementation choices and actionable borrow/Boracle follow-ups belong to the [production borrow checker companion](../production-borrow-checker.md). The canonical Boracle documents still own reference and oracle semantics. Research proposals here do not become production acceptance merely by appearing in this directory.

## Current handoff

Package 1 is complete. Package 2, **Bounded operational oracle**, is complete. This directory retains
their completed handoff and inactive proposal notes for packages 3 through 6. It is not an active
work source. Do not activate a proposal directly from here; create a current owning plan and
re-anchor it against the active repository first.

The package 1 blocker was cleared before package 2 began: typed provenance overlap evidence,
explicit unknown reasons, deterministic reports and composable experiment selection were in the
`boracle` branch. Package 2 then added the bounded operational oracle and its generated
differential campaign.

The roadmap currently has no owning implementation plan for packages 3 through 6. The retained
proposal notes are design material only, not current implementation work.

### Compiler foundation handoff

The compact typed-expression foundation owns the mechanical Boracle migration to dense HIR
value/place stores and native zero/one/multiple success slots with a separate error channel. That
work updates extraction and source replay without promoting a solver experiment, changing reference
acceptance or adding per-result alias precision. It also retires Reactivity V1 events and fixtures
with their source contract instead of preserving them as future Wiring support.

Future research consumes those merged capabilities and the current normalized event owner. It does
not rebuild recursive HIR or introduce tuple/fallible wrapper bridges. A static expression ID is
neither a runtime generation nor a binding instance; a distinct result position proves neither
freshness nor disjointness. Preserve exact producer and receiving-write order, success/error edge
availability and conservative provenance in the representation change.

Packages 3 through 6 remain inactive. Merging the relevant foundation checkpoint satisfies only
that capability prerequisite. Their explicit activation, current reproduction and individual proof
requirements still apply, without adding a dependency on unrelated later foundation polish.

`checked-proof-budget-integration.md` records a future open proposal for opt-in deeper analysis and
the architecture each package should preserve. It is design awareness only, not an implementation
requirement for checked source syntax.

The completed package plans are not retained in this directory. Their durable results live in the
result tables below and the permanent authorities they link; detailed implementation history remains
recoverable from Git.

| Order | Package | Status | Main result |
| ----: | --------------------------------------------- | ------------------- | -------------------------------------------------------------------------------------------- |
| 1 | Typed provenance relations | complete | Replaces the overloaded origin relation and establishes composable experiments |
| 2 | Bounded operational oracle | complete | Provides an independent executable check against unsound experimental acceptance |
| 3 | [Conflict-directed relational refinement](./boracle-conflict-directed-relational-refinement-plan.md) | proposed, inactive | Implements the core coarse-solve then targeted-refinement architecture |
| 4 | [Loop generation epochs](./boracle-loop-generation-epochs-and-edge-last-use-plan.md) | proposed, inactive | Adds iteration-sensitive generations and edge-specific last-use reasoning |
| 5 | [Call summaries and projected reservation research](./boracle-call-summary-and-deferred-exclusive-access-plan.md) | proposed, inactive | Explores per-result, outcome-sensitive and recursive summaries, and whether two-phase reservation can extend to projections |
| 6 | [Aggregate copy and builtin storage provenance](./boracle-aggregate-copy-and-builtin-storage-provenance-plan.md) | proposed, inactive | Models deep-copy topology, fixed projection precision and compiler-known storage effects |

### Inactive proposal: consolidate packages 3–6 after BC-06 and const publication

**Decision:** The owner approved this sequence as the direction for a future
dedicated plan. Retain the individual plans as evidence. This decision opens no
package, changes no reference verdict and sets no production acceptance
requirement. B2 and C4 established the checker and shared publication baseline.
A future investigation needs fresh cases against merged HIR and the normalized event owners.
Use that evidence to write the new owning plan before activation.

**Evidence:** The [BC-06 reference record](../../../developer-docs/memory-management/boracle/boracle-reference-solver.mtf#bc-06-evidence-cells-referents-and-call-outcomes)
distinguishes slot replacement, place retargeting and write-through. The [oracle replay record](../../../developer-docs/memory-management/boracle/boracle-operational-oracle.mtf#bc-06-replay-evidence-and-limits)
separates measured disagreements from missing replay data. The [caller-cell stop](../production-borrow-checker-bc06-redesign.md#caller-cell-stop)
shows why a missing store can't make a continuation dead. [Const C1](../const-functions-evaluation-foundation-and-semantics-plan.md#c1-findings-and-approved-decisions)
shows why equal values, independent result cells and shared allocations need separate identities.

1. **Start with an independent replay contract, drawing narrowly from packages 5 and 6.**
   Extract ordered accesses, receiving writes, captured destinations and sources from validated
   HIR and independently specified semantic contracts. Distinguish cell replacement, alias
   retargeting, write-through and fixed-edge retirement. Keep store effects separate from
   per-result provenance and keep success and error effects separate. Preserve sharing and
   permission through stored children, detached results and frozen graphs without importing
   interpreter handles, runtime borrow facts or production verdicts. An unresolved call or lane
   stays explicitly unknown. Keep `MissingSummary` for missing result provenance and
   `Inconclusive(OpaqueCallStores)` for opaque stores in the oracle. Neither implies a no-op
   or an unreachable edge. The oracle still executes normalized events independently of static
   solving.
   Historical scalar escape replay returned `CompleteSafe` on events that omitted
   the shared callee-local cell. Source mode now refuses unsupported scalar
   transitions independently. Preserve that rejection of incomplete input,
   the explicit scalar value-only control and supported direct replay.
2. **Apply package 3 only to conflicts that survive correct representation.** First replay the
   retarget and direct controls, the whole-replacement continuation, the assigned-alias store,
   W3/W4 and L4, and the disjoint and shared sibling controls. Use W7's disjoint/shared outcome
   twins and shared-result publication as further checks. Keep a deterministic coarse analysis.
   Add conflict-directed refinement only when a reduced witness shows that a correct coarse may-set
   lost a useful correlation. Join alternatives may distinguish exit-specific sharing, but no
   refinement can recover an omitted effect. Compare normalized events and exact conflict sites
   before claiming an acceptance improvement. Keep unmeasured or incomplete replays out of the
   safety count.
3. **Gate package 4 and the rest of packages 5 and 6 on separate evidence.** Add loop epochs or
   edge-specific last use only for reduced cases that still need them after local identity and
   effects work. Bounded enumeration never proves unbounded safety. Require separate witnesses
   before pursuing recursive summary specialisation, projected two-phase reservation, general
   dynamic-index reasoning or broader allocation modelling. Don't expand into allocation
   families, retained-edge cardinality, cleanup or REC selection.

Before any promotion, record reductions, required semantics, actual reference and oracle
outcomes (including typed unknowns), and any remaining production differences. Measure coarse-path
cost separately from summary convergence and conflict refinement. The older B2 convergence
regression motivates that split, but no stopped draft measures the cost or benefit of this proposal.

### Additional exploratory research - group-aware place precision and stability effects

[Group-aware place precision and stability-effect research](./group-aware-place-and-stability-effects-research.md) records Zeta-inspired index-disjointness proofs, conditional and iterator stability, narrow operation effects and lessons from Valen, Carbon, Ante and Rust. It is inactive research, not package 7 and not an amendment to packages 3-6. Initial experiments preserve Moth's exclusive-access, no-data-race and lifetime-topology guarantees. More permissive collection receiver contracts, aliasable mutation and parallel APIs require separate semantic approval.

This topic should be re-anchored when native-result foundations are available and the relevant Boracle soundness gaps have been resolved or isolated. The [production companion](../production-borrow-checker.md) tracks activation and any eventual production implications.

### Inactive exploratory goal: more permissive universal runtime access semantics

The owner approved exploring whether exclusive access could start when
code exercises a mutable capability. The
[call-summary plan](./boracle-call-summary-and-deferred-exclusive-access-plan.md#related-exploration-universal-runtime-access)
owns activation and call boundaries. The
[group-aware stability research](./group-aware-place-and-stability-effects-research.md#8-universal-runtime-access-and-stability)
owns const-inspired invalidation, isolation and narrow mutation effects.
The [projected reservation goal](./boracle-call-summary-and-deferred-exclusive-access-plan.md#phase-4-inactive-research-goal-projected-two-phase-reservation)
tests a narrower question about activation at dispatch and feeds findings
into this broader inquiry. The BC-06 closeout doesn't implement projected
reservation. Broader Boracle implementation stays inactive pending the
necessary representation improvements and separate activation.

### Inactive research evidence: generated-relay access obligations

`tmp/bc06-review/b2x/closeout/m3/inv2-mandatory-equivalence.md` records the
bounded one-dispatch proof, the optional-transfer veto and aliased-holder
negative controls and measured replay reductions. The proof doesn't extend
to arbitrary bodies or deliveries. The
[proposed production milestone](../production-borrow-checker.md#proposed-milestone-generated-relay-performance)
owns any future work on general access-obligation equivalence. This entry
records evidence only: it opens no package, activates no Boracle research
and changes no reference or oracle verdict.

### Package 1 result

`OriginRelations` is the only origin-overlap owner. Loan conflicts consume `OriginOverlapDecision`. Empty `AliasParams` is malformed input. Missing argument, copy, projection, and aggregate provenance cannot become a fresh generation. Rule selection is `boracle-reference-v1` plus a sorted experiment set; `dead-exclusive-loan` remains the only named experiment. Canonical Boracle docs describe that model.

Checkpoints on `boracle`:

| Phase | Commit |
| --- | --- |
| 0 Activate | `7bfcd10eb` activate typed provenance relations and pin empty AliasParams fallbacks |
| 1 Vocabulary | `e65948094` add typed provenance relation vocabulary |
| 2 Origin overlap | `72276e937` migrate origin overlap to typed relations |
| 3 Unknown provenance | `b626dfda1` harden unknown provenance and invariant failures |
| 4 Experiments | `529127426` make experiment selection composable |
| 5 Docs and closeout | `01294b2c5` document typed relations and retire the plan |

### Package 2 result

The oracle executes a normalized `BorrowProblem` directly rather than consulting the static solver. It carries a typed runtime state of dynamic generations and capabilities, enumerates branches and bounded loops deterministically, and classifies each problem against the static answer. Static acceptance plus an enumerated runtime conflict is a soundness failure and fails the lane loudly; every truncated exploration is typed `Inconclusive` with a named reason, never a safe result. A deterministic generator and a class-preserving reducer supply the campaign, and `just boracle` runs the default bounded corpus while `just boracle-campaign` runs the measured stress lane.

`docs/developer-docs/memory-management/boracle/boracle-operational-oracle.mtf` is the permanent operational authority. It states the oracle's exact limits: the shapes it refuses, the reasons it reports and the places where it is deliberately stricter or more approximate than the reference.

Checkpoints on `boracle`:

| Phase | Commit |
| --- | --- |
| 0 Semantics | `2f46958c5` specify the bounded oracle operational semantics |
| 1 Straight line | `ce2688cfe` execute straight-line oracle problems |
| 2 Control flow | `b11cbf15c` enumerate branches and bounded loops |
| 3 Differential | `c0887ef86` classify static and operational disagreements |
| 3 Source replay | `99ab43de2` replay real compiled sources through the oracle |
| 4 Generate and reduce | `dc082a42e` generate, reduce and prove oracle problems |
| 5 Role transitions | `42ecaf8c2` retire holders when an alias state is replaced |
| 5 Destination roles | `ba19b59d9` install destination roles from established state |
| 5 Provenance | `51aaf9ca4` issue the provenance capabilities the reference derives |
| 5 Call boundary | `697336b77` end a call argument capability at its own effect |
| 5 Shape refusals | `7525595a4` refuse shapes the runtime graph cannot represent |

### Deferred from package 2

These are explicit non-goals of the completed package. Do not reopen them while implementing package 3 unless a new required finding depends on them.

* Per-holder capability retirement. A `Loan` row naming several distinct holders is refused as `MultiHolderLoan` because the static solver applies a row's uses and kills capability-wide, so there is no reference semantics to mirror. No producer emits one.
* Storage domains holding several distinct nodes. A repeated projection resolving to two distinct nodes is refused as `RepeatedProjectionChild`. The reference unions the repeated origins into one projected slot and the runtime graph holds one node per position, so modelling the union belongs to package 6.
* Loop generation widening. The oracle enumerates a bounded number of iterations and truncates; iteration-sensitive generations belong to package 4.
* Call summaries. `CallEffect` is opaque and a call argument capability ends at its own effect. Callee internals belong to package 5.
* The reference solver's shared-alias soundness candidate remains documented in its permanent reference authority. Its current correction/production-handoff status belongs to the living production companion.

### Deferred from package 1

These are explicit non-goals of the completed package. Do not reopen them while implementing the oracle unless a new required finding depends on them.

* CFG join of empty union nonempty argument origin state still unions to the nonempty set. `merge_state` widening belongs to package 4, loop generation epochs.
* Dynamic-index sibling overlap is unused in current producers. `PrecisionLossReason::DynamicIndex` exists but is not emitted. That belongs to package 6, or to refinement if a producer starts emitting precise dynamic-index origins.
* `ProvenDisjoint` rows against unknown registrations are not rejected at construction. No current emitter produces that shape.

### Future checked proof-budget proposal

The open proposal is a lexical proof-budget scope, currently called a checked block, that may let the compiler spend substantially more deterministic analysis effort on difficult borrow proofs.

The proposal is not accepted syntax and does not belong in the progress matrix. It must preserve:

```text
same safety rules
same runtime meaning
ordinary fast analysis first
deeper conflict-directed proof only when needed
```

The remaining packages should record whether a capability is suitable for:

```text
coarse analysis
normal conflict refinement
potential future deep refinement
```

They must not add checked syntax, wall-clock timeouts or a public solver switch. The shared integration requirements live in `checked-proof-budget-integration.md`.

The plans preserve the accepted compiler boundary: borrow validation consumes validated HIR, writes facts without rewriting HIR and does not decide lifetime topology, retained edges or physical memory strategy.

They also preserve the build-system boundary. Module scheduling and publication remain build-owned while normalized problem construction, reference solving, summary convergence and generated semantic work remain compiler-owned.

## Why this order

### 1. Typed provenance before more permissive experiments

Every later package needs a precise vocabulary for:

```text
same generation
may alias
must be disjoint
contains projected child
copied from
unknown because ...
```

That vocabulary now exists as `OriginRelations`. Later packages must use it rather than adding exceptions around a relatedness set.

### 2. An independent oracle before ambitious acceptance changes

Package 2 implemented the independent oracle. It executes small normalized problems using dynamic
generations and capabilities. It deliberately does not reuse Boracle's fixed-point or overlap
algorithm.

This gives the research process two useful results:

```text
static accepted + runtime conflict found
    -> likely soundness defect

all bounded executions safe + static rejected
    -> concrete precision opportunity
```

Bounded execution is not a proof for unbounded loops. The plan treats truncated exploration as inconclusive and uses the oracle for counterexamples, regression evidence and reduction.

The oracle may validate future deep-refinement acceptance deltas. It can never become the acceptance proof for a checked scope.

### 3. Conflict-directed refinement as the central production direction

This is the most important ambitious package.

The intended model is:

```text
cheap may-analysis
    |
    +-- no candidate conflict -> accept
    |
    v
candidate conflict slice
    |
    v
pairwise must-alias / must-disjoint refinement
    |
    v
bounded compatible state alternatives
    |
    +-- conflict disproved on every alternative -> accept
    |
    v
confirmed conflict with one path-compatible witness
```

This can retain a fast common path in the future production checker while using stronger proof only where conservative merging creates a candidate error.

It is also the main foundation for a possible checked tier. Refinement should record the effort needed to discharge a conflict and keep room for separate normal and deep deterministic state limits.

### 4. Loops after acyclic path refinement

Loop epochs add another correlation dimension. Starting them before the acyclic relation and refinement machinery is stable would mix two hard problems.

The loop package starts with a deliberately small domain:

```text
Current
Prior
UnknownMany
```

It also adds edge-specific last-use queries and honest witnesses for infinite no-use continuations.

A future checked tier may permit delayed widening or richer loop invariants, but bounded unrolling alone never proves unbounded safety.

### 5. Interprocedural work after local proof machinery

Per-result provenance, outcome-sensitive effects and recursive SCC solving all depend on a stable local relation model.

Under the [accepted runtime language rule](../../../developer-docs/memory-management/access-and-aliasing/access-and-aliasing.mtf#calls-and-receiver-methods),
whole mutable arguments and receivers reserve against competing mutation at
their written positions and activate exclusive access at dispatch. Projected
mutable arguments and receivers hold their captured cells exclusively from
their written positions. Future Boracle replay should model this baseline.
Only the proposed extension of two-phase reservation to projected places
remains a research goal.

A future checked caller may authorise more context-sensitive summary specialisation. Separate compilation and stable semantic summaries remain mandatory.

### 6. Aggregate and builtin storage semantics last

This package then uses the established relation, oracle, refinement and call-result vocabulary to model:

* Distinct supported aggregate projections and fixed-collection indexes; native result positions are not tuple fields
* Deep copies that preserve internal sharing
* Source/result graph independence
* `get`, `set`, `remove` and `clear`
* Preliminary detached-result provenance

It explicitly stops before allocation families, retained-edge cardinality, cleanup frontiers and REC selection.

Dynamic indexes remain conservative in the first package. A later deep-analysis experiment may investigate narrow index inequality facts without making general index solving part of ordinary borrow validation.
