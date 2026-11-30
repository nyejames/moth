# Moth Tree-sitter grammars

Status: native generation and parser checks pass for the initial Moth, MTF and MON grammar subset. This does not establish compiler or codec conformance, Wasm parity, guest highlighting or editor support.

The [design](../design.md), [highlighting vocabulary](../highlighting.md) and [roadmap](../roadmap.md) own scope. The three root languages share ordinary JavaScript rule definitions. Tree-sitter generates the parser sources and node metadata per grammar.

- `common/`: shared lexical leaves, expressions, records, types, control headers and templates.
- `grammars/moth/`: code root with bindings, type annotations, simple blocks and documentation operands.
- `grammars/mtf/`: implicit template root.
- `grammars/mon/`: explicit or implicit literal record root, nominal records, choices, sequences and maps.
- `query-src/`: authored highlight and injection fragments. `npm run generate` materialises the portable `grammars/*/queries/*.scm` files. `npm test` rejects missing or stale materialised queries.
- `scripts/grammar.cjs`: native CLI generation and corpus execution per root.
- Each grammar's `test/corpus/`: exact-tree expectations, including intentional recovery.

From a clean checkout, run these commands in `editors/tree-sitter-moth` with Node.js v24.21.0 LTS, npm 11.19.0, a native C compiler and network access:

```sh
npm ci
npm run validate
```

`npm ci` uses the tracked lockfile and the package-local `allowScripts` approval for `tree-sitter-cli@0.25.10`. Use an npm release that supports `allowScripts` in `package.json`: npm 10 ignores it. Keep the exact approval without changing global npm permissions. If the CLI executable is missing, rerun `npm ci` here and check that npm ran the approved install script.

`npm run validate` runs the JavaScript spelling checks, generates the ABI 14 artifacts and portable queries, then runs the native corpus and query checks. It also tests the missing-CLI remedy and exact native highlight ranges, including MON fields and constructors. These tests do not establish compiler or codec conformance.

With Emscripten SDK 4.0.21 active in the current shell, run `npm run test:scanner` to compare native and Wasm trees after edits to MON trivia and constructor headers, Moth operators, paths and blocks, and MTF formatter modes. It builds both parsers from the same generated source and checks incremental parsing against a fresh parse. It does not exercise editor hosts or the VS Code Wasm runtime.

Track generated C, metadata and portable queries, not binaries. Edit the grammar and query fragments, then regenerate. Full native/Wasm equivalence, host versions and package layout remain prototype gates.

Moth and MTF share expressions, `if`/`loop` headers and one bracket construction grammar. The Moth root adds binding types, zero-argument return contracts and simple statement blocks. Neither parser infers receiving types, routes slot contributions, resolves constructors or evaluates expressions. Unqualified `::Variant` remains MON-only.

The `construction` fields locate the original `open`, `head`, `separator`, `body` and `close`. A map has entries or `=` as its head; a formatting directive belongs to its own `construction_head` only. A live `template_body` contains ordered `template_text` and child constructions; a `listing_body` and a `note_body` contain literal balanced brackets, never live children. When a colon is present without a body node, the body is empty. A guest selector must reject errors anywhere before the colon, including recovery nodes outside the `head` field.

The MTF default is Markdown for unformatted bodies, including children of explicit formatters. A plain `$doc` template `operand` has the same editor-only Markdown default; explicit formatters override it, and quoted operands remain strings. The CST exposes the boundaries without applying the presentation.

`query-src/template-injections.scm` is a manual single-chunk experiment, not a registered query. It cannot distinguish some recovered invalid heads from valid ones. It does not prove guest parsing, group ranges by body or implement Moth Markdown.

MON accepts literal data only. Constructor spelling does not invoke code. The editor captures written Unicode escapes without decoding them, and does not resolve qualifiers or enforce a schema's field membership, defaults, duplicates, map key families or numeric widths. Compiler and codec parity remain activation gates.

Use the delivered syntax authorities before expanding the grammar. No legacy dialect, fake semantic validation or editor-specific grammar copy.
