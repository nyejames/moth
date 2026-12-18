# Can ordinary collection loops replace child decoration?

**Decision pending.** The HTML cases fit a small structural pattern. General expressions in an unapplied loop are a separate problem. Prove an imported helper on the accepted typed-publication implementation before deleting decorators. Until approval, the [construction contract](../../unified-bracket-construction-design.md) governs the compiler. The [comments decision](../../constraint-and-structured-comments-design.md) is independent.

## Proposed surface

The following examples are design sketches. They are not Alpha source.

```moth
$export
cells #String = [$html:
    [loop |[String]| |cell|:
        <td style="[|style|]">[cell]</td>
    ]
]

[table_rows:
    [headers:[:Name][:Age]]
    [cells:[:Priya][:24]]
    [cells:[:Rob][:28]]
]
```

- Replace `$slot` with pipes. Write `[|String|]` for the default slot, `[|title|]` for a named slot and `[|1|]` for a position. Allow `[|title String|]` and `[|1 String|]`. Keep defaults outside the pipes, as in `[|title| = "Draft"]`. Reject empty pipes. A type alone identifies the default key. Check qualified names, aliases, generics and fixed buffers with the existing type grammar. Reject ambiguous forms without lookup-dependent parsing.
- Replace `$supplied` with `[if |title|:...]` or `[if |String|:...]`. Preserve immediate application ownership, guard-only validation without evaluation, explicit empty supply and per-occurrence defaults. A fallback never establishes presence. Keep the guard's existing placement and formatter limits. Do not admit arbitrary Boolean uses or implicitly bind names.
- Replace `$in` with `[in title:...]` including static root destinations. Reserve `in` globally at cutover. Check case and leading-underscore variants in Moth and MON, imports, unquoted labels, docs and editors. Keep quoted data legal. Do not revive the old statement loop grammar or change builder destination policies.
- Use a slot directly as a template collection source. In `[loop |rows [String]| |row, index|:...]`, the first pair declares the input and the second binds one element and its source index. Keep ordinary loop sources unchanged. Require an explicit collection type here for the first experiment. Elsewhere infer omitted named or positional types only from existing receiving context. Check one contract per key independent of occurrence order. A guard alone cannot silently override a consuming type. Decide whether explicit guard annotations must agree even where inferred guards currently defer.
- Retire `$before`, `$after` and `$fresh` together if the experiment succeeds. Retain `$md`, `$html`, `$css`, `$escape_html`, `$code` and `$raw`. Leave the timing of comment changes separate.

## What the HTML package actually needs

The [current package](../../../packages/core/html/@package.moth) decorates children in `table`, `th` and `td`. Prove those public helpers first. The proposed `table_rows`, `headers` and `cells` names illustrate a future package split. Do not silently rename the package API or activate that work. Test real [.mtf tables](../../docs/packages/core/html/html-helpers.mtf) with implicit Markdown, style inserts, layout and meaningful spaces. A typed list cannot absorb arbitrary raw text just because the outer result is HTML.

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

Keep spread one level deep inside a construction head. Do not spread slot arguments or invent a loop over source fragments. A positional slot still consumes a routed argument before collection composition. The loop sees the resulting elements. A `String` loop iterates characters. Use `[String]` for whole strings. Test a nested producer loop in both receiving contexts and keep a grouped text example.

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

The revised model passed 18 assertions in each of three transport modes. For the named-input probes it identified selected value consumers, captured those inputs in authored order, then iterated and replayed them. Controls included exact header and row markup, empty and grouped inputs, nested rows, repeated replay, guards, fallback suppression, competing failures and rejection of unsupported calls. The model used completed input arrays. It did not prove Moth contribution routing, resource identity, aliasing, fixed capacity or borrow behaviour.

**Decision needed on zero trips.** Proposed rule: when the outer application is selected, an argument consumed by its loop body follows ordinary application capture even for an empty source. A style supplied before an effectful source then runs first in both cases. The loop body itself never runs for zero elements. Keep the existing separate rule for arguments attached to the loop's own head and the exception for presence-only payloads. Test both orders, failures, inactive guards and repeated uses. Skipping that earlier style based on the result of a later source cannot generally preserve authored effect order.

### Scope of an open loop

Start with the structural body needed by the three helpers. Allow folded literals, completed values, existing slots and guards, direct item or index interpolation and already supported composition whose result fits those pieces. Compare local, stored, imported and re-exported forms with the same restrictions. A limited prototype does not establish general expression support.

Try an item-dependent private call, a field projection, an item-dependent condition, nested captures, a dynamic step and an effectful expression. Record which require new retained executable semantics. Keep unrestricted ordinary loops over available values. For an unsupported open body, diagnose the authored operation consistently and use a function taking a completed collection. Do not introduce a second evaluator or a hidden decorator lowering. Decide explicitly whether the restricted surface earns its cost before accepting it.

## Proposed sequence after typed publication

1. Finish Phase 8 on its existing contract. Integrate the second corrections, verify inactive consumers, guard ancestry, true aliases, multi-owner sites and package diagnostics. Keep budget and duplicate-storage checks. Complete independent review, validation, performance comparison and audit recording. Preserve the two generic capture leads until separately verified. Do not mark exit from a handover alone.
2. Before Phase 9, use a separate investigation commit on that baseline. Prove one imported styled cell helper with constant and runtime fills. Add local, stored, projected, namespace, facade, package and generic capture controls. Require stable contract and body fingerprints, site-only stability, private dependency invalidation, donor diagnostics, resource relocation and bounded storage. Use the same accepted receiver and source-order contracts through folding, HIR, borrow checks and execution.
3. If approved, update the surface and bracket authorities, introduce shared slot parsing and loop binding with the control-flow grammar, migrate the package and corpus, then delete decoration end to end in the coordinated cutover. Update naming, MON, highlighters, formatter examples, progress, diagnostics, negative fixtures and post-syntax preparation obligations. Retain the syntax qualification gates. If the proof fails, keep the current decoration contract and consider pipe slots independently.
4. Keep the comments migration after shared preparation, remaining const integration and constraint migration regardless of the loop decision.

## Deletion and measurement checklist

- Remove decorator operand parsing, compatibility checks, pending edges and their scheduler cases. [Child decorator parsing](../../../src/compiler_frontend/ast/templates/template_head_parser/child_decorators.rs) also owns ordered pending diagnostics, operands, children and defaults. Move remaining shared work to its existing construction owner. Do not delete those obligations.
- Audit all users of [wrapper sets](../../../src/compiler_frontend/ast/templates/tir/wrapper_sets.rs) and [child wrapping](../../../src/compiler_frontend/ast/templates/tir/slot_composition/child_wrappers.rs). Remove decorator-only IDs, inherited overlays, parent suppression, edge composition and traversals for named decorator slots. Simplify [schema expansion](../../../src/compiler_frontend/ast/templates/tir/slot_composition/schema.rs), layout, fold, capacity proofs, preparation, handoff, publication, rebuild, site accounting and fingerprints together.
- Preserve receiving wrappers, grouped element boundaries, structural absence, aggregate loops, guards, defaults, replay and resources. Audit local and portable patterns before deleting any grouping piece. A node carrying a fixed receiver may still be needed after its decorator disappears.
- Feed explicit slot types into the existing contract and default checker. Skip deferred target selection only when the type is already settled. Keep validation of repeated keys, guards and inactive inputs. Preserve the flat text path. Avoid a second annotated-slot evaluator or speculative cache.
- Compare the same Phase 6 depth, width and replay probes and Phase 8 baseline with real docs tables, large runtime lists and an undecorated control. Record production code removed and added, allocations, retained pattern bytes, TIR nodes, compilation time, runtime materialisation and output parity. Check both success and first failure. Defer loop fusion until the ordinary materialised path is correct and measurement justifies it.
