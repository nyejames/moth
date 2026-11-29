# Moth Tree-sitter grammars

Status: native generation and parser checks pass for the initial Moth, MTF and MON grammar subset. This does not establish compiler or codec conformance, Wasm parity, guest highlighting or editor support.

The [design](../design.md), [highlighting vocabulary](../highlighting.md) and [roadmap](../roadmap.md) own scope. The three root languages share ordinary JavaScript rule definitions. Tree-sitter generates the parser sources and node metadata per grammar.

- `common/`: lexical leaves, named records and maps, constructions and shared Moth expressions.
- `grammars/moth/`: code root, simple bindings, basic type names and documentation operands.
- `grammars/mtf/`: implicit template root.
- `grammars/mon/`: explicit/implicit literal record root, sequences and maps.
- `scripts/grammar.cjs`: native CLI generation and corpus execution per root.
- Each grammar's `queries/` and `test/corpus/`: initial query and exact-tree expectations.

From a clean checkout, run these commands in `editors/tree-sitter-moth` with Node.js v24.21.0 LTS, npm 11.19.0, a native C compiler and network access:

```sh
npm ci
npm run validate
```

`npm ci` uses the tracked lockfile and the package-local `allowScripts` approval for `tree-sitter-cli@0.25.10`. Use an npm release that supports `allowScripts` in `package.json`: npm 10 ignores it. Keep the exact approval without changing global npm permissions. If the CLI executable is missing, rerun `npm ci` here and check that npm ran the approved install script.

`npm run validate` runs `npm run test:lexical`, `npm run generate`, `npm test` and `node --test tests/runner.test.cjs` in order. The lexical tests exercise the JavaScript spelling rules, not the generated parser or codec. Generation targets ABI 14. The native tests check corpus trees and compile the queries for each root but do not assert highlight ranges. The final regression checks the remedy shown when the local CLI executable is missing.

Track generated C and metadata, not binaries. Do not hand-edit generated files. Native/Wasm equivalence, host versions and package layout remain prototype gates.

The initial subset covers shared literal and record syntax, bracket heads, raw bodies, basic formatter heads, balanced notes and code listings. It does not cover full statements, precedence, qualified constructors, typed containers, slots and controls, spacing and comment edge cases or recovery rules. The injection queries cover individual HTML/CSS chunks and a literal Moth code listing. They do not prove guest parsing, group ranges by parent body or implement Moth Markdown.

Use the delivered syntax authorities before expanding the grammar. No legacy dialect, fake semantic validation or editor-specific grammar copy.
