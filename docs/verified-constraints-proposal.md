# Verified constraints with Moth predicates

**Future design proposal. Revisit in late beta.** This proposal schedules
no implementation and reserves no names, paths or syntax.

A programmer could describe what a function should do with an ordinary
Moth function that returns `Bool`. A single directive on the implementation
would point to this predicate in `proofs/`. The compiler would have to prove
that the predicate holds for every input of the declared types.

## A counter that stops at 255

Suppose a counter should stop at the largest `U8` value. In `arithmetic.moth`,
the implementation could use [checked addition](docs/numbers/checked-arithmetic.mtf)
and handle overflow locally.

```moth
$ensures @proofs/capped_sum
capped_add {
    left U8, right U8 -> U8
:
    return left + right catch then 255
}
```

In `proofs/capped_sum.moth`, an ordinary function checks the answer using
wider arithmetic. Its parameters are the original inputs in declaration
order followed by the returned value.

```moth
capped_sum {
    left U8, right U8, actual U8 -> Bool
:
    a U16 = cast left
    b U16 = cast right
    sum U16 = a + b catch { return false }
    if sum > 255 { return actual is 255 }
    return actual is sum
}
```

Widening both operands before adding lets the predicate represent every
sum up to 510. The handler rejects an unexpected failure. The compiler
would check that `capped_sum(left, right, capped_add(left, right))` holds
for all 65,536 pairs.

Changing the implementation to `catch then left` preserves infallibility
and even guarantees that the counter never decreases. It gives the wrong
answer for 32,385 pairs. A useful diagnostic could show that adding 10
to 250 took the recovery path and returned 250, then point to the branch
in the predicate that requires 255.

## Keep specifications separate

For v1, write specifications only as ordinary `.moth` functions under
`proofs/`. Production code would contain just the path reference. Several
implementations could share one predicate without embedding proof scripts,
inline conditions or proof templates in their source.

The example tries one convention for a [source directive](docs/directives/directives.mtf).
Its only operand is a bare, extensionless path. Resolve `@proofs/capped_sum`
from the owning module root to `proofs/capped_sum.moth` and select the
function named `capped_sum`. This lookup would be specific to the directive.
It creates no local binding and leaves ordinary
[dependency paths](docs/packages/dependency-paths.mtf) unchanged.

- Give only the module's direct `proofs/` child this role. Keep normal
  ownership and collision checks. A missing or ambiguous predicate should
  point back to the directive, with no fallback to a package or another
  module's files.
- Track the referenced predicate as a required input to `check` and
  `build`. Changing either function invalidates the affected proof. Keep
  proof sources out of ordinary imports, re-exports and orphan checks.
  Neither the predicate nor the solver becomes part of the executable.
- Match the input and result types exactly and require one `Bool` from the
  predicate. Report a mismatch at both declarations. The predicate cannot
  call the function under verification or assume its guarantee.

## What the directive would require

For the first version, have Moth establish **infallibility, purity,
determinism, termination and absence of suspension** for both functions.
Check these prerequisites automatically. A programmer shouldn't need to
repeat them as annotations. For example, a predicate that reads the
current time could give different answers for the same arguments.

Start with immutable fixed-width integer and Boolean inputs, one result,
local bindings, comparisons, branches, widening casts and checked arithmetic
with local recovery. Straight-line code and branches without calls, loops
or mutation make the first proofs manageable. A body outside this subset
should receive a diagnostic explaining the unsupported operation.

Reuse the existing [constraints](docs/directives/constraints.mtf).
`$infallible` permits a locally recovered error, so verification still has
to cover the handler. It says nothing about termination. Restrict the
first experiment to ordinary arithmetic and leave deliberate modular
arithmetic for a separate decision.

Keep borrow and lifetime validation mandatory. Later, a property such as
preserving a collection's length could use [borrow facts](developer-docs/memory-management/borrow-validation/borrow-validation.mtf)
to exclude conflicting access. The authorised writer would still have to
preserve the length. A verified property cannot make an illegal borrow valid.

## How Moth could check a property

Use validated HIR and established semantic facts to look for an input
that makes the predicate false. Try compiler reasoning first. A
satisfiability modulo theories (SMT) solver could handle the remaining
questions about fixed-width integers and Booleans behind the scenes.
Keep the existing bounded proof policy for `$infallible` unchanged.

For the counter, model the overflow decision and the selected handler as
well as the eight-bit result. Modelling the addition as a wrapping sum
would lose the very behaviour the predicate checks.

- **Proved.** A complete model rules out every counterexample under an
  agreed trust policy. Only then could Moth publish the guarantee.
- **Disproved.** Replay a candidate with Moth semantics before reporting
  the inputs, result and failed condition.
- **Inconclusive.** A partial search, failed replay or exhausted proof
  budget leaves the obligation open. Report what prevented a proof and
  keep the required constraint unsatisfied. Report tool failures separately.

The same semantic inputs should give the same verdict across targets and
build profiles. Use deterministic work limits. Keep optional backend
check elimination independent of source acceptance. Code without verified
constraints should need no solver.

## Questions for late beta

Try the idea in verification tests once built-in testing has settled.
Compare exhaustive execution of the counter with solver queries generated
from HIR. Change the fallback to `left` and `0` to check the diagnostics.
Then try `U32`, where exhaustive enumeration is impractical.

- Can the planned `moth test` runner reuse the same predicates and turn
  counterexamples into regression cases? Distinguish sampled runs,
  exhaustive checks and proofs. A production guarantee requires independent
  verification even if every test passes.
- Does one same-named function per path work well in real modules? Decide
  how to share predicates across packages and ship the sources needed to
  recheck them before extending the lookup rules.
- Which properties justify the cost over simpler compiler checks? Decide
  whether to trust a solver directly or validate proof certificates. Both
  approaches depend on faithful translation of Moth semantics.

## If demand grows

Reusable predicates could grow into a Moth library for mathematical
formalisation. For example, several implementations could share a test
that grouping three capped additions differently gives the same answer.
Proving that law for every natural-number cap would be a separate problem
from checking a particular `U8` implementation.

Consider external proofs only when real use cases exceed what Moth
predicates and automation can express. A later experiment could reuse
Lean and Mathlib for induction and existing lemmas. Moth would still
own the exact statement being proved and check that the evidence applies
to it under permitted assumptions. V1 needs no external proof language,
proof file format or hand-written proof.
