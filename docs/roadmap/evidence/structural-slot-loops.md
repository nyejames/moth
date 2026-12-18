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

A cell helper receives a list of completed strings. A row is the completed text from one application of that helper. The table can retain its first positional header and iterate the remaining strings. Keep existing absent-header behaviour until a package decision changes it. Verify header and row styles separately. A template with a named style inside the loop must still route that input to the surrounding application.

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

The source trace used revision `280831a285`. The Phase 8 handover reports a newer local and portable pattern representation, removal of the former sidecar and mixed config lane, donor sites and further review fixes. Those changes were uncommitted and unavailable for inspection. Recheck every owner on the accepted Phase 8 tree. Never restore the retired paths.

1. [Loop parsing](../../../src/compiler_frontend/ast/templates/template_head_parser/control_flow_suffix.rs) delegates to the shared loop header parser. It expects an expression or a retained source. Reuse the collection binding, step, capture and body checks. A slot source introduces a typed dependency on the application. Keep that dependency out of ordinary statement loops.
2. [Slot layout](../../../src/compiler_frontend/ast/templates/tir/slot_layout.rs) already records one receiving contract and checks element versus splice roles. Route the supplied collection through that owner. A slot source consumes its value even when its body only emits a literal. An absent or inactive occurrence still participates in type checking.
3. [Constant folding](../../../src/compiler_frontend/ast/templates/tir/fold/control_flow.rs) resolves a concrete collection source. [Runtime materialisation](../../../src/compiler_frontend/ast/templates/tir/handoff_materialization.rs) consumes an effective header and body. Both can use normal loops once a source is bound. Neither alone explains how to export an unresolved loop.
4. The baseline [portable pieces](../../../src/compiler_frontend/folded_value.rs) retain strings, provenance, slots, insert children and guards. A loop with an unknown trip count cannot be flattened into those pieces. Look first at the new typed patterns and [consumer rebuild](../../../src/compiler_frontend/ast/templates/tir/public_const_rebuild.rs). Carry the source key, resolved contract, existing body pieces and lexical item or index references. Rebind them to fresh local captures during reconstruction. Keep source sites separately owned per origin. Never export local IDs or clone the body per element.
5. The [const-function publication machinery](../../../src/compiler_frontend/ast/generic_functions/materialisation/stable_types.rs) retains syntax, signatures, visibility, constants, aliases, callees and nominal facts. This is a useful cost comparison. Requiring that entire environment for a cell wrapper would undermine the intended simplification.

### Isolated experiment

A JavaScript model exercised direct patterns, a JSON round trip and two round trips. These simulate transport only. They do not run Moth, test its parser or prove module parity. The model used lists of text, slot reads, presence tests, collection repeats and lexical references by depth. It deliberately rejected an arbitrary private call. An outer index remained distinguishable from an inner item after serialisation.

A naive memoised reader failed this control. Supply an effectful style first and the list second. The loop needs its source before rendering its first cell, so first-use reads logged list then style. Caching prevents duplicate work but still reverses the first observable failure.

The first revision passed 18 assertions in each of three transport modes. For the named-input probes it identified selected value consumers, captured those inputs in authored order, then iterated and replayed them. Controls included exact header and row markup, empty and grouped inputs, nested rows, repeated replay, guards, fallback suppression, competing failures and rejection of unsupported calls. The model used completed input arrays. It did not prove Moth contribution routing, resource identity, aliasing, fixed capacity or borrow behaviour.

**Zero-trip control.** When the outer application is selected, an argument consumed by its loop body follows ordinary application capture even for an empty source. A style supplied before an effectful source then runs first in both cases. The loop body itself never runs for zero elements. Keep the existing separate rule for arguments attached to the loop's own head and the exception for presence-only payloads. Test both orders, failures, inactive guards and repeated uses. Skipping that earlier style based on the result of a later source cannot generally preserve authored effect order.

A follow-up model checked ten cases directly and after serialisation. It used the complete set of value-consuming keys before suppressing any rendering sites. The first model selected keys while walking visible guards, which misses hidden consumers. The follow-up used an ordered list of contributions so two fills of one key could surround a fill of another. It passed all 20 checks, including reverse traversal with original indices, two reads per iteration, competing failures, an absent guard, a presence-only argument that would fail if executed and both orders of empty source and style. These are design controls. Repeat them on the compiler before accepting the feature.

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

## Deletion and measurement checklist

- Remove decorator operand parsing, compatibility checks, pending edges and their scheduler cases. [Child decorator parsing](../../../src/compiler_frontend/ast/templates/template_head_parser/child_decorators.rs) also owns ordered pending diagnostics, operands, children and defaults. Move remaining shared work to its existing construction owner. Do not delete those obligations.
- Audit all users of [wrapper sets](../../../src/compiler_frontend/ast/templates/tir/wrapper_sets.rs) and [child wrapping](../../../src/compiler_frontend/ast/templates/tir/slot_composition/child_wrappers.rs). Remove decorator-only IDs, inherited overlays, parent suppression, edge composition and traversals for named decorator slots. Simplify [schema expansion](../../../src/compiler_frontend/ast/templates/tir/slot_composition/schema.rs), layout, fold, capacity proofs, preparation, handoff, publication, rebuild, site accounting and fingerprints together.
- Preserve receiving wrappers, grouped element boundaries, structural absence, aggregate loops, guards, defaults, replay and resources. Audit local and portable patterns before deleting any grouping piece. A node carrying a fixed receiver may still be needed after its decorator disappears.
- Feed the loop source type and ordinary receiving context into the existing contract and default checker. Skip deferred target selection only when the type is already settled. Keep validation of repeated keys, guards and inactive inputs. Preserve the flat text path. Avoid a second annotated-slot evaluator or speculative cache.
- Compare the same Phase 6 depth, width and replay probes and Phase 8 baseline with real docs tables, large runtime lists and an undecorated control. Record production code removed and added, allocations, retained pattern bytes, TIR nodes, compilation time, runtime materialisation and output parity. Check both success and first failure. Defer loop fusion until the ordinary materialised path is correct and measurement justifies it.
