# Verified constraints with Moth predicates

**Pending design. Reopen in late beta after built-in testing.** This is a
research proposal, not an accepted language contract or an implementation
plan. It reserves no additional names, directories or syntax. It supersedes
the starting point in [PR #62](https://github.com/nyejames/moth/pull/62)
and develops the future-proof direction in the
[constraint contract design](constraint-and-structured-comments-design.md).

## Named constraints

A programmer could describe what a function should do with a named,
ordinary Moth predicate that returns `Bool`. Moth would establish that the
property holds for every input of the declared types and the corresponding
result. Users write specifications, while the compiler owns their proof.

Explore a separate declaration category with an ALL_CAPS name and a
function-shaped implementation:

```moth
-- math_proofs/@mod.moth
$export
MAXIMUM = {
    left I32, right I32, actual I32 -> Bool
:
    return actual >= left and actual >= right
        and (actual is left or actual is right)
}
```

A consumer selects the contract from the package or module and names it
in a callable head:

```moth
@math_proofs MAXIMUM

maximum {
    must MAXIMUM,
    left I32, right I32 -> I32
:
    if left > right {
        return left
    }
    return right
}
```

The predicate describes the result without prescribing its implementation.
The specification's parameters correspond to the function's inputs in
declaration order, followed by its result. Start by matching those types
exactly and requiring a single Bool from the predicate.

This declaration form is the starting point for the later design, not
final grammar. Like a trait, a constraint would use `=` and an ALL_CAPS
contract name. Unlike a trait, its outer braces contain a signature and
implementation separator. Classify the declaration from its structure
before validating its name, rather than inferring its kind from casing.
Do not change ordinary function, closure or trait syntax.

Explore reuse of the existing [dependency clauses](docs/packages/dependency-clauses.mtf),
[public API](docs/project-structure/public-api.mtf) and canonical
declaration identity. A named constraint would be a statically resolved
contract, not a first-class value, a generic type limit, a runtime call or a
user-extensible compiler directive. Packages could export specifications
without granting authority to their own proof claims. The final design
needs to settle visibility, imports and re-exports, naming collisions,
specification dependencies and which evidence travels in interfaces.
Normal name resolution and no-shadowing should apply. Adding a package
constraint should not reserve a new global name.

This direction replaces the earlier proposed `$ensures @proofs/capped_sum`
and the intermediate `must @proofs/capped_sum` examples as the preferred
starting point. A special `proofs/` directory or proof-path lookup is not
a requirement. Decide later how to organise and share specifications.

## A counter that stops at 255

Suppose a counter should stop at the largest U8 value. The implementation
can use [checked addition](docs/numbers/checked-arithmetic.mtf) and
handle overflow locally.

```moth
capped_add {
    must SATURATING_ADD,
    left U8, right U8 -> U8
:
    return left + right catch then 255
}
```

The named specification checks the answer using wider arithmetic.

```moth
SATURATING_ADD = {
    left U8, right U8, actual U8 -> Bool
:
    a U16 = cast left
    b U16 = cast right
    sum U16 = a + b catch { return false }

    if sum > 255 { return actual is 255 }
    return actual is sum
}
```

Widening the operands represents every sum up to 510. The handler rejects
an unexpected failure. The compiler would establish the specification
for all 65,536 pairs of U8 inputs.

Changing the implementation to `catch then left` preserves infallibility
and even guarantees that the counter never decreases. It gives the wrong
answer for 32,385 pairs. Returning zero on overflow fails for 32,640
pairs. A useful counterexample could show that adding 10 to 250 returned
250, then identify the condition in the predicate that requires 255.
These counts describe the ordinary equivalent function bodies checked
in PR #62, not an implemented proof feature.

## Mathematical specifications and execution constraints

A proof constraint is distinct from a const function. Const evaluation
executes a body on concrete compile-time values and returns a value.
Verification establishes a property of an implementation over a domain
of possible values. Reuse ordinary typed Moth semantics and concrete
evaluation where useful, without making `#` a proof marker or building a
separate programming language.

For the first experiment, automatically establish infallibility, purity,
determinism, termination and absence of suspension for both the
implementation and the specification. Authors should not have to restate
these prerequisites in every head. For example, a predicate that reads
the current time could give different answers for identical arguments.

Start with immutable fixed-width integer and Bool inputs, one result,
local bindings, comparisons, branches, widening casts and checked
arithmetic with local recovery. Straight-line bodies and branches without
calls, loops or mutation give a manageable initial proof domain. Explain
unsupported operations with a precise diagnostic rather than treating
them as arbitrary mathematics. The first experiment does not extend
ordinary arithmetic or the language's existing proof budgets.

Reuse the delivered [constraints](docs/directives/constraints.mtf).
The planned `NOT_FAIL` guarantee permits locally recovered errors, so
verification still needs to cover the handler. It does not establish
termination. Restrict the first experiment to ordinary arithmetic,
leaving deliberate modular arithmetic for separate design.

A Boolean result property does not establish that an invocation performed
no IO, never trapped or always terminates. Execution-effect constraints
and mathematical result properties have different proof domains even
though they share the `must` syntax. User-defined specifications must
not override the compiler's builtin guarantees, or allow user-defined
generic type limits, operator rules or arbitrary effects. Borrow and
lifetime validation stay mandatory. A property of a collection cannot
make an illegal borrow valid.

## Useful specifications to explore

These names are examples for research. None is a builtin name or a
reservation, and none implies a standard library or verifier capability.

| Example constraint | Intended property |
| --- | --- |
| `MAXIMUM` | The returned value is the greatest supplied value. |
| `SATURATING_ADD` | The mathematical sum is capped at the selected maximum. |
| `PERCENTAGE` | The result is between zero and 100. |
| `NORMALISED` | The result lies in a specified normalisation range. |
| `PRESERVES_LENGTH` | Input and output collections have equal lengths. |
| `NON_NEGATIVE` | Every resulting collection element is non-negative. |
| `SORTED` | Result elements are in nondecreasing order. |
| `PERMUTATION` | Output preserves the input elements and their multiplicities. |
| `IDEMPOTENT` | Repeated application gives the same result as one application. |
| `REVERSIBLE` | Applying an appropriate inverse recovers the original value. |
| `CONSERVES_TOTAL` | A transformation preserves a mathematical quantity. |

The first scalar properties can be expressed as ordinary Boolean
predicates. For example:

```moth
PERCENTAGE = {
    input I32, actual I32 -> Bool
:
    return actual >= 0 and actual <= 100
}
```

Later, consider combining independently declared properties:

```moth
@sorting_proofs SORTED, PERMUTATION

sort {
    must SORTED,
    must PERMUTATION,
    must NOT_FAIL,
    values [I32] -> [I32]
:
    ...
}
```

Sortedness alone would accept an empty result. The permutation property
would require the original elements and multiplicities to be preserved.
These collection examples require a richer proof domain than the initial
scalar experiment. Idempotence and reversibility also require reasoning
about more than one invocation. Decide how to express and establish those
properties when the design reopens. Do not infer support for them from
the proposed declaration syntax.

### Parameterised constraints

Keep parameterised specifications on the table for later design. A
single property could describe a range of results without a separate
declaration for every pair of bounds.

```moth
percentage {
    must RESULT_IN(0, 100),
    value I32 -> I32
:
    ...
}
```

This is an exploratory application form only. The arguments would
configure the mathematical specification at compile time, not become
runtime arguments or alter the function's ordinary type inference.
Determine the declaration, argument rules, permitted parameters and
canonical identity of specialised contracts after real use cases.
This is not a proposal for const generics or new numeric types.

## How Moth could check a property

Use the ordinary validated semantic representation and established facts
to seek an input that makes the specification false. Try existing
compiler reasoning first. A satisfiability modulo theories (SMT) solver
could handle remaining fixed-width integer and Boolean obligations
behind the scenes. Keep the existing mandatory builtin proof policy
unchanged. Neither the solver nor the specification is part of a
production executable.

For capped addition, the model needs to include the overflow decision
and the selected handler as well as the eight-bit result. Modelling the
addition as a wrapping sum would lose the behaviour being checked.
The specification cannot call the implementation under verification
or assume the same guarantee in order to establish it.

- **Proved.** A complete model rules out counterexamples under an agreed
  trust policy. Only then can Moth publish the guarantee.
- **Disproved.** Replay a candidate using Moth semantics before reporting
  its inputs, result and failed condition.
- **Inconclusive.** A partial search, failed replay or exhausted proof
  budget does not establish the property. Report the reason and leave
  the required obligation unsatisfied. Keep operational tool failures
  distinct from source diagnostics.

Keep the verdict independent of target and build profile. Use
deterministic work limits and track the exact implementation,
specification, dependencies and proof policy that establish a published
guarantee. An edit to any relevant fact invalidates its evidence.
Optional backend check elimination must not affect source acceptance.
Programs with no custom proof obligations need no solver.

A package supplies the statement to prove, not a trusted executable
verifier, unverified axiom or a way to approve its own claim. Decide
whether a solver belongs in the trusted base or whether its proof
certificates need independent validation. Both approaches require a
faithful translation of Moth semantics. Preserve the compiler-controlled
foreign evidence policy. No runtime fallback to assertions or sampling
can discharge a mandatory source proof.

## Relationship to built-in testing

The future `moth test` runner offers a natural setting for initial
experiments. Explore reuse of the same specifications for example-based,
sampled property-based and exhaustive tests as well as formal
verification. These have different evidence requirements. Passing a
sample is not proof of all inputs. An exhaustive check can establish a
finite-domain claim only when complete coverage and exact semantics are
established. Production proof acceptance remains independent of test
mode, and production source cannot depend on test-only declarations.

Compare exhaustive execution of capped addition with solver queries.
Use the two deliberately incorrect fallbacks to check counterexample
quality. Then repeat the experiment over U32, where enumerating all
input pairs is impractical. Explore turning a replayed counterexample
into a regression case. Built-in testing does not depend on this feature
and should not implement a proof language or solver in advance.

## Reopen the design before implementation

Revisit this document in late beta after built-in testing, the builtin
constraint migration and its consumers have settled. Evaluate named
declarations, import/export identity and their fit with the ordinary
semantic pipeline. Decide the initial proof subset, trust and budget
policy, evidence transport, proof-only dependency ownership and any
extensions to the callable, trait, callback or generic contract
boundaries. Revisit parameterised contracts and richer mathematical
properties based on the examples above. The draft intentionally leaves
the wider proof language design open.

Prefer ordinary Moth declarations and expressions over a separate
verification language. Consider external proofs only when demonstrated
use cases exceed what Moth predicates and automation can express. A
later experiment might reuse Lean and Mathlib for induction and
existing results. Moth would still own the exact statement and check
that evidence applies under permitted assumptions. The first experiment
needs no external proof language, proof format or hand-written proof.

Before beta stability, review the policy for the unqualified builtin
constraint names. User-authored contracts with explicit import/export
identity could supply most additional mathematical properties without
breaking existing user names. A new compiler-owned execution property
still needs its own design and compatibility decision.

Do not add speculative constraint registries, public proof ABI,
solver plugins, syntax reservations or a new proof IR to the current
builtin constraint or comment migrations. Their separation of required
contracts, established evidence and execution facts provides the
starting architectural boundary.
