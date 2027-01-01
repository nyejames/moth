# Moth Compiler Design Overview

Moth is a high-level language with typed bracket construction and composable text templates. Its compiler is a staged, backend-neutral library used by project tools, development servers, tooling overlays and builders. Backend neutrality preserves one source meaning across a closed set of official execution families: native Wasm hosted by Lappet, and browser JavaScript/HTML5 with optional integrated Wasm. The full-stack environment composes these families. A native machine-code backend or arbitrary third-party runtime is not an official design target.

This document owns core compiler architecture, semantic ownership and cross-stage contracts. `docs/build-system-design.md` owns bootstrap, Stage 0 graphs, project and package topology, command policy, linking and output orchestration. Read both for cross-boundary work.

The language and architecture references define the contracts that plans implement. A plan can record an explicit change within its stated scope. Carry those decisions into the owning references before retiring the plan.

Companion authorities:

- `docs/developer-docs/language/overview.mtf` routes to canonical unsuffixed language references. They own source syntax and observable semantics. Paired Basic pages teach subsets.
- `docs/compiler-data-layout-design.md` owns source, token and diagnostic representation, identity lifetimes and the three failure lanes.
- [Wasm optimisation](developer-docs/wasm-optimisation/overview.mtf) routes to the authority for backend optimisation goals, pass placement and the policy shared with Lappet. Language semantics and validated memory contracts remain with their existing owners.
- `docs/developer-docs/memory-management/overview.mtf` routes to reference semantics, access validation, lifetime topology and physical memory contracts. Its permanent contracts take precedence over measurement reports and implementation proposals.
- `docs/docs/directives/directives.mtf` owns directive grammar and extension limits. `docs/docs/mon/mon-format.mtf` owns MON literal-data semantics.
- `docs/docs/design-scope/` defines language scope and exclusions. `docs/developer-docs/style-guide/style-guide.mtf` owns implementation standards.
- `docs/roadmap/roadmap.md` and its plans record work, sequencing and open questions. `docs/docs/progress/@entry.moth` and the packages-and-builders matrix record support.

Educational compiler pages explain these contracts without overriding them. Routine internal API details belong in owning modules and doc comments. Use `index.md` to locate code rather than treating a source-path inventory as architecture.

## Task-reading guide

For every compiler task, read the authority text and `Architectural invariants`. A heading path uses `>` for nesting. Read a selected section through the next heading of the same or higher level, including subsections unless the route narrows further. Read the full document for architecture changes, cross-stage refactors and thorough reviews.

| Task | Read here | Also read when affected |
|---|---|---|
| Module inputs, outcomes, root roles and artefact lanes | `Compiler input and result boundary` | Build design > `Deterministic scheduling and graph outcomes` |
| Source identities, diagnostics and failure handling | `Diagnostics and deterministic identity` | Data-layout design and the style guide's diagnostic rules |
| Dense IR, expression ownership and capacity estimates | `Compiler storage and capacity`, Stage 4 > `Typed semantic expression ownership` and Stage 5 > `Dense HIR ownership` | Data-layout design for its separately owned records |
| Declaration, type, builtin or binding identity | `Stable semantic identities` | `Public semantic interfaces` |
| Public surfaces, effects, evidence and provenance | `Public semantic interfaces` | Relevant canonical language and memory references |
| Fingerprints and compiler reuse facts | `Fingerprints and reuse facts` | Build design > `Incremental and persistent artefacts` |
| Generics and generated sidecars | Stage 2 > `Interface binding`, Stage 4 > `Generics` and `Generated concrete functions` | Build design > `Generated-function boundary` |
| Trusted scalar-parametric bindings | `Trusted scalar-parametric bindings`, Stage 5 > `Call targets` and `Target-contract validation` | Build design > `Mixed-target planning and validation`, memory overview > external boundary route and the packages-and-builders progress matrix |
| Tokens, headers, source kinds and local ordering | Relevant Stage 1, 2 or 3 section | Build design > `Prepared-source orchestration` |
| Typing, calls, directives, constants or casts | Relevant Stage 4 subsection | The feature's language contract |
| Custom Types, hidden nominal origins, defaults or patterns | `Type identity`, `Public semantic interfaces` and Stage 4 > `Custom Types` | [Custom Type reference](docs/custom-types/custom-type-declarations.mtf), constant-value and memory references |
| Multiple results and Core constant evaluation | Stage 4 > `Result slots and receiving boundaries` and `Core external constant evaluation` | Stage 5 > `Result channels` and routed memory references |
| Callable Never contracts, standalone Never calls or HIR `NeverCall` | Stage 4 > `Callable return contracts` and Stage 5 > `Never functions and terminating calls` | Canonical function, call, trait, generic and external-binding references |
| Constrained closures | Stage 4 > `Constrained closures` and Stage 5 > `Call targets` | [Closure reference](docs/closures/closures.mtf) and the memory authority's borrow and lifetime rules |
| Numeric identities, literals and arithmetic | `Exact numeric identities and physical representation` and Stage 4 > `Numeric typing and literal materialisation` | Stage 5 > `Numeric ownership` and build-input materialisation |
| Templates and structural strings | Stage 4 > `Templates and TIR` and `File values and resources` | Canonical template/resource references and build resource linking |
| HIR lowering and validation | Stage 5 | The producing Stage 4 owner and consuming analysis or lowerer |
| Borrow validation and transfer facts | Stage 6 | The memory overview's borrow-validation route |
| Lifetimes, retention and cleanup frontiers | `Lifetime-region and escape validation` | Build design > `HTML project builder > Link planning and lifetime topology` |
| Physical memory strategies and REC | `Lifetime-region and escape validation > Memory-strategy planning` | The memory overview's runtime/backend route |
| Reachability, target checks and backend inputs | `Per-function link facts`, `Target-contract validation` and `Backend-facing compiler handoff` | Build entry/package and builder sections |
| Wasm optimisation and native compilation policy | `Backend-facing compiler handoff` | [Wasm optimisation authority](developer-docs/wasm-optimisation/wasm-optimisation.mtf) and the affected semantic or memory owner |
| MON codec boundaries | `Rust-only MON service` | MON format and data-layout design > `MON data handoff` |

`Stage 4`, `Stage 5` and `Stage 6` above are under `Frontend stages`. `Build design` means `docs/build-system-design.md`.

## Architectural invariants

- One directory-scoped module, rooted by any present subset of `@mod.moth`, `@package.moth` and `@entry.moth`, is the canonical semantic compilation unit. A boundary compiles it once, including dormant entry work, before entry activation. `@config.moth` stays a reserved compiler filename, not a module-root role or semantic module.
- Each semantic fact has one producing owner. Later stages consume retained syntax and validated facts rather than reconstructing meaning from source or another representation.
- AST semantics builds compact typed expression nodes addressed by owner-local IDs. Parser scratch, declarations, callable contracts, constants and diagnostic facts keep their own lifetimes rather than sharing one universal expression record.
- Stage 0 schedules compiler services. The compiler alone sequences local semantic stages and owns their outputs. Build code never mutates HIR or installs semantic summaries.
- Source preparation and provider binding are separate. Each preparation lane retains its token and declaration syntax for all later consumers.
- Shared argument parsing supports callable slots and Custom Type fields through their own resolved contracts. Every Custom Type constructor uses one common-field and selected-payload view.
- Named, declaration-owned anonymous and const-literal-owned anonymous types share one Custom Type definition and value model. Constness, variants, access and lifetime ownership create no separate nominal family.
- Cross-module facts use stable origins and canonical types, not donor-local indexes. Published module artefacts and generated sidecars are immutable.
- Moth-source modules and packages use Moth semantic interfaces even when emitted as Wasm. WIT is a foreign component boundary, not a replacement interface.
- Semantic stages and validated HIR serve the official native-Wasm and browser-JavaScript/Wasm families. Target-specific analysis and optimisation may exploit this finite set after shared language meaning is fixed. Tooling overlays reuse the compiler without defining another execution target.
- For identical source, canonical dependencies, explicit project configuration, selected language/test compilation mode and builder-supplied semantic capability inputs, AST semantics and validated HIR must be equivalent across debug/release profiles and target variants. Stable semantic summaries, source acceptance and diagnostics must agree. Physical build-profile choices are not semantic inputs. Builders may legitimately supply different explicit semantic inputs; identical builders are not required when their input contracts differ.
- Compiler AST/HIR semantic APIs must not consume a build optimisation profile. Instrumentation before the semantic boundary is observation-only; profiling cannot change semantic operations, control flow, analysis or diagnostics. Optional build-specific transformations must not participate in static selection, source-validity decisions or the meaning of the published semantic HIR. Test compilation is an explicit semantic mode, not an alias for a debug profile.
- Ordinary static `if` validates both branches before selecting executable work and preserves the selected lexical scope. Structural `$feature` selection is a separate pre-graph contract.
- Authored physical file references establish graph/input validity before executable reachability. Exact output liveness neither creates nor retracts graph membership.
- The selector fixes the type of a file value: `String`, `[Byte]` or `File`, inside one collection for a pattern. URLs stay structural resource pieces until builder placement, as do site-root and checked-link pieces. Semantic origins, authored uses, byte sources and rendered URLs remain distinct.
- Source cannot select or inspect physical targets. The language has one exact numeric identity for each fixed width and precision. Target partition, build profile and backend never select semantic numeric types.
- TIR is AST-local. Completed AST and HIR contain folded values or neutral owned runtime data, never TIR authority. HIR is the first backend-facing semantic IR.
- Zero, one and multiple results remain ordered semantic slots, with a separate error channel. They do not manufacture tuple types.
- Callable return contracts are `Returns` or `Never`. Never is not a `TypeId`, a value type or an empty result list. Function types may carry a Never signature without becoming Never values.
- Borrow and lifetime-topology validation are mandatory for runtime executable bodies. Required source const functions instead use Stage 4 dynamic generational access validation over bounded interpreter-owned storage, without runtime HIR. GC choice and build profile preserve runtime access/lifetime legality. Physical planning cannot repair invalid topology or reject legal source because an optimisation failed.
- A compiler-owned validated memory plan determines each physical variant's layout, strategies, cleanup and count transitions. Lowerers only realise it. Full-control release lowering has no tracing-collector fallback.
- User diagnostics, operational failures and proven compiler bugs have separate failure lanes. Parallelism and reuse preserve deterministic identities, diagnostics and output order.

## Compiler storage and capacity

Long-lived, high-volume graph-like IR defaults to stage-owned dense stores addressed by compact typed IDs and ranges. Fixed-arity edges store IDs inline. Variable-arity edges use distinct typed ranges into their corresponding side stores. Construction uses growable storage and freezes to fixed dense ownership when later structural growth is no longer required. Recursive owning graph trees need a specific semantic or measured reason.

The typed expression store uses safe array-of-structures rows with an operation enum, inline fixed edges and typed side ranges. Keep result shape with its operation. Packed operation words add decoding and invariant cost; a result-only column adds storage and construction/drop work. Neither replaces the readable enum layout without whole-pass evidence that includes payloads, construction, destruction and invariants.

The rule includes retained typed semantic expressions in the AST stage. Parsing and receiving-context resolution may use short-lived scratch forms, but completed expression graphs do not retain recursive owning trees or unresolved parse states. Stage 4 defines their semantic ownership and HIR's concrete contract is in Stage 5. Source/token/diagnostic sizes and exceptions remain under the data-layout authority.

Completed-expression walkers keep depth-dependent traversal state on explicit heap stacks. Constant folding, failure classification, finalisation, HIR operator lowering, HIR expression validation and borrow extraction preserve authored evaluation and diagnostic order without a native frame for each expression level.

Each store names its issuing owner and the consumers that determine its lifetime. An index is meaningful only with that owner, not as a global identity or a persistent key. Typed ranges address entries in their owning side store, not an assumed contiguous run of child-node IDs. Range construction checks the `u32` start, length and end before allocation or mutation; empty ranges are valid, while multiple-result ranges contain at least two entries. Shared nodes are immutable. A transformation reuses an unchanged node or produces a replacement root and isolated changed data, without mutating another candidate's view.

Expression IDs are one-based, owner-local `NonZeroU32` values, allowing a four-byte ID and a four-byte `Option<ExprId>`. Their checked capacity does not change the zero-valid `TypeId` domain or existing zero-based HIR IDs. An expression view borrows its issuing store and carries its ID; child views keep that owner, and consumers do not pass detached ID/store pairs.

Construction uses transient `OwnedExpr` handles or token-bound `OwnedExprs` slices. Each edge-install boundary checks the issuing token before index access or mutation. Durable rows and AST roots retain four-byte `ExprId`s. The builder's `own` and `own_slice` methods provide the only raw-ID re-entry points. Callers must pair these conversions with the original builder, because a raw ID carries no token. Freeze issues a fresh token, so pre-freeze handles cannot enter the frozen store or a fresh builder.

Expression candidates use producer-local scratch with distinct new-node and existing-node edge types. Validate scratch IDs and the borrowed existing-store owner before mutation, then promote only reachable scratch nodes in postorder and move their typed side data. A scratch ID never enters TIR or a retained AST root. Reuse an unchanged root, isolate a changed root until commit and drop failed candidate scratch. General suffix rollback is not the reclamation contract: an escaped root defeats a non-escape proof, and truncation does not return grown capacity. Append-only retention of complete discarded candidates is also avoided.

Discarding a handle does not reclaim append-only storage. Construction, failed candidates, folding scratch and generic validation have explicit release boundaries. Retained dead nodes, spare capacity, overlapping old/new forms and final destruction count towards the representation's memory cost. Freeze and publication are separate barriers: a store stops growing at its last structural producer, while validated remapping and summary-dependent finalisation finish before immutable publication. Expression compaction uses the surviving roots only after TIR's final reader ends, remaps reachable nodes and side data into exact-capacity storage and releases dead or replaced nodes. Measure the old store, new store and accessible temporary buffers together. Report allocator metadata, resize-time internal overlap and process RSS as separate observations with their coverage limits. The chosen representation preserves legitimate producers rather than freezing early and rebuilding a parallel store.

Compact encodings use typed accessors with one codec owner. Tag bits, optional-ID niches and short inline lists require checked capacities and measured common-path benefit. Full numeric payloads and exact spans remain lossless. The final encoding is selected from complete workload and retention evidence, not from record size alone. Type checking and folding throughput are primary consumers of this storage contract.

Capacity estimates are allocation policy, never semantic facts or hard limits. Reuse `FrontendArenaCapacityEstimate`, cheap statistics from parallel tokenization/preparation and existing header aggregation. Use naturally available exact counts, but add no counting traversal or duplicate lowering logic solely to predict capacity. Underestimation grows normally. Published HIR retains no unnecessary spare capacity. Compact-ID overflow uses the owning capacity diagnostic rather than truncation.

## Compiler input and result boundary

The build system selects source ownership, graph structure, providers and command roots. The compiler owns preparation, binding, semantic compilation and validation. Rust names may change without changing these boundaries.

For module compilation, a compilation boundary is one project graph or separately compiled package graph with its own identity context and publication owner. Entry activation and target partitioning do not create new semantic compilation boundaries.

### Canonical module compilation service

Stage 0 supplies one input to one compiler-owned service for each ready module. The service owns:

```text
bind provider interfaces
-> order local declarations
-> run AST semantics and build the public semantic projection
-> lower and validate HIR
-> collect active compiler-owned link facts
-> run borrow validation
-> complete generated semantic work and required call summaries
-> complete local lifetime-region and escape analysis
-> finalise the public semantic interface
-> validate and return the module result with its generated delta
```

Summary-dependent source/generated work converges inside this transaction. Every published runtime source and generated function has validated HIR, borrow facts and local lifetime facts, with any conservative integer proofs paired to that exact executable. Required const declarations publish their static contract and retained materialisation facts, not runtime HIR or borrow summaries. Their executed paths receive dynamic access validation during required evaluation. Pending numeric construction state and recipes never cross publication. Link-level lifecycle validation remains a later operation.

A new local semantic stage belongs inside this service. API facade and entry roots, project package surfaces and synthetic single-file modules use it after preparation. The compiler receives compiler-owned options, not the project tool's configuration container.

Raw stage owners have frontend-only or narrower Rust visibility. The architecture boundary check also rejects reverse dependencies on build/project configuration. Build code cannot construct interface drafts, mutate semantic state, install summaries or rerun analyses. Named config and direct-template services are the only shorter semantic paths defined here.

Stage 0 may request provider-independent preparation before provider interfaces exist because graph discovery needs structural references. It schedules that work and consumes its structural results. The exception ends before binding and semantic compilation.

### Module compilation input

A module input contains:

- stable module identity and the present root-file roles
- the selected semantic source set and retained `PreparedHeaderSyntax` for each source
- the matching Stage 0 resolved file-reference table
- graph-resolved providers and immutable dependency-ordered interfaces
- the selected namespace and capability surface
- resolved configuration values and visible synthetic compile-time interfaces
- final source identities and the diagnostic identity context

Stage 2 defines prepared syntax and bound headers. Binding consumes retained dependency clauses without retokenizing or reparsing. Provider-created bindings can exist before source compilation. A source provider must publish its public interface before consumer binding.

### Module compilation outcomes

A module returns success or diagnosed source through the typed operational-result boundary defined in `Diagnostics and deterministic identity`. Compiler bugs are not another result variant.

A successful compiler result is complete but unpublished. It contains the validated module lanes, public interface, generated delta, resource-source delta and identity data needed for publication. The build system remaps and publishes it atomically as a `CompiledModuleArtifact`. Production and publication are distinct ownership steps.

A source diagnosis publishes no partial module, public interface, generated sidecar or semantic resource table. A required generated failure diagnoses its enclosing module transaction. Build-only missing-resource watch interests may survive without manufactured semantic origins. Successful independent branches may remain available to tooling, but a backend never receives a partial linkable project.

Successful artefacts contain no errors and no warnings. Structured warnings from successful compilation belong to the command-owned report. Diagnosed results retain their report context without pretending to be artefacts. A shared module produces one diagnostic set, not a copy per blocked dependant. Build scheduling owns blocking and aggregation.

### Compiled module artefact

Separate four consumer lanes:

| Lane | Contract |
|---|---|
| `PublicSemanticInterface` | Complete canonical facts visible to semantic consumers, defined under `Public semantic interfaces`. |
| `ModuleExecutable` | Module-local `TypeEnvironment`, validated HIR, borrow facts and local lifetime/escape facts, plus optional canonical integer proofs paired with the executable. |
| `ModuleLinkFacts` | Backend-neutral per-function facts and generated materialisation requests, defined under `Per-function link facts`. |
| `ModuleCompilerMetadata` | Dormant entry-root activity, folded fragments with body or builder-slot destinations and runtime insertion indexes, documentation/API-index data, semantic resource origins and non-executable uses, site-root use and compiler-owned generic materialisation context. |

The local lanes share a publication lifetime. Other modules consume the public interface rather than donor-local semantic state. Linkers and lowerers may consume the validated executable and link lanes through explicit handoffs. Retained compact identities remain paired with their lookup context.

Compile-time entry fragments never live in HIR. A bare direct entry `[...]` is const-required, while a preceding parameterless source `$runtime` directive explicitly marks one following direct template as a runtime body fragment, even if its content can fold. Frontend preparation checks folded fragments and entry-root activity, and checks each direct `[in name: ...]` or `[in name, value]` insert against the type its builder destination registered before publication. The ordered fragment handoff retains runtime insertion indexes. HIR validates only explicit runtime fragment operations. Documentation annotations belong to non-HIR metadata, not to the fragment list.

A folded value can carry diagnostic sites alongside its physical occurrences. A reference keeps its own site without expanding the shared payload. Each imported site stays paired with its original source domain, including through captured constants, projections and defaults. Locations do not participate in semantic interface comparison, fingerprints or allocation identity.

Builders inspect the declared schema separately from the selected value. A folded string in either a direct text insert or a nested field retains its resource origins. Selecting an origin for output does not change its identity, materialise bytes or determine a URL.

### Module root semantic roles

A rooted directory is one structural module with one `ModuleId` and one compilation. It recognises up to three optional authored roots: `@mod.moth` publishes the normal API facade, `@package.moth` publishes the scoped support facade or the external project package surface, and `@entry.moth` owns executable root work. At least one present root makes the directory rooted, and a module may contain any subset, including all three. An entry-only module publishes no importable API.

`@config.moth` is a reserved compiler filename outside those three roles. It names the optional build-only config at the selected project root, publishes no module or interface and never roots a directory. Classification accepts that exact spelling before the generic invalid-`@` marker check, so a case variant stays invalid and a nested `@config.moth` remains inert. Unmarked `config.moth` follows ordinary helper rules.

Each present root is a separate root-local declaration and visibility scope. Its top-level declarations stay private to that file. Ordinary helper files are shared, prepared once and cannot see a root-local declaration. A root may bind helper declarations through ordinary dependency clauses, but it cannot read another root directly. Same-spelling declarations in disjoint roots remain independent.

`@mod` and `@package` permit declarations and function bodies but reject top-level runtime statements, direct compile-time fragments and builder slots. They publish only items marked by the `$export` source directive. It attaches to one eligible declaration, strict direct-selection dependency clause or receiver method list. A method list requires bare `$export` and creates no public leaf. A declaration or dependency selection publishes at the facade root unless it takes a facade-relative route such as `$export @forms/validation`. The route says where a binding is published, not what it selects, and `as` aliases still choose the leaf name. `@entry` permits private declarations, top-level runtime work, bare const-required `[...]` fragments, direct runtime fragments annotated with source `$runtime` and registered direct builder slots, but cannot publish an interface. `$export` is invalid in `@entry`, helpers, templates and config. A documentation comment attaches to a declaration or its file without creating output.

The compiler publishes an interface only for a present facade. Normal and support interfaces have separate role-qualified origins, visibility scopes and consumer positions. `@mod` and `@entry` sources occupy normal positions and `@package` sources occupy strict support positions. An entry-only module can own a support-only child, but it never gains an importable normal interface. The project package surface consumes build-supplied visibility and remains an ordinary immutable module artefact. Every registered Core and Builder source package publishes through a `@package.moth` directly contained in its registered root, so `@mod.moth` alone is insufficient. Ordinary project modules keep all optional root combinations. No dependency activates another module's entry.

The form, syntax and attachment details of root-local isolation belong to Stage 0, Stage 2 and Stage 3. A missing facade produces a typed absence. An absent entry produces no `start`. Public visibility uses compiler-owned export metadata and preserves facade privacy and public re-exports.

### Entry-root start

The `@entry` root's implicit entry is compiler-owned, non-exported and unavailable to dependency binding. Project entry eligibility is `@entry.moth` presence. Empty, static-only and metadata-only entries are eligible. The selected command and builder decide which eligible entries apply. A module without `@entry.moth`, such as one with only `@mod` or `@package`, never becomes an active entry, and a separately compiled dependency entry never activates. An `@entry.moth` that contains only declarations remains an eligible entry like any other.

The entry owns dormant runtime work and produces strings only for direct body fragments annotated with source `$runtime` in source order. Entry assembly activates it at most once after compilation. Dependency binding, package assembly and compilation never activate it.

Frontend semantics gives every entry root, including a synthetic single-file root, built-in `Error!` alongside the existing fragment-collection success slots. Implicit checked failure materialises as `Error`. Typed `Error!` propagates with `!`; custom errors require explicit recovery.

A command that explicitly selects an ordinary `.moth` file or `@entry.moth` compiles a synthetic entry. A selected `@mod.moth` or `@package.moth` keeps its facade role and never becomes an executable synthetic entry. Neither build-only `@config.moth` nor the structural `@resources.moth` marker can be selected for semantic compilation. A declaration-only synthetic check stays valid without manufacturing an application artefact.

After failure-summary convergence and private-lane installation, HIR drops the entry's error channel
when no reachable `ReturnError` remains. This narrows only the executable contract. Its ordered
fragment-collection success slots and source propagation rules stay unchanged.

Builders consume this typed outcome. They add no error-fragment channel and never execute the entry during compilation. Assertions and fatal runtime resource exhaustion remain outside recoverable failure.

## Diagnostics and deterministic identity

### Diagnostic lanes

`docs/compiler-data-layout-design.md` owns the complete failure and storage contracts:

- User-caused source, project, configuration, dependency, type, access and target failures use typed
  diagnostic drafts that compact into deterministic reports. Warnings share the diagnostic
  machinery; deferred-feature and outside-design-scope reasons stay distinct.
- Expected operational IO, provider and host failures use `InfrastructureFailure`, outside the
  diagnostic store. Owning boundaries return the ordered `InfrastructureErrors` aggregate in the
  outer `Err` lane.
- A proven compiler invariant violation uses `compiler_bug!`. It ends the owning compilation and
  carries self-contained bounded report facts before suspect worker state is discarded. Malformed
  input, capacity limits and unavailable capabilities never justify a bug panic.

The public owning result boundary is
`CompilationResult<T> = Result<CompilationOutcome<T>, InfrastructureErrors>`.
`CompilationOutcome::Success { value, warnings }` has `None` when there are no warnings;
`CompilationOutcome::Diagnosed` owns only diagnosed reports. Infrastructure dominates any
coexisting diagnostic set, which is discarded, and failures never carry unrelated prior warnings.
Compiler bugs remain panics rather than result variants.

Only command/report owners populate `Success::warnings`, after the last use of the project
`SourceDatabase`. Inner success boundaries stage warning batches in the command-owned
`BoundaryAccumulator` and return `warnings: None`. `build_project` returns an intermediate
`BuildResult` retaining source context and staged warnings until output writing ends;
`BuildResult::finish_output` freezes warnings once on success or freezes a late output diagnostic
without staged warnings, then releases the source database. `check` and Boracle freeze at their
command boundary, while the dev-server owner waits until output and site-configuration checks end.

The data-layout authority's `Current diagnostic and failure transport` section owns ordered
infrastructure causes and their shared terminal, terse and dev-server presentation.
Runtime program `Error` values and entry-startup failures belong to the program's execution contract, not these compiler failure lanes. Statically invalid numeric work and undischarged exported failure are source diagnostics.

Diagnostic schemas own stable codes and typed facts. Codes are not repurposed when prose changes. Stages preserve exact source spans, symbols and semantic reasons rather than pre-rendering messages. Type-display snapshots retain only what rendering needs, not complete type environments solely for diagnostics. Renderers resolve facts without mutating the report.

MON's public errors are a separate caller-owned data-service boundary, described under `Rust-only MON service`.

### Diagnostic recovery and error budgets

Diagnostic recovery shortens discovery, never compilation. A module that records any user error publishes nothing, and a stopped request never claims that unvisited work succeeded or failed.

- A primary user error consumes one budget slot. Warnings, notes, secondary labels, blocked dependants and stop metadata consume none. A shared provider diagnosis counts once, not once per consumer.
- Each canonical module has one strict error allowance across its preparation lanes, AST work, generated requests and attributed check-only units. It never resets per file, function, stage or generated request. Parallel preparation may produce speculative extras, but after canonical merging the module retains at most its allowance, keeping complete diagnostic groups and their identity contexts.
- Stage 4 > `Ordinary-body diagnostic recovery` defines the only semantic recovery root and its compiler-owned work guard. Every other stage keeps its fail-fast boundary.
- The project threshold is a build-owned soft scheduling cutoff, not a result cap. Build design > `Diagnostic budgets and scheduling cutoff` owns it.
- Operational failures and compiler bugs keep their lanes. Budget exhaustion never conceals them, and infrastructure still dominates collected diagnostics. Source-capacity exhaustion or a failed shared-store construction ends its owning stage even when it is a user diagnostic.
- Stop metadata beside the owning outcome distinguishes a module-allowance stop, an AST work-guard stop and a project scheduling stop. It is not a diagnostic and never enters a common diagnostic record. The data-layout authority owns its representation. Every failure surface derives one line from it, so the CLI, the dev server terminal and browser page and the builder SDK error text say that later code was not checked without repeating the reason as a diagnostic.
- The two error-count limits are compiler-control settings. They never enter `@project`, semantic fingerprints or reuse identity, so changing one cannot change program meaning or invalidate a successful artefact.

### Build-lifetime render context

One project or package boundary owns its mutable source, string and path identity construction. Source identities are final before downstream use. Inventory lanes register them upfront. Private discovery lanes normalise provisional identities once at their publication barrier.

Source-identity finalisation and span-table finalisation are different operations. A source's span owner remains live until its last span-producing consumer finishes, including config application and check-only work. The data-layout authority owns the exact build/freeze representation and private-discovery protocol.

Workers return append-only identity deltas. Canonical merging and remapping precede consumer access. File order, module order and diagnostic order never follow worker completion order. The build document owns the merge sequence.

A retained diagnosed or warning result carries its immutable identity context and report-local type-display data. An identity domain is the set of source, string and path IDs issued by one context. Reports from independent domains retain their own contexts, rather than combining raw IDs. Rare cross-domain diagnostic sites carry explicit ownership data instead of inferring an owner from an ID or path. A clean output with no compact compiler IDs need not retain a frozen compiler context.

Full table cloning is reserved for genuinely independent identity boundaries. Process-local IDs and absolute paths are neither semantic identities nor persistent compatibility keys. Persistent artefacts use canonical logical identity and self-contained or remappable data.

## Stable semantic identities

### Origin identities and export bindings

A declaration's semantic origin identifies its defining package, module and declaration. Source aliases do not change it. Private named declarations gain no consumer-visible public identity. Reachable hidden Custom Type definitions instead travel with their permitted named owner or exported constant, preserving the compiler-owned origins below. Donor-local AST, HIR and type indexes never cross semantic module boundaries.

An export binding separately identifies the exporting module, the facade-relative public route, the public leaf name and the original declaration. The route sits beside the leaf and uses owned canonical `/`-joined spelling across module boundaries. It never enters the declaration's origin, so the same declaration published under several routes keeps one origin and one backend identity. Distinct names merge into one route, while a repeated leaf in one route is a collision. Re-exporting under another name or route preserves the origin. Renaming the public alias or moving the binding between routes changes the exporter's public-interface fingerprint, not the declaration's origin.

### Cross-build stability

A public origin derives from stable project/package identity, canonical module path, root role, declaration name and category, plus receiver identity where relevant. It excludes root-filename suffix, ordinary source filename, source position, declaration order and thread scheduling.

An external source package's stable identity includes its canonical package name and complete typed ObVer build, including any label. A physical library path, numeric precedence and a boundary-local root alias do not substitute for exact build identity.

Moving an exported declaration between ordinary files in one module preserves identity. Renaming it or moving it to another module changes identity.

Before AST construction, the module checks the original constant declarations selected by both facades. Each public constant origin must name one declaration. Multiple bindings of the same declaration are legal. Ordinary helpers share a defining role, but constants declared directly in the normal and support roots have distinct roles. Local declaration paths distinguish authors during this check only and do not enter the public origin.

### Resource origins

A stable resource origin combines the producer's stable owner with a portable owner-relative file path. A module asset keeps its module owner even when a paired resource marker lets another module select it. A pure `ResourceRoot` instead identifies the owner by stable package identity and the marked directory's portable path relative to that boundary. The origin's file path is then relative to the marked directory. This owner is neither a module nor a provider. A provider-generated resource has a distinct provider owner, while reuse of an unchanged module asset may keep that asset's module origin.

Import and package aliases, ordinary value export and re-export preserve the origin. Distinct authorised filesystem names can share a byte source without sharing an origin. Origins carry no consumer identity, source span, physical path, route, output path, rendered URL or content hash. The compiler publishes authored uses separately. The build system joins the origin to byte sources and placement without making those facts part of the value's identity.

### Type identity

Each compiled module owns one `TypeEnvironment`. Module-local semantic equality compares its `TypeId` handles. Interfaces instead carry canonical identities for builtins, named and hidden nominal Custom Types, transparent aliases, constructed types such as options/collections/maps, concrete generic instances, exported generic parameters and binding-backed external types. Numeric identities retain exact width, signedness, precision or scale as applicable. Construction-only numeric unknowns never become `TypeId`s or canonical identities.

A consumer interns dependency types into local handles with a canonical-origin map. Cross-module equality compares canonical identity, never rendered names or unrelated local handles. Authored type syntax resolves directly to `TypeId`s and stays with its retained declaration or signature syntax where deferred resolution or authored-name diagnostics need it. No owned type tree duplicates a resolved `TypeId`, and diagnostics render types from the `TypeId` through the diagnostic render context. Mutability and shared/exclusive access remain classifications, not manufactured type shapes.

Growable `[T]` and fixed `[N T]` collections are distinct canonical shapes. Fixed capacity is semantic identity, not an allocation hint. A map `[K -> V]` retains its key and value identities directly. Later stages query resolved shapes rather than parsing type syntax again.

`String` is the canonical spelling of the growable character collection `[Char]`. The predefined transparent alias resolves to that collection's `TypeId`. Quoted text, text templates and lists of characters share this identity across calls, generic instantiations and module interfaces. In a parameter `[T]`, a `String` argument supplies `T = Char`. Substitution of `Char` in a `[T]` result produces the same text type. No conversion, copy or distinct instance follows from the spelling.

Text uses ordinary collection access, mutation and copy semantics. The compiler can specialise storage and operations by resolved type while preserving Unicode scalar indexing and `.length()`. Of the collection types, only `String` supports content equality and hashing for map keys. Fixed `[N Char]` has neither capability.

One `TypeDefinition::Custom(CustomTypeDefinition)` owns an ordered common-field list and an optional closed ordered variant list with ordered payload fields. Common fields are stored once. A variant belongs to that definition and has no separate `TypeId`. Constness never becomes a Custom Type flag or alternate definition. Construction and member queries borrow the common-plus-selected-payload view instead of cloning merged lists.

AST registers nominal identity and generic parameters early, then completes members after their type shells resolve. Registration is not completion: an unresolved shell is not a completed empty type. Completing an owner refreshes previously interned substituted views, including hidden descendants. Body emission may intern derived or dependency-bound types but cannot mutate completed nominal declarations. Unmapped external parameters use an explicit unknown-external state, not sentinel valid IDs.

A declaration-owned anonymous origin consists of its enclosing nominal origin and semantic member route. Routes distinguish common fields from fields under each variant. Concrete enclosing generic arguments qualify every inherited hidden origin, including a child whose own fields are concrete. A const-literal-owned origin belongs to its static required-const literal site and owning declaration or concrete materialisation. Runtime anonymous literals require an established receiving identity and never originate a type, even when their initialisers could fold. Repeated materialisation, aliases and copies preserve the established origin. An exported anonymous constant roots its hidden closure in its stable declaration origin, preserved by imports and re-exports. Local numeric IDs, field shape, consumer aliases and raw source offsets are not portable nominal identities.

A private named type needed for stored representation uses the stable owned source and declaration name. Two helper files can each own a `State`. Repeated references, applied arguments and inline descendants use that same root, not the path by which storage reached it. If either facade publishes the type, use its published origin and selected method set instead. Carrying a definition never creates a binding.

No `TypeId` identifies Never. Divergence is a callable contract, not a type shape. Function types intern an explicit return-contract variant. The function type itself remains an ordinary `TypeId`. Interning, equality, hashing, substitution and display include that variant. There is no `DataType::Never`, parsed Never type or canonical Never identity.

A reusable generic declaration is file-private metadata, not a canonical type or a public symbol. A callable or nominal declaration gives each of its own parameters a canonical owner and slot. A concrete source instance uses that declaration's stable origin and ordered canonical arguments, with evidence identities where required. Import and export spellings, donor-local parameter IDs and pending inference records are not part of that key.

### Compiler-owned and binding-backed symbols

Compiler-owned builtins define language operations, builtin type policy, runtime error identity and closed cast contracts. They are neither source declarations nor builder bindings.

Type lookup supplies `String` in every source environment. The usual no-shadowing rule rejects a declaration or import that conflicts with this alias. The name supplies no constructor, receiver-method owner or distinct conformance target. Type displays use `String` for text and `[String]` for a collection of texts. A diagnostic can explain the `[Char]` expansion when the element type matters.

Binding-backed packages expose stable package/symbol identities, opaque types, constants and free functions. They may have recursive package-local namespaces but do not expose source-defined receiver methods. Source-owned wrapper types supply method APIs over external handles. Source-module namespace records stay shallow and field-access-only.

Binding metadata maps to imports, helpers, glue or native operations after HIR. WIT component discovery validates a supported foreign profile and projects it once into canonical Moth types and binding identities. AST and HIR carry no WIT syntax. The value-only profile crosses independent semantic values, retains no Moth reference and returns independent Moth result graphs. Backend planning retains the closed boundary classification needed for Canonical ABI lowering.

Where a foreign annotation admits a text slot, `String` and `[Char]` select the same host contract. This introduces neither general alias lookup in the annotation grammar nor support for other collections.

Foreign `s8` through `s64` and `u8` through `u64` map to explicit `I*` and `U*` types. Foreign `f32`/`f64` map to `F32`/`F64`. `u8` does not imply `Byte`. The baseline WIT profile has no `f16` primitive, so `F16` needs an explicit foreign conversion or bit-representation contract. Foreign ABI carriers never select or rewrite a Moth-native Core or Builder type.

`Error.code` is a runtime Moth `U32` value with default `0`. It is distinct from compiler diagnostic codes, process-local IDs and Rust MON error codes. Its representation follows the ordinary numeric and runtime Error contracts.

An optional WIT-compatible export projects a package facade for foreign consumers without replacing its Moth interface or hiding Moth-only declarations. The bare `io` namespace is Core IO prelude policy, not a package category.

### Trusted scalar-parametric bindings

Compiler-owned Core and Builder registrations may declare linked numeric scalar inputs and success results, including exact Dec scales after substitution. Each linked parameter has one closed numeric limit. A signature can also have concrete numeric or `Bool` slots. Inputs are shared, success provenance is explicit and a declared built-in `Error!` channel is uniform across instances. This is not a generic container, callback or foreign host ABI. Ordinary file annotations and SDK registrations stay in their own concrete profiles. Package spelling, file location and annotation text cannot grant official registration authority or certify constraint evidence.

The canonical binding declaration includes the package and symbol identity, signature relationships, limits, access, provenance and callable evidence. The concrete instance adds ordered canonical scalar arguments. Re-exports and consumer-local rebinding preserve that identity. Available adapters and their versions are separate physical compatibility facts, not inputs to inference or public signature equality. The registry validates every mapping's exact tuple and its compatibility with the declared contract before publishing any of the registration. It rejects overlapping rows rather than choosing an order of precedence.

An eligible call gets a concrete semantic instance even when no target adapter exists. AST uses the same declared-slot inference and limit checks as source generics, then resolves an ordinary external target with a fully substituted signature. It never requests a generated Moth body for the binding. Target validation decides availability for executable demand. A source wrapper still uses normal source materialisation, and its frozen binding references rebase against the issuing semantic contract, not donor-local registry IDs.

Core Math uses this registration for `min`, `max`, `clamp` and `abs`.
Selection can preserve the backing of a shared decimal input. `abs`
declares `Error!` for every instance, independent of which exact types
can overflow. Trusted file-backed implementations keep their Core
origin. Their source files implement registry mappings, not new
declarations or new compile-time evaluation capabilities. The
[packages and builders progress matrix](docs/progress/packages-and-builders/@entry.moth)
records the available physical routes and their limits.

## Exact numeric identities and physical representation

The canonical numeric and cast references routed by `docs/developer-docs/language/overview.mtf` own the complete source contract and operator matrix. This section owns compiler identities and their separation from physical representation. Stage 4 > `Numeric typing and literal materialisation` owns construction-only inference and its publication boundary.

### Canonical numeric identities

The bounded numeric types are exactly:

```text
Signed integers:    I8, I16, I32, I64
Unsigned integers:  U8, U16, U32, U64
Binary floats:      F16, F32, F64
```

`Byte` remains a separate octet scalar, nominally distinct from `U8`, `I8` and `Char`, with no arithmetic. `Dec` and `Dec0` share the scale-zero identity. `Dec1` through `Dec256` retain their scale-specific identities. Leading-zero scales and scales above 256 are invalid.

An otherwise unconstrained whole literal defaults to `I32`, and an otherwise unconstrained binary-float literal defaults to `F64`. The grammar has no unsigned-literal category or unsigned default. Literal size never selects a type: an unconstrained whole value outside `I32` is diagnosed, while a `U64` receiver can materialise the full `U64` range directly. These defaults are language policy, not a builder or project setting.

### Semantic and physical separation

The numeric references own the full operator and conversion tables. Equal fixed types retain their type for eligible arithmetic, and mixed operands use the smallest supported common domain. No 32-bit integer or `F32` floor remains. Checked integer results fail at the selected result width. Every binary-float operation completes at its selected precision: `F16` rounds and checks finiteness after each language-level operation, even when a wider carrier computes it. Fixed-integer comparison remains exact for every pair, including `I64` and `U64`, without requiring a common arithmetic type.

Source-visible lengths, capacities, collection/map positional indices and fixed count-like builtin arguments use `I32`, with a maximum of `2_147_483_647` subject to stricter target or resource limits. Range counters retain their selected exact numeric type. Decimal exponentiation receives an `I32` exponent and keeps the base scale: `DecN ^ I32 -> DecN`.
Allocation byte products, offsets, alignment and address calculations use suitable checked physical-size/offset representations and arithmetic, independent of source-visible `I32` counts. A valid `I32` element count neither permits a byte-product overflow nor requires the physical byte size to fit in `I32`; for example, 300,000,000 `I64` elements represent 2.4 GB where target and resource limits permit. The backend's scalar-storage section owns this physical boundary.

Semantic type, scalar storage layout and computation carrier remain distinct. A Wasm carrier's wrapping or truncating behaviour is not Moth arithmetic. A wider register or scratch value may implement a checked operation, but cannot widen its result or delay its required check. Lowerers preserve exact identities, finite values, checked failures and rounding boundaries on every target. Build profiles and physical variants may change analysis effort, layout or allocation strategy, never the language's numeric types.

`Frontend stages > Stage 5: HIR and validation > Numeric ownership` defines layer responsibilities. `Backend-facing compiler handoff > Numeric scalar storage and carriers` defines physical handoff ownership.

## Public semantic interfaces

A public interface contains the complete semantic facts observable by consumers:

- exported origin identities and export bindings, each binding carrying its owned public route beside the leaf name
- canonical exported type shapes
- owned frozen constant graphs, including allocation sharing, completed collections and maps, structural resource, site-root and checked-link pieces and exact numeric width, precision or scale
- for open wrappers, the stable output type, one receiving mode and canonical type per slot key, completed defaults, slot predicates and portable composition data
- for stored inserts, whether the operand is a colon body or one whole value, with the whole value's type
- ordered common fields, variants and payload fields with completed typed defaults and the transitive reachable hidden-type closure
- generic parameter slots and their resolved limits, including the required trait surfaces even when the importer does not bind the trait name
- exported trait requirements and value-carried receiver surfaces with stable callable origins
- parameter access modes and callback contracts, including nested receiving signatures, invocation names and completed defaults, canonical input and return contracts and declared retention destinations
- whole callable return contracts, including Never, distinct from ordinary success and error slots
- mutation, optional-transfer eligibility and effects
- complete result provenance, including fresh roots, parameter aliases, projections, detached stored results, result-to-result aliases and independent result graphs
- retained-parameter and outlives summaries
- retention cardinality and persistent-edge creation/destruction effects
- detached stored-result effects and whole-domain kills
- frontier-enabling retention effects and outcome-sensitive success/error effects
- external-boundary classifications
- summary-carried numeric constraint guarantees for fast use, semantic traps and escaping recoverable failure
- inferred suspension and outcome-sensitive mandatory channel transfer and logical endpoint capability contracts
- project-context provenance for every affected exported fact

Diagnostic provenance rides beside these facts. It holds export binding sites and, for each template in an exported constant, its declaration and slot sites, each with the package that owns it. An imported wrapper's diagnostics label those donor sites, as a local wrapper's do. The interface fingerprint excludes them.

Per-function calls, capabilities, resource uses and other backend-planning facts live in `ModuleLinkFacts`, not the semantic interface. Semantic constraint guarantees and public interface facts are derived from profile-independent authored semantics, never from an optional profile-dependent executable optimisation. A future optimiser must separately maintain correct executable reachability/link facts without changing those semantic summaries. Constraint guarantees ride the existing call summary and its existing interface equality. They add no separate fingerprint domain. Exported resources carry stable origins, never donor-local IDs, output paths, output routes or rendered URLs. The defining facade selects methods on its published nominal types. These methods stay attached through aliases and re-exports. Two facades publishing the same shared nominal origin must agree on the selected methods. No method creates an independent binding.

Foreign callable evidence enters these summaries only through compiler-authorised implementation provenance. The existing closed external numeric contract records fast semantics, possible semantic traps and possible recoverable failure independently. An opaque user-provided binding has unknown absence facts, even when its signature has no `Error!` slot. Official compiler-maintained packages and approved vendored Rust libraries may supply checked per-callable facts, including known hazards, without certifying their entire package as `must NOT_USE_FAST_MATH` or `must NOT_FAIL`. Builder registrations cannot promote themselves to trusted evidence. See the [constraints reference](docs/directives/constraints.mtf) for the guarantees checked over reachable calls.

A direct foreign re-export or a foreign reference in a frozen generic body has no Moth wrapper summary to compare. Its canonical binding includes the callable's numeric and suspension evidence. Rebinding requires the receiving registry to agree on both, including unknowns. The binding never confers authority on the receiving implementation. Target lowering uses the registry of the module that supplied the HIR.

### Public-surface and package-export validation

Validation transitively covers every interface fact above, including signatures, fields, aliases, constants, generic templates, evidence, receivers and all access/effect/lifetime summaries. AST validates resolved source surfaces. Later analysis completes and validates its summaries before interface publication.

Public closure and interface fingerprints include a wrapper's output and slot types, even when the output type doesn't mention a slot type. Importers rebuild any needed structure with consumer-local identities.

Stored templates keep the authored order and nesting of slot reads and presence guards independently of selected output. Each occurrence uses its surrounding receiving type or a fixed one. A typed default belongs to the shared key and retains its defining author through aliases. Application forwards declarations in read order, not argument evaluation order. An absent presence guard suppresses forwarding from its body; ordinary branch selection does not erase declarations.

Keep the name and declaration site of an unselected receiver method as diagnostic provenance only. An exact failed lookup can label that declaration without publishing a callable, listing private candidates or changing interface equality. A disconnected file contributes no declaration.

A named Custom Type may expose its declaration-owned anonymous descendants transitively. An exported anonymous constant may expose its literal-owned hidden closure. Interfaces publish the reachable definitions, callback signatures and completed defaults once under their original canonical origins. Importers intern that closure into consumer-local handles without re-inferring shapes or creating another identity for a re-export.

Private fields can retain private named types transitively. Keep one complete nominal definition. Carry the stable representation dependencies needed for layout, substitution, constants, copying, equality, access summaries, lifetime analysis and lowering. Record visibility once on field declarations. Preserve it and the owning module through remapping, aliases and re-exports. Consumer source lookup cannot enter a private field or bind its private type. Check public paths independently, even when a type was already reached through private storage. A change in hidden representation invalidates consumers that depend on it.

These permissions do not expose an unrelated private named type, a private receiver surface or a project-context fact prohibited by package policy. An exported signature cannot expose a private trait. Private declarations needed to instantiate a generic body belong to compiler-owned materialisation context, not the public interface. A hidden child can be projected locally after its named owner crosses an ordinary call or module boundary. It gains no standalone authored signature, alias, conformance or arbitrary generic-argument spelling.

The compiler records project provenance through folded values, compile-time-derived implementation facts and source/generated call edges. The build system owns external-package eligibility, including rejection when an exported function reaches a private project-dependent helper. Implementation-only dependence is not an escape from that policy.

Exported and custom-error boundary diagnostics carry a bounded failure witness (`BuiltinFailureWitness`). The witness retains at most three private call sites plus the terminal numeric operation or compound write-back, with its typed builtin cause codes and an elided-hop count for any further hops. The bound lives in the single shared `retain_bounded_witness_hops` in `src/compiler_frontend/ast/expressions/failure_facts.rs`, used by both the AST and HIR witness walkers. Source order selects the witness at each hop and canonical diagnostic ordering ignores worker completion order, so parallel and repeated compilation agree. The walk is a deterministic depth-first search over those ordered contributors: it skips recursive back-edges and backtracks from dead ends, so a later real producer behind an earlier recursive call still supplies the origin. The same-compound write-back keeps precedence over its arithmetic wherever the remaining order starts. Cross-module leaves, external leaves and unresolvable callees stop the witness as terminal leaves, all without inventing an origin or cause codes, and only a skipped back-edge permits trying the next contributor. A missing summary is a compiler error, never evidence of no failure. Donor ownership is preserved because only stable identities resolve and donor-local IDs never cross the boundary. The boundary emits one diagnostic, not a cascade at every private hop.

The evidence and corrective guidance each implicit-failure, catch and error-boundary diagnostic must show live in the Diagnostics section of `docs/developer-docs/style-guide/style-guide.mtf`.

### Synthetic compile-time interfaces

Synthetic interfaces enter through ordinary dependency binding. They contain stable member identities, folded backend-neutral values, source locations, member fingerprints and provenance, with no AST, HIR or runtime body.

The build-owned `@project` interface publishes the predefined project field set, not helper constants or `$config` declarations. Its name and field contract stay fixed, and it remains the only build-supplied project-global interface because `@config.moth` publishes no namespace. AST consumes values and provenance but never owns bootstrap or namespace policy. The build document defines that field policy and package isolation.

## Fingerprints and reuse facts

Each successful base module has five distinct fingerprint domains. Semantic interface, implementation and source-dependency reuse facts must be independent of an optimisation profile for identical semantic inputs; profile-specific physical output artefacts remain distinct where required:

| Fingerprint | Contents and exclusions |
|---|---|
| Public interface | The complete canonical `PublicSemanticInterface`. Excludes private bodies, source locations, warnings, formatting metadata and non-public dormant entry work. |
| Implementation | Executable body semantics and non-interface implementation facts, including exported bodies whose public facts stay unchanged. Excludes dormant entry work and generated sidecar bodies. |
| Dormant entry activity | `@entry` start, top-level runtime work, fragments, builder-slot destinations and folded entry-local slot contributions. |
| Runtime dependencies | Backend-neutral calls, helpers, capabilities, target-gated operations, glue requirements, resource uses and site-root requirements of executable functions/root work. |
| Documentation | Public documentation, editor metadata and API-index data. |

A binding's public export route belongs to the public interface, so adding, removing or changing a route changes that fingerprint. It changes neither the declaration-origin identity nor the implementation fingerprint of an unchanged body.

Custom Type fingerprints preserve canonical hidden origins, ordered common and payload fields, selected tags, reachable callback contracts and completed defaults. Constant graphs preserve sharing and distinct equal allocations in their normalised identity inputs. Structural equality is not permission to merge nominal types or allocations. Donor-local indexes are remapped at publication rather than hashed as portable meaning.

Generated requests come from the active specialised AST. They are materialisation dependencies carried with link data, not runtime-dependency fingerprint contents. A changed request set follows implementation invalidation and updates the generated sidecars. Sidecars retain their own implementation, runtime and compatibility fingerprints.

Changing a signature relationship or limit changes the binding's semantic contract. An adapter-only change leaves that contract intact. A consumer that reuses physical implementations or runtime artefacts must invalidate the affected target separately. An alias or re-export never creates another concrete binding instance.

Resolved exact numeric types and values participate in the existing fingerprint domains they affect. Configuration may change folded values, executable behaviour and derived public, root or link facts while preserving declaration/export existence and declaration-origin identity. Provenance survives folding. Structural `$feature` selection requires separate selection-compatibility facts, not ordinary configuration folding.

Private implicit-failure changes use the existing implementation, dormant entry activity and runtime-dependency facts they affect. They create no new fingerprint domain. Entry implementation edits do not invalidate a facade's public interface when its public facts stay equal.

Resource bytes and rendered URLs are not semantic-origin identity. `docs/build-system-design.md` > `Incremental and persistent artefacts` owns recompilation, relinking and cache policy. Its resource section owns content/output invalidation.

## Generated concrete functions

Concrete generic functions live in generated sidecars owned by the consuming project or package boundary. Base module artefacts remain immutable.

A source request key contains the stable generic declaration, ordered canonical concrete types and required evidence identities. Each evidence identity pairs the full applied type with the canonical trait identity. The key identifies the demand, not the selected members. The requester retains those selections in its materialisation preparation. The declaring module publishes its validated generic template and the context needed to instantiate it. Only active executable demand survives as a durable request. A concrete binding target is not a source request and does not produce a sidecar.

The compiler canonicalises and deduplicates requests against an immutable view of published instances and work completed within its transaction. It owns materialisation, HIR validation, borrow analysis, lifetime/escape analysis, call-summary installation and semantic convergence. The build system owns the published set, sidecar storage, placement, reuse and atomic publication with the requesting module.

Each sidecar owns its concrete HIR, generated-local type environment or immutable canonical-to-local delta, borrow/lifetime facts, complete effect summaries, link facts, fingerprints and its own canonical numeric proof table computed from that executable's validated HIR before publication. It neither borrows the requester's mutable type environment nor extends the declaring dependency artefact. Its generated key and compatibility use concrete canonical types, evidence and the applicable ABI/language version, never a pending numeric recipe or semantic profile.

Nested requests, including cross-module and cross-package requests, converge inside the requesting compiler transaction using the requesting selections and the original declaring context. They never create another source-module job or alter provider-wave ordering. The compiler can materialise a selected generic method solely to verify an active guarantee. That body and any work needed only for its proof stay in the checking transaction. They do not become link dependencies or published sidecars. Build code does not filter requests later or rerun analyses to complete them.

The module outcome contract governs generated failures. A diagnosis discards the transaction's unpublished module/generated result. Operational failures and compiler bugs follow their distinct lanes. Already published independent artefacts remain immutable.

## Frontend stages

Stage 0 belongs to the build system. It selects graphs, source sets, provider order and command roots. It may schedule Stage 1 tokenization and Stage 2 header-syntax preparation before provider interfaces exist. Interface binding and subsequent local semantic stages run inside the canonical module service. Stage descriptions are ownership contracts, not independent build-side entry points.

### Stage 1: tokenization

Tokenization recognises lexical forms and records exact source locations, string/template delimiter context, numeric spelling, operator/assignment spacing and recognised directive syntax. Retained tokens belong to their source. Later consumers use bounded ranges and typed handles rather than cloned token vectors.

The lexer tracks balanced delimiters and the transition from a bracket head into body text. A colon or newline inside a nested callable head or body cannot start the surrounding template body. Recognise `..` as a single spread token in expression syntax. Paths, quoted strings, literal template text and embedded CSS or JavaScript retain their own delimiter rules. These boundaries require neither semantic types nor identifier casing.

The neutral numeric spelling and destination-aware materialisation service belongs to `moth-lexical`. Tokenization retains source-local spelling so the compiler can select that service for its receiving type, rather than assigning every literal an `i32` or `f64` value early.

The frontend owns every directive name, and there is no builder extension point. Tokenization and template parsing use one frontend registry while retaining their distinct lexical modes. A descriptor records ownership, permitted context, form, operand contract and effects. It does not grant arbitrary callbacks into semantic stages. Recognition distinguishes unknown names, wrong placement and unavailable capabilities.

Ordinary `.moth` starts in code mode. `.mtf` starts in an implicit template body while preserving original locations. Plain Markdown `.md` is prepared before tokenization and has no tokenizer entry mode. Tokenization does not resolve dependencies, types or declarations.

Structural `$feature` selection must exclude source before contained directives are resolved or graph/declaration facts are published. Its predicate grammar and lexical mechanism, including directive-controlled template body modes, remain open design. Ordinary static `if` provides no such exclusion.

### Stage 2: header syntax and interface binding

Header work separates provider-independent syntax preparation from binding against completed interfaces. A preparation lane is a source-processing context, such as canonical compilation or a separate check-only unit. It scopes syntax reuse without creating another physical source identity.

#### Header syntax preparation

Preparation is the sole owner of module-wide top-level declaration discovery. `PreparedHeaderSyntax` retains:

- tokens or source-kind payloads and source locations
- dependency/re-export clauses, direct selections and aliases
- declaration shells for constants, functions, Custom Types, aliases, traits and potential reusable generics
- source directive runs and their authored names, operand ranges and target attachment, including `$config` input-contract shells, `$export` visibility with its optional facade-relative public route, documentation comments and `$runtime` attachment to direct entry fragments
- entry-root const fragments and slot contributions with balanced template ranges and the key of a direct root insert
- root-local declaration and visibility scope facts for each present root
- dormant entry-root body separation and compile-time fragment placement information
- structural provider references and structural file references
- conservative local declaration-ordering hints
- diagnostics and identity/remap data

A Custom Type shell retains one parenthesised member list with ordered common fields, a mandatory colon when variants are present and variant payload lists. Inline anonymous field declarations recursively use that same shell owner. Payloads retain field lists, never another variant section at the payload's own depth. Fields retain declared types, callback signatures and default expression ranges for Stage 4. Nested parentheses, braces and colons keep their own depth.

Named callables put the signature and body inside braces. A colon separates the two, with `name {:` for an empty signature. Const functions retain an independent `#` before the opening brace. Callback slots and method requirements use head-only braces. In a file-level `Name = { ... }` declaration, retain the comma-separated common fields and method heads once. An empty list after whitespace and comments introduces an unrestricted reusable generic. A nonempty list declares a trait. Reject malformed members and constraint-only lists. Reserve `must` for execution constraints. A callable implementation requires its head/body colon. Control headers instead precede their body braces, and plain scopes contain statements directly. Parameter, result and requirement lists use commas with optional trailing commas, and newlines within those enclosed heads are whitespace. Contextual closure bodies remain with the executable-body parser. No callable signature uses pipes or `=>`.

One retained-shell parser classifies declarations from their context, markers and signature/body structure. It records bounded ranges without parse-failure retry, competing syntax scans or dependence on capitalisation. The compiler validates naming after the declaration category is known. Ordinary value-like names, including functions, fields, captures, regions, namespaces and all constants, use `snake_case`. Types, type aliases, variants and generic parameters use `PascalCase`, while traits use `UPPER_CASE`. Dependency aliases and public renames follow the resolved symbol category during binding. Unicode lexical validity stays shared, while category-specific case diagnostics remain compiler-owned. Head-only foreign annotations follow the same delimiter policy within their existing bounded ABI grammar.

Retain a top-level `name = reference` once, including the unresolved reference and both source spans. Its category can depend on an imported trait. Defer the category and any runtime placement check for this form to binding.

Source-kind adapters may synthesise ordinary declarations. The `@mod` and `@package` roles reject authored root runtime/output activity. `@entry` retains the corresponding dormant work and fragment facts.

Preparation retains public visibility and its route as one fact, `HeaderExportMode::Public { route }`, on the eligible header or retained dependency clause. The `$export` annotation is not retained a second time. Preparation stores the route here as a boundary-local `PathId` plus authored operand span; neither crosses a module or build boundary. Stage 0's facade-route summary and the public-interface projection each convert that fact into the owned canonical `/`-joined `PublicExportRoute` beside the public leaf name. It is never a dependency to resolve, a rename or a declaration-origin fact. Preparation validates it as path components, rejects an empty, `.`, `..` or extension-bearing segment and records the authored operand span for later collision diagnostics.

For a facade method list retain the receiver and method names with their spans once. Resolve each receiver through the completed facade bindings and each selection against its local nominal catalogue. Method selections never become routes or structural references.

Preparation neither checks executable bodies nor folds expressions. It attaches one contiguous run of distinct source directives to the immediately following header declaration, eligible dependency clause, facade method list or direct entry fragment permitted by the directive's target contract. Multiple directives may share a line without commas. Every repeated name is rejected with both source sites. A new directive terminates a previous operand only at the outer source-expression depth, while the target must begin on a following line. Blank lines and scope boundaries break attachment. AST statement parsing owns equivalent annotation runs inside executable bodies, without introducing a second header scan. Each directive validates its own target and semantic requirements independently of other directives and source order.

Runs targeting executable entry work stay with the retained dormant body. The source-directive owner retains `$region`'s required bare label and its span as a declaration-name operand, not an expression to fold or a dependency reference. AST applies that attachment to the eligible statement's existing body scopes. It does not search descendants for a suitable target or inherit a region label through numeric-constraint flags.

At an executable entry-root statement boundary, a bare `TEMPLATE_HEAD` starts a const-required synthetic fragment declaration. A parameterless `$runtime` directive on a preceding line marks one direct body fragment for runtime evaluation. Resolve attachment before partitioning fragments, retain the target span and reject `$runtime` on a named builder `in`. The ordinary source-directive parser handles stacking, duplicates and attachment. Unmarked fragments must fold.

Both fragment forms leave the cursor after the closing bracket. The next token must end the line or file. Diagnose a semicolon as an invalid closer. Other trailing code on the same line reports MOTH-SYNTAX-0030 at its first token. In other file roles, identify the unsupported fragment before checking layout. Retain directive operands and template ranges for the AST expression and TIR owners. File classification reads retained tokens and dense path rows without inspecting surrounding expressions.

The config dependency-clause lane retains one typed ObVer build, one canonical package name, its optional root alias and the authored spans. It uses the owned frontend path and header grammar, not a build-side parser. This declaration is a bootstrap input, not an ordinary structural provider reference, file reference or symbol binding. Ordinary source can bind selected roots but cannot qualify them with a build. This config form does not change Custom Type variant construction.

Input-contract shells do not create provider edges. Config compilation precedes source-graph construction, so an authored file-value path in `@config.moth` is diagnosed rather than resolved into a graph edge.

#### Interface binding

Binding resolves retained clauses against immutable provider interfaces and produces `BoundModuleHeaders`: stable origins/export bindings, canonical types and folded values, final file-local visibility, source and binding-package namespaces, receiver surfaces, prelude/builtin reservations and completed collision results.

For a retained top-level `name = reference`, check whether the right side names a visible trait or closed numeric family in the completed file scope. Include forward and imported traits. A limit declares file-private generic metadata and creates no entry work or constant evaluation. Otherwise keep the ordinary binding path. In particular, a reference absent from the file scope can read an earlier entry-local value. Stage 4 resolves those reads in statement order and diagnoses missing, forward and self references. Apply category naming after classification. Neither capitalisation nor a second parse chooses the role.

Preparation assigns nominal slot IDs in the order of the explicit `of` list. Binding resolves their limits and checks field use. For a callable, binding collects ordered slots from the retained signature, distinguishing repeated uses of a reusable name from fresh direct trait inputs. Stage 4 resolves the semantic parameter types and validates the declared relationships.

Provider-created binding interfaces may be available before source compilation. Source providers must compile first. Binding never copies provider declarations into a consumer, reparses source or bypasses a facade. It passes resolved file-reference facts to AST without interpreting their value meaning.

An expression-qualified occurrence (`@provider symbol`) is not an interface-selection clause. Binding resolves each occurrence once against the same provider interface as an authored direct selection, records the selected declaration against `(SourceId, PathSyntaxId)` and installs no local name, alias or namespace. Stage 0 already discovered its provider dependency. A missing or invalid selected declaration fails at that occurrence and never falls back to a file value.

#### Four reference classes

Keep these facts distinct:

| Fact | Consumer and purpose |
|---|---|
| Structural provider reference | Stage 0 provider-graph construction. |
| Structural file reference | Stage 0 content-source membership and physical input resolution. |
| Dependency symbol binding | File visibility and AST semantic use. |
| Local declaration-ordering edge | Stage 3 ordering within one module. |

A dependency clause may produce a provider edge and later a symbol binding. Its consumed path row is never also published as a structural file reference. A dependency-bound declaration is never a node in the consumer's local declaration graph.

A structural file reference retains its source-owned path handle, span and requested views. For physical requests, preparation distinguishes exact files from direct collections without deciding ownership or source eligibility. In particular, `.moth` can name protected source or an eligible raw example. Stage 0 settles that distinction under the declaring role's access rules.

A qualified expression occurrence contributes a structural provider reference and a per-occurrence selected-symbol fact. It creates no dependency symbol binding and no file-local name. When it appears in a constant initializer or a synthetic `.mtf` content body, its resolved local declaration participates in ordering through that containing declaration's existing local edge. It never becomes a standalone ordering node.

At top level, an unassigned `@module symbol, other` remains an ordinary dependency clause rather than a qualified expression primary. The qualified expression form applies in value positions, including template heads.

Local edges cover alias targets, reusable generic uses and their local trait limits, common and payload field types and defaults, inline anonymous descendants, signature types, explicit constant types, constant initialisers, fixed capacities, structurally visible const-template controls and trait member and direct limit references that require local ordering. Inactive variants still contribute authored declaration dependencies. Declaration-shell parsing is shared with body-local declaration parsing where the syntax is equivalent.

#### Source-kind adapters

An `.mtf` source contributes one private synthetic `content #String` declaration. Only its synthetic outer body is implicitly `$md`. AST builds it over the original body tokens. Every authored child uses ordinary template parsing, receiving and formatting rules. A parent's formatter does not become the child's formatter.

Qualified occurrences inside `.mtf` template heads are dependencies of that generated `content` declaration. A selected same-module constant must order before `content`, and a selected cross-module or package provider must be a Stage 0 graph dependency in canonical discovery. A check-only unit records that provider dependency as a job-local binding instead, and nested content reached from a file value takes the same authored walk at every level. Every `@intro.mtf::Content` selection resolves to the same synthetic declaration identity. Both cycle directions are diagnosed by the existing owners. Stage 0 catches cross-module and provider cycles, and Stage 3 catches cycles inside one module. No template-only ordering pass, constant registry or second fold exists.

Only an authorised `Content` occurrence admits a document through a file expression. Direct template requests supply their own inputs. The generated name is private: no dependency clause, namespace or export can reach it. A raw view contributes no synthetic declaration, ordering edge, nested references or prelude demand, regardless of the extension.

Plain `.md` renders raw Markdown to HTML and contributes the same declaration shape with a synthetic string-literal initialiser. Ordering and AST folding then treat both as ordinary constants. Neither creates a separate AST, HIR, borrow or backend pipeline.

A content selection of a recognised optional source kind which the active builder doesn't support receives a typed diagnostic at that occurrence. Its URL, text and byte views stay available. `.moth` and `.mtf` are fixed compiler-supported source kinds under every builder. Plain `.md` remains builder-selectable.

The fixed compiler-standard `.mtf` constant prelude merges public compile-time constants from the official Core/MothSource `@core/html` and `@core/css` provider interfaces. Their package roots are `packages/core/html` and `packages/core/css`, registered once by the common builder surface through `SourcePackageRegistry` for every builder, including custom SDK builders. An authored or builder package cannot replace either official root. Both providers precede every `.mtf` consumer in directory, single-file and check-only compilation, and a failed or blocked prelude provider blocks its consumer. Header binding rejects a public constant name exported by both providers before any consumer body evaluates, whether or not a template uses it. Both packages are compiler-shipped Core roots, so the report takes the internal infrastructure-failure lane at header parsing and names both packages and the name rather than becoming a source diagnostic. Runtime values, types and private constants do not enter the flat prelude. Only a public constant exported at the provider package's facade root enters it under its exported name, including when another file in that package supplies it with `as`. A constant exported under a route never enters the flat prelude; it stays reachable only through an explicit qualified occurrence naming that route. A re-export or alias of a declaration from another package does not. All project-specific data reaches `.mtf` through explicit qualified references. This policy is independent of builder-selected runtime packages such as `@builder/web/canvas`.

#### Direct Moth template service

The direct service reuses tokenization, synthetic-header preparation, local ordering and AST folding. It extracts folded `content` and warnings, then stops before HIR, borrow/target validation, lowering and output writing.

For a standalone source it owns preparation through folding. For a Stage 0 content bundle it consumes the retained preparations without repeating them. Tooling supplies inputs and receives owned folded values, never assembling raw stages itself.

The service owns the bundle's source database and live span builders through folding/extraction. It finalises tables after AST readers end. If discovery fails first, the preparation owner finalises its known snapshots at that terminal boundary. Aggregation retains each document's warning context even when a later document fails. Private discovery normalises source identities once before success or diagnosis, as specified by the data-layout authority.

Duplicate inputs report their whole path when it fits the path table and reuse their validated request-relative identity otherwise. Inputs without a common ancestor have no relative identities to reuse. If either whole path cannot be represented, the native-path or logical-path capacity failure takes precedence over the common-ancestor diagnostic.

#### Project config compilation service

One named compiler service prepares the single authored config source, binds its permitted compiler surface, orders declarations and performs AST checking/folding. It applies the same exact numeric types and `I32`/`F64` defaults as source compilation and produces no HIR, borrow facts, link facts or public module interface.

It returns typed folded settings, input-contract results, original key/argument locations and diagnostics. It returns retained exact external package declarations separately from folded values. Config binds no dependency symbols and never evaluates package code. Build-owned consumers apply the settings and resolve the declarations before Stage 0 constructs source graphs, without rescanning source or composing compiler stages.

The config outcome returns its live source-local span owner on success and diagnosis. Build validation may still produce spans during config application and output-path checks, so that owner freezes only after those consumers finish. Both short services preserve the same source/identity contracts as canonical compilation.

### Stage 3: local declaration ordering

Stage 3 orders retained local declaration prerequisites and preserves source order among independent declarations. It rejects cycles in the facts actually required. Collapsing a callable's contract, body and defaults into one declaration node must not reject an otherwise acyclic completion. Stage 0 has already ordered providers. Stage 3 appends builtins and the dormant entry-root start after declarations.

Same-file constants retain source-order semantics and reject forward references. Cross-file constants use header-provided local edges. Cross-module constants are already folded interface facts. Directive retention changes none of these rules.

A qualified reference in a constant initialiser or synthetic `.mtf` content contributes its resolved local declaration to the containing declaration's existing ordering hints. Imported and provider targets use provider edges and create no local header. Same-file forward-reference and self-reference rules apply unchanged. Stage 3 diagnoses cycles inside one module, while Stage 0 already ordered cross-module providers.

A concrete required edge with no local declaration is a graph diagnostic. A conservative symbol-shaped hint that cannot be identified as local may reach AST for a precise type/expression diagnostic. Unresolved hints do not all become missing-header errors.

AST consumes the resulting declaration order and retains completed work when exact const prerequisites require later completion. A dependent fact resumes when its particular prerequisites are ready. Local nominal identities are registered before alias targets resolve. Completed member shells follow the alias targets and capacity constants they require. An alias that folds a module constant is published only after its ordered prerequisites complete, never provisionally.

Stage 3 does not order modules or body-local declarations, scan executable bodies or copy dependency symbols into its graph. Ordinary runtime body references do not become declaration-ordering edges. A slot loop's source type is a prerequisite of the constant or const function which declares it. Exact required const prerequisites come from their owning semantic producers and use retained completion work. The dormant entry root is not a dependency participant. Missing structurally knowable local edges belong in preparation. Missing providers belong in Stage 0.

### Stage 4: AST semantics

The typed abstract syntax tree (AST) stage consumes sorted shells and bound visibility. It resolves declarations and canonical types, parses/checks executable bodies, applies receiving-context rules, folds constants/templates, validates public surfaces and prepares active executable work for HIR.

Its owners cover body-local declarations, generic inference/evidence, structural matching, casts, file values, callback contracts, TIR and builder root slot contributions. Root slot facts enter the non-HIR lane through ordinary visibility, never through downstream constant-name scans. A root slot which receives a type exported by a builder-shipped package makes a direct insert's key an implicit provider dependency, ordered and bound like the template prelude and without a visible name.

A receiving shape invalidated by a resolved package alias is a builder-definition failure in the host lane. The author of an insert cannot repair the builder's contract. A well-formed receiver with a mismatched contribution instead reports a source diagnostic at the contribution.

A binary `if condition { ... }` has sibling branch scopes inside one brace pair, with an optional line-initial `else:`. A first significant `case` after the opening brace selects full matching before the subject is checked as a Bool. The subject evaluates once. Each line-initial `case` owns its scope, with pattern captures available to its guard and body. The arm-list parser recognises headers at their active depth, including the first case on the next logical line. Commas never delimit arms. External headers retain ordinary logical-line expression continuation. The body's opening brace belongs to the control's own nesting depth, so braces inside a parenthesised callback argument cannot end the outer header. Reuse the expression and delimiter owners without a competing scan or parse retry.

The first logical-line arm of a subjectless `if` fixes the mode at that depth. `case` tries ordinary Bool and single-pattern predicates in order and requires a final `else:`. A receive in a predicate can wait. `when` admits channel offers only in a statement. Keep one arm and scope parser, reject mixed modes and diagnose a `when` arm on a subject. AST scopes a receive binding to the winning body. Visit arms in source order without suspension. Evaluate each guard once and prepare the operands once only if enabled. Then fairly commit at most one ready operation atomically. With none ready, take the optional `else:` immediately or wait.

Plain `{ ... }` scopes reuse ordinary lexical visibility and no-shadowing while preserving surrounding callable, loop and `then` targets. They produce no implicit value, declared lifetime identity, bulk cleanup or child-task join. Existing source-scope endpoint release still applies. `$region name` adds declared lifetime metadata to the directly owned bodies of an eligible runtime statement. Plain scopes are valid ordinary statement forms, including in const bodies, without granting new named-definition, config or entry-fragment permissions.

Ranges use exclusive `to` and inclusive `through`, with `by` retaining its step contract. The `&` character has no operator role. The statement loop parser normalises `loop { ... }` to the existing `loop true { ... }` contract. Ordinary exit analysis consumes self-targeting breaks and continues while preserving body returns and failures. This creates no separate loop IR or implicit yield. Block recovery uses `catch |err| { ... }` or unbound `catch { ... }` through the existing handler and value-production owners. Bracket template controls retain their own grammar and restrictions. Child dispatch and join belong to the callable invocation, independent of a block or declared region.

Synthetic control-flow scopes take their identity from the module's path interner. The
compiler-only component cannot collide with a source binding, and unrelated or parallel
frontend compilations cannot renumber those scopes.

The semantic order is:

```text
construct each authored body and collect its eligible numeric constraints
-> resolve body-local numeric origins, defaults and conflicts; finish body checking
-> fold required constants and final compile-time expressions, plus deterministic justified pure subexpressions at their owning boundaries
-> specialise known-Bool if branches
-> derive active generated requests and executable summaries
-> validate active terminality
-> hand the completed active AST to HIR
```

This specifies dependencies, not a fixed count of internal passes. `Static Bool control-flow specialisation` defines exactly what remains validated and what selection removes. A source branch must not become statically selected solely because optional whole-function speculation found a result, whether that speculation is profile-specific or runs in all profiles. Eager folding is permitted only when its fixed semantics and mandatory source validation evidence are preserved.

AST records actual implicit-failure contributors separately from authored catch eligibility at each occurrence. Checked numeric failure is implicit built-in failure, delivered by the enclosing handler or function contract without wrapping or an implicit panic. Private functions without an error slot infer and propagate actual failure inside the same module without postfix `!` at each internal call. This inferred failure is an internal lane, not a public effect row or a third error channel.

Built-in `Error!` materialises that failure as an `Error` value. A custom `E!` does not: its body needs local recovery or explicit mapping. Export validation requires callables without an error slot to discharge bare failure before publication and diagnoses those that do not. Handler selection and typed-error compatibility stay frontend-owned.

Statically known invalid numeric work remains a source diagnostic, including inside `Error!` and `catch`; catch eligibility never suppresses it. Compound write-back checks conversion to the destination separately and writes only after success.

Catch eligibility is occurrence-local safety syntax, not evidence that an expression can fail. A well-typed authored cast or arithmetic operation (including unary negation), at least two function/member calls at the selected expression level, or an actual compatible recoverable producer can make an expression eligible. Receiver-chain and sibling-operand calls count at that level; calls inside an argument are counted by that argument's own level and do not increase its parent count. An actually fallible nested argument still contributes its real failure to the protected expression and follows ordinary handler/function-contract delivery; only its call is excluded from the parent's authored count. Eligibility alone adds no error type, failure contributor or recoverable-runtime capability.

Handler types and fallback constraints are validated before failure analysis, even when a protected operation later proves infallible. A missing provisional summary is not proof of no failure and cannot justify removing a handler. Pruning waits for the relevant source/generated summaries and private failure-lane installation to converge; HIR revalidation and affected borrow, numeric-proof and link analyses precede publication.

#### Declaration readiness and validation order

Semantic readiness is specific to the fact a consumer needs. A nominal identity,
exact member type, alias target, callable signature, executable const body,
default value and constant value can become ready at different times. Readiness
does not imply that the enclosing declaration has completed all validation.
Existing semantic owners publish exact facts and retain unfinished work locally.
Pending capacities and defaults never masquerade as completed types or values.

Extend the existing declaration completion scheduler where a consumer needs a
missing fact. Retain the semantic reason and authored occurrence before dependency
deduplication. Use existing declaration, member and parameter identities. A
supplied slot needs its exact type and access contract. Omission additionally
needs that slot's completed default. A selected receiver call needs its selected
signature's prerequisites, without demanding unrelated receiver signatures or
defaults. Early availability never grants a source use that visibility or
same-file source-order rules forbid.

A waiting consumer retains its completed semantic work and resumes only after
its required facts complete. It preserves receiver acquisition, argument routing
and authored operand order without restarting the body parser. A failed required
prerequisite terminates its existing fail-fast owner. It never resumes the
consumer against an unavailable or provisional substitute. Cycle detection follows
the unfinished facts actually required, with authored dependency labels. An
active declaration alone does not prove a cycle between its independent facts.
The existing prohibition on recursive executable const bodies still applies.

Keep validation checkpoints that establish facts for downstream readers. Exact
alias completeness precedes trait resolution. All authored declarations, bodies
and defaults receive their required validation before successful publication,
including unused defaults and uncalled const bodies. Full validation uses the
existing deterministic traversal and owners. Readiness alone cannot mark it done.

Diagnostics preserve meaningful dependency and local validation order. A consumer
checks its own contract and prerequisites in the order defined by its semantic
owner. Argument labels precede the operands they admit, and a failed prerequisite
precedes dependent work. Independent errors follow deterministic traversal
order. For example, trait validation can report an unknown type before an
unrelated invalid constant. Fixing the first error must expose the second.

Stage 4 distinguishes local construction shape from declaration completion.
The head or body can establish a receiver before its nested declarations
finish. Use that receiver to complete earlier receiver-dependent operands,
such as typed slot defaults, in source order, then resume nested declarations.
Only an open head operand shares that boundary. An already applied value
contributes its result instead. Keep lexical visibility at the
authored operand and reuse numeric completion, slot intake and the declaration
scheduler. This local readiness is neither signature readiness nor publication.

Typed slot defaults are mandatory declaration prerequisites, not selected
arguments. Complete each once before composition,
capacity proof or evaluation of the enclosing expression's arguments. If an
earlier argument would fail when
executed and a later argument declares an invalid slot default, diagnose the
default first. Neither a supplied fill nor an inactive payload removes this
check. This also applies to ordinary expressions, including runtime calls, returns and mixed runtime templates. Retain typed work until
the enclosing expression's mandatory operands are complete. Then select and
evaluate required arguments once in authored order without requiring runtime
siblings to be constant, independently of the declaration schedule. A loop
header determines entry before the other arguments in its head, including
those written earlier. Capture value-consuming arguments once before the
first body execution, not on first output. Zero trips skip capture. A
presence-only argument is validated but never evaluated.

Inside a const function, explicit local `#` bindings and slot defaults finish
during body preparation. Source const calls are accepted in local `#` bindings
and executed with the surrounding constant environment. Completed wrapper
template applications fold inside const bodies, while open wrapper or
unapplied value-template expressions remain rejected by const execution.
Ordinary interpreted calls still execute when the function runs.

Module constant initializers admit direct value-producing `if` and match
forms. All arms are checked, and only the selected arm produces the constant
value, matching the evaluation semantics inside a const function.

Each readiness fact has one writer. Its publication wakes only affected
consumers. Readiness preserves ordinary-body recovery, provider ordering,
failure lanes and source and diagnostic lifetimes. No pending semantic work
crosses a boundary that promises a completed immutable artefact.

#### Ordinary-body diagnostic recovery

Each ordinary concrete function body, including a concrete receiver method, is fail-fast. Its first primary error is reported with useful related labels and the rest of the body is abandoned. Body-local nested constructs belong to their containing body and are not separate recovery roots.

After that first error, AST may check later ordinary concrete bodies in sorted header order through the existing signatures, bound visibility and bounded body token ranges. It never rescans for a function boundary or recovers statement by statement. A header needing no further semantic work, such as an already resolved Custom Type shell, is passed over. Recovery ends at the first header that needs another semantic producer, such as generic-template validation, a const template or the entry-root start, and at the first unavailable prerequisite. A shared-store capacity diagnostic also ends recovery, keeping the diagnostics already collected. These endings are fail-fast scope boundaries rather than budget stops, so they record no stop reason. Environment construction, declaration and signature completion, generated materialisation and const-template producers keep their fail-fast boundaries. Templates and generic calls inside an eligible body create no extra recovery root.

A valid signature stays usable when its body fails, so a wrong argument elsewhere remains an independent error. Checks that need body-derived failure, effect or other semantic facts from a failed or unvisited body are withheld. Recovery never installs a fabricated successful or infallible callee. A missing infallibility fact keeps its conservative may-fail meaning and produces no follow-on diagnostic.

A failed body's construction roots are dropped. Complete append-only facts it produced, such as interned types, strings and paths or unreachable expression, constant and TIR rows, may remain until the diagnosed module drops because no later body consumes them as its own facts. Recovery adds no per-body full snapshot, broad rollback or successful-path copy. Scope cleanup or a small append checkpoint is allowed only with a proved ownership and lifetime contract.

Before admitting each additional body, AST checks the module error allowance and charges a compiler-owned work guard with that body's full retained token length. It stops when the next body would exceed the remaining guard allowance, without skipping ahead to a smaller body. The first failed body belongs to normal compilation and is not charged. An admitted body is never interrupted, and existing numeric, template, allocation and recursion limits still apply. Disabling an error-count limit never disables the guard. Token accounting bounds additional admitted syntax, not wall-clock time or all semantic complexity.

Once emission records any error, AST captures the collected body diagnostics once and returns the diagnosed outcome. It skips finalisation, generated-request draining, HIR, borrow validation, generated completion and every later stage that needs a valid AST.

Recovery stops at the body boundary. Statement-level recovery would require its own isolation proof and work budget.

#### Dependencies and visibility

AST validates uses through bound file visibility. It never rebuilds dependencies or top-level visibility. One collision policy covers declarations, dependency clauses, aliases, prelude symbols and builtins, with no silent shadowing.

Ordinary local occurrence binding follows activation after the initialiser, as specified in [Bindings](docs/bindings/bindings.mtf) and [Shadowing](docs/bindings/shadowing.mtf). Retain the selected identity or enough lexical scope and position to preserve that visibility. A later mutation of a parent frame cannot make a later declaration visible to an earlier occurrence. Complete file-visible name reservation remains separate from local activation and value availability.

A top-level lookup that cannot work from sorted declarations and bound visibility reveals a missing preparation, binding, ordering or graph fact. It does not justify another discovery pass.

#### Type checking and coercion

Expressions have natural semantic types. Only an explicit receiving-boundary owner applies contextual coercion. These boundaries include declarations/assignments, returns, concrete parameters, fields, defaults, typed collection/map entries, string/template content, explicit cast targets and `then` arms with a known receiver.

Compiler and binding-backed calls use the same rule. AST carries `TypeId` through fields, receivers, calls, operators and compatibility checks. A receiving annotation does not retroactively change an already typed operator result.

#### Bracket construction

[Unified Bracket Construction](unified-bracket-construction-design.md) defines the contribution roles. The expression owner resolves them once from local evidence, an immediate receiver, a wrapper contract or a directive. Fix construction kind and nesting before numeric leaf inference. Each ordinary head item stores one element. In a head, only `..xs` expands one level. A colon leaves these roles unchanged. Only a direct `->` in an ordinary head item selects keyed construction. Keep map keys and values on their own typed path. Nested signatures and structural defaults keep their own punctuation.

Inside a body, `[x]` inserts one expression. To construct a collection as the child expression, use `[[x, y]]`. Its result then follows the ordinary body rule. Reject `[x, y]` and `[..x]` as bare body children. For element type `T`, compose one `T` or the members of a compatible sequence of `T`. Infer from immediate evidence only. An ordinary nested construction produces its own value. A structural `if` or `loop` inherits the receiving context. Resolve these roles before specialisation, so a generic element stays one element. Only an established character body or text slot can format `Bool`, fixed-width integers, binary floats and decimals implicitly. Direct character contributions and character collections already fit. `Byte` and `Error` require explicit conversion. Keep `CASTABLE_TO_STRING` and `TRY_CASTABLE_TO_STRING` evidence for explicit casts to `String`.

Reject ordinary empty colon bodies even with a known receiver. Preserve structural absence, explicitly supplied empty values, meaningful whitespace and controls that emit nothing. Simple collections and maps use ordinary typed construction. Fixed capacity requires a conservative upper bound on every path, including repetition. Measure fresh quoted or constructed `[N Char]` in Unicode scalars. An unknown bound, including one dependent on unresolved placement, is a source error in every profile.

Read each operand once at its authored position, including the membership and elements of a spread or an explicit copy before a later mutation. Preserve shared referents, earlier explicit effects and the failure order. Publish a receiving value only when construction completes. Runtime lowering preserves this ordering through ordinary typed operations and control flow. Target validation still owns support for the resulting operations.

#### Typed semantic expression ownership

The AST stage constructs a typed semantic expression IR while parsing, resolving receiving contexts and folding. It does not add an untyped whole-program AST or defer these decisions to HIR. A completed node records its resolved operation, ordered child IDs and one result shape. The safe operation enum remains beside the result in an array-of-structures row. `SuccessShape` is explicitly `Zero`, `One(TypeId)` or `Multiple(TypeRange)` with at least two entries; the optional error type is separate. An optional `none` is one optional-typed result, a missing default is distinct from zero results, and divergence remains a control-flow fact. Resolved numeric domain, conversions, cast evidence and failure disposition remain owned facts for folding and HIR lowering to consume. Folding receives the canonical result type and resolved operation directly rather than deriving semantic types from diagnostic spelling.

Separate these responsibilities at their real owners:

| Owner | Retained facts |
|---|---|
| Parser and receiving-context scratch | Unresolved numeric spelling/category handles, operator stacks and incomplete construction. These states live only until their owning body or expression boundary resolves them. |
| Body-local numeric construction | Explicit unresolved numeric origins, eligible constraint relationships and authored span witnesses for one executable body; no general type variables, placeholder `TypeId`s or persisted inference recipes. |
| Declarations and symbols | Declaration identity, visibility, binding mode, receiver identity and links to any real initialiser. A declaration without an initialiser does not manufacture a `NoValue` expression. |
| Callable and constructor contracts | Resolved parameter types, access/capability requirements, defaults, receiver information and the whole return contract (`Returns` with success/error slots, or `Never`). Parsing, inference and validation borrow the same contract and retain one argument-slot mapping. |
| Semantic expression store | Resolved value-producing operations, compact graph edges and authoritative result shapes. Zero results remain a real shape, distinct from a missing default. |
| Constant owner | Immutable value content and its resolved classification, including exact numeric values and structural strings. Repeated uses refer to content without expanding it into owned expression subtrees. `ConstValueStore` is the one module-local folded-value authority, and each dense `ConstValueId` names one node in its graph. |
| Occurrence and cold facts | Authored locations, diagnostic evidence, failure contributors, catch eligibility, required-const and runtime-content eligibility and synthetic-interface provenance where required. Shared constant content does not absorb occurrence-specific evidence. |
| TIR | Template structure and exact-view authority during AST semantics, under `Templates and TIR`. |

The common expression record does not carry declaration-only fields, cloned type syntax, absent-default sentinels or rare feature payloads. Underlying semantic types remain `TypeId`s. Authored type syntax stays with retained declarations and source ranges. Diagnostic compaction captures needed display facts into each report's `TypeDisplaySnapshot` before the module-local `TypeEnvironment` can be released. Frozen report views render from that snapshot and the frozen identity context, so no live `TypeEnvironment` or expression store is retained solely for diagnostic display.

Cold facts retain their semantic meaning through folding and replacement. Early pure folding may still need to retain selected fast-operation evidence for `must NOT_USE_FAST_MATH`, even when it removes the arithmetic node. An empty contributor list is not by itself proof that all facts are absent: catch eligibility, typed producer conflicts, explicit exits and deferred assertion/catch evidence can still matter. Failure summaries do not repeatedly rescan expression subtrees to reconstruct origin lists. Facts needed after expression storage ends move into the consuming HIR or diagnostic owner first.

One `AstPhaseContext` owns the expression store paired with its module-local `TemplateIrStore`. Dynamic TIR expressions and overrides refer only to committed IDs in that expression domain. Each concrete generated AST build and each config or direct-template service has its own pair. No expression ID crosses those domains.

Store domains follow actual lifetimes. TIR-referenced expressions stay available for every exact-view consumer in their module build. Do not compact or remap expression IDs while any TIR view can still read them. After TIR's final structural, nested-value, folding, runtime-handoff and required census/debug readers finish, drop the TIR store and compact the completed AST graph from its surviving roots and owned default/metadata dependencies. Remap reachable nodes and typed side ranges into exact-capacity storage and release dead or replaced nodes only at that boundary. Dropping a view alone does not reclaim append-only entries.

Generic-body validation roots remain available through finalizer specialisation, terminality, failure-boundary and any TIR readers, then leave completed AST roots. The immutable generic template retains canonical syntax and context separately, from which a concrete body gets a distinct local graph. Candidate specialisations share unchanged immutable data without leaking replacements between candidates.

Module compilation, generated materialisation, config and direct-template services consume the same semantic builders and fold owners through their defined entry points. Each service releases its scratch and expression stores after producing the owned values, executable data and diagnostic context needed by its outcome. Public interfaces contain canonical value/type facts, never expression IDs. HIR receives a deliberate projection and retains no AST/TIR authority.

Rejected representations include pointer tagging, a generic allocator framework, a lifetime-heavy arena library, node-level `Arc`s, global hash-consing and per-field maps. Also rejected are a recursive compatibility tree, a second constant-value language, an evaluator callback framework, a global semantic registry and unused future-only variants. Existing shared owners remain where their lifetime and semantics justify them. New indirection must remove work, establish an invariant or own a real lifetime.

#### Result slots and receiving boundaries

An expression produces zero, one or multiple ordered result slots. The common zero/single representation is allocation-free. A multiple-result payload contains at least two slot types. There is one authoritative resolved result shape per expression, not a duplicated call-local return list.

An optional `none` is one result. Zero results do not imply divergence. Never is a callable contract, not a result shape. Terminality remains a separate control-flow fact. A single collection or Custom Type value is also one result, not a way to transport multiple returns.

Single-value consumers validate exactly one slot. Multi-bind, returns and value-producing control flow validate arity and coercion per slot. A producer executes once regardless of result count. Folded multi-result producers use ordered ordinary single-valued constants through the same receiving path, without a synthetic tuple type or an external-only value hierarchy.

All right-hand results are computed before assigning existing multi-bind targets. Distinct result slots preserve result-to-parameter and result-to-result provenance. They do not prove separate allocations or pairwise disjointness, including when a summary classifies results as fresh.

Source misuse receives a typed arity/type diagnostic at its receiving site. A completed semantic node with an invalid shape violates a compiler invariant. No consumer silently selects the first slot, substitutes an optional `none` for zero results or manufactures a tuple to fit a single-value API. Physical result packing belongs only to ABI owners.

#### Numeric typing and literal materialisation

AST constructs one numeric resolution state per executable body, including the body root and nested control flow. A binding has one static type. The state is numeric-only and construction-owned: it retains unresolved literal origins, lexical category/spelling handles and source-span witnesses, plus eligible numeric constraints. It is not a general unknown type, a placeholder `TypeId`, a second AST or a durable expression recipe. Resolved structure remains fixed while numeric leaves are pending.

Represent an unresolved numeric origin explicitly. `None`, `TypeId(0)` or a concrete type such as `I32` cannot stand for that origin. Known composite structure with pending numeric leaves remains construction-owned until completion can intern its canonical type.

Constraints come only from eligible exact receiving boundaries and numeric equalities: annotations, writes/copies of one binding, concrete parameter and result slots, fields, typed collection entries, value-producing receivers, and equality links through copies or an existing numeric generic parameter. No value/range guesses, trait/effect/backend choices, search over conversions or callee-body inspection choose a type. One generic signature can connect existing numeric origins; each concrete generic body gets its own state.

The body considers all eligible uses before defaulting. Priority is exact receiving context, then a local concrete numeric peer for unresolved literal arithmetic, then the language default. Conflicting exact constraints produce `MOTH-TYPE-0001` with both receiving witnesses in authored order. Authored-order keys survive equality-class unions, so traversal, hashing and worker scheduling cannot choose a winner or reorder the evidence. An unconstrained whole origin defaults to `I32`, and an unconstrained decimal/exponent binary-float origin to `F64`. Literal size never selects a narrower or wider type, so an unconstrained whole value outside `I32` is diagnosed.

Receiving context reaches unresolved raw numeric leaves through arithmetic and grouping, including raw literal leaves beside already named operands. It stops at binding references, concrete values or results, explicit cast operands, comparison/logical result boundaries and the decimal-power exponent edge. A call argument uses its parameter slot's established context: an exact concrete type when known, or an existing numeric origin/equality carried by the same generic type parameter. For propagation of unresolved numeric origins, a call result is normally a barrier. An existing generic signature may carry the same numeric origin through an established parameter/result equality, such as `T -> T`; this forwards only that origin. An unresolved generic slot without that equality still blocks numeric-origin propagation. A separately established concrete slot can supply context to a nested call under `Generics`. An expected result never searches the callee body, creates an unrestricted generic unknown or retags a concrete result. A local numeric peer supplies context only to unresolved raw literal arithmetic, never to retag an existing named operand or result.

For example, the raw `1` receives `I64` in the first body while the named `base` remains `I32`:

```moth
base I32 = 10
total I64 = base + 1
```

The later `U64` use does not infer backwards through the completed named addition in the second body, so `base` defaults to `I32` and the call is rejected:

```moth
base = 1
twice = base + base
take_u64(twice)
```

An independent eligible `take_u64(base)` constraint can resolve the binding before forward promotion. An existing generic identity signature `T -> T` can also connect its argument and result numeric origin: `value = identity(1); take_u64(value)` selects `U64` from the later use. This is signature equality only; the compiler does not inspect `identity`'s body, and each concrete instance still receives its own body-local state.

Whole literals may initialise fixed integers, binary floats, `Byte` and `Dec` directly at the resolved destination. They never pass through an `I32` intermediary. Decimal/exponent spelling cannot initialise an integer or `Byte` merely because its mathematical value is integral. Binary floats round directly to `F16`, `F32` or `F64` using round-to-nearest, ties-to-even. Inexact finite values, subnormals and signed zero retain their ordinary semantics, and a non-finite rounded value is rejected. Signed minima materialise with their sign without first rejecting the positive magnitude. Negative values cannot initialise unsigned types or `Byte`. `DecN` materialises against its exact decimal scale, with no binary rounding and no scale inference from value.

The shared `moth-lexical` owner supplies spelling classification and destination-aware materialisation without a fixed `i32`/`f64` bottleneck. The compiler selects the destination and owns `TypeId` resolution, operator rules and semantic folding. Compile-time constants resolve at their declaration boundary. Config, direct-template and other synthetic single-file services finish the same exact types and defaults before returning; no unresolved body state escapes.

Canonical numeric references own the full operator matrix. Each operation checks its result in its selected semantic type: equal fixed-type operands keep that type and an out-of-range result fails there rather than widening. Mixed types use the smallest supported common operand domain, with no 32-bit floor. Binary-float operations complete at their selected precision; every `F16` result is rounded and checked for finiteness before a later operation consumes it, even where an `F32` carrier performs the computation. Storage size and carrier width do not widen the semantic result. Comparison, explicit casts, assignment compatibility and operator selection remain separate decisions.

`$fast_math` selects the semantic arithmetic mode for resolved fixed-integer and binary-float operations. Resolution records `Ordinary` or `Fast` on the completed operation for its lexical scope. A resolved Dec domain always uses `Ordinary`. Mode selection changes neither operand typing nor operator eligibility, and it stays separate from failure delivery and optional proofs. See the [constraints reference](docs/directives/constraints.mtf) for source placement and guarantees and the [numeric backend contract](developer-docs/numeric-backend-contract/numeric-backend-contract.mtf) for operator and backend rules.

A `must` constraint never selects a mode. The callable head or statement that requires it retains one authored span per constraint. Nested scopes inherit the fast mode but not the constraint, because verification checks each guarantee over the whole reach of the boundary that wrote it. A trait demand records separate obligations for its selected methods. It does not change the methods' declared contracts. The same verifier checks both sets against settled call summaries. Public functions, methods and trait requirements include their declared guarantees in ordinary interface equality, not their spans.

Result-type resolution retains each completed operator's canonical result, source operand domains,
conversion boundaries and failure decision. Folding and HIR consume those facts rather than
selecting domains again. Decimal power retains its separate `I32` exponent edge. Exact
mixed-signedness comparisons retain both integer operand domains, even where arithmetic has no
common type. Numeric failure origins belong to the operation that introduces them. Ancestor
expressions retain summaries and authored recovery eligibility, not duplicate contributor lists.

Parenthesised groups use flat transient `GroupOpen` and `GroupClose` markers in one fragment stream. Parser frames and ordering floors keep nesting on heap stacks. Ordering consumes the markers before expression construction, so no group marker or group ID reaches completed AST, TIR expressions or HIR. Destination selection resolves permitted numeric leaves before materialisation, which precedes operator typing, named-constant substitution and folding. Completed AST and HIR retain canonical exact values and types only. No pending unknown, constraint recipe or numeric construction state survives body finalisation or publication.

`NumericConstructionState` owns dense origin/equality, binding and known-shape tables for one independent body domain. `numeric_known_shape.rs` preserves fixed collection/map/optional and declared generic structure while only numeric leaves remain open. `statements/numeric_body_completion.rs` materialises retained fragments once, upgrades pending scope slots and resumes statement continuations in authored order without reparsing or rerouting arguments. Closure bodies use separate domains, while ordinary lexical scopes remain in their enclosing body domain. Template TIR retains payload-free intake positions and per-domain intake queues in `templates/tir/numeric_intake.rs`, so body completion drains only its own work and installs completed expressions without scanning sibling templates.

Completion propagates explicit, equality and receiving constraints to a fixed point before defaulting independent unconstrained numeric origins. Dependent operations wait for their operands, then compute forward and validate their receivers. Resume only affected work, without reparsing bodies or repeatedly materialising subtrees. Mutable self-update cycles use the binding's explicit, initializer and receiving facts, with ordinary defaulting where permitted. A cycle that these rules cannot resolve needs an annotation diagnostic, never backwards promotion or a value-based width guess.

Numeric-dependent argument compatibility, cast classification, bound evidence and generated requests wait for resolved types. Completion preserves the existing argument-slot routing, access modes, callee identity and exact spans. Member lookup can use known receiver structure but cannot search numeric types for a matching method. Copying, collection access and signature-based forwarding don't create early defaulting boundaries.

Pending storage grows only with authored work under the existing resource policy. Check counters and capacities before growth. Retain originating and conflicting constraint witnesses without copying complete expression graphs. The bounded numeric owner adds no SAT/SMT solver, general unification engine, trait search or whole-project inference.

#### Core external constant evaluation

A binding may advertise a compiler-owned typed constant-evaluation operation beside its backend lowerings. AST dispatches that operation through the resolved stable binding identity into compiler-owned Rust evaluation. Package spelling, helper names, arbitrary callbacks, JavaScript execution and source purity annotations are not dispatch mechanisms.

Only trusted Core registrations can supply these evaluators. Parameters use shared access, success slots have the fresh-result classification, no error channel exists and the complete signature matches the operation's supported value contract. Ordered multiple results and supported optionals follow ordinary result-slot rules. A slot holds a `String`, `I32` or `Bool` value with at most one optional layer, so the operation's own slot table and the call's registered success types fully determine each stored value's type. Zero or several folded results replace the call with one ordinary constant result block. Opaque handles, unresolved types and unsupported value representations are ineligible. An invalid trusted registration or evaluator result is a compiler bug, not a fold refusal.

Required and opportunistic folding share one evaluator and ordinary constant owners. Normal visibility, argument order, access checks, arity and source handling syntax are validated first. Evaluation requires genuine compile-time inputs with the concrete data the operation observes. Shared access alone is not constness.

Every output slot retains its semantic type and conservative input/config/project provenance. Exported constants publish completed values. Consumers never rerun a provider's evaluator. Folding an ordinary runtime declaration does not turn it into a source constant declaration.

A fully folded call contributes no runtime call, helper or asset requirement, but keeps its semantic input dependencies. A visible Core call may fold even when the selected target lacks its runtime lowering. A surviving runtime call still requires that lowering, and folding never makes an unavailable package visible.

A missing evaluator or runtime argument produces a required-constant diagnostic where constness is required and retains the runtime call otherwise. The same distinction applies to a bounded evaluation refusal. An observing operation on an unresolved structural resource string cannot guess its characters: required folding diagnoses it, while opportunistic evaluation keeps the runtime operation. Checked-value failures retain the language's established compile-time failure policy rather than silently becoming runtime work.

Operations use deterministic work/output limits and checked capacities through the shared constant-evaluation owner. Refusal carries a typed reason and produces no partial output. Optional absence remains an ordinary successful value, distinct from refusal, zero results and an error channel. The trusted evaluator interface excludes fallible calls, mutable execution, arbitrary source-function interpretation and user-selected evaluators.

The closed operation vocabulary contains only registered operations with real consumers. Registration checks the complete signature before installation, and evaluation validates every returned slot. Provider JavaScript, Builder and Dependency registrations cannot select compiler-owned Rust evaluation. A runtime call may retain individually folded arguments without losing their evaluation order or effects.

#### Custom Types

The [Custom Type references](docs/custom-types/custom-type-declarations.mtf) own exact syntax and observable behaviour. Stage 4 completes the single nominal definition described under `Type identity`. A declaration has ordered common fields and may add a closed variant set. Declaration-owned anonymous fields recursively use that definition. Variants have no independent type, generic parameters or receiver namespace. Direct and mutual recursion in type declarations are excluded.

One constructor finisher consumes a borrowed view of common fields followed by the selected payload fields. It validates positional and named routing, duplicates, unknown labels, exact receiving types and required fields. Supplied expressions execute once in authored order before their values occupy declaration-ordered slots. Raw numeric leaves receive their declared exact type through the ordinary numeric owner. Optional fields without defaults remain required, and a supplied `none` is never replaced. Named field-only types require their named constructor. A variant-bearing type always selects a variant. Parentheses depend on the selected value's total common-plus-payload field count, not payload arity alone.

Field defaults are required compile-time expressions checked in the declaring environment even when every caller supplies a value. One completion walk derives an inline anonymous field-only default exactly when all descendants have explicit or derived defaults. A named child still needs an explicit field default. An inline child with variants stays required and never selects an implicit tag. Omission errors retain the nested member path. Construction consumes completed defaults without runtime expression evaluation or a recursive search for missing values.

Defaults cannot depend on generic parameters for their type, evaluation or value construction. A concrete inline subtree can derive a default within a generic declaration. Materialisation rebinds its hidden identity to the concrete enclosing instance without evaluating a generic-dependent expression. Derivation, freezing, import and runtime materialisation use the existing bounded constant graph owner. Applying a default has its own allocation scope. Repeated references inside it remain shared, while independent applications, including applying one child default to two derived parent fields, remain independent.

Every runtime anonymous literal node requires an established anonymous receiver, recursively, regardless of whether its initialisers could fold. A required-const literal can create the const-literal-owned nominal origin described under `Type identity`. Nested values complete before parent fields. Initialisers use the surrounding scope and run once in source order. Labels create no local bindings. Named empty declarations, declaration-owned empty children and required-const empty values remain valid. Existing anonymous constants may materialise at runtime with their already established nominal types. These rules create no universal unit or tuple type, and constness remains an evaluation boundary rather than a separate type family.

An established hidden receiver types a fresh anonymous literal, including fresh branches of a value-producing conditional. An existing value retains its own identity. Runtime branch literals without an established receiver fail at the missing receiving contract instead of inventing independent types, while distinct const origins never unify by shape. An independently established applied type supplies the enclosing generic arguments for nested fields. The compiler introduces no general row inference, implicit conversion to named types or inference of a closed variant set. A standalone hidden type cannot serve as an independent generic argument. Runtime collection and map elements cannot create independently inferred anonymous types. `Public semantic interfaces` owns the permitted named-parent and exported-constant crossings.

Common fields project directly. Payload fields require a successful resolved pattern, including when another expression already reveals the selected tag. AST records a field selector that distinguishes common storage from a selected variant's payload storage. One pattern resolver serves subject matches, single-predicate conditionals, ordered subjectless predicate cases, repeated statement predicate loops and existing conditional template heads. It validates the exact qualifier, selected field names, optional renames, access requests, duplicate selections, local names and scope rules. Capture order is independent of declaration order and omitted fields create no capture. A common-only pattern is irrefutable for the exact Custom Type. Nested destructuring and positional all-field capture are outside this contract.

Captures preserve storage projections and shared or mutable alias semantics. A computed subject evaluates once into a shared temporary and cannot supply authored mutation authority. A mutable container can replace an eligible field slot without making a readonly child allocation writable. Guarded selection tests the tag, establishes readonly capture views, evaluates the guard and activates requested mutable access only on its successful edge. A false guard retires that attempt's views and continues in source order with earlier effects intact. The memory authority owns overlap, selected-tag validity and runtime versus const access checks. AST retains those resolved phases for lowering instead of asking a backend to reconstruct them.

Only unguarded coverage closes an alternative. A later unguarded arm may close one tested earlier by a guard, and an unguarded common-only pattern covers the whole known Custom Type. Existing option, literal and relational coverage rules remain with their normal owner. A single-predicate value conditional still needs an `else` value. Repeated statement predicates evaluate the subject once per attempt, stop on mismatch and give each successful body fresh bindings. Fallthrough and `continue` re-evaluate the producer, while `break` does not. This creates no collection-valued statement loop or new repeating bracket host.

Receiver methods belong to a whole named type in the defining module. The canonical nominal receiver and the name identify a method, which reserves no file-visible name. Header preparation gives each method a provisional path in its receiver's own namespace, and AST settles uniqueness across aliases and files. Shared helpers can split implementations across participating files. Root-local declarations stay isolated. AST checks visibility for projections, pattern captures and constructors in the declaring context, including required const work. A constructor with a private common or selected payload field requires the defining module, even when a default exists. Anonymous types and variants have no directly attached methods. Generic alignment and structural matching use existing owners, and method names are checked against every common and payload field. A named value materialised from a constant retains this method surface. `~this = value` is an ordinary same-type whole-place replacement through the caller's mutable place. It commits after the right-hand side succeeds, supplies or defaults common fields again and carries no implicit old-field retention.

Equality and copy eligibility inspect the complete substituted type, including every inactive payload alternative. Equality compares a tag when present, common fields and only the active payload. Equal values of one empty type compare equal. Copy traverses the actual reachable graph while preserving internal sharing and separating mutable storage from the source. A callback in any possible field disables whole-type copy and equality. Text fields retain `String` equality. Other collections, maps, unrelated nominal types and general cycles gain no equality.

#### Call-shaped syntax and assertion intrinsics

One shared argument owner parses delimiters, commas, multiline whitespace, positional/named entries, mutable-access markers and expression boundaries. Signatures route values to parameter slots and retain that mapping for default, type and access validation. Custom Type constructors use the unified field contract above. Anonymous value literals use named-only entries with that same construction owner, without a fabricated callee signature. No consumer reroutes the source list.

A call whose declared contract is Never is valid only as a standalone statement. AST rejects it in every value-consuming position, including arguments, operators, constructors, casts, templates, collections, maps, conditions, assertion arguments, postfix `!`/`?`/`catch` and member continuation. The shared argument owner still routes its arguments. Never does not add a second call grammar.

AST validates `~` on existing-place writes and on existing mutable places passed to mutable parameters, including named argument values. Each existing multi-bind target carries its own marker, and all incoming results are evaluated before updates. Mutable receivers separately require `~` on an existing mutable place. Fresh values, including `copy place`, enter ordinary mutable parameters unmarked. A mutable alias declaration uses `writer ~= source` without marking the source. These forms express access, not inferred transfer or type identity.

Handler directives take at most one bare compile-time operand, reject escaping or mutable evaluation and reject the call spelling `$name(...)`. Core structural template forms keep their own head syntax: `from` reads with an optional value type and an optional completed compile-time default of the slot type, `in` named targets with a colon body or one whole argument, `if from` presence guards and value predicates and `loop from` slot loops with a mandatory collection type. The retired `$slot`, `$supplied`, `$in`, `$before`, `$after` and `$fresh` directives receive targeted diagnostics. Directives are compiler-defined; no builder or source file can extend the parser.

`assert` is a reserved statement intrinsic with the compiler-owned parameters `condition Bool` and `message String? = none`.

These expectations create no importable, shadowable or first-class function. Shared call validation handles argument shape, defaults, types and access. Assertion semantics handle placement, completed-statement suffix rejection and the prohibition on escaping message evaluation through implicit failure, `!`, `?`, `return`, `break` or `continue`.

A handled fallible expression retains its ordinary call/value location separately from the authored propagation-operator location. Call side-table mapping remains call-owned while escape diagnostics identify the operator.

The completed assertion carries a typed condition and typed optional message. Omission uses ordinary typed `none`. Even for a compile-time `true` condition, the message is parsed, type-checked, generic-inferred, evidence-checked and fully normalised, including nested templates. Finalisation replaces it with typed `none` and removes executable message demand. Retained private generic witnesses keep canonical validation-only requests until concrete failure-summary convergence. They use the ordinary provider materialisation route, then executable reachability removes validation-only sidecars before publication. No inactive TIR, runtime payload or executable link/target fact survives from that message.

A compile-time `false` or dynamic assertion retains message work only on the failure edge. Stage 5 defines its lazy lowering and target validation checks capability without silently discarding evaluation.

#### Value-producing blocks and terminality

Value-producing `if`, match and block-form `catch` are closed receiving constructs, valid where a receiver is explicit. Every producing path satisfies its required slot arity and types.

AST owns receiving-context and terminality diagnostics through one exit analysis. The summary retains independent fall-through, value-production, caller-return, divergence and nearest-loop break/continue facts. Alternative branches union those possibilities. Sequencing applies the next statement only to paths that can still fall through. Loop analysis consumes the nearest loop's break and continue facts at the loop boundary. A function requiring success results cannot fall through without producing them. A completed AST violating that rule is a compiler bug at HIR handoff. Both branches of a value-producing `if` satisfy completeness before static selection. Runtime conditions retain all-path rules. A standalone Never call may complete a block-form producing branch by diverging. The inline form remains a value-slot use and is rejected. An all-diverging producer still needs at least one producing path.

#### Callable return contracts

Each callable carries an explicit `Returns` versus `Never` envelope. Ordinary `Returns` keeps compact zero/one/multiple success slots and the independent error channel. `Never` is a whole contract with no success slots, no error channel and no ABI result. Consumers must not map Never onto an empty ordinary shape.

Source syntax is `-> !` immediately after the arrow. Mixed forms with success, optional or error slots are signature diagnostics. `T!` remains the final error slot of an ordinary contract.

The contract is exact on functions, receiver methods, callback signatures and closure bodies, interned function types, generic templates, generated concrete functions, trait requirements, public interfaces and binding-backed signatures. A diverging ordinary body does not match Never. Never does not satisfy an ordinary return. Changing a public callable between the two is a public semantic change.

A declared Never body is valid only when every reachable path in the specialised active AST diverges. Fall-through, `return`, `return!` and postfix `!`/`?` that return to the caller do not satisfy it. Proof sources are compile-time-false assertions, standalone Never calls, normalised-true loops with no reachable self-targeting `break`, lexical scopes, branches and exhaustive matches. Collection and range loops stay conservatively finite. Recursive Never proof cycles that depend on their own unvalidated contracts are rejected with `MOTH-RULE-0055` (`invalid_return_shape.never_proof_depends_on_cycle`) rather than accepted or raised as a compiler bug. A cycle that closes through a trait-bound call in a generic body is rejected after materialisation; see `Generics`.

An unannotated user function whose specialised body always diverges is rejected. The diagnostic offers `-> !` as the permanent-divergence choice and an ordinary type as the temporary-placeholder choice. Explicitly typed ordinary functions may diverge without becoming Never to callers. The compiler-owned entry is exempt.

Implicit built-in failure that can escape a Never body is a closed-boundary diagnostic. The body handles it locally. A Never call has no failure successor.

Generic Never calls infer from immediate arguments only. They have no result shape for expected-type inference.

Binding-backed Never requires explicit `@moth.sig ... -> !`. Mixed annotation forms are rejected. The compiler does not inspect the foreign body.

#### Constants, build configuration and Custom Type values

Header preparation discovers constant dependencies. AST checks and folds them. Source directives include `$config` and `$export`. `$config` marks an explicitly typed top-level compile-time binding in `@config.moth` or a selected source module as an input contract. `$export` publishes an eligible declaration, strict direct-selection dependency clause or method list in `@mod.moth` or `@package.moth`. A `--[...]` documentation comment is a marker token followed by an ordinary template. It joins the same prefix run and attaches one compile-time `String` to a declaration, including an eligible local declaration, or to its source file. A document is retained beside the headers with its target. Every top-level and file document folds after the module's declarations, so it adds no ordering edge. A local document folds where it is written. The binding name is a `$config` input key, its declared type is its contract and its initializer is the fallback; only a `$config`-marked binding may omit one. Project fields and ordinary helpers never supply or block inputs implicitly. Source directive names cannot repeat on one target.

Bootstrap defaults fold within the config service. Source defaults remain self-contained primitive literals or `none`, resolved after graph discovery and before module AST semantics. The resolved value is an ordinary folded constant, with no runtime wrapper, HIR category or visibility rule. The build document owns the exact domain, precedence and matching contract.

A module folds each ordinary constant and const template once. Exported facts are owned backend-neutral value graphs. Consumers do not parse or fold provider templates again. Required constness changes the evaluation boundary, not nominal identity or the value family.

An explicit `#` constant read by a runtime expression folds through one owner, `explicit_constant_operand`. Numeric constants replace numeric operator operands. `String` constants replace `is` and `is not` operands and runtime template interpolations. Plain text then folds; resource-bearing and site-root strings stay structural until URL rendering, so their comparisons and interpolations still render the page-relative URL. `String` operands of other operators keep their runtime operands, and a mixed expression keeps the runtime operation for its non-constant operands.

Named and anonymous Custom Type constants retain their ordinary nominal identities, completed common fields, selected tag and active payload. Their contents may include nested anonymous values, bound values and explicit named constructions. A value expression declares no nested type syntax and creates no shape conversion. Existing required-const callable, map, callback, resource and opaque-value eligibility still applies.

An eligible whole constant can become an ordinary runtime value with that same type. Each independent receiving occurrence materialises a fresh graph. A single materialisation preserves repeated references and distinct equal allocations from its frozen graph. Reading an already materialised binding follows ordinary alias semantics and creates no additional graph. Named values retain their methods. Hidden values retain the placement and publication rules under `Custom Types` and `Public semantic interfaces`.

Runtime-content validation reports the precise path of a compile-time-only or unsupported nested member. It does not impose an anonymous-value marker or blanket whole-value ban. Permitted projections and compile-time consumers remain available without materialising an ineligible whole value. The [constant Custom Type reference](docs/constants/constant-custom-values.mtf) owns the source contract. `Required const execution and deterministic eager folding` owns freezing and publication, and HIR consumes its completed graph without interpreter storage handles.

#### Static Bool control-flow specialisation

Ordinary statement and value-producing `if` use the normal folded Bool authority, with no config-specific branch node. Selection follows full name, visibility, type, generic-evidence, cast, constant-expression and value-production validation of both authored branches.

A known `true` selects the `then` branch. A known `false` selects the `else` branch or an empty scoped result when absent. Preserve the selected lexical scope. Runtime or unknown conditions remain ordinary `if`.

Terminality, declared Never validation and durable executable summaries use the active specialised AST. Inactive code publishes no generated request, HIR, effect, project-context, link or target fact. Every `if` remaining in HIR lowers a two-way runtime branch. This rule adds no match folding, loop unrolling or general control-flow partial evaluator.

Structural references were already graph-active before selection. Frontend errors in inactive ordinary branches remain errors. Structural `$feature` exclusion is a different earlier contract.

#### Generics

AST resolves the parameter slots collected during header binding and validates templates against their resolved limits. Each free function owns parameters in order of first use in its signature. A receiver method uses its nominal owner’s ordered parameters. A direct trait in a required shared or mutable input of an ordinary free function allocates a fresh anonymous parameter at each occurrence. Only repeated named parameters link slots. Each nominal type owns its explicit `of` list in declaration order. Publish parameter slots and resolved limits, not the reusable declaration. Reusing one name across owners never couples their specialisations. See [Generic declarations](docs/generics/generic-declarations.mtf).

Validate a generic body against its authored limits even if it is never called. For a numeric family, each operation, including an intermediate one, must be valid across the admitted types and have one uniform result relationship: an existing parameter or a concrete type. An eligible raw literal may use a generic receiver only when every admitted type can receive its spelling. Materialise it directly at the concrete type during specialisation. Neither operations nor literals narrow the declaration. A limit controls legal substitution and operations. A `must` constraint is a separate execution guarantee checked against settled call summaries.

AST infers function arguments from declared relationships, independently typed operands and concrete receiving types. A known slot can provide the expected success type of a nested call, including when an independently typed sibling fixes the slot. A waiting call with no numeric origin is a separate call-local obligation, not an unknown `TypeId` and not eligible for defaulting. AST keeps parsed arguments, slot routing, access, spans and handling while affected calls wait. It resumes them when the required receiving facts are ready, without reparsing or evaluating in readiness order. Insufficient evidence requires an annotation. A Never call uses arguments only. Only existing numeric origins can stay linked through signature equalities until later body-local uses settle them. Inference never inspects the callee body or searches traits, conversions or available adapters. After selecting types, validate limits, evidence and ordered success/error compatibility.

During one AST emission, calls to the same declaration with the same ordered type arguments share an immutable substituted signature. Retained calls share their declaration template. Neither table crosses the emitter's type and path domains. Argument evidence, closure checks, diagnostic locations and publication decisions belong to each call: sharing a signature never requests an instance or a target helper.

A generic nominal constructor requires its full applied type independently of the supplied field arguments. Substitution reaches common fields, payload fields, hidden descendants, defaults, callbacks and method surfaces through one nominal owner. It preserves enclosing-specialisation identity even for concrete children and refreshes views created before member completion. Defaults provide no generic inference and introduce no generic-dependent const evaluation.

`ModuleMaterialisationPreparation` is retained separately from the executable `Ast` and its expression store. Before HIR lowering consumes the `Ast` or that store is released, project the generic body to stable owned syntax and capture canonical owned callable signatures, receiver/type facts, folded defaults and module constants. The preparation contains no expression IDs, expression views or borrows into the completed expression store. Keep it through same-module generated requests and summary convergence. Freeze the stable generic context after those readers finish, then release preparation.

Retain local folded constants and aliases only for the union of the generic artefacts' installed local declarations. The existing nominal/default closure supplies their type dependencies. Inherited contexts keep their original authority, while shared donor source and identity domains retain their own lifetimes. A module without generic templates or an inherited context needs no local folded semantic closure.

Executable source calls request concrete bodies under `Generated concrete functions`. Registered scalar calls become exact external targets under `Trusted scalar-parametric bindings`. Template checking may resolve a target when the arguments are concrete, but publishes no executable demand. Both executable paths finish generic inference and evidence before HIR lowering and preserve argument evaluation order, result slots, Never where applicable, exact numeric types, source identity and callback contracts.

The declaring module proves a generic `-> !` body on its specialised template, whether or not anything calls it. Each generated concrete body passes through the same finaliser check again. Body proof never depends on type arguments. The module proof-cycle graph keys a dependency on a generated instance by its template path. A trait-bound Never call names the trait requirement in the template and the evidence method only in the generated instance, so the requester also checks one graph with exact call targets: its own concrete Never bodies plus every Never instance it materialises, each instance keyed by its generated identity because instance path spellings are local to one materialisation domain. A cycle that closes through a trait-bound call, such as an evidence method calling a generic that dispatches back to it, is rejected there with the same diagnostic at the requester's declaration. A cycle made only of generated instances is rejected earlier as recursive generic instantiation, and provider-only cycles are reported once a module instantiates them.

#### Traits, conformances and casts

Headers retain ordered requirements. AST checks only demanded pairs of fully applied types and resolved traits. Check eligibility before the limit. An empty limit requires no evidence. Numeric families use closed membership. An ordinary trait matches public common fields, runtime methods available at the demand or public builtin operations. Reject private field requirements. A method selected for a particular generic call grants no additional lookup rights to its recipient. Substitute direct `This` and compare exact canonical types, access, ordered results and the final error channel. Never matches only Never. Preserve nested callback compatibility. Resolve named arguments against the requirement before routing by slot. Report a mismatch at the demand. User traits may overlap freely.

Validate each generic body against its declared limits, even if unused. Symbolic forwarding uses one declared limit that implies the full demand, comparing members and guarantees with the same self type. During materialisation, project the corresponding subset of the supplied selection. A stronger concrete implementation cannot justify a weaker declaration that fails to imply the demand.

The requester captures each selection in its materialisation preparation before releasing the AST. A selected field uses its canonical owner and member identity. A method uses its callable origin and receiver arguments. A builtin uses the public operation and concrete receiver. The generated domain rebases these selections rather than searching its imports for substitutes. A missing member at the source demand is a source diagnostic. Loss of an already validated selection during rebasing is an internal failure.

Use the original declaring context for private requirements and captured methods. Installing a private method by origin does not add it to the value-carried surface or make it eligible for an unrelated demand. The verifier checks required execution guarantees against settled summaries before publication. Lower concrete projections, operations and calls with ordinary access, failure and provenance. HIR carries no trait evidence and build code has no matcher.

Cast evidence proves that an explicit source/target conversion is permitted. The sole source spelling is plain `cast expression`. Its target comes from an already concrete type at the immediate eligible typed receiver and never constrains the operand. The source resolves from its independent body-local constraints, including later eligible uses, or its default before AST classifies the exact source/target pair. The cast boundary blocks outer arithmetic receiving context, and a later use cannot invent a missing immediate target.

Builtin conversions use the compiler's pair table. For an eligible named Custom Type, the exact runtime method specified by the [core cast catalogue](docs/traits/core-cast-traits.mtf) supplies evidence after substitution. Use one rule for a bound and a cast. A core bound guarantees conversion through `cast`. It cannot imply an ordinary callable method on a builtin, and an ordinary method limit cannot establish a core proof. The catalogue covers the eleven fixed numeric targets plus `Bool`, `Char`, `String` and `Error`. `Byte` and `Dec` retain builtin conversions only.

Only builtin contracts can forbid overlap. Reject both exact conversion shapes for one canonical source and target together, even without a cast. Check unconditional conflicts when declarations are complete and dependent conflicts when substitution establishes them. Report the conversion, both method sites and a remedy at the declaration or application that establishes the conflict. Verify inferred failure at concrete convergence or generic materialisation before relying on infallibility. Never generate a dormant body just to compare signatures.

AST resolves evidence and folds permitted conversions. Builtin runtime conversions become explicit HIR cast operations. A cast that can fail follows the ordinary implicit failure contract (`catch`, `Error!` or the private same-module lane); no `cast!` form or separate cast-failure channel exists. Source-authored evidence becomes an ordinary direct source-function call before or during HIR lowering. Evidence metadata itself never enters HIR.

Contextual coercion remains separate from explicit casting. User-defined cast targets, generic target parameters, opaque foreign targets and a general user conversion framework are not implied. The canonical cast references own eligibility, handling syntax and the numeric target table.

#### Templates and TIR

AST owns all template semantics. Template IR (TIR) retains template structure while composition, formatting and folding are resolved. A view selects effective reads through module-owned override layers called overlays.

TIR handles structural work such as slot routing, wrappers and lazy control flow. A head applies at most one receiving wrapper, to the arguments after it or to a colon body. The retained receiver role decides that for a head without a body. Route each whole argument to its immediate key before composing it under that slot's body rules. Reject direct argument spread. An ordinary prefix can spread and a nested construction can spread internally. Each key has one receiving mode and one canonical type. An untyped read collects contributions and a typed read declares one value shared by every read of the key. Report conflicts at the declaration. A guard-only key uses the enclosing construction type.

A value slot checks its single supply against its exact type before composition. A whole argument takes the slot's type directly and a stored one keeps the type checked at its definition. Routing decides supplies statically, so a branch or loop can't decide whether a value is supplied.

`[card:]` leaves the default slot absent. A supplied empty value suppresses its fallback. Repeated slot occurrences reuse the routed source under its existing evaluation rules. Preserve each direct child's grouping through routing and expansion. The phase and view contracts below describe structural text. Typed construction also hands off completed sequences or ordinary runtime collection operations. Open wrappers remain statically known declarations. Const calls return completed values. Generic materialisation preserves contribution roles and exported wrapper contracts.

One module AST build owns one `TemplateIrStore`. Parser emission writes text, expressions, child templates, slots, inserts, wrappers and control-flow roots directly into that store. All TIR IDs are module-local typed IDs.

`Template` is a thin handle carrying a durable TIR reference and source location while AST construction is active. The reference contains a module-local root, the root phase and a value-carried `TemplateViewContext`. It is not a registry handle.

The phase sequence is:

```text
Parsed -> Composed -> Formatted -> Finalized
```

Folding requires `Composed` or later. AST-to-HIR handoff requires `Finalized`.

An exact `TirView` is the structural read authority after parser emission. Its `TirViewIdentity` contains the module-local root, phase and complete value context. The context contains only the optional expression and slot-resolution overlay IDs, whose payloads remain owned by the module store. This identity determines effective reads, preparation and cycle detection. Consumers do not carry parallel authority tokens, store identities, context tables or overlay stacks outside the view.

Each consumer folds its borrowed prepared view directly. There is no fold cache. Reuse of identical views is too low to justify copying inputs or normalising overlay chains for keys. A cache would need evidence of a net benefit and a complete lifetime and invalidation contract.

Recursive consumers use two explicit view transitions:

- Structural children preserve the current complete expression overlay. Parsed references inherit the current slot resolution. Composed or later references supply their own slot resolution. Resolved slot sources and structural helpers retain the complete current context.
- Nested-value transitions enter an independently owned nested `Template` through that value's complete context rather than inheriting the containing structural root's expression overlay.

A conditional TIR node retains one selector and one body. A loop node retains its header and body. A composed or finalised root overlay contains effective overrides for every structurally reachable descendant, including child templates, wrappers, resolved slot sources, conditional selectors and bodies, loop headers and bodies and helper roots. Exact-view traversal reads those effective values through the complete overlay, with structural fallback when no override exists.

One semantic preparation owner:

- validates every required reachable TIR root, node, overlay, wrapper and slot plan
- follows structural and nested-value transitions
- detects cycles by exact view identity
- classifies the value as foldable, runtime or helper
- gives a const-evaluable standalone `in` root the `SlotInsertHelper` kind so a constant binding can store it for later composition
- keeps a runtime-dependent standalone `in` root `NonConst` for const gates while value preparation retains its helper outcome
- preserves lazy runtime semantics
- treats missing authority as a compiler bug

Preparation validates and classifies. It does not perform final folding or HIR handoff.

Preparation has two semantic modes. `Value` permits either a folded or runtime result while preserving lazy runtime behaviour. `ConstRequired` validates every required structurally reachable conditional and loop body, plus required helpers, before the owning caller rejects a runtime result through the established const diagnostic. This validation includes retained bodies whose selectors are statically false.

Discovering runtime dependence does not end authority validation. Preparation still validates every required reachable TIR structure so a valid runtime classification cannot conceal malformed internal state.

For ordinary template values, a statically inactive branch or proven zero-trip
loop excludes its body from required source-call execution, even in a mixed
runtime construction. Preserve authored validation, dependencies and mandatory
declaration operands. A dynamic selector cannot defer a required call to
runtime. Complete such calls during Stage 4 before runtime handoff.

A fixed construction authored inside a skipped body, an unentered loop head
or a presence-only argument still needs a static capacity proof. Use declared
bounds without executing skipped source calls. This differs from a skipped
contribution inside a selected receiver:
that contribution adds zero. The completed parent proves its structural
children, including consumed arguments with no rendered occurrence. An
independent value argument keeps its own proof obligation.

Folding and runtime handoff consume the same exact `TirViewIdentity` accepted by preparation and use the same structural and nested-value transitions. `fold_prepared_template` is the sole constant-fold entry. Runtime materialisation accepts `PreparedRuntime` plus the exact view and produces only neutral owned runtime-handoff vocabulary. Neither path classifies again, reconstructs overlays or applies a second interpretation of template structure.

AST finalisation:

- requires all direct unmarked entry templates to fold, without an opportunistic runtime fallback
- retains direct fragments annotated with source `$runtime` on the preceding line as runtime fragments even when foldable
- folds fully constant ordinary template expressions into strings
- preserves runtime conditional and loop bodies for lazy lowering
- prepares runtime slot source and site plans
- removes helper-only artefacts and rejects a standalone `in` helper in a runtime value before the HIR handoff
- emits folded top-level fragment metadata
- replaces runtime templates with neutral owned handoff payloads

The TIR store is dropped before the completed AST leaves the stage.

A stored `in` helper keeps its classification through an identifier, namespace leaf or Custom Type field projection. A direct read in a structural composition position rebuilds the folded helper in the current TIR store for its immediate receiving template. Only the complete head value receives that permission. Ordinary arguments and operator operands do not inherit it from the surrounding template. The same rule applies in expression templates and direct entry fragments marked by a preceding `$runtime` directive. AST finalisation retains helper-only local declarations through authored validation and static branch checks, then omits them from runtime lowering.

For a character insert, the folded text projection keeps each direct child separate from surrounding text and sibling children. The child carries its selected contents. Rebuild that boundary without rerunning the initializer or guessing groups from bytes. The insert key is present even if no child emits. A whole-argument insert stores its checked operand and type instead.

Folded projection retains synthetic-interface dependencies at each contribution. The companion folded `String` carries the dependencies selected for its output, including selected empty output. Reusable slots and guards retain their own dependencies for later applications. HIR records an ordinary folded string read against the block that materialises it.

Direct root inserts fold through this AST/TIR path into `ModuleCompilerMetadata`, retaining their destination and authored span. The registered destination supplies the receiving type and whether it collects content or takes one value. Text stays structural and any other type is an owned folded value with no synthetic collection around a single value. Documentation comments also fold through ordinary const expression/template evaluation. Their text keeps the declaration path or logical source path it documents and its authored span in non-HIR metadata, not a detached entry fragment.

A typed contribution leads to its public declaration through the defining type identity, not the consumer's import spelling. Field declaration sites belong to the defining source domain and do not participate in type equality. Contribution and element sites describe occurrences, not allocation identities. An imported resource anchor cannot supply a missing local value site.

The lexer owns comments. In code a line comment runs to the line break. Inside square brackets it also ends before the first `]` that closes no `[` in the same comment, and its text is opaque. Brackets that hold only comments and layout disappear in the lexer when they sit in template body text, including the implicit body of a `.mtf` file. `$code` and `$css` bodies keep them as text. The text around them stays one run, so formatting, slot routing and capacity see exactly what they'd see without the comment. In every other position such brackets report MOTH-SYNTAX-0022, because later stages couldn't tell them from an empty `[]`. No line comment reaches the token stream, TIR or HIR. TIR does not cross this boundary and HIR does not recover metadata by scanning constant names.

A bare `if from` is a dedicated structural child form. Parsing records its key and body, and the slot schema walk registers the key and walks the body so a guard-only target participates in ordinary routing. A TIR-local `SuppliedGuard` node resolves during slot composition against the routed-presence fact for the receiving application, then the selected body replaces the node or an empty sequence removes it. A resolved guard never reaches HIR, and an unresolved one folds and hands off as no output. Exported constant projections retain an open guard and its body, and refuse a guard that would cross an output-conditioned wrapper. `TirSlotSchema` owns the per-key value-consumer facts that drop a payload whose only consumers are guards before the runtime or constant decision, without skipping required semantic validation. Guards classify as output-conditional for wrapper selection.

A predicate such as `[if from key is true: ...]` reads the slot's value instead of its presence. It lowers to a one-value slot loop around an ordinary conditional, so folding, publication and the runtime handoff reuse those owners and the argument is evaluated once. A present capture binds only in the selected body. An absent optional read or interpolation emits nothing unless its receiver takes the option itself.

No TIR store, ID, view, overlay, preparation type or registry crosses into a completed module, public interface, HIR or backend.

Missing roots, phases, overlays or exact-view authority are compiler bugs. Template meaning is never reconstructed from a second representation.

Dec formatting uses the common value-to-string path. It does not add Dec-specific TIR nodes.

`$escape_html` acts on the rendered body, not formatter input runs. Composition and portable template patterns preserve the application boundary around open reads, not around the shared supply. Folding encodes selected text and retains the number of pending applications on each deferred URL occurrence. Runtime lowering encodes the completed body without evaluating its inputs again. Child formatters keep their own semantics.

The `$md` formatter owns explicit section IDs. A bare `@#id` marker requires block start or whitespace before `@`; the ID starts with a Unicode alphabetic character and continues with Unicode alphanumeric characters, `_` or `-`. A closing star run belongs to surrounding emphasis. The marker is zero-width and labels no target, so it adds no rendered text.

A labelled link keeps precedence: `@target (label)` follows the existing link grammar, and marker-like text inside a link label, code span or opaque anchor stays literal. A marker assigns its ID to the heading, paragraph or list item that owns the surrounding block. A paragraph containing only a marker leaves no element, so an authored marker emits a standalone empty `span`; a synthetic marker with no source span emits nothing. One block reports a source diagnostic for a malformed marker or a second marker. Different blocks may reuse an ID without suffixing.

Unmarked headings have no `id`. IDs add no TIR node, anchor kind or metadata, and builders never scan rendered HTML to recreate them.

#### File values and resources

A dependency clause binds declarations or a namespace and produces no value. An explicit-extension expression path defaults to a tracked URL `String`. The [file value reference](docs/resources/file-values.mtf) owns the selectors and their types.

Stage 0 authorises and resolves each retained file request, then hands over an ordered selection of complete members or a typed failure at the authored occurrence. The [data-layout authority](compiler-data-layout-design.md#path-syntax-table) owns the retained member facts. Bare `@/` and checked links need no file resolution. AST diagnoses other extensionless non-dependency paths.

All retained occurrences are classified even when the containing expression later fails syntax validation. That error does not retract valid graph or input facts. A retained file failure does not displace the primary syntax error. Stage 0 denies a local semantic `.moth` request without probing the target. AST reports the no-file-value diagnostic from that outcome, not by inspecting the extension.

Ordinary static `if` keeps both branches structurally selected. A physical reference remains graph-active even when AST later removes its executable use. Referenced content is prepared and validated regardless of the consuming expression's eventual liveness. The canonical file-path reference owns the complete list of authored positions. The build document owns the discovery worklist and physical containment policy.

AST's file-value resolver receives the source-owned path identity and its resolved entry, never a filesystem resolver. It interprets:

- rendered content as the existing synthetic `content` constant, with no second parser or renderer
- a URL as a structural Resource piece with the [stable producer origin](#resource-origins) and an authored use site
- original text and bytes as ordinary `String` and `[Byte]` constants of the retained snapshot, never as source to prepare
- metadata from the authorised owner-relative logical path, without a payload read
- a `File(...)` record as ordinary fields holding those same values, with `none` for each unrequested view
- `@/` as one SiteRoot piece, with no resource identity
- `@family::key` as one GeneratedLink piece, with its family bound to the declaring module and no filesystem access

`File` and its declaration-owned `metadata` type are predefined compiler declarations beside `Error`. The selection alone fixes the value type, with one collection layer for a pattern. Each selection is subject to the ordinary constant budgets. A failed selection publishes no partial value or semantic resource association.

Direct content constants use retained local ordering edges. Actual content-dependency cycles are diagnosed by declaration/source ordering, not an AST recursion guard.

A structural string is an ordinary `String` whose ordered pieces include Text, Resource, SiteRoot or GeneratedLink. A checked link keeps the canonical name of its target, which is separate from the URL the builder renders. Only the compiler introduces deferred `Char` producers. Anchor pieces preserve identity until the builder supplies final characters. Such strings remain legal mutable values, parameters, returns, optionals, collection elements and exported constants. Their presence alone causes no rejection.

One module-local folded-value owner supports the plain-text fast path and structural pieces. Bounded postorder projection uses a heap stack and an identity map to publish owned values and direct-template results. Ordinary trees retain the recursive representation. Projection emits a typed definition at the first authored occurrence of each shared allocation, then uses root-local references to that completed definition. It preserves field order, occurrence provenance, distinct equal allocations and the stable origins and order of resource pieces. The consumer rebuilds the graph in its own store without interpreter storage or donor-local handles. Consumers never reconstruct a folded string from AST expressions or TIR.

Assignment, copying, storage, text spread, body and slot composition, export and calls preserve ordered pieces. Observations such as indexing, text length, equality, hashing, parsing and compile-time map key checks require the characters they inspect. Counting the rows of a `[String]` can succeed while the length of an individual row still depends on placement.

A required compile-time observation of unresolved pieces is diagnosed. Partial symbolic equality, partial hashing and guessed URLs are invalid. Opportunistic Core constant evaluation may instead retain the runtime operation under its explicit refusal contract. Runtime semantics are ordinary string semantics because the selected physical variant materialises the pieces before execution observes them.

Direct file values and checked links in templates become structural TIR nodes without intermediate text. Formatters treat them as opaque anchors. Every exact-view traversal, subtree copy and identity remap preserves their stable meaning. Local IDs may be reassigned, but an omitted structural case is a compiler bug.

The direct `.mtf` service has no containing output artefact or route. It returns owned structural content and resource-source facts. Plain-text extraction succeeds only when no unresolved piece remains. Frontend code never invents a URL context.

#### Constrained closures

The [closure reference](docs/closures/closures.mtf) owns the source contract. An immediate callback parameter or declared common or payload field supplies a closure literal's signature, including fields of declaration-owned anonymous Custom Types. Formation remains contextual and runtime-only. AST resolves invocation parameters and lexical captures once, then checks the ordinary statement body through the existing callable owners. The full return contract permits zero, one or multiple success slots, an optional final error slot or whole Never. Returns and propagation exit this invocation, with no implicit tail result. Fresh callable control targets prevent `return`, `break`, `continue` and `then` from escaping into the forming body.

Each closure body owns its numeric inference state and begins in ordinary checked arithmetic. Captured values retain their established types. Formation-site arithmetic mode does not leak across the callable boundary, while eligible statements in the body may apply their own constraints. This independence does not make a nested closure an additional diagnostic-recovery root.

Finite nested callback heads reuse the same receiving-signature owner. Ordinary value-parameter defaults are checked and completed at compile time in the declaring environment. Invocation uses the shared argument router to fill omissions, and a literal binds every input. Names and defaults belong to receiving-call syntax rather than executable signature compatibility. Forwarding uses the new receiver's names and defaults. Public interfaces, fingerprints and generic materialisation preserve these observable facts, the full return contract and permitted retention destinations. Imports rebuild them from stable identities, including nominal types reachable only through callbacks. Capture storage and local place IDs stay with their executable.

Each nested retention destination resolves in its immediate containing signature. Retaining an outer callback grants no permission to retain callbacks passed to its later invocations. `into return` names the enclosing receiving callable's single success owner, not the callback's own result. Callback slots themselves stay required, with no default closure literal or const-closure extension.

The compiler verifies non-suspension through the closure body, its callees and implicit child joins. An opaque callback invocation may fail implicitly, trap or use fast arithmetic. Invocation-site constraints inspect those actual effects. The ordinary error boundary handles recoverable failure at the invocation that ran the body. Forming or storing the closure does not execute it.

Borrow analysis checks captures against each other and the other arguments. A plain parameter permits use of the callback for the duration of the call. Each storing or forwarding path for a retained callback must respect its declared owner. Lifetime validation proves each shared referent, including nested references, stays valid while the owner can retain it. A stored field can release its old environment on replacement. An outstanding result borrow keeps its own sources live. Retained callbacks cannot capture an external place exclusively. Whole-type copy and equality eligibility reject a possible callback field even when its variant is inactive or the callback has no captures. A pattern capture borrows the actual callable slot, so invocation, call-bounded forwarding and mutable replacement preserve its signature, retention and result-borrow constraints. Guard views remain readonly until selection succeeds. A runtime anonymous literal cannot invent its field types, and a bare closure cannot supply a missing receiving signature.

#### Required const execution and deterministic eager folding

A source const function is prepared during Stage 4 from its canonical typed body and executed by
one bounded, sequential frame machine over typed expressions, live interpreter-owned storage and the existing immutable `ConstValueStore`. Required calls must
fold before HIR exists: constants, TIR, template composition and selected static conditions
consume their results. Invalid required execution reports a source diagnostic and has no runtime
fallback. The executor owns no parser, type system, second value domain or second template engine;
numeric, cast, collection and template semantics retain their established owners.

Callable type/access contracts, executable bodies and parameter defaults have distinct completion prerequisites. A supplied argument needs its slot contract and execution needs the callee body, while omission also requires the relevant default. A default may call a function that calls the original function with that argument supplied when these required facts are acyclic. Every authored default still receives validation and required folding before final publication. Recursive const executable call graphs and genuine prerequisite cycles remain rejected. A cycle diagnostic names the required fact that closes the cycle and shows a bounded authored dependency chain, including an omitted argument or capacity reference where it creates the edge. Re-entering a declaration alone is not proof of a cycle.

The const access contract lives in `docs/developer-docs/memory-management/access-and-aliasing/access-and-aliasing.mtf` > `Const execution: generational access validation`. The interpreter preserves real reference relationships, including projected places, shared aggregate children, binding cells and allocation identity. Its attempt-local storage distinguishes live reference handles from immutable value IDs. A checked mutation clock (or equivalent generation facts) tracks successful overlapping writes. Mutable aliases may coexist, while subsequent use of an invalidated immutable reference is a non-catchable source diagnostic. Static type, eligibility and mutation permissions remain authoritative. No runtime HIR, static borrow or lifetime proof, affine transfer, REC or physical planning is required for const bodies. Unexecuted bodies and paths receive normal static checks but no dynamic access verdict.

Nested calls, value blocks, handlers and templates resolve actual storage and preserve reference identity and access witnesses until the surrounding evaluation's required publication boundary. Freeze validated finite data into the existing folded-value owner, preserving exact types, slot order, provenance and internal allocation sharing across fields and result slots. Equal contents do not imply shared allocation identity. Frozen allocation identities remain distinct from interned equal content and expression IDs. The published graph owns its data and contains no live storage, handles, generations or donor-local identities. HIR materialises each shared allocation once within each independent receiving occurrence and exposes those relationships to ordinary borrow and lifetime validation. Runtime receiving modes determine access to the new allocations.

The interpreter is not a second numeric, type, constant-value or template language. The existing deterministic work and memory policy bounds storage, generation tracking, graph traversal and publication. Statement `loop { ... }` uses the ordinary loop frames and consumes the same budgets as `loop true { ... }`.

Consumers that need only values do not publish replacement rows. In a const body, ordered
rewriting selects the operations that actually execute; the shared fold then reads the completed
expression and frame bindings. It does not probe executable operands speculatively. A call
validates every stored slot against its resolved contract before handing the ordered values
directly to its receiver. AST consumers still publish a constant result block when several
slots must survive as one expression, using the same replacement as the host folder. `then`
delivers a closed value block's results; a catch can recover or transfer control to its
enclosing function or loop. Handler transfers use the same frame unwind as ordinary statements.
An authored known-invalid conversion remains a source diagnostic. A supported conversion
that fails on values discovered during const execution enters the prepared catch handler
with the builtin error code and message; it skips the rest of the protected expression.

Simple completed pure expressions may fold eagerly when their result is deterministic, their
source evaluation is semantics-preserving and any selected fast-operation or other validation
obligation remains available. A statically known invalid numeric operation uses the established
compile-time diagnostic. `must NOT_FAIL` guarantees the runtime execution boundary, while
`must NOT_USE_FAST_MATH` is a guarantee about selected fast arithmetic even when folded. Optional evaluation
of ordinary runtime functions never supplies a value for static source selection.

Stage 4 evaluates ordinary runtime functions in no build profile. It prepares no speculative
ordinary-call candidates and never replaces an ordinary runtime call with its result; the frontend
receives no build profile at all. Failure, catch, assertion, selected fast-use and authored
control-flow facts are retained exactly as source validation requires.

Folding is not mandatory for every eligible expression. Prefer the smallest complete implementation:
retain a mandatory or measured useful early fold, simplify duplicate value/AST reconstruction or
remove an optional fold whose compiler cost and maintained complexity are unjustified. Future
whole-function optimisation may occur only after semantic verification and only with a measured
advantage over backend tools; it does not change accepted source or the validated HIR.

#### Channels boundary

`docs/docs/async/channels.mtf` defines the channel operations. The
compiler resolves contextual two-result channel construction, directional
endpoint contracts, direct-call child dispatch and send/receive through the ordinary typed
expression, callable and statement owners. Readiness selection uses the same typed owners for
its `when` offers and guards. Required const execution excludes these runtime effects. Ordinary
runtime calls require no suspension annotation.

HIR represents task dispatch and communication as explicit ordered operations
and CFG outcomes, including successful transfer, recoverable error, suspension,
selection commitment and internal cancellation/cleanup. Normal invocation
completion includes joining its owned children. No source Future, task-result
carrier or general callback ABI is introduced. Canonical suspension and child
failure facts converge over direct, generated, recursive and imported targets
before publication. Distinguish spawn edges from ordinary call edges, including
implicit join effects. `must NOT_SUSPEND` verifies proven absence using the existing
constraint attachment and summary-verification infrastructure. Unknown
foreign behavior cannot prove absence. The inferred facts feed lifetime/borrow
analysis, link reachability and validated continuation lowering, not a second
source type system.

Stage 6 and lifetime analysis validate task argument/endpoint obligations,
independent graph transfer and suspension-live access, including successful,
failed, cancelled and losing-select paths. A logical endpoint release is a
semantic lifecycle event independent of physical destruction. Link topology
instantiates actual invocation, channel and approved host lifecycle owners
without inventing an escape or relaxing single-owner legality. The compiler
publishes backend-neutral continuation and cleanup requirements with the
ordinary memory requirements. Backends consume those validated facts and the
selected physical memory/target plan. Continuation representation and host ABI obligations must be settled in the validated target and memory contracts before lowering.
Synchronous functions retain normal call lowering where no suspension is
reachable. Source validity is independent of build profile and GC strategy.

### Stage 5: HIR and validation

High-level intermediate representation (HIR) is the first backend-facing semantic IR. It lowers completed typed AST and concrete generated functions into explicit control flow, places, locals, calls and effects. Each module or generated body retains its paired type environment. Cross-module calls use stable targets without copying callee bodies into callers.

HIR is the profile-independent semantic authority. For identical semantic inputs it retains equivalent operation kinds, selected numeric modes, control-flow decisions, call targets, result/error channels, constraint evidence and function summaries in debug and release. The frontend takes no build profile, so this holds by construction: `BuildProfile` first reaches the backend builder and output policy. A permanent equivalence gate builds one project in both profiles through `build_project` and compares the semantic backend handoff (HIR with its side tables, type environments, borrow reports, numeric proofs, link facts, resources, entry metadata, project facade interfaces and interned text), successful-build warnings and rendered diagnostics. The validated graph cannot be optimised into a different *source* verification verdict.

A HIR `RegionId` identifies the lexical scope tree, including authored plain scopes. Source-declared lifetime regions use distinct `DeclaredRegionId` metadata, never a manufactured `TypeId` or a reused lexical-region identity. A plain scope creates no declared-region metadata merely because it has braces. One `$region` attachment can label several alternative body scopes, each with its own declared identity. Re-entry into a loop body creates a fresh dynamic activation of that body's identity. Identical source spelling or static IDs never permit cross-iteration retention.

#### Dense HIR ownership

HIR expressions live in module-owned dense storage addressed by `HirValueId`. Store position supplies identity, so expression records need no redundant self-ID. Fixed child relationships store IDs inline. Variable-sized argument, element, field and string-piece payloads use typed ranges into dense side stores.

A place consists of a root local and an ordered projection range. Indexed projections refer to expression IDs rather than owning recursive expressions. One builder appends during construction. IDs/ranges survive vector reallocation and compact conversions reject overflow. Completed HIR freezes to fixed dense ownership before publication.

Custom Type projections distinguish common fields from payload fields of a resolved variant. A pattern binding retains that place and access mode instead of receiving a detached payload rvalue. A computed subject has one shared temporary per attempt. Definition and assignment preserve the distinction between replacing a captured slot and mutating the allocation it references. Hidden nominal origin is a type fact, never a second aggregate expression or place family.

All visitors, remappers, validators, side tables and lowerers consume the same store. Numeric value payloads retain their full width/precision/scale and are not mistaken for expression graph edges. The storage contract creates no persistent-cache, mmap, unsafe-pointer or general allocator framework. `Compiler storage and capacity` owns capacity estimation and lifetime barriers. Summary-dependent private failure rewrites complete before final immutable publication, and published link facts describe the resulting CFG.

#### Lowering boundary

HIR owns explicit control flow, local/place access, lexical regions and terminators, stable source/binding calls, concrete generated targets, runtime template construction, slot accumulation, map operations, numeric/cast operations, external finite-float checks, function origins and the operands of closure formation and invocation.

HIR functions carry `HirFunctionReturnContract::Returns` or `HirFunctionReturnContract::Never`. Never is not encoded as missing results.

Effectful expression work is linearised into ordered statement preludes and temporary locals before its final value is used. Plain binary expressions remain valid for booleans and comparisons. Scalar arithmetic and negation use explicit checked numeric operations. Typed construction uses ordered element or sequence appends. Specialised text appends preserve the same access and evaluation boundaries. Validation rejects work left in the wrong representation.

Custom Type construction evaluates authored arguments once before populating resolved common and selected payload slots. Guarded patterns lower tag selection, readonly views, guard execution and successful mutable activation as explicit ordered control flow. The false edge retires that attempt's views before the next arm without undoing effects. Repeated statement predicates return to the producer on fallthrough or `continue`, never on `break`, and create fresh capture bindings on each success. Lexical retirement does not kill a loan retained by a derived value.

Whole-value replacement, including `~this = value`, writes through the resolved mutable place only after the replacement value succeeds. HIR exposes the commit and failure paths to access and retained-edge analysis. A failure before commit preserves the existing value while earlier right-hand-side effects keep their ordinary meaning. Frozen constant and default materialisation preserve allocation sharing within each receiving occurrence and independence between occurrences.

Range loops and explicitly stepped collection loops commit their next counter or source index through one `RangeCandidate` statement rather than an ordinary checked arithmetic operation. It carries `current` and `end` in the counter domain, `step` in its own signed type, the static `inclusive` flag and the counter domain. The step sign selects the direction-specific header test, so a wrong-direction range is empty. The candidate guard proves each later successor lies within the bound before the commit, so no out-of-domain successor is materialised. A range loop optionally binds a zero-based `I32` ordinal. Its checked update is emitted only when the header binds the ordinal and the body can reach the step block by falling through or executing `continue`. A collection loop's second binding is the actual `I32` source index rather than a visit ordinal. Operand widening keeps the step at its own width, so signed minima, full-width unsigned distances and both endpoints are compared exactly before any counter update. A dynamic zero step fails through the loop-step failure channel. In a range loop, an in-range no-progress candidate and an `I32` ordinal overflow fail at runtime too, and under `$fast_math` all three trap instead. A stepped collection loop keeps the ordinary zero-step failure under `$fast_math`. A literal zero step stays a compile-time diagnostic in both loop forms.

HIR contains no unresolved generic/trait work, TIR, compile-time entry fragments, config evaluation, target-selected source branches, absolute source paths, HTML URL routes, rendered URLs, content hashes, output paths or builder names. It does not choose lifetime topology, runtime ownership or physical layout.

HIR explicitly distinguishes local definition from assignment to an existing
place. Every execution of a definition establishes a new dynamic occurrence of
that local, including re-entry through a loop. A static `LocalId` is not that
dynamic source binding identity. Local-origin metadata keeps authored bindings
separate from compiler temporaries. Assignment through an existing mutable alias writes
through to its referent rather than detaching it.

An assignment from the same unprojected binding preserves its existing binding
relationship and value provenance after the ordinary read and write checks. It
does not establish an alias of that binding's own cell.

The value's resolved place/rvalue classification determines the incoming binding
relationship. An internal result-local load can be an rvalue. A result binding
may share an allocation without aliasing another binding's cell, and materialising
a produced value does not imply an independent copy. Parameter entry follows the
function-call ABI. Dedicated operation destinations explicitly distinguish
definition from update, including generated numeric state updates. CFG transfers
name their source and destination locals, read all incoming values before writing
and define the selected edge's destinations. Lowerers consume these facts directly
without recovering them from borrow solver modes or entry-state snapshots.

Structural `String` constants retain ordered Text/Resource/SiteRoot pieces. Folded fragments retain the same value shape plus insertion indexes in metadata. Per-function and metadata walks collect resource uses and a separate site-root-use fact, since SiteRoot has no `ResourceId`. The builder supplies a validated URL map for each physical variant. Lowering materialises final characters from that map without mutating canonical HIR. Inactive static branches contribute no executable uses.

#### Result channels

HIR preserves ordered success slots and an optional single error channel. A call executes once and produces ordered result locals. Fallible calls have mutually exclusive continuations: success locals are defined only on the success edge and the error local only on the error edge.

An infallible `Call` statement carries its ordered arguments and zero, one or multiple success destination locals. A fallible `Invoke` terminator carries the resolved target and arguments, a success successor with ordered destination locals, and a failure successor with one error local. Success and failure edges define their own destinations without a semantic carrier local or tuple extraction. Destinations are unique within each edge, and the success/error destination sets are disjoint. Before selecting an edge, transfer kills both successor destination sets, then defines only the selected edge's locals, so reused locals cannot expose stale values across loops or repeated calls. Ordinary `Jump` argument transfer reads all sources before writing destinations.

`Invoke` also carries fallible builtin casts, checked numeric operations, loop-step failures, float formatting, boundary float validation and already error-typed map get/set/remove operations. Its operation retains the exact policy, numeric domain and operands, while the terminator owns failure delivery. The original HIR node identity and source span follow the operation into the terminator so numeric proofs remain paired with that operation. Infallible map operations remain statements.

A fast numeric trap uses terminating statement delivery. It never becomes a recoverable `Invoke` edge, a private-lane producer or an implicit-failure contributor.

Successful returns carry ordered values. Error returns carry one error value. Zero success results remain valid for both infallible and fallible functions. There is no semantic `Result<Tuple<...>, Error>` carrier or hidden tuple/payload extraction path.

Value-producing branches and catch recovery join individual slots through ordinary block/value targets. Propagation transfers the error channel without constructing an aggregate. Result-slot identity survives analysis, generated artefacts and public summaries. Backends may pack physical results only at the ABI boundary while preserving order, references and exactly-once evaluation.

HIR makes implicit-failure edges, handler joins and built-in `Error` materialisation explicit. The private inferred lane preserves the same success/failure exclusion: success slots do not exist on failure edges. Handlers and propagation consume frontend-owned contracts rather than reconstructing expression coverage or error compatibility.

The private same-module failure lane uses the same explicit success/error control-flow contract. Any shared physical carrier belongs to the target ABI only. The lane adds no public or foreign result contract, global last-error variable, semantic aggregate or fabricated payload extraction. Pruning waits until all relevant source/generated failure summaries converge and the private lane is installed; a missing provisional summary is not evidence of infallibility. It removes unreachable handler HIR and dead executable contributions, calls, captures, generated requests, link facts and capability requirements. The rewritten HIR is revalidated and affected borrow, numeric-proof and link analyses are refreshed before publication.

JavaScript may pack results into a private array/object and external wrappers may translate their success/error envelope at the ABI boundary. Supported Wasm scalar results, including mixed I32/F32/I64/F64 slots, use native ordered function types, calls and returns independently of the reserved multi-value request toggle. Target validation diagnoses any aggregate, handle, fallible or optional-alias/variant operation outside the selected lowering contract. ABI storage alone creates no source allocation family and merges no result lifetimes.

#### Never functions and terminating calls

A Never function has no success shape, no error slot and no ABI result. Ordinary zero-success returns remain distinct: they can return control normally.

`HirTerminator::NeverCall` retains the ordinary stable target and evaluated arguments. It has no result local, result shape or successor. Do not encode Never as `Call { result: None }` followed by a source-level failure. HIR owns one semantic terminating call. A backend may lower that operation to a call followed by defensive unreachable machinery.

HIR validation checks that a `NeverCall` target is Never and that an ordinary call is not. `Return` and `ReturnError` are invalid in Never functions. The private failure lane skips Never boundaries. Reachability records an ordinary call edge, contributes no successor and keeps the target transitively reachable, including generated and binding-backed targets. Nested ordinary calls in arguments remain link facts.

#### Lazy assertion failure messages

An assertion message is an ordinary HIR value used only on the failure edge. Message preludes stay in that block. The optional message is evaluated once, then `AssertFailure` terminates. A compile-time `true` assertion has no message runtime work. A compile-time `false` assertion remains terminal after its failure-edge work.

Assertions remain unrecoverable and checked in release. Allocation and stack exhaustion are outside `catch`; growable `push` remains infallible in source and fatal on allocation exhaustion.

Validation, remapping, display, borrowing and reachability treat the message as an ordinary value use. HIR also carries the compiler-owned distinction between default/fully folded messages and messages requiring runtime construction. Target validation consumes it rather than inferring it from source.

#### HIR validation

The semantic compiler constructs and verifies HIR without an optimisation profile. Required constraint, borrow, lifetime and public-summary checks use profile-independent authored semantics. Debug/release physical lowering or future optional whole-function optimisation cannot erase a call before these checks or change the accepted source. Test mode is a separate explicit semantic input. A future post-verification optimiser may use derived executable representation without mutating semantic public interfaces or reopening source validity.

Validation completes before borrow or target validation. It checks definition/type links, dense IDs and ranges, lexical regions, control-flow graph (CFG) shape, block ownership/terminators, locals/places, dominance, side-table mappings, function origins, constants, patterns and expressions, including closure captures and invocation operands.

Call validation also checks result count, slot types, channel compatibility, Never versus ordinary contracts and edge-specific definitions. Finite binary-float values remain an invariant. `NaN`, infinity, a missing trusted local or malformed completed control flow are compiler bugs.

Local functions own their result contracts in HIR, including `HirFunctionReturnContract::Never`. Ordinary external targets keep their registry signature owner, which HIR validation receives explicitly. Polymorphic collection registry entries are erased ABI metadata, not semantic signatures: AST and HIR share the collection/map builtin
rule owner instantiated with construction shapes or concrete receiver types. Imported and generated
source targets whose defining function isn't present retain only the native result contract needed
by the consuming module, with success and error types remapped into its paired type environment.
This projection mirrors neither local functions nor registry-owned signatures.

The module artefact validator, not HIR validation, checks folded fragments and their insertion indexes. A structured HIR view may be derived and validated for a structured lowerer. It remains cached derived data, never another semantic authority.

#### Numeric ownership

- `moth-lexical` owns shared numeric leaf facts: spelling grammar and category, token-free direct materialisation into an explicit destination, precision-aware formatting, exact fixed scalar identities and borrowed decimal scale/text facts. It owns neither compiler type lookup nor a general numeric runtime.
- `moth` owns semantic numeric typing, body-local receiving rules, promotion, constant evaluation and cast evidence. Its immutable Dec coefficients and exact arithmetic retain the compiler's `num-bigint`, `num-integer` and `num-traits` dependencies rather than moving them into either extracted crate.
- HIR records the canonical exact numeric domain, operator and semantic mode (`Ordinary` or `Fast`). The mode stays separate from `NumericFailureMode` and `Invoke`, which own delivery, and resolution never selects `Fast` for a Dec domain. Delivery never reconstructs the mode from a name or trap eligibility. `NumericFailureMode` distinguishes trapping statements from semantically infallible statements. Recoverable operations use `Invoke` with an explicit failure edge selected by the enclosing handler or function contract. A backend never reconstructs delivery from a name or catch-eligibility marker.
- Compile-time and runtime operations preserve the same selected-width checks and rounding boundaries. `Dec` applies its exact scale rule at each operation result. Each `F16` operation rounds and checks finiteness before its result feeds another operation, even if an `F32` carrier computes it.
- The mixed integer domain contains the complete operand ranges, not every possible mathematical result. Equal integer types retain their width, so `U8 + U8 -> U8` may overflow; a mixed signed/unsigned pair uses the smallest signed width containing both ranges, with no 32-bit floor. The canonical operator reference owns the full table and its explicit exceptions.
- Safety catch eligibility remains separate from actual operation failure. Proving an operation infallible does not remove authored eligibility, but adds no failure contributor or recoverable capability. Statically invalid selected-width work remains a diagnostic in every handler context.
- Semantic discharge is separate from check elision. The pure predicate `numeric_operation_cannot_fail`, beside the promotion table, proves fixed-width integer `Add`/`Subtract`/`Multiply`/`Negate` infallible only after applying the particular operation to the complete canonical operand ranges and proving every mathematical result lies within the selected result domain. Mixed-domain selection contains the complete input ranges, not every operation result: `U8 + U8 -> U8` may reach 510, and negating the minimum `I8` value may produce 128, so both can fail at their selected widths. By contrast, adding the complete `I8` and `U8` ranges yields `[-128, 382]`, which lies inside `I16` for `I8 + U8 -> I16`. The predicate reads exact types, never a semantic or build profile. AST failure facts and HIR emission use the same exact operation, operand and result predicate. Only an operation proven safe gets `NumericFailureMode::Infallible` on its `NumericOp`; backends implement it without a recoverable numeric failure edge or Wasm capability.
- `NumericProofs` is an optional sparse side table of proven-safe integer operations and fallible integer narrowings, keyed by the operation's HIR node identity and paired with that executable's exact validated HIR. Statement-to-`Invoke` rewrites preserve that identity. Each base executable and generated sidecar computes its own table from final validated HIR before publication. It carries no semantic-profile stamp and never becomes a public or cross-executable proof identity. Summary convergence alone does not alter numeric operations. Private-lane installation or handler pruning refreshes affected proof analysis when it rewrites HIR.
- An absent or empty table or a missing operation fact retains every otherwise-required runtime check; mandatory `Infallible` totality still applies. Fast-semantics operations publish no fact. Operation node identities need no remap. The analysis reads HIR without mutating it and changes neither source acceptance, AST evidence nor target gates.
- The analysis derives closed `i128` intervals from canonical integer bounds, including the complete `U64` range, fixed integer literals and infallible integer casts. It walks each block once in module order with a single last-written-local cache. Every write invalidates the earlier fact: a direct-local assignment replaces it with its new interval, while projected writes clear the cache; calls and unknown statements also clear it. If checked endpoint arithmetic cannot represent an intermediate in `i128`, the analysis declines proof.
- One fact crosses a block edge. A proven integer operation or narrowing `Invoke` with one success result seeds its success block with a conservative interval enclosing that result. The block must have exactly one incoming CFG edge, must not be a function entry and must be walked after its seeding `Invoke`, so the edge transfer is its only way in. No fact travels on a failure edge, and every other block entry, including joins and loop headers, starts with no value fact. There is no dataflow or fixpoint.
- `Power`, real division, `Byte`, `F16`, `F32`, `F64` and the language `Dec` domain never prove. Lowerers elide only a proven predicate they support. They preserve source validity, evaluation and failure order, ordered success results and every failure continuation the operation can take.
- Target validation checks reachable exact operations and target capabilities. Lowerers consume canonical HIR numeric domains and the physical plan rather than parallel width tables or semantic profile inputs.
- Binary-float and Dec formatting use the common value-to-string boundary for templates and runtime lowering.

- HIR validates supported external binary-float success payloads at their resolved exact precision before ordinary Moth code can observe them. The guarded boundary alone may hold a non-finite raw ABI carrier. Ordinary calls, handled or propagated success extraction, direct returns, constants and supported nested result shapes consume the same boundary classification and precision policy, never a package-name test. Unsupported shapes retain a capability diagnostic. [External binding contracts](docs/packages/external-binding-contracts.mtf) owns integrity-failure delivery and preservation of returned errors. Trusted registration failures retain the compiler invariant lane rather than becoming user data errors.

Target-specific check elision remains a lowerer responsibility; each backend consumes only the proof classes it supports. Lowerers treat an `Infallible` ordinary statement as proven without a table fact: its HIR producer has already established totality, whether by operand-range discharge or by a dominating guard such as the non-empty check before a collection loop's `length - 1`. Check elision is independent of failure delivery. A lowerer may drop a failure continuation only when the operation is total by `numeric_failure_codes` or proven; HIR and the declared error ABI stay unchanged. Scalar size, alignment and computation carriers remain distinct from semantic numeric identity. Broader numeric proof algorithms remain deferred.

#### Call targets

Direct calls distinguish module-local functions, stable cross-module functions and stable binding-backed external functions. HIR stores no dependency alias, package spelling or backend runtime name as a call target.

A concrete scalar binding uses the ordinary `Call` or `Invoke` path. The paired registry and type environment supply the exact parameter and result contract, even for a tuple with no adapter. HIR validation needs that contract, not a physical implementation. HIR may carry a concrete reference to a requested source body before its executable is materialised, but publication waits for the generated transaction and summary-dependent pruning. It carries no unresolved ticket, generic parameter or symbolic binding declaration as an executable target.

Closure formation records a private executable identity and its resolved environment. Reachable formation brings the body and its private dependencies into the link graph. Invocation executes the ordinary body with that environment and the completed arguments. HIR preserves authored argument evaluation order and uses the existing call, success/error and Never continuations for the resolved contract. Full bodies need no expression-body wrapper or alternate result protocol.

HIR registers each callback contract once and every invocation refers to it. A backend uses the contract to agree on one physical calling shape, so closures for the same contract share one failure channel even when a particular body can't fail. The invoking body sees only the contract. The forming body also emits separate effect calls for a closure's exclusive captures, joined when those captures may come to share a value. They carry the effects found in the lowered closure body, so borrow validation checks the captures where they were lent. Setting, pushing or clearing entries of a built-in container writes only those entries. Any other use of a capture with `~` counts as writing everything inside it. Once every body summary has settled, borrow validation compares it with those effects and rejects a closure whose body edits part of a capture in a way that the effects leave out.

Borrow validation resolves calls to access/effect summaries. Target validation and lowerers resolve executable targets through explicit graph, capability and link-plan inputs.

### Stage 6: borrow validation

Borrow validation runs for the runtime executable bodies of every canonical module and generated concrete function. Required source const functions use the Stage 4 access contract instead and never enter validation-only HIR. It enforces shared/exclusive access, mutable call access, conservative collection/map aliasing, control-flow joins and no-later-use proof for optional transfers. Retaining a `String` map key protects its shared storage while retained. A possible insertion through `set` requires conservative protection. A lookup, proven replacement of the value or failed insertion does not retain the incoming key. Independent edits require an explicit copy.

Its solver-independent output contains:

- normalised semantic places and overlap facts
- value origins and preliminary provenance
- shared/exclusive loan or access liveness
- path-sensitive future-use and last-use classifications
- optional affine-transfer candidates
- proof that persistent edges or affine roots cannot disappear while dependent temporary borrows remain usable
- proof that no capable source alias survives a proposed cleanup frontier
- preliminary return-root alias/projection evidence
- resolved external access-boundary classifications

An affine responsibility is cleanup responsibility that may transfer at a proven final-use site. It neither proves uniqueness nor creates another lifetime owner. Optional inferred transfer is an optimisation, not an acceptance requirement. Transfer requires proof on every relevant path. Otherwise the operation remains a borrow. Both immutable and mutable parameters may receive cleanup responsibility at a proven final-use call.

Borrow validation reads validated HIR and produces immutable side tables. It neither rewrites HIR nor decides final result provenance, retained-edge summaries, lifetime topology or physical ownership. The memory authority owns the detailed solver contract, not a particular abstract-state implementation.

Borrow validation consumes HIR's definition/update and incoming-value contracts.
A re-entered definition retires the prior dynamic binding state before establishing
the new relationship. Assignment preserves existing slot/alias write semantics.
Local modes are analysis state used to validate access and derive permitted
optimisation facts. They cannot reclassify a definition as an assignment or become
a backend's authority for the source operation. Binding identity remains separate
from allocation provenance and lifetime ownership.

Cross-module transfer consumes stable exported summaries without opening a callee's HIR as local control flow. Binding-backed calls use semantic package access/mutation/alias contracts, not source spelling or backend helper names. Missing trusted summaries are compiler bugs. Separate result slots preserve known alias relationships without inventing disjointness.

A `NeverCall` applies ordinary argument accesses, mutation and optional final-use transfer, then exits. It has no result local, result origin, return alias, successor or post-call state. Liveness ends at the terminator. `PublicCallSummary` carries parameter effects, return-alias evidence and the builtin-failure escape fact, but no Never field: Never comes from the callable contract beside it and is not an empty success list. Boracle records argument `CallEffect` before `TerminatorEventKind::NeverCall`.

Closed external profiles restrict transfer: WIT value-only and restricted host-value crossings are non-consuming. Mutable opaque-handle access does not transfer Moth storage through the native ownership ABI. Donor-local type, allocation-family, region and counter IDs never enter public summaries, and REC is not source semantics.

Fresh rvalues passed to mutable call slots become hidden locals before checking, without becoming legal mutable receivers merely because they were materialised.

Custom Type pattern captures consume HIR's actual common or payload projections. Guard views protect selected storage and tag validity until the guard resolves, with mutable activation confined to success. Proven disjoint siblings remain available, while different field names alone cannot prove disjoint referenced allocations. Live captures block overlapping whole-value replacement until their last potential use. The access and borrow memory references own these contracts, including derived loans that survive a capture binding's scope.

GC-native targets may ignore physical affine-cleanup facts but cannot skip access or lifetime-topology validation. Collector choice preserves these source-law decisions. Exact numeric operations are target-independent; unsupported reachable operations receive target diagnostics rather than different semantic widths.

## Lifetime-region and escape validation

Lifetime-region and escape validation is a backend-neutral analysis after Stage 6 and before target planning, not a numbered Stage 7. It consumes validated HIR and immutable borrow/effect facts without rewriting HIR.

The memory authority defines the full model. In this boundary:

- An **allocation family** is a containing allocation together with field, element and other projections still rooted in it. A projection is not an independent allocation merely because it has a distinct place.
- A **region** is a semantic lifetime-owner domain, distinct from a lexical scope or physical arena. Inferred regions have compiler-chosen non-lexical intervals. Declared regions have explicit membership, cannot be silently widened and retain their allocations until region exit.
- A **retained edge** is a directed storage relationship from a retaining object to a referenced allocation that survives the immediate operation. A **retention domain** groups these edges for creation/destruction analysis.
- A **final cleanup frontier** is a control-flow point after which the relevant edges and usable aliases are gone and cannot be recreated. The proof conditions are under `Retained-edge analysis`. A **region epoch** is one population-and-teardown cycle while the retaining aggregate may remain alive.

Every allocation family has one proven semantic lifetime owner. A retained value's region must be the same as or outlive its container's region. Inference starts with the narrowest valid owner and widens only along the nearest existing ancestor on one ordered lifetime chain. It cannot move laterally across independently ending siblings or invent a lifecycle root to avoid a diagnosis.

Local analysis owns allocation-family identity, complete result provenance, retention cardinality, escape/outlives constraints, detached stored results, whole-domain kills and candidate cleanup frontiers. It publishes immutable intervals and exit-specific lifetime/effect summaries. Frontier-enabling summaries describe effects that may enable cleanup, not donor-local concrete frontier IDs.

NeverCall argument and retained-edge effects apply before divergence. There is no result family, result provenance or detached result. The terminator is an explicit absence of normal exit. Cleanup uses the ordinary region-exit, drop-site and last-use owners. Never adds no ownership mode.

Caller/link analysis combines summaries over the reachable graph with aliases, future edge creation, other retention domains and builder-supplied lifecycle roots. Local module compilation alone cannot establish all cross-module or lifecycle relationships.

Topology legality is a mandatory proof. Diagnostics distinguish topology proven invalid from topology not proven legal by conservative analysis. Both differ from failure to prove an optional transfer or physical optimisation. Backends consume validated topology and cannot reopen source legality.

### Retained-edge analysis

Retained-edge analysis owns domains, direct edge creation/destruction, whole-domain kills, path-sensitive final frontiers, region epochs and semantic commit points. A semantic commit is the successful mutation boundary at which the retained-edge state changes. The **may-coexist relation** records which direct edges may exist together in one reachable committed state.

A final cleanup frontier may end an inferred region before the aggregate that held its values. On that path, every relevant retained edge must be gone, no live local/projection alias may survive, no capable source may recreate an edge and no external or builder lifecycle may retain the family. Any surviving aliasing aggregate must be unable to retain it again.

Whole-domain kills such as `clear`, destruction or replacement can enable that proof. Individual `remove` or `set` does not establish a frontier. Clearing declared-region edges does not reclaim their storage before region exit. Failure to prove a frontier retains storage conservatively, rather than invalidating otherwise legal topology. Per-removal uniqueness scans and alias registries are excluded.

Cycle validation runs over direct retained edges that may coexist in one reachable committed state. A successful retention-sensitive mutation removes old edges and adds new edges atomically at its semantic commit. A failed mutation preserves the old topology and its retained-edge obligations, while incoming affine responsibility follows its separately planned failure path.

Path or epoch separation may prove that edge sets never coexist. A path-insensitive union of pre-commit and post-commit edges is therefore not proof of a runtime cycle. Where coexistence cannot be disproved, topology is not proven legal and receives the normal diagnostic. A real direct self-cycle or multi-family strongly connected component (SCC) requires one declared region. Inference never invents a cyclic region.

### Backend-neutral memory requirements

After topology, intervals, frontiers and epochs are complete, analysis publishes the final target-independent requirements shared by physical variants. They contain allocation families, validated owners, intervals, frontiers, epochs, retained-edge/domain facts, cardinality, declared-region membership, affine cleanup/transfer candidates, hidden-destination constraints, lifecycle/external constraints and possible Retained Edge Counting (REC) use.

REC may serve runtime-dependent persistent-edge multiplicity when edges disappear independently and simpler cleanup, region or bounded-retention strategies are insufficient. It is not an alias counter or a way to legalise topology. Requirements carry candidacy facts only. The memory authority owns the selection ladder.

Requirements contain no selected physical strategy, allocator, counter/arena/handle layout, concrete retained-edge obligation transition or planned affine-responsibility transition. A hidden-destination constraint describes a required result-storage relationship, not a backend's physical allocation choice. Target, build-profile and layout-dependent decisions belong to the memory planner.

### Memory-strategy planning

After build-owned partitioning and compiler-owned target validation establish a candidate physical variant, the compiler-owned planner consumes validated topology, backend-neutral requirements, target, build profile and memory capabilities. It returns one `ValidatedMemoryPlan` for that variant.

The planner selects one physical strategy per allocation family. Choices include stack/inline placement, static affine cleanup, inferred-region allocation, declared-region bulk reclamation, REC and permitted host-GC representation. Borrow and lifetime analysis supply facts, never representations. Lowerers realise the plan, never choose strategies. Selection is deterministic for the same inputs and cannot affect source legality.

Field-sensitive family/layout refinement runs per candidate variant. It rebuilds affected direct family edges and revalidates outlives, SCC and family-base facts. A split establishes independent child ownership before the runtime escape it supports, never retroactively detaching an escaped projection. Unproven refinement falls back to the unsplit family with conservative retention, never a source diagnostic.

The planner owns every concrete physical transition. It translates each semantic commit into normalised per-family obligations, fuses same-family removals/additions before lowering and selects root-to-edge or edge-to-root reclassification. Backends encode these transitions rather than deriving retain/release operations from borrow facts.

Physical coalescing finishes before plan validation and fingerprinting. It may retain storage longer without widening semantic topology or changing outlives/legality. A full-control release variant cannot select `HostGC` or fall back to a tracing/reachability collector. Failure to provide a physical strategy after successful topology validation returns `InfrastructureFailure`. Invalid or unproven source topology remains a source diagnostic. Reserve `compiler_bug!` for a separately proven impossible state under the failure-lane contract in `docs/compiler-data-layout-design.md`.

`docs/developer-docs/memory-management/runtime-and-backend-lowering/runtime-and-backend-lowering.mtf` > `ValidatedMemoryPlan contract` owns complete plan contents and publication invariants. Its `Planning order` and the build document define orchestration. `check` validates the plan before stopping short of lowering/output.

### Declared regions and backend handoff

AST consumes `$region name` through the existing source attachment and child-body owners. Its direct targets are standalone runtime plain scopes, loops and all forms of statement `if`. Each directly owned body receives declared-region metadata after its header work. Region labels are checked in that body's environment, including captures. Neither synthetic wrapper scopes nor a second general scope pass are needed. A label is not a value or type, and an underscore cannot name a region.

AST owns `into name` placement and freshness validation. Current-body placement is valid. Straight-line plain scopes are transparent to ancestor placement and destination visibility, while any conditional, repeated or callable boundary strictly between the declaration and destination body blocks ancestor placement. One unused-region warning is attached to the directive only when none of its labelled bodies contains a valid authored placement targeting it. This check requires no reachability analysis.

HIR records region metadata and explicit normal, early, recoverable-error and cancellation exits before memory analysis. A loop body activation ends before the next step or header evaluation. Headers, pattern subjects, captures and offers keep their ordinary ownership and backing lifetimes. Plain scopes and declared regions preserve existing control targets and endpoint release without adding a child-task join. Fatal traps retain their existing instance-invalidation contract. HIR still does not decide exact lifetime topology.

The declared-region and lifetime/escape references under the memory authority own the detailed source and analysis rules. `Backend-facing compiler handoff` defines the final input boundary. Borrow facts and topology remain validation context, not alternate authorities for physical cleanup or counting.

## Per-function link facts

The compiler records backend-neutral facts for each source and generated function:

- stable local/cross-module source calls and binding-backed calls
- NeverCall edges as ordinary reachable calls with no successor
- Channels dispatch edges, suspension/host wake requirements and task/channel runtime capabilities, distinct from ordinary calls
- runtime helper and capability requirements
- numeric/cast, map and other target-gated operations
- closure bodies needed by reachable formations and any target requirements of reachable invocations
- resource uses in deterministic source order and a separate site-root-use fact
- per-function project-context provenance

Generated-function requests accompany module link data as materialisation dependencies. They remain distinct from runtime-dependency fingerprint contents. Non-executable fragments, including named builder slot contributions, carry their own resource/site-root/provenance facts in the metadata lane.

These per-function facts are the linking authority. Module-wide summaries are derived indexes only. Reachability follows stable calls and closure-body dependencies recorded from already-specialised HIR, without rescanning HIR for link facts, folding constants, choosing branches, mutating HIR, inspecting borrow facts or choosing targets/output. Some target checks also inspect the paired semantic type environment rather than reconstructing types from syntax.

Module runtime-import candidates combine source-owned provider availability, builder runtime metadata and packages demanded by final executable external-call facts after summary convergence. Generated sidecars resolve their selected root's final demand before publication through the same canonical projection. Candidates remain availability, not entry liveness, and include no validation-only executable demand.

Generated sidecars preserve Never contracts. A generated Never target remains a NeverCall, not an ordinary empty-result call.

Within one issuing external registry, candidate projection reconciles the canonical provider record with every matching builder runtime record. These records must agree on asset presence, stable origin, asset kind, canonical byte source and required runtime module/import-name sets. Authored spans supply provenance rather than runtime identity. Compatible references preserve canonical provider provenance. Conflicting runtime facts fail as an internal invariant instead of choosing a provider-first or duplicate-record fallback. Valid inline/Core/runtime helpers may have no provider asset.

## Target-contract validation

The build system supplies explicit entry/package/tooling roots and the completed deterministic target assignment. Compiler validation runs after HIR, borrow and complete link-level lifetime-topology validation.

It traverses reachable source and generated functions, checks target-gated operations, binding profiles and host capabilities, and uses semantic types where link facts alone are insufficient. Mixed-target validation checks each function against its assigned target and validates every cross-target edge. Unsupported reachable features are structured user diagnostics. Inconsistent trusted compiler/builder metadata is a compiler bug.

NeverCall arguments and targets follow ordinary call checks. Never is not rejected for lacking a result type. Host Never imports on Wasm are rejected at this boundary. Accepted backends still emit a defensive unreachable fallback after the call.

Unreachable private functions and statically removed executable branches impose no target requirements. Their authored source still received frontend validation. Target rejection never changes source meaning or hides an invalid inactive branch.

A reachable scalar binding with no validated adapter for the selected target reports `MOTH-RULE-0058` at the call. Validation never chooses a new type or falls back to JavaScript. A declared `Error!` channel stays part of the source call even if a selected instance cannot fail.

Reachable Custom Type construction, frozen-graph materialisation, projection, equality, copy and mutable pattern aliases require explicit target support. A Wasm target without the required aggregate or mutable-alias lowering rejects that reachable operation here. Unified source semantics add no implicit Wasm capability and never permit a weaker copy or alias representation as a fallback.

An assertion message needing runtime construction requires a target that can execute it faithfully. Otherwise validation reports the authored message location. Default or fully folded values may use static trap lowering where their source-visible work is complete. Lowerers cannot discard reachable evaluation silently.

Reachable site-root strings and browser document-title calls likewise require explicit host policies/capabilities. A backend name alone does not prove a browser host or a meaningful site root.

Target validation precedes physical memory planning. A failed physical refinement falls back conservatively without reopening source or target validity. A compiler-owned `$layout` constraint governs representation while preserving nominal identity. Consumers can rely only on layout facts supplied by the validated contract.

## Backend-facing compiler handoff

A lowerer receives only explicit validated inputs:

- selected module/generated HIR and paired type environments
- canonical exact numeric domains and semantic modes in selected HIR, plus stable call targets
- borrow/lifetime facts and exported summaries where needed as validation context
- numeric-proof facts paired to the exact validated HIR for predicate elision only; they do not change source legality or mutate HIR
- the variant's `ValidatedMemoryPlan`
- closed external-boundary classifications
- per-function link facts and selected function/import/export/capability plans
- required semantic layout identities and builder lifecycle/runtime plans
- the validated structural-string URL map for the containing output context

`ValidatedMemoryPlan` is the sole authority for aggregate layouts, memory strategies, cleanup, inferred/declared-region operations, REC and concrete ownership/count transitions. Source and generated functions follow the same handoff. Missing compiler-owned boundary classifications or required plan facts are compiler bugs, not invitations to infer a fallback.

Lowerers implement language-owned operations with native instructions or helpers only when they preserve the full contract. They never load/parse source, rebuild visibility, infer generics, reconstruct traits, fold templates, interpret TIR, choose entry/route policy or write final project outputs. They cannot weaken numeric checks, finite-value validation, cast failure, map behaviour, error propagation or callback invocation semantics. A target may elide a numeric predicate only when its paired proof establishes safety and the lowerer preserves evaluation order, failure semantics and required carriers. A lowerer consumes the selected numeric mode from validated HIR, preserves fast trap delivery and never reconstructs fast semantics from a proof table or target carrier.

Lowerers are selected from the official native Wasm and browser JavaScript/Wasm implementations. They can specialise validated operations for those targets, including generated JavaScript-to-Wasm call glue, without exposing open-ended backend semantics or an LLVM-style native target SDK. The build system retains its constrained project-builder interface for composing supported targets and output policy.

Lowerers consume `HirTerminator::NeverCall` and `HirFunctionReturnContract::Never`, not result absence. A Never function has a zero-result ABI. JavaScript emits the call exactly once, then throws `Moth \`-> !\` function returned unexpectedly`. External Never glue wrappers throw if the import returns. JavaScript lowering covers local, cross-module, generated and binding-backed Never targets. Wasm emits a result-less `call` followed by `unreachable` for targets that pass its ordinary call-target validation. Structured LIR must not invent Never from missing results.

### Numeric scalar storage and carriers

A semantic type describes language meaning. Scalar storage describes bytes/alignment. A computation carrier is the target register/value representation used to operate on those bytes. Carrier or storage width never changes canonical identity.

`docs/developer-docs/memory-management/runtime-and-backend-lowering/runtime-and-backend-lowering.mtf` > `Scalar storage and carriers` defines ordinary Wasm scalar sizes, carriers, alignment and load/store behaviour. The runtime/backend memory authority owns physical planning and aggregate layout. Other targets supply physical policies preserving the same semantics.

Scalar metadata alone creates no allocation family and moves no aggregate-layout or cleanup authority from `ValidatedMemoryPlan`. Compact storage creates neither a buffer source type nor arithmetic for `Byte`.

## Rust-only MON service

The standalone Rust crate `moth-mon` owns the isolated literal-data codec. Its allowed dependency direction is `moth` -> `moth-mon` -> `moth-lexical`, with a direct `moth` -> `moth-lexical` edge. Neither extracted crate depends on `moth` or `xtask`, including development and build dependencies. Independent Rust consumers depend on `moth-mon` without linking the compiler. The supported `pub use moth_mon as mon;` convenience re-export exposes the same API and Rust types, not a wrapper or second implementation. Canonical Rust API documentation belongs to `moth-mon`. The codec receives complete caller-supplied text or values and a prepared exact schema, then returns owned data or encoded text. It performs no project discovery, file IO, module compilation, expression evaluation or backend lowering.

`moth-lexical` also owns the shared identifier character rules, source-word
inventory and reserved user-name predicate. Reserve `case`, `into`, `when` and `through` under the same rules in Moth and MON. The shared lexical policy leaves `select`, `type`, `ANY` and `String` and their case and leading-underscore variants available as identifiers. Only Moth name resolution provides the predefined `String` alias. MON names never consult that environment. Source-category casing remains a
compiler check and does not restrict MON field names. Its numeric ownership appears
under `Stage 5: HIR and validation` > `Numeric ownership`.

`moth` retains `Token`/`TokenTag` mapping, token-store/materialisation
adapters, `NumericScalar`/`TypeId` projections and `NumberValue` with its
arbitrary-precision arithmetic. Compiler diagnostic codes, payload construction
and renderers remain local, while the shared numeric-text reason vocabulary
sits in `moth-lexical`. The compiler-local call-argument owner continues to
serve source calls, unified Custom Type constructors, directives and anonymous value entries. The
compiler-local declaration-shell owner continues to serve headers and
body-local declarations. MON uses neither parser.

`docs/docs/mon/mon-format.mtf` owns root/field grammar, qualifiers, maps, defaults, encoding and receiver validation. `docs/compiler-data-layout-design.md` > `MON data handoff` owns cursor/input lifetime, spans, bounded allocation and public error context. Rust API signatures and routine internal shapes belong in public doc comments and their implementations, not a second field catalogue here.

### Isolation and schema ownership

The literal reader uses a bounded MON cursor, not AST expression parsing, compiler tokens, TIR or compiler identity tables. It consumes the token-free numeric service described under `Stage 5: HIR and validation` > `Numeric ownership`, while retaining MON-local traversal and escape decoding. Syntax sharing never authorises expression evaluation or widens source-language escapes.

A caller prepares and validates its finite schema/default tree once, then reuses it immutably. A Custom Type schema owns common fields, an optional closed variant set and an optional qualifier. It stores common fields once and prepares the common-plus-selected-payload lookup used by decoding, programmatic validation, completion and writing. Schema eligibility includes every possible field. Owned decoded values remain valid after the caller releases input, with no public borrowed document view, alias preservation or cyclic value graph. Internal borrowing during a call is permitted.

MON is schema-directed literal data, not source inference. A prepared schema records concrete receiver contracts, never a stored source semantic profile or `Schema::with_profile` selection. Explicit-width schema variants retain their own range/precision limits. `SchemaType::Integer` names the MON receiver contract. Lossless `Integer` and `Decimal` data remain owned MON values without source-type aliases. Shared `moth-lexical` materialisation applies the chosen receiver directly, while MON preserves its independent bounded parsing, finite/default checks, negative zero, integer map-key identity, insertion order, duplicate-key behavior and owned output/error contexts.

### Publication and receiving contracts

Document/value encoders share one writer. Moth `String` and `[Char]` both use the quoted text schema, including empty text and map keys. A standalone Rust schema can separately request a sequence of characters. Never infer one schema from the other. The codec reads bracketed sequences and keyed maps using `key -> value`, with `[->]` for the empty map. The literal syntax identifies the container kind. The prepared schema checks element, key and value types and supplies validated defaults for omitted common or selected payload fields. Selected Custom Type values follow the same total-field parenthesis rule as source construction. A qualifier must match the schema, while an anonymous schema adds no synthetic qualifier. Wrappers, spreads and calls never execute in MON. Optionality alone does not allow omission. Supplied `none` is not replaced and nested values do not deep-merge with defaults.

A standalone host field marked required stays required even when every field of its child schema has a default. Only the source compiler's declaration completion derives inline anonymous defaults and supplies the completed values at schema extraction. MON adds no default-variant selection or source evaluator. The document root remains a field record, distinct from the unified nominal schema. A codec data-record schema and the existing `Value::Record` physical shape remain valid and do not reintroduce a separate Moth source family.

Resource, site-root and checked-link pieces must have final characters before conversion to MON data. Unresolved anchors fail conversion. The codec exposes no Resource value and never reconstructs dependencies from strings.

Every public operation returns a complete result or its first structured `MonError`, never partial output. Schema misuse and MON internal failures use this public projection, not compiler diagnostics, `InfrastructureFailure` or `compiler_bug!`. Available decode spans are exact half-open byte ranges in the original input. Rendering their source excerpts or line/column locations requires that input, not compiler identity storage. The owned reason, detail and value path remain available without it.

Finite receiver limits are policy, not grammar variants. Budget failures remain distinct from syntax and schema failures. Checked counters charge before allocation/expansion, including defaults, repeated values and numeric scratch. Map entries incur their additional node charge consistently across parsed, programmatic and default paths. Accepted recursion and rejected-value/schema cleanup stay bounded. The data-layout and format authorities retain the exact limits and accounting rules.

Writing is deterministic for the same ordered value, schema and encoder version, not canonical-byte equivalence. Applications own versions, migrations and resource interpretation. Producer-side validation never replaces receiving-boundary validation.

### Moth-native integration boundary

The compiler checks [schema eligibility](docs/mon/mon-format.mtf) on the complete concrete type before reading a value or preparing a schema. Resolve aliases and substitute generic arguments. Visit common fields, every payload, anonymous children, options, collections and map components. Reject any private field at any depth for both directions in every module, including the owner. Apply the same check to `$mon` and static assets. Visibility comes from the field declaration. Never filter fields, synthesise defaults, vary schemas by caller or pass access rights to the codec.

Moth-native encoding, decoding, `$mon`, schema extraction from ordinary Moth types and static assets share the same codec and normal output ownership. The codec has no serialization traits, second literal parser or hidden schema state in text. Its public API takes prepared schemas and complete inputs. It excludes dynamic schemas, borrowed document views, streaming and canonical-byte services.
