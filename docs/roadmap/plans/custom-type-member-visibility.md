# Custom Type field and method visibility

**Status:** Accepted and queued. Start after reusable generics, receiver provenance and bounded generic scaling. First inventory the current public methods and underscore-prefixed names.

## Why this order

A generic call must retain the evidence chosen at the demand before method availability can vary by module. Use the corrected receiver paths and the distinct-bundle scaling baseline to catch changes in both meaning and cost. Finish this cutover before file-backed Core bindings, new package APIs and layout work depend on the current automatic exports or assume that every stored field is accessible.

## Design decisions

- The module owns the type. Splitting a large implementation across files should change neither its API nor the calls available on a local value. Reachability keeps unrelated files out of the build. Existing file imports still control ordinary names.
- A facade opts methods in. Adding a helper is safe by default. A factory result, a renamed type and a re-export carry the same public operations because they share one identity. Otherwise two import paths could give different answers to the same trait demand.
- The declaration owns field access. A leading underscore makes private state visible at the point where its type and defaults are defined. Reserving that spelling for fields avoids a second interpretation as a discarded binding. No new keyword or per-file privilege is needed.
- A constructor writes every effective field, including defaults. Requiring the owner's factory prevents bypassing invariants by omission. A tag test reads no private field. Whole-value operations retain the complete representation. This controls source access and construction, not secrecy or immutability.
- Private implementation types ship in V1. A private field would provide little encapsulation if users still had to publish every cache or index it contained. Structural fields describe public storage. A method can expose a deliberate view without granting access to its backing field.
- MON has one data shape per concrete schema. Dropping a private field can shift positional arguments or silently lose state. Encoding it would put implementation details in the file. Use an explicit data type at the boundary.

## What changes

The [field declaration](../../docs/custom-types/custom-type-declarations.mtf), [construction](../../docs/custom-types/construction-and-fields.mtf), [receiver](../../docs/custom-types/receiver-methods.mtf) and [facade](../../docs/project-structure/public-api.mtf) references define the contract. Apply the [compiler](../../compiler-design-overview.md) and [build](../../build-system-design.md) boundaries. The immediate prerequisite work retains its existing rules until this cutover.

A shared helper owns the type and makes its operations file reachable.

```moth
-- counters/model.moth
@operations

State = (value I32)

Counter = (
    label String,
    _state State,
)

make_counter {
    label String -> Counter
:
    return Counter(label, State(4))
}

set_count {
    this ~Counter, next I32
:
    ~this._state = State(next)
}
```

A second helper contributes methods to that same type.

```moth
-- counters/operations.moth
@model Counter

count {
    this Counter -> I32
:
    return this._state.value
}

reset {
    this ~Counter
:
    ~this.set_count(0)
}
```

Only the public names and chosen methods leave the module.

```moth
-- counters/@mod.moth
$export
@model Counter, make_counter

$export
Counter.count, Counter.reset
```

A caller needs just the factory.

```moth
-- @entry.moth
@counters make_counter

counter ~= make_counter("Visits")
initial = counter.count()
~counter.reset()
total = counter.count()
```

Assert a count of four before reset and zero afterwards so the regression proves the write. Exercise this through a normal facade and a support package. Check that a consumer cannot select `_state`, call `set_count`, bind `State` or construct a replacement directly. The owner can still expose a deliberate view of private storage through a public result type under ordinary access rules.

## Implementation order

Paths below use `src/compiler_frontend/` unless specified. Recheck owners at activation. Keep the existing parsed syntax, nominal definition, receiver catalogue and public projection as the owners of their respective facts. Land each change with its positive and negative tests. Run the relevant evidence and replay cases from slice 5 with each affected change. Do not introduce compatibility spellings, a directory scanner or another representation of a public value.

### 1. Inventory, explicit publication and source migration

Use the current attachment rules for this slice. End automatic publication before widening ownership so that a new helper can never silently become public.

- [ ] Inventory methods on exported types, including generated Rust fixture strings, source packages, editor examples, benchmarks and calls through casts, generic bounds, constants and defaults. Inspect expectations rather than inferring intent from case names. Identify non-field names with a leading underscore, including captures, namespace bindings and implicit names. Preserve reserved-word diagnostics.
- [ ] Extend the existing directive and retained header owners in `headers/file_parser.rs`. Parse a nonempty comma-separated list of `Type.method` pairs beneath bare `$export` in a facade. Retain exact spans once. Reuse continuation and attachment rules. No argument list, trailing comma, route, wildcard, method alias, standalone method import or direct annotation on a method implementation. Preserve flat dependency selection grammar.
- [ ] In `headers/public_exports.rs`, keep selections separate from ordinary bindings. Retain the ban on importing a method as a free name. In AST, resolve the facade's published nominal name after ordinary exports, then select against the owner's catalogue. Reject missing, unpublished or foreign receivers, fields, unknown methods and duplicates through aliases. A selector adds no discovery or ordering edge. For a missing method mention helper reachability without searching disconnected files.
- [ ] Replace the all-method pass in `ast/module_ast/environment/resolved_public_type_roots.rs`. Start with an empty method set per published local nominal. Canonicalise by receiver origin and selected methods. Compare shared types across paired facades before either publishes. Label both lists or type exports on disagreement. Preserve selected sets on routed exports, renamed bindings, downstream re-exports and factory-only uses.
- [ ] Apply public bounds, contract checks and failure witnesses to the selected methods in each facade. Review `function_signatures.rs`, the callable paths built by `environment/builder.rs` and default synchronisation in `ast/module_ast/finalization/normalize_ast.rs`. Check support-only and shared HIR cases. A private helper can propagate an implicit failure internally. The public caller still closes that path.
- [ ] Reuse `public_interface/receiver_projection.rs`, existing method records and stable callable origins. Keep private reachable bodies executable without adding public methods. Migrate intended public methods and callers together. Do not leave a fallback that publishes every method. Remove obsolete test expectations, diagnostics, file-only ownership comments and redundant scans.

**Exit:** A factory-only consumer can call precisely the selected methods. Exporting just the type publishes no methods. Reordering selections preserves the interface. Include a selected const method and a private method called by an exported one. Adding or removing a selection invalidates affected importers. Check a paired mismatch even without a consumer. A support-only selected method must reject an invalid public contract even if unused.

### 2. Module-wide receiver ownership

- [ ] Keep candidate classification in `headers/symbol_collection.rs`. Replace file equality in `ast/receiver_methods.rs` with resolved local nominal ownership and legal root roles. Ordinary participating helpers can share methods. A root can attach a method only to its own root-local type. Reject helper access to root declarations and root attachment to a shared type. Renaming an import confers no ownership.
- [ ] Reject duplicate methods by canonical receiver and name, including across files, aliases, access modes, const/runtime declarations and generic signatures. Label both declarations deterministically. Preserve field conflicts across all payloads, same-file declaration collisions and distinct receivers in separate files. Do not introduce overloading. Check aligned generic slots by position and resolved limit rather than sharing file-private names.
- [ ] Apply the same attachment rule to early const signatures, pending receivers, completed methods and field shells. Remove the same-file preference in `ast/module_ast/environment/function_signatures.rs`. Check `ast/field_access/receiver_calls/source_methods.rs` and pending default/capacity dependencies. Preserve actual cycle errors.
- [ ] Use the existing catalogue for receiver calls in `ast/module_ast/scope_context/lookup.rs`. Retire the file and parsed-name scan in `headers/binding_environment/source_dependencies.rs` after migrating namespace, bare-name diagnostics and generic capture consumers. Remove obsolete visibility tables or indexes where their last use disappears. Never make an identity retained only for dispatch available for ordinary lookup.

**Exit:** Moving a method between reachable helpers preserves its identity, behaviour and public selection. Repeat the factory example with the split shown above. A disconnected helper contributes no method, even when checked as an orphan. Adding one ordinary dependency can make it reachable. Check both a legal two-way file dependency and a genuine declaration cycle. Test a nested module and an imported alias as rejected owners.

### 3. Field names, access and construction

- [ ] Enforce [naming](../../docs/language-overview/comments-and-naming.mtf) after category resolution in the compiler. Keep lexical recognition, path discovery and reserved-name checks intact. Exactly one leading underscore marks a private field and remains part of its name. Reject bare or repeated prefixes and leading underscores on all non-field bindings. Distinguish constructor labels, capture selectors and references from declarations. A trait field requirement declares no storage.
- [ ] Derive privacy once from the original field name at declaration resolution. Keep the resulting fact with its owner. Use the declaring module for named types, inline descendants, inferred constant record fields and specialised instances. Preserve it through substitution, imports and re-exports. Never infer it from an alias or the module generating a body.
- [ ] Separate source-facing member access from complete representation traversal. Gate dot access, reads, writes, callback invocation, mutable arguments, borrows, template projections, slot loops, const execution and [patterns](../../docs/custom-types/payload-patterns.mtf). Check before giving a capture a local name. Require `|_field as local_name|` or `|~_field as local_name|` in the owner. Use the same rule in guards, loops and templates. Offer an alias fix only where access is legal.
- [ ] At the common constructor owner check common plus selected payload fields before routing any positional or named arguments, including default-only calls and contextual variants. A private common field closes every constructor. A private payload closes only that variant's constructor. Keep tag tests and exhaustiveness. Apply the rule recursively to explicit anonymous construction. Accept already constructed children and completed defaults for public fields.
- [ ] Preserve full graph copying, equality eligibility and comparison, whole-value replacement, existing child permissions and cleanup. Visibility does not confer ownership or change borrowing. Reject private access with a precise label before downstream typing cascades. Avoid suggesting a hidden field or printing private representation details in unrelated errors.

**Exit:** Public data types still construct normally. Test owner success and consumer rejection for each distinct access route, including mutable aliases, renamed captures, a private field with a default, a nested anonymous child, a constant imported twice and an inactive private payload. Prove a public getter and a differently spelled private field can coexist.

### 4. Private implementation types in V1

- [ ] Extend `ast/module_ast/environment/public_surface.rs` to distinguish a source-accessible path from a representation dependency. Carry that distinction through nested anonymous children, payloads, options, collections, maps, applied generics, callbacks and constants. An inaccessible edge permits private dependencies below it. A visited private path must never suppress validation of a second public path to the same type. Check both traversal orders.
- [ ] Inspect `canonical_type_identity.rs`, `public_interface/{type_projection,interface_closure,interface_validation}.rs` and `ast/module_ast/environment/builder/import_projection/`. Reuse the existing stable identity and hidden closure machinery where its semantics match. Inspect `semantic_identity.rs` before extending the projection. A private named type shared by two fields needs one identity. Two unrelated helpers declaring `State` must stay distinct. Reuse the stable owned source and declaration name for hidden origins where module and name alone collide. Remap applied arguments and anonymous member routes under that origin. Never use traversal order, an absolute path or an importer ID. Do not mint a fresh anonymous type per field, expose a dependency binding or admit artefact-local generic identities into arbitrary public signatures.
- [ ] Preserve the complete transitive shape and original ownership through both facades, independent imports, multiple re-export hops, folded constants, generated sidecars and specialised generics. Use stable identities with consumer-local remapping. Keep normal public validation of signatures, aliases, trait limits, reachable project context and effect summaries. A private implementation dependency cannot bypass package provenance checks.
- [ ] Prove copy, equality, defaults, borrow summaries, storage layout, lifetime planning and lowering consume the complete type. Invalidate consumers when relevant hidden representation facts change. Private body edits with identical public facts must not change the public API fingerprint.

**Exit:** A published type may contain a private named type and its private descendants behind a private field. Keep direct leaks rejected through public fields, result slots, callbacks, trait members, aliases, public generic arguments and inferred exported constant types. Verify direct and nested positive and negative cases with the same underlying type. Compare independent builds under different checkout paths. Recheck after changing a private field type, moving a method and editing a private body without changing any summary. A private type must never appear in consumer completion or import candidates.

### 5. Evidence, generated code and closeout

Run the full example with a project module and a support package. Exercise a re-exporting facade and a consumer that imports only the factory. Run negative cases separately so an earlier diagnostic cannot mask a later failure.

- [ ] Check `traits/evidence/requirement_matching.rs` and `builtins/casts/conventions.rs`. Reject private field requirements in every trait. Test ordinary field evidence, public getters, private runtime method evidence within the owner, external rejection and a private conversion. Check conversion conflicts on the complete owner set and on each applied type where the conflict becomes concrete. No private fallback for consumers.
- [ ] In `ast/generic_functions/materialisation/`, trace preparation, semantic closure, visibility and replay. Preserve the body author's access and the caller's explicitly selected evidence as distinct facts. Test an exported generic using a private helper and an imported generic receiving private evidence from the owner. A new external demand must still fail after either instance is generated. Check argument labels, guarantees and private result provenance through locals and captures.
- [ ] Start with existing cases under `tests/cases/`: `receiver_value_carried_same_module_sibling_success`, `receiver_value_carried_nonlocal_method_rejected`, `receiver_value_carried_imported_struct_success`, `receiver_facade_authored_method_export_rejected`, `facade_export_private_struct_field_rejected` and `generic_fn_facade_private_receiver_nested_success`. Keep the existing public-field rejection. Separate a disconnected implementation from a reachable cross-file declaration. Add focused Rust tests for private identity, closed summaries, deterministic diagnostics and fingerprints.
- [ ] Report source errors at the offending token with the declaration or conflicting selection as a secondary label where available. For an external private write or constructor, suggest an exported operation or factory. For a missing public method, distinguish an unselected method from an unknown name without listing private candidates. A private field in a public signature is legal as storage. Diagnose the first public path that actually leaks its type. Avoid exposing private types in rendered signatures or suggestions.
- [ ] Verify exact output on supported HTML-JS and HTML-Wasm scenarios. Keep source diagnostics target-independent. Test editor syntax, highlighting, rename, completion and go-to-definition on private fields and method selections. Reconcile examples, progress, code locator and affected audit freshness. Keep implementation status out of the design references.
- [ ] Follow [validation](../../developer-docs/style-guide/validation.mtf). Run `cargo run --quiet -- tests --case <id> --terse` for focused cases during iteration, `just validate` at integration, affected editor and feature checks and `just validate-full` for the final merge candidate. Compare the receiver scaling baseline if lookup work changes. Rebuild generated docs through the compiler. Retire this plan and its roadmap entry in the completion commit.

## MON handoff

The [MON reference](../../docs/mon/mon-format.mtf) and [compiler boundary](../../compiler-design-overview.md#moth-native-integration-boundary) own automatic schema eligibility. This plan preserves the declaration and full concrete shape that the compiler will need. Keep `moth-lexical`, the Rust `moth-mon` schema and the format unchanged. No visibility flags, skip rules, owner snapshots or new codec hooks.

The native MON integration owns executable schema checks. Reject `Counter` in the example even in its own module. Accept an unexported `CounterData = (label String, count I32)` with ordinary fields. Convert explicitly and check invariants in the owner on load. Reject a wrapper around `Counter` even if the relevant value is absent. Test both encode and decode before inspecting input data, including static assets. These later tests do not block visibility.
