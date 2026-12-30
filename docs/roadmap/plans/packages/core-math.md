# Core math package plan

## Role and authority

`@core/math` is the portable Core package for scalar mathematics: trigonometry, logarithms,
exponentials, roots, rounding and bounded selection.

Canonical source semantics belong to `docs/docs/packages/core/math/` and the canonical numeric,
`Error` and dependency references. This living plan records implementation strategy, sequencing,
coverage ownership, open semantic questions and blockers. Implementation code never becomes the
semantic authority, and this plan cannot accept public API.

The package keeps Core origin with ExternalBinding backing and no prelude alias, so every use needs
an explicit dependency clause.

### Current-state capsule

```text
STATUS: the scalar expansion and four file-backed generic functions are delivered. The main roadmap controls resumption.
CURRENT_SLICE: `min`, `max`, `clamp` and `abs` use trusted `NUMERIC` bindings
BLOCKERS: direct Wasm needs validated adapters. Math function folding needs an accepted compile-time precision and failure contract
NEXT_ACTION: preserve the delivered contracts and select any further operation or precision from real package use
```

Math was activated ahead of `@core/random`, `@core/time` and the queued `@core/text`
v1 slice because the original scalar expansion needed no new compiler capability.

## Current surface

The [Math reference](../../../docs/packages/core/math/math.mtf) owns the signatures
and numerical contract. Of the thirty-two functions, `min`, `max`, `clamp` and
`abs` share one exact `NUMERIC` type per call and only `abs` declares `Error!`.
The remaining twenty-eight functions keep their F64 contracts. All calls use
positional arguments and shared inputs. The six lowercase constants still fold as
F64 without a runtime lookup or uppercase aliases.

### Numeric checkpoint handoff

Preserve radians, domain restrictions, exact identities, approximation bounds,
clamp composition, the package's positive-infinity `round` tie rule, signed-zero
policy and underflow policy. No global correctly-rounded transcendental
contract follows from F64. D15 arithmetic does not change Math's signatures or
helper-internal mathematical contracts.

Consume the delivered shared external binary-float boundary's resolved exact
result type and precision on supported result shapes. Preserve success-only
validation, valid returned Error identity, code 304 and documented builtin
Error! recovery versus fatal-guard delivery. Authored safety catch does not
manufacture recoverable failure or catch a fatal guard.

Keep `abs`'s declared slot even for instances whose magnitude always fits.
Signed minimum overflow is a recoverable numeric `Error`, not a trap or
a finite-result integrity guard. Preserve authored propagation and recovery
in source wrappers. Don't split the four operations into per-width overloads.

## Implementation notes

### Registration shape

`src/builder_surface/core_packages/math.rs` owns the public declarations and
trusted contracts. The unchanged F64 functions use compact inline lowerings
or the demand-only `fast_hypot` helper. The four generic operations use
private JavaScript and WAT sources under `src/builder_surface/core_packages/scalar/math/`.
Source typing fixes the exact instance. The registered mapping selects its
physical adapter for the target, not the host annotation. The shipped sources
are embedded in the compiler, not resolved as project dependencies.

Use the registered result-provenance facts when a Dec result keeps an
operand's backing after the original argument binding ends. That contract
doesn't alias the argument's writable cell or give ordinary host code
retention rights.

### Finite-result boundary

HIR selects failure delivery from the enclosing function and the registered numeric contract,
never from a Math function name. In JavaScript, `__moth_float_validate` returns a result carrier
for `Invoke`, with builtin code 304 on failure. `__moth_float_validate_trap` returns the scalar
or throws the same message directly. The latter covers entry, no-slot and custom-error callers
and trusted fast callees even in a declared `Error!` caller. Both check the raw Number type
before rounding and finiteness after rounding.

Keep the shared finite guard distinct from the declared overflow channel of
`abs`. Don't add an `Error!` slot to the other Math functions to model a guard.

### Target support

HTML-JS calls real Wasm selection exports for `I32`, `U32`, `I64`, `U64`,
`F32` and `F64` through builder-owned assets. JavaScript supplies the other
selection instances and every `abs` instance, and supports standalone JS
without the WAT asset route. See the canonical Math reference for the target
matrix.

Direct HTML-Wasm still rejects reachable Math calls without an adapter
(`MOTH-RULE-0058`). Unreachable calls don't impose that target requirement.
A native scalar carrier doesn't supply the missing Dec representation or
recoverable `Error!` ABI. Test the route actually selected.

### Constant evaluation boundary

The shared Core evaluator is available. Math folding still needs an accepted compile-time
contract for exact F64 semantics and numeric failure. An eligible scalar signature alone does not settle
that contract. Add no Math-local interpreter, callback registry, package-name dispatch or
placeholder evaluator metadata.

## Why only `fast_hypot` has a fast counterpart

Five candidates were measured before any row was registered: `fast_sqrt`, `fast_log`, `fast_exp`,
`fast_pow` and `fast_hypot`. Node 24.21.0 ran real release JavaScript on an Apple M1 Pro, with one
form per process and at least seven repeats. Values are median nanoseconds per successful scalar
call. The trap-only forms rewrote emitted callers, because no fast row existed yet. The shipped
`fast_hypot` later confirmed them: 38.1 in both caller kinds, against 45.3 and 34.7 for `hypot`.

| Operation | Regular, no error slot | Regular, `Error!` caller | Trap-only, `Error!` caller |
|---|---|---|---|
| `sqrt` | 12.7 | 12.6 | 12.6 |
| `log` | 21.0 | 21.0 | 21.1 |
| `exp` | 22.7 | 23.3 | 23.0 |
| `pow` | 58.8 | 45.9 | 58.8 |
| `hypot`, sequential when trap-only | 45.2 | 34.8 | 38.2 |

- The first four would call the same host function. In a caller without an error slot their emitted
  JavaScript is identical to the regular call. Trap-only delivery made none of them faster, so a
  second name had no reason to exist.
- `pow` and `hypot` ran slower without an error slot. In the traced `pow` run V8 inlined
  `__moth_numeric_trap` but not `__moth_float_validate`. The shared guard measurements below
  supersede these timings.
- `fast_hypot` has a different algorithm and contract. Alone, with every finite check, it took 3.5
  against 11.3 for `Math.hypot`. In a caller without an error slot it took 38.2 against 45.2. In an
  `Error!` caller it was about 10% slower than regular `hypot`. Loop results changed direction
  between runs. The name therefore promises a contract, not a speedup.
- Source can write the same sequence as `sqrt(x * x + y * y)` under `$fast_math`. That took 92.1,
  because each step passes through separate Moth storage and a separate call.
- Over 100,000 ordinary samples the sequential form's worst error was 1.07 ulp, against 1.80 for
  `Math.hypot`. It can lose precision once a square is subnormal, reaches zero for smaller operands
  and traps once a square or the sum overflows.
- Release text for the measured `Error!` caller fell from 570 to 374 bytes and grew from 326 to 352
  without an error slot. The helper adds 460 bytes. Like every other runtime helper it is emitted at
  most once per JavaScript module, because linked modules carry isolated preludes.

Reconsider an omitted name only if it gains a material measured advantage or a different accepted
algorithm or numerical contract.

### Direct trapping guard on emitted JavaScript

Compared `c075f8711` with direct throwing validation on an Apple M1 Pro, Node 24.21.0.
Both compilers built the same Moth source with `moth build ops.moth --release`. Timings use
the emitted prelude, package helper where needed and one unmodified caller per Node process.
Each cell gives before → after in ns per successful call or loop element. `Error!` describes
the caller's signature, not the guard: `fast_hypot` still traps in both columns.

| Call | Scalar | Scalar `Error!` | Moth loop | Moth loop `Error!` |
|---|---:|---:|---:|---:|
| `sqrt` | 13.04 → 12.97 | 13.03 → 13.00 | 105.95 → 100.84 | 106.20 → 107.13 |
| `log` | 21.66 → 21.66 | 21.68 → 21.71 | 124.14 → 116.99 | 122.81 → 123.11 |
| `exp` | 23.51 → 23.45 | 23.50 → 23.59 | 127.36 → 121.80 | 126.82 → 126.72 |
| `pow` | 56.34 → 35.06 | 47.30 → 47.33 | 139.41 → 133.40 | 139.44 → 139.44 |
| `hypot` | 41.11 → 27.70 | 35.83 → 35.87 | 129.62 → 118.00 | 125.52 → 125.39 |
| `fast_hypot` | 39.39 → 26.24 | 39.46 → 26.22 | 121.38 → 111.94 | 116.99 → 116.34 |

Scalar callers return the operation on F64 parameters. The driver sums results over 1,024
pairs in `[0.5, 5)`, unwrapping successful `Error!` calls. Generate alternating x and y with
JS Number arithmetic, starting at `s = 12345` and taking `0.5 + 4.5 * (s = (s * 1103515245 +
12345) % 2147483648) / 2147483648`. Loop callers iterate the x array in Moth, use the same
element for both arguments and return the last result. After 110 ms warm-up and 30 ms
calibration, take the median of nine batches of about 10 ms, then the median of seven fresh
processes per form, alternating which build runs first. Entry output and checksums matched.

All seven pairs improved for the trapping binary scalar calls. Unary scalar times barely
changed. The largest slowdown was under 1% in the unchanged `sqrt` recovery loop. Measured
separately, `__moth_format_float(x, 64, "F64")` took 242.23 → 243.25 ns, template interpolation
275.03 → 274.67 and `Error!` interpolation 274.42 → 275.42, consuming string lengths.
Formatting still uses its carrier.

The mixed page grew from 65,051 to 65,239 bytes because it needs both guards. A single
no-slot `sqrt` script shrank by 349 bytes. Its `Error!` counterpart was byte-identical.

## Design rationale worth preserving

- `NaN`, positive infinity and negative infinity are never valid Moth F64 values, so the package
  can keep infallible signatures without hiding invalid results.
- The host `Math` object is not an API checklist. Each addition needs a common use and an accepted
  contract.
- Inline lowerings keep trivial scalar calls free of runtime helper bodies and of reachability
  bookkeeping.
- Semantics the canonical reference does not state are open questions, not "whatever the current
  engine does". Where coverage cannot avoid depending on one, record it in the pinned list below
  instead of treating the assertion as settled contract.

## Current work

### Phase A - inventory before adding functions (delivered)

Every registered function and constant was traced through registration, the canonical reference, the
shared `Float` boundary and its actual test owners. Findings that shaped this plan:

- runtime coverage existed only for `sin`, `cos`, `exp`, `pow`, `sqrt` and `clamp`; twelve functions
  had none, and the constants had emitted-literal coverage only;
- rejection coverage existed only for a wrong-type `sin` call and a missing `pow` argument;
- the non-finite lane and the HTML-Wasm rejection each had one clear owner already;
- registration allocated each lowering string and parameter vector, then cloned both per entry, and
  passed parameter names into a closure that discarded them;
- no confirmed implementation defect was found.

### Phase B - existing-behaviour coverage (delivered)

Coverage now exercises all 18 functions: a result the contract promises exactly, or that is exact by
definition, uses exact rendered output, every approximating result uses a justified error bound
computed in Moth, and the non-finite lane owns logarithm-of-zero and logarithm-of-negative alongside
the existing negative `sqrt` and overflowing `exp`. Where the canonical reference is silent, the
assertion is recorded in the list below rather than claimed as contract. Constant coverage was
emission-only at this point; the final review replaced it with a labelled exact comparison per
symbol.

### Phase C - registration cleanup (delivered)

Registry-owned values are constructed once, the discarded parameter-name plumbing is gone, and
registration order, names, arity, ABI types, access kinds, return metadata and lowering strings are
unchanged.

### Phase D - accepted scalar expansion (delivered)

The user accepted the whole candidate list at once: `asin`, `acos`, `atan`, `cbrt`, two-argument
`hypot`, `expm1`, `log1p`, `sinh`, `cosh`, `tanh`, `asinh`, `acosh`, `atanh`, plus the constants
`SQRT_2`, `LN_2` and `LN_10`. Each one reuses the existing scalar ABI through the same table row
shape, so registration grew by thirteen rows and three constant entries and nothing else changed:
the parameter constructor, return metadata, error channel and `wasm: None` all come from the
unchanged loop. `hypot` stayed fixed-arity.

The numerical contract the expansion needed was settled with the user first and published in the
canonical reference as `### Numerical contract` before any code landed. It states the radian angle
unit, the domain list and the shared-boundary failure lane, `round` ties toward positive infinity,
`clamp` as the `min(max(x, min), max)` composition with the reversed-bound result, the `atan2` angle
range, `hypot`'s overflow avoidance, signed zero as outside the contract, underflow staying finite
with the subnormal-or-zero choice unspecified, and the precision statement with its exact-result
examples and the nearest-`Float` constant rule.

## Known gaps and next extensions

### How coverage now rests on the contract

The [file-backed binding ledger](../../evidence/file-backed-js-wat-and-core-math.md) separates executed JS and hosted Wasm cases from direct-target rejections. It also records the cost of the `abs` migration and hosted selection together.

Two properties are worth remembering when the contract next changes. The radian bounds in
`core_math_basic_functions` and `core_math_transcendental_functions` are satisfiable only under
radians, so a non-radian decision would invalidate them rather than merely loosen them. And exact
values survive in three groups, only the first of which the reference promises:

- the six constants and the five named identities, which the precision statement promises exactly,
  including the folded `pi / 2.0` artifact decimal asserted by
  `core_math_external_constants_const_context`, `core_math_direct_selection_dependency` and
  `namespace_binding_external_package_success`;
- the sign, selection and rounding functions - `abs`, `min`, `max`, `clamp`, `floor`, `ceil`,
  `round` and `trunc`, plus the `abs` and `clamp` control flow at the end of
  `core_math_basic_functions` - whose results are exact by definition, and `sqrt(16)`, because
  square root is an exactly rounded IEEE operation;
- the fixed points of the approximating functions in `core_math_transcendental_functions`, where
  `expm1(0)`, `log1p(0)`, `cosh(0)`, `tanh(0)`, `asinh(0)`, `acosh(1)` and `atanh(0)` render
  exactly. This is a target-dependent assertion, not a contract one: the host specification fixes
  those seven results, and an exact zero or one is the discriminator a tolerance would throw away,
  because every near-identity sibling passes a bound at zero. A target whose accuracy contract does
  not fix them needs those seven assertions bounded, or the reference extended.

Every other approximating sample is a bounded comparison.

### Coverage gaps that are not defects

- No case exercises arity or wrong-type rejection for an individual new function; `core_math_type_errors`
  and `core_math_arity_error` own those shapes generically through `sin` and `pow`.
- No case exercises `sinh` or `cosh` overflow. The overflow lane itself is owned through `exp`.
- No case exercises `pow`'s restricted domains. The contract states them, and the non-finite lane
  they fail through is owned generically by `core_math_float_boundary_validation`.

### Open extensions

- Select additional generic Core algorithms from real package use, without assuming
  every existing Math function benefits from parameterisation.
- Consider F16, F32 or Dec variants of the remaining Math functions only after
  deciding their accuracy, rounding and failure contracts. Casting into or out
  of F64 doesn't deliver a native lower- or higher-precision implementation.
- Decimal constants and approximate decimal algorithms need their own precision
  contracts and implementations, not an F64 round trip.
- Direct Wasm mappings belong to mixed-backend work. Preserve the distinction
  between an accepted numerical contract and a mechanical translation of host JS.
- Compile-time evaluation needs an accepted precision and failure contract as
  described above.

## Longer-term candidates

- unit conversions such as degrees and radians helpers, once an angle-unit contract exists
- statistics over collection-valued inputs, after collection-valued binding signatures land
- vector and matrix surfaces, which are a separate package design rather than Math growth
- integer-oriented math, which consumes the delivered numeric integer contracts without redesigning promotion or failure rules

## Previous blockers and rejected approaches

- Don't add `Error!` to unchanged F64 signatures solely to model the shared
  binary-float integrity boundary. `abs` has a separate declared overflow contract.
- Reject a Math-specific finite-result guard duplicating `__moth_float_validate`.
- Don't add helpers, registration DSLs or dispatch hierarchies for trivial
  inline scalar calls. The file-backed generic kernels have a separate purpose.
- Reject golden or exact-decimal assertions for unspecified semantics, which would silently promote
  host behaviour to contract.
- Reject variadic external signatures to mirror host variadic functions.

## Validation and integration coverage

Primary owners:

| Contract | Owner |
|---|---|
| Original operation contracts, the `round` tie rule and `atan2` quadrants | `tests/cases/core_math_basic_functions` |
| Exact generic instances, decimal retention and reversed `clamp` bounds | `tests/cases/core_math_generic_{integers,floats,decimals}_runtime` |
| Signed minimum overflow and required `abs` handling | `tests/cases/core_math_abs_signed_overflow` and `tests/cases/core_math_abs_*_unhandled` |
| Source-package wrappers and distinct exact types | `tests/cases/core_math_wrapper_packages` and `tests/cases/core_math_conflict_*` |
| Actual WAT selection exports and pre-lowering capability refusals | HTML runtime-glue Wasm tests and `tests/cases/core_math_target_*` |
| Runtime behaviour of the 13 functions added by the expansion, including the overflow-avoiding `hypot` sample | `tests/cases/core_math_transcendental_functions` |
| Values of the six constants | `tests/cases/core_math_constants`, which compares each symbol with its exact nearest `F64` and reports one labelled boolean per constant, so a swapped registration fails |
| Inline lowering shape | `tests/cases/core_inline_expression_lowering`, plus the `sqrt` and `exp` forms in `tests/cases/core_math_float_boundary_validation` |
| Constant folding in a const context | `tests/cases/core_math_external_constants_const_context` |
| Non-finite results and builtin-error recovery, plus HTML-Wasm rejection | `tests/cases/core_math_float_boundary_validation` |
| Type and arity rejection | `tests/cases/core_math_type_errors`, `tests/cases/core_math_arity_error` |
| Dependency, alias, namespace and facade selection | the existing dependency and namespace-binding cases |

Rules for this package: expected values come from the canonical contract wherever it speaks; a
result the contract leaves to target-defined accuracy uses a justified error bound with a
deterministic pass or fail; exact rendered output is reserved for the three groups listed above.
Every function needs at least one sample that no plausible mis-registration survives, which means a
fixed point such as `asinh(0)` or `cosh(0)` is never the only sample for its function.

Preserve exact versus approximate assertions, the F64 constant identities
and the shared finite boundary with U32 error codes. Generic results retain
their selected type. General exact-float boundary coverage belongs to shared
numeric tests, not additional Math overloads. The evidence below predates
the exact numeric and generic cutovers.

Historical slice validation record (not current-state evidence): the expansion could not close the
mandatory `just validate` gate at that checkpoint. After that branch merged the published
data-layout work, the inherited failure was narrower: library tests passed, six of eight feature
lanes passed, and `ci-clippy-native` plus the `timers-counters` and `dev-output` lanes stayed red on
data-layout files. The programme plan owns that historical record. Focused evidence for the
expansion is
`cargo run -- tests --tag math` (14/14), `--tag core-packages` (42/42),
`cargo run -- check docs --terse`, `cargo check -p moth --lib` and `rustfmt --check` on `math.rs`.
Both slices are mutation-proved: the hardening slice proved every registered function, constant,
arity, ABI type and access kind has a killed mutant, and the expansion proved the new coverage by
rewriting the `asinh` lowering to `Math.sinh(#0)`, which failed the transcendental case on
`approximate_asinh=false` alone before the row was restored.

The final review found two surviving mutants and one overbroad sentence, all now closed. `expm1` and
`log1p` were only sampled at zero and at `1e-6`, where any near-identity function passes, so
`expm1(1)` at `1.718282` and `log1p(1)` at `0.693147` were added: the nearest sibling results are
`sinh(1)` at `1.175201`, `tanh(1)` at `0.761594` and `asinh(1)` at `0.881374`. `core_math_constants`
asserted an unordered set of decimal strings in the artifact, which survived swapping two registered
constants, so it now compares each symbol with its exact nearest `Float` and reports one labelled
boolean per constant, leaving compile-time folding with its existing owner. The canonical precision
rule claimed that exactly representable results stay exact, which `Math.hypot(20, 99)` returning
`100.99999999999999` disproves, so the rule now names the five exact identities and states that an
approximating function may round even when its mathematical result is representable.

An external pause review then found three assertions still contradicting that precision rule:
`cbrt(27)` and `hypot(3, 4)` were required to render exactly `3` and `5`, and the alias path in
`core_math_float_boundary_validation` fixed `exp(1)` to `2.718281828459045`. All three are
approximating results the reference does not promise exactly, so a conforming target could fail a
test while honouring the contract. Each became a bounded comparison against the same six-decimal
reference and one-micro-unit bound the neighbouring samples use, keeping the direct, namespace and
alias paths and every error-code and target-boundary assertion. The bounds still discriminate:
rewriting `cbrt` to `Math.sqrt(#0)` and `hypot` to `Math.max(#0, #1)` failed on
`approximate_cbrt=false approximate_hypot=false`, and rewriting `exp` to `Math.exp(#0 * 2.0)` failed
on `alias=false`.

## History

### V0 - scalar Float surface on the JS path

The package shipped 18 inline-lowered `Float` functions and three compile-time constants for
HTML-JS, with numeric failure delegated to the shared external `Float` boundary and HTML-Wasm use
rejected through target validation.

### V1 - accepted scalar expansion with a published numerical contract

The package grew to 31 functions and six constants on the same scalar ABI, and the canonical
reference gained the numerical contract that expansion required: angle unit, per-function domains,
the rounding tie rule, the `clamp` composition, the `atan2` range, `hypot`'s overflow avoidance,
signed zero and underflow as deliberately unspecified, and the precision rule.
