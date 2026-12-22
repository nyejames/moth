# Evidence for structural slot loops

[Unified bracket construction](../../unified-bracket-construction-design.md#10-typed-slots) owns the accepted V1 grammar and semantics. These probes guide the compiler proof. They establish no implementation status.

## HTML and CSS controls

```moth
[table_rows:
    [headers:[:Name][:Age]]
    [cells:[:Priya][:24]]
    [cells:[:Rob][:28]]
]
```

The [current package](../../../packages/core/html/@package.moth) decorates children in `table`, `th` and `td`. Prove those public helpers first. The proposed `table_rows`, `headers` and `cells` names illustrate a future package split. Do not silently rename the package API or activate that work. Test real [.mtf tables](../../docs/packages/core/html/html-helpers.mtf) with implicit Markdown, style inserts, layout and meaningful spaces. A typed list cannot absorb arbitrary raw text just because the outer result is HTML.

The [CSS utilities](../../../packages/core/css/@package.moth) already contribute named style inserts. Pass two utilities and an inline style interleaved with cell values. Check that each cell sees the same declarations in caller order, no style becomes a cell and each source executes once. Check direct imports, the shared prelude and projected inserts. Reuse existing attribute and resource policies. This change neither activates new package APIs nor strengthens HTML escaping.

Use the same call before and after the migration to test the public API.

```moth
[table:
    [th:[:Name][:Age]]
    [td:[:Priya][:24]]
    [td:[:Rob][:28]]
]
```

Each of `th` and `td` iterates a default `[String]` input and returns one completed row of cells. Keep `scope="col"` on header cells. In `table`, keep the first positional text slot inside its own header row, even when absent. Iterate the remaining strings in the default slot. Check the table's `style`, `header_style` and `row_style` independently of the cell helpers' `style`. Verify that a style read inside a loop still belongs to its surrounding application.

| Input | Expected unit of repetition |
| --- | --- |
| Two string elements | Two cells |
| One composed string with two interpolations | One cell |
| One contribution splicing two strings | Two cells, even if formerly one decorated child |
| No elements or a false contribution | No cell |
| One empty string | One empty cell |
| A selected empty list | No cell. A supplied key can still be present |
| An empty row inside a list of rows | One row and no cells |
| Mixed attributes or an exceptional unwrapped child | Compose literal elements explicitly |

Keep spread one level deep inside a construction head. Do not spread slot arguments or invent a loop over source fragments. A positional slot still consumes a routed argument before collection composition. The loop sees the resulting elements. An ordinary loop over a `String` iterates characters. Use `[String]` for whole strings. Test a nested producer loop in both receiving contexts and keep a grouped text example.

## Evidence and implementation boundary

Phase 8 landed at `e3d0d73151` with closeout at `4515c2aa27`. The compiler publishes typed wrappers and inserts. It still needs a way to retain a loop whose collection arrives from a future caller.

1. [Loop parsing](../../../src/compiler_frontend/ast/templates/template_head_parser/control_flow_suffix.rs) delegates to the shared loop header parser. Reuse its binding, step and body checks. Only a template loop can take a slot source. [Slot layout](../../../src/compiler_frontend/ast/templates/tir/slot_layout.rs) owns the receiving contract and distinguishes elements from splices.
2. [Pattern assembly](../../../src/compiler_frontend/ast/const_values/binding.rs) takes receivers from the schema separately from the selected pieces. In the [shared pattern](../../../src/compiler_frontend/folded_template.rs), `consumes_value` and `replay_condition` distinguish a consuming occurrence from a presence test and preserve guard ancestry. Count the source even when the body only emits a literal. A group can still carry fixed capacity after decoration goes away.
3. The [constant store](../../../src/compiler_frontend/ast/const_values/store.rs) keeps local and portable forms. [Export](../../../src/compiler_frontend/folded_value.rs) projects the pattern to public leaves. [Import](../../../src/compiler_frontend/ast/module_ast/environment/builder/import_projection/values.rs) reconstructs portable values with local leaves. Extend the shared pattern with the source key, resolved contract, one body and lexical item or index reads. Include reachable types and semantic changes in interface checks. Preserve per-origin sites outside the fingerprint. Account for pattern and site storage in the [evaluation budget](../../../src/compiler_frontend/ast/const_values/const_execution/budget.rs).
4. [Consumer rebuild](../../../src/compiler_frontend/ast/templates/tir/public_const_rebuild.rs) can reuse a local expression or rebuild a portable pattern. Both paths restore consuming occurrences that disappeared during selection. Check the source and descend into its body under the correct guards in both occurrence searches. A source that survives must never acquire a second inert occurrence. Rebind lexical references in the reconstructed scope. Never transport donor IDs or duplicate the body per element.
5. [Constant folding](../../../src/compiler_frontend/ast/templates/tir/fold/control_flow.rs) and [runtime materialisation](../../../src/compiler_frontend/ast/templates/tir/handoff_materialization.rs) can use ordinary loops once a source is bound. Compare the retained cost against the [Phase 8 measurements](../audits/closed_audits/AUD-0183-typed-template-publication-performance.md). Publishing an executable environment for each wrapper would defeat the intended simplification.

Start with [local and imported twins](../../../tests/cases/typed_slot_publication/input/@entry.moth), [effect order and copies](../../../tests/cases/typed_slot_publication_lowering/input/@entry.moth) and [captured values](../../../tests/cases/typed_slot_capture/input/@entry.moth). Keep a named collection beside a stepped literal and a single splice beside repeated splices. The [bug queue](../../bug-reports.md) tracks independent constant classification, borrow and generic capture issues. Compare cold and incremental results after editing a private captured wrapper. Check ordinary import labels separately from captures that lack declaration sites.

### Isolated experiment

A JavaScript model exercised direct patterns, a JSON round trip and two round trips. These simulate transport only. They do not run Moth, test its parser or prove module parity. The model used lists of text, slot reads, presence tests, collection repeats and lexical references by depth. It deliberately rejected an arbitrary private call. An outer index remained distinguishable from an inner item after serialisation.

A naive memoised reader failed this control. Supply an effectful style first and the list second. The loop needs its source before rendering its first cell, so first-use reads logged list then style. Caching prevents duplicate work but still reverses the first observable failure.

The first revision passed 18 assertions in each of three transport modes. For the named-input probes it identified selected value consumers, captured those inputs in authored order, then iterated and replayed them. Controls included exact header and row markup, empty and grouped inputs, nested rows, repeated replay, guards, fallback suppression, competing failures and rejection of unsupported calls. The model used completed input arrays. It did not prove Moth contribution routing, resource identity, aliasing, fixed capacity or borrow behaviour.

**Zero-trip control.** When the outer application is selected, an argument consumed by its loop body follows ordinary application capture even for an empty source. A style supplied before an effectful source then runs first in both cases. The loop body itself never runs for zero elements. Keep the existing separate rule for arguments attached to the loop's own head and the exception for presence-only payloads. Test both orders, failures, inactive guards and repeated uses. Skipping that earlier style based on the result of a later source cannot generally preserve authored effect order.

A follow-up model checked ten cases directly and after serialisation. It used the complete set of value-consuming keys before suppressing any rendering sites. The first model selected keys while walking visible guards, which misses hidden consumers. The follow-up used an ordered list of contributions so two fills of one key could surround a fill of another. It passed all 20 checks, including reverse traversal with original indices, two reads per iteration, competing failures, an absent guard, a presence-only argument that would fail if executed and both orders of empty source and style. These are design controls. Repeat them on the compiler before accepting the feature.

## Phase 8A.1 baseline

Recorded on 18 December 2026 at `053d65a9e` with a clean tree and a release CLI built from it. These figures are the comparison point for 8A.2 onwards.

- `moth check docs --terse` reported no errors or warnings. `moth build docs --release` wrote 95 files. `typed_slot_publication`, `typed_slot_publication_lowering` and `typed_slot_capture` each passed with `entry = "."`, so each consumer imports the published pattern. `moth tests --tag templates --terse` passed 560/560.
- An imported `td` from Core HTML renders one `<td style="...">` per body child, with a leading space from its `$before` operand. `[td:[center][:Priya][smaller][:24]]` gives both cells `text-align: center;font-size: smaller;` in caller order. `[td:]` renders nothing, `[td:[""]]` one empty cell and `[td:[:[:a][:b]]]` one cell `ab`. `[table:[th:[:Name]][td:[:Priya]][td:[:Rob]]]` keeps the header in its own row and wraps each later child in a styled row.
- Two inputs have no current spelling. `[td:[names]]` with `names #[String]` reports `MOTH-SYNTAX-0022` because a `[String]` cannot contribute text. `[td:[:[..names]]]` reports the same code at the dots. Slot loops own both cases.
- Known queue entries reproduce unchanged. The inline stepped literal source reports `MOTH-SYNTAX-0022`. The repeated-splice wrapper reports `MOTH-BORROW-0007`. The imported signature-default insert reports `MOTH-SYNTAX-0022` at the consumer with no donor label. The body-local record label now succeeds, but its over-capture is a code-reading finding. Captured-wrapper sites and private wrapper invalidation were not probed.
- No executable Moth or MON source uses `from` or `in` as a name. The only word hit outside prose is highlighted text inside `[$code]` in `benchmarks/code-highlighter-stress.moth`. Reserving either word changes Moth code highlighting. The retired directives occur in packages, docs, cases, compiler sources and benchmarks as follows.

| Directive | `packages` | `docs` | `tests/cases` | `src` | `benchmarks` |
| --- | --- | --- | --- | --- | --- |
| `$slot` | 47 | 173 | 923 | 559 | 83 |
| `$supplied` | 0 | 30 | 177 | 220 | 0 |
| `$in` | 6 | 1,427 | 660 | 354 | 59 |
| `$before` | 3 | 43 | 285 | 154 | 22 |
| `$after` | 3 | 35 | 152 | 133 | 22 |
| `$fresh` | 0 | 28 | 35 | 56 | 11 |

Median `moth check` wall time over nine runs on the same host follows. Each wrapper probe imports N typed wrappers `w #[I32] = [:[i][$slot 1]]` and applies each once. Each cell probe applies Core `td` N times with two CSS utilities between two cells.

| N | Imported wrappers (ms) | Styled cells (ms) |
| --- | --- | --- |
| 64 | 13.5 | 12.8 |
| 256 | 19.9 | 19.6 |
| 1,024 | 60.6 | 46.1 |

## Phase 8A.2 witness

The compiler accepts the final spelling `[loop from key [T] |item, index|:...]` before the public cutover. `from` counts as a slot source only directly after `loop` and before `[`, a key or a positive position. A key followed by anything other than `[` reports the missing collection type. A bare `from` remains an ordinary name until 8B reserves it.

- The TIR `Loop` node owns the source as an ordered `[T]` child construction holding one slot occurrence with no default. The shared header keeps only its bindings. Schema, routing, composition, capture and folding treat the source like any other value consumer, so element versus splice follows `[T]` and caller arguments are captured once in written order.
- Publication adds one structural loop piece holding the projected source, the binding flags and one body, plus item and index reads. Each read records the nesting level of its loop, so nested loops rebind correctly after import. The projected source keeps forwarded keys and already bound contributions. Rebuild creates fresh bindings and uses the shared aggregate wrapper for text output only.
- `slot_loop_local` and `slot_loop_publication` render each imported application beside its local twin. They cover zero elements, one empty text, several strings, grouping, splices, named and positional sources, guarded sources, a body slot also used outside the loop, sibling loops, nested loops, forwarding with and without a fill, completed applications, facades, ordered results that splice or keep rows, constant and runtime inputs and the effect count of a style supplied beside an empty source.
- Negative cases reject a missing, map or fixed source type, a fallback, a `by` step and a slot loop sharing its head with values or a receiver. Publication would lose that shared prefix, so 8A.2 rejects it uniformly for local and imported wrappers.
- 8A left an item operation such as `[cell.length()]` on the general constant loop-body diagnostic at `loop`. 8B.2 replaced it with the targeted V1 diagnostic at the operation.
- A function containing six or more runtime ordered loops took seconds to check. The same growth reproduces on the baseline with ordinary loops and is the queued borrow-validation slowdown with nested ordered constructions. The publication case keeps its rendered lines in constants and its runtime probes in separate functions.

## Phase 8A.3 ordering and identity

`slot_loop_ordering` and `slot_loop_table` render imported and local twins for every check below.

- A logged runtime probe interleaves two cells, `center`, an effectful style routed to a separate text slot and `smaller`. Both argument orders log in authored order. With an empty effectful source the style still runs once before or after it and the body never runs. A value behind an absent guard is captured once. A guard-only payload that would fail stays unevaluated, and its type is still checked. The first failure follows authored order in both orders.
- Source indices count elements across a single cell, a group and a splice. A slot default elsewhere is used when unsupplied and suppressed when supplied.
- An alias import, namespace access, a facade re-export, a package re-export, a stored completed application and a generic capture all match their local twins.
- A `[I32]` fill to an imported `[String]` source reports the caller with a donor label. An imported text insert cannot fill a slot-loop source. The generic capture case reports its donor label at the generic definition. The queued missing-site path was not reached.
- Editing a private helper used inside an exported slot-loop body changes the incremental and cold outputs identically, together with the provider interface fingerprint. Moving only source positions above the wrapper leaves the output and fingerprint unchanged.
- Table, row and cell helpers apply independently and composed with CSS inserts, for constant and runtime inputs.
- Under a const loop limit of two, two elements fit and a later third element reports the ordinary limit diagnostic at its own application in both twins.

The slice and its phase audit found five defects, all fixed:

- Constant dependency scanning read the source type `[Row]` and the slot key as value references, so a nominal element type reported `MOTH-RULE-0053`. The scanner now skips the source marker, key and type across newlines, as the parser does. A capacity constant inside the type stays a dependency.
- An exported wrapper over a private nominal source type reached public projection as a compiler bug. Each published receiver and each retained slot-loop source now follows the parameter rule and reports `MOTH-RULE-0082`. An open source reports its type and a bound source reports the declaration. Each paired surface judges only the nominals it exports itself.
- Record elements in a text slot-loop source crossed execution lanes because some text folds had no eager ordered types. Expression folding, finalisation and every publication path now supply them.
- A slot loop at a fixed destination never proved its bound. The applied source now bounds the loop, so fitting sources pass and overflowing ones report the upper bound.
- Named-source diagnostics pointed at the key. The source slot now carries the type site, which names the receiving contract.

Final review found three more. A privacy diagnostic for a package wrapper lost its source location and now keeps the donor owner. The loop limit reported at the first application of an imported wrapper because every reference shares one rebuilt loop node, so it now reports at the applying site. The `[Char]` source defect is described under 8A.4.

Median `moth check` wall time over nine runs with the release CLI follows. Each probe applies an imported slot-loop cell wrapper N times with two CSS utilities between two cells.

| N | Slot-loop cells (ms) | 8A.1 Core `td` cells (ms) |
| --- | --- | --- |
| 64 | 12.2 | 12.8 |
| 256 | 17.6 | 19.6 |
| 1,024 | 39.6 | 46.1 |

## Phase 8A.4 optional scope

- **Nested open loops are admitted.** They reuse the same source, schema and publication machinery, with each item or index read recording its loop level. Imported and local twins match for constant and runtime inputs, including outer and inner indices. Reusing an outer binding name is rejected by the ordinary shadowing rule. With 1,024 applications of an imported two-level grid, `moth check` took 53.6 ms against 43.7 ms for a flat loop with the same number of cells.
- **Steps are deferred.** A signed step needs a step value in the published piece, stepped iteration in folding and runtime handoff and its own reversed-index and zero-step checks. A `by` step on a slot loop keeps its targeted diagnostic. The roadmap tracks the extension.
- **`[Char]` sources are deferred.** Final review found that a `[Char]` source built an ordered receiver for `String`, so a text fill reached a compiler bug. The design reads characters from it, which needs the text receiver contract, scalar splitting, runtime String iteration and scalar capacity proofs. The user approved a targeted diagnostic until then. The roadmap tracks the extension.

## Integration probes

| V1 target | Required check |
| --- | --- |
| A default, named or positional source with explicit `[T]` | Resolve the ordinary ordered collection contract once. Preserve element versus splice, defaults and source order. Reject maps and incomplete helper values. |
| Immutable item and optional source index | Use ordinary binding rules, source index type and normal receiver checks. Interpolate `[item]` and `[index]` directly, including repeated uses. A type declaration never adds implicit text conversion. |
| Text, literals, already completed constants and resource pieces | Retain existing structural origins and normal formatting. Allow a precomputed value by reference. Do not introduce a new expression evaluator. |
| Other slots and presence guards | Replay a surrounding style, include guarded markup and distinguish absent, supplied empty and zero elements. Validate hidden consumers. Never evaluate a guard-only payload. |
| Existing nested markup and wrapper applications | Accept composition reducible to existing pattern pieces plus direct binding reads. Verify a literal tag, a nested element helper and two separately applied row and cell helpers. Nested applications do not require nested open loops. |

- For a missing collection type, mark the source after `from` or its key and suggest `[String]` for a sequence of texts. Use ordinary diagnostics for unknown types, keys, incompatible elements, invalid captures, zero steps and capacity errors.
- In `[format_price(product.price)]`, report one V1 limitation at the call and label the slot loop header. Suggested wording is "A slot loop cannot call a function with its item yet. Format the prices in an ordinary loop and supply the resulting strings." For a lone `[product.price]`, mark the field access. Explain which operation is unavailable and suggest preparing the values in an ordinary loop. Avoid cascades from the nested access and preserve independent errors elsewhere.
- For an item-dependent condition, step or nested source, identify the unsupported operation rather than blaming slot routing. Validate unused wrappers and empty inputs. Point errors in the body at the author. For bad fills, show the caller and the donor contract, including aliases and facades. Exercise local and imported positive controls beside each negative case.

The shared [loop header parser](../../../src/compiler_frontend/ast/statements/loop_headers.rs) already splits the trailing bindings and optional step from the source. Keep its binding checks. The [runtime source planner](../../../src/compiler_frontend/ast/templates/template_slots/runtime_plan/sources.rs) already visits authored nodes in order and preserves empty supply. Reuse it with the full schema before dropping inactive sites. Never reconstruct evaluation order from a rendered body or a map of keys. The missing connection is a typed source read that the existing loop can consume after routing, including across a module boundary.

## Phase 8B results

- **Grammar.** `from` and `in` are reserved words. `[from]`, `[from key]`, `[in key:...]`, `[if from key:...]` and `[loop from [T] |item, index|:...]` replace `$slot`, `$in` and `$supplied`. The six retired directives report MOTH-SYNTAX-0021 at the authored directive with a replacement. An insert, value or receiver cannot share a slot loop head. Only a formatter can.
- **V1 limit.** Preparation checks every item or index use in a slot loop body before const selection, zero trips or a discarded payload can hide it. One diagnostic marks the outer operation, names it and labels the loop header. A field read, call, arithmetic, condition, nested source and step each have a rejection and an ordinary-loop twin over an available collection in `slot_loop_operations_rejected` and `slot_loop_local`.
- **Deletion.** Child decorators, wrapper sets, inherited wrapper-context overlays, parent suppression, conditional child wrappers, ordered slot insertion, child-template occurrence IDs, derived metadata and their counters are gone. From `9dcc0cff7` to `951aaebf9`, production Rust under `src`, excluding `tests` directories, `src/compiler_tests` and `*_tests.rs` files, gained 2,313 lines and lost 11,692, including the new 287-line `pending_declarations.rs`. Rust tests under `src` gained 2,433 lines and lost 14,434. Receiving wrappers, grouping, guards, defaults, replay, aggregate loops and resources remain.
- **Retired controls.** `template_runtime_loop_wrapper_regression` checks one aggregate around all iterations and no aggregate on zero trips, replacing the loop-free `template_runtime_wrapper_slot_inside_loop_aggregate`. `template_unclosed_body_rejected` checks the EOF, opener and repair that the former `template_children_unclosed_argument_rejected` no longer distinguished. `template_loop_head_source_capture` keeps both zero and nonzero trips with a single mutation witness. The projected-wrapper cases now separate runtime style input from required constant applications.
- **Witnesses.** The Core HTML table helpers keep their names. `slot_loop_table` checks two CSS inserts, a projected style, meaningful spaces, implicit Markdown from an `.mtf` row, empty cells and the real Core `table`. The nested facade conflict cases assert both primary and secondary owners. Runtime settlement cases now use one-trip aggregate wrappers, which keep their HTML and HTML-Wasm outputs without a runtime slot loop. `slot_loop_table` writes exceptional markup beside constant and runtime slot loop applications in place of `$fresh`.

Debug `data_layout_memory_probe` runs compared the same probes on `9dcc0cff7` and the candidate. The `cells` probes apply the Core `td` with two CSS inserts N times. The `wrappers` probes apply N imported wrappers once each. Debug times are single runs and only indicative.

| Probe | TIR nodes before | TIR nodes after | Pattern bytes before | Pattern bytes after | Peak bytes before | Peak bytes after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| cells 64 | 2,505 | 2,209 | 22,744 | 15,872 | 2,229,562 | 1,892,598 |
| cells 1,024 | 34,185 | 30,049 | 22,744 | 15,872 | 23,897,832 | 18,619,828 |
| wrappers 1,024 | 15,736 | 15,696 | 424,152 | 343,552 | 19,925,645 | 19,616,027 |
| width 16 | 502 | 462 | 23,032 | 16,112 | 898,904 | 886,949 |
| depth 16 | 591 | 551 | 23,032 | 16,112 | 933,898 | 925,371 |
| replay 16 | 456 | 416 | 24,592 | 17,312 | 899,645 | 887,675 |
| runtime 1,024 rows | 432 | 392 | 23,712 | 16,648 | 1,692,205 | 1,686,886 |

Allocation calls fell by 0.5 to 2 percent on every probe. Every probe succeeded on both trees with the same outcome.

Median release `moth check` wall time over nine runs on one host follows, using release CLIs built from `9dcc0cff7` and the candidate. The plain control applies no wrapper. The failure probe appends a type error after cells 1,024 and reports the same diagnostic on both trees. Each docs run checks its own tree's documentation, so that row compares migrated tables rather than identical input.

| Probe | Before (ms) | After (ms) |
| --- | ---: | ---: |
| wrappers 64 | 18.7 | 18.6 |
| wrappers 256 | 25.4 | 25.0 |
| wrappers 1,024 | 64.1 | 62.4 |
| cells 64 | 18.1 | 17.9 |
| cells 256 | 23.0 | 22.1 |
| cells 1,024 | 42.2 | 38.4 |
| plain 1,024 | 20.8 | 21.2 |
| runtime 1,024 rows | 19.7 | 19.3 |
| first failure after cells 1,024 | 41.7 | 37.7 |
| docs | 203.3 | 194.6 |

Styled cells improved by about 9 percent at 1,024 applications. Other probes stayed within noise. Loop fusion stays deferred.

### Replay correction

Against `951aaebf9`, substitute only `tir/slot_composition/{contributions,schema}.rs`. Run `cargo build -p moth --features data_layout_memory_probe --bin data_layout_memory_probe` in each isolated copy with a temporary counter at `TemplateIrStore::push_node`. Run `RAYON_NUM_THREADS=1 target/debug/data_layout_memory_probe <file>` once to warm up, then ten times. Each source declares 32 constant applications. All runs succeeded. The counts were identical across the ten samples. These are whole-frontend allocation calls and store appends, not elapsed times.

| Application | Nodes before | Nodes after | Allocation calls before | Allocation calls after |
| --- | ---: | ---: | ---: | ---: |
| Single default slot | 419 | 387 | 13,336 | 13,304 |
| Sixteen reads of two supplied children | 1,153 | 641 | 16,331 | 15,818 |
| Ordered slot loop with 32 supplied integers | 2,310 | 2,278 | 26,332 | 26,300 |
| Two ordered reads of a captured range loop | 357 | 293 | 14,593 | 14,529 |
| Absent guard with an empty named fill | 358 | 326 | 12,615 | 12,615 |
| Core `td` with `center` and `smaller` | 1,281 | 1,217 | 28,473 | 28,409 |

The parent sequence can copy the routed IDs directly. Root and captured replacements still get their own nodes. Presence comes from routing, so an empty fill need not allocate a replay bucket.

**Deferred capabilities.** Slot loop item or index operations, `by` steps, `[Char]` sources and a slot loop sharing its head with values remain unsupported with targeted diagnostics. Prepare values in an ordinary loop and supply the resulting collection. HTML-Wasm refuses a runtime slot loop application with `MOTH-RULE-0064`, because it cannot yet lower the runtime collection the loop consumes. `slot_loop_runtime_wasm_rejected` checks the populated source and `slot_loop_empty_runtime_wasm_rejected` checks the application site when only the length operation remains. Both check the HTML result.
