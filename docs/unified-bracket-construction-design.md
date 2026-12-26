# Unified Bracket Construction for Moth

This document follows construction from the source rules through typing,
constant evaluation, storage and lowering. The [integration cases](../tests/cases/manifest.toml)
and [MON parity tests](../src/compiler_tests/mon_syntax_parity/) exercise
the shared notation and its source-specific boundaries.

Sections 10-12 define structural composition with [slots](docs/templates/template-slots.mtf), [slot loops](docs/templates/slot-loops.mtf) and [template directives](docs/template-directives/template-directives.mtf). The later [comment migration](constraint-and-structured-comments-design.md) has its own schedule.

## Purpose

Unify text templates, collection literals and map literals around square brackets. Ordered construction gains typed splicing, structural control flow and slots without creating a new runtime value category. Maps keep their separate keyed semantics.

The motivating uses are binary data, ordinary sequence construction and package-defined UI trees. A package can choose its component representation and explicitly render it to `String`. The compiler does not privilege a component system.

Read sections 1-5 for construction and inference, 6-9 for evaluation and collection contracts and 10-14 for slots, wrappers and HTML. Part II describes compiler ownership. The cutover is complete, so sections 25, 26 and Part III are a record of how it was staged and checked. Examples are independent unless connected explicitly.

## Surrounding source syntax

[Moth Final Surface Syntax](moth-surface-syntax-design.md) covers the surrounding grammar and points to its canonical references. These boundaries matter when parsing brackets.

- Named functions use `name {parameters -> results: body}`. Callback receiving signatures are head-only braces and contextual closures use `{names: body}`. Closure execution has separate capture, retention and runtime requirements.
- Traits use `TRAIT = {method {This -> Result},}` and empty markers use `MARKER = {}`. Calls and constructors retain parentheses. Custom Types use `Name = (common fields : variants)` with the mandatory variant separator, nominal anonymous children and declaration-owned defaults.
- Statement controls put their headers before their body braces, as in `if condition { ... }`, `loop source |names| { ... }` and `catch |err| { ... }`. Matches have logical-line `case` arms, and binary `else:` stays inside the same brace pair. Subjectless `if { ... }` uses `case` for ordered predicates or `when` for fair channel offers. Only the latter is statement-only and permits an omitted fallback. Channels owns readiness and execution. Plain `{ ... }` scopes have no head separator. `$region name` labels each directly owned body of an eligible runtime statement under the declared-region contract.
- Pipes bind contextual pattern, loop and catch captures. Exclusive ranges use `to` and inclusive ranges use `through`, leaving `&` unassigned. Hard naming follows structural classification. Ordinary constants use snake_case. Every runtime anonymous literal node requires an established receiving type recursively. Const anonymous literals can still create identities that later materialise at runtime.
- Bracket template controls retain their own heads. The headerless statement form `loop { ... }` does not enable `[loop: ...]`. Braces in raw text and embedded languages retain their literal meaning.

## Part I - Language rules and worked examples

### 1. One construction surface

In type position, write `[T]` for a growable collection, `[N T]` for a collection with maximum capacity `N` and `[K = V]` for a map. In value position, a direct keyed entry establishes a map. Other ordinary items build an ordered collection. A template adds structural composition to this surface.

Use the role of each contribution to decide what it adds. A colon starts a body. It never changes the meaning of ordinary construction items before it.

| Position | One contribution to a result or slot of type `[T]` |
| --- | --- |
| Ordinary head item | Store one `T`, even when `T` is a collection. |
| Ordinary head item `..xs` | Expand one level of `xs` in order. Each member must fit `T`. |
| Body child | A `T` contributes one element. A `[T]` contributes its elements. |
| Slot argument | Route one whole contribution to one key. Use the body's composition rule with that key's receiving type. Reject a direct `..` on the argument. |

Resolve the roles from declared types and receiving contracts before generic specialisation. A `T` contribution remains one element when `T` later becomes a collection. A spread neither deep-copies elements nor spreads call arguments or merges maps. Preserve authored evaluation order and capture membership at the spread site before later effects. Keep ordinary access, sharing, failure and capacity rules.

```moth
first = "Moth"
second = "docs"
parts = [first, second]                 -- [String], two texts
page = [..first, ..second]              -- String, "Mothdocs"
more = [..parts]                        -- [String], still two texts
message String = [..first: [second]!]   -- "Moth docs!"
labels [String] = [first:[second]]      -- two texts
```

An ordinary `[page]` constructs a singleton `[String]`. Use `[..page]` to emit the completed text as a direct HTML entry fragment. In a body, `[page]` contributes the expression `page` to that body. A bare body child requires a single expression. Both `[a, b]` and `[..a]` are invalid in that position. Use `[a]` to let the body compose a collection or `[[..a]]` to construct fresh membership before insertion. Use `[a][b]` for two children, `[:[a][b]]` for one composed child or `[[a, b]]` to supply a single collection expression where its type fits. Preserve argument boundaries for routing. Once composed, a collection loop visits elements.

Without an established receiver, an ordinary head item supplies its type, a spread supplies its element type and a body child supplies its scalar type or immediate element type. Non-whitespace raw text establishes character content. Never search deeper levels to make conflicting evidence fit. For example, with `row [I32]` and `matrix [[I32]]`, `[:[row][matrix]]` needs an explicit receiving type. Under `[[I32]]`, the row contributes one element and the matrix contributes its rows.

### 2. Type evidence and receiving contexts

An immediate binding, assignment, parameter, return, field, default or collection entry can guide a fresh construction. A known wrapper supplies an output contract and receiving types for its slots. A formatter establishes character output. An annotation cannot reinterpret an existing value or change the number of levels that a spread opens.

```moth
set_title([.."Moth", .." Patterns"]) -- parameter String
set_tags(["Moth", "Patterns"])       -- parameter [String]
numbers = [1, 2]
set_title(numbers)                   -- incompatible [I32]
```

Resolve the immediate construction as a unit, independent of operand order. A later use cannot change a declaration's shape. The existing body-local numeric rules can still resolve raw leaves to exact types including `Byte` and `U64`. Already typed values keep their types. Reject conflicting or insufficient evidence without trying conversions, changing nesting depth or consulting the target or build profile.

`String` is Moth's predefined transparent alias for `[Char]`. Use `String` for text and `[Char]` when explaining the element type. A list of texts is `[String]`, equivalently `[[Char]]`.

```moth
letters [Char] = ['H', 'i']
text String = letters
words [String] = ["Hello", text]
same_words = [..words]        -- two texts
joined = [..text, ..letters]  -- "HiHi"
```

The binding `text` uses ordinary shared access. Both names refer to the same collection. Quoted literals, completed text templates and growable character collections have the same type regardless of construction. Specialised storage and operations preserve ordinary collection behaviour. Logical length counts Unicode scalars. Fixed-capacity `[N Char]` keeps its own type.

### 3. Empty constructions

Write `[]` with a known collection type, `""` for empty text and `[=]` with a known map type. An ordinary colon must introduce body content. Reject `[:]` even at a known binding, return, argument, field, slot or HTML entry receiver. Reject a redundant empty body after ordinary head items, including `[..page:]`. Apply this check to authored contributions after determining the receiving role and handling layout. Never test the length of the computed result.

```moth
numbers [I32] = []
bytes [Byte] = []
text = ""
fragment = [..page]
bad [I32] = [:]          -- use []
bad_text String = [:]    -- use ""
redundant = [..page:]    -- use [..page]
```

When the colon performs a structural operation, preserve it. In `[card:]` it applies the wrapper without supplying the default slot. In `[in title:]` it explicitly supplies an empty named insert. Layout discarded by the receiving rules is not content. Preserve actual whitespace characters contributed under the text or formatter contract. A selected empty value, including `[""]` in a body, remains a contribution. A valid child can also emit no elements after selection or iteration.

An ordinary nested `[:]` supplies no value to the receiving body. Diagnose the unsupported empty body even when there is only one possible element type.

```moth
no_rows [[I32]] = []           -- entire result, zero rows
one_row [[I32]] = [:[]]        -- one empty row
one_more [[I32]] = [[]]        -- same value in an ordinary head
missing_row [[I32]] = [:[:]]   -- suggest removing the inner colon
missing [I32] = [:[1][:]]      -- no empty I32 exists
words [String] = [:[""]]       -- one explicitly empty text
```

Point to the inner colon. Suggest `[]` for one empty row only when an empty collection can fill the receiving element type. For an integer element, suggest supplying an integer or omitting the child. Preserve `[card:]` and `[in title:]`. An explicit value that happens to be empty, a false condition and a loop with zero iterations follow their own presence and wrapping rules. For an ordinary nonempty head in a body, preserve collection construction in a repair. For example, replace a nested `[1:]` with `[[1]]` to contribute a singleton row. Deleting just that colon would interpolate an integer.

A sibling can establish a missing type in either order. Both `[[], [1, 2]]` and `[[1, 2], []]` construct a `[[I32]]`. The expression `[[]]` alone lacks element evidence. A completed empty value at an optional receiver is present. Only `none` denotes absence. Even with a map receiver, `[]` is a collection. The empty map `[=]` needs both key and value types. Section 8 covers fixed bindings.

### 4. Heads and bodies

Raw body text contributes characters. In a non-character body, discard formatting layout and reject other raw text. Nested templates can still build text as an element. A body does not introduce a second expression parser.

```moth
invalid [I32] = [:0 1 2]           -- raw text cannot supply integers
numbers [I32] = [:[0][1][2]]
names = ["Priya", "Rob"]
greetings [String] = [loop names |name|:
    [:Hello, [name]!]
]
```

An ordinary nested template produces its own collection. Determine the child's output from its own contributions or established contract, then compose that value once at the parent. A child `[:[1][2]]` produces an integer collection. A body receiving `[I32]` takes its two integers. A body receiving `[[I32]]` takes one row. Never reinterpret the child's contents to find a match.

A structural `if` or `loop` passes the receiving context to its selected body. It adds no dimension. In `rows [[I32]] = [loop 0 to 3 |i|:[:[i][i + 1]]]` each iteration contributes one row. Route the aggregate as one contribution before composing its elements. Preserve that distinction during folding. A wrapper or formatter sharing a control head keeps its own contract.

Establish a text receiver before formatting a value. A declared `String` (or `[Char]`) destination, text slot, text formatter or non-whitespace raw body text can establish that context. Check the entire immediate body for raw text before checking its interpolations. In a text body or a text slot, insert a `Char` directly, compose a `String` directly and format `Bool`, fixed-width integers, binary floats and decimal values with the existing builtin rules. Composing a fixed character buffer reads its elements, subject to the ordinary capacity rules. `Byte`, `Error` and optional values do not acquire automatic formatting. Formatting an integer contributes its written digits. It never treats the integer as a character code.

An ordinary head item must fit the element type, even when the construction has a text body. Formatting cannot resolve conflicting inference evidence. A text-valued sibling alone cannot turn an incompatible sibling into text. Apply the same rule in const evaluation and runtime lowering.

Keep builtin interpolation separate from explicit `cast`. Interpolation supplies no target to a bare `cast` expression. A named Custom Type can explicitly convert to `String` through `CASTABLE_TO_STRING`. Conformance alone never invokes user code during interpolation. The frontend needs no trait lookup for builtin formatting.

The built-in `String` alias occupies its name in Moth under the usual no-shadowing rule. It creates no constructor and no lexical reservation. Names such as `string` and `_string` follow the ordinary naming rules. MON accepts all three spellings as data names. `CASTABLE_TO_STRING` and `to_string` target the same type under either spelling.

### 5. Spreading, nesting and collection identity

```moth
first = [1, 2]
second = [3, 4]
rows = [first, second]          -- two existing rows
flat = [..first, ..second]      -- four integers
one_row = [[..first, ..second]] -- one fresh row of four integers
retained = [..rows]             -- fresh outer membership, existing rows
maps = [["Priya" = 10], ["Rob" = 8]]
```

An ordinary head stores one element regardless of how it was produced. A map or a completed nested template can be that element. Grouping parentheses cannot change this rule. With a row of type `[I32]`, `[row]` retains the row, `[[..row]]` builds fresh inner membership and `[[row]]` adds a further dimension. An existing collection has the same rules as a literal or a generic argument.

Spreading is shallow. Use an explicit `copy` on an eligible place for independent referents. Preserve element order, access, sharing, lifetime obligations and resource origins, including fixed-to-growable construction. Never copy opaque browser-owned objects or resolve URLs as a side effect of storing or spreading their values. Coalesce allocations only when the validated memory contract permits it and no observable difference remains.

All `[T]` template outputs share typed construction from individual elements, element runs and sequence contributions, with common slot, wrapper and control-flow semantics. Completed constructions produce ordinary collections.

`String` and growable `[Char]` name the same type. Changing the spelling does not copy a value. JavaScript keeps native text and uses a shared text cell when another binding or a retained edge needs to observe edits to the same referent. Wasm keeps compact UTF-8 handles. A mutation requires exclusive access and writes the replacement text through the receiver place on success. Failure leaves the referent unchanged. Fixed `[N Char]` keeps its ordinary fixed collection layout.

Deferred producers remain compiler-owned and are limited to `Char` in this model. Resource and site-root anchors produce deferred character segments, never placeholder `Char` elements. Other element types can use ordinary const or runtime composition, but gain no deferred producer or custom body parser from this generalisation.

Composition, storage, forwarding and spreading preserve supported deferred segments without demanding their concrete characters. Preserve authored evaluation order and capture each contribution once. Observation requires only the information the operation actually reads. For example, a `[String]` containing two resource values has a known outer length of two, while either inner collection's character length requires resolution. Required const observations of unavailable characters remain diagnostics, with no implicit runtime fallback.

Keep resource resolution in its existing output-placement owner and consuming artefact context. Ordinary runtime consumers observe materialised values. TIR remains AST-local, and later consumers receive owned folded values or neutral runtime operations. Shared construction does not create runtime lazy collections, permit open helpers as ordinary elements or make suppliedness depend on output length.

### 6. Evaluation order and failure

Evaluate contributions in authored order. A scalar or sequence expression is evaluated exactly once at its written position. A splice consumes the source membership and element values at that position under ordinary collection access and retention rules. A later contribution must not change the earlier contribution by mutating its source before the earlier read has happened.

For example, assume `update_and_return` mutates its collection argument and returns an I32:

```moth
items ~[I32] = [1, 2]
result [I32] = [..items, update_and_return(~items)]
```

If the accesses are legal, the earlier splice contributes the original membership before the later call. Retained aliases and overlapping mutations remain subject to borrow and lifetime validation. This is not permission to bypass access checks by making a hidden copy.

An explicit `copy` reads its source at its written position, before a later argument or contribution can mutate it. This applies equally to call arguments and bracket construction. A length prepass, reservation strategy, expression staging or bulk append must preserve that read, evaluate the operand once and keep its failure order.

Capture the spread's length and membership together. Saving a reference and length, then rereading elements after later effects, can give the wrong result. Prefer appending each contribution directly. A later legal mutation of a shared referent remains visible under ordinary alias semantics.

Estimate capacity from static bounds or values already evaluated at their proper positions. Reuse a captured length even when the operand is eligible for constant evaluation. Never preallocate by evaluating all operands before reading their elements if a later operand could change an earlier source.

Preserve ordinary source errors, `Error!` propagation, assertion behaviour and allocation/resource-failure contracts. A failed construction must not publish an incomplete new value or partially write its receiving binding. Earlier explicit effects are not rolled back. Do not manufacture a new failure channel for bracket syntax. Template conditional bodies remain lazy at execution even where all authored branches require static validation.

### 7. Generic construction

Resolve each contribution under the declared generic contract before specialising it.

| Operand types | Result | Construction | Meaning |
|---|---|---|---|
| `left T`, `right T` | `[T]` | `[left, right]` | Store two elements |
| `left [T]`, `right [T]` | `[T]` | `[..left, ..right]` | Spread each sequence once |
| `left [T]`, `right [T]` | `[[T]]` | `[left, right]` | Store two collections |

For `T = [I32]` the first row stores two integer collections. For `T = String` (equivalently `T = [Char]`) it stores two texts. Neither specialisation introduces an implicit spread or formatting conversion. Inside a body the declared `T` still contributes one element and the declared `[T]` contributes its elements. Require an annotation when the generic contract supplies insufficient evidence. Preserve those roles through import and materialisation (section 22).

The same generic function can duplicate the characters of one text or the elements of a list of texts.

```moth
Item = {}

duplicate {
    items [Item] -> [Item]
:
    return [..items, ..items]
}

message = duplicate("Hi")       -- Item = Char, result String
pair = duplicate(["Hi"])        -- Item = String, result [String]
same = message is "HiHi"        -- true
```

Both calls use the same spread rule. Only the first result has text equality and can serve as a map key.

### 8. Fixed capacities

A fixed-capacity receiver requires proof during mandatory semantic compilation that every possible selected contribution fits. Failure to prove a bound is a source diagnostic, not a speculative optimisation failure and not an implicit runtime overflow path.

Assume `prefix` is a runtime parameter of type `[3 I32]` and `items` is a runtime `[I32]` parameter:

```moth
a [4 I32] = [..prefix, 9]         -- valid, at most four elements
b [4 I32] = [..items, 9]          -- diagnostic: no proven upper bound
```

The valid construction contains the actual elements of `prefix`, followed by 9. It does not pad to capacity. A known const sequence length can provide a tighter bound than the source capacity. A nested row contributes one element to the outer capacity and has its own independent inner capacity contract.

Use deterministic, conservative upper bounds.

- Count one for a scalar or direct row, regardless of the row's length.
- For a spread, use a known constant length or the source capacity.
- Add sequential contributions. Take the maximum over mutually exclusive branches.
- For finite constant ranges and statically bounded collection loops, multiply the maximum iteration count by the per-iteration bound. A loop over an unbounded runtime collection or a conditional loop with no established maximum cannot prove a fixed destination fits.

Use ordinary range and collection-loop semantics. Avoid a general theorem prover, release-only interval analysis or repeated interpretation of effectful operands.

A fixed collection type always specifies both its maximum capacity and its element type, written `[capacity T]`. The capacity must be a positive `I32` literal or a visible `#I32` constant name. A literal at a known fixed-capacity receiver takes its type from that receiver.

At an immediate `[N Char]` receiver, construct a fresh quoted literal or template directly in that type. Prove the maximum in Unicode scalar values after escapes and applicable formatting. Include all emitted characters, including repeated slots. Reject unknown bounds, including unresolved resource lengths without an adequate bound. Keep existing empty fixed-binding rules. A previously typed value never changes capacity by assignment. Use `[..source]` to construct a different collection, with the same proof when the destination is fixed. This does not give fixed character collections text equality, text-key status or implicit compatibility with a `String` parameter.

In type position `[8]` is invalid. In value position it constructs one integer element. Section 27 covers migration of capacity-only bindings.

Count each actual slot emission and each selected loop iteration. Check sums and products for overflow. A known zero-iteration path contributes nothing to the bound, but its authored body still requires static validation.

These proofs are independent of profile, backend, optional proof tables and allocation heuristics. Additional proof classes need separate review and evidence. Where no proof exists, use checked insertion and explicit error handling. Keep the existing count domain and checked physical allocation rules.

### 9. Maps

Maps use square brackets in both type and value position, but retain their separate keyed semantics. A direct key/value entry distinguishes a map from ordered construction.

```moth
scores [String = I32] = ["Priya" = 10, "Rob" = 8]
chapters = ["intro" = 1, "install" = 2]
drafts [String = I32] = [=]
```

A direct entry's `=` establishes the map kind. Ignore equals signs inside call arguments, anonymous fields, slot defaults and nested constructions. Every map item must supply a key and a value. Reject sequence items, spreads and template bodies. Maps have no implicit merge.

Evaluate each key, then its value, in source order. Preserve key eligibility, value typing, insertion order, iteration and duplicate/error timing. Inline map types retain their existing nesting limit. Use aliases for deeper nesting. Keep the keyed path after bracket classification, including runtime maps, publication and materialisation of folded maps and MON map data. This change adds no const-function map operations.

Of the collection types, only `String` supports `is`, `is not` and builtin map keys. Compare the ordered character content. Equal text must hash equally across quoted literals, character collections, completed templates and imported values. Follow that rule for lookup, replacement and duplicate detection. A required const operation that needs unresolved character content must diagnose. Text gains no ordering operators.

Keep `Char` as a distinct scalar key with its existing equality and ordering. A `String` field remains eligible for Custom Type equality. A `[N Char]`, `[String]` or `[Byte]` field does not. This decision adds no general collection equality, custom hashing or user-defined key types.

Use the ordinary [map storage rules](docs/collections/hash-maps.mtf) for text. Runtime borrow validation must protect every live stored key against overlapping mutation through any alias. Treat a successful `set` as potentially retaining the key whenever insertion remains possible. A proven replacement keeps the original key. Never take a hidden snapshot to legalise conflicting access. Use explicit `copy` for independence. Backend text specialisation cannot change these rules.

### 10. Typed slots

An untyped slot collects ordered contributions, as described below. A type after the key declares a slot that takes exactly one value. The [value slot design](template-value-slots-design.md) owns typed reads, whole arguments, predicates and optional output.

Use `[from]` for default content, `[from title]` for a named slot and `[from 1]` for the first position. Keys are bare names or positive integer positions. Read a slot without introducing a binding. A read owns its whole head and has no body. Its optional fallback follows the key, as in `[from = "Body"]` or `[from title = "Draft"]`. Pipes introduce bindings only where the grammar calls for them.

```moth
card #String = [$html:
    <article>
        [if from title:<h2>[from title]</h2>]
        [from]
    </article>
]

[card:[in title:Introduction]Welcome]
```

Each positional, named or default key has one receiving type at definition. All occurrences agree. If a slot must both join text and collect texts, report both conflicting uses in the definition. A package can accept `[String]` and explicitly join that collection. Callers cannot change the published contract.

A named open wrapper applies when arguments follow it, as in `[card, value]`, or its head opens a body. `alias #= card` keeps the wrapper open. `[card]` cannot store or render the open helper. `[card:]` applies it with no body contribution, allowing defaults. `[card:[""]]` supplies empty text to a default text slot and suppresses its fallback. Only slots introduced in the new composition remain open.

```moth
img #String = [$html:<img src="[from 1]" style="[from style]" alt="[from]">]
prefix #= "Logo: "
base #= "assets/"
file #= "logo.svg"
logo #= [..base, ..file]

[img, @assets/logo.svg:Moth logo]
[..prefix, img, logo:Alt]
[img, [..base, ..file]:Alt]
```

In the first application the path supplies one value to position 1. The wrapper body composes its characters into the source attribute and the default slot supplies the alternative text. Preserve the path's origin until output placement. In the second, `..prefix` contributes to the outer result before the wrapper. In the third, the inner collection builds a path and supplies exactly one argument even if the path is empty.

Reject `[img, ..logo:Alt]` at the dots. Suggest `[img, logo:Alt]` for an existing path. With two text operands, `[img, [base, file]:Alt]` supplies a `[String]` where the slot expects text. Diagnose that mismatch and suggest spreading inside the inner construction. Never reinterpret the two texts as separate arguments.

An insert names exactly one destination. Write `[in title:Guide]` or `[in title, $md:Guide]` to supply content and `[in title, value]` to supply one whole argument. A compatible formatter or receiver may share the head of the colon form. Keep direct entry inserts distinct from ordinary applications as in section 14. Route loose head contributions after the receiver, then loose body contributions, to positional slots in ascending order. Route any remainder to the default slot or diagnose it if no such slot exists. Route each contribution before composing it. A loop occupies one position regardless of its runtime length. A nested collection argument supplies one value. Never allocate positions by counting emitted elements.

Each untyped occurrence may have its own completed compile-time default of the receiving type. An unfilled occurrence without a default emits that type's empty result. Supplying an empty value or a conditional that produces no output suppresses the default. Repeated occurrences replay the routed result without repeating its effects. Evaluate selected application arguments in authored order. Reuse the existing runtime slot source plan.

An insert is routed only to its immediate receiver. There is no ancestor search, ambient output effect or implicit resource forwarding across bindings, function calls or module boundaries. Unknown keys remain diagnostics. A typed mismatch is diagnosed at the contribution with the receiver's declaration as useful related context.

`[if from:...]`, `[if from title:...]` and `[if from 1:...]` test routed presence. A guard is a body child, takes no fallback and can share its head only with a preceding formatter. It emits once per selected occurrence, even for repeated fills. A routed empty payload counts as supplied. A fallback never does. This form introduces no variable and is unavailable as a general Boolean expression. A guard contributes no type evidence of its own. If a slot is used elsewhere, that use establishes its type. If the guard is its only use, the slot receives the enclosing construction type. Validate a guard-only payload without executing it. A key with a value consumer keeps its ordinary evaluation even when a guard hides every such use.

```moth
nav_link #= [$html:<a href="[from 1]"[if from current: aria-current="page"]>[from]</a>]
[nav_link, "#templates":[in current:]Templates]
```

Here `current` receives `String` from the enclosing wrapper, giving the empty insert its required type evidence. A guard-only slot does not create a new unit type or a special Boolean insert syntax.

Typed sequence wrappers can use the same structural slot forms as text wrappers. For example, with ordinary package-defined `HtmlNode` values:

```moth
navigation_items #[HtmlNode] = [:
    [home_link]
    [from]
    [contact_link]
]

navigation [HtmlNode] = [navigation_items:
    [functions_link]
    [templates_link]
]
```

The wrapper collects nodes and produces `[HtmlNode]`. Resolve ordinary reads from their immediate receiving uses. A slot loop supplies its own required collection type. Reconcile all consuming uses independently of source order. Diagnose insufficient evidence or incompatible uses at the definition.

### 11. Wrappers and collection boundaries

A bracket may apply one receiving wrapper. A receiver is an open template with a slot schema. A completed value, formatter or insert helper does not count as a receiver. Ordinary output before the receiver stays outside it. Positional arguments and named inserts follow it. Several named insert helpers and compatible directives may share the head. At a second receiver, diagnose that wrapper, label the first and suggest explicit nesting.

```moth
-- Invalid. Both names are receiving wrappers.
[bold, italic:Experimental]

-- Apply each wrapper at its own level.
[bold:[italic:Experimental]]
```

A wrapper's type and slot schema are declaration-owned and available to callers across module boundaries. Explicit child nesting establishes where contributions go. A wrapper that constructs `[T]` consumes typed child output under its schema and emits ordinary `[T]` output. It need not manufacture an arbitrary nominal value. To turn children into one nominal value, call an ordinary function with a collection parameter.

```moth
sidebar = aside([:
    [heading("Documentation")]
    [loop pages |page|:
        [link(page.title, page.url)]
    ]
])
```

Here `aside` takes `[HtmlNode]` and returns `HtmlNode`. Its ordinary call supplies the receiving type and explicitly constructs the parent node. `[aside: ...]` is reserved for applying a declared template wrapper. It is not an implicit call to a function with a collection argument. There is no new callable trait or implicit constructor invocation.

Choose repetition by constructing the collection the wrapper expects. For a slot receiving `[String]`, each string contributes one item and a list of strings splices its members. A selected empty string is one item. An empty list contributes none. A conditional may supply a key without emitting any items. Preserve the distinction between presence, argument count and element count through folding, storage and imports.

```moth
cells #String = [$html:
    [loop from [String] |cell|:<td style="[from style]">[cell]</td>]
]

[cells:[:Priya][:24]]
[cells:[:Priya, 24]]
```

The first application produces two cells and the second one. A single list argument containing two strings also produces two cells. Compose exceptional markup explicitly. Retire `$before`, `$after` and `$fresh` with the child decoration model. Do not reconstruct child boundaries from final text or count a whole list as one item merely because it came from one child.

A named open wrapper or insert helper remains a statically known template declaration. Open wrappers may be exported and imported with their stable schema. Named constants, including function-local constants, and fields of compile-time anonymous custom values may retain these structural helpers for direct composition. A value containing such a helper cannot materialise as a whole runtime value. Ordinary collection elements and map keys and values must be completed values, even in constant construction. Reject unresolved helpers at the storage position, not at a later read. Direct composition into a wrapper producing a sequence remains valid because the wrapper routes contributions before constructing completed elements. Const functions return completed values, not open wrappers, unresolved insert helpers or dynamically selected slot contracts. Wrapper factories and arbitrary first-class open-template values are outside this design.

### 12. Control flow and directives

Template branches and loops apply to all supported ordered constructions. They preserve output order, lazy runtime selection and existing condition/loop semantics. A loop can contribute zero, one or multiple elements per iteration through its body. No output is distinct from an explicitly selected empty value.

When a receiver shares a loop head, run the loop normally, including body effects. The receiver takes the aggregate as one contribution. If only a presence guard tests that key, discard the aggregate after running the loop. Apply the wrapper once if the loop produces output, including a selected empty value. Skip it for zero iterations or when every iteration produces structural no-output.

By contrast, a loop entirely inside a guard-only `in` belongs to the discarded payload. Validate the loop without evaluating its header or body. The explicit insert still supplies the key, even for an empty payload or a loop with zero iterations.

```moth
links [HtmlNode] = [loop pages |page|:
    [if page.visible:[nav_link(page)]]
]
```

Use ordinary statement loops for local bindings, complex updates, early termination and checked collection insertion. Template loops retain their restricted body grammar.

#### Iterating a supplied collection

```moth
[loop from [String] |item|:<li>[item]</li>]
[loop from rows [String] |row, index|:[index]. [row]]
[loop from 1 [String] |label|:[label]]
```

A slot loop reads the default slot, a bare named key or a positive position. Follow the optional key with a mandatory bracketed collection type `[T]`, then ordinary immutable item and optional index bindings. Require the type at every occurrence, even if an earlier use established it. The opening bracket starts the type. Use the ordinary type resolver for the element. Use growable ordered sources in V1 so an absent fill always has an empty representation. Reject map and fixed-buffer source annotations. A compatible fixed input can still contribute through ordinary composition. A source header accepts no fallback. The capture pipes belong only to the trailing bindings.

The collection type establishes the input independently of the output. A `[String]` source yields whole strings. A `[Char]` source composes its slot as ordinary text, then yields one Unicode scalar per visit. The optional `I32` index is the original collection index. An optional `by` follows the type, as in `[loop from rows [String] by -1 |row|:[row]]`. It takes a nonzero compile-time step with the ordinary signed step types, resolved where the wrapper is declared. The index still names the original position. A zero step is an error even if nothing applies the wrapper. Preserve existing iteration limits, output composition and fixed-capacity proofs. A missing fill supplies the empty collection. A loop consumes its source even when its body is constant. Keep `from` within template grammar. Ordinary template and statement loops over an available value retain their existing rules.

When an application is selected, capture its value contributions once in caller order, including repeated and interleaved keys. Replay them at the consuming sites. If a style precedes the collection, evaluate the style first even when the collection turns out to be empty. A zero-trip loop runs no body. This leaves the separate entry rule for arguments in the loop's own head unchanged. A payload used only for presence still skips evaluation.

**V1 body.** Place the item or index directly into a compatible receiver. An immutable read of an item's common field works wherever the item does, including through a chain of common fields. A condition can test a `Bool` item or a `Bool` field, optionally with `not`. The member and its type are resolved once at the wrapper's definition. Ordinary member rules apply, so a payload field needs a pattern and a private type stays private. Repeated reads, literal text, completed constants, ordinary slots, presence guards, resource pieces and nested markup are supported. A nested wrapper may compose those pieces without performing a new computation on a capture. Apply the same limits in private, stored, imported and re-exported helpers. Validate even if every known input is empty or a guard is absent.

Defer indexing, arithmetic, comparisons and other computed conditions, calls using a capture and other operations requiring new executable work inside an open pattern. Dynamic steps are deferred. Admit nested unresolved iteration only after its separate implementation and parity checks. Until then diagnose each unsupported form. Independent applications of row and cell helpers require no nested open iteration.

For example, prepare prices with an ordinary loop before applying the wrapper. In a required constant context the inputs and formatter must be const-eligible.

```moth
prices [String] = [loop products |product|:[format_price(product.price)]]
[cells:[prices]]
```

Report a missing type at the slot source with a concrete example. For an unsupported operation, mark that operation, label the slot loop and suggest the ordinary loop above. Avoid cascading reports for the same expression. Preserve independent diagnostics and donor locations for bad contributions.

#### Formatters and migration

Replace `$slot`, `$supplied` and `$in` with `from`, `if from` and `in` respectively. The cutover provides no aliases. Keep these structural forms out of the formatter registry. Brackets that hold only a comment contribute no value or type evidence in template text and are an error elsewhere. The formatters `$md`, `$html`, `$css`, `$escape_html`, `$code` and `$raw` require character output. They establish `String` when no capacity is supplied. Section 8 applies to an immediate fixed character receiver. Maps have no template bodies or structural forms.

Use the existing `StyleDirectiveSpec` registry in `src/compiler_frontend/style_directives/{specs,builtins}.rs`. Distinguish character output from general ordered output with the smallest shared requirement. Resolve it in the local type environment. Keep module-local `TypeId` values out of shared tables. Validate operands and source placement separately. Builders and packages cannot add parsing, conversion or evaluation hooks.

### 13. HTML style composition and reusable components

An inline style utility contributes CSS to a receiver's `style` slot. Several utilities can target that slot in order because none of them receives the body.

```moth
heading #= [$html:<h2 style="[from style]">[from]</h2>]
heavy #= [in style:font-weight: 700;]
slanted #= [in style:font-style: italic;]
red #= [in style:color: red;]

[heading, heavy, slanted, red:Heading]
[heading, heavy:Build status: [span, slanted, red:experimental]]
```

The first heading has all three style declarations. The second uses an explicit nested element to style only part of its content. Core HTML element wrappers such as `bold` and `italic` remain different from utilities that set CSS properties on one element. Do not introduce a special exemption for a chain of formatting wrappers.

A recurring group can be a named insert that targets the same slot:

```moth
style_text #String = [:[from style]]
warning #= [in style:[style_text, heavy, slanted, red:]]

[heading, warning:Breaking change]
[span, warning:Deprecated]
```

Test the style bundle as a regression fixture. A function can also combine a `[String]` of CSS declarations into `String` where styles are data. The caller still targets `style` explicitly. Returning text carries no destination.

Reusable stylesheets stay separate tracked CSS resources. Inline `$css` remains a text formatter for inline declarations. Shared styles, selectors and responsive rules belong in CSS files. Component resource dependencies are explicit data and root contributions. No new `$stylesheet` effect, automatic ancestor routing or implicit component registration is introduced.

Package authors can define their own node types, constructors and renderers. A structured HTML tree can provide stronger diagnostics than plain text without requiring the compiler to understand the DOM. A node description is not a live browser-owned `Element` or `Node` handle. Ordinary runtime functions can convert descriptions into browser operations if an appropriate DOM package exists. No subscription, lifecycle or automatic rerender semantics follow from bracket construction.

```moth
-- The package supplies these functions and the node type.
navigation [HtmlNode] = [nav_link(intro), nav_link(install)]
$runtime
[..render_html(navigation)]
```

HTML entry output has type `String`. The explicit call to `render_html` crosses the library's representation boundary. The builder owns document assembly, structural resource resolution and existing stylesheet deduplication. A package may hide the rendering call within a page helper, but the compiler and HTML builder do not recognise a privileged `HtmlNode`, `HtmlPart` or `HtmlPage` type. Core packages may provide useful conventional abstractions without excluding alternative component libraries.

### 14. Entry and content-source contracts

Bare direct entry fragments are const-required. A parameterless `$runtime` source directive on the preceding line selects runtime evaluation of one direct body fragment even when it could fold. Both lanes require `String` and preserve authored output order.

```moth
page #= [:<h1>Moth</h1>]
[..page]

$runtime
[:<p>Welcome, [current_user()]</p>]

[:<footer>Documentation</footer>]
```

At the entry root `[page]` would store one text, producing `[String]`. Use `[..page]`. The text receiver also rejects `[42]`. Use `[:[42]]` for formatted digits. Render other collections or nominal nodes explicitly. Direct builder `in` destinations have registered output contracts and remain root-only and const-required. Reject `$runtime` on those inserts. Ordinary slots cannot address the builder.

The `stylesheets` insert requires a single CSS origin. The HTML builder deduplicates each complete rendered `head` contribution. Concatenating head snippets loses their individual deduplication boundaries. A stylesheet insert which names several resources requires separate design.

The compiler's internal registration contract also allows destinations of other types, as described in the [value slot design](template-value-slots-design.md#two-kinds-of-root). The HTML builder uses it for `routes`, which collects `Route` values. A colon body there accepts typed values and drops layout, while text is an error. The public SDK doesn't expose it yet. There is no binary builder, arbitrary sink conversion or output-purpose directive. A `.mtf` source retains its Markdown and prelude contract. Plain `.md` uses its own adapter. `::Content` selects the rendered document and never changes its content type.

## Part II - Compiler impact and simplification

### 15. Architectural approach and current branch contracts

The AST resolves each construction once and chooses its representation.

```text
Retained bracket syntax + receiving context
  -> resolve kind, exact type and contribution roles in AST
  -> ordinary literal/collection/map path OR structural TIR composition
  -> existing typed expressions, constant values and neutral runtime handoff
  -> validated HIR, borrow/lifetime analysis and target/physical planning
```

The completed expression has one authoritative result type and operation. TIR remains AST-local. HIR, public interfaces and builders never reconstruct bracket interpretation from source. Preserve stage-owned dense storage and the existing canonical value/type owners. The compiler and build design documents define the stage boundaries.

Before source cutover, close the retained type-use binding work and confirm hard removal of `Wire` and `Route`. Verify profile-independent const semantics, graph publication and production access and provenance on the integrated tree. Research models and branch snapshots cannot establish these prerequisites. Make the verified syntax branch the primary development branch before changing executable source.

Required const evaluation runs in Stage 4 over typed expressions. Keep speculative ordinary-function execution, its candidate notes and budgets and a second HIR interpreter out of the frontend. Any separate optimiser must preserve runtime checks on refusal. It cannot affect type selection, capacity proof, borrow legality, constraint evidence or authored static selection.

Resume shared readiness, selected-signature and default work immediately after the coordinated cutover. Both whole-body fragments and the narrower collection-item/map-key handoff experiment belong to that preparation work.

### 16. Tokenization and source preparation

Relevant owners include `src/compiler_frontend/tokenizer/lexer.rs`, the shared `moth-lexical` crate, header syntax preparation, retained path references and the compiler's directive registry.

The lexer distinguishes bracket heads from bodies without type information. `utilities/token_scan.rs` currently has brace-specific counters in `NestingDepth`, `ExpressionBoundaryDepth` and body-local binding scanning, alongside `TemplateBalance`, `TemplateNestingTracker` and open-construct tracking. Audit these together. Track braced Moth blocks and declarations at their grammatical boundaries. Remove collection-specific brace tracking after its consumers move to brackets. Preserve the separate requirements for expression termination, source-scope recovery and template skipping.

- Replace brace collection/map grammar with bracket grammar in type and value positions. Keep the brace tokens used by blocks and declarations. Retire modes specific to brace-delimited collections and maps. Keep literal characters in text, strings, comments and formatter payloads intact.
- Recognise `..` in code and preserve both dots as one operator span. Reject `...` and misplaced spread at the operator. Keep projection, decimal, resource path and body text boundaries intact. Retain ordinary head items, spreads, child expressions and nested constructions at their actual depth. Keep the colon span for empty-body diagnostics. Distinguish `[]`, `[:]` and `[=]` without guessing a type.
- Retain raw body text and its source spans until the semantic construction type is known. A non-character sequence rejects non-layout text in its own body. Do not run the text through an expression lexer or infer its type from token spelling.
- Disambiguate direct map entries at the bracket's own syntactic depth. An equals sign inside an argument, anonymous field entry, slot default or nested expression is not a map discriminator. Reuse the existing delimiter and argument-routing owners.
- Update grammar consumers that skip or capture balanced ranges, including declaration shells, signature/default parsing, generic bodies, config, source directives, orphan checking and entry capture. Bare direct entry fragments stay const-required. Replace the `~[...]` fragment prefix with ordinary source-directive attachment for `$runtime` and preserve direct-fragment source order.
- Preserve structural provider and file-reference discovery for all authored references, including inactive branches. The new bracket spelling must not cause resource paths or qualified occurrences to disappear from Stage 0 discovery or create accidental dependency clauses.
- Preserve source identity and exact diagnostic ranges, including UTF-8 text and malformed nesting. Do not add a second lexical scanner in header preparation, a builder or the MON service.

Audit the shared lexical word/token inventory, tokenizer snapshots, editor-facing token classifications, syntax documentation and every place that assumes a brace token starts or terminates a collection. Internal Rust braces, data serialisation used only by tooling and embedded host-language text are outside this syntax removal.

### 17. Type syntax and one bracket interpretation owner

Use the canonical growable collection of `Char` as the sole semantic identity of text. Quotes, templates and lists of characters must intern, compare and cross module boundaries as the same type. Replace the separate text type and its lexical reservation with the predefined `String` alias. Resolve both spellings before computing generic instances, semantic fingerprints, host contracts and MON schemas. Use `String` in rendered types, explaining `[Char]` when it helps identify the expected element. Keep specialised representation choices local to their owners. Fixed capacity remains part of type identity.

Trace dispatch through `ast/expressions/parse_expression_dispatch.rs` (separate curly-literal and template dispatch), `builtins/expression_parsing.rs` (`parse_curly_literal_expression`, `CurlyLiteral::Ready/Retained`) and `ast/expressions/parse_expression_templates.rs` (text template construction). `type_coercion/parse_context.rs` contains `ExpectedType`, `ExpectedCollectionContext`, `ExpectedMapContext` and `ExpectedCurlyLiteralContext`. Its `parse_expectation_for_type_id` keeps collection/map/optional and numeric context, but otherwise returns `Infer`, including for the separate builtin text type. At cutover, pass character collection evidence through the ordinary collection owner.

Replace delimiter-specific dispatch with one bracket classification and receiving operation. Reuse the owners in `ast/statements/collections.rs`.

- Trace `new_curly_literal`, `parse_inferred_curly_literal` and entry parsing. Share inferred and explicitly typed entry handling where equivalent. Replace delimiter-specific entry endings and context adapters. Retire `CurlyLiteral` naming and obsolete paths as callers migrate.
- Keep `LiteralSide`, `CollectionEntries`/`MapEntries`, `complete_deferred_collection`/`complete_deferred_map` and `build_collection_expression`/`build_map_expression` for local shape joining, numeric completion and keyed validation. TIR needs no second literal parser.
- Pass the receiving type once and keep cast targets separate. Borrow map or collection shape from the canonical type where useful. Preserve construction evidence without making unrelated expressions context-directed or introducing a universal state object.

Resolve in this order:

1. Recognise grammar-only shape (direct map entries, ordinary items and spreads, child expressions, nested constructions, structural controls, directives) at the appropriate depth. The existing expression parser remains the sole parser for operands.
2. Reconcile that shape with the immediate receiving type, known wrapper/slot contract and applicable directive evidence. Identify the single optional wrapper and route whole arguments before composing. A character receiver permits formatting only in body and slot positions.
3. If needed, gather local homogeneous/sibling evidence using immediate contribution roles before defaulting numeric leaves. Retain unresolved nested rows only within their construction owner. A later sibling may type an earlier empty row; a later unrelated use cannot change the declaration's construction kind.
4. Resolve each contribution as one stored element, one explicit spread, automatic body or slot composition, builtin formatting or a map entry. These are semantic roles, not necessarily a new retained enum. Use existing operation shapes where adequate. Preserve generic roles before substitution and do not reroute an already typed operand by its concrete specialised shape.
5. Materialise exact types, validate capacity/access and publish normal typed AST operations. Use typed diagnostics for conflicting evidence, missing evidence and illegal contributions, with both source/receiver witnesses where useful.

An inline head operand may be a single member or a wrapper around the enclosing aggregate. When a nested application can consume or discard its slot, the immediate receiver's slot projection decides which. Until then, keep only receiver-dependent ordinary operands as a receiver-local draft of canonical source bounds and lexical scope. Parse each once in authored order with the selected target. Do not guess a route, publish this draft in TIR or use numeric recipes to defer nonnumeric syntax.

`NumericConstructionState`, `numeric_known_shape.rs`, `statements/numeric_body_completion.rs` and `templates/tir/numeric_intake.rs` own unresolved numeric leaves and completion. Reuse that owner; do not introduce general unknown `TypeId`s, a second constraint solver or permanent inference recipes. Resume affected construction work without reparse or repeated subtree materialisation. Keep this local evidence separate from numeric-only equalities that can already extend across a body.

`declaration_syntax/type_syntax/parse.rs` currently owns `parse_collection_type`, `collect_collection_inner_range`, `scan_top_level_assigns`, capacity classification and map-side parsing. Migrate that type grammar directly, including `token_can_start_type_specification` and generic argument termination. Reuse the bounded type token window instead of routing types through the template body lexer/parser. Audit aliases, generics, map nesting, optional forms, hidden anonymous custom types and type displays. Type parsing and value parsing share delimiters, not semantic inference. Preserve Stage 3 capacity/default ordering and canonical identity. Remove the obsolete brace-delimited collection and map type grammar and its diagnostics. Changed semantics need normal compatibility invalidation, not a new fingerprint family.

### 18. Ordinary collections and maps keep a cheap path

A head-only `[1, 2, 3]` uses ordinary collection construction. A map should use its existing keyed path. Neither needs TIR nodes, slot schemas, wrapper plans or formatting. Classify once using retained delimiter context and ordinary operand parsing. Avoid speculative template parsing for simple collections.

Use the existing collection literal lowering (`hir/hir_expression.rs`) and collection traversal (`hir/hir_statement/loop_lowering.rs`) for ordinary output. Known scalar lists can construct directly. For dynamic splices, prefer ordinary typed accumulation and iteration over a new collection runtime. Preserve section 6's authored-position capture, including `copy`, and section 8's capacity proof. Reuse existing checked counts and allocation policy. Reserve from sound static bounds or from the already evaluated source at the correct position, never an eager length prepass across effects.

A bulk append is a possible optimisation, not a new source abstraction. Add one only if measured benefit warrants the explicit access, retained-edge, capacity, failure and lowering contracts. Avoid allocating one-element intermediate collections per scalar or one temporary TIR per ordinary operand. If ordinary iteration cannot express the required capture or memory semantics, stop to specify the missing primitive with the existing memory owners rather than hide a copy or an unchecked push. Retain text-specific direct rendering and structural resource handling.

### 19. TIR: generalise composition, not every value operation

The parser writes text, expressions, child templates, slots, inserts, wrappers and control flow into a module-local TIR store. An exact effective `TirView` owns structural reads across overlays. Preparation validates/classifies the view. Folding or runtime handoff then consumes that same view. TIR is dropped before completed AST crosses the phase boundary.

The typed extension must preserve this ownership. Investigate the smallest construction-output contract sufficient to let existing structural composition work with text and other collections. A specialised text accumulation path is still appropriate, including formatters and structural resource pieces. A sequence-specialised path can consume typed element/splice contributions. Maps use their keyed path.

Relevant inspection routes (verify paths against the implementation branch):

- `src/compiler_frontend/ast/templates/template_head_parser/` and template node creation: head parsing, declaration lookup, directive compatibility and expression intake.
- `src/compiler_frontend/ast/templates/tir/` including `node.rs`, `store.rs`, `view.rs`, `preparation.rs` and the numeric intake owner: structural identity and exact-view classification.
- `tir/slot_composition/`, `tir/slot_layout.rs` and `tir/fold/wrappers.rs`: receiving schema, contributions, application replay and overlays.
- `tir/fold/` and the ordinary template folding owner: selected branch/loop reduction, no-output state and constant projection.
- Runtime handoff/materialisation owners: neutral owned payloads for lazy runtime output.
- Public const template rebuilding and projection: imported wrapper contracts and stable type identities.

Resolve element and spread roles once in AST. Keep them distinct from argument routing and aggregate application. Before adding a shape or output classification, inspect `tir/contribution_shape.rs`, `slot_plan.rs`, `slot_layout.rs` and `template_render_units.rs`.

- Audit surviving uses of `ContributionShape` for grouping and structural absence. Retire parent suppression and decorator-only metadata. `TirSlotSchema` owns keys and value consumers. Extend these owners where appropriate. Avoid a second child/cardinality classifier, presence table or type walk.
- Use one slot schema with stable output and receiving types for specialised text and general collection sinks. Prefer ordinary typed operations emitted from the resolved plan over parallel handoff trees.
- Keep each fact with its smallest consumer. Use compact typed IDs, ranges and existing view transitions. Measure any wider hot record, extra side store or retained wrapper metadata. Avoid a generic tagged value on every TIR node.

Keep Text, Resource and SiteRoot as compiler-owned character producers. A `[String]` can retain a deferred path as one element. Preserve its reachability and origin across forwarding, import and spread. Resolve only at the owning output destination. Checking outer membership must not demand the path's characters. A required const read, comparison or hash of unavailable character content diagnoses. No placeholder scalar, general lazy collection or package extension hook is needed.

Preserve exact-view validation even for runtime classifications and inactive required bodies. Preserve lazy branch evaluation, loop ordering, slot presence and wrapper activation. Selected empty sequence output and structural no-output need a clear distinction at the structural layer; neither needs a new ordinary language value variant. Do not collapse the distinction simply because both may ultimately produce a collection of length zero.

### 20. Remove multi-receiver chain machinery and consolidate slot ownership

Head intake selects the optional receiver once. `slot_composition/head_receiver.rs` applies it through the selected schema. `slot_composition/contributions.rs` routes the fill in authored order. Ordinary prefix output stays outside the application. Explicit nesting uses the same child-template transitions as other body children.

`template_head_parser/head_parser.rs` uses declaration or imported-value evidence to distinguish completed values, open receivers and stored inserts. Only head intake reports a second receiver. `parse_expression_templates.rs` distinguishes folded and open results.

`slot_composition/schema.rs` owns placeholder expansion and guards. Preserve explicit nesting and repeated slots. A slot loop reads the captured collection through the same schema. Remove decoration-specific overlays and traversal. Keep routing independent of the text or sequence store.

Measure slot-layout walks, copies and retained payloads. Use real Core HTML tables and style groups to check both cost and behaviour.

### 21. Const evaluation and completed value publication

Use `ConstValueStore` for completed collections, including text and supported folded maps. Preserve map representation and publication without adding const-function map operations. Open wrappers stay structural compile-time contracts. Required const calls use the bounded Stage 4 frame machine and canonical typed expressions. Live storage has identity and projection-aware mutation generations. Keep it separate from immutable folded graphs and runtime HIR borrow validation. Reuse the existing collection and TIR evaluation owners.

Owned graphs preserve observable sharing and read-only retained referents. A fresh inner row publishes fresh membership. A spread or generic stored element preserves shared identities and permissions. Equal payloads prove neither aliasing nor disjointness. Required const evaluation, ordinary eager literal/template folding and runtime execution must agree on values, order and errors under their respective access contracts.

Isolate each evaluation and commit only complete reachable results. Retain deferred character segments until output placement. In `parse_expression_templates.rs`, check the const-required preparation and subsequent `Value` view. These modes have distinct validation duties. Reuse a preparation result only where required validation, exact-view identity and lazy runtime classification agree. Avoid a fold cache to mask repeated work.

### 22. Public interfaces, generics and dependency ordering

Local and public templates share `ConstTemplatePattern` in [folded_template.rs](../src/compiler_frontend/folded_template.rs). [folded_value.rs](../src/compiler_frontend/folded_value.rs) projects the public form separately from ordinary folded values.

A completed collection exports an ordinary folded value with canonical types and stable provenance. A public open template publishes the stable output type, each slot's mode and type, defaults, predicates and the minimal structural data necessary to reproduce the existing composition contract. It never exports a donor-local TIR ID, AST expression ID, local type ID, runtime slot plan or a live semantic store. Reconstruction, if required, creates consumer-local data through the existing compiler-owned import boundary.

A slot-driven loop in an open pattern needs a stable source key, a resolved collection contract, a body and references to its item and index. Reuse the typed pattern and its existing ownership of output, defaults and provenance. Rebind captures to fresh local identities on reconstruction. Store a single body independent of the number of incoming elements. Include semantic body changes in invalidation. Keep diagnostic sites at their actual origins and exclude site-only movement from the interface fingerprint. Once bound, reuse ordinary collection folding and runtime lowering.

Preserve one canonical slot contract through imports, aliases and re-exports. Avoid publishing both a slot schema and a second independently authoritative inferred schema. If the existing portable template data must retain occurrences and defaults as well as the stable receiving schema, document which facts own the contract and validate reconstruction against it. Include slot-type closure dependencies in private-type checks even when the final output type does not mention them. Repeated uses, guard-only slots and defaults must be validated at the declaration owner before publication. A public interface cannot expose a private nominal type or bypass package/project provenance rules merely because that type appears in a slot. A semantic change to an exported slot schema or output contract must invalidate relevant consumers using the existing public-interface fingerprint. An implementation-only change retains the ordinary fingerprint distinctions where applicable.

Generic materialisation retains source-owned syntax and a stable semantic closure separately from executable AST/HIR. Extend its declared-type evidence and retained construction roles so concrete specialisation cannot reinterpret a generic `T` contribution as a splice or a text template. Reuse the canonical generic request and materialisation path. Do not copy provider HIR into consumers or add a second generic cache. Test across source packages and facades, not only local functions.

Header preparation and Stage 3 declaration ordering must continue to account for constant initialisers, capacity expressions, aliases, slot defaults, const functions and structurally visible template controls. Preserve the compiler's const-function dependency and cycle rules. Ordinary function bodies do not become dependency graph nodes simply because they contain a bracket expression. Graph-active references remain distinct from selected output liveness.

### 23. Borrowing, lifetime topology and memory planning

A sequence construction creates an ordinary collection allocation family. Constructing an inner row with `[[..row]]` creates fresh inner membership. Storing `[row]` retains the existing row. A splice reads and stores existing element values under the ordinary reference and retention semantics. An explicit `copy` remains a deep independent copy with the existing eligibility and internal-sharing rules. The compiler may choose a cheaper representation only when the validated memory plan allows it.

The change must not introduce a special template ownership mode or sidestep existing collection mutation checks. Reuse canonical AST/HIR operations so borrow validation, result provenance and lifetime topology see the actual reads, writes and retained edges. In particular:

- A splice must not retain a borrow of the source's membership longer than required just to support preallocation. It must also not shorten a real lifetime needed by stored reference elements.
- A new collection containing existing references must satisfy ordinary retained-edge outlives and alias constraints. Fresh membership does not prove unique element storage or permission to mutate the stored referents. Copying an immutable reference into a fresh collection does not promote it to a writable reference. Preserve correlations across branches and call results instead of flattening provenance to an unqualified union of roots. Test section 6 at HIR. Correct AST order alone cannot prove when a projected operand is read.
- Nested rows, repeated slots and generic singleton storage must preserve their actual provenance and retention cardinality.
- A later operand that mutates the source cannot change the earlier copied membership. If its mutation conflicts with live retained aliases or accesses, the ordinary checker rejects it rather than silently deep-copying.
- Fixed capacity proof does not prove disjointness, ownership transfer or freedom from lifetime failures.
- Explicit `into` placement constrains semantic ownership. Allocation coalescing, affine cleanup, physical placement, REC and host-GC choices come later. Optimisation success and collector policy cannot affect source validity.

Follow `docs/developer-docs/memory-management/overview.mtf` to the access and aliasing, lifetime and escape and runtime lowering references. In particular, `docs/developer-docs/memory-management/access-and-aliasing/access-and-aliasing.mtf` owns stored-value semantics.

### 24. Runtime handoff, HIR and backend lowering

Keep TIR AST-local. After typed composition and finalisation, hand off neutral owned data or normal typed construction operations. Runtime sequence construction may require an accumulation destination with known exact element type and lazy control flow. Prefer existing collection literals, ordinary iteration, append and placement operations over a second structural IR at HIR level.

HIR receives exact types, ordinary construction operations and any evidence needed to validate capacity. Prefer a proven-total construction. Do not simulate an unchecked `push` or synthesise impossible public `Error!` handlers. A new internal operation needs validator and memory-plan owners and must serve both ordinary and structural sequence construction.

HIR validation cannot infer output types, inspect source syntax, reconstruct slot schemas or rerun const evaluation. Retain success/error slot contracts. Lower each contribution and any argument or element prelude once in authored order. Check `copy` capture in required const execution, HIR and generated runtime code.

External signatures retain their existing text representation. Map `String` and `[Char]` to the same host text contract, including `StringContent` where required. Fixed buffers and other collections do not inherit that ABI. Test read and mutation through generic collection code, content equality, hash stability and scalar length after multibyte input. Use the same logical behaviour for specialised text paths and ordinary character collection storage.

Backend responsibilities follow the existing target split.

- JavaScript: reuse the existing ordinary collection/map representation and text runtime helpers. Preserve exact element types, source order and resource URL resolution. Do not use an unbounded JS spread argument list as the only implementation of a dynamic splice. Respect existing host-boundary validation.
- Wasm: reuse supported collection layouts, validated memory plans and capability gates. Check text and aggregate capabilities independently in `src/backends/backend_feature_validation.rs`. Preserve explicit target diagnostics for unsupported reachable operations. Keep the existing text fast path.
- Mixed HTML-JS/Wasm: target assignment, reachability, runtime helper imports, structural resource maps and final output remain existing link/planning responsibilities. A bracket expression does not select a backend or force JavaScript because it happens to build a user-defined HTML type.
- Native and SDK/Lappet paths: audit any public semantic type/formatting APIs, target validation and collection layout assumptions that consume compiler results. No new foreign ABI representation follows from a delimiter change. Extend physical lowering only where an accepted operation cannot be expressed using existing validated primitives.

Audit backend debug printing, generated code snapshots, HIR display and error messages for old brace spelling where they intentionally describe Moth types. Do not change Rust, WAT or JavaScript delimiters. The compiler emits ordinary values, while downstream builders continue to consume the existing `String` output contract for HTML.

### 25. Proposed refactor gates

Section 33 lists the regression coverage for each gate.

**Gate A - grammar and evidence.** Prove one receiving-context owner resolves ordinary items, explicit spread, structural application and direct keyed entries. Demonstrate numeric literal materialisation, empty/nested rows, map disambiguation and declaration-time shape stability. Show a simple collection takes a cheap path without allocating a TIR tree or requiring slot composition.

**Gate B - contribution semantics.** Prove concatenation, explicit nesting, generic singleton/splice roles, shallow membership identity and authored evaluation order. Include a dynamic source that mutates later, an effectful operand counted once and a `copy` read before a later argument/contribution mutates its source. Validate fixed-capacity acceptance independently of profile.

**Gate C - structural composition.** Prove text and other ordered wrappers share the same routing and element rules. Apply an imported slot loop to constant and runtime inputs. Check caller order, empty sources, hidden consumers, source indices, CSS replay and the V1 diagnostic boundary. Demonstrate a typed exported slot contract, conflicting repeated slot uses, empty vs absent output and guard-only payload handling. Remove the implicit multi-receiver path and migrate real wrapper chains.

**Gate D - evaluation and lowering.** Prove required const, eager ordinary folding and runtime results using the settled Stage 4 evaluator and validated runtime capture/retention contracts. Check that failed publication leaves no partial value while earlier explicit effects remain. Cover resource-bearing values, imported wrappers, generated generic bodies and ordinary borrow/lifetime checks. Check actual backend capabilities without promising unimplemented aggregate lowering.

**Gate E - syntax cutover and deletion.** Complete Moth and MON migration together. Delete old grammar and chain-only support. Confirm that collection and map consumers use brackets in both languages and that braced executable Moth blocks and parenthesised Custom Type declarations retain their own grammar. Check for duplicate collection interpretation. Validate the full docs build, standard packages, test fixtures, target checks, benchmark suite and architecture boundary checks.

Choose the smallest complete implementation at each gate. A temporary internal experiment is acceptable on a dedicated branch. Do not expose half a public grammar cutover, ship two permanent syntaxes or add compatibility layers that later become the authoritative implementation.

### 26. Stop conditions and performance evidence

Stop if the gates require semantic type information in the lexer, repeated parsing/evaluation, profile-dependent acceptance, a second value/evaluation domain, donor-local IDs in interfaces, a permanent dual grammar, or implicit component effects. Escalate missing capture, retention or publication semantics rather than weakening access checks. Sections 15-24 name the relevant owners and permissible changes.

Benchmark ordinary collection-heavy code, text-heavy docs, mixed structural constructions, repeated const calls and imported/generic wrappers against the actual pre-change revision. Include deep nesting, dynamic splices, rejected constructions and complete allocation/destruction cost. Record parse/type/fold throughput, expression/TIR retained and temporary memory, preparation/layout walks, allocations, lowering time and emitted size. Show the ordinary literal fast path avoids TIR allocation and existing text output does not gain a common-path cost without justified evidence. Use the current project benchmark/profiling owners and measure code deletion rather than equating fewer Rust types with lower cost. Reject speculative caches or universal abstraction layers absent evidence.

## Part III - Migration and roadmap consequences

### 27. Coordinated language cutover

At the source cutover, replace brace collection and map syntax with square brackets everywhere in Moth source. Retire the previous grammar without aliases or a transitional mode. Classify brace use in context so that executable scopes, callable signatures, trait requirements and embedded text keep their intended meaning. Custom Type declarations keep parentheses.

Inspect the intended result of each bracketed expression. Check ordinary expression position, a body child and a slot argument separately. Preserve host-language braces and avoid changing examples that intentionally demonstrate rejected syntax.

| Intent | Source | Check |
|---|---|---|
| Integer collection | `[1, 2, 3]` | Three elements |
| Collection of texts | `labels = ["a", "b"]` | Two elements of type `String` |
| Empty text or list of texts | `text = ""`, `labels [String] = []` | Never use an empty ordinary body |
| Existing row | `[row]` | Retain the row as one element |
| New row with the same members | `[[..row]]` | Preserve ordinary element sharing |
| Concatenate two collections | `[..left, ..right]` | Spread one level |
| Interpolate an integer | `label String = [:[42]]` | Use the body for formatting |
| Existing text entry fragment | `[..page]` | Preserve the const or runtime lane |
| Existing wrapper | `[card:]` | Apply with no body content |
| Positional text argument | `[img, path:Alt]` | Supply a whole path |
| Fixed collection | `[8 I32]` | Capacity is a bound |
| Capacity-only binding | `numbers [8 I32] = [1, 2]` | Migrate `numbers {8} = {1, 2}` by supplying the element type |
| Map literal | `["a" = 1]` | Preserve keyed semantics |
| Empty map | `map [String = I32] = [=]` | Key and value types required |
| Implicit wrapper chain | `[outer:[inner:Body]]` | Preserve routing and control scope |

Use `.length()` for both collections and maps. The structural trait migration owns the map change. Update Moth type and value spellings in signatures, defaults, casts, traits, generics, Custom Types, configuration and resources. Preserve explicit copies and access markers. No implicit element expansion or text formatting belongs in ordinary head items.

### 28. Migrate implicit wrapper chains carefully

Every head with more than one actual receiving wrapper requires explicit nesting. Do not mistake a formatter, named insert helper or positional value for a receiver. These heads still have just one receiver.

```moth
[title, center:PROGRESS MATRIX]
[heading, heavy, slanted, red:Heading]
[section, $md:Content]
```

Split a chain at each receiver boundary, keeping each insert and positional value with its original receiver.

```moth
-- Previous implicit chain:
[nav_group, guide_title, nav_link, "#templates", smaller, bold:Templates]

-- Explicit receiver structure:
[nav_group, guide_title:[nav_link, "#templates", smaller:[bold:Templates]]]
```

A final condition or loop in an old head can govern the entire receiving chain. Moving it into the innermost body can change whether an outer wrapper exists or how often it is emitted. Preserve the original selected-output boundary.

```moth
-- Previous:
[panel, bold, if visible:Notice]

-- Equivalent explicit selection:
[if visible:[panel:[bold:Notice]]]
```

`[panel:[bold, if visible:Notice]]` is not a general equivalent: it can leave the panel present when the inner condition produces no output. Check aggregate loops separately from per-element repetition. Preserve authored ordering and whitespace semantics where visible in output. Verify real rendered output, not just successful parsing.

In `tests/cases/template_head_insert_before_head_receiver/`, keep the `title` insert with `outer` and place `inner` in its body. The runtime fragment becomes `$runtime` on its own line followed by `[outer, ins:[inner:Body]]`. Expect `<h1>T</h1><p>Body</p>`. Check `template_slot_defaults_multiple_named_inserts` and `template_stored_named_insert_success` for ordered and stored inserts. Verify the real wrappers in `packages/core/html/@package.moth`, `packages/core/css/@package.moth`, `docs/docs/progress/@entry.moth` and `docs/docs_styles/@package.moth` on the activation tree.

Document flat utility application, reusable named style bundles and explicit element nesting in the HTML package guide and Moth Patterns. Do not replace short, valid utility heads with verbose calls simply to satisfy the one-receiver rule.

### 29. MON format cutover

MON is a literal-data format with a separate codec, not Moth's executable expression grammar. It must adopt the new sequence and map delimiters in the same coordinated change.

```mon
chapters = ["Introduction", "Installation"],
positions = ["intro" = 1, "install" = 2],
drafts = [=],
rows = [[1, 2], [3, 4]]
```

The [MON format](docs/mon/mon-format.mtf) uses quoted text for every completed Moth `String`, including map keys and defaults. The same rule applies when the declaration spells the type `[Char]`. The reader rejects character lists and `[]` under a text schema. Use `""` for empty text. Here `chapters` is a `[String]` containing two texts. Its empty form is `[]`. A single `Char` uses single quotes. There is no concatenation inference, spread, template body, directive, const call or wrapper application in MON.

Keep the standalone Rust codec's `SchemaType::String` and `Value::String` as the text representation. An explicit Rust collection schema with `Char` elements still accepts character lists as sequence data. Do not derive that schema for Moth text or inspect collection contents to choose a representation.

In `crates/moth-mon/src/reader.rs`, migrate `parse_container_value`, `parse_collection_tail`, `parse_map_tail`, value-start classification and `is_number_delimiter`. In `writer.rs`, update `write_collection` and `write_map`, including empty-map output. Audit all delimiter errors, schema/default examples and tests. Keep the reader's existing container dispatch and writer's separate collection/map operations; a shared delimiter does not justify a general format engine. Preserve its standalone dependency boundary, exact numeric materialisation, finite limits, span handling, duplicate-key policy, deterministic writing and ordered data semantics. Reuse `moth-lexical` only for genuinely shared lexical facts. Do not import the compiler parser or TIR into the codec.

The reader and writer switch together. Existing brace-form MON files require a deliberate one-time data migration, not permanent dual grammar acceptance. The format remains ordinary literal data. If a migration tool is justified, make it syntax-aware and test quotes, escapes, braces within quoted text and malformed source. Do not conflate MON migration with arbitrary embedded-language rewriting. Update language/codec compatibility metadata according to the existing version policy. The cutover specifies neither a version number nor a public migration command.

Moth-native MON encoding, decoding and static asset builders have separate roadmap items. This cutover adds no schema representation for unresolved resource paths or open wrappers.

### 30. Repository-wide impact inventory

Parts II and III identify the primary owners. During implementation, inventory the following additional consumers using `AGENTS.md`, `index.md`, token/operation references and actual imports. Record why an inspected owner needs no change rather than forcing a refactor.

- **Lexical and source infrastructure:** shared `moth-lexical`, token schemas/storage, newline and delimiter scanning, retained ranges, header/default parsing, orphan units, diagnostic families, editor token classifications and escaped/raw payloads.
- **Semantic surfaces:** declarations, receivers, generics, traits and unified Custom Types, API indexes, type pretty-printers, capacity/default ordering, const/generic projection and remapping, config/input validation and content-source adapters.
- **Executable consumers:** expression visitors and freezing/compaction, HIR remapping/validation, borrow and lifetime summaries, target capabilities, runtime imports, JS/Wasm/native debug displays and memory/layout contracts. No physical layout change follows merely from syntax.
- **Packages and tooling:** all shipped Core/Builder sources, annotated JS/WAT binding signatures where Moth syntax is used, external API examples, CLI scaffolds, SDK/Lappet consumers and any editor/formatter tooling actually present. Do not invent an integration for an absent tool.
- **Data and tests:** MON code and schema examples, crate tests, generated fixture sources, expected diagnostics/outputs, samples, benchmarks and profiling workloads. Preserve host-language braces.
- **Documentation and roadmap:** section 32's canonical owners, both matrices, Moth Patterns and all affected queued/deferred syntax examples.

Use token/category and typed-operation searches, not punctuation replacement alone. Check fixture-generating Rust strings and embedded examples as well as ordinary `.moth` and `.mtf` files.

### 31. Roadmap handoff

The roadmap assigns one coordinated source cutover to the syntax migration. Keep its completion gates and downstream contracts aligned with the implementation.

1. Use the post-removal tree for the source and codec cutover. The syntax coordinator owns shared callable heads, bodies and subjectless `if` with `when` arms. Channels consumes its checked arm structure and supplies execution. Closure execution follows with its capture, retention, effect and backend acceptance gates.
2. Verify the const foundation and its prerequisite borrow-provenance correction on the activation tree as described in section 15. Recheck concurrent template, numeric, diagnostic, resource and memory changes before assigning work.
3. Use typed bracket loops for collection construction. Immutable collection results from full statement loops remain an open design question.
4. Use the shared repeated statement predicate loops delivered by Custom Types, including option capture. Channels owns channel receive, suspension, exhaustion, endpoint release, invocation joins and stream-draining verification.
5. Update component and browser package proposals to use the new spelling and explicit `String` output boundary. DOM handle types, typed events, Channels, constrained callbacks, lifetime ownership and host ingress retain their separate decisions and implementation prerequisites. Typed bracket construction is not a reason to make a particular Core HTML component type mandatory.
6. Keep multi-resource stylesheets, per-snippet head deduplication, arbitrary typed builder outputs, wrapper factories, typed literal grammars and first-class open templates outside this work. Record genuine dependencies or blockers.
7. Update affected collection, byte sequence, MON and package examples in the roadmap and downstream plans. Preserve unrelated feature commitments and target support limits.

Before retiring the plan under roadmap policy, transfer unique contracts to their permanent owners. Keep callable bodies, statement controls and plain lexical scopes under the ordinary grammar owners.

### 32. Canonical documentation and progress matrices

The user-facing language references own exact source semantics. The developer compiler and build references own stage boundaries, identity, storage and output contracts. Moth Patterns explains how those features compose, rather than defining a competing grammar.

Update the following as part of the coordinated work:

- `docs/docs/collections/`: square-bracket type/literal syntax, homogeneous inference, character collection identity, nesting and spread, explicit membership identity, fixed-capacity proof and map syntax. Retain access/error semantics.
- `docs/docs/templates/`: heads/bodies, contextual construction, empty values, typed slots/defaults, guard-only slots, explicit wrapper nesting, control flow, slot loops and element grouping. Raw text contributes characters only.
- `docs/docs/constants/`, function and generic references: constant values, const function returns, declared generic contribution roles and receiving-type behaviour. Keep declaration and invocation syntax consistent with the callable reference.
- Numeric, Custom Types, access/aliasing and memory references: new type spelling and exact receiving/retention semantics wherever affected. Keep numeric-only inference policy distinct from construction-kind inference.
- `docs/docs/directives/` and `docs/docs/template-directives/`: output-type applicability and evidence from formatters. Preserve source attachment, child-only rules and compiler ownership.
- `docs/docs/project-structure/` and resource references: top-level const-by-default `[ ... ]`, source `$runtime` on a following direct body fragment, direct builder `in` receiving contracts and deferred character segments. Do not revive `#[...]` or `~[...]` as direct entry spellings.
- Core HTML/CSS package references and Moth Patterns: ordinary component types/functions, explicit node rendering to `String`, flat style utilities, reusable named style bundles and explicit element nesting. Update package paths to the current `@core/...` and `@builder/...` namespace policy. Leave proposed API names labelled as such.
- `docs/docs/mon/mon-format.mtf` and its Basic companion: bracket literal data, map spelling and schema-driven distinction from executable Moth templates.
- `docs/docs/cheatsheet/moth-language-cheatsheet.mtf` and its companion references: concise examples of the source rules. Search all documentation sources rather than only the main reference pages.
- `docs/compiler-design-overview.md`, `docs/build-system-design.md` and `docs/compiler-data-layout-design.md` where affected: canonical type interpretation, TIR/constant/public interface boundaries, lowering handoff, source delimiter representation and compatibility. Update memory/backend authorities only for real changed contracts.
- `docs/docs/progress/@entry.moth` and the packages/builders matrix: distinguish accepted/planned support from implementation. Record simple collection syntax, typed structural construction and typed slots/wrappers accurately if delivery is staged. Preserve target-specific unsupported operations and the separate status of const functions, DOM, events and MON-native integration. Track typed bracket loops and repeated option-capture statement loops separately.

Maintain the docs' Basic and Advanced division. Basic should teach a simple collection and text construction before nested splicing and typed wrapper examples. Advanced should explain shape evidence, sharing, generic stability and why builders accept concrete output values. Avoid dense language that teaches implementation details as syntax requirements. Run the actual docs compiler and render representative pages to catch accidental parsing of examples and wrong wrapper migration.

### 33. Regression and validation matrix

Use the current testing guide. Extend existing tests instead of duplicating equivalent cases across stages. Unit tests own grammar and typed failure reasons; integration fixtures prove actual outputs, publication and runtime behaviour.

| Gate | Required coverage |
|---|---|
| A: grammar and evidence | Exact type and output for scalar heads, lists of texts, equivalent `String` and `[Char]` receivers, `[String]` receivers, Byte/numeric receivers, mixed heads, directive conflicts, empty forms (`[]`, `[:]`, `[:   ]`, `[[]]`, `[=]`), both sibling-row orders, rejection of ordinary empty bodies at known types, optional presence, raw-text rejection and layout whitespace. Direct map entries vs call arguments/slot defaults, element-preserving heads, single-expression children, nested templates and independently typed operands, unchanged type suffixes. Accept fixed types with a literal or named capacity and an explicit element type. Reject capacity-only annotations even with a non-empty literal. Preserve `[T]` as a growable type and `[8]` as a value expression. Diagnostics retain original spans. Reject brace-delimited collections and maps in type and value positions. Recognise braced callable heads/bodies, head-only trait requirements, external control headers, plain scopes and region directives alongside parenthesised Custom Type declarations. A nested closure colon or newline inside a call in a bracket head must not switch the outer bracket to text mode, and its brace cannot end an external control header. |
| B: contribution semantics | Explicit one-level `..` in ordinary heads, automatic body composition, fixed/growable sources, fresh nested membership vs stored rows, generic store/splice specialised to scalars, text and nested collections, shared read-only referents, internal sharing after explicit graph copy, correlated branch/call provenance and illegal topology rejection. Effectful operand once, dynamic lengths, early capture before later mutation (including `copy`), failures before/after other effects. Fixed proof from length/capacity, alternatives, repeated slots, loops and nesting. Insufficient bounds rejected across profiles. Preserve empty-fixed rules. |
| C: structural composition | Local/imported typed wrappers, named/positional/default slots, consistent repeated slot types, missing/wrong inserts, defaults vs supplied empty, guard-only validation without evaluation, conditional no-output presence, repeated runtime-slot replay, prefix content and open aliases vs applications using a colon. Reject direct slot spread and check inner spread plus whole-argument routing. One argument versus multiple elements, slot source capture order, direct index output, V1 refusals and removed decorator spellings. Multiple style utilities accepted, second receiver diagnosed, reusable warning style and real migrated Core HTML/docs fixtures. |
| D: semantic publication and execution | Completed constant graphs, stable public slot/output type closure, re-export identity, private types and fingerprint changes; generic materialisation keeps declared roles. Const functions cannot return open wrappers/helpers. Required const and ordinary eager/runtime paths agree on output, order and applicable failures. Debug/release parity of validated semantics; no removed speculative-fold notes/budgets. Resource-bearing values and inactive dependency references survive correctly. HIR and borrow validation cover capture and retention; JS/Wasm/native execution or explicit reachable target refusal. No target-specific construction type. |
| E: full cutover | HTML entry `String` boundary, source `$runtime` attachment and forced runtime lane, direct builder slots, existing per-origin CSS and head dedup contracts, user-defined node rendering. `.mtf`/`.md`, config and source packages. MON round trips, map order/duplicates, nested values, exact numeric schemas, `[=]`, empty data sequences, malformed delimiters, budgets and quoted braces. Source/parity fixtures, code examples, CLI scaffolds, package installation, docs build and rendered output. Verify removal of the old brace-delimited collection and map grammar, the old chain layer and the compatibility routes. |

Run the current `AGENTS.md`-routed format, lint, architecture, test, documentation, backend and benchmark gates. Verify actual definitions of `just bench-frontend-check`, `just bench-check`, `just validate` and `just validate-full` before use. Record omitted platforms/features and reasons. Section 26 owns the performance gate.

### 34. Implementation checks and future work

Sections 25-26 and 33 cover the main gates. Check the following interactions before switching grammar.

- Compare `String` and `[Char]` in calls, generic returns, imported signatures, map keys, body and slot formatting, build inputs and host bindings. Expect identical type identities and behaviour. Check live and frozen diagnostic spellings, conflicts with the predefined name and ordinary MON labels including `String`.
- For empty-body rejection, test every receiving site, including parameter, return, field, slot and entry fragment. Compare retained whitespace, discarded layout, supplied empties, wrapper application and controls emitting zero elements.
- Track deferred character segments through composition, import and spread to two output destinations. Check outer counts independently of inner characters. Reject required const observations before placement. Only `Char` supports deferred producers.
- Check grouped expressions, independent text and map children, incompatible row/scalar mixes, wrapper arguments and directive operands against one owner of each resolved role.
- Check repeated slot and wrapper emissions against fixed bounds in both profiles.
- Measure before widening TIR, adding HIR operations or extracting shared components. Keep the cheap literal path and remove obsolete chain handling.
- Test directive placement, operands and composition independently of output-type eligibility using the compiler-owned registry.

The following possibilities are outside the cutover and do not block implementation.

- Implicit interpolation of Custom Types using infallible `CASTABLE_TO_STRING` evidence would need a concrete benefit to users or the implementation. Only explicit conversion uses that evidence here.
- A trait for user-defined map keys would need agreement between equality and hashing and stable keys while stored. This work introduces no such trait.
- A compiler-supported `[Byte]` body could read binary-number tokens and ignore layout. This would need a separate decision on element types, literal syntax, type selection and diagnostics. It grants no user-defined parsing hooks.

Keep independently annotated slot types, new const-function map operations, user-extensible template semantics, implicit nominal construction, runtime open templates, ancestor-slot routing, map splicing, text/byte equivalence, automatic HTML node rendering and component frameworks outside this migration.

Any further semantic choice that materially changes a worked example, public contract, evaluation order or source acceptance requires design review. Do not silently broaden the language to pass migrated tests.

### 35. Activation and completion

Start implementation only after the project lead activates the coordinated migration and the roadmap prerequisites in section 15 are satisfied. Complete gates A-E and section 26, delete obsolete grammar and chain-only paths, verify the permanent references and update the roadmap and progress matrix. Review the diff against the code-review guide for deletion, consolidation, justified specialisation and remaining opportunities.

## Reference baseline and source anchors

These historical snapshots locate the code and decisions behind the migration. Verify paths, prerequisites and performance on the activation tree. In particular, the BC-06 investigation motivates the authored-position `copy` check in section 6. It cannot replace a production-path regression test.

- [Main roadmap at d6b32308](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/docs/roadmap/roadmap.md), [Const foundation roadmap at e235a04c](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/docs/roadmap/roadmap.md), [const foundation plan](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/docs/roadmap/plans/const-functions-evaluation-foundation-and-semantics-plan.md) and [production borrow companion](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/docs/roadmap/plans/production-borrow-checker.md) - publication and provenance prerequisites.
- [Curly literal dispatch](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/src/compiler_frontend/builtins/expression_parsing.rs), [expression dispatch](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/src/compiler_frontend/ast/expressions/parse_expression_dispatch.rs), [template expression parsing](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/src/compiler_frontend/ast/expressions/parse_expression_templates.rs) and [receiving context at e235a04c](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/src/compiler_frontend/type_coercion/parse_context.rs) - concrete consolidation seams.
- [Head-chain implementation](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/src/compiler_frontend/ast/templates/tir/slot_composition/head_chain.rs), [slot expansion owner](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/src/compiler_frontend/ast/templates/tir/slot_composition/schema.rs) and [fixed collection reference](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/docs/docs/collections/fixed-collections.mtf) - verified deletion targets and retained constraints.
- [Compiler design overview at d6b32308](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/docs/compiler-design-overview.md) - semantic stages, TIR, const evaluation, exact numeric receiving rules, public interfaces, memory and HIR.
- [Build system design](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/docs/build-system-design.md) - entry/root destinations, text resource placement, package boundaries and linking.
- [Tokenizer](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/src/compiler_frontend/tokenizer/lexer.rs#L987) and [receiving context](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/src/compiler_frontend/type_coercion/parse_context.rs#L88).
- [Template head lookup](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/src/compiler_frontend/ast/templates/template_head_parser/head_parser.rs#L629), [implicit wrapper-chain composition](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/src/compiler_frontend/ast/templates/tir/slot_composition/head_chain.rs#L259) and [public folded values](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/src/compiler_frontend/folded_value.rs#L195).
- [Collection literal lowering](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/src/compiler_frontend/hir/hir_expression.rs#L692), [loop lowering](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/src/compiler_frontend/hir/hir_statement/loop_lowering.rs#L1595) and [target validation](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/src/backends/backend_feature_validation.rs#L1385).
- [Collection/map parser](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/src/compiler_frontend/ast/statements/collections.rs), [type grammar](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/src/compiler_frontend/declaration_syntax/type_syntax/parse.rs), [token scanning](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/src/compiler_frontend/utilities/token_scan.rs), [contribution shape](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/src/compiler_frontend/ast/templates/tir/contribution_shape.rs), [slot layout](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/src/compiler_frontend/ast/templates/tir/slot_layout.rs), [MON reader](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/crates/moth-mon/src/reader.rs) and [writer](https://github.com/nyejames/moth/blob/e235a04c5d282e6cd41c0ec86b77a31c60055101/crates/moth-mon/src/writer.rs) - additional implementation owners.
- [Template slots](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/docs/docs/templates/template-slots.mtf), [template control flow](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/docs/docs/templates/template-control-flow.mtf) and [fixed collections](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/docs/docs/collections/fixed-collections.mtf).
- [Core HTML](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/packages/core/html/%40package.moth) and [Core CSS](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/packages/core/css/%40package.moth).
- [Access and aliasing](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/docs/developer-docs/memory-management/access-and-aliasing/access-and-aliasing.mtf), [MON format](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/docs/docs/mon/mon-format.mtf) and [historical combined producing/option loop plan](https://github.com/nyejames/moth/blob/d6b323082777e73663c8eacd6e03852f97d7e769/docs/roadmap/plans/collection-producing-and-repeated-option-loops-plan.md).

The earlier template-owned resource proposal grants no implicit stylesheet effects. Section 14 defines the entry boundary.
