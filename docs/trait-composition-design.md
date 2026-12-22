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

The [trait reference](docs/traits/trait-declarations.mtf) owns structural
matching of exact common fields and methods. Ordinary access rules apply
to the concrete projection. This proposal consumes that evidence. It adds
neither conformance declarations nor a separate field mechanism.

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

Each configuration type must satisfy the method structurally. The annotation
requires an ordered constant composition. Resolve the trait by identity.
A numeric limit or an unrestricted generic cannot supply this contract.

A field or parameter can establish the same receiver. Here both component
types satisfy the same method requirement.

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
   contribution against the same structural trait independently. Preserve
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
