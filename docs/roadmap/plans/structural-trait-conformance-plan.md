# Structural trait conformance

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Design draft | None | Design review, unified Custom Types, callable guarantees and trusted foreign evidence | Resolve the review questions and trace one independent consumer |

This draft changes the future language. Keep the active syntax migration on its existing grammar. Before activation, approve the design, reconcile the [trait references](../../docs/traits/conformance.mtf), [cast evidence](../../docs/casts/cast-evidence.mtf), [generic limits](../../docs/generics/generic-limits.mtf), design scope and [compiler authority](../../compiler-design-overview.md). Record support only when delivered.

## The contract

A Custom Type gives a value its identity. A trait lists operations a consumer needs. A generic parameter relates type positions. A callable constraint states a guarantee the compiler must verify.

For example, a package that prints labels can define a contract without asking the author of each printable type to import that package. This example uses the final parameter shorthand. The first migration can exercise the same behaviour with the existing generic introducer.

```moth
DISPLAY_TEXT = {
    display {This -> String},
}

render {
    item DISPLAY_TEXT -> String
:
    return item.display()
}
```

A separate package supplies its type and ordinary method.

```moth
Label = (text String)

display {
    this Label -> String
:
    return this.text
}
```

The application can call `render(Label("Moth"))`. The type provider needs no dependency on the consumer. Removing the method breaks this use. The declaration of `Label` remains valid. Distinct Custom Types with identical members still have different identities. Use distinct nominal types for world and screen positions when units matter. A transparent alias cannot provide that distinction.

- Keep named, nonempty static requirements. Remove positive claims, user `must not` relationships and empty marker traits. Do not introduce `must TRAIT` inside Custom Types. Keep callable, trait-wide and statement execution constraints and their diagnostics.
- No implicit conversions, reflection, trait objects, structural assignment, extension methods or inferred requirements. Methods still belong to a named type in its defining file. An ordinary trait adds no method to a type.
- Validate the generic body against its declared limit even when unused. First infer an argument by ordinary rules, then check eligibility and its limit. Never select a type by searching for implementations.
- Match the fully applied type. For example, a `get` method returning the parameter of `Box of Item` can satisfy `get {This -> String}` on `Box of String` but not `Box of I32`. A symbolic `Box of Item` cannot promise that result for unrestricted `Item`. Substitute through the existing nominal owner. No specialised method declarations or constructor-wide fallback.
- Keep closed numeric families separate. A method name cannot grant arithmetic. Preserve ordinary builtin conversion policy and existing generic argument eligibility, including the hidden anonymous argument restriction.

## Work in order

Follow `AGENTS.md`, the [validation guide](../../developer-docs/style-guide/validation.mtf) and the [testing guide](../../developer-docs/style-guide/testing.mtf). Refresh paths under `src/compiler_frontend/` on activation. Keep intermediate work on one integration branch. Cut over the old and new behaviour together without a user switch or second conformance model.

### 1. Trace the existing contract before replacing it

- [ ] Follow `trait_bound_generic_matching_method_without_conformance_rejected` from `headers/header_dispatch.rs` through `traits/evidence/validation.rs`, `ast/generic_bounds.rs` and the generated request. Turn this into an observable success. Keep an exact near miss that fails at use.
- [ ] Extend `generic_bound_value_carried_unnamed_trait_success` to three modules. A exports a factory and its type, B exports a trait and generic function and C imports just the factory and function. A and B cannot import one another. Repeat through a re-export and separate package with colliding local IDs. Verify both runtime output and the selected method origin.
- [ ] Inventory claim, incompatibility, marker, builtin and visibility tests, including config, diagnostics, dormant source, editor samples and benchmarks. Record each assertion's retained owner or intentional replacement under `tmp/`. Capture baseline results and matching workload sizes before editing.
- [ ] Keep the existing unrestricted generic introducer until reusable declarations arrive. Remove the marker interpretation of empty declaration braces here. Reserve their new use for that cutover. Do not introduce the planned builtin `ANY` or publish an empty named contract.

### 2. Match exactly at the point of demand

- [ ] Move the comparison in `traits/evidence/requirement_matching.rs` away from `ConformanceTarget` and the claim's source file. Start with `ast/receiver_methods.rs` and the existing value-carried lookup. Select by receiver identity and member name. Require an eligible runtime method. A private method installed solely for generated code (`value_carried == false`) must never satisfy a new caller's demand. Preserve legitimate private calls captured by their own declaring context.
- [ ] Normalise direct `This` against the checked receiver on both sides. Compare receiver and argument access, exact canonical types, ordered successes, final error and whole Never contract. Keep parameter names out of matching. Preserve nested callback compatibility, retention and default invocation rules. Never satisfy a method with a callback field or const method.
- [ ] Use one semantic check for `ast/generic_bounds.rs`, `ast/generic_functions/calls.rs` and `ast/field_access/receiver_calls/generic_bound_methods.rs`. A concrete success selects a method for every requirement. A symbolic success proves implication and carries the correspondence until substitution. Nominal type applications must check their bounds even without method calls.
- [ ] For forwarding, look up each demanded member in the supplied limit. A superset suffices. Compare signatures with one shared symbolic self. Require at least the demanded execution guarantees, respecting the opposite direction for callback input obligations. Never rely on a stronger guarantee seen only in a concrete implementation. Do not merge equal-shaped trait identities or build an inheritance graph.
- [ ] Use the existing [constraint rules](../../constraint-and-structured-comments-design.md) for trait-wide and local obligations. Separate matching a signature from discharging its guarantees. Schedule proof against the selected callable and settled summaries before publishing executable success. Missing proof cannot establish a guarantee. Keep validation of inactive syntax separate from active generated requests.
- [ ] Report the argument or applied type, the failed requirement and the incompatible declaration if present. Choose the first mismatch in requirement order. Retain typed reasons and related spans through imports. Cache facts only within their semantic context. Never reuse a previous use site's diagnostic.

### 3. Keep evidence across independent compilation

The current public projection joins claims to receiver origins. Imported projections recreate those rows. Generated requests currently retain a canonical target/trait pair and expect to recover a registered row later. A new consumer trait invalidates that assumption.

- [ ] In `public_interface/{model,trait_projection,evidence_projection}.rs` and `ast/module_ast/environment/builder/import_projection/traits.rs`, keep canonical requirements, public method surfaces, callable origins and summaries. Drop provider lists of authored claims and incompatibilities. Check that importing a generic signature brings its required trait surface even without binding the trait name. Preserve private-trait leak checks on exported signatures.
- [ ] Reuse the evidence mapping of requirement to method. Have the requesting AST own matches for demanded pairs. Use the full applied type plus canonical trait identity in `canonical_type_identity.rs`. Same-shaped traits may share a method but retain distinct requirement origins. Use existing local IDs only within one environment. Avoid a global type-by-trait product.
- [ ] Trace `BoundEvidenceSelection` through `ast/generic_functions/instances.rs` and `module_compilation/generated/requests.rs`. Freeze the selected mappings with the requester's retained materialisation facts before releasing AST storage. Keep canonical pairs in the instance key. Keep the stable requirement-to-callable mapping in its owned context, with the selected generic receiver arguments. Do not copy entire method catalogues into every request.
- [ ] Change `install_generated_request_evidence` in `ast/generic_functions/materialisation/sidecar_build.rs` to install those facts into the generated domain. Its current missing-row check accepts only registered or builtin evidence. Update `discover_generated_requester_bound_evidence`, `push_generated_template_bound_evidence` and `semantic_closure.rs` together. Nested forwarding to a private weaker trait in B must project the selected subset using B's retained correspondence, even if C cannot name that trait. Install the method by stable origin without exposing it to unrelated name lookup.
- [ ] Preserve immutable providers, transaction-local deduplication, recursion checks and atomic rollback. A missing required source member is a diagnostic. A lost validated origin during rebasing is an internal failure under the existing failure policy. Never retry a failed proof by searching the generated module's imports.
- [ ] Reuse interface and implementation fingerprints. Change a requirement, selected signature, access, guarantee or applicable receiver surface and verify dependent revalidation. Change only a method body and verify executable invalidation plus any changed published summaries. Reordering imports, aliases or local IDs must not select another method. HIR receives concrete calls and ordinary provenance. Build and backends gain no matcher.

### 4. Make casts a checked convention

- [ ] Keep the core target catalogue and builtin pair table in `builtins/casts/`. For named source types, exact runtime `to_string {This -> String}` or `try_to_string {This -> String, Error!}` shapes establish the corresponding conversion automatically. Apply the same rule to each supported target. Only an explicit `cast` requests conversion. No automatic formatting, target inference from methods, extra targets or changed `Byte` and decimal restrictions.
- [ ] Use the same matcher for a core trait bound and `select_cast_evidence` in `builtins/casts/resolution.rs`. Remove the registered-claim and constructor retries. Validate both possible shapes for one pair. If both match, diagnose both methods without preferring one, even if no cast runs. Different targets are independent. An overload-like near miss is just an ordinary method.
- [ ] For concrete declarations check the conflict when methods are complete. For parameter-dependent results check again on each established application. Index only candidate conversion names through the existing catalogue. Avoid scanning all traits per type.
- [ ] Replace the claim scan in `collect_infallible_cast_evidence` in `ast/module_ast/finalization/finalizer.rs`. Feed selected conversion contracts into `hir/failure_facts.rs` and the existing failure convergence. An escaping inferred failure invalidates an infallible conversion. Do not silently choose a fallible alternative. Preserve typed error mapping, exact target restrictions, propagation and ordinary const eligibility.
- [ ] Exercise `cast_generic_imported_user_evidence_success`, multiple targets, alias-equivalent targets, a wrong error type, mutable/const lookalikes, a pair that conflicts only after substitution and a dormant concrete conflict. Confirm generic and direct casts select the same conversion.

### 5. Remove old paths and prove the cutover

- [ ] Delete standalone claim and incompatibility headers, target resolution, duplicate-claim checks, marker semantics and unused diagnostics, storage and projections. Search `TraitConformance`, `TraitIncompatibility`, `canonical_for`, `PublicEvidenceRecord` and `trait_bounds`. Keep ordinary trait name resolution, builtin cast facts and necessary generated mappings. No compatibility parser.
- [ ] Check stronger-to-weaker forwarding, the reverse failure in an unused template, same-shaped unrelated traits, changed receiver access, callback guarantees, multiple results and Never cycles across modules. Extend `never_generic_trait_dispatch_cross_module_cycle_rejected` and `generic_bounded_body_private_trait_retained_for_body_success`. Check debug/release parity, failed publication followed by retry and the same use through two re-export paths.
- [ ] Count demanded pairs and member probes for many unused traits, repeated calls, many specialisations and nested forwarding. Measure retained request size and compare matched workloads. Avoid eager cross-products and repeated full-catalogue scans. Run focused tests per slice and `just validate` at integration. Apply the current feature and final validation gates before merge.
- [ ] Update the canonical pages listed above, compiler ownership, cheatsheet, examples, formatter, tooling, progress and relevant audit freshness at delivery. Teach the distinction between domain identity and capabilities with two nominal position types. Retire this plan and its roadmap entry together.
- [ ] Finish with the Slice review of the actual integrated diff, named owners, removed paths, retained proofs and validation evidence.

## Questions to settle before approval

1. Should builtin collection operations count as ordinary structural methods? Start with value-carried named receiver methods and the existing builtin cast table. Builtin operations can have different access, failure and lowering contracts. Require an exact published callable contract before widening this.
2. For unused generic conversion methods, when does the compiler owe a body proof? Check unconditional signature conflicts at declaration, conditional conflicts at application and executable effects at materialisation. Test an applied but never called conversion against the constraint rules before committing to that boundary.
3. Keep field requirements a separate extension? Recommended. If approved, match only exact common fields after substitution. Preserve ordinary projected places, defaults, aliasing and access. Reject payload-only fields. Reconcile any pending explicit-conformance field or composition proposal before activation. No heterogeneous trait values in this work.
