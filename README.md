<div align="center">
<img src="./docs/assets/moth-brown.png" width="12%"/>
<br>

# Moth

<p><em>
  A language for creating reliable software in elegant codebases
</em></p>

</div>

> [!WARNING]
> This project is in early Alpha ⚠️

> [!IMPORTANT]
> The language semantics and compiler are still stabilising. The Wasm backend and final memory model are not fully implemented.

<br>
<br>

<div align="center">

## What is Moth?

</div>

Moth is a programming language focused on reliability, memory safety and readability. 

This means high local reasoning, low complexity and strict trust-worthy control flow.

### Designed for modern workflows

Programmers are doing more reading, reasoning about architecture and placing more trust on the correctness of AI generated code. 
Moth is a strict, opinionated language that enforces predictable constraints on code with high local reasoning and ergonomics. 

Moth is ideal for writing by hand or for agents to collaborate on.

Web development is the current focus. The built-in HTML project builder creates static web pages using core compiler tooling.

<p><a href="https://nyejames.github.io/moth/">The documentation site</a> was created using Moth. Check out <a href="https://nyejames.github.io/moth/docs/">Moth's documentation</a> for more info.</p>

</br>

<div align="center">

</br>

## Simple, but expressive

</div>

Square brackets construct text, collections and maps. These are called Templates, and they are one of Moth's many powerful features.

```moth
names [String] = ["Priya", "Rob"]
greetings [String] = [loop names |name|:
    [: Hello, [name]!]
]

-- In @entry.moth, render the HTML page at startup
$runtime
[$md:
    # Greetings Website

    **List of hellos:**
    [$html, loop greetings |greeting|:
        <p>[greeting]</p>
    ]
]
```

The first loop constructs a collection containing two greeting Strings. The second renders each String as a paragraph. These ordinary bindings run at page startup, and the source `$runtime` directive explicitly selects a runtime page fragment. The [language basics](./docs/docs/language-overview/@entry.moth) and [cheatsheet](./docs/docs/cheatsheet/moth-language-cheatsheet.mtf) describe the accepted target design. Its coordinated syntax cutover is pending, with bracket composition and spreading reopened for review. The example preserves that bracket comparison baseline. The [progress matrix](./docs/docs/progress/@entry.moth) records current compiler support.

Moth's custom flavour of Markdown can live inside normal templates, so content can capture values, compose styles and fold straight into HTML at compile time. Note the $md directive in the example above.

This makes content-heavy pages quick to build and easy to format. 

No more TypeScript framework lasagne, build-tool linguini or 17 package dependency spaghetti for padding a string.

<br>
<div align="center">

## Getting Started

</div>

`moth` is the project tool for creating, checking, building and running Moth projects.
It's the CLI bundled with the compiler and build system.

> [!NOTE]
> Installation scripts will arrive for Beta, with tagged releases starting soon. For now you'll have to build from source.

Public Moth compiler, official tooling and Moth-native package releases use
[ObVer](https://nyejames.com/pages/obver). See [CONTRIBUTING.md](CONTRIBUTING.md)
for the release workflow.

### Create a project

```bash
moth new html my-site
cd my-site
```

### Run the development server

```bash
moth dev .
```

The dev server hot-reloads the project when files change automatically.

### Release build

```bash
moth build . --release
```

This compiles the project using the command-selected builder and writes output to the configured release directory.

<br>

<div align="center">
</div>

<div align="center">

## Goals 

</div>

- First-class string templates powerful enough to act as a small compile-time markup engine. They support built-in Markdown, formatting, slots and runtime fragment insertion.

- Readable and consistent syntax with high local reasoning and few keywords.

- Fast, modular tooling for short feedback loops and quick development builds.

- Clear and helpful diagnostic feedback loops. Built-in hot reloading development server.

- A powerful static type system plus borrow validation for code that's free of data races and iterator invalidation by default.

- Errors as values and an implicit failure system that prevents panics and enforces predictable runtime behaviour.

- **Safe automatic memory management**, with access safety and lifetime topology proven statically rather than delegated to a collector. Full-memory-control backends produce release builds with no tracing garbage collector, using inferred regions, declared regions and selective retained-edge counting where needed. You write no lifetime annotations, reference types or move syntax in your code.

- Tooling and build system are tightly integrated and provide everything you need for most projects right out of the box.

- **As few compiler and build system dependencies as possible**. A language project shouldn't need a PhD dissertation for a lockfile. Notable dependencies are Wasmtime, rayon and serde. Smaller libraries are avoided where possible and will be gradually pruned over time. 

<br>

See [the design principles doc](./docs/docs/design-scope/design-principles.mtf) for what the language is deliberately *not* doing.

<div align="center">

<br>

## LLM-aware design

</div>

Coding agents are increasingly becoming a part of coding workflows. 

Moth is designed for developers focused on the final design and implementation requirements while agents handle the busy work.

This isn't a language for LLMs only, its a language for human creativity with the churn automated away as much as possible.

Moth aims to make human code review as straightforward as possible, reducing the number of assumptions you have to make about possible correctness issues.

Moth is strict about project structure, code formatting and handling errors which pushes coding agents towards more readable and more reliable code.

The constraints system helps checkpoint your code with rules about behaviour. Directives such as $infallible mark functions as unable to fail or panic at runtime, backed by Moth's static analysis.


> [!NOTE]
> See [HUMANS.md](./HUMANS.md) for way too much elaboration about this.

<div align="center">

<br>
  
## Documentation

</div>
<strong>
<li>
    <ul>
        <a href="https://nyejames.github.io/moth/docs/">The language</a>
    </ul>
</li>
<br>
<li>
    <ul>
        <a href="https://nyejames.github.io/moth/developer-docs/memory-management/">Memory management design docs</a>
    </ul>
</li>
<br>
</strong>

<div align="center">

## Tools

</div>

<a href="https://github.com/nyejames/moth-vscode-highlighting">Syntax highlighting for Visual Studio Code</a>

<div align="center">
<br>

## Development Progress

</div>

The compiler already has broad frontend, backend and build-system tooling in place but is not semantically stable yet.

Work is still iterating on parts of the syntax and features, and a fully supported Wasm backend is the next major roadmap goal.

<br>
