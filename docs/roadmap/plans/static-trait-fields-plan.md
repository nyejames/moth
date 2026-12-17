# Static trait field requirements

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Queued | None | Unified Custom Types, completed const publication and reusable generic limits | Trace one imported generic field read |

Implement [field requirements](../../trait-composition-design.md#field-requirements)
in isolation. The result should let a package write one function over
positioned objects without per-type getter methods. Keep ordinary trait
names invalid in value positions, including `[TRAIT]` at this checkpoint.

## 1. Retain and resolve requirements

- [ ] Follow the active declaration parser into `src/compiler_frontend/traits/syntax.rs`,
  `definitions.rs` and the environment. Retain a field or method in one
  ordered requirement list with the existing identity and span. Reuse type
  parsing and visibility, including qualified names. Avoid a second member
  lookup table or synthetic methods. Keep marker traits and method-only
  declarations working.
- [ ] Reject duplicate names across both kinds, field defaults, field
  access markers and method-only constraints on fields. Keep trait-wide
  callable constraints on methods. Diagnose private type leaks at the
  declaration. Preserve the exact existing rules for `This` in methods.

## 2. Prove conformance and publish once

- [ ] Extend `traits/evidence/requirement_matching.rs` and validation to
  resolve a common field by name and exact canonical type. Use the existing
  conformance owner. No matching by shape, conditional conformance or
  field offset. Check aligned constructors symbolically. A field whose
  type matches for only one substitution cannot prove the declaration.
- [ ] Carry stable requirement and field identities through
  `public_interface/model.rs`, rebasing and generated instances. Invalidate
  dependent evidence for changed requirements or implementations. Test an
  imported alias, re-export, field reorder and a missing or wrong type with
  both sites labelled. Refuse a payload-only field and a same-shaped
  non-conforming type.

## 3. Reuse ordinary places

- [ ] In `ast/field_access/field_member.rs` and generic validation, admit
  only promised fields. Validate an unused generic body. Resolve concrete
  projections before HIR and reuse ordinary access, lifetime and target
  checks. No getter call, detached temporary or trait-specific borrow rules.
- [ ] Compare concrete and generic operations on the same data. A writable
  parameter updates the caller. Shared writes fail. A returned field blocks
  overlapping replacement until last use. Distinct names cannot hide a
  shared child. Contrast an actually disjoint sibling. Verify these across
  a package boundary and preserve existing target limitations.

## 4. Close

- [ ] Extend the existing trait and generic cases in `tests/cases/` with
  observable output and precise failures. Use local tests for projection
  invariants. Compare check and build, review the changed owners and run
  the applicable [validation gates](../../developer-docs/style-guide/validation.mtf).
- [ ] Update the trait, generics, compiler and access references, examples,
  cheatsheet, tooling and progress matrix. Reconcile method-only statements
  in design documents. Remove superseded machinery and this plan with its
  roadmap entry. No runtime composition prerequisite.
