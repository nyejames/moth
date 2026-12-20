# AUD-0231: Syntax qualification — Diagnostics

- State: `closed`
- Kind: `Diagnostics`
- Area: `contract.syntax_qualification` - Phase 14 deferred numeric receivers and catch validation, template diagnostics and Markdown, generic capture, projected allocation and borrow facts, editor grammar, consumer rebuilds and closure evidence.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `93cfe2c5f8` against `ca5acd5799`. `just validate` passed 10,393 Rust and 4,460 project outcomes plus docs. 775 focused tests, 66 outcomes per profile and 12 watcher generations per profile passed. `just clippy-features`, `just boracle` (513), `just test-honesty-audit` (339 advisory, zero hard or integrity findings), `just ci-gate-docs` and editor `npm run validate` with deterministic regeneration passed.

## What was inspected

AUD-0231 · Diagnostics · `contract.syntax_qualification` · `ca5acd5799..93cfe2c5f8`. Reviewed changed expression, collection, catch, signature, template/TIR, generic materialisation, public projection, borrow and editor handoffs, diagnostic schemas/renderers and affected Rust/project fixtures. Applied the Diagnostics checklist, compiler/build/data-layout authorities, style/testing/validation guides, canonical numeric, collection, error and template references, both implementation plans and the integrated qualification ledger. Checked the bug queue, open findings and previous Diagnostics closeout.

## Authorities read

Root rules, audit guide, Diagnostics checklist, recording schema and style guide. Applied the qualification contracts for syntax and Custom Types, the integrated corpus ledger and relevant numeric, catch, template, generic, identity and borrow references. Generated parser C and separately sequenced work excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0231-F01: Avoid suggesting an illegal empty immutable fixed initializer

- State: `closed`
- Kind: `Diagnostics`

- **Priority:** P2. Candidate.
- **Evidence:** `src/compiler_frontend/ast/statements/collections.rs:281–293` selects `ExpectedSequence` for every concrete collection receiver given `[=]`. `src/compiler_frontend/compiler_messages/render/payload.rs:1114–1116` consequently emits `MOTH-TYPE-0002` at the opening bracket: “Expected a sequence, found an empty map `[=]`. Use `[]` for an empty sequence.” No related labels or separate guidance. For `items [4 I32] = [=]`, that replacement is itself prohibited by `ast/statements/declarations.rs:939–955` and the canonical fixed-collections reference, **Empty fixed values**.
- **Witness:** In `tests/cases/fixed_collection_immutable_empty_binding_rejected/input/@entry.moth`, replace `[]` with `[=]` and check through the single-file AST diagnostic API. The new message follows directly from the changed branch. Restoring the suggested spelling is the existing fixture, which requires `MOTH-SYNTAX-0016`, `invalid_collection_type.empty_immutable_fixed_collection`. This is a static trace, not an independently executed reproduction.
- **Counterargument:** `[]` is the correct sequence spelling and is legal for mutable fixed bindings and typed field defaults. Those controls do not make it a valid correction for this immutable declaration. The new tests cover growable parameter receivers only.
- **Root and remedy:** The opposite-kind check discards fixed-capacity and binding context before rendering. Preserve the existing family and span, but distinguish immutable fixed initializers or qualify the suggestion for fixed receivers. Explain that immutable fixed bindings need a nonempty initializer; retain ordinary `[]` guidance where permitted. Do not relax collection legality.
- **Required validation:** Extend the existing empty-literal diagnostic test with immutable and mutable fixed declarations, a fixed field default and growable controls. Assert the primary opener, stable code and valid guidance, and retain the existing immutable-empty refusal.

## Checked and clean

Deferred incompatible catches preserve typed producer labels in evaluation order and distinguish propagation conflicts. Return mismatches retain their receiving context. Imported and projected insert escapes retain consumer and donor identities without affecting semantic equality. Markdown classification leaves authored marker diagnostics to final formatting. Signature repairs retain the offending token. No changed recovery, budget or command-level failure transport was identified. Static review only, relying on supplied validation evidence; no builds or edits. Excluded generated C and separately sequenced work. **Result: findings.**

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `eba1b30d72`. Fixed collection receivers distinguish nonempty immutable initializers from empty mutable bindings and field defaults. Growable and fixed controls check the literal opener.

Independent correction review plus 334 affected Rust tests, 66 project outcomes and 12 watcher generations per profile, `just clippy`, `just source-audit` (zero findings) and `just ci-gate-docs` passed.
