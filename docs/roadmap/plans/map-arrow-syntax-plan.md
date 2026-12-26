# Map arrows in Moth and MON

**Status:** Accepted design, queued. Start with the inventory below.

Change the separator in square brackets once across Moth source and MON.
Keep the existing map type, storage, methods and failure behaviour. Ship
one grammar per revision. Do not accept both forms, add a mode switch or
reserve `Map`. No new operator, callable map, indexing or map composition.

| Context | Retire | Accept |
| --- | --- | --- |
| Moth type | `[String = I32]` | `[String -> I32]` |
| Moth expression and MON field | `scores = ["Priya" = 10]` | `scores = ["Priya" -> 10]` |
| Empty map with type evidence | `[=]` | `[->]` |
| Sequence of maps | `[[1 = 2], [=]]` | `[[1 -> 2], [->]]` |

The [map reference](../../docs/collections/hash-maps.mtf),
[collection literals](../../docs/collections/collection-literals.mtf),
[shared notation](../../docs/language-overview/mon-syntax.mtf) and
[MON format](../../docs/mon/mon-format.mtf) own the accepted rules.
[Bracket construction](../../unified-bracket-construction-design.md#9-maps)
and the [formatter](../../moth-formatter.md#map-layout) cover composition
and layout. The [progress matrix](../../docs/progress/@entry.moth) records
what works today. Read the repository routes for syntax, storage, access,
testing and validation. All frontend paths below start at `src/compiler_frontend/`.

## 1. Establish the baseline and prepare the migration

- [ ] Record the starting tree and focused results in working notes. Inventory
  tracked Moth, MTF and MON, Rust strings and builders of source text, examples,
  scaffolds, benchmarks, packages, editor fixtures, diagnostics and expected
  output. Include rejected cases, imported modules, doctests and pretty output.
  Search beyond names containing `map`. Look for spaced and multiline forms,
  escaped brackets, generated expectations and hard-coded byte offsets.
- [ ] Before changing expectations, extend the nearest tests below and run
  representative new forms against the current parsers. Confirm the intended
  failure. Save the semantic assertions and original failure reasons of
  existing negative cases. Keep migration edits and their parser changes
  together on the implementation branch.
- [ ] Use structural evidence from the old grammar for bulk edits. Review
  malformed fixtures and embedded source separately. Never replace every
  equals sign inside brackets. For example, in
  `[key(name = "Priya") -> Player(score = 10)]` both equals signs stay.
  Preserve strings, comments, markup and literal template bodies byte for
  byte. Keep temporary tooling in `tmp/` and remove it after verification.

## 2. Move source parsing to the existing arrow token

- [ ] Trace `tokenizer/lexer.rs`, `tokenizer/schema.rs` and retained token
  facts. Reuse `TokenTag::ARROW`. Require contiguous `->` and whitespace
  immediately outside it in map types and nonempty entries. Preserve normal
  comment and logical-line rules. An otherwise empty head can contain a lone
  arrow with surrounding trivia. Enforce spacing in map context only. Never
  tighten callable headers, turn literal text into code or split a signed
  number. Keep exact two-byte spans, also in segmented token views.
- [ ] In `declaration_syntax/type_syntax/parse.rs` replace the top-level
  assignment scan with direct arrow recognition inside the existing bracket
  window. Reuse map-side parsing and its limits. Check missing sides,
  repeated arrows, fixed capacities and optional suffix binding. Preserve
  `[N T]`, `[T]`, generic argument commas and the two-level inline map type
  limit. Keep declaration starts, calls and parentheses unchanged. Check
  signature parameter defaults, callbacks, return slots, field defaults,
  aliases, typed slots and imported types.
- [ ] In `utilities/token_scan.rs` update the retained bracket classification
  and all consumers of `direct_assignment`, `assignment_after_unkeyed` and
  empty-head detection. Name map facts for their new meaning. Only a direct
  arrow in an ordinary item selects keyed construction. Preserve child
  bracket skipping, control heads, slot defaults, named arguments and
  diagnostics for mistaken operators such as `==`. Keep dependency reads
  from computed keys and values. No second scanner or speculative reparse.
- [ ] Update `ast/statements/collections.rs`, expression dispatch and template
  head/body consumers together. Stop a key at its own arrow. Keep the value's
  current `catch` boundary and preserve outer recovery, propagation and
  numeric deferral. Audit every use of `ASSIGN` in this path before changing
  it. Remove map-only equals handling. Reject map bodies, splices, mixed
  heads, missing commas, chained arrows and incomplete entries. A map
  receiver must still reject `[]`. An untyped `[->]` still lacks evidence.
- [ ] Preserve typed map construction, folded graphs, stable exports, HIR
  and backend behaviour. Check reuse invalidation through the existing
  compiler/version boundary so an old successful parse cannot survive the
  cutover. Do not introduce a separate map IR or fingerprint family.
- [ ] Update `datatypes/display.rs`, diagnostic reasons, renderers and hints
  including the signature-only arrow message and empty-map advice. Point
  retired spellings at the old separator and suggest the correct form.
  Preserve unrelated assignment, slot and operator errors. User mistakes
  must produce source diagnostics, never panics or infrastructure errors.

## 3. Change the standalone codec and prove parity

- [ ] In `crates/moth-mon/src/reader.rs` update empty, first and subsequent
  entry handling in `parse_container_value` and `parse_map_tail`. Recognise
  the complete arrow at numeric boundaries, including malformed tight
  spacing such as `[1->2]`. Preserve negative keys and values, exponent
  signs, `--` comments, quoted arrows, character literals and record `=`.
  Keep the standalone literal reader independent of compiler tokens.
- [ ] Account for the separator width in `require_equals_spacing` or its
  replacement. Preserve record-label rules, missing-value precedence,
  original UTF-8 byte spans, stable error codes, paths and resource charging.
  A schema checks the container kind. It cannot reinterpret a sequence as
  a map, admit a bare key name or allow a map as a document root.
- [ ] In `writer.rs` change only map punctuation in `write_map`. Verify
  exact compact and pretty bytes for document and value encoding, including
  nested maps, empty maps and maps in defaults. Check output budgets at
  the exact limit and one byte below. Each changed separator costs one
  additional byte. Preserve schema order for records, insertion order for
  maps and complete failure without partial output.
- [ ] Update `crates/moth-mon/src/tests/`, `crates/moth-mon/tests/public_api/`
  and crate examples. In `src/compiler_tests/mon_syntax_parity/` update
  `collections.rs`, `writer.rs`, `perturbations.rs`, `gaps.rs` and helpers
  as applicable. Parse real source and independently decode literal data.
  Assert each expected typed value before comparison. Check invalid cases
  by reason and span on each side. Include old first, later and empty
  separators, Unicode text, decoded duplicate keys, full-width unsigned
  keys, Boolean keys, sequences of maps and maps of records. Keep
  expression-only keys and source Unicode escape gaps explicit.
- [ ] Give consumers a breaking-format migration note. Convert stored data
  with its known schema and old reader before replacing the reader, or edit
  actual map separators in the data. Recheck with the new reader. Preserve
  application version fields. Do not silently retry the old grammar.

## 4. Migrate the corpus and tools

Extend existing owners. The examples below describe independent checks.

| Owner | Required observations |
| --- | --- |
| Type and bracket tests | `[String -> I32?]` differs from `[String -> I32]?`. Check `[[String -> I32]]`, `[4 [String -> I32]]`, a named capacity, `[[Char] -> I32]` and `[String -> [U64 -> I32]]`. A function returning a map keeps its own return arrow. |
| Expression and template tests | Check `[f(x = 1)]`, `[(x = 1)]` with a receiver, `[from title = "Draft"]`, `[from scores [String -> I32] = [->]]`, `[in scores, ["Priya" -> 10]]` and literal `[:a -> b]`. Preserve whole-value routing locally and across imports. |
| Negative source cases | Reject `[a -> b -> c]`, `[-> 1]`, `[1 ->]`, `[->,]`, `[a - > b]`, one-sided spacing, `[a -> b, c = d]`, both mixed sequence orders and parenthesised arrows. Preserve the intended rejection in unrelated invalid fixtures by migrating their map syntax too. |
| `tests/cases/` | Start with `hashmap_nested_values`, `hashmap_const_folded_runtime`, `aggregate_late_u64_map_keys_runtime`, `runtime_aggregate_operand_failure` and `hashmap_js_runtime_contract`. Assert evaluation once in key/value order, early failure, exact numeric identity, exported defaults and runtime output. Keep known duplicate rejection distinct from the existing dynamic replacement case. |
| Access and targets | Exercise retained text keys, copied keys, borrowed lookups, live results blocking mutation, removal and clear. Keep const-function restrictions and reachable versus unreachable Wasm expectations. A syntax failure cannot count as a backend or borrow rejection. |
| Other consumers | Inspect CLI scaffolds, benchmark inputs, builder fixtures, docs source, examples and package tests added since inventory. Keep historical reports intact. Check output text and positions wherever a longer spelling shifts a later diagnostic. |

- [ ] In `editors/tree-sitter-moth/` change the shared separator scanner,
  `common/records.js`, `common/types.js`, `common/templates.js` and
  `grammars/mon/grammar.js` where they own the old token. Keep field
  separators and callable arrows distinct. Check minus, negative literals,
  comments, capture ranges, empty forms and incremental edits. Update
  Moth, MTF and MON corpora, shared queries, host fixtures and any TextMate
  rules that interpret maps. Regenerate tracked assets with the editor
  toolchain. Do not hand-edit generated parsers or rewrite past evidence.
- [ ] Reconcile the accepted references with the delivered parser. Update
  the Alpha rows for maps and MON, the codec README and any remaining
  current examples. Verify the rendered guides and exact copied examples.
  Search for residual old forms and classify every match. Allow intentional
  rejections, migration notes, historical evidence and unrelated punctuation
  only. Inspect the diff for accidentally changed text and weakened tests.

## 5. Verify and retire

Use the [validation guide](../../developer-docs/style-guide/validation.mtf)
and [test ownership rules](../../developer-docs/style-guide/testing.mtf).
Run focused checks as their owners change. Record commands, results and
unrun checks with reasons.

```sh
cargo test -p moth-lexical
cargo test -p moth-lexical --doc
cargo test -p moth-mon
cargo test -p moth-mon --doc
cargo test -p moth --lib mon_syntax_parity
cargo run --quiet -- tests --case hashmap_nested_values --terse
cargo run --quiet -- tests --case hashmap_js_runtime_contract --terse
```

- [ ] Run the affected frontend unit tests and remaining integration cases
  above. Follow the [editor checks](../../../editors/tree-sitter-moth/README.md)
  for `npm run validate`, repeat generation and confirm a stable diff.
  Run affected Wasm scanner and host checks with their documented tools.
- [ ] Run `just validate` at integration. Verify the release docs build,
  the [progress matrix](../../docs/progress/@entry.moth) and any affected
  package status. Update `index.md` for changed owners and mark materially
  affected audit rows stale. Record unrelated findings in the bug queue.
- [ ] In the completion change remove this plan and its roadmap entry,
  clear the sequencing note on Core Math and retain the later Moth-native
  MON and Wasm work. Require `just validate-full` on the resulting tree
  before merge. Do not claim activation from a docs build or editor pass.
