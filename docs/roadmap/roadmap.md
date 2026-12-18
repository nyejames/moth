# Moth Roadmap

This is the main todo list and future design / implementation roadmap for Moth.

[Lappet](../../crates/lappet/README.md), Moth's native runtime and future package
infrastructure, has its own [roadmap](../../crates/lappet/roadmap.md),
[runtime design](../../crates/lappet/docs/design.md) and
[package-manager design](../../crates/lappet/docs/package-manager.md). Its work
happens in a separate isolated worktree and is not sequenced by this roadmap.
Compiler integration consumes delivered capabilities without resuming paused
compiler work. The compiler's exact package build selection and local library
foundations are a prerequisite before Lappet resumes its package work or native
readiness milestones. All user-facing tooling remains under `moth`.

The next major plans are kept inside [plans](./plans) and linked here in top to bottom order under the `Plans` heading.

Use the [Compiler Progress Matrix](../docs/progress/@entry.moth) for language, compiler, memory and backend status.
Use the [Packages and Builders Progress Matrix](../docs/progress/packages-and-builders/@entry.moth) for package and project-builder status.

---

# Plans

## Ongoing in parallel 

- [Release CI and open audit remediation](./plans/ci-and-open-audit-remediation-plan.md) - **ACTIVE.** Qualify macOS release packaging first, then fix verified open findings in bounded checkpoints without blocking independent work on design questions.

- [First-party Core and Builder package programme](./plans/packages/first-party-package-programme.md). Partially complete and underway. **PAUSED**

- [Boracle research](./plans/boracle-next-research-plans) and [production borrow checker development](./plans/production-borrow-checker.md): BC-06 B2 is accepted and supports C4 shared publication. Generated-relay targets remain unmet and unwaived. The owner deferred ordered width-12/16 work. Both optimisation proposals remain uncommissioned. Boracle research packages still need explicit activation. **ONGOING, RESEARCH RESTART PAUSED**

- [Collecting bad diagnostics examples to be improved later](./plans/bad-diagnostics-log.md): **ONGOING**

## Sequenced work


- [Const foundation integration](./plans/const-functions-evaluation-foundation-and-semantics-plan.md) - **Required before source cutover.** Verify profile-independent semantics, bounded const storage, C4 graph publication, C5 integration and production provenance/access on the actual syntax activation tree. Verify direct and re-exported callable-built named aggregates separately from exported collection graphs. Runtime static borrow checking remains separate from const dynamic access validation. The [completed preparation handoff](./evidence/frontend-preparation-findings.md#pre-syntax-closeout-and-syntax-activation-handoff) assigns the activation checks without claiming they passed.

- [Moth syntax migration](./plans/moth-new-syntax-implementation-plan.md) - **Active on `feature/wiring-official-handoff`. The plan status row tracks the current slice.** Phases 0-3 are recorded in the [activation baseline](./evidence/syntax-activation-baseline.md) and [handoff evidence](./evidence/syntax-phase-3-publication-and-operands.md). Phases 4-8 completed bracket receivers, local template evaluation, cleanup, ordinary folded maps and typed publication. Phases 8A and 8B prove and migrate structural template composition. Phases 9-12 coordinate control flow, unified Custom Types, MON, naming, regions and entry roles. Phases 13-14 reconcile the corpus and qualify one integrated cutover. Keep const-function map operations, closure execution, Channels execution and physical region delivery outside this change.

- [Structural template composition](../unified-bracket-construction-design.md#10-typed-slots) - **Next within the active migration, Phases 8A and 8B.** Prove the [HTML and CSS cases](./evidence/structural-slot-loops.md) with imported patterns. Then reserve `from` and `in`, migrate reads, guards and inserts and replace child decoration with typed collection loops. Keep ordinary slot types implicit. Require a bracketed collection type on every slot loop. Track [richer bodies](#expanding-slot-loop-bodies) separately.

- [Custom Types](./plans/custom-types-implementation-plan.md) - **Queued within the syntax cutover.** Activate the semantic work in syntax Phase 10, join MON in Phase 11 and qualify with Phases 13-14. In the coordinated syntax work, consume shared retained declarations and consolidate nominal identity, common fields, variants, anonymous values, defaults, const/runtime materialisation, mutation, named pattern places and repeated predicate loops. Ordered subjectless predicates reuse the same pattern and guard owners. Require an established receiver for every runtime anonymous literal node, preserving declaration-owned children and const-owned identities with eligible runtime materialisation. Implementation consumes the delivered bounded const graph, production provenance/borrow and compact typed-construction capabilities on the primary development branch. Callable grammar and corpus migration stay with the syntax coordinator. Closures, Channels execution and full Wasm aggregates retain their own gates.

- [Shared frontend preparation after syntax](./plans/frontend-preparation-after-syntax-plan.md) - **Required immediately after the coordinated cutover.** Complete exact prerequisite facts, selected const receiver signatures, declaration-owned defaults and remaining D1/D2 obligations. Consolidate redundant pre-trait readiness without dropping validation. Reassess whole-body fragments and the smaller collection-item/map-key handoff against the delivered grammar, then close shared-consumer, lifetime, deletion and measurement work. The syntax coordinator still owns parser consolidation required by its cutover.

- [Remaining const-function work](./plans/const-functions-evaluation-foundation-and-semantics-plan.md) - **Paused until the required preparation checkpoint.** Preserve local and imported immutable receiver delivery, finish remaining Phase 5 obligations, decide stepped-loop support and finish package workloads and final integration. These phases do not block syntax. Selected fixed-capacity signature readiness belongs to post-syntax preparation.

- [Constraint contracts in callable heads and statements](./plans/constraint-contracts-migration-plan.md) - **Accepted design, queued** after the coordinated syntax, shared frontend preparation and remaining const integration. Adopt the [constraint contract design](../constraint-and-structured-comments-design.md): use `must NOT_FAIL`, `must NOT_USE_FAST_MATH` and `must NOT_SUSPEND` in callable heads and trait requirements, and the two numeric constraints on complete statements. Protect exact constraint names through semantic resolution, separate required guarantees from proven effects and retain nested callback contracts. Keep `$fast_math` as a preceding behaviour modifier. Closure execution and suspension proof retain their separate delivery gates.

- [Structured documentation and template head comments](./plans/structured-comments-migration-plan.md) - **Accepted design, queued after constraint contracts.** Replace `$doc` with `--[...]` documentation in code. Support balanced line comments in template heads. Remove `$note` and `$todo` and keep TODOs ordinary comment text. Preserve body text and reuse compile-time documentation folding.

- [Constrained closures](./plans/constrained-closures.md) - Queued after the coordinated grammar, unified Custom Type construction/publication, pattern-place capabilities and retained `must` contracts. Reuse ordinary callable bodies for contextual callbacks with complete result/error contracts, finite nested receiving signatures and ordinary input defaults. Deliver call-bounded callbacks and owner-retained handlers, including declared common/payload slots and borrowed slot captures. Exposing either form requires validated call effects, independent callable control/numeric ownership and borrow evidence. Retention also requires verified lifetime and cleanup across module boundaries. Consume the delivered shared grammar and nested guarantee contracts. Prove callback requirements on admission, forwarding and replacement and supply the shared non-suspension evidence before invocation is supported.

- [Compile-time file selection and generated routes](./plans/compile-time-file-selection-and-generated-routes-plan.md) - Queued after the coordinated syntax, Custom Type and const preparation work. Generalise the attached `::` path selector without changing exact package builds. Give module-owned files explicit representations and one-directory collections. Let a directory entry contribute checked static pages and files through the HTML builder.

- [Typed builder SDK for static content](./plans/typed-builder-sdk-plan.md) - Queued immediately after the HTML route proof. Expose exported nominal receivers, ordered folded data, logical schemas and source diagnostics. Prove an external Rust catalogue builder before any guest execution. Mothagy can use this checkpoint for a first content-only experiment.

- [Resource-only roots](./plans/resource-only-roots-plan.md) - Queued after explicit file selection, direct collections and static output planning. Add scoped, comment-only `@resources.moth` markers. Share raw files through the existing selectors while protecting semantic sources and retaining one resource identity per logical asset.

- [Core Math fast counterparts](./plans/core-math-fast-counterparts-plan.md) - Queued after resource-only roots: Evaluate and implement a small, benchmark-justified set of explicit `fast_*` Core Math helpers, including the distinct `fast_hypot` algorithm. Reuse trusted package contracts, the migrated constraint verifier and existing lowering machinery without changing ordinary Math.

- [Official foreign-binding trust and constraint evidence](./plans/official-foreign-binding-trust-and-constraints-foundation-plan.md) - Queued: secure the compiler-controlled distinction between user foreign packages and approved vendored implementations. Extend the existing Core-only per-callable evidence through registration, linking and public summaries so `must NOT_USE_FAST_MATH` and `must NOT_FAIL` remain accurate across foreign calls.

- [Reusable generics, type-parametric Core bindings and file-backed JS/WAT](./plans/generics-core-bindings-and-file-backed-js-wat-plan.md) - Queued. Replace declaration-local `type` with file-private declarations such as `Item = ANY`, `Number = NUMERIC` and `Textual = DISPLAY_TEXT`. Use `=` and one limit. Only the builtin trait `ANY` admits all eligible types automatically. Release `type` in Moth and MON. Deliver closed numeric-family limits, bounded nested-call context, trusted scalar-parametric Core bindings and file-backed JS/WAT implementations. Deliver generic min, max, clamp and uniformly fallible abs. Consume exact numeric semantics and existing backend capabilities without waiting for the later mixed-Wasm implementation.

- [Static trait field requirements](./plans/static-trait-fields-plan.md) - Queued after reusable generic limits. Extend explicit conformance with exact common fields and ordinary projected access. Keep trait values out of this work.

- [Trait composition feasibility](./plans/trait-composition-checkpoint.md) - Design checkpoint only. Test [static composition](../trait-composition-design.md) with ordinary packages. Keep runtime selection of immutable compositions as the intended semantics and direct specialisation as an optimisation. Defer implementation pending evidence and safety proofs. Later work can proceed if this waits.

- TODO plan: Custom Type layout directives. Consume the delivered numeric scalar sizes, natural alignment and element strides. Define compiler-owned $layout contracts, permitted field types, aggregate alignment/padding, target validation and semantic/interface fingerprints before physical memory-layout decisions and Wasm aggregate lowering consume them. The nominal type model stays unchanged.

- [Final memory design and Channels compatibility brief](./plans/final-memory-management-redesign-and-implementation-plan.md#pre-channels-design-and-safety-foundation-checkpoint) - Reconcile the canonical memory model with accepted Channels V1, consolidate the memory work items and freeze the production semantic/physical handoff before implementation.

- [Memory safety foundations](./plans/final-memory-management-redesign-and-implementation-plan.md#pre-channels-design-and-safety-foundation-checkpoint) - Deliver production borrow/last-use, provenance, retention and mandatory local/link lifetime topology proof plus the conservative validated JS memory handoff. Review and validate before Channels activation. Boracle research informs this work; no alternate channel checker.

- [Channels V1](./plans/channels-v1-implementation-plan.md) - Deliver structured function-owned tasks, inferred suspension, typed channels, bounded buffering, selection, cancellation, error propagation, host-integrated HTML-JS and a validated portable Wasm handoff. Consume delivered Custom Type message construction, repeated statement predicates, shared arm grammar and memory safety foundations. Consume the parsed `when` arms of a subjectless `if` statement for fair atomic offers with an optional nonblocking fallback. Ordered `case` predicates keep their required fallback. The Channels runtime owns stream-draining, suspension, exhaustion and invocation joins. Extend the shared `NOT_SUSPEND` proof to these delivered effects. Plain scopes add no task join. No full-control collector-free or full Wasm implementation prerequisite.

- [Memory management implementation](../developer-docs/memory-management) - Review the delivered Channels runtime and its lifetime/cleanup facts, then complete physical memory planning, declared-region and REC lowering, precision and collector-free verification before full Wasm backend implementation. Reuse the completed memory safety foundations. Declared regions consume the syntax coordinator's `$region name` attachment and retained body structure. Memory phases 7-8 own placement, per-body lifetime metadata and exit requirements. Phases 9-10 validate physical plans and deliver runtime activation and cleanup, while plain scopes retain their ordinary lexical meaning.

- Large review and tidy up of the core documentation. Reduction of bloat, repetition and redundant or verbose terminology to tighten them up. This is sequenced here due to a large number of features having been implemented that are close to the final feature set for Moth, and its worth trimming the compiler design and build system design docs down particularly around that hardened design state. The Cheatsheet and advanced user facing language docs also need attention.

- [HTML mixed JavaScript and Wasm backend](./plans/html_project_backend_wasm_final_implementation_plan.md) **Plan needs major review before activation** - it is very stale and old compared to current compiler state and a full review of the wasm backend implementation and final direction needs to be done before this activates. 

- [Native Wasm embedding](./plans/native-wasm-embedding-plan.md) - Queued compiler work. Reuse structured Wasm lowering and validated memory plans for selected facade exports, native imports and a matching host manifest. Lappet owns real game and server execution under its separate [application integration gate](../../crates/lappet/roadmap.md#7-connect-real-moth-applications).

- TODO plan: Structural feature selection and config-only feature declarations. Add pre-graph $feature source selection, declared feature names, builder identity predicates and selection-aware graph/interface/cache validation. Promote this to a hard prerequisite before enabling multi-builder projects.

- TODO plan: Moth-native MON integration and static asset builder. Schedule after every roadmap item listed above this entry. Consume the standalone `moth-mon` codec, its expanded numeric schemas and shared `moth-lexical` policies for compiler-owned `$mon` convenience, automatic schemas from ordinary Custom Types, checked anonymous custom value generation, explicit source encode/decode operations and backend integration. Consume the coordinated source/codec support for the empty map `[=]`, common-plus-payload schemas, prepared defaults and contextual `::Variant` construction. Complete remaining source parity for Unicode escapes. Add the static `.mon` project builder through normal output ownership. Exact directive and command syntax remain design work. Standalone Rust availability delivers none of these source/runtime or builder capabilities.

- [Built-in testing and test modules](./plans/built-in-testing-and-test-modules-plan.md) - Late priority, after the final `$export` directive and support-package model: reserved `tests/` source modules, scoped test-only `@package.moth` support exports, `$test` functions and the `moth test` runner. The plan records accepted boundaries and the implementation-time contracts still to settle.

- [contextual constants - design draft](./plans/html-builder-contextual-constants-draft.md) - look at reopening this later.
contextual constants are useful for things like components that want to use builder compile time info at the point of their actual use (e.g canonical page url).

- [Verified constraints with Moth predicates](../verified-constraints-proposal.md) - **Pending design, reopen in late beta after built-in testing.** Explore user-authored ALL_CAPS constraint declarations with typed Bool predicate bodies, ordinary module/package selection and `must` application. Try the scalar proof and counterexample witnesses before settling the final design. Consider parameterised specifications and richer mathematical properties later. This is a design review point, not a scheduled implementation or prerequisite for the builtin constraint migration.

## Adding and maintaining plans

This roadmap owns the normal serial order. A plan owns its own work and nothing else. Mark a plan as active after the plan bullet point itself, don't create a new heading or move the plan bullet elsewhere.

**Name prerequisites, do not link them.** State what must already be delivered and what it gives you - "extensionless dependency clauses and the retained path syntax table", not a path to the plan that built them. A plan file is a work item with a short life. Naming the capability keeps a plan readable after its prerequisite is gone, and lets the chain be reordered or have new work inserted without editing every downstream plan.

**Do not pin a commit before work starts.** No baseline SHA in a status block. A plan that has not begun has nothing to be a baseline for, and the pin is stale by the time anyone reads it. Establish the baseline when the plan activates and keep it in the working notes, not the committed file. Referring to a specific commit is fine once work is underway or complete, where it records what actually happened.

**Keep the status block small.** Status, current slice, blockers, next action. Blockers name the missing work, using the same capability wording as the prerequisites. Everything else belongs in Git history.

**Delete a plan in the commit that completes it.** Do not mark it complete and commit that, then delete it later - the intermediate state is a file that claims to be work and is not. Removing it in the completion commit means the commit that finished the work is also the commit that retired the plan, so Git history alone answers "when did this land". A deleted plan is recoverable if it is genuinely needed again.

**Do not cite a plan from another plan.** When two plans genuinely share a contract, that contract belongs in a canonical document under `docs/docs/` or `docs/*-design.md`, and both plans point there. If it is not stable enough to be canonical, it is not stable enough for another plan to depend on the wording.

**Package programme exception.** The umbrella and package-level plans under `docs/roadmap/plans/packages/` are living implementation companions rather than ordinary short-lived plans. They may link one another and specialised package implementation plans in that directory. Package-level plans remain after a current version completes so later work retains implementation rationale, quirks and blockers. Completed checklists should be removed or compressed. A specialised one-shot plan may still be retired after its durable decisions and follow-ups move into the living package plan. Canonical package documentation remains the semantic authority. The main roadmap links only the umbrella programme, and the normal deletion and no-plan-link rules still apply everywhere else.

**Borrow-checker/Boracle living-companion exception.** The production implementation tracker remains after individual patches land and may cross-link the Boracle research handoff for navigation. They are the ongoing parallel work under one roadmap entry. Only the production tracker owns live Stage 6 implementation status, accepted production implementation choices, borrow performance evidence and actionable Boracle-to-production follow-ups. Canonical memory and compiler references still own language semantics and stage contracts. Do not duplicate this tracker in roadmap deferred notes or the progress matrix.

---

# Deferred design and follow-ups

This is a bunch of notes for work that will likely be picked up in the future, but has no set design plan yet.

## Immutable collection results from statement loops

Typed bracket loops collect ordered output. Full statement loops can build a collection with ordinary mutation and early exits. An immutable collection result from a full statement loop remains an unaccepted design question. Reopen it only with a concrete case that needs statement-level control flow and cannot be expressed clearly by either form.

## Never return proof follow-ups

Accepted `-> !` body proof covers false assertions, explicit Never calls,
normalised-true loops with no reachable self-targeting break, lexical scopes,
branches and exhaustive matches. These extensions remain:

- direct and mutual recursion proof for declared Never bodies
- richer data-flow proof of permanently true runtime loop conditions
- broader deterministic structural, SCC or whole-program non-termination proof

They may accept more correctly declared `-> !` bodies later. They are not a
path to first-class Never values, bottom coercion, value-position Never calls
or implicit ordinary-call divergence. The progress matrix keeps the same gaps
on the Never return contracts row.

## Expanding slot loop bodies

Keep V1 limits visible in progress and diagnostics. Track constant signed steps and nested unresolved loops here if either misses its separate parity and cost checks. Aim to bring slot loops closer to ordinary collection loops. Prove portable field reads and conditions first. Extend to computed expressions, private calls, nested iteration and dynamic steps as shared expression support permits. Require consistent local and imported behaviour, correct effect order, donor diagnostics and measured storage and evaluation costs before relaxing each limit. Revisit the architecture if that requires copying executable bodies per use. Ordinary loops over available collections keep their current capabilities.

## Builder slot and template constraints

Runtime top-level named builder slots remain unsettled. Direct const root inserts
supply the builder's declared destinations. The queued HTML `routes` destination
accepts `[Route]`. Its pages still receive explicitly rendered `String` bodies.
General nominal sequence destinations follow through the public SDK.
A nested trait composition is a language receiver inside a value. Registering
a root never changes the type of a nested argument.

A stylesheet insert contributes one tracked CSS origin and head deduplication compares each complete rendered
contribution. Multiple resources per stylesheet insert and finer head
deduplication remain open.

An imported insert declared with a collection type fills a matching ordered
slot. An imported text insert still fills only character-text slots. Routing
its operands into an ordered receiver needs receiver-dependent facts the public
pattern does not carry, such as numeric intake and element versus splice roles.
Keep this extension separate from slot loops. CSS utilities still target a
text style slot even when another slot in the same wrapper collects strings.

`$required` is a later candidate whose value and exact behaviour need
reconsideration. `$unique` is deferred. Neither is accepted or implemented.
Loop-level uniqueness is excluded. Const-function implementation stays separate
from builder slots.

## File selection and static route follow-ups

- Consider `Utf16` only when a real input needs it. Specify byte order, BOM
  handling and malformed-input behaviour before adding another decoder.
- Keep direct collections to a single `*.ext` component. Richer search needs a
  readable traversal design with explicit scope and dependency tracking.
- Treat binary generated outputs separately from reading `[Byte]` and copying
  original assets. Decide how authors supply bytes and how builders serve them.
- Runtime routing, server-rendered requests and client-side navigation need
  separate builder contracts. Static outputs require no runtime router.

## Compiler data-layout follow-ups

Revisit these compiler representation and tooling capabilities only when their stated evidence or design prerequisite is met. Remaining source-facing diagnostic wording issues are collected in the bad-diagnostics log. The compiler-identity serialisation capability is distinct from persistent build artefact formats and precompiled package caches listed under genuinely deferred items below.

| Capability | Re-entry criteria |
|---|---|
| Process-isolated compiler workers | A separate tooling or reliability plan is justified by evidence that thread isolation is insufficient. |
| Persistent serialisation of `SourceId`, `PathId`, token or diagnostic IDs | A persistent artefact format defines canonical identities and remapping. Never serialise process-local IDs directly. |
| Persistent or incremental source database and token reuse | Source-hash ownership and incremental invalidation are defined. |
| Source snapshot compression or memory mapping | Retained source bytes are a measured top memory owner, a separate design is approved, and platform and lifetime policies are specified. |
| Terminator-based span encoding | A new exact constant-time design passes every architecture gate and materially beats exact overflow storage. |
| Token records below 8 bytes | Token shape becomes a measured common-memory hotspot. |
| Procedural or build-script diagnostic schema generation | The current `macro_rules!` schema becomes demonstrably unmanageable. |
| Broader compiler-wide ID bit packing | Each domain has a formal bound and measured retained-memory pressure. |
| Cross-build or context diagnostic deduplication or caching | Repeated frozen reports are a material report-storage cost, with stable identity and invalidation specified. |
| Full LSP protocol, incremental documents and cancellation | A separate tooling plan consumes the source, report and worker architecture. |
| CLI/LSP diagnostic display limits and an all-generated-errors view | A separate presentation or tooling plan consumes the delivered bounded recovery, module allowance, work guard and stop metadata. [Build design](../build-system-design.md#diagnostic-budgets-and-scheduling-cutoff) and [project config](../docs/project-structure/project-config.mtf#diagnostic-limits) stay the permanent compiler contracts. Display limits stay separate from analysis, and a view never promises code the compiler skipped. |
| Further path cold-store packing | A later retained-memory profile identifies cold path-node storage as a material owner; traversal layout remains a separate AoS/SoA question. |
| Token cold-store packing | Formal token-record bounds and aggregate retained-memory evidence show that cold token data are material; keep the 8-byte token shape until both conditions hold. |
| Extended-span deduplication | The verified `LocalSpan` split (`L=10`) remains the baseline (661,044 spans, 355 extended rows / 2,840 B); revisit only if a retained-memory profile shows repeated extended-span rows are still material. |
| Compiler source `SourceRecord` hot/cold split | A profile shows cold fields measurably pollute common source-record access. |
| Path-node AoS/SoA | A traversal profile shows path lookup is a hotspot; merge/remap timings alone are insufficient. |
| Diagnostic extra/list packing | Cold diagnostic side data become material in retained reports. |

## Optional catch tooling advisory

Future LSP tooling may offer an optional infallible-catch advisory after failure-summary
convergence. Keep it separate from compiler warnings and source acceptance. Authored safety
catches remain legal without an actual failure producer, and every handler still receives normal
validation before unreachable executable work disappears. Consume the same
[permanent tooling boundary](../docs/design-scope/deferred-and-outside-scope.mtf#numeric-and-generic-extensions).

## Collector-free memory implementation

Canonical memory design lives under [the memory management design docs](../developer-docs/memory-management).

Two temporary memory implementation plans remain in the tree. The pre-Channels design closure consolidates their remaining work and divides semantic safety foundations from later physical memory planning. They are work items, not design authorities:

- [Final memory-management redesign](./plans/final-memory-management-redesign-and-implementation-plan.md) - temporary implementation plan covering analysis, region and planning sequencing
- [Retained Edge Counting](./plans/retained-edge-counting-design-and-implementation-plan.md) - temporary implementation plan covering REC analysis, the two-bit handle ABI, counters and lowering sequencing

Where a temporary plan and a permanent authority disagree, the permanent authority wins.

## Code-block highlighting follow-ups

The built-in `$code` formatter now supports generic and plain-text blocks plus Moth,
JavaScript, TypeScript, Python, Rust, shell, HTML, Markdown, TOML, JSON, YAML, CSS, C and
SQL profiles on one shared role palette. The current baseline includes:

- an allocation-conscious single-pass byte-slice scanner
- compiler-owned Moth source-word classification
- maximal-munch Moth operators
- a general language-neutral palette shared by every profile
- bounded Moth lexical and contextual roles for contracts, functions, directives, paths and `io`
- plain Moth template bodies around highlighted heads and interpolations

Future formats should extend the single `CodeLanguage` owner in
`src/compiler_frontend/ast/templates/styles/code.rs`, including its aliases, comment syntax,
keyword/type rules, supported-values diagnostic and focused formatter tests.

Suggested extension order:

1. C++, Go and Java when real documentation needs justify maintaining their highlighting
   profiles.

Prefer the conventional short and long aliases where both are widely used, such as `cpp`/`c++`.
Only add a profile when its language-specific rules improve on the generic formatter; preserve
HTML escaping and add tests for aliases, comments, keywords and the rendered span classes.

Directive-aware body highlighting, such as colouring a `$code` or `$md` body by the language its
directive will format, remains deferred. Full semantic or editor grammar
parity stays owned by editor tooling, not the compile-time formatter. The built-in formatter never
performs semantic symbol resolution or syntax diagnostics.

## Genuinely deferred items

- final builder selection syntax and a possible Moth-native build script system
- package acquisition, admission and registry work is tracked only in the [Lappet roadmap](../../crates/lappet/roadmap.md)
- persistent build artefact formats and precompiled package caches, separate from process-local compiler identity
- explicit output transformation pipeline syntax
- cross-page browser chunk sharing beyond physical variant reuse
- direct normal-sibling dependencies if real project evidence justifies them
- UI event delivery, subscription teardown and redraw scheduling beyond the constrained callback surface
- additional builder compositions and capability surfaces within the official native-Wasm and browser JavaScript/Wasm execution families
- profiling-backed frontend optimisations and the deferred post-TIR template investigations linked above
- future Component Model integration
- external non-scalar constant design: string slices, collections and opaque-type external constants in const contexts
- private const and config follow-ups: temporary-local reduction and constant propagation
- `moth new` follow-ups: non-interactive `--default`, template selection, project type aliases, richer scaffold presets and optional package or dev tooling setup
- benchmarking and profiling deferred tooling: CI performance gates, public dashboards, source-backed package HIR caching, ownership, drop and ABI specialisation, JS minification and tree shaking, package-manager caching, broad Criterion benchmark suites, tracing and allocation profiler integrations, and tracked-summary counter expansion

## UI event delivery

Constrained closures cover explicit reads and synchronous callback invocation after the coordinated grammar and Custom Type capabilities are delivered. Browser event delivery, cancellation and redraw scheduling belong to the consuming runtime or library. A closure that returns a message supplies an ordinary value for that consumer.

## Hash map follow-ups

Retain scalar keys and `String` keys. The remaining work includes

- Wasm runtime and lowering for the builtin map
- possible read-only map iteration without custom equality, custom hashers or mutable entry APIs

User-defined hashing and key conformance remain separate design questions.

## Collection follow-ups

After fixed collection type constraints:

- default-fill construction for repeated `none` or zero values
- explicit fixed and growable conversion through `copy` after cast and copy hardening
- growable initial-capacity hints only if future backend work shows they are useful

Separately deferred:

- HTML-Wasm collection lowering, owned by the [HTML mixed JavaScript and Wasm backend plan](./plans/html_project_backend_wasm_final_implementation_plan.md). Future collection lowering must preserve infallible growable push, fallible fixed push and delivered compact numeric/Byte scalar strides. Scalar storage support does not imply completed aggregate allocation or collection runtime support.

## Trait ecosystem follow-ups

The [field and composition design](../trait-composition-design.md) separates
exact field requirements from heterogeneous composition. Keep
[standalone trait values](./standalone-trait-values.md) outside the sequence.
Reopen Level 1 only for a demonstrated gap in an ordinary package. Indexed
selection (Level 2), first-class storage and forwarding (Level 3) and
runtime organisation of frozen values remain research. None blocks the SDK,
composition review or native embedding.

Keep the remaining work separate.

- static non-method requirements beyond common fields, if justified
- compiler-owned builtin conformance facts
- diagnostics and tooling polish
- broader standard trait taxonomy with explicit static conformance

## Time package follow-ups

After the first `@core/time` JavaScript slice:

- civil and calendar types (`Date`, `TimeOfDay`, `DateTime`, `TimeZone`, `ZonedDateTime`, `Period`)
- Temporal-backed JS calendar behaviour once runtime and polyfill policy is clear
- locale-aware formatting and parsing
- local time-zone lookup
- timers, sleep and intervals after the Channels V1 task runtime is available
- browser animation-frame integration in a web-specific package rather than `@core/time`
- Wasm and native lowerings
- higher-precision or nanosecond timestamp representation only after its own package contract is accepted. Fixed-width numeric support alone does not change Duration or Timestamp representation

## Deferred package-system follow-ups

After the canvas reachability refactor:

- JS-backed external package APIs
- Wasm implementations for JS-backed packages such as `@builder/web/canvas`
- current reachability is artefact-planning correctness, not general JS tree shaking or minification

Public export routing delivered one optional facade-relative destination per `$export` target. These related designs stay deferred and unauthorised by that feature:

- a broader `$export` facade-boilerplate redesign
- multiple public destinations or alias lists on one target
- distinct targets sharing one public leaf across routes in one facade, which local-name rules block today
- whole-namespace forwarding
- recursive source namespace or member access such as `html.tables.cells`

Revisit these only with real use cases and a separately accepted design.

## Source-package JavaScript provider identity

Build-system provider discovery and HTML JavaScript linking own this deferred
slice for source boundaries without an exact external build identity. Exact
ObVer builds already use distinct provider output mounts. Other source
boundaries that provide different bytes at the same logical `binding.js` path
can still collide. The [retained collision report](./evidence/js-import-linking-and-failure-reporting-review.md#independent-provider-identity-collision)
owns the reproducer and baseline comparison.

Carry the existing canonical stable source-package identity through the provider request, binding
identity, runtime-import identity and provider resource origin/output placement. Reuse the
injective package-prefix owner, preserving project-local output policy, alias independence and
distinct byte sources. Skipping duplicate registration cannot preserve both implementations.

Acceptance requires distinct providers for project/package and two-package same-path inputs,
correct canonical ID resolution, exact runtime values from both providers, normal output-conflict
reporting and deterministic provider/wrapper order across legal creation and registration orders.
This work remains deferred and does not reactivate paused programmes.

---

# Future Design Notes

## Open language questions

These are design questions. Keep them out of the implementation matrices
until their contracts are settled.

- Keep automatic interpolation and map-key eligibility separate. Extending
  either to Custom Types needs its own evidence rules. Another literal body
  representation such as `[Byte]` would need its own grammar. Only the
  compiler can defer character contributions.
- Revisit default selection for an inline anonymous variant only with a
  concrete use case. Primitive-backed nominal wrappers and references to
  monomorphic, non-capturing named functions are independent questions.
  Transparent aliases preserve identity.
- Decimal ranges, rounded scale changes, lossy binary-float conversions,
  bitwise operations, explicit wrapping controls and byte-buffer encoding
  APIs each need precise behaviour. Grouped handlers, rewind, richer
  effects and assertion trap optimisations remain exploratory.
- [Proof-budget research](../developer-docs/memory-management/checked-proof-budget-research/checked-proof-budget-research.mtf)
  considers deeper static analysis. It reserves no source syntax. Preserve
  the same safety rules and runtime behaviour at every analysis budget.

## Boundaries for deferred work

- Structural feature selection uses bootstrap-known input and builder
  identity. Diagnose unknown names separately from disabled features.
  Specify predicate syntax, nesting and configuration declarations before
  activation. Skipping an inactive region needs reliable structural and
  template boundaries even when its directives are unavailable. Ordinary
  `$config` values and static `if` cannot prune declarations or imports.
- Layout constraints preserve nominal identity. C field order alone cannot
  define an ABI, and splitting fields into arrays requires separate design.
  Keep test-root purpose separate from `$export`. Custom metadata is open.
  The `project` schema stays closed.
- The [generics plan](plans/generics-core-bindings-and-file-backed-js-wat-plan.md)
  owns closed numeric capabilities, immediate concrete context for nested
  calls and type-parametric bindings. Preserve real division, decimal scale
  and declared failure boundaries. Avoid body-inferred limits, arbitrary
  result-based inference and conditional generic error signatures.
- Moth-native MON should share lexical policy, constructor syntax and the
  standalone codec. Keep traversal and escape decoding local to MON. The
  integration covers schema derivation, checked anonymous values, explicit
  encoding and decoding, `$mon` and static assets. Dynamic schemas, streaming,
  binary formats, borrowed public views, graph identity, automatic migrations,
  custom serialisation hooks, field transforms and byte-canonical output
  need separate use cases.

## Possible additional constraints

The [constraint contract design](../constraint-and-structured-comments-design.md) separates the queued builtin `must` migration from [named mathematical proof research](../verified-constraints-proposal.md). Reopen the latter at its late-beta review point above. User-authored constraints remain pending design. The migration authorises no new proof syntax, solver or extensible verifier.

The delivered Alpha constraints foundation implements `$fast_math`, `$safe_math`
and `$infallible`. The queued migration retains `$fast_math` as a mode and
replaces the guarantee spellings with `must` contracts. Its accepted scope need not grow into a general effects system. Future restrictions require their own design and cost justification,
not reserved syntax or speculative compiler machinery.

Explore purity, absence of IO and possibly absence of wrapping later. These remain future
design only. A no-wrap restriction could allow fast trapping arithmetic while
prohibiting possible modular overflow. Its exact proof rules are open. Purity
needs a contract for observable mutation, ambient reads and nondeterminism.
Isolate side-effect origins in designated compiler- or builder-provided
packages with explicit trusted contracts. Arbitrary opaque foreign code cannot
establish absence guarantees. Moth-source packages remain analysable through
ordinary canonical summaries.

`$fast_math` is accepted portable fast semantics, not unchecked host
arithmetic or a general wrap-or-trap control. Its source contract lives in the
[constraints reference](../docs/directives/constraints.mtf). The progress
matrix should retain a labelled future-design reminder, separate from accepted
implementation rows. No new builtin constraint names or source permissions are accepted for these properties. Review the stability of the unqualified builtin vocabulary before beta. Preserve the restriction-oriented name **constraints**.

## Optional post-semantic ordinary-function folding (low priority)

Release-only AST ordinary-call speculation has been removed. Optional whole-function
folding remains an intended future optimisation, not a current implementation
commitment. It must begin only after mandatory semantic
verification and must not change authored control flow, constraint verdicts, static
selection, borrow/lifetime legality, diagnostics, semantic HIR or public interfaces.

Revisit this only if matched benchmarks demonstrate a material compilation or runtime
benefit beyond the optimisations provided by Wasm/backend tools, and justify the
retained compiler machinery and profile costs. It may consume a derived executable
representation instead of mutating validated semantic HIR. Required const-function
execution, deterministic pure eager folding and TIR remain separate Stage 4 features.
