# Moth Tree-sitter grammars

The workspace builds the Moth, MTF and MON parsers, the internal Moth Markdown guest and the pinned code-listing guests. The parser and capture checks do not establish compiler or codec conformance or full editor support.

The [design](../design.md), [highlighting vocabulary](../highlighting.md) and [roadmap](../roadmap.md) own scope. The three root languages share ordinary JavaScript rule definitions. Tree-sitter generates the parser sources and node metadata per grammar.

- `common/`: shared lexical leaves, expressions, records, types, control headers and templates.
- `grammars/moth/`: source root with bindings, typed signatures, nominal and generic declarations, traits, statement blocks and documentation comments.
- `grammars/mtf/`: implicit template root.
- `grammars/mon/`: explicit or implicit literal record root, nominal records, choices, sequences and maps.
- `grammars/moth-markdown/`: internal presentation guest with no file association. It exposes authored highlights, not rendered Markdown.
- `runtime/registry.json`: parser identities, code-listing aliases and pinned guest sources.
- `runtime/guests.cjs`: selects body-local guest ranges and manages a document's guest parse trees.
- `query-src/`: authored highlight fragments. `npm run generate` materialises portable highlight queries in `grammars/*/queries/`. Native adapters own their injection projections, while the shared Wasm runtime owns guest selection for its consumers.
- `scripts/grammar.cjs`: native CLI generation and corpus execution per root.
- Each grammar's `test/corpus/`: exact-tree expectations, including intentional recovery.

From a clean checkout, run these commands in `editors/tree-sitter-moth` with Node.js v24.21.0 LTS, npm 11.19.0, a native C compiler and network access. The manifest's `>=24.21.0 <25` range doesn't replace the pinned version: the Moth Markdown grammar requires Unicode 17.0 tables.

```sh
npm ci
npm run validate
```

`npm ci` uses the tracked lockfile and the package-local `allowScripts` approval for `tree-sitter-cli@0.25.10`. Use an npm release that supports `allowScripts` in `package.json`: npm 10 ignores it. Keep the exact approval without changing global npm permissions. If the CLI executable is missing, rerun `npm ci` here and check that npm ran the approved install script.

`npm run validate` first runs the lexical checks, which cover JavaScript spellings and the order of external tokens against the scanner enum. It then generates the ABI 14 artifacts and portable queries and runs the native corpus, capture and host capture-mapping checks. It also tests the missing-CLI remedy and exact native highlight ranges, including MON fields and constructors. These tests do not establish compiler or codec conformance.

For qualification, run `npm run generate` a second time and compare the generated grammar C, node metadata, headers and materialised queries against the first run and the tracked files. Run the host gates after building all parser assets. See the [shared fixture commands](../tests/README.md#integration-and-release-checks) and [measured qualification](../pre-activation-progress.md) for the clean-checkout evidence.

With Emscripten SDK 4.0.21 active, also run `npm run validate:wasm`. This gate builds from the same generated sources and compares fresh and incremental native and Wasm trees after edits in all four grammars (`test:scanner`). It then checks the same shared fixture as an implicit `.mtf`, an explicit `[$md:…]` and a plain `--[:…]` documentation comment in Web Tree-sitter 0.25.10 (`test:markdown`). Neither test exercises an editor host.

Build the portable parser inventory and check native/Wasm parity:

```sh
npm run build:native
node --test tests/native-install.test.cjs
npm run build:wasm
npm run test:runtime
```

Use the same local CLI and a native C toolchain for `build:native`, and activate Emscripten SDK 4.0.21 for `build:wasm`. Both build the same generated sources. The first-party parsers use ABI 14. The registry records exact third-party ABIs and licences. Libraries and modules land in ignored `build/native/` and `build/wasm/`. Queries and licence notices are in `build/queries/` and `build/licenses/`. The first build needs `tar` and network access to the npm registry for the verified source archives. The parity harness runs on macOS or Linux and needs access to `codeload.github.com` the first time to fetch the pinned C runtime. It tests actual guest syntax, source ranges and edit replay.

The native install test checks that Neovim and Emacs preserve project and dependency notices. Both installers must leave no installation if a library or notice is missing or empty, a query is corrupt or the generated queries or parser stamps are stale.

After changing grammar sources or `query-src/` fragments, run `npm run generate` in `editors/tree-sitter-moth` before building native or Wasm assets, including a full VS Code build. Track the generated first-party C, metadata and portable queries, not binaries. The builds compile the generated C and use the generated metadata without regenerating them. `npm test`, both asset builds and both native installers reject missing or stale materialised queries. The TypeScript-only VS Code build doesn't build parser assets.

An individual build command accepts parser IDs after `--`, for example `npm run build:wasm -- html css`.

Moth and MTF share expressions, `if`/`loop` headers and one bracket construction grammar. The Moth root adds typed declarations and statement blocks. The compiler checks name validity, type constraints and declaration semantics. Neither editor parser infers receiving types, routes slot contributions, resolves constructors or evaluates expressions. Unqualified `::Variant` remains MON-only.

The `construction` fields locate the original `open`, `head`, `separator`, `body` and `close`. A map has entries or `->` as its head. A formatting directive belongs to its own `construction_head` only. A live `template_body` contains ordered `template_text` and child constructions. A `listing_body` contains literal balanced brackets, never live children. When a colon is present without a body node, the body is empty. A guest selector must reject errors anywhere before the colon, including recovery nodes outside the `head` field.

Slot reads, `if from` guards, `in` inserts and slot loops (`[loop from rows [String] |row|:...]`) have their own `slot_*` nodes. A `slot_read` has `target`, `type` and `default` fields, as in `[from title String = "Draft"]`. `[from Title]` names a key and `[from, Title]` a type. A `slot_guard` adds a `test` literal or captured `name` when it asks about the value, as in `[if from title String? is |text|:...]`. A slot loop's head is a `loop_header` whose `source` is a `slot_source`.

In `[in title, value]` the `construction_head` holds the argument in its `value` field beside the `slot_insert`. A head has that field only for one whole argument without a body. In `[in title, value:...]` the same item stays an ordinary head item. The parser can't put the argument inside `slot_insert` because the colon that rules it out comes later.

Only `template_file`, the outer `.mtf` body, defaults to Moth Markdown. Authored bodies, including `if from` guards, `in` inserts and slot loops, follow the same guest selection as `.moth`; `$md` applies to its own body only. A `documentation_comment` is the `--` marker and an ordinary `construction`, whose unformatted body gets a separate editor-only Markdown default.

`--[` at the start of a source or block line opens documentation. After code on the same line, including an opener or an arm colon, it is a `comment`. In a template head or bracketed type the scanner ends a `comment` before the closing bracket. Two external tokens that the scanner never emits, `_head_end` and `_opener_line`, mark those positions.

The compiler rejects a line-start `--[` anywhere else in code, such as in arguments, a type body or a callable head. The scanner takes the whole template as one `invalid_documentation_comment`, so the code after it still parses. Inside a template head the same spelling is a `comment`. The parser can't tell which one applies within parentheses, so the scanner looks ahead for the head's closing bracket. An unclosed template, or a later stray `]` in code or a line comment, also leaves it a `comment`.

Each current body owns one ordered range list. HTML and CSS receive only direct `template_text` intervals. CSS inline declarations use the same native grammar entry as a stylesheet. Moth Markdown also receives the authored `[]` bytes for a head-only expression anchor or `[` for an opaque child. Raw text alone cannot distinguish those kinds of gap. The runtime clips captures to content intervals, excluding every marker and Moth interpolation. Use native indices for each runtime: Web Tree-sitter uses UTF-16 indices and columns.

A code listing gets one range with its inner brackets intact. A recognised literal `$code "language"` chooses the registry parser. Standard Markdown listings use the upstream block and inline grammars, not Moth Markdown. A Moth listing uses the Moth source grammar. An omitted operand gets neutral code styling. `txt`, `text`, computed operands and unknown literals get plain text without evaluation. An unavailable known parser leaves the source captures intact and reports which asset to build or install.

The shared runtime test executes the [former single-chunk injection query](../tests/fixtures/single-chunk-injections.scm) as a negative control against body-local grouping. No adapter registers it.

MON accepts literal data only. Constructor spelling does not invoke code. The editor captures written Unicode escapes without decoding them, and does not resolve qualifiers or enforce a schema's field membership, defaults, duplicates, map key families or numeric widths. Compiler and codec parity remain activation gates.

Use the delivered syntax authorities before expanding the grammar. No legacy dialect, fake semantic validation or editor-specific grammar copy.
