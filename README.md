<div align="center">
<img src="./docs/assets/moth-brown.png" width="12%"/>
<br>

# Moth

<p><em>
  A language for creating reliable software in elegant codebases
</em></p>

</div>

---

Moth is a statically typed, general-purpose programming language designed for WebAssembly and the browser.

Moth is all about:

- *Local reasoning*
- *Memory Safety*
- *Explicit and predictable behaviour*
- *Powerful language features from simple, consistent rules*


Data is shared by default, mutation and copying are explicit and the compiler handles lifetimes automatically.


<div align="center">

[Docs](https://nyejames.github.io/moth/docs/) |
[Quick-reference cheatsheet](./docs/docs/cheatsheet/moth-language-cheatsheet.mtf) |
[Getting started](#getting-started)

</div>

## Status

Moth can build HTML and JavaScript for the browser. The documentation site itself is built with Moth. 

> [!IMPORTANT]
> This project is in early Alpha.
> Wasm integration in the browser and through Lappet (Moth's native Wasm environment), the full memory model, closures and channels are still in development. 

> [!WARNING]
> Expect regular breaking changes until the first stable release.



## Sharing data and controlling mutation

Moth uses reference semantics by default. Assigning a value to another binding or passing it to a function shares the existing data. 

Moth *never* implicitly clones existing values.

A tilde `~` always means mutability. It marks mutable bindings and exclusive access to existing values.

> [!NOTE]
> Use the `copy` keyword to create independent data. 

```haskell
append_scores {
    scores ~[I32], extra [I32]
:
    loop extra |score| {
        ~scores.push(score)
    }
}

scores ~= [10, 20]
extra = [30, 40]
trial ~= copy scores
append_scores(~trial, extra)

-- scores: [10, 20]
-- trial:  [10, 20, 30, 40]
```

Just by looking at the call, you know `append_scores` may change `trial`, while it only has read access to `extra`.

<div align="center">

[Values and Bindings]([./docs/docs/cheatsheet/moth-language-cheatsheet.mtf](https://nyejames.github.io/moth/docs/bindings/)) |
[Language Basics]([https://nyejames.github.io/moth/docs/](https://nyejames.github.io/moth/docs/language-overview/))

</div>


## Automatic memory management

Moth has no explicit reference types, move operators or lifetime annotations. Its memory model combines borrow checking, last-use analysis and inferred lifetime regions for safe and deterministic memory management.

Moth chooses how each allocation is managed at compile time using hybrid strategies. Runtime tracking is eliminated where possible. 

The goal is automatic memory management without a tracing garbage collector in Wasm release builds.

> [!NOTE]
> JavaScript output uses its existing garbage collector while following the same language-level memory rules.

<div align="center">

[Memory and lifetimes](https://nyejames.github.io/moth/docs/memory/) | [Memory Mangaement Design Docs](https://nyejames.github.io/moth/developer-docs/memory-management/)

</div>

## From collections to a page

`String` is Moth's name for `[Char]`, a growable collection of Unicode
characters. 

In this example, we create a collection of Strings `[String]`, then turn it into
an HTML page. 

Square brackets build collections, and a colon opens a body that can compose values into a collection using powerful template semantics. Text follows the same rules.

```haskell
-- In @entry.moth
names #= ["Priya", "Rob"]
greetings #[String] = [loop names |name|:
    [:Welcome to Moth [name]!]
]

[$md:
    # Greetings

    [$html, loop greetings |greeting|:
        <p>[greeting]</p>
    ]
]
```

The first loop builds a list of greetings. The second inserts their text into HTML inside a Markdown document. `#` marks compile-time constants, so Moth can build this entire page at compile time. 

Templates aren't specific to HTML. They support loops, conditional content, reusable wrappers and named slots as part of ordinary typed collection construction.

Libraries can build their own declarative component APIs using these same rules, without extending the language or introducing another templating system.

<div align="center">
  
[Templates](https://nyejames.github.io/moth/docs/templates/) | [Markdown](https://nyejames.github.io/moth/docs/markdown/) | [Websites with Moth](https://nyejames.github.io/moth/docs/patterns/websites/) | [Moth Template Files](https://nyejames.github.io/moth/docs/moth-templates/)

</div>

## A small set of rules

Moth is all about readability through local reasoning and clear responsibilities for each piece of syntax. 

You can follow a binding without worrying about shadowing, see how data is shared and tell which values a function can mutate by reading the call.

Much of Moth's expressiveness comes from reusing a small set of language forms:

- **Templates**: compose typed collections, documents and reusable components using the same clean syntax. Built-in directives provide convenient ways to generate content such as Markdown without additional tooling or libraries.

- **Compile-time computation**: `#` constants and const functions let you compute values, construct data and generate entire documents at compile time using ordinary Moth code.

- **Predictable numbers**: fixed-width integers, binary floats and fixed-scale decimals with checked arithmetic. Numeric semantics stay consistent across targets and build profiles.

- **Explicit failure**: options (`T?`) represent absence and typed error returns (`Error!` or a custom error type) represent recoverable failure. Use `!` to propagate a declared error or `catch` to recover from it.

- **Paths**: Always use `@` paths to import dependencies, embed content and reference assets. Moth handles dependency sorting, resource placement and relative links as part of the build.

- **Custom Types**: one type can declare common fields and a closed set of variants, each with its own payload. Generics and explicit trait conformance provide static reuse.

Moth intentionally leaves out arbitrary macros, operator overloading and dynamic trait objects to keep the rules for reading and understanding code consistent across all Moth codebases.


<div align="center">

[Design Principles](https://nyejames.github.io/moth/docs/design-scope/) |
[Custom Types](https://nyejames.github.io/moth/docs/custom-types/) |
[Constants](https://nyejames.github.io/moth/docs/constants/) |
[Paths](https://nyejames.github.io/moth/docs/resources/)

</div>

## Getting started

Install Rust with rustup, then build the CLI from source:

```bash
git clone https://github.com/nyejames/moth.git
cd moth
cargo install --path crates/moth-cli --locked
```

Keep the source checkout for the bundled packages used by this installation. 

> [!NOTE]
> You can also run `cargo run -- help` from the repository root without installing the CLI.

Create an HTML project:

```bash
moth new html my-site
```

Then start the development server:

```bash
cd my-site
moth check
moth dev
```

The scaffold creates `@config.moth` for project settings and `@entry.moth` for the page. 

The HTML builder handles directory-based routes, referenced assets and page output. The dev server watches your sources and reloads the browser at `http://127.0.0.1:6342/`.

Run moth `build --release` to build the site into `_release/` by default.




## Integrated Toolchain

Moth's language, compiler, build system and packages are designed together in one cohesive ecosystem. The build system understands source dependencies, compile-time values, templates and resource references.

Project builders define the platform and provide packages specific to the environment your program will run on. 

Moth's HTML builder will generate pages, link resources and assemble browser code without needing a separate bundler or template engine.

- [Core](https://nyejames.github.io/moth/docs/packages/core/) and [Builder packages](https://nyejames.github.io/moth/docs/packages/builder/): libraries for common operations such as text, maths and IO, along with HTML, CSS and browser-specific APIs. Coverage is still expanding.

- [Moth Object Notation (MON)](https://nyejames.github.io/moth/docs/mon/): a literal data format based on Moth's syntax, with schema validation and a standalone Rust codec. Native Moth encoding and decoding are planned.

- [Lappet](https://nyejames.github.io/moth/docs/lappet/): Moth's native Wasm runtime and future package manager. The runtime can execute authored Wasm fixtures today, but the Moth host ABI and package acquisition remain unfinished.

> [!NOTE]
> Editor support for VS Code, Zed, Neovim and Emacs is underway. These aren't release-ready yet.

The compiler itself is a Rust library with a builder SDK for creating specialised development environments around Moth.

<div align="center">

[Compiler Design](./docs/compiler-design-overview.md) |
[Build System Design](./docs/build-system-design.md) | 
[Developer Docs](https://nyejames.github.io/moth/developer-docs/)

</div>



## Development

Follow the [roadmap](./docs/roadmap/roadmap.md) for ongoing and planned work. Moth uses [Obvious Versioning (ObVer)](https://nyejames.com/pages/obver) for the compiler, official tools and Moth-native packages.

The project welcomes discussion but doesn't currently accept external pull requests. See [CONTRIBUTING.md](./CONTRIBUTING.md) for the development workflow and [HUMANS.md](./HUMANS.md) for the project's policy on AI-assisted development.
