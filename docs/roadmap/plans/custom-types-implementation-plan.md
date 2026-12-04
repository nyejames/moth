# Custom Types Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` or `superpowers:executing-plans` to implement this plan task by task when those skills are available. Follow the repository's approved workflow if the user has selected one. Read the whole accepted contract before taking a task. Checkboxes track implementation work, not approval of a new language design.

**Goal:** Unify named structs, choices and anonymous records as nominal Custom Types, with common fields, an optional closed variant set and one construction, default, access and matching model.

**Architecture:** Keep one canonical Custom Type definition in `TypeEnvironment`. Parse declaration syntax once, resolve constructor and pattern members in AST and pass completed identities, field selectors and access facts into ordinary HIR. Reuse the const graph publication, borrow, lifetime, generic and backend owners rather than introducing anonymous-type or pattern-specific execution systems.

**Tech stack:** Rust compiler workspace, Moth source and documentation, the standalone `moth-mon` codec, the existing JavaScript backend and supported WebAssembly target validation.

**Spec:** The owner-approved contract in sections 2-10 records the design interview. The focused references under `docs/docs/custom-types/`, `docs/docs/constants/constant-custom-values.mtf` and the routed language, compiler and memory authorities own the permanent contract. Phase 0 reconciles those references and the work queue without implementing the compiler changes.

| Status | Current slice | Blockers | Next action |
| --- | --- | --- | --- |
| Documentation prepared, implementation queued | Phase 0 complete: accepted references and work queue reconciled | Compiler activation requires the primary development branch and the delivered const publication, production borrow and typed-construction capabilities below. | Verify the integrated foundations and primary-branch boundary before activating Phase 1. Keep Phases 1-7 pending. |

## Global constraints

- User decisions in this plan supersede the earlier struct, choice and anonymous-record proposals only where explicitly identified.
- Choose the best final language design. Refactoring cost does not justify preserving an inferior source model.
- Keep nominal identity. Identical field shapes do not make two independently declared types compatible.
- Use one owner for every grammar, type, default, projection and access fact.
- Keep tokenisation and declaration-shell parsing single-pass at their existing owners. Retain source-owned token ranges rather than cloned token trees.
- Use compact semantic IDs and existing stage-local stores. HIR is the first backend-facing semantic IR. TIR stays AST-local.
- Runtime borrow and lifetime validation remain mandatory. Required const execution uses its existing bounded interpreter and generational access checks.
- Preserve exact numeric identities, authored evaluation order, ordinary reference semantics and explicit `copy`.
- Keep source diagnostics, infrastructure failures and proven compiler bugs in their existing separate lanes.
- Moth is pre-release. Ship one current grammar with no compatibility parser, legacy constructor API, forwarding shim or migration-only source mode.
- Keep common source, token and diagnostic record layouts within the locked data-layout contracts.
- Add no new general inference engine, reflection, structural conversion, recursive pattern engine or runtime type mechanism.
- Keep the closure implementation separate. This work supplies the type and pattern contracts that callbacks will consume.
- Match target claims to actual executable support. Full Wasm aggregates, regions, Channels and a Moth-native MON runtime are separate capabilities.
- Documentation uses British English, basic ASCII and the surrounding Rust Book style. Keep actual source syntax exact.
- Record activation revisions and measurements in working notes. A queued plan does not pin a baseline commit.
- Finish every meaningful slice with focused validation and a Slice review. Apply the existing syntax-cutover audit obligations at integrated phase boundaries.

## Review focus

These cross-feature conditions are easy to miss even when individual features pass. Each has an owning acceptance family in section 14.

| Condition | Required behaviour | Acceptance owner |
| --- | --- | --- |
| A hidden type crosses a module boundary through a named enclosing type or exported constant | Preserve the original nominal identity without exporting a synthetic source name or leaking donor-local IDs | CT-04, CT-05 |
| A derived default is used twice and itself contains repeated child references | The two applications are independent, while sharing inside each application is preserved | CT-03, CT-05 |
| A guard mutates a sibling field that aliases a captured child by another route | Use actual projection and allocation identity. Different names alone do not prove disjointness | CT-08 |
| A payload capture remains live across a whole-value replacement | Reject invalidation of the matched subject or selected payload. Permit replacement after the capture's last potential use | CT-07, CT-08 |
| A source field is named `tag` or another backend-sensitive name | Preserve the field and discriminant independently without reserving implementation names in Moth | CT-11 |

---

## 1. Mandate, scope and sequencing

This is one phased Custom Types plan. It owns the replacement of the separate struct and choice semantic families, anonymous value construction and the shared predicate-loop work that now belong to the same feature.

The existing syntax migration continues to own unrelated bracket construction, executable braces, logical-line rules, regions and Channels syntax. Its Custom Type declarations, function parameter delimiters and old payload-pattern rules must be reconciled with this contract. There must be no competing tasks implementing the old declaration surface.

The authorised documentation checkpoint executes Phase 0 on `moth-new-syntax`. It publishes the accepted contract and reconciles the work queue. Compiler implementation remains queued. The branch becomes the primary development branch only after the foundation integration and activation evidence in section 1.1 are satisfied.

### 1.1 Capability prerequisites

Before the implementation cutover:

1. Complete the hard removal of Wire and Route and retain their surviving ordinary call and constructor controls.
2. Deliver profile-independent semantic construction. Required const evaluation must not depend on optimisation profile or produce runtime const-function bodies.
3. Deliver bounded const storage, graph-preserving freeze, import and runtime materialisation. Shared children, distinct allocations, readonly retained inputs and multi-result sharing must survive every handoff.
4. Deliver the production provenance and borrow facts needed to distinguish binding cells, aggregate slots, referenced child allocations and projections. Mutable pattern captures require real alias identity and field-sensitive conflict reasoning.
5. Deliver the existing compact typed-expression, retained numeric-origin and ordinary nominal construction handoffs. No pending type or inference recipe may escape into HIR or a public interface.
6. Integrate the foundations onto the syntax branch and establish its role as the primary development branch before switching the source grammar.

Verify capabilities with executable witnesses. A merged branch name or a passing local storage test is insufficient evidence for imported graph identity or runtime borrow correctness.

Independent documentation preparation can proceed before these prerequisites. Internal type renames, const store changes, HIR rewrites and borrow facts are not harmless preliminary work.

### 1.2 Execution boundaries

The phases below are implementation and review units, not public dialect versions. Prepare coupled parser, semantic, codec and corpus changes on the same integration tree. Publish a source cutover only when its consumers and required checks are coherent.

An internal consolidation may land earlier when existing supported source exercises it and remains correct. New-only scaffolding lands with its consumer. Do not keep two parsers simply to make the phase list easier to commit.

### 1.3 Required authorities

At activation, read `AGENTS.md` and its routed material from the implementing worktree. In particular:

- `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/developer-docs/style-guide/testing.mtf`
- `docs/developer-docs/style-guide/validation.mtf`
- `docs/developer-docs/language/overview.mtf` and every affected unsuffixed reference
- `docs/compiler-design-overview.md`
- `docs/compiler-data-layout-design.md`
- `docs/build-system-design.md`
- `docs/developer-docs/memory-management/overview.mtf` and the access, borrow, lifetime and backend leaves it selects
- `docs/moth-surface-syntax-design.md`
- `docs/unified-bracket-construction-design.md`
- `docs/docs/progress/@entry.moth`
- `docs/roadmap/roadmap.md`

Read the relevant authorities in full for cross-stage changes. Check current progress, active sequencing, open findings and the bug queue. Source paths in section 11 are an inspected owner map, not permission to restore an API that the foundation work has replaced.

## 2. Design philosophy and terminology

A **Custom Type** is a nominal compound type with ordered common fields and, optionally, one closed set of alternatives. External receiver methods belong to the named type under the ordinary same-file rules.

A **variant** selects one alternative representation of that type. Its payload fields exist only for that alternative. A variant is not a separate type, subtype or namespace for methods.

An **anonymous custom type** has the same value semantics but no independently writable source type name. Its identity comes from an inline type declaration or a value-literal site, depending on context.

`#` expresses compile-time evaluation or binding. It does not choose a different aggregate type family. Replace the source-language terms "runtime anonymous record" and "const record" with "anonymous custom type" or "anonymous custom value", adding "compile-time" when the evaluation context matters.

"Record" may remain a technical term in MON's data model, external APIs or generic compiler prose about storage. It must not describe a second Moth source type system.

The design has three deliberate separations:

- Parentheses enclose declared members and supplied arguments according to their surrounding grammar.
- Braces enclose executable scopes and the already accepted braced declaration bodies such as traits.
- Pipes enclose contextual bindings, callback signatures and closure parameters.

The colon makes the variant section explicit. Case reinforces the distinction and selects named type declarations where necessary. The parser never guesses a member's role from the fields that happen to follow it.

## 3. Accepted source grammar

### 3.1 Representative declaration

~~~moth
Request = (
    url String,
    retries I32 = 0,

    metadata = (
        timestamp I64,
        source String,
    ),

    on_complete |response String|,
:
    Pending,
    Complete = (
        response String,
    ),
    Failed = (
        reason String,
        code I32 = 0,
    ),
)
~~~

This example includes the accepted callback slot spelling. Callback execution and closure values remain gated by the separate closure implementation.

Common fields appear before the colon and exist on every value, including `Pending`. The fields after each payload variant belong only to that variant.

### 3.2 Declaration forms

~~~moth
Position = (
    x F64,
    y F64,
)

Marker = ()

Direction = (:
    North,
    East,
    South,
    West,
)

Envelope type T = (
    payload = (
        value T,
    ),
)
~~~

The exact rules are:

1. A named declaration is `Name [type parameters] = (members)`.
2. With no colon, all members are common fields and the type has no variants.
3. A colon introduces one non-empty variant section. It is mandatory even when there are no common fields.
4. At most one variant section exists at a given Custom Type depth.
5. An ordinary field is `name Type` or `name Type = constant_expression`.
6. An inline anonymous field declaration is `name = (members)`. Its body uses the complete Custom Type grammar.
7. A callback field retains `name |parameters| [-> result]`, subject to the closure contract.
8. A fieldless variant is a bare `Variant`.
9. A payload variant is `Variant = (fields)` and has at least one field. Reject redundant `Variant = ()`.
10. A payload list is a field list, not another variant family. To nest alternatives, declare an anonymous field inside that payload.
11. Members are comma-separated, with optional trailing commas. A comma immediately before the variant colon is optional.
12. The colon may occupy its own line or follow a preceding closing parenthesis. Indentation is not grammar.
13. Named type and function declarations remain top-level. Inline anonymous fields do not introduce nested named declarations.
14. Methods remain external receiver declarations. No method body appears inside the member list.

A standalone colon line at the containing member depth is the preferred multiline documentation style.

~~~moth
Event = (:
    Changed = (
        state = (:
            Ready,
            Busy,
        ),
    ),
)
~~~

Here `state` owns an anonymous Custom Type. `Changed` still belongs to `Event` and has no separate type identity.

### 3.3 Names and disambiguation

At a declaration boundary, the established name category and explicit markers select the grammar:

~~~moth
Marker = ()       -- named Custom Type
marker = ()       -- anonymous runtime value
MARKER #= ()      -- compile-time value
~~~

Types and variants use type-name casing. Fields, ordinary bindings and functions use the existing value-name convention. Preserve the shared Unicode identifier and reserved-name policy. Enforce the relevant naming category instead of treating the new syntax as permission to broaden or ASCII-restrict identifiers.

Within a Custom Type, the colon determines whether the parser expects fields or variants. An uppercase field before the colon receives a naming diagnostic. It does not become an implicit variant.

In declaration context, `bounds = (width I32, height I32)` declares a field's anonymous type. It is not a default value. A scalar member `count = 1` is invalid because an ordinary field requires its type.

In value context, `(width = 1280, height = 720)` constructs an anonymous value. Literal entries have names and expressions, not type annotations or field access qualifiers.

### 3.4 Functions, methods and traits

~~~moth
describe (prefix String, subject String = "item") -> String {
    return [prefix, ": ", subject]
}

identity type T (value T) -> T {
    return value
}

double #(value I32) -> I32 {
    return value * 2
}

reset (this ~Counter) {
    ~this.count = 0
}

DISPLAY_TEXT must {
    display(This) -> String
}
~~~

Change the outer parameter list of ordinary functions, const functions, receiver methods, generic functions and trait requirements to parentheses. Preserve generic headers, return slots, `-> !`, error channels, access markers and all other callable semantics.

Calls remain `describe(...)`. A function declaration and a call now share a prefix. Their owning header parser distinguishes a declaration by the signature/body boundary, retaining that decision once. It must not parse a call, fail and retry the same tokens as a declaration.

Annotated foreign signatures use the same outer parameter delimiters, within their existing restricted ABI. This does not add callback support to foreign bindings.

### 3.5 Pipes retain their contextual role

~~~moth
format (text String, formatter |value String| -> String) -> String {
    return formatter(text)
}

Editor = (
    on_message |text String|,
)

editor = Editor(|text| => io.line(text))
~~~

Callback signatures require their declared argument types. Closure literal parameters take their types from the immediate callback receiver. Expression-only closure bodies remain the accepted V1 form. The earlier exploratory `|| -> Int { ... }` examples do not authorise block closures, inferred standalone closures or a new function-value type.

Keep existing pipes for loops, option captures and catch bindings. The new named Custom Type patterns also use pipes.

### 3.6 Unchanged syntax

This work preserves the accepted executable brace scopes, line-initial `case` and `else` arms, arm colons, logical-line rules and unified square-bracket construction.

It does not repurpose parentheses as tuple values, add an anonymous universal unit type, revert scopes to colon/semicolon or change regions again. `::` remains variant selection in value and pattern positions, not declaration punctuation.

## 4. Nominal identity and anonymous types

### 4.1 Named types

Each named declaration owns a nominal identity. Its common fields, variants, defaults and methods are properties of that identity. Adding a variant does not turn the common fields into another alternative.

Transparent aliases preserve identity and retain the existing restriction that alias names are not callable constructors or variant qualifiers. A dependency import alias of a constructor remains governed by ordinary import binding rules.

A type with one variant still requires variant selection. A type with no fields and no variants is an ordinary empty nominal type.

### 4.2 Declaration-owned anonymous types

~~~moth
Window = (
    title String,
    bounds = (
        width I32,
        height I32,
    ),
)
~~~

`Window.bounds` has one hidden nominal identity owned by this declaration location. Every `Window` uses that identity. A fresh literal received by this field constructs that exact hidden type:

~~~moth
window = Window("Game", bounds = (width = 1280, height = 720))
bounds = window.bounds
~~~

An independently inferred same-shaped value has a different identity:

~~~moth
other_bounds = (width = 1280, height = 720)
-- Rejected: other_bounds has an independently inferred nominal type.
invalid_window = Window("Game", bounds = other_bounds)
~~~

This is contextual construction of a new literal, not conversion of an existing value.

### 4.3 Literal-owned anonymous types

Without an established anonymous receiver, each static anonymous literal site owns one hidden nominal identity. Repeated execution of that site reuses the type. Each concrete materialisation of an owning generic body has the appropriate specialised identity.

Aliases and explicit copies preserve that type identity. Distinct source sites remain distinct even when their labels, order and leaf types match.

`()` is valid in value position as an empty anonymous value. Two independent empty literals do not acquire a universal common type. Ordinary no-value function completion is still not a value.

### 4.4 Context propagation

An already established anonymous receiving type propagates into a new literal, including through a value-producing conditional:

~~~moth
size ~= (width = 1280, height = 720)

~size = if wide {
    then (width = 1920, height = 1080)
else
    then (width = 1280, height = 720)
}
~~~

Without that receiver, separately authored literals in different branches keep distinct identities and cannot unify merely by shape.

Do not select the first branch's anonymous type and use it to reinterpret the others. Do not infer missing fields or a closed variant set from sibling expressions.

A named field-only Custom Type still requires its named constructor. Contextual anonymous literals are not shorthand for constructing arbitrary named types.

### 4.5 Visibility and permitted boundaries

| Use | V1 rule |
| --- | --- |
| Local anonymous construction, projection, compatible assignment and explicit copy | Allowed under ordinary access and exact-type rules |
| An anonymous child inside a named type crosses a function or module boundary with that named value | Allowed, including transitively nested children |
| A projected hidden child is bound locally | Allowed |
| An anonymous constant is exported, imported or re-exported | Allowed, preserving its original identity |
| Whole runtime materialisation of an eligible anonymous constant | Allowed |
| An independently authored function parameter, return type, alias or conformance target names a hidden type | No source spelling is introduced |
| Methods directly attached to an anonymous type or one variant | Not introduced |
| A standalone hidden value becomes an arbitrary generic argument | Not introduced |
| Independently inferred anonymous collection/map element types or new inline type syntax inside arbitrary type expressions | Not introduced by this plan |
| A named type containing anonymous children is used in an otherwise permitted collection, option or generic position | Allowed because the named type is the ordinary visible boundary |

Replace the old blanket transitive escape rejection. It would incorrectly reject the newly accepted named enclosing type and exported-constant cases.

Keep unsupported standalone placement diagnostics precise. The permitted public closure of a hidden child does not make an unrelated private named type public.

### 4.6 Nested generics

Inline anonymous declarations inherit enclosing generic parameters. They have no independent generic parameter list.

Their identity includes the declaration origin and enclosing concrete specialisation. A child of `Envelope of String` is not the corresponding child of `Envelope of I32`, even when a particular child's fields are concrete.

Known declared structure can guide ordinary immediate generic inference:

~~~moth
Envelope type T = (
    payload = (
        value T,
    ),
)

envelope = Envelope(payload = (value = "Hello"))
~~~

Here the declared `payload.value` relationship supplies evidence for `T = String`. It does not infer structure or inspect a function body.

Keep the existing bounded numeric-leaf machinery. Resolve exact numeric facts before completing canonical hidden types and HIR. No pending numeric identity becomes a public type identity.

## 5. Construction and defaults

### 5.1 Constructor selection

| Type shape | Valid construction |
| --- | --- |
| No variants, zero or more common fields | `Type(...)` |
| Variants, selected common-plus-payload field count is zero | `Type::Variant` |
| Variants, selected common-plus-payload field count is non-zero | `Type::Variant(...)` |
| Known expected variant-bearing type | Contextual `::Variant` or `::Variant(...)` under the same field-count rule |
| Known anonymous field-only receiving type | A named-entry anonymous literal, including `()` when all required fields are defaulted |

A type with variants never accepts `Type(...)`, including a single-variant type. A type without variants never accepts `Type::...`.

Preserve the existing lexical adjacency rule for `Type::Variant` and contextual `::Variant`: no whitespace, line break or comment splits the variant header. This change adds no qualifier-spacing dialect.

Constructor parentheses depend on the total merged fields, not just the selected payload. A bare declared variant with common fields requires arguments or `()` if every field defaults. A genuinely fieldless variant rejects redundant `()`.

### 5.2 One ordered field view

For a selected variant, the effective constructor fields are:

1. Common fields in declaration order.
2. Selected payload fields in declaration order.

Store common field definitions once. Expose a borrowed merged view rather than duplicating them into every variant.

Common names are unique. Payload names are unique within their variant and cannot collide with common names. Different variants may reuse payload names.

Use the ordinary argument router. Positional arguments precede named arguments, each field is supplied at most once, unknown labels and excess arguments fail and named arguments can skip earlier defaulted slots.

Evaluate supplied expressions once in authored order before routing them into field slots. Never reorder side effects into declaration order. Defaults are already validated compile-time values.

### 5.3 Explicit defaults

Defaults belong to field declarations. They must be valid compile-time expressions in the declaring environment and are checked even if all callers supply the field.

A supplied value replaces that field's default. A supplied `none` remains absent. An optional type alone does not make the field optional to construct.

Named child types remain explicit:

~~~moth
Size = (
    width I32 = 1280,
    height I32 = 720,
)

Required = (
    bounds Size,
)

Defaulted = (
    bounds Size = Size(),
)
~~~

`Required()` fails. `Defaulted()` uses the explicit default.

No runtime default evaluation or default search occurs at each constructor call. Preserve the existing early authored-default scaffold only where required const declaration completion already owns it. Completed runtime construction sees folded defaults.

### 5.4 Recursively derived inline defaults

A declaration-owned anonymous field-only type gets a derived aggregate default exactly when every child field has an explicit or recursively derived default.

~~~moth
Window = (
    title String,
    settings = (
        visible Bool = true,
        bounds = (
            width I32 = 1280,
            height I32 = 720,
        ),
    ),
)

first = Window("Game")
second = Window("Game", settings = ())
third = Window("Game", settings = (bounds = (width = 1920)))
~~~

The derivation proceeds from children to parents during declaration completion. A missing required descendant makes that anonymous field and every otherwise dependent ancestor required. Diagnose the useful nested path, such as `settings.bounds.width`.

Supplying a nested literal completes that literal using its own field defaults. It does not deep-merge an authored parent default into the supplied value.

The derivation applies only to inline declaration-owned anonymous types. It does not infer defaults for named fields or independently inferred value literals.

### 5.5 Defaults and generics

V1 rejects defaults whose typing, evaluation or value construction depends on a generic parameter.

Concrete defaults remain valid inside a generic declaration. An all-concrete inline subtree may derive a default once. Specialisation can rebind that subtree's declaration-owned nominal identity without re-evaluating generic-dependent source.

A subtree containing a `T`-dependent field or requiring `T` to type an empty value does not derive a default. Do not add generic const evaluation, infer `T` from a default or invent a fallback type.

Check this by semantic dependence, not by whether the containing declaration happens to have generic parameters.

### 5.6 Variants never default their selection

An inline anonymous field whose type has variants is required in V1, even with one variant or all-default payload fields.

~~~moth
Connection = (
    state = (:
        Disconnected,
        Connected = (
            session_id I64,
        ),
    ),
)

connection = Connection(state = ::Disconnected)
~~~

If a field needs an explicit default variant, extract a named type:

~~~moth
State = (:
    Disconnected,
    Connected = (
        session_id I64,
    ),
)

Connection = (
    state State = ::Disconnected,
)
~~~

There is no double-assignment syntax, implicit first variant, default tag annotation or anonymous default-variant syntax. Reopen that syntax only if real usage demonstrates that it is common and desirable.

### 5.7 Default graph identity and bounded work

A folded default handle identifies reusable content. It does not identify one shared mutable runtime allocation for every caller.

Each independent default application gets a fresh materialisation scope. Repeated references inside one default graph remain shared. Independent applications of the same child default remain independent when building a larger derived default.

Use the const foundation's graph publication and materialisation identity. Do not infer sharing from equal `ConstValueId` handles, recursively expand a shared DAG into copied trees or insert implicit source `copy` operations.

Charge derivation, graph composition, publication and materialisation to the existing bounded work, depth and memory controls. Keep failed construction atomic at its publication boundary.

## 6. Access, mutation and methods

### 6.1 Common fields and payload fields

Common fields support ordinary dot access on every value of the type. Payload fields are accessed through a successful pattern capture. A known constructor or a preceding condition does not enable direct payload dot access.

Fields with the same name and type in every variant do not become common implicitly. Move them before the colon to obtain the common-field contract.

Field mutability follows ordinary access to the containing place. A mutable root can replace an eligible field slot. An existing referenced child retains its incoming permissions. Replacing the slot and mutating the allocation stored in it are separate operations.

The final ordinary field grammar is `name Type [= default]`. It adds no per-field mutability switch. Keep `~` for mutable parameters, bindings, captures and writes. This deliberately tightens the old parser's accepted-but-discarded struct field access marker. Reject `field ~Type` at `~` and explain mutable parent or capture access instead of inventing a new storage capability.

Constructor arguments retain ordinary shared, fresh-value and explicit-copy behaviour. A new mutable aggregate does not grant exclusive access to an existing readonly child or implicitly clone it.

### 6.2 Whole-value replacement

Changing a variant replaces the whole value:

~~~moth
Connection = (
    address String,
    retries I32 = 0,
:
    Disconnected,
    Connected = (
        session_id I64,
    ),
)

disconnect (this ~Connection) {
    ~this = Connection::Disconnected(this.address)
}
~~~

`~this = value` writes through a mutable receiver to the caller's place. A shared receiver rejects replacement. The replacement has the same nominal type.

Supply or default the common fields again. There is no tag setter or implicit carry-over operation.

Complete the replacement RHS successfully before committing the replacement. A failed RHS leaves the replacement itself uncommitted, while earlier RHS side effects retain their ordinary semantics.

The example remains subject to ordinary borrow and lifetime proof for references retained from the old value. The implementation must not treat the spelling as permission to create a dangling reference.

A live capture that depends on the matched subject's field or selected payload prevents an overlapping replacement. After its last potential use, ordinary last-use rules may permit replacement.

### 6.3 Receiver methods and traits

Use one receiver lookup category for named Custom Types. Preserve same-file method attachment, aligned generic receiver support, explicit conformance, exact signatures and existing visibility.

Methods apply to the whole type. To operate on a payload, a method matches its receiver. There are no per-variant methods, variant generic parameters, imported extension methods or anonymous-type method declarations.

Reject a receiver method whose name collides with any common or payload field of its type. Different variants may still reuse a payload field name. Do not invent a payload-specific lookup precedence or allow a callback field to become a method by spelling.

Materialising a named constant produces an ordinary value of that named type, with its ordinary methods. Evaluation at compile time does not remove a type's methods.

## 7. Pattern matching

### 7.1 Named selective captures

~~~moth
if request is {
    case Complete |response, url|:
        io.line([url, ": ", response])
    case Failed |code, reason as message|:
        io.line(message)
    case Pending:
        io.line("pending")
}
~~~

A capture names a declared common or selected payload field. Fields can appear in any order and can be omitted. Bare `case Variant:` tests only the selected tag.

Existing qualified patterns remain valid, such as `case Request::Complete |response|:`. Resolve the qualifier against the subject's actual nominal type. Anonymous subjects use their contextual variant names and acquire no synthetic source qualifier.

`field as local_name` renames the local binding. `~field` requests a mutable alias. Combine them as `~field as local_name`.

Reject unknown fields, repeated source fields, repeated local names and ordinary shadowing violations at their exact authored sites. Captures do not use `field = name` or positional field order.

No `_` placeholder is needed. `else:` remains the full-match catch-all.

### 7.2 Common-only and field-only patterns

~~~moth
if position is |x, y| {
    io.line([: [x], [y]])
}

if request is |url| {
    io.line(url)
}
~~~

An unqualified field capture pattern selects common fields. It is irrefutable for the exact Custom Type, with or without variants.

A variant-selecting pattern selects that tag and may capture common fields and that variant's payload. A common-only pattern does not expose any payload.

A fieldless value needs no synthetic positional field. Existing catch-all and tag patterns cover it. Do not introduce an empty pattern as a new wildcard spelling.

### 7.3 Capture access

Unmarked captures are shared aliases or shared observations of the selected storage, not implicit copies. Mutable captures are write-through aliases to eligible existing mutable places:

~~~moth
if request is Failed |~code| {
    ~code = 503
}
~~~

A computed subject may be evaluated into a temporary once for shared captures. It does not acquire source mutation authority merely because lowering created a temporary. A mutable capture requires an eligible authored mutable place.

Preserve permissions through projections. A mutable aggregate root cannot make a captured readonly child allocation writable.

Use ordinary path-sensitive last-potential-use analysis. Captures belong to the selected arm or iteration. Any permitted derived reference retains the normal borrow and lifetime obligations.

### 7.4 Guard semantics

~~~moth
if connection is {
    case Connected |~session_id| if should_refresh(~connection.retries):
        ~session_id = 42
    case Connected:
        io.line("already current")
    case Disconnected:
        io.line("offline")
}
~~~

The example assumes `retries` is an uncaptured common field and the helper has the appropriate ordinary mutable parameter.

Process each arm in this order:

1. Test the tag or pattern.
2. Establish read-only views for its captures.
3. Evaluate the guard, if present.
4. On success, activate requested mutable captures and execute the body.
5. On failure, discard that arm's capture views and continue to the next arm.

A guard may mutate independent storage or fields when ordinary access analysis proves disjointness. It cannot mutate a captured field, change the subject's selected tag or invalidate the selected projections. Different field names alone do not prove disjoint referenced allocations.

Side effects of a false guard persist. Subsequent arms observe ordinary committed state. A failing guard follows the existing error/control-flow contract, not an implicit false result.

Avoid a blanket whole-object loan for a tag test. It would incorrectly prevent the accepted disjoint-field mutation. Also avoid a new purity system or a pattern-specific borrow checker.

Required const execution consumes the same resolved subject/projection dependencies through interpreter storage and generation witnesses. Check their validity at the guarded-selection boundary before continuing on either result edge. A reached invalidating write must not silently retarget a capture. This is an executed const access check, not runtime static exclusivity applied to a const body.

### 7.5 Coverage and control flow

Only unguarded arms contribute unconditional coverage.

- An unguarded variant arm covers that tag, regardless of omitted fields.
- An unguarded common-only pattern covers the entire exact Custom Type.
- Guarded arms preserve source order and contribute no unconditional coverage.
- A later unguarded arm may complete coverage after guarded arms.
- A full match needs `else:` only when its ordinary coverage is incomplete.
- Keep existing unreachable or redundant-arm policy, updated for the new coverage facts.

Preserve ordinary literal and relational pattern coverage. For options, an unguarded `none` arm plus an unguarded present capture is exhaustive. This change adds no general proof that a finite list of value patterns covers an arbitrary type.

Statement predicate `if` can omit `else`. A single-predicate value-producing `if` still requires its bare `else`, even when the predicate is irrefutable. Full value-producing matches can omit `else:` when exhaustive.

Preserve existing closed receiving sites, success-slot arity, terminal branches, `then` requirements and at-least-one-producing-path rules. The new patterns do not turn value-producing blocks into arbitrary expressions.

### 7.6 Options, loops and templates

The subject's known type selects the meaning of a pipe capture. For `T?`, `|name|` captures the present inner value. For a Custom Type, `|field_names|` selects common fields.

~~~moth
if maybe_position is |~position| {
    ~position.x += 10
}

loop next_event() is Message |text| {
    io.line(text)
}

[if request is Complete |response|:
    [response]
]
~~~

Option mutable captures use the same access, guard-phase and validity rules. They bind the contained value rather than recursively destructuring it.

A repeated predicate loop evaluates its subject once per attempted iteration. A mismatch terminates the loop. Each iteration gets fresh capture bindings and retires those local bindings on exit, `break` or `continue`. A valid derived or retained reference keeps its ordinary provenance and loan activity beyond that lexical binding. Loop cleanup must not discard it prematurely.

Use the same single-pattern resolver wherever the accepted contextual option-capture hosts already apply, including conditional template heads. Preserve each host's expression, constness, rendering, wrapper and effect restrictions.

Full multiarm matches remain ordinary code. Nested patterns, recursive nested coverage, destructuring assignment and pattern parameters are outside V1.

### 7.7 Callback captures

When callback fields are delivered, a pattern capture of such a field borrows a callable slot. It does not create a new first-class function value.

Invocation, forwarding to a call-bounded callback parameter and replacement through an eligible mutable capture follow the closure contract. Retention, captured lifetimes, borrowed results, suspension restrictions and noncopyability remain unchanged.

Record this interface in the closure work. Do not implement callback execution or loosen closure restrictions in order to complete this plan.

Declared callback slots apply uniformly to common and payload fields, including declaration-owned anonymous types, when the closure capability lands. An independently inferred anonymous value literal still cannot infer a callback signature from a bare closure. It needs an already declared receiving slot.

## 8. Equality, copying and compile-time values

### 8.1 Equality

Extend the existing equality eligibility owner to all named and anonymous Custom Types.

Two operands must have the same nominal type. Determine eligibility statically from every common field and every possible payload field. An unsupported field in an inactive variant still makes whole-type equality unavailable.

For eligible values, compare the selected tag when present, common fields and active payload fields using their existing equality rules. Field-only types need no synthetic tag. Two values of the same empty type compare equal.

Keep existing eligibility for scalar and optional leaves. This work does not add collection/map equality, ordering, custom map keys, user-defined operators or general cyclic graph equality.

### 8.2 Explicit copy

Use the existing `copy place` graph operation and whole-type eligibility. All possible fields and variants contribute to static eligibility, while a runtime copy traverses only the actual reachable graph.

Preserve internal sharing and supported cycle rules. The copy shares no mutable allocation with its source. A callback-bearing alternative makes whole-type copying unavailable even when inactive. An eligible data projection can still be copied.

Do not change nominal identity during copying or treat anonymous values as automatically independent.

### 8.3 Constant/runtime unification

~~~moth
defaults #= (
    width = 1280,
    height = 720,
)

first ~= defaults
second ~= defaults
alias = first
~~~

`first` and `second` have the constant's same nominal type but independent materialised graphs. `alias` is an ordinary shared alias of `first`.

The rules apply to named and anonymous values, including imported and exported anonymous constants. Constant aliases and re-exports preserve the original type identity.

A runtime materialisation:

1. Consumes the foundation's completed owned frozen graph.
2. Creates its own runtime allocations.
3. Creates one allocation for each shared allocation node in that graph.
4. Preserves internal sharing and distinct equal allocations.
5. Publishes normal HIR values with ordinary receiving access and provenance.

It carries no interpreter handle, generation or mutable evaluation state into runtime. Subsequent reads of an already materialised runtime value do not trigger another deep copy.

Whole-value runtime materialisation requires runtime-eligible content under existing capability rules. A compile-time-only member may still be projected or used at compile time where permitted, while whole runtime use diagnoses the unsupported member path.

Remove the old blanket record-only restrictions. Preserve const callable eligibility, finite graph restrictions, resource anchors, unresolved resource-text restrictions, callback/opaque limitations and the current const-map boundary.

Const execution uses the same resolved fields, tags and patterns. Its dynamic generational access policy remains different from runtime static exclusivity. Do not run the runtime borrow checker over const-only bodies or silently replace executed const access checks with static rejection.

## 9. MON and target boundaries

### 9.1 MON remains literal data

The standalone `moth-mon` crate remains independent of the compiler. It consumes caller-supplied schemas and literal data. It does not evaluate Moth expressions, discover source schemas, preserve runtime allocation identity or borrow compiler token and type stores.

Its data representation may retain `Value::Record`. That format representation is not a structural Moth type.

Source Custom Type construction and MON decoding share equivalent receiving rules where they describe the same literal data:

- Common fields precede the selected payload fields.
- All required fields are present.
- Unknown and repeated fields fail.
- Defaults fill only omitted fields.
- Explicit `none` stays absent.
- Parentheses depend on the total selected field count.
- Exact numeric types and qualifier checks remain unchanged.
- Encoding emits completed fields deterministically in schema declaration order.

### 9.2 Schema representation and defaults

Unify the schema's source-nominal struct/choice distinction into one Custom Type schema carrying common fields, variants and an optional authored qualifier name. An anonymous variant-bearing receiving schema accepts contextual `::Variant` and has no synthetic source qualifier. Keep the separate anonymous data-record receiving shape where it serves the codec's literal root and unqualified data contract.

Use one prepared merged field view in decoding, programmatic validation and writing. Retain prepared field-name lookup, ordered fields and the existing budgeted default-copy owner.

The compiler derives source inline defaults. When a schema is supplied for that source contract, its field receives the resulting ordinary prepared default.

A host `Field::required(...)` remains required even if all fields of its child record have defaults. Do not add a second recursive-default inference policy to MON. Moth-native schema extraction remains separately planned.

MON returns finite owned trees with no alias-identity promise. Repeated source references encode at each occurrence under existing budgets. Preserve decode/encode atomic success, byte spans, nested error paths, exact conversion and format version policy.

Document framing stays a root field-record. Variant-bearing values can appear inside its fields. This does not make a bare variant a new MON document root or change the existing separate value-encoding API.

### 9.3 Backend delivery

JavaScript lowering must execute the accepted aggregate behaviour, captures and whole-value replacement through the validated ordinary representation.

Keep discriminant metadata separate from authored field keys. A source field named `tag` must work. If the existing naming policy admits `__proto__`, the same layout must handle it safely. Use one backend-owned layout mapping for construction, projection, matching, equality and copy.

Support on another backend requires that backend's existing aggregate and access capabilities. Preserve precise reachability-based target diagnostics for unsupported Wasm aggregates, mutable aliases and scalar families. A dead unsupported function must not cause a reachable-feature rejection.

This plan does not implement the full Wasm aggregate backend or bypass validated memory planning. It must leave enough explicit semantic facts for that later lowering.

## 10. Deferred and excluded work

The following are deliberate boundaries, not gaps for an implementation agent to fill:

- Implicit or explicitly annotated default variants for inline anonymous types. Reconsider syntax only after evidence of useful demand.
- Multiple independent variant sets inside one type.
- Variants as subtypes, nested variant families or per-variant methods/generics.
- General nested patterns, recursive pattern coverage and destructuring assignment.
- Structural typing, shape conversion, record spreading and branch-order shape inference.
- General anonymous type expressions in signatures or arbitrary type positions.
- Independently authored names, methods or conformance for anonymous types.
- Generic-dependent defaults or generic const evaluation.
- New recursive or mutually recursive type acceptance. Preserve the current declared-recursion boundary rather than interpreting the earlier phrase "mutual types" as an approved recursion feature.
- A new function-value type, block closures, standalone untyped closure inference or foreign callbacks.
- A universal tuple/unit value through `()`.
- Type reflection, `typeof`, type-returning functions and type-level programming.
- Moth-native MON schema extraction, runtime codec calls or a static MON asset builder.
- A standalone formatter, LSP implementation or unrelated region syntax redesign.
- General collection/map equality, user operators and custom-type map keys.
- Full Wasm aggregate execution, Channels execution or memory-strategy redesign.

Keep genuine existing capabilities when they are already delivered at activation. These boundaries do not authorise regression of unrelated source features.

## 11. Representation and implementation ownership

### 11.1 Canonical semantic model

Replace the separate source nominal families with `TypeDefinition::Custom(CustomTypeDefinition)`.

The definition owns:

- Existing nominal identity and semantic path.
- Existing generic declaration metadata.
- Ordered common `FieldDefinition` values.
- Ordered `VariantDefinition` values, each with its name, payload fields and source context.

An empty variants slice means no variants. A bare variant has an empty payload slice. No variant gets a `TypeId`. No constness flag selects a different nominal family.

Use one generic substituted-member owner containing common and variant fields. Refresh already-created views when an early shell is completed, including nested hidden children. A cached empty shell is not a completed zero-field type.

The replacement method signatures on `TypeEnvironment` are shown below. This is an interface sketch, not a compilable patch:

~~~text
register_nominal_custom_type(
    &mut self,
    definition: CustomTypeDefinition,
) -> (NominalTypeId, TypeId)

update_custom_type_members(
    &mut self,
    type_id: TypeId,
    common_fields: Box<[FieldDefinition]>,
    variants: Box<[VariantDefinition]>,
)

custom_type_definition_for(
    &self,
    type_id: TypeId,
) -> Option<&CustomTypeDefinition>

fields_for(&self, type_id: TypeId) -> Option<&[FieldDefinition]>
variants_for(&self, type_id: TypeId) -> Option<&[VariantDefinition]>
~~~

These are replacement interfaces, not wrappers around the old owners. `fields_for` means common fields. `variants_for` returns the variants of a Custom Type, including an empty slice for a field-only type. Preserve the established failure/invariant policy when completing registered definitions.

If a merged prerequisite has already supplied an equivalent interface, extend that owner and use its current name. Do not create an adapter solely to match this planning sketch.

### 11.2 Identity ownership

Extend the existing semantic and canonical identity owners.

A declaration-owned anonymous origin consists of its owning nominal declaration and its semantic member route. Distinguish common fields from fields in a specific variant. Include enclosing concrete generic arguments when producing a concrete identity.

A literal-owned type uses its retained static site under the existing body/materialisation owner. Exported anonymous constant types need a stable origin under the owning constant declaration so consumers and re-exports reconstruct the same identity.

Use semantic origins, not byte offsets, field shapes, diagnostic names, thread order or donor-local `TypeId` values. Moving an exported declaration between ordinary files of the same module or changing its export alias must follow existing stable-origin rules.

The public interface retains reachable hidden definitions without inventing importable names. Keep private named-type exposure checks distinct from hidden declaration-owned type closure.

### 11.3 Defaults and constructors

Keep field types in `TypeEnvironment`. Keep phase-local folded default handles with the existing AST declaration/constant owner. Public projection carries owned completed values.

Reuse `ConstructorField`, `ParameterDefault` and `resolve_call_arguments`. The constructor view exposes common fields followed by selected payload fields, with the same default descriptors for both.

A completed construction carries the exact type, selected variant or no variant, resolved slots and authored evaluation ordinals. HIR must not infer its kind from spelling, array length or backend object keys.

Derive inline defaults inside ordered declaration completion. Reuse the existing early-shell/strict-fold distinction where const ordering requires it. Keep graph composition and materialisation with the foundation owner.

### 11.4 Patterns and places

Use one resolved capture descriptor for every host. It carries:

- The resolved common field, selected payload field or option-inner selector.
- The captured type and local binding identity.
- Requested shared or mutable access.
- Exact field and binding source spans.

The pattern carries the type/variant test and required subject-validity dependency. Names are resolved once in AST. HIR receives selectors, not strings to look up.

Extend the shared place/projection vocabulary to represent payload storage and its discriminant dependency. Lower captures as ordinary aliases or shared observations of those places. Do not merely mark an `RValue` capture local mutable.

Guard lowering uses read-only capture access until the successful edge. Preserve any effectful/fallible guard CFG already required by the normal expression lowering.

Borrow and lifetime analyses consume the completed HIR and write their normal side tables. Keep their data model shared with ordinary fields, aliases and calls.

### 11.5 Current source owner map

| Area | Inspected current owners | Required consolidation |
| --- | --- | --- |
| Header classification | `src/compiler_frontend/headers/top_level_classifier.rs`, `header_dispatch.rs`, `trait_headers.rs` | One Custom Type header category, naming-based declaration context and parenthesised function/trait headers |
| Retained declaration syntax | `src/compiler_frontend/declaration_syntax/{struct,choice,record_body,signature_members,declaration_shell}.rs` | Replace struct/choice shells with `custom_type.rs`. Reuse member parsing and source-owned ranges |
| Semantic definitions | `src/compiler_frontend/datatypes/{definitions,environment,mod}.rs` | One nominal family, receiver category and substituted-member owner |
| Nominal and default completion | `src/compiler_frontend/ast/module_ast/environment/{builder,type_resolution,constant_resolution,declaration_semantics}.rs`, `ast/type_resolution/{struct_fields,choice_variants}.rs` | One registered shape and ordered field/default completion, including inline children |
| Constructor completion | `src/compiler_frontend/ast/expressions/{constructor_views,call_arguments,call_validation,struct_instance,choice_constructor,anonymous_const_record}.rs` | Common constructor finisher and anonymous value owner. Remove marker-specific construction |
| Stable/public identity | `src/compiler_frontend/{semantic_identity,canonical_type_identity,folded_value}.rs`, `public_interface/{model,type_projection,interface_closure}.rs` | Real hidden origins, one public Custom Type surface and full dependency closure |
| Const execution | `src/compiler_frontend/ast/const_values/store.rs`, `const_values/const_execution/{storage,matching,values,execute,budget}.rs` | Consume unified fields/tags through delivered graph and generation owners |
| Pattern resolution | `src/compiler_frontend/ast/statements/match_patterns/{types,choice,option}.rs`, `match_headers.rs`, `match_exhaustiveness.rs` | Named selective captures, shared access descriptors and unguarded coverage |
| Pattern hosts | `src/compiler_frontend/ast/statements/{if_headers,loop_headers,loops}.rs`, `ast/templates/template_head_parser/control_flow_suffix.rs`, `template_control_flow/types.rs` | One resolver for match, if, repeated loops and template heads |
| Receiver writes | `src/compiler_frontend/ast/statements/body_symbol.rs`, `ast/place_access.rs` | Ordinary write-through completion for mutable `this` |
| HIR captures/control | `src/compiler_frontend/hir/hir_statement/{match_captures,control_flow,loop_lowering}.rs`, `hir/{places,expression_store}.rs`, `hir/hir_expression/places.rs` | Real alias projections, two-phase guards and once-only subjects |
| Borrow facts | `src/compiler_frontend/analysis/borrow_checker/problem/places.rs`, `metadata.rs`, `transfer/access.rs`, `transfer/access/conflicts.rs`, `return_alias.rs` | Extend the merged production place/provenance model, including tag stability |
| JS lowering | `src/backends/js/{js_expr,js_statement}.rs`, `runtime/{choices,places,aliasing,cloning}.rs` | One collision-free aggregate layout and correct write-through/equality/copy |
| Target validation | `src/backends/backend_feature_validation.rs` | Truthful reachable-feature acceptance and rejection |
| MON | `crates/moth-mon/src/{model,schema,reader,writer,budget}.rs` | Shared prepared common-plus-payload field view and defaults |
| Existing highlighting | `src/compiler_frontend/ast/templates/styles/{code,moth_scanner,language_profiles}.rs` | Teach the final grammar without creating a semantic parser |
| Foreign signatures | `src/projects/html_project/external_js/parser/signature_parser.rs` | Parenthesised `@moth.sig` parameters and matching annotated-WAT consumers |

Follow current owners after merges. Rename or split a module only when its responsibility changes. Do not mechanically replace every internal use of "record" or "struct", especially physical Rust records and MON data values.

### 11.6 Source inspection anchors

The owner map and identified gaps come from read-only inspection of `moth-new-syntax`. The principal source anchors are [type definitions](https://github.com/nyejames/moth/blob/moth-new-syntax/src/compiler_frontend/datatypes/definitions.rs), [constructor views](https://github.com/nyejames/moth/blob/moth-new-syntax/src/compiler_frontend/ast/expressions/constructor_views.rs), [argument completion](https://github.com/nyejames/moth/blob/moth-new-syntax/src/compiler_frontend/ast/expressions/call_validation.rs), [public interface closure](https://github.com/nyejames/moth/blob/moth-new-syntax/src/compiler_frontend/public_interface/interface_closure.rs), [capture lowering](https://github.com/nyejames/moth/blob/moth-new-syntax/src/compiler_frontend/hir/hir_statement/match_captures.rs) and [MON schema preparation](https://github.com/nyejames/moth/blob/moth-new-syntax/crates/moth-mon/src/schema.rs).

The permanent [access and aliasing contract](https://github.com/nyejames/moth/blob/moth-new-syntax/docs/developer-docs/memory-management/access-and-aliasing/access-and-aliasing.mtf) governs graph materialisation and retained permissions. The [compiler architecture](https://github.com/nyejames/moth/blob/moth-new-syntax/docs/compiler-design-overview.md) governs stage ownership. Recheck the current implementing tree at activation. No compiler tests or implementation measurements were run while preparing this plan.

## 12. Implementation phases

Each task identifies its input contract, output contract, production owners and required evidence. The phase closes only when its completed tasks form a coherent tree. Use existing tests before adding a new owner.

In Phases 2-5, migrate the necessary HIR, JavaScript and target-validation consumers with each semantic producer. The focused file lists identify primary owners rather than authorising a frontend-only change. Phase 6 qualifies the integrated consumers and corpus. It is not the first implementation of operations that earlier phases must execute.

### Phase 0: Publish the accepted contract and prepare the branch

**Activation:** The authorised documentation/preparation checkpoint on `moth-new-syntax`. This phase can precede the const and borrow merges and does not activate compiler implementation.

**Files:** `docs/docs/{custom-types,constants,branching,functions,generics,traits,closures}/`, the retired Structs and Choices routes, language routing index, cheatsheet, surface syntax design, affected bracket-design sections, roadmap and affected plan text.

**Consumes:** Sections 2-10 and the interview ledger.

**Produces:** One permanent description of Custom Types, a correctly sequenced implementation work item and a bounded list of safe preliminary changes.

#### Task 0A: Consolidate documentation ownership

- [x] Create the `docs/docs/custom-types/` route and move the owning advanced/basic content from the separate Structs and Choices routes. Use `custom-type-declarations.mtf`, `construction-and-fields.mtf`, `anonymous-custom-types.mtf`, `variants.mtf`, `payload-patterns.mtf`, `equality.mtf`, `receiver-methods.mtf` and `mutable-receivers.mtf` as the focused owners.
- [x] Keep general matching/exhaustiveness in Branching and generic inference in Generics. Make the Custom Types pages link to those owners rather than duplicate their complete rules.
- [x] Move the former compile-time record contract into `constants/constant-custom-values.mtf`, focused on evaluation, materialisation and public constant behaviour.
- [x] Update the compact routing pages, cheatsheet, navigation, Basic examples and design-scope boundaries. Show the final syntax and label its implementation status accurately.
- [x] Reconcile the surface syntax design and affected bracket-construction sections. Preserve unrelated bracket, brace, region and channel decisions.
- [x] Update the closure contract's receiving-field scope and parameter examples. Record anonymous declared slots and borrowed pattern slot access without marking closure execution delivered.
- [x] Keep executable documentation scaffolding in the compiler-supported grammar until the coordinated source cutover. Rendering a quoted Moth example is not evidence that the compiler accepts it.
- [x] Run the documentation checks in section 15, inspect changed routes and remove stale imports/links. Update `index.md` when files move. Do not mark implementation support complete.

#### Task 0B: Consolidate the work queue

- [x] Register this plan once in the roadmap in the coordinated syntax work. Keep the agreed primary-branch activation boundary.
- [x] Transfer the surviving anonymous-record obligations into this plan and record their owners in section 13.3. Retire the duplicate plan and roadmap entry, preserving the superseded boundaries as history rather than active requirements.
- [x] Edit the overlapping Custom Type/function/pattern work packages in `docs/roadmap/plans/moth-new-syntax-implementation-plan.md` so they consume the new permanent contract. Retain its unrelated bracket/block work, corpus obligations, assigned bug regressions and audit requirements.
- [x] Retain the separate closure implementation work. Update it to consume unified types, constructors and pattern places. Do not transfer closure effects or retention implementation here.
- [x] Transfer the repeated statement option-capture work into the shared resolver and repeated predicate-loop execution in Task 5C. Section 13.3 records the surviving controls. Retire its duplicate plan and roadmap entry. Channels keeps its own draining and runtime obligations.
- [x] Name delivered capabilities as prerequisites. Do not add links from one short-lived plan to another as semantic authority.
- [x] Keep compiler sources unchanged at this documentation checkpoint. Internal type renames, const storage, HIR rewrites and production provenance changes remain behind the implementation gates.

**Exit:** Accepted documentation is coherent, implementation remains truthfully pending and each future task has one owner. No throwaway compiler representation was introduced.

### Phase 1: Activate against the integrated foundations

**Files:** Working notes under `tmp/`, existing source tests and the current owners in section 11. No queued baseline SHA is committed.

**Consumes:** Delivered prerequisite capabilities and the merged primary-development tree.

**Produces:** A verified implementation baseline, contract-to-case mapping and replacement/deletion map.

#### Task 1A: Verify the prerequisites

- [ ] Record the actual revision, worktree state, toolchain, active target support and pre-existing failures locally.
- [ ] Read the current authorities and refresh the source owner map. Check foundation changes before using any interface proposed here.
- [ ] Run the existing controls for const graph publication/import, shared versus distinct children, readonly stored inputs, result provenance, runtime field disjointness and profile parity.
- [ ] Reproduce one required borrow conflict and one valid disjoint case on the integrated checker. Confirm that mutable capture places can be represented without restoring an obsolete checker prototype.
- [ ] Record a concrete blocking witness for any missing capability. Continue independent documentation or source analysis, but keep dependent source delivery gated.

#### Task 1B: Inventory semantics, tests and source consumers

- [ ] Use `rg`, the case manifest and `tests --list` to identify every struct/choice/anonymous path, parser assumption, public projection, backend consumer and generated Moth source.
- [ ] Assign each acceptance family in section 14 to one primary test owner. Preserve the original purpose of migrated negative fixtures so they still reach the intended stage.
- [ ] Inventory `@moth.sig` consumers, including annotated WAT, code highlighting, package sources, CLI scaffolds, Rust source strings, probes and benchmark inputs.
- [ ] Record the existing syntax migration's assigned bug witnesses. Keep their regression intent during this larger cutover rather than silently retiring them.
- [ ] Capture bounded comparison workloads for many variants with shared fields, deep inline defaults, repeated-child constant graphs, import fanout and large matches. Record equivalent inputs, not old/new syntax files with different work.

**Exit:** No prerequisite is assumed from a branch name. Every displaced owner and every material cross-feature risk has a verification path.

### Phase 2: Establish the unified nominal representation

**Files:** `src/compiler_frontend/datatypes/{definitions,environment,mod}.rs`, `semantic_identity.rs`, `canonical_type_identity.rs`, `ast/module_ast/environment/{builder,type_resolution,declaration_semantics}.rs`, affected semantic/display consumers and local tests.

**Consumes:** Existing nominal registration, stable origins and completed type members.

**Produces:** One Custom Type identity/shape model, ordinary hidden nominal origins and one receiver category.

#### Task 2A: Replace the type families

- [ ] Add the unified definition and member/query boundary in section 11.1. Migrate existing field-only and variant-only callers to it.
- [ ] Delete `StructTypeDefinition`, `ChoiceTypeDefinition`, the separate source type-kind/receiver categories and their obsolete query branches once their callers move.
- [ ] Represent a bare variant as an empty payload field list. Derive cheap secondary facts, such as field count and whether a tag is required, from the owning definition.
- [ ] Preserve one early registration followed by member completion. Refresh substituted-member views when shells complete, rather than caching empty shells.
- [ ] Update type display snapshots, equality eligibility lookup and generic visitors to consume the unified model. Do not widen common expression/token/diagnostic records for declaration-only information.
- [ ] Add focused tests for no-variant, one-variant, common-plus-payload and completed-generic views. Assert identity and field lookup, not a second copy of implementation logic.

#### Task 2B: Register hidden origins and specialise them

- [ ] Register declaration-owned anonymous children from retained member structure. Include common-versus-variant membership in their semantic routes.
- [ ] Extend the canonical identity visitor/projector for hidden origins and concrete enclosing arguments. Reuse the current stable declaration and body-origin vocabulary.
- [ ] Keep literal-owned type registration tied to the static literal site and owning concrete body. Contextual literals reuse the expected hidden identity.
- [ ] Count generic usage through actual recursively declared member types. Carrying a parameter in a hidden owner's identity alone must not make an unused parameter count as used.
- [ ] Test distinct declarations, equal same-shaped members in different variants, repeated literal execution and two enclosing generic specialisations.
- [ ] Confirm no local `TypeId`, source offset or export alias is used as public nominal identity.

**Exit:** One nominal semantic model supports all accepted shapes. Existing source that can exercise the internal consolidation remains correct. Hidden public transport is completed in Phase 4 before exposing its boundaries.

### Phase 3: Switch declarations and complete construction/defaults

**Files:** Header and declaration owners in section 11, a replacement `declaration_syntax/custom_type.rs`, `ast/type_resolution/custom_type_fields.rs`, `ast/expressions/custom_type_constructor.rs`, `ast/expressions/anonymous_custom_type.rs`, existing argument/numeric completion owners and owning tests.

**Consumes:** Unified definitions, retained tokens and the existing argument/default completion model.

**Produces:** Final declaration/function grammar and completed local construction of named and anonymous values.

#### Task 3A: Parse the final declaration grammar once

- [ ] Write the focused parser distinctions in CT-01 before replacing the declaration dispatch. Verify nearest malformed inputs fail at their own opener, colon, name or closer.
- [ ] Classify named type declarations using the shared naming policy and explicit `#`/generic/header context. Distinguish empty type, empty value and empty constant forms without parsing a list twice.
- [ ] Replace struct/choice shell parsing with one common-field/variant-section parser. Use the same field parser for common fields, payloads and nested anonymous declarations.
- [ ] Change ordinary, const, generic and receiver parameter lists and trait requirements to parentheses. Keep callback pipes and contextual capture pipes.
- [ ] Remove obsolete choice default/mutability bans and discarded field access-marker acceptance. Reject `field ~Type` at the marker with guidance about mutable parent/capture access.
- [ ] Preserve declaration spans, delimiter nesting, raw content, comments, numeric token handles and newline ownership. A nested template colon must not terminate a type member.
- [ ] Delete superseded source grammar paths with their migrated callers. Retain no old-form fallback.

#### Task 3B: Complete named and contextual construction

- [ ] Replace separate struct/choice finishers with one resolved constructor target and merged field view. Retain parser-owned slot routing and reuse `resolve_call_arguments` for completion, type and access validation.
- [ ] Enforce constructor selection and total-field-count parentheses rules before lowering. Resolve contextual `::Variant` from an established receiver, never by searching every visible type.
- [ ] Preserve authored evaluation ordinals independently from declaration field slots. Retained numeric operands complete once without reparsing or rerouting.
- [ ] Supply ordinary HIR/JS construction and field-projection consumers in the same slice, using one collision-free aggregate layout for common fields, active payload and discriminant metadata.
- [ ] Implement named-only anonymous value construction using the existing argument parser. Use a known hidden receiver when present, otherwise register a literal-owned nominal type after its field types complete.
- [ ] Propagate established hidden receivers into nested literals and the already supported value-producing receiving sites. Reject branch-only shape agreement and existing wrong-identity values.
- [ ] Diagnose duplicate/common-payload collisions, missing required fields, wrong constructor kind and wrong anonymous identity with useful source/member context.

#### Task 3C: Derive and publish declaration defaults

- [ ] Generalise the existing strict field-default completion to common fields and payload fields in every variant. Validate unused defaults and reject parameter/field-dependent runtime defaults.
- [ ] Derive inline anonymous field-only defaults in a bounded children-before-parent walk. Store the result as an ordinary typed constant default.
- [ ] Preserve requiredness for missing descendants, named child fields without an explicit default, optional fields without `= none` and every inline variant-bearing field.
- [ ] Reject semantic generic dependence while permitting concrete defaults and concrete anonymous subtrees with ordinary identity rebinding.
- [ ] Preserve independent default-application scopes and internal graph sharing using the foundation's graph owner. Do not expand shared graphs through every ancestor.
- [ ] Exercise CT-02, CT-03 and local portions of CT-04, including side-effect order, deep missing paths and cached-generic completion.

**Exit:** Local final-syntax construction produces completed ordinary semantic values. No runtime recursive-default resolver or marker-based anonymous runtime path remains. Phase 4 finishes constant publication and removes the remaining legacy const-record distinctions.

### Phase 4: Complete const/runtime and public generic handoffs

**Files:** `src/compiler_frontend/{canonical_type_identity,folded_value}.rs`, `public_interface/{model,type_projection,interface_closure}.rs`, imported nominal/default rebuilding, generic materialisation, `ast/const_values/`, relevant HIR constant lowering and `src/compiler_tests/`.

**Consumes:** Completed Custom Type shapes/defaults and the delivered graph publication/materialisation capability.

**Produces:** Correct whole-value constants, hidden public type closure, consumer-local identities and specialised nested construction.

#### Task 4A: Replace the const-record type split

- [ ] Remove `AnonymousConstRecordMarker`, the `const_record` type distinction and the whole-record runtime prohibition. Replace them with ordinary Custom Type identity and value eligibility checks.
- [ ] Keep required evaluation, const-only content and structural resource provenance with their existing owners. Preserve folded map capabilities supported by the integrated canonical contract and retain its const-function map-execution limits. Do not enable runtime callbacks, opaque publication or unresolved resource text accidentally.
- [ ] Freeze common fields and active payload through the same graph owner as named aggregates. Preserve repeated children, distinct equal allocations and multi-root result sharing.
- [ ] Materialise one fresh runtime graph per receiving occurrence and expose its actual sharing to ordinary borrow/lifetime analysis. Do not clone an already materialised runtime alias.
- [ ] Exercise local and imported CT-05 cases, including readonly child authority, separate materialisations and bounded repeated-child graphs.

#### Task 4B: Publish and reconstruct one public surface

- [ ] Replace `PublicStructSemantics` and `PublicChoiceSemantics` with one Custom Type surface containing common fields, variants, generics and receiver methods.
- [ ] Traverse types and defaults from every common/payload field and every variant. Include reachable hidden children, even when a type is referenced only by a default or inactive variant.
- [ ] Publish hidden nominal definitions under their original stable origin. Reconstruct consumer-local IDs and constant graph handles once. Re-exports preserve origin and do not create a new hidden type.
- [ ] Replace blanket anonymous escape checks with the boundary matrix in section 4.5. Preserve rejection of unrelated private named types and unsupported standalone hidden-type positions.
- [ ] Update semantic fingerprints for the unified shape, constructor field order, default values, hidden origins and exported methods. Exercise existing supported rebuild behaviour without inventing persistent caching.
- [ ] Test a named enclosing value across functions/modules and an exported anonymous constant across two import/re-export routes. Verify consumer behaviour after producer-local state is released.

#### Task 4C: Finish nested generic inference and methods

- [ ] Substitute common fields, payloads and declaration-owned anonymous descendants as one shape. Use existing exact receiving evidence through declared nested fields.
- [ ] Preserve nominal distinctions between concrete enclosing specialisations and public/private generic origin rules.
- [ ] Keep generic-dependent defaults rejected even when a supplied argument would bypass them. Rebind concrete hidden defaults without introducing a generic evaluator.
- [ ] Verify whole-type methods and conformance under the existing same-file/aligned-generic rules. Materialised named constants keep their methods.
- [ ] Run CT-04, CT-05, CT-06 and profile-parity controls. Confirm no pending numeric state, donor-local identity or interpreter handle escapes.

**Exit:** Named and anonymous values use one complete const/runtime/public model. The former constant-only marker and separate anonymous public escape path are gone.

### Phase 5: Deliver patterns, mutable places and value operations

**Files:** Pattern/host/HIR/borrow/receiver and JS owners in section 11, `datatypes/environment.rs`, current graph-copy owners, `ast/const_values/const_execution/{matching,execute,values,storage}.rs` and their focused tests.

**Consumes:** Unified fields/variants, exact type identities and production projection/provenance facts.

**Produces:** Named selective captures, safe mutable access, guarded matching, host reuse, whole receiver replacement and unified equality/copy eligibility.

#### Task 5A: Resolve patterns and coverage

- [ ] Replace positional all-fields capture parsing with named field lookup across common and selected payload fields. Resolve access and rename facts once.
- [ ] Add common-only patterns and mutable option-inner captures to the same resolved vocabulary.
- [ ] Preserve existing named qualification, literal/relational patterns and option coverage rules. Do not turn exact-type identity into structural pattern inference.
- [ ] Remove the blanket rule requiring `else` whenever a guarded variant arm exists. Count only unguarded coverage and preserve source-order diagnostics.
- [ ] Keep single-predicate value `if` completeness distinct from exhaustive full matches. Run CT-07 and CT-08 AST/coverage cases.

#### Task 5B: Lower actual capture places and two-phase guards

- [ ] Extend ordinary HIR place selectors and borrow-problem projection facts for selected payloads and option interiors. Keep common fields ordinary.
- [ ] Emit shared or mutable alias definitions with true storage identity. Replace the existing payload-`RValue` capture path rather than adding a second capture representation.
- [ ] Keep captures read-only while evaluating a guard, then activate requested exclusive access on the success edge. Reuse ordinary effectful/fallible guard CFG lowering.
- [ ] Update const matching/execution to consume the same selectors and dependencies. Preserve read-only guard captures, validate selection through storage/generation witnesses and activate mutable captures after success under the const access contract.
- [ ] Encode tag and selected-subject stability without a blanket loan over all common fields. Reject overlapping/shared-child mutation and allow provably disjoint field mutation.
- [ ] Preserve last-use, join, loop, forwarding and retained-reference provenance. Extend every enabled solver's common input projection consistently where applicable.
- [ ] Run the positive/negative CT-08 pairs through executable JS and the production borrow validator. A compile-only or `mutable: true` test is insufficient.
- [ ] Run a successful required-const matching/local-capture scenario and verify its folded result. Cover guard invalidation in the existing storage/matching tests where an equivalent source effect is not const-eligible. Do not add mutable const parameters or other unsupported effects just to manufacture a source witness.

#### Task 5C: Reuse patterns in hosts and receiver replacement

- [ ] Route statement/value predicate `if`, full matches and template control heads through the shared resolver and capture lowering. Implement or complete the repeated predicate-loop AST/CFG path itself if the merged base has not delivered it.
- [ ] Evaluate each match subject once, or once per loop attempt. Preserve false-guard effects, loop stopping, `continue` behaviour and ordinary retained loan liveness beyond a binding's lexical scope. Reuse nearest-loop targets and ordinary return/propagated-error edges. Keep nested `is` expressions inside their own header depth and preserve ordinary collection/range classification.
- [ ] Keep template TIR local and preserve const-required, wrapper and rendering rules. Do not add full multiarm or nested template patterns.
- [ ] Replace the blanket `this` reassignment rejection with ordinary mutable target completion. Commit the whole replacement only after successful RHS construction.
- [ ] Run CT-07, CT-08 and CT-09, including no mutation authority for arbitrary computed subjects.

#### Task 5D: Extend equality and copy through the unified owner

- [ ] Extend `supports_runtime_equality` over common fields and every variant. Keep the existing unsupported leaf and recursive-type boundaries.
- [ ] Lower comparison using the exact nominal type, tag when present, common fields and active payload. Preserve once-only operand evaluation.
- [ ] Reuse the graph-copy eligibility and runtime copy owners. Keep inactive noncopyable alternatives statically relevant and allow eligible data projections.
- [ ] Verify CT-10 and ordinary copy/borrow controls. Record callback-specific assertions as closure-delivery obligations without claiming them executable now.

**Exit:** Capture mutation writes to real source storage, guards and replacement respect validity, all accepted hosts share one semantic pattern path and value operations are nominal.

### Phase 6: Complete MON, backend, tooling and corpus cutover

**Files:** `crates/moth-mon/src/{model,schema,reader,writer}.rs`, `crates/moth-mon/src/tests/`, `crates/moth-mon/tests/public_api.rs`, `src/compiler_tests/mon_syntax_parity/`, JS/target owners, signature/highlighter owners and affected source corpus.

**Consumes:** Completed semantic construction, defaults, patterns and public values.

**Produces:** One coherent source/data/tooling surface with executable supported-target evidence.

#### Task 6A: Unify MON receiving schemas

- [ ] Replace nominal struct/choice schema branching with a Custom Type receiver containing an optional qualifier name, common fields and variants. Preserve root data-record framing and literal data values.
- [ ] Prepare one ordered common-plus-selected-payload field view using existing lookup and default owners. Remove the payload-default prohibition.
- [ ] Use that view in decoding, programmatic completion and encoding. Base parentheses on its total field count.
- [ ] Accept contextual variants for anonymous receiving schemas without allowing a synthetic qualifier. Preserve exact named qualifiers and the existing format's whitespace rules.
- [ ] Keep explicit host-required fields required. Test source-derived defaults by supplying equivalent prepared defaults, without adding source schema extraction.
- [ ] Test CT-12 through all public codec paths, resource budgets, original spans and nested error paths. Apply the codec's existing breaking-format/API version policy.
- [ ] Update the real-source parity observer for unified aggregate values. Replace delivered contextual-variant/default gaps with positive shared controls and retain intentional format/source differences.

#### Task 6B: Complete backend semantics and capability checks

- [ ] Verify that the JS aggregate layout delivered with earlier semantic slices covers common fields, payload fields and discriminants through one mapping. Keep authored names separate from backend metadata.
- [ ] Exercise construction, field/payload projections, mutable aliases, replacement, equality and copying together. Consolidate any remaining duplicate mapping and remove displaced consumers.
- [ ] Verify runtime graph materialisation uses the foundation's sharing-aware lowering and validated memory facts.
- [ ] Run CT-11 and all affected primary executable cases on `html`. Use the same inputs with precise `html_wasm` expectations for its supported subset or required target diagnostic.
- [ ] Keep reachability-based unsupported-feature rejection. Do not classify unavailable aggregate lowering as a successful frontend-only implementation.

#### Task 6C: Migrate existing syntax consumers and fixtures

- [ ] Update the restricted foreign-signature parser and its JS/WAT annotation corpus to parentheses. Preserve ABI restrictions and parser recovery.
- [ ] Update the existing Moth highlighter's declaration, callback and capture categories. Do not add a standalone formatter or semantic parser.
- [ ] Migrate executable Moth in packages, examples, documentation scaffolding, test inputs, generated Rust strings, probes and benchmarks by semantic role.
- [ ] Preserve pipes in callbacks/captures/closures, raw template bytes, embedded host languages and strings. Avoid a global punctuation replacement.
- [ ] Replace or consolidate obsolete choice rejection cases with their new positive behaviour plus surviving adjacent negatives. Keep manifest ownership, backend expectations and original bug-regression intent.
- [ ] Run CT-01, CT-12, CT-13, the source corpus, real-source MON parity and the documentation release build on the integrated grammar.

**Exit:** The source cutover, codec, actual tooling and authored corpus agree. No legacy grammar branch or stale callback/function delimiter assumption remains.

### Phase 7: Qualify the integrated result and retire the plan

**Files:** Final touched owners, canonical documentation, progress/index/audit metadata and the roadmap. Delete this plan only in its implementation-completion commit.

**Consumes:** All acceptance families and phase evidence.

**Produces:** A verified, documented implementation with precise remaining target/closure boundaries.

- [ ] Re-run the relevant cross-module and supported rebuild controls after changing a common field default, a hidden child shape and a type referenced only through an inactive payload/default.
- [ ] Compare debug/release source verdicts, identities and validated HIR under identical semantic inputs.
- [ ] Repeat the comparable default, match, import and common-field workloads from activation. Investigate any repeated parsing, field duplication or graph expansion.
- [ ] Inspect the cumulative diff for obsolete source categories, record markers, whole-record runtime bans, positional capture rules and old public projection paths.
- [ ] Complete the phase audit obligations and independently verify fixes. Keep incidental unrelated findings with their existing owner.
- [ ] Run the final checks selected by section 15 on the resulting tree. Do not claim unrun targets or feature lanes.
- [ ] Reconcile canonical references and progress with actual support. Preserve the separate closure-delivery contract and truthful Wasm limits.
- [ ] Perform the final Slice review in section 17.
- [ ] Delete this plan and its roadmap entry in the commit that completes its work. Keep durable design and conditional future questions in their canonical owners.

**Completion means:** Every accepted core rule has a semantic owner and meaningful evidence, supported targets execute it correctly, unsupported target capability remains explicit and no parallel struct/choice/anonymous source-semantic implementation remains.

## 13. Decision and supersession ledger

### 13.1 Interview decisions

The interview closed after 14 questions. These are accepted decisions, not questions for the implementing agent to reopen.

| Decision | Agreed answer | Contract and implementation owner |
| --- | --- | --- |
| Q1. Variant separator | One mandatory colon, including variant-only declarations | Section 3, Task 3A |
| Q2. Inline anonymous identity | Nominal and declaration-owned, with contextual fresh literals and passage inside a named enclosing type | Section 4, Tasks 2B and 4B |
| Q3. Recursive omission | Derive inline field-only defaults down the tree. Named fields need explicit defaults. Generic-dependent defaults are excluded | Section 5, Task 3C |
| Q4. Whole mutable receiver replacement | Allow `~this = value` under ordinary write-through, borrow and commit rules | Section 6, Task 5C |
| Q5. Anonymous variants | Full inline Custom Type grammar, including variants and further anonymous children | Sections 3-5, Tasks 3A and 3B |
| Q6. Const/runtime anonymous unification | Preserve nominal identity and allow eligible whole runtime materialisation, including imported/exported constants | Section 8, Phase 4 |
| Q7. Mutable option captures | Shared capture/access machinery with ordinary option-inner validity | Section 7, Phase 5 |
| Q8. Anonymous branch receivers | Established receiver propagates. Independent branch literals do not unify by shape or source order | Section 4, Task 3B |
| Q9. Pattern hosts | Extend the shared single-pattern model to loops and template heads | Section 7, Task 5C |
| Q10. Callback captures | Borrow callable slots under existing closure constraints. Deliver with closures | Section 7.7, Task 0A and closure handoff |
| Q11. Guard mutation | Allow proved disjoint mutations. Captures are read-only until guard success and subject/tag validity is protected | Section 7.4, Task 5B |
| Q12. Nested generics | Inherit enclosing parameters and specialise hidden identity. Use declared nested shape for immediate inference | Section 4.6, Tasks 2B and 4C |
| Q13. Default variant | Inline variant-bearing fields remain required. Revisit explicit syntax only if practical demand emerges | Section 5.6, Task 3C |
| Q14. Consolidated delivery | One phased Custom Types plan absorbs overlapping anonymous-record work, coordinates syntax and leaves closures separate | Sections 1 and 12 |

The earlier accepted decisions also remain binding: one common-field/variant type, selective named patterns, uniform field access, static whole-type equality/copy eligibility, explicit variant construction, same-file methods and nominal source identity.

### 13.2 Earlier proposals that no longer apply

| Earlier surface or restriction | Final replacement |
| --- | --- |
| Pipe-delimited structs and separately declared choices | `Name = (common_fields : variants)` |
| Braced Custom Type declarations | Parenthesised declarations with the mandatory variant colon |
| `::`, a leading pipe or a keyword marking variant declarations | Bare variant name or `Variant = (...)` after the colon |
| Function parameter pipes | Parenthesised function/method/trait/foreign-signature parameters |
| Parenthesised callback signatures or `=` before a callback type | Existing typed callback pipes |
| Colon/semicolon executable scopes | Preserve the accepted brace scope migration |
| Positional, all-fields, declaration-order payload captures | Named selective pipe captures |
| Choice payloads are always immutable | Ordinary shared/mutable projection access |
| Any guarded variant match requires `else` | Coverage counts unguarded arms only |
| Direct assignment to mutable `this` is always rejected | Ordinary write-through whole-value replacement |
| Empty anonymous runtime value is invalid | `()` is an empty hidden nominal value |
| Anonymous constants share a marker and cannot materialise whole at runtime | Real nominal identity and eligible graph materialisation |
| Hidden anonymous identity is rejected through every public or function boundary | The explicit allowed-boundary matrix in section 4.5 |
| Struct equality is unavailable because the type is a struct | Uniform eligibility for all Custom Types |
| Every named all-default child becomes optional implicitly | Named child fields still need an explicit field default |
| An inline variant can be selected by default implicitly | Explicit selection is required in V1 |

Transfer surviving obligations before deleting an old plan or fixture. Supersession removes obsolete rules, not useful regression coverage.

### 13.3 Consolidated work obligations

The anonymous-record and repeated option-capture work items have been retired after reading their complete scopes. The following obligations remain owned here. Their earlier restriction text does not override sections 2-10 or the permanent references.

| Former work | Surviving obligation and owner |
| --- | --- |
| Runtime anonymous records: parsing and nesting | Task 3B reuses the shared named-entry parser and completed constructor handoff. Nested literals, explicit named children and references to existing hidden children are required together, through ordinary Custom Type HIR. |
| Runtime anonymous records: identity and inference | Tasks 2B and 4B preserve static-site and concrete-body identity, alias/copy identity and recursive allowed-boundary checks. Task 3B resolves bounded numeric leaves before registering completed hidden types. CT-04 covers distinct sites and both legal named-parent transport and unsupported standalone uses. |
| Runtime anonymous records: access and values | Tasks 3B, 5B and 5D preserve incoming child permissions, ordinary projection lookup, retained aliases, exact numeric identities and explicit graph-copy topology. CT-04, CT-05 and CT-10 cover those contracts without a second runtime representation. |
| Runtime anonymous records: targets and diagnostics | Task 6B uses ordinary supported aggregate lowering and exact reachable-target diagnostics, including unsupported Dec or aggregate representations. CT-04 and CT-11 retain nested duplicate-label locations, useful hidden-origin diagnostics and legal extracted ordinary leaves. |
| Repeated option capture: header and lowering | Task 5C owns parse-once statement predicate headers, option-inner selection, ordinary loop CFG/error edges and nearest-loop targets. The subject runs once per attempt, `none` or a pattern mismatch exits and each body has fresh capture bindings. |
| Repeated option capture: controls | CT-09 covers initial absence, several present values then absence, fallthrough, `continue`, `break`, early return and propagated error. It also covers nested loop targets, nested `is`, malformed or non-option option captures, no implicit index and capture scope/access. |
| Repeated option capture: host boundary | Conditional template heads reuse the accepted single-pattern resolver. Bracket collection loops keep their own permitted headers and effects. This transfer does not add repeated optional producers to bracket loops or collection results to statement loops. |
| Channels integration | This plan delivers the ordinary repeated statement option loop. The Channels runtime owner supplies actual channel receive, suspension, exhaustion, endpoint release and invocation joins, then verifies stream draining with that delivered loop. |

The old empty-runtime rejection, const-only marker split and blanket transitive hidden-type escape ban are superseded. The old immutable-only option capture and prohibition on Custom Type predicate loops are superseded by ordinary capture access and section 7.6. Keep unrelated boundary, numeric, alias, copy and target controls.

The coordinated syntax work retains bracket construction, executable braces, statement/arm boundaries, regions/readiness syntax, all seven assigned bug closures and its whole-corpus cutover. This plan owns Custom Type/function declarations, aggregate defaults/publication, the shared pattern resolver, repeated predicate-loop execution and nominal MON schemas. Both consume the permanent references and meet at one integrated source cutover. Neither work item authorises a second implementation of the other's semantics.

## 14. Acceptance and regression specification

### 14.1 Test ownership

Use one primary owner for each behaviour. Prefer extending or consolidating existing scenarios. The IDs below are the target family names for new or consolidated ownership, not a requirement to duplicate a current equivalent case.

User-visible scenarios belong in `tests/cases/<case_id>/input/` with `expect.toml` and an entry in `tests/cases/manifest.toml`. Local parser, identity, projection and diagnostic invariants stay beside their existing subsystem tests. Cross-module pipeline invariants belong in `src/compiler_tests/`.

Record the actual selected case IDs and module filters at activation. Every test command must select non-zero relevant tests. Negative cases assert the intended reason and source location, not merely any failure.

### 14.2 Required families

| ID | Primary behaviour and meaningful assertions | Negative or boundary controls | Phase |
| --- | --- | --- | --- |
| CT-01 | Declaration parser tests distinguish `Marker = ()`, `marker = ()`, `MARKER #= ()`, zero-argument functions/calls, callback pipes and nested colon depth. Check declaration kinds and exact retained spans | Missing/duplicate/empty variant section, variant before colon, common member after colon, `Variant = ()`, wrong-case field/variant, `field = 1`, `field ~Type`, typed literal entry and malformed callback | 3, 6 |
| CT-02 | `custom_type_construction_order`: common fields precede payload slots, while supplied named arguments produce an exact authored-order trace and execute once. Check all completed values and every constructor-parenthesis shape | Missing required common/payload field, duplicate supply, common/payload name collision, unknown label, positional-after-named, excess args, `Type()` with variants and `Type::Variant` without variants | 3 |
| CT-03 | `custom_type_nested_defaults`: verify the three Window constructions produce 1280x720, 1280x720 and 1920x720. Mutating one default application leaves another unchanged. Deliberate sharing inside one default survives | Missing deep width names the full path, optional without default remains required, named Size field remains required, inline single variant remains required, invalid unused default, generic-dependent empty/none default and bounded deep/shared graph failure | 3, 4 |
| CT-04 | `custom_type_anonymous_identity`: contextual assignment succeeds, repeated static site keeps identity, aliases/copies retain type, named parents cross functions/modules and project the same hidden child | Independent same-shaped/empty literals mismatch, branch-only shape agreement fails, different variant-member paths or generic specialisations remain distinct, unsupported standalone type exposure and generic use fail | 2-4 |
| CT-05 | `custom_type_constant_materialisation`: whole local/imported/re-exported constants preserve type identity. Separate runtime occurrences are independent, while repeated children within one occurrence share. Verify values and alias-sensitive borrow behaviour | Runtime-ineligible nested content names its path, readonly runtime inputs cannot gain authority, equal independent allocations do not merge, producer-local handles do not escape and graph expansion fails boundedly | 4 |
| CT-06 | `custom_type_generic_members`: nested declared payload infers String, concrete defaults survive specialisation, early shell completion refreshes generic views, named methods and explicit conformance behave normally | Unused generic parameter, independent hidden child mismatch, generic-dependent defaults, per-variant generics/methods, imported extension method and any field/method name collision | 2-4 |
| CT-07 | `custom_type_state_machine`: use common fields, two variants, bare tag tests, out-of-order/renamed captures, common-only destructuring, mutable payload writes and whole receiver replacement. Assert final state and preserved/defaulted fields | Unknown/repeated capture field, duplicate local name, shadowing, direct payload dot access, immutable capture write, mutable temporary capture, shared receiver replacement and a live capture invalidated by replacement | 5 |
| CT-08 | `custom_type_guard_access`: subject call count is one, only matching guards run, false-guard effects persist, a later unguarded arm completes coverage and mutable captures activate only on success. Include a proved disjoint common-field mutation | Captured-field mutation, shared-child overlap through another route, subject/tag replacement during guard, missing unguarded coverage and invalid const generation witness at the guarded-selection boundary | 5 |
| CT-09 | `custom_type_pattern_hosts`: option capture writes through, repeated predicate loops stop on mismatch, continue reevaluates once, valid retained provenance outlives a local binding and template heads produce expected text/no-output | Nested patterns, full template multiarm match, wrong option/custom capture interpretation, premature loan retirement, forbidden const/template effect and computed-subject mutable capture | 5 |
| CT-10 | `custom_type_value_operations`: equality varies independently with tag, common field and active payload. Same-identity anonymous/empty values compare normally. Explicit copy preserves internal sharing and separates mutable source storage | Different nominal types, unsupported inactive field, collection/map equality and recursive equality extension. Closure delivery later adds inactive callback/noncopyable whole-type controls | 5 |
| CT-11 | `custom_type_backend_layout`: execute common/payload writes, aliases, replacement and equality with an authored `tag` field and any permitted backend-sensitive key. Confirm exact result/order | Reachable unsupported Wasm aggregate/access has the precise target diagnostic, unreachable unsupported code does not poison a supported entry and builtin Error/option/value channels retain their established representation | 6 |
| CT-12 | Existing `mon_syntax_parity` and codec API tests decode, complete, encode and round-trip common-plus-payload defaults. Include anonymous variant schemas, explicit none, bare-with-common fields and exact numeric leaves | Unknown/duplicate label, wrong qualifier, missing deep field, expression in literal data, default budget exhaustion, host `Field::required` remains required and a bare variant is not a document root | 6 |
| CT-13 | Existing syntax corpus/tooling controls cover parenthesised methods/traits/const functions/foreign annotations, highlighted callbacks and unchanged raw/template/embedded text. Rebuild changed docs routes | Old declaration/function/payload forms fail through ordinary current-grammar diagnostics, foreign ABI restrictions persist and an unrelated negative fixture still reaches its original semantic stage | 6, 7 |

Keep diagnostics near their owning source. A constructor omission points to the constructor and required declaration path. A duplicate label/capture points to the later supply and relates the earlier one. A nominal mismatch identifies both meaningful origins without exposing internal numeric IDs as the only explanation.

### 14.3 Cross-cutting assertions

- Test a bare declared variant with common fields and an all-default payload variant. Both require parentheses when their total selected field count is non-zero.
- Test all-common and variant-only shapes as well as mixed shapes. A field-only Custom Type uses the same construction/default/access owners.
- Preserve the transferred anonymous-value controls for nested construction, existing child references, duplicate inner labels and ordinary extracted leaves. Exercise every exact integer and binary-float width, Byte and scale-specific Dec through construction, projection and mutation without carrier-based retyping, numeric profiles or new arithmetic.
- Count repeated-loop producer calls through initial absence, fallthrough, continue, break, early return and propagation. Check nested targets, capture scope, nested `is`, malformed headers and the separate bracket-loop boundary.
- Cover default dependencies visible only through an imported constant or inactive variant. Re-exports must preserve original identity and completed values.
- Check normal returns and errors around replacement. The new value commits only on success, while earlier RHS side effects are not rolled back.
- In runtime borrow cases, pair a rejected overlapping operation with a valid disjoint/last-use case. Rejection alone can hide an over-conservative checker.
- In const cases, distinguish static eligibility errors from executed generation failures. Never-called functions and unselected branches retain the existing const checking policy.
- Reuse profile-parity tests for exact types, public interfaces and validated HIR. Backend output may differ where the target contract permits it.
- Test finite budget failures end-to-end through derivation, freeze, import and lowering. A compact store with an exponential consumer is still a failure.
- Use actual execution for supported-target value/access behaviour. Parser acceptance, highlighted output and a rendered documentation sample do not prove runtime delivery.
- Keep callback syntax/design witnesses labelled as pending closure execution. Their eventual runtime tests belong to that delivery.
- Preserve the source/data distinction where MON accepts an unqualified record against a supplied nominal schema but Moth source still requires an explicit named constructor.

### 14.4 Fixture migration

Inspect the existing `choice_*`, struct, constant, generic, borrow, option and template families before adding coverage. In particular, replace the obsolete intent of:

- `choice_payload_match_too_few_captures_rejected`
- `choice_payload_match_missing_payload_rejected`
- `choice_payload_capture_reassignment_rejected`
- `choice_match_guard_without_else_failure`
- `choice_payload_match_guard_requires_else`
- `choice_equality_payload_unsupported_struct_rejected`

The old `choice_payload_mutable_field_rejected` fixture needs a more careful split. The obsolete rationale "choice payloads cannot be mutated" disappears. The authored `field ~Type` spelling still rejects under the final ordinary field grammar, while mutation through an eligible `|~field|` capture becomes positive executable coverage.

Do not delete unique checks for unknown fields, duplicates, shadowing, wrong qualifiers, nested patterns, named-assignment patterns, equality-ineligible leaves or target restrictions.

## 15. Validation and evidence

### 15.1 Focused iteration

Use the repository toolchain and the current package names. Useful established commands are:

~~~bash
cargo check -p moth
cargo test -p moth --lib declaration_syntax
cargo test -p moth --lib mon_syntax_parity
cargo test -p moth --lib external_js
cargo test -p moth-mon
cargo test -p moth-mon --doc
cargo test -p moth-lexical
cargo run --quiet -p moth-cli --bin moth -- tests --list
cargo run --quiet -p moth-cli --bin moth -- tests --case custom_type_state_machine --terse
~~~

The example case command becomes runnable when its final manifest owner exists. Use its actual mapped ID if an existing primary case is retained. Select precise AST/HIR/borrow/highlighter module filters after inspecting the current tests. A zero-test filter is not evidence.

Run `cargo fmt` through the repository's prescribed package scope for changed Rust. Use focused tests and affected feature lanes during implementation. Do not rerun unrelated full suites after each small slice.

### 15.2 Documentation

For iterative source checking:

~~~bash
just ci-gate-docs
~~~

The inspected recipe runs:

~~~bash
cargo run --quiet -p moth-cli --bin moth -- check docs --terse
~~~

At a documentation completion checkpoint, run the required release build:

~~~bash
cargo run --quiet -p moth-cli --bin moth -- build docs --release
~~~

Inspect changed routes, navigation, links, tables and quoted examples. Inspect generated differences and never edit `docs/_release/**` manually. Documentation rendering does not compile the displayed Moth programs.

### 15.3 Integration and merge readiness

At important integrated boundaries:

~~~bash
just ci-gate-integration
just test-honesty-audit
just validate
~~~

Select affected feature lanes separately. The routine and full validation recipes do not imply that the executing feature matrix ran.

For final merge preparation and every resulting tree landing on `main`:

~~~bash
just validate-full
~~~

If later changes invalidate that evidence, run the relevant gate again on the final tree. Do not claim merge readiness from a focused check.

### 15.4 Performance and boundedness

Use the same toolchain, configuration and semantically equivalent workload on both sides. Measure common-field storage as variant count grows, constructor/member lookup, default derivation, repeated-child publication/materialisation, imported hidden closure and large guarded matches.

Required properties:

- Common field definitions are retained once, not once per variant.
- Owned syntax is parsed once and retained numeric construction completes once.
- Repeated shared graph nodes do not expand exponentially.
- Defaults do no runtime recursive requiredness search.
- Later stages consume resolved selectors and types instead of rescanning names.
- Simple field-only constructors do not allocate a pattern/TIR/variant mechanism they do not use.

Use `just bench-frontend-check`, `just bench-check` or `just bench-scaling` only where the changed owner needs that evidence. Keep raw profiles in `tmp/`. Follow the data-layout authority if a locked/common representation is touched.

Record actual commands, test counts, selected targets, results and untested scope. An environmental gate failure remains visible, with the command and cause. Source inspection or a proposed test is not an executed pass.

## 16. Review, stop conditions and closure handoff

### 16.1 Independent review and existing audit obligations

Use independent review for the type/public boundary, const graph handoff and capture/borrow implementation. A reviewer should trace a successful source scenario and its nearest relevant rejection through producer and consumer.

The existing coordinated syntax work requires all eight audit kinds at every phase closeout, including its planning, corpus and final integration phases: Correctness, Diagnostics, Performance, Redundancy, Tests, Style, Comments and Documentation. Transferred work retains that obligation at its coordinated phase boundary. Scope each run to actual changed owners and follow `docs/roadmap/audit-guide.md` and the corresponding kind guide. A documentation-only checkpoint records documentation evidence and cannot claim a completed implementation or integrated phase audit.

The coordinator owns shared audit reservations and index updates. Auditors inspect and report. Fixes are separate implementation work, then independently verified. Reuse still-valid evidence for the same tree and re-audit materially changed areas.

Correctness findings use the bug queue and coverage record. Other formal audits use their existing report lifecycle. A tracker entry does not substitute for fixing a validated in-scope finding. Do not run unrelated full validation solely because a phase has a review.

### 16.2 Stop and resolve at the owner

Pause the affected implementation slice if it requires:

- A new parallel parser, token scanner or source reparse to recover an already owned fact.
- A structural compatibility rule to make anonymous examples work.
- A marker type or anonymous-specific HIR/backend interpreter for runtime values.
- A second const graph store, runtime default engine or pattern-specific borrow checker.
- Phase-local/donor-local IDs crossing a public boundary.
- A writable container upgrading authority to an existing readonly child.
- Treating payload captures as copied values or mutable RValues.
- A whole-object guard loan that rejects the accepted disjoint-field case.
- A graph materialisation that merges equal independent allocations or expands shared graphs without bounds.
- Relaxed target validation to conceal missing backend support.
- A speculative public API, compatibility shim or unrelated feature to make the refactor convenient.

Resolve an implementation ownership problem locally when the accepted contract supplies the answer. Escalate only a real conflict in observable language behaviour or an unavailable mandatory prerequisite. Do not reopen settled syntax because an old compiler path is inconvenient.

### 16.3 Closure handoff

Before this plan retires, the separate closure work must have a clear permanent contract for:

- Callback slot declarations in named and declaration-owned anonymous common/payload fields.
- Contextual expression-only literals and parenthesised enclosing function signatures.
- Borrowed callable-slot pattern captures and forwarding.
- Mutable slot replacement after successful guard activation.
- Existing owner retention, captured provenance, borrowed results, no-suspend constraints and failure attribution.
- Whole-type noncopyability/equality ineligibility when any possible callback field requires it.
- No independently inferred callback signature from an anonymous value literal.

This plan does not complete that runtime work. Record it as a capability handoff rather than retaining dummy callback execution structures.

## 17. Slice review and retirement

Before closing each non-trivial slice, read the diff as its next maintainer.

- [ ] Can each grammar, identity, requiredness, field selection and access rule be traced to one owner?
- [ ] Were the displaced struct, choice, const-record or capture paths deleted with their callers?
- [ ] Are retained data and public identities compact, explicit and owned by the correct stage?
- [ ] Do guards, default materialisation and whole-value replacement preserve the agreed ordering and alias relationships?
- [ ] Do supported source examples execute and do negative twins reach the intended diagnostic rather than an accidental earlier failure?
- [ ] Does every test protect a credible regression, with redundant or implementation-shaped coverage removed?
- [ ] Are target limitations, const-only content and separately delivered closures described accurately?
- [ ] Were progress, index, stale audit coverage and incidental bug rules applied only where relevant?
- [ ] Do actual validation results support the completion claim, with failures and unrun scope recorded?
- [ ] Are formal in-scope findings resolved and independently verified under the existing phase audit policy?
- [ ] Does the final tree contain one current source grammar and one semantic Custom Type model?
- [ ] At final implementation completion, are permanent authorities complete and this plan plus its roadmap entry deleted in that same commit?

Record concrete answers and any fixes. The final Slice review covers the integrated implementation and retirement change, not only the last edited module.
