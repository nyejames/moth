# Custom Types Implementation Plan

> **For agentic workers:** Use `superpowers:subagent-driven-development` or `superpowers:executing-plans` when available, unless the user selects another approved workflow. Read the accepted contract before taking a task. Checkboxes track implementation, not design approval.

**Goal:** Unify structs, choices and anonymous records as nominal Custom Types with common fields, optional variants and one construction, default, access and matching model.

**Architecture:** One canonical definition in `TypeEnvironment`, coordinator-owned retained declarations and AST-resolved constructors/patterns. Ordinary HIR, const graph publication, generics, borrow analysis and backend owners consume the completed facts.

**Stack:** Rust compiler workspace, Moth source/docs, standalone `moth-mon` and the existing JavaScript/Wasm capability boundaries.

**Contract:** Sections 2-10 retain the agreed design. Permanent unsuffixed language references and compiler/memory authorities remain authoritative. Section 11 identifies reuse and deletion owners, section 12 assigns tasks and section 14 specifies evidence.

| Status | Current slice | Blockers | Next action |
| --- | --- | --- | --- |
| Active within syntax Phase 10 | Phase 3: retained declarations and construction | None awaiting a decision | Migrate trait declarations and the common/variant shell with their callers. |

## Global constraints

- Preserve the accepted final design and nominal identity. Refactoring cost does not justify compatibility syntax or structural conversion.
- Keep one owner for each fact. Parse tokens/declaration shells once and retain source-owned ranges. Later stages consume resolved facts.
- Use existing compact IDs and stage-local stores. HIR is the first backend-facing IR. TIR remains AST-local. Respect locked common data layouts.
- Runtime borrow/lifetime proof and bounded const generational checks keep their distinct owners. Preserve exact numeric identities, authored evaluation order and ordinary reference/copy semantics.
- Keep source diagnostics, infrastructure failures and proven compiler bugs separate.
- Migrate callers and delete displaced paths together. Add no parallel parser, compatibility API, anonymous execution system or speculative inference/registry framework.
- Claim only executable target support. Closures, Channels, full Wasm aggregates and Moth-native MON retain their separate delivery boundaries.
- Use British English and ASCII documentation. Record activation revisions and measurements in local working notes, not the status block.
- Close meaningful slices with focused validation and the section 17 review. Section 16 retains the coordinated syntax audits.

## 1. Mandate, scope and sequencing

This plan owns unified nominal types, anonymous construction, aggregate defaults/publication, shared pattern places and repeated statement predicate semantics. One syntax coordinator owns all retained grammar and the executable corpus cutover, including Custom Type shells, callable heads, closures, controls, regions, naming, foreign annotations and highlighting. It retains all seven assigned bug closures. These are capability handoffs within one integrated change, not duplicate parser or corpus assignments.

Phase 0 published the accepted design on `moth-new-syntax`. The integrated branch is now primary development. Phase 1 verified the capabilities below, and the integrated nominal definition and mixed member cache satisfy Phase 2. Whole nominal constant transport remains a Phase 4 exit.

### 1.1 Capability prerequisites

Before source cutover, deliver and verify on the integrated tree:

1. Hard removal of Wire and Route, preserving surviving ordinary call/constructor controls.
2. Profile-independent semantic construction and required const evaluation, with no runtime const-function bodies.
3. Bounded const storage, graph-preserving freeze, owned public graph transport, consumer reconstruction and sharing-aware runtime materialisation. Each handoff preserves shared children, distinct equal allocations and multi-result sharing. Check readonly retention of existing referenced inputs separately from fresh runtime receiving access. Frozen graphs do not serialise interpreter permissions.
4. Production provenance/borrow facts for binding cells, aggregate slots, referenced allocations and projections, including field-sensitive conflicts and retained result relationships.
5. Compact typed expressions, retained numeric origins and ordinary nominal construction. Pending inference recipes never enter HIR or public interfaces.

Verify these with supported named aggregates, collections and native result slots. Use imported and re-exported const callables returning named aggregates to check public nominal identity, consumer-local execution and sharing-aware runtime materialisation. Check owned folded-graph transport separately through supported exported collection values, preserving shared children and distinct equal allocations. Pair an overlapping borrow rejection with a valid disjoint/last-use case through calls and joins. Confirm the place vocabulary can express payload/option selection dependencies.

Whole exported nominal constant values retain their existing rejection until Phase 4 delivers unified materialisation and public transport. That path and new hidden-type transport, selective mutable captures and predicate loops are outputs of this plan, not activation witnesses. A callable evaluated in the consumer does not prove donor-side folded nominal-value transport.

Freeze tests alone do not establish public/runtime graph support. The earlier inspection found recursive public value trees and gated production provenance. Later foundation evidence belongs to its measured branch until integrated and verified here. Recheck the actual owners rather than treating a merged branch or a research checker as delivery. Foundation fixes stay with their existing owners.

### 1.2 Execution boundaries

Phases are dependency/review units within one source cutover, not public dialects. Join the coordinator's retained grammar and corpus with semantic and codec consumers on one integration tree.

Phase 2 may land independently where current supported source exercises its internal consolidation. New hidden registration lands with the retained-shell/literal consumer in Phase 3. Public transport follows in Phase 4. Do not land unused scaffolding or preserve two parsers to manufacture intermediate commits.

### 1.3 Required authorities

At activation, read `AGENTS.md`, routed style/testing/validation material, current progress and sequencing. Cross-stage work requires the relevant compiler, data-layout, build and memory authorities in full.

| Contract | Permanent owner |
| --- | --- |
| Source grammar and coordinated cutover | `docs/moth-surface-syntax-design.md`, `docs/unified-bracket-construction-design.md` |
| Custom Types | `docs/docs/custom-types/{custom-type-declarations,construction-and-fields,anonymous-custom-types,variants,payload-patterns,equality,receiver-methods,mutable-receivers}.mtf` |
| Const values | `docs/docs/constants/constant-custom-values.mtf` and the routed const references |
| Patterns and hosts | `docs/docs/branching/{pattern-matching,patterns-and-exhaustiveness}.mtf`, routed loops/templates/options references |
| Functions, generics, aliases, traits and callbacks | Unsuffixed references selected by `docs/developer-docs/language/overview.mtf` |
| Literal-data codec | `docs/docs/mon/mon-format.mtf` |
| Stages, identities and physical representation | `docs/compiler-design-overview.md`, `docs/compiler-data-layout-design.md`, `docs/build-system-design.md` |
| Access, lifetimes and lowering | `docs/developer-docs/memory-management/overview.mtf` and its routed leaves |
| Actual support and queue | `docs/docs/progress/@entry.moth`, `docs/roadmap/roadmap.md` |

Check active findings and bugs. Section 11 names inspected owners, not APIs to restore after prerequisite merges.

## 2. Design philosophy and terminology

A **Custom Type** is one nominal compound type with ordered common fields and an optional closed variant set. A **variant** selects a representation and owns its payload, not a separate type or method namespace. External receiver methods belong to the named type under ordinary same-file rules.

An **anonymous custom type** has the same semantics but no independently writable type name. Its origin is an inline declaration or a literal site in a const context. Runtime construction requires an established anonymous receiver and cannot invent a type, even when its values could fold. `#` selects compile-time evaluation, not another type family. Replace source-language "const record" and "runtime anonymous record" with "anonymous custom type/value", qualifying evaluation time when useful. MON data records and physical compiler records may retain their technical names.

Parentheses enclose Custom Type members or supplied arguments. Braces enclose callable heads/bodies, controls, scopes and traits. Pipes enclose contextual loop, pattern and catch captures. A mandatory colon separates variants. Structure and receiving context classify declarations before category naming is validated.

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
    on_complete {response String},
:
    Pending,
    Complete = (response String),
    Failed = (reason String, code I32 = 0),
)
~~~

Every variant contains the common fields before the colon. Callback slots show accepted syntax, with execution gated by closure delivery.

### 3.2 Declaration forms

| Form | Rule |
| --- | --- |
| `Name [of parameters] = (members)` | Named declaration, including empty `Marker = ()`. See section 4.6 for generic migration timing |
| No colon | Common fields only |
| One colon | Introduces a non-empty closed variant section, including `Direction = (: North, South)` |
| `name Type [= constant_expression]` | Ordinary field |
| `name = (members)` | Declaration-owned anonymous field using the complete Custom Type grammar |
| `name {typed parameters [-> results]}` | Declared callback field with a head-only receiving signature |
| `Variant` | Bare variant with no payload |
| `Variant = (fields)` | Non-empty payload field list. Reject `Variant = ()` |

Members are comma-separated with optional trailing commas and an optional comma before the variant colon. A colon can occupy its own line or follow the preceding closing parenthesis. Indentation is not grammar. Prefer a standalone colon line at the containing depth in multiline docs.

A payload list cannot itself contain another variant section. Nest alternatives through an anonymous field, for example `Changed = (state = (: Ready, Busy))`. Named types/functions remain top-level, and method bodies remain external. Names are unique within each variant set.

### 3.3 Names and disambiguation

~~~moth
Marker = ()          -- named Custom Type
marker = Marker()    -- runtime value of Marker
empty_value #= ()    -- compile-time anonymous value
~~~

Classify structurally before enforcing hard naming diagnostics. Types, variants, type aliases and generic parameters use `PascalCase`, traits use `UPPER_CASE` and ordinary values, functions, fields, parameters, captures, regions, namespaces and every ordinary constant use `snake_case`. Type-like generic metadata keeps its category. Aliases and public renames follow the resolved category. An uppercase member before the colon remains a field with a naming error.

Preserve shared Unicode lexical and reserved-name rules. Casing checks apply to cased letters and permit wholly uncased alphabetic names in structurally determined categories. MON keeps its lexical/schema rules without source category casing. The coordinator also renames Core Math's six source constants to `pi`, `tau`, `e`, `sqrt_2`, `ln_2` and `ln_10`, preserving F64 values and host identities without uppercase aliases.

Declaration context makes `bounds = (width I32, height I32)` an anonymous field type, not a default. `count = 1` is invalid because an ordinary field needs its type. Value context makes `(width = 1280, height = 720)` a named-entry literal, without type annotations or field access qualifiers.

An empty `name = ()` in declaration context is a type shell before naming validation. A wrong-case type name cannot reinterpret it as a runtime binding. All anonymous literals in runtime value positions instead follow section 4.3's receiving rule.

### 3.4 Functions, methods and traits

~~~moth
describe {
    prefix String, subject String = "item" -> String
:
    return [:[prefix]: [subject]]
}

T = ANY

identity {
    value T -> T
:
    return value
}

double #{
    value I32 -> I32
:
    return value * 2
}

reset {
    this ~Counter
:
    ~this.count = 0
}

DISPLAY_TEXT = {
    display {This -> String},
}
~~~

The shared callable owner supplies braced heads, mandatory callable head/body colons and comma-separated parameter/result lists with permitted trailing commas. Head newlines are whitespace. Follow the canonical layout in [Function declarations](../../docs/functions/function-declarations.mtf), including `name {:` for an empty head with no parameters and no return contract. Small receiving signatures may remain inline. Trait requirements and restricted foreign annotations use head-only braces. Preserve generic semantics, ordinary result/error slots, whole Never `-> !`, access and declaration placement. Calls keep parentheses. A trait declaration binds its static contract with `=`, including `MARKER = {}`. Trait conformance keeps `must`.

### 3.5 Callback heads and contextual captures

~~~moth
format {
    text String, formatter {value String -> String} -> String
:
    return formatter(text)
}

Editor = (on_message {text String})
editor = Editor({text: io.line(text)})
~~~

An immediate declared callback slot supplies the literal's types, access and result contract. Literal binders cover every input and the body uses ordinary statements and explicit returns. Finite nested receiving signatures and ordinary value-argument defaults are accepted. Callback slots themselves remain required. Pipes remain for loop, option, catch and pattern captures. Section 16.3 records the later closure execution handoff and its contextual, capture, retention and no-suspend gates.

### 3.6 Shared control syntax

Consume the shared [block grammar](../../docs/language-overview/blocks-and-statements.mtf). Control headers precede their body braces, with no opening head/body colon. Binary conditionals use `if condition { ... }`, full matches use `if subject { ... }` without outer `is` and ordered subjectless predicates use `if { ... }` with a required fallback. Single-pattern predicates keep `is`. The first case starts on the next logical line after the opening brace. Later case headers and `else:` start logical lines. Binary `else:` stays inside the same brace pair. Statement loops use `loop source |captures| { ... }`, and `loop { ... }` has the same semantics as `loop true { ... }`. Ranges use exclusive `to` and inclusive `through`. Recovery uses `catch |err| { ... }` or `catch { ... }`. Inline if/catch and bracket controls retain their host grammar.

A subjectless `if` statement beginning with `when` offers channel operations for fair readiness selection. A final `else:` is optional. Never mix `case` and `when` at one depth. Preserve the [Channels](../../docs/async/channels.mtf) offer, guard and lifetime rules. A receive inside an ordinary predicate executes when reached and may wait.

Plain `{ ... }` scopes preserve enclosing control targets and create no declared region or task join. The shared directive owner supplies `$region name` on eligible standalone runtime scopes, loops, statement conditionals, matches and readiness selections. Each directly owned body has its own declared identity, with a fresh activation per loop iteration. Conditions, loop sources, subjects, pattern tests, guards and offers precede body entry, while captures keep their ordinary ownership and backing lifetimes. [Declared regions](../../docs/memory/declared-regions.mtf) owns placement and lifetime rules. This plan preserves that handoff without enabling region execution or duplicating its grammar tests. `::` selects variants in values/patterns, never declarations. Parentheses introduce neither tuples nor a universal unit type.

## 4. Nominal identity and anonymous types

### 4.1 Named types

Each declaration owns its fields, variants, defaults and methods. Common fields are not an alternative. A single-variant type still selects that variant. A type with no fields/variants is an ordinary empty nominal type.

Transparent aliases preserve identity but cannot be called as constructors or qualify variants. Dependency aliases of actual constructor bindings retain ordinary import rules.

### 4.2 Declaration-owned anonymous types

~~~moth
Window = (title String, bounds = (width I32, height I32))
window = Window("Game", bounds = (width = 1280, height = 720))
bounds = window.bounds

other_bounds #= (width = 1280, height = 720)
-- Rejected: the constant has a distinct nominal type.
invalid_window = Window("Game", bounds = other_bounds)
~~~

Every `Window` uses the hidden identity owned by its `bounds` declaration. A fresh received literal constructs that exact type. Existing same-shaped values never convert structurally.

### 4.3 Runtime receivers and const-owned identities

Every runtime anonymous literal requires an established hidden receiver, recursively, whether empty or nonempty. Runtime values may construct that existing type but never introduce a new anonymous identity. Source context determines this rule, not constant folding, optimisation profile or whether the supplied expressions happen to be literals. Reject unreceived forms such as `value = (count = 3)`, `empty = ()` and `holder = (child = ())` at the unsupported literal. Later uses and sibling expressions cannot supply a missing receiver.

A const-context literal may own a distinct static-site identity when no receiver supplies one. Repeated evaluation, aliases, copies and eligible runtime materialisation preserve that identity. Enclosing concrete identities qualify const origins where applicable. Thus `defaults #= (count = 3)` followed by `value ~= defaults` remains valid, and `~value = (count = 4)` receives the already established type.

Named empty declarations, inline empty declarations, contextual empty construction and const empty values remain valid. Independent const empty sites have distinct identities. Ordinary no-value completion remains separate, with no universal unit type.

### 4.4 Context propagation

An established hidden receiver propagates through nested literals and supported value-producing receiving sites, including both branches of a value-producing assignment to an existing hidden-typed place.

Without that receiver, runtime branch literals are rejected. Const branch literals may own distinct identities and do not unify by shape. Never adopt the first branch's type, infer missing fields/variants from siblings or use anonymous literals to construct named types. Named field-only types require their named constructor.

### 4.5 Visibility and permitted boundaries

| Use | V1 rule |
| --- | --- |
| Runtime construction of a fresh anonymous literal | Requires an established hidden receiver at every node |
| Projection, compatible assignment, materialisation and copy | Ordinary access and exact-type rules preserve the existing identity |
| Hidden descendants inside a named value crossing a function/module boundary | Allowed transitively, with local projection afterwards |
| Anonymous constants exported, imported, re-exported or materialised at runtime | Allowed when value-eligible, preserving original identity |
| Standalone authored parameter/return type, alias or conformance naming a hidden type | No source spelling |
| Methods on an anonymous type or one variant | Not introduced |
| Standalone hidden values as arbitrary generic arguments | Not introduced |
| Independently inferred anonymous collection/map elements or inline types in arbitrary type expressions | Not introduced |
| Named type with anonymous children in a permitted collection/option/generic position | Allowed through the named boundary |

Replace blanket transitive anonymous escape rejection with this matrix. Reachable hidden closure does not expose unrelated private named types. Unsupported standalone uses need precise diagnostics.

### 4.6 Nested generics

Inline declarations inherit enclosing parameters without their own generic list. Every hidden child's identity includes the enclosing concrete specialisation, even if that child's fields are concrete.

~~~moth
T = ANY
Envelope of T = (payload = (value T))
envelope Envelope of String = Envelope(payload = (value = "Hello"))
~~~

The final [generic syntax](../../docs/generics/generic-declarations.mtf) above uses the receiving type to fix `T = String` before checking `payload.value`. Use that explicit receiver for the durable test. During the earlier Custom Type cutover, executable fixtures still use declaration-local `type`. Preserve the existing argument-only inference control for that checkpoint. Its later removal belongs to reusable generics. Resolve bounded numeric leaves before completing canonical hidden types or HIR.

## 5. Construction and defaults

### 5.1 Constructor selection

| Type shape | Valid construction |
| --- | --- |
| No variants | `Type(...)`, including `Type()` for an empty/defaulted type |
| Variant selected with zero common-plus-payload fields | `Type::Variant`, without `()` |
| Variant selected with non-zero common-plus-payload fields | `Type::Variant(...)`, even when every field defaults |
| Established variant-bearing receiver | Contextual `::Variant` with the same parentheses rule |
| Established anonymous field-only receiver | Named-entry literal, including `()` when all required fields default |

A variant-bearing type never accepts `Type(...)`, and a field-only type never accepts `Type::...`. Keep variant-header lexical adjacency: whitespace, comments and line breaks cannot split `Type::Variant` or `::Variant`.

### 5.2 One ordered field view

Store common fields once. Constructor slots borrow common fields in declaration order followed by the selected payload's fields. Common names are unique, payload names are unique within their variant and neither can collide. Different variants may reuse payload names.

Reuse ordinary argument routing: positional before named, one supply per slot, no unknown/excess arguments and named arguments may skip defaulted slots. Supplied expressions execute once in authored order, independently of declaration slot order. Defaults are completed compile-time values.

### 5.3 Explicit defaults

Check every default in its declaring environment, including unused fields/variants. A supplied value replaces the default, explicit `none` stays absent and an optional type alone remains required.

Named children need explicit defaults. Given `Size = (width I32 = 1280, height I32 = 720)`, `bounds Size` is required while `bounds Size = Size()` is defaulted. Supplied nested values complete from their own field defaults, never by deep-merging an authored parent default.

Preserve the early authored-default scaffold where declaration ordering needs it. Completed runtime constructors consume folded defaults without runtime evaluation or requiredness search.

### 5.4 Recursively derived inline defaults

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

During declaration completion, derive an inline field-only default exactly when every child has an explicit or recursively derived default. Work children-before-parent. A missing descendant makes dependent ancestors required, with a useful omission path such as `settings.bounds.width`.

This applies only to declaration-owned anonymous fields, not named child fields or const-inferred literals. The constructions above yield bounds 1280x720, 1280x720 and 1920x720.

### 5.5 Defaults and generics

Reject defaults whose typing, evaluation or construction depends on a generic parameter, even when callers supply the field. Concrete defaults and all-concrete inline subtrees remain valid inside a generic declaration. Specialisation may rebind their hidden identity without re-evaluating source.

A `T`-dependent field or empty value needing `T` prevents derivation. Keep enclosing identity dependence distinct from actual member/default dependence. Defaults neither infer a generic argument nor select a fallback type.

### 5.6 Variants never default their selection

Every inline variant-bearing field is required, including a single-variant/all-default-payload child. Construct it explicitly, for example `Connection(state = ::Disconnected)`.

For a field default, extract a named `State` and declare `state State = ::Disconnected`. V1 adds no implicit first variant, double assignment, default-tag annotation or anonymous default-variant syntax. Revisit only after evidence of practical demand.

### 5.7 Default graph identity and bounded work

A folded content handle is reusable data, not shared mutable allocation identity. Each default application has a fresh materialisation scope. Preserve sharing inside one graph and independence between applications, including repeated child-default uses while composing a derived parent.

Use the foundation's bounded graph composition/publication/materialisation and atomic staging. Never infer allocation sharing from equal `ConstValueId`s, expand shared DAGs into trees or insert implicit source `copy`. Charge work, depth and memory at every handoff, preserving committed values on later failure.

## 6. Access, mutation and methods

### 6.1 Common fields and payload fields

Common fields support dot access on every value. Payloads require successful pattern captures, even after a known constructor or preceding condition. Same-shaped fields in all variants do not become common implicitly.

Mutable parent access can replace an eligible slot. It cannot upgrade permissions on an existing referenced child. Constructor arguments keep ordinary shared/fresh/copy behaviour without implicit cloning.

Fields use `name Type [= default]`, without a per-field mutability marker. Reject `field ~Type` at `~` and explain mutable parent/capture access. Preserve `~` for parameters, bindings, captures and writes.

### 6.2 Whole-value replacement

~~~moth
Connection = (
    address String,
    retries I32 = 0,
:
    Disconnected,
    Connected = (session_id I64),
)

disconnect {
    this ~Connection
:
    ~this = Connection::Disconnected(copy this.address)
}
~~~

`~this = value` writes through to the caller's mutable place using the same nominal type. Shared receivers reject replacement. Supply/default common fields again, with no tag setter or implicit carry-over.

Complete the RHS before committing the write. Failure leaves the replacement uncommitted but does not roll back earlier RHS effects. The explicit copy above separates the new address from old storage. Any retained reference still needs ordinary lifetime proof.

A live capture depending on replaced storage/tag blocks overlapping replacement. Ordinary last-potential-use rules determine when replacement becomes legal.

### 6.3 Receiver methods and traits

Use one named Custom Type receiver category. Preserve same-file attachment, aligned generic receivers, explicit conformance, exact signatures and visibility. Methods act on the whole type and match to access payloads. Materialised named constants retain their methods.

Reject a method name colliding with any common/payload field. Different variants may reuse payload names. Add no per-variant methods/generics, imported extension methods or anonymous method declarations.

## 7. Pattern matching

### 7.1 Named selective captures

~~~moth
if request {
    case Complete |response, url|:
        io.line([:[url]: [response]])
    case Failed |code, reason as message|:
        io.line(message)
    case Pending:
        io.line("pending")
}
~~~

Select declared common or active payload fields by name in any order, omitting unused fields. A bare variant arm tests only its tag. Existing qualified patterns resolve against the subject's actual nominal type. Anonymous subjects get contextual names, not synthetic source qualifiers.

`field as local_name` renames, `~field` requests mutable access and `~field as local_name` combines them. Reject unknown/repeated source fields, repeated locals and shadowing at their authored sites. Captures are neither positional nor `field = name`. Use omission rather than `_`, and `else:` for a full-match catch-all.

### 7.2 Common-only and field-only patterns

`if position is |x, y| { ... }` selects common fields and is irrefutable for that exact Custom Type, with or without variants. It exposes no payload. A variant pattern selects a tag and may capture common/payload fields. Fieldless types need no synthetic positional field or empty-pattern wildcard.

### 7.3 Capture access

Unmarked captures are shared aliases/observations, not copies. Mutable captures write through eligible authored mutable places. Computed subjects may materialise once for shared captures but gain no source mutation authority from a compiler temporary.

Keep projected child permissions and ordinary path-sensitive last-use analysis. Bindings belong to an arm/iteration. Permitted derived references retain provenance and loans beyond the binding's lexical lifetime when required.

### 7.4 Guard semantics

~~~moth
if connection {
    case Connected |~session_id| if should_refresh(~connection.retries):
        ~session_id = 42
    case Connected:
        io.line("already current")
    case Disconnected:
        io.line("offline")
}
~~~

After the pattern succeeds, establish readonly capture views, evaluate the guard and activate requested mutable access only on success. On false, discard those views and try the next arm. False-guard effects persist. Guard failure follows normal error/control-flow semantics, never an implicit false result.

The helper above may mutate uncaptured `retries` if ordinary analysis proves disjointness. Guards cannot mutate captured fields, replace the selected subject/tag or invalidate projections. Different names alone do not prove disjoint referenced allocations. Avoid blanket whole-object loans or a new purity/borrow system.

Const matching consumes the same selectors through interpreter storage. Preserve pre-guard subject identity, discriminant and captured-projection witnesses and validate them on both guard result edges. Keep ordinary generation validation of captured values and their referents, even when the guard did not read them. The selection witness excludes unrelated sibling contents rather than revalidating every descendant of the subject. Never refresh stale captures to conceal invalidation. These are executed generation checks, separate from runtime static exclusivity.

### 7.5 Coverage and control flow

Only unguarded arms contribute unconditional coverage. A variant arm covers its tag regardless of omitted fields, and a common-only arm covers the exact type. Later unguarded arms can complete coverage after guarded ones. Preserve source order and existing unreachable/redundant-arm policy.

Keep ordinary literal/relational coverage. An unguarded `none` plus present option capture is exhaustive. Add no general finite-value coverage proof.

Statement predicate `if` can omit `else:`. Single-predicate value `if` still needs a fallback, even for an irrefutable pattern, using `else:` in a block and bare `else` inline. Full value matches need `else:` only when incomplete. Preserve closed receiving sites, success-slot arity, `then`, terminal branches and at least one producing path.

### 7.6 Options, loops and templates

The known subject type selects pipe meaning. For `T?`, `|name|` captures the entire present inner value. For Custom Types, it selects named common fields. Mutable option captures use the same access/guard rules without recursive destructuring.

~~~moth
if maybe_position is |~position| { ~position.x += 10 }
loop next_event() is Message |text| { io.line(text) }
[if request is Complete |response|: [response]]
~~~

Repeated statement predicates evaluate once per attempt and stop on mismatch. Each success defines fresh capture bindings. Exit, `break` and `continue` retire local bindings while normal liveness preserves any permitted retained references. Reuse nearest-loop and return/error behaviour.

Ordered subjectless predicate arms consume the same pattern, capture and guard owner. Each reached arm evaluates its subject once, and a winning arm prevents later evaluation. Captures stay arm-local. The shared control owner requires a final `else:` and keeps ordered predicates separate from fair channel-readiness offers.

Conditional template heads share single-pattern resolution while retaining their constness, rendering, wrapper and effect restrictions. Full multiarm matches remain ordinary code. Bracket loops keep their own headers, with no repeated optional producer or collection-valued statement loop added here.

### 7.7 Callback captures

A delivered callback-field capture borrows a callable slot, not a first-class function value. Invocation, forwarding and mutable replacement consume the separate closure contract in section 16.3.

## 8. Equality, copying and compile-time values

### 8.1 Equality

Require identical nominal types and static eligibility across all common fields and every possible payload, including inactive variants. Compare the tag when present, common fields and active payload. Same-type empty values compare equal without a synthetic tag.

Keep scalar and optional leaf rules. Preserve text equality for `String` and its equivalent spelling `[Char]`, including fields in inactive variants when checking eligibility. Add no other collection or map equality, ordering, user operators, custom map keys or cyclic graph equality.

### 8.2 Explicit copy

Reuse `copy place`, checking all possible fields for static eligibility and traversing the actual reachable graph. Preserve internal sharing and supported cycle rules, separating mutable storage from the source. Inactive callback alternatives make whole-type copy unavailable, while an eligible data projection may still copy. Copy preserves nominal identity.

### 8.3 Constant/runtime unification

`#` preserves the type. Each whole constant-to-runtime occurrence materialises a fresh graph, including local/imported/re-exported named and anonymous constants. Ordinary aliases of an already materialised value do not rematerialise.

Materialisation consumes the completed owned frozen graph, preserves shared nodes and distinct equal allocations, and emits ordinary HIR/access/provenance without interpreter handles, generations or binding permissions. New allocations follow ordinary runtime receiving/access rules. Public aliases/re-exports retain the original type identity.

Whole runtime use requires eligible content and diagnoses an unsupported member path. Const-only members may still be projected where permitted. Preserve const callable eligibility, finite graphs, resource anchors, unresolved resource-text restrictions, opaque/callback limits and the current folded-map versus const-function map-execution boundary. Const-only bodies use interpreter access checks, never runtime HIR/borrow validation.

## 9. MON and target boundaries

### 9.1 MON remains literal data

`moth-mon` consumes caller schemas and finite owned literal-data trees. It remains compiler-independent, without expression evaluation, source schema discovery or allocation-alias identity. `Value::Record` is a data representation, not structural Moth typing.

Equivalent receiving rules share common-before-payload order, required/unknown/duplicate checks, omission-only defaults, explicit `none`, total-field parentheses and exact numerics/qualifiers. Encoding emits completed fields in schema order. Preserve deliberate source/data differences, including unqualified record data received by a named schema.

### 9.2 Schema representation and defaults

One nominal Custom Type schema carries common fields, variants and an optional authored qualifier. Anonymous variant schemas accept contextual `::Variant` without a synthetic qualifier. Retain the separate data-record receiver for unqualified/root data.

Decoding, private programmatic completion and encoding consume one prepared field view and the existing budgeted default-copy owner. Source-derived defaults enter as supplied prepared defaults. Host `Field::required(...)` remains required even when its child has defaults, without a second recursive derivation policy.

Preserve atomic success, original byte spans, nested error paths, exact conversions and application-owned version fields. Documents remain root field-records, with variant-bearing values inside fields. The separate value encoder does not make bare variants valid document roots.

### 9.3 Backend delivery

JavaScript executes accepted aggregate operations through ordinary lowering. Construction, projection, matching, equality and copy share one encoding with discriminants separate from authored keys. Fields named `tag` and any admitted `__proto__` must behave as data.

Physical layout/allocation decisions remain compiler-owned under the validated-memory contract. Record the actual delivered handoff at activation, including any still-pending lifetime/physical planning. Do not invent a second planner or describe current advisory data as a `ValidatedMemoryPlan`.

Other targets retain their exact reachable-feature diagnostics for unavailable aggregates, access or scalar families. Dead unsupported functions must not poison supported entries. This plan supplies semantic facts for later Wasm lowering, without implementing full Wasm aggregates or bypassing mandatory memory proof.

## 10. Deferred and excluded work

These boundaries remain deliberate:

- Anonymous default-variant syntax, multiple variant sets, variant subtypes or nested variant families.
- General nested patterns, recursive coverage, destructuring assignment or pattern parameters.
- Structural typing, record spread, shape conversion or branch-order inference.
- Runtime inference of a new anonymous type from a value literal. Contextual runtime construction and const-owned materialisation remain supported.
- General anonymous type expressions, standalone hidden signatures/conformances or hidden methods.
- Generic-dependent defaults, generic const evaluation or new recursive/mutually recursive type acceptance. The earlier phrase "mutual types" did not approve recursion.
- A new function-value type, standalone closure inference, const closures or foreign callbacks.
- Universal tuple/unit values, reflection, `typeof`, type-returning functions or type-level programming.
- Moth-native MON schema extraction/runtime codec/assets, a formatter/LSP or unrelated region changes.
- Equality for maps or collections other than `String`, user operators, custom-type map keys, full Wasm/Channels execution or memory-strategy redesign.

Preserve unrelated capabilities already delivered at activation. Section 16.3 records the callback interface that remains for closure delivery.

## 11. Representation and implementation ownership

### 11.1 Canonical semantic model

Replace source struct/choice families with `TypeDefinition::Custom(CustomTypeDefinition)`, owning the existing nominal ID/path, generic metadata, ordered common `FieldDefinition`s and ordered variants with names, payload fields and source context. Empty variants means field-only, and an empty payload means a bare variant. Variants have no `TypeId`, and constness is not a type flag.

Replace registration/completion/query APIs at their existing owner. `fields_for` exposes only common fields and `variants_for` returns an empty slice for a field-only Custom Type. Preserve early identity registration followed by strict member completion. An unresolved shell is not an empty completed type.

Consolidate `generic_instance_fields_for`/`generic_instance_variants_for` into one substituted-member owner. Reuse `populate_generic_instance_substitutions` and `refresh_generic_instance_substitutions_for_nominal` to refresh early instances without changing canonical identity. Complete required views before immutable generated forks inherit them. Extend existing substitution/generic-use visitors for hidden descendants, keeping enclosing identity arguments distinct from actual member/default dependence.

### 11.2 Identity and publication

Use existing semantic/canonical origin owners. Declaration-owned hidden origins combine the owning nominal origin and semantic member route, distinguishing common and variant payload membership. Concrete enclosing arguments qualify that origin. Literal origins belong only to const-context static sites and their owning concrete context, rooted in the owning constant's stable origin when exported. A runtime literal receives an existing origin and never registers a new one.

Origins never derive from field shape, source offsets, display names, export aliases, thread order or donor-local IDs. Preserve existing same-module file-move and re-export identity rules.

Extend the existing public closure work queue and `builder/import_projection/nominal.rs` two-pass import: collect origins, register shells, complete members, reconstruct typed defaults and install only real source bindings. Reachable hidden definitions acquire consumer-local handles without a separate loader, registry or synthetic import name. `PublicFieldTypeSlot` already carries defaults and should serve common/payload fields alike.

### 11.3 Defaults and constructors

`FieldDefinition` owns semantic types, while AST declarations own phase-local defaults. Keep `ConstructorField` and `ParameterExpectation` as views for their different consumers. Reuse `ParameterDefault::{Authored,Folded}` where early-scaffold/strict-completion ordering still requires both. Public values own completed data, never AST handles.

Resolve constructor eligibility from the nominal declaration/import binding before querying its `TypeId`. Transparent aliases share a type but remain ineligible as constructors/qualifiers. Contextual variants use the already established receiver.

Immediate and retained constructors consume one common-plus-selected-payload view, parser-owned slots and authored evaluation ordinals through `resolve_call_arguments`. Reuse `generic_nominal_inference` and `generic_nominal_retention`. Preserve the meaningful distinction between a concrete target and an unresolved generic target without parallel struct/choice finishers or a third anonymous inference path.

Default dependencies come from retained shells through existing header ordering/constant-required-range owners. Strict completion derives inline defaults using the delivered graph owner. Reuse atomic `ConstValueStore::stage_values` or its integrated successor for multi-root publication. Memoisation is scoped to one graph application, not a persistent registry of default instances.

### 11.4 Members, patterns and places

AST resolves ordinary common-field access and pattern-selected fields to the same declaration-owned member selectors. A capture descriptor adds exact type, local binding, requested access and field/binding spans. Patterns add the type/tag test and selected-subject validity dependencies. HIR consumes completed nominal types and selectors rather than recovering members from source paths or display names.

Extend `HirProjection` and its walkers/remappers/validators for payload and option interiors. Use ordinary place loads and `HirWriteTarget::DefineLocal` for aliases, with once-only subject materialisation. Authored mutable eligibility belongs to AST. A compiler temporary's `HirLocal.mutable` does not grant source authority.

Use the existing ordered guard CFG to establish readonly views and activate mutable bindings on success. Delete displaced capture-expression substitution/rewrite paths. Keep direct dispatch where no capture-phase work is needed. Borrow/lifetime analyses consume HIR through their existing side tables, and const execution consumes the same selection contract through its storage owner.

### 11.5 Current source owner map

Paths below are relative to `src/compiler_frontend/` unless prefixed otherwise. Follow the integrated owner after merges rather than restoring an old API.

| Area | Current owners and required reuse/deletion |
| --- | --- |
| Header classification | The syntax coordinator owns `headers/{top_level_classifier,header_dispatch,file_parser,dependency_clause_syntax,trait_headers}.rs` and `symbols/identifier_policy.rs`, including multiline dependency continuation and structural classification before hard casing. CT consumes the retained category. |
| Retained declarations | The syntax coordinator owns `declaration_syntax/{struct,choice,record_body,signature_members,declaration_shell}.rs`. It consolidates struct/choice shells into `custom_type.rs` and deletes forwarding-only layers while reusing shared signature/member leaves. CT consumes common/payload members, nested shells, callback heads and default ranges without reparsing. |
| Default dependencies | `headers/{qualified_references,ordering_hints,constant_dependencies}.rs`. Extend `push_const_required_expression_ranges` and existing dependency classifiers over retained nested/all-variant members. |
| Definitions and completion | `datatypes/{definitions,environment,mod}.rs`, `ast/module_ast/environment/{builder,type_resolution,constant_resolution,declaration_semantics}.rs`, `ast/type_resolution/{struct_fields,choice_variants,recursive_types,generic_parameters}.rs`. Consolidate shape/member completion and resolved recursion checks. |
| Constructor eligibility | `ast/module_ast/scope_context/lookup.rs`, `ast/expressions/parse_expression_identifiers.rs`, `headers/binding_environment/{builder,source_dependencies}.rs`. Preserve nominal declaration versus transparent alias binding. |
| Constructor completion | `ast/expressions/{constructor_views,call_arguments,call_validation,struct_instance,choice_constructor,anonymous_const_record,generic_nominal_inference,generic_nominal_retention}.rs`, `ast/numeric_construction.rs`. Replace immediate and deferred family branches together. |
| Public identity/value transport | `{semantic_identity,canonical_type_identity,folded_value}.rs`, `public_interface/{model,type_projection,interface_closure}.rs`, `ast/module_ast/environment/builder/import_projection/{nominal,values}.rs`. Extend existing origin interning, closure, staged import and fingerprints. |
| Const values | `ast/const_values/store.rs`, `ast/const_values/const_execution/{storage,matching,values,execute,budget}.rs`. Reuse graph staging, selection generations and frame execution. |
| HIR nominal views | `hir/{module,structs,hir_builder,hir_side_table}.rs`, `hir/hir_statement/declarations.rs`, `hir/hir_expression/{types,places}.rs` and `hir/validation/`. Replace split struct/choice registration with one derived view keyed by completed module-local `TypeId`. Remove generic-key re-interning and path/name member scans. Keep source names in diagnostic side data. |
| Pattern resolution/hosts | `ast/statements/match_patterns/{types,choice,option}.rs`, `ast/statements/{match_headers,match_exhaustiveness,if_headers,loop_headers,loops}.rs`, `ast/templates/template_head_parser/control_flow_suffix.rs`, `ast/templates/template_control_flow/types.rs`. One resolver, host-specific admission/effects. |
| Places, guards and replacement | `ast/{place_access,statements/body_symbol}.rs`, `hir/{places,statements,expression_store}.rs`, `hir/hir_expression/places.rs`, `hir/hir_statement/{match_captures,control_flow,loop_lowering}.rs`. Reuse normal alias definitions, assignment and CFG. Remove RValue captures and guard substitution. |
| Production borrow facts | `analysis/borrow_checker/{metadata,return_alias}.rs`, `analysis/borrow_checker/transfer/{access,access/conflicts}.rs` and the integrated problem/projection owner. Verify production wiring rather than assuming test/feature-gated `problem/places.rs` is active. |
| JS representation | `src/backends/js/{js_expr,js_statement}.rs`, `src/backends/js/runtime/{choices,places,aliasing,cloning}.rs`. One encoding across construction, projection, tag tests, equality and graph copy. Preserve option/Error/ABI carriers. |
| Target checks | `src/backends/backend_feature_validation.rs`. Preserve exact reachable capability rejection. |
| MON | `crates/moth-mon/src/{model,schema,reader,writer,budget}.rs`. Reuse `PreparedFields::find`, private `validate_and_complete_value`/`complete_record` and `clone_default`. Delete the payload-only `allow_defaults` switch. |
| Existing source consumers | The syntax coordinator owns `ast/templates/styles/{code,moth_scanner,language_profiles}.rs`, `src/projects/html_project/external_js/parser/signature_parser.rs`, annotated-WAT consumers and the executable corpus. CT supplies semantic cases and completed contract checks. |

Rename modules only when responsibility changes. Technical MON data records and physical Rust structs are not obsolete source type families.

## 12. Implementation phases

Each task must leave its producer/consumer handoff testable. Phases 2-5 include the necessary HIR, JS and target consumers with each semantic change. Phase 6 qualifies their integration rather than postponing runtime implementation. Section 14 assigns primary evidence owners.

### Phase 0: Publish the accepted contract and prepare the branch

**Complete, documentation only.** Permanent Custom Type references, naming, routing, grammar, closure handoff and work queue are reconciled. Duplicate anonymous-record and repeated option-loop plans were retired with obligations retained in section 13.3. Executable docs scaffolding stays in current compiler syntax until cutover. No compiler capability is marked delivered by this preparation.

### Phase 1: Activate against the integrated foundations

**Owners:** Current source/test owners in section 11 and local `tmp/` notes.
**Handoff:** Delivered prerequisites and the primary-development tree become a verified baseline, deletion map and contract-to-case mapping.

#### Task 1A: Verify the prerequisites

- [x] Record revision, clean/dirty worktree state, pinned toolchain, active target/production-checker support and pre-existing failures locally. Reload routed authorities and refresh the owner map.
- [x] Run the separate freeze, public graph, import, runtime materialisation and production provenance witnesses from section 1.1, plus profile parity. Include retained-child calls/joins and grouped results.
- [x] Verify required selection/projection facts can be represented without implementing new pattern syntax or reviving an obsolete checker prototype. Record any still-pending lifetime/physical-memory handoff accurately.
- [x] For a missing capability, retain a blocking executable witness with its existing foundation owner. Keep dependent delivery gated while continuing independent analysis/docs.

#### Task 1B: Inventory semantic owners and join the source inventory

- [x] Use `rg`, the manifest and `tests --list` to map displaced semantic/public/backend paths. Join the coordinator's single parser/corpus inventory and record each semantic replacement or deletion.
- [x] Map CT-01 through CT-13 to actual case IDs, module filters, diagnostic assertions and targets before adding tests. Preserve each migrated negative's original purpose and all seven syntax bug controls.
- [x] Supply Custom Type obligations to the coordinator's semantic-intent ledger for packages, generated source, fixtures, docs and tooling. Reuse its activation inventory rather than starting a second corpus migration.
- [x] Capture equivalent bounded workloads for shared common fields, nested defaults, repeated-child graphs, import fanout and guarded matches. Keep raw measurements local.

**Exit:** Every prerequisite has evidence and every displaced owner has a consumer/deletion/test assignment.

### Phase 2: Consolidate the nominal representation

**Owners:** `datatypes/`, nominal completion, declaration semantics, semantic display/receiver consumers and their local tests.
**Handoff:** Existing field-only and variant-only source uses one shape and substituted-member model. New hidden syntax registration belongs to Task 3B.

#### Task 2A: Replace the type families

- [x] Introduce the section 11.1 definition and migrate current callers. Delete `StructTypeDefinition`, `ChoiceTypeDefinition`, separate receiver/type categories and obsolete queries with their consumers. Remove the type-level `const_record` flag and `TypeEnvironment::is_const_record` across compatibility, display and nominal registration. Preserve actual evaluation-time facts with the const owner. Derive field count/tag presence from owned members.
- [x] Preserve early nominal registration and strict completion. Update display snapshots, field lookup, equality eligibility and semantic visitors without widening common expression/token/diagnostic records.
- [x] Consolidate declared-recursion rejection in `ast/type_resolution/recursive_types.rs`, traversing common fields, payloads and hidden descendants with bounded visited work. Preserve the existing acceptance boundary. Keep declaration/alias cycles in Stage 3 and remove the choice syntax-only self-reference check once equivalent diagnostics are covered.
- [x] Test identity and member lookup for field-only, variant-only and mixed shapes. Land independently only if existing source exercises a coherent replacement, otherwise keep it coupled to the cutover.

#### Task 2B: Consolidate generic member completion

- [x] Replace split generic field/variant caches with one substituted-member view and the existing refresh boundary.
- [x] Consolidate `updating_choice_variants_refreshes_generic_instance_variant_cache` and `updating_struct_fields_refreshes_cached_substituted_generic_instance_views` into one mixed-shape refresh control. Assert stable canonical instance identity and completed members.
- [x] Retain generated-fork tests as separate immutable-prefix lifetime controls. Complete members before exposing inherited views. Add hidden descendant coverage with Task 3B's first real producer, not unused registries here.

**Exit:** One current nominal/query/cache owner supports existing shapes, with a verified completion boundary.

### Phase 3: Consume declarations and complete construction/defaults

**Owners:** Default-dependency consumers, `ast/type_resolution/custom_type_fields.rs`, `ast/expressions/{custom_type_constructor,anonymous_custom_type}.rs` and existing argument/numeric owners. The syntax coordinator supplies retained shells. Use those module names only if they name the resulting responsibility.
**Handoff:** Retained final syntax produces completed local named/anonymous constructions, typed defaults and ordinary executable HIR.

#### Task 3A: Consume the coordinated declaration handoff

- [x] Consume the coordinator's one common-field/variant shell, recursive inline declarations and head-only callback syntax. Retain authored member routes, exact spans and type/capacity/default ranges for completion. Add no CT parser, header classifier or callable grammar path.
- [x] Agree CT-01's shell/classifier witnesses with that owner, including declarations after multiline dependencies, nested callback delimiters, structural naming and invalid field/variant forms. Reuse those tests as the producer contract.
- [x] Extend existing dependency consumers through every retained anonymous descendant and variant using `push_const_required_expression_ranges`, qualified/content ordering and the ordinary constant-dependency classifier. Include declaration-owned ordinary defaults inside callback heads. Preserve provider-versus-local edges and constructor-shell readiness versus strict default completion.
- [x] Replace semantic consumers of the displaced struct/choice shells together. Require the coordinator's deletion of old parser/forwarding paths at integration. Add no AST retry walk or second dependency graph.

#### Task 3B: Complete named and contextual construction

- [x] Resolve eligible declaration/import bindings before type shape. Preserve nominal alias rejections and constructor import aliases. Enforce section 5.1, resolving contextual variants only from an established receiver.
- [x] Replace immediate struct/choice finishers and `DeferredStructCall`/`DeferredChoiceCall` with the unified target/view. Adapt `DeferredCall`, `GenericNominalConstructor` and `GenericNominalTemplate` through shared nominal inference/retention. Keep concrete and unresolved-generic state distinct where needed. Reuse parser slots, `resolve_call_arguments` and authored ordinals without reparsing/rerouting. Use `expectations_from_constructor_fields_with_substitution` instead of cloning another substituted field list.
- [x] Register declaration-owned hidden origins from retained member routes with this first consumer. Implement named-entry literals through the existing argument parser. Reuse an expected hidden type. Register a new static-site type only in a const context after exact field/numeric completion. Keep source evaluation context separate from foldability and reject unreceived runtime literals without inventing identities. Land Task 4A's marker removal with this producer wherever shared literal completion requires it, without a temporary const-flavoured type or parallel literal path.
- [x] Extend existing substitution and generic-use visitors for hidden descendants. Count actual recursive member use separately from enclosing identity arguments. Refresh specialised hidden views at the same completion boundary.
- [x] Propagate established hidden receivers through supported receiving sites and every nested runtime anonymous literal, including nonempty children and branches. Diagnose the exact missing receiver before new hidden-type registration. Preserve contextual construction, named/inline empty declarations and const-owned identities/materialisation. Reject independent same-shaped values and branch-order inference. Exercise duplicate/missing-field and nominal-origin diagnostics with valid receivers so the new admission check does not mask those controls.
- [x] Replace `resolve_or_register_generic_struct`/`resolve_or_register_generic_choice` and their split maps with one HIR nominal registration/query consuming the completed `TypeId` and member view. Delete `GenericInstantiationKey` reconstruction and re-interning at this boundary. Retain only lowering IDs/selectors required by consumers, without choosing physical layout. Ordinary common-field projection consumes the AST selector, replacing `resolve_field_id_for_type_or_error`'s path/name scan.
- [x] Deliver construction/projection HIR and JS with the producer, including collision-free discriminant encoding. Extend CT-04/06 with two instances of one generic declaration whose hidden children have different exact types. Validate resolved member/type agreement and preserve numeric completion. Tasks 4B/4C qualify these reads/writes through new hidden public transport. No anonymous-only runtime path remains.
- [x] Extend existing HIR validation coverage so repeated uses of one completed `TypeId` share its derived nominal view, distinct types stay distinct and selectors survive remapping. Assert those relationships rather than exact IDs or table shape. CT-07 later pairs dot and named-capture access to the same common field.

#### Task 3C: Derive and publish declaration defaults

- [x] Generalise strict default completion across common fields and every payload. Validate unused/default-only dependencies, preserve supported forward constants and constructor-before-declaration scaffolding, and reject runtime field/parameter-dependent defaults.
- [x] Derive inline field-only defaults children-before-parent, preserving section 5 requiredness and generic-dependence rules. Callback slots remain required even when their ordinary invocation parameters have defaults. Store ordinary typed defaults and nested omission paths.
- [x] Compose each default application through bounded graph staging with correct independent scopes/internal sharing. Preserve already committed roots when later work fails.
- [x] Extend CT-03 with nested/inactive/imported dependency cases. Retain `struct_default_forward_constant_reference_success` and `struct_default_pending_constructor_success` as ordering controls. Run local construction/identity cases and relevant generic refresh tests.

**Exit:** Final local syntax reaches ordinary completed values with once-only arguments and no runtime default search. Phase 4 completes constant/public transport and removes remaining legacy constant-only restrictions.

### Phase 4: Complete const/runtime and public generic handoffs

**Owners:** Canonical identity/folded values, public interfaces, `builder/import_projection/`, const graph and AST-to-HIR consumers and generated generic materialisation.
**Handoff:** Completed shapes/defaults become owned public graphs, consumer-local nominal closure and executable specialised values.

#### Task 4A: Replace the const-record type split

- [x] Remove `AnonymousConstRecordMarker`, marker-based `ConstRecordState` and whole-record runtime restrictions through Task 3B's shared literal producer. Task 2A owns deletion of the type-level const flag. Keep meaningful evaluation-time classification with the const owner and use ordinary nominal/content eligibility, preserving resource, opaque, callback and const-map limits.
- [x] Freeze common fields and active payload through the delivered graph owner. Materialise a fresh graph per receiving occurrence with actual sharing/provenance, preserving multi-root sharing and distinct equal allocations. New allocations take ordinary runtime receiving permissions rather than interpreter permissions. Existing readonly runtime referents retain their access, and runtime aliases do not rematerialise.
- [x] Extend existing staging/freeze tests and CT-05 with readonly child permissions, independent occurrences and bounded repeated-child graphs. Confirm no interpreter state crosses into HIR.

#### Task 4B: Publish and reconstruct one public surface

- [x] Replace `PublicStructSemantics`/`PublicChoiceSemantics` and their dependency branches with one surface. Extend the existing closure queue and `PublicFieldTypeSlot` default traversal across all common/payload fields, including inactive variants.
- [x] Reuse two-pass nominal import and canonical-origin interning for hidden definitions. Complete required shells/members before rebuilding typed defaults. Re-exports retain original origins, and hidden definitions acquire no synthetic source bindings.
- [x] Apply section 4.5 rather than blanket anonymous escape rejection. Preserve private named-type/project-policy checks. Validate identities, selectors, graph references and exact types before atomically publishing reconstructed roots/defaults.
- [x] Distinguish consumer work/depth/memory exhaustion from malformed trusted contracts. The former uses the ordinary source/default/use-site const diagnostic. The latter uses the existing infrastructure lane. Replace any blanket import diagnostic-to-infrastructure adapter inherited from tree-only transport.
- [x] Update existing semantic fingerprints and supported rebuild controls for member order, defaults, hidden origins and methods. Verify CT-03/04/05 across named-parent transport and two constant import/re-export routes after producer-local state is released.
- [x] Before the coordinated source cutover closes, verify whole exported nominal constant values through direct import and re-export. Preserve nominal identity, shared versus distinct equal children, independent materialisations, retained readonly access and atomic failure. These controls establish the nominal folded-value transport that the activation witnesses intentionally do not claim.

#### Task 4C: Qualify generic materialisation and methods

- [x] Tasks 3B/3C deliver contextual hidden completion, const-site typing and concrete default rebinding. Exercise that same inference/substitution path through generated and imported generic consumers, refreshing descendants before immutable generated/public closure consumption. Add no second generic completion path.
- [x] Pair a valid concrete hidden default inside a genuinely used generic declaration with an unused-parameter rejection where only hidden-origin identity mentions the parameter. Exercise immediate and retained numeric constructor inference.
- [x] Verify same-file/aligned-generic methods, field-name collision rejection and explicit conformance, including materialised named constants.
- [x] Run CT-04/05/06 and profile parity. No pending numeric state, donor-local identity or interpreter handle may escape.

**Exit:** One const/runtime/public model preserves hidden origins and completed graphs across local, imported and generic consumers.

**Member checkpoint.** The declaration, construction, publication and materialisation join passed 1,854 focused Rust tests, 406 focused project outcomes, 90 hashmap outcomes and 16 isolated release outcomes. The wider migration replay covered 1,169 cases; the three failing controls (body-local map eligibility, copied results and Wasm projected writes) passed in the focused rerun. The mixed `Editor` witness supplies the cyclic slot while omitting an independent sibling; direct, local and callable cycles still fail. `just clippy` and the release docs build passed. Five small check workloads showed no median increase against the prerequisite sample; this is a smoke comparison, not throughput evidence. Pattern and phase-exit qualification remain open.

### Phase 5: Deliver patterns, mutable places and value operations

**Owners:** Pattern/host/HIR/production-borrow/receiver owners in section 11, const matching/storage/frames and ordinary JS alias/copy/equality lowering.
**Handoff:** Resolved selectors become real capture places, correct guarded control flow and nominal value operations.

#### Task 5A: Resolve patterns and coverage

- [ ] Replace positional/all-fields captures with named common/selected-payload lookup, access and rename descriptors. Add common-only patterns and mutable option-inner captures to the same vocabulary.
- [ ] In `match_headers.rs` and the existing capture-scope builders, resolve each guard with readonly capture access, including retained numeric guard completion. Expose requested access only to the successful body while preserving binding identities. Do not defer this source-access check to HIR.
- [ ] Preserve actual-type qualification, literal/relational patterns and option coverage. Remove blanket guarded-match fallback requirements, counting only unguarded coverage.
- [ ] Keep single-predicate value completeness and ordered subjectless fallback requirements separate from exhaustive subject matches. Run CT-07/08 resolver/diagnostic controls, including selective order, shadowing and common-only coverage.

#### Task 5B: Lower actual capture places and two-phase guards

Declared-region delivery consumes the existing arm boundaries established here. A lexical capture or guard scope does not itself enter a declared region. With `$region` on a statement match, only the selected body enters its own declared region after pattern and guard work. Captured places retain their ownership and required backing lifetimes. Region metadata, activation and cleanup stay with the memory owner, without synthetic wrapper scopes or another pass here.

- [ ] Extend Task 3B's resolved member projections and all walkers/remappers/validators/consumers for selected payload and option interiors. Use once-only `lower_expression_to_place` and normal place-valued local definitions. Delete payload/option `VariantPayloadGet` RValue capture assignments. Check authored mutable eligibility in AST before compiler temporaries exist.
- [ ] Reuse `lower_match_statement_with_cfg_guards`/`lower_cfg_match_guard` for readonly capture views and success-edge mutable definitions. Preserve error edges and failed-lowering scope restoration. Delete `substitute_match_guard_captures`, `substitute_local_expressions` and the option-specific substitution lane when displaced.
- [ ] Extend the integrated production projection/provenance model and enabled solver inputs. Protect subject/tag/selected projections while permitting proved disjoint common-field mutation. Preserve shared-child overlap, last-use, joins, forwarding and retained loans.
- [ ] Extend `select_match_arm`, `pattern_matches` and `bind_capture` in const execution using narrow pre-guard selection witnesses. Validate both result edges with existing direct/structural generations, including captured values/referents. Exclude unrelated sibling contents and never refresh stale captures. Apply that selection boundary to later arms too, replacing broad `transparent_live_value` scrutinee validation where a permitted false-guard sibling write would otherwise invalidate the next match.
- [ ] Run executable JS/production-borrow CT-08 pairs and a successful required-const folded result. Test false-guard invalidation and a permitted sibling write followed by a later successful arm in existing storage/matching tests where no equivalent const-eligible source effect exists. Add no mutable const parameters to manufacture a witness.

#### Task 5C: Reuse patterns in hosts and receiver replacement

- [ ] Route statement/value predicates, full matches, ordered subjectless predicate arms and conditional template heads through shared resolution/capture lowering. Preserve each host's admission, authored evaluation order and effects. Keep TIR local and preserve the distinction between ordered predicates and fair channel-readiness selection. Route `when` offers through the statement mode in section 3.6.
- [ ] Consume the coordinator's retained external repeated-predicate header. Its depth-aware classification distinguishes `is` pattern captures from collection suffixes and retains nested expressions. The control's own body brace ends the header, while a closure nested inside a call keeps its own delimiters. Keep `loop { ... }` / `loop true { ... }` equivalence, range/collection syntax and bracket-loop restrictions with that shared grammar/control owner.
- [ ] Reuse `lower_while_with_body_emitter`, nearest-loop targets and normal return/error edges. Each success defines new bindings, not updates to prior aliases. Reuse prepared const frames for eligible const loops. Add no predicate-loop backend instruction, capture-retirement pass or separate evaluator.
- [ ] Route mutable `this` through existing assignment receiving/access validation and `HirWriteTarget::AssignPlace`. Reuse JS write-through and ordinary fallible RHS-before-write lowering, without a receiver-specific replacement/copy-back operation.
- [ ] Run CT-07/08/09 for exact producer counts, control edges, fresh captures, retained derived loans and successful/failed replacement. Pair legal last-use/disjoint cases with overlap rejections.

#### Task 5D: Extend equality and copy through the unified owner

- [ ] Extend `supports_runtime_equality` and existing copy eligibility over all common/variant fields. Preserve unsupported leaves, declared recursion and inactive-field eligibility.
- [ ] Lower exact-type comparison over tag/common/active payload with once-only operands. Replace JS authored-`tag` shape probing and generic `Object.keys` equality assumptions with the resolved representation contract.
- [ ] Retain the existing graph-copy memo while migrating metadata/key handling. Verify CT-10 with nested field-only and variant-bearing children, internal sharing and mutable-source separation. Callback-specific controls remain with closure delivery.

**Exit:** Captures access actual storage, guards and replacement preserve validity, hosts share resolution and value operations preserve nominal identity.

### Phase 6: Qualify MON, backends and the coordinated cutover

**Owners:** `crates/moth-mon/` model/schema/reader/writer/tests/docs, `src/compiler_tests/mon_syntax_parity/`, JS/target owners and Custom Type semantic fixtures.
**Handoff:** Completed semantics join the coordinator's source/data/tooling cutover with executable target evidence.

#### Task 6A: Unify MON receiving schemas

- [ ] Replace nominal struct/choice schema variants with one Custom Type receiver, optional qualifier, common fields and variants. Preserve data-record/root framing and value representation.
- [ ] Retain common fields once. Expose the selected merged view through `PreparedFields::find`/ordered fields. Delete `prepare_fields`' obsolete `allow_defaults` argument and payload-default rejection.
- [ ] Make reader routing, private `validate_and_complete_value`/`complete_record` and both encoders consume the view. Reuse `clone_default`, budgets and error paths while retaining parsed byte spans. Add no public completion API.
- [ ] Preserve `Schema::prepare` and the four codec operations: `decode_document`, `decode_document_bytes`, `encode_document` and `encode_value`. Test common/payload defaults, total-field parentheses, contextual anonymous variants, host-required fields, explicit none and duplicate variant/common-payload collisions through those paths.
- [ ] Migrate schema callers, `crates/moth-mon/src/lib.rs`, its README examples and the identical `moth::mon` re-export together. Preserve application-owned version fields, with one current API/grammar and no invented versioning framework.
- [ ] Run CT-12 and update the real-source parity observer. Replace delivered contextual/default gaps with positives, retaining intentional source/data differences and independent gaps.

#### Task 6B: Qualify backend semantics and capability checks

- [ ] Verify one JS encoding across construction, ordinary/payload projections, tag tests, alias writes, replacement, equality and clone. Remove any displaced mapping/shape-probing fallback. Preserve builtin Error, option and ABI result carriers.
- [ ] Exercise nested field-only/tagged children and authored `tag`/permitted special keys through equality/copy, alongside mutation and constant materialisation. Preserve the existing graph-copy memo and supplied memory/provenance handoff.
- [ ] Run CT-11 and affected executable cases on `html`. Reuse inputs with exact `html_wasm` outcomes for supported features or reachable capability diagnostics. Keep dead unsupported code from poisoning supported entries.

#### Task 6C: Qualify Custom Type fixtures in the shared cutover

- [ ] Supply section 14.4's replacements to the coordinator's corpus ledger. CT owns the construction, default, identity, pattern and access assertions. The coordinator owns syntax edits across executable source, foreign annotations and highlighting.
- [ ] Preserve manifest ownership, target expectations and bug intent. A negative twin must still reach its intended semantic stage. Retain unique unrelated controls when replacing obsolete restrictions.
- [ ] Reuse CT-01/13 producer/tooling evidence and run CT-12 plus the affected semantic families. Join the coordinator's integrated corpus, parity and documentation checks without a second migration sweep.

**Exit:** Source, codec, tooling and authored corpus agree, with no compatibility grammar or stale delimiter consumer.

### Phase 7: Qualify the integrated result and retire the plan

**Owners:** Touched code/tests, permanent docs, progress/index/audit metadata and roadmap.
**Handoff:** Integrated evidence closes accepted core behaviour with truthful remaining target/closure boundaries.

- [ ] Verify cross-module rebuilds after a default change, hidden child shape change and dependency used only by an inactive payload/default. Compare debug/release verdicts, identities and validated HIR.
- [ ] Repeat relevant activation workloads and inspect cumulative ownership/deletion changes. Investigate duplicated fields/parsing, stale caches or graph expansion.
- [ ] Complete coordinated audits and independently verify fixes. Run section 15 gates on the resulting tree, recording failures, targets and untested scope.
- [ ] Reconcile permanent references/progress with actual support and section 16.3's closure handoff. Apply index, stale audit and incidental bug rules where relevant.
- [ ] Perform section 17's final Slice review, then delete this plan and its roadmap entry in the implementation-completion commit.

**Completion:** Every accepted core rule has an owner and meaningful evidence, supported targets execute it and no parallel struct/choice/anonymous semantic path remains. Undelivered target/closure capabilities remain explicit.

## 13. Decision and supersession ledger

### 13.1 Interview decisions

The interview closed after 14 questions. These are accepted decisions, not questions for the implementing agent to reopen.

| Decision | Agreed answer | Contract and implementation owner |
| --- | --- | --- |
| Q1. Variant separator | One mandatory colon, including variant-only declarations | Section 3, coordinated shell owner and Task 3A |
| Q2. Inline anonymous identity | Nominal and declaration-owned, with contextual fresh literals and passage inside a named enclosing type | Section 4, Tasks 3B and 4B |
| Q3. Recursive omission | Derive inline field-only defaults down the tree. Named fields need explicit defaults. Generic-dependent defaults are excluded | Section 5, Task 3C |
| Q4. Whole mutable receiver replacement | Allow `~this = value` under ordinary write-through, borrow and commit rules | Section 6, Task 5C |
| Q5. Anonymous variants | Full inline Custom Type grammar, including variants and further anonymous children | Sections 3-5, coordinated shell owner and Tasks 3A/3B |
| Q6. Const/runtime anonymous unification | Preserve nominal identity and allow eligible whole runtime materialisation, including imported/exported constants | Section 8, Phase 4 |
| Q7. Mutable option captures | Shared capture/access machinery with ordinary option-inner validity | Section 7, Phase 5 |
| Q8. Anonymous branch receivers | Established receiver propagates. Unreceived runtime literals are rejected. Const branch identities do not unify by shape or source order | Section 4, Task 3B |
| Q9. Pattern hosts | Extend the shared single-pattern model to loops and template heads | Section 7, Task 5C |
| Q10. Callback captures | Borrow callable slots under existing closure constraints. Deliver with closures | Sections 7.7 and 16.3 |
| Q11. Guard mutation | Allow proved disjoint mutations. Captures are read-only until guard success and subject/tag validity is protected | Section 7.4, Task 5B |
| Q12. Nested generics | Inherit enclosing parameters and specialise hidden identity. Check nested fields against the enclosing applied type | Section 4.6, Tasks 3B and 4C |
| Q13. Default variant | Inline variant-bearing fields remain required. Revisit explicit syntax only if practical demand emerges | Section 5.6, Task 3C |
| Q14. Consolidated delivery | One phased Custom Types plan absorbs overlapping anonymous-record work, coordinates syntax and leaves closures separate | Sections 1 and 12 |

The earlier accepted decisions also remain binding: one common-field/variant type, selective named patterns, uniform field access, static whole-type equality/copy eligibility, explicit variant construction, same-file methods and nominal source identity.

### 13.2 Earlier proposals that no longer apply

| Earlier surface or restriction | Final replacement |
| --- | --- |
| Pipe-delimited structs and separately declared choices | `Name = (common_fields : variants)` |
| Braced Custom Type declarations | Parenthesised declarations with the mandatory variant colon |
| `::`, a leading pipe or a keyword marking variant declarations | Bare variant name or `Variant = (...)` after the colon |
| Pipe-delimited or parenthesised declared function parameters | Braced function/method heads and head-only trait/foreign signatures |
| Trait declarations without `=` | `TRAIT = {requirements}`, including empty marker traits |
| Pipe-delimited or parenthesised callback signatures, or `=` before a callback type | Head-only braced receiving signatures |
| Expression-only `\|names\| => expression` closures | Contextual `{names: statements}` with full ordinary bodies and explicit results |
| Colon/semicolon callable bodies or callable implementations without a head/body colon | Braced callable heads with a mandatory implementation colon |
| All-braced control heads such as `if {condition: ... }` or `loop {source: ... }` | External control headers followed by body braces, with no opening colon |
| Inclusive ranges written `to and` or `to &` | `through` for inclusive bounds, with exclusive `to` unchanged |
| Readiness inferred from cases inside bare `if { ... }` or proposed `if <>` | Subjectless `if` uses `when` for readiness and `case` for ordered predicates |
| Colon-prefixed plain scopes or named-region brace syntax | Plain `{ ... }` scopes and `$region name` on an eligible following statement |
| Positional, all-fields, declaration-order payload captures | Named selective pipe captures |
| Choice payloads are always immutable | Ordinary shared/mutable projection access |
| Any guarded variant match requires `else` | Coverage counts unguarded arms only |
| Direct assignment to mutable `this` is always rejected | Ordinary write-through whole-value replacement |
| Inferred nonempty runtime records or an empty-only receiver requirement | Every runtime anonymous literal node needs an established anonymous receiver, independently of foldability. Inline declarations, contextual construction, const-owned identities and their runtime materialisation remain valid |
| Uppercase ordinary constants or case-driven declaration classification | Structural classification followed by category casing, with `snake_case` for every ordinary constant |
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
| Runtime anonymous records: parsing and nesting | Task 3B reuses the shared named-entry parser and completed constructor handoff. Runtime literals need established receivers. Contextual nested literals, explicit named children and references to existing hidden children use ordinary Custom Type HIR. |
| Runtime anonymous records: identity and inference | Tasks 3B and 4B preserve declaration-owned and const-site identity, alias/copy identity and recursive allowed-boundary checks. Runtime literals receive an existing type rather than infer one. Task 3B resolves bounded numeric leaves before completing hidden types. CT-04 covers const-site distinctions, runtime receiver requirements and legal named-parent transport. |
| Runtime anonymous records: access and values | Tasks 3B, 5B and 5D preserve incoming child permissions, ordinary projection lookup, retained aliases, exact numeric identities and explicit graph-copy topology. CT-04, CT-05 and CT-10 cover those contracts without a second runtime representation. |
| Runtime anonymous records: targets and diagnostics | Task 6B uses ordinary supported aggregate lowering and exact reachable-target diagnostics, including unsupported Dec or aggregate representations. CT-04 and CT-11 retain nested duplicate-label locations, useful hidden-origin diagnostics and legal extracted ordinary leaves. |
| Repeated option capture: header and lowering | The syntax coordinator owns retained predicate headers. Task 5C consumes them for option-inner selection, ordinary loop CFG/error edges and nearest-loop targets. The subject runs once per attempt, `none` or a pattern mismatch exits and each body has fresh capture bindings. |
| Repeated option capture: controls | CT-09 covers initial absence, several present values then absence, fallthrough, `continue`, `break`, early return and propagated error. It also covers nested loop targets, nested `is`, malformed or non-option option captures, no implicit index and capture scope/access. |
| Repeated option capture: host boundary | Conditional template heads reuse the accepted single-pattern resolver. Bracket collection loops keep their own permitted headers and effects. This transfer does not add repeated optional producers to bracket loops or collection results to statement loops. |
| Channels integration | This plan delivers the ordinary repeated statement option loop. The Channels runtime owner supplies actual channel receive, suspension, exhaustion, endpoint release and invocation joins, then verifies stream draining with that delivered loop. |

All runtime anonymous admission follows section 4.3's recursive receiver rule, replacing inferred runtime records and the earlier empty-only restriction. The const-only marker split and blanket transitive hidden-type escape ban remain superseded. Ordinary capture access and section 7.6 replace immutable-only option captures and the prohibition on Custom Type predicate loops. Keep unrelated boundary, numeric, alias, copy and target controls.

The syntax coordinator owns the complete retained grammar, naming and whole-corpus cutover, with all seven assigned bug closures. This plan owns compound-type completion, defaults, nominal identity/publication, mutation, pattern places, repeated predicate execution and nominal MON schemas. Ordered subjectless predicate arms consume the same pattern owner. Both meet at one primary-branch public cutover behind the const graph and provenance gates. Closure runtime delivery remains later.

## 14. Acceptance and regression specification

### 14.1 Test ownership

Use one primary owner for each behaviour. Prefer extending or consolidating existing scenarios. The IDs below are the target family names for new or consolidated ownership, not a requirement to duplicate a current equivalent case.

User-visible scenarios belong in `tests/cases/<case_id>/input/` with `expect.toml` and an entry in `tests/cases/manifest.toml`. Local parser, identity, projection and diagnostic invariants stay beside their existing subsystem tests. Cross-module pipeline invariants belong in `src/compiler_tests/`.

Map families to actual case IDs, module filters and targets at activation. Select non-zero tests. Negative cases use existing `diagnostic_codes` and `diagnostic_assertions` for the intended code/reason and relevant source sites, not rendered-text snapshots or any arbitrary failure.

### 14.2 Required families

| ID | Primary behaviour and meaningful assertions | Negative or boundary controls | Task owners |
| --- | --- | --- | --- |
| CT-01 | Coordinator-owned shell tests distinguish `Marker = ()`, `marker = Marker()`, `empty_value #= ()`, zero-input callable heads/calls and nested braced callback heads. Declaration-context `name = ()` is a type shell before case validation. Check Unicode/uncased names, exact spans, colon depth and declarations after multiline dependencies | Wrong-case empty type names stay naming errors rather than runtime reinterpretation. Runtime empty value positions reach CT-04's receiving check. Retain missing/duplicate/empty variant sections, duplicate variants, variant defaults, variants before the colon, common members after it, `Variant = ()`, wrong-case fields/variants/constants, `field = 1`, `field ~Type`, typed literal entries and malformed callbacks | Coordinated grammar, 3A consumer |
| CT-02 | `custom_type_construction_order`: common fields precede payload slots, while supplied named arguments produce an exact authored-order trace and execute once. Check all completed values and every constructor-parenthesis shape | Missing required common/payload field, duplicate supply, common/payload name collision, unknown label, positional-after-named, excess args, `Type()` with variants, `Type::Variant` without variants and transparent alias constructor/qualifier misuse | 3B |
| CT-03 | `custom_type_nested_defaults`: verify the three Window constructions produce 1280x720, 1280x720 and 1920x720. Mutating one default application leaves another unchanged. Deliberate sharing inside one default survives | Missing deep width names the full path, optional without default remains required, named Size field remains required, inline single variant remains required, invalid unused default, generic-dependent empty/none default, nested/inactive default dependencies and bounded deep/shared graph failure | 3C derivation, 4B import |
| CT-04 | `custom_type_anonymous_identity`: contextual runtime construction, assignment and branch results preserve established identities, including recursively received empties. Const sites retain identity across materialisation, aliases and copies. Named parents cross functions/modules with projectable hidden children. Named/inline empty declarations remain valid | Unreceived runtime literals fail at each node whether empty, nonempty or wholly foldable. Ordinary bindings do not become const contexts. Separate const sites, declaration paths and concrete specialisations remain incompatible, runtime branch-only shape agreement supplies no receiver and unsupported standalone exposure/generic uses fail | 3B local, 4B public, 4C generic |
| CT-05 | `custom_type_constant_materialisation`: whole local/imported/re-exported constants preserve type identity. Separate runtime occurrences are independent, while repeated children within one occurrence share. Verify values and alias-sensitive borrow behaviour | Runtime-ineligible nested content names its path, readonly runtime inputs cannot gain authority, equal independent allocations do not merge, producer-local handles do not escape and graph expansion fails boundedly | 4A graphs, 4B import |
| CT-06 | `custom_type_generic_members`: nested payload receives `String` from the applied type, concrete defaults survive specialisation, early shell completion refreshes generic views, retained numeric constructors complete once, named methods and explicit conformance behave normally | Unused parameter even when carried in hidden identity, independent hidden child mismatch, generic-dependent defaults, per-variant generics/methods, imported extension method and any field/method name collision | 2B refresh, 3B/4C inference and methods |
| CT-07 | `custom_type_state_machine`: use common fields, two variants, bare tag tests, out-of-order/renamed captures, common-only destructuring, mutable payload writes and whole receiver replacement. Assert final state and preserved/defaulted fields | Unknown/repeated capture field, duplicate local name, shadowing, direct payload dot access, immutable capture write, mutable temporary capture, shared receiver replacement and a live capture invalidated by replacement | 5A resolution, 5B places, 5C replacement |
| CT-08 | `custom_type_guard_access`: subject call count is one, only matching guards run, false-guard effects persist, a later unguarded arm completes coverage and mutable captures activate only on success. Include a proved disjoint common-field mutation | Guard writes through a requested mutable capture, captured-field mutation, shared-child overlap through another route, subject/tag replacement during guard, missing unguarded coverage and invalid const generation witness at the guarded-selection boundary | 5A coverage, 5B guard/access |
| CT-09 | `custom_type_pattern_hosts`: option capture writes through, ordered subjectless arms share capture/guard semantics and skip later subjects after success, predicate loops stop on mismatch, continue reevaluates once, retained provenance outlives a binding and template heads produce expected text/no-output | Nested patterns, full template multiarm match, wrong option/custom capture interpretation, premature loan retirement, forbidden const/template effect and computed-subject mutable capture. Shared control tests require the ordered fallback and reject channel-offer arms in ordered predicates. Test `when` offers separately from ordered predicate cases | 5C with shared control owner |
| CT-10 | `custom_type_value_operations`: equality varies independently with tag, common field and active payload. Same-identity anonymous/empty values compare normally. Explicit copy preserves internal sharing and separates mutable source storage | Different nominal types, unsupported inactive field, equality on maps or collections other than `String` and recursive equality extension. Closure delivery later adds inactive callback/noncopyable whole-type controls | 5D |
| CT-11 | `custom_type_backend_layout`: execute common/payload writes, aliases, replacement and equality with an authored `tag` field and any permitted backend-sensitive key. Confirm exact result/order | Reachable unsupported Wasm aggregate/access has the precise target diagnostic, unreachable unsupported code does not poison a supported entry and builtin Error/option/value channels retain their established representation | 6B |
| CT-12 | Existing `mon_syntax_parity` and codec API tests decode, complete, encode and round-trip common-plus-payload defaults. Include anonymous variant schemas, received empty records, explicit none, bare-with-common fields, exact numerics and lexical names unrestricted by source category casing | Unknown/duplicate label, duplicate schema variant, common/payload collision, wrong qualifier, missing deep field, expression in literal data, default budget exhaustion, host `Field::required` remains required and a bare variant is not a document root | 6A |
| CT-13 | Coordinator-owned corpus/tooling controls cover braced methods, traits, const functions, foreign heads and callback signatures, snake_case constants and unchanged raw/template/embedded text. Rebuild changed docs routes. Closure execution remains separately gated | Old callable pipes/parentheses, Moth `=>` and displaced declaration/payload forms fail through current grammar diagnostics. Uppercase Moth constant aliases are removed, foreign ABI restrictions persist and unrelated negatives reach their original semantic stage | Coordinated corpus, 6C/Phase 7 verification |

Keep diagnostics near their owning source. A constructor omission points to the constructor and required declaration path. A duplicate label/capture points to the later supply and relates the earlier one. A nominal mismatch identifies both meaningful origins without exposing internal numeric IDs as the only explanation.

### 14.3 Cross-cutting assertions

- Use field-only, variant-only and mixed shapes. Cover bare variants with common fields and all-default payloads to distinguish total-field parentheses from payload arity.
- Preserve contextually typed anonymous nested construction, explicit named children, const materialisation, existing child references, duplicate inner labels and extracted leaves. Supply valid receivers to semantic negatives so the missing-receiver rule cannot mask their purpose. Cover every exact integer and binary-float width, Byte and scale-specific Dec through construction/projection/mutation without carrier-based retyping or new arithmetic.
- Pair runtime overlap rejections with valid disjoint/last-use cases. Verify replacement on success and failure, including earlier RHS effects that remain committed.
- Distinguish const static eligibility from executed generation failure. Preserve never-called/unselected checking policy. Exercise finite budgets through derivation, freeze, import and lowering, since a bounded store can still feed an exponential consumer.
- Reuse profile-parity evidence for exact types, public interfaces and validated HIR. Execute supported-target access/value tests. Parser acceptance, highlighting and rendered docs cannot prove runtime semantics.

### 14.4 Fixture migration and test reuse

Inspect existing cases before adding another primary owner. Preserve the intended semantic stage and update obsolete diagnostic reasons with the grammar change.

| Existing control | Required action |
| --- | --- |
| `choice_payload_match_too_few_captures_rejected`, `choice_payload_match_missing_payload_rejected` | Replace with selective/omitted capture success under CT-07 |
| `choice_payload_capture_reassignment_rejected` | Replace the immutable-payload rationale with eligible write-through success and immutable-place rejection |
| `choice_match_guard_without_else_failure`, `choice_payload_match_guard_requires_else` | Replace blanket fallback requirements with guarded plus later-unguarded coverage and genuinely incomplete rejection |
| `choice_equality_payload_unsupported_struct_rejected` | Replace the family restriction with eligible nested Custom Type equality and unsupported-leaf rejection |
| `choice_payload_field_default_rejected` | Replace with valid payload-default completion, keeping invalid-unused-default rejection |
| `choice_payload_mutable_field_rejected` | Keep rejection of `field ~Type`. Add positive mutable pattern access, removing only the obsolete immutable-payload rationale |
| `choice_variant_default_value_deferred`, `choice_default_decl_deferred` | Keep variant-level default syntax rejected through ordinary grammar diagnostics, without a stale deferred-feature reason |
| `alias_to_struct_is_annotation_only`, `alias_to_choice_is_annotation_only`, `choice_equality_aliased_constructor_success` | Preserve nominal alias rejections and the distinct positive imported-constructor alias control |
| `generic_constructed_numeric_retention_runtime`, `generic_constructed_numeric_partial_envelope_runtime`, `generic_constructed_numeric_direct_and_grouped_choice_subject_runtime` | Extend the relevant primary scenario with common/payload fields and a declared anonymous descendant, preserving once-only retained completion |

Reuse the coordinator's shell/classifier and tooling tests. Extend const store/staging/generation tests, `hir_match_lowering_tests`, JS runtime helper tests and MON schema/public API/parity tests. Replace old HIR RValue-shape assertions with meaningful alias/place invariants. Keep generated-fork tests distinct from cache-refresh coverage.

Retain unique unknown/duplicate/shadowing/qualifier/nested-pattern/named-assignment/equality-leaf/target negatives. Section 13.3's loop controls remain part of CT-09. Helper/string tests complement source execution rather than replacing it.

## 15. Validation and evidence

### 15.1 Focused iteration

Use the pinned toolchain and choose only affected owners. Established commands include:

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

The example case becomes runnable when mapped to its final manifest owner. Use the actual existing/new ID and precise AST/HIR/borrow/highlighter filters. Format changed Rust in the prescribed scope and run affected feature lanes. A zero-test filter proves nothing.

### 15.2 Documentation

Use the direct commands or their current recipe equivalents, not both:

~~~bash
cargo run --quiet -p moth-cli --bin moth -- check docs --terse
cargo run --quiet -p moth-cli --bin moth -- build docs --release
~~~

The release build closes a documentation-only branch checkpoint. Inspect changed source, routes, links, tables, examples and generated differences. Never edit `docs/_release/**` manually. Quoted programs are not compiled by rendering them.

### 15.3 Integration and merge readiness

Use `just validate` at important integrated boundaries. It already includes integration, so do not immediately rerun `ci-gate-integration` for the same tree. Use `just test-honesty-audit` for changed fixture ownership when the selected wider gate does not include it.

Use `just validate-full` for final merge preparation and every resulting tree landing on `main`. It includes the routine and honesty gates. Run affected executing feature lanes separately, since neither routine nor full validation implies that matrix ran. Repeat evidence only when a later change invalidates it or a required checkpoint needs it.

### 15.4 Performance and boundedness

Compare semantically equivalent activation workloads with identical toolchain/configuration. Measure only changed owners that need evidence. Verify common fields are stored once, owned syntax/numeric operands complete once, shared graphs remain bounded, defaults need no runtime requiredness search and later stages consume resolved selectors. Field-only construction must not allocate unused pattern/TIR/variant machinery.

Use `just bench-frontend-check`, `just bench-check` or `just bench-scaling` for the relevant risk and follow locked data-layout gates if touched. Keep raw profiles in `tmp/`. Record commands, selected test counts/targets, results, failures and untested scope. Source inspection is not an executed pass.

## 16. Review, stop conditions and closure handoff

### 16.1 Independent review and existing audit obligations

Review type/public identity, const graphs and capture/borrow handoffs independently. Trace a successful source case and its nearest rejection through producer and consumer.

Coordinated syntax phase closeouts retain all eight audits: Correctness, Diagnostics, Performance, Redundancy, Tests, Style, Comments and Documentation. This includes planning, corpus and final integration phases. Follow `docs/roadmap/audit-guide.md` and each kind's guide, scoped to changed owners. A documentation-only checkpoint cannot claim an integrated implementation phase audit.

The coordinator owns reservations/index updates. Auditors report, fixes land separately and independent verification closes findings. Use the existing bug queue/report lifecycle and retain valid evidence only while its tree/scope remains applicable. Resolve validated in-scope findings, record unrelated ones and select validation by actual risk rather than review frequency.

### 16.2 Stop and resolve at the owner

Stop the affected slice for an unavailable mandatory prerequisite or an unresolved conflict in observable language behaviour. A design that needs duplicate grammar/semantic owners, donor-local public IDs, upgraded child permissions, mutable RValue captures, blanket guard loans or unbounded graph expansion has missed the existing contract. Correct its owner/handoff before proceeding.

Resolve routine implementation choices from sections 2-11 without reopening accepted syntax. Compatibility shims, relaxed target checks and speculative APIs cannot substitute for a complete consumer.

### 16.3 Closure handoff

Before this plan retires, the separate closure work must have a clear permanent contract for:

- Head-only callback contracts in named and declaration-owned anonymous common/payload fields, using the coordinator's shared signature grammar.
- Contextual full ordinary bodies with zero, one or multiple success slots, an optional final typed error slot or whole Never. Returns and propagation leave that invocation, with fresh callable control targets and numeric inference. Arithmetic starts checked rather than inheriting formation-site fast mode.
- Finite nested callbacks and declaration-owned ordinary argument defaults. Literal binders cover every input. Invocation and forwarding use the receiving declaration's names/defaults, which public interfaces and fingerprints preserve separately from executable compatibility.
- Required callback slots, without default closure literals, const closures or standalone signature inference.
- Borrowed callable-slot pattern captures, call-bounded forwarding and mutable replacement only after successful guard activation.
- Existing owner retention, captured provenance, each result slot's possible borrowed sources, repeated invocation, no-suspend proof and invocation-owned failure attribution. Retained exclusive captures stay prohibited. Nested retention destinations resolve in the immediate containing signature. Retaining an outer callback grants no inner retention permission, and `into return` still names the enclosing receiving callable's single success owner.
- Whole-type noncopyability/equality ineligibility when any possible callback field requires it.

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
