# AUD-0067: Wiring baseline redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `feature.wiring_retirement_baseline` - disposition ownership and separation of old contract-specific paths from surviving owners.
- Coverage: `partial`
- Reviewed: 2026-12
- Baseline: `8733287c0cdcce49cdb9fbe12489db56bcac1426`; 102/102 Wiring target expectations on the live pre-removal compiler.

## What was inspected

The baseline map against contextual declaration and name checks, Stage 3 ordering inputs, retained numeric/generic calls and constructors, AST/HIR visitors, public and stable blueprint facts, JS/Wasm target handling and similarly named unrelated modules and fixtures.

## Authorities and current work

[Redundancy checklist](../../audit-kinds/redundancy.md), [compiler architecture](../../../compiler-design-overview.md), [removal plan](../../plans/remove-wiring.md) and [baseline](../../evidence/wiring-removal-baseline.md).

## Findings

### AUD-0067-F01: Cover declaration ordering, not only visible names

- State: `closed`
- Evidence: `symbol_collection.rs`, `generic_parameters.rs` and `ordering_hints.rs` consume the former name policy. Dropping a reservation alone would still allow `ordering_hints` to omit a genuine type reference.
- Owner and correction: list the checks and the ordering filter before the dependency-edge consumer. Require a positive former spelling as both an ordinary dependency and a generic binder.

### AUD-0067-F02: Cover Route-only retained numeric and generic evidence

- State: `closed`
- Evidence: deleting `RouteConstruct` alone need not remove receiving flags left in ordinary root resumption. `numeric_body_completion.rs` and `generic_nominal_{retention,inference}.rs` still handle future payload fields. Generic-call origin code carries that information independently of stable sidecar publication.
- Owner and correction: map both paths. Remove Route-only evidence while preserving the ordinary deferred dispatch, exact slot mapping and full-payload completion.
- Verification: an independent reviewer traced ordering through Stage 3, confirmed the retained generic/full-payload and slot owners, and found no duplicate proposed owner.

## Checked and clean

Stable public signatures and reusable private blueprints serve distinct identity domains. Ordinary variant lowering shares a JS helper but keeps independent Wasm gates. Facade, URL, slot and borrow provenance routes are unrelated.

## Limitations

Only the named phase evidence and direct handoffs. No implementation or post-removal dead-code proof.
