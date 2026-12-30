# HTML mixed JavaScript and Wasm backend implementation plan

## Purpose

Implement the HTML project builder mixed JavaScript and Wasm backend strategy, final Wasm LIR and runtime design, and structured ABI. Replace the current experimental whole-module Wasm path with function-level partitioning, generated JavaScript companions and page-local shared Wasm runtime.

## Status

- Status: queued.
- Current slice: activation inventory not started.
- Blockers: delivered canonical module/link inputs, dense HIR with native result channels, unified Custom Type construction and pattern places, unified numeric semantics and the required physical-layout/runtime capabilities.
- Next action: refresh owners and record the activation revision and validation results in local working notes.

## Hard prerequisites

- delivered final TIR one-store/exact-view architecture
- canonical module compilation with immutable artefacts and graph-aware backend handoff
- per-function link facts and target validation roots
- dense HIR values and places, native zero/one/multiple success slots and separate error CFG channels, with the supported JS/Wasm consumers migrated
- delivered `HirFunctionReturnContract::Never` and `HirTerminator::NeverCall`, zero-result ABI for Never functions, and call plus defensive unreachable semantics for local, cross-module, generated and binding-backed Never targets (see `docs/compiler-design-overview.md` for HIR callable contracts and terminators, and the language function/call references for the source contract)
- removal of Reactivity V1 without a replacement observation model; consume the delivered Channels V1 scheduler instead of creating a second async runtime
- exact I*/U*/F* identities and I32/F64 defaults, D15 result domains, per-operation F16 completion, runtime Byte and U32 Error.code, with actual scalar target coverage inventoried

- delivered host-integrated Channels V1 on HTML-JS, compiler suspension/transfer/cleanup facts and a reviewed portable continuation/host ABI handoff with native mechanism evidence
- delivered complete physical memory planning for Channels and ordinary values, including full-control collector-free strategy and verification contracts
- delivered unified Custom Type identities, common/payload fields, hidden public closure, resolved capture places and sharing-preserving constant materialisation, with ordinary borrow/lifetime facts

These are capability gates, not a requirement to wait for every later optimisation in the compiler
foundation work. Confirm the required checkpoints have merged and refresh actual target support at
activation. This plan retains ownership of full mixed-target, aggregate, memory and structured Wasm
lowering. The completed compact typed-expression and native result-channel foundation does not claim those capabilities are delivered.

## Required authority documents

- `docs/compiler-design-overview.md` for HIR, borrow facts, target validation and per-function link facts
- `docs/build-system-design.md` for HTML project builder, mixed-target planning, physical variants, runtime and memory, output ownership
- `docs/developer-docs/style-guide/style-guide.mtf`, `testing.mtf` and `validation.mtf`
- `docs/docs/progress/@entry.moth` for current support
- `docs/docs/async/channels.mtf` for the accepted Channels source contract; the canonical compiler, memory and build handoffs and Lappet host ABI for its delivered execution requirements
- `docs/developer-docs/wasm-optimisation/wasm-optimisation.mtf` for
  emission quality and compiler versus runtime optimisation ownership
- canonical package/module references for the graph contract
- canonical numeric and cast references for exact widths, bounded numeric inference, plain cast, Byte and Dec semantics
- `docs/docs/custom-types/` and `docs/docs/constants/constant-custom-values.mtf` for nominal layout inputs, construction, pattern places, copying, equality and completed constant graphs

## Activation snapshot to refresh

During the required review, identify the shared structured lowerer, result channels, validated memory inputs and helper ownership reusable for [native host calls](../../developer-docs/memory-management/native-host-abi/native-host-abi.mtf). Record remaining gaps for the compiler's separate native package milestone. Browser output alone cannot qualify native imports, selected wrappers or a host manifest.

The following are legacy implementation locators, not accepted final architecture or claims about the activation tree. Earlier numeric work replaces scalar bridges before this plan starts. Inventory what actually remains rather than deleting a legitimate I64/U64 or Int64 path because it shares an old name.

Legacy build handoff:

- `BackendBuilder::build_backend` receives `modules: Vec<Module>`, not a graph
- `Module` carries `entry_point`, `hir`, `type_environment`, `borrow_analysis`, `warnings`, `const_top_level_fragments`, `entry_runtime_fragment_count`, `external_package_registry` and `module_external_imports`
- `FileKind` supports `Wasm(Vec<u8>)`, `Js(String)`, `Html(String)` and raw bytes

Legacy HTML builder:

- `HtmlProjectBuilder::build_backend` loops over modules and compiles one module at a time
- backend mode is selected through `Flag::HtmlWasm`
- `compile_one_module` validates the module for either JS or Wasm as a whole

Legacy Wasm mode:

- exports `start` as `moth_start`
- bootstrap instantiates `page.wasm`, calls `moth_start`, reads returned handles and hydrates slots
- helper export structs are duplicated between HTML-Wasm and core Wasm request types

Legacy Wasm LIR:

- `WasmLirFunction` contains a flat `Vec<WasmLirBlock>` with `Jump` and `Branch` terminators
- historical profile-era `Int` used an i32/i64 carrier, and `StringFromI64` formatted signed values with sign extension for i32 input. Exact I32/I64 identities now replace that semantic bridge
- user functions are emitted through a dispatcher-loop strategy using an artificial program counter
- the emitter defines memory inside each emitted module

Legacy JS backend:

- has three lowering configs: direct JS, HTML page bundle, HTML-Wasm companion
- function emission policy is all-functions or reachable-from-start

## Required inputs

Consume these completed compiler/build inputs. The referenced permanent documents own their contracts.

- success-only `ProjectCompilation` (see `docs/build-system-design.md` "Success-only ProjectCompilation")
- compiled module artefact lanes (see `docs/compiler-design-overview.md` "Compiled module artefact")
- generated sidecars (see `docs/compiler-design-overview.md` "Generated concrete functions")
- entry and package assemblies (see `docs/build-system-design.md` "Entry and package link planning")
- per-function `ModuleLinkFacts` (see `docs/compiler-design-overview.md` "Per-function link facts")
- explicit target-validation roots (see `docs/build-system-design.md` "Target-validation roots")
- build-owned target assignment (see `docs/build-system-design.md` "Mixed-target planning and validation")
- stable source and binding call identities, including concrete scalar instances distinct from the selected physical adapter and implementation bytes (see `docs/compiler-design-overview.md` "Stable semantic identities")
- selected builder capability metadata (see `docs/build-system-design.md` "Selected command and capability surface")
- backend config fingerprints (see `docs/build-system-design.md` "Physical variants")
- output manifest ownership (see `docs/build-system-design.md` "Output ownership")
- direct const `@entry.moth` builder-slot destinations, entry-presence facts and runtime-fragment counts from compiled module metadata (see `docs/build-system-design.md` "Builder slots and entry roots" and "Entry candidates and selection")
- validated byte operation identities, scalar types, access and failure facts when delivered. Custom Type layout directives are deferred and do not gate this work.
- canonical exact numeric identities, scalar size/alignment/stride facts and explicit numeric failure/conversion HIR, with no pending inference state
- dense HIR stores and typed ranges, native result shapes and the final success/error CFG after private failure-channel convergence

### Expression and result handoff

The compiler foundation supplies validated HIR. Its local IDs and typed ranges belong to that
module or generated owner and cannot become cross-module ABI identity. Derived structured views
refer to those records or project the required facts once. They do not rebuild an owned recursive
semantic expression tree or retain AST/TIR stores after the compiler handoff.

Calls, returns and joins already carry native result positions. Success locals exist only on the
success edge and the error value only on its error edge. Backend arrays, records or envelopes may
encode a physical ABI where needed, but never become synthetic semantic tuple or fallible types.
Preserve exactly-once producer evaluation and evaluate all receiving RHS values before assignment.
Slot identity alone proves no fresh allocation, disjointness or ownership transfer.

### Channels handoff

Refresh the delivered Channels implementation and validated memory handoff
before selecting Wasm LIR, continuation representation or cross-target
wrappers. Consume compiler-inferred suspension, explicit task-dispatch and
readiness, send and receive CFG outcomes, native result slots, bounded task/queue
lifetimes, semantic endpoint release and planned cancellation cleanup. No
source-level async types, independent scheduler or universal dispatcher
for synchronous bodies. Require portable suspend/resume and host wakeup
ABI evidence rather than assuming optional Wasm stack switching. Keep
unsupported execution gated until the corresponding parity tests pass.

The full backend implementation must deliver channel behavior on Wasm
with the same ownership and commit rules as HTML-JS: rendezvous, bounded
FIFO buffering, multiple endpoints, last-sender drain, last-reader failure,
atomic selection, nested suspension, function-owned join, error and
cancellation cleanup, global deadlock reporting and real host ingress.
Preserve ordinary call, result/error and fragment contracts across
suspension, including cross-target edges under the approved target policy.
Add explicit task/frame/queue/registration coverage to collector-free
verification and measure synchronous call overhead, task memory, wait
storage and cancellation cost. The activation review must turn these into
concrete LIR, runtime/ABI and integration tasks in the relevant phases.
Authored Wasm mechanism fixtures alone are not language/backend delivery.

### Numeric handoff

Refresh the inventory against the completed exact numeric migration. Consume
canonical numeric identities and actual target-support decisions directly.
Do not infer unsigned support or a public signature from a physical carrier.
Numeric defaults are language-owned I32/F64, not backend or package options.

Consume the scalar implementation delivered by that checkpoint:
I8/U8/Byte use one memory byte, I16/U16 two, I32/U32/F32 four and I64/U64/F64
eight. Narrow integers and Byte use i32 carriers. F16 stores two bytes and may
use an f32 carrier only while completing the required binary16 rounding and
finite check at every language operation. Reuse existing scalar checks,
direct conversions, formatting and helpers rather than introducing a second
numeric runtime while restructuring control flow.

D15 preserves equal operand types and uses the smallest supported mixed
operand domain without an I32/F32 floor. Check integer results at the selected
width and complete binary-float results at the selected precision. Integer
real division remains F64, unsigned negation remains invalid and Dec keeps
its scale rules with an I32 exponent. A wider carrier or result cast cannot
erase an earlier narrow failure or F16 rounding boundary.

Every partition shares exact semantic types. Physical variants carry exact
ABI/layout compatibility, never semantic width selection. Ordinary Core/Builder APIs
use I32/U32/F64 defaults while fixed foreign signatures retain their widths.
Error.code remains U32, including values above I32::MAX.

Shared external binary-float validation uses each resolved result type and
precision on supported success shapes. It preserves returned Error identity
and the distinction between a recoverable builtin Error! route and a fatal
integrity guard. Plain cast requires an immediate concrete destination and
does not infer its source backwards. Safety-catch eligibility does not add an
actual failure edge or permit catching a fatal guard.

Inventory direct-Wasm refusals for aggregates, recoverable numeric failure,
unsupported conversions, collections and host bindings separately from the
runtime Bool interpolation gap. A fixed scalar field still needs aggregate
support even if its width matches a Wasm carrier.

Reuse the delivered concrete scalar binding and provider contracts. HTML-JS
already prepares and validates ordinary scalar WAT modules and the six Core
Math modules that supply `min`, `max` and `clamp`, then instantiates them before
synchronous calls. The provider and builder own input validation, registered
helper dependencies and startup. None of this supplies direct Wasm linking,
automatic Moth partitioning, managed carriers, a Wasm Dec representation or a
recoverable `Error!` adapter. Preserve the current route while adding explicit
new target mappings. Recheck existing Core and Builder target refusals against
the packages-and-builders progress matrix.

This mixed-backend plan owns the remaining Wasm conversion, error-channel, Math and Dec support.
Activation inventories and phases below must carry these gaps through to explicit delivery and
target coverage, not treat scalar arithmetic as their implementation. Reuse shared finite guards
and preserve builtin Error! recovery versus fatal integrity delivery.

Dec/DecN have frontend and HTML-JS support but no Wasm arbitrary-precision runtime from that
checkpoint. Deliver that runtime here through ordinary memory/helper ownership, preserving exact
scales and per-operation rounding. Until delivery, retain precise reachable target rejection.

## Mixed-target sequence

Keep this sequence explicit:

```text
entry or package roots
-> exact reachable function and link-fact union
-> target-affinity and capability analysis
-> deterministic target assignment
-> compiler target validation against that assignment
-> permitted cross-target edge validation
-> selected backend lowering
-> physical variant and output planning
```

`check` performs the same planning and validation, then stops before lowering.
Use the full lifetime and physical-memory planning order in the build authority
when implementing this abbreviated target-flow outline.

## Required final design

See `docs/build-system-design.md` "HTML project builder", "Mixed-target planning and validation", "Physical variants" and "Runtime and memory" for the full contracts.

Retain:
- JavaScript-owned entry (the compiler-owned entry is lowered to JS, not Wasm)
- backwards propagation of JavaScript requirements (DOM, browser, project JS force JS ownership, requirements propagate to transitive callers)
- no Wasm-to-JavaScript Moth call after propagation
- JavaScript-to-Wasm wrappers (JS-owned functions may call Wasm-owned functions through generated wrappers)
- explicit partition reasons (every decision records why)
- entry-specific partition (partitioning is per-entry, not global)
- physical variant keys (deduplicate by entry or package assembly identity, function set, target assignment, exact ABI compatibility, layout, capability requirements and backend config fingerprint)
- one Moth Wasm entry bundle per physical entry variant. Semantic modules do not force separate Wasm modules
- page-local runtime and memory (each page owns one runtime instance and one memory for its Moth Wasm entry bundle)
- generated JavaScript companions (each entry physical variant has a JS companion facade)
- structured derived HIR view (backend-neutral, derived, cached only as derived data)
- structured backend-owned Wasm LIR (not a second frontend semantic authority)
- imported runtime memory (the entry Wasm bundle imports page runtime memory)
- WIT is reserved for foreign component bindings and optional foreign projections. Moth-source dependencies stay Moth-to-Moth
- explicit selected-function, import, export, capability and layout plans
- central output writing (builders produce output records, build system writes)
- no compatibility adapters

The final design removes (deleted rather than retained through compatibility adapters):
- dispatcher-loop control flow as the durable backend shape
- `moth_start`
- per-module memories
- helper-export booleans
- the legacy unconditional default-integer-as-I64 bridge, not valid I64/U64 formatting or lowering
- flat basic-block Wasm LIR
- whole-module JS or Wasm mode
- global `HtmlWasm` mode as durable architecture
- current runtime helper duplication

## Non-goals

- no Wasm-to-JavaScript Moth call
- no per-module Wasm memory
- no dispatcher-loop LIR
- no unconditional default-integer-as-I64 bridge
- no `moth_start` export
- no whole-module JS or Wasm validation mode
- no compatibility adapters for old paths
- no standalone Wasm output pipeline design beyond the HTML builder orchestration
- no WIT component import or export implementation beyond preserving its foreign-binding boundary
- no conversion of Moth-source package interfaces to WIT
- no parallel scalar numeric implementation or partition-specific semantic numeric identities. Wasm Dec support belongs to this plan's runtime work, not a separate competing numeric implementation

## Risks and blockers

- canonical graph-aware compiler inputs must exist before this plan consumes them
- Wasm LIR redesign is a large structural change that must preserve all existing semantic contracts
- partition correctness depends on accurate per-function link facts from the compiler
- ABI and layout design must coordinate with the runtime memory model

## Implementation phases

Each phase must leave one coherent path. Reference `docs/build-system-design.md` "HTML project builder" and "Mixed-target planning and validation" for full contracts.

### Phase 1: Current owner and test baseline

Context: refresh all code anchors and establish a test baseline before the structural refactor.

- Confirm final TIR, canonical module compilation, the dense HIR/native result checkpoint and the numeric scalar checkpoint are merged.
- Confirm the backend consumes only neutral owned runtime template payloads and ordinary HIR string operations. No TIR identity, view, overlay or preparation state reaches link planning or lowering.
- Record `git rev-parse HEAD`, branch and `git status --short` in local working notes.
- Inventory current `BackendBuilder::build_backend`, `HtmlProjectBuilder`, JS backend, Wasm backend, LIR, emission and runtime owners.
- Identify already-removed numeric bridges and existing fixed-width helpers. Reuse them.
- Run baseline `just validate` and `just bench-check`. Record results.

### Phase 2: Graph-aware HTML link planning

Context: the HTML builder must consume entry assemblies and linked module calls rather than looping over a flat module list.

See `docs/build-system-design.md` "Entry and package link planning" and "Per-function reachable unions".

- Replace any remaining `BackendBuilder::build_backend(Vec<Module>, ...)` with consumption of `ProjectCompilation`.
- Build HTML link plans from entry assemblies and per-function link facts.
- Compute exact reachable function and runtime-fact unions for each entry. Include closure bodies and their private dependencies when reachable formation needs them. Charge execution effects to invocation. Preserve the scoped callback workload on supported HTML-Wasm paths and keep precise pre-lowering refusals for unsupported reachable handler uses.
- Plan one Wasm selected-function closure per entry physical variant. Do not map semantic modules one-to-one to Wasm binaries.
- Keep backend-facing access narrow: module artefacts, generated sidecars, entry assemblies, package facade and runtime metadata.
- Remove source-path graph reconstruction from the builder.

### Phase 3: Target affinity, partition and compiler validation

Context: replace whole-module JS or Wasm mode with function-level partitioning.

See `docs/build-system-design.md` "Mixed-target planning and validation" for partition rules.

- Compute target affinity from semantic package and capability metadata.
- Apply partition rules: the compiler-owned entry is JavaScript-owned, DOM and browser JS force JavaScript, JS requirements propagate backwards, no Wasm-to-JS Moth call after propagation, JS-to-Wasm wrappers, remaining functions default to Wasm.
- Every decision records an explicit reason.
- Partitioning is entry-specific and independent of development or release mode. Exact semantic numeric identities never change with partitioning.
- Run compiler target validation against the completed deterministic partition.
- Validate every function against its assigned target.
- Validate permitted cross-target edges, including exact scalar conversions and finite-result validation at the wrapper boundary.
- `check` runs the same sequence and stops before lowering.
- Preserve Dec's target restriction until a real Wasm runtime supports it.
- Carry assertion-message capability facts through the selected-function partition: JavaScript-owned
  functions retain lazy runtime message evaluation, while enabling dynamic messages in Wasm requires an
  explicit selected-target representation and failure-presentation path (including the HTML handoff) before
  target validation may be relaxed.

### Phase 4: Selected JavaScript emission and companions

Context: JS backend needs a partition-selected emission mode, not all-functions or reachable-from-start.

- Lower only the selected JavaScript function set.
- Emit required runtime helpers only for selected functions.
- Render compile-time fragments into the document.
- Emit runtime fragment slots.
- Invoke the active entry once through the selected runtime path.
- Hydrate runtime fragments in source order.
- Generate JavaScript companion facades for entry physical variants.

### Phase 5: Page runtime and entry memory

Context: each page owns one runtime instance, one memory and one Moth Wasm entry bundle.

See `docs/build-system-design.md` "Runtime and memory".

- Generate one page-local Wasm runtime instance per entry.
- Emit one Moth Wasm bundle for the selected Wasm-owned function closure of each entry physical variant.
- Bundle ordinary Moth module dependencies into that entry output rather than creating per-module Wasm modules.
- Import runtime memory into the entry bundle.
- Keep foreign assets out of the Moth entry bundle's shared memory unless an explicit validated adapter assigns them a memory capability. The delivered scalar WAT assets need no Moth memory. A later WIT component loader keeps the accepted component-private memory contract.
- Keep separately emitted Moth-source package artefacts on Moth-native link and ABI contracts rather than WIT.
- Project-level runtime bytes may be emitted once and instantiated separately for each page.
- Remove per-module memory section emission for user modules.

### Phase 6: Structured HIR view and structured Wasm LIR

Context: replace flat basic-block LIR with structured, emission-shaped IR.

See `docs/build-system-design.md` "Runtime and memory" for the LIR contract.

- Add a backend-neutral structured HIR view derived for structured lowerers (cached as derived data only).
- Consume dense value IDs and child/place ranges directly while preserving the delivered native success/error CFG. The derived view does not own expression semantics or a second value graph.
- Replace `WasmLirBlock` flat block model with structured body-tree LIR.
- Remove `Jump` and `Branch` terminators from final LIR.
- Make Wasm LIR structured and backend-owned. It is not a second frontend semantic authority.
- Generate runtime helper functions through structured Wasm LIR like user functions.
- Preserve numeric check order, conversion boundaries and scalar carrier/storage distinctions while moving their existing lowering into the new structure.
- Preserve `HirFunctionReturnContract::Never` as a zero-result ABI and `NeverCall` as an ordinary result-less call followed by unreachable. Structured LIR must not invent Never from missing results. Cover local, cross-module, generated and binding-backed Never targets. See `docs/compiler-design-overview.md` for the HIR contract.

### Phase 7: ABI, layouts and runtime helpers

Context: consume the delivered scalar ABI and complete aggregate/runtime lowering.

- Remove any remaining unconditional legacy default-integer-as-I64 bridge. Use exact I32/I64/U32/U64 types and their validated carriers. Preserve the signed-64-bit decimal formatter and explicit I64/U64 support.
- Consolidate redundant legacy `StringFromI64` bridge instructions into semantic numeric formatting when general scalar formatting lands. Preserve the complete signed-64-bit decimal formatter and direct I32 input handling rather than replacing every 64-bit formatter with `StringFromI32`.
- Preserve the delivered no-result contract as an empty result list. Extend the supported aggregate and cross-target ABI from native zero/one/multiple success slots plus the separate error channel, without reintroducing `Void` or a semantic carrier.
- Consume scalar ABI mappings and complete mappings for handles, collections including text, unified Custom Types, options and errors.
- Consume compiler-owned physical Custom Type layouts: common fields, selected payload, optional discriminant, field offsets, alignment, scalar widths/strides and representation constraints. Lower construction, field access, mutation and ownership hooks from those facts. Hidden anonymous identities use the same layout owner as named types.
- Honour compiler-owned `$layout` contracts when present. Do not manufacture a new nominal type category, a universal C ABI or SoA layout here.
- Preserve one-byte Byte/U8/I8 fields, two-byte I16/U16/F16 fields and compact scalar collection strides rather than widening stored values to their carrier width.
- With byte collections and recoverable calls available, lower fixed-width byte reads, replacements and appends from resolved operations. Check logical bounds and capacity before mutation. Support unaligned offsets, both byte orders, full-width integers and finite float decoding. Run the shared byte and Core utility cases against actual Wasm before lifting each target gate. This requires no packed views or aggregate layout directive.
  - Keep `MOTH-RULE-0064` (`unsupported_backend_feature.byte_encoding`) for reachable operations until Wasm executes the shared `byte_encoding_header` case and the runtime scalar-vector and collection-limit cases. Compare the executed results with the HTML-JS expectations, including error codes 101–103 and unchanged buffers on failure. Folded results alone don't demonstrate runtime support.
- Error payloads retain `code U32 = 0` with i32 carrier semantics. Values above I32::MAX remain valid.
- Document-title capability belongs to JavaScript affinity where the host advertises it. This mixed-backend plan does not implement `io.set_title`, feature selection or `$export` migration.
- Complete Wasm Custom Type lowering from validated common-field/tag/payload layouts: construction, nominal equality, resolved shared/mutable pattern projections, whole-value replacement and generic instances. Preserve source-field/discriminant separation and graph-sharing facts. Retire reachable aggregate/access rejections only when executable coverage proves the delivered operations.
- Lower `String` and `[Char]` from the same validated collection identity. Test identical UTF-8 handling, scalar indexing, interpolation, host extraction and cleanup across both spellings. Keep allocation and release hooks consistent with the compiler-owned physical plan. Defer profiling-led string-building work to its existing owner without moving output assembly into TIR.
- Complete supported numeric conversions and recoverable numeric error channels through the existing checked operation and Error owners. Replace their reachable rejections only with covered lowerings.
- Deliver the arbitrary-precision Dec runtime and its exact conversion, scale and per-operation rounding contracts through ordinary runtime ownership.
- Complete runtime Bool template interpolation alongside the ordinary string helpers. Retain its existing target rejection until covered delivery.
- Remove helper-export boolean structs. Replace with runtime capability and helper import plans.

### Phase 8: External packages and cross-target glue

Context: external JavaScript glue must be demand-driven per entry.

See `docs/build-system-design.md` "External JavaScript".

- Build-level runtime emission deduplicates runtime assets, required module specifiers and shared provider runtime files.
- Entry-level glue generation emits only wrappers for external functions referenced by the selected JavaScript bundle, required import preambles and import-map entries.
- Direct builder packages and provider-created packages use the same binding identity and runtime asset model.
- Preserve exact foreign I*/U*/F* signatures independently of default-language APIs, which use I32/U32/F64 where applicable. Retain shared finite validation, F16 operation/conversion boundaries and U32 runtime error codes.
- Add direct Wasm Math mappings without retyping a concrete instance or substituting a trap for `abs`'s declared `Error!`. Preserve exact selection and same-type magnitude. For the remaining F64 functions, keep the finite-result boundary and package-specific approximation and rounding rules rather than translating host JS mechanically.
- Additional ordinary WAT shapes, managed carriers and error delivery need explicit target/runtime adapters and the applicable memory contract. Decline unsupported routes rather than falling back to JavaScript.
- Leave actual WIT component loading to separate foreign binding work under the accepted value-only profile. Broader external dependency graphs need separate design. Neither change re-encodes a Moth-source interface as WIT.

### Phase 9: Physical variants, manifests and output ownership

Context: partitioning is entry-specific and physical variants are deduplicated by a conceptual key.

See `docs/build-system-design.md` "Physical variants" and "Output ownership".

- Deduplicate completed validated physical variants by entry or package assembly identity, selected concrete function set, target assignment, exact semantic signature identity, exact ABI/layout compatibility, memory-plan fingerprint, runtime capability requirements and relevant backend config fingerprint.
- Entries with the same key reuse one variant.
- One source function may be JavaScript in one entry variant and Wasm in another, with the same exact semantic signature.
- Each entry physical variant has a generated JavaScript companion facade and one Moth Wasm bundle for its selected Wasm-owned closure.
- Central output writing with manifests, stale cleanup and conflict diagnostics.
- Output ownership is keyed by stable builder identity and build profile.
- Reject an output root containing a manifest owned by another builder.
- Reject an output root containing a manifest owned by another build profile, including development versus release for the same builder.
- Keep stale cleanup scoped to the selected builder and profile owner.
- Do not add a force-overwrite escape hatch.
- Keep shared-root transformation unavailable until an explicit ordered output-pipeline design exists.

### Phase 10: Delete whole-module modes, dispatcher paths, bridge APIs and old bootstrap

Context: the refactor is not complete while old whole-module modes, dispatcher loops, bridge instructions and bootstrap paths remain.

- Delete `Flag::HtmlWasm` whole-module mode selection.
- Delete `moth_start` export and bootstrap path.
- Delete dispatcher-loop emission code and `WasmCfgLoweringStrategy::DispatcherLoop`.
- Delete redundant numeric formatting bridge instructions after consolidation, preserving the signed-64-bit decimal formatter, direct I32 input handling and explicit I64/U64 support.
- Delete per-module memory section emission for user modules.
- Delete per-module Wasm emission from the final HTML entry path once entry bundling is in place.
- Delete `WasmFunctionEmissionPolicy::AllFunctions` and `ReachableFromExports` from the final module path.
- Delete whole-module validation in `compile_one_module`.
- Delete unconditional default-integer-as-I64 bridge assumptions, not supported exact I32 or I64/U64 lowering and formatting.
- Delete helper-export boolean structs.
- Delete duplicated helper export types between HTML-Wasm and core Wasm.
- Search for `DispatcherLoop`, `StringFromI64`, `moth_start`, `export_str_ptr` and old helper booleans. Review each hit. Legitimate i64 operations are required, not forbidden names.

### Phase 11: Validate and inspect emitted Wasm

Context: improve tooling around the final structured LIR and emitted entry
bundle, reusing the wasm-tools ecosystem. Today Moth uses `wasm-encoder`
0.247.0 and `wasmparser` 0.247.0, validates optionally with default
parser features and emits an empty custom `name` section. Recheck this
inventory at activation. Keep `wasm-encoder` as the emitter.

**Slice 11A: Target-aware `wasmparser` validation.**

- Investigate `Validator::new_with_features` and map `WasmFeatures`
  to the compiler-approved target capability profile. Use existing
  builder target facts, not a second backend feature registry.
- Validate the emitted entry bundle rather than retired per-module
  binaries. Keep debug/test validation useful during earlier phases.
  Report unsupported target proposals and malformed binary output
  through precise backend diagnostics.
- Test enabled and rejected features, malformed modules and
  multi-result instructions. Binary validation cannot prove Moth's
  ownership or semantic correctness.

**Slice 11B: Real `wasm_encoder::NameSection` emission.**

- Replace `src/backends/wasm/emit/names.rs`'s empty custom-section
  placeholder with `NameSection`, `NameMap` and `IndirectNameMap`.
  Inspect their API at the selected wasm-tools version.
- Derive function names from accepted compiler identities and final
  assigned Wasm indices, covering imports, user bodies, generated
  helpers and wrappers. Emit local names only where validated
  debug/source information exists. Reuse section/index planning.
- Keep names optional and diagnostic-only. They cannot affect
  binding, execution or ABI. Test name subsection contents and index
  correspondence, deterministic emission and absence when disabled.
  No DWARF generation is required.

**Slice 11C: Readable Wasm through `wasmprinter`.**

- Investigate `wasm-tools print` and `wasmprinter::print_bytes`
  against the pinned wasm-tools version. Make emitted binary Wasm
  inspectable as WAT through an opt-in debug/test path, including
  the names emitted by Slice 11B.
- Prefer a development/test utility or existing debug hook over
  a mandatory compiler or production dependency. Bound generated
  output size for large modules. Printer errors are inspection
  failures, not semantic validation.
- Add inspection fixtures showing structured flow, imports, exports,
  exact numeric operations and names. Retain wasmparser as the
  structural validator and Moth's tests as the semantics oracle.

**Dependency checkpoint.** Investigate upgrading `wasm-encoder` and
`wasmparser` together from 0.247.0 and selecting a matching
`wasmprinter` version. Record compatibility, build cost and test
results. Do not add Binaryen, `wasm-opt` or another production
optimisation pass. Earlier phases can use the validator immediately
without waiting for this cleanup milestone.

### Phase 12: Complete backend-specific integration coverage and docs

Context: documentation, tests and progress matrix must reflect the final backend shape.

- Add target-aware Wasm validation and artefact assertions to canonical
  integration cases. Check optional name subsections and WAT inspection
  without changing executable release output.
- Reuse the numeric parity corpus with mixed-target wrappers, compact fields/collections and Error.code U32 coverage.
- Update `docs/build-system-design.md` only if a durable mixed-target contract is confirmed missing.
- Update `docs/compiler-design-overview.md` only if HIR view or target validation ownership moves.
- Update Wasm capability matrix and backend coverage rows in the progress matrix.
- Update `index.md` as owners move.
- Rebuild generated documentation through the compiler.

## Old owners and paths to remove

- `BackendBuilder::build_backend(Vec<Module>, ...)` flat handoff
- `Flag::HtmlWasm` whole-module mode selection
- `moth_start` export and bootstrap path
- dispatcher-loop emission code
- redundant numeric formatting bridge instructions after consolidation, not legitimate signed-64-bit formatting
- per-module memory section emission for user modules
- `WasmLirBlock` flat block model with `Jump` and `Branch` terminators
- unconditional default-integer-as-I64 ABI assumptions
- helper-export boolean structs
- duplicated helper export types between HTML-Wasm and core Wasm
- `WasmCfgLoweringStrategy::DispatcherLoop`
- `WasmFunctionEmissionPolicy::AllFunctions` and `ReachableFromExports` from the final module path
- whole-module validation in `compile_one_module`

## Required tests

Cover:

- JavaScript-owned entry lowering
- backwards propagation of JavaScript requirements
- no Wasm-to-JavaScript Moth call after propagation
- JavaScript-to-Wasm wrappers
- explicit partition reasons
- entry-specific partition
- physical variant keys and reuse, including incompatible exact ABI/layout rejection
- one Moth Wasm entry bundle across ordinary module dependencies
- page-local runtime and entry-bundle memory
- WIT components remain separate external bindings and `MothSource` packages are not reclassified
- generated JavaScript companions
- structured Wasm LIR emission
- target-aware binary validation, accurate optional function/local names and
  opt-in WAT inspection without a production runtime dependency
- native zero/one/multiple results across selected-function wrappers, success/error joins and returns, with undefined success slots inaccessible on error paths
- NeverCall as call plus unreachable for local, cross-module, generated and binding-backed targets, without inventing Never from missing results
- exactly-once calls and RHS-before-assignment order, including aliasing results
- direct dense HIR consumption with no AST/TIR lifetime extension or owned semantic-tree reconstruction
- imported runtime memory
- explicit selected-function, import, export, capability and layout plans
- fixed integer/float and Byte wrapper parity, including I64/U64 extremes, direct F16/F32 rounding, D15 narrow overflow and per-operation F16 completion across supported exact widths
- compact scalar fields and collection strides consumed from validated layouts
- Error.code above I32::MAX through source, backend and wrapper paths
- preserved Dec Wasm target rejection without a separate runtime delivery
- central output writing
- legacy dispatcher-loop, `moth_start`, per-module memory and unconditional numeric bridge paths are gone
- no old bootstrap path remains
- `check` performs the same planning and validation as `build`
- foreign builder manifest conflict is rejected before writing
- same builder with a different build profile cannot silently claim the same output root
- stale cleanup never deletes files owned by another builder or profile
- no force-overwrite path bypasses output ownership
- two independent builders cannot simulate an output pipeline by sharing one root

## Documentation and progress-matrix impact

- update `docs/build-system-design.md` only if a durable mixed-target contract is confirmed missing
- update `docs/compiler-design-overview.md` only if HIR view or target validation ownership moves
- update Wasm capability matrix and backend coverage rows in the progress matrix
- preserve the numeric authority's exact semantic type/signature and ABI/layout compatibility contracts, distinguishing delivered scalar support from new aggregate/runtime support
- update `index.md` as owners move

## Validation requirements

Each code-bearing phase runs:

```bash
cargo fmt
just validate
just bench-check
```

Run the documentation release build when source docs change.

## Final architecture audit

Before marking this plan complete, verify:

- the backend consumes `ProjectCompilation`, not `Vec<Module>`
- function-level partitioning replaces whole-module JS or Wasm mode
- the compiler-owned entry is JavaScript-owned with backwards propagation
- no Wasm-to-JavaScript Moth call exists after propagation
- Wasm LIR is structured, not flat basic-block with dispatcher loops
- Wasm target validation and optional names follow final emitted indices;
  readable WAT remains a developer-only inspection surface
- each entry physical variant emits one Moth Wasm bundle rather than per-module Wasm modules
- the entry Wasm bundle imports page-local runtime memory rather than owning a separate memory
- WIT is not used as the semantic interface for Moth-source modules or packages
- exact semantic numeric signatures and ABI/layout compatibility are shared across partitions; scalar storage remains compact
- U32 Error.code, exact I32/I64/U64 operations and the signed-64-bit decimal formatter survive removal of legacy bridges
- ordinary builder/build-profile output ownership, including development versus release, remains separate from semantic numeric identity
- `moth_start`, redundant numeric formatting bridges and helper-export booleans are gone
- no compatibility adapter remains
- `check` runs the same planning and validation as `build`
