# Trait fields and static composition

A game can define a new building component without adding a variant to an
engine package. The component supplies its own configuration and a method
to attach it to a live building. The compiler can check both before the game
starts. Only the running game can supply the building.

The [Mothagy gameplay proposal](https://github.com/nyejames/mothagy/blob/master/docs/gameplay-api.md#components)
motivates the examples. A builder receives ordinary typed definitions at
its entry destinations. A package supplies the contract inside a definition.
Registering `actors` never gives `components` any special meaning.

This is a post-migration design. The [trait reference](docs/traits/trait-declarations.mtf)
and [template reference](docs/templates/template-basics.mtf) govern the syntax
cutover. The examples below illustrate later work. The [progress matrix](docs/progress/@entry.moth)
records what runs.

## Field requirements

The first extension adds fields to static trait contracts. It needs no new
value type or dispatch mechanism.

```moth
POSITIONED = {
    position Position,
}

Unit = (position Position, speed F32)
Unit must POSITIONED

Entity = POSITIONED

move_to {
    entity ~Entity,
    destination Position,
:
    ~entity.position = destination
}
```

A trait may require fields, methods or both. Keep the comma-separated
declaration and one member namespace. A field requirement gives an exact
name and type. The implementing Custom Type declares the storage. Its field
can have a default. The requirement supplies no default, field, getter,
forwarding path or layout. An accessor method cannot satisfy it.

Check explicit same-file conformance against the whole nominal type. A
required field must be common to every variant. Even identical fields
repeated in separate payloads don't count. Resolve aliases normally and
compare canonical types. Matching labels or coercible numbers don't suffice.
An aligned generic constructor must satisfy its promise for every permitted
instance. Keep private type exposure checks and existing method contracts.

A generic body may use only members promised by its limit. Resolve a
required field to the concrete projection on specialisation. A shared
receiver gives shared access. Writable access follows ordinary place rules,
including restrictions on referenced children. There's no mutability marker
on a requirement. Reconsider one only if a real contract needs to expose a
read without permitting otherwise legal writes.

For example, reading one field may leave a disjoint sibling writable.
Two fields can still refer to the same child. A returned view keeps its
actual source alive and blocks overlapping replacement through its last
use. Preserve these facts across imported generic calls. See
[access and aliasing](developer-docs/memory-management/access-and-aliasing/access-and-aliasing.mtf).
The historical [Rust fields in traits proposal](https://github.com/nikomatsakis/fields-in-traits-rfc/blob/master/0000-fields-in-traits.md)
explores field mapping and borrowing. Moth's exact common-field rule
avoids a second mapping language.

## Composing implementations

The agreed direction is a language feature available to ordinary packages.
Defer implementation until the cost and safety checks below have concrete
answers. A builder can consume the result. It has no role in deciding what
conforms.

```moth
ACTOR_COMPONENT = {
    attach {This, component ~ActorComponent -> Error!},
}

components #[ACTOR_COMPONENT] = [:
    [SpacedGeneration(10, 20.0)]
    [Storage(100)]
    [Storage(500)]
]
```

Each configuration type implements the method and declares conformance
beside its definition. The annotation requires a constant. The brackets
describe an ordered composition. The capitalised name makes the contract
visible to readers. The compiler uses the resolved trait identity. It must
distinguish ordinary traits from builtin limits such as `ANY` and `NUMERIC`.

A field or parameter can establish the same receiver. The following
example assumes both types have declared explicit conformance.

```moth
Building = (
    name String,
    components [ACTOR_COMPONENT],
)

generator #= Building(
    "Generator",
    components = [:
        [SpacedGeneration(10, 20.0)]
        [Storage(100)]
    ],
)
```

No trait head syntax, implicit conversion method or independent generic
receiver parameter is needed. A mixed body without a receiver still fails ordinary
element inference.

1. Establish the receiver before checking siblings. Check each concrete
   contribution against the same explicit trait independently. Preserve
   nominal identity, type arguments, defaults, source spans and resources.
2. Apply ordinary template routing and static control rules. Validate
   inactive source. Evaluate selected inputs once in source and iteration
   order. A zero-trip loop adds nothing. An explicitly typed empty
   composition can use `[]`. A compatible homogeneous sequence contributes
   its members in order. Reject ambiguous grouping at the child.
3. Freeze the result within existing const budgets. Carry the configuration
   and evidence through helpers, stored values, wrappers, imports and
   re-exports. Never call `attach` while folding. A table keyed by the
   original expression loses the association when a value moves.
4. Preserve three occurrences and two concrete method targets for the
   first composition. Sharing an allocation or reusing code never deletes an
   occurrence. Keep the public shape independent of which application
   ultimately selects the value.

## Using the whole composition

A runtime caller can choose a previously compiled building and pass its
whole composition to ordinary Moth code, including code in another package. The first design fixes membership
and configuration at compile time.

```moth
attach_components {
    items [ACTOR_COMPONENT],
    owner ~ActorComponent,
    -> Error!
:
    loop items |item| {
        item.attach(~owner)!
    }
}
```

Check the body once against the declared requirements. A loop binding
gives shared access for that iteration. It doesn't introduce a storable
standalone trait value. Reading a required field follows its actual
provenance. The configuration stays immutable while the separate owner
can change. An escaping error stops later calls. Previous effects follow
ordinary Moth semantics.

Runtime selection of a closed set of implementations is the source model
(Model 3). For a known sequence the compiler may specialise the loop into
direct calls (Model 2). Preserve invocation count, order, control transfers,
failure sites, borrow legality and cleanup in both forms. Never make source
acceptance depend on optimisation, a particular builder or the set of types
a caller happens to supply.

## Before enabling runtime composition

- Prove a concrete package consumer and a second use outside gameplay,
  such as a server choosing compiled request handlers. Compare against an
  ordinary variant, a concrete helper returning a common descriptor and
  direct calls. An asset manifest that needs only data should work without
  executable links.
- Settle the usable member set. Shared reads and `attach` above are the
  baseline. A mutable receiver cannot write a frozen configuration.
  Two independent items don't prove equal concrete `This` types. Diagnose
  unsupported `This` arguments or results locally. Preserve the full
  existing contract in ordinary generic code.
- Prove access, result provenance, capture, retention and effect summaries
  for every possible target before accepting a call. Check indirect escapes
  through fields, callbacks and generic helpers. Keep required proofs valid
  even for a caller compiled before the final selection is known.
- Show how the compiler publishes checked concrete dependencies before
  entry assembly. Select only live uses, including behaviour reachable solely
  through selected data. Importing a package alone activates nothing. An
  application can add a component without editing an engine enumeration or
  adding a Rust export. No linker inference, runtime trait registry or
  source-visible tag is required.
- Compare typed storage per concrete type with ordered kind/index entries
  (the preferred first experiment) against inline variants. Measure
  compilation work, generated code, static bytes and invocation cost for
  empty, repeated and widely different payload sizes. Consider moving large
  payloads out of line only with evidence. Layout belongs to the validated
  memory plan. Preserve allocation identity and independent materialisation
  wherever observable.

Until these checks pass, retain the existing diagnostic boundaries.
[Standalone trait values](roadmap/standalone-trait-values.md) are a
separate research question. Neither static field requirements nor the
builder SDK needs them.
