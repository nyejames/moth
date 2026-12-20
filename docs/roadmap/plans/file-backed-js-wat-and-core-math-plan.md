# File-backed JavaScript, WAT and generic Core Math

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Accepted, queued | None | Trusted per-callable evidence and validated scalar-parametric binding instances | Trace one scalar implementation through import, validation and execution |

Deliver one shared annotation meaning, separate host parsers and real file-backed implementations. Ship `min`, `max`, `clamp` and `abs` using the existing generic binding contract. Keep other Math functions and constants on their existing contracts. This work precedes general mixed-target compilation and needs no managed aggregate ABI.

Follow `AGENTS.md`, the compiler and build authorities, the [binding reference](../../docs/packages/external-binding-contracts.mtf), the [Math reference](../../docs/packages/core/math/math.mtf) and routed numeric, data-layout, memory, testing and validation guidance. Preserve existing functionality until the new implementation replaces it in one cutover.

## Activation and prerequisites

- [ ] Confirm exact scalar typing, closed families, concrete canonical binding instances, explicit adapter selection, failure and provenance summaries, approved implementation registration and head-only annotation grammar. Reuse the source and binding limit owner. A file can implement a registered mapping but cannot create parametric privileges.
- [ ] Record the activation tree and toolchain locally. Inventory ordinary JS behaviour, Core Math callers, ABI adapters, parser and helper tests and target capabilities. Map each assertion to its successor. Establish equivalent baseline workloads and a separate new scalar WAT workload.
- [ ] Trace the HTML builder lifecycle and identify where to instantiate a memory-independent scalar export. Phase 2 must demonstrate execution from an ordinary dependency. Establish the supported carrier matrix before expanding it. No dependency on later mixed-Wasm scheduling.
- [ ] Verify the accepted host and Math contracts with current support kept separate. Recheck the permanent `Numeric and generic extensions` boundary and keep the optional catch advisory independent.

## 1. File-backed JS/WAT authoring

### 1.1 Shared signature semantics, separate host syntax

Reuse the delivered head-only `@moth.sig name {parameters -> results}` grammar and its diagnostics through one host-neutral annotation-signature owner. The syntax cutover owns its brace spelling, including depth-aware separators and trailing commas. This plan owns later JS/WAT consolidation. An annotation has no implementation colon. JS and WAT retain separate lexical/structural parsing because their comments, strings, exports and modules differ.

An ordinary annotated foreign signature stays concrete. Numeric-family names and reusable generic names cannot appear as foreign value types. Trusted Rust registration maps concrete implementation signatures or explicitly declared physical adapters to one parametric public Core operation.

Existing JS `@moth.opaque` and `@moth.const` behaviour remains owned by their existing contracts. Sharing `@moth.sig` does not add WAT constants, generic foreign types, arbitrary JS exports or first-class type values. V1 WAT authoring is function-focused.

The semantic signature keeps positional parameters, existing access spelling, zero or one success slot and an optional final builtin Error! channel. Multiple machine results used by a registered error adapter are physical ABI details, not additional source success slots. Concrete supporting types are accepted only with a defined adapter for that profile.

The ordinary scalar WAT path must support I32, U32, I64, U64, F32 and F64. Bool and Char use their compiler-owned validation adapters if the existing scalar ABI supplies them. Opaque, optional, collection (including `String`), Dec and narrow-storage signatures require explicitly delivered adapters and are not added to the ordinary WAT profile merely because the parser recognises their names. A valid language type with no adapter receives a precise profile/capability diagnostic.

An Error! annotation cannot invent a physical error convention. Accept it only with a registered adapter implementing the existing result-channel ABI for that target. Otherwise report the missing capability. Do not assume a global last-error slot, a particular multi-value tuple or a memory layout from the comment alone.

### 1.2 Annotation association

Use the same Moth-facing name and signature body in both hosts. For example, a concrete JS implementation can carry:

```javascript
/** @moth.sig min_i32 {left I32, right I32 -> I32} */
export function minI32(left, right) {
    return left < right ? left : right;
}
```

The equivalent WAT authoring form is:

```wat
(module
  ;; @moth.sig min_i32 {left I32, right I32 -> I32}
  (func $min_i32 (export "min_i32")
    (param $left i32) (param $right i32) (result i32)
    local.get $left
    local.get $right
    local.get $left
    local.get $right
    i32.lt_s
    select))
```

This is a concrete implementation export, not the public generic Math declaration. Trusted registration associates it with the I32 instance. An ordinary external import exposes only its annotated concrete name under the restricted profile.

For WAT, attach a signature annotation to the immediately following function declaration or explicit function-export declaration in the same module, allowing intervening whitespace and non-annotation comments. Inline export and separate `(export ... (func ...))` forms resolve to the same final function identity. Do not infer association from a similar function name. Diagnose a dangling annotation, a non-function target, conflicting duplicate annotations or ambiguous multiple exports rather than guessing.

Preserve raw byte spans when removing comment delimiters/prefixes. Handle CRLF, Unicode in comments and escaped string contents without character-count offsets. Annotation-like text inside strings or unrelated comments must not create exports. Use retained host syntax to resolve function/type-use/export identities. Do not write a regex-based WAT parser or rescan source during lowering.

### 1.3 WAT preparation and validation

Add WAT through the existing external import-provider and artifact channels, not as a Moth module parser. A `.wat` dependency resolves one source file and publishes a validated concrete binding surface. A file used as a resource remains under ordinary file-value rules rather than acquiring import semantics from its extension alone.

Use the existing Wasm tooling family. The research tree already depends on wasmparser and wasm-encoder. Add only the compatible `wat`/`wast` functionality needed for text parsing, retained spans and assembly, under the repository's dependency policy. Pin versions at implementation rather than copying the research tool version blindly. No new Wasm engine or handwritten instruction parser is required.

Preparation must:

1. Load source once through the provider-owned source/snapshot path.
2. Parse WAT and associate annotations using retained syntax/comment information.
3. Assemble the module and validate the actual binary with the selected explicit feature set.
4. Resolve annotated exports through actual function and type indices, including imported-function index offsets and explicit type uses.
5. Check source semantic signatures against registered physical ABI adapters.
6. Resolve declared imports against registered package/runtime capabilities.
7. Publish immutable export, adapter, dependency, byte/source-map and artifact facts only after validation succeeds.

Text assembly alone is not validation. Do not use all features accepted by a library default as the advertised Moth target profile. Unsupported proposals receive capability diagnostics. Ordinary WAT files contain a core module, not WAST scripts or components. V1 adds no WASI loader or unrestricted module resolver.

An authored module start function, unregistered host import or memory/table facility without the required registered lifecycle/capability is rejected. Initialisation is owned by the builder's normal lifecycle, not silently executed at compiler load time. Module-internal implementation structure may be accepted under validated registered capabilities, but exported non-function facilities do not become Moth values through `@moth.sig`.

### 1.4 Physical ABI and privileged adapters

Explicit trusted registration describes target export identity, physical parameter/result types, conversions, finite/range validation, access, return provenance, error delivery and required runtime/memory capabilities.

Wasm i32/i64 carriers do not encode Moth signedness. I32 versus U32 and I64 versus U64 remain distinct semantic signatures. Preserve the complete U64 range without a JavaScript Number detour. At a JS-hosted Wasm boundary, bit-pattern reinterpretation specified by the adapter is distinct from a source numeric cast or permission for wrapping arithmetic.

F32/F64 successful payloads undergo the shared exact-precision finite-value validation. Narrow and F16 trusted instances may use wider carriers only with an adapter preserving their actual semantic value constraints. Dec never becomes F64 to make an implementation available.

The normal external JS Number-based I64/U64 boundary retains its existing safe-integer restrictions. A trusted Core BigInt representation or a native Wasm i64 mapping is a separately registered profile, not an automatic widening of ordinary annotated JS privileges.

Rust registration describes and connects adapters. It need not contain the mathematical algorithm. Reuse shared conversion/error/runtime helpers rather than writing one bridge per public function. Memory-requiring helpers consume the compiler's validated memory/layout contract. They cannot hard-code internal pointers, assume an allocator, install a competing Moth runtime or retain Moth references through an ordinary non-retaining foreign profile.

### 1.5 Delivery before the later mixed-Wasm programme

The scalar WAT path must execute in an existing supported host lane. Preparing a file and then rejecting every use is not completion. At minimum, a source-level annotated scalar WAT dependency must run through generated project artifacts and the canonical runtime harness.

Prefer existing Wasm external-call/module integration when available. If the scheduled mixed backend is not yet available, implement the narrow HTML binding-asset route: a validated scalar WAT module is assembled to a Wasm asset, instantiated through builder-owned glue before its synchronous exports are used and connected through concrete adapters. This is foreign module consumption, not automatic partitioning of arbitrary Moth functions. Reuse existing runtime lifecycle and artifact owners rather than adding a second page bootstrap.

Trusted Core WAT helpers use the same validated asset path or an existing compatible lowerer/import route. Unsupported physical target/profile combinations remain diagnosed and recorded for later backend work. The plan does not require every Core instance to lower in both targets when its required representation or error ABI is absent.

No temporary always-JS implementation may satisfy a WAT execution test. Assert that the Wasm asset/export actually executes. Nor may this plan claim that JS-hosted WAT consumption implements general Moth mixed-target lowering.

### 1.6 Files, reachability and invalidation

File-backed implementations keep Core or Builder origin and their normal binding-backed identity. Changing source location does not change a Core operation into an ordinary user JS package or give users access to private helper exports.

Allow explicit registered helper dependencies across implementation files. This does not enable arbitrary JS import graphs or unrestricted filesystem/network import resolution for ordinary external packages. All actual imports must be declared, available and type-compatible. Missing imports, cycles outside the supported dependency policy and undeclared helpers are diagnosed.

Retain every source as an input/watch dependency according to normal graph rules. Executable reachability controls emitted assets and helpers, not whether an authored dependency is structurally valid. An unused malformed imported file remains a source/import diagnostic. A valid but unreachable unsupported runtime instance follows existing target-reachability rules.

Deduplicate emitted implementation files and concrete helper instances by stable identities. Include source content, dependency closure, semantic signature, adapter contract and target feature/ABI facts in the existing appropriate fingerprint domains. A helper-only edit must invalidate affected output even when its public signature is unchanged.

Source maps, error labels and runtime attribution identify the implementation source/export where appropriate, alongside the Moth call or annotation. Keep full TypeEnvironments out of retained render-only contexts. New source kinds must preserve locked span and diagnostic record sizes.

## 2. Core Math delivery and semantics

### 2.1 Mandatory public surface

The new trusted parametric mechanism delivers exactly these four generic functions:

| Function | Shared generic limit | Head-only public signature |
|---|---|---|
| min | NUMERIC | `min {left T, right T -> T}` |
| max | NUMERIC | `max {left T, right T -> T}` |
| clamp | NUMERIC | `clamp {value T, lower T, upper T -> T}` |
| abs | NUMERIC | `abs {value T -> T, Error!}` |

All occurrences of T in one call mean one exact type. The functions do not promote different argument types to find a match. Arguments use shared access. They are not receiver methods or operator overloads.

The remaining existing Math functions and the six constants `pi`, `tau`, `e`, `sqrt_2`, `ln_2` and `ln_10` remain F64. Consume their earlier source-name cutover without restoring uppercase aliases. The package identity, import forms and positional argument rules stay unchanged. Other package expansion, generic constants, decimal transcendental algorithms, additional precisions for those remaining functions and new public helper names are deferred.

The four functions are mandatory consumers of the file-backed implementation and parametric registration work, not handwritten parser special cases. Existing compact F64 registrations may stay where moving them gives no semantic or organisational benefit. A purely mechanical move of surrounding file-backed implementation code must preserve all existing function contracts and does not expand this plan's library scope.

### 2.2 Selection semantics

`min` and `max` select the numeric minimum or maximum under the existing same-type comparison contract. `clamp(value, lower, upper)` preserves the current composition `min(max(value, lower), upper)`. When lower exceeds upper, upper wins. Do not add a range-order error or make clamp fallible.

Use exact integer comparisons, including full I64/U64 values within their separate instances. Dec comparison uses exact coefficients at the selected scale. Selected values preserve their exact type and value without rerounding or reformatting through a float.

Finite binary floats remain finite. The existing Math contract does not specify the sign of a zero result, so this plan does not create a new cross-target signed-zero tie guarantee. Test permitted signed-zero outcomes and finite/type invariants, not accidental host tie-breaking. Nonzero representable selection results remain exact. This does not weaken the language's independent signed-zero arithmetic or storage rules.

A narrow storage type is fully supported when its representation is available. Selection must not widen U8 or F16 to a different source result type. Internal carriers remain private implementation details.

### 2.3 Absolute value and uniform failure

For every admitted type, abs returns the non-negative magnitude when representable in that same type. A signed integer minimum has no such magnitude in its own range and returns the existing appropriate builtin numeric overflow Error through the declared channel. Unsigned abs is identity. Finite float and exact Dec abs use their own representations without precision loss.

The declared Error! slot exists for every specialisation. An unsigned or floating instance being mathematically infallible does not remove the public slot or make an unhandled source call legal. Optimisation can remove unreachable physical work only under existing result/failure rules.

```moth
@core/math abs

Number = NUMERIC

magnitude {
    value Number -> Number, Error!
:
    return abs(value)!
}
```

Keep Error identity and numeric codes with their existing owners. No Math-only error carrier, implicit custom-error conversion or type-dependent signature is introduced.

Signed minimum failure is ordinary declared recoverable failure, not a Wasm trap used as a substitute. A missing target Error adapter must remain a capability diagnostic, even if a particular tested value would not fail. Declared error slots cannot disappear merely to fit a target ABI.

### 2.4 Required implementation coverage

HTML-JS must execute the four operations for each numeric representation already supported at activation, including the exact Dec family if it remains supported there. The source family is NUMERIC even on a target that lacks a representation.

WAT implementations must execute the directly supported scalar selection kernels. Extend abs only through an available registered result/error adapter. Exercise every other supported representation path, and retain precise rejection tests for unavailable Dec, F16 or error-delivery combinations. State the resulting matrix explicitly in the package progress row.

Numeric storage width alone does not require one source implementation file per width or one concrete registration per Dec scale. Share verified kernels or helpers where their semantics and adapters are identical. Instantiate on demand and keep canonical concrete types distinct.

Use source-authored generic wrappers in multi-file and separately registered source-package tests. This proves that ordinary Moth package authors can consume the binding contracts and that provider evidence, local generic names and target implementations survive publication.

Existing Math function constant evaluation remains governed by its separate accepted capability. This plan does not activate arbitrary Math-call folding, evaluate JS/WAT source at compile time or claim new transcendental accuracy.

## Owners to inspect at activation

| Area | Starting paths and responsibilities |
|---|---|
| Binding metadata | `external_packages/{abi.rs,definitions.rs,registry.rs}`, canonical binding identity and capability validation |
| Host annotations | `src/projects/html_project/external_js/parser/{comment_extractor.rs,export_scanner.rs,import_scan.rs,signature_parser.rs,parsed_js_module.rs,binding.rs}` |
| JS provider/glue | `src/projects/html_project/external_js/{package_registration.rs,runtime_glue/}` and the existing provider entry point |
| Provider and asset contracts | `src/builder_surface/external_import_providers/{provider.rs,cache.rs,...}`, runtime package metadata and source registration |
| Core registration and implementations | `src/builder_surface/core_packages/math.rs`, `src/backends/js/package_bindings/`, JS numeric runtime and first-party JS inventory |
| Wasm consumption | `src/backends/wasm/`, `src/projects/html_project/` Wasm requests/glue and shared external target validation |
| HIR and memory | Dense HIR call/result storage, validation, reachability, return provenance, private-failure lane and validated physical memory/ABI owners |
| Build publication and reuse | `src/build_system/create_project_modules/`, generated store, provider artifacts, entry assembly, output manifests and dev-server watch/reuse |
| Correctness tests | `tests/cases/`, source generic tests, provider/parser tests, `src/compiler_tests/`, standalone lexical/MON suites |
| Performance | `benchmarks/`, `src/benchmarking/`, instrumentation, xtask scaling/validation and feature-lane metadata |
| Documentation | Generic/type/trait/cast/numeric references, developer authorities, external-binding/Core Math references, both matrices, cheatsheet, roadmap and index |

Paths under `external_packages/` are relative to `src/compiler_frontend/`. Refresh all names before editing. Start with `SignatureParseInput`, `ExternalSignatureType`, `ExternalFunctionSpec`, `ExternalFunctionLowerings`, `RuntimeAssetIdentity`, `RequiredRuntimeImport` and `BuilderRuntimePackageMetadata`. Keep reusable semantic instances separate from physical adapter identities and implementation hashes.

## Implementation sequence

### Phase 1 - shared annotation semantics and file-backed JavaScript

**Primary owners:** current JS annotation parser, host-neutral signature owner, provider artifacts, trusted registration, runtime glue and first-party dependency inventory.

**Produces:** one annotation-signature parser and an explicit file-backed implementation path reusable by Core and ordinary providers without mixing trust profiles.
- [ ] Inventory the current parser, source spans, annotation/export association and exact JS subset before extraction. Preserve `@moth.opaque` and literal-U32 `@moth.const` behaviour.
- [ ] Add paired signature-body tests for the intended shared grammar and diagnostics. Extract common parameter/return syntax, type-name facts and error-slot validation without duplicating host scanners.
- [ ] Replace JS-specific diagnostic/source wrappers only where the shared owner requires it. Preserve exact JS source spans and existing externally visible reasons.
- [ ] Retain or improve byte-based positions for multibyte source and CRLF. Do not copy complete source buffers merely to associate each annotation.
- [ ] Register file-backed implementation exports with explicit semantic/physical adapter profiles. An ordinary import of the same source does not inherit Core privileges.
- [ ] Extend registered helper dependencies and emitted asset deduplication through existing metadata. Keep module discovery, source validation and output reachability distinct.
- [ ] Preserve validation of Number-based foreign integer adapters, BigInt trusted mappings, F32/F64 ingress, Error payloads and exactly-once snapshots.
- [ ] Update first-party dependency audit inputs and packaging so shipped files are available outside the repository checkout without absolute-path assumptions.
- [ ] Remove replaced inline algorithm strings and duplicated parser paths only when their consumers have moved. A small declarative registration table remains appropriate.

**Validation:** existing external JS parser/provider/runtime suites, A01-A14, dependency/asset invalidation tests and a concrete file-backed Core test binding.

### Phase 2 - WAT source provider, adapters and runtime path

**Primary owners:** WAT provider, shared annotation parser, wasmparser/encoder tooling, runtime asset/glue owners and trusted physical mapping.

**Produces:** validated annotated scalar WAT imports that execute through the supported project path, with explicit unsupported-capability boundaries.
- [ ] Select compatible Wasm text tooling under the dependency policy. Record why reuse of the established tooling is preferable to a bespoke lexer/parser or external CLI requirement.
- [ ] Add W01-W22 for valid text, annotation association, signature/index validation, feature restrictions, imports, spans and malformed input.
- [ ] Parse and retain the WAT structural/annotation information once, assemble the binary and perform explicit binary validation before publishing a provider surface.
- [ ] Map inline and separate function exports, named/numeric indices, explicit type uses and imported function offsets correctly. Resolve physical signatures from validated facts.
- [ ] Validate ordinary concrete signatures against exact registered adapters. Reject unsupported value shapes and undeclared error conventions without inventing a representation.
- [ ] Resolve registered imports and helper files explicitly. Reject implicit runtime facilities, unregistered start/memory/table lifecycle work and unsupported module kinds.
- [ ] Implement the memory-independent scalar execution path described in Section 1.5. Integrate asynchronous module preparation into the existing builder lifecycle while preserving synchronous source calls after readiness.
- [ ] Preserve signed/unsigned i32/i64 bit interpretation, full U64 values, finite floats and ordinary error/integrity distinctions through the selected adapter.
- [ ] Retain byte/source maps, artifact ownership, output conflicts and dependency invalidation. Register failure paths atomically and emit no partial package after a bad annotation/module.
- [ ] Test multiple imports of the same module, helper-only edits, removed exports and unused valid assets. Assert actual Wasm execution rather than only validating bytes.
- [ ] Record source-level and direct-Wasm lowerer coverage separately. Missing managed representations or error adapters remain precise target rejections and downstream work.

**Exit:** at least the directly supported scalar WAT subset runs from real Moth imports and project artifacts. The implementation has neither a hidden dependency on the later mixed backend nor a claim that general mixed-target support has been delivered.

### Phase 3 - generic Core Math consumers

**Primary owners:** Core Math registration, new file-backed helper sources, shared numeric/runtime policy and concrete binding instances.

**Produces:** generic min/max/clamp and uniformly fallible abs with the supported runtime matrix.
- [ ] Add M01-M20 covering exact values, all numeric families, distinct type conflicts, error handling and target rejections before changing the public signatures.
- [ ] Register one public declaration per selected operation with NUMERIC and the approved linked type/result contract.
- [ ] Move the selected algorithms into organised JS/WAT files with explicit trusted mappings. Keep semantic ownership in compiler/package metadata rather than deriving it from annotation names.
- [ ] Implement exact selection for Number/BigInt/Dec representations without precision-loss conversion. Preserve clamp's upper-wins behaviour for reversed limits.
- [ ] Implement same-type abs with signed minimum overflow returned through Error!. Preserve the declared error slot for unsigned, floating and Dec instances.
- [ ] Reuse shared Error code and value construction. Test preservation of Error identity, code and message rather than creating a package-local carrier.
- [ ] Specify and validate result provenance/retention for Dec, including results that outlive their argument bindings. Preserve normal access and resource-exhaustion rules.
- [ ] Use existing target capabilities for WAT instances and reject unavailable representations/error adapters honestly. Keep all remaining Math functions/constants F64.
- [ ] Add source-authored generic wrapper packages that exercise the declarations, family implication, nested-call context and public instance metadata rather than only direct Core calls.
- [ ] Convert all existing abs call sites with explicit handling. A type-specific successful path does not excuse an omitted public error handler.
- [ ] Retain existing Math tests for the other functions, constants, imports, numeric integrity and unsupported targets. Move useful assertions out of replaced fixtures before removing them.

**Validation:** real JS and WAT execution, exact scalar and decimal witnesses, retained old F64 numerical contracts and multi-package use. Record the explicit supported/rejected instance matrix.

### Phase 4 - hardening and completeness review

**Consumes:** the integrated frontend, binding and WAT implementation.

**Produces:** adversarial evidence and a closed migration ledger.
- [ ] Complete each acceptance row with a primary owner and observed result.
- [ ] Test late failure-summary convergence and dead-handler pruning without leaking generic requests, helpers, target requirements or old proof facts.
- [ ] Stress malformed WAT/comments/imports, oversized source/annotation structures and mismatched binary signatures through existing resource/diagnostic policy. Include non-ASCII prefixes and CRLF.
- [ ] Check source graph input validity independently of runtime output liveness. Dead code cannot conceal malformed imported source or undeclared imports.
- [ ] Verify target rejection never becomes silent JS fallback, a trap substitute or an unchecked numeric conversion.
- [ ] Inspect dependency and output manifests for stale helper edges, repeated imports and orphaned assets. Remove duplicate signature parsers and displaced inline algorithms. Keep valid compact direct instruction lowerings. Recheck that no annotated file can grant itself privileged effects.
- [ ] Retain a coverage ledger for annotation contracts, scalar execution and each numeric operation. Record typed source errors, capability rejections, operational failures and successful execution separately.

## Existing coverage to migrate

| Existing owner or family | Migration obligation |
|---|---|
| `src/projects/html_project/external_js/parser/tests/` | Transfer shared signature tests without losing host-specific comment/export rejection coverage |
| External JS registration, runtime glue and import-provider tests | Preserve ordinary foreign carrier limits, error integrity, once-only evaluation and asset identity |
| `tests/cases/core_math_basic_functions/` and transcendental siblings | Adapt the four changed functions without losing unrelated F64 numerical, domain and approximation assertions |
| Math constants, namespace, arity, type and finite-boundary cases | Keep the six F64 constants and existing boundary semantics, including checks no longer selected by old default-type identities |
| Existing abs use sites | Add authored propagation or recovery and preserve their numerical purpose, rather than hiding the new error channel in a wrapper |
| `src/first_party_js/`, dependency guards and helper-inventory tests | Register new implementation files and their actual imports, with no unlisted third-party runtime dependency |

### Assertions and execution

Use real Moth integration programs for language and package behaviour. Use subsystem tests for invisible invariants such as parameter ownership, failed transaction rollback, compact range validity and absence of provisional IDs in durable metadata.

Keep runtime witnesses dynamic. A folded `abs` or selected constant does not test a WAT function, an Error adapter or a runtime branch. Assert that the relevant implementation survives into the artifact and executes, then assert its value or error behaviour.

Preserve distinct outcomes: a source diagnostic, target-capability diagnostic, recoverable Error, fatal integrity failure and WebAssembly trap are not interchangeable. An expected rejected target is useful coverage when the corresponding contract is genuinely unsupported. It is not a substitute for the required scalar execution path.

Use exact integer/decimal values and binary bit patterns where meaningful. Tolerances belong to genuinely approximate unchanged Math operations, not min/max/clamp or integral abs. Preserve Math's documented unspecified zero-sign policy instead of choosing one backend's tie result as the new universal contract.

Use the existing exact, ordered and exact-once output assertions to catch repeated arguments, reordered calls, lost mutations and eager fallback evaluation. Retain negative tests for unused generic declarations with invalid limits, invalid public contracts and malformed imported implementation files even when runtime code is unreachable.

Group related matrix rows under a clear primary contract. Secondary coverage is justified by a different semantic stage, target or hidden invariant. Do not add one largely redundant fixture per table row. Run the suite inventory before and after migration and investigate lost assertions and newly weakened expectation modes.

## Mandatory acceptance matrix

The matrix records required outcomes, not a count of new fixtures. Each row needs a primary owner and disposition in the coverage ledger. Example function names below stand for real declarations with the shown signatures, not new builtins. Use the concrete annotation grammar in Section 1 and the semantic Math signatures in Section 2.

### Shared annotations and JavaScript preservation

| ID | Case | Required result |
|---|---|---|
| A01 | Identical `@moth.sig` payload in JS and WAT comments | One parsed signature meaning before host/adapter validation |
| A02 | Zero/one success return, final Error! and typed positional parameters | Preserve the current ordinary signature subset |
| A03 | Multi-success, optional/container, callback, receiver and generic ordinary annotations | Existing restricted-profile rejection, with no Core privilege leak |
| A04 | Renamed host export versus Moth-facing annotation name | Binding uses authored Moth identity and retains concrete export mapping |
| A05 | Duplicate/dangling annotation or duplicate Moth/export identity | Structured diagnostic and no partially registered package |
| A06 | Non-ASCII text preceding annotation and CRLF input | Exact UTF-8 byte source ranges under both extractors |
| A07 | Annotation-like text inside strings or irrelevant comments | No false declaration or source ownership |
| A08 | Existing supported JS export forms and unsupported forms | Preserve host parser contract during common signature extraction |
| A09 | Existing `@moth.const U32` and constant-only dependency | Original literal subset, constant projection and no unnecessary runtime asset |
| A10 | Existing opaque types and mutable opaque access | Preserve package-specific identity and existing restricted reference contract |
| A11 | Ordinary JS I64/U64 adapter edge values | Retain safe-Number boundary limits, no silent BigInt profile expansion |
| A12 | Ordinary JS F32/F64 invalid/rounded-success values | Existing resolved-precision checks and fatal versus declared Error delivery |
| A13 | Required named runtime imports and first-party helper inventory | Same explicit dependency ownership and no copied Error code table |
| A14 | Trusted file-backed JS implementation selected for a Core instance | Correct internal representation without routing through the restrictive ordinary foreign adapter |

### WAT authoring, validation and execution

| ID | Case | Required result |
|---|---|---|
| W01 | Comment-annotated concrete scalar function imported by Moth | Parse, assemble, validate, register and execute the actual Wasm export |
| W02 | Inline function export and separate explicit function export | Correct association to the annotated export and final function type |
| W03 | Type-use declaration and imported function index offsets | Validate the actual binary function index/signature rather than assume source position |
| W04 | Valid WAT text producing an invalid typed module | Wasm validation diagnostic, not successful assembly reported as validity |
| W05 | Moth signature parameter/result count or carrier mismatch | Reject before execution, label annotation and associated function/export |
| W06 | Signed and unsigned I32/U32 at carrier boundaries | Exact domain and bit interpretation, no accidental signed reinterpretation |
| W07 | I64/U64 full-range transport and comparison | Preserve all bits, including unsigned upper half, without Number conversion |
| W08 | F32/F64 finite values, subnormals and signed zero | Correct representation and exact boundary handling |
| W09 | Non-finite raw float success | Existing integrity policy, never an ordinary valid Moth float |
| W10 | Explicit supported Error adapter versus absent adapter | Correct success/error delivery when available, capability diagnostic otherwise |
| W11 | Wasm trap versus declared recoverable Error | Distinct observable outcomes, no automatic trap-to-Error policy |
| W12 | Unregistered import or incompatible imported function | Precise dependency/signature diagnostic with no guessed runtime |
| W13 | Explicit helper file import and helper-only edit | Resolve once through registered dependency graph and invalidate affected implementation |
| W14 | Undeclared memory/table/start or unavailable managed adapter | Reject incompatible lifecycle/ABI requirement before executing module |
| W15 | Annotation requesting Dec or another non-native representation | Require an explicit trusted adapter, no guessed pointer/signature mapping |
| W16 | Component, WAST script or disabled Wasm feature | Reject outside the selected core-module feature profile |
| W17 | Nested comments, quoted strings and annotation-like decoys | Host-correct extraction with exact source offsets |
| W18 | Oversized/malformed source, annotation or type structure | Bounded resource handling and typed diagnostics/infrastructure lanes |
| W19 | Same file imported more than once or under aliases | Stable identity and one required module preparation, no duplicate effects |
| W20 | Valid unused dependency and malformed unused dependency | Omit unused runtime emission but preserve graph/input validity checking |
| W21 | Builder startup readiness and effectful Moth calls | Module available before synchronous calls, correct source order and exactly once |
| W22 | Unsupported direct-Wasm link route versus supported foreign asset route | Report the actual route/target capability, without claiming mixed-backend support or silently changing an explicit unsupported target |

W22 does not authorise choosing an unadvertised fallback. The builder explicitly owns and advertises the foreign-asset execution route described in Section 1.5. Target-specific rejection remains mandatory for any route it cannot implement.

### Core Math dogfooding

| ID | Case | Required result |
|---|---|---|
| M01 | min/max at every fixed integer type, including extrema | Exact selected same-type value |
| M02 | min/max at F16/F32/F64 | Original finite value selected without unnecessary rerounding, documented zero-sign freedom retained |
| M03 | min/max at Dec0, a fractional scale and Dec256 | Exact coefficient/scale selection, no binary-float detour |
| M04 | clamp below, inside and above limits | Exact composition with the original argument type |
| M05 | clamp with lower greater than upper | Upper value wins without a new error |
| M06 | Different concrete operand types or scales | Exact type conflict, no mixed arithmetic promotion to choose storage/result |
| M07 | abs on each signed integer minimum | Correct existing numeric overflow Error, not wrap or trap substitution |
| M08 | abs on other signed values and complete unsigned ranges | Same-type exact magnitude/identity with uniform declared Error slot |
| M09 | abs on finite binary floats and Dec | Same-type mathematical magnitude and existing resource rules |
| M10 | abs without authored propagation/recovery | Missing declared-error handling diagnostic even for unsigned/float/Dec |
| M11 | abs Error caught, propagated or explicitly mapped into custom error | Existing call/error contracts, correct code/message/value identity |
| M12 | Effectful min/max/clamp/abs arguments | Source-order exactly-once evaluation across file-backed implementations |
| M13 | Source-authored generic helper calls each Core operation | Declared limits and exact numeric membership remain authoritative |
| M14 | Cross-package wrapper, imported aliases and nested concrete context | Correct canonical instance/evidence identity and agreed call completion |
| M15 | Generic Math literal contexts, including narrow rejection | Universal definition-time literals and normal call-site literal materialisation remain distinct |
| M16 | WAT scalar min/max/clamp on supported exact types | Real execution and parity for specified results |
| M17 | WAT abs with supported/unsupported declared Error ABI | Uniform source contract with correct execution or precise capability rejection |
| M18 | Missing Dec WAT representation and unreachable use | Source contract remains valid, target gate follows final executable reachability |
| M19 | Selected Dec result used after original arguments leave scope | Correct ownership, retention and cleanup with no dangling value |
| M20 | Remaining Math functions and six constants | Existing F64 API, approximation and boundary tests unchanged, no new generic constants |

### Cross-cutting regression obligations

Beyond the named rows, preserve these properties wherever the new paths touch them:

- Both branches of ordinary static control flow and unreachable catch handlers receive the required source/type validation before executable work is pruned.
- Inactive generic calls produce no durable executable request, target capability or helper after the correct summary-convergence boundary.
- Published HIR, borrow/proof tables and link facts remain paired to the same final immutable executable after any rewrite.
- Generic limits remain separate from builtin `must` execution constraints, future mathematical specifications, runtime Bool tests and source-visible physical target predicates.
- Map keys, anonymous custom values, callback slots and fixed capacities retain their independent eligibility rules. Preserve the declared input types, access, result and retention destination when specialising a callback slot. A numeric family does not automatically admit generic map keys or previously forbidden anonymous shapes.
- Native result-slot arity, Never/terminality, optional handling and structural matching retain their permanent contracts.
- Matching source semantics on debug/release and supported targets produces the same accepted types and specified values. Optional optimisation cannot remove a declared error-handling requirement.

## Documentation and later handoff

| Owner | Required edit |
|---|---|
| `docs/docs/packages/external-binding-contracts.mtf` | Common annotation semantics, ordinary JS/WAT capability profiles, trusted registration distinction, explicit adapters and exact failure/integrity boundaries |
| A focused WAT topic under `docs/docs/packages/`, with package page composition | End-to-end scalar file, Moth import, signature validation, helper imports, target capability and unsupported representation examples |
| `docs/docs/packages/core/math/math.mtf` | Generic min/max/clamp/abs, same-type parameters, uniform abs Error!, unchanged clamp and zero-sign policy, target matrix and remaining F64 surface |
| `docs/build-system-design.md` | File-backed provider inputs, explicit helper closure, readiness, asset and module ownership, target/adapter selection and invalidation without a mixed-backend dependency |
| `docs/compiler-data-layout-design.md` | New source kinds/comment span ownership and uncommon declaration/diagnostic data, preserving locked common record sizes and exact byte spans |
| Routed memory/call/ABI references | Scalar binding access and return provenance, especially Dec selection, explicit Wasm adapters and the ordinary-versus-trusted boundary |
| `docs/developer-docs/language/overview.mtf` and compiler/build teaching pages | Route to the new permanent owners and remove stale signature-local generic examples |
| Living first-party package programme and Core Math companion | Four delivered parametric consumers, file-backed ownership, uniform abs handling and a separate list of later generic opportunities |
| Later mixed-Wasm implementation work | Existing scalar WAT/provider path, explicit unsupported managed/error/Dec instances, adapter contract and source/backend identity separation |
| Later Custom Type layout and collector-free memory work | Concrete binding access/provenance and memory adapter requirements, without inventing a private Core allocator |

Teach a source generic calling Core Math with explicit `abs` error handling. Update the cheatsheet, editor samples, first-party asset inventory and both progress matrices at delivery. Report JS-hosted WAT separately from direct Wasm. Rebuild documentation through the compiler. Transfer open precision and package opportunities to the appropriate permanent owner.

## Validation and performance

| Checkpoint | Required evidence |
|---|---|
| One implementation work package | Focused failing regression/probe, the minimal implementation, matching passing tests and affected crate check |
| Public identity, call-completion or ABI change | Relevant real multi-file/package integration plus subsystem invariant tests |
| WAT provider milestone | Module validation and actual generated-artifact execution, including negative source/ABI cases |
| Major integrated feature boundary | `just validate` plus affected lanes outside its current scope |
| Shared lexical, source-kind or standalone API impact | Package-scoped lexical/MON tests and current feature/platform lanes |
| Documentation-only branch checkpoint | Current documentation build and source/generated diff review |
| Final main-bound implementation | `just validate-full` on the final integrated tree plus any required affected opt-in lanes |

Use the current `just fmt-check`, `just clippy`, workspace and feature recipes rather than inventing new lint switches. Include first-party dependency/helper inventory checks when implementation files, imports or parser dependencies change. Authoritative validation must cover the normal build as well as relevant instrumentation and developer-output configurations.

Verify the generated Wasm with the explicitly selected feature profile. Executing a module in Node is not a substitute for compiler-side validation, and validating it is not a substitute for runtime numerical and error assertions. Test missing imports, invalid binary types and real traps independently of Moth Error delivery.

A completed implementation has matched evidence for JS and supported WAT paths. Capability-rejected paths have exact rejection tests and are identified as such. No report may combine them into an undifferentiated passing runtime count.

Use at least five independent matched final measurements on the same machine, toolchain, feature/profile, concurrency and cache policy, following the repository's current benchmark methodology. Preserve raw logs outside committed source. Existing historical generic scaling exceptions remain historical evidence, not permission to loosen a regression budget.

Measure provider preparation, helper dependency closure, concrete instance reuse, asset deduplication, final bytes and runtime costs. Separate cold startup from recurring calls. Compare equivalent Math inputs before and after the move. Test changing only an implementation, helper or annotation and changing an adapter version. Use existing counters for deterministic work bounds. Investigate material regressions under the repository policy.

## Deliberately later work

Record these as separate follow-up design or implementation opportunities, with their actual accepted/open status rather than a promise of support:

- Additional Core algorithms that benefit from the delivered generic model, selected from real package use.
- F16/F32 or decimal extensions to the remaining Math functions, including numerical accuracy and failure contracts.
- Decimal mathematical constants and approximate decimal algorithms that never pretend an F64 round trip supplies higher precision.
- Generic constants, additional useful closed family names and specifically justified positive-scale decimal limits.
- Multiple simultaneous or alternative limits and reuse/copying/aliasing of generic declarations. File-private locality remains the V1 design, not a temporary accident.
- Generic container/aggregate bindings and their complete layout, mutation, ownership and allocation contracts.
- More ordinary WAT foreign shapes, managed representations and Error ABI support through their assigned backend/runtime owners.
- WIT component loading, broader external dependency graphs and source-level general generic external declarations.
- Optional LSP presentation/advisories and further source ergonomics that preserve explicit public contracts.

Body-inferred limits, user-defined numeric families, operator overloading, unrestricted type computation, general return-only inference, arbitrary compile-time foreign execution and conditional generic error signatures are not implementation shortcuts for these follow-ups.

## Final Slice review

- [ ] Close A01-A14, W01-W22 and M01-M20 with observed results. Recheck the existing scalar registration tests with actual files. Record the exact supported and rejected matrix and downstream ABI requirements.
- [ ] Follow the validation guide for affected features, dependency guards, integrated checks and final readiness. Refresh audit freshness only where the implementation changes recorded coverage. Retire the plan and its roadmap entry together. Finish with the repository Slice review.
