# Moth Tree-sitter grammars

Status: native generation and parser checks pass for the initial Moth, MTF and MON grammar subset. This does not establish compiler or codec conformance, Wasm parity, guest highlighting or editor support.

The [design](../design.md), [highlighting vocabulary](../highlighting.md) and [roadmap](../roadmap.md) own scope. The three root languages share ordinary JavaScript rule definitions. Tree-sitter generates the parser sources and node metadata per grammar.

- `common/`: lexical leaves, named records and maps, constructions and shared Moth expressions.
- `grammars/moth/`: code root, simple bindings, basic type names and documentation operands.
- `grammars/mtf/`: implicit template root.
- `grammars/mon/`: explicit or implicit literal record root, nominal records, choices, sequences and maps.
- `scripts/grammar.cjs`: native CLI generation and corpus execution per root.
- Each grammar's `queries/` and `test/corpus/`: initial query and exact-tree expectations.

From a clean checkout, run these commands in `editors/tree-sitter-moth` with Node.js v24.21.0 LTS, npm 11.19.0, a native C compiler and network access:

```sh
npm ci
npm run validate
```

`npm ci` uses the tracked lockfile and the package-local `allowScripts` approval for `tree-sitter-cli@0.25.10`. Use an npm release that supports `allowScripts` in `package.json`: npm 10 ignores it. Keep the exact approval without changing global npm permissions. If the CLI executable is missing, rerun `npm ci` here and check that npm ran the approved install script.

`npm run validate` runs the JavaScript spelling checks, generates the ABI 14 artifacts and runs the native corpus and query checks in each root. It then tests the missing-CLI remedy and exact native highlight ranges, including the fields and constructors in MON data. These tests do not establish compiler or codec conformance.

With Emscripten SDK 4.0.21 active in the current shell, run `npm run test:scanner` to compare native and Wasm trees after edits around separators, character literals and MON constructor headers. It builds both parsers from the same generated source and checks incremental parsing against a fresh parse. It does not exercise editor hosts or the VS Code Wasm runtime.

Track generated C and metadata, not binaries. Do not hand-edit generated files. Full native/Wasm equivalence, host versions and package layout remain prototype gates.

Moth and MTF currently cover shared literal and record syntax, bracket heads, raw bodies, basic formatter heads, balanced notes and code listings. They do not yet cover full statements, precedence, qualified constructors, typed containers or slots and controls. The injection queries cover individual HTML/CSS chunks and a literal Moth code listing. They do not prove guest parsing, group ranges by parent body or implement Moth Markdown.

MON accepts literal data only. Constructor spelling does not invoke code. The editor captures written Unicode escapes without decoding them, and does not resolve qualifiers or enforce a schema's field membership, defaults, duplicates, map key families or numeric widths. Compiler and codec parity remain activation gates.

Use the delivered syntax authorities before expanding the grammar. No legacy dialect, fake semantic validation or editor-specific grammar copy.
