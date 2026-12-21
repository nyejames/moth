# Reusable generics and trusted Core bindings

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Accepted, queued | None | Structural matching and trusted binding evidence | Check explicit and anonymous parameter identity through a facade |

Deliver file-private generic declarations, direct trait inputs, closed numeric limits, bounded inference and the semantic contract for scalar-parametric bindings. Keep the public Math migration and file providers downstream. Prove the binding contract with test registrations using available target paths. No temporary public API or duplicate Math implementation.

## 1. Execution contract

### 1.1 Authority and prerequisite capabilities

Read `AGENTS.md` from the activation worktree. Follow its routing and the current code review guide. Architectural changes require the relevant authorities and adjacent handoffs, not just their examples.

Required permanent owners include:

- `docs/compiler-design-overview.md`
- `docs/build-system-design.md`
- `docs/compiler-data-layout-design.md`
- `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/developer-docs/style-guide/testing.mtf`
- `docs/developer-docs/style-guide/validation.mtf`
- `docs/developer-docs/language/overview.mtf` and its relevant unsuffixed references
- `docs/developer-docs/memory-management/overview.mtf` and its routed call, return-provenance, external-boundary and physical-ABI references
- `docs/docs/cheatsheet/moth-language-cheatsheet.mtf`
- Both progress matrices, current roadmap and relevant retained performance reports

Consume these capabilities when they are delivered at activation:

1. Exact numeric types and the operator rules in section 4.3, bounded numeric-origin inference, unified cast and stable safety catch.
2. The earlier typed-expression, dense-HIR and native-result contracts, including source-owned spans and concrete generated-function publication. Refresh actual implementation rather than assuming an old node representation.
3. The previously scheduled diagnostic and directive foundations, with their current failure lanes and source syntax.
4. Never return contracts and their established terminality rules.
5. Existing external-provider registration, artifact ownership, target validation and supported Wasm scalar execution.
6. The coordinated braced callable heads and ordinary bodies, hard category naming and unified Custom Type definitions, hidden origins, constructor field views, defaults and pattern places. Consume [final surface syntax](../../moth-surface-syntax-design.md), [Custom Type declarations](../../docs/custom-types/custom-type-declarations.mtf), [anonymous types](../../docs/custom-types/anonymous-custom-types.mtf) and [construction](../../docs/custom-types/construction-and-fields.mtf) without restoring separate struct/choice semantic families. The intermediate compiler retains declaration-local `type` parameters and argument-only nominal inference until this plan delivers G07-G12. Shared closure grammar adds no foreign callback or runtime capability by itself.

Consume any delivered trusted Core constant evaluator without constructing another evaluator. Adding evaluation of arbitrary Moth, JavaScript or WAT source is outside this plan.

Follow [generic declarations](../../docs/generics/generic-declarations.mtf) and [trait limits](../../docs/traits/generic-trait-bounds.mtf). Require the structural matcher, applied-type checks, public operation signatures, builtin conversion diagnostics and cross-module selections before activation. Preserve ordinary anonymous construction, hidden-child identity, numeric, memory, visibility and selection rules.

### 1.2 Global implementation constraints

Keep one production implementation. Moth is pre-release, so remove replaced grammar, APIs, bindings, documentation and test assumptions instead of keeping aliases, feature switches or compatibility interpreters.

The frontend owns source meaning, limit validation, generic relationships and failure contracts. Build code schedules providers and artifacts. Backends implement already selected semantics. Neither builders nor file annotations may redefine operators, select source numeric widths or supply arbitrary type-checking callbacks.

Use stage-owned dense data, typed IDs, borrowed views and immutable published records. Share the limit classifier, argument routing, literal materialisation, known-shape relationships and concrete signature substitution. Do not introduce a general unification solver, a second nominal type system or a registry of unrestricted semantic callbacks.

Semantic type, storage representation and physical ABI remain distinct. A carrier wide enough for a value does not widen its source type. The public contract and target implementation are separate facts.

User source and file errors receive structured diagnostics with exact source context. Operational IO/tool failures and broken trusted metadata follow the existing distinct failure lanes. Untrusted WAT or malformed annotations must not panic the compiler.

Use British English and basic ASCII in authored documentation. Keep the terms **generic**, **reusable generic declaration** and **limit** consistent. Reserve **constraints** for the separately owned constraints feature.

### 1.3 Review focus

| Risk | Required defence |
|---|---|
| File-level generic identity leaks across declarations or consumers | Owner-local parameter tests, public-interface round trips and colliding donor/requester names |
| A body, literal, trait search or backend silently narrows a limit | Universal-validation negatives and unchanged API fingerprints under body-only edits |
| Delayed nested calls default or execute in discovery order | Reordered sibling tests, exact-once runtime traces and bounded worklist counters |
| Removing constructor inference loses nontrivial old coverage | Assertion-level migration ledger and explicit contextual replacements |
| Comments or file location grant privileged Core ABI access | Ordinary/trusted profile separation, metadata-forgery and adapter rejection tests |

Every code-bearing slice ends with the repository Slice review. Structured audit coverage is not created by implementing this plan.

## 2. Decisions

| ID | Accepted contract | Delivery and primary acceptance |
|---|---|---|
| G01 | Numeric generic eligibility is explicit at every visibility. The body validates the authored limit and never infers or narrows it. | Phases 2/3, L03-L04, P08 |
| G02 | Use compiler-owned numeric families, not user-defined operator traits or per-operator conformance. | Phases 3/6, L01-L02, B05 |
| G03 | A generic operator result must have a uniform existing-parameter or concrete-type relationship. No computed `Promote<A, B>` type. | Phase 3, L05-L16 |
| G04 | Raw literals may receive generic numeric context only when valid for every admitted type. Retain spelling until concrete materialisation. | Phase 3, L20-L24 |
| G05 | Forward already concrete expected types into nested generic calls, including information independently supplied by sibling arguments. Preserve source evaluation order. | Phase 4, I01-I18 |
| G06 | New trusted parametric bindings are scalar-numeric initially, with concrete supporting slots and uniform declared error contracts. Generic containers remain ordinary Moth-source capabilities, not a new binding ABI. | Phase 6, B01-B04 |
| G07 | Replace signature-local generic introduction with reusable declarations at file scope. The declarations are always file-private. | Phases 1/2, D09, D15-D22, P01-P07 |
| G08 | `Item = {}` is unrestricted. A nonempty requirement body declares a trait. Free `type` and reserve no universal trait name. | Phases 1-3, D01-D06 and D23-D26 |
| G09 | V1 requires exactly one limit. No trait lists, alternatives, conjunctions, generic copying or generic aliasing. | Phases 1/5, D07-D08, N15 |
| G10 | A repeated generic name means the same parameter within one signature. Different names mean independent parameters, even with identical limits. Each owning declaration and concrete instantiation is independent. | Phase 2, D15-D20, P07 |
| G11 | Custom Types use an explicit ordered list: `Pair of First, Second = (...)` or `Maybe of Item = (: ...)`. | Phases 2/5, N01-N05, N14-N16 |
| G12 | A generic constructor needs an explicitly applied receiving type. Argument-only generic construction is removed. `of` stays in type positions, not function-call type arguments. | Phase 5, N06-N13 |
| G13 | Conditional generic error signatures, general effect-polymorphism and generic error-presence directives remain outside scope. | Phases 4/6, B13 |
| G14 | Each required direct trait input of an ordinary free function creates a fresh slot. Use named generics for equality and results. | Phase 2, T01-T06 |

The family names are `NUMERIC`, `INTEGER`, `SIGNED_INTEGER`, `FLOAT`, `DEC`, `INT_16_PLUS`, `INT_32_PLUS` and `FLOAT_32_PLUS`.

Superseded discussion is not an alternate implementation option:

- `BINARY_FLOAT` becomes `FLOAT`, and `DECIMAL` becomes `DEC`.
- `type T is LIMIT` is replaced by reusable declarations, not retained as shorthand.
- `A = Number`, `A as Number` and `Number as A` do not copy a generic in V1.
- Lists such as `FLOAT, INT_32_PLUS, DEC` and `SIGNED_INTEGER and INT_32_PLUS` are outside V1. Do not add compound families merely to preserve those examples.
- Automatic private-only numeric limits and a public/private hybrid are rejected.
- Removing `of`, discovering nominal parameter order from fields and mandatory temporary bindings for all generic arguments are rejected.
- The numeric migration is already separately owned. This plan never restores minimum-I32 or minimum-F32 arithmetic promotion.

## 3. Reusable generic declarations

An empty list of requirements is sufficient for an unrestricted generic. Parse the braced declaration once through the retained trait header. Delay the trait-only uppercase check in `headers/header_dispatch.rs` until its contents are classified. Empty means no members after ordinary whitespace and comments. A nonempty list always defines a named trait and must follow trait naming. Keep the actual parser failure if a nonempty list is malformed. Never infer the category from case. Both `A` and fully uncased names demonstrate why.


### 3.1 Grammar and classification

Every reusable generic names one limit using `=`.

```moth
Item = {}
Number = NUMERIC
Textual = DISPLAY_TEXT
```

The right side supplies the empty requirement set `{}`, a closed numeric family or a visible trait. Each declaration is file-private metadata with no runtime value, folded constant or MON schema type. Check ordinary generic eligibility even with no requirements.

A bare name on the right can also refer to a value. Bind the retained declaration against the completed file scope before checking category naming. For a bare reference only a visible trait or closed numeric family establishes a reusable generic. Preserve ordinary value handling otherwise. For example, after `count = 1` in an entry body, `other = count` reads the earlier local. Header binding cannot reject that read just because `count` is absent from file scope. Keep local lookup and its diagnostics in Stage 4. Never choose by capitalisation or by retrying the parser.

Each of these attempts to declare a generic is invalid.

```moth
Item #= {}
Item #Type
Number #Type = NUMERIC
Number = FLOAT, INT_32_PLUS
Number = SIGNED_INTEGER and INT_32_PLUS
Number = FLOAT or DEC
Alias = Number
Alias as Number
Number as Alias
```

The first three cannot declare a generic. Use `Item = {}` or `Number = NUMERIC`. The next three violate the single-limit rule. The last three try to copy or alias a reusable declaration.

A missing limit never implies an empty set. Empty parentheses, `none`, a concrete type, a call and a runtime expression cannot supply a limit. Mutable forms, reassignment, destructuring and input or value modifiers cannot introduce generics. Ordinary bindings and constants keep their own rules, including `value #Type = ...` when a user has declared a suitable type called `Type`.

### 3.2 Names, locality and visibility

Generic declarations use `PascalCase`. Resolve the category before checking naming and shadowing. Preserve Unicode lexical validity and fully uncased names. Ordinary value constants use `snake_case`.

Remove `type` from the shared word and reserved-name inventories. Moth and MON permit `type`, `Type`, `TYPE` and leading-underscore variants under their usual naming rules. Keep `is`, `and` and `of` in their other roles.

There is no builtin `ANY`. Resolve `ANY`, `Any`, `any` and `_ANY` under ordinary naming and binding rules. MON reserves none of these. Keep exact numeric family spellings and Dec protection. Neither `Decimal` nor `DECIMAL` gains a reservation.

Reusable generic declarations exist only at the top level of `.moth` files that permit declarations, including module and package facades. They are not declared inside functions, closures, plain scopes, fields, loops, branches, templates, config or export declaration groups. They produce no root runtime work. They are available through the file's header/declaration binding, not an executable-order lookup or a value initialiser evaluation. There is no adjacency rule or new textual-before-use rule for these metadata declarations. Retained local ordering resolves their referenced limits before use.

They cannot be imported, exported, re-exported, selected from a namespace or injected into sibling-file visibility, including within the same module. Two files may each declare `Number = NUMERIC` independently. Each file needing a generic declares it locally.

Recommend declaring a single-use generic immediately before its consumer. Reusing it elsewhere in the same file or choosing fresh descriptive names with the same limit remains legal. Do not emit a new default warning merely for choosing one style over another.

An exported function or nominal type can use a file-private generic declaration. Its public interface publishes owner-local parameters and resolved limits, not the file-private declaration symbol. An ordinary trait used as a public parameter's limit still has to meet existing public visibility and evidence rules. Generic privacy cannot conceal a private trait in an exported API.

### 3.3 Identity and ownership

There are three distinct concepts:

| Concept | Identity and lifetime |
|---|---|
| Reusable declaration | File-local name and one immutable resolved limit |
| Parameter of a function or nominal type | Canonical identity owned by that declaration and its parameter slot |
| Concrete specialisation | The owning declaration plus its concrete canonical arguments and any required evidence |

The reusable declaration itself never becomes concrete. Its use creates or refers to the appropriate owner-local parameter, and only a concrete instance substitutes that parameter.

Within one signature, all occurrences of the same reusable declaration refer to one parameter. Different reusable declarations remain different parameters even when their limits match. Independence permits different concrete types but does not require them to differ.

```moth
Left = {}
Right = {}

first {
    left Left, right Right -> Left
:
    return left
}
```

This signature relates the result to `Left`, not to `Right`. It can be instantiated with two equal or two different concrete types. A result annotated with a third generic name would be a third independent parameter, not an inferred common type.

A reusable declaration used by two functions creates independent parameters in those functions. One function being instantiated as I32 does not constrain another function, nor a later instantiation of the first function.

The compiler determines each call's type arguments at compile time. V1 introduces no dynamic type selection, type erasure or runtime trait dispatch.

### 3.4 Function signatures and bodies

Functions collect their owner-local parameters from the declared signature, including permitted nested type shapes and the optional error type. Scan parameters in their declared order, including an existing hidden receiver slot where applicable, then success returns and the error slot. First occurrence establishes a deterministic internal slot and later occurrences reuse it. This order is metadata, not new call-site type-argument syntax.

```moth
Item = {}

identity {
    value Item -> Item
:
    return value
}

count I32 = 42
text String = "Priya"
count_copy = identity(count)
text_copy = identity(text)
letters [Char] = identity(['H', 'i'])
```

`identity` has two instances. The call with a character collection reuses the `String` instance because `String` and `[Char]` have one identity. The other instance is for `I32`. Reusing `Item` in another function creates that function's own parameter.

```moth
Number = NUMERIC

add {
    left Number, right Number -> Number, Error!
:
    return left + right
}

greater {
    left Number, right Number -> Bool
:
    return left > right
}
```

Both functions reuse the declaration but own independent parameters. The two arguments of each call must resolve to the same exact type. Operators do not introduce a common-type search at generic call boundaries.

A body may refer to parameters established by its signature in local annotations and existing legal type shapes. A body-only use of another reusable generic does not silently add a parameter. Diagnose it and point to the missing signature relationship. A top-level ordinary value declaration such as `value Number = 1` does not create a generic owner or an alternative bounded-literal inference mechanism.

Return-only parameters remain possible where an immediate concrete receiving context can solve them under Section 5. A limit alone never chooses their type. A generic error parameter preserves the existing explicit error-slot rules and does not make the presence of that slot conditional.

Ordinary source traits continue to use common fields and method requirements with `This`. This plan does not add generic traits, generic trait methods, defaults, associated types, associated constants or blanket conformance.

### 3.5 Generic Custom Types

A nominal declaration lists its file's reusable generics in type argument order.

```moth
First = {}
Second = {}

Pair of First, Second = (
    first First,
    second Second,
)

item Pair of I32, String = Pair(42, "hello")
```

```moth
Item = {}

Maybe of Item = (:
    Some = (value Item),
    Empty,
)

present Maybe of String = Maybe::Some("hello")
absent Maybe of String = Maybe::Empty
```

The list creates the nominal declaration's own parameters. Repeated uses in common fields, variant payloads and declaration-owned anonymous descendants refer to those parameters. Inline descendants retain the enclosing origin/specialisation and gain no independent generic parameter list. The list is mandatory whenever generic names occur in the nominal field/payload contract. Its order is stable independently of field or variant ordering.

Reject duplicate entries, an entry that is not a reusable generic declaration, a listed parameter unused by the nominal contract and a generic reference missing from the list. A nominal declaration does not acquire generic parameters from method bodies, default expressions or constructor calls.

`of` remains head-directed. Generic type application preserves the distinct construction and endpoint contracts of `Channel of T`, `ChannelReader of T` and `ChannelWriter of T`.

Existing nested-inline-`of` restrictions remain. A concrete alias can name a fully applied nested type where the ordinary syntax requires one. Parameterised aliases, partial application and aliases of reusable generic declarations remain excluded.

Aligned receiver methods continue to use the nominal's corresponding parameter contract, with exact position/limit alignment and no extra independently generic receiver parameters. For example:

```moth
Item = {}

Box of Item = (
    value Item,
)

get {
    this Box of Item -> Item
:
    return this.value
}
```

Preserve same-file nominal receiver ownership, mutable access rules and the rejection of methods specialised on one concrete generic instance. Free functions can use independently named parameters in applied nominal types according to their signatures.

### 3.6 Explicit contextual generic construction

An authored generic nominal constructor requires a receiving type whose nominal identity and full type arguments are established independently of that constructor's arguments. The receiver can be an explicit local annotation, return slot, field, default, collection element or already resolved call parameter. In a generic body it may be an explicitly applied symbolic type such as `Pair of First, Second`, whose owner-local parameters are already established.

```moth
item Pair of I32, String = Pair(42, "hello")
```

is valid. These are rejected:

```moth
item = Pair(42, "hello")

count I32 = 42
name String = "hello"
item = Pair(count, name)
```

Concrete argument types alone no longer supply the generic nominal application. Do not keep an argument-inference fallback behind the new syntax.

The receiver need not be repeated in the constructor's spelling. `Pair(...)` and `Maybe::Empty` remain ordinary construction syntax. `Pair of I32, String(...)` is not new call syntax. Concrete aliases are type names, not new constructors.

Preserve the rule that every runtime anonymous literal node needs an
established anonymous receiving type, including nonempty literals and nested
children. Foldable field values do not make a runtime source context const.
Const literal sites may establish hidden identities, and runtime
materialisation of existing constants preserves them. G12 changes generic
nominal inference, not those anonymous-value rules.

A concrete typed parameter can supply context to `consume_pair(Pair(...))`. An unresolved generic outer parameter cannot do so until independent receiving or sibling evidence resolves it. A constructor's own arguments cannot break that cycle. A typed collection element can provide the same context. Both empty and payload-bearing choice variants obey the rule.

The following function uses the `First`, `Second` and `Pair` declarations in Section 3.5:

```moth
make_pair {
    first First, second Second -> Pair of First, Second
:
    result Pair of First, Second = Pair(first, second)
    return result
}
```

A call to `make_pair` can infer its arguments from the function signature. Its already resolved result is an ordinary concrete instance. This is not argument-only nominal construction and remains valid without another redundant local annotation.

### 3.7 Required teaching contrasts

The converted generic documentation must show, with positive and negative examples:

- One name repeated versus two fresh names with the same limit.
- One reusable declaration used by several functions versus one function instantiated several times.
- Function signature ownership versus nominal ordered parameter ownership.
- The empty requirement set, a closed numeric family and a named structural trait.
- A generic body using T versus a body-only generic that is absent from the signature.
- File-local declarations used by exported functions versus forbidden import/export of those declarations.
- Explicit contextual nominal construction versus inferred generic function calls.
- A concrete generic instance such as `Pair of I32, String` versus the reusable generic declarations themselves.

Use standalone examples with their necessary declarations. Do not explain locality as permanent concretisation or imply that two generic names must select different types.

### 3.8 Direct trait inputs

A bare trait in an ordinary free-function input introduces one independent anonymous parameter at that occurrence. Keep access on the slot. Resolve the name first, including imported aliases. No trait value is constructed.

```moth
DISPLAY_TEXT = {
    display {This -> String},
}

render_pair {
    first DISPLAY_TEXT,
    second DISPLAY_TEXT -> String
:
    return [..first.display(), ..second.display()]
}

Textual = DISPLAY_TEXT

choose {
    first Textual,
    second Textual,
    use_first Bool -> Textual
:
    return if use_first then first else second
}
```

Two different printable types can call `render_pair`. The inputs and result of `choose` share one exact concrete type. Do not unify anonymous slots by trait identity. A body cannot name a synthetic parameter. Use a named generic for relationships, local annotations or nested shapes.

V1 permits only required, direct inputs of ordinary free functions, shared or mutable. Reject direct trait names as success or error results, fields, nested types, callback or trait requirement parameters, additional receiver method parameters, const or foreign inputs and defaulted slots. Numeric families and `{}` still need named declarations. A core cast trait is a valid direct limit. A user-defined trait with an identical method list confers only the declared operation. A core conversion additionally requires the conversion policy and failure checks. Empty callback signatures keep their ordinary meaning.

A named result-only parameter still requires a concrete receiving context. A bare trait result would leave unclear who chooses the type. V1 introduces neither opaque results nor runtime trait values. Diagnose a linked result by suggesting a shared named generic. Suggest a concrete type or declared variants when the function chooses what to return.

## 4. Closed numeric-family limits

### 4.1 Inventory and membership

| Limit | Complete V1 membership |
|---|---|
| `NUMERIC` | Eight fixed integer types, F16/F32/F64 and all canonical Dec scales |
| `INTEGER` | I8, I16, I32, I64, U8, U16, U32, U64 |
| `SIGNED_INTEGER` | I8, I16, I32, I64 |
| `FLOAT` | F16, F32, F64 |
| `DEC` | Dec/Dec0 through Dec256, with Dec and Dec0 one canonical type |
| `INT_16_PLUS` | I16, U16, I32, U32, I64, U64 |
| `INT_32_PLUS` | I32, U32, I64, U64 |
| `FLOAT_32_PLUS` | F32, F64 |

The compiler owns these closed families. Users cannot redefine them or declare conformance to them. User nominal numeric wrappers do not join them through fields, conversion methods or matching operator-like methods. Transparent aliases of concrete members retain the existing underlying identity.

Byte, Char and Bool are excluded. Numeric comparisons produce ordinary Bool values, which can use Boolean operators normally. The families add no truthiness or Boolean operator overloading.

Membership describes semantic types, not target register width, allocation size, architecture or measured speed. `INT_32_PLUS` means the currently supported listed widths, not invented wider types or a promise to admit future types without reviewing their contracts. Dec scale remains independent of binary width.

V1 has one limit per declaration. There is no user-defined union, intersection, subtraction, alias or parameterised family expression. The compiler may use closed set relationships internally. For example, SIGNED_INTEGER implies INTEGER, and FLOAT_32_PLUS implies FLOAT and NUMERIC. This permits signature-based forwarding to a weaker family without adding source trait inheritance or multiple-limit syntax.

### 4.2 Universal declaration validation

A body is valid only if its operations, required literal materialisations, call relationships and declared results are valid for every type admitted by its explicit limit. Invalid work diagnoses the declaration with the limiting operation and a useful counterexample type. It does not reduce the declared set.

`Item = {}` lets a body pass, return, store or forward an `Item` under the usual rules. It promises no arithmetic, comparison, fields, receiver methods, formatting or copying. An ordinary trait limit permits the operations its contract supplies. Neither grants numeric operations based on the body or current callers.

A declared limit validates selected call types rather than selecting them. Keep the exact-numeric rule that trait availability, limit membership, runtime value range, error handling and target capabilities do not choose a concrete type. An independently selected I32 argument passed to a FLOAT-only generic is rejected, not converted or retried as F64.

Use one compiler numeric-family owner for membership, known family implication, operator obligations and diagnostics. Reuse the delivered numeric operator and literal policies. Do not generate every possible specialisation to validate a template or build an arbitrary Boolean constraint solver.

### 4.3 Preserved arithmetic contract

The permanent numeric operator table is the authority. In particular:

```text
I8 + I8       -> I8
U8 + U8       -> U8
I8 + I16      -> I16
I8 + U8       -> I16
I32 + U32     -> I64
I64 + U64     -> invalid arithmetic
F16 + F16     -> F16
F16 + F32     -> F32
same integer / same integer -> F64
DecN ^ I32    -> DecN
```

Equal supported types retain their width for ordinary type-preserving operations. Mixed integers use the smallest available common domain for their complete input ranges. Results can still overflow that domain. Fixed floats complete rounding and finite checks at each selected operation precision, including F16. Signed negation keeps its type and checks the signed minimum. Unsigned and Byte negation remain invalid.

Preserve integer `/` versus `//`, binary-float `//` rejection, exact cross-width integer comparison, Dec scale-specific division and remainder, exact integer/Dec mixing and the I32 decimal exponent. Generic support is not permission to replace any exception with a uniform but different numeric rule.

### 4.4 Permitted generic result relationships

An unresolved generic operation can produce:

1. One existing owner-local generic parameter, when that relationship is valid for every admitted substitution.
2. One concrete type, when every admitted substitution produces that type.

The condition applies to intermediate expressions as well as the function's final result. There are no public or internal escaping computed types such as `Promote<A, B>`, no associated result types and no return-type-driven backwards arithmetic through named operands.

| Declarations and operands | Expression | Template result |
|---|---|---|
| Same N limited to NUMERIC | `a + b` | N |
| Same N limited to INTEGER | `a / b` | F64 |
| Same N limited to FLOAT | `a / b` | N |
| Same N limited to DEC | `a / b` | Invalid over the full family because Dec0 does not support it |
| Independent A/B limited to INTEGER | `a > b` | Bool, with exact concrete comparisons |
| Independent A/B limited to SIGNED_INTEGER | `a + b` | Rejected because its result is not uniformly A, B or one concrete type |
| A limited to SIGNED_INTEGER and an explicitly concrete I64 operand | `a + wide` | I64, provided ordinary typing validates the expression |
| Independent A/B limited to FLOAT | `a > b` | Bool |
| Independent A/B limited to FLOAT | `a + b` | Rejected for the unresolved wider-result relationship |
| Same N limited to NUMERIC | `a > b and b > c` | Bool |
| Same N limited to NUMERIC | `-a` | Rejected because unsigned members forbid negation |
| Same N limited to SIGNED_INTEGER | `-a` | N, with checked failure where required |
| Same N limited to DEC and concrete I32 exponent | `a ^ exponent` | N |
| Same N limited to NUMERIC | `a ^ b` | Rejected because the Dec exponent contract is not `(N, N)` |

Both generic parameters must independently meet the declared guarantees. Two names with the same family do not promise equal widths, signedness or decimal scales. In particular, two independently DEC-limited operands do not automatically share a scale.

A concrete operation after specialisation retains its ordinary mixed-width rules. Template validation is intentionally more restricted than general type-level result computation. The diagnostic should recommend using one shared generic parameter, an appropriate concrete type or a narrower already available family, not inventing an implicit cast.

### 4.5 Literals and constants

Raw literal spelling can receive an active generic numeric parameter at an eligible receiving site or local numeric peer. Check its validity across the declared family at declaration time, then materialise directly from that spelling at the selected type during concrete specialisation.

```moth
Number = NUMERIC

increment {
    value Number -> Number, Error!
:
    return value + 1
}
```

Every NUMERIC member can receive the raw whole literal 1. Addition still follows the selected type's normal failure contract.

```moth
Count = INT_32_PLUS

microseconds {
    seconds Count -> Count, Error!
:
    return seconds * 1_000_000
}
```

The family admits the embedded constant but does not prove all products fit. This illustrates why minimum-width families are useful.

| Receiving generic limit | Literal | Required declaration outcome |
|---|---|---|
| NUMERIC | `1` | Valid |
| INTEGER | `127` | Valid across signed and unsigned members |
| INTEGER | `128` or `256` | Invalid because I8 cannot receive it |
| INT_16_PLUS | `1000` | Valid |
| INT_32_PLUS | `1_000_000` | Valid |
| FLOAT | `0.1` | Valid, with each destination's normal rounding |
| NUMERIC | `0.5` | Invalid because integer members cannot receive decimal spelling |
| DEC | `0.5` | Invalid because scale zero cannot fit it exactly |
| FLOAT | A spelling outside F16's finite materialisable range | Invalid over FLOAT even if it fits F32/F64 |
| `{}` | A literal requiring unknown T materialisation | Invalid without another legal concrete receiver |

Passing `1` to `identity` at a call site can select a concrete numeric type. Returning `1` as an arbitrary `Item` in the body of a function with `Item = {}` would require every admissible type to accept the literal.

Do not confuse the universal literal bound with runtime range. INTEGER does not make every I64 instantiation an eight-bit calculation. The embedded literal must be admissible everywhere, while operations use the instantiated type.

An ordinary constant or already typed binding retains its concrete type. It does not become a raw generic literal because its value is known. Respect the distinction between immediate literal context and a bound integer whose family is already established. Cast destinations remain concrete immediate receivers, and generic cast targets remain excluded.

The generic validator may retain a compact symbolic operation/literal obligation in its own template construction state. It must not insert a fake concrete numeric TypeId or retain a whole per-type AST. Reuse family extrema, scale rules and direct materialisation checks. Avoid enumerating combinations of unrelated generic parameters.

### 4.6 Trait limits and closed family implication

Check ordinary eligibility first. A named type can contain hidden children, but a standalone hidden anonymous value still cannot serve as an arbitrary argument. An empty limit then succeeds without a trait identity, method search or evidence record.

Every valid limit implies the empty limit. An unrestricted parameter alone cannot satisfy a narrower limit. Repeated uses still require one exact type. The empty set supplies no value or type annotation.

For a named trait, consume the structural matcher. Validate concrete applications after substitution and symbolic forwarding by requirement implication. A matching shape cannot grant numeric operations. Keep builtin cast proofs on their existing compiler-owned path.

Closed family implication is an internal, deterministic membership relation. A FLOAT_32_PLUS parameter can be forwarded to a FLOAT parameter and an INTEGER parameter to a NUMERIC parameter. NUMERIC cannot be forwarded to INTEGER without an independently valid relationship that covers every admitted type. No callee body is inspected to relax its declared limit.

Apply the same checks to free functions, nominal types and aligned receivers. Public interfaces distinguish unrestricted parameters, closed families and canonical trait limits. Trusted parametric bindings use the scalar-numeric subset.

## 5. Bounded generic inference and concrete completion

### 5.1 Existing behaviour to retain

Generic calls use ordinary call syntax. Concrete type arguments come from declared signature relationships, independently typed arguments, eligible immediate receiving context and the delivered numeric-origin exception.

A resolved function result is valid argument evidence without an intermediate binding. A temporary name is neither required nor sufficient to make a type concrete. Template validation may connect symbolic owner-local parameters, while executable requests must be concrete before publication.

```text
read_count() -> I32
identity(T) -> T
identity(identity(read_count())) -> I32
```

No function body is consulted to determine these relationships.

The existing numeric-origin case remains:

```moth
value = identity(1)
take_u64(value)
```

The declared parameter/result equality can carry the numeric origin until its permitted body-local uses select U64. This does not give a result-only nonnumeric generic an unrestricted later-use solver.

### 5.2 New expected-type forwarding

An already concrete expected type may be forwarded to a nested generic call's success result. Its source can be an annotation, field/default, return, already known call parameter or an independently typed sibling argument that resolves the outer signature.

Assume head-only signatures `empty {-> [T]}`, `consume {items [I32]}` and `pick {left T, right T -> T}`:

```moth
consume(empty())

known [I32] = [1, 2]
first = pick(empty(), known)
second = pick(known, empty())
```

All three are valid under the new rules. Both sibling orders establish the same type. The compiler does not evaluate `known` or another argument early to discover its type.

```moth
unknown = pick(empty(), empty())
```

remains underdetermined without an independent concrete receiver. This is valid with the receiver supplied:

```moth
resolved [I32] = pick(empty(), empty())
```

Forwarding may traverse further nested calls only through already declared signature relationships and known type structure. There is no arbitrary syntactic depth-one exception, but storage and work are bounded by authored calls and edges. A call still unresolved after permitted evidence is exhausted receives an annotation diagnostic.

### 5.3 Evidence priority and conflicts

Treat concrete evidence as a requirement, not an overload ranking. Independent argument and receiving types must agree on repeated generic parameters. An I32 argument does not become I64 because the destination expects I64. Numeric raw-literal context follows its separate receiving-before-peer-before-default policy.

Collect independently available sibling evidence before finalising dependent nested calls. Retain parsed expressions, parameter-slot routing, access modes, source spans and authored handling. Resume dependent work without parsing the arguments a second time.

Type requirements can be processed in a deterministic order different from runtime evaluation order. Generated request tickets and diagnostics retain authored attribution. Call evaluation, temporary lifetimes, mutations and error short-circuiting remain in source order.

Distinct generic parameters receive no equality merely because their limits match. A default value, a trait implementation, a possible overload, target availability or an optimisation opportunity does not select a type. Function defaults retain their existing typing and missing-argument rules rather than becoming new speculative inference seeds.

### 5.4 Scope boundaries

Keep these exclusions explicit:

- No body-inferred generic limits or callable return contracts.
- No generic function values, explicit call-site type arguments, higher-order polymorphism or user type functions.
- No general later-use inference for a result-only generic lacking a numeric origin.
- No backwards inference through arithmetic on named operands.
- No numeric family reclassification of an already bound origin.
- No type discovery from member availability, conformance search or conversion search.
- No inference across module bodies, template runtime machinery or target lowering.
- No type variable created to rescue an untyped empty collection at a currently prohibited source site.
- No source constructor retry as a different construct after a failed parse.

Expected type propagation follows success slots with the proper arity and structure. It does not merge an error channel into a success type, flatten multiple results into a tuple or fabricate a generic error type. Cast target-to-source flow stays blocked.

### 5.5 Completion and failure

Extend the delivered ready/retained call and known-shape machinery. Numeric origins remain numeric-origin state. A waiting nested call lacking an origin is a separate construction obligation waiting for concrete evidence, not an unrestricted numeric unknown or a fake I32 value.

A completion record needs only its resolved callee identity, retained arguments/slot mapping, independently known receiving facts, source/handling metadata and dependencies needed to resume it. Reuse existing records when their invariant fits. Avoid parallel call graphs or a second universal expression store.

Once types are selected, validate ordinary compatibility, numeric limits, trait evidence, cast policy and the declared success/error signature. Then complete the instance request or concrete binding target. No pending local ID enters a canonical type key, public interface, HIR or persisted artifact.

Preserve deduplication, recursion detection, generated sidecar ownership, source identity rebasing and atomic publication. A failed source or generated transaction leaves no partially published instance. Hardening must also cover chains of different instances and request growth, not only re-entry of the identical key.

Conditional generic error signatures are excluded. A declared `Error!` slot exists for every instance even when some implementations cannot fail. Source calls still use the ordinary propagation/recovery syntax. Private implicit numeric failure and public-boundary discharge keep their existing rules.

## 6. Type-parametric Core and Builder bindings

### 6.1 Public semantics and trust boundary

A trusted binding has one Moth-visible declaration identity, a semantic signature with linked parameters, explicit limits, access/return facts and a declared failure contract. Target implementation options are separate records.

The new mechanism admits numeric scalar parameters/results, including Dec as a semantic scalar. Concrete supporting slots and the existing uniform error channel are permitted. Generic container, callback, arbitrary aggregate and higher-kinded binding signatures are outside this delivery. Existing separately owned collection builtins remain intact.

Ordinary Moth-source algorithms can use numeric generics inside already supported collection and nominal shapes and call scalar Core operations. They do not require a generic foreign container ABI.

Builtin family names in registration refer to the same closed semantic owner used by source generic declarations. A builder cannot register a new family, change membership, override an operator or add an arbitrary predicate that the type solver executes.

### 6.2 Signature and implementation representation

The implementation should distinguish:

| Fact | Owner |
|---|---|
| Semantic signature patterns and declared limits | Compiler-owned binding declaration |
| Inferred concrete parameter mapping | Frontend call completion |
| Canonical concrete binding instance and effect contract | Compiler-owned resolved target metadata |
| Available target implementation and ABI adapter | Trusted provider/builder registration and target planning |
| JS/WAT file bytes, imports and artifact placement | Provider/build artifact owners |
| Instruction emission or runtime helper calls | Target lowerer |

Reuse existing signature slot/type constructors, canonical identities and substitution. A small typed pattern for references to declaration parameters is sufficient. Keep the restricted foreign ABI vocabulary separate from Moth semantic type patterns.

A concrete instance is keyed by canonical binding declaration, concrete type arguments and relevant semantic contract/evidence identities. Implementation hashes and ABI/feature versions belong in the physical compatibility facts. Local registry indices and absolute file paths are not persistent identities.

Resolve declaration and concrete types before target implementation lookup. Select implementations by stable IDs and validated type facts, never by parsing `min_i64` or a package name. Reject duplicate or overlapping mappings without order-dependent precedence. A missing target implementation is a capability diagnostic, not permission to select a different numeric type.

The first version uses explicit trusted mappings and closed shared classifiers. It introduces no source overloading, arbitrary specialisation language, WAT substitution macros or callable Rust hook for general type resolution.

### 6.3 HIR and generated work

A parametric binding instance need not materialise a Moth-source body or generate a source sidecar just to imitate source generics. Reuse the current resolved external/call-target path or extend it narrowly with the concrete instance identity.

Use an ordinary typed call when it carries all necessary semantics. Introduce a dedicated intrinsic operation only when existing calls cannot express a real ownership, control-flow or validation contract. Do not add one HIR statement variant per Math function or per target.

All result slots, error continuations, alias facts and exact numeric types are concrete at HIR handoff. Frontend generic validation and completed source specialisation use the same binding declaration contract. Backends receive no unresolved limit proof or source-level generic search.

### 6.4 Access, effects and values

The selected implementation must preserve exactly-once arguments, source order, short-circuiting and the declared result relationship. Inline templates cannot duplicate an effectful argument. Conversions, optional physical packing and error construction belong to explicit adapters or ordinary lowering, not textual substitution that changes source evaluation.

All four Math operations have shared source parameters. Value-result semantics do not imply a fresh unrelated allocation for every implementation. A Dec result may retain an operand representation or produce a new coefficient. Record the correct conservative provenance and retention facts through the existing ABI/memory owners. Never claim Fresh solely because the old F64 registrations did.

Trusted files are not automatically verified algorithms. Binary validation proves structural Wasm validity, not numerical accuracy, purity or ownership correctness. Registration contracts require runtime differential tests and the normal review of trusted implementation code.

Compile-time eligibility, if already supported for a binding, is an independent semantic capability. Preserve existing eligible/refused behaviour through resolved instance metadata. This plan does not broaden Math function constant evaluation or execute JS/WAT during compilation. A target implementation file is never a compile-time evaluator.

## 7. Repository investigation and implementation owners

### 7.1 Research findings to refresh at activation

Recheck the following starting points at activation. They predate the planned cutovers.

| Finding | Concrete inspected owner | Consequence for this plan |
|---|---|---|
| Exact numeric semantics are a prerequisite | Canonical numeric/generic references and roadmap | Reuse the operator rules in section 4.3 and delivered numeric-origin inference |
| Generic calls have ready and retained lanes | `ast/generic_functions/calls.rs` | Extend `ParsedCallArguments`, retained calls and completion rather than reverting to eager calls |
| Source generic calls and nominal construction share numeric-origin linking | `ast/generic_functions/numeric_origins.rs` | Preserve shared known-shape substitution while removing argument-only nominal inference |
| Nested calls need concrete context from outer signatures | `docs/docs/generics/generic-inference.mtf` and `GenericCallExpectedContext` | This plan owns the deliberate extension and corresponding negative-test conversion |

Paths beginning with `ast/`, `datatypes/`, `headers/`, `hir/` or `public_interface/` below are relative to `src/compiler_frontend/` unless otherwise stated.

### 7.2 Owner map

| Area | Starting paths and responsibilities |
|---|---|
| Words and reservations | `crates/moth-lexical/src/{words.rs,identifier.rs}`, compiler `keywords.rs`, tokenizer word/type tags |
| Declaration grammar | `declaration_syntax/generic_parameters.rs`, declaration/type/function/struct/choice shells, `headers/` preparation and retained syntax |
| File visibility and local order | `headers/binding_environment/`, `module_dependencies.rs`, bound declaration tables |
| Generic parameter identities | `datatypes/generic_parameters.rs`, `datatypes/generic_bindings.rs`, `datatypes/environment.rs`, canonical type identity |
| Signature and nominal resolution | `ast/type_resolution/`, `ast/expressions/generic_nominal_inference.rs`, `constructor_views.rs`, `struct_instance.rs`, `choice_constructor.rs` |
| Calls and waiting work | `ast/expressions/{call_arguments.rs,call_argument.rs,call_validation.rs,source_function_calls.rs,function_calls.rs}`, `ast/generic_functions/{calls.rs,numeric_origins.rs}` |
| Numeric construction and shapes | `ast/numeric_construction.rs`, `ast/numeric_known_shape.rs` and their current submodules |
| Numeric operators and literals | `datatypes/numeric_operators.rs`, `ast/expressions/eval_expression/`, `ast/const_eval/`, `numeric_text/`, shared lexical numeric leaves |
| Traits and evidence | `traits/environment.rs`, `ast/generic_bounds.rs`, `canonical_type_identity.rs`, generic receiver and bound-method resolution, core cast evidence and `module_compilation/generated/requests.rs` |
| Template and generated ownership | `ast/generic_functions/{templates.rs,body_rules.rs,instances.rs,materialisation/}`, `module_compilation/generated/` |
| Published APIs | `public_interface/`, `semantic_identity.rs`, `canonical_type_identity.rs`, public call summaries and import projection |
| Binding metadata | `external_packages/{abi.rs,definitions.rs,registry.rs}`, canonical binding identity and capability validation |
| HIR and memory | Dense HIR call/result storage, validation, reachability, return provenance, private-failure lane and validated physical memory/ABI owners |
| Build publication and reuse | `src/build_system/create_project_modules/`, generated store, provider artifacts, entry assembly, output manifests and dev-server watch/reuse |
| Correctness tests | `tests/cases/`, source generic tests, provider/parser tests, `src/compiler_tests/`, standalone lexical/MON suites |
| Performance | `benchmarks/`, `src/benchmarking/`, instrumentation, xtask scaling/validation and feature-lane metadata |
| Documentation | Generic/type/trait/cast/numeric references, developer authorities, external-binding/Core Math references, both matrices, cheatsheet, roadmap and index |

Refresh all paths at activation. The table records inspected pre-cutover owners. Consume the delivered unified Custom Type declaration, constructor and public-projection owners rather than recreating `struct_instance.rs`, `choice_constructor.rs` or separate nominal families merely to match the historical map.

### 7.3 New responsibilities, not speculative structures

Represent empty, numeric and named limits in one resolved parameter contract. Reuse it for contextual calls and trusted scalar bindings. Avoid publishing local declaration names as identity.

Use the existing declaration, signature, generic and binding owners. Add no extra registry for anonymous slots or unrestricted limits.

Keep family metadata and generic declaration syntax separate from ordinary constant values. Keep physical target mapping separate from semantic generic signatures. Keep host parsing separate from compiler inference. These boundaries are mandatory even if the chosen file layout differs.

## 8. Implementation sequence

Use `ast/type_resolution/generic_parameters.rs` and `datatypes/generic_parameters.rs` to trace the existing parameter registration before changing it. Resolve a bare trait in a permitted input before the ordinary trait-as-value rejection. Keep the header syntax, parameter slot and source site. Do not invent a source name for imported anonymous parameters. In `ast/generic_functions/numeric_origins.rs`, verify that only repeated owner slots link origins. Two occurrences of one trait must never share a pending numeric origin merely because their limits agree.


### Work-package policy

Each package has a producing owner, consumers, tests and deletion obligations. Add its primary failing regression examples before the implementation. Use focused checks during intermediate work and the broader gates only at the stated checkpoints.

The frontend syntax/identity/inference cutover touches many fixtures. Phases 1 through 5 form one coherent frontend acceptance checkpoint. Reviewable dependent commits are allowed, but an incomplete cutover is not a supported dual-language release. Do not keep the old grammar, skip tests or introduce compatibility APIs to advertise a false green checkpoint.

| Phase | Deliverable |
|---|---|
| 0 | Activation, authority checks and baseline inventory |
| 1 | Reusable declaration shells, exact-case names and file-local scope |
| 2 | Owner-local generic identity, explicit nominal `of` and public projection |
| 3 | Numeric-family operator and literal validation |
| 4 | Bounded nested-call context and concrete completion |
| 5 | Constructor receiving cutover, trait/receiver migration and frontend gate |
| 6 | Trusted scalar-parametric binding contracts and concrete instances |
| 7 | Integration, regression hardening and handoff |

### Phase 0 - activate and establish the authoritative baseline

**Consumes:** the queued prerequisites, delivered structural matching and approved generic contracts.

**Produces:** one isolated implementation tree, verified contracts, an owner/test ledger and an evidence baseline.
- [ ] Read the current repository rules and routed authorities. Verify that the prerequisite capabilities are actually delivered at activation, distinguishing accepted design from implementation status.
- [ ] Establish the working-tree, branch, toolchain and effective feature/parallelism configuration. Preserve unrelated uncommitted work and accepted earlier checkpoints. Record the activation revision in untracked working notes.
- [ ] At activation, confirm the foreign-binding trust foundation is available and mark the existing roadmap entry active in place.
- [ ] Verify the operator rules in section 4.3, numeric-origin inference, explicit limits and exclusions in the permanent generic, design-scope and architecture references. Keep the existing `Numeric and generic extensions` heading as the stable handoff.
- [ ] Check Sections 3 through 6 against the permanent semantic owners. Reconcile outstanding differences before implementing them.
- [ ] Inventory every old generic introducer, multiple-bound use, constructor-only inference case, generic public projection and annotated signature path. Separate ordinary `type`/`is`/`and` text from retired grammar.
- [ ] Create the assertion-level migration ledger from Section 9. Include syntax, imports, defaults, mutable arguments, optional/error results, constructors, retained generic semantic contexts, numeric origins, MON and first-party package tests.
- [ ] Record supported target and failure boundaries for concrete and test-only registered parametric calls.
- [ ] Capture the current integration inventory and targeted baseline suites. Record failures honestly rather than changing expectations.
- [ ] Capture matched non-recording benchmark runs for representative generic, numeric, provider and mostly concrete programs. Keep new feature workloads separate from equivalent old/new source cohorts.

**Review gate** - Establish a contract-to-test map and record the exact activation tree locally.

### Phase 1 - reusable declarations and lexical scope

**Primary owners:** shared word/identifier policy, declaration shells, header preparation, file visibility and local ordering.

**Produces:** immutable file-local generic declaration descriptors with exact spans and resolved declaration roles.
- [ ] Add D01-D14 and D23-D24 from Section 10 before implementing the grammar.
- [ ] Parse `name = reference` once. Classify file-scope limits as in section 3.1 before category checks, ordering and entry work. Preserve entry-local reads for ordinary Stage 4 lookup.
- [ ] Retain a typed distinction between a reusable generic declaration, a concrete type/alias, a trait and an ordinary constant/value. Diagnose misuse at the correct source position. Classify the retained empty body before checking the name. A malformed list or a body containing only a comma cannot become empty by recovery.
- [ ] Require file scope, `=` and exactly one limit. Reject generic annotations, `#=`, mutable forms, lists, conjunctions, alternatives, copying and aliasing.
- [ ] Resolve the empty limit without registering a core trait. Keep empty callback signatures, plain blocks, empty Custom Types and closure grammar independent. Reject retired conformance syntax.
- [ ] Recognise exact-case family names without introducing case-folded reservations. Integrate `DEC` with its existing reservation rules and keep `Decimal`/`DECIMAL` free from new reservation.
- [ ] Exclude generic declarations from dependency-bindable/exportable file surfaces. Add same-module sibling imports, explicit export and namespace-selection rejection tests.
- [ ] Resolve forward metadata references with retained header/order facts rather than a second discovery scan. Preserve ordinary constant source-order rules separately.
- [ ] Remove the signature-local `type` grammar and shared lexical reservation in the same cutover. Preserve `is`, `and` and `of` uses outside the replaced grammar.
- [ ] Update highlighting, shared identifier tests, standalone MON cases and lexical compatibility metadata. Migrate both `identity type A` and `render type Item is DISPLAY_TEXT` in `tests/cases/html_code_highlighting/`. Use `Element = {}` and `Item = DISPLAY_TEXT`, update their signatures and replace both `type` keyword assertions. Treat `A = {}` as a generic even though its name also passes trait casing. Exercise a `select` helper with a `type` parameter through declaration, import and named call. No spelling of `type` or `ANY` belongs in the shared reserved-word table.

**Validation:** declaration/word/visibility tests and real source fixtures. Confirm that no runtime statement, constant payload or bogus TypeId is produced for a generic declaration.

### Phase 2 - owner-local parameters, nominal order and public interfaces

**Primary owners:** type environment, signature resolution, nominal construction metadata, canonical identities, public projection and generated templates.

**Produces:** canonical per-owner parameters with explicit limits, stable nominal argument order and correctly projected public contracts.
- [ ] Add independent-owner, repeated-name and multi-instantiation tests before changing parameter registration.
- [ ] Build function parameter lists from declared signature references only. Use stable first-occurrence ordering and preserve ordinary type/return/error/access structure.
- [ ] Register each owner-local parameter independently of the reusable file-local declaration. Keep the declaration's source link for diagnostics without using it as the substitution identity across functions.
- [ ] Implement `TypeName of GenericNames = (common_fields : variants)` through the delivered Custom Type declaration owner using the file's reusable generics regardless of source order. Diagnose missing, duplicate, non-generic and unused list entries.
- [ ] Preserve explicit positional type application independently of field/variant order. Do not infer nominal list order from body scanning.
- [ ] In the same signature walk, resolve each direct input against the file's bound trait identity. Allocate the next owner-local slot without inserting a synthetic file binding. Reuse existing named slots only by resolved declaration. Preserve source spans for diagnostics. Keep each slot's position in canonical signatures, generic templates, generated requests and fingerprints. Compare equivalent named and direct forms by parameter relationships, never display names.
- [ ] Exercise T01-T06, including direct inputs in a signature interleaved with repeated named parameters. Confirm an anonymous slot does not become an independent generic on an aligned method.
- [ ] Carry limits into public interfaces, canonical generic keys, receiver contracts and imported template materialisation. Exported generic APIs must not export their reusable declaration symbols.
- [ ] Project the unrestricted limit without a trait ID. Check argument eligibility on local and imported calls. Never synthesise evidence for it.
- [ ] Check private-trait leakage independently from reusable-generic privacy. Preserve ordinary visible evidence and source-private implementation closure.
- [ ] Update aligned receiver binding to the nominal parameter contract. Reject extra receiver generics, concrete-instance methods and incompatible limit alignment.
- [ ] Preserve generic body annotations and reject body-only generic parameter creation. Do not interpret an ordinary local annotation as a new generic owner.
- [ ] Update fingerprints so parameter relationships and resolved limits are semantic. Local generic spelling and diagnostic spans must not become arbitrary backend identity inputs.
- [ ] Rebase and round-trip interfaces through independent source-package contexts with colliding names and local IDs. Failed projection leaves no partial published interface.

**Validation:** D15-D22, D25-D26 for traits, P01-P10, existing alias/nominal/receiver tests and generated-sidecar remap tests. Check field reorder versus parameter order with an observable construction/access result.

### Phase 3 - numeric families, operators and generic literals

**Primary owners:** compiler generic-limit classifier, canonical operator table, template body validation, numeric text/materialisation and trait-bound checking.

**Produces:** universally validated symbolic numeric operations and literal recipes with no inferred limit narrowing.
- [ ] Add the family inventory, exact-case and subset-forwarding tests. Canonicalise Dec/Dec0 once and preserve Byte/Char/Bool exclusion.
- [ ] Distinguish builtin families from canonical core and user traits in the limit representation. Use one membership/implication owner across source and trusted bindings.
- [ ] Check operator admissibility and its uniform result relationship against the authored family. Produce an existing parameter or concrete result, never a public computed type.
- [ ] Validate all intermediate operations. Reject mixed independent generic widths where no uniform result can be represented, even if a later comparison returns Bool.
- [ ] Preserve the operator rules in section 4.3, including integer real division, Dec scale/exponent rules, exact comparisons and per-operation F16 completion. Reuse the actual operator owner rather than a second approximate table.
- [ ] Validate raw literals against every admitted type using shared lexical/numeric rules. Retain spelling for selected-type materialisation and preserve direct F16/F32 rounding.
- [ ] Distinguish raw literals from typed constants and prior bindings. Reject an out-of-family literal at declaration time without shrinking the limit.
- [ ] Permit ordinary Bool combinations of comparison results without creating Boolean polymorphism or truthiness.
- [ ] Allow forwarding from numeric families to unrestricted parameters only in the valid direction. Keep the structural matcher, builtin casts and restrictions on numeric membership and cast targets.
- [ ] Add targeted counterexample diagnostics for unsupported operations, invalid result relationships and family-wide literal failure. Point to the declaration, limit and offending source operation where useful.

**Validation:** D26 for numeric families, L01-L24 and the preserved numeric suites. Compare each supported concrete specialisation's result type and behaviour with the corresponding ordinary concrete expression. Template validation must not instantiate every member.

### Phase 4 - concrete expected context and sibling inference

**Primary owners:** shared argument routing, generic calls/numeric-origin linking, pending completion, known shapes and generated request publication.

**Produces:** bounded order-independent completion of nested calls using independent concrete evidence.
- [ ] Add I01-I18 with both sibling orders and real runtime side effects before extending inference.
- [ ] Separate waiting for concrete expected context from numeric-origin state. Reuse retained call arguments and known structure without creating unrestricted inferred types.
- [ ] Collect ready sibling type facts and an independently known receiver, apply declared signature relationships and enqueue only dependent calls whose evidence changes.
- [ ] Forward the resulting concrete expected success type into the inner call with exact arity/shape. Repeat through nested declared relationships without examining callee bodies.
- [ ] Finish parameter compatibility, limits, ordinary trait evidence and error handling after the relevant types are selected. Concrete conflicts cannot trigger a type search or implicit conversion.
- [ ] Preserve numeric-origin later-use inference and the no-backwards-named-arithmetic rule. Keep cast target-to-source barriers and typed-binding families unchanged.
- [ ] Keep source evaluation order, authored propagation locations, receiver access, temporary lifetimes and error short-circuiting independent of analysis order.
- [ ] Complete each retained argument once. Remove obsolete eager rejection/scheduling paths rather than adding retry parsing.
- [ ] Preserve source request tickets, canonical instance keys, deduplication and failed-transaction rollback. No pending record or local inference ID may cross publication.
- [ ] Bound unresolved cycles and long dependency chains using the current resource policy and a deterministic annotation diagnostic. Do not search candidate specialisations to break them.

**Validation:** source calls, generic and non-generic outer callees, imported instances, return-only nested calls, fields and conditional result contexts, exact-once runtime traces and operation-count scaling probes.

### Phase 5 - contextual nominal construction and frontend migration gate

**Primary owners:** constructor receiving sites, common/payload fields and defaults, ordinary call validation, generic fixtures and documentation examples.

**Produces:** one final generic source surface with required nominal receiving applications and complete migrated frontend coverage.
- [ ] Add N01-N16 before removing argument-only nominal inference.
- [ ] Require a known explicitly applied nominal receiver before accepting generic construction. Permit independently resolved parameter/return/field/element contexts and symbolic applied receivers in valid generic bodies.
- [ ] Remove the path that selects a generic nominal instance solely from its constructor arguments. Retain shared argument routing, default checking and known-shape completion used by legitimate contexts.
- [ ] Preserve empty variants and empty containers with explicit types. Keep constructors distinct from aliases and from generic function calls returning concrete instances.
- [ ] Ensure nested constructors can wait for independently resolved sibling/outer context without using their own argument types as the forbidden fallback.
- [ ] Migrate replaced generic function, Custom Type and receiver headers through production-generated snippets, test sources, source packages, examples, docs and benchmark generators.
- [ ] For every removed constructor-inference fixture, retain its other contract assertions with explicit receiving types and add the corresponding intended rejection owner. Include the nested anonymous-child inference witness: supply the explicit enclosing nominal receiver while preserving contextual hidden-child construction, exact identity and generic specialisation.
- [ ] Recheck optional/multi-result calls, generic error parameters, cast evidence, public privacy, structural satisfaction and inactive validated bodies.
- [ ] Run the integrated frontend cutover gate, including the assertion-level ledger and relevant feature lanes. Remove old parser entry points, documentation and transitional metadata.

**Exit:** all new declaration/operator/call rules work through the real frontend, every old syntax occurrence has a classified disposition and no dual generic language remains.

### Phase 6 - trusted parametric binding declarations

**Primary owners:** external package declarations, canonical binding identity, call completion, target validation and call/effect lowering.

**Produces:** semantic parametric binding declarations and concrete instances sharing the normal frontend contracts.
- [ ] Add B01-B14 using test-only registered bindings before modifying Core Math.
- [ ] Extend the semantic binding signature with linked numeric parameters and explicit limits. Reuse source slot/type relationships rather than broadening the physical foreign ABI enum into a second Moth type system.
- [ ] Resolve concrete instances through existing generic/known-shape machinery. Keep one family classifier and one compatibility/evidence policy.
- [ ] Separate semantic instance identity from target implementation and adapter identity. Validate duplicate declarations, malformed mappings and missing implementations deterministically.
- [ ] Carry access, result provenance and uniform error slots into ordinary concrete HIR calls/invokes. Reuse external target paths before adding a new intrinsic representation.
- [ ] Preserve stable package identity through aliases, re-exports and independently compiled source generic wrappers. Do not special-case direct `@core/math` spelling in typing or code generation.
- [ ] Keep ordinary annotated bindings concrete and restricted. Test that user annotations cannot claim a trusted profile or numeric family parameter.
- [ ] Test typed error handling and a mathematically infallible instance of a uniformly fallible binding. Source signatures remain unchanged after optimisation.
- [ ] Propagate existing const-evaluation capability/refusal metadata without adding target-source evaluation or arbitrary callbacks.

**Validation:** compiler-registered binding tests, concrete call/return facts, target rejection, canonical interface transport and source-level wrappers across packages.

### Phase 7 - harden and hand off
- [ ] Complete every acceptance row in Section 10 with a primary owner and observed result.
- [ ] Exercise declaration reorder, same-named generics in different files, imported method evidence and public aliases/re-exports with independent identity domains.
- [ ] Test all accepted/rejected syntax in required constant/default, inactive branch and unreachable handler contexts. Validated dead code must not become unvalidated code.
- [ ] Test late failure-summary convergence and dead-handler pruning without leaking generic requests, helpers, target requirements or old proof facts.
- [ ] Add long waiting-call chains, sibling fan-out, ambiguous cycles and many independent generic bodies. Confirm deterministic completion and bounded storage without candidate enumeration.
- [ ] Verify target rejection never becomes silent JS fallback, a trap substitute or an unchecked numeric conversion.
- [ ] Check semantic registration with real target selection on the existing supported paths. Compile a second module using an independent family parameter and verify stable binding identity through a facade. Reject missing adapters for active work. Record B11 against existing annotations and repeat with WAT when available.
- [ ] Ensure the subsequent file-provider work can consume canonical instances, explicit adapter selection, typed errors and provenance without reopening signature inference or exposing a test registration in production.

## 9. Coverage migration protocol

### 9.1 Preserve semantic assertions through the syntax cutover

Create an assertion-level ledger under `tmp/generics/coverage-ledger.md` before editing existing fixtures. Include subsystem tests, generated source strings, public crate tests, integration cases, documentation examples and benchmark inputs. A fixture name or passing test count is not evidence that its original assertion survived.

| Ledger field | Required content |
|---|---|
| Original owner | File, case/test identity and inspected revision |
| Original contract | The value, type relationship, failure, source span, visibility or artifact property being asserted |
| Original configuration | Target, features, source/package layout and runtime versus constant path |
| Disposition | Preserve, adapt, split, consolidate, deliberately retire or retain as a capability rejection |
| Replacement | Exact test/case and assertion owner |
| Decision | The rule in this plan that justifies an intentional behaviour change |
| Evidence | Commands, executed scope, resulting tree and observed outcome |

Migrate existing generic syntax to explicit reusable declarations without weakening its relationships. Convert `type T` to `T = {}` and `type T is DISPLAY_TEXT` to `T = DISPLAY_TEXT`. The signature establishes the owner-local parameter. Use fresh names where one file's older functions declared unrelated same-spelled parameters with different limits. Never merge their identities merely to minimise line changes.

A fixture that previously succeeded through argument-only nominal inference changes in two ways. Preserve its original constructor, field, default, ownership or backend assertion using an explicit applied receiver, then add or identify a negative case for the now-rejected inference form. Replacing a whole successful construction test with a syntax rejection loses its previous coverage.

Old simultaneous-bound declarations are rejected. Preserve distinct operations through separate helpers or a named trait listing the required fields and methods. Check implication in both directions. Do not synthesise combinations or weaken the tested contract.

Keep tests for traits, `is` comparisons, Boolean `and`, concrete type aliases and ordinary compile-time `#` declarations that are unrelated to the removed generic syntax. A word search is a locator, not permission for a global replacement.

### 9.2 High-value existing owners

Refresh exact case IDs from the active manifest. These inspected paths and families are starting points rather than a complete future inventory.

| Existing owner or family | Migration obligation |
|---|---|
| `tests/cases/generic_fn_facade_private_impl_nested_success/` | Preserve nested private helper materialisation through a facade, with new file-local generic declarations in each provider file |
| `tests/cases/generic_fn_facade_direct_selection_success/` and its alias/namespace siblings | Preserve stable public callable identity independently of local import spelling |
| `tests/cases/generic_fn_facade_expected_result_collection_success/` | Preserve result-directed inference with an explicit concrete collection receiver |
| `tests/cases/generic_receiver_source_package_facade_success/` | Preserve aligned receiver parameters and package-owned nominal identity |
| `tests/cases/generic_fn_facade_private_receiver_nested_success/` | Preserve private receiver evidence and public trait visibility rather than importing reusable generic names |
| Generic constructor, named/default argument and concrete alias cases | Supply applied receivers while retaining routing, omitted-default and nominal identity assertions |
| Generic parameter conflict, body validation and value-use rejection cases | Keep typed reasons, both relevant source locations and the distinction between a declaration and an executable instance |
| `src/compiler_frontend/ast/generic_functions/tests/` | Preserve frozen syntax, canonical evidence, donor contexts and declaration/call-site diagnostic ownership |
| `src/build_system/tests/compile_project_frontend_tests/package_materialisation_tests.rs` or its moved test owner | Preserve real source-package compilation, nested request convergence, colliding source identities and failure-summary evidence |
| Numeric-origin and known-shape tests | Preserve late literal resolution, source-ordered receiver witnesses and the directed arithmetic barrier |
| Standalone lexical and MON suites | Preserve independent literal-data behaviour while shared reserved-name/highlighting policy changes |
| Benchmark manifests and source generators | Preserve equivalent work when replacing syntax, while measuring new inference and binding work separately |

The repository's test location rules govern moved tests. Do not create new multi-module pipeline tests under production owners merely because an older inspected test resides there.

### 9.3 Assertions and execution

Use real Moth integration programs for language and package behaviour. Use subsystem tests for invisible invariants such as parameter ownership, failed transaction rollback, compact range validity and absence of provisional IDs in durable metadata.

Preserve distinct outcomes: a source diagnostic, target-capability diagnostic, recoverable Error, fatal integrity failure and WebAssembly trap are not interchangeable. An expected rejected target is useful coverage when the corresponding contract is genuinely unsupported. It is not a substitute for the required scalar execution path.

Use exact integer/decimal values and binary bit patterns where meaningful. Tolerances belong to genuinely approximate unchanged Math operations, not min/max/clamp or integral abs. Preserve Math's documented unspecified zero-sign policy instead of choosing one backend's tie result as the new universal contract.

Use the existing exact, ordered and exact-once output assertions to catch repeated arguments, reordered calls, lost mutations and eager fallback evaluation. Retain negative tests for unused generic declarations with invalid limits, invalid public contracts and malformed imported implementation files even when runtime code is unreachable.

Group related matrix rows under a clear primary contract. Secondary coverage is justified by a different semantic stage, target or hidden invariant. Do not add one largely redundant fixture per table row. Run the suite inventory before and after migration and investigate lost assertions and newly weakened expectation modes.

## 10. Mandatory acceptance matrix

The matrix records required outcomes, not a count of new fixtures. Each row needs a primary owner and disposition in the coverage ledger. Example function names below stand for real declarations with the shown signatures, not new builtins. New source examples use the syntax in Sections 3 and 4.

### 10.0 Direct parameter acceptance

| ID | Case | Required result |
|---|---|---|
| T01 | Two direct occurrences of one trait with different conforming types | Independent parameters in source order |
| T02 | Same calls with one repeated named generic and matching result | Reject unequal concrete types, preserve equality on success |
| T03 | Direct, named, direct, repeated named, named result | Parameter indices 0, 1, 2, 1 and 1 survive import, alias and materialisation |
| T04 | Mutable direct slot, missing method in second argument or private public limit | Preserve ordinary access checks, locate the failing argument or exposure |
| T05 | Direct success/error, field, nested type, callback, requirement, receiver, const, foreign, defaulted, empty or numeric shorthand | Reject outside the agreed input grammar, preserve named forms |
| T06 | Equivalent independent named inputs vs direct inputs | Same relationships and ordinary static calls, no runtime trait values |

### 10.1 Declaration grammar and reusable identity

| ID | Case | Required result |
|---|---|---|
| D01 | `Item = {}` | File-private reusable declaration with a resolved empty limit and no runtime or folded value |
| D02 | `Number = NUMERIC` | Resolve the numeric family through the same declaration syntax |
| D03 | `Textual = DISPLAY_TEXT` with a forward or imported trait, compared with entry statements `count = 1` then `other = count` | Classify limits before naming, including fully uncased names. Emit no entry work for a generic. Resolve the earlier local in statement order |
| D04 | `Item #= {}`, `Item Type`, `Item #Type` or `Number #Type = NUMERIC` | Reject as generics. Preserve ordinary `value #Type = ...` with a declared concrete `Type` |
| D05 | Missing or unknown limit and ordinary entry-local self or forward reads | Diagnose missing syntax or an unresolved name. Preserve local read diagnostics. Never infer `{}` |
| D06 | Limit given as a concrete type, `none`, call, template or arbitrary expression | Cannot establish a generic. Validate ordinary value bindings by their own rules |
| D07 | Two limits separated by comma, `and` or `or` | Reject the one-limit V1 violation without a partial accepted declaration |
| D08 | Copy/alias attempts involving a reusable declaration | Reject `A = Number` and generic `as` forms, preserving concrete aliases separately |
| D09 | Generic declaration inside a function, closure, plain scope, template, config, field or export group | File-scope/file-private placement diagnostic with useful source context |
| D10 | Mutable generic declaration or later assignment | Reject runtime/mutation semantics, no reassigned metadata |
| D11 | Family spelling and ordinary names in other cases | Exact uppercase family recognition, no new lowercase/title-case reservation |
| D12 | `DEC`, `Dec`, `Decimal` and `DECIMAL` | Correct family/type distinction, existing Dec protection retained, latter names not newly reserved |
| D13 | Duplicate reusable names and collisions with visible types/traits | Existing no-shadowing rules and both declaration locations |
| D14 | Former `identity type T` header and old bound list | Reject retired grammar while accepting ordinary `type` identifiers and unrelated `is` and `and` uses |
| D15 | One generic name repeated in two parameters and the result | One shared owner-local parameter, equal exact types required per call |
| D16 | Two freshly declared names with identical limits | Independent parameters, equal and different concrete choices both permitted |
| D17 | One reusable name used in two different functions | Independent parameter owners and independent specialisations |
| D18 | One function called at two exact numeric types | Separate concrete instances, declaration remains non-concrete |
| D19 | A third generic name only in a return slot | Independent return parameter, not a computed common type |
| D20 | Generic referenced only inside a body, absent from its signature | Reject undeclared body parameter rather than change the public signature |
| D21 | Valid reusable declaration placed away from or after its consumer | Header/local ordering resolves metadata without an adjacency rule |
| D22 | Generic declarations in `@mod.moth`, `@package.moth` and ordinary source files | Admit the metadata without root runtime activity or leaked generic symbols. A value binding in a facade still fails the runtime placement check |
| D23 | Moth and MON identifiers `type`, `Type`, `TYPE`, `_type`, `any`, `Any`, `_ANY` and `ANY` | Apply ordinary naming and shadowing. Neither language reserves `ANY` as a builtin |
| D24 | `A = {}`, a comment-only head, `Marker = ()`, an empty callback signature and `ANY = {show {This}}` | First two declare unrestricted generics, then a nominal type, a callback and an ordinary nonempty trait. No marker classification by case |
| D25 | Local and imported functions using `Item = {}` with a scalar, collection and named type containing hidden children. Also import a function whose signature uses both `Item` and a separate `Convertible` declared with `Convertible = CASTABLE_TO_STRING` | Preserve exact types. Require evidence only for the cast trait and reject missing conversion evidence. Reject a standalone hidden argument |
| D26 | Forward a trait or numeric parameter to an unrestricted slot and reverse the direction | Only the first direction succeeds without extra guarantees |

### 10.2 Public contracts and cross-package ownership

| ID | Case | Required result |
|---|---|---|
| P01 | Exported functions using file-private `{}` and numeric generics | Publish callable-owned parameters and canonical limits without the reusable symbols |
| P02 | Import/select/re-export the reusable generic itself | Reject even between files of one module |
| P03 | Two files both declaring `Number = NUMERIC` | No collision or shared substitution across their file-local declarations |
| P04 | Public callable with a private ordinary trait limit | Public-surface leak diagnostic, no concealment through generic privacy |
| P05 | Imported public trait used as a local generic's single limit | Use the canonical imported requirements and actual value-carried method surface |
| P06 | Facade aliases and chained re-exports of generic callables/nominals | Preserve canonical owner, parameter order and limits independently of spelling |
| P07 | Provider/requester files with colliding local TypeIds and source names | Rebased canonical identities and correct donor/call diagnostic labels |
| P08 | Public body-only edit versus declared limit edit | Body-only change preserves signature facts, limit change affects the public contract |
| P09 | Failed source or generated materialisation | No partial public interface, reusable symbol export or sidecar publication |
| P10 | Aligned generic receiver through a package facade | Nominal-owned parameters and evidence remain aligned, no extra method parameter owner |

### 10.3 Numeric limits, universal operator typing and literals

| ID | Case | Required result |
|---|---|---|
| L01 | Complete membership of all eight named families | Exact approved fixed types/scales and alias identity, no Byte/Char/Bool leakage |
| L02 | User attempts to implement, redefine or extend a numeric family | Reject without structural or method-shape conformance |
| L03 | unrestricted parameter used for arithmetic or ordering | Diagnose the unsupported operation. Never infer a narrower limit |
| L04 | One NUMERIC parameter used twice by `+`, `-` or `*` with result T | Validate the uniform T relationship and normal possible failure |
| L05 | Same INTEGER parameter with `/` | Concrete F64 result, rejecting a promised T result |
| L06 | Same INTEGER parameter with `//`, `%` or `^` | Uniform T result with established divisor/exponent failures |
| L07 | Same FLOAT parameter with `/` and attempted `//` | T real division succeeds, integer division rejects |
| L08 | Same DEC parameter with `/` or `//` | Reject universally invalid family operation, accounting for scale zero versus positive scales |
| L09 | Same DEC parameter with `%` and with exponent I32 | Preserve scale-specific remainder and approved I32 exponent result relationship |
| L10 | Same NUMERIC parameter with unary minus or same-type exponentiation | Reject where admitted unsigned/decimal members violate the required operation contract |
| L11 | Same SIGNED_INTEGER or FLOAT parameter with unary minus | Same-type result, including narrow overflow/rounding rules |
| L12 | Independent INTEGER parameters in comparisons | Bool result and exact signed/unsigned extrema ordering |
| L13 | Independent SIGNED_INTEGER parameters in addition | Reject computed result relationship even though every pair has a concrete operation |
| L14 | Rejected varying arithmetic used inside a comparison | Reject the intermediate computation, not only inspect final Bool |
| L15 | SIGNED_INTEGER parameter with concrete I64 arithmetic operand | Concrete I64 result when the complete declared family proves that relationship |
| L16 | Concrete mixed-width operations inside a generic body | Apply section 4.3 even inside a generic function |
| L17 | Comparisons combined by `and`, `or` and `not` | Normal Bool result and short-circuit evaluation, no numeric truthiness |
| L18 | Passing a narrower family to a callee with a broader family | Prove declared family inclusion without source conjunction or body inspection |
| L19 | Passing NUMERIC to a FLOAT-limited callee without a narrower declaration | Reject at template validation, never select types from downstream requirements |
| L20 | Generic-context `1`, INTEGER `127` and INTEGER `128`/`256` | Universal success for valid leaves and an I8 range counterexample for invalid ones |
| L21 | INT_16_PLUS `1_000` and INT_32_PLUS `1_000_000` | Universal literal materialisation, arithmetic still checked in each selected type |
| L22 | FLOAT `0.1` and a literal overflowing F16 but not F32 | Precision-specific legal rounding in the first case, declaration rejection in the second |
| L23 | DEC `0.5`, NUMERIC `0.5` and a generic body returning `1` as `Item` under `Item = {}` | Reject according to scale, spelling or absent numeric guarantee without narrowing limits |
| L24 | Concrete binding/literal distinction and generic cast target attempt | Bound constants retain exact types, raw literal recipes stay contextual, generic cast targets remain excluded |

Exercise L04 separately with `I8`, `U8` and `F16`. Exercise L11 with `I8` and `F16`. Use `U8` as a counterexample for L10 because unsigned negation is invalid, even for zero. Checking only `I32` and `F64` misses these cases. Test ordinary trait limits separately from families, including method dispatch, a missing conformance and the absence of numeric operator permission.

### 10.4 Bounded call completion

| ID | Case | Required result |
|---|---|---|
| I01 | Concrete-return inner call passed to an identity generic | Resolve outward without requiring a named intermediate |
| I02 | Generic call with explicit immediate result receiver | Substitute missing parameters from the declared result relationship |
| I03 | `consume(empty())` with concrete `[I32]` parameter | Forward the concrete expected type into the nested call |
| I04 | `pick(empty(), known)` with known `[I32]` | Complete the waiting argument from independently established sibling type |
| I05 | I04 with arguments reversed | Same inferred types and diagnostics, source-order runtime evaluation |
| I06 | `pick(empty(), empty())` with no receiver | Annotation diagnostic, no default for a nonexistent numeric origin |
| I07 | I06 with explicit `[I32]` result receiver | Resolve both nested calls from concrete expected context |
| I08 | Existing `identity(1)` followed by direct U64 use | Preserve numeric-origin sharing and one completed concrete instance |
| I09 | Multiple pending numeric call arguments plus independent concrete witnesses | Complete permitted relationships before defaults, with no first-use winner |
| I10 | Conflicting concrete siblings or concrete argument/result expectations | Type conflict, no implicit promotion or candidate choice |
| I11 | Cast around a pending generic result | Target does not constrain the source and cannot invent a missing generic argument |
| I12 | Limit/evidence/backend availability appears to favour a type | Resolve independently, then validate or diagnose without type search |
| I13 | Long nested chain with one independently concrete receiver | Bounded readiness propagation, each argument parsed once |
| I14 | Waiting calls with cyclic or absent evidence | Deterministic annotation diagnostic rather than nontermination or speculative specialisation |
| I15 | Named arguments/defaults and compatible receiver-method calls | Preserve existing slot routing, required defaults and receiver alignment |
| I16 | Effectful arguments and an early failure among waiting calls | Source order, exactly once and correct short-circuit failure continuation |
| I17 | Generic-to-generic symbolic forwarding during template validation | No premature concrete requirement and no executable instance publication |
| I18 | Failed/pruned call completion and recursive distinct instance shapes | No stranded tickets or leaked IDs, retained recursion/resource policy and useful diagnostics |

For I03-I07, use a real generic `empty` returning `[Item]` and a real source `pick` relating its arguments/result. These cases do not allow an untyped empty literal to become a generic variable outside the call-owned receiving rule.

### 10.5 Nominal declarations and construction

| ID | Case | Required result |
|---|---|---|
| N01 | `Pair of First, Second = ...` | Explicit ordered nominal parameter list bound to existing reusable declarations |
| N02 | `Maybe of Item = (: ...)` | Ordered parameters on a variant-bearing Custom Type |
| N03 | Bare `Pair First, Second` or old `Pair type ...` declaration | Reject replaced declaration spelling |
| N04 | Missing, duplicate, non-generic or unused listed parameter | Precise nominal declaration diagnostic |
| N05 | Reorder fields while keeping the `of` list unchanged | Stable type-argument interpretation and public parameter identity |
| N06 | Explicit `Pair of I32, String` receiving a constructor | Correct exact fields and ordinary argument routing |
| N07 | Unannotated Pair construction using already typed arguments | Reject argument-only generic constructor inference |
| N08 | Concrete parameter, return, field, element or default as receiver | Permit the constructor through that existing explicit applied type |
| N09 | Payload-free generic choice variant with/without applied receiver | Resolve from the explicit type or diagnose missing context |
| N10 | Concrete type alias used as receiver | Resolve transparently while alias remains non-callable |
| N11 | Symbolic `Pair of First, Second` receiver in an established generic body | Validate declared parameter relationships and specialise concretely later |
| N12 | Generic constructor nested under an unresolved outer generic parameter | Wait for permitted concrete/applied receiver, never infer its own type from payloads |
| N13 | Function returning a fully determined generic instance | Ordinary inferred local result remains valid, distinct from bare construction |
| N14 | Applied nominal with independent/repeated reusable parameters | Preserve equality/independence and exact nominal identity |
| N15 | Nested inline `of`, partial application and reusable-generic alias attempts | Preserve existing restrictions, no incidental type-level language |
| N16 | Generic receiver aligned list versus extra/changed/concrete-instance list | Accept aligned ownership and reject unsupported receiver extensions |

### 10.6 Trusted parametric binding contracts

| ID | Case | Required result |
|---|---|---|
| B01 | Scalar-parametric binding with repeated T inputs/result | One semantic declaration and correctly linked exact type substitution |
| B02 | Concrete supporting Bool/I32 slots and uniform Error slot | Ordinary ordered signature semantics, no fabricated aggregate type |
| B03 | Numeric scalar versus its physical carrier, including Dec | Keep semantic identity separate from ABI and runtime representation |
| B04 | Unsupported container-parametric signature | Reject the new binding shape without restricting legal Moth-source generics |
| B05 | Source generic calls the Core binding with a provably compatible limit | Validate from declared contracts and materialise only requested concrete instances |
| B06 | Duplicate/overlapping implementation entries for a concrete instance | Registration failure, no overload priority or insertion-order winner |
| B07 | Same canonical instance imported through multiple aliases/modules | Deduplicate semantic instance and emitted helper requirements |
| B08 | Same semantic type on different physical targets | Same source contract, separate validated implementation/ABI facts |
| B09 | Unsupported reachable instance versus a valid inactive instance | Accurate target gating from final executable work, without changing source eligibility |
| B10 | Failure after a provisional instance was reserved | Atomic rollback and no partial public binding registry result |
| B11 | File annotation tries to select privileged limits/adapters | Reject forged privileges rather than trust spelling or file location |
| B12 | Return provenance for selection of an input-backed Dec value | Correct alias/retention facts and valid use after caller bindings end |
| B13 | Declared Error slot on an infallible mathematical specialisation | Call handling remains mandatory, physical optimisation does not erase the contract |
| B14 | Instance signature/limit changes and implementation-only changes | Correct public versus implementation/runtime invalidation, no source-local IDs in keys |

### 10.7 Cross-cutting regression obligations

Beyond the named rows, preserve these properties wherever the new paths touch them:

- Both branches of ordinary static control flow and unreachable catch handlers receive the required source/type validation before executable work is pruned.
- Inactive generic calls produce no durable executable request, target capability or helper after the correct summary-convergence boundary.
- Published HIR, borrow/proof tables and link facts remain paired to the same final immutable executable after any rewrite.
- Generic limits remain separate from builtin `must` execution constraints, future mathematical specifications, runtime Bool tests and source-visible physical target predicates.
- Map keys, anonymous custom values, callback slots and fixed capacities retain their independent eligibility rules. Preserve the declared input types, access, result and retention destination when specialising a callback slot. A numeric family does not automatically admit generic map keys or previously forbidden anonymous shapes.
- Native result-slot arity, Never/terminality, optional handling and structural matching retain their permanent contracts.
- Matching source semantics on debug/release and supported targets produces the same accepted types and specified values. Optional optimisation cannot remove a declared error-handling requirement.

## 11. Required documentation and roadmap edits

- [ ] Verify the Traits guide and record measured support in the progress matrix at this cutover. Show two independent direct arguments, one linked named result and an excluded bare return. Distinguish unsupported positions from accepted syntax awaiting implementation. Verify the same restrictions in Basic and Advanced examples, diagnostics, the cheatsheet and editor samples.

### 11.1 Permanent semantic and architecture owners

Verify final contracts in their permanent owners during Phase 0. Fill any gaps and keep implementation claims in the progress matrices. Migrate teaching examples as the executable syntax becomes available. The plan is a temporary delivery owner, not a permanent second language reference.

| Owner | Required edit |
|---|---|
| `docs/docs/generics/generic-declarations.mtf` and its Basic companion | One `Name = LIMIT` declaration form, explicit `{}`, file privacy and near-use style guidance |
| `docs/docs/generics/generic-inference.mtf` and its Basic companion | Explain immediate concrete receivers, sibling evidence, numeric-origin sharing, unresolved calls and the exact absence of body/trait/backend type search |
| `docs/docs/generics/type-application.mtf` | Distinguish nominal `of` parameter introduction from applied type use, preserve ordered arguments and document required constructor receiving context |
| `docs/docs/generics/generic-instances.mtf` | Owner-local parameter identity, independent instances, aligned receiver methods, explicit construction and public nominal contracts |
| `docs/docs/generics/generic-limits.mtf` | Empty limit `{}`, eight exact-case numeric families, ordinary traits, universal operation and literal rules and V1 exclusions |
| Generic `@entry.moth` and Basic page composition | Present the learning sequence below and link the detailed rules without duplicating a second capability catalogue |
| `docs/docs/traits/generic-trait-bounds.mtf` and relevant trait pages | Explain direct inputs, repeated named slots, structural forwarding and closed families |
| Custom Type, function and receiver references | Reusable generic headers on the existing unified declarations, applied constructor receivers, signature-derived function parameters and aligned receivers. Preserve hidden-child identity, recursive inline defaults and named pattern access. |
| `docs/docs/aliases/type-aliases.mtf` | Preserve concrete aliases and explain that reusable generic copying/aliasing is excluded, with no reversal of ordinary alias syntax |
| Binding and constant references | Distinguish generic metadata declared with `=` from runtime bindings and ordinary `#` constants |
| Numeric, cast and error references | Show generic uses of existing exact semantics without changing the operator rules in section 4.3, generic-cast exclusions or ordinary explicit call-error handling |
| `docs/docs/design-scope/deferred-and-outside-scope.mtf` | Check Numeric and generic extensions against the precise capability and inference limits. Keep coverage in Progress and open extensions in the roadmap |
| `docs/docs/design-scope/excluded-language-families.mtf` | Narrow previous blanket exclusions only for this closed design, retaining user-defined type-set languages, generic aliases, reflection, body-inferred limits, operator overloading and conditional error signatures as excluded/outside this work |
| `docs/compiler-design-overview.md` | Generic declaration preparation, limit checking, concrete call readiness, source versus binding instantiation, canonical identities and fully typed HIR handoff |
| Routed memory/call/ABI references | Scalar binding access and return provenance, especially Dec selection, explicit Wasm adapters and the ordinary-versus-trusted boundary |
| `docs/developer-docs/language/overview.mtf` and compiler/build teaching pages | Route to the new permanent owners and remove stale signature-local generic examples |
| `docs/docs/cheatsheet/moth-language-cheatsheet.mtf` | Compact complete examples for declarations, numeric limits, Pair/Maybe `of`, contextual calls and rejected shorthand, with no implementation-status clutter |
| Both progress matrices | Distinguish accepted syntax, implemented limits/inference, Core binding support, actual JS/WAT execution and unsupported representation/target cases |
| Standalone lexical/MON documentation and tests | Restore ordinary `type` names and preserve ordinary `ANY` identifiers in both languages |
| Highlighter, editor grammar, source-word tables and docs code blocks | Remove `type` keyword styling. Cover empty limits, families, direct trait inputs and `of` without semantic inference in the formatter |
| `README.md`, contributor/agent routes, examples, scaffolds and `index.md` | Correct changed syntax and real owner paths, preserving unrelated project guidance |

Preserve ordinary trait declaration/conformance terminology where it remains accurate. The public generic restriction is called a **limit**, while existing Rust owner names containing `bound` may remain when renaming them would add churn without clarifying a changed responsibility.

### 11.2 Required teaching sequence

Expand generic documentation with complete examples rather than only a new syntax table. Each example must show or identify the declarations and receiving contracts that make it valid.

1. An identity function using `Item = {}`, called for a concrete integer and a string. Explain that the declaration remains reusable.
2. A same-name two-parameter function and a conflicting-type call. Contrast it with two fresh names that can select different types or the same type.
3. Reuse one numeric declaration in several functions without sharing their concrete instantiations. Show a fresh nearby declaration with the same limit as a readability alternative.
4. NUMERIC addition with Error!, INTEGER real division returning F64, FLOAT division and a universally invalid operation rejected at the generic declaration.
5. Literal `1` under NUMERIC, rejected INTEGER `256`, accepted INT_16_PLUS `1_000` and accepted INT_32_PLUS `1_000_000`. Explain literal representability separately from arithmetic overflow and algorithmic precision.
6. A Pair and a payload-free Maybe variant with ordered `of` parameters and explicit applied receiving types. Show the rejected argument-only constructor form next to its correction.
7. A generic function returning `Pair of First, Second`, distinguishing its inferred call result from a direct untyped constructor.
8. A nested `empty()` call solved by a concrete outer parameter and both sibling argument orders. Show the unresolved double-empty form and annotation correction.
9. A small provider/consumer package example. The provider exports a generic function, the consumer calls it, and neither imports the provider's reusable generic declaration.

Show file-local generic privacy and the distinction between `Item = {}` and an ordinary constant in the Basic material. Keep deeper result-relation restrictions and ABI details in focused advanced sections.

### 11.3 Generated documentation and status honesty

Rebuild generated documentation through the compiler and inspect links, code blocks, page composition and obsolete syntax. Never edit release HTML by hand.

At early documentation checkpoints, clearly separate final approved design from current executable support. A syntax migration example is not proof that a parser/backend supports it. Progress rows name actual source tests, metadata checks and target execution or rejection, not the intended family membership alone.

Where changing this work materially invalidates an existing audit row, mark it stale under the audit policy. An implementation review cannot claim a new completed structured audit.

## 12. Validation and scaling

| Checkpoint | Required evidence |
|---|---|
| One implementation work package | Focused failing regression/probe, the minimal implementation, matching passing tests and affected crate check |
| Public identity, call-completion or ABI change | Relevant real multi-file/package integration plus subsystem invariant tests |
| Major integrated feature boundary | `just validate` plus affected lanes outside its current scope |
| Shared lexical, source-kind or standalone API impact | Package-scoped lexical/MON tests and current feature/platform lanes |
| Documentation-only branch checkpoint | Current documentation build and source/generated diff review |
| Final main-bound implementation | `just validate-full` on the final integrated tree plus any required affected opt-in lanes |

### Performance baselines and scaling

Preserve two cohorts:

1. Existing generic programs, mechanically migrated with equivalent semantics.
2. New context-forwarding and reusable-declaration workloads.

An argument-inferred constructor changed to an explicit receiver can remove work. Record that adaptation rather than attributing the difference entirely to faster generic inference.

Use at least five independent matched final measurements on the same machine, toolchain, feature/profile, concurrency and cache policy, following the repository's current benchmark methodology. Preserve raw logs outside committed source. Existing historical generic scaling exceptions remain historical evidence, not permission to loosen a regression budget.

Required workload shapes include:

| Shape | Cost or invariant to measure |
|---|---|
| One file-private generic reused by many functions | No shared concrete state and no repeated cloning of the complete reusable declaration |
| Many files with same-spelled private declarations | Linear ownership/binding work and stable identities under parallel schedules |
| Long nested waiting-call chain with one concrete witness | No repeated parsing or full-chain rescans for every readiness change |
| Sibling fan-out and reordered concrete witnesses | Bounded dependency updates and deterministic conflict selection |
| Ambiguous cycles without numeric origins | Timely annotation failure, no speculative candidate enumeration |
| Many NUMERIC operations and Dec scales | Shared family/operator/literal validation, no Cartesian product of all concrete instantiations |
| Repeated concrete source and Core calls | Canonical instance/helper deduplication with no per-use signature cloning |
| Large retained but inactive generic branches/handlers | Correct release of provisional work and no output/helper growth |
| Concrete non-generic program | No general solver overhead imposed on unrelated calls or expressions |

Measure signature binding, limit validation, known-shape substitution, pending call storage, readiness updates, template validation, concrete materialisation and publication independently where existing counters permit. Include allocation and retained-capacity costs, store destruction, helper preparation and final output bytes rather than only record size or one microbenchmark.

Use deterministic operation-count invariants to protect known algorithmic bounds. Do not add machine-dependent wall-clock assertions to correctness tests. Complexity claims must account for the actual dependency graph and emitted unique instances, not only the number of source statements.

A repeatable slowdown above the repository's current materiality threshold requires investigation. The inspected expression protocol uses 5% as a material representative-case regression, with smaller repeated regressions still requiring explanation. Preserve the stricter activation-time policy if it changes. Do not reset baselines, expand budgets or drop adverse workloads to make the plan pass.

## Final Slice review

- [ ] Close all D, T, P, L, I, N and B acceptance rows. Search the source, lexical tables, MON, fixtures, generated inputs and editor grammar for old introducers, special handling of `ANY`, inferred nominal construction and obsolete evidence checks. Retain intentional negatives.
- [ ] Keep permanent references and examples current. Record supported semantic registration separately from file-backed execution. Hand off exact numeric widths, Dec provenance, limits and errors to future consumers. Keep generic container bindings, computed families and conditional error channels outside scope.
- [ ] Run the validation guide's feature, integration, performance and final gates for the resulting tree. Record actual outcomes, coverage and unresolved target restrictions. Delete this plan and its roadmap entry in the completion commit. Finish with the repository Slice review.
