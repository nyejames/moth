# Structural trait conformance

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Accepted, queued | None | Trusted foreign evidence | Trace an independent consumer through generated code |

Implement [structural matching](../../docs/traits/conformance.mtf), [conversion conflicts](../../docs/traits/conversion-conflicts.mtf) and [cast evidence](../../docs/casts/cast-evidence.mtf) under the [compiler authority](../../compiler-design-overview.md). Start from unified Custom Types, completed receiver surfaces, retained callable heads and the settled guarantee verifier. Confirm those capabilities and the trusted binding summaries on the activation tree. This work owns the static field design, map method cutover and claim removal. Reusable declarations and direct trait inputs follow separately. Keep the [progress matrix](../../docs/progress/@entry.moth) accurate at each boundary.

## The contract

A Custom Type gives a value its identity. A trait lists fields and methods a consumer needs. A generic parameter relates type positions. A callable constraint states a guarantee the compiler must verify.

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
- No implicit conversions, reflection, trait objects, structural assignment, extension methods or inferred requirements. Methods still belong to a named type in its defining file. An ordinary trait adds no method to a type. Builtins participate through their public operations.
- Validate the generic body against its declared limit even when unused. The body can rely only on the members and guarantees its limit declares. Alpha accepts a limit that omits a needed guarantee when every selected method happens to provide it. Reject that body here. Proof that a concrete method keeps its guarantee stays a separate check. First infer an argument by ordinary rules, then check eligibility and its limit. Never select a type by searching for implementations.
- Match the fully applied type. For example, a `get` method returning the parameter of `Box of Item` can satisfy `get {This -> String}` on `Box of String` but not `Box of I32`. A symbolic `Box of Item` cannot promise that result for unrestricted `Item`. Substitute through the existing nominal owner. No specialised method declarations or constructor-wide fallback.
- Keep closed numeric families separate. A method name cannot grant arithmetic. Preserve ordinary builtin conversion policy and existing generic argument eligibility, including the hidden anonymous argument restriction.

## Why overlaps are legal

Reject user-defined incompatibilities. Only a compiler-owned contract with a defined conflict and a specific diagnostic may impose exclusivity. V1 has just the core conversion pairs. Matching a trait depends only on its requirements and the type. Two libraries can independently request `read` and `write` from the same type. No operation needs to choose between those proofs. Adding a third library must not invalidate either call.

A symmetric prohibition based on matching both shapes would change the meaning of existing limits. A stronger limit containing both sets of requirements could stop implying a weaker one. A prohibition checked only when both proofs are requested would make validity depend on unrelated uses. Avoid both rules. Use distinct nominal member types for meanings such as units. Keep cast conflicts local to the one source/target conversion that needs a unique operation. No public negative bounds or whole-program search.

## Work in order

Follow `AGENTS.md`, the [validation guide](../../developer-docs/style-guide/validation.mtf) and the [testing guide](../../developer-docs/style-guide/testing.mtf). Refresh paths under `src/compiler_frontend/` on activation. Keep intermediate work on one integration branch. Cut over the old and new behaviour together without a user switch or second conformance model.

### 1. Trace the existing contract before replacing it

- [ ] Follow `trait_bound_generic_matching_method_without_conformance_rejected` from `headers/header_dispatch.rs` through `traits/evidence/validation.rs`, `ast/generic_bounds.rs` and the generated request. Turn this into an observable success. Keep an exact near miss that fails at use.
- [ ] Extend `generic_bound_value_carried_unnamed_trait_success` to three modules. A exports a factory and its type, B exports a trait and generic function and C imports just the factory and function. A and B cannot import one another. Repeat through a re-export and separate package with colliding local IDs. Verify both runtime output and the selected method origin.
- [ ] Inventory claim, incompatibility, marker, builtin and visibility tests, including config, diagnostics, dormant source, editor samples and benchmarks. Record each assertion's retained owner or intentional replacement under `tmp/`. Capture baseline results and matching workload sizes before editing.
- [ ] Keep the existing unrestricted generic introducer until reusable declarations arrive. Remove the marker interpretation of empty declaration braces here. Reserve their new use for that cutover. Do not reserve `ANY` or publish an empty named contract.
- [ ] In `headers/trait_headers.rs`, `traits/syntax.rs` and `traits/definitions.rs` retain an ordered list of fields and methods in one member namespace. Pick the member grammar from retained structure, then validate casing. A braced member head denotes a method and must start with a receiver after any constraints. A field names a concrete type. Reject a callback-shaped field, direct or nested `This` in a field and malformed heads without falling back to another interpretation. Reject duplicate names across kinds, field defaults, field access markers and method constraints on fields. Preserve trait-wide guarantees for methods only. Require a method if such guarantees appear.
- [ ] Generalise the existing selected requirement mapping to carry a source callable, public builtin operation or common field. Reuse existing operation identities and canonical type projections. A builtin cast proof stays distinct from an ordinary method. No synthetic wrapper method, second member catalogue or generic runtime witness.

### 2. Match exactly at the point of demand

- [ ] Move the comparison in `traits/evidence/requirement_matching.rs` away from `ConformanceTarget` and the claim's source file. Start with `ast/receiver_methods.rs` and the existing value-carried lookup. Select by receiver identity and member name. Require an eligible runtime method. A private method installed solely for generated code (`value_carried == false`) must never satisfy a new caller's demand. Preserve legitimate private calls captured by their own declaring context.
- [ ] Normalise direct `This` against the checked receiver on both sides. Compare receiver and argument access, exact canonical types, ordered successes, final error and whole Never contract. Keep parameter names out of matching. Preserve nested callback compatibility, retention and default invocation rules. Never satisfy a method with a callback field or const method.
- [ ] Preserve Alpha multiple positive bounds and existing ambiguous-call diagnostics at this checkpoint. Validate each supplied bound independently. Require one supplied limit to imply a forwarded demand. Avoid inventing a combined trait. Remove multiple-bound handling with reusable declarations.
- [ ] Use one semantic check for `ast/generic_bounds.rs`, `ast/generic_functions/calls.rs` and `ast/field_access/receiver_calls/generic_bound_methods.rs`. A concrete success selects the exact member for every requirement. A symbolic success proves implication and carries the correspondence until substitution. Nominal type applications must check their bounds even without method calls.
- [ ] For forwarding, look up each demanded member in the supplied limit. A superset with compatible member kinds, types and guarantees suffices. Compare signatures with one shared symbolic self. Require at least the demanded execution guarantees, respecting the opposite direction for callback input obligations. Never rely on a stronger guarantee seen only in a concrete implementation. Do not merge equal-shaped trait identities or build an inheritance graph.
- [ ] Check named calls after forwarding between equivalent method shapes with different input names. Retain the requirement selected at the body call, including for imported generated code. Never rebind a named argument against the final receiver.
- [ ] Treat a core conversion as its own obligation when forwarding. A user limit listing `to_string` alone cannot promise infallible conversion. A builtin pair table entry alone cannot provide a callable receiver method to a user trait. Test both directions, including generic forwarding to the same core limit. Never manufacture a callable from an intrinsic cast. Reject an ordinary method call justified only by a core cast limit during template checking, even when every current caller supplies a user type. Suggest `cast` with a concrete receiving type.
- [ ] Use the existing [constraint rules](../../constraint-and-structured-comments-design.md) for trait-wide and local obligations. Separate matching a signature from discharging its guarantees. Schedule proof against the selected callable and settled summaries before publishing executable success. Missing proof cannot establish a guarantee. Keep validation of inactive syntax separate from active generated requests.
- [ ] Report the argument or applied type, the failed requirement and the incompatible declaration if present. Choose the first mismatch in requirement order. Retain typed reasons and related spans through imports. Cache facts only within their semantic context. Wait for incomplete member surfaces through the existing dependency owner. An in-progress pair proves nothing. Reject unresolved cycles deterministically at the originating demand and never cache a transient miss. Never reuse a previous use site's diagnostic.

### 3. Resolve common fields as ordinary places

- [ ] Resolve each field name against the completed common fields of the canonical receiver after substitution. Compare exact canonical types through aliases. Extra fields and ordinary storage defaults do not affect the proof. Reject a method, computed property or payload in place of a field, even if every variant repeats that payload name. A field cannot be satisfied by a hidden implementation detail.
- [ ] In `ast/field_access/field_member.rs` admit only promised projections for symbolic parameters. Resolve the concrete field before HIR through the same path as direct source access. Preserve actual storage, access and returned aliases. A shared receiver allows reading. A mutable receiver permits ordinary legal writes. No implicit getters, temporary copies, independent permissions or assumed offsets.
- [ ] Test stronger-to-weaker forwarding through a field-only limit and a mixed method/field limit. Check an unused generic body with an unpromised access. Contrast `Box of String` and `Box of I32` for a required `value String` and test variant-wide common fields.
- [ ] Across a package boundary, write through a mutable parameter and observe the caller's value. Reject a shared write and replacement while a returned view is live. Check disjoint siblings and aliased children separately. Compare with direct access. No trait-specific borrow rules.

### 4. Admit public builtin methods and standardise length

- [ ] Trace `ast/field_access/{collection_builtin,map_builtin,builtin_call_args,retained_postfix}.rs` and `builtins/{mod,maps}.rs`. Share the concrete receiver's public operation contract with the matcher. Derive element, key, access, success and error types using the existing owners. Never infer the receiver from a matching method. Preserve ordinary eligibility and target gates.
- [ ] For direct and deferred map calls, make `MapBuiltinOp::Length` a zero-argument shared method returning `I32`. Remove `is_property`, `MapLengthIsProperty` and its stale renderer/reason entries. Reject bare `scores.length` with a correction. Do not rewrite actual Custom Type fields called `length`. Update fixtures, generators, benchmarks, examples, map and collection guides, cheatsheet, highlighter and diagnostics together. Preserve value, arity, assignment and const eligibility checks.
- [ ] Replace `hashmap_length_method_rejected` with a real success and a bare-property rejection. Retain `hashmap_length_assignment_rejected` coverage. Verify `length {This -> I32}` for a map, fixed buffer, growable collection, String and custom method, including a nested deferred call. A common field `length I32` meets only a field requirement.
- [ ] Bind named arguments against the requirement's parameter names. Reject unknown, duplicate or missing required slots there. Preserve source evaluation order and pass the resulting values by slot to the chosen implementation. Test a method using different parameter names and a builtin with a reordered, effectful `set` call. Direct builtin calls remain positional-only. Implementation-only defaults never relax a requirement.
- [ ] Compare `push {~This, value I32}` on `[I32]` with `push {~This, value I32 -> Error!}` on `[8 I32]`. Reject each cross-match, a wrong width and a shared receiver. Reuse existing failure paths. Do not synthesise error adapters.
- [ ] Reuse concrete operation lowering and provenance. A live `get` result must block conflicting writes. Distinguish builtin `clear` from a user method that retains every element. Never grant automatic release, retention, optimisation or custom iteration semantics by spelling. Keep operations such as `AppendProven` inaccessible and out of matching. If an operation is still undelivered, track that capability separately. Verify direct and generic calls have the same restrictions.
- [ ] Run the imported generic probes for each member kind. Record the remaining failures for phase 6. Require all of them to pass at the publication checkpoint.

### 5. Make casts a checked convention

- [ ] Keep the core target catalogue and builtin pair table in `builtins/casts/`. For named source types, exact runtime `to_string {This -> String}` or `try_to_string {This -> String, Error!}` shapes establish the corresponding conversion automatically. Apply the same rule to each supported target. Only an explicit `cast` requests conversion. No automatic formatting, target inference from methods, extra targets or changed `Byte` and decimal restrictions.
- [ ] Use the same matcher for a core trait bound and `select_cast_evidence` in `builtins/casts/resolution.rs`. Remove the registered-claim and constructor retries. Validate both possible shapes for one pair. If both match, diagnose both methods without preferring one, even if no cast runs. Different targets are independent. An overload-like near miss is just an ordinary method.
- [ ] For concrete declarations check the conflict when methods are complete. For parameter-dependent results check again on each established application. Index only candidate conversion names through the existing catalogue. Avoid scanning all traits per type.
- [ ] Replace the claim scan in `collect_infallible_cast_evidence` in `ast/module_ast/finalization/finalizer.rs`. Feed selected conversion contracts into `hir/failure_facts.rs` and the existing failure convergence. An escaping inferred failure invalidates an infallible conversion. Do not silently choose a fallible alternative. Preserve typed error mapping, exact target restrictions, propagation and ordinary const eligibility.
- [ ] Exercise `cast_generic_imported_user_evidence_success`, multiple targets, alias-equivalent targets, a wrong error type, mutable/const lookalikes, a pair that conflicts only after substitution and a dormant concrete conflict. Confirm generic and direct casts select the same conversion.

| Time | Required checks |
|---|---|
| Declaration | Validate every generic body against its limits. Reject a concrete or unconditional generic signature conflict even without a call. Validate concrete non-generic conversion effects through normal failure convergence. |
| Type application | After exact substitution, reject a newly conflicting pair even if no method runs. Check a type annotation, alias, hidden nested application and imported application. Do not enumerate possible arguments. |
| Executable materialisation | Discharge the actual generic method's failure obligations before relying on its guarantee or publishing a successful consumer. Do not generate dormant methods just because their enclosing type exists. |

For example, take `Box of Item` with `to_string` returning `Item` and `try_to_string` returning `String, Error!`. The signatures conflict for `Box of String` only, including its transparent aliases. Test both outcomes and verify an unused, conflict-free application generates no executable conversion. An invalid body still fails ordinary template validation. Include an inferred failure discovered after a nested call. Never use absence of a materialised body as evidence.

#### Required diagnostics for builtin contracts

In `traits/environment.rs` remove both symmetric incompatibility stores and their public projection. Key the exclusion by the existing cast target and opposite fallibility, never by trait text. Trace `compiler_messages/diagnostics/families/generics_traits_api.rs`, the cast reason family, renderers and `module_compilation/generated/convergence.rs`. Retain typed reasons and stable diagnostic codes through freezing, terse rendering and imported instantiation. Do not reassign retired code meanings. No generic "incompatible traits" message or suggestion to add a claim.

| Situation | Primary diagnosis and related evidence | Actionable help |
|---|---|---|
| Both exact shapes at declaration | "Label has two conversions to String". Point to the later method in source order. Label `to_string` as always returning `String` and `try_to_string` as returning `String, Error!`. | Explain that `cast` needs one failure contract. Keep the fallible method if conversion can fail. Remove or rename the other method. |
| Conflict exposed by substitution | "Box of String has two conversions to String". Point to the application that fixes `Item` to `String`. Show both substituted signatures with their original method sites, including across imports. | Explain which substitution created the clash. Suggest changing one method on the defining type or using a non-conflicting application. |
| Missing or near match when conversion is required | Name the source, target and requested operation. For example, "Label.try_to_string returns ParseError! but conversion to String requires Error!". Label the actual signature and the exact expected shared runtime form. | Suggest mapping the error, correcting access or supplying the missing operation as applicable. A demand for one specific core trait cannot use the opposite shape. |
| Escaping failure in an infallible method | "Label.to_string can fail, but conversion to String must always succeed". Label the operation or call that propagates failure and the conversion signature. | Handle the failure locally or replace the method with `try_to_string` returning `String, Error!`. |
| Unsupported target or builtin pair | Name the unsupported source and target. Distinguish builtin-only targets from unavailable target adapters. | Never suggest an impossible method or use an adapter error to reject a legal source pair. |

- [ ] Keep each builtin restriction beside the operation that owns it. Adding another requires a typed reason, cause-specific wording, source labels, a repair and positive and negative tests. Never restore a generic exclusion graph. Keep an unsatisfied `must NOT_FAIL` separate from a conversion conflict. Cite the required guarantee, actual failing call and escape or trap path.
- [ ] Exercise the same conflict reason from a cast and a core limit. Assert exact source and target, both labels, remedies and deterministic primary site for reversed declarations, aliases, an inferred application, a re-export and a dormant conflict. Freeze diagnostics after provider state is released. Avoid a cascade of missing-bound errors for the same invalid application. Distinct targets and two unrelated user shapes remain valid controls.
- [ ] Reject `READABLE must not WRITABLE` at the removed syntax with "User traits can overlap. Remove this exclusion." For `Label must DISPLAY_TEXT` explain that members are checked automatically. Never route these through execution constraint errors. Keep `must NOT_FAIL` on a method head and statement valid.

### 6. Keep evidence across independent compilation

The current public projection joins claims to receiver origins. Imported projections recreate those rows. Generated requests currently retain a canonical target/trait pair and expect to recover a registered row later. A new consumer trait invalidates that assumption.

- [ ] In `public_interface/{model,trait_projection,evidence_projection}.rs` and `ast/module_ast/environment/builder/import_projection/traits.rs`, keep canonical requirements, common field identities, public method surfaces, callable origins and summaries. Drop provider lists of authored claims and incompatibilities. Check that importing a generic signature brings its required trait surface even without binding the trait name. Preserve private-trait leak checks on exported signatures.
- [ ] Reuse the evidence mapping of requirement to selected member. Have the requesting AST own matches for demanded pairs. Use the full applied type plus canonical trait identity in `canonical_type_identity.rs`. Same-shaped traits may share a member but retain distinct requirement origins. Use existing local IDs only within one environment. Avoid a global type-by-trait product.
- [ ] Trace `BoundEvidenceSelection` through `ast/generic_functions/instances.rs` and `module_compilation/generated/requests.rs`. Freeze the selected mappings with the requester's retained materialisation facts before releasing AST storage. Keep canonical pairs in the instance key. Retain the stable member selection in the owned context. For a method keep the callable origin and receiver arguments. For a field use the canonical owner and member identity, never a donor index. For a builtin use the public operation and concrete receiver without inventing a source path. Do not copy entire method catalogues into every request.
- [ ] Change `install_generated_request_evidence` in `ast/generic_functions/materialisation/sidecar_build.rs` to install those facts into the generated domain. Its current missing-row check accepts only registered or builtin evidence. Update `discover_generated_requester_bound_evidence`, `push_generated_template_bound_evidence` and `semantic_closure.rs` together. Nested forwarding to a private weaker trait in B must project the selected subset using B's retained correspondence, even if C cannot name that trait. Install selected methods by stable origin without exposing them to unrelated name lookup. Dispatch field and builtin selections to their own concrete owners. Reorder fields and imports and verify projection by identity, including a formerly valid field that changes type.
- [ ] Preserve immutable providers, transaction-local deduplication, recursion checks and atomic rollback. A missing required source member is a diagnostic. A lost validated origin during rebasing is an internal failure under the existing failure policy. Never retry a failed proof by searching the generated module's imports.
- [ ] For a generated consumer that needs a guarantee on a generic method, follow the existing active dependency and convergence path. If no method body would otherwise be emitted, validate its summary in the checking transaction and retain only the required proof. Never link unused code for a proof. An inactive branch checks signatures and limits but emits no request or effect. Test an unused method on a demanded constrained limit separately from an unused type application.
- [ ] Reuse interface and implementation fingerprints. Change a requirement, selected signature, access, guarantee or applicable receiver surface and verify dependent revalidation. Change only a method body and verify executable invalidation plus any changed published summaries. Reordering imports, aliases or local IDs must not select another method. HIR receives concrete calls, operations and projections with ordinary provenance. Build and backends gain no matcher.

### 7. Remove old paths and migrate callers

- [ ] Delete standalone claim and incompatibility headers, target resolution, duplicate-claim checks, marker semantics and unused diagnostics, storage and projections. Search `TraitConformance`, `TraitIncompatibility`, `canonical_for`, `PublicEvidenceRecord` and `trait_bounds`. Keep ordinary trait name resolution, builtin cast facts and necessary generated mappings. No compatibility parser.
- [ ] Check stronger-to-weaker forwarding, the reverse failure in an unused template, same-shaped unrelated traits, changed receiver access, callback guarantees, multiple results and Never cycles across modules. Extend `never_generic_trait_dispatch_cross_module_cycle_rejected` and `generic_bounded_body_private_trait_retained_for_body_success`. Check debug/release parity, failed publication followed by retry and the same use through two re-export paths.
- [ ] Keep one static field implementation and test owner here. A separate composition or embedding proposal must consume these projections. Standalone trait values, runtime composition and reflection remain outside V1.
- [ ] Check that two independent consumers of the same type succeed with overlapping requirements regardless of ordering or import aliases. A newly matching ordinary method cannot invalidate an existing match. Retain failure tests for competing core conversions and retired user incompatibility syntax.

### 8. Qualify and document V1

- [ ] Count demanded pairs and member probes for many unused traits, repeated calls, many specialisations and nested forwarding. Measure retained request size and compare matched workloads. Avoid eager cross-products and repeated full-catalogue scans. Run focused tests per slice and `just validate` at integration. Apply the current feature and final validation gates before merge.
- [ ] Verify the language pages, compiler ownership, constraints, formatter, examples and editor samples against the cutover. Build the docs and check links. Update progress with verified support and remaining exclusions. Keep direct inputs and reusable declarations marked undelivered. Review audit freshness and retire this plan and its roadmap entry together.
- [ ] Finish with the Slice review of the actual integrated diff, named owners, removed paths, retained proofs and validation evidence.
