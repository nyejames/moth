<div align="center">
<img src="./docs/assets/moth-brown.png" width="12%"/>
<br>

# Moth

<p><em>
  A language for creating reliable software in elegant codebases
</em></p>

</div>

Moth is a statically typed language for writing reliable software. Its syntax
makes the effects of a call visible where you read it. A caller grants mutable
access with `~` and chooses how to handle a failure at the call site.

[Read the language guide](https://nyejames.github.io/moth/docs/) or
[check compiler support](./docs/docs/progress/@entry.moth).
The [documentation site](./docs/) is itself a Moth project.

## From collections to a page

`String` is Moth's name for `[Char]`, a growable collection of Unicode
characters. A single pair of brackets around `String` gives you a list
of strings. Here one template builds that list and another turns it into
an HTML page.

```moth
names [String] = ["Priya", "Rob"]
greetings [String] = [loop names |name|:
    [:Hello, [name]!]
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

The first loop builds a list of greetings. The second composes their text
into a single page. Inside a body, `[greeting]` contributes its characters.
In an ordinary head, `[greeting]` makes a list with one greeting and
`[..greeting]` expands it into characters. The same rule applies to other
collections.

Top-level fragments are constant by default. `$runtime` lets this fragment
use the greetings computed at startup. The page keeps the fragments in
source order.

## Getting started

[Build the CLI from source](./CONTRIBUTING.md), then create a site and
start the development server.

```bash
moth new html my-site
cd my-site
moth check .
moth dev .
```

The server reloads the site when files change. Run `moth build . --release`
from the project directory to write a release build.

## Explore Moth

- [Language cheatsheet](./docs/docs/cheatsheet/moth-language-cheatsheet.mtf)
- [Design principles](./docs/docs/design-scope/design-principles.mtf)
- [Memory management](https://nyejames.github.io/moth/developer-docs/memory-management/)
- [Editor support](./editors/README.md)
- [How the project uses AI](./HUMANS.md)

The compiler, official tools and Moth-native packages use
[ObVer](https://nyejames.com/pages/obver). See [CONTRIBUTING.md](./CONTRIBUTING.md)
for the release workflow.
