# Moth Final Surface Syntax

**Accepted surface | Updated 10 December 2026**

This record describes the final language surface for the coordinated syntax migration. The canonical topic references linked below own each feature's complete semantics. [Unified Bracket Construction](unified-bracket-construction-design.md) owns construction, splicing, slots and wrappers. Examples here use the accepted target grammar and are independent unless a later example explicitly uses an earlier declaration.

Text has type `[Char]`. Ordinary bracket heads store one element per item. Use `..` to expand one collection level. Bodies and slots compose under their receiving type. A plain empty colon body is invalid even with a declared type. Keep structural applications such as `[card:]` and `[$in title:]`. See [Template basics](docs/templates/template-basics.mtf) and [Collection literals](docs/collections/collection-literals.mtf). The spelling `String` follows ordinary name lookup. Only compiler-owned character producers may defer resource resolution. Standalone `select` introduces a channel readiness statement.

The public source cutover follows hard removal of Wire and Route, completed profile-independent const publication and production provenance/access prerequisites. It starts after the integrated syntax branch becomes the primary development branch. Closure execution, Channels and physical memory delivery retain their own capability gates. Publishing this design does not claim compiler support.

The [task dashboard worked example](moth-final-syntax-worked-example.md) combines the accepted syntax, Custom Types, error handling, traits, retained callbacks and declared regions in one small program. It assumes those later capability gates have also landed.

## 1. Enclosing forms and boundaries

| Form | Meaning |
|---|---|
| `name {parameters -> results: statements}` | Named callable declaration |
| `callback {parameters -> results}` | Receiving callback signature |
| `{names: statements}` in a callback receiving position | Contextual closure body |
| `TRAIT = {method {This -> Result},}` | Trait containing method requirements |
| `if condition { ... }`, `loop source \|names\| { ... }`, `catch \|err\| { ... }` | Control header followed by its executable body |
| `{statements}` in statement position | Plain lexical scope |
| `$region scratch` before an eligible statement | Declared lifetime regions for that statement's directly owned bodies |
| `Name = (fields : variants)` | Custom Type declaration |
| `f(...)`, `Type(...)`, `Type::Variant(...)` | Call or named construction |
| `(field = value)` | Const anonymous value or runtime construction under an established anonymous receiver |
| `[T]`, `[N T]`, `[K = V]` | Sequence and map types |
| `[...]`, `[head: body]` | Collection or map construction under its receiving contract |
| `select { ... }` | Fair channel readiness selection |
| `\|names\|` | Contextual loop, pattern or catch captures |

Braces enclose executable scopes or signatures. Control headers precede their bodies, and plain scopes contain statements directly. A callable places its head inside braces and separates that head from its implementation with a colon, even when either is empty. Callback signatures and trait requirement lists have no implementation separator. Colon presence alone does not classify a brace pair.

Parentheses support calls, construction, grouped expressions and Custom Type declarations. Brackets support collection/map types and collection and map construction. Pipes bind values supplied by loops, patterns and catches. Colons also separate variants from common fields, template bodies from their heads and arm bodies from `case` or `else` headers. Each enclosing form owns its nested punctuation.

Opening braces stay on the same logical line as their introducer or name and modifiers. Inside callable and trait heads, newlines are whitespace, not separators. Parameters, ordinary result slots and trait requirements use commas, with optional trailing commas at their list boundaries, including before an outer arrow or colon. Whole Never `-> !` is not a result list. Canonical named-function layout starts the signature on a new line after `{` and puts the implementation colon on its own line. When the head is empty, with no parameters and no return contract, keep the colon beside the opening brace as `name {:`. These are formatting conventions. The grammar also accepts a nonempty head and colon on the opening line. Short receiving signatures may remain inline.

External control headers use ordinary logical-line expression continuation. Their body begins at the opening brace at the control's own nesting depth. A closure argument inside a call or constructor retains its nested braces and colon. Parsing uses those existing boundaries without semantic or casing guesses. A `$region` directive on the preceding line attaches to a complete statement, so the opening brace of a plain scope needs no introducer on that line.

Body statements retain ordinary logical-line boundaries. An empty or single-statement body may share its header's line. Closing braces may follow a statement or another closer, and enclosing punctuation may follow a closer. Binary `else:` and match arm headers begin logical lines. Indentation is formatting, not grammar. Literal text, comments and embedded languages keep their own punctuation.

## 2. Named functions and callable bodies

```moth
greet {
    name [Char] -> [Char]
:
    return [: Hello, [name].]
}

refresh {:
    io.line("Refreshing")
}

version {
    -> [Char]
:
    return "1.0"
}

double #{
    value I32 -> I32
:
    return value * 2
}

identity type T {
    value T -> T
:
    return value
}

answer #= double(21)
greeting = greet("Priya")
```

The const marker stays independent of the head/body colon. `name #{...}` is canonical and same-line whitespace between `#` and `{` is permitted. Existing const eligibility and bounded execution rules remain. Ordinary functions remain runtime functions in every profile.

Functions, methods and generic functions share this head grammar. Receiver methods remain top-level functions in their named type's file, beginning with `this Type` or `this ~Type`. Existing declaration placement remains. Plain scopes do not enable nested named definitions or executable config bodies. The separately planned generic redesign does not follow merely from the delimiter change.

Returns are explicit. Ordinary callable result contracts admit zero or more success slots and an optional final typed error slot, or whole Never `-> !`. Multiple results remain separate slots. `then` supplies a value-producing control's result, while `return` exits its callable. [Function declarations](docs/functions/function-declarations.mtf) and [returns](docs/functions/returns-and-multiple-values.mtf) own those rules.

Foreign annotations use the same head-only notation within their restricted ABI:

```js
/** @moth.sig emphasize {text [Char] -> [Char]} */
```

The spelling adds no foreign callbacks, generic signatures, async or new result ABI. Moth-facing names follow Moth naming independently of host export names. [Foreign bindings](docs/packages/external-binding-contracts.mtf)

## 3. Contextual closures

```moth
label {
    text [Char],
    formatter {value [Char], prefix [Char] = "Label: " -> [Char]},
    -> [Char]
:
    return formatter(text)
}

suffix = "!"
caption = label("Save", {value, prefix:
    return [..prefix, ..value, ..suffix]
})

Button = (
    label [Char],
    on_click {},
)

button = Button("Save", {:
    io.line("Saved")
})
```

A receiving declaration supplies the types, access modes and results. A literal names every incoming argument and supplies a complete ordinary body. The body can declare locals, loop, branch, return multiple values and use its declared error or optional result contract. There is no implicit trailing-expression return. Moth closure `=>` and callable parameter pipes are removed.

A closure establishes fresh callable control targets and numeric inference ownership. `return`, `return!`, `?` and `!` leave that invocation. `break`, `continue` and `then` cannot target a construct outside it. A plain scope inside the body preserves its surrounding targets. Each closure starts with checked arithmetic, independent of a formation-site `$fast_math`. Its own eligible statements may carry constraints. Invocation constraints inspect actual callback effects.

Finite nested receiving signatures are allowed:

```moth
with_reader {
    action {read {-> [Char]} -> [Char]},
    -> [Char]
:
    return action({: return "ready"})
}

message = with_reader({read:
    return read()
})
```

Ordinary input defaults are declaration-owned compile-time values. Invocation routes supplied arguments and completes omissions before execution. Names and defaults govern calls through that receiver, not executable signature compatibility. Forwarding uses the new receiving declaration's names and defaults. Public contracts and fingerprints preserve these observable receiving facts. A callback slot itself remains required and has no default closure literal.

Nested retention destinations resolve within the immediate containing signature. Retaining an outer callback grants no permission to retain callbacks passed on later invocations. `into return` still names the enclosing receiving callable's single success owner, not a callback result slot.

The [closure reference](docs/closures/closures.mtf) owns contextual admission, shared/exclusive capture rules, borrowed results, retention, repeated invocation and transitive no-suspend proof. Retained exclusive captures remain prohibited. Callback fields remain non-copyable, including when an inactive variant contains one. This design adds neither unrestricted function values nor const closures. Named monomorphic function references remain a separate design question.

## 4. Traits

```moth
DISPLAYABLE = {
    display {This -> [Char]},
}

Label = (text [Char])

display {
    this Label -> [Char]
:
    return this.text
}

Label must DISPLAYABLE

MARKER = {}
```

A trait declaration uses `=` followed by a head-only, comma-separated set of method requirements. Empty marker traits use `MARKER = {}`. This remains a static declaration, with no runtime trait value or assignable trait object. Remove the declaration-opening `must`, while retaining conformance `Type must TRAIT` and incompatibility `A must not B`. Structural classification precedes naming validation. Existing `This` and `~This` requirement rules remain. [Traits](docs/traits/trait-declarations.mtf)

## 5. Custom Types and anonymous values

```moth
Request = (
    url [Char],
    attempts I32 = 0,
    metadata = (
        source [Char] = "manual",
    ),
:
    Pending,
    Complete = (response [Char]),
    Failed = (message [Char]),
)

pending = Request::Pending("/home")
failed Request = ::Failed(url = "/home", message = "offline")
```

Common fields exist in every variant. A variant section requires its colon and at least one variant. Common fields precede selected payload fields in constructor routing. Supplied expressions run once in authored order. A field-only type uses `Type(...)`, while any variant-bearing type requires variant selection. Count common and payload fields together: zero fields use bare `Type::Variant`, otherwise parentheses are required even when every field defaults. A zero-payload declaration is a bare variant name, not `Variant = ()`.

Named and anonymous Custom Types remain nominal. Inline children derive stable hidden identities from their owning declaration. Const literal sites may establish their own identities. Runtime values cannot invent anonymous types, even when their initialisers could be folded. A fresh runtime literal under a known anonymous receiver constructs that exact type, while an existing equal-shaped value never converts implicitly. Named types retain named constructors.

Recursive inline field-only defaults remain available when every leaf defaults. Named child fields need explicit defaults. Inline variant-bearing fields remain required in V1 and no variant is selected implicitly. Defaults cannot depend on generic parameters. A supplied nested literal uses its child's defaults, without deep-merging a parent default.

Every runtime anonymous literal node needs an established receiving type, recursively:

```moth
Marker = ()
marker = Marker()
Container = (child = ())
container = Container(child = ())
empty_value #= ()
runtime_empty = empty_value

check_empty_values {:
    -- Invalid: these runtime literals have no receiving type.
    empty = ()
    holder = (child = ())
    person = (name = "Priya", age = 30)
}
```

Contextual anonymous child construction remains available. Const empty values and config `html #= ()` remain valid, and a whole const anonymous value may still be materialised at runtime with its existing identity. `#` changes evaluation time, not type family.

[Custom Types](docs/custom-types/overview.mtf) owns mutation, field/payload access, default completion, equality and copy. [Constant custom values](docs/constants/constant-custom-values.mtf) owns graph publication and materialisation. The new callable surface does not change those contracts.

## 6. Conditionals and matches

### Binary conditional

```moth
label = if ready {
    then "Ready"
else:
    then "Waiting"
}

short_label = if ready then "Ready" else "Waiting"
```

A statement conditional may omit `else:`. A value-producing one requires it. Binary `else:` aligns with its `if` statement. There are no else-if chains. Value-producing controls retain their closed receiving sites and result-completeness rules.

### Subject match

```moth
label = if request {
    case Pending:
        then "Waiting"

    case Complete |response|:
        then response

    case Failed |message|:
        then message
}
```

The first significant `case` selects matching before any Bool check of the subject. Evaluate the subject once, then consider arms in source order. Full matches omit the old outer `is`. Single-pattern predicates retain it, for example `if request is Complete |response| { ... }`.

The first case begins on the next logical line after the opening brace. Later `case` and match `else:` headers also begin logical lines. Arms are canonically indented one level and their statements another. At least one case is required, each case has a body and a final statement fallback may be empty. Commas do not delimit arms or statements.

Named selective captures, renaming, mutable activation after successful guards, persistent false-guard effects and exhaustiveness retain their existing semantics. A reserved `case` at the active match depth starts an arm even when malformed, supporting a diagnostic at the missing separator without consuming the next arm. [Pattern matching](docs/branching/pattern-matching.mtf)

### Ordered subjectless selection

```moth
action = if {
    case health <= 0:
        then "retreat"

    case enemy_visible:
        then "attack"

    else:
        then "wait"
}
```

Ordinary Bool or single-pattern predicates run in source order and select the first successful arm. Each reached subject is evaluated once. Existing capture and guard rules apply. At least one case and a final `else:` are required, with an empty fallback permitted only for statements. An ordinary receive expression used within a predicate remains an actual, potentially waiting receive, not an offer.

### Channel readiness selection

```moth
select {
    case incoming = << reader if listening:
        handle(incoming)
    case pending >> writer:
        io.line("sent")
    else:
        io.line("nothing ready")
}
```

A standalone `select` statement offers at least one channel operation. Visit the arms in source order. Evaluate the guard of each arm once, then prepare its operands once if enabled. Preparation cannot suspend. The receive binding is available only in its winning body. Arbitration is fair and commits at most one operation atomically. An optional final `else:` runs immediately when no operation is ready. Omit it to wait. A receive inside an ordinary `if` predicate executes when reached and may wait. It cannot probe readiness. See [Channels](docs/async/channels.mtf) for errors, lifetime and cancellation.

## 7. Loops and recovery

```moth
loop names |name, index| {
    io.line([: [index]: [name]])
}

loop 0 to 10 by 2 |number| {
    io.line([: [number]])
}

loop ~scanner.next_token() is |token| {
    inspect(token)
}

count ~= 0
loop {
    ~count += 1
    if count is 3 {
        break
    }
}

value I32 = cast text catch |err| {
    io.warn(err.message)
    then 0
}
```

An omitted statement loop header means `true`. `loop { ... }` has the same control, scope, scheduling and const execution behaviour as `loop true { ... }`. Without a reachable break targeting it, execution cannot resume after the loop. Body returns and error propagation still escape their callable and do not establish Never. Even an empty const spin consumes the ordinary interpreter work budget.

Exclusive ranges use `to` and inclusive ranges use `through`, for example `loop 0 through 10 by 2 |number| { ... }`. Collection/range evaluation, signed steps and repeated predicate semantics remain. This removes the range use of `&`, leaving that symbol unassigned. Template loops keep their separate grammar and const restrictions. `[loop: ...]` remains invalid.

A catch without a binding uses `catch { ... }`. Inline `catch then ...` and `catch |err| then ...` remain. Recovery covers its selected whole expression and preserves earlier effects. [Loops](docs/loops/conditional-loops.mtf) and [catch](docs/errors/catch-and-recovery.mtf)

## 8. Plain scopes and region directives

```moth
{
    temporary = calculate()
    inspect(temporary)
}

$region scratch
{
    {
        bytes [Byte] into scratch = [77, 79, 84, 72]
    }
    io.line([: [bytes.length()] bytes])
}

$region scratch
loop names |name| {
    message [Char] into scratch = [: Hello, [name].]
    io.line(message)
}
```

Plain scopes reuse lexical visibility and no-shadowing. They preserve surrounding return, loop and `then` targets, produce no implicit result and create no declared lifetime region or task join. Inferred storage can outlive a local binding when normal proof permits. Existing endpoint release obligations still apply at source-scope exit.

`$region` takes one bare `snake_case` name and follows ordinary source-directive attachment. It introduces a label, rather than evaluating an operand. Its immediate target must be a standalone runtime plain scope, loop, statement conditional/match or readiness selection. It does not search inside a declaration, assignment or expression for a body. Functions, closures, catches, value-producing controls, individual arms, types and templates are not direct targets. An eligible annotated plain scope inside an executable body remains available.

Each directly owned body gets its own declared-region identity. A plain scope enters once, a loop enters a fresh activation on each iteration and a conditional or match enters only its selected body. Header, source, subject, pattern, guard and offer evaluation happen before entry and cannot name the new region. Their values keep ordinary ownership and any required backing lifetimes. The annotation does not recursively turn nested bodies into regions. For a lifetime spanning an entire loop, annotate an enclosing plain scope.

Only explicit `into name` places fresh storage or an independent copy there. Current-body placement is valid. Ancestor placement remains invalid when a conditional, repeated or callable boundary lies strictly between the declaration and destination body. Straight-line plain scopes remain transparent to permitted placement and destination visibility. Check label collisions in each body's environment, including its captures. One unused-region warning belongs to the directive only when none of its labelled bodies contains a valid authored placement targeting it.

Region exits preserve bulk cleanup, cycle and escape rules. An iteration ends before the next step or condition and closes on its control-flow exits, including cooperative cancellation. Neither region exit nor plain-scope exit joins children, and fatal traps retain their existing instance-invalidation contract. There are no anonymous declared regions, `into _` or labelled control exits. [Plain scopes](docs/language-overview/blocks-and-statements.mtf), [source directives](docs/directives/directives.mtf) and [declared regions](docs/memory/declared-regions.mtf) own the complete contracts.

## 9. Naming and literal-data boundaries

| Category | Required spelling |
|---|---|
| Functions, methods, values, constants, fields, parameters, captures, regions and namespaces | `snake_case` |
| Custom Types, variants, aliases and generic parameters | `PascalCase` |
| Traits | `UPPER_CASE` |
| Import aliases and public renames | Resolved symbol category |

Structural and semantic classification precedes hard naming validation. Case may rank suggestions for malformed input, but does not select the interpretation of valid code. Every ordinary constant follows snake_case, including top-level constants. Core Math exposes `pi`, `tau`, `e`, `sqrt_2`, `ln_2` and `ln_10` with unchanged F64 values and explicit imports. No uppercase aliases are retained. Host identifiers retain their own language's naming.

Unicode lexical validity and reserved-name rules remain shared with MON. Reserve `case`, `into`, `through` and `select` across ASCII case and leading underscores. Quoted text keys are data. Release `String`, `async`, `checked` and `yield` for ordinary lookup. Case checks apply to cased letters, including the first cased letter for PascalCase. Fully uncased scripts are allowed in structurally determined categories. Do not add Unicode normalisation or impose source category casing on literal MON names. Type-like generic metadata remains distinct from ordinary value constants. [Naming](docs/language-overview/comments-and-naming.mtf)

MON remains literal data decoded against a prepared schema. Its Custom Type schemas preserve common/payload defaults, nominal qualifiers and explicit `none`. Compiler-derived anonymous defaults arrive as ordinary validated defaults, without codec inference or evaluation of Moth source. Bracket sequences and maps cut over with Moth. Encode exact `[Char]` as quoted text, including empty text, map keys and defaults. Use `[]` for an empty collection of texts and `[""]` for one empty text. [MON](docs/mon/mon-format.mtf)

## 10. Migration and acceptance

One retained grammar owner handles each delimiter/head. Reuse ordinary callable bodies, signature members and lexical scopes. A closure resets callable control/numeric ownership, while a plain scope preserves surrounding control. Keep the foreign ABI parser bounded. Later stages consume resolved types, places, operation modes and lifetime facts without reparsing source.

The coordinated implementation removes old collection delimiters, colon/semicolon bodies, parenthesised declared parameters, callback pipes, Moth `=>`, outer-match `is`, declaration `must`, trait declarations without `=`, inclusive `to &`, runtime fragment `~[...]` and both earlier named-region brace spellings. Runtime entry fragments instead use the parameterless source directive `$runtime` on the preceding line. Bare fragments stay const-required and mixed fragments retain source-order assembly. The superseded all-braced control heads and colon-prefixed plain scopes are not alternate syntax. Keep contextual pipes, callable head/body colons, conformance `must`, inline if/catch and bracket template controls. Raw content and embedded languages retain their bytes. The shared lexical cutover reserves `case`, `into`, `through` and `select` and releases obsolete bare `async`, `yield` and `checked` reservations without enabling their old grammar. Neither `$region` nor `$runtime` adds a bare keyword. The shared policy releases `String` and its case and leading-underscore variants.

| Accepted case | Nearest rejected case or required distinction |
|---|---|
| `work {:}` and `work()` | A declaration body without its colon, or call syntax used to declare parameters |
| `TRAIT = {method {This},}` and `MARKER = {}` | A trait implementation body, omitted `=`, missing requirement comma or wrong category case |
| A contextual `{value: return value}` | An independently inferred closure binding, missing receiving signature or implicit tail result |
| Nested callbacks and ordinary input defaults | Callback-slot default literal, nonlocal control exit or inherited formation-site fast mode |
| Full match with logical-line cases | Missing case colon, nested case stealing an outer arm or a nested closure brace ending the outer control header |
| Ordered subjectless predicates | Missing fallback, no cases or mixed channel offers |
| `select` with one or more offers and optional fallback | Reject `if select`, `if <>`, bare predicate arms, missing offers and guards reading the prospective binding |
| `[first, second]`, `[..first, ..second]` and `[:[first][second]]` with text inputs | Two texts versus one joined text. Reject ordinary `[:]` and a trailing empty body on ordinary values |
| `[img, logo:Alt]` and `[img, [..base, ..file]:Alt]` | Reject `[img, ..logo:Alt]` at the direct slot spread |
| `loop {}` and `loop true {}` | Captures without a source, malformed range or `[loop: ...]` |
| Plain `{}` and `$region scratch` on an eligible following statement | Old `{scratch: ...}` regions, statement `{: ...}`, `into _`, unsuitable direct targets or ancestor placement across an intervening conditional/repeated/callable boundary |
| One `$region` on a statement loop or match | Cross-iteration retention, header access to its new label, capture collisions or one warning per unused alternative |
| Contextual runtime anonymous construction and const anonymous values | Any runtime anonymous literal without an established receiver, including a nested leaf |
| Inclusive `through` and exclusive `to` | Superseded `to &` or an invented new use of `&` |
| `$runtime` before a direct entry body fragment | Inline `~[...]`, runtime named `$in` or silent runtime promotion of a bare fragment |
| Nested callback inside a call inside a bracket head | Its colon/newlines must not switch the surrounding bracket into text mode |
| Source naming diagnostics | MON names remain governed by lexical/schema rules and embedded host names remain unchanged |

At activation, inventory the real executable corpus rather than pinning a test count. Preserve each case's semantic purpose, expected stage, stable diagnostic reason and runtime/target outcome. A former semantic negative cannot count as preserved merely because it now fails parsing. Carry assigned syntax bug closures and audit gates through the coordinated implementation. Migrate executable packages, scaffolds, foreign annotations and fixtures with the compiler cutover. Publish source and codec cases for the [editor activation](../editors/roadmap.md) that follows. The documentation highlighter previews accepted syntax in listings. Remove its temporary word overrides when the shared lexical inventory catches up.
