# Template value slots and typed root destinations

This is the design contract for slots which take one value, whole arguments,
optional output and typed destinations at an entry or config root. The
[slot](docs/templates/template-slots.mtf) and
[project configuration](docs/project-structure/project-config.mtf)
references teach the forms. The
[progress matrix](docs/progress/@entry.moth) records target support.

## A slot receives values inside a construction

A template still produces a collection. Its inputs can be individual
values. The wrapper defines how many supplies a key accepts before any
caller fills it. Neither the first argument nor a later argument changes
that contract.

```moth
numbers #[I32] = [1, 2, 3:[from]]

a = [numbers, 4]           -- [1, 2, 3, 4]
b = [numbers, [4, 5, 6]]   -- [1, 2, 3, 4, 5, 6]
c = [numbers:[4][5][6]]    -- same as b
d = [numbers, 4, 5, 6]     -- same as b
e = [numbers, 4:[5]]       -- [1, 2, 3, 4, 5]

single_number #[I32] = [:[from number I32]]
one = [single_number:[in number, 1]]    -- [1]
also_one = [single_number:[in number:[1]]]
```

The last wrapper needs exactly one integer. Each of the following
applications fails for a different reason.

```moth
[single_number:]                                  -- missing number
[single_number:[in number:[1][2]]]                -- two children
[single_number:[in number, 1, 2]]                 -- two arguments to in
[single_number:[in number, [1]]]                  -- collection, expected I32
[single_number:[in number, 1][in number, 2]]      -- duplicate supply
```

An expression in a body child interpolates its result. The brackets in
`[in number:[1]]` surround one integer expression. The inner brackets in
`[in number, [1]]` construct a collection. Never unwrap a singleton
collection by inspecting its length.

## The declaration decides

| Declaration | Contract |
| --- | --- |
| `[from]`, `[from 1]`, `[from title]` | Collect content under the surrounding receiving type |
| `[from title = "Draft"]` | Collect content with an occurrence fallback |
| `[from number I32]`, `[from 1 String]`, `[from, U32]` | One named, positional or default value |
| `[from width U32 = 800]` | One value with a fallback |
| `[from title String?]` | One optional value, absent by default |
| `[from rows [String]]` | One complete list of texts |
| `[loop from rows [String] \|row\|:...]` | Collect texts and iterate them |
| `[if from title:...]` | Test whether the caller supplied the key |

A type on a direct read declares a value parameter. A loop's type describes
its collected source. A default alone never turns an existing content slot
into a value slot. Keep `String` identical to `[Char]`.

For a typed default slot, write a comma immediately after `from` to leave
the key empty. The comma belongs to the declaration. It requires a type
and cannot start a second head item. In `[from count]` the identifier is
always a key. In `[from, Count]` it is always a type. This works for
aliases, qualified types and names with no cased letters. Use the same
rule in a typed predicate. Keep the existing `loop from` grammar.

```moth
count #[U32] = [:[from, U32 = 0]]
zero = [count:]          -- [0]
four = [count, 4]        -- [4]

table #[I32] = [:[from rows [I32]]]
pair = [table:[in rows, [1, 2]]]
same_pair = [table:[in rows:[1][2]]]
```

Here `[in rows, 1]` fails because the argument is an integer. Two separate
`[in rows, [1]]` inserts fail because each supplies the entire parameter.

Each key has one mode and canonical receiving type throughout a wrapper.
Conflicting declarations are errors at the second use with the first labelled.
Repeat the type on each direct value read. Mixing `[from title]` and
`[from title String]` would declare both modes and fails in either order.
A bare presence test adds no competing contract. When it stands alone it keeps
its existing content contract. Collecting reads keep their existing
per-occurrence fallbacks. Value reads share one parameter and one default.
Allow a single default declaration for the key across repeated reads.
Check it once in its declaring scope, including when the caller supplies a
value. A non-optional value without a default is required even if its read
is guarded. An optional value without a default uses `none`. This convenience
is specific to slots. Leave function, field and MON defaults unchanged.

## Passing arguments

A known open wrapper followed by one or more arguments can omit the final
colon. `[numbers, 4]` and `[numbers, 4:]` apply the same wrapper. Keep
`[numbers:]` for zero arguments. A bare `[numbers]` cannot store an open
wrapper. An ordinary head with completed values, such as `[a, b]`, still
constructs a collection. Resolve a wrapper by its retained semantic role,
never by name, capitalisation or trying several parses. Preserve prefix
output, the single-wrapper rule and the colon for any body or control suffix.

Route loose arguments after the wrapper, then loose body contributions.
Fill positions in ascending order and then the default slot. A nested
construction occupies one position. Each named insert addresses only its
immediate receiver. A stored insert keeps that role through projection,
import and replay. No ambient lookup, forwarding to an ancestor or spread
directly on an argument.

An inline argument can use its receiver to type a literal. A stored
head-only insert must already have a complete operand type at its
definition. Apply ordinary literal defaults there. For example,
`n #= [in number, 1]` stores an `I32` operand. Reject an unconstrained
`none` or `[]` there and suggest a typed helper or an inline insert.
Replay the checked value without retyping its source at each use.

- `[in key, expression]` supplies exactly one whole argument. Only the
  key, comma and one expression may occur in this form. No implicit empty
  supply, extra argument, formatter or control suffix.
- `[in key:body]` supplies content. A colon keeps existing construction-head
  rules for mixed heads such as `[in rows, "a", "b":["c"]]`. A mixed head
  does not turn its ordinary head items into wrapper arguments.
- A collecting slot receiving `[T]` takes one `T` or the members of a
  compatible collection in order. Do this per argument and per direct
  child, across all inserts. For `[[I32]]`, one `[I32]` is a row. Never
  recursively flatten. An empty insert still supplies the key. Keep the
  [existing grouping rules](docs/templates/template-basics.mtf).
- A value slot checks one argument against its exact type with ordinary
  contextual literal typing and optional wrapping. A whole `String` argument
  must be text. A text body can format supported values. A whole `[T]`
  argument must be a compatible collection. Use a body to build one from
  individual elements.
- For a value receiving an ordered collection, one named body builds one
  completed collection under that receiver. `[in id:user_[n]]` supplies one
  text. `[in rows:[:A][:B]]` can supply one two-element list. An empty
  insert supplies the empty collection where legal. A second insert is a
  duplicate even if the first is empty. For a loose default value use one
  whole argument or group several pieces into one nested construction. Loose
  raw text builds a text value as a named body does, including an optional or
  fixed-size one. An interpolation beside it is a second supply.
- A scalar body must have exactly one expression child after discarding
  layout. Reject raw text, an empty
  body, a mixed head, several children or a structural producer with
  variable output count. Require a whole argument for a map or record,
  except that a body can forward one open read of the same type.
  No parsing text as a number or Boolean. `[in width:800]` is an error.
- Decide supplies statically per application after routing stored helpers.
  Reject a value fill controlled by an inner branch or loop that could
  omit or repeat the fill. Suggest passing an optional expression, moving
  the control inside a collection body or controlling the whole application.
  A wrapper applied once per iteration receives fresh arguments each time.

For an optional ordered value, a colon body constructs a present collection.
With a `String?` destination, `[in title:]` supplies empty text and
`[in title:[maybe_title]]` does too when `maybe_title` is absent. Use
`[in title, maybe_title]` to pass the option itself. An `if` or loop in the
insert's head chooses the content of its body, so the value is present even
when no content is chosen. For an optional scalar,
check the single expression child against the option type directly.

Resolve the parameter before composing its read into the surrounding body.
One `I32` contributes one integer to `[I32]` or formatted digits to text.
One `[I32]` can contribute a row to `[[I32]]` or its members to `[I32]`.
A read still needs a compatible output. No general conversion of custom
values to text and no standalone `from` expression outside a template.

## Optional output and conditions

```moth
button #String = [$html:<button[if from disabled is true: disabled]>[from]</button>]
save = [button:[in disabled, true]Save]
active = [button:[in disabled, false]Save]

link #String = [$html:<a href="[from 1 String]"[if from title String? is |text|: title="[text]"]>[from]</a>]
guide = [link, "/docs":[in title:Read the guide]Docs]
plain = [link, "/docs":[in title, none]Docs]
```

A bare `if from` tests routing. It takes no type or fallback.
A predicate following `from` inspects
the resolved value and can depend on runtime data. Use the existing
[option predicate](docs/errors/options.mtf) and template condition semantics.
The tests are `is true`, `is false`, `is none` and `is |name|`.
A lone `is true` or `is false` supplies enough evidence for a `Bool?` value
slot if no value declaration exists. An explicit Boolean contract wins
regardless of order. Reject a predicate on a collecting slot. An option
capture needs a known option type. Bind the present payload only in the
selected body with ordinary no-shadowing. Allow direct reads and template
conditions which test a captured `Bool` or compare the value with a constant.
Prepare any other computation before supplying the value. Do not introduce mutable slot
captures or an implicit truth test for text, numbers or collections.

| Caller, for an optional slot without a fallback | Bare presence | Present capture | Boolean test `is true` |
| --- | --- | --- | --- |
| Omitted | No | No | No |
| Explicit `none` | Yes | No | No |
| `false` | Yes | Yes | No |
| `true` | Yes | Yes | Yes |

An explicit `none` suppresses a fallback and counts as one supply. An
omitted value uses the declared default first. A default can therefore
satisfy a predicate without satisfying a bare presence test. A supplied
empty string is present. In the link example it emits ` title=""`.
A missing title or `none` omits the entire attribute. Place the leading
space inside the condition.

In a body, a direct optional slot read or interpolation contributes its
present payload once under normal body rules and emits nothing for
`none`. Suppress only the absent value, never adjacent literal text.
A receiving element that explicitly accepts the option keeps it as data.
For example, inserting an `I32?` into `[I32?]` preserves an absent element.
Into `[I32]` it contributes zero or one integer. Without an established
receiving type, retain the option as evidence for ordinary inference.
Preserve absence in ordinary collection heads, arguments, stored values
and root settings.
A bare `none` still needs an immediate optional type. Do not invent a
type from missing output.

Evaluate value arguments once in authored order and reuse them for repeated
reads, tests and captures. Validate a guard-only payload without evaluating it
as today. A predicate consumes a value. Its unselected body adds no effects.
Preserve mandatory checking, constant defaults and inactive-code diagnostics.

## Two kinds of root

The compiler receives a closed set of named destinations for the current
source role. Each declares a receiving type and whether it collects content
or takes one value. A direct named insert must fold. A root can receive
one scalar directly. It has no enclosing template result to construct.
Nested or aliased inserts never address a root.

### Project configuration

```moth
[in project_name:moth_docs]

$config
v #String = "0.1.0"

[in version, v]
[in package_libraries, ["packages", "vendor"]]
[in max_errors_per_module, none]
[in origin:/moth]
[in redirect_index_html, true]
[in html_title_postfix: | Moth]
```

The input key is `v`. Supplying `--input v=0.2.0` changes the published
`@project` version. An insert neither declares a command input nor introduces
a binding. A helper and a destination may share a spelling. A space just
after a text colon belongs to the value. In particular, use
`[in project_name:moth_docs]` without padding.

The compiler supplies the project schema. The command selects the active
builder and adds its settings before config compilation. Use one flat set
of bare keys within this file. Check collisions at builder registration,
including automatic output fields. Keep ordinary entry names independent.
A builder cannot override a compiler destination.

| `@project` field | Destination | Policy |
| --- | --- | --- |
| `name` | `project_name` | Fixed. Preserve directory fallback and identifier validation |
| `version`, `author`, `license` | `version`, `author`, `license` | Optional text. Preserve input permissions and exact package identity checks |
| `package_libraries` | `package_libraries` | One fixed-input list of texts. An explicit empty list disables lookup |
| `template_const_loop_iteration_limit`, `const_work_limit`, `const_memory_limit_mb` | Same field names | Fixed `I32`. Retain ranges and defaults |
| `max_errors_per_module`, `max_errors_per_project` | Same field names | Fixed `I32?`. Preserve explicit absence |
| Not published: active builder fields, including output roots | Their registered names | Preserve the registered types, required fields, defaults and domain checks |

Each setting takes one value. Apply existing schema defaults only on
omission. For example, omitting `max_errors_per_module` keeps five errors.
Supplying `none` disables that limit. Do not normalise omission to `none`
before applying the schema. Keep the existing public field names of
`@project`, including `name`. Preserve which fields are published and the
effect of explicit presence. Do not expose private helpers or input keys.

Keep the [bootstrap order](build-system-design.md#fixed-bootstrap-order).
An absent config still uses the existing validated defaults. Resolve
`$config` contracts separately with their existing precedence, types,
provenance and same-file ordering. Check fixed fields through every
derived value, including helpers and template controls. Preserve exact
external package clauses, package isolation and the stricter fixed,
explicit name and canonical version for an installed dependency. A dependency
inherits the invoking project's libraries and cannot set `package_libraries`.
Validate its builder settings separately without applying them to the caller.

Allow only direct named inserts in addition to the bounded helper,
input and dependency surface. Reject unnamed output, runtime fragments,
unregistered settings, imports that bind symbols and tracked file paths.
No config source graph, package type lookup, page output, HIR or general
script execution. The config service folds values and returns stable
facts. The build owner applies settings and checks paths and policy.

A constant record named `project` or named after the active builder's section
is an error at its declaration, including through an alias. The diagnostic
shows the matching inserts, so an old config cannot silently select defaults.
Its fields are never read as settings. Other helper records stay legal.

### Entry destinations

Preserve the existing HTML body, metadata, escaping, resource and
deduplication rules. Repeated document titles still compose. Keep the
individual boundaries for `head` and `stylesheets`. Accept a typed root
value only under a registered contract. For package-defined types, resolve
the exported nominal identity through normal provider preparation. A
same-shaped local record does not qualify. Keep imports explicit and
dormant entries inactive. Only selected entries owe required destinations.
Validate authored inserts even in dormant entries.

Preserve order and source evidence through folding and publication. A
single value has no synthetic singleton collection. A collecting receiver
retains per-insert and element boundaries. Entry-specific interpretation
belongs to the builder. The HTML body remains text and does not convert an
arbitrary collection into a page. Do not add runtime named roots, dynamic
dispatch, implicit dependencies in config or callbacks into the parser.

## Outside this design

- Computation on each item of a slot loop. The
  [roadmap](roadmap/roadmap.md#slot-loop-operations) records the evidence it needs.
- Public SDK registration of root destinations and reads of their values. The
  [typed builder SDK plan](roadmap/plans/typed-builder-sdk-plan.md) owns both.
- Stored inserts and open wrappers inside a const function.
