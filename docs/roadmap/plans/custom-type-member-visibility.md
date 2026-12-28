# Custom Type field and method visibility

**Status:** Queued. Start after reusable generics, generic receiver provenance and the bounded scaling baseline. Begin with the migration inventory. The compiler still uses same-file attachment and automatic method publication.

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
~counter.reset()
total = counter.count()
```

Assert a count of four before reset and zero afterwards so the regression proves the write. Exercise this through a normal facade and a support package. Check that a consumer cannot select `_state`, call `set_count`, bind `State` or construct a replacement directly. The owner can still expose a deliberate view of private storage through a public result type under ordinary access rules.

## Implementation order

Paths below use `src/compiler_frontend/` unless specified. Recheck owners at activation. Keep the existing parsed syntax, nominal definition, receiver catalogue and public projection as the owners of their respective facts. Do not introduce compatibility spellings, a directory scanner or another representation of a public value.

### 1. Inventory and local receiver ownership

- [ ] Inventory methods on exported types, including generated Rust fixture strings, source packages, editor examples, benchmarks and calls through casts, generic bounds, constants and defaults. Inspect expectations rather than inferring intent from case names. Identify non-field names with a leading underscore, including captures, namespace bindings and implicit names. Preserve reserved-word diagnostics.
- [ ] Keep candidate classification in `headers/symbol_collection.rs`. Replace file equality in `ast/receiver_methods.rs` with resolved local nominal ownership and legal root roles. Ordinary participating helpers can share methods. A root can attach a method only to its own root-local type. Reject helper access to root declarations and root attachment to a shared type. Renaming an import confers no ownership.
- [ ] Reject duplicate methods by canonical receiver and name, including across files, aliases, access modes, const/runtime declarations and generic signatures. Label both declarations deterministically. Preserve field conflicts across all payloads, same-file declaration collisions and distinct receivers in separate files. Do not introduce overloading. Check aligned generic slots by position and resolved limit rather than sharing file-private names.
- [ ] Apply the same attachment rule to early const signatures, pending receivers, completed methods and field shells. Remove the same-file preference in `ast/module_ast/environment/function_signatures.rs`. Check `ast/field_access/receiver_calls/source_methods.rs` and pending default/capacity dependencies. Preserve actual cycle errors.
- [ ] Use the existing catalogue for receiver calls in `ast/module_ast/scope_context/lookup.rs`. Retire the file and parsed-name scan in `headers/binding_environment/source_dependencies.rs` after migrating namespace, bare-name diagnostics and generic capture consumers. Remove obsolete visibility tables or indexes where their last use disappears. Never make an identity retained only for dispatch available for ordinary lookup.

**Exit:** Moving a method between reachable helpers preserves its identity and behaviour. A disconnected helper contributes no method, even when checked as an orphan. Adding one ordinary dependency can make it reachable. Check both a legal two-way file dependency and a genuine declaration cycle. Test a nested module and an imported alias as rejected owners.

### 2. Field names, access and construction

- [ ] Enforce [naming](../../docs/language-overview/comments-and-naming.mtf) after category resolution in the compiler. Keep lexical recognition, path discovery and reserved-name checks intact. Exactly one leading underscore marks a private field and remains part of its name. Reject bare or repeated prefixes and leading underscores on all non-field bindings. Distinguish constructor labels, capture selectors and references from declarations. A trait field requirement declares no storage.
- [ ] Store or derive visibility from the field's original declaration. Use the declaring module for named types, inline descendants, inferred constant record fields and specialised instances. Preserve it through substitution, imports and re-exports. Never infer it from an alias or the module generating a body.
- [ ] Separate source-facing member access from complete representation traversal. Gate dot access, reads, writes, callback invocation, mutable arguments, borrows, template projections, slot loops, const execution and [patterns](../../docs/custom-types/payload-patterns.mtf). Check before giving a capture a local name. Require `|_field as local_name|` or `|~_field as local_name|` in the owner. Use the same rule in guards, loops and templates. Offer an alias fix only where access is legal.
- [ ] At the common constructor owner check common plus selected payload fields before routing any positional or named arguments, including default-only calls and contextual variants. A private common field closes every constructor. A private payload closes only that variant's constructor. Keep tag tests and exhaustiveness. Apply the rule recursively to explicit anonymous construction. Accept already constructed children and completed defaults for public fields.
- [ ] Preserve full graph copying, equality eligibility and comparison, whole-value replacement, existing child permissions and cleanup. Visibility does not confer ownership or change borrowing. Reject private access with a precise label before downstream typing cascades. Avoid suggesting a hidden field or printing private representation details in unrelated errors.

**Exit:** Public data types still construct normally. Test owner success and consumer rejection for each distinct access route, including mutable aliases, renamed captures, a private field with a default, a nested anonymous child, a constant imported twice and an inactive private payload. Prove a public getter and a differently spelled private field can coexist.

### 3. Private implementation types in V1

- [ ] Extend `ast/module_ast/environment/public_surface.rs` to distinguish a source-accessible path from a representation dependency. Carry that distinction through nested anonymous children, payloads, options, collections, maps, applied generics, callbacks and constants. An inaccessible edge permits private dependencies below it. A visited private path must never suppress validation of a second public path to the same type. Check both traversal orders.
- [ ] Inspect `canonical_type_identity.rs`, `public_interface/{type_projection,interface_closure,interface_validation}.rs` and `ast/module_ast/environment/builder/import_projection/`. Reuse the existing stable identity and hidden closure machinery where its semantics match. A private named type shared by two fields needs one identity. Do not mint a fresh anonymous type per field, expose a dependency binding or admit artefact-local generic identities into arbitrary public signatures.
- [ ] Preserve the complete transitive shape and original ownership through both facades, independent imports, multiple re-export hops, folded constants, generated sidecars and specialised generics. Use stable identities with consumer-local remapping. Keep normal public validation of signatures, aliases, trait limits, reachable project context and effect summaries. A private implementation dependency cannot bypass package provenance checks.
- [ ] Prove copy, equality, defaults, borrow summaries, storage layout, lifetime planning and lowering consume the complete type. Invalidate consumers when relevant hidden representation facts change. Private body edits with identical public facts must not change the public API fingerprint.

**Exit:** A published type may contain a private named type and its private descendants behind a private field. Keep direct leaks rejected through public fields, result slots, callbacks, trait members, aliases, public generic arguments and inferred exported constant types. Verify direct and nested positive and negative cases with the same underlying type. A private type must never appear in consumer completion or import candidates.

### 4. Explicit publication and source migration

- [ ] Extend the existing directive and retained header owners in `headers/file_parser.rs`. Parse a nonempty comma-separated list of `Type.method` pairs beneath bare `$export` in a facade. Retain exact spans once. Reuse continuation and attachment rules. No argument list, trailing comma, route, wildcard, method alias, standalone method import or direct annotation on a method implementation. Preserve flat dependency selection grammar.
- [ ] In `headers/public_exports.rs`, keep selections separate from ordinary bindings. Resolve the facade's published nominal name after ordinary exports, then select against the owner's catalogue. Reject missing, unpublished or foreign receivers, fields, unknown methods and duplicates through aliases. A selector adds no discovery or ordering edge. For a missing method mention helper reachability without searching disconnected files.
- [ ] Replace the all-method pass in `ast/module_ast/environment/resolved_public_type_roots.rs`. Start with an empty method set per published local nominal. Canonicalise by receiver origin and selected methods. Compare shared types across paired facades before either publishes. Label both lists or type exports on disagreement. Preserve selected sets on routed exports, renamed bindings, downstream re-exports and factory-only uses.
- [ ] Apply public bounds, contract checks and failure witnesses to the selected methods in each facade. Review `function_signatures.rs`, the callable paths built by `environment/builder.rs` and default synchronisation in `ast/module_ast/finalization/normalize_ast.rs`. Check support-only and shared HIR cases. A private helper can propagate an implicit failure internally. The public caller still closes that path.
- [ ] Reuse `public_interface/receiver_projection.rs`, existing method records and stable callable origins. Keep private reachable bodies executable without adding public methods. Migrate intended public methods and callers together. Do not leave a fallback that publishes every method. Remove obsolete test expectations, diagnostics, file-only ownership comments and redundant scans.

**Exit:** A factory-only consumer can call precisely the selected methods. Selection order and file placement do not affect the interface. Adding or removing a selection invalidates affected importers. Check a paired mismatch even without a consumer. A support-only selected method must reject an invalid public contract even if unused.

### 5. Evidence, generated code and closeout

- [ ] Check `traits/evidence/requirement_matching.rs` and `builtins/casts/conventions.rs`. Reject private field requirements in every trait. Test ordinary field evidence, public getters, private runtime method evidence within the owner, external rejection and a private conversion. Check conversion conflicts on the complete owner set and on each applied type where the conflict becomes concrete. No private fallback for consumers.
- [ ] In `ast/generic_functions/materialisation/`, trace preparation, semantic closure, visibility and replay. Preserve the body author's access and the caller's explicitly selected evidence as distinct facts. Test an exported generic using a private helper and an imported generic receiving private evidence from the owner. A new external demand must still fail after either instance is generated. Check argument labels, guarantees and private result provenance through locals and captures.
- [ ] Start with existing cases under `tests/cases/`: `receiver_value_carried_same_module_sibling_success`, `receiver_value_carried_nonlocal_method_rejected`, `receiver_value_carried_imported_struct_success`, `receiver_facade_authored_method_export_rejected`, `facade_export_private_struct_field_rejected` and `generic_fn_facade_private_receiver_nested_success`. Keep the existing public-field rejection. Separate a disconnected implementation from a reachable cross-file declaration. Add focused Rust tests for private identity, closed summaries, deterministic diagnostics and fingerprints.
- [ ] Verify exact output on supported HTML-JS and HTML-Wasm scenarios. Keep source diagnostics target-independent. Test editor syntax, highlighting, rename, completion and go-to-definition on private fields and method selections. Reconcile examples, progress, code locator and affected audit freshness. Keep implementation status out of the design references.
- [ ] Follow [validation](../../developer-docs/style-guide/validation.mtf). Use focused cases during iteration, `just validate` at integration, affected editor and feature checks and `just validate-full` for the final merge candidate. Compare the receiver scaling baseline if lookup work changes. Rebuild generated docs through the compiler. Retire this plan and its roadmap entry in the completion commit.
