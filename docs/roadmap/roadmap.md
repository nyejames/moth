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

- [First-party Core and Builder package programme](./plans/packages/first-party-package-programme.md). Partially complete and underway. **PAUSED.** The accepted Core HTML/CSS v1 slice separately requires complete HTML escaping, template and name correctness, resource and route qualification and HTML-JS runtime support before activation.

- [Boracle research](./plans/boracle-next-research-plans) and [production borrow checker development](./plans/production-borrow-checker.md): BC-06 B2 is accepted and supports C4 shared publication. Generated-relay targets remain unmet and unwaived. The owner deferred ordered width-12/16 work. Both optimisation proposals remain uncommissioned. Boracle research packages still need explicit activation. **ONGOING, RESEARCH RESTART PAUSED**

- [Collecting bad diagnostics examples to be improved later](./plans/bad-diagnostics-log.md): **ONGOING**

## Sequenced work

- [Compile-time file selection and generated routes](./plans/compile-time-file-selection-and-generated-routes-plan.md) - Next in sequence. Reuse the qualified syntax, Custom Types, const preparation and typed entry destinations. Generalise the attached `::` path selector without changing exact package builds. Give module-owned files explicit representations and one-directory collections. Let a directory entry contribute checked static pages and files through the HTML builder.

- [Typed builder SDK for static content](./plans/typed-builder-sdk-plan.md) - Queued immediately after the HTML route proof. Expose exported nominal receivers, ordered folded data, logical schemas and source diagnostics. Prove an external Rust catalogue builder before any guest execution. Mothagy can use this checkpoint for a first content-only experiment.

- [Resource-only roots](./plans/resource-only-roots-plan.md) - Queued after explicit file selection, direct collections and static output planning. Add scoped, comment-only `@resources.moth` markers. Share raw files through the existing selectors while protecting semantic sources and retaining one resource identity per logical asset.

- [Core Math fast counterparts](./plans/core-math-fast-counterparts-plan.md) - Queued after resource-only roots: Evaluate and implement a small, benchmark-justified set of explicit `fast_*` Core Math helpers, including the distinct `fast_hypot` algorithm. Reuse trusted package contracts, the migrated constraint verifier and existing lowering machinery without changing ordinary Math.

- [Official foreign-binding trust and constraint evidence](./plans/official-foreign-binding-trust-and-constraints-foundation-plan.md) - Queued: secure the compiler-controlled distinction between user foreign packages and approved vendored implementations. Extend the existing Core-only per-callable evidence through registration, linking and public summaries so `must NOT_USE_FAST_MATH` and `must NOT_FAIL` remain accurate across foreign calls.

- [Structural trait conformance](./plans/structural-trait-conformance-plan.md) - **Accepted design, queued.** After trusted binding evidence, match exact common fields and public methods at use, including builtin operations and applied generic instances. Standardise map `length()`. Preserve nominal types and static calls. Replace claims, markers and user incompatibilities. Reserve exclusivity for compiler-owned conversion pairs with dedicated diagnostics. Carry selected members across packages.

- [Reusable generics and trusted Core bindings](./plans/reusable-generics-and-core-bindings-plan.md) - **Accepted design, queued.** Consume structural matching. Introduce `Item = {}`, `Textual = DISPLAY_TEXT` and independent required trait inputs on ordinary free functions. Keep linked results named. Release `type` in Moth and MON. Deliver closed numeric families, bounded call context, explicit nominal receivers and trusted scalar binding instances.

- Generic receiver provenance - **Queued.** Start after structural matching and reusable generics have replaced the Alpha trait and generic paths, and before bounded generic scaling measures the result. Recheck the [reported cases](../bug-reports.md#a-generated-body-forgets-which-generic-parameter-a-receiver-came-from) in the delivered syntax. A generated body must keep the requirement that checking the generic body selected for each call, including calls through locals, loop items, captures, closure inputs and fields. Prove that named inputs keep their order and guarantees still apply when the method is local, imported or re-exported.

- Bounded generic scaling - **Queued.** Start after structural matching and reusable generics have replaced the Alpha generic paths, and finish before the work below that uses them. Rewrite the [reported case](../bug-reports.md#many-distinct-generic-types-compile-far-worse-than-linearly) in the delivered syntax. Measure release `moth check` time, peak memory and work per stage at 20, 40, 80 and 160 distinct bundles. Compare them with matched files that share one generic type or use no bounds. Remove the repeated work this finds, then add a scaling check for distinct bundles. Keep the existing `generic_scaling` benchmark, which covers many uses of shared generics.

- [File-backed JavaScript, WAT and generic Core Math](./plans/file-backed-js-wat-and-core-math-plan.md) - **Accepted design, queued.** Consume concrete binding contracts. Share annotation semantics, validate adapters and execute scalar WAT through real imports. Deliver generic min, max, clamp and uniformly fallible abs before general mixed-Wasm work.

- [HTML template prerequisites](./plans/html-template-prerequisites.md) - **Accepted design, queued.** Fully implement `$escape_html` over composed text, preserving deferred resource and route identity until placement. Resolve the relevant template correctness and publication gaps and qualify the accepted Core HTML/CSS surface against delivered generated routes, released `type`, the template prelude, supported static paths and HTML-JS runtime support. This is a hard prerequisite for that package slice, not package activation. Experimental HTML-Wasm runtime gaps limit backend support only. Escaping and isolated bug fixes can be scheduled earlier with their compiler owners.

- [Trait composition feasibility](./plans/trait-composition-checkpoint.md) - Design checkpoint only. Use the delivered structural field evidence, reusable limits and second builder to test [immutable compositions](../trait-composition-design.md). Runtime selection of a whole composition is the proposed behaviour. Direct specialisation is optional. Later work can proceed if this waits.

- TODO plan: Custom Type layout directives. Consume the delivered numeric scalar sizes, natural alignment and element strides. Define compiler-owned $layout contracts, permitted field types, aggregate alignment/padding, target validation and semantic/interface fingerprints before physical memory-layout decisions and Wasm aggregate lowering consume them. The nominal type model stays unchanged. Needs to be done before Wasm backend hardening.

- [Final memory design and Channels compatibility brief](./plans/final-memory-management-redesign-and-implementation-plan.md#pre-channels-design-and-safety-foundation-checkpoint) - Reconcile the canonical memory model with accepted Channels V1, consolidate the memory work items and freeze the production semantic/physical handoff before implementation.

- [Memory safety foundations](./plans/final-memory-management-redesign-and-implementation-plan.md#pre-channels-design-and-safety-foundation-checkpoint) - Deliver production borrow/last-use, provenance, retention and mandatory local/link lifetime topology proof plus the conservative validated JS memory handoff. Review and validate before Channels activation. Boracle research informs this work; no alternate channel checker. Then deliver callback fields and retained closure handlers on that proof.

- [Channels V1](./plans/channels-v1-implementation-plan.md) - Queued. Prefix `>>` is the accepted child dispatch syntax. Deliver structured function-owned tasks, inferred suspension, typed channels, bounded buffering, selection, cancellation, error propagation, host-integrated HTML-JS and a validated portable Wasm handoff. Consume delivered Custom Type message construction, repeated statement predicates, shared arm grammar and memory safety foundations. Consume the parsed `when` arms of a subjectless `if` statement for fair atomic offers with an optional nonblocking fallback. Ordered `case` predicates keep their required fallback. The Channels runtime owns stream-draining, suspension, exhaustion and invocation joins. Extend the shared `NOT_SUSPEND` proof to these delivered effects. Plain scopes add no task join. No full-control collector-free or full Wasm implementation prerequisite.

- [Memory management implementation](../developer-docs/memory-management) - Review the delivered Channels runtime and its lifetime/cleanup facts, then complete physical memory planning, declared-region and REC lowering, precision and collector-free verification before full Wasm backend implementation. Reuse the completed memory safety foundations. Declared regions consume the syntax coordinator's `$region name` attachment and retained body structure. Memory phases 7-8 own placement, per-body lifetime metadata and exit requirements. Phases 9-10 validate physical plans and deliver runtime activation and cleanup, while plain scopes retain their ordinary lexical meaning.

- Progress matrix checkpoint, triage everything that should be implemented ahead of Wasm backend hardening.

- Large review and tidy up of the core documentation. Reduction of bloat, repetition and redundant or verbose terminology to tighten them up. This is sequenced here due to a large number of features having been implemented that are close to the final feature set for Moth, and its worth trimming the compiler design and build system design docs down particularly around that hardened design state. The Cheatsheet and advanced user facing language docs also need attention.

- [HTML mixed JavaScript and Wasm backend](./plans/html_project_backend_wasm_final_implementation_plan.md) **Plan needs major review before activation** - it is very stale and old compared to current compiler state and a full review of the wasm backend implementation and final direction needs to be done before this activates. 

- [Native Wasm embedding](./plans/native-wasm-embedding-plan.md) - Queued compiler work. Reuse structured Wasm lowering and validated memory plans for selected facade exports, native imports and a matching host manifest. Lappet owns real game and server execution under its separate [application integration gate](../../crates/lappet/roadmap.md#7-connect-real-moth-applications).

- TODO plan: Structural feature selection and config-only feature declarations. Add pre-graph $feature source selection, declared feature names, builder identity predicates and selection-aware graph/interface/cache validation. Promote this to a hard prerequisite before enabling multi-builder projects.

- TODO plan: Moth-native MON integration and static asset builder. Schedule after every roadmap item listed above this entry. Consume the standalone `moth-mon` codec, its expanded numeric schemas and shared `moth-lexical` policies for compiler-owned `$mon` convenience, automatic schemas from ordinary Custom Types, checked anonymous custom value generation, explicit source encode/decode operations and backend integration. Consume the coordinated source/codec support for the empty map `[=]`, common-plus-payload schemas, prepared defaults and contextual `::Variant` construction. Complete remaining source parity for Unicode escapes. Add the static `.mon` project builder through normal output ownership. Exact directive and command syntax remain design work. Standalone Rust availability delivers none of these source/runtime or builder capabilities.

- [Built-in testing and test modules](./plans/built-in-testing-and-test-modules-plan.md) - Late priority, after the final `$export` directive and support-package model: reserved `tests/` source modules, scoped test-only `@package.moth` support exports, `$test` functions and the `moth test` runner. The plan records accepted boundaries and the implementation-time contracts still to settle.

- [contextual constants - design draft](./plans/html-builder-contextual-constants-draft.md) - look at reopening this later.
contextual constants are useful for things like components that want to use builder compile time info at the point of their actual use (e.g canonical page url).

- [Verified constraints with Moth predicates](../verified-constraints-proposal.md) - **Pending design, reopen in late beta after built-in testing.** Explore user-authored ALL_CAPS constraint declarations with typed Bool predicate bodies, ordinary module/package selection and `must` application. Try the scalar proof and counterexample witnesses before settling the final design. Consider parameterised specifications and richer mathematical properties later. This is a design review point, not a scheduled implementation.

- [Value-producing scopes](./plans/value-producing-scopes-draft.md) - **Pending design, review only.** Revisit `result = { ... then value }` at closed receiving sites in a later design wave. It needs a thorough review of its grammar and implementation before it can become a plan. No other entry here waits for it, including Wasm backend hardening.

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

An immutable collection result from a full statement loop remains an unaccepted design question. Revisit `results [Reading] = loop samples |sample| { ... then reading }` only
if real code remains awkward with both typed bracket loops and a local
accumulator inside a value-producing scope. In this sketch, `then` appends
one element and ends the iteration. Fallthrough and `continue` skip it.
`break` finishes with the accumulated collection. This proposal stays
separate from ordinary loops, which block an outer `then`.

## Slot loop operations

A slot loop places items, reads their common fields, tests a `Bool` item or
field, takes a constant step and visits characters. The operations below stay
rejected at the wrapper declaration, and an ordinary loop prepares the values
first. Reopen one only for a real package that reads worse with that preparation,
and only without a second evaluator or executable code in the published pattern.

| Operation | Evidence needed to reopen |
| --- | --- |
| Indexing, arithmetic and computed conditions | Ordinary typing, checked failure and recovery rules, with evaluation counts and constraint evidence through imports. |
| Calls, including private helpers | Allowed targets, retained call contracts, donor reachability, effect order and package privacy without exposing private names. |
| Iteration over a collection inside an item | Binding levels, shared access, zero trips and combined expansion limits. |
| Dynamic steps | Source and step timing, visibility, failure ownership and publication, with zero on empty input and signed extremes. |

HTML-Wasm refuses slot loops that need runtime collections, including over empty
input, and negative steps over runtime text. Recheck those refusals when general runtime collections reach the target.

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

## Builder slot and template constraints

The [slot design](../template-value-slots-design.md) owns the delivered
contract. Direct named inserts in entries and config stay const-required.
Runtime named root inserts remain deferred. HTML adds the first production
nominal sequence, `routes`, after the shared receiving contract. Its page
bodies still require rendered text. The public SDK follows that proof.
A root destination grants no special meaning to nested fields.

A stylesheet insert contributes one tracked CSS origin and head deduplication compares each complete rendered
contribution. Multiple resources per stylesheet insert and finer head
deduplication remain open.

CSS utilities still target a text style slot even when another slot in the
same wrapper collects strings.

Value slots express required inputs and reject duplicate supplies. Keep
collection deduplication, loop uniqueness and required accumulating content
outside this change. Do not introduce `$required` or `$unique`.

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
- optional builder optimisation for release output, including HTML and CSS minification with external libraries. Keep the [ordered output pipeline](../build-system-design.md#deliberate-output-pipelines) separate from template semantics and source formatting. Pipeline syntax remains open.
- cross-page browser chunk sharing beyond physical variant reuse
- direct normal-sibling dependencies if real project evidence justifies them
- UI event delivery, subscription teardown and redraw scheduling beyond the constrained callback surface
- additional builder compositions and capability surfaces within the official native-Wasm and browser JavaScript/Wasm execution families
- profiling-backed frontend optimisations and the deferred [post-TIR template investigations](./plans/post-tir-template-parser-optimization-plan.md)
- capability-checked runtime title mutation, kept in its [queued plan](./plans/html-page-directives-and-runtime-title-plan.md) until it is sequenced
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

Keep [standalone trait values](./standalone-trait-values.md) outside the sequence.
Reopen Level 1 only for a demonstrated package need. Indexed selection and
first-class storage remain research. None blocks the SDK, composition study
or native embedding.

After the structural migration, review these extensions separately:

- opaque trait results only as future research, separate from caller-selected named results
- diagnostics and tooling polish
- broader standard trait taxonomy with structural matching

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
  concrete use case. References to monomorphic, non-capturing named
  functions are a separate question.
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
- The [generics plan](plans/reusable-generics-and-core-bindings-plan.md)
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

The [constraint contract design](../constraint-and-structured-comments-design.md) separates the builtin `must` constraints from [named mathematical proof research](../verified-constraints-proposal.md). Reopen the latter at its late-beta review point above. User-authored constraints remain pending design. The builtin set authorises no new proof syntax, solver or extensible verifier.

The delivered constraints foundation implements the `$fast_math` mode with
`must NOT_USE_FAST_MATH` and `must NOT_FAIL`. It need not grow into a general effects system. Future restrictions require their own design and cost justification,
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

## Primitive-backed nominal types

Explore giving a scalar a distinct domain identity. A function taking an
`ActorId` should reject a `TeamId` or a raw `U32`, even if all three use the
same representation. Compare these candidate declarations with the existing
[transparent alias](../docs/aliases/type-aliases.mtf).

```moth
Index as U32       -- existing alias, interchangeable with U32
ActorId = U32      -- proposed distinct type
TeamId = U32       -- proposed distinct type
```

Before choosing syntax, compare real callers with `ActorId = (value U32)`.
Establish what the shorter form buys over a one-field Custom Type. Decide
which primitives qualify, how to construct and extract a value explicitly
and whether literals, equality, ordering, arithmetic, methods, traits or map
keys need special rules. Check structural declaration classification before
casing, identity across modules and generic instances, constant evaluation
and representation at foreign boundaries. A shared storage width alone
grants no conversions or ABI guarantees. No implementation is scheduled.
