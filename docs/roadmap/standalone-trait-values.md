# When would a standalone trait value earn its cost?

This is deferred research. Keep [whole compositions](../trait-composition-design.md)
independent. A caller can choose a building at runtime and loop over its
components without taking one component out of the loop. Specialising that
loop changes no permissions below.

The long-term candidate freezes concrete configurations at compile time
and lets ordinary runtime code select and organise them. Test each added
permission separately. The initial restrictions are review points.

## Level 1. A named constant

Compare `storage #= Storage(100)` with the proposed
`storage #ACTOR_COMPONENT = Storage(100)`. Both can feed an explicitly
typed composition. The latter could check conformance earlier and expose
only the required members. That alone doesn't establish a need for a new
value type.

Reopen only with a real package API where a concrete constant, a generic
limit or a receiving composition fails to express the intended contract.
For example, show an exported default whose implementation should change
without exposing the concrete type. Check whether that actually requires
Level 3. Record the failing source and diagnostic, the smallest alternative
and what the additional annotation buys the caller. If ordinary code
suffices, stop. No syntax reservation, public wrapper or runtime support.

If justified, settle whether the annotation only checks conformance or
also hides the concrete type. Prove visibility, projection, const eligibility,
fingerprints and re-export behaviour first. A requirement check cannot
silently become an existential value across a package boundary.

## Level 2. Selecting an item

Research `item = components.get(index)!` when a real consumer needs indexed
access. Compare an indexed loop and a bounded call. Keep ordinary bounds
failure distinct from method failure. Prove the selected view's last use,
shared access and the provenance of results on every branch. Test an
attempt to store it indirectly through a generic, callback or returned
field. Quantify the cost of any special escape rules. A local name alone
may be a poor trade if most useful calls require forwarding it.

## Level 3. Passing, storing and returning an item

Use a single default strategy, widget or upgrade effect as a witness.
Compare a parameter, field and return slot with a singleton composition.
A freely transferable value with a hidden concrete type has existential
semantics even if the backend emits a switch. Review this change to
Moth's design scope explicitly.

- Can a selected value satisfy its own trait, an unrestricted generic or a generic requiring
  two arguments of one concrete type? Test `same {This, other This -> Bool}`
  on unrelated selections and `clone_value {This -> This}` before deciding.
- Trace a borrowed result through a field, replacement, return and retained
  capture. Establish copying, equality, cleanup, task transfer and whether
  hidden storage can outlive the owner. Measure specialisation growth and
  the effect of adding a new implementation in a dependency.
- Consider runtime selection, reordering and mutable membership using only
  previously frozen items. Distinguish replacing a slot from mutating its
  contents. Test removal with a live projection. Do not infer permission
  to pack arbitrary runtime configurations or mutate frozen data.

Reopen a level with a representative application, a simpler control, cost
measurements and explicit acceptance and rejection examples. Record the
decision in the owning references before implementation. None of these
questions blocks embedding or implies downcasting, reflection or a new ABI.
